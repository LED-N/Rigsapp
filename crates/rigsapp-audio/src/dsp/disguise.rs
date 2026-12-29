//! The voice changer: ready-made voices for fun (a squirrel, a monster, a robot, a walkie-talkie…)
//! which the user puts on in one click, over whatever preset cleans their voice.
//!
//! A disguise is not an effect of a preset: it comes and goes without touching the preset, and is
//! never written in its file. The chain runs it just before the limiter that ends the
//! preset ([`crate::chain`]), so it works on a voice already clean and level.
//!
//! Each voice is a [`Recipe`]: the pitch and the timbre moved ([`super::pitch`]), then what a
//! machine or a place does to a voice (a narrow band, crackle, an echo, a room…). Three settings
//! move it from there: the pitch, the timbre, and how strong it is.
//!
//! `process` neither allocates nor waits.

use std::f32::consts::TAU;

use super::pitch::{self, Layer, MAX_LAYERS, Melody, PitchShifter, Shift};
use super::{Biquad, BiquadKind, Effect, GLIDE_MS, butterworth, glide, smoothing};
use crate::preset::EffectSettings;

/// Farthest the user moves the pitch and the timbre, in semitones.
pub const MOST_SEMITONES: i8 = 12;
/// How strong the voice is, in %: as made at 100.
pub const LEAST_STRENGTH: u8 = 20;
pub const MOST_STRENGTH: u8 = 150;

/// The voices, in the order an interface shows them.
pub const DISGUISES: [&str; 20] = [
    "squirrel",
    "helium",
    "child",
    "high",
    "low",
    "giant",
    "monster",
    "demon",
    "ghost",
    "alien",
    "robot",
    "tuned",
    "console",
    "crowd",
    "radio",
    "phone",
    "megaphone",
    "underwater",
    "cave",
    "cathedral",
];

/// A voice put on, and how the user moved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisguiseSettings {
    /// One of [`DISGUISES`].
    pub voice: String,
    /// In semitones, over what the voice does by itself.
    pub pitch: i8,
    pub timbre: i8,
    /// In %.
    pub strength: u8,
}

