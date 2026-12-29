//! The equalizer's detour, on Windows (`crate::equalizer` says what it is for, and decides).

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIO_VOLUME_NOTIFICATION_DATA, eMultimedia};
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl};

use super::mute::endpoint_volume;
use super::*;
use crate::equalizer::{
    Bands, Detour, EqualizerEngine, EqualizerEvent, NewShape, Outputs, Rerouted, Side, Wake, is_silent, quiet_for_long,
};
use crate::worker::Worker;
use crate::{SAMPLE_RATE, Volume};

/// What Windows' own sound settings use to choose the default output. Microsoft does not
/// document it; programs that switch outputs have relied on it since Windows 7. Only
/// `set_default_endpoint` is called: the ones before only hold its place.
#[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn get_mix_format(&self) -> HRESULT;
    fn get_device_format(&self) -> HRESULT;
    fn reset_device_format(&self) -> HRESULT;
    fn set_device_format(&self) -> HRESULT;
    fn get_processing_period(&self) -> HRESULT;
    fn set_processing_period(&self) -> HRESULT;
    fn get_share_mode(&self) -> HRESULT;
    fn set_share_mode(&self) -> HRESULT;
    fn get_property_value(&self) -> HRESULT;
    fn set_property_value(&self) -> HRESULT;
    fn set_default_endpoint(&self, device_id: PCWSTR, role: ERole) -> HRESULT;
}

const POLICY_CONFIG: GUID = GUID::from_u128(0x870a_f99c_171d_4f9e_af0d_e63d_f40c_2bc9);

/// Windows plays into `device_id`, for everything but calls.
fn set_default(device_id: &str) -> Result<(), Error> {
    let id: Vec<u16> = device_id.encode_utf16().chain([0]).collect();
    // SAFETY: COM is initialized on this thread (`run`); the class implements this interface.
    let policy: IPolicyConfig =
        unsafe { CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL) }.context("CoCreateInstance(PolicyConfig)")?;
    for role in [eConsole, eMultimedia] {
        // SAFETY: `id` is a NUL-terminated UTF-16 string that outlives the call.
        unsafe { policy.set_default_endpoint(PCWSTR(id.as_ptr()), role) }
            .ok()
            .context("IPolicyConfig::SetDefaultEndpoint")?;
    }
    Ok(())
}

static REROUTED: Mutex<Option<Rerouted>> = Mutex::new(None);

fn rerouted_now() -> MutexGuard<'static, Option<Rerouted>> {
    REROUTED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The detour Windows' sound takes now, by this program's equalizer.
pub fn rerouted() -> Option<Rerouted> {
    rerouted_now().clone()
}

/// This program is crashing: Windows plays into the headphones again, or nothing would be heard.
pub fn give_back_now() {
    // `try_lock`: the crash may have happened while it was held.
    let Some(route) = REROUTED.try_lock().ok().and_then(|mut route| route.take()) else {
        return;
    };
    // On a thread already set up for another kind of COM, it is set up all the same.
    let _com = ComApartment::enter();
    let _ = set_default(&route.headphones);
}

/// Tells the equalizer's thread what changed, from Windows' threads.
#[implement(IMMNotificationClient)]
struct Watcher {
    wake: Sender<Wake>,
}

const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<Watcher>();
    shared_between_threads::<VolumeWatcher>();
};

#[allow(non_snake_case)]
impl IMMNotificationClient_Impl for Watcher_Impl {
    fn OnDeviceStateChanged(&self, _device_id: &PCWSTR, _new_state: DEVICE_STATE) -> windows::core::Result<()> {
        let _ = self.wake.send(Wake::Devices);
        Ok(())
    }

    fn OnDeviceAdded(&self, _device_id: &PCWSTR) -> windows::core::Result<()> {
        let _ = self.wake.send(Wake::Devices);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _device_id: &PCWSTR) -> windows::core::Result<()> {
        let _ = self.wake.send(Wake::Devices);
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _device_id: &PCWSTR) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            let _ = self.wake.send(Wake::Default);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _device_id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeWatcher {
    wake: Sender<Wake>,
    side: Side,
}

#[allow(non_snake_case)]
impl IAudioEndpointVolumeCallback_Impl for VolumeWatcher_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        let _ = self.wake.send(Wake::Volume(self.side));
        Ok(())
    }
}

