//! Windows audio devices through WASAPI (Windows Audio Session API, a set of COM interfaces).
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3). The COM interfaces
//! of the `windows` crate are smart pointers: cloning calls AddRef, dropping calls Release
//! (like `Microsoft::WRL::ComPtr` in C++).
//!
//! Streams are event-driven: Windows signals an event each time a packet (about 10 ms) is ready
//! or wanted, and the thread sleeps in `WaitForSingleObject` / `WaitForMultipleObjects` in
//! between, at 0 % CPU. Shared mode with automatic conversion: Windows converts between the
//! device's own format (any sample rate, 16/24-bit…) and the 32-bit float format Rigsapp asks
//! for, so every microphone and output looks the same.

#![allow(unsafe_code)]

use std::marker::PhantomData;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, PROPERTYKEY, RPC_E_CHANGED_MODE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE,
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IAudioSessionControl,
    IAudioSessionControl2, IAudioSessionManager2, IAudioSessionNotification, IAudioSessionNotification_Impl, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eCapture, eCommunications, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{
    SPEAKER_FRONT_CENTER, SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, INFINITE, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{Interface, PCWSTR, PWSTR, implement, w};

use crate::capture_check::SampleLayout;
use crate::capture_watch::CaptureWatch;
use crate::{AudioSession, CaptureStats, DeviceInfo, Direction, DuplexHandler, Error, MixFormat, OutputMode};

pub(crate) mod detour;
mod exclusive;
pub mod mixer;
mod mute;
mod program_capture;
mod recorders;
mod sidetone;
mod spatial;
mod system_sound;
mod volume;

use exclusive::Refusal;

pub use detour::{give_back_now, rerouted};
pub use mute::{MuteWatch, set_device_muted};
pub use program_capture::check_program_capture;
pub use recorders::{RecorderWatch, Woken};
pub use sidetone::{set_sidetone, sidetone};
pub use spatial::{set_surround, surround};
pub use system_sound::SystemSound;
pub use volume::{device_volume, set_device_volume};

/// A capture that delivers nothing for this long has stopped (a device always sends packets,
/// silent ones included).
const NO_DATA_TIMEOUT_MS: u32 = 2_000;

/// Queued on top of a period by `Duplex::queue_little`: the periods Windows takes are not all
/// exactly the same when it converts to the device's own rate.
const QUEUE_MARGIN: Duration = Duration::from_millis(2);

/// Every active microphone and output, with the Windows defaults marked.
pub fn list_devices() -> Result<Vec<DeviceInfo>, Error> {
    // Declared first, so dropped last: the COM objects below are released before COM is
    // uninitialized (locals are dropped in reverse order, as in C++).
    let _com = ComApartment::enter()?;
    let enumerator = enumerator()?;
    let mut devices = Vec::new();
    for (flow, direction) in [(eCapture, Direction::Capture), (eRender, Direction::Render)] {
        let console = default_id(&enumerator, flow, eConsole);
        let communications = default_id(&enumerator, flow, eCommunications);
        // SAFETY: valid enumerator, documented flow and state values.
        let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
            .context("IMMDeviceEnumerator::EnumAudioEndpoints")?;
        // SAFETY: valid collection.
        let count = unsafe { collection.GetCount() }.context("IMMDeviceCollection::GetCount")?;
        for index in 0..count {
            // SAFETY: valid collection, index below its count.
            let device = unsafe { collection.Item(index) }.context("IMMDeviceCollection::Item")?;
            let id = device_id(&device)?;
            devices.push(DeviceInfo {
                name: friendly_name(&device).unwrap_or_else(|_| "(unnamed device)".to_owned()),
                direction,
                default_console: console.as_deref() == Some(id.as_str()),
                default_communications: communications.as_deref() == Some(id.as_str()),
                mix_format: mix_format(&device).ok(),
                id,
            });
        }
    }
    Ok(devices)
}

/// A capture stream on one input, opened but not started. Samples arrive interleaved, in
/// 32-bit float, at the rate and channel count asked for.
///
/// Not `Send`: COM objects and the COM initialization belong to the thread that opened the
/// stream, and the compiler refuses to move a `Capture` to another thread.
pub struct Capture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: OwnedEvent,
    sample_rate: u32,
    channels: u16,
    device_name: String,
    // Declared last: fields are dropped in declaration order (the opposite of C++ members), so
    // COM is uninitialized after the interfaces above are released.
    _com: ComApartment,
}