impl DisguiseSettings {
    pub fn new(voice: &str) -> Self {
        Self {
            voice: voice.to_owned(),
            pitch: 0,
            timbre: 0,
            strength: 100,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if recipe(&self.voice).is_none() {
            return Err(format!("no voice named \"{}\"", self.voice));
        }
        if self.pitch.abs() > MOST_SEMITONES || self.timbre.abs() > MOST_SEMITONES {
            return Err(format!(
                "the pitch and the timbre go from -{MOST_SEMITONES} to {MOST_SEMITONES}"
            ));
        }
        if !(LEAST_STRENGTH..=MOST_STRENGTH).contains(&self.strength) {
            return Err(format!(
                "the strength goes from {LEAST_STRENGTH} to {MOST_STRENGTH} (got {})",
                self.strength
            ));
        }
        Ok(())
    }

    /// Whether the pitch or the timbre move at all: a voice that is only a place or a machine
    /// comes with no delay.
    fn shifts(&self) -> bool {
        self.pitch != 0 || self.timbre != 0 || recipe(&self.voice).is_some_and(|recipe| recipe.shifts())
    }

    /// Whether a disguise made for these can take `new` while running.
    pub fn retunes(&self, new: &Self) -> bool {
        self.voice == new.voice && self.shifts() == new.shifts()
    }
}

/// A voice of a recipe: pitch and timbre in semitones, level in dB.
type Voice = (f32, f32, f32);

/// What makes a voice. At rest: nothing.
#[derive(Clone, Copy)]
struct Recipe {
    voices: &'static [Voice],
    melody: Melody,
    /// Semitones, times a second.
    wobble: (f32, f32),
    whisper: f32,
    /// Only what is between these is kept (hertz).
    band: Option<(f32, f32)>,
    /// Overdrive, in dB.
    drive: f32,
    /// Multiplied by a tone (hertz), for this share.
    ring: (f32, f32),
    /// One sample in so many is kept, on so many steps up and down: an old game console.
    crush: Option<(u32, f32)>,
    /// Several of the same voice, a little apart: this share.
    chorus: f32,
    /// Louder and softer: times a second, share.
    tremolo: (f32, f32),
    /// A noise while the user speaks.
    hiss: f32,
    /// Milliseconds, share that comes back, level.
    echo: (f32, f32, f32),
    /// Seconds a sound lasts in the room, level.
    room: (f32, f32),
    gain_db: f32,
}

const PLAIN: Recipe = Recipe {
    voices: &[(0.0, 0.0, 0.0)],
    melody: Melody::Own,
    wobble: (0.0, 0.0),
    whisper: 0.0,
    band: None,
    drive: 0.0,
    ring: (0.0, 0.0),
    crush: None,
    chorus: 0.0,
    tremolo: (0.0, 0.0),
    hiss: 0.0,
    echo: (0.0, 0.0, 0.0),
    room: (0.0, 0.0),
    gain_db: 0.0,
};

impl Recipe {
    fn shifts(&self) -> bool {
        self.voices != PLAIN.voices || self.melody != Melody::Own || self.wobble.0 > 0.0 || self.whisper > 0.0
    }
}

fn recipe(voice: &str) -> Option<Recipe> {
    Some(match voice {
        "squirrel" => Recipe {
            voices: &[(11.0, 6.0, 0.0)],
            ..PLAIN
        },
        // The gas makes sound faster in the mouth, and leaves the vocal cords as they are.
        "helium" => Recipe {
            voices: &[(1.0, 8.0, 0.0)],
            ..PLAIN
        },
        "child" => Recipe {
            voices: &[(7.0, 3.5, 0.0)],
            ..PLAIN
        },
        "high" => Recipe {
            voices: &[(7.0, 2.2, 0.0)],
            ..PLAIN
        },
        "low" => Recipe {
            voices: &[(-5.0, -2.2, 0.0)],
            ..PLAIN
        },
        "giant" => Recipe {
            voices: &[(-8.0, -6.0, 0.0)],
            room: (0.9, 0.10),
            ..PLAIN
        },
        "monster" => Recipe {
            voices: &[(-9.0, -5.0, 0.0), (-16.0, -7.0, -4.0)],
            drive: 14.0,
            ..PLAIN
        },
        "demon" => Recipe {
            voices: &[(-7.0, -4.0, 0.0), (-13.0, -5.0, -2.0), (-1.0, 1.0, -8.0)],
            ring: (38.0, 0.25),
            drive: 8.0,
            room: (2.2, 0.16),
            gain_db: 2.5,
            ..PLAIN
        },
        "ghost" => Recipe {
            voices: &[(2.0, 1.0, 0.0)],
            whisper: 1.0,
            wobble: (0.6, 0.7),
            room: (3.5, 0.38),
            echo: (330.0, 0.35, 0.25),
            gain_db: -1.5,
            ..PLAIN
        },
        "alien" => Recipe {
            voices: &[(4.0, 5.0, 0.0), (-3.0, 2.0, -5.0)],
            wobble: (1.0, 6.0),
            ring: (210.0, 0.32),
            gain_db: 3.0,
            ..PLAIN
        },
        "robot" => Recipe {
            voices: &[(0.0, 0.0, 0.0), (0.12, -1.0, -3.0)],
            melody: Melody::Flat(110.0),
            ring: (55.0, 0.3),
            echo: (11.0, 0.45, 0.45),
            gain_db: 2.0,
            ..PLAIN
        },
        "tuned" => Recipe {
            melody: Melody::Tuned,
            chorus: 0.3,
            room: (1.4, 0.14),
            ..PLAIN
        },
        "console" => Recipe {
            crush: Some((8, 12.0)),
            band: Some((180.0, 5_000.0)),
            ..PLAIN
        },
        "crowd" => Recipe {
            voices: &[(0.0, 0.0, 0.0), (-4.0, -2.0, -2.0), (4.0, 2.0, -3.0), (-0.4, 1.0, -3.0)],
            wobble: (0.25, 0.8),
            chorus: 0.5,
            room: (1.2, 0.2),
            ..PLAIN
        },
        "radio" => Recipe {
            band: Some((420.0, 2_900.0)),
            drive: 20.0,
            hiss: 0.010,
            gain_db: -2.0,
            ..PLAIN
        },
        "phone" => Recipe {
            band: Some((320.0, 3_300.0)),
            drive: 6.0,
            ..PLAIN
        },
        "megaphone" => Recipe {
            band: Some((550.0, 4_200.0)),
            drive: 26.0,
            echo: (120.0, 0.2, 0.18),
            gain_db: -3.0,
            ..PLAIN
        },
        "underwater" => Recipe {
            band: Some((60.0, 620.0)),
            wobble: (0.35, 2.3),
            tremolo: (3.1, 0.3),
            chorus: 0.6,
            gain_db: 3.0,
            ..PLAIN
        },
        "cave" => Recipe {
            echo: (290.0, 0.5, 0.45),
            room: (1.8, 0.2),
            ..PLAIN
        },
        "cathedral" => Recipe {
            room: (4.5, 0.33),
            gain_db: -1.0,
            ..PLAIN
        },
        _ => return None,
    })
}

/// A level of voice where the overdrive changes nothing to the loudness.
const VOICE_PEAK: f32 = 0.25;
/// Nothing goes out louder.
const CEILING: f32 = 0.95;
/// Where the softening of what is too loud begins.
const KNEE: f32 = 0.6;
/// The glides move on every so many samples.
const STEP: usize = 16;

pub struct Disguise {
    recipe: Recipe,
    shift: Shift,
    /// The strength, gliding: how far each part of the recipe goes.
    strength: f32,
    target: f32,
    glide: f32,
    shifter: Option<PitchShifter>,
    band: Vec<Biquad>,
    tone: Turn,
    slow: Turn,
    held: (u32, f32),
    chorus: Option<Chorus>,
    echo: Option<Echo>,
    room: Option<Room>,
    /// The loudness of the voice, for the noise under it.
    loudness: f32,
    random: u32,
    hiss_before: f32,
}

impl Disguise {
    /// `settings` must pass `validate`; a voice nobody knows changes nothing.
    pub fn new(settings: &DisguiseSettings, sample_rate: f32) -> Self {
        let recipe = recipe(&settings.voice).unwrap_or(PLAIN);
        let strength = f32::from(settings.strength) / 100.0;
        let band = recipe.band.map_or_else(Vec::new, |(low, high)| {
            let mut band = butterworth(BiquadKind::HighPass, sample_rate, low, 4);
            band.extend(butterworth(BiquadKind::LowPass, sample_rate, high, 4));
            band
        });
        Self {
            shift: shift(&recipe, settings),
            strength,
            target: strength,
            glide: smoothing(GLIDE_MS, sample_rate / STEP as f32),
            shifter: settings.shifts().then(PitchShifter::new),
            band,
            tone: Turn::new(recipe.ring.0, sample_rate),
            slow: Turn::new(recipe.tremolo.0, sample_rate),
            held: (0, 0.0),
            chorus: (recipe.chorus > 0.0).then(|| Chorus::new(sample_rate)),
            echo: (recipe.echo.2 > 0.0).then(|| Echo::new(recipe.echo.0, recipe.echo.1, sample_rate)),
            room: (recipe.room.1 > 0.0).then(|| Room::new(recipe.room.0, sample_rate)),
            loudness: 0.0,
            random: 0x2545_F491,
            hiss_before: 0.0,
            recipe,
        }
    }

