//! Compressor: lowers the loud moments so the voice keeps an even level, then raises everything
//! (make-up gain).
//!
//! Feed-forward design with the gain computed in dB, as described by Giannoulis, Massberg and
//! Reiss ("Digital Dynamic Range Compressor Design: A Tutorial and Analysis", JAES 2012): a
//! static curve with a soft knee, then a "smooth decoupled peak detector" on the gain reduction.

use serde::Deserialize;

use super::{DbFactor, Effect, GLIDE_MS, glide, smoothing};
use crate::level::{from_dbfs, to_dbfs};
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// `type = "compressor"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompressorSettings {
    pub enabled: bool,
    /// Level (dBFS peak) above which the compressor lowers the signal.
    pub threshold_db: f32,
    /// Above the threshold, `ratio` dB in give 1 dB out.
    pub ratio: f32,
    /// Width of the soft transition around the threshold, in dB (0: hard knee).
    pub knee_db: f32,
    /// How fast the compressor reacts to a louder sound.
    pub attack_ms: f32,
    /// How fast it lets go once the sound got quieter.
    pub release_ms: f32,
    /// Gain added after the compression, in dB.
    pub makeup_db: f32,
}

impl Default for CompressorSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -24.0,
            ratio: 3.0,
            knee_db: 6.0,
            attack_ms: 5.0,
            release_ms: 120.0,
            makeup_db: 0.0,
        }
    }
}

impl CompressorSettings {
    pub fn validate(&self) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), 48_000.0)
    }

    /// Output level for a steady input level, both in dBFS: the static curve.
    pub fn curve(&self, level_db: f32) -> f32 {
        let over = level_db - self.threshold_db;
        let knee = self.knee_db;
        if 2.0 * over < -knee {
            level_db
        } else if knee > 0.0 && 2.0 * over.abs() <= knee {
            let x = over + knee / 2.0;
            level_db + (1.0 / self.ratio - 1.0) * x * x / (2.0 * knee)
        } else {
            self.threshold_db + over / self.ratio
        }
    }
}

settings_fields!(CompressorSettings {
    threshold_db: Dbfs, -80.0, 0.0, 0.5, main;
    ratio: Ratio, 1.0, 50.0, 0.1, log, main;
    knee_db: Db, 0.0, 24.0, 0.5;
    attack_ms: Ms, 0.05, 500.0, 0.05, log;
    release_ms: Ms, 1.0, 5000.0, 1.0, log;
    makeup_db: Db, -20.0, 40.0, 0.5, main;
});

pub struct Compressor {
    settings: CompressorSettings,
    attack: f32,
    release: f32,
    /// Peak-held gain reduction (dB), then the smoothed one.
    held: f32,
    reduction: f32,
    /// Make-up gain applied now: glides to `settings.makeup_db` after a retune.
    makeup_db: f32,
    glide: f32,
    /// Amplitude under which the curve changes nothing: no logarithm needed.
    untouched_below: f32,
    factor: DbFactor,
}

/// Where the curve of `settings` starts to bend, as an amplitude.
fn curve_start(settings: &CompressorSettings) -> f32 {
    from_dbfs(settings.threshold_db - settings.knee_db / 2.0)
}

impl Compressor {
    pub fn new(settings: &CompressorSettings, sample_rate: f32) -> Self {
        Self {
            settings: settings.clone(),
            attack: smoothing(settings.attack_ms, sample_rate),
            release: smoothing(settings.release_ms, sample_rate),
            held: 0.0,
            reduction: 0.0,
            makeup_db: settings.makeup_db,
            glide: smoothing(GLIDE_MS, sample_rate),
            untouched_below: curve_start(settings),
            factor: DbFactor::new(),
        }
    }

    /// Gain reduction applied now, in dB.
    #[cfg(test)]
    fn reduction_db(&self) -> f32 {
        self.reduction
    }
}

