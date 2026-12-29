use serde::Deserialize;

use super::{Effect, VoiceMemory, smoothing};
use crate::level::from_dbfs;
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// Length of a measuring block.
const BLOCK_MS: f32 = 100.0;

/// The median of the blocks of speech sits this far under the voice level `rigsapp-cli audio
/// analyze` reports (the average power of its loudest 30 %), on recordings of speech.
const ANALYZE_OFFSET_DB: f32 = 5.0;

/// Histogram of block levels: 0.5 dB steps from -100 to 0 dBFS.
const BIN_DB: f32 = 0.5;
const LOWEST_DB: f32 = -100.0;
const BINS: usize = 200;

/// Blocks of speech needed before the gain moves (half a second).
const FIRST_BLOCKS: u32 = 5;

/// The level followed at first, as the share of the speech heard that is under it: most of it, so
/// that a few soft words do not have the next ones far too loud. The median from `KNOWN_BLOCKS` on.
const FIRST_SHARE: f32 = 0.9;

/// Seconds of speech the anchor remembers.
const ANCHOR_MEMORY_S: f32 = 30.0;

/// Blocks of speech needed before others are compared with them (3 s): a thump right at the
/// start is not the voice.
const KNOWN_BLOCKS: f32 = 30.0;

/// What a block further than `voice_range_db` under the anchor counts in it, of a block.
const FAR_WEIGHT: f32 = 0.1;

/// A block this far above the anchor is a raised voice: it counts for `LOUD_WEIGHT` of a block.
const LOUD_DB: f32 = 10.0;
const LOUD_WEIGHT: f32 = 0.4;
/// Not in the first blocks of a voice nothing was known of (15 s): what is well above them is how
/// the user speaks, after a few words said low. It counts for several, not to be heard far too
/// loud meanwhile.
const YOUNG_BLOCKS: u32 = 150;
const YOUNG_LOUD_WEIGHT: f32 = 4.0;

/// Blocks of speech a level remembered from before is worth (1 s): enough to be steady, little
/// enough to be left soon if the microphone's gain changed since. It says nothing to the anchor,
/// which would take a voice now quieter for someone else's.
const REMEMBERED_BLOCKS: f32 = 10.0;

/// The first words this far from the level remembered, in dB: the microphone changed, and what
/// was remembered is dropped.
const WRONG_DB: f32 = 9.0;

/// Blocks of speech heard before a level remembered is dropped for a quieter voice (half a
/// second: what follows would go out far too low), and for a louder one (2 s: a loud first
/// sentence is not how the user usually speaks, and the limiter holds it meanwhile).
const QUIETER_BLOCKS: u32 = 5;
const LOUDER_BLOCKS: u32 = 20;

/// The last blocks of speech (2 s) that are compared with the level the user usually speaks at,
/// and how near their median must be, in dB, for that level to be taken again.
const RECENT: usize = 20;
const USUAL_DB: f32 = 5.0;

/// Weights under this are dropped (they would decay into slow subnormal numbers).
const FORGOTTEN: f32 = 1e-6;

/// How fast the applied gain follows the measured one (time constant).
const GAIN_SMOOTHING_MS: f32 = 500.0;
/// The same for the first seconds of speech: the gain starts far from where it should be, and
/// the first words must be heard.
const FIRST_GAIN_SMOOTHING_MS: f32 = 60.0;

/// `type = "leveler"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LevelerSettings {
    pub enabled: bool,
    /// Voice level aimed at, dBFS RMS (what `rigsapp-cli audio analyze` calls the voice level).
    pub target_db: f32,
    /// Most the voice is raised, in dB.
    pub max_boost_db: f32,
    /// Most the voice is lowered, in dB.
    pub max_cut_db: f32,
    /// Seconds of speech the level is measured over: shorter follows a change sooner,
    /// longer is steadier.
    pub memory_s: f32,
    /// Blocks of 100 ms quieter than this (dBFS RMS) are not taken as voice.
    pub voice_floor_db: f32,
    /// Blocks more than this far under the voice (dB) are not taken as voice: other voices,
    /// what a headset leaks. 60 = everything above the floor is.
    pub voice_range_db: f32,
}

