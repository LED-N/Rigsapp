//! The equalizer of the headphones (or any output), whatever their brand, made by Rigsapp on
//! the PC: nothing is installed in Windows' audio engine.
//!
//! Windows lets no program change what others play without a module of its own in that engine.
//! So the sound takes a detour: Windows plays into another output (`through`), Rigsapp listens to
//! that one ("loopback"), and plays it equalized in the headphones. That output is muted meanwhile:
//! speakers plugged into it stay silent. Most drivers still let its sound be heard by Rigsapp then;
//! it is checked each time an output is used first, and one that does not is left playing. It costs a delay ([`DELAY_MS`]): fine for music and films, not in a game, and
//! the user is told so. Voice chat programs that follow Windows' output for calls stay out of it:
//! that choice is left as it is.
//!
//! What must hold ([`Detour`]): Windows' output is given back when the equalizer stops, when
//! either device goes away, and is never taken back from a user who chooses another; the volume
//! keys, which act on the detour, move the headphones; its own volume is given back too, after a
//! crash by whoever starts next ([`EqualizerEvent::Muted`]).

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::device::find_again;
use crate::dsp::biquad::{Biquad, BiquadKind};
use crate::live::{DriftBuffer, LOW_DELAY_TARGET_MS};
use crate::{DeviceInfo, Direction, Error, SAMPLE_RATE, Volume};

/// What the detour costs, about: a period of the first output, the buffer between the two
/// clocks, and what the headphones keep queued. Calculated, to be measured.
pub const DELAY_MS: u32 = 40;

/// Centre of each band, in Hz.
pub const FREQUENCIES: [u16; BANDS] = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16_000];
pub const BANDS: usize = 10;
/// The furthest a band goes, up or down, in dB.
pub const MOST_DB: i8 = 12;
/// Wide enough that the line between two bands has no wave in it; each then spills over its
/// neighbours, which [`Curve::through`] makes up for.
const Q: f32 = 1.0;
/// The first and the last band also carry what is beyond them: shelves, whose slope is halfway
/// to the next band, with this Q.
const LOWEST: f32 = 45.0;
const HIGHEST: f32 = 11_300.0;
const SHELF_Q: f32 = 0.707;
/// The furthest a filter goes to bring its band where it was set, in dB.
const FURTHEST_DB: f32 = 18.0;
/// A new level is reached over this many samples (10 ms), without a click.
const RAMP: f32 = 480.0;

/// The gain of each band, in dB.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bands(pub [i8; BANDS]);

impl Bands {
    /// Every band within ±[`MOST_DB`].
    pub fn clamped(self) -> Self {
        Self(self.0.map(|gain| gain.clamp(-MOST_DB, MOST_DB)))
    }

    /// What all the bands do together.
    pub fn curve(self) -> Curve {
        Curve::through(self.0.map(f32::from))
    }
}

/// Ten filters whose sum goes through the gain of every band.
pub struct Curve([Biquad; BANDS]);

impl Curve {
    fn of(gains: [f32; BANDS]) -> Self {
        Self(std::array::from_fn(|band| {
            let (kind, frequency, q) = match band {
                0 => (BiquadKind::LowShelf, LOWEST, SHELF_Q),
                band if band == BANDS - 1 => (BiquadKind::HighShelf, HIGHEST, SHELF_Q),
                band => (BiquadKind::Peak, f32::from(FREQUENCIES[band]), Q),
            };
            Biquad::new(kind, SAMPLE_RATE as f32, frequency, q, gains[band])
        }))
    }

    /// Each filter is moved by what is missing at its band, a few times over. Bands set as far
    /// apart as they go, one up and the next down, stay a few dB short of it.
    fn through(wanted: [f32; BANDS]) -> Self {
        let mut gains = wanted;
        let mut curve = Self::of(gains);
        for _ in 0..12 {
            for band in 0..BANDS {
                let missing = wanted[band] - curve.at_db(f32::from(FREQUENCIES[band]));
                gains[band] = (gains[band] + 0.8 * missing).clamp(-FURTHEST_DB, FURTHEST_DB);
            }
            curve = Self::of(gains);
        }
        curve
    }

    /// What it does at `frequency`, in dB.
    pub fn at_db(&self, frequency: f32) -> f32 {
        let total: f64 = self
            .0
            .iter()
            .map(|filter| filter.magnitude_db(frequency, SAMPLE_RATE as f32))
            .sum();
        total as f32
    }

    /// How much everything is lowered so that the bands raised never saturate: the top of the
    /// curve comes back to 0 dB.
    pub fn headroom_db(&self) -> f32 {
        // Twelve points an octave, from 20 Hz to 20 kHz.
        (0..=120)
            .map(|step| self.at_db(20.0 * 2f32.powf(step as f32 / 12.0)))
            .fold(0.0, f32::max)
    }
}

/// The ten bands on two channels.
struct Shaper {
    channels: [[Biquad; BANDS]; 2],
    /// Flat, nothing is computed.
    flat: bool,
    gain: f32,
    target: f32,
}

impl Shaper {
    fn new(bands: Bands) -> Self {
        let curve = bands.curve();
        let gain = 10f32.powf(-curve.headroom_db() / 20.0);
        Self {
            channels: [curve.0.clone(), curve.0],
            flat: bands == Bands::default(),
            gain,
            target: gain,
        }
    }

