//! The processing chain: the effects of a preset, one after the other.
//!
//! Every effect of the preset has its stage, switched on or off: a stage that is off is not
//! computed (it costs nothing) and passes the voice on, delayed by the effect's own delay, so
//! the chain's delay never changes and switching crossfades without a click. An effect switched
//! on again first runs unheard until it has settled on the voice of now (nothing it held from
//! before comes out), then fades in. Settings change while running (`retune`); an effect whose
//! structure changes (an equalizer band added…) is built again off the audio thread and
//! `replace`d: the new one settles alongside the old one, then crossfades. The other stages keep
//! what they learned of the voice (the leveler its level).
//!
//! The voice changer ([`Disguise`]) has a stage of its own, before the limiter and the gain that end
//! the preset: put on, moved or taken off while the preset carries on ([`Chain::set_disguise`]). Without it, nothing runs and
//! nothing is delayed; the delay of a changed voice is therefore not part of the chain's.

use crate::Error;
use crate::dsp::{AutoToneSettings, DenoiseSettings, Disguise, DisguiseSettings, Effect, LevelerSettings, VoiceMemory};
use crate::preset::{EffectSettings, Preset};

/// Length of the crossfades of a stage switched on or off, or replaced.
const FADE_MS: f32 = 20.0;
/// How long an effect switched on or replaced runs unheard, on top of its own delay: enough for
/// the gate, compressor and detectors to follow the voice.
const SETTLE_MS: f32 = 200.0;
/// Most samples a stage handles at once: the size of the work buffers (longer blocks are cut), and
/// that of the frames of `isolate` and `denoise`: what one tells of a frame, the other knows in time.
const WORK: usize = 480;

pub struct Chain {
    stages: Vec<Stage>,
    latency: usize,
    /// It has a fixed gain: the level its `leveler` hears is not the microphone's own, and is
    /// not one to share with other chains.
    moves_level: bool,
    sample_rate: f32,
    fade_samples: usize,
    settle_samples: usize,
    /// Work buffers: the input delayed (what a stage off lets through), the replacement's output.
    dry: Vec<f32>,
    other: Vec<f32>,
    /// The voice changer, and the stage it runs before.
    costume: Costume,
    costume_at: usize,
    /// Effects replaced, to be dropped off the audio thread (`take_retired`).
    retired: Vec<Box<dyn Effect>>,
}

/// One effect of the chain, and how much of it is heard.
struct Stage {
    effect: Box<dyn Effect>,
    on: bool,
    /// Share of the effect in the output: 1 heard, 0 passed by (ramps between).
    wet: f32,
    /// Samples the effect still runs unheard after being switched on.
    settle_left: usize,
    /// The input, delayed like the effect: what passes when it is off.
    dry: DelayLine,
    /// The same effect built again, taking over.
    next: Option<Next>,
}

struct Next {
    effect: Box<dyn Effect>,
    settle_left: usize,
    fade_position: usize,
}

impl Chain {
    /// Builds every effect of `preset`, on or off (it must pass `validate`, checked again here).
    pub fn new(preset: &Preset, sample_rate: f32) -> Result<Self, Error> {
        preset.validate(sample_rate).map_err(Error::Preset)?;
        let stages: Vec<Stage> = preset
            .effects
            .iter()
            .map(|settings| {
                let effect = settings.build(sample_rate);
                let on = settings.enabled();
                Stage {
                    dry: DelayLine::new(effect.latency()),
                    effect,
                    on,
                    wet: if on { 1.0 } else { 0.0 },
                    settle_left: 0,
                    next: None,
                }
            })
            .collect();
        let latency = stages.iter().map(|stage| stage.effect.latency()).sum();
        let level = |effect: &EffectSettings| matches!(effect, EffectSettings::Limiter(_) | EffectSettings::Gain(_));
        let costume_at = preset
            .effects
            .iter()
            .rposition(|effect| !level(effect))
            .map_or(0, |last| last + 1);
        Ok(Self {
            costume: Costume {
                worn: preset
                    .disguise
                    .as_ref()
                    .map(|disguise| Box::new(Disguise::new(disguise, sample_rate))),
                ..Costume::default()
            },
            costume_at,
            // Each stage retires at most two effects per change: room for many changes between
            // two collections.
            retired: Vec::with_capacity(4 * (stages.len() + 1)),
            stages,
            latency,
            moves_level: preset
                .effects
                .iter()
                .any(|effect| matches!(effect, EffectSettings::Gain(_))),
            sample_rate,
            fade_samples: samples(FADE_MS, sample_rate),
            settle_samples: samples(SETTLE_MS, sample_rate),
            dry: vec![0.0; WORK],
            other: vec![0.0; WORK],
        })
    }

