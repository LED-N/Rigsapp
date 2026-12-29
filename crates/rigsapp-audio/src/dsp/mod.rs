//! Building blocks of the voice processing chain: filters, dynamics, noise suppression.
//!
//! Every effect works on mono blocks of 32-bit float samples, in place, at the sample rate
//! it was built for. `process` never allocates, locks or waits: it will run in the real-time
//! audio thread. Memory is reserved by the constructors.
//!
//! Each effect has a settings struct read from presets (TOML): every field has a default, so a
//! preset only names what it changes, and `validate` checks the ranges before anything is built.
//!
//! Settings change while the voice runs (`retune`), also without allocating: gains glide to
//! their new value and filters move smoothly, so dragging a slider is heard without clicks.

pub(crate) mod biquad;
mod compressor;
mod deesser;
mod denoise;
mod disguise;
mod eq;
mod gate;
mod isolate;
mod leveler;
mod limiter;
mod pitch;
mod tone;
mod whine;

pub use biquad::{Biquad, BiquadKind, butterworth, butterworth_q};
pub use compressor::{Compressor, CompressorSettings};
pub use deesser::{DeEsser, DeEsserSettings};
pub use denoise::{Denoise, DenoiseSettings, LATENCY as DENOISE_LATENCY};
pub use disguise::{
    DISGUISES, Disguise, DisguiseSettings, LEAST_STRENGTH as LEAST_DISGUISE_STRENGTH, MOST_SEMITONES,
    MOST_STRENGTH as MOST_DISGUISE_STRENGTH,
};
pub use eq::{BandKind, EqBand, EqSettings, Filters, HighPassSettings, LowPassSettings};
pub use gate::{Gate, GateSettings};
pub use isolate::{Isolate, IsolateSettings, LATENCY as ISOLATE_LATENCY};
pub use leveler::{Leveler, LevelerSettings};
pub use limiter::{Limiter, LimiterSettings};
pub use tone::{AutoTone, AutoToneSettings};

use serde::Deserialize;

use crate::level::from_dbfs;
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// How fast a gain or a filter glides to a new setting (time constant): quick enough to follow
/// a slider, slow enough not to click.
pub(crate) const GLIDE_MS: f32 = 10.0;

/// A gain in dB and the factor it stands for, computed again only when the gain moves: a gate
/// at rest or a compressor with nothing to do then cost a multiplication per sample, not a
/// power of ten.
pub(crate) struct DbFactor {
    db: f32,
    factor: f32,
}

impl DbFactor {
    pub(crate) fn new() -> Self {
        Self { db: 0.0, factor: 1.0 }
    }

    #[inline]
    pub(crate) fn of(&mut self, db: f32) -> f32 {
        if db != self.db {
            self.db = db;
            self.factor = from_dbfs(db);
        }
        self.factor
    }
}

/// One stage of the chain.
///
/// `Send`: the chain is built by one thread and run by the audio thread. Like an abstract base
/// class in C++, used through `Box<dyn Effect>` (a `std::unique_ptr` to the base class).
pub trait Effect: Send {
    /// Processes a block of mono samples in place.
    fn process(&mut self, block: &mut [f32]);

    /// Delay the effect adds, in samples: a sample entering now comes out this much later.
    fn latency(&self) -> usize {
        0
    }

    /// Takes new settings while running, without allocating (it may run on the audio thread):
    /// only settings of its own type that keep its structure (`EffectSettings::retunes`).
    /// What it remembers of the voice carries on; gains glide, filters move smoothly.
    fn retune(&mut self, settings: &EffectSettings, sample_rate: f32);

    /// The gain an automatic level aims at now, in dB; `None`: this effect is not one.
    fn auto_gain_db(&self) -> Option<f32> {
        None
    }

    /// Whether someone speaks in what it just gave out, for an effect that can tell a voice from
    /// any other sound; `None`: this effect cannot.
    fn hears_voice(&self) -> Option<bool> {
        None
    }

    /// What an effect before this one can tell (`hears_voice`) of the next block; `None`: none can.
    fn told_voice(&mut self, _voice: Option<bool>) {}

    /// Writes what it learned of the voice in `memory`, once it knows enough; the rest of
    /// `memory` stays as it is.
    fn remember(&self, _memory: &mut VoiceMemory) {}