    fn set(&mut self, new: &Shaper) {
        for (channel, shaped) in self.channels.iter_mut().zip(&new.channels) {
            for (filter, shape) in channel.iter_mut().zip(shaped) {
                filter.take_shape(shape);
            }
        }
        self.flat = new.flat;
        self.target = new.target;
    }

    /// `block`: left and right, interleaved.
    fn process(&mut self, block: &mut [f32]) {
        let channels = self.channels.iter_mut().filter(|_| !self.flat);
        for (side, filters) in channels.enumerate() {
            for filter in filters {
                for sample in block.iter_mut().skip(side).step_by(2) {
                    *sample = filter.process_sample(*sample);
                }
                filter.flush();
            }
        }
        for frame in block.chunks_exact_mut(2) {
            self.gain += (self.target - self.gain).clamp(-1.0 / RAMP, 1.0 / RAMP);
            for sample in frame {
                *sample = (*sample * self.gain).clamp(-1.0, 1.0);
            }
        }
    }
}

/// New bands for a running [`EqualizerEngine`], computed outside its thread.
pub struct NewShape(Shaper);

impl NewShape {
    pub fn new(bands: Bands) -> Self {
        Self(Shaper::new(bands))
    }
}

/// From what the first output plays to what the headphones play. No allocation, no lock: it runs
/// on the audio thread.
pub struct EqualizerEngine {
    shaper: Shaper,
    /// One for each side: told the same things, they move alike.
    buffers: [DriftBuffer; 2],
    work: Vec<f32>,
}

/// The largest packet handled at once.
const CHUNK: usize = 480;

impl EqualizerEngine {
    pub fn new(bands: Bands) -> Self {
        Self {
            shaper: Shaper::new(bands),
            buffers: std::array::from_fn(|_| DriftBuffer::new(LOW_DELAY_TARGET_MS)),
            work: vec![0.0; 2 * CHUNK],
        }
    }

    /// Nothing `new` holds is on the heap: dropping it here frees nothing.
    pub fn set(&mut self, new: &NewShape) {
        self.shaper.set(&new.0);
    }

    /// The headphones start again after a silence: nothing from before is played.
    pub fn restart(&mut self) {
        for buffer in &mut self.buffers {
            buffer.restart();
        }
    }

    /// `samples`: left and right, interleaved; `now`: seconds since the streams started.
    pub fn captured(&mut self, samples: &[f32], now: f64) {
        for packet in samples.chunks(2 * CHUNK) {
            let work = &mut self.work[..packet.len()];
            work.copy_from_slice(packet);
            self.shaper.process(work);
            for (side, buffer) in self.buffers.iter_mut().enumerate() {
                for frame in work.chunks_exact(2) {
                    buffer.push(&frame[side..=side]);
                }
            }
        }
        for buffer in &mut self.buffers {
            buffer.captured_at(now, samples.len() / 2);
        }
    }

    pub fn render(&mut self, out: &mut [f32], now: f64) {
        for (side, buffer) in self.buffers.iter_mut().enumerate() {
            // The whole request at once: the buffer's control counts requests.
            buffer.pull_into(out, 2, side..side + 1, now);
        }
    }
}

/// Whether nobody would hear `samples`.
pub(crate) fn is_silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.abs() < 1e-6)
}

/// The headphones stop playing after this long without a sound.
pub(crate) fn quiet_for_long(last_sound: Duration, now: Duration) -> bool {
    now.saturating_sub(last_sound) > Duration::from_secs(8)
}

/// Which of the two outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Headphones,
    Through,
}

/// What wakes the equalizer's thread.
pub(crate) enum Wake {
    Stop,
    Bands(Bands),
    /// A device came or went.
    Devices,
    /// Windows plays into another output by default.
    Default,
    Volume(Side),
    /// The relay numbered so ended by itself, and why.
    Ended(u64, Error),
}

/// Where Windows' sound goes while an [`Equalizer`] plays, by the endpoint IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rerouted {
    /// What Windows calls its default output.
    pub through: String,
    /// What the user hears.
    pub headphones: String,
}

/// What the user of an [`Equalizer`] is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EqualizerEvent {
    /// `alone`: the output the sound goes through is kept silent. Otherwise what is plugged into
    /// it plays along with the headphones.
    Playing {
        alone: bool,
    },
    /// The output with this ID is about to be muted; what it was before. To be remembered until
    /// `Unmuted`: a program that is killed cannot give it back.
    Muted(String, Volume),
    Unmuted,
    /// One of the two outputs is unplugged (its name): it starts again when it is back.
    Waiting(String),
    /// The user chose another output in Windows: the equalizer stopped, and stays so.
    Left,
    /// It cannot play for now, and why.
    Failed(String),
}

/// What the detour needs of Windows: another one in the tests.
pub(crate) trait Outputs {
    /// Runs until dropped.
    type Relay;
    fn devices(&mut self) -> Result<Vec<DeviceInfo>, Error>;
    fn default(&mut self) -> Option<String>;
    fn set_default(&mut self, id: &str) -> Result<(), Error>;
    fn volume(&mut self, id: &str) -> Result<Volume, Error>;
    fn set_volume(&mut self, id: &str, volume: Volume) -> Result<(), Error>;
    /// Whether what plays in `id`, muted now, can still be listened to.
    fn heard_muted(&mut self, id: &str) -> bool;
    /// Lets the programs that play follow Windows to its new output.
    fn let_them_move(&mut self);
    /// Says when it ends by itself, with `number`.
    fn relay(&mut self, from: &str, to: &str, bands: Bands, number: u64) -> Result<Self::Relay, Error>;
    fn change(&mut self, relay: &Self::Relay, bands: Bands);
}