    /// Delay of the whole chain, in samples: the same whichever effects are on.
    pub fn latency(&self) -> usize {
        self.latency
    }

    pub fn len(&self) -> usize {
        self.stages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }

    /// Whether stage `index` is on.
    pub fn is_on(&self, index: usize) -> bool {
        self.stages.get(index).is_some_and(|stage| stage.on)
    }

    /// The gain the chain's automatic level (the first one that is on) aims at now, in dB.
    pub fn auto_gain_db(&self) -> Option<f32> {
        self.stages
            .iter()
            .filter(|stage| stage.on)
            .find_map(|stage| stage.effect.auto_gain_db())
    }

    /// Adds what the effects that are on have learned of the voice to `memory`.
    pub fn remember(&self, memory: &mut VoiceMemory) {
        let level_before = (memory.level_db, memory.speech_s);
        for stage in self.stages.iter().filter(|stage| stage.on) {
            stage.effect.remember(memory);
        }
        if self.moves_level {
            (memory.level_db, memory.speech_s) = level_before;
        }
    }

    /// Starts from what is already known of the voice, or from nothing: before the chain is
    /// heard (the level is there at once, it does not glide). Without allocating.
    pub fn recall(&mut self, memory: &VoiceMemory) {
        let mut memory = *memory;
        if self.moves_level {
            memory.level_db = None;
        }
        for stage in &mut self.stages {
            stage.effect.recall(&memory);
        }
    }

    /// Processes a block of mono samples in place (real-time safe).
    pub fn process(&mut self, block: &mut [f32]) {
        let Self {
            stages,
            dry,
            other,
            retired,
            fade_samples,
            costume,
            costume_at,
            ..
        } = self;
        for part in block.chunks_mut(WORK) {
            let (before, after) = stages.split_at_mut(*costume_at);
            // What an effect tells of the voice, those after it know.
            let mut voice = None;
            for stage in before {
                stage.effect.told_voice(voice);
                stage.process(part, dry, other, *fade_samples, retired);
                if stage.on {
                    voice = stage.effect.hears_voice().or(voice);
                }
            }
            costume.process(part, other, *fade_samples, retired);
            for stage in after {
                stage.process(part, dry, other, *fade_samples, retired);
            }
        }
    }

    /// Another voice changer, built from other settings, or none: it settles unheard, then
    /// crossfades.
    pub fn set_disguise(&mut self, disguise: Option<Box<Disguise>>) {
        let settle = match &disguise {
            Some(disguise) => disguise.delay() + self.settle_samples,
            None => 0,
        };
        if let Some(Fitting { worn: Some(old), .. }) = self.costume.wear(disguise, settle) {
            retire(&mut self.retired, old);
        }
    }

    /// Moves the voice changer last given to `settings`, for the same voice
    /// (`DisguiseSettings::retunes`), without allocating.
    pub fn follow_disguise(&mut self, settings: &DisguiseSettings) {
        if let Some(disguise) = self.costume.newest() {
            disguise.follow(settings);
        }
    }

    /// New settings for stage `index`, of the same structure (`EffectSettings::retunes`):
    /// taken while running, without allocating.
    pub fn retune(&mut self, index: usize, settings: &EffectSettings) {
        if let Some(stage) = self.stages.get_mut(index) {
            stage.effect.retune(settings, self.sample_rate);
            if let Some(next) = &mut stage.next {
                next.effect.retune(settings, self.sample_rate);
            }
        }
    }

    /// Switches stage `index` on (it settles unheard, then fades in) or off (it fades out).
    pub fn set_on(&mut self, index: usize, on: bool) {
        let Some(stage) = self.stages.get_mut(index) else {
            return;
        };
        if on == stage.on {
            return;
        }
        stage.on = on;
        // Still partly heard: it never stopped running, it only fades back in.
        stage.settle_left = if on && stage.wet == 0.0 {
            stage.effect.latency() + self.settle_samples
        } else {
            0
        };
    }

