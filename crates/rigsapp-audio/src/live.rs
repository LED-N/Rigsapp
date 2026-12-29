//! The live engine: the microphone's voice through the processing chain to an output, while it
//! is spoken.
//!
//! Platform independent: the Windows streams (`Duplex`) call `captured` with each packet of the
//! microphone and `render` each time the output wants audio, both on one audio thread.
//!
//! Two clocks: the microphone and the output each run on their own crystal, and their "48 kHz"
//! is never exactly the same (a few tens to a few hundred ppm apart). Left alone, the buffer
//! between them would slowly fill up (a growing delay) or run dry (a click every few minutes).
//! The engine measures the buffer and resamples very slightly to keep it at
//! `BUFFER_TARGET_MS`: the ratio stays within ±0.3 % (±5 cents of pitch at worst), and settles
//! on the real clock difference, typically a few hundredths of a percent.
//!
//! Irregular outputs: some take more than a period at once now and then, and less later
//! (VB-CABLE takes 20 ms in one go about once a second, then nothing for a period). The
//! engine notices the largest request and keeps that much more in the buffer (filled in
//! silence in the first second, by reading slower later), and its controller becomes gentler,
//! so that it does not mistake those jolts for a clock difference.
//!
//! Changes without clicks: bypass (hear the microphone untouched) crossfades to the input
//! delayed by the chain's own delay, so both stay in time; a new chain (a preset reloaded) first
//! runs alongside the old one until its filters and detectors have settled, then crossfades.
//! A setting changed, an effect switched on or off or built again only touches its stage
//! (`retune_stage`, `set_stage_on`, `replace_stage`): the rest of the chain carries on.
//!
//! Real-time safety: after `new`, `captured` and `render` neither allocate, lock nor wait (a
//! retired chain or effect is handed back through `take_retired`, to be dropped elsewhere).
//!
//! Devices that go away: the engine outlives the streams. When a device comes back, it runs
//! on the new streams after `restart`, with its chain, bypass and counts.

use std::ops::Range;
use std::time::{Duration, Instant};

use crate::Error;
use crate::board::{BoardCommand, Ended, Mixer};
use crate::chain::{Chain, Change, changes};
use crate::dsp::{Disguise, DisguiseSettings, Effect, VoiceMemory};
use crate::level::to_dbfs;
use crate::preset::{EffectSettings, Preset};

const SAMPLE_RATE: f64 = crate::SAMPLE_RATE as f64;

/// Audio kept between the microphone and the output. Below about 22 ms, the 10 ms packets of
/// both sides would sometimes leave the output short (simulated with clocks ±1000 ppm apart and
/// 3 ms of scheduling jitter: no shortage at 25 ms). An output that takes more than a period
/// at once gets the excess on top.
pub const BUFFER_TARGET_MS: f64 = 25.0;
/// The same for a voice whose delay counts more than a rare click: the user hearing
/// themselves. Simulated without a shortage with clocks up to 300 ppm apart and 1 ms of
/// scheduling jitter (1000 ppm apart: two in the first minute).
pub const LOW_DELAY_TARGET_MS: f64 = 22.0;
/// What an output normally takes at once: one 10 ms period.
const OUTPUT_PERIOD_MS: f64 = 10.0;
/// Most added to the target for an irregular output.
const MAX_EXTRA_MS: f64 = 50.0;

/// Largest packet processed at once; longer ones are cut. Sets the size of the work buffers.
const CHUNK: usize = 480;
/// The effects stop running after this many samples of digital silence, in and out (2 s: far
/// longer than any of them delays the voice).
const SILENT_AFTER: usize = 96_000;
/// Ring buffer between the two clocks: 1.4 s, far more than the target, for stalls.
const RING_SIZE: usize = 1 << 16;
const RING_MASK: usize = RING_SIZE - 1;
/// Interpolation filter: a Kaiser-windowed sinc of 16 taps (error below -60 dB up to 18 kHz,
/// where a cubic interpolator would be at -10 dB from 16 kHz), tabulated for 256 fractional
/// positions, linearly interpolated between them.
const TAPS: usize = 16;
const HALF_TAPS: usize = TAPS / 2;
const PHASES: usize = 256;
const KAISER_BETA: f64 = 6.0;

/// Drift controller: proportional-integral on the buffer level (in seconds), smoothed over
/// `LEVEL_SMOOTHING_S`. Gains chosen by simulation: ±2000 ppm caught without a shortage, the
/// ratio wobbling by less than 1 ppm without jitter, about 100 ppm with 1-3 ms of jitter.
const LEVEL_SMOOTHING_S: f64 = 1.0;
const PROPORTIONAL_GAIN: f64 = 0.3;
const INTEGRAL_GAIN: f64 = 0.04;
const MAX_RATIO_DEVIATION: f64 = 0.003;
/// For an irregular output, the controller takes errors within half a jolt this much smaller,
/// and learns from them that much more slowly again (`DriftBuffer::felt_error`). Chosen by
/// simulation (a jolt every 0.7 to 3 s, clocks 4 to ±1000 ppm apart): no shortage; with a
/// jolt every 0.7 s, the clock difference learned within 12 ppm (54 ppm off with the full
/// gains) and the ratio wobbling 3 times less.
const IRREGULAR_OUTPUT_SLOWDOWN: f64 = 0.25;
/// When the target rises after the start, the output reads this much slower until the buffer
/// is up to it: 10 ms in 5 s, a pitch change of 3.5 cents, too small to hear.
const FILL_RATE: f64 = 0.002;
/// Beyond the target by this much (the output stalled, then came back), the excess is skipped
/// at once rather than caught up slowly.
const MAX_EXCESS_MS: f64 = 100.0;

/// Length of the bypass and preset crossfades.
const FADE_MS: f64 = 20.0;
/// How long a new chain runs alongside the old one before the crossfade, on top of its own
/// delay: enough for the gate, compressor and detectors to follow the voice.
const SETTLE_MS: f64 = 200.0;

/// How often the levels go out while someone watches them: 25 times a second, enough for a
/// level meter to follow the voice.
pub const LEVELS_MS: f64 = 40.0;

/// What the engine no longer uses, to be dropped off the audio thread (freeing memory is not
/// for the audio thread): only held until dropped.
pub enum Retired {
    Chain(Chain),
    Effect(Box<dyn Effect>),
    /// An equalizer's settings, which hold its bands.
    Settings(EffectSettings),
    /// The voice changer's, which hold its name.
    Disguise(DisguiseSettings),
    /// A sound of the soundboard that no longer plays.
    Sound(Ended),
}

/// A change for an engine running on an audio thread, made on another thread: what allocates
/// (a chain, an effect built again) is built before it is sent.
pub enum EngineCommand {
    /// A whole new chain, crossfaded in ([`Engine::swap_chain`]).
    Swap(Chain),
    Bypass(bool),
    /// What is known of the voice, for the next chain given.
    Known(VoiceMemory),
    /// One effect of the chain: new settings of the same structure, switched on or off, built
    /// again.
    Retune(usize, EffectSettings),
    SetOn(usize, bool),
    Replace(usize, Box<dyn Effect>),
    /// The voice changer: another one (`None`: the user's own voice), or the same one moved.
    Disguise(Option<Box<Disguise>>),
    FollowDisguise(DisguiseSettings),
    /// A sound of the soundboard, on top of the voice.
    Sound(BoardCommand),
}

impl EngineCommand {
    /// What moves an engine playing `old` to `new`: only the effects that changed (the rest
    /// of the chain carries on), or a whole chain when the effects differ in number, order or
    /// kind, or with `rebuild`. Nothing when `new` is `old` (without `rebuild`).
    pub fn to_preset(old: &Preset, new: &Preset, rebuild: bool) -> Result<Vec<Self>, Error> {
        if !rebuild && new == old {
            return Ok(Vec::new());
        }
        let sample_rate = crate::SAMPLE_RATE as f32;
        new.validate(sample_rate).map_err(Error::Preset)?;
        Ok(match changes(old, new, sample_rate).filter(|_| !rebuild) {
            Some(changes) => changes
                .into_iter()
                .map(|change| match change {
                    Change::Retune(index, settings) => Self::Retune(index, settings),
                    Change::Replace(index, settings) => Self::Replace(index, settings.build(sample_rate)),
                    Change::SetOn(index, on) => Self::SetOn(index, on),
                    Change::Disguise(settings) => {
                        Self::Disguise(settings.map(|settings| Box::new(Disguise::new(&settings, sample_rate))))
                    }
                    Change::FollowDisguise(settings) => Self::FollowDisguise(settings),
                })
                .collect(),
            None => vec![Self::Swap(Chain::new(new, sample_rate)?)],
        })
    }
}

/// The peaks of the last `LEVELS_MS`, for a level meter: only while one is on screen
/// ([`Engine::watch_levels`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    /// Microphone, before processing (mono mix).
    pub input_peak_dbfs: f32,
    /// What the output receives: the processed voice, or the microphone untouched when
    /// nothing processes it (bypass, a preset without effects).
    pub output_peak_dbfs: f32,
}