impl Capture {
    /// Opens the input whose endpoint ID is `device_id`. `buffer` is how much audio Windows
    /// keeps if the program falls behind.
    pub fn open(device_id: &str, sample_rate: u32, channels: u16, buffer: Duration) -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let enumerator = enumerator()?;
        let stream = Stream::open(&enumerator, device_id, sample_rate, channels, buffer)?;
        // SAFETY: the client is initialized, so it can hand out its capture interface.
        let capture =
            unsafe { stream.client.GetService::<IAudioCaptureClient>() }.context("IAudioClient::GetService")?;
        Ok(Self {
            client: stream.client,
            capture,
            event: stream.event,
            sample_rate,
            channels,
            device_name: stream.device_name,
            _com: com,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Captures on the calling thread, handing each packet to `on_packet`, until it returns
    /// `ControlFlow::Break`. The thread runs at "Pro Audio" priority meanwhile (MMCSS).
    pub fn run(&mut self, mut on_packet: impl FnMut(&[f32]) -> ControlFlow<()>) -> Result<CaptureStats, Error> {
        let _priority = ProAudioPriority::enter();
        let channels = usize::from(self.channels);
        let mut stats = CaptureStats::default();
        // Reused for every packet: after the first ones, no allocation happens while capturing.
        let mut samples: Vec<f32> = Vec::new();
        let mut first_packet = true;
        // SAFETY: the client is initialized and has its event handle, as Start requires.
        unsafe { self.client.Start() }.context("IAudioClient::Start")?;
        let _started = Started(&self.client);
        loop {
            // SAFETY: the event handle is valid for the lifetime of `self`.
            let wait = unsafe { WaitForSingleObject(self.event.0, NO_DATA_TIMEOUT_MS) };
            if wait == WAIT_TIMEOUT {
                return Err(Error::NoData(format!(
                    "{} sent no audio for {} seconds",
                    self.device_name,
                    NO_DATA_TIMEOUT_MS / 1000
                )));
            }
            if wait != WAIT_OBJECT_0 {
                return Err(Error::Os {
                    call: "WaitForSingleObject",
                    code: wait.0 as i32,
                    message: "unexpected wait result".to_owned(),
                });
            }
            let flow = drain_packets(
                &self.capture,
                channels,
                &mut samples,
                &mut first_packet,
                |packet, gap| {
                    stats.frames += (packet.len() / channels) as u64;
                    if gap {
                        stats.discontinuities += 1;
                    }
                    on_packet(packet)
                },
            )?;
            if flow.is_break() {
                return Ok(stats);
            }
        }
    }
}

/// An endpoint's audio client, initialized for event-driven shared mode in 32-bit float, with
/// its event.
struct Stream {
    client: IAudioClient,
    event: OwnedEvent,
    device_name: String,
}

impl Stream {
    fn open(
        enumerator: &IMMDeviceEnumerator,
        device_id: &str,
        sample_rate: u32,
        channels: u16,
        buffer: Duration,
    ) -> Result<Self, Error> {
        Self::open_with(enumerator, device_id, sample_rate, channels, buffer, 0)
    }

    /// With `more` of the `AUDCLNT_STREAMFLAGS_…`.
    fn open_with(
        enumerator: &IMMDeviceEnumerator,
        device_id: &str,
        sample_rate: u32,
        channels: u16,
        buffer: Duration,
        more: u32,
    ) -> Result<Self, Error> {
        if !(1..=8).contains(&channels) {
            return Err(Error::Format(format!("cannot use {channels} channels (1 to 8)")));
        }
        let device = device_by_id(enumerator, device_id)?;
        let device_name = friendly_name(&device).unwrap_or_default();
        let client = activate_client(&device)?;
        let format = float_format(sample_rate, channels);
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
            | more;
        // WASAPI durations are in units of 100 ns.
        let buffer_100ns = i64::try_from(buffer.as_nanos() / 100).unwrap_or(i64::MAX);
        // SAFETY: `format` is a fully initialized WAVEFORMATEXTENSIBLE, whose first member is the
        // WAVEFORMATEX the API reads (`cbSize` announces the extension); it outlives the call.
        // Shared mode requires a periodicity of 0.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                buffer_100ns,
                0,
                (&raw const format).cast::<WAVEFORMATEX>(),
                None,
            )
        }
        .context("IAudioClient::Initialize")?;
        let event = OwnedEvent::new(false)?;
        // SAFETY: the event is valid and outlives the stream: the structs that keep these parts
        // declare the event after the client, so it is closed after the client is released.
        unsafe { client.SetEventHandle(event.0) }.context("IAudioClient::SetEventHandle")?;
        Ok(Self {
            client,
            event,
            device_name,
        })
    }

    /// The output `device_id` alone, in exclusive mode at `sample_rate`: its sample format
    /// and a description of it.
    fn open_exclusive(
        enumerator: &IMMDeviceEnumerator,
        device_id: &str,
        sample_rate: u32,
        channels: u16,
    ) -> Result<(Self, SampleLayout, String), Refusal> {
        let device = device_by_id(enumerator, device_id).map_err(Refusal::Failed)?;
        let device_name = friendly_name(&device).unwrap_or_default();
        let opened = exclusive::open(&device, channels, &[sample_rate])?;
        let event = OwnedEvent::new(false).map_err(Refusal::Failed)?;
        // SAFETY: the event is valid and outlives the stream (see `open`).
        unsafe { opened.client.SetEventHandle(event.0) }
            .context("IAudioClient::SetEventHandle")
            .map_err(Refusal::Failed)?;
        let format = opened.describe(channels);
        Ok((
            Self {
                client: opened.client,
                event,
                device_name,
            },
            opened.layout,
            format,
        ))
    }
}

/// Reads every packet waiting in `capture`, handing each to `on_packet` (interleaved samples,
/// and whether Windows reports audio lost before it), until none is left or `on_packet` breaks.
fn drain_packets(
    capture: &IAudioCaptureClient,
    channels: usize,
    samples: &mut Vec<f32>,
    first_packet: &mut bool,
    mut on_packet: impl FnMut(&[f32], bool) -> ControlFlow<()>,
) -> Result<ControlFlow<()>, Error> {
    loop {
        // SAFETY: started capture client.
        let pending = unsafe { capture.GetNextPacketSize() }.context("IAudioCaptureClient::GetNextPacketSize")?;
        if pending == 0 {
            return Ok(ControlFlow::Continue(()));
        }
        let mut data = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        // SAFETY: the out-pointers are valid locals; on success the buffer stays valid until
        // ReleaseBuffer below.
        unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }
            .context("IAudioCaptureClient::GetBuffer")?;
        let count = frames as usize * channels;
        samples.clear();
        samples.resize(count, 0.0);
        let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        if !silent && !data.is_null() {
            // SAFETY: Windows hands over `frames` frames in the format asked for (32-bit float ×
            // `channels`), i.e. `count * 4` readable bytes at `data`; a byte copy needs no
            // alignment, and `samples` has room for `count` floats.
            unsafe { std::ptr::copy_nonoverlapping(data, samples.as_mut_ptr().cast::<u8>(), count * 4) };
        }
        // The first packet after Start may be flagged: there was nothing before it.
        let gap = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 && !*first_packet;
        *first_packet = false;
        // SAFETY: releases exactly the frames GetBuffer handed over above.
        unsafe { capture.ReleaseBuffer(frames) }.context("IAudioCaptureClient::ReleaseBuffer")?;
        if on_packet(samples, gap).is_break() {
            return Ok(ControlFlow::Break(()));
        }
    }
}