    /// Takes new settings while running (`DisguiseSettings::retunes`), without allocating.
    pub fn follow(&mut self, settings: &DisguiseSettings) {
        self.shift = shift(&self.recipe, settings);
        self.target = f32::from(settings.strength) / 100.0;
    }

    /// The delay of the voice, in samples.
    pub fn delay(&self) -> usize {
        self.shifter.as_ref().map_or(0, |_| pitch::DELAY)
    }

    fn noise(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    /// What a machine or a place does to the voice, for a few samples at a time.
    fn colour(&mut self, block: &mut [f32]) {
        self.strength = glide(self.strength, self.target, self.glide);
        let recipe = self.recipe;
        let strength = self.strength;
        // A share cannot go over the whole.
        let share = |part: f32| (part * strength).min(1.0);
        if let Some((every, steps)) = recipe.crush {
            let every = ((every as f32 * strength).round() as u32).max(1);
            let steps = steps / strength;
            for sample in block.iter_mut() {
                if self.held.0 == 0 {
                    self.held = (every, (*sample * steps / VOICE_PEAK).round() * VOICE_PEAK / steps);
                }
                self.held.0 -= 1;
                *sample = self.held.1;
            }
        }
        if !self.band.is_empty() {
            let kept = share(1.0);
            for sample in block.iter_mut() {
                let mut filtered = *sample;
                for filter in &mut self.band {
                    filtered = filter.process_sample(filtered);
                }
                *sample += (filtered - *sample) * kept;
            }
        }
        if recipe.drive > 0.0 {
            let push = 10.0f32.powf(recipe.drive * strength / 20.0);
            let level = VOICE_PEAK / (push * VOICE_PEAK).tanh();
            for sample in block.iter_mut() {
                *sample = (*sample * push).tanh() * level;
            }
        }
        if recipe.ring.1 > 0.0 {
            let part = share(recipe.ring.1);
            for sample in block.iter_mut() {
                // As loud multiplied as not: a tone has 0.707 of the power.
                *sample *= 1.0 - part + part * std::f32::consts::SQRT_2 * self.tone.next();
            }
        }
        if recipe.tremolo.1 > 0.0 {
            let part = share(recipe.tremolo.1);
            for sample in block.iter_mut() {
                *sample *= 1.0 - part * (0.5 + 0.5 * self.slow.next());
            }
        }
        if let Some(chorus) = &mut self.chorus {
            chorus.process(block, share(recipe.chorus));
        }
        if recipe.hiss > 0.0 {
            for sample in block.iter_mut() {
                let noise = self.noise();
                let level = sample.abs();
                let speed = if level > self.loudness { 0.01 } else { 0.0002 };
                self.loudness += (level - self.loudness) * speed;
                // Brighter than plain noise: what is left of it without what changes slowly.
                let bright = noise - self.hiss_before;
                self.hiss_before = noise;
                *sample += bright * recipe.hiss * strength * (self.loudness * 20.0).min(1.0);
            }
        }
        if let Some(echo) = &mut self.echo {
            echo.process(block, share(recipe.echo.2));
        }
        if let Some(room) = &mut self.room {
            room.process(block, share(recipe.room.1));
        }
        let gain = 10.0f32.powf(recipe.gain_db / 20.0);
        for sample in block.iter_mut() {
            *sample = soften(*sample * gain);
        }
    }
}

impl Effect for Disguise {
    fn process(&mut self, block: &mut [f32]) {
        for part in block.chunks_mut(STEP) {
            if let Some(shifter) = &mut self.shifter {
                shifter.process(part, &self.shift);
            }
            self.colour(part);
        }
        for filter in &mut self.band {
            filter.flush();
        }
        if self.loudness < 1e-9 {
            self.loudness = 0.0;
        }
    }

