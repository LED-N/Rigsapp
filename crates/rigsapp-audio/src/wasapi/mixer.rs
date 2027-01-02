//! Windows render sessions. A selection refers to one endpoint and one session *instance*.
//! Display labels and process IDs can change or be recycled, so neither is a write target.
//! Copies of an application's output are explicit, bounded and never written to disk.

use super::*;
use crate::SAMPLE_RATE;
use crate::program_level::ProgramLevel;
use rigsapp_core::log;
use rigsapp_core::process_list::{Process, embedding_program, is_embedded_browser, running_processes};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use windows::Win32::Media::Audio::{Endpoints::IAudioMeterInformation, ISimpleAudioVolume};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Key {
    endpoint: String,
    // This Windows string may contain a private path. Never display or serialize it.
    instance: String,
    pid: u32,
}

#[derive(Clone)]
pub struct Channel {
    pub key: Key,
    /// The program the user knows; empty when Windows does not say.
    pub name: String,
    /// Its process: not the one that plays, when Edge plays inside it.
    program: u32,
    /// The processes that process `key.pid` comes from, its parent first.
    parents: Vec<u32>,
    /// Edge plays inside this program.
    pub embedded: bool,
    pub output: String,
    pub system: bool,
    pub active: bool,
    pub volume: u8,
    pub mute: bool,
    pub can_copy: bool,
}

impl Channel {
    pub fn process_id(&self) -> u32 {
        self.key.pid
    }
    /// The process whose file has the program's icon.
    pub fn program_id(&self) -> u32 {
        self.program
    }
    /// Whether a copy of `other`, which takes its children along, has this one's sound too.
    pub fn is_within(&self, other: &Channel) -> bool {
        self.parents.contains(&other.key.pid)
    }
    pub fn output_id(&self) -> &str {
        &self.key.endpoint
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub channels: Vec<Channel>,
    pub outputs: Vec<DeviceInfo>,
}

#[derive(Clone, Copy)]
pub enum Change {
    Volume(u8),
    Mute(bool),
}

fn protected(d: &DeviceInfo) -> bool {
    // The main VB-CABLE is reserved for the processed microphone. CABLE-A/B
    // are intentionally separate destinations.
    let name = d.name.to_ascii_lowercase();
    name.starts_with("cable input") || (d.is_virtual_cable() && !name.starts_with("cable-"))
}

fn family(processes: &[Process]) -> HashSet<u32> {
    let mut ids = HashSet::from([0, std::process::id()]);
    for p in processes
        .iter()
        .filter(|p| p.id == std::process::id() || p.name.to_ascii_lowercase().starts_with("rigsapp"))
    {
        let mut id = p.id;
        // A loopback also includes descendants. Never feed an ancestor of
        // this program (or the voice service) back into its own output.
        for _ in 0..processes.len() {
            let Some(process) = processes.iter().find(|p| p.id == id) else {
                break;
            };
            ids.insert(id);
            if process.parent_id == 0 || process.parent_id == id {
                break;
            }
            id = process.parent_id;
        }
    }
    ids
}

fn parents(processes: &[Process], mut id: u32) -> Vec<u32> {
    let mut parents = Vec::new();
    while let Some(process) = processes.iter().find(|p| p.id == id) {
        id = process.parent_id;
        // A number Windows gave again can close the circle.
        if id == 0 || parents.contains(&id) {
            break;
        }
        parents.push(id);
    }
    parents
}

fn sessions(device: &IMMDevice) -> Result<Vec<IAudioSessionControl2>, Error> {
    // SAFETY: active render endpoint and default activation parameters.
    let manager =
        unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }.context("IMMDevice::Activate")?;
    // SAFETY: manager and enumerator are kept on this COM thread.
    let list = unsafe { manager.GetSessionEnumerator() }.context("GetSessionEnumerator")?;
    // SAFETY: valid enumerator.
    let count = unsafe { list.GetCount() }.context("GetCount")?;
    let mut controls = Vec::new();
    for index in 0..count {
        // SAFETY: index within the count. One application may exit mid-scan.
        if let Ok(c) = unsafe { list.GetSession(index) }.and_then(|c| c.cast::<IAudioSessionControl2>()) {
            controls.push(c);
        }
    }
    Ok(controls)
}