struct Running<R> {
    relay: R,
    number: u64,
    /// The volume of the detour's output before.
    before: Option<Volume>,
    /// The detour's output stays muted.
    alone: bool,
    /// When the mute key last moved the headphones.
    key: Option<Instant>,
    /// The volume of each, as last read or set: what differs was changed by someone else.
    headphones: Option<Volume>,
    through: Option<Volume>,
}

/// Sends Windows' sound through the equalizer, and gives it back.
pub(crate) struct Detour<O: Outputs, F: FnMut(EqualizerEvent)> {
    outputs: O,
    headphones: DeviceInfo,
    through: DeviceInfo,
    bands: Bands,
    report: F,
    running: Option<Running<O::Relay>>,
    starts: u64,
    /// The user has just asked for it: whatever Windows plays into changes.
    by_user: bool,
    /// Where Windows plays while the headphones are away.
    stand_in: Option<String>,
    /// The output last tried muted, and whether it was still heard.
    tried: Option<(String, bool)>,
    /// What the detour's output was before it was muted, when that could not be given back yet:
    /// the program was killed, or the output unplugged.
    pub(crate) left: Option<Volume>,
}

impl<O: Outputs, F: FnMut(EqualizerEvent)> Detour<O, F> {
    pub(crate) fn new(
        outputs: O,
        headphones: DeviceInfo,
        through: DeviceInfo,
        bands: Bands,
        by_user: bool,
        report: F,
    ) -> Self {
        Self {
            outputs,
            headphones,
            through,
            bands,
            report,
            running: None,
            starts: 0,
            by_user,
            stand_in: None,
            tried: None,
            left: None,
        }
    }

    /// Starts, if both outputs are there. `false`: it is over.
    pub(crate) fn follow(&mut self) -> bool {
        if self.running.is_some() {
            return true;
        }
        let event = match self.start() {
            Ok(event) => event,
            Err(error) => {
                self.give_back();
                EqualizerEvent::Failed(error.to_string())
            }
        };
        let goes_on = event != EqualizerEvent::Left;
        if !goes_on {
            let left = self.left.take();
            self.unmute(left);
        }
        (self.report)(event);
        goes_on
    }

    fn start(&mut self) -> Result<EqualizerEvent, Error> {
        let devices = self.outputs.devices()?;
        let Some(headphones) = find_again(&devices, &self.headphones).cloned() else {
            self.give_back();
            return Ok(EqualizerEvent::Waiting(self.headphones.name.clone()));
        };
        self.headphones = headphones;
        let Some(through) = find_again(&devices, &self.through).cloned() else {
            self.give_back();
            return Ok(EqualizerEvent::Waiting(self.through.name.clone()));
        };
        self.through = through;
        let default = self.outputs.default();
        let ours = [
            Some(&self.headphones.id),
            Some(&self.through.id),
            self.stand_in.as_ref(),
        ];
        if !self.by_user && default.is_some() && !ours.contains(&default.as_ref()) {
            return Ok(EqualizerEvent::Left);
        }
        self.starts += 1;
        // The relay first: if it fails, nothing changed in Windows.
        let relay = self
            .outputs
            .relay(&self.through.id, &self.headphones.id, self.bands, self.starts)?;
        // Still muted since last time, what it is now is not what the user had.
        let before = self.left.take().or_else(|| self.outputs.volume(&self.through.id).ok());
        let headphones = self.outputs.volume(&self.headphones.id).ok();
        self.running = Some(Running {
            relay,
            number: self.starts,
            before,
            alone: false,
            key: None,
            headphones,
            through: before,
        });
        let alone = before.is_some_and(|before| self.silence(before));
        // The volume keys start from what the user hears.
        if let Some(volume) = headphones.or(before) {
            self.copy_volume(volume, Side::Through);
        }
        if let Err(error) = self.outputs.set_default(&self.through.id) {
            self.end();
            return Err(error);
        }
        self.by_user = false;
        self.stand_in = None;
        Ok(EqualizerEvent::Playing { alone })
    }

    /// Mutes the detour's output, before Windows plays into it. `false`: muted, nothing of it
    /// would be heard anywhere, so it is not.
    fn silence(&mut self, before: Volume) -> bool {
        let id = self.through.id.clone();
        (self.report)(EqualizerEvent::Muted(id.clone(), before));
        let muted = Volume { muted: true, ..before };
        let alone = self.outputs.set_volume(&id, muted).is_ok()
            && match &self.tried {
                Some((tried, heard)) if *tried == id => *heard,
                _ => {
                    let heard = self.outputs.heard_muted(&id);
                    self.tried = Some((id, heard));
                    heard
                }
            };
        if let Some(running) = &mut self.running {
            running.alone = alone;
        }
        alone
    }

    /// Sets the volume of `side`, and keeps what it became: some devices only take steps.
    fn copy_volume(&mut self, mut volume: Volume, side: Side) {
        if side == Side::Through && self.running.as_ref().is_some_and(|running| running.alone) {
            volume.muted = true;
        }
        let id = match side {
            Side::Headphones => &self.headphones.id,
            Side::Through => &self.through.id,
        };
        let became = match self.outputs.set_volume(id, volume) {
            Ok(()) => self.outputs.volume(id).ok(),
            Err(_) => return,
        };
        if let Some(running) = &mut self.running {
            match side {
                Side::Headphones => running.headphones = became,
                Side::Through => running.through = became,
            }
        }
    }