impl Default for LevelerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            target_db: -30.0,
            max_boost_db: 30.0,
            max_cut_db: 15.0,
            memory_s: 20.0,
            voice_floor_db: -70.0,
            voice_range_db: 15.0,
        }
    }
}

impl LevelerSettings {
    pub fn validate(&self) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), 48_000.0)
    }
}

settings_fields!(LevelerSettings {
    target_db: Dbfs, -60.0, 0.0, 0.5, main;
    max_boost_db: Db, 0.0, 40.0, 0.5;
    max_cut_db: Db, 0.0, 40.0, 0.5;
    memory_s: Seconds, 1.0, 120.0, 0.5, log;
    voice_floor_db: Dbfs, -100.0, -20.0, 1.0;
    voice_range_db: Db, 3.0, 60.0, 1.0;
});

pub struct Leveler {
    target_db: f32,
    max_boost_db: f32,
    max_cut_db: f32,
    voice_floor_power: f32,
    voice_range_db: f32,
    block: usize,
    position: usize,
    sum_of_squares: f32,
    /// Whether what comes in is a voice, as far as an effect before this one can tell.
    voice: bool,
    /// Weight of each level among the recent speech blocks (the newest weighs 1).
    histogram: [f32; BINS],
    /// What each weight is multiplied by at every new block of speech.
    fade: f32,
    voice_blocks: u32,
    /// Nothing is known of the voice but these blocks, and they are few (`YOUNG_BLOCKS`).
    young: bool,
    /// The level remembered (its step), until the first words confirm it.
    remembered: Option<usize>,
    /// The same, kept once it was dropped: how the user usually speaks through this microphone.
    usual: Option<usize>,
    /// The steps of the last blocks of speech, however far from the voice followed, and how many
    /// there have been since they were last looked at.
    recent: [usize; RECENT],
    recent_blocks: usize,
    /// The same over a longer time: what a block is compared with to be taken as voice.
    anchor: [f32; BINS],
    anchor_fade: f32,
    /// The anchor's level (dBFS RMS), once it holds enough speech at that level.
    anchor_db: Option<f32>,
    /// Gain the measure asks for, and the gain applied, linear.
    wanted: f32,
    gain: f32,
    gain_smoothing: f32,
    /// `gain_smoothing` for the first seconds, and once the voice is known.
    first_smoothing: f32,
    steady_smoothing: f32,
}

impl Leveler {
    /// Starts at 0 dB, until it has heard half a second of speech.
    pub fn new(settings: &LevelerSettings, sample_rate: f32) -> Self {
        Self {
            target_db: settings.target_db,
            max_boost_db: settings.max_boost_db,
            max_cut_db: settings.max_cut_db,
            voice_floor_power: from_dbfs(settings.voice_floor_db).powi(2),
            voice_range_db: settings.voice_range_db,
            block: (BLOCK_MS * 0.001 * sample_rate).round() as usize,
            position: 0,
            sum_of_squares: 0.0,
            voice: true,
            histogram: [0.0; BINS],
            fade: fade(settings.memory_s),
            voice_blocks: 0,
            young: true,
            remembered: None,
            usual: None,
            recent: [0; RECENT],
            recent_blocks: 0,
            anchor: [0.0; BINS],
            anchor_fade: fade(ANCHOR_MEMORY_S),
            anchor_db: None,
            wanted: 1.0,
            gain: 1.0,
            gain_smoothing: smoothing(FIRST_GAIN_SMOOTHING_MS, sample_rate),
            first_smoothing: smoothing(FIRST_GAIN_SMOOTHING_MS, sample_rate),
            steady_smoothing: smoothing(GAIN_SMOOTHING_MS, sample_rate),
        }
    }

    /// Gain applied now, in dB.
    pub fn gain_db(&self) -> f32 {
        crate::level::to_dbfs(self.gain)
    }

    /// The anchor's level, if it holds enough speech to compare with.
    fn anchor_level(&self) -> Option<f32> {
        (self.anchor.iter().sum::<f32>() >= KNOWN_BLOCKS).then(|| median(&self.anchor))
    }