/// A microphone and an output run together on one thread: each microphone packet goes to
/// `DuplexHandler::captured`, and each time the output wants audio, `DuplexHandler::render`
/// provides it. Opened but not started; not `Send`, like `Capture`.
pub struct Duplex {
    capture_client: IAudioClient,
    capture: IAudioCaptureClient,
    render_client: IAudioClient,
    render: IAudioRenderClient,
    sample_rate: u32,
    // Events after the clients: fields drop in declaration order, so the events are closed
    // after the clients that signal them are released.
    capture_event: OwnedEvent,
    render_event: OwnedEvent,
    stop: Arc<OwnedEvent>,
    render_frames: u32,
    /// How much of the output's buffer is kept filled in shared mode: all of it, unless
    /// `queue_little` was called.
    render_fill: u32,
    /// In exclusive mode, the device's own sample format (the voice is converted to it); in
    /// shared mode, Windows converts the 32-bit float it gets.
    render_layout: Option<SampleLayout>,
    output_mode: OutputMode,
    input_channels: u16,
    output_channels: u16,
    input_name: String,
    output_name: String,
    _com: ComApartment,
}

/// Stops a running `Duplex`, or a watch, from any thread (or before it starts, so that it stops at once).
/// Cheap to clone.
#[derive(Clone)]
pub struct Stopper(Arc<OwnedEvent>);

impl Stopper {
    pub fn new() -> Result<Self, Error> {
        Ok(Self(Arc::new(OwnedEvent::new(true)?)))
    }

    /// Stops nothing: for tests that have no streams.
    #[cfg(test)]
    pub(crate) fn unattached() -> Result<Self, Error> {
        Self::new()
    }

    pub fn stop(&self) {
        // SAFETY: the event stays open as long as this `Arc` holds it.
        let _ = unsafe { SetEvent(self.0.0) };
    }
}

