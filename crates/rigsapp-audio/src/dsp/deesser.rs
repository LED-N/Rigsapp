//! De-esser: tames harsh "s", "ch" and "f" sounds, and only them.
//!
//! - Detection: a steep high-pass filter (Butterworth, order 4) keeps the hiss region of the
//!   voice, from 0.7 x `frequency_hz` up. Its power (averaged over 5 ms) is compared with the
//!   power of the whole voice ("relative" threshold), so the de-esser behaves the same whatever
//!   the microphone's level. Vowels put little energy up there (around -30 dB on a Yeti);
//!   sibilants put most of theirs (around -2 dB).
//! - Reduction: a band around `frequency_hz` (band-pass, Q 1) is subtracted from the signal in
//!   proportion to the reduction wanted: `out = in + (gain - 1) x band`. At rest (gain 1) the
//!   signal comes out exactly as it went in; while it acts, it is a bell cut centered on the
//!   hiss, which leaves the voice's presence (2 to 4 kHz) alone.

use serde::Deserialize;

use super::{Biquad, BiquadKind, DbFactor, Effect, butterworth, butterworth_q, glide, smoothing};
use crate::level::from_dbfs;
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// Averaging time of the two power detectors.
const DETECTOR_MS: f32 = 5.0;
const ATTACK_MS: f32 = 1.0;
const RELEASE_MS: f32 = 40.0;

/// Where the detector starts, relative to `frequency_hz`.
const DETECTOR_RATIO: f32 = 0.7;

/// Width of the band lowered (about 1.4 octaves).
const BAND_Q: f32 = 1.0;

/// `type = "de-esser"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeEsserSettings {
    pub enabled: bool,
    /// Center of the hiss band (sibilants: about 5 to 8 kHz for a male voice, 6 to 10 kHz for
    /// a female voice).
    pub frequency_hz: f32,
    /// How strong the hiss region may get compared with the whole voice before it is lowered,
    /// in dB (vowels stay around -30; an "s" reaches -5 to 0).
    pub threshold_db: f32,
    /// Most the hiss band is lowered, in dB.
    pub max_reduction_db: f32,
}

impl Default for DeEsserSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            frequency_hz: 6500.0,
            threshold_db: -10.0,
            max_reduction_db: 6.0,
        }
    }
}

impl DeEsserSettings {
    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), sample_rate)
    }
}

settings_fields!(DeEsserSettings {
    frequency_hz: Hz, 2000.0, 21_600.0, 10.0, log, main;
    threshold_db: Db, -40.0, 0.0, 0.5;
    max_reduction_db: Db, 0.0, 40.0, 0.5, main;
});

pub struct DeEsser {
    threshold_db: f32,
    max_reduction_db: f32,
    hiss_filter: Vec<Biquad>,
    band: Biquad,
    hiss_power: f32,
    full_power: f32,
    detector: f32,
    attack: f32,
    release: f32,
    reduction_db: f32,
    /// `threshold_db` as a ratio of powers: under it, nothing to reduce and no logarithm.
    threshold_ratio: f32,
    factor: DbFactor,
}

/// A difference in dB as a ratio of powers.
fn power_ratio(db: f32) -> f32 {
    from_dbfs(2.0 * db)
}

impl DeEsser {
    pub fn new(settings: &DeEsserSettings, sample_rate: f32) -> Self {
        Self {
            threshold_db: settings.threshold_db,
            max_reduction_db: settings.max_reduction_db,
            hiss_filter: butterworth(
                BiquadKind::HighPass,
                sample_rate,
                settings.frequency_hz * DETECTOR_RATIO,
                4,
            ),
            band: Biquad::new(BiquadKind::BandPass, sample_rate, settings.frequency_hz, BAND_Q, 0.0),
            hiss_power: 0.0,
            full_power: 0.0,
            detector: smoothing(DETECTOR_MS, sample_rate),
            attack: smoothing(ATTACK_MS, sample_rate),
            release: smoothing(RELEASE_MS, sample_rate),
            reduction_db: 0.0,
            threshold_ratio: power_ratio(settings.threshold_db),
            factor: DbFactor::new(),
        }
    }

    /// Reduction applied now, in dB.
    #[cfg(test)]
    fn reduction_db(&self) -> f32 {
        self.reduction_db
    }
}