/// Follows the volume of one output until dropped.
struct VolumeFollower {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl VolumeFollower {
    fn new(device_id: &str, side: Side, wake: &Sender<Wake>) -> Result<Self, Error> {
        let volume = endpoint_volume(device_id)?;
        let callback: IAudioEndpointVolumeCallback = VolumeWatcher {
            wake: wake.clone(),
            side,
        }
        .into();
        // SAFETY: valid interface and callback object; it stays registered (and alive: we hold
        // a reference) until `drop` unregisters it.
        unsafe { volume.RegisterControlChangeNotify(&callback) }
            .context("IAudioEndpointVolume::RegisterControlChangeNotify")?;
        Ok(Self { volume, callback })
    }
}

impl Drop for VolumeFollower {
    fn drop(&mut self) {
        // SAFETY: unregisters, once, the callback `new` registered.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

struct WindowsOutputs {
    enumerator: IMMDeviceEnumerator,
    wake: Sender<Wake>,
}

/// How long the two streams may take to open, or to stop.
const LONGEST: Duration = Duration::from_secs(4);

/// How long a muted output has to be heard.
const LONGEST_TRY: Duration = Duration::from_millis(700);

pub(crate) struct Relay {
    shapes: Sender<NewShape>,
    wanted: Stopper,
    stop: Stopper,
    thread: Option<Worker<()>>,
    _volumes: [Option<VolumeFollower>; 2],
}

impl Drop for Relay {
    fn drop(&mut self) {
        *rerouted_now() = None;
        self.stop.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.wait(Duration::from_secs(1));
        }
    }
}

impl Outputs for WindowsOutputs {
    type Relay = Relay;

    fn devices(&mut self) -> Result<Vec<DeviceInfo>, Error> {
        list_devices()
    }

    fn default(&mut self) -> Option<String> {
        default_id(&self.enumerator, eRender, eConsole)
    }

    fn set_default(&mut self, id: &str) -> Result<(), Error> {
        set_default(id)
    }

    fn volume(&mut self, id: &str) -> Result<Volume, Error> {
        device_volume(id)
    }

    fn set_volume(&mut self, id: &str, volume: Volume) -> Result<(), Error> {
        set_device_volume(id, volume.level)?;
        set_device_muted(id, volume.muted)
    }

    fn heard_muted(&mut self, id: &str) -> bool {
        Streams::open(id, id)
            .and_then(|streams| streams.hears_itself())
            .unwrap_or(false)
    }

    fn let_them_move(&mut self) {
        std::thread::sleep(Duration::from_millis(250));
    }

    fn relay(&mut self, from: &str, to: &str, bands: Bands, number: u64) -> Result<Relay, Error> {
        let stop = Stopper::new()?;
        let wanted = Stopper(Arc::new(OwnedEvent::new(false)?));
        let (shapes, new_shapes) = channel();
        let (opened, opening) = sync_channel(1);
        let volumes = [(from, Side::Through), (to, Side::Headphones)]
            .map(|(id, side)| VolumeFollower::new(id, side, &self.wake).ok());
        let (from, to) = (from.to_owned(), to.to_owned());
        let route = Rerouted {
            through: from.clone(),
            headphones: to.clone(),
        };
        let (stopped, shaped, wake) = (stop.clone(), wanted.clone(), self.wake.clone());
        let thread = Worker::spawn("equalizer audio", move || {
            let mut streams = match Streams::open(&from, &to) {
                Ok(streams) => {
                    let _ = opened.send(Ok(()));
                    streams
                }
                Err(error) => {
                    let _ = opened.send(Err(error));
                    return;
                }
            };
            if let Err(error) = streams.run(EqualizerEngine::new(bands), &stopped, &shaped, &new_shapes) {
                let _ = wake.send(Wake::Ended(number, error));
            }
        })?;
        let relay = Relay {
            shapes,
            wanted,
            stop,
            thread: Some(thread),
            _volumes: volumes,
        };
        opening
            .recv_timeout(LONGEST)
            .unwrap_or_else(|_| Err(Error::NoData("the outputs do not answer".to_owned())))?;
        *rerouted_now() = Some(route);
        Ok(relay)
    }