    /// A disguise is not an effect of a preset: see [`Disguise::follow`].
    fn retune(&mut self, _settings: &EffectSettings, _sample_rate: f32) {}
}

/// What the pitch shifter does for these settings. The strength moves the pitch and the timbre
/// too: half as strong, half as far.
fn shift(recipe: &Recipe, settings: &DisguiseSettings) -> Shift {
    let strength = f32::from(settings.strength) / 100.0;
    let semitones = |value: f32| (value / 12.0).exp2();
    let count = recipe.voices.len().min(MAX_LAYERS);
    let mut layers = [Layer {
        pitch: 1.0,
        timbre: 1.0,
        gain: 0.0,
    }; MAX_LAYERS];
    // Together, as loud as one.
    let power: f32 = recipe.voices.iter().map(|voice| 10.0f32.powf(voice.2 / 10.0)).sum();
    for (layer, (pitch, timbre, level)) in layers.iter_mut().zip(recipe.voices) {
        *layer = Layer {
            pitch: semitones(pitch * strength + f32::from(settings.pitch)).clamp(0.25, 4.0),
            timbre: semitones(timbre * strength + f32::from(settings.timbre)).clamp(0.5, 2.2),
            gain: 10.0f32.powf(level / 20.0) / power.sqrt(),
        };
    }
    Shift {
        layers,
        count,
        melody: recipe.melody,
        wobble: recipe.wobble.0 * strength,
        wobble_hz: recipe.wobble.1,
        whisper: (recipe.whisper * strength).min(1.0),
    }
}

/// Untouched up to `KNEE`, then ever less, never over `CEILING`.
fn soften(sample: f32) -> f32 {
    let level = sample.abs();
    if level <= KNEE {
        return sample;
    }
    let room = CEILING - KNEE;
    (KNEE + room * ((level - KNEE) / room).tanh()).copysign(sample)
}

/// A sine, one sample after the other.
struct Turn {
    at: f32,
    step: f32,
}

impl Turn {
    fn new(hz: f32, sample_rate: f32) -> Self {
        Self {
            at: 0.0,
            step: hz / sample_rate,
        }
    }