    /// A block of 100 ms is complete: adds it to the histogram if it was speech.
    fn block_done(&mut self) {
        let power = self.sum_of_squares / self.block as f32;
        self.sum_of_squares = 0.0;
        if power < self.voice_floor_power || !self.voice {
            return;
        }
        let level_db = 10.0 * power.log10();
        let bin = bin(level_db);
        self.recent[self.recent_blocks % RECENT] = bin;
        self.recent_blocks += 1;
        if self.back_to_usual() {
            return;
        }
        // Far under the voice: not taken as the voice (see the top of the file).
        if self
            .anchor_db
            .is_some_and(|anchor| level_db < anchor - self.voice_range_db)
        {
            self.anchor[bin] += FAR_WEIGHT;
            self.anchor_db = self.anchor_level();
            return;
        }
        let new = if self.young {
            let above = self.voice_blocks >= FIRST_BLOCKS && level_db > median(&self.histogram) + LOUD_DB;
            if above { YOUNG_LOUD_WEIGHT } else { 1.0 }
        } else if self
            .anchor_db
            .or(self.remembered.map(level_of))
            .is_some_and(|voice| level_db > voice + LOUD_DB)
        {
            LOUD_WEIGHT
        } else {
            1.0
        };
        for (histogram, fade) in [(&mut self.histogram, self.fade), (&mut self.anchor, self.anchor_fade)] {
            for weight in histogram.iter_mut() {
                *weight = if *weight * fade < FORGOTTEN {
                    0.0
                } else {
                    *weight * fade
                };
            }
            histogram[bin] += new;
        }
        self.anchor_db = self.anchor_level();
        self.voice_blocks = self.voice_blocks.saturating_add(1);
        self.young &= self.voice_blocks < YOUNG_BLOCKS;
        if let Some(step) = self.remembered {
            self.check_remembered(step);
        }
        if self.voice_blocks >= FIRST_BLOCKS {
            self.aim();
        }
        if self.anchor_db.is_some() && !self.young {
            self.gain_smoothing = self.steady_smoothing;
        }
    }

    /// A level (`step`) was remembered, and some speech was heard since: drops it if the voice is
    /// nowhere near, trusts it if it is.
    fn check_remembered(&mut self, step: usize) {
        let heard_blocks = self.voice_blocks - FIRST_BLOCKS;
        if heard_blocks < QUIETER_BLOCKS {
            return;
        }
        let mut heard = self.histogram;
        heard[step] = (heard[step] - REMEMBERED_BLOCKS * self.fade.powi(heard_blocks as i32)).max(0.0);
        let louder_db = median(&heard) - level_of(step);
        if louder_db > WRONG_DB && heard_blocks < LOUDER_BLOCKS {
            return;
        }
        self.remembered = None;
        if louder_db.abs() > WRONG_DB {
            self.histogram = heard;
            self.young = true;
            self.gain_smoothing = self.first_smoothing;
        }
    }

    /// Whether the last seconds of speech are back to how the user usually speaks, far from the
    /// level followed: that level is then taken again.
    fn back_to_usual(&mut self) -> bool {
        let Some(usual) = self.usual else { return false };
        if self.remembered.is_some() || self.recent_blocks < RECENT {
            return false;
        }
        let mut recent = self.recent;
        recent.sort_unstable();
        let now_db = level_of(recent[RECENT / 2]);
        if (now_db - level_of(usual)).abs() > USUAL_DB || (now_db - self.level()).abs() < WRONG_DB {
            return false;
        }
        self.histogram = [0.0; BINS];
        self.anchor = [0.0; BINS];
        for bin in recent {
            self.histogram[bin] += 1.0;
            // Enough to be compared with from now on.
            self.anchor[bin] += KNOWN_BLOCKS / RECENT as f32;
        }
        self.recent_blocks = 0;
        self.anchor_db = Some(median(&self.anchor));
        self.young = false;
        self.gain_smoothing = self.steady_smoothing;
        self.aim();
        true
    }