impl Duplex {
    /// Opens the input `input_id` and the output `output_id` (endpoint IDs) at `sample_rate`.
    /// `output_buffer` is how much audio the output keeps queued in shared mode: the delay it
    /// adds, and the margin against a late audio thread. `exclusive_output`: the output alone,
    /// at its own period, if Windows allows it (otherwise shared, and `output_mode` says why).
    pub fn open(
        input_id: &str,
        input_channels: u16,
        output_id: &str,
        output_channels: u16,
        sample_rate: u32,
        output_buffer: Duration,
        exclusive_output: bool,
    ) -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let enumerator = enumerator()?;
        // The microphone's buffer only matters if the thread falls behind: it adds no delay.
        let input = Stream::open(
            &enumerator,
            input_id,
            sample_rate,
            input_channels,
            Duration::from_millis(100),
        )?;
        let (output, render_layout, output_mode) = if exclusive_output {
            match Stream::open_exclusive(&enumerator, output_id, sample_rate, output_channels) {
                Ok((stream, layout, format)) => (stream, Some(layout), OutputMode::Exclusive { format }),
                // Gone: nothing to fall back to.
                Err(Refusal::Failed(Error::DeviceLost)) => return Err(Error::DeviceLost),
                Err(refusal) => {
                    let mode = OutputMode::SharedInstead {
                        reason: refusal.to_string(),
                        in_use: matches!(refusal, Refusal::InUse),
                    };
                    let stream = Stream::open(&enumerator, output_id, sample_rate, output_channels, output_buffer)?;
                    (stream, None, mode)
                }
            }
        } else {
            let stream = Stream::open(&enumerator, output_id, sample_rate, output_channels, output_buffer)?;
            (stream, None, OutputMode::Shared)
        };
        // SAFETY: both clients are initialized, so they can hand out their service interfaces.
        let capture =
            unsafe { input.client.GetService::<IAudioCaptureClient>() }.context("IAudioClient::GetService")?;
        // SAFETY: as above.
        let render = unsafe { output.client.GetService::<IAudioRenderClient>() }.context("IAudioClient::GetService")?;
        // SAFETY: initialized client.
        let render_frames = unsafe { output.client.GetBufferSize() }.context("IAudioClient::GetBufferSize")?;
        Ok(Self {
            capture_client: input.client,
            capture,
            render_client: output.client,
            render,
            sample_rate,
            capture_event: input.event,
            render_event: output.event,
            stop: Arc::new(OwnedEvent::new(true)?),
            render_frames,
            render_fill: render_frames,
            render_layout,
            output_mode,
            input_channels,
            output_channels,
            input_name: input.device_name,
            output_name: output.device_name,
            _com: com,
        })
    }

    pub fn stopper(&self) -> Stopper {
        Stopper(Arc::clone(&self.stop))
    }

    pub fn input_name(&self) -> &str {
        &self.input_name
    }

    pub fn output_name(&self) -> &str {
        &self.output_name
    }

    pub fn input_channels(&self) -> u16 {
        self.input_channels
    }

    pub fn output_channels(&self) -> u16 {
        self.output_channels
    }

    /// The output's buffer as Windows sized it (at least what `open` asked for; in exclusive
    /// mode, one period), in frames.
    pub fn output_buffer_frames(&self) -> u32 {
        self.render_frames
    }

    /// Keeps only a period and a little queued in the output (in shared mode), rather than its
    /// whole buffer: about 10 ms less delay, and less margin against a late audio thread.
    pub fn queue_little(&mut self) -> Result<(), Error> {
        if self.render_layout.is_some() {
            return Ok(());
        }
        self.render_fill = little_queue(&self.render_client, self.sample_rate)?.min(self.render_frames);
        Ok(())
    }

    pub fn output_mode(&self) -> &OutputMode {
        &self.output_mode
    }

    /// Runs both streams on the calling thread, at "Pro Audio" priority (MMCSS), until a
    /// `Stopper` stops them or a device fails (unplugged: `Error::DeviceLost`; a microphone
    /// that sends nothing: `DuplexHandler::microphone_silent`, then `Error::NoData`).
    pub fn run(&mut self, handler: &mut impl DuplexHandler) -> Result<(), Error> {
        let _priority = ProAudioPriority::enter();
        let input_channels = usize::from(self.input_channels);
        let output_channels = usize::from(self.output_channels);
        let render_frames = self.render_frames as usize;
        // Sized once: no allocation while running (a microphone packet is far smaller).
        let mut captured: Vec<f32> = Vec::with_capacity(render_frames * input_channels * 4);
        let mut rendered: Vec<f32> = Vec::with_capacity(render_frames * output_channels);
        let mut first_packet = true;
        let mut microphone = CaptureWatch::default();

        prefill_silence(&self.render, self.render_fill)?;
        let started = Instant::now();
        // SAFETY: both clients are initialized and have their event handles, as Start requires.
        unsafe { self.render_client.Start() }.context("IAudioClient::Start")?;
        let _render_started = Started(&self.render_client);
        // SAFETY: as above.
        unsafe { self.capture_client.Start() }.context("IAudioClient::Start")?;
        let _capture_started = Started(&self.capture_client);

        let events = [self.stop.0, self.capture_event.0, self.render_event.0];
        loop {
            // SAFETY: three valid event handles, owned by `self` for the whole call.
            let wait = unsafe { WaitForMultipleObjects(&events, false, NO_DATA_TIMEOUT_MS) };
            if wait == WAIT_TIMEOUT {
                return Err(Error::NoData(format!(
                    "{} and {} exchanged no audio for {} seconds",
                    self.input_name,
                    self.output_name,
                    NO_DATA_TIMEOUT_MS / 1000
                )));
            }
            match wait.0.wrapping_sub(WAIT_OBJECT_0.0) {
                0 => return Ok(()),
                1 => {
                    // The handler never breaks: only the stop event ends the loop.
                    let _ = drain_packets(
                        &self.capture,
                        input_channels,
                        &mut captured,
                        &mut first_packet,
                        |packet, gap| {
                            microphone.packet();
                            handler.captured(packet, started.elapsed(), gap);
                            ControlFlow::Continue(())
                        },
                    )?;
                }
                2 => {
                    // The output keeps waking this thread: the microphone alone going silent
                    // never ends the wait above.
                    if let Some(silent) = microphone.tick(started.elapsed()) {
                        handler.microphone_silent();
                        return Err(Error::NoData(format!(
                            "{} sent no audio for {} seconds",
                            self.input_name,
                            silent.as_secs()
                        )));
                    }
                    let frames = if self.render_layout.is_some() {
                        // Exclusive and event-driven: a whole buffer (one period) each time.
                        self.render_frames
                    } else {
                        // SAFETY: started render client.
                        let padding = unsafe { self.render_client.GetCurrentPadding() }
                            .context("IAudioClient::GetCurrentPadding")?;
                        self.render_fill.saturating_sub(padding)
                    };
                    if frames == 0 {
                        continue;
                    }
                    rendered.clear();
                    rendered.resize(frames as usize * output_channels, 0.0);
                    handler.render(&mut rendered, started.elapsed());
                    write_render(&self.render, frames, &rendered, self.render_layout)?;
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

/// A period of the output and a little, in frames: the least to keep queued in it.
fn little_queue(client: &IAudioClient, sample_rate: u32) -> Result<u32, Error> {
    let mut period = 0i64;
    // SAFETY: valid client; the out-pointer is a local that outlives the call.
    unsafe { client.GetDevicePeriod(Some(&mut period), None) }.context("IAudioClient::GetDevicePeriod")?;
    // In units of 100 ns.
    let queued = Duration::from_nanos(u64::try_from(period).unwrap_or(0) * 100) + QUEUE_MARGIN;
    Ok((queued.as_secs_f64() * f64::from(sample_rate)).ceil() as u32)
}

/// An output alone, in shared mode: each time it wants audio, `Playback::run` asks for it.
/// Opened but not started; not `Send`, like `Capture`.
pub struct Playback {
    client: IAudioClient,
    render: IAudioRenderClient,
    // After the client (see `Duplex`).
    event: OwnedEvent,
    stop: Arc<OwnedEvent>,
    frames: u32,
    channels: u16,
    name: String,
    _com: ComApartment,
}

impl Playback {
    /// Opens the output `output_id` (endpoint ID) at `sample_rate`. `buffer` is how much audio
    /// it keeps queued, as for `Duplex::open`.
    pub fn open(output_id: &str, channels: u16, sample_rate: u32, buffer: Duration) -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let enumerator = enumerator()?;
        let stream = Stream::open(&enumerator, output_id, sample_rate, channels, buffer)?;
        // SAFETY: the client is initialized, so it can hand out its render interface.
        let render = unsafe { stream.client.GetService::<IAudioRenderClient>() }.context("IAudioClient::GetService")?;
        // SAFETY: initialized client.
        let frames = unsafe { stream.client.GetBufferSize() }.context("IAudioClient::GetBufferSize")?;
        Ok(Self {
            client: stream.client,
            render,
            event: stream.event,
            stop: Arc::new(OwnedEvent::new(true)?),
            frames,
            channels,
            name: stream.device_name,
            _com: com,
        })
    }

    pub fn stopper(&self) -> Stopper {
        Stopper(Arc::clone(&self.stop))
    }

    pub fn output_name(&self) -> &str {
        &self.name
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Plays on the calling thread, at "Pro Audio" priority (MMCSS), until a `Stopper` stops
    /// it or the output fails (unplugged: `Error::DeviceLost`). Each time the output wants
    /// audio, `fill` gets the free part of its buffer (interleaved, `channels` per frame, in
    /// silence) and the time since the start.
    pub fn run(&mut self, mut fill: impl FnMut(&mut [f32], Duration)) -> Result<(), Error> {
        let _priority = ProAudioPriority::enter();
        let channels = usize::from(self.channels);
        // Sized once: no allocation while playing.
        let mut rendered: Vec<f32> = Vec::with_capacity(self.frames as usize * channels);
        prefill_silence(&self.render, self.frames)?;
        let started = Instant::now();
        // SAFETY: the client is initialized and has its event handle, as Start requires.
        unsafe { self.client.Start() }.context("IAudioClient::Start")?;
        let _started = Started(&self.client);
        let events = [self.stop.0, self.event.0];
        loop {
            // SAFETY: two valid event handles, owned by `self` for the whole call.
            let wait = unsafe { WaitForMultipleObjects(&events, false, NO_DATA_TIMEOUT_MS) };
            if wait == WAIT_TIMEOUT {
                return Err(Error::NoData(format!(
                    "{} asked for no audio for {} seconds",
                    self.name,
                    NO_DATA_TIMEOUT_MS / 1000
                )));
            }
            match wait.0.wrapping_sub(WAIT_OBJECT_0.0) {
                0 => return Ok(()),
                1 => {
                    // SAFETY: started client.
                    let padding =
                        unsafe { self.client.GetCurrentPadding() }.context("IAudioClient::GetCurrentPadding")?;
                    let frames = self.frames.saturating_sub(padding);
                    if frames == 0 {
                        continue;
                    }
                    rendered.clear();
                    rendered.resize(frames as usize * channels, 0.0);
                    fill(&mut rendered, started.elapsed());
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

/// Fills an output's whole buffer with silence before it starts, so that its first period
/// never runs short.
fn prefill_silence(render: &IAudioRenderClient, frames: u32) -> Result<(), Error> {
    // SAFETY: initialized render client; the whole buffer is free before Start, and is
    // released at once, marked silent (Windows ignores its contents).
    unsafe {
        render.GetBuffer(frames).context("IAudioRenderClient::GetBuffer")?;
        render
            .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
            .context("IAudioRenderClient::ReleaseBuffer")
    }
}

/// Hands `samples` (`frames` frames, interleaved) to the output: as they are (32-bit float,
/// shared mode), or converted to the device's own format (`layout`, exclusive mode). `frames`
/// must be at most the free part of its buffer.
fn write_render(
    render: &IAudioRenderClient,
    frames: u32,
    samples: &[f32],
    layout: Option<SampleLayout>,
) -> Result<(), Error> {
    let count = samples.len();
    // SAFETY: `frames` is at most the free part of the buffer (size − padding; all of it in
    // exclusive mode, where each event frees the whole buffer), and `samples` holds exactly
    // `frames` frames. GetBuffer hands over room for `frames` frames of the stream's format,
    // i.e. `count` samples of 4 bytes (32-bit float, shared mode) or of `layout.bytes()`
    // (exclusive mode), writable and ours until ReleaseBuffer, which then releases exactly
    // them. Byte copies need no alignment.
    unsafe {
        let data = render.GetBuffer(frames).context("IAudioRenderClient::GetBuffer")?;
        match layout {
            None => std::ptr::copy_nonoverlapping(samples.as_ptr().cast::<u8>(), data, count * 4),
            Some(layout) => {
                let out = std::slice::from_raw_parts_mut(data, count * layout.bytes());
                for (slot, &sample) in out.chunks_exact_mut(layout.bytes()).zip(samples) {
                    layout.write(sample, slot);
                }
            }
        }
        render
            .ReleaseBuffer(frames, 0)
            .context("IAudioRenderClient::ReleaseBuffer")
    }
}

/// Wakes a thread up when audio devices come or go (plugged in, unplugged, enabled, disabled),
/// without polling: Windows calls Rigsapp back (`IMMNotificationClient`), and the callback sets
/// an event the thread sleeps on. Changes of the default devices are not reported: Rigsapp
/// stays on the devices it opened (after an unplug, Windows picks another default by itself,
/// which may be a capture card or speakers). Not `Send`, like `Capture`: create it on the
/// thread that waits.
pub struct DeviceWatch {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    changed: Arc<OwnedEvent>,
    // Last: COM is uninitialized after the interfaces above are released.
    _com: ComApartment,
}

impl DeviceWatch {
    pub fn new() -> Result<Self, Error> {
        Self::register(None)
    }

    /// Posts a wake-up to an existing event loop instead of requiring a waiting thread.
    pub fn with_wake(wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, Error> {
        Self::register(Some(wake))
    }

    fn register(wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let enumerator = enumerator()?;
        let changed = Arc::new(OwnedEvent::new(false)?);
        // A Rust object turned into a COM object: `#[implement]` below wrote its vtable and
        // its reference count.
        let client: IMMNotificationClient = Notifier {
            wake,
            changed: Arc::clone(&changed),
        }
        .into();
        // SAFETY: valid enumerator and callback object; it stays registered (and alive: we
        // hold a reference) until `drop` unregisters it.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
            .context("IMMDeviceEnumerator::RegisterEndpointNotificationCallback")?;
        Ok(Self {
            enumerator,
            client,
            changed,
            _com: com,
        })
    }

    /// Wakes the thread that waits, from any other one, as if a device had changed: it can then
    /// see that nobody listens any more.
    pub fn waker(&self) -> Stopper {
        Stopper(Arc::clone(&self.changed))
    }

    /// Blocks until a device comes or goes, then until no other change has come for `quiet`:
    /// plugging in a USB device brings a burst of notifications.
    pub fn wait_settled(&mut self, quiet: Duration) -> Result<(), Error> {
        self.wait(INFINITE)?;
        let quiet_ms = u32::try_from(quiet.as_millis()).unwrap_or(u32::MAX);
        while self.wait(quiet_ms)? {}
        Ok(())
    }

    /// Whether a change came within `timeout_ms`.
    fn wait(&self, timeout_ms: u32) -> Result<bool, Error> {
        wait_for(&self.changed, timeout_ms)
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        // SAFETY: unregisters, once, the callback `new` registered: Windows stops calling it.
        let _ = unsafe { self.enumerator.UnregisterEndpointNotificationCallback(&self.client) };
    }
}

/// What Windows calls when devices change, on threads of its own, at any time: it only sets
/// the event (a callback must return quickly and never wait).
#[implement(IMMNotificationClient)]
struct Notifier {
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    changed: Arc<OwnedEvent>,
}

// Windows calls the notifier from its own threads, so it must be safe to share between
// threads. The macro does not require it: this block makes the compiler check it.
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<Notifier>();
};

impl Notifier {
    fn signal(&self) {
        if let Some(wake) = &self.wake {
            wake();
            return;
        }
        // SAFETY: the event stays open as long as this `Arc` holds it.
        let _ = unsafe { SetEvent(self.changed.0) };
    }
}

// The methods of the COM interface, named as Windows names them.
#[allow(non_snake_case)]
impl IMMNotificationClient_Impl for Notifier_Impl {
    fn OnDeviceStateChanged(&self, _device_id: &PCWSTR, _new_state: DEVICE_STATE) -> windows::core::Result<()> {
        self.signal();
        Ok(())
    }

    fn OnDeviceAdded(&self, _device_id: &PCWSTR) -> windows::core::Result<()> {
        self.signal();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _device_id: &PCWSTR) -> windows::core::Result<()> {
        self.signal();
        Ok(())
    }

    /// Ignored: Rigsapp does not follow the default devices.
    fn OnDefaultDeviceChanged(&self, _flow: EDataFlow, _role: ERole, _device_id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    /// Ignored: frequent, and not needed. A new format for a device in use ends its stream
    /// (`Error::DeviceLost`), and the stream is then reopened.
    fn OnPropertyValueChanged(&self, _device_id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The programs with an audio stream open on one device, and a wake-up each time one more opens
/// one, without polling: Windows calls Rigsapp back (`IAudioSessionNotification`), like
/// `DeviceWatch`. Not `Send`, like `Capture`: create it on the thread that waits.
pub struct SessionWatch {
    manager: IAudioSessionManager2,
    notification: IAudioSessionNotification,
    created: Arc<OwnedEvent>,
    // Last: COM is uninitialized after the interfaces above are released.
    _com: ComApartment,
}

impl SessionWatch {
    pub fn new(device_id: &str) -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let device = device_by_id(&enumerator()?, device_id)?;
        // SAFETY: valid device, no activation parameters.
        let manager =
            unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }.context("IMMDevice::Activate")?;
        // Windows only reports new sessions to a client that has listed them once.
        // SAFETY: valid session manager.
        unsafe { manager.GetSessionEnumerator() }.context("IAudioSessionManager2::GetSessionEnumerator")?;
        let created = Arc::new(OwnedEvent::new(false)?);
        let notification: IAudioSessionNotification = SessionNotifier {
            created: Arc::clone(&created),
        }
        .into();
        // SAFETY: valid manager and callback object; it stays registered (and alive: we hold a
        // reference) until `drop` unregisters it.
        unsafe { manager.RegisterSessionNotification(&notification) }
            .context("IAudioSessionManager2::RegisterSessionNotification")?;
        Ok(Self {
            manager,
            notification,
            created,
            _com: com,
        })
    }

    fn controls(&self) -> Result<Vec<IAudioSessionControl>, Error> {
        // SAFETY: valid session manager.
        let sessions =
            unsafe { self.manager.GetSessionEnumerator() }.context("IAudioSessionManager2::GetSessionEnumerator")?;
        // SAFETY: valid session enumerator.
        let count = unsafe { sessions.GetCount() }.context("IAudioSessionEnumerator::GetCount")?;
        (0..count)
            // SAFETY: valid enumerator, index within its count.
            .map(|index| unsafe { sessions.GetSession(index) }.context("IAudioSessionEnumerator::GetSession"))
            .collect()
    }

    /// The programs with a stream open on the device now (those that ended are left out).
    pub fn sessions(&self) -> Result<Vec<AudioSession>, Error> {
        let mut list = Vec::new();
        for control in self.controls()? {
            // SAFETY: valid session control.
            let state = unsafe { control.GetState() }.context("IAudioSessionControl::GetState")?;
            if state == AudioSessionStateExpired {
                continue;
            }
            // The same session, through its extended interface (`QueryInterface`).
            let control: IAudioSessionControl2 = control.cast().context("IAudioSessionControl2")?;
            // SAFETY: valid session control. A session shared by several processes has no
            // single one: 0.
            let process_id = unsafe { control.GetProcessId() }.unwrap_or(0);
            // SAFETY: as above; S_OK means yes, S_FALSE no.
            let system_sounds = unsafe { control.IsSystemSoundsSession() } == S_OK;
            list.push(AudioSession {
                process_id,
                system_sounds,
                playing: state == AudioSessionStateActive,
            });
        }
        Ok(list)
    }

    /// Blocks until a program opens a stream on the device.
    pub fn wait(&mut self) -> Result<(), Error> {
        wait_for(&self.created, INFINITE)?;
        Ok(())
    }
}

impl Drop for SessionWatch {
    fn drop(&mut self) {
        // SAFETY: unregisters, once, the callback `new` registered: Windows stops calling it.
        let _ = unsafe { self.manager.UnregisterSessionNotification(&self.notification) };
    }
}

/// What Windows calls when a program opens a stream on the device, on a thread of its own: it
/// only sets the event.
#[implement(IAudioSessionNotification)]
struct SessionNotifier {
    created: Arc<OwnedEvent>,
}

// Called from Windows' threads: checked as for `Notifier`.
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<SessionNotifier>();
};

#[allow(non_snake_case)]
impl IAudioSessionNotification_Impl for SessionNotifier_Impl {
    fn OnSessionCreated(
        &self,
        _new_session: windows::core::Ref<'_, IAudioSessionControl>,
    ) -> windows::core::Result<()> {
        // SAFETY: the event stays open as long as this `Arc` holds it.
        let _ = unsafe { SetEvent(self.created.0) };
        Ok(())
    }
}

/// Whether `event` was set within `timeout_ms`.
fn wait_for(event: &OwnedEvent, timeout_ms: u32) -> Result<bool, Error> {
    // SAFETY: the event handle is valid as long as `event` holds it.
    let wait = unsafe { WaitForSingleObject(event.0, timeout_ms) };
    match wait {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(Error::Os {
            call: "WaitForSingleObject",
            code: wait.0 as i32,
            message: "unexpected wait result".to_owned(),
        }),
    }
}

/// 32-bit float at `sample_rate`, `channels` channels: the format Rigsapp always works in.
fn float_format(sample_rate: u32, channels: u16) -> WAVEFORMATEXTENSIBLE {
    let block_align = channels * 4;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: match channels {
            1 => SPEAKER_FRONT_CENTER,
            2 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
            _ => 0,
        },
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

fn device_by_id(enumerator: &IMMDeviceEnumerator, device_id: &str) -> Result<IMMDevice, Error> {
    let id: Vec<u16> = device_id.encode_utf16().chain([0]).collect();
    // SAFETY: `id` is a NUL-terminated UTF-16 string that outlives the call.
    unsafe { enumerator.GetDevice(PCWSTR(id.as_ptr())) }.context("IMMDeviceEnumerator::GetDevice")
}

fn enumerator() -> Result<IMMDeviceEnumerator, Error> {
    // SAFETY: the caller holds a ComApartment, so COM is initialized on this thread;
    // MMDeviceEnumerator is the documented class implementing IMMDeviceEnumerator.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.context("CoCreateInstance(MMDeviceEnumerator)")
}

/// ID of the default device for `role`; `None` when there is none.
fn default_id(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Option<String> {
    // SAFETY: valid enumerator, documented flow and role values; failing has no side effect.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }.ok()?;
    device_id(&device).ok()
}

fn device_id(device: &IMMDevice) -> Result<String, Error> {
    // SAFETY: valid device; GetId hands over a string allocated with CoTaskMemAlloc.
    let raw = unsafe { device.GetId() }.context("IMMDevice::GetId")?;
    take_com_string(raw)
}

/// Name shown in the Windows sound settings, e.g. "Microphone (Yeti Classic)".
fn friendly_name(device: &IMMDevice) -> Result<String, Error> {
    // SAFETY: valid device; read-only access.
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }.context("IMMDevice::OpenPropertyStore")?;
    // SAFETY: valid store and a static, valid property key; the PROPVARIANT returned is ours.
    let mut value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.context("IPropertyStore::GetValue")?;
    // SAFETY: `value` is an initialized PROPVARIANT. The string returned is ours (CoTaskMemAlloc,
    // freed by take_com_string); PropVariantClear then frees what the variant owns, once.
    let text = unsafe {
        let text = PropVariantToStringAlloc(&value).context("PropVariantToStringAlloc");
        let _ = PropVariantClear(&mut value);
        text
    };
    take_com_string(text?)
}

/// Format the audio engine mixes the device in.
fn mix_format(device: &IMMDevice) -> Result<MixFormat, Error> {
    let client = activate_client(device)?;
    // SAFETY: valid client. GetMixFormat hands over a WAVEFORMATEX (possibly extended) allocated
    // with CoTaskMemAlloc: it is copied (unaligned read: the struct is packed), then freed once.
    let format = unsafe {
        let pointer = client.GetMixFormat().context("IAudioClient::GetMixFormat")?;
        let format = pointer.read_unaligned();
        CoTaskMemFree(Some(pointer.cast_const().cast()));
        format
    };
    Ok(MixFormat {
        sample_rate: format.nSamplesPerSec,
        channels: format.nChannels,
    })
}

fn activate_client(device: &IMMDevice) -> Result<IAudioClient, Error> {
    // SAFETY: valid device, no activation parameters.
    unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }.context("IMMDevice::Activate")
}

/// Copies a string handed over by a COM call into a `String`, then frees it.
fn take_com_string(raw: PWSTR) -> Result<String, Error> {
    // SAFETY: `raw` is a valid NUL-terminated UTF-16 string allocated with CoTaskMemAlloc and
    // owned by us: it is read once, then freed exactly once.
    let text = unsafe {
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast_const().cast()));
        text
    };
    text.map_err(|_| Error::Format("Windows returned a device text that is not valid UTF-16".to_owned()))
}

/// Turns a `windows` error into ours, naming the call that failed.
trait Context<T> {
    fn context(self, call: &'static str) -> Result<T, Error>;
}

impl<T> Context<T> for windows::core::Result<T> {
    fn context(self, call: &'static str) -> Result<T, Error> {
        self.map_err(|error| {
            if error.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                Error::DeviceLost
            } else {
                Error::Os {
                    call,
                    code: error.code().0,
                    message: error.message(),
                }
            }
        })
    }
}

/// Keeps COM initialized on the current thread while alive (RAII). Not `Send`: COM must be
/// uninitialized on the thread that initialized it.
struct ComApartment {
    initialized: bool,
    _not_send: PhantomData<*const ()>,
}

impl ComApartment {
    fn enter() -> Result<Self, Error> {
        // SAFETY: the only pointer argument is the reserved one, which must be null.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // The thread already uses another COM mode: COM is usable as is, and not ours to undo.
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self {
                initialized: false,
                _not_send: PhantomData,
            });
        }
        result.ok().context("CoInitializeEx")?;
        Ok(Self {
            initialized: true,
            _not_send: PhantomData,
        })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx of `enter`, on the same thread
            // (the type is not Send).
            unsafe { CoUninitialize() };
        }
    }
}

/// A Win32 event, closed on drop.
struct OwnedEvent(HANDLE);

// SAFETY: an event handle may be waited on, set and closed from any thread; `OwnedEvent` closes
// it exactly once (on drop; it is not Clone).
unsafe impl Send for OwnedEvent {}
// SAFETY: as above: SetEvent and waits are thread-safe kernel calls.
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    /// `manual_reset`: stays set once set (a stop request); otherwise each wait that sees it
    /// set also resets it (a stream's "packet ready").
    fn new(manual_reset: bool) -> Result<Self, Error> {
        // SAFETY: default security, initially unset, unnamed: no pointer arguments.
        let handle = unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) }.context("CreateEventW")?;
        Ok(Self(handle))
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateEventW and is closed exactly once (not Clone).
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Stops the stream when the capture loop ends, whatever the reason.
struct Started<'a>(&'a IAudioClient);

impl Drop for Started<'_> {
    fn drop(&mut self) {
        // SAFETY: valid, started client; stopping has no other effect.
        let _ = unsafe { self.0.Stop() };
    }
}

/// Raises the thread to the "Pro Audio" scheduling class (MMCSS) while alive, so that a busy
/// computer does not starve the audio thread. Best effort: refused, it does nothing.
struct ProAudioPriority(Option<HANDLE>);

impl ProAudioPriority {
    fn enter() -> Self {
        let mut task_index = 0u32;
        // SAFETY: static NUL-terminated task name and a valid out-pointer.
        let handle = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) }.ok();
        Self(handle)
    }
}