    fn volume_changed(&mut self, side: Side) {
        let Some(running) = &mut self.running else { return };
        let (id, known, other) = match side {
            Side::Headphones => (&self.headphones.id, &mut running.headphones, Side::Through),
            Side::Through => (&self.through.id, &mut running.through, Side::Headphones),
        };
        let Ok(volume) = self.outputs.volume(id) else { return };
        if *known == Some(volume) {
            return;
        }
        let level_moved = known.is_none_or(|known| known.level != volume.level);
        *known = Some(volume);
        if side == Side::Headphones || !running.alone {
            self.copy_volume(volume, other);
            return;
        }
        // Always muted, it is unmuted by the mute key, whichever way the user meant it, and by
        // the volume keys, which may say so just before they move the level.
        let was_muted = running.headphones.is_some_and(|headphones| headphones.muted);
        let just_now = running.key.is_some_and(|key| key.elapsed() < SAME_KEY);
        let muted = if level_moved {
            volume.muted && was_muted && !just_now
        } else {
            !was_muted
        };
        running.key = (!level_moved).then(Instant::now);
        self.copy_volume(Volume { muted, ..volume }, Side::Headphones);
        if !volume.muted {
            self.copy_volume(volume, Side::Through);
        }
    }

    /// Ends the relay, and gives its volume back to the detour's output.
    fn end(&mut self) {
        if let Some(running) = self.running.take() {
            drop(running.relay);
            self.unmute(running.before);
        }
    }

    fn unmute(&mut self, before: Option<Volume>) {
        let Some(before) = before else { return };
        if self.outputs.set_volume(&self.through.id, before).is_ok() {
            (self.report)(EqualizerEvent::Unmuted);
        } else {
            // Unplugged: when it is back.
            self.left = Some(before);
        }
    }

    /// Windows plays into the headphones again, unless the user already chose something else.
    /// Without headphones, into an output that can be heard: left on the detour, nothing would.
    fn give_back(&mut self) {
        // Its volume last: speakers would play what is still on its way to the headphones.
        let ended = self.running.take().map(|running| (running.before, running.alone));
        let moved = self.give_output_back(ended.is_some());
        let (before, silent) = ended.unwrap_or_else(|| (self.left.take(), true));
        if moved && silent && before.is_some() {
            self.outputs.let_them_move();
        }
        self.unmute(before);
    }

    /// Whether Windows' output changed.
    fn give_output_back(&mut self, was_running: bool) -> bool {
        let devices = self.outputs.devices().unwrap_or_default();
        let there = |id: &str| devices.iter().any(|device| device.id == id);
        let on_detour = self.outputs.default().as_deref() == Some(self.through.id.as_str());
        // The detour unplugged: Windows went to another output by itself.
        if !on_detour && !(was_running && !there(&self.through.id)) {
            return false;
        }
        if there(&self.headphones.id) {
            return self.outputs.set_default(&self.headphones.id).is_ok();
        }
        if let Some(other) = detours(&devices, &self.through.id).last()
            && self.outputs.set_default(&other.id).is_ok()
        {
            self.stand_in = Some(other.id.clone());
            return true;
        }
        false
    }

    /// `false`: it is over.
    pub(crate) fn wake(&mut self, wake: Wake) -> bool {
        match wake {
            Wake::Stop => {
                self.give_back();
                return false;
            }
            Wake::Bands(bands) => {
                self.bands = bands;
                if let Some(running) = &self.running {
                    self.outputs.change(&running.relay, bands);
                }
            }
            Wake::Devices => return self.follow(),
            Wake::Volume(side) => self.volume_changed(side),
            Wake::Default => {
                if self.running.is_none() || self.outputs.default().as_deref() == Some(self.through.id.as_str()) {
                    return true;
                }
                // Unplugged, Windows leaves it by itself: that is not the user's choice.
                let there = self
                    .outputs
                    .devices()
                    .is_ok_and(|devices| devices.iter().any(|device| device.id == self.through.id));
                if there {
                    self.outputs.let_them_move();
                    self.end();
                    (self.report)(EqualizerEvent::Left);
                    return false;
                }
            }
            Wake::Ended(number, error) => {
                if self.running.as_ref().is_none_or(|running| running.number != number) {
                    return true;
                }
                self.give_back();
                // A device gone, or only another format: tried once more, then at the next change
                // of the devices.
                if matches!(error, Error::DeviceLost) {
                    return self.follow();
                } else {
                    (self.report)(EqualizerEvent::Failed(error.to_string()));
                }
            }
        }
        true
    }
}

/// A volume key says it unmutes, then that it moves the level, within this.
const SAME_KEY: Duration = Duration::from_millis(300);