    fn next(&mut self) -> f32 {
        self.at += self.step;
        if self.at >= 1.0 {
            self.at -= 1.0;
        }
        (TAU * self.at).sin()
    }
}

/// Audio kept for later, read at any distance.
struct Line {
    samples: Vec<f32>,
    at: usize,
}

impl Line {
    fn new(longest: usize) -> Self {
        Self {
            samples: vec![0.0; longest.max(1)],
            at: 0,
        }
    }

    /// The oldest sample kept, before `write` replaces it.
    fn oldest(&self) -> f32 {
        self.samples[self.at]
    }

    fn write(&mut self, sample: f32) {
        // Too small to be heard, and slow to compute with once smaller still.
        self.samples[self.at] = if sample.abs() < 1e-9 { 0.0 } else { sample };
        self.at += 1;
        if self.at == self.samples.len() {
            self.at = 0;
        }
    }

    /// The sample written `back` samples ago (1: the last), between two if need be.
    fn read(&self, back: f32) -> f32 {
        let whole = back as usize;
        let part = back - whole as f32;
        let at = |back: usize| self.samples[(self.at + self.samples.len() - back) % self.samples.len()];
        let (a, b) = (at(whole), at(whole + 1));
        a + (b - a) * part
    }
}

/// Three more of the same voice, whose delays drift.
struct Chorus {
    line: Line,
    drifts: [Turn; 3],
    ms: f32,
}

impl Chorus {
    fn new(sample_rate: f32) -> Self {
        Self {
            line: Line::new((0.045 * sample_rate) as usize),
            drifts: [0.31, 0.47, 0.73].map(|hz| Turn::new(hz, sample_rate)),
            ms: 0.001 * sample_rate,
        }
    }

    fn process(&mut self, block: &mut [f32], share: f32) {
        // As loud as the voice alone.
        let level = 1.0 / (1.0 + 3.0 * 0.5 * share * share).sqrt();
        for sample in block {
            self.line.write(*sample);
            let mut others = 0.0;
            for (drift, middle) in self.drifts.iter_mut().zip([13.0f32, 21.0, 30.0]) {
                others += self.line.read((middle + 3.5 * drift.next()) * self.ms);
            }
            *sample = (*sample + others * 0.7 * share) * level;
        }
    }
}

/// The voice again, and again, softer and duller each time.
struct Echo {
    line: Line,
    back: f32,
    dull: f32,
}

impl Echo {
    fn new(ms: f32, back: f32, sample_rate: f32) -> Self {
        Self {
            line: Line::new((ms * 0.001 * sample_rate) as usize),
            back,
            dull: 0.0,
        }
    }