/// What the engine reports about every second of audio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meter {
    /// Microphone, before processing (mono mix).
    pub input_peak_dbfs: f32,
    /// After processing (what the output receives).
    pub output_peak_dbfs: f32,
    /// Audio waiting between the microphone and the output (smoothed).
    pub buffer_ms: f32,
    /// How much faster the microphone's clock runs than the output's, as the resampler
    /// measured it.
    pub drift_ppm: f32,
    /// Since the start: times the output ran short (a click, then a short silence).
    pub underruns: u32,
    /// Since the start: times audio was dropped because the output stopped taking it.
    pub overruns: u32,
    /// Since the start: gaps Windows reported in the microphone's audio.
    pub discontinuities: u32,
    /// Share of the elapsed time spent processing (0.01 = 1 % of one processor core).
    pub load: f32,
    pub bypassed: bool,
    /// Level the buffer is kept at: `BUFFER_TARGET_MS`, more for an irregular output.
    pub buffer_target_ms: f32,
    /// The gain the automatic level (leveler) aims at, in dB; `None`: the chain has none on.
    pub auto_gain_db: Option<f32>,
    /// What is known of the voice so far.
    pub memory: VoiceMemory,
}

pub struct Engine {
    input_channels: usize,
    output_channels: usize,
    active: Slot,
    incoming: Option<Incoming>,
    retired: Vec<Chain>,
    /// What the chains so far learned of the voice, for the next one.
    memory: VoiceMemory,
    bypassed: bool,
    /// Nobody hears the output: the microphone passes untouched, and the chain does not run once
    /// that is reached (`asleep`). Back at work, it first runs unheard for `waking` samples.
    resting: bool,
    asleep: bool,
    waking: usize,
    /// Share of processed audio in the output: 1 processed, 0 bypassed (ramps between).
    wet: f32,
    fade_step: f32,
    fade_samples: usize,
    settle_samples: usize,
    mono: Vec<f32>,
    wet_gains: Vec<f32>,
    out_active: Vec<f32>,
    out_incoming: Vec<f32>,
    /// The soundboard, after everything that works on the voice.
    board: Mixer,
    buffer: DriftBuffer,
    metering: Metering,
    /// The peaks of the levels in progress; `None` while nobody watches them (nothing is
    /// measured then).
    levels: Option<LevelWindow>,
    levels_frames: usize,
}

impl Engine {
    /// `input_channels` and `output_channels`: the interleaved layouts of `captured` and
    /// `render` (the voice is mono; it is mixed down from the input and copied to every output
    /// channel).
    pub fn new(chain: Chain, input_channels: usize, output_channels: usize) -> Self {
        let fade_samples = samples_in(FADE_MS);
        Self {
            input_channels: input_channels.max(1),
            output_channels: output_channels.max(1),
            active: Slot::new(chain),
            incoming: None,
            retired: Vec::with_capacity(4),
            memory: VoiceMemory::default(),
            bypassed: false,
            resting: false,
            asleep: false,
            waking: 0,
            wet: 1.0,
            fade_step: 1.0 / fade_samples as f32,
            fade_samples,
            settle_samples: samples_in(SETTLE_MS),
            mono: vec![0.0; CHUNK],
            wet_gains: vec![0.0; CHUNK],
            out_active: vec![0.0; CHUNK],
            out_incoming: vec![0.0; CHUNK],
            board: Mixer::default(),
            buffer: DriftBuffer::new(BUFFER_TARGET_MS),
            metering: Metering::default(),
            levels: None,
            levels_frames: samples_in(LEVELS_MS),
        }
    }

    /// Keeps `LOW_DELAY_TARGET_MS` in the buffer rather than `BUFFER_TARGET_MS`. Before the
    /// engine runs.
    pub fn keep_delay_low(&mut self) {
        self.buffer = DriftBuffer::new(LOW_DELAY_TARGET_MS);
    }

    /// Delay from the microphone to the output buffer of Windows: the chain's own delay plus
    /// the buffer between the clocks, in samples.
    pub fn latency(&self) -> usize {
        self.active.chain.latency() + self.buffer.target as usize
    }

    /// Prepares the engine for new streams, on the thread that will run them: at the start,
    /// and each time a device comes back.
    ///
    /// The chain runs on silence for at least its own delay. That warms it up: the first call
    /// of some effects allocates working memory for the calling thread (the noise suppressor's
    /// FFT), which must happen before the audio starts. And the voice it still held from before
    /// is flushed, rather than played when the audio comes back. The buffer between the clocks
    /// starts over, empty: the new streams' time starts from zero. The chain, the bypass, the
    /// clock difference learned and the counts carry on; a sound of the soundboard does not.
    pub fn restart(&mut self) {
        self.board.clear();
        let incoming = self
            .incoming
            .as_ref()
            .map_or(0, |incoming| incoming.slot.chain.latency());
        let mut left = self.active.chain.latency().max(incoming).max(CHUNK);
        let silence = vec![0.0f32; CHUNK * self.input_channels];
        let resting = std::mem::replace(&mut self.resting, false);
        while left > 0 {
            let count = left.min(CHUNK);
            self.process_chunk(&silence[..count * self.input_channels], count);
            left -= count;
        }
        self.resting = resting;
        self.buffer.restart();
    }

    /// Starts with `extra_ms` more in the buffer (at most `MAX_EXTRA_MS`): what this output was
    /// found to need before, as it takes audio irregularly. Its first jolt then finds enough
    /// audio. Still rises if the output asks for more.
    pub fn expect_irregular_output(&mut self, extra_ms: f64) {
        self.buffer.raise_extra(extra_ms * 0.001 * SAMPLE_RATE);
    }

    /// Level the buffer is kept at: `BUFFER_TARGET_MS`, more for an irregular output.
    pub fn buffer_target_ms(&self) -> f64 {
        self.buffer.full_target() * 1000.0 / SAMPLE_RATE
    }

    /// A packet from the microphone: `samples` interleaved, `now` the time it arrived (any
    /// steady clock, the same as `render`'s), `discontinuity` when Windows flags a gap before it.
    /// Only counted: seen on the Yeti about every 5 minutes, also by a program doing nothing but
    /// read it on time, with no frame missing in the device position nor time missing in the
    /// capture times (a glitch before Rigsapp, in the audio engine or the driver).
    pub fn captured(&mut self, samples: &[f32], now: Duration, discontinuity: bool) {
        let started = Instant::now();
        if discontinuity {
            self.metering.discontinuities += 1;
        }
        let frames = samples.len() / self.input_channels;
        for packet in samples.chunks(CHUNK * self.input_channels) {
            let count = packet.len() / self.input_channels;
            self.process_chunk(packet, count);
        }
        self.buffer.captured_at(now.as_secs_f64(), frames);
        self.metering.frames += frames;
        if let Some(levels) = &mut self.levels {
            levels.frames += frames;
        }
        self.metering.busy += started.elapsed();
    }

    /// Fills `out` (interleaved, `output_channels` per frame) with processed voice, `now` the
    /// time of the call. Silence while the buffer fills up, at the start or after a shortage.
    pub fn render(&mut self, out: &mut [f32], now: Duration) {
        let started = Instant::now();
        self.buffer.pull(out, self.output_channels, now.as_secs_f64());
        self.metering.busy += started.elapsed();
    }

    /// Switches to `chain` without a click: it runs alongside the current one until it has
    /// settled, then crossfades. The current chain then comes back through `take_retired`.
    /// What the chains before learned of the voice, it knows at once.
    pub fn swap_chain(&mut self, mut chain: Chain) {
        self.active.chain.remember(&mut self.memory);
        chain.recall(&self.memory);
        if let Some(previous) = self.incoming.take() {
            self.retired.push(previous.slot.chain);
        }
        let settle = chain.latency() + self.settle_samples;
        self.incoming = Some(Incoming {
            slot: Slot::new(chain),
            settle_left: settle,
            fade_position: 0,
        });
    }

    /// The voice to come is the one `memory` is about, or one nothing is known of: another
    /// microphone, or before the engine runs.
    pub fn recall(&mut self, memory: &VoiceMemory) {
        self.memory = *memory;
        self.active.chain.recall(memory);
        if let Some(incoming) = &mut self.incoming {
            incoming.slot.chain.recall(memory);
        }
    }

    /// Carries out `command`, on the audio thread: nothing is allocated nor freed. An
    /// equalizer's settings come back (they hold its bands), to be freed on another thread.
    pub fn apply(&mut self, command: EngineCommand) -> Option<Retired> {
        match command {
            EngineCommand::Swap(chain) => self.swap_chain(chain),
            EngineCommand::Known(memory) => self.memory = memory,
            EngineCommand::Bypass(on) => self.set_bypass(on),
            EngineCommand::Retune(index, settings) => {
                self.retune_stage(index, &settings);
                if matches!(settings, EffectSettings::Eq(_)) {
                    return Some(Retired::Settings(settings));
                }
            }
            EngineCommand::SetOn(index, on) => self.set_stage_on(index, on),
            EngineCommand::Replace(index, effect) => self.replace_stage(index, effect),
            EngineCommand::Disguise(disguise) => self.newest_chain().set_disguise(disguise),
            EngineCommand::FollowDisguise(settings) => {
                self.newest_chain().follow_disguise(&settings);
                return Some(Retired::Disguise(settings));
            }
            EngineCommand::Sound(command) => self.board.apply(command),
        }
        None
    }

