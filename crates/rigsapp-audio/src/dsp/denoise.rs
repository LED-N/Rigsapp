use nnnoiseless::DenoiseState;
use serde::Deserialize;

use super::whine::WhineFilter;
use super::{DbFactor, Effect, GLIDE_MS, VoiceMemory, glide, smoothing};
use crate::level::dry_share;
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// Samples per RNNoise frame.
const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Total delay: the frame being collected, plus the lag of RNNoise itself.
pub const LATENCY: usize = 2 * FRAME;

/// RNNoise expects 16-bit sample values, not -1..1.
const PCM_SCALE: f32 = 32_768.0;

/// RNNoise frames per second.
const FRAMES_PER_SECOND: f32 = 100.0;

/// How fast the voice gate opens (time constant): quick, since the verdict comes early.
const GATE_ATTACK_MS: f32 = 1.0;

/// A word: this many frames in a row at that probability. Any other sound taken for a voice,
/// followed by `APART_FRAMES` without one, makes the voice gate careful for `CAREFUL_FRAMES`:
/// it then opens from `CAREFUL_THRESHOLD`, and holds for `CAREFUL_HOLD_FRAMES` at most.
const WORD: f32 = 0.9;
const WORD_FRAMES: u32 = 12;
const APART_FRAMES: u32 = 10;
const CAREFUL_FRAMES: u32 = 500;
const CAREFUL_THRESHOLD: f32 = 0.8;
const CAREFUL_HOLD_FRAMES: u32 = 20;

/// How far the noise must be under the voice, in dB, for nothing to be removed; and the
/// distance under which the noise is removed as much as asked.
const CLEAN_DB: f32 = 45.0;
const NOISY_DB: f32 = 35.0;
/// How sure RNNoise must be for a frame to count as voice, and as noise.
const SURE_VOICE: f32 = 0.8;
const SURE_NOISE: f32 = 0.1;
/// Frames without voice before what is heard is taken for noise: the end of a word, which
/// RNNoise no longer takes for voice, is not.
const AFTER_VOICE_FRAMES: u32 = 20;
/// The original voice is only kept while someone speaks: how sure RNNoise must be, how long it
/// lasts after, in frames, and how fast it then goes, per frame. Between the words, RNNoise's
/// own output is heard, without the keyboard or whatever else happens then.
const SPEAKING: f32 = 0.8;
const SPEAKING_HOLD_FRAMES: u32 = 10;
const SPEAKING_RELEASE: f32 = 0.1;
/// Frames of voice, and of noise, heard before the original voice is kept.
const KNOWN_FRAMES: u32 = 100;
/// How fast the levels of the voice and of the noise are followed, in frames.
const ROOM_FRAMES: f32 = 300.0;
/// How fast the original voice comes in or goes, per frame.
const ROOM_GLIDE: f32 = 0.03;

/// Quieter than this, in dBFS, is silence.
const SILENCE_DB: f32 = -110.0;

/// Frames quieter than this (mean square: -100 dBFS), this many in a row (half a second), and
/// RNNoise rests, if the voice gate lowers what is heard by `RESTING_GATE_DB` at least.
const RESTING_POWER: f32 = 1e-10;
const RESTING_AFTER: u32 = 50;
const RESTING_GATE_DB: f32 = 20.0;

/// The levels of the voice and of the noise around it, told apart by RNNoise. The voice's is an
/// average in dB; the noise's is one of power, so that a few key strokes among silences count
/// for what is heard of them.
struct Room {
    voice_db: f32,
    noise_power: f32,
    /// Frames since the last one with some voice in it.
    quiet_frames: u32,
    /// Frames since the last one RNNoise takes for voice.
    since_spoken: u32,
    /// How much someone is speaking now, from 0 to 1.
    speaking: f32,
    voice_frames: u32,
    noise_frames: u32,
    /// Share kept until both are known: what was remembered, else none.
    before: f32,
    /// Share of the original voice kept because there is little noise, from 0 to 1.
    clean: f32,
}

impl Room {
    /// `before`: the share kept the last time, on this microphone.
    fn new(before: f32) -> Self {
        Self {
            voice_db: 0.0,
            noise_power: 0.0,
            quiet_frames: 0,
            since_spoken: 0,
            speaking: 0.0,
            voice_frames: 0,
            noise_frames: 0,
            before,
            clean: before,
        }
    }