    fn process(&mut self, block: &mut [f32], share: f32) {
        for sample in block {
            let late = self.line.oldest();
            self.dull += (late - self.dull) * 0.45;
            self.line.write(*sample + self.dull * self.back);
            *sample += late * share;
        }
        if self.dull.abs() < 1e-9 {
            self.dull = 0.0;
        }
    }
}

/// A room: eight echoes that feed each other (a "feedback delay network", Jot, 1991), whose
/// lengths have nothing in common, so that no note rings.
struct Room {
    lines: [Line; 8],
    keep: [f32; 8],
    dull: [f32; 8],
    /// The first walls: the voice spread over a few milliseconds.
    spread: [Line; 3],
}

impl Room {
    fn new(seconds: f32, sample_rate: f32) -> Self {
        let lengths = [29.7, 34.1, 38.9, 43.3, 48.7, 55.1, 61.3, 68.9].map(|ms: f32| ms * 0.001 * sample_rate);
        Self {
            // 60 dB softer after `seconds`, whatever the length of the line.
            keep: lengths.map(|length| 10.0f32.powf(-3.0 * length / (seconds * sample_rate))),
            lines: lengths.map(|length| Line::new(length as usize)),
            dull: [0.0; 8],
            spread: [4.3f32, 7.9, 12.7].map(|ms| Line::new((ms * 0.001 * sample_rate) as usize)),
        }
    }