    /// Bypass on: the microphone untouched (but delayed like the processed voice, so switching
    /// back and forth compares the same moment).
    pub fn set_bypass(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
    }

    /// Rest while nobody hears the output: the microphone then passes untouched (never silence:
    /// should someone hear it after all, better this than nothing), delayed as usual, and the
    /// effects cost nothing. They keep what they know of the voice.
    pub fn set_resting(&mut self, resting: bool) {
        self.resting = resting;
    }

    pub fn bypassed(&self) -> bool {
        self.bypassed
    }

    /// A chain replaced by `swap_chain`, or an effect replaced in a chain, no longer used: to be
    /// dropped off the audio thread.
    pub fn take_retired(&mut self) -> Option<Retired> {
        if let Some(chain) = self.retired.pop() {
            return Some(Retired::Chain(chain));
        }
        let incoming = self
            .incoming
            .as_mut()
            .and_then(|incoming| incoming.slot.chain.take_retired());
        incoming
            .or_else(|| self.active.chain.take_retired())
            .map(Retired::Effect)
    }

    /// A sound of the soundboard that no longer plays, to be dropped off the audio thread.
    pub fn take_ended_sound(&mut self) -> Option<Ended> {
        self.board.take_ended()
    }

    /// Takes one back that could not be handed over: it comes again later.
    pub fn keep_ended_sound(&mut self, ended: Ended) {
        self.board.keep_ended(ended);
    }

    /// Stops the soundboard at once: the streams are closed.
    pub fn clear_sounds(&mut self) {
        self.board.clear();
    }

    /// The chain the stage changes are for: the last one given (still settling, or playing).
    fn newest_chain(&mut self) -> &mut Chain {
        match &mut self.incoming {
            Some(incoming) => &mut incoming.slot.chain,
            None => &mut self.active.chain,
        }
    }

    /// New settings for one effect of the chain, of the same structure (see `Chain::retune`).
    pub fn retune_stage(&mut self, index: usize, settings: &EffectSettings) {
        self.newest_chain().retune(index, settings);
    }

    /// Switches one effect of the chain on or off (see `Chain::set_on`).
    pub fn set_stage_on(&mut self, index: usize, on: bool) {
        self.newest_chain().set_on(index, on);
    }

    /// One effect of the chain built again (see `Chain::replace`).
    pub fn replace_stage(&mut self, index: usize, effect: Box<dyn Effect>) {
        self.newest_chain().replace(index, effect);
    }

    /// The report of the last second of audio, once per second of microphone audio.
    pub fn take_meter(&mut self) -> Option<Meter> {
        if self.metering.frames < crate::SAMPLE_RATE as usize {
            return None;
        }
        let elapsed = self.metering.frames as f64 / SAMPLE_RATE;
        self.active.chain.remember(&mut self.memory);
        let meter = Meter {
            input_peak_dbfs: to_dbfs(self.metering.input_peak),
            output_peak_dbfs: to_dbfs(self.metering.output_peak),
            buffer_ms: (self.buffer.smoothed_level() / SAMPLE_RATE * 1000.0) as f32,
            drift_ppm: self.buffer.drift_ppm() as f32,
            underruns: self.buffer.underruns,
            overruns: self.buffer.overruns,
            discontinuities: self.metering.discontinuities,
            load: (self.metering.busy.as_secs_f64() / elapsed) as f32,
            bypassed: self.bypassed,
            buffer_target_ms: self.buffer_target_ms() as f32,
            auto_gain_db: self.active.chain.auto_gain_db(),
            memory: self.memory,
        };
        self.metering = Metering {
            discontinuities: self.metering.discontinuities,
            ..Metering::default()
        };
        Some(meter)
    }

    /// Measures the levels (on) or stops measuring them (off): on only while a level meter is
    /// on screen. Turning it on starts a new window.
    pub fn watch_levels(&mut self, on: bool) {
        if on != self.levels.is_some() {
            self.levels = on.then(LevelWindow::default);
        }
    }

    /// The levels of the last `LEVELS_MS` of microphone audio, once they are complete, while
    /// they are watched.
    pub fn take_levels(&mut self) -> Option<Levels> {
        let window = self.levels.as_mut()?;
        if window.frames < self.levels_frames {
            return None;
        }
        let levels = Levels {
            input_peak_dbfs: to_dbfs(window.input_peak),
            output_peak_dbfs: to_dbfs(window.output_peak),
        };
        *window = LevelWindow::default();
        Some(levels)
    }

    /// Mixes `count` frames down to mono, runs the chain(s), applies bypass and crossfade, and
    /// queues the result for the output.
    fn process_chunk(&mut self, interleaved: &[f32], count: usize) {
        let mono = &mut self.mono[..count];
        if self.input_channels == 1 {
            mono.copy_from_slice(&interleaved[..count]);
        } else {
            let scale = 1.0 / self.input_channels as f32;
            for (sample, frame) in mono.iter_mut().zip(interleaved.chunks_exact(self.input_channels)) {
                *sample = frame.iter().sum::<f32>() * scale;
            }
        }
        // A driver's nonsense would stay in the filters, and the voice be gone until a restart.
        for sample in mono.iter_mut() {
            *sample = if sample.is_nan() {
                0.0
            } else {
                sample.clamp(-LOUDEST, LOUDEST)
            };
        }
        let input_peak = peak(mono);
        self.metering.input_peak = self.metering.input_peak.max(input_peak);
        if let Some(levels) = &mut self.levels {
            levels.input_peak = levels.input_peak.max(input_peak);
        }

        // Every gain below is then 0: the chains would not be heard.
        let asleep = self.resting && self.wet == 0.0;
        if asleep {
            self.asleep = true;
        } else if self.asleep {
            // What they still hold is from before: they follow the voice of now first.
            self.asleep = false;
            self.waking = self.settle_samples + self.active.chain.latency();
        }
        let waking = self.waking > 0;
        self.waking = self.waking.saturating_sub(count);

        let target = if self.bypassed || self.resting || waking {
            0.0
        } else {
            1.0
        };
        for gain in &mut self.wet_gains[..count] {
            if self.wet < target {
                self.wet = (self.wet + self.fade_step).min(target);
            } else if self.wet > target {
                self.wet = (self.wet - self.fade_step).max(target);
            }
            *gain = self.wet;
        }

        let out = &mut self.out_active[..count];
        self.active.process(mono, &self.wet_gains[..count], asleep, out);
        if let Some(incoming) = &mut self.incoming {
            let other = &mut self.out_incoming[..count];
            incoming.slot.process(mono, &self.wet_gains[..count], asleep, other);
            for (sample, &new) in out.iter_mut().zip(other.iter()) {
                if incoming.settle_left > 0 {
                    incoming.settle_left -= 1;
                } else {
                    let t = (incoming.fade_position as f32 / self.fade_samples as f32).min(1.0);
                    *sample += (new - *sample) * t;
                    incoming.fade_position += 1;
                }
            }
            if incoming.fade_position >= self.fade_samples
                && let Some(incoming) = self.incoming.take()
            {
                let previous = std::mem::replace(&mut self.active, incoming.slot);
                self.retired.push(previous.chain);
            }
        }
        self.board.mix(&mut self.out_active[..count]);
        let out = &self.out_active[..count];
        let output_peak = peak(out);
        self.metering.output_peak = self.metering.output_peak.max(output_peak);
        if let Some(levels) = &mut self.levels {
            levels.output_peak = levels.output_peak.max(output_peak);
        }
        self.buffer.push(out);
    }
}

/// Far above full scale: no microphone means it.
const LOUDEST: f32 = 16.0;

/// The largest magnitude in `samples`.
fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, sample| peak.max(sample.abs()))
}

/// A chain with the dry path that matches its delay.
struct Slot {
    chain: Chain,
    dry: DelayLine,
    /// Samples of digital silence in a row, in and out.
    silent: usize,
}

impl Slot {
    fn new(chain: Chain) -> Self {
        let dry = DelayLine::new(chain.latency());
        Self { chain, dry, silent: 0 }
    }

    /// `out` = the processed input, mixed with the delayed input by `wet` (1 = processed only).
    /// `asleep`: the delayed input only, and the chain does not run.
    fn process(&mut self, input: &[f32], wet: &[f32], asleep: bool, out: &mut [f32]) {
        if asleep {
            for (sample, &dry_in) in out.iter_mut().zip(input) {
                *sample = self.dry.next(dry_in);
            }
            // The chain has not run dry.
            self.silent = 0;
            return;
        }
        let nothing = input.iter().all(|&sample| sample == 0.0);
        if nothing && self.silent >= SILENT_AFTER {
            // A muted microphone: every effect has run dry, and would only turn silence into
            // silence. They carry on from where they are at the first sound.
            out.fill(0.0);
            return;
        }
        out.copy_from_slice(input);
        self.chain.process(out);
        for ((sample, &dry_in), &gain) in out.iter_mut().zip(input).zip(wet) {
            let dry = self.dry.next(dry_in);
            *sample = dry + (*sample - dry) * gain;
        }
        self.silent = if nothing && out.iter().all(|&sample| sample == 0.0) {
            self.silent.saturating_add(out.len())
        } else {
            0
        };
    }
}