fn key(control: &IAudioSessionControl2, endpoint: &str) -> Result<Key, Error> {
    // SAFETY: valid session. The caller owns the returned COM string.
    let raw = unsafe { control.GetSessionInstanceIdentifier() }.context("GetSessionInstanceIdentifier")?;
    let instance = take_com_string(raw)?;
    // SAFETY: valid session. Shared sound sessions may have no single PID.
    let pid = unsafe { control.GetProcessId() }.unwrap_or(0);
    Ok(Key {
        endpoint: endpoint.into(),
        instance,
        pid,
    })
}

fn channel(
    control: &IAudioSessionControl2,
    d: &DeviceInfo,
    processes: &[Process],
    excluded: &HashSet<u32>,
) -> Option<Channel> {
    let key = key(control, &d.id).ok()?;
    // Windows' own sounds and shared ones say process 0, which is no program.
    let program = processes.iter().find(|p| p.id == key.pid && p.id != 0);
    if key.pid == std::process::id() || program.is_some_and(|p| p.name.to_ascii_lowercase().starts_with("rigsapp")) {
        return None;
    }
    let volume: ISimpleAudioVolume = control.cast().ok()?;
    // SAFETY: COM smart pointers are live and used only on the creating thread.
    let (state, system, gain, mute) = unsafe {
        (
            control.GetState().ok()?,
            control.IsSystemSoundsSession() == S_OK,
            volume.GetMasterVolume().ok()?,
            volume.GetMute().ok()?.as_bool(),
        )
    };
    if state == AudioSessionStateExpired {
        return None;
    }
    let can_copy = !system && program.is_some() && !excluded.contains(&key.pid);
    let embedded = program.is_some_and(|p| is_embedded_browser(&p.name));
    let known = if embedded {
        embedding_program(processes, key.pid)
    } else {
        program
    };
    let name = known.map(|p| p.name.clone()).unwrap_or_default();
    Some(Channel {
        program: known.map_or(key.pid, |p| p.id),
        parents: parents(processes, key.pid),
        embedded,
        key,
        name,
        output: d.name.clone(),
        system,
        active: state == AudioSessionStateActive,
        volume: (gain.clamp(0.0, 1.0) * 100.0).round() as u8,
        mute,
        can_copy,
    })
}

/// Only render sessions. Never open a microphone or start a stream to list the mixer.
pub fn snapshot() -> Result<Snapshot, Error> {
    let _com = ComApartment::enter()?;
    Ok(scan()?.0)
}