    /// A frame of `power` (mean square) RNNoise gave this probability of voice.
    fn frame(&mut self, power: f32, voice_probability: f32) {
        self.since_spoken = if voice_probability >= SPEAKING {
            0
        } else {
            self.since_spoken.saturating_add(1)
        };
        if self.since_spoken == 0 {
            self.speaking = 1.0;
        } else if self.since_spoken > SPEAKING_HOLD_FRAMES {
            self.speaking = (self.speaking - SPEAKING_RELEASE).max(0.0);
        }
        self.quiet_frames = if voice_probability <= SURE_NOISE {
            self.quiet_frames.saturating_add(1)
        } else {
            0
        };
        // The plain average of the first frames, then of the latest ones.
        if voice_probability >= SURE_VOICE {
            self.voice_frames = self.voice_frames.saturating_add(1);
            let power_db = (10.0 * power.max(1e-12).log10()).max(SILENCE_DB);
            self.voice_db += (power_db - self.voice_db) / (self.voice_frames as f32).min(ROOM_FRAMES);
        } else if self.quiet_frames > AFTER_VOICE_FRAMES {
            self.noise_frames = self.noise_frames.saturating_add(1);
            self.noise_power += (power - self.noise_power) / (self.noise_frames as f32).min(ROOM_FRAMES);
        } else {
            return;
        }
        let wanted = self.share().unwrap_or(self.before);
        self.clean += (wanted - self.clean) * ROOM_GLIDE;
    }

    /// Share of the original voice to keep, once enough of the voice and of the noise is heard.
    fn share(&self) -> Option<f32> {
        (self.voice_frames >= KNOWN_FRAMES && self.noise_frames >= KNOWN_FRAMES).then(|| {
            let noise_db = 10.0 * self.noise_power.max(1e-12).log10();
            let apart_db = self.voice_db - noise_db;
            ((apart_db - NOISY_DB) / (CLEAN_DB - NOISY_DB)).clamp(0.0, 1.0)
        })
    }
}

/// `type = "denoise"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DenoiseSettings {
    pub enabled: bool,
    /// Most the noise is lowered, in dB: some of the original signal is mixed back so that the
    /// noise never drops more than this (lower values sound more natural; 100: as much as
    /// RNNoise can).
    pub max_reduction_db: f32,
    /// Voice gate: how much everything is lowered while RNNoise hears no voice, in dB
    /// (0: no voice gate).
    pub gate_reduction_db: f32,
    /// How sure RNNoise must be that it hears a voice for the gate to open, from 0 to 1.
    pub gate_threshold: f32,
    /// How long the gate stays open after the voice stopped.
    pub gate_hold_ms: f32,
    /// How fast the gate closes once the hold time is over (time constant).
    pub gate_release_ms: f32,
}

impl Default for DenoiseSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_reduction_db: 100.0,
            gate_reduction_db: 0.0,
            gate_threshold: 0.15,
            gate_hold_ms: 200.0,
            gate_release_ms: 100.0,
        }
    }
}

impl DenoiseSettings {
    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        if sample_rate != 48_000.0 {
            return Err(format!("only works at 48000 Hz (got {sample_rate} Hz)"));
        }
        check_specs(Self::SPECS, |key| self.get(key), sample_rate)
    }
}

settings_fields!(DenoiseSettings {
    max_reduction_db: Db, 0.0, 100.0, 1.0, main;
    gate_reduction_db: Db, 0.0, 100.0, 1.0;
    gate_threshold: Probability, 0.0, 1.0, 0.01, main;
    gate_hold_ms: Ms, 0.0, 2000.0, 10.0;
    gate_release_ms: Ms, 1.0, 5000.0, 1.0, log;
});

/// Whether the sounds RNNoise takes for a voice, or nearly, turn out to be one.
#[derive(Default)]
struct Doubt {
    /// The sound going on: whether there is one, its frames in a row as sure as a word's now and
    /// at most, and the frames since it was last heard.
    heard: bool,
    sure_frames: u32,
    most_sure_frames: u32,
    apart_frames: u32,
    /// Frames left to be careful for.
    careful_left: u32,
}