impl Effect for DeEsser {
    fn process(&mut self, block: &mut [f32]) {
        for sample in block.iter_mut() {
            let input = *sample;
            let hiss = self
                .hiss_filter
                .iter_mut()
                .fold(input, |x, stage| stage.process_sample(x));
            let band = self.band.process_sample(input);
            self.hiss_power = self.detector * self.hiss_power + (1.0 - self.detector) * hiss * hiss;
            self.full_power = self.detector * self.full_power + (1.0 - self.detector) * input * input;
            let target = if self.full_power > 1e-20 && self.hiss_power > self.threshold_ratio * self.full_power {
                let relative_db = 10.0 * (self.hiss_power / self.full_power).log10();
                (relative_db - self.threshold_db).clamp(0.0, self.max_reduction_db)
            } else {
                0.0
            };
            let coefficient = if target > self.reduction_db {
                self.attack
            } else {
                self.release
            };
            self.reduction_db = glide(self.reduction_db, target, coefficient);
            *sample = input + (self.factor.of(-self.reduction_db) - 1.0) * band;
        }
        for stage in &mut self.hiss_filter {
            stage.flush();
        }
        self.band.flush();
        if self.full_power < 1e-24 {
            self.hiss_power = 0.0;
            self.full_power = 0.0;
        }
    }

    /// The filters change shape and keep their state (the reduction only acts on the hiss,
    /// so a jump of their frequency is not heard as a click).
    fn retune(&mut self, settings: &EffectSettings, sample_rate: f32) {
        let EffectSettings::DeEsser(settings) = settings else {
            return;
        };
        self.threshold_db = settings.threshold_db;
        self.threshold_ratio = power_ratio(settings.threshold_db);
        self.max_reduction_db = settings.max_reduction_db;
        // Computed one biquad at a time: `butterworth` would allocate a vector.
        let order = 2 * self.hiss_filter.len();
        for (k, stage) in self.hiss_filter.iter_mut().enumerate() {
            stage.take_shape(&Biquad::new(
                BiquadKind::HighPass,
                sample_rate,
                settings.frequency_hz * DETECTOR_RATIO,
                butterworth_q(order, k),
                0.0,
            ));
        }
        self.band.take_shape(&Biquad::new(
            BiquadKind::BandPass,
            sample_rate,
            settings.frequency_hz,
            BAND_Q,
            0.0,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, rms_db, sine};

    fn processed(signal: &[f32]) -> Vec<f32> {
        let mut out = signal.to_vec();
        DeEsser::new(&DeEsserSettings::default(), RATE).process(&mut out);
        out
    }

    #[test]
    fn lowers_hiss_but_not_vowels_or_presence() {
        // Vowel-like and presence tones: untouched once the filters settled.
        for frequency in [300.0, 2500.0] {
            let tone = sine(frequency, 0.3, 0.5);
            let out = processed(&tone);
            let settled = 12_000..tone.len();
            let error = tone[settled.clone()]
                .iter()
                .zip(&out[settled])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(error < 1e-5, "{frequency} Hz: {error}");
        }
        // A hiss-like tone at the center of the band: lowered by the full range.
        let hiss = sine(6500.0, 0.3, 0.5);
        let out = processed(&hiss);
        let lowered = rms_db(&hiss[12_000..]) - rms_db(&out[12_000..]);
        assert!((lowered - 6.0).abs() < 0.2, "{lowered}");
    }

    #[test]
    fn the_decision_does_not_depend_on_the_level() {
        let lowered = |amplitude: f32| {
            let mut mix = sine(300.0, amplitude, 0.5);
            for (sample, hiss) in mix.iter_mut().zip(sine(7000.0, amplitude, 0.5)) {
                *sample += hiss;
            }
            let out = processed(&mix);
            rms_db(&mix[12_000..]) - rms_db(&out[12_000..])
        };
        let loud = lowered(0.5);
        let quiet = lowered(0.005);
        assert!(loud > 0.5, "{loud}");
        assert!((loud - quiet).abs() < 0.1, "{loud} vs {quiet}");
    }

    #[test]
    fn rests_when_the_voice_has_little_hiss() {
        // A vowel with a faint upper harmonic, 30 dB down: no reduction at all.
        let mut voice = sine(200.0, 0.3, 0.5);
        for (sample, harmonic) in voice.iter_mut().zip(sine(6000.0, 0.0095, 0.5)) {
            *sample += harmonic;
        }
        let mut deesser = DeEsser::new(&DeEsserSettings::default(), RATE);
        deesser.process(&mut voice);
        assert!(deesser.reduction_db() < 1e-3, "{}", deesser.reduction_db());
    }
}