    fn process(&mut self, block: &mut [f32], share: f32) {
        for sample in block {
            let mut entering = *sample;
            for line in &mut self.spread {
                let late = line.oldest();
                let kept = entering + 0.6 * late;
                line.write(kept);
                entering = late - 0.6 * kept;
            }
            let mut heard = [0.0f32; 8];
            for ((heard, line), (keep, dull)) in heard
                .iter_mut()
                .zip(&self.lines)
                .zip(self.keep.iter().zip(&mut self.dull))
            {
                *dull += (line.oldest() - *dull) * 0.6;
                *heard = *dull * keep;
            }
            // Each line gets all the others (a Householder matrix): nothing is lost nor added.
            let shared = heard.iter().sum::<f32>() * 0.25;
            let mut out = 0.0;
            for (index, (line, heard)) in self.lines.iter_mut().zip(heard).enumerate() {
                line.write(entering + heard - shared);
                out += if index % 2 == 0 { heard } else { -heard };
            }
            *sample = *sample * (1.0 - 0.4 * share) + out * share * 0.5;
        }
        for dull in &mut self.dull {
            if dull.abs() < 1e-9 {
                *dull = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, peak, rms_db, sine};

    /// Speech-like: a pitch that moves, breaths, silences.
    fn voice() -> Vec<f32> {
        let mut phase = 0.0f32;
        let hiss = noise(0.04, 2.0, 7);
        (0..(2.0 * RATE) as usize)
            .map(|index| {
                let time = index as f32 / RATE;
                phase = (phase + (140.0 + 30.0 * (3.0 * time).sin()) / RATE).fract();
                let since = phase / 140.0;
                let vowel = (-since * 450.0).exp() * (TAU * 650.0 * since).sin();
                match (time * 4.0) as u32 % 4 {
                    0 | 1 => 0.3 * vowel,
                    2 => hiss[index],
                    _ => 0.0,
                }
            })
            .collect()
    }

    fn worn(settings: &DisguiseSettings, audio: &[f32], block: usize) -> Vec<f32> {
        let mut disguise = Disguise::new(settings, RATE);
        let mut out = audio.to_vec();
        for part in out.chunks_mut(block) {
            disguise.process(part);
        }
        out
    }

    #[test]
    fn every_voice_changes_the_voice_and_stays_near_its_loudness() {
        let voice = voice();
        for name in DISGUISES {
            let out = worn(&DisguiseSettings::new(name), &voice, 480);
            assert!(out.iter().all(|sample| sample.is_finite()), "{name}");
            assert!(peak(&out) <= CEILING, "{name}: {}", peak(&out));
            assert!(out != voice, "{name}");
            let louder = rms_db(&out) - rms_db(&voice);
            assert!(louder.abs() < 9.0, "{name}: {louder} dB");
        }
    }

    #[test]
    fn far_settings_stay_under_the_ceiling() {
        let loud: Vec<f32> = voice().iter().map(|sample| sample * 3.0).collect();
        for name in DISGUISES {
            for (pitch, timbre, strength) in [
                (MOST_SEMITONES, MOST_SEMITONES, MOST_STRENGTH),
                (-MOST_SEMITONES, -MOST_SEMITONES, MOST_STRENGTH),
                (0, 0, LEAST_STRENGTH),
            ] {
                let settings = DisguiseSettings {
                    pitch,
                    timbre,
                    strength,
                    ..DisguiseSettings::new(name)
                };
                assert_eq!(settings.validate(), Ok(()));
                let out = worn(&settings, &loud, 480);
                assert!(peak(&out) <= CEILING, "{name}: {}", peak(&out));
            }
        }
    }

    #[test]
    fn the_blocks_do_not_change_what_is_heard() {
        let voice = voice();
        for name in DISGUISES {
            let settings = DisguiseSettings::new(name);
            let reference = worn(&settings, &voice, 480);
            // The glides move every `STEP` samples: smaller blocks move them a little sooner.
            for block in [STEP, 1024] {
                let out = worn(&settings, &voice, block);
                let furthest = reference
                    .iter()
                    .zip(&out)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f32::max);
                assert!(furthest < 1e-4, "{name}, blocks of {block}: {furthest}");
            }
        }
    }

    #[test]
    fn nothing_is_heard_in_silence_once_the_room_is_quiet() {
        let mut audio = voice();
        audio.extend(vec![0.0; 10 * RATE as usize]);
        for name in DISGUISES {
            let out = worn(&DisguiseSettings::new(name), &audio, 480);
            let end = peak(&out[out.len() - RATE as usize..]);
            assert!(end < 0.0005, "{name}: {end}");
        }
    }

    #[test]
    fn a_place_or_a_machine_comes_with_no_delay_until_the_pitch_moves() {
        let cave = DisguiseSettings::new("cave");
        assert_eq!(Disguise::new(&cave, RATE).delay(), 0);
        let mut higher = cave.clone();
        higher.pitch = 3;
        assert_eq!(Disguise::new(&higher, RATE).delay(), pitch::DELAY);
        assert!(!cave.retunes(&higher), "built again");
        let mut stronger = cave.clone();
        stronger.strength = 130;
        assert!(cave.retunes(&stronger));
        assert!(!cave.retunes(&DisguiseSettings::new("radio")));
        assert_eq!(
            Disguise::new(&DisguiseSettings::new("robot"), RATE).delay(),
            pitch::DELAY
        );
    }

    #[test]
    fn the_strength_glides() {
        let mut settings = DisguiseSettings::new("megaphone");
        let mut disguise = Disguise::new(&settings, RATE);
        let mut audio = sine(800.0, 0.2, 1.0);
        let step = |audio: &[f32]| {
            audio
                .windows(2)
                .map(|pair| (pair[0] - pair[1]).abs())
                .fold(0.0, f32::max)
        };
        let (first, rest) = audio.split_at_mut(24_000);
        for part in first.chunks_mut(480) {
            disguise.process(part);
        }
        let before = step(&first[12_000..]);
        settings.strength = 60;
        disguise.follow(&settings);
        for part in rest.chunks_mut(480) {
            disguise.process(part);
        }
        assert!(step(&audio[23_000..30_000]) < before * 1.15, "no click");
    }

    #[test]
    fn unknown_voices_and_far_values_are_refused() {
        assert!(DisguiseSettings::new("nobody").validate().is_err());
        for settings in [
            DisguiseSettings {
                pitch: 13,
                ..DisguiseSettings::new("robot")
            },
            DisguiseSettings {
                timbre: -13,
                ..DisguiseSettings::new("robot")
            },
            DisguiseSettings {
                strength: 151,
                ..DisguiseSettings::new("robot")
            },
        ] {
            assert!(settings.validate().is_err(), "{settings:?}");
        }
    }
}