    /// The effect of stage `index` built again (with the same delay): it settles alongside the
    /// current one, then crossfades. A stage off takes it at once.
    pub fn replace(&mut self, index: usize, effect: Box<dyn Effect>) {
        let Some(stage) = self.stages.get_mut(index) else {
            self.retire(effect);
            return;
        };
        if effect.latency() != stage.effect.latency() {
            // Would shift the voice in time: refused (the chain must be built again).
            debug_assert!(false, "a replacement with another delay");
            self.retire(effect);
            return;
        }
        let replaced = if !stage.on && stage.wet == 0.0 {
            Some(std::mem::replace(&mut stage.effect, effect))
        } else {
            let settle_left = effect.latency() + self.settle_samples;
            stage
                .next
                .replace(Next {
                    effect,
                    settle_left,
                    fade_position: 0,
                })
                .map(|next| next.effect)
        };
        if let Some(effect) = replaced {
            self.retire(effect);
        }
    }

    /// An effect replaced and no longer used, to be dropped off the audio thread.
    pub fn take_retired(&mut self) -> Option<Box<dyn Effect>> {
        self.retired.pop()
    }

    fn retire(&mut self, effect: Box<dyn Effect>) {
        retire(&mut self.retired, effect);
    }

    /// Processes a whole recording in blocks of `block` samples and returns as many samples,
    /// lined up with the input: the chain's delay is removed (by feeding silence at the end).
    pub fn process_all(&mut self, input: &[f32], block: usize) -> Vec<f32> {
        let mut audio = Vec::with_capacity(input.len() + self.latency);
        audio.extend_from_slice(input);
        audio.resize(input.len() + self.latency, 0.0);
        for chunk in audio.chunks_mut(block.max(1)) {
            self.process(chunk);
        }
        audio.drain(..self.latency);
        audio
    }
}

/// What the effects learn of a voice from a recording of it, whatever the preset it will go
/// through (about 1 % of its length on a recent processor).
pub fn learn(recording: &[f32]) -> Result<VoiceMemory, Error> {
    let preset = Preset {
        description: String::new(),
        effects: vec![
            EffectSettings::Denoise(DenoiseSettings::default()),
            EffectSettings::Leveler(LevelerSettings::default()),
            EffectSettings::AutoTone(AutoToneSettings::default()),
        ],
        disguise: None,
    };
    let mut chain = Chain::new(&preset, crate::SAMPLE_RATE as f32)?;
    chain.process_all(recording, WORK);
    let mut memory = VoiceMemory::default();
    chain.remember(&mut memory);
    Ok(memory)
}

/// The voice changer worn, and the one about to be.
#[derive(Default)]
struct Costume {
    worn: Option<Box<Disguise>>,
    coming: Option<Fitting>,
    /// Asked for while another one was fading in: its turn comes next.
    after: Option<Fitting>,
}

struct Fitting {
    /// `None`: the voice as it is.
    worn: Option<Box<Disguise>>,
    settle_left: usize,
    faded: usize,
}

impl Costume {
    /// Returns what was still to come, and no longer is.
    fn wear(&mut self, worn: Option<Box<Disguise>>, settle_left: usize) -> Option<Fitting> {
        let next = Fitting {
            worn,
            settle_left,
            faded: 0,
        };
        match &self.coming {
            // Already heard: it finishes, or a click would be.
            Some(coming) if coming.faded > 0 => self.after.replace(next),
            _ => self.coming.replace(next),
        }
    }

    /// The last one given.
    fn newest(&mut self) -> Option<&mut Disguise> {
        let fitting = self.after.as_mut().or(self.coming.as_mut());
        match fitting {
            Some(fitting) => fitting.worn.as_deref_mut(),
            None => self.worn.as_deref_mut(),
        }
    }

    fn process(
        &mut self,
        block: &mut [f32],
        other: &mut [f32],
        fade_samples: usize,
        retired: &mut Vec<Box<dyn Effect>>,
    ) {
        let Some(coming) = &mut self.coming else {
            if let Some(worn) = &mut self.worn {
                worn.process(block);
            }
            return;
        };
        let other = &mut other[..block.len()];
        other.copy_from_slice(block);
        if let Some(next) = &mut coming.worn {
            next.process(other);
        }
        if let Some(worn) = &mut self.worn {
            worn.process(block);
        }
        for (sample, &new) in block.iter_mut().zip(other.iter()) {
            if coming.settle_left > 0 {
                coming.settle_left -= 1;
            } else {
                coming.faded += 1;
                *sample += (new - *sample) * (coming.faded as f32 / fade_samples as f32).min(1.0);
            }
        }
        if coming.faded >= fade_samples
            && let Some(coming) = self.coming.take()
        {
            if let Some(old) = std::mem::replace(&mut self.worn, coming.worn) {
                retire(retired, old);
            }
            self.coming = self.after.take();
        }
    }
}