impl Doubt {
    /// A frame of this probability, `threshold` and above being a sound that opens the gate.
    /// Returns whether to be careful now.
    fn frame(&mut self, voice_probability: f32, threshold: f32) -> bool {
        self.careful_left = self.careful_left.saturating_sub(1);
        self.sure_frames = if voice_probability >= WORD {
            self.sure_frames.saturating_add(1)
        } else {
            0
        };
        self.most_sure_frames = self.most_sure_frames.max(self.sure_frames);
        if voice_probability >= threshold {
            self.heard = true;
            self.apart_frames = 0;
        } else if self.heard {
            self.apart_frames += 1;
            if self.apart_frames > APART_FRAMES {
                if self.most_sure_frames < WORD_FRAMES {
                    self.careful_left = CAREFUL_FRAMES;
                }
                self.heard = false;
                self.most_sure_frames = 0;
            }
        }
        self.careful_left > 0
    }

    /// Whether the sound going on is a word, or followed one closely.
    fn is_voice(&self) -> bool {
        self.heard && self.most_sure_frames >= WORD_FRAMES
    }
}

/// Lowers the output while RNNoise hears no voice. Its state changes once per frame, with
/// RNNoise's verdict; its gain glides from sample to sample. With no reduction, it does
/// nothing (`in_use`).
struct VoiceGate {
    threshold: f32,
    floor_db: f32,
    hold_frames: u32,
    hold_left: u32,
    doubt: Doubt,
    attack: f32,
    release: f32,
    target_db: f32,
    /// Gain applied now, in dB (0: open).
    gain_db: f32,
    factor: DbFactor,
}

impl VoiceGate {
    /// The gate starts closed: it opens as soon as RNNoise hears a voice.
    fn new(settings: &DenoiseSettings, sample_rate: f32) -> Self {
        let floor_db = -settings.gate_reduction_db;
        let mut gate = Self {
            threshold: 0.0,
            floor_db,
            hold_frames: 0,
            hold_left: 0,
            doubt: Doubt::default(),
            attack: smoothing(GATE_ATTACK_MS, sample_rate),
            release: 0.0,
            target_db: floor_db,
            gain_db: floor_db,
            factor: DbFactor::new(),
        };
        gate.retune(settings, sample_rate);
        gate
    }

    /// New settings: the gain glides from where it is.
    fn retune(&mut self, settings: &DenoiseSettings, sample_rate: f32) {
        self.threshold = settings.gate_threshold;
        self.floor_db = -settings.gate_reduction_db;
        self.hold_frames = (settings.gate_hold_ms * 0.001 * FRAMES_PER_SECOND).round() as u32;
        self.hold_left = self.hold_left.min(self.hold_frames);
        self.release = smoothing(settings.gate_release_ms, sample_rate);
        if self.target_db < 0.0 {
            self.target_db = self.floor_db;
        }
    }

    /// Whether it lowers anything: a reduction is set, or the gain is still coming back up
    /// from one.
    fn in_use(&self) -> bool {
        self.floor_db < 0.0 || self.gain_db < -1e-4
    }

    /// Whether it is closed, and low enough for what it lets through not to matter.
    fn closed(&self) -> bool {
        self.gain_db == self.floor_db && self.floor_db <= -RESTING_GATE_DB
    }

    /// RNNoise's verdict on the frame about to come out (and on the next one).
    fn frame(&mut self, voice_probability: f32) {
        let careful = self.doubt.frame(voice_probability, self.threshold);
        let (threshold, hold_frames) = if careful {
            (
                self.threshold.max(CAREFUL_THRESHOLD),
                self.hold_frames.min(CAREFUL_HOLD_FRAMES),
            )
        } else {
            (self.threshold, self.hold_frames)
        };
        self.hold_left = self.hold_left.min(hold_frames);
        self.target_db = if voice_probability >= threshold {
            self.hold_left = hold_frames;
            0.0
        } else if self.hold_left > 0 {
            self.hold_left -= 1;
            0.0
        } else {
            self.floor_db
        };
    }

    fn apply(&mut self, sample: f32) -> f32 {
        let coefficient = if self.target_db > self.gain_db {
            self.attack
        } else {
            self.release
        };
        self.gain_db = glide(self.gain_db, self.target_db, coefficient);
        if self.gain_db > -1e-4 && self.target_db == 0.0 {
            self.gain_db = 0.0;
        }
        sample * self.factor.of(self.gain_db)
    }
}