impl Effect for Compressor {
    fn process(&mut self, block: &mut [f32]) {
        for sample in block.iter_mut() {
            let amplitude = sample.abs();
            let wanted = if amplitude < self.untouched_below {
                0.0
            } else {
                let level = to_dbfs(amplitude);
                level - self.settings.curve(level)
            };
            // The reduction rises at once and decays with the release time; the attack then
            // smooths the result, so a short peak does not slam the gain down.
            self.held = wanted.max(glide(self.held, wanted, self.release));
            self.reduction = glide(self.reduction, self.held, self.attack);
            if self.makeup_db != self.settings.makeup_db {
                self.makeup_db = glide(self.makeup_db, self.settings.makeup_db, self.glide);
            }
            *sample *= self.factor.of(self.makeup_db - self.reduction);
        }
    }

    /// The reduction carries on from where it is; the make-up gain glides.
    fn retune(&mut self, settings: &EffectSettings, sample_rate: f32) {
        let EffectSettings::Compressor(settings) = settings else {
            return;
        };
        // Only numbers: cloning it allocates nothing.
        self.settings = settings.clone();
        self.untouched_below = curve_start(settings);
        self.attack = smoothing(settings.attack_ms, sample_rate);
        self.release = smoothing(settings.release_ms, sample_rate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::RATE;

    /// A signal whose magnitude never changes (a square wave), so that the detector sees a
    /// steady level.
    fn steady(level_db: f32, seconds: f32) -> Vec<f32> {
        let amplitude = from_dbfs(level_db);
        (0..(seconds * RATE) as usize)
            .map(|n| if n % 2 == 0 { amplitude } else { -amplitude })
            .collect()
    }

    fn settings() -> CompressorSettings {
        CompressorSettings {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 6.0,
            makeup_db: 3.0,
            ..CompressorSettings::default()
        }
    }

    #[test]
    fn the_curve_has_a_soft_knee() {
        let settings = settings();
        assert_eq!(settings.curve(-40.0), -40.0);
        assert_eq!(settings.curve(-23.0), -23.0);
        // 10 dB over the threshold, ratio 4: 2.5 dB over.
        assert!((settings.curve(-10.0) - -17.5).abs() < 1e-5);
        // In the middle of the knee, a quarter of the full reduction: (6/2)^2 * (1/4 - 1) / 12.
        assert!((settings.curve(-20.0) - (-20.0 - 0.5625)).abs() < 1e-5);
        // Continuous at both ends of the knee.
        for edge in [-23.0, -17.0] {
            assert!((settings.curve(edge - 1e-3) - settings.curve(edge + 1e-3)).abs() < 0.01);
        }
    }

    #[test]
    fn steady_signals_follow_the_curve_plus_makeup() {
        for level in [-40.0, -20.0, -10.0, -3.0] {
            let mut compressor = Compressor::new(&settings(), RATE);
            let mut signal = steady(level, 1.0);
            compressor.process(&mut signal);
            let out = to_dbfs(signal.last().unwrap().abs());
            let expected = settings().curve(level) + 3.0;
            assert!((out - expected).abs() < 0.05, "{level}: {out} vs {expected}");
        }
    }

    #[test]
    fn reacts_with_its_attack_and_release_times() {
        let mut compressor = Compressor::new(&settings(), RATE);
        compressor.process(&mut steady(-40.0, 0.1));
        assert!(compressor.reduction_db() < 1e-3);
        // 7.5 dB of reduction wanted at -10 dBFS; after one attack time (5 ms): about 63 %.
        compressor.process(&mut steady(-10.0, 0.005));
        let after_attack = compressor.reduction_db() / 7.5;
        assert!((0.5..0.75).contains(&after_attack), "{after_attack}");
        compressor.process(&mut steady(-10.0, 0.2));
        // Back to quiet: the reduction fades with the release time (120 ms), not at once.
        compressor.process(&mut steady(-40.0, 0.12));
        let after_release = compressor.reduction_db() / 7.5;
        assert!((0.25..0.5).contains(&after_release), "{after_release}");
    }
}