/// The mixer, and the Windows session behind each channel. COM is initialized by the caller.
fn scan() -> Result<(Snapshot, HashMap<Key, IAudioSessionControl2>), Error> {
    let e = enumerator()?;
    let processes = running_processes().map_err(|e| Error::Format(e.to_string()))?;
    let excluded = family(&processes);
    let mut result = Snapshot::default();
    let mut live = HashMap::new();
    // SAFETY: valid enumerator and documented filter flags.
    let outputs = unsafe { e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.context("EnumAudioEndpoints")?;
    // SAFETY: valid collection.
    let count = unsafe { outputs.GetCount() }.context("GetCount")?;
    for index in 0..count {
        // SAFETY: item in range. Endpoints may disappear during enumeration.
        let Ok(device) = (unsafe { outputs.Item(index) }) else {
            continue;
        };
        let (Ok(id), Ok(name)) = (device_id(&device), friendly_name(&device)) else {
            continue;
        };
        let d = DeviceInfo::known(Direction::Render, &id, &name);
        if protected(&d) {
            continue;
        }
        if let Ok(controls) = sessions(&device) {
            for control in controls {
                if let Some(found) = channel(&control, &d, &processes, &excluded) {
                    live.insert(found.key.clone(), control);
                    result.channels.push(found);
                }
            }
        }
        result.outputs.push(d);
    }
    result
        .channels
        .sort_by(|a, b| (&a.name, &a.key.endpoint, &a.key.instance).cmp(&(&b.name, &b.key.endpoint, &b.key.instance)));
    result.outputs.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok((result, live))
}

/// How much sound a level is worked out from: long enough to be steady, short enough to follow
/// a beat.
const WINDOW: Duration = Duration::from_millis(60);

/// What one program (and its children) really plays. Samples are measured, then forgotten.
struct OwnSound {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    // Windows signals it: closed after the client is released (fields drop in order).
    _event: OwnedEvent,
    _com: ComApartment,
    samples: Vec<f32>,
    first: bool,
    /// The mean square of each packet of the last `WINDOW`.
    packets: VecDeque<(Instant, f32)>,
}

impl OwnSound {
    fn open(pid: u32) -> Result<Self, Error> {
        let (com, event, client, capture) = program_capture::open_process_sound(pid)?;
        // SAFETY: initialized client with its event set.
        unsafe { client.Start() }.context("Start program level")?;
        Ok(Self {
            capture,
            client,
            _event: event,
            _com: com,
            samples: Vec::new(),
            first: true,
            packets: VecDeque::new(),
        })
    }

    fn level(&mut self) -> Result<f32, Error> {
        let now = Instant::now();
        let packets = &mut self.packets;
        let _ = drain_packets(&self.capture, 2, &mut self.samples, &mut self.first, |packet, _| {
            packets.push_back((now, mean_square(packet)));
            ControlFlow::Continue(())
        })?;
        packets.retain(|(at, _)| now.duration_since(*at) <= WINDOW);
        let sum: f32 = packets.iter().map(|(_, square)| square).sum();
        Ok(loudness(sum / packets.len().max(1) as f32))
    }
}

impl Drop for OwnSound {
    fn drop(&mut self) {
        // SAFETY: started client, not yet released.
        let _ = unsafe { self.client.Stop() };
    }
}

fn mean_square(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32
}

/// The peak of a sine as loud: 1 at full scale. A loud song's real peak hardly moves.
fn loudness(mean_square: f32) -> f32 {
    (2.0 * mean_square).sqrt().min(1.0)
}

/// The level of every channel, between two snapshots.
///
/// Windows' meter of a session is not what the user hears from it. A program that records an
/// output (a clip recorder, a voice chat's echo cancellation) has a session on it too, metered
/// with everyone else's sound; and a program's own volume (Spotify's slider) comes after the
/// meter. So what the program really plays is measured once, and the meter read in its light.
///
/// Stays on the thread that made it (COM).
pub struct Meters {
    live: HashMap<Key, IAudioSessionControl2>,
    /// The programs listened to right now, by process.
    own: HashMap<u32, OwnSound>,
    programs: HashMap<u32, ProgramLevel>,
    /// Those Windows does not let [`Meters::heard`] listen to.
    deaf: HashSet<u32>,
    // Dropped last.
    _com: ComApartment,
}

impl Meters {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            _com: ComApartment::enter()?,
            live: HashMap::new(),
            own: HashMap::new(),
            programs: HashMap::new(),
            deaf: HashSet::new(),
        })
    }

    /// The mixer now. The channels it lists are the ones `level` knows.
    pub fn snapshot(&mut self) -> Result<Snapshot, Error> {
        let scanned = scan();
        if scanned.is_err() {
            self.live.clear();
        }
        let (snapshot, live) = scanned?;
        self.live = live;
        let programs = &mut self.programs;
        self.own.retain(|pid, _| {
            let plays = snapshot.channels.iter().any(|c| c.key.pid == *pid && c.active);
            if !plays && let Some(program) = programs.get_mut(pid) {
                program.interrupted();
            }
            plays
        });
        programs.retain(|pid, _| snapshot.channels.iter().any(|c| c.key.pid == *pid));
        self.deaf
            .retain(|pid| snapshot.channels.iter().any(|c| c.key.pid == *pid));
        Ok(snapshot)
    }

    /// What this channel plays now, from 0 to 1.
    pub fn level(&mut self, channel: &Channel) -> f32 {
        self.source(channel) * f32::from(channel.volume) / 100.0
    }

    /// The same before its volume in the mixer. Its program is listened to for a moment, the first
    /// time it is heard, then left alone ([`ProgramLevel`]).
    pub fn source(&mut self, channel: &Channel) -> f32 {
        let Some(control) = self.live.get(&channel.key) else {
            return 0.0;
        };
        let metered = session_peak(control);
        // A silent session costs nothing.
        if metered == 0.0 || channel.system || channel.key.pid == 0 {
            return metered;
        }
        // Nothing of it can be heard to compare.
        let volume = if channel.mute {
            0.0
        } else {
            f32::from(channel.volume) / 100.0
        };
        if volume == 0.0 {
            return 0.0;
        }
        let (pid, now) = (channel.key.pid, Instant::now());
        let program = self.programs.entry(pid).or_default();
        if !program.listens(now) {
            return program.level(metered);
        }
        if let Entry::Vacant(place) = self.own.entry(pid) {
            // Said in the journal: should a sound go wrong, whether Rigsapp listened is known.
            match OwnSound::open(pid) {
                Ok(own) => {
                    log::line(format_args!("Mixer: listening to {} for a moment.", channel.name));
                    place.insert(own);
                }
                Err(error) => {
                    log::line(format_args!("Mixer: {} cannot be listened to ({error}).", channel.name));
                    program.refused();
                    return program.level(metered);
                }
            }
        }
        let played = match self.own.get_mut(&pid).map(OwnSound::level) {
            // What is captured comes after the volume, the meter before.
            Some(Ok(own)) => program.hear((own / volume).min(1.0), metered, now),
            _ => {
                program.refused();
                program.level(metered)
            }
        };
        if !program.listens(now) {
            self.own.remove(&pid);
            log::line(format_args!("Mixer: {} is left alone.", channel.name));
        }
        played
    }

    /// What is really heard of this channel now, listened to for as long as it plays: its meter
    /// also counts what a voice chat records.
    pub fn heard(&mut self, channel: &Channel) -> f32 {
        let pid = channel.key.pid;
        if pid == 0
            || self
                .live
                .get(&channel.key)
                .is_none_or(|control| session_peak(control) == 0.0)
        {
            return 0.0;
        }
        if self.deaf.contains(&pid) {
            return 0.0;
        }
        if let Entry::Vacant(place) = self.own.entry(pid) {
            match OwnSound::open(pid) {
                Ok(own) => {
                    log::line(format_args!("Mixer: following the voices of {}.", channel.name));
                    place.insert(own);
                }
                Err(error) => {
                    log::line(format_args!("Mixer: {} cannot be listened to ({error}).", channel.name));
                    self.deaf.insert(pid);
                    return 0.0;
                }
            }
        }
        match self.own.get_mut(&pid).map(OwnSound::level) {
            Some(Ok(level)) => level,
            _ => {
                // Its output changed: opened again at the next word.
                self.own.remove(&pid);
                0.0
            }
        }
    }

    /// Its volume in the mixer now, 0 to 100; `None`: it ended.
    pub fn volume(&self, channel: &Channel) -> Option<u8> {
        let volume: ISimpleAudioVolume = self.live.get(&channel.key)?.cast().ok()?;
        // SAFETY: a live session of this thread.
        let gain = unsafe { volume.GetMasterVolume() }.ok()?;
        Some((gain.clamp(0.0, 1.0) * 100.0).round() as u8)
    }

    pub fn set_volume(&self, channel: &Channel, volume: u8) -> bool {
        let gain = f32::from(volume.min(100)) / 100.0;
        self.live
            .get(&channel.key)
            .and_then(|control| control.cast::<ISimpleAudioVolume>().ok())
            // SAFETY: finite scalar in [0, 1], no event context, a live session of this thread.
            .is_some_and(|volume| unsafe { volume.SetMasterVolume(gain, std::ptr::null()) }.is_ok())
    }

    /// Nobody looks at the levels any more: no capture stays open.
    pub fn rest(&mut self) {
        for (pid, _) in self.own.drain() {
            if let Some(program) = self.programs.get_mut(&pid) {
                program.interrupted();
            }
        }
    }
}