/// Keeps `effect` to be dropped later; when there is no room left (nobody collected them for
/// a long time), drops it here, which is rare and harmless.
fn retire(retired: &mut Vec<Box<dyn Effect>>, effect: Box<dyn Effect>) {
    if retired.len() < retired.capacity() {
        retired.push(effect);
    }
}

impl Stage {
    fn process(
        &mut self,
        block: &mut [f32],
        dry: &mut [f32],
        other: &mut [f32],
        fade_samples: usize,
        retired: &mut Vec<Box<dyn Effect>>,
    ) {
        let count = block.len();
        let dry = &mut dry[..count];
        dry.copy_from_slice(block);
        self.dry.process(dry);
        if !self.on && self.wet == 0.0 {
            // Off: not computed. A replacement waiting takes over at once, unheard.
            block.copy_from_slice(dry);
            if let Some(next) = self.next.take() {
                retire(retired, std::mem::replace(&mut self.effect, next.effect));
            }
            return;
        }
        if let Some(next) = &mut self.next {
            let other = &mut other[..count];
            other.copy_from_slice(block);
            next.effect.process(other);
            self.effect.process(block);
            let step = 1.0 / fade_samples as f32;
            for (sample, &new) in block.iter_mut().zip(other.iter()) {
                if next.settle_left > 0 {
                    next.settle_left -= 1;
                } else {
                    let t = (next.fade_position as f32 * step).min(1.0);
                    *sample += (new - *sample) * t;
                    next.fade_position += 1;
                }
            }
            if next.fade_position >= fade_samples
                && let Some(next) = self.next.take()
            {
                retire(retired, std::mem::replace(&mut self.effect, next.effect));
            }
        } else {
            self.effect.process(block);
        }
        if self.on && self.wet == 1.0 && self.settle_left == 0 {
            return;
        }
        let step = 1.0 / fade_samples as f32;
        for (sample, &passed) in block.iter_mut().zip(dry.iter()) {
            let target = if self.on && self.settle_left == 0 { 1.0 } else { 0.0 };
            self.settle_left = self.settle_left.saturating_sub(1);
            self.wet = if self.wet < target {
                (self.wet + step).min(target)
            } else {
                (self.wet - step).max(target)
            };
            *sample = passed + (*sample - passed) * self.wet;
        }
    }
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

    fn process(&mut self, block: &mut [f32]) {
        if self.samples.is_empty() {
            return;
        }
        for sample in block {
            *sample = std::mem::replace(&mut self.samples[self.position], *sample);
            self.position = (self.position + 1) % self.samples.len();
        }
    }
}

fn samples(ms: f32, sample_rate: f32) -> usize {
    ((ms * 0.001 * sample_rate).round() as usize).max(1)
}

/// What changes between the preset running and `new`, stage by stage, for a chain built from
/// `old` to become `new` without being built again; `None` when it must be (other effects, in
/// another order, or one whose delay changes).
pub fn changes(old: &Preset, new: &Preset, sample_rate: f32) -> Option<Vec<Change>> {
    if old.effects.len() != new.effects.len() {
        return None;
    }
    let mut changes = Vec::new();
    for (index, (old, new)) in old.effects.iter().zip(&new.effects).enumerate() {
        if old.kind() != new.kind() {
            return None;
        }
        if !old.same_settings(new) {
            if old.retunes(new, sample_rate) {
                changes.push(Change::Retune(index, new.clone()));
            } else if old.latency(sample_rate) == new.latency(sample_rate) {
                changes.push(Change::Replace(index, new.clone()));
            } else {
                return None;
            }
        }
        if old.enabled() != new.enabled() {
            changes.push(Change::SetOn(index, new.enabled()));
        }
    }
    match (&old.disguise, &new.disguise) {
        (old, new) if old == new => {}
        (Some(old), Some(new)) if old.retunes(new) => changes.push(Change::FollowDisguise(new.clone())),
        (_, new) => changes.push(Change::Disguise(new.clone())),
    }
    Some(changes)
}