/// A chain taking over: it settles while the old one plays, then crossfades.
struct Incoming {
    slot: Slot,
    settle_left: usize,
    fade_position: usize,
}

/// Delays samples by a fixed count.
struct DelayLine {
    samples: Vec<f32>,
    position: usize,
}

impl DelayLine {
    fn new(delay: usize) -> Self {
        Self {
            samples: vec![0.0; delay],
            position: 0,
        }
    }

    fn next(&mut self, input: f32) -> f32 {
        if self.samples.is_empty() {
            return input;
        }
        let output = std::mem::replace(&mut self.samples[self.position], input);
        self.position = (self.position + 1) % self.samples.len();
        output
    }
}

/// The peaks of the levels in progress, and the microphone audio they cover.
#[derive(Default)]
struct LevelWindow {
    frames: usize,
    input_peak: f32,
    output_peak: f32,
}

#[derive(Default)]
struct Metering {
    frames: usize,
    input_peak: f32,
    output_peak: f32,
    discontinuities: u32,
    busy: Duration,
}

/// The buffer between the two clocks, with its adaptive resampler.
pub(crate) struct DriftBuffer {
    ring: Vec<f32>,
    /// `PHASES + 1` rows of `TAPS` coefficients: row `p` interpolates at the fraction
    /// `p / PHASES`.
    table: Vec<f32>,
    /// Samples written and read since the start. Both start at `RING_SIZE` so that the
    /// interpolator's look-back never goes below zero.
    write: u64,
    read: u64,
    /// Fractional part of the read position, in 0..1.
    frac: f64,
    /// Level aimed at, in samples: `base_target`, plus `extra` for an output that takes more
    /// than a period at once, less what is still `filling` (the target rises at `FILL_RATE`).
    target: f64,
    base_target: f64,
    extra: f64,
    filling: f64,
    /// Time of the last microphone packet, and its length in samples.
    last_capture: Option<f64>,
    last_packet: f64,
    /// Silent until the buffer reaches the target (start, or after a shortage).
    priming: bool,
    /// Samples played since the streams started.
    played: f64,
    smoothed: f64,
    /// The clock difference the controller has learned (its integral part), as a deviation of
    /// the ratio.
    drift: f64,
    /// Samples read per sample written out: 1 + the clock difference.
    ratio: f64,
    /// A shortage is counted when the microphone's next packet comes: if none comes, the
    /// microphone went away, which is not a glitch.
    shortage_pending: bool,
    underruns: u32,
    overruns: u32,
}

impl DriftBuffer {
    pub(crate) fn new(target_ms: f64) -> Self {
        Self {
            ring: vec![0.0; RING_SIZE],
            table: interpolation_table(),
            write: RING_SIZE as u64,
            read: RING_SIZE as u64,
            frac: 0.0,
            target: target_ms * 0.001 * SAMPLE_RATE,
            base_target: target_ms * 0.001 * SAMPLE_RATE,
            extra: 0.0,
            filling: 0.0,
            last_capture: None,
            last_packet: 0.0,
            priming: true,
            played: 0.0,
            smoothed: 0.0,
            drift: 0.0,
            ratio: 1.0,
            shortage_pending: false,
            underruns: 0,
            overruns: 0,
        }
    }

    /// Empty again, for new streams (whose time starts from zero). The clock difference
    /// learned, the target (the output is the same) and the counts are kept; a shortage
    /// waiting to be counted was the device going away.
    pub(crate) fn restart(&mut self) {
        self.shortage_pending = false;
        self.played = 0.0;
        self.ring.fill(0.0);
        self.write = RING_SIZE as u64;
        self.read = RING_SIZE as u64;
        self.frac = 0.0;
        self.last_capture = None;
        self.last_packet = 0.0;
        self.priming = true;
        self.smoothed = 0.0;
    }

    pub(crate) fn push(&mut self, samples: &[f32]) {
        for &sample in samples {
            self.ring[self.write as usize & RING_MASK] = sample;
            self.write += 1;
        }
        // The output stopped taking audio: keep only the newest target's worth.
        if self.write - self.read > (RING_SIZE - 4 * TAPS) as u64 {
            self.read = self.write - self.target as u64;
            self.frac = 0.0;
            self.smoothed = self.target;
            self.overruns += 1;
        }
    }

    pub(crate) fn captured_at(&mut self, now: f64, frames: usize) {
        if std::mem::take(&mut self.shortage_pending) {
            self.underruns += 1;
        }
        self.last_capture = Some(now);
        self.last_packet = frames as f64;
    }

    /// Samples waiting, from the read position.
    fn level(&self) -> f64 {
        (self.write - self.read) as f64 - self.frac
    }

    /// The level as if the microphone delivered continuously rather than by packets: the
    /// samples captured since the last packet, not delivered yet, count too. Without this, the
    /// level would jump by a whole packet each time the two clocks' packets cross, and the
    /// controller would chase those jumps.
    fn estimate(&self, now: f64) -> f64 {
        let since = self
            .last_capture
            .map_or(0.0, |time| (now - time).max(0.0) * SAMPLE_RATE);
        self.level() + since.min(1.5 * self.last_packet)
    }

    /// The clock difference as the controller has learned it: its integral part, steady,
    /// where the ratio itself also follows the jitter of the moment.
    fn drift_ppm(&self) -> f64 {
        self.drift * 1e6
    }

    /// The error as the controller takes it, and the integral gain. With an irregular output,
    /// an error within half a jolt is taken `IRREGULAR_OUTPUT_SLOWDOWN` times smaller, and
    /// learned from that much more slowly again: the jolts barely move the ratio. Beyond, the
    /// excess counts in full (a real clock difference, or a level drifting towards a shortage),
    /// with no step where the two meet.
    fn felt_error(&self, error: f64) -> (f64, f64) {
        if self.extra == 0.0 {
            return (error, INTEGRAL_GAIN);
        }
        let band = 0.5 * self.extra / SAMPLE_RATE;
        let inside = error.clamp(-band, band);
        (
            IRREGULAR_OUTPUT_SLOWDOWN * inside + (error - inside),
            INTEGRAL_GAIN * IRREGULAR_OUTPUT_SLOWDOWN,
        )
    }

    /// An output that takes more than a period at once needs that much more in the buffer.
    /// Raised in the first second, the buffer fills up at once (silence, while there is little
    /// to hear yet); later, the output reads slower until the buffer is up to it, without a gap
    /// (`FILL_RATE`).
    fn note_request(&mut self, frames: usize) {
        self.raise_extra(frames as f64 - OUTPUT_PERIOD_MS * 0.001 * SAMPLE_RATE);
    }

    /// Keeps `extra` samples more in the buffer, if that is more than before (at most
    /// `MAX_EXTRA_MS`).
    fn raise_extra(&mut self, extra: f64) {
        let excess = extra.clamp(0.0, MAX_EXTRA_MS * 0.001 * SAMPLE_RATE);
        if excess > self.extra {
            self.filling += excess - self.extra;
            self.extra = excess;
            if self.played < SAMPLE_RATE {
                self.priming = true;
            }
        }
    }

    /// The target the buffer is heading for once filled up.
    fn full_target(&self) -> f64 {
        self.base_target + self.extra
    }

    fn smoothed_level(&self) -> f64 {
        if self.priming { self.level() } else { self.smoothed }
    }

    /// Fills every channel of `out` (interleaved) with the same sound.
    fn pull(&mut self, out: &mut [f32], channels: usize, now: f64) {
        self.pull_into(out, channels, 0..channels, now);
    }