fn session_peak(control: &IAudioSessionControl2) -> f32 {
    control
        .cast::<IAudioMeterInformation>()
        // SAFETY: the meter belongs to this session, which its COM pointer keeps alive.
        .and_then(|meter| unsafe { meter.GetPeakValue() })
        .unwrap_or(0.0)
        .clamp(0.0, 1.0)
}

/// Re-resolve the exact session instance, even after a device replug or a process restart.
pub fn change(wanted: &Key, change: Change) -> Result<(), Error> {
    let _com = ComApartment::enter()?;
    let device = device_by_id(&enumerator()?, &wanted.endpoint)?;
    if protected(&DeviceInfo::known(
        Direction::Render,
        &wanted.endpoint,
        &friendly_name(&device)?,
    )) {
        return Err(Error::Format("Voice endpoint reserved".into()));
    }
    for c in sessions(&device)? {
        if key(&c, &wanted.endpoint).as_ref().ok() != Some(wanted) {
            continue;
        }
        let v: ISimpleAudioVolume = c.cast().context("ISimpleAudioVolume")?;
        // SAFETY: finite scalar in [0,1], default (null) event context, active session.
        return unsafe {
            match change {
                Change::Volume(gain) => v.SetMasterVolume(f32::from(gain.min(100)) / 100.0, std::ptr::null()),
                Change::Mute(mute) => v.SetMute(mute, std::ptr::null()),
            }
        }
        .context("ISimpleAudioVolume");
    }
    Err(Error::DeviceLost)
}