    /// The level followed: that of the median, nearer to the loudest while little is known.
    fn level(&self) -> f32 {
        if self.remembered.is_some() {
            return median(&self.histogram);
        }
        let known = (self.histogram.iter().sum::<f32>() / KNOWN_BLOCKS).min(1.0);
        level_over(&self.histogram, FIRST_SHARE + (0.5 - FIRST_SHARE) * known)
    }

    /// Sets the gain wanted from the level followed.
    fn aim(&mut self) {
        let gain_db = (self.target_db - ANALYZE_OFFSET_DB - self.level()).clamp(-self.max_cut_db, self.max_boost_db);
        self.wanted = from_dbfs(gain_db);
    }
}

/// The step of the histogram `level_db` is in.
fn bin(level_db: f32) -> usize {
    ((level_db - LOWEST_DB) / BIN_DB).clamp(0.0, (BINS - 1) as f32) as usize
}

/// The level of a step of the histogram (its middle), in dBFS RMS.
fn level_of(step: usize) -> f32 {
    LOWEST_DB + (step as f32 + 0.5) * BIN_DB
}

/// The level half of the speech in `histogram` is under, in dBFS RMS.
fn median(histogram: &[f32; BINS]) -> f32 {
    level_over(histogram, 0.5)
}

/// The level this share of the speech in `histogram` is under, in dBFS RMS.
fn level_over(histogram: &[f32; BINS], share: f32) -> f32 {
    let wanted = histogram.iter().sum::<f32>() * share;
    let mut under = 0.0;
    for (bin, weight) in histogram.iter().enumerate() {
        under += weight;
        if under >= wanted {
            return level_of(bin);
        }
    }
    LOWEST_DB
}

/// What each weight of the histogram is multiplied by at every new block of speech, to hold
/// about `memory_s` seconds of it.
fn fade(memory_s: f32) -> f32 {
    let blocks_per_second = 1000.0 / BLOCK_MS;
    (-1.0 / (memory_s * blocks_per_second)).exp()
}

impl Effect for Leveler {
    fn process(&mut self, block: &mut [f32]) {
        for sample in block.iter_mut() {
            self.sum_of_squares += *sample * *sample;
            self.position += 1;
            if self.position == self.block {
                self.position = 0;
                self.block_done();
            }
            self.gain = self.wanted + (self.gain - self.wanted) * self.gain_smoothing;
            *sample *= self.gain;
        }
    }

    fn told_voice(&mut self, voice: Option<bool>) {
        self.voice = voice.unwrap_or(true);
    }

    fn auto_gain_db(&self) -> Option<f32> {
        Some(crate::level::to_dbfs(self.wanted))
    }

    fn remember(&self, memory: &mut VoiceMemory) {
        if self.voice_blocks >= FIRST_BLOCKS {
            memory.level_db = Some(median(&self.histogram));
            memory.speech_s = self.voice_blocks as f32 * BLOCK_MS * 0.001;
        }
    }

    fn recall(&mut self, memory: &VoiceMemory) {
        self.histogram = [0.0; BINS];
        self.anchor = [0.0; BINS];
        self.anchor_db = None;
        self.voice_blocks = 0;
        self.young = memory.level_db.is_none();
        self.remembered = None;
        self.usual = memory.level_db.map(bin);
        self.recent_blocks = 0;
        self.wanted = 1.0;
        self.gain_smoothing = self.first_smoothing;
        if let Some(level_db) = memory.level_db {
            self.histogram[bin(level_db)] = REMEMBERED_BLOCKS;
            self.remembered = Some(bin(level_db));
            self.voice_blocks = FIRST_BLOCKS;
            self.aim();
            self.gain_smoothing = self.steady_smoothing;
        }
        self.gain = self.wanted;
    }