pub struct Denoise {
    whine: WhineFilter,
    state: Box<DenoiseState<'static>>,
    input: [f32; FRAME],
    output: [f32; FRAME],
    position: usize,
    /// Share of the original signal mixed back (0 for 100 dB), and the share it glides to.
    dry: f32,
    dry_target: f32,
    glide: f32,
    /// The original signal, delayed by `LATENCY` to line up with RNNoise's output. Always fed,
    /// so that a retune mixing it back finds the voice of now.
    dry_delay: Vec<f32>,
    dry_position: usize,
    /// Probability that the last frame contained voice, according to RNNoise.
    voice_probability: f32,
    /// Whether there is a voice, where an effect before this one tells.
    told: Option<bool>,
    gate: VoiceGate,
    room: Room,
    /// Share of the original voice mixed in while speaking (always, all of it, where another effect
    /// tells what is a voice), what it glides to, and how fast.
    original: f32,
    original_target: f32,
    original_glide: f32,
    /// Sum of the squares of the frame coming in.
    power: f32,
    /// Frames in a row with nothing in them.
    nothing_frames: u32,
}

impl Denoise {
    pub fn new(settings: &DenoiseSettings, sample_rate: f32) -> Self {
        let dry = dry_share(settings.max_reduction_db);
        Self {
            whine: WhineFilter::new(sample_rate),
            state: DenoiseState::new(),
            input: [0.0; FRAME],
            output: [0.0; FRAME],
            position: 0,
            dry,
            dry_target: dry,
            glide: smoothing(GLIDE_MS, sample_rate),
            dry_delay: vec![0.0; LATENCY],
            dry_position: 0,
            voice_probability: 0.0,
            told: None,
            gate: VoiceGate::new(settings, sample_rate),
            room: Room::new(0.0),
            original: 0.0,
            original_target: 0.0,
            original_glide: smoothing(GATE_ATTACK_MS, sample_rate),
            power: 0.0,
            nothing_frames: 0,
        }
    }

    fn resting(&self) -> bool {
        self.nothing_frames > RESTING_AFTER
    }

    /// Probability (0 to 1) that the last 10 ms contained voice.
    pub fn voice_probability(&self) -> f32 {
        self.voice_probability
    }
}

impl Effect for Denoise {
    fn process(&mut self, block: &mut [f32]) {
        for sample in block.iter_mut() {
            let input = self.whine.process(*sample);
            // The output slot at this position was filled one frame ago, from a frame whose
            // own content was one frame older: 2 frames in all.
            let mut out = self.output[self.position] / PCM_SCALE;
            self.input[self.position] = input * PCM_SCALE;
            self.position += 1;
            if self.dry != self.dry_target {
                self.dry = glide(self.dry, self.dry_target, self.glide);
            }
            let delayed = std::mem::replace(&mut self.dry_delay[self.dry_position], input);
            self.dry_position = (self.dry_position + 1) % LATENCY;
            self.power += input * input;
            self.original = glide(self.original, self.original_target, self.original_glide);
            let kept = self.dry + (1.0 - self.dry) * self.original;
            if kept > 0.0 {
                out += kept * (delayed - out);
            }
            if self.gate.in_use() {
                out = self.gate.apply(out);
            }
            if self.resting() {
                out = 0.0;
            }
            *sample = out;
            if self.position == FRAME {
                // The new output frame holds the sound of the previous input frame, and the
                // verdict covers both: the gate learns about a word 10 ms before it comes out.
                let power = self.power / FRAME as f32;
                self.nothing_frames = if power < RESTING_POWER && self.gate.closed() {
                    self.nothing_frames.saturating_add(1)
                } else {
                    0
                };
                self.voice_probability = if self.resting() {
                    self.output = [0.0; FRAME];
                    0.0
                } else {
                    // Not needed where all of the original is kept anyway.
                    let needed = self.told.is_none() || self.original < 1.0;
                    let probability = needed.then(|| self.state.process_frame(&mut self.output, &self.input));
                    match self.told {
                        Some(voice) => f32::from(u8::from(voice)),
                        None => probability.unwrap_or(0.0),
                    }
                };
                self.position = 0;
                self.gate.frame(self.voice_probability);
                self.original_target = if self.told.is_some() {
                    // What is left by then says nothing of the microphone.
                    1.0
                } else {
                    self.room.frame(power, self.voice_probability);
                    self.room.clean * self.room.speaking
                };
                self.power = 0.0;
            }
        }
    }

    fn latency(&self) -> usize {
        LATENCY
    }

    fn hears_voice(&self) -> Option<bool> {
        Some(self.gate.doubt.is_voice())
    }

    fn told_voice(&mut self, voice: Option<bool>) {
        self.told = voice;
    }