/// One change of a stage, in the order to make them.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Retune(usize, EffectSettings),
    /// The effect built again from these settings.
    Replace(usize, EffectSettings),
    SetOn(usize, bool),
    /// Another voice changer, or none.
    Disguise(Option<DisguiseSettings>),
    /// The same one, moved.
    FollowDisguise(DisguiseSettings),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, peak, sine, speech};
    use crate::preset::{BUILTIN_PRESETS, find_preset};

    /// Speech-like test audio: quiet noise, with tone bursts of changing level and pitch.
    fn test_audio() -> Vec<f32> {
        let mut audio = noise(0.002, 3.0, 9);
        for (index, (start, frequency, amplitude)) in [
            (0.3, 180.0, 0.05),
            (1.0, 2500.0, 0.3),
            (1.6, 7000.0, 0.1),
            (2.2, 400.0, 0.9),
        ]
        .iter()
        .enumerate()
        {
            let burst = sine(*frequency, *amplitude, 0.4 + 0.05 * index as f32);
            let first = (start * RATE) as usize;
            for (sample, add) in audio[first..].iter_mut().zip(burst) {
                *sample += add;
            }
        }
        audio
    }

    fn chain(name: &str) -> Chain {
        let preset = find_preset(name, None).unwrap().load(RATE).unwrap();
        Chain::new(&preset, RATE).unwrap()
    }

    #[test]
    fn every_builtin_preset_gives_the_same_output_whatever_the_block_size() {
        let input = test_audio();
        for (name, _) in BUILTIN_PRESETS {
            let reference = chain(name).process_all(&input, 480);
            for block in [1, 37, 1024] {
                let output = chain(name).process_all(&input, block);
                let difference = reference
                    .iter()
                    .zip(&output)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f32::max);
                assert!(difference < 1e-6, "{name}, blocks of {block}: {difference}");
            }
            assert_eq!(reference.len(), input.len());
            assert!(reference.iter().all(|x| x.is_finite()), "{name}");
        }
    }

    #[test]
    fn processed_voice_stays_under_the_limiter_ceiling() {
        let mut loud = test_audio();
        for sample in &mut loud {
            *sample *= 4.0;
        }
        for name in ["voice-clean", "broadcast"] {
            let output = chain(name).process_all(&loud, 480);
            assert!(peak(&output) <= 0.8913, "{name}: {}", peak(&output));
        }
    }

    fn parse(text: &str) -> Preset {
        Preset::parse(text).unwrap()
    }

    /// The largest jump between two samples.
    fn largest_step(samples: &[f32]) -> f32 {
        samples
            .windows(2)
            .map(|pair| (pair[0] - pair[1]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn an_effect_off_passes_the_voice_delayed_like_it_and_costs_nothing() {
        let preset = parse(
            "[[effect]]
type = \"denoise\"
enabled = false

[[effect]]
type = \"gain\"
gain_db = -6
enabled = false
",
        );
        let mut chain = Chain::new(&preset, RATE).unwrap();
        assert_eq!(chain.latency(), 960, "the same delay as when it is on");
        let input = test_audio();
        assert_eq!(chain.process_all(&input, 480), input);
    }

    #[test]
    fn switching_an_effect_off_and_on_crossfades_without_a_click() {
        let preset = parse(
            "[[effect]]
type = \"gain\"
gain_db = -20

[[effect]]
type = \"limiter\"
",
        );
        let mut chain = Chain::new(&preset, RATE).unwrap();
        let latency = chain.latency();
        let mut audio = sine(500.0, 0.5, 2.0);
        let natural = largest_step(&audio);
        let mut blocks = audio.chunks_mut(480);
        for block in blocks.by_ref().take(20) {
            chain.process(block);
        }
        chain.set_on(0, false);
        for block in blocks.by_ref().take(50) {
            chain.process(block);
        }
        chain.set_on(0, true);
        for block in blocks {
            chain.process(block);
        }
        assert_eq!(chain.latency(), latency);
        assert!(
            largest_step(&audio) <= natural * 1.01,
            "{} for {natural}",
            largest_step(&audio)
        );
        let level = |from: f32, to: f32| peak(&audio[(from * RATE) as usize..(to * RATE) as usize]);
        assert!((level(0.1, 0.2) - 0.05).abs() < 0.002, "on: -20 dB");
        assert!((level(0.4, 0.7) - 0.5).abs() < 0.01, "off: untouched");
        // Switched on again at 0.7 s: unheard while it settles (200 ms), then -20 dB.
        assert!((level(0.72, 0.9) - 0.5).abs() < 0.01, "settling");
        assert!((level(1.0, 2.0) - 0.05).abs() < 0.002, "on again");
    }

    #[test]
    fn a_replaced_effect_settles_then_crossfades_and_the_others_carry_on() {
        let mut preset = parse(
            "[[effect]]
type = \"eq\"
bands = [{ type = \"peak\", frequency_hz = 1000, gain_db = -12 }]
",
        );
        let mut chain = Chain::new(&preset, RATE).unwrap();
        let mut audio = sine(1000.0, 0.5, 1.0);
        let natural = largest_step(&audio);
        let (first, rest) = audio.split_at_mut(9600);
        chain.process(first);
        // A second band: another structure, built again.
        let EffectSettings::Eq(eq) = &mut preset.effects[0] else {
            unreachable!()
        };
        eq.bands.push(eq.bands[0].clone());
        let changes = changes(
            &parse(
                "[[effect]]
type = \"eq\"
bands = [{ type = \"peak\", frequency_hz = 1000, gain_db = -12 }]
",
            ),
            &preset,
            RATE,
        )
        .unwrap();
        assert!(matches!(changes[..], [Change::Replace(0, _)]), "{changes:?}");
        chain.replace(0, preset.effects[0].build(RATE));
        for block in rest.chunks_mut(480) {
            chain.process(block);
        }
        assert!(largest_step(&audio) <= natural, "no click");
        let level = |from: f32, to: f32| peak(&audio[(from * RATE) as usize..(to * RATE) as usize]);
        assert!(
            (level(0.3, 0.4) - 0.5 * 0.2512).abs() < 0.005,
            "the old one while the new one settles"
        );
        assert!((level(0.6, 1.0) - 0.5 * 0.0631).abs() < 0.005, "-24 dB once taken over");
        assert!(chain.take_retired().is_some(), "the old one, to drop elsewhere");
    }

    #[test]
    fn changes_say_what_to_retune_replace_or_switch() {
        let old = find_preset("voice-clean", None).unwrap().load(RATE).unwrap();
        assert_eq!(changes(&old, &old, RATE), Some(Vec::new()));
        let mut new = old.clone();
        new.effects[1].set_enabled(false);
        let EffectSettings::Compressor(compressor) = &mut new.effects[6] else {
            unreachable!()
        };
        compressor.threshold_db = -20.0;
        let EffectSettings::HighPass(high_pass) = &mut new.effects[0] else {
            unreachable!()
        };
        high_pass.slope_db = 24.0;
        let found = changes(&old, &new, RATE).unwrap();
        assert!(
            matches!(
                found[..],
                [Change::Replace(0, _), Change::SetOn(1, false), Change::Retune(6, _)]
            ),
            "{found:?}"
        );
        // Another look-ahead changes the delay: built again; so are other effects.
        let mut longer = old.clone();
        let EffectSettings::Limiter(limiter) = &mut longer.effects[8] else {
            unreachable!()
        };
        limiter.lookahead_ms = 10.0;
        assert_eq!(changes(&old, &longer, RATE), None);
        let broadcast = find_preset("broadcast", None).unwrap().load(RATE).unwrap();
        assert!(
            changes(&old, &broadcast, RATE).is_some(),
            "the same effects in the same order"
        );
        let raw = find_preset("raw", None).unwrap().load(RATE).unwrap();
        assert_eq!(changes(&old, &raw, RATE), None);
    }

    #[test]
    fn raw_changes_nothing_and_the_latency_is_removed() {
        let input = test_audio();
        let mut raw = chain("raw");
        assert_eq!(raw.latency(), 0);
        assert_eq!(raw.process_all(&input, 480), input);
        let voice = chain("voice-clean");
        assert!(voice.latency() >= 960, "{}", voice.latency());
    }

    #[test]
    fn a_voice_is_put_on_and_taken_off_without_a_click() {
        let preset = parse("[[effect]]\ntype = \"gain\"\n\n[[effect]]\ntype = \"limiter\"\n");
        let mut chain = Chain::new(&preset, RATE).unwrap();
        let latency = chain.latency();
        let input = sine(300.0, 0.3, 3.0);
        let mut audio = input.clone();
        let natural = largest_step(&audio);
        let robot = DisguiseSettings::new("low");
        for (index, block) in audio.chunks_mut(480).enumerate() {
            match index {
                50 => chain.set_disguise(Some(Box::new(Disguise::new(&robot, RATE)))),
                // Taken off, and put on again while it still fades.
                150 => chain.set_disguise(None),
                151 => chain.set_disguise(Some(Box::new(Disguise::new(&robot, RATE)))),
                200 => chain.set_disguise(None),
                _ => {}
            }
            chain.process(block);
        }
        assert_eq!(chain.latency(), latency);
        assert!(
            largest_step(&audio) < natural * 1.6,
            "{} for {natural}",
            largest_step(&audio)
        );
        // Until it is put on, and once it is off: the voice as it was, only delayed.
        let same = |from: usize, to: usize| {
            input[from - latency..to - latency]
                .iter()
                .zip(&audio[from..to])
                .all(|(a, b)| (a - b).abs() < 1e-5)
        };
        assert!(same(2_000, 24_000));
        assert!(!same(60_000, 70_000));
        assert!(same(110_000, 144_000));
        assert!(chain.take_retired().is_some(), "dropped elsewhere");
    }

    #[test]
    fn a_voice_worn_is_said_apart_from_the_preset() {
        let plain = find_preset("voice-clean", None).unwrap().load(RATE).unwrap();
        let wearing = |disguise: DisguiseSettings| Preset {
            disguise: Some(disguise),
            ..plain.clone()
        };
        let robot = wearing(DisguiseSettings::new("robot"));
        let stronger = wearing(DisguiseSettings {
            strength: 140,
            ..DisguiseSettings::new("robot")
        });
        let found = |old: &Preset, new: &Preset| changes(old, new, RATE).unwrap();
        assert!(matches!(found(&plain, &robot)[..], [Change::Disguise(Some(_))]));
        assert!(matches!(found(&robot, &stronger)[..], [Change::FollowDisguise(_)]));
        assert!(matches!(
            found(&robot, &wearing(DisguiseSettings::new("cave")))[..],
            [Change::Disguise(Some(_))]
        ));
        assert!(matches!(found(&robot, &plain)[..], [Change::Disguise(None)]));
        assert_eq!(found(&robot, &robot), Vec::new());
        // Never in the preset's file.
        assert_eq!(robot.to_toml("mine"), plain.to_toml("mine"));
    }

    #[test]
    fn the_level_follows_a_voice_and_no_other_sound() {
        let preset = |denoise: &str| {
            Preset::parse(&format!(
                "[[effect]]\ntype = \"denoise\"\nmax_reduction_db = 0\nenabled = {denoise}\n\
                 [[effect]]\ntype = \"leveler\"\nvoice_floor_db = -90\n"
            ))
            .unwrap()
        };
        // A fan is no voice to the noise suppressor. Without it, nothing tells them apart.
        let fan = noise(0.001, 3.0, 11);
        let mut chain = Chain::new(&preset("true"), RATE).unwrap();
        chain.process(&mut fan.clone());
        assert_eq!(chain.auto_gain_db(), Some(0.0));
        chain.set_on(0, false);
        chain.process(&mut fan.clone());
        assert!(chain.auto_gain_db().unwrap() > 20.0, "{:?}", chain.auto_gain_db());
    }

    #[test]
    fn a_voice_isolated_says_nothing_of_the_noise_of_the_microphone() {
        let preset = parse("[[effect]]\ntype = \"isolate\"\n\n[[effect]]\ntype = \"denoise\"\n");
        let mut chain = Chain::new(&preset, RATE).unwrap();
        chain.process(&mut speech(8.0));
        chain.process(&mut noise(1e-5, 3.0, 2));
        let mut memory = VoiceMemory {
            clean: Some(0.25),
            ..VoiceMemory::default()
        };
        chain.remember(&mut memory);
        assert_eq!(memory.clean, Some(0.25), "what was known stays");
        chain.set_on(0, false);
        chain.process(&mut speech(8.0));
        chain.process(&mut noise(1e-5, 3.0, 2));
        chain.remember(&mut memory);
        assert_ne!(memory.clean, Some(0.25), "off, the noise is the microphone's own");
    }
}