    /// Starts over from what `memory` says of the voice (from nothing where it says nothing):
    /// what is heard from then on soon counts more. Without allocating.
    fn recall(&mut self, _memory: &VoiceMemory) {}
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VoiceMemory {
    /// The level followed by `leveler`, dBFS RMS.
    pub level_db: Option<f32>,
    /// The balance measured by `auto-tone`: each band against the whole voice, in dB.
    pub balance_db: Option<[f32; 4]>,
    /// Share of the original voice `denoise` keeps because there is little noise, 0 to 1.
    pub clean: Option<f32>,
    /// Seconds of speech the level was learned from.
    pub speech_s: f32,
}

/// `type = "gain"`: a fixed volume change.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GainSettings {
    pub enabled: bool,
    pub gain_db: f32,
}

impl Default for GainSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gain_db: 0.0,
        }
    }
}

settings_fields!(GainSettings {
    gain_db: Db, -40.0, 40.0, 0.1, main;
});

impl GainSettings {
    pub fn validate(&self) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), 48_000.0)
    }
}

pub struct Gain {
    factor: f32,
    /// What `factor` glides to after a `retune`.
    target: f32,
    glide: f32,
}

impl Gain {
    pub fn new(settings: &GainSettings, sample_rate: f32) -> Self {
        let factor = from_dbfs(settings.gain_db);
        Self {
            factor,
            target: factor,
            glide: smoothing(GLIDE_MS, sample_rate),
        }
    }
}

impl Effect for Gain {
    fn process(&mut self, block: &mut [f32]) {
        if self.factor == self.target {
            for sample in block {
                *sample *= self.factor;
            }
            return;
        }
        for sample in block {
            self.factor = glide(self.factor, self.target, self.glide);
            *sample *= self.factor;
        }
    }

    fn retune(&mut self, settings: &EffectSettings, _sample_rate: f32) {
        if let EffectSettings::Gain(settings) = settings {
            self.target = from_dbfs(settings.gain_db);
        }
    }
}

/// One step of `value` towards `target` (`coefficient` from `smoothing`), landing on it once
/// within 0.001 dB, or once rounding stops it from moving (`f32` steps are coarser than the
/// last steps of the glide): the comparisons with the target then stay cheap.
#[inline]
pub(crate) fn glide(value: f32, target: f32, coefficient: f32) -> f32 {
    let next = target + (value - target) * coefficient;
    if next == value || (next - target).abs() <= 1e-4 * target.abs().max(1e-3) {
        target
    } else {
        next
    }
}

/// Coefficient of a one-pole smoother that covers 63 % of a step in `time_ms` (its time
/// constant): `value = target + (value - target) * coefficient` at every sample.
pub(crate) fn smoothing(time_ms: f32, sample_rate: f32) -> f32 {
    let samples = time_ms * 0.001 * sample_rate;
    if samples <= 0.0 { 0.0 } else { (-1.0 / samples).exp() }
}

/// Number of samples in `time_ms`, rounded, at least `minimum`.
pub(crate) fn samples_in(time_ms: f32, sample_rate: f32, minimum: usize) -> usize {
    ((time_ms * 0.001 * sample_rate).round() as usize).max(minimum)
}

/// Checks that a setting is a number within `min..=max`.
pub(crate) fn check(name: &str, value: f32, min: f32, max: f32) -> Result<(), String> {
    if value.is_finite() && (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(format!("{name} must be between {min} and {max} (got {value})"))
    }
}

/// Highest frequency a filter accepts: a little below half the sample rate, where the filter
/// formulas stop behaving.
pub fn max_frequency(sample_rate: f32) -> f32 {
    (0.45 * sample_rate).floor()
}

#[cfg(test)]
pub(crate) mod test_signals {
    //! Signals shared by the effect tests.

    pub const RATE: f32 = 48_000.0;

    pub fn sine(frequency: f32, amplitude: f32, seconds: f32) -> Vec<f32> {
        let count = (seconds * RATE) as usize;
        (0..count)
            .map(|n| amplitude * (std::f32::consts::TAU * frequency * n as f32 / RATE).sin())
            .collect()
    }