impl Snapshot {
    pub fn can_copy(&self, source: &Key, destination: &str) -> bool {
        source.pid != 0
            && source.endpoint != destination
            && self
                .outputs
                .iter()
                .any(|d| d.direction == Direction::Render && d.id == destination && !protected(d))
            && self.channels.iter().any(|c| &c.key == source && c.can_copy)
            && !self
                .channels
                .iter()
                .any(|c| c.key.pid == source.pid && c.key.endpoint == destination && c.active)
    }
}

// Stereo interleaved floats, small initial headroom to absorb independent clock jitter.
const LIMIT: usize = SAMPLE_RATE as usize * 2 * 120 / 1000;
const START: usize = SAMPLE_RATE as usize * 2 * 20 / 1000;

struct Queue(VecDeque<f32>);
impl Queue {
    fn new() -> Self {
        Self(VecDeque::with_capacity(LIMIT))
    }
    fn push(&mut self, packet: &[f32], gap: bool) {
        if gap {
            self.0.clear();
        }
        if self.0.is_empty() {
            self.0.resize(START, 0.0)
        }
        let keep = &packet[packet.len().saturating_sub(LIMIT)..];
        let discard = (self.0.len() + keep.len()).saturating_sub(LIMIT);
        self.0.drain(..discard);
        self.0.extend(keep.iter().copied());
    }
    fn render(&mut self, buffer: &mut [f32]) {
        let available = self.0.len().min(buffer.len());
        for (out, sample) in buffer.iter_mut().zip(self.0.drain(..available)) {
            *out = sample
        }
        buffer[available..].fill(0.0);
    }
}