    /// The speech heard so far stays: only what is done with it changes. A new target is
    /// followed at once (the gain then glides over half a second).
    fn retune(&mut self, settings: &EffectSettings, _sample_rate: f32) {
        let EffectSettings::Leveler(settings) = settings else {
            return;
        };
        self.target_db = settings.target_db;
        self.max_boost_db = settings.max_boost_db;
        self.max_cut_db = settings.max_cut_db;
        self.voice_floor_power = from_dbfs(settings.voice_floor_db).powi(2);
        self.voice_range_db = settings.voice_range_db;
        self.fade = fade(settings.memory_s);
        if self.voice_blocks >= FIRST_BLOCKS {
            self.aim();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, rms_db};

    /// Speech-like test audio at a steady level: 300 ms bursts of noise at `level_db` RMS,
    /// separated by 200 ms of silence.
    fn bursts(level_db: f32, seconds: f32) -> Vec<f32> {
        // Uniform noise in -a..a has an RMS of a / sqrt(3).
        let amplitude = from_dbfs(level_db) * 3f32.sqrt();
        let mut audio = noise(amplitude, seconds, 3);
        for (index, sample) in audio.iter_mut().enumerate() {
            if index % 24_000 >= 14_400 {
                *sample = 0.0;
            }
        }
        audio
    }

    fn level(settings: LevelerSettings, input: &[f32]) -> (Vec<f32>, Leveler) {
        settings.validate().unwrap();
        let mut leveler = Leveler::new(&settings, RATE);
        let mut output = input.to_vec();
        for chunk in output.chunks_mut(480) {
            leveler.process(chunk);
        }
        (output, leveler)
    }

    /// RMS of the bursts in the last 5 s.
    fn bursts_level(audio: &[f32]) -> f32 {
        let tail = &audio[audio.len() - 5 * 48_000..];
        let voiced: Vec<f32> = tail
            .chunks(24_000)
            .flat_map(|period| period[..14_400].iter().copied())
            .collect();
        rms_db(&voiced)
    }

    /// Where a steady voice ends up: a steady level is its own average, so the result is the
    /// target minus the offset that real speech, more spread out, makes up for.
    const STEADY_RESULT: f32 = -30.0 - ANALYZE_OFFSET_DB;

    #[test]
    fn brings_a_quiet_or_loud_voice_to_the_target() {
        for level_db in [-42.0, -36.0, -24.0] {
            let input = bursts(level_db, 20.0);
            let (output, _) = level(LevelerSettings::default(), &input);
            let got = bursts_level(&output);
            assert!((got - STEADY_RESULT).abs() < 0.5, "{level_db}: {got}");
        }
    }

    #[test]
    fn the_first_sentence_is_levelled() {
        // Known after half a second of speech, then made up at once.
        let (_, leveler) = level(LevelerSettings::default(), &bursts(-42.0, 1.5));
        assert!(
            (leveler.gain_db() - (STEADY_RESULT + 42.0)).abs() < 0.5,
            "{}",
            leveler.gain_db()
        );
    }

    #[test]
    fn follows_a_lasting_change_of_level() {
        // With 3 s of memory, 6 dB more or less is followed within 0.5 dB.
        let settings = LevelerSettings {
            memory_s: 3.0,
            ..LevelerSettings::default()
        };
        for (before, after, seconds) in [(-36.0, -42.0, 16.0), (-42.0, -36.0, 10.0)] {
            let mut input = bursts(before, 20.0);
            input.extend(bursts(after, seconds + 5.0));
            let (output, _) = level(settings.clone(), &input);
            let got = bursts_level(&output);
            assert!((got - STEADY_RESULT).abs() < 0.5, "{before} -> {after}: {got}");
        }
    }

    #[test]
    fn stays_within_its_limits() {
        let settings = LevelerSettings {
            max_boost_db: 6.0,
            ..LevelerSettings::default()
        };
        let (_, leveler) = level(settings, &bursts(-50.0, 10.0));
        assert!((leveler.gain_db() - 6.0).abs() < 0.1, "{}", leveler.gain_db());
        let settings = LevelerSettings {
            max_cut_db: 3.0,
            ..LevelerSettings::default()
        };
        let (_, leveler) = level(settings, &bursts(-10.0, 10.0));
        assert!((leveler.gain_db() + 3.0).abs() < 0.1, "{}", leveler.gain_db());
    }

    #[test]
    fn holds_its_gain_through_silence() {
        let mut input = bursts(-40.0, 15.0);
        input.extend(noise(from_dbfs(-80.0), 10.0, 4));
        let (_, leveler) = level(LevelerSettings::default(), &input[..15 * 48_000]);
        let before = leveler.wanted;
        let (_, leveler) = level(LevelerSettings::default(), &input);
        assert_eq!(leveler.wanted, before);
    }

    #[test]
    fn sounds_far_under_the_voice_do_not_raise_it() {
        // 20 s of voice, then two minutes of something 20 dB under it, above the floor: a
        // headset leaking, another voice in the room.
        let mut input = bursts(-30.0, 20.0);
        let voice_only = level(LevelerSettings::default(), &input).1.gain_db();
        input.extend(bursts(-50.0, 120.0));
        let (_, leveler) = level(LevelerSettings::default(), &input);
        assert!(
            (leveler.gain_db() - voice_only).abs() < 1.0,
            "{voice_only} then {}",
            leveler.gain_db()
        );
        // Everything above the floor taken as the voice (as before): raised as far as allowed.
        let all = LevelerSettings {
            voice_range_db: 60.0,
            ..LevelerSettings::default()
        };
        let (_, leveler) = level(all, &input);
        assert!(leveler.gain_db() > voice_only + 14.0, "{}", leveler.gain_db());
    }

    #[test]
    fn a_voice_that_became_much_quieter_is_followed_after_minutes() {
        // 5 s of voice (3 s of blocks), then 20 dB under it for good: 6 minutes later, it is
        // the voice.
        let mut input = bursts(-30.0, 5.0);
        input.extend(bursts(-50.0, 360.0));
        let (output, _) = level(LevelerSettings::default(), &input);
        let got = bursts_level(&output);
        assert!((got - STEADY_RESULT).abs() < 0.5, "{got}");
    }

    /// The level of the last bursts with everything above the floor taken as the voice (as
    /// before the anchor), and with the anchor.
    fn without_and_with_the_anchor(input: &[f32]) -> (f32, f32) {
        let all = LevelerSettings {
            voice_range_db: 60.0,
            ..LevelerSettings::default()
        };
        (
            bursts_level(&level(all, input).0),
            bursts_level(&level(LevelerSettings::default(), input).0),
        )
    }

    #[test]
    fn a_shout_does_not_make_the_voice_too_quiet_to_count() {
        // 60 s of voice, 5 s of shouting 20 dB over it, then the voice again: the level comes
        // back as soon as without the anchor.
        let mut input = bursts(-35.0, 60.0);
        input.extend(bursts(-15.0, 5.0));
        input.extend(bursts(-35.0, 20.0));
        let (without, with) = without_and_with_the_anchor(&input);
        assert!((with - without).abs() < 0.1, "{without} {with}");
        input.extend(bursts(-35.0, 60.0));
        let (without, with) = without_and_with_the_anchor(&input);
        assert!((with - without).abs() < 0.1, "{without} {with}");
    }

    #[test]
    fn a_shout_does_not_lower_the_voice_after_it() {
        // 30 s of voice, 5 s of shouting, then the voice again: heard as before from its first
        // second. An average of power lowered it by more than 10 dB for a minute.
        let mut input = bursts(-35.0, 30.0);
        let before = bursts_level(&level(LevelerSettings::default(), &input).0);
        input.extend(bursts(-12.0, 5.0));
        input.extend(bursts(-35.0, 5.0));
        let after = bursts_level(&level(LevelerSettings::default(), &input).0);
        assert!((after - before).abs() < 2.0, "{before} then {after}");
    }

    #[test]
    fn a_thump_at_the_start_is_not_what_the_voice_is_compared_with() {
        // Half a second 25 dB over the voice, then the voice: followed as soon as without
        // the anchor.
        let mut input = bursts(-10.0, 1.0);
        input.extend(bursts(-35.0, 30.0));
        let (without, with) = without_and_with_the_anchor(&input);
        assert!((with - without).abs() < 0.1, "{without} {with}");
        input.extend(bursts(-35.0, 90.0));
        let (without, with) = without_and_with_the_anchor(&input);
        assert!((with - without).abs() < 0.1, "{without} {with}");
        assert!((with - STEADY_RESULT).abs() < 0.5, "{with}");
    }

    #[test]
    fn starts_at_0_db() {
        let input = bursts(-40.0, 0.4);
        let (output, _) = level(LevelerSettings::default(), &input);
        assert_eq!(output, input);
    }

    #[test]
    fn a_sound_that_is_not_a_voice_does_not_set_the_level() {
        // 5 s of keys, told apart by the effect before, then the voice.
        let mut leveler = Leveler::new(&LevelerSettings::default(), RATE);
        leveler.told_voice(Some(false));
        let mut keys = bursts(-60.0, 5.0);
        let before = keys.clone();
        leveler.process(&mut keys);
        assert_eq!(keys, before);
        leveler.told_voice(Some(true));
        leveler.process(&mut bursts(-42.0, 1.5));
        assert!(
            (leveler.gain_db() - (STEADY_RESULT + 42.0)).abs() < 0.5,
            "{}",
            leveler.gain_db()
        );
    }

    #[test]
    fn a_few_low_words_at_first_do_not_have_the_next_ones_too_loud() {
        let mut input = bursts(-60.0, 5.0);
        input.extend(bursts(-42.0, 2.0));
        let (_, leveler) = level(LevelerSettings::default(), &input);
        assert!(leveler.gain_db() < STEADY_RESULT + 42.0 + 1.0, "{}", leveler.gain_db());
    }

    #[test]
    fn a_loud_first_sentence_does_not_have_the_next_ones_too_quiet() {
        let memory = VoiceMemory {
            level_db: Some(-45.0),
            speech_s: 20.0,
            ..VoiceMemory::default()
        };
        for loud_s in [1.0, 3.0, 10.0, 40.0] {
            let mut leveler = Leveler::new(&LevelerSettings::default(), RATE);
            leveler.recall(&memory);
            let usual = leveler.gain_db();
            leveler.process(&mut bursts(-22.0, loud_s));
            // Followed when it lasts: not far too loud for long.
            assert!(loud_s < 4.0 || leveler.gain_db() < usual - 15.0, "{loud_s} s");
            // About 2 s of speech, with its silences.
            leveler.process(&mut bursts(-45.0, 5.0));
            assert!(
                (leveler.gain_db() - usual).abs() < 1.5,
                "{loud_s} s: {} {usual}",
                leveler.gain_db()
            );
            // And it stays there.
            leveler.process(&mut bursts(-45.0, 20.0));
            assert!(
                (leveler.gain_db() - usual).abs() < 1.5,
                "{loud_s} s: {} {usual}",
                leveler.gain_db()
            );
        }
    }

    #[test]
    fn checks_its_settings() {
        let bad = LevelerSettings {
            memory_s: 0.0,
            ..LevelerSettings::default()
        };
        assert!(bad.validate().unwrap_err().contains("memory_s"));
    }

    #[test]
    fn a_level_remembered_is_there_from_the_first_word_and_left_if_it_is_wrong() {
        let settings = LevelerSettings::default();
        let first_words = |memory: &VoiceMemory, input: &[f32]| {
            let mut leveler = Leveler::new(&settings, RATE);
            leveler.recall(memory);
            let mut output = input.to_vec();
            leveler.process(&mut output);
            (rms_db(&output[..14_400]), output)
        };
        let voice = bursts(-50.0, 12.0);
        let (_, heard) = level(settings.clone(), &voice);
        let mut memory = VoiceMemory::default();
        heard.remember(&mut memory);
        assert!(memory.speech_s > 5.0, "{memory:?}");
        let (unknown, _) = first_words(&VoiceMemory::default(), &voice);
        let (known, output) = first_words(&memory, &voice);
        let steady = bursts_level(&output);
        assert!((known - steady).abs() < 1.0, "{known} {steady}");
        assert!(unknown < steady - 8.0, "{unknown} {steady}");
        // The microphone's gain changed since, either way.
        for now_db in [-70.0f32 + 5.0, -30.0] {
            let (_, output) = first_words(&memory, &bursts(now_db, 12.0));
            let level = bursts_level(&output);
            assert!((level - steady).abs() < 1.5, "{now_db}: {level} {steady}");
        }
    }
}