    fn change(&mut self, relay: &Relay, bands: Bands) {
        let _ = relay.shapes.send(NewShape::new(bands));
        relay.wanted.stop();
    }
}

/// What is heard in one output, and the other one.
struct Streams {
    heard: IAudioClient,
    capture: IAudioCaptureClient,
    played: IAudioClient,
    render: IAudioRenderClient,
    heard_event: OwnedEvent,
    played_event: OwnedEvent,
    /// How much is kept queued in the headphones.
    fill: u32,
    _com: ComApartment,
}

impl Streams {
    fn open(from: &str, to: &str) -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let enumerator = enumerator()?;
        let heard = Stream::open_with(
            &enumerator,
            from,
            SAMPLE_RATE,
            2,
            Duration::from_millis(100),
            AUDCLNT_STREAMFLAGS_LOOPBACK,
        )?;
        let played = Stream::open(&enumerator, to, SAMPLE_RATE, 2, Duration::from_millis(30))?;
        // SAFETY: both clients are initialized, so they can hand out their service interfaces.
        let capture =
            unsafe { heard.client.GetService::<IAudioCaptureClient>() }.context("IAudioClient::GetService")?;
        // SAFETY: as above.
        let render = unsafe { played.client.GetService::<IAudioRenderClient>() }.context("IAudioClient::GetService")?;
        // SAFETY: initialized client.
        let whole = unsafe { played.client.GetBufferSize() }.context("IAudioClient::GetBufferSize")?;
        let fill = little_queue(&played.client, SAMPLE_RATE)?.min(whole);
        Ok(Self {
            heard: heard.client,
            capture,
            played: played.client,
            render,
            heard_event: heard.event,
            played_event: played.event,
            fill,
            _com: com,
        })
    }