    /// Fills only `sides`, some channels of `out`.
    pub(crate) fn pull_into(&mut self, out: &mut [f32], channels: usize, sides: Range<usize>, now: f64) {
        let silence = |out: &mut [f32]| {
            for frame in out.chunks_exact_mut(channels) {
                frame[sides.clone()].fill(0.0);
            }
        };
        let frames = out.len() / channels;
        if frames == 0 {
            return;
        }
        self.note_request(frames);
        let estimate = self.estimate(now);
        if self.priming {
            // Silent until the buffer is filled anyway: up to the whole target at once.
            self.filling = 0.0;
            self.target = self.full_target();
            // Real samples, not the estimate: after a shortage, the microphone may have stopped.
            if self.level() < self.target {
                silence(out);
                return;
            }
            // Start exactly on the target: the audio before is skipped (the output was silent
            // anyway), so the controller starts with no error to correct. Starting a few ms
            // above it would push the ratio up to the limit for seconds, and wind up the drift
            // estimate. The level stays at least one packet below the target, as in steady
            // state (the estimate counts the packet on its way).
            let floor = self.target - self.last_packet;
            let skip = (estimate - self.target).min(self.level() - floor).max(0.0).floor();
            self.read += skip as u64;
            self.priming = false;
            self.smoothed = self.estimate(now);
        }
        // A target raised late: it rises, and the output reads as much slower, so the level
        // follows it. Its smoothed value too, which would otherwise lag behind: the controller
        // sees no error, and learns no clock difference from it.
        let fill = self.filling.min(frames as f64 * FILL_RATE);
        self.filling -= fill;
        self.target = self.full_target() - self.filling;
        self.smoothed += fill;
        let estimate = self.estimate(now);
        let alpha = 1.0 - (-(frames as f64) / (LEVEL_SMOOTHING_S * SAMPLE_RATE)).exp();
        self.smoothed += alpha * (estimate - self.smoothed);
        if self.smoothed > self.target + MAX_EXCESS_MS * 0.001 * SAMPLE_RATE {
            self.read += (self.level() - self.target).max(0.0) as u64;
            self.smoothed = self.estimate(now);
            self.overruns += 1;
        }

        let error = (self.smoothed - self.target) / SAMPLE_RATE;
        let (felt, integral) = self.felt_error(error);
        let candidate = self.drift + integral * felt * frames as f64 / SAMPLE_RATE;
        let output = PROPORTIONAL_GAIN * felt + candidate;
        // Anti-windup: the integral stops growing while the ratio is at its limit, unless the
        // error pulls it back.
        if output.abs() <= MAX_RATIO_DEVIATION || output.signum() != error.signum() {
            self.drift = candidate;
        }
        let deviation = PROPORTIONAL_GAIN * felt + self.drift;
        self.ratio = 1.0 + deviation.clamp(-MAX_RATIO_DEVIATION, MAX_RATIO_DEVIATION) - fill / frames as f64;

        let needed = frames as f64 * self.ratio + self.frac + (HALF_TAPS + 1) as f64;
        if ((self.write - self.read) as f64) < needed {
            silence(out);
            self.shortage_pending = true;
            self.priming = true;
            return;
        }
        self.played += frames as f64;
        for frame in out.chunks_exact_mut(channels) {
            frame[sides.clone()].fill(self.sample_at());
            self.frac += self.ratio;
            let whole = self.frac.floor();
            self.read += whole as u64;
            self.frac -= whole;
        }
    }

    /// The input interpolated at `read + frac`.
    fn sample_at(&self) -> f32 {
        let position = self.frac * PHASES as f64;
        let phase = (position as usize).min(PHASES - 1);
        let t = (position - phase as f64) as f32;
        let (low, high) = self.table[phase * TAPS..(phase + 2) * TAPS].split_at(TAPS);
        let start = self.read - (HALF_TAPS as u64 - 1);
        let mut sum = 0.0f32;
        for (tap, (&a, &b)) in low.iter().zip(high).enumerate() {
            let sample = self.ring[(start + tap as u64) as usize & RING_MASK];
            sum += sample * (a + (b - a) * t);
        }
        sum
    }
}

/// Coefficients of the interpolation filter for each fractional position: tap `j` weighs the
/// sample at offset `j - (HALF_TAPS - 1)` from the read position. Each row sums to 1, so a
/// constant signal stays exactly constant.
fn interpolation_table() -> Vec<f32> {
    let mut table = Vec::with_capacity((PHASES + 1) * TAPS);
    for phase in 0..=PHASES {
        let frac = phase as f64 / PHASES as f64;
        let row: Vec<f64> = (0..TAPS)
            .map(|tap| {
                let x = tap as f64 - (HALF_TAPS as f64 - 1.0) - frac;
                let sinc = if x == 0.0 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                let r = x / HALF_TAPS as f64;
                let window = if r.abs() < 1.0 {
                    bessel_i0(KAISER_BETA * (1.0 - r * r).sqrt()) / bessel_i0(KAISER_BETA)
                } else {
                    0.0
                };
                sinc * window
            })
            .collect();
        let sum: f64 = row.iter().sum();
        table.extend(row.iter().map(|&c| (c / sum) as f32));
    }
    table
}

/// Modified Bessel function of the first kind, order 0 (for the Kaiser window).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let mut k = 1.0;
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