/// The outputs that sound programs add to Windows (Sonar, Voicemeeter, NVIDIA Broadcast...) play
/// again in the headphones what they are given. Through one of them, everything would be heard
/// twice, a few milliseconds apart: a robot's voice.
pub fn plays_again_elsewhere(output: &str) -> bool {
    let name = output.to_lowercase();
    [
        "virtual",
        "sonar",
        "voicemeeter",
        "vb-audio",
        "nvidia broadcast",
        "nahimic",
        "wave link",
        "steam streaming",
        "voicemod",
        "fxsound",
        "krisp",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// The outputs the sound can go through while the user hears `headphones`, likeliest to have
/// nothing plugged in first: a screen's, then the others.
pub fn detours<'a>(devices: &'a [DeviceInfo], headphones: &str) -> Vec<&'a DeviceInfo> {
    let mut found: Vec<_> = devices
        .iter()
        .filter(|device| {
            device.direction == Direction::Render && !plays_again_elsewhere(&device.name) && device.id != headphones
        })
        .collect();
    let screen = |device: &DeviceInfo| {
        let name = device.name.to_lowercase();
        [
            "hdmi",
            "displayport",
            "display audio",
            "nvidia",
            "high definition audio device)",
        ]
        .iter()
        .any(|word| name.contains(word))
    };
    found.sort_by_key(|device| (!screen(device), device.name.clone()));
    found
}

/// The equalizer at work, on a thread of its own. Dropped, it stops.
pub struct Equalizer {
    wake: Sender<Wake>,
    thread: Option<crate::worker::Worker<()>>,
}

impl Equalizer {
    /// `by_user`: turned on just now, rather than found on when the program starts: then, a user
    /// who plays into another output since keeps it. `left`: what `through` was before an
    /// equalizer muted it and could not give it back ([`EqualizerEvent::Muted`]). `report` is
    /// called on the equalizer's thread and must not block.
    #[cfg(windows)]
    pub fn start(
        headphones: DeviceInfo,
        through: DeviceInfo,
        bands: Bands,
        by_user: bool,
        left: Option<Volume>,
        report: impl FnMut(EqualizerEvent) + Send + 'static,
    ) -> Result<Self, Error> {
        let (wake, wakes) = std::sync::mpsc::channel();
        Self::spawn(headphones, through, bands, by_user, left, report, (wake, wakes))
    }

    /// Plays nothing: gives back what an equalizer that was killed kept, Windows' output first,
    /// then `through` as it was. Over when this returns, or given up after a while.
    #[cfg(windows)]
    pub fn give_back(
        headphones: DeviceInfo,
        through: DeviceInfo,
        left: Volume,
        report: impl FnMut(EqualizerEvent) + Send + 'static,
    ) -> Result<(), Error> {
        let (wake, wakes) = std::sync::mpsc::channel();
        // Stopped before it starts.
        let _ = wake.send(Wake::Stop);
        let bands = Bands::default();
        Self::spawn(headphones, through, bands, false, Some(left), report, (wake, wakes)).map(drop)
    }

    #[cfg(windows)]
    fn spawn(
        headphones: DeviceInfo,
        through: DeviceInfo,
        bands: Bands,
        by_user: bool,
        left: Option<Volume>,
        report: impl FnMut(EqualizerEvent) + Send + 'static,
        (wake, wakes): (Sender<Wake>, std::sync::mpsc::Receiver<Wake>),
    ) -> Result<Self, Error> {
        let sender = wake.clone();
        let thread = crate::worker::Worker::spawn("equalizer", move || {
            crate::wasapi::detour::run(headphones, through, bands, by_user, left, report, (&sender, &wakes));
        })?;
        Ok(Self {
            wake,
            thread: Some(thread),
        })
    }

    #[cfg(not(windows))]
    pub fn start(
        _headphones: DeviceInfo,
        _through: DeviceInfo,
        _bands: Bands,
        _by_user: bool,
        _left: Option<Volume>,
        _report: impl FnMut(EqualizerEvent) + Send + 'static,
    ) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    #[cfg(not(windows))]
    pub fn give_back(
        _headphones: DeviceInfo,
        _through: DeviceInfo,
        _left: Volume,
        _report: impl FnMut(EqualizerEvent) + Send + 'static,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    pub fn set_bands(&self, bands: Bands) {
        let _ = self.wake.send(Wake::Bands(bands));
    }
}

/// How long a stop waits for Windows' output to be given back.
const STOP_WAIT: Duration = Duration::from_secs(2);