impl Drop for ProAudioPriority {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            // SAFETY: the handle came from AvSetMmThreadCharacteristicsW on this thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_programs_with_a_stream_on_a_device() {
        let devices = list_devices().unwrap();
        let Some(output) = devices
            .iter()
            .find(|device| device.direction == Direction::Render && device.default_console)
        else {
            return;
        };
        let watch = SessionWatch::new(&output.id).unwrap();
        let own = std::process::id();
        assert!(
            watch
                .sessions()
                .unwrap()
                .iter()
                .all(|session| session.process_id != own)
        );
        // A stream of this test opened (never started: nothing is heard) makes it one of them.
        let stream = Stream::open(&enumerator().unwrap(), &output.id, 48_000, 2, Duration::from_millis(20)).unwrap();
        let sessions = watch.sessions().unwrap();
        let ours = sessions.iter().find(|session| session.process_id == own);
        assert_eq!(
            ours,
            Some(&AudioSession {
                process_id: own,
                system_sounds: false,
                playing: false,
            }),
            "{sessions:?}"
        );
        drop(stream);
        drop(watch);
    }

    #[test]
    fn a_device_watch_registers_and_waits() {
        let watch = DeviceWatch::new().unwrap();
        // Nothing is plugged in or out during the test: no change within 10 ms.
        assert!(!watch.wait(10).unwrap());
        // Dropping it unregisters the callback.
        drop(watch);
    }
}