fn samples_in(ms: f64) -> usize {
    (ms * 0.001 * SAMPLE_RATE).round() as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, sine};
    use crate::preset::Preset;

    fn chain(text: &str) -> Chain {
        Chain::new(&Preset::parse(text).unwrap(), RATE).unwrap()
    }

    fn gain(db: f32) -> Chain {
        chain(&format!("[[effect]]\ntype = \"gain\"\ngain_db = {db}\n"))
    }

    /// A chain with a delay: a limiter that never acts on quiet audio (5 ms lookahead).
    fn delayed() -> Chain {
        chain("[[effect]]\ntype = \"limiter\"\n")
    }

    /// The samples queued for the output since the start.
    fn queued(engine: &Engine) -> Vec<f32> {
        let buffer = &engine.buffer;
        (RING_SIZE as u64..buffer.write)
            .map(|index| buffer.ring[index as usize & RING_MASK])
            .collect()
    }

    fn feed(engine: &mut Engine, input: &[f32], packet: usize) {
        let mut time = 0.0;
        for chunk in input.chunks(packet * engine.input_channels) {
            engine.captured(chunk, Duration::from_secs_f64(time), false);
            time += 0.01;
        }
    }

    #[test]
    fn a_sound_reaches_the_output_whatever_happens_to_the_voice() {
        // The noise filter, the level and the gate of this preset would erase a steady tone.
        let preset = crate::preset::find_preset("voice-clean", None)
            .unwrap()
            .load(crate::SAMPLE_RATE as f32)
            .unwrap();
        for (bypassed, resting) in [(false, false), (true, false), (false, true)] {
            let mut engine = Engine::new(Chain::new(&preset, crate::SAMPLE_RATE as f32).unwrap(), 1, 1);
            engine.set_bypass(bypassed);
            engine.set_resting(resting);
            engine.restart();
            let tone: Vec<f32> = (0..48_000).map(|n| 0.25 * (n as f32 * 0.13).sin()).collect();
            engine.apply(EngineCommand::Sound(BoardCommand::Play(crate::board::Play {
                number: 3,
                sound: std::sync::Arc::new(crate::board::Sound::new(&tone)),
                gain: 1.0,
                looped: false,
            })));
            let mut heard = Vec::new();
            let mut block = [0.0; 480];
            for packet in 0..120 {
                let now = Duration::from_millis(10 * packet);
                engine.captured(&[0.0; 480], now, false);
                engine.render(&mut block, now);
                heard.extend(block);
            }
            let power = heard.iter().map(|sample| sample * sample).sum::<f32>();
            let wanted = tone.iter().map(|sample| sample * sample).sum::<f32>();
            assert!((power / wanted - 1.0).abs() < 0.02, "{power} instead of {wanted}");
            assert_eq!(engine.take_ended_sound().map(|ended| ended.number), Some(3));
        }
    }

    #[test]
    fn a_muted_microphone_stops_the_effects_and_the_voice_comes_back_the_same() {
        let voice = crate::dsp::test_signals::speech(2.0);
        let mut input = voice.clone();
        input.resize(input.len() + 6 * RATE as usize, 0.0);
        let muted_until = input.len();
        input.extend_from_slice(&voice);

        let mut slot = Slot::new(chain(crate::preset::BUILTIN_PRESETS[0].1));
        let mut always = chain(crate::preset::BUILTIN_PRESETS[0].1);
        let wet = [1.0; 480];
        let mut difference = 0.0f32;
        let mut loudest = 0.0f32;
        for (index, block) in input.chunks(480).enumerate() {
            let mut out = vec![0.0; block.len()];
            slot.process(block, &wet[..block.len()], false, &mut out);
            let mut expected = block.to_vec();
            always.process(&mut expected);
            for (a, b) in out.iter().zip(&expected) {
                difference = difference.max((a - b).abs());
                loudest = loudest.max(b.abs());
            }
            if (index + 1) * 480 == muted_until {
                assert!(slot.silent >= SILENT_AFTER, "the effects stopped: {}", slot.silent);
            }
        }
        assert_eq!(slot.silent, 0, "the voice is back");
        // Within a dB, not to the last bit: the automatic effects heard more silence in one than in
        // the other, so they cut the voice in other blocks to measure it.
        assert!(difference < 0.12 * loudest, "{difference} for {loudest}");
        assert!(loudest > 0.1, "the voice went through: {loudest}");
    }

    #[test]
    fn mixes_to_mono_and_processes() {
        let mut engine = Engine::new(gain(6.0), 2, 2);
        let stereo: Vec<f32> = (0..2000).flat_map(|_| [0.5, 0.1]).collect();
        feed(&mut engine, &stereo, 700);
        let out = queued(&engine);
        assert_eq!(out.len(), 2000);
        let expected = 0.3 * 10f32.powf(6.0 / 20.0);
        assert!(out.iter().all(|&x| (x - expected).abs() < 1e-5), "{}", out[0]);
    }

    #[test]
    fn unheard_the_effects_rest_and_come_back_without_a_click() {
        let mut engine = Engine::new(gain(6.0), 1, 1);
        let second = vec![0.1; RATE as usize];
        let step = |samples: &[f32]| {
            let steps = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs());
            steps.fold(0.0, f32::max)
        };
        let louder = 0.1 * 10f32.powf(6.0 / 20.0);
        let mut heard = Vec::new();
        for resting in [false, true, false] {
            engine.set_resting(resting);
            for packet in second.chunks(480) {
                let from = engine.buffer.write;
                feed(&mut engine, packet, 480);
                heard.extend((from..engine.buffer.write).map(|at| engine.buffer.ring[at as usize & RING_MASK]));
            }
            let wanted = if resting { 0.1 } else { louder };
            assert!((heard[heard.len() - 1] - wanted).abs() < 1e-5);
            assert_eq!(engine.asleep, resting);
        }
        assert!(step(&heard) < 0.001, "{}", step(&heard));
        // Back at work, the effects first follow the voice of now, unheard.
        let back = 2 * RATE as usize;
        assert!((heard[back + engine.settle_samples / 2] - 0.1).abs() < 1e-5);
        // New streams while it rests: the effects are ready all the same.
        engine.set_resting(true);
        engine.restart();
        assert!(engine.resting && !engine.asleep);
    }

    #[test]
    fn bypass_crossfades_to_the_input_delayed_like_the_chain() {
        let mut engine = Engine::new(delayed(), 1, 2);
        let latency = engine.active.chain.latency();
        assert!(latency > 200);
        let input = sine(440.0, 0.25, 0.5);
        let half = input.len() / 2;
        feed(&mut engine, &input[..half], 480);
        engine.set_bypass(true);
        feed(&mut engine, &input[half..], 480);
        let out = queued(&engine);
        // Well after the fade: exactly the input, delayed like the processed audio was.
        for n in half + 2 * engine.fade_samples..input.len() {
            assert!((out[n] - input[n - latency]).abs() < 1e-6, "sample {n}");
        }
        // The limiter does not act on this quiet sine: processed and dry are the same signal,
        // so the crossfade cannot be heard (no step anywhere).
        let largest_step = out.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max);
        let sine_step = 0.25 * std::f32::consts::TAU * 440.0 / RATE;
        assert!(largest_step <= sine_step * 1.01, "{largest_step} > {sine_step}");
    }

    #[test]
    fn a_new_chain_settles_then_crossfades() {
        let mut engine = Engine::new(gain(0.0), 1, 1);
        let input = vec![0.5f32; 48_000];
        feed(&mut engine, &input[..4800], 480);
        engine.swap_chain(gain(-6.0));
        feed(&mut engine, &input[4800..], 480);
        let out = queued(&engine);
        let settle = engine.settle_samples;
        let fade = engine.fade_samples;
        // Old level while the new chain settles, new level after the fade, monotonic between.
        assert!(out[..4800 + settle].iter().all(|&x| (x - 0.5).abs() < 1e-6));
        let new_level = 0.5 * 10f32.powf(-6.0 / 20.0);
        assert!(
            out[4800 + settle + fade..]
                .iter()
                .all(|&x| (x - new_level).abs() < 1e-6)
        );
        assert!(
            out[4800 + settle..4800 + settle + fade]
                .windows(2)
                .all(|p| p[1] <= p[0])
        );
        // The old chain comes back to be dropped, once.
        assert!(engine.take_retired().is_some());
        assert!(engine.take_retired().is_none());
        assert!(engine.incoming.is_none());
    }

    #[test]
    fn a_second_swap_replaces_the_one_in_progress() {
        let mut engine = Engine::new(gain(0.0), 1, 1);
        engine.swap_chain(gain(-6.0));
        feed(&mut engine, &[0.5; 480], 480);
        engine.swap_chain(gain(-12.0));
        assert!(engine.take_retired().is_some(), "the -6 dB chain never played");
        feed(&mut engine, &vec![0.5; 24_000], 480);
        let level = queued(&engine).last().copied().unwrap();
        assert!((level - 0.5 * 10f32.powf(-12.0 / 20.0)).abs() < 1e-6);
        assert!(engine.take_retired().is_some(), "the original chain");
    }

    #[test]
    fn stage_changes_go_to_the_newest_chain() {
        let mut engine = Engine::new(gain(0.0), 1, 1);
        engine.swap_chain(gain(-6.0));
        // Meant for the -6 dB chain, still settling: switched off, it lets the input through.
        engine.set_stage_on(0, false);
        engine.retune_stage(
            0,
            &crate::preset::EffectSettings::Gain(crate::dsp::GainSettings {
                enabled: true,
                gain_db: -12.0,
            }),
        );
        feed(&mut engine, &vec![0.5; 24_000], 480);
        assert!((queued(&engine).last().copied().unwrap() - 0.5).abs() < 1e-6);
        assert!(matches!(engine.take_retired(), Some(Retired::Chain(_))));
        engine.replace_stage(0, Box::new(crate::dsp::Gain::new(&Default::default(), RATE)));
        assert!(
            matches!(engine.take_retired(), Some(Retired::Effect(_))),
            "a stage off takes its new effect at once"
        );
        engine.set_stage_on(0, true);
        feed(&mut engine, &vec![0.5; 24_000], 480);
        assert!(
            (queued(&engine).last().copied().unwrap() - 0.5).abs() < 1e-6,
            "0 dB, on"
        );
    }

    #[test]
    fn the_interpolator_is_exact_on_samples_and_flat_up_to_18_khz() {
        let table = interpolation_table();
        // Row 0 (no fraction) is a unit impulse on the read position: samples pass untouched.
        for (tap, &c) in table[..TAPS].iter().enumerate() {
            let expected = if tap == HALF_TAPS - 1 { 1.0 } else { 0.0 };
            assert!((c - expected).abs() < 1e-7, "tap {tap}: {c}");
        }
        // Halfway between samples (the worst case), the error stays below -55 dB of the
        // signal up to 18 kHz.
        for frequency in [1000.0, 8000.0, 12_000.0, 16_000.0, 18_000.0] {
            let mut buffer = DriftBuffer::new(BUFFER_TARGET_MS);
            let omega = std::f64::consts::TAU * frequency / SAMPLE_RATE;
            let signal: Vec<f32> = (0..1000).map(|n| (0.5 * (omega * n as f64).sin()) as f32).collect();
            buffer.push(&signal);
            let mut error = 0.0f64;
            for n in 100..900u64 {
                buffer.read = RING_SIZE as u64 + n;
                buffer.frac = 0.5;
                let exact = 0.5 * (omega * (n as f64 + 0.5)).sin();
                error = error.max((f64::from(buffer.sample_at()) - exact).abs());
            }
            let db = 20.0 * (error / 0.5).log10();
            assert!(db < -55.0, "{frequency} Hz: error at {db} dB");
        }
    }

    /// How the simulated output takes audio.
    #[derive(Clone, Copy)]
    enum Output {
        /// 10 ms every 10 ms, like headphones.
        Regular,
        /// Like VB-CABLE: now and then (every `mean_s` seconds on average) it takes 20 ms at
        /// once, and later nothing for a period, then 20 ms again…
        Irregular { mean_s: f64 },
    }

    /// What happened during a simulated run.
    struct Run {
        output: Vec<f32>,
        engine: Engine,
        /// The largest drift the controller believed in.
        largest_drift: f64,
        /// The largest deviation of the ratio from the clock difference, after `settled_s`.
        largest_wobble_ppm: f64,
    }

    fn run_clocks(drift_ppm: f64, jitter_ms: f64, seconds: f64) -> (Vec<f32>, Engine, f64) {
        let run = simulate(drift_ppm, jitter_ms, seconds, Output::Regular, seconds);
        (run.output, run.engine, run.largest_drift)
    }

    /// Two clocks `drift_ppm` apart, each delivering or taking 10 ms packets, with up to
    /// `jitter_ms` of scheduling delay.
    fn simulate(drift_ppm: f64, jitter_ms: f64, seconds: f64, kind: Output, settled_s: f64) -> Run {
        run_engine(
            Engine::new(chain(""), 1, 1),
            drift_ppm,
            jitter_ms,
            seconds,
            kind,
            settled_s,
        )
    }

    /// `simulate`, with this engine.
    fn run_engine(
        mut engine: Engine,
        drift_ppm: f64,
        jitter_ms: f64,
        seconds: f64,
        kind: Output,
        settled_s: f64,
    ) -> Run {
        // Computed in f64: in f32, the phase of a sine loses precision after a few seconds.
        let input: Vec<f32> = (0..((seconds + 1.0) * SAMPLE_RATE) as usize)
            .map(|n| (0.5 * (std::f64::consts::TAU * 440.0 * n as f64 / SAMPLE_RATE).sin()) as f32)
            .collect();
        let capture_period = 0.01 / (1.0 + drift_ppm * 1e-6);
        let render_period = 0.01;
        let (mut next_capture, mut next_render) = (0.0, 0.004);
        let mut state = 12_345u32;
        let mut jitter = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(state >> 8) / f64::from(1u32 << 24) * jitter_ms * 0.001
        };
        let mut position = 0;
        let mut largest_drift = 0.0f64;
        let mut largest_wobble_ppm = 0.0f64;
        let mut output = Vec::new();
        let mut packet = vec![0.0f32; 960];
        // Irregular output: whether it is a period ahead of its regular pace.
        let mut ahead = false;
        let mut lumps = 7_654_321u32;
        let mut lump = |mean_s: f64| {
            lumps = lumps.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(lumps >> 8) / f64::from(1u32 << 24) < 0.01 / mean_s
        };
        while next_render < seconds {
            let capture_time = next_capture + jitter();
            let render_time = next_render + jitter();
            if capture_time <= render_time {
                engine.captured(
                    &input[position..position + 480],
                    Duration::from_secs_f64(capture_time),
                    false,
                );
                position += 480;
                next_capture += capture_period;
            } else {
                let frames = match kind {
                    Output::Irregular { mean_s } if lump(mean_s) => {
                        ahead = !ahead;
                        if ahead { 960 } else { 0 }
                    }
                    _ => 480,
                };
                // Windows does not call for nothing.
                if frames > 0 {
                    engine.render(&mut packet[..frames], Duration::from_secs_f64(render_time));
                    output.extend_from_slice(&packet[..frames]);
                }
                largest_drift = largest_drift.max(engine.buffer.drift_ppm().abs());
                if next_render > settled_s {
                    let wobble = ((engine.buffer.ratio - 1.0) * 1e6 - drift_ppm).abs();
                    largest_wobble_ppm = largest_wobble_ppm.max(wobble);
                }
                next_render += render_period;
            }
        }
        Run {
            output,
            engine,
            largest_drift,
            largest_wobble_ppm,
        }
    }

    /// Shortages counted, and the one waiting for the next packet.
    fn shortages(engine: &Engine) -> u32 {
        engine.buffer.underruns + u32::from(engine.buffer.shortage_pending)
    }

    #[test]
    fn an_irregular_output_gets_more_buffer_and_a_gentler_controller() {
        // VB-CABLE-like jolts, with a microphone as far from it as measured (4 ppm), a few
        // hundred ppm, and the extreme of the clock tests; then rarer jolts, the first one
        // often after the start. The jolts barely move the clock difference learned, nor the
        // ratio (with the full gains, every 0.7 s: 54 ppm off, the ratio wobbling by 1900 ppm).
        // Rare jolts leave the output a period ahead or behind for seconds, as a clock
        // difference would: the controller follows them a little more.
        let cases = [
            (4.0, 0.7, 10.0),
            (200.0, 0.7, 10.0),
            (-1000.0, 0.7, 20.0),
            (4.0, 3.0, 80.0),
        ];
        for (drift_ppm, mean_s, tolerance_ppm) in cases {
            let run = simulate(drift_ppm, 1.0, 90.0, Output::Irregular { mean_s }, 30.0);
            let buffer = &run.engine.buffer;
            assert_eq!(buffer.target, 35.0 * 48.0, "{drift_ppm} ppm");
            assert_eq!(shortages(&run.engine), 0, "{drift_ppm} ppm");
            let learned = buffer.drift_ppm();
            assert!(
                (learned - drift_ppm).abs() < tolerance_ppm,
                "{drift_ppm} ppm, a jolt every {mean_s} s: learned as {learned}"
            );
            assert!(
                run.largest_wobble_ppm < 1200.0,
                "{drift_ppm} ppm: the ratio wobbled by {} ppm",
                run.largest_wobble_ppm
            );
        }
    }

    #[test]
    fn a_jolt_raises_the_buffer_at_once_early_and_without_a_gap_later() {
        for (jolt_step, fills_up_at_once) in [(30, true), (300, false)] {
            let mut engine = Engine::new(chain(""), 1, 1);
            let mut out = vec![0.0f32; 960];
            let mut heard = Vec::new();
            for step in 0..4000 {
                let time = f64::from(step) * 0.01;
                engine.captured(&[0.25; 480], Duration::from_secs_f64(time), false);
                // Once, the output takes two periods at once, then nothing the next time (as
                // VB-CABLE does).
                let frames = match step - jolt_step {
                    0 => 960,
                    1 => continue,
                    _ => 480,
                };
                engine.render(&mut out[..frames], Duration::from_secs_f64(time + 0.001));
                heard.extend_from_slice(&out[..frames]);
            }
            let buffer = &engine.buffer;
            assert_eq!(buffer.target, 35.0 * 48.0);
            assert_eq!(shortages(&engine), 0);
            let start = heard.iter().position(|&x| x != 0.0).unwrap();
            let gap = heard[start..].contains(&0.0);
            assert_eq!(gap, fills_up_at_once, "jolt at step {jolt_step}");
            let level_ms = buffer.smoothed / 48.0;
            assert!((level_ms - 35.0).abs() < 1.0, "jolt at step {jolt_step}: {level_ms} ms");
            // The rise is not taken for a clock difference (both clocks are the same here).
            let learned = buffer.drift_ppm();
            assert!(learned.abs() < 10.0, "jolt at step {jolt_step}: learned {learned} ppm");
        }
    }

    #[test]
    fn an_output_known_to_be_irregular_starts_with_its_buffer() {
        // The output asks just before the microphone's next packet (the buffer at its lowest),
        // and its first jolt comes after the first second: without the extra buffer from
        // before, it runs short once.
        for (remembered_ms, shortages_expected) in [(0.0, 1), (10.0, 0)] {
            let mut engine = Engine::new(chain(""), 1, 1);
            engine.expect_irregular_output(remembered_ms);
            assert_eq!(engine.buffer_target_ms(), BUFFER_TARGET_MS + remembered_ms);
            let mut out = vec![0.0f32; 960];
            for step in 0..400 {
                let time = f64::from(step) * 0.01;
                engine.captured(&[0.25; 480], Duration::from_secs_f64(time), false);
                let frames = match step - 150 {
                    0 => 960,
                    1 => continue,
                    _ => 480,
                };
                engine.render(&mut out[..frames], Duration::from_secs_f64(time + 0.009));
            }
            assert_eq!(engine.buffer_target_ms(), 35.0, "{remembered_ms} ms remembered");
            assert_eq!(shortages(&engine), shortages_expected, "{remembered_ms} ms remembered");
        }
        // Whatever the settings file says, at most `MAX_EXTRA_MS`.
        let mut engine = Engine::new(chain(""), 1, 1);
        engine.expect_irregular_output(1000.0);
        assert_eq!(engine.buffer_target_ms(), BUFFER_TARGET_MS + MAX_EXTRA_MS);
    }

    #[test]
    fn a_low_delay_holds_with_little_jitter() {
        for drift_ppm in [-300.0, -100.0, 4.0, 100.0, 300.0] {
            let mut engine = Engine::new(chain(""), 1, 1);
            engine.keep_delay_low();
            assert_eq!(engine.buffer_target_ms(), LOW_DELAY_TARGET_MS);
            let run = run_engine(engine, drift_ppm, 1.0, 60.0, Output::Regular, 60.0);
            assert_eq!(shortages(&run.engine), 0, "{drift_ppm} ppm");
            assert_eq!(run.engine.buffer_target_ms(), LOW_DELAY_TARGET_MS, "{drift_ppm} ppm");
        }
    }

    #[test]
    fn follows_clock_drift_without_shortage_or_click() {
        for (drift_ppm, jitter_ms) in [(400.0, 0.0), (-1000.0, 2.0), (60.0, 3.0)] {
            let (output, engine, _) = run_clocks(drift_ppm, jitter_ms, 40.0);
            let buffer = &engine.buffer;
            // A regular output keeps the base buffer.
            assert_eq!(buffer.target, BUFFER_TARGET_MS * 48.0, "{drift_ppm} ppm");
            assert_eq!(buffer.underruns, 0, "{drift_ppm} ppm");
            assert_eq!(buffer.overruns, 0, "{drift_ppm} ppm");
            let measured_ppm = buffer.drift_ppm();
            assert!(
                (measured_ppm - drift_ppm).abs() < 0.1 * drift_ppm.abs() + 30.0,
                "{drift_ppm} ppm measured as {measured_ppm}"
            );
            let level_ms = buffer.smoothed / SAMPLE_RATE * 1000.0;
            assert!(
                (level_ms - BUFFER_TARGET_MS).abs() < 2.0,
                "{drift_ppm} ppm: {level_ms} ms"
            );
            // After the start, a clean sine: no step larger than the sine's own (a dropped or
            // repeated sample, or silence, would make one).
            let start = output.iter().position(|&x| x != 0.0).unwrap();
            let sine_step = 0.5 * std::f32::consts::TAU * 440.0 / RATE;
            let largest = output[start + 100..]
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .fold(0.0, f32::max);
            assert!(
                largest < sine_step * 1.02,
                "{drift_ppm} ppm: step {largest} > {sine_step}"
            );
        }
    }

    #[test]
    fn starts_on_the_target_without_a_transient() {
        // Same clock on both sides (two USB devices on one computer): the drift estimate must
        // stay near zero from the start, not climb while the start-up excess drains.
        let (_, engine, largest_drift) = run_clocks(0.0, 0.0, 20.0);
        assert!(largest_drift < 20.0, "drift estimate went up to {largest_drift} ppm");
        assert_eq!(engine.buffer.underruns, 0);
    }

    #[test]
    fn a_shortage_gives_silence_then_recovers() {
        let mut engine = Engine::new(chain(""), 1, 1);
        let mut out = [1.0f32; 480];
        engine.render(&mut out, Duration::ZERO);
        assert!(out.iter().all(|&x| x == 0.0), "silent while filling up");
        assert_eq!(engine.buffer.underruns, 0, "filling up is not a shortage");
        let mut time = 0.0;
        for _ in 0..10 {
            engine.captured(&[0.25; 480], Duration::from_secs_f64(time), false);
            engine.render(&mut out, Duration::from_secs_f64(time + 0.005));
            time += 0.01;
        }
        assert!(out.iter().all(|&x| (x - 0.25).abs() < 1e-6));
        // The microphone stops: the output runs short, once, and waits.
        for _ in 0..5 {
            engine.render(&mut out, Duration::from_secs_f64(time));
            time += 0.01;
        }
        assert!(out.iter().all(|&x| x == 0.0));
        // Counted once the microphone goes on: had it gone away, it would not be a glitch.
        assert_eq!(engine.buffer.underruns, 0);
        for _ in 0..10 {
            engine.captured(&[0.25; 480], Duration::from_secs_f64(time), false);
            engine.render(&mut out, Duration::from_secs_f64(time + 0.005));
            time += 0.01;
        }
        assert!(out.iter().all(|&x| (x - 0.25).abs() < 1e-6));
        assert_eq!(engine.buffer.underruns, 1);
    }

    #[test]
    fn a_driver_s_nonsense_does_not_stay_in_the_voice() {
        for name in ["voice-clean", "broadcast", "raw"] {
            let preset = crate::preset::find_preset(name, None).unwrap().load(48_000.0).unwrap();
            let mut engine = Engine::new(Chain::new(&preset, 48_000.0).unwrap(), 2, 2);
            let mut out = [0.0f32; 960];
            for step in 0..200u32 {
                let mut packet: Vec<f32> = (0..960)
                    .map(|at| ((at / 2 + step * 480) as f32 * 0.03).sin() * 0.1)
                    .collect();
                if step == 20 {
                    packet[..6].copy_from_slice(&[f32::NAN, 0.1, f32::INFINITY, 0.0, f32::MAX, f32::NEG_INFINITY]);
                }
                let time = f64::from(step) * 0.01;
                engine.captured(&packet, Duration::from_secs_f64(time), false);
                engine.render(&mut out, Duration::from_secs_f64(time + 0.005));
                assert!(out.iter().all(|sample| sample.is_finite()), "{name}, packet {step}");
            }
        }
    }

    #[test]
    fn restarts_on_new_streams_without_the_audio_from_before() {
        let mut engine = Engine::new(delayed(), 1, 1);
        let mut out = [0.0f32; 480];
        let mut time = 0.0;
        for _ in 0..50 {
            engine.captured(&[0.25; 480], Duration::from_secs_f64(time), false);
            engine.render(&mut out, Duration::from_secs_f64(time + 0.005));
            time += 0.01;
        }
        assert!(out.iter().all(|&x| (x - 0.25).abs() < 1e-6));
        // The microphone is unplugged: the output runs short, which is the unplug itself,
        // not a glitch.
        engine.render(&mut out, Duration::from_secs_f64(time));

        // It comes back: new streams, whose time starts from zero again.
        engine.restart();
        let mut heard = Vec::new();
        let mut time = 0.0;
        for _ in 0..50 {
            engine.captured(&[0.0; 480], Duration::from_secs_f64(time), false);
            engine.render(&mut out, Duration::from_secs_f64(time + 0.005));
            heard.extend_from_slice(&out);
            time += 0.01;
        }
        // Nothing from before plays: neither what was queued nor what the chain held.
        assert!(heard.iter().all(|&x| x == 0.0));
        for _ in 0..20 {
            engine.captured(&[0.5; 480], Duration::from_secs_f64(time), false);
            engine.render(&mut out, Duration::from_secs_f64(time + 0.005));
            time += 0.01;
        }
        assert!(out.iter().all(|&x| (x - 0.5).abs() < 1e-6));
        // Neither the unplug nor the restart counts as a shortage.
        assert_eq!(engine.buffer.underruns, 0);
        assert_eq!(engine.buffer.overruns, 0);
    }

    #[test]
    fn a_stalled_output_drops_the_excess() {
        let mut engine = Engine::new(chain(""), 1, 1);
        let mut time = 0.0;
        let mut out = [0.0f32; 480];
        for _ in 0..200 {
            engine.captured(&[0.1; 480], Duration::from_secs_f64(time), false);
            time += 0.01;
        }
        engine.render(&mut out, Duration::from_secs_f64(time));
        // Two seconds queued: more than the ring holds, so the oldest audio was dropped.
        assert!(engine.buffer.overruns >= 1);
        assert!(engine.buffer.level() <= engine.buffer.target + 1.0);
    }

    #[test]
    fn reports_every_second() {
        let mut engine = Engine::new(gain(-6.0), 1, 1);
        feed(&mut engine, &vec![0.5; 47_520], 480);
        assert!(engine.take_meter().is_none());
        engine.captured(&[0.5; 480], Duration::from_secs(1), true);
        let meter = engine.take_meter().unwrap();
        assert!((meter.input_peak_dbfs - -6.02).abs() < 0.01);
        assert!((meter.output_peak_dbfs - -12.02).abs() < 0.01);
        assert_eq!(meter.discontinuities, 1);
        assert!(!meter.bypassed);
        assert!(engine.take_meter().is_none());
    }

    #[test]
    fn measures_levels_only_while_watched() {
        let mut engine = Engine::new(gain(-6.0), 1, 1);
        feed(&mut engine, &[0.5; 4800], 480);
        assert!(engine.take_levels().is_none(), "nobody watches: nothing measured");

        engine.watch_levels(true);
        // 30 ms of loud audio then 10 ms of quiet: one window of 40 ms, its peak the loud part.
        feed(&mut engine, &[0.5; 1440], 480);
        assert!(engine.take_levels().is_none(), "the window is not complete yet");
        feed(&mut engine, &[0.1; 480], 480);
        let levels = engine.take_levels().unwrap();
        assert!((levels.input_peak_dbfs - -6.02).abs() < 0.01);
        assert!((levels.output_peak_dbfs - -12.02).abs() < 0.01);
        assert!(engine.take_levels().is_none(), "a new window starts");

        // Bypassed, the output is the microphone itself.
        engine.set_bypass(true);
        feed(&mut engine, &[0.25; 4800], 480);
        while engine.take_levels().is_some() {}
        feed(&mut engine, &[0.25; 1920], 480);
        let levels = engine.take_levels().unwrap();
        assert!((levels.output_peak_dbfs - levels.input_peak_dbfs).abs() < 0.01);

        engine.watch_levels(false);
        feed(&mut engine, &[0.5; 1920], 480);
        assert!(engine.take_levels().is_none());
    }

    #[test]
    fn a_new_preset_starts_with_what_is_known_of_the_voice() {
        // A quiet microphone: 300 ms of sound, 200 ms of silence, again and again.
        let voice = |seconds: usize| -> Vec<f32> {
            let mut audio = crate::dsp::test_signals::noise(0.005, seconds as f32, 3);
            for (index, sample) in audio.iter_mut().enumerate() {
                if index % 24_000 >= 14_400 {
                    *sample = 0.0;
                }
            }
            audio
        };
        let leveled = || chain("[[effect]]\ntype = \"leveler\"");
        let mut engine = Engine::new(leveled(), 1, 1);
        for packet in voice(8).chunks(480) {
            engine.process_chunk(packet, packet.len());
        }
        let gain_db = engine.active.chain.auto_gain_db().unwrap();
        assert!(gain_db > 10.0, "{gain_db}");
        // Through a preset without a level (to compare), then back: not learned again.
        for next in [chain(""), leveled()] {
            engine.swap_chain(next);
            for packet in voice(1).chunks(480) {
                engine.process_chunk(packet, packet.len());
            }
        }
        let after_db = engine.active.chain.auto_gain_db().unwrap();
        assert!((after_db - gain_db).abs() < 1.0, "{after_db} {gain_db}");
        // Another microphone: nothing is known.
        engine.recall(&VoiceMemory::default());
        assert_eq!(engine.active.chain.auto_gain_db(), Some(0.0));
    }
}