    /// Whether what is played comes back in what is heard: both are the same output, muted. What
    /// is played, at -80 dBFS, nobody hears, not even in the headphones, where it may arrive.
    fn hears_itself(&self) -> Result<bool, Error> {
        let mut heard: Vec<f32> = Vec::new();
        let mut first_packet = true;
        prefill_silence(&self.render, self.fill)?;
        // SAFETY: both clients are initialized and have their event handles, as Start requires.
        unsafe { self.heard.Start() }.context("IAudioClient::Start")?;
        let _heard = Started(&self.heard);
        // SAFETY: as above.
        unsafe { self.played.Start() }.context("IAudioClient::Start")?;
        let _played = Started(&self.played);
        let events = [self.heard_event.0, self.played_event.0];
        let started = Instant::now();
        while started.elapsed() < LONGEST_TRY {
            // SAFETY: two valid event handles, kept by `self` for the whole call.
            unsafe { WaitForMultipleObjects(&events, false, 50) };
            // SAFETY: started render client.
            let padding = unsafe { self.played.GetCurrentPadding() }.context("IAudioClient::GetCurrentPadding")?;
            let frames = self.fill.saturating_sub(padding);
            if frames > 0 {
                // 1 kHz, near enough.
                let tone: Vec<f32> = (0..frames)
                    .flat_map(|frame| [if frame / 24 % 2 == 0 { 1e-4 } else { -1e-4 }; 2])
                    .collect();
                write_render(&self.render, frames, &tone, None)?;
            }
            let mut found = false;
            let _ = drain_packets(&self.capture, 2, &mut heard, &mut first_packet, |packet, _gap| {
                found |= !is_silent(packet);
                ControlFlow::Continue(())
            })?;
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Until `stop`, or a device fails. The headphones only play while there is something to
    /// hear: otherwise nothing runs, and a wireless headset can switch itself off.
    fn run(
        &mut self,
        mut engine: EqualizerEngine,
        stop: &Stopper,
        shaped: &Stopper,
        shapes: &Receiver<NewShape>,
    ) -> Result<(), Error> {
        let _priority = ProAudioPriority::enter();
        // Sized once: no allocation while running.
        let mut captured: Vec<f32> = Vec::with_capacity(SAMPLE_RATE as usize / 5);
        let mut rendered: Vec<f32> = Vec::with_capacity(self.fill as usize * 2);
        let mut first_packet = true;
        let started = Instant::now();
        // SAFETY: the client is initialized and has its event handle, as Start requires.
        unsafe { self.heard.Start() }.context("IAudioClient::Start")?;
        let _heard = Started(&self.heard);
        let mut playing: Option<Started<'_>> = None;
        let mut last_sound = Duration::ZERO;
        let events = [stop.0.0, shaped.0.0, self.heard_event.0, self.played_event.0];
        loop {
            // SAFETY: four valid event handles, kept by `self` and the caller for the whole call.
            // Without a sound, Windows sends nothing at all: no limit to the wait.
            let wait = unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
            match wait.0.wrapping_sub(WAIT_OBJECT_0.0) {
                0 => return Ok(()),
                1 => {
                    while let Ok(shape) = shapes.try_recv() {
                        engine.set(&shape);
                    }
                }
                2 => {
                    let now = started.elapsed();
                    let mut start = false;
                    let _ = drain_packets(&self.capture, 2, &mut captured, &mut first_packet, |packet, _gap| {
                        if !is_silent(packet) {
                            last_sound = now;
                            if playing.is_none() && !start {
                                start = true;
                                engine.restart();
                            }
                        }
                        if playing.is_some() || start {
                            engine.captured(packet, now.as_secs_f64());
                        }
                        ControlFlow::Continue(())
                    })?;
                    if start {
                        // SAFETY: stopped client (or never started): its queue can be emptied.
                        unsafe { self.played.Reset() }.context("IAudioClient::Reset")?;
                        prefill_silence(&self.render, self.fill)?;
                        // SAFETY: as for the other client.
                        unsafe { self.played.Start() }.context("IAudioClient::Start")?;
                        playing = Some(Started(&self.played));
                    }
                }
                3 => {
                    if playing.is_none() {
                        continue;
                    }
                    let now = started.elapsed();
                    if quiet_for_long(last_sound, now) {
                        playing = None;
                        continue;
                    }
                    // SAFETY: started render client.
                    let padding =
                        unsafe { self.played.GetCurrentPadding() }.context("IAudioClient::GetCurrentPadding")?;
                    let frames = self.fill.saturating_sub(padding);
                    if frames == 0 {
                        continue;
                    }
                    rendered.clear();
                    rendered.resize(frames as usize * 2, 0.0);
                    engine.render(&mut rendered, now.as_secs_f64());
                    write_render(&self.render, frames, &rendered, None)?;
                }
                _ => {
                    return Err(Error::Os {
                        call: "WaitForMultipleObjects",
                        code: wait.0 as i32,
                        message: "unexpected wait result".to_owned(),
                    });
                }
            }
        }
    }
}

/// Plugging in a device brings a burst of notifications.
const QUIET: Duration = Duration::from_millis(400);

/// The equalizer's thread, until it is over.
pub(crate) fn run(
    headphones: DeviceInfo,
    through: DeviceInfo,
    bands: Bands,
    by_user: bool,
    left: Option<Volume>,
    mut report: impl FnMut(EqualizerEvent),
    (wake, wakes): (&Sender<Wake>, &Receiver<Wake>),
) {
    let _com = match ComApartment::enter() {
        Ok(com) => com,
        Err(error) => return report(EqualizerEvent::Failed(error.to_string())),
    };
    let enumerator = match enumerator() {
        Ok(enumerator) => enumerator,
        Err(error) => return report(EqualizerEvent::Failed(error.to_string())),
    };
    let watcher: IMMNotificationClient = Watcher { wake: wake.clone() }.into();
    // SAFETY: valid enumerator and callback object, unregistered below, before both go away.
    let _ = unsafe { enumerator.RegisterEndpointNotificationCallback(&watcher) };
    let outputs = WindowsOutputs {
        enumerator: enumerator.clone(),
        wake: wake.clone(),
    };
    let mut detour = Detour::new(outputs, headphones, through, bands, by_user, report);
    detour.left = left;
    let mut going = match wakes.try_recv() {
        // Stopped already: only what was left is given back.
        Ok(Wake::Stop) => detour.wake(Wake::Stop),
        Ok(other) => detour.follow() && detour.wake(other),
        Err(_) => detour.follow(),
    };
    while going {
        let Ok(next) = wakes.recv() else { break };
        if !matches!(next, Wake::Devices) {
            going = detour.wake(next);
            continue;
        }
        // Everything else is answered at once meanwhile.
        while going {
            match wakes.recv_timeout(QUIET) {
                Ok(Wake::Devices) => {}
                Ok(other) => going = detour.wake(other),
                Err(RecvTimeoutError::Timeout) => {
                    going = detour.wake(Wake::Devices);
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    drop(detour);
    // SAFETY: unregisters, once, the callback registered above.
    let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&watcher) };
}