struct ProcessExit(HANDLE);
impl Drop for ProcessExit {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the one successful OpenProcess handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// How much louder or quieter than what is captured the copy plays. Set by another thread.
#[derive(Clone)]
struct Gain(Arc<AtomicU32>);
impl Gain {
    fn new() -> Self {
        Self(Arc::new(AtomicU32::new(1.0_f32.to_bits())))
    }
    fn set(&self, gain: f32) {
        self.0.store(gain.to_bits(), Ordering::Relaxed);
    }
    /// From `now` to what was set, evenly over this buffer: no click.
    fn apply(&self, now: &mut f32, buffer: &mut [f32]) {
        let wanted = f32::from_bits(self.0.load(Ordering::Relaxed));
        let step = (wanted - *now) / (buffer.len() / 2).max(1) as f32;
        for frame in buffer.chunks_exact_mut(2) {
            *now += step;
            for sample in frame {
                *sample = (*sample * *now).clamp(-1.0, 1.0);
            }
        }
        *now = wanted;
    }
}

/// A cancellable copy. Drop it to stop. The original Windows route stays intact.
pub struct CopyStream {
    gain: Gain,
    stop: Stopper,
    worker: Option<std::thread::JoinHandle<Result<(), Error>>>,
}

impl CopyStream {
    pub fn start(source: Key, destination: String) -> Result<Self, Error> {
        let stop = Stopper(Arc::new(OwnedEvent::new(true)?));
        let end = stop.clone();
        let gain = Gain::new();
        let played = gain.clone();
        let worker = std::thread::Builder::new()
            .name("application audio copy".into())
            .spawn(move || copy_loop(&source, &destination, &end, &played))
            .map_err(|e| Error::Format(e.to_string()))?;
        Ok(Self {
            gain,
            stop,
            worker: Some(worker),
        })
    }
    /// How loud the copy is, 0 to 100, while the program itself is at `own`: what is captured
    /// has already been through the program's volume.
    pub fn set_volume(&self, volume: u8, own: u8) {
        // At 0 nothing is captured: said again once it is heard.
        if own > 0 {
            self.gain.set(f32::from(volume.min(100)) / f32::from(own));
        }
    }
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(|t| t.is_finished())
    }
    pub fn stop(mut self) -> Result<(), Error> {
        self.stop.stop();
        self.worker
            .take()
            .expect("stop consumes the stream")
            .join()
            .map_err(|_| Error::Format("Audio worker failed".into()))?
    }
}