    fn retune(&mut self, settings: &EffectSettings, sample_rate: f32) {
        if let EffectSettings::Denoise(settings) = settings {
            self.dry_target = dry_share(settings.max_reduction_db);
            self.gate.retune(settings, sample_rate);
        }
    }

    fn remember(&self, memory: &mut VoiceMemory) {
        if let Some(share) = self.room.share() {
            memory.clean = Some(share);
        }
    }

    fn recall(&mut self, memory: &VoiceMemory) {
        self.room = Room::new(memory.clean.unwrap_or(0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, rms_db};
    use crate::level::from_dbfs;

    /// Background noise at a usual level: about -65 dBFS RMS. (RNNoise leaves much louder
    /// white noise mostly alone: at -45 dBFS it could be a fricative.)
    fn background() -> Vec<f32> {
        noise(0.001, 3.0, 11)
    }

    #[test]
    fn removes_steady_noise() {
        let mut denoise = Denoise::new(&DenoiseSettings::default(), RATE);
        let input = background();
        let mut output = input.clone();
        denoise.process(&mut output);
        let tail = output.len() - RATE as usize;
        let removed = rms_db(&input[tail..]) - rms_db(&output[tail..]);
        assert!(removed > 20.0, "{removed}");
        assert!(denoise.voice_probability() < 0.5);
    }

    #[test]
    fn mixes_back_the_original_to_limit_the_reduction() {
        let settings = DenoiseSettings {
            max_reduction_db: 12.0,
            ..DenoiseSettings::default()
        };
        let mut denoise = Denoise::new(&settings, RATE);
        let input = background();
        let mut output = input.clone();
        denoise.process(&mut output);
        let tail = output.len() - RATE as usize;
        let removed = rms_db(&input[tail..]) - rms_db(&output[tail..]);
        assert!((10.0..12.5).contains(&removed), "{removed}");
    }

    #[test]
    fn the_delay_is_two_frames_whatever_the_block_size() {
        // Same output whether the audio comes in one piece or in odd-sized blocks.
        let input = noise(0.05, 0.5, 5);
        let mut whole = input.clone();
        Denoise::new(&DenoiseSettings::default(), RATE).process(&mut whole);
        let mut pieces = input.clone();
        let mut denoise = Denoise::new(&DenoiseSettings::default(), RATE);
        for chunk in pieces.chunks_mut(333) {
            denoise.process(chunk);
        }
        assert_eq!(whole, pieces);
        assert_eq!(denoise.latency(), 960);
        // Nothing comes out before the first frame went through RNNoise.
        assert!(whole[..FRAME].iter().all(|&x| x == 0.0));
    }

    #[test]
    fn the_voice_gate_lowers_everything_while_no_voice_is_heard() {
        let input = background();
        let mut plain = input.clone();
        Denoise::new(&DenoiseSettings::default(), RATE).process(&mut plain);
        let settings = DenoiseSettings {
            gate_reduction_db: 30.0,
            ..DenoiseSettings::default()
        };
        let mut gated = input.clone();
        Denoise::new(&settings, RATE).process(&mut gated);
        let tail = input.len() - RATE as usize;
        let lowered = rms_db(&plain[tail..]) - rms_db(&gated[tail..]);
        assert!((29.9..30.1).contains(&lowered), "{lowered}");
    }

    #[test]
    fn a_retune_mixes_back_and_gates_like_a_new_one_would() {
        let input = background();
        let settings = DenoiseSettings {
            max_reduction_db: 12.0,
            gate_reduction_db: 20.0,
            ..DenoiseSettings::default()
        };
        let mut built = input.clone();
        Denoise::new(&settings, RATE).process(&mut built);
        let mut retuned = input.clone();
        let mut denoise = Denoise::new(&DenoiseSettings::default(), RATE);
        let (first, rest) = retuned.split_at_mut(48_000);
        denoise.process(first);
        denoise.retune(&EffectSettings::Denoise(settings), RATE);
        denoise.process(rest);
        let tail = input.len() - RATE as usize / 2;
        let difference = rms_db(&built[tail..]) - rms_db(&retuned[tail..]);
        assert!(difference.abs() < 0.5, "{difference}");
        // And back to no voice gate: it opens again, then stays out of the way.
        denoise.retune(&EffectSettings::Denoise(DenoiseSettings::default()), RATE);
        let mut more = background();
        denoise.process(&mut more);
        assert!(!denoise.gate.in_use());
    }

    /// `seconds` of a room that alternates a second of voice at `voice_db` and one of noise.
    fn room(voice_db: f32, noise_db: f32, seconds: usize) -> f32 {
        let mut room = Room::new(0.0);
        for frame in 0..seconds * 100 {
            let voice = frame % 200 < 100;
            let level_db = if voice { voice_db } else { noise_db };
            room.frame(from_dbfs(level_db).powi(2), if voice { 0.95 } else { 0.01 });
        }
        room.clean
    }

    #[test]
    fn the_original_voice_is_only_kept_while_someone_speaks() {
        let mut room = Room::new(1.0);
        room.frame(1e-4, 0.9);
        assert_eq!(room.speaking, 1.0);
        for _ in 0..SPEAKING_HOLD_FRAMES {
            room.frame(1e-8, 0.0);
        }
        assert_eq!(room.speaking, 1.0, "the end of a word is kept");
        for _ in 0..11 {
            room.frame(1e-4, 0.05);
        }
        assert_eq!(room.speaking, 0.0, "a keyboard is not");
    }

    #[test]
    fn a_few_loud_noises_among_silences_are_noise() {
        let mut room = Room::new(1.0);
        for frame in 0..3000 {
            let voice = frame % 200 < 100;
            let level_db = match frame % 10 {
                _ if voice => -45.0,
                0 => -55.0,
                _ => -100.0,
            };
            room.frame(from_dbfs(level_db).powi(2), if voice { 0.95 } else { 0.01 });
        }
        assert!(room.clean < 0.01, "{}", room.clean);
    }

    #[test]
    fn a_microphone_without_noise_keeps_its_own_sound() {
        assert!(room(-45.0, -90.0, 10) > 0.99);
        assert!(room(-45.0, f32::NEG_INFINITY, 10) > 0.99);
        // A fan 20 dB under the voice is removed as much as asked.
        assert_eq!(room(-45.0, -65.0, 10), 0.0);
        // Not before both are known.
        assert_eq!(room(-45.0, -90.0, 1), 0.0);
        // Only noise, or only silence: nothing to compare.
        let mut nobody = Room::new(0.0);
        for _ in 0..2000 {
            nobody.frame(1e-9, 0.0);
        }
        assert_eq!(nobody.clean, 0.0);
    }

    fn gate() -> VoiceGate {
        let settings = DenoiseSettings {
            gate_reduction_db: 30.0,
            gate_threshold: 0.5,
            gate_hold_ms: 50.0,
            gate_release_ms: 20.0,
            ..DenoiseSettings::default()
        };
        VoiceGate::new(&settings, RATE)
    }

    /// Runs the gate on one frame of full-scale samples; returns the last gain in dB.
    fn frame(gate: &mut VoiceGate, voice_probability: f32) -> f32 {
        gate.frame(voice_probability);
        let mut last = 0.0;
        for _ in 0..FRAME {
            last = gate.apply(1.0);
        }
        crate::level::to_dbfs(last)
    }

    #[test]
    fn the_voice_gate_opens_within_a_frame_and_holds_through_short_pauses() {
        let mut gate = gate();
        assert!(frame(&mut gate, 0.0) < -29.9, "starts closed");
        // Opens within the frame RNNoise heard a voice in: fully open 5 ms in.
        gate.frame(0.9);
        let opening: Vec<f32> = (0..FRAME).map(|_| crate::level::to_dbfs(gate.apply(1.0))).collect();
        assert!(
            opening[0] < -20.0 && opening[240] > -0.3,
            "{} {}",
            opening[0],
            opening[240]
        );
        // The hold time (5 frames) bridges a short pause, then it closes.
        for _ in 0..5 {
            assert!(frame(&mut gate, 0.1) > -0.01);
        }
        assert!(frame(&mut gate, 0.1) < -10.0);
        for _ in 0..10 {
            frame(&mut gate, 0.1);
        }
        assert!(frame(&mut gate, 0.1) < -29.9);
        // A probability under the threshold never opens it.
        assert!(frame(&mut gate, 0.49) < -29.9);
    }

    #[test]
    fn a_keyboard_half_taken_for_a_voice_only_opens_the_voice_gate_once() {
        let mut gate = gate();
        gate.hold_frames = 40;
        // A key every 250 ms: 60 ms at 0.7, as RNNoise judges a real keyboard close by.
        let keys = |gate: &mut VoiceGate, frames: usize| {
            (0..frames)
                .filter(|index| frame(gate, if index % 25 < 6 { 0.7 } else { 0.05 }) > -6.0)
                .count()
        };
        assert!(keys(&mut gate, 50) > 10, "the first ones are heard");
        assert_eq!(keys(&mut gate, 1000), 0, "not the next ones");
        // A word opens it at once, whatever was typed before, for less long.
        for _ in 0..30 {
            assert!(frame(&mut gate, 0.99) > -0.5);
        }
        assert_eq!((0..100).filter(|_| frame(&mut gate, 0.05) > -0.5).count(), 20);
        // Nothing typed for a while: soft beginnings of words open it again.
        for _ in 0..CAREFUL_FRAMES {
            frame(&mut gate, 0.0);
        }
        assert!(frame(&mut gate, 0.6) > -0.5);
    }

    #[test]
    fn rests_in_silence_and_wakes_at_the_first_sound() {
        let settings = DenoiseSettings {
            gate_reduction_db: 40.0,
            ..DenoiseSettings::default()
        };
        let mut denoise = Denoise::new(&settings, RATE);
        let mut quiet = noise(1e-6, 2.0, 4);
        denoise.process(&mut quiet);
        assert!(denoise.resting());
        assert!(quiet[48_000..].iter().all(|&sample| sample == 0.0));
        // The frame that wakes it is worked on, like all the others after.
        let mut sound = noise(0.05, 0.5, 5);
        denoise.process(&mut sound);
        assert!(!denoise.resting());
        assert!(rms_db(&sound[2 * FRAME..]) > -90.0, "{}", rms_db(&sound[2 * FRAME..]));
        // Without the voice gate, nothing is cut.
        let mut denoise = Denoise::new(&DenoiseSettings::default(), RATE);
        denoise.process(&mut noise(1e-6, 2.0, 4));
        assert!(!denoise.resting());
    }

    #[test]
    fn only_runs_at_48_khz() {
        assert!(DenoiseSettings::default().validate(44_100.0).is_err());
        assert!(DenoiseSettings::default().validate(48_000.0).is_ok());
    }

    #[test]
    fn checks_the_voice_gate_settings() {
        let bad = DenoiseSettings {
            gate_threshold: 1.5,
            ..DenoiseSettings::default()
        };
        assert!(bad.validate(48_000.0).unwrap_err().contains("gate_threshold"));
    }

    #[test]
    fn what_is_known_not_to_be_a_voice_opens_nothing() {
        let settings = DenoiseSettings {
            gate_reduction_db: 40.0,
            ..DenoiseSettings::default()
        };
        // Loud clicks: half a voice to RNNoise.
        let mut clicks = vec![0.0; 2 * RATE as usize];
        for start in (0..clicks.len() - 2_400).step_by(9_600) {
            for (at, sample) in clicks[start..start + 2_400].iter_mut().enumerate() {
                let time = at as f32 / RATE;
                *sample = 0.2 * (-time * 60.0).exp() * (time * 180.0 * std::f32::consts::TAU).sin();
            }
        }
        let open = |voice: Option<bool>| {
            let mut denoise = Denoise::new(&settings, RATE);
            denoise.told_voice(voice);
            let mut opened = false;
            for block in clicks.clone().chunks_mut(480) {
                denoise.process(block);
                opened |= denoise.gate.target_db == 0.0;
            }
            opened
        };
        assert!(open(None), "RNNoise alone is fooled");
        assert!(!open(Some(false)));
    }

    #[test]
    fn told_what_is_a_voice_it_leaves_it_as_it_is() {
        let mut denoise = Denoise::new(&DenoiseSettings::default(), RATE);
        denoise.told_voice(Some(true));
        let input = background();
        let mut audio = input.clone();
        for block in audio.chunks_mut(480) {
            denoise.process(block);
        }
        // Once all of the original is in, a few hundredths of a second after the start.
        let from = RATE as usize / 2;
        let change = rms_db(&audio[from..]) - rms_db(&input[from..]);
        assert!(change.abs() < 1.0, "{change} dB");
        // On its own again, it takes the noise out.
        denoise.told_voice(None);
        let mut audio = input;
        for block in audio.chunks_mut(480) {
            denoise.process(block);
        }
        assert!(rms_db(&audio[RATE as usize..]) < rms_db(&background()) - 10.0);
    }
}