impl Drop for Equalizer {
    fn drop(&mut self) {
        let _ = self.wake.send(Wake::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.wait(STOP_WAIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::f32::consts::TAU;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn the_curve_goes_through_every_band_and_never_saturates() {
        assert_eq!(Bands::default().curve().headroom_db(), 0.0);
        for bands in [
            [0, 0, 0, 0, 0, 6, 0, 0, 0, 0],
            [6, 5, 4, 2, 0, 0, 0, 0, 0, 0],
            [2, 2, 1, 0, 0, -1, -3, -4, -5, -6],
            [12; BANDS],
        ] {
            let curve = Bands(bands).curve();
            for (frequency, gain) in FREQUENCIES.iter().zip(bands) {
                let there = curve.at_db(f32::from(*frequency));
                assert!((there - f32::from(gain)).abs() < 0.2, "{bands:?} {frequency}: {there}");
            }
            let most = f32::from(*bands.iter().max().unwrap());
            assert!((-0.1..1.0).contains(&(curve.headroom_db() - most)), "{bands:?}");
        }
        assert!(Bands([-6; BANDS]).curve().headroom_db() < 0.1);
        // As far apart as they go: short of it, never wild.
        let apart = Bands(std::array::from_fn(|band| if band % 2 == 0 { 12 } else { -12 }));
        assert!(apart.curve().headroom_db() < 15.0);
    }

    /// Two clocks `drift` apart, packets of 10 ms: left and right come out as they went in.
    fn listen(bands: Bands, drift: f64) -> Vec<f32> {
        let mut engine = EqualizerEngine::new(bands);
        let mut heard = Vec::new();
        for turn in 0..600 {
            let packet: Vec<f32> = (0..480)
                .flat_map(|index| {
                    let time = (turn * 480 + index) as f32 / 48_000.0;
                    [0.5 * (TAU * 1000.0 * time).sin(), 0.25 * (TAU * 4000.0 * time).sin()]
                })
                .collect();
            engine.captured(&packet, f64::from(turn) * 0.01);
            let mut out = [0.0; 960];
            engine.render(&mut out, f64::from(turn) * 0.01 * (1.0 + drift) + 0.004);
            heard.extend(out);
        }
        heard
    }

    fn level(heard: &[f32], side: usize) -> f32 {
        let tail: Vec<f32> = heard[heard.len() / 2..].iter().skip(side).step_by(2).copied().collect();
        (2.0 * tail.iter().map(|sample| sample * sample).sum::<f32>() / tail.len() as f32).sqrt()
    }

    #[test]
    fn both_sides_come_through_each_with_its_own_sound() {
        for drift in [0.0, 1e-4] {
            let flat = listen(Bands::default(), drift);
            assert!((level(&flat, 0) - 0.5).abs() < 0.01, "{}", level(&flat, 0));
            assert!((level(&flat, 1) - 0.25).abs() < 0.01, "{}", level(&flat, 1));
        }
        // 1 kHz raised by 12 dB, and all lowered as much: the left stays, the right goes down.
        let mut bands = Bands::default();
        bands.0[5] = 12;
        let raised = listen(bands, 0.0);
        assert!((level(&raised, 0) - 0.5).abs() < 0.03, "{}", level(&raised, 0));
        assert!(level(&raised, 1) < 0.09, "{}", level(&raised, 1));
        assert!(raised.iter().all(|sample| sample.abs() <= 1.0));
    }

    #[derive(Default)]
    struct Pc {
        devices: Vec<DeviceInfo>,
        default: String,
        volumes: BTreeMap<String, Volume>,
        relays: Vec<String>,
        refuse: bool,
        /// Muted, an output says nothing any more.
        deaf: bool,
        /// Each time an output that can be heard took Windows' sound.
        blasts: usize,
    }

    struct FakeOutputs(Rc<RefCell<Pc>>);
    struct FakeRelay(Rc<RefCell<Pc>>);

    impl Drop for FakeRelay {
        fn drop(&mut self) {
            self.0.borrow_mut().relays.pop();
        }
    }

    impl Outputs for FakeOutputs {
        type Relay = FakeRelay;
        fn devices(&mut self) -> Result<Vec<DeviceInfo>, Error> {
            Ok(self.0.borrow().devices.clone())
        }
        fn default(&mut self) -> Option<String> {
            Some(self.0.borrow().default.clone())
        }
        fn set_default(&mut self, id: &str) -> Result<(), Error> {
            let mut pc = self.0.borrow_mut();
            pc.default = id.to_owned();
            pc.blasts += usize::from(id == "s" && !pc.volumes["s"].muted);
            Ok(())
        }
        fn volume(&mut self, id: &str) -> Result<Volume, Error> {
            self.0.borrow().volumes.get(id).copied().ok_or(Error::DeviceLost)
        }
        fn set_volume(&mut self, id: &str, volume: Volume) -> Result<(), Error> {
            // The headphones only take steps of 5.
            let level = if id == "h" {
                volume.level.div_ceil(5) * 5
            } else {
                volume.level
            };
            let mut pc = self.0.borrow_mut();
            if !pc.devices.iter().any(|device| device.id == id) {
                return Err(Error::DeviceLost);
            }
            pc.volumes.insert(id.to_owned(), Volume { level, ..volume });
            pc.blasts += usize::from(id == "s" && pc.default == "s" && !volume.muted);
            Ok(())
        }
        fn heard_muted(&mut self, id: &str) -> bool {
            let pc = self.0.borrow();
            assert!(pc.volumes[id].muted);
            !pc.deaf
        }
        fn let_them_move(&mut self) {}
        fn relay(&mut self, from: &str, to: &str, _bands: Bands, _number: u64) -> Result<FakeRelay, Error> {
            if self.0.borrow().refuse {
                return Err(Error::Format("refused".to_owned()));
            }
            self.0.borrow_mut().relays.push(format!("{from}>{to}"));
            Ok(FakeRelay(Rc::clone(&self.0)))
        }
        fn change(&mut self, _relay: &FakeRelay, _bands: Bands) {}
    }

    fn output(id: &str) -> DeviceInfo {
        DeviceInfo::known(Direction::Render, id, id)
    }

    fn volume(level: u8) -> Volume {
        Volume { level, muted: false }
    }

    fn muted(level: u8) -> Volume {
        Volume { level, muted: true }
    }

    type SharedPc = Rc<RefCell<Pc>>;
    type Told = Rc<RefCell<Vec<EqualizerEvent>>>;

    fn detour() -> (SharedPc, Told, Detour<FakeOutputs, impl FnMut(EqualizerEvent)>) {
        detour_for(true)
    }

    fn detour_for(by_user: bool) -> (SharedPc, Told, Detour<FakeOutputs, impl FnMut(EqualizerEvent)>) {
        let pc = Rc::new(RefCell::new(Pc {
            devices: vec![output("h"), output("s"), output("other")],
            default: "h".to_owned(),
            volumes: [("h", 40), ("s", 100)]
                .map(|(id, level)| (id.to_owned(), volume(level)))
                .into(),
            ..Pc::default()
        }));
        let told = Told::default();
        let tell = Rc::clone(&told);
        let detour = Detour::new(
            FakeOutputs(Rc::clone(&pc)),
            output("h"),
            output("s"),
            Bands::default(),
            by_user,
            move |event| tell.borrow_mut().push(event),
        );
        (pc, told, detour)
    }

    #[test]
    fn windows_gets_its_output_and_its_volume_back() {
        let (pc, told, mut detour) = detour();
        detour.follow();
        let playing = EqualizerEvent::Playing { alone: true };
        assert_eq!(
            *told.borrow(),
            [EqualizerEvent::Muted("s".to_owned(), volume(100)), playing]
        );
        assert_eq!(
            (pc.borrow().default.as_str(), pc.borrow().volumes["s"]),
            ("s", muted(40))
        );
        assert_eq!(pc.borrow().relays, ["s>h"]);
        assert!(detour.wake(Wake::Default), "its own change is not the user's");
        assert!(!detour.wake(Wake::Stop));
        assert_eq!(
            (pc.borrow().default.as_str(), pc.borrow().volumes["s"]),
            ("h", volume(100))
        );
        assert_eq!(told.borrow().last(), Some(&EqualizerEvent::Unmuted));
        assert!(pc.borrow().relays.is_empty());
        assert_eq!(pc.borrow().blasts, 0, "its speakers never played");
    }

    #[test]
    fn an_output_that_says_nothing_muted_plays_along() {
        let (pc, told, mut detour) = detour();
        pc.borrow_mut().deaf = true;
        detour.follow();
        assert_eq!(told.borrow().last(), Some(&EqualizerEvent::Playing { alone: false }));
        assert_eq!(pc.borrow().volumes["s"], volume(40));
        pc.borrow_mut().volumes.insert("s".to_owned(), muted(40));
        detour.wake(Wake::Volume(Side::Through));
        assert_eq!(pc.borrow().volumes["h"], muted(40));
        assert!(!detour.wake(Wake::Stop));
        assert_eq!(pc.borrow().volumes["s"], volume(100));
    }

    #[test]
    fn the_mute_key_mutes_the_headphones_and_never_wakes_the_speakers() {
        let (pc, _, mut detour) = detour();
        detour.follow();
        let key = |change: Volume, detour: &mut Detour<_, _>| {
            pc.borrow_mut().volumes.insert("s".to_owned(), change);
            detour.wake(Wake::Volume(Side::Through));
            detour.wake(Wake::Volume(Side::Headphones));
            assert!(pc.borrow().volumes["s"].muted);
            pc.borrow().volumes["h"]
        };
        assert_eq!(key(volume(40), &mut detour), muted(40));
        assert_eq!(key(volume(40), &mut detour), volume(40));
        // Lower, still muted for Windows.
        assert_eq!(key(muted(35), &mut detour), volume(35));
        // Louder: unmuted and moved at once, or one after the other.
        assert_eq!(key(volume(40), &mut detour), volume(40));
        key(volume(40), &mut detour);
        assert_eq!(key(muted(45), &mut detour), volume(45));
    }

    #[test]
    fn the_volume_keys_move_the_headphones_without_running_away() {
        let (pc, _, mut detour) = detour();
        detour.follow();
        pc.borrow_mut().volumes.insert("s".to_owned(), muted(42));
        // Windows says it for the change, then again for each one made here.
        for side in [Side::Through, Side::Headphones, Side::Through, Side::Headphones] {
            detour.wake(Wake::Volume(side));
        }
        assert_eq!(
            (pc.borrow().volumes["s"], pc.borrow().volumes["h"]),
            (muted(42), volume(45))
        );
        pc.borrow_mut().volumes.insert("h".to_owned(), volume(60));
        detour.wake(Wake::Volume(Side::Headphones));
        assert_eq!(pc.borrow().volumes["s"], muted(60));
    }

    #[test]
    fn a_user_who_chooses_another_output_keeps_it() {
        let (pc, told, mut detour) = detour();
        detour.follow();
        pc.borrow_mut().default = "other".to_owned();
        assert!(!detour.wake(Wake::Default));
        assert_eq!(told.borrow().last(), Some(&EqualizerEvent::Left));
        assert_eq!(pc.borrow().default, "other");
        assert!(pc.borrow().relays.is_empty());
    }

    #[test]
    fn a_device_that_goes_is_waited_for_and_the_sound_stays_heard() {
        let (pc, told, mut detour) = detour();
        detour.follow();
        pc.borrow_mut().devices.retain(|device| device.id != "s");
        detour.wake(Wake::Ended(1, Error::DeviceLost));
        assert_eq!(told.borrow().last(), Some(&EqualizerEvent::Waiting("s".to_owned())));
        assert_eq!(pc.borrow().default, "h");
        pc.borrow_mut().devices.push(output("s"));
        detour.wake(Wake::Devices);
        assert_eq!(told.borrow().last(), Some(&EqualizerEvent::Playing { alone: true }));
        assert_eq!(pc.borrow().default, "s");
        // The end of the relay since replaced says nothing.
        assert!(detour.wake(Wake::Ended(1, Error::DeviceLost)));
        assert_eq!(pc.borrow().relays.len(), 1);
    }

    #[test]
    fn without_headphones_something_else_is_heard() {
        let (pc, told, mut detour) = detour();
        detour.follow();
        pc.borrow_mut().devices.retain(|device| device.id != "h");
        detour.wake(Wake::Ended(1, Error::DeviceLost));
        assert_eq!(told.borrow().last(), Some(&EqualizerEvent::Waiting("h".to_owned())));
        assert_eq!(pc.borrow().default, "other");
        pc.borrow_mut().devices.push(output("h"));
        assert!(detour.wake(Wake::Devices));
        assert_eq!(pc.borrow().default, "s");
    }

    #[test]
    fn started_with_the_program_it_respects_the_output_of_the_day() {
        let (pc, told, mut detour) = detour_for(false);
        pc.borrow_mut().default = "other".to_owned();
        assert!(!detour.follow());
        assert_eq!(*told.borrow(), [EqualizerEvent::Left]);
        assert_eq!(pc.borrow().default, "other");
        let (pc, _, mut detour) = detour_for(false);
        assert!(detour.follow());
        assert_eq!(pc.borrow().default, "s");
    }

    /// As a killed service leaves it: Windows plays into the output it had muted.
    fn after_a_kill() -> (SharedPc, Told, Detour<FakeOutputs, impl FnMut(EqualizerEvent)>) {
        let (pc, told, mut detour) = detour_for(false);
        pc.borrow_mut().default = "s".to_owned();
        pc.borrow_mut().volumes.insert("s".to_owned(), muted(40));
        detour.left = Some(volume(100));
        (pc, told, detour)
    }

    #[test]
    fn after_a_kill_the_speakers_are_never_heard() {
        // It plays again, and still knows what to give back.
        let (pc, _, mut detour) = after_a_kill();
        assert!(detour.follow());
        assert_eq!(pc.borrow().volumes["s"], muted(40));
        assert!(!detour.wake(Wake::Stop));
        let given_back = |pc: &SharedPc, told: &Told, default: &str| {
            let pc = pc.borrow();
            assert_eq!(
                (pc.default.as_str(), pc.volumes["s"], pc.blasts),
                (default, volume(100), 0)
            );
            assert!(told.borrow().contains(&EqualizerEvent::Unmuted));
        };
        // It cannot play, the headphones are away, it was turned off, the user chose another.
        let (pc, told, mut detour) = after_a_kill();
        pc.borrow_mut().refuse = true;
        detour.follow();
        given_back(&pc, &told, "h");
        let (pc, told, mut detour) = after_a_kill();
        pc.borrow_mut().devices.retain(|device| device.id != "h");
        detour.follow();
        given_back(&pc, &told, "other");
        let (pc, told, mut detour) = after_a_kill();
        assert!(!detour.wake(Wake::Stop));
        given_back(&pc, &told, "h");
        let (pc, told, mut detour) = after_a_kill();
        pc.borrow_mut().default = "other".to_owned();
        assert!(!detour.follow());
        given_back(&pc, &told, "other");
    }

    #[test]
    fn unplugged_while_muted_an_output_is_given_back_as_the_user_had_it() {
        let (pc, _, mut detour) = detour();
        detour.follow();
        pc.borrow_mut().devices.retain(|device| device.id != "s");
        detour.wake(Wake::Ended(1, Error::DeviceLost));
        pc.borrow_mut().devices.push(output("s"));
        detour.wake(Wake::Devices);
        detour.wake(Wake::Stop);
        assert_eq!(pc.borrow().volumes["s"], volume(100));
    }

    #[test]
    fn silence_lets_the_headset_sleep() {
        assert!(is_silent(&[0.0; 8]) && !is_silent(&[0.0, 0.01]));
        let seconds = Duration::from_secs;
        assert!(!quiet_for_long(seconds(10), seconds(15)));
        assert!(quiet_for_long(seconds(10), seconds(19)));
    }

    #[test]
    fn a_relay_refused_leaves_windows_as_it_was() {
        let (pc, told, mut detour) = detour();
        pc.borrow_mut().refuse = true;
        detour.follow();
        assert!(matches!(told.borrow().last(), Some(EqualizerEvent::Failed(_))));
        assert_eq!(
            (pc.borrow().default.as_str(), pc.borrow().volumes["s"]),
            ("h", volume(100))
        );
        // Left on the detour by a service that was killed: given back too.
        pc.borrow_mut().default = "s".to_owned();
        detour.wake(Wake::Devices);
        assert_eq!(pc.borrow().default, "h");
    }

    #[test]
    fn a_screen_is_offered_first_and_never_an_output_made_by_a_program() {
        let mut devices = vec![
            output("Headset"),
            output("Speakers (Realtek)"),
            output("ZOWIE (NVIDIA High Definition Audio)"),
            output("CABLE Input (VB-Audio Virtual Cable)"),
            output("Speakers (NVIDIA Broadcast)"),
            output("SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)"),
            output("Voicemeeter Input (VB-Audio Voicemeeter VAIO)"),
        ];
        devices.push(DeviceInfo::known(Direction::Capture, "mic", "mic"));
        let names: Vec<_> = detours(&devices, "Headset")
            .iter()
            .map(|device| device.name.as_str())
            .collect();
        assert_eq!(names, ["ZOWIE (NVIDIA High Definition Audio)", "Speakers (Realtek)"]);
    }
}