    /// Deterministic white noise in -amplitude..amplitude (a small linear congruential generator:
    /// tests need the same samples every run, not good randomness).
    pub fn noise(amplitude: f32, seconds: f32, seed: u32) -> Vec<f32> {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        (0..(seconds * RATE) as usize)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amplitude * ((state >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    /// Something a neural network takes for someone speaking: a pulse at the pitch of a voice,
    /// through the three resonances of vowels gliding from one to the next, four syllables a
    /// second, five at a time.
    pub fn speech(seconds: f32) -> Vec<f32> {
        const VOWELS: [[f32; 3]; 4] = [
            [700.0, 1200.0, 2600.0],
            [300.0, 2300.0, 3000.0],
            [350.0, 800.0, 2500.0],
            [500.0, 1800.0, 2500.0],
        ];
        const STEP: usize = 48;
        let wave = |hz: f32, time: f32| (std::f32::consts::TAU * hz * time).sin();
        let (mut phase, mut before) = (0.0f32, 0.0f32);
        let mut resonances = [[0.0f32; 2]; 3];
        let mut out = noise(0.0025, seconds, 21);
        for (step, samples) in out.chunks_mut(STEP).enumerate() {
            let syllables = (step * STEP) as f32 / RATE * 4.0;
            let vowel = syllables as usize % VOWELS.len();
            let next = VOWELS[(vowel + 1) % VOWELS.len()];
            let glide = ((syllables.fract() - 0.6) / 0.4).max(0.0);
            for (at, sample) in samples.iter_mut().enumerate() {
                let time = (step * STEP + at) as f32 / RATE;
                let pitch = 120.0 * (1.0 + 0.12 * wave(0.6, time) + 0.02 * wave(5.0, time));
                phase = (phase + pitch / RATE).fract();
                let pulse = 400.0 * phase * phase * (0.6 - phase).max(0.0);
                *sample += pulse - before;
                before = pulse;
                for (formant, last) in resonances.iter_mut().enumerate() {
                    let hz = VOWELS[vowel][formant] + (next[formant] - VOWELS[vowel][formant]) * glide;
                    let width = 80.0 * (1.0 + 0.5 * formant as f32);
                    let radius = (-std::f32::consts::PI * width / RATE).exp();
                    let turn = 2.0 * radius * (std::f32::consts::TAU * hz / RATE).cos();
                    *sample = *sample * (1.0 - turn + radius * radius) + turn * last[0] - radius * radius * last[1];
                    *last = [*sample, last[0]];
                }
                let syllables = time * 4.0;
                let spoken = syllables as usize % 6 != 5;
                let loud = (1.5 * wave(0.5, syllables.fract())).clamp(0.0, 1.0);
                *sample *= if spoken { loud } else { 0.0 };
            }
        }
        let loudest = peak(&out);
        for sample in &mut out {
            *sample *= 0.2 / loudest;
        }
        out
    }

    /// RMS level in dBFS of `samples`.
    pub fn rms_db(samples: &[f32]) -> f32 {
        let power = samples.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / samples.len() as f64;
        (10.0 * power.log10()) as f32
    }

    pub fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0f32, |peak, &x| peak.max(x.abs()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_scales_samples() {
        let mut block = [0.5, -0.25];
        Gain::new(
            &GainSettings {
                enabled: true,
                gain_db: -6.0206,
            },
            48_000.0,
        )
        .process(&mut block);
        assert!((block[0] - 0.25).abs() < 1e-4 && (block[1] + 0.125).abs() < 1e-4);
    }

    #[test]
    fn a_retuned_gain_glides_without_a_jump() {
        let mut gain = Gain::new(&GainSettings::default(), 48_000.0);
        gain.retune(
            &EffectSettings::Gain(GainSettings {
                enabled: true,
                gain_db: -20.0,
            }),
            48_000.0,
        );
        let mut block = vec![1.0f32; 9600];
        gain.process(&mut block);
        let largest_step = block
            .windows(2)
            .map(|pair| (pair[0] - pair[1]).abs())
            .fold(0.0, f32::max);
        assert!(largest_step < 0.01, "{largest_step}");
        assert!((block[9599] - 0.1).abs() < 1e-4, "{}", block[9599]);
        assert_eq!(gain.factor, gain.target, "landed on its target");
    }

    #[test]
    fn smoothing_reaches_63_percent_in_its_time() {
        let coefficient = smoothing(10.0, 48_000.0);
        let mut value = 0.0f32;
        for _ in 0..480 {
            value = 1.0 + (value - 1.0) * coefficient;
        }
        assert!((value - 0.632).abs() < 0.002, "{value}");
        assert_eq!(smoothing(0.0, 48_000.0), 0.0);
    }

    #[test]
    fn checks_ranges() {
        assert!(check("x", 1.0, 0.0, 2.0).is_ok());
        assert!(
            check("x", 3.0, 0.0, 2.0)
                .unwrap_err()
                .contains("between 0 and 2 (got 3)")
        );
        assert!(check("x", f32::NAN, 0.0, 2.0).is_err());
    }
}