impl Drop for CopyStream {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

fn copy_loop(source: &Key, destination: &str, stop: &Stopper, gain: &Gain) -> Result<(), Error> {
    // SAFETY: a synchronization-only handle keeps the selected process identity
    // alive throughout validation and capture. No process memory is accessed.
    let process = ProcessExit(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, source.pid) }.context("OpenProcess")?);
    if !snapshot()?.can_copy(source, destination) {
        return Err(Error::Format("Select a different, available application output".into()));
    }
    let (_com, event, client, capture) = program_capture::open_process_sound(source.pid)?;
    if wait_for(&stop.0, 0)? {
        return Ok(());
    }
    let output = Playback::open(destination, 2, SAMPLE_RATE, Duration::from_millis(30))?;
    let mut input = Vec::with_capacity(LIMIT);
    let mut rendered = vec![0.0; output.frames as usize * 2];
    let mut queue = Queue::new();
    let mut first = true;
    let mut played = 1.0;
    let _priority = ProAudioPriority::enter();
    prefill_silence(&output.render, output.frames)?;
    // SAFETY: initialized clients and associated events, live until stopped.
    unsafe { client.Start() }.context("Start process loopback")?;
    let _capturing = Started(&client);
    // SAFETY: output initialized, prefilled and event registered.
    unsafe { output.client.Start() }.context("Start audio copy")?;
    let _playing = Started(&output.client);
    let events = [stop.0.0, process.0, event.0, output.event.0];
    loop {
        // SAFETY: all four handles remain live until this function returns.
        let wait = unsafe { WaitForMultipleObjects(&events, false, NO_DATA_TIMEOUT_MS) };
        match wait.0.wrapping_sub(WAIT_OBJECT_0.0) {
            0 | 1 => return Ok(()),
            2 => {
                let _ = drain_packets(&capture, 2, &mut input, &mut first, |packet, gap| {
                    queue.push(packet, gap);
                    ControlFlow::Continue(())
                })?;
            }
            3 => {
                // SAFETY: started render client.
                let pending = unsafe { output.client.GetCurrentPadding() }.context("GetCurrentPadding")?;
                let frames = output.frames.saturating_sub(pending);
                if frames > 0 {
                    let data = &mut rendered[..frames as usize * 2];
                    queue.render(data);
                    gain.apply(&mut played, data);
                    write_render(&output.render, frames, data, None)?;
                }
            }
            _ => return Err(Error::NoData("Application audio copy stopped".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_fifo_keeps_stereo_alignment_and_clears_stale_sound() {
        let mut q = Queue::new();
        q.push(&[0.3, -0.25], false);
        q.render(&mut vec![1.0; START]);
        let mut buf = [1.0; 4];
        q.render(&mut buf);
        assert_eq!(buf, [0.3, -0.25, 0.0, 0.0]);
        q.push(&vec![1.0; LIMIT * 2], false);
        q.push(&[0.0, -0.5], false);
        assert_eq!(q.0.len(), LIMIT);
        assert_eq!(q.0.back(), Some(&-0.5));
        q.push(&[0.4, 0.3], true);
        assert_eq!(q.0.len(), START + 2);
        assert_eq!(q.0.front(), Some(&0.0));
    }
    #[test]
    fn a_copy_has_its_own_volume_without_a_click_nor_going_over() {
        let gain = Gain::new();
        gain.set(2.0);
        let (mut now, mut buffer) = (1.0, [0.4; 8]);
        gain.apply(&mut now, &mut buffer);
        assert_eq!(now, 2.0);
        assert!(buffer.windows(2).all(|pair| pair[0] <= pair[1]) && (buffer[7] - 0.8).abs() < 1e-5);
        gain.apply(&mut now, &mut buffer);
        assert_eq!(buffer[7], 1.0);
    }
    #[test]
    fn loudness_is_the_peak_of_a_sine() {
        let sine: Vec<f32> = (0..480)
            .map(|i| 0.5 * (i as f32 * std::f32::consts::TAU / 48.0).sin())
            .collect();
        assert!((loudness(mean_square(&sine)) - 0.5).abs() < 1e-3);
        assert_eq!(loudness(mean_square(&[])), 0.0);
        assert_eq!(loudness(mean_square(&[1.0, -1.0])), 1.0);
    }
    #[test]
    fn blocks_voice_cable_and_feedback() {
        let players = vec![
            Process {
                id: 5,
                parent_id: 7,
                name: "Rigsapp.exe".into(),
            },
            Process {
                id: 7,
                parent_id: 1,
                name: "launcher.exe".into(),
            },
        ];
        assert!(family(&players).contains(&7));
        let renamed = Process {
            id: std::process::id(),
            parent_id: 7,
            name: "studio.exe".into(),
        };
        assert!(family(&[renamed, players[1].clone()]).contains(&7));
        let mut s = Snapshot::default();
        for (name, id) in [
            ("Headphones", "a"),
            ("CABLE Input (VB-Audio Virtual Cable)", "b"),
            ("CABLE-A Input", "c"),
        ] {
            s.outputs.push(DeviceInfo::known(Direction::Render, id, name));
        }
        let source = Key {
            instance: "one".into(),
            endpoint: "a".into(),
            pid: 55,
        };
        let c = Channel {
            key: source.clone(),
            name: "music".into(),
            program: 55,
            parents: Vec::new(),
            embedded: false,
            output: "Headphones".into(),
            system: false,
            active: true,
            volume: 50,
            mute: false,
            can_copy: true,
        };
        s.channels.push(c.clone());
        assert!(!s.can_copy(&source, "b"));
        assert!(!s.can_copy(&source, "a"));
        assert!(s.can_copy(&source, "c"));
        assert!(!s.can_copy(
            &Key {
                instance: "two".into(),
                ..source.clone()
            },
            "c"
        ));
        s.channels.push(Channel {
            key: Key {
                endpoint: "c".into(),
                ..source.clone()
            },
            ..c
        });
        assert!(!s.can_copy(&source, "c"));
    }
}
