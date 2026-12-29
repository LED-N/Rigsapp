//! Noise gate (downward expander): lowers the signal when it falls below a threshold, so that
//! what is left of the background noise between words disappears.
//!
//! Below the threshold, every dB the level drops removes `ratio - 1` more dB (a ratio of 3 turns
//! 10 dB under the threshold into 30 dB), never more than `max_reduction_db`: a gentle ratio and
//! a limited range sound more natural than a hard on/off gate. The hold time keeps the gate open
//! through the short pauses inside a sentence.

use serde::Deserialize;

use super::{DbFactor, Effect, glide, samples_in, smoothing};
use crate::level::{from_dbfs, to_dbfs};
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// Release of the level detector: how fast it notices that the level fell.
const DETECTOR_RELEASE_MS: f32 = 20.0;

/// `type = "gate"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GateSettings {
    pub enabled: bool,
    /// Level (dBFS peak) under which the gate starts lowering the signal.
    pub threshold_db: f32,
    /// How steeply the signal is lowered below the threshold (1: not at all).
    pub ratio: f32,
    /// Most the gate lowers the signal, in dB.
    pub max_reduction_db: f32,
    /// How fast the gate opens when the voice comes back.
    pub attack_ms: f32,
    /// How long the gate stays open after the level fell below the threshold.
    pub hold_ms: f32,
    /// How fast the gate closes once the hold time is over.
    pub release_ms: f32,
}

impl Default for GateSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -50.0,
            ratio: 3.0,
            max_reduction_db: 20.0,
            attack_ms: 2.0,
            hold_ms: 150.0,
            release_ms: 150.0,
        }
    }
}

impl GateSettings {
    pub fn validate(&self) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), 48_000.0)
    }
}

settings_fields!(GateSettings {
    threshold_db: Dbfs, -100.0, 0.0, 0.5, main;
    ratio: Ratio, 1.0, 100.0, 0.1, log;
    max_reduction_db: Db, 0.0, 100.0, 0.5;
    attack_ms: Ms, 0.1, 500.0, 0.1, log;
    hold_ms: Ms, 0.0, 2000.0, 10.0;
    release_ms: Ms, 1.0, 5000.0, 1.0, log;
});

pub struct Gate {
    threshold_db: f32,
    slope: f32,
    floor_db: f32,
    /// The same as amplitudes, for the detector: open from the first one up, closed (at
    /// `floor_db`) from the second one down. The logarithm is only for the levels between.
    open_from: f32,
    closed_below: f32,
    detector: f32,
    detector_release: f32,
    hold: u32,
    hold_left: u32,
    attack: f32,
    release: f32,
    /// Gain applied now, in dB (0: open).
    gain_db: f32,
    factor: DbFactor,
}

/// The levels of `settings` as amplitudes: `Gate::open_from` and `Gate::closed_below`.
fn amplitudes(settings: &GateSettings) -> (f32, f32) {
    let slope = settings.ratio - 1.0;
    let closed = if slope > 0.0 {
        from_dbfs(settings.threshold_db - settings.max_reduction_db / slope)
    } else {
        // Nothing is lowered, however low the level falls.
        0.0
    };
    (from_dbfs(settings.threshold_db), closed)
}

impl Gate {
    /// The gate starts open, as if the voice had just stopped.
    pub fn new(settings: &GateSettings, sample_rate: f32) -> Self {
        let hold = samples_in(settings.hold_ms, sample_rate, 0) as u32;
        let (open_from, closed_below) = amplitudes(settings);
        Self {
            open_from,
            closed_below,
            threshold_db: settings.threshold_db,
            slope: settings.ratio - 1.0,
            floor_db: -settings.max_reduction_db,
            detector: 0.0,
            detector_release: smoothing(DETECTOR_RELEASE_MS, sample_rate),
            hold,
            hold_left: hold,
            attack: smoothing(settings.attack_ms, sample_rate),
            release: smoothing(settings.release_ms, sample_rate),
            gain_db: 0.0,
            factor: DbFactor::new(),
        }
    }

    /// Reduction applied now, in dB (0 when open).
    #[cfg(test)]
    fn reduction_db(&self) -> f32 {
        -self.gain_db
    }
}

impl Effect for Gate {
    fn process(&mut self, block: &mut [f32]) {
        for sample in block.iter_mut() {
            // Peak detector: jumps up at once, falls with DETECTOR_RELEASE_MS.
            self.detector = sample.abs().max(self.detector * self.detector_release);
            let target = if self.detector >= self.open_from {
                self.hold_left = self.hold;
                0.0
            } else if self.hold_left > 0 {
                self.hold_left -= 1;
                0.0
            } else {
                if self.detector < self.closed_below {
                    self.floor_db
                } else {
                    let level = to_dbfs(self.detector);
                    ((level - self.threshold_db) * self.slope).clamp(self.floor_db, 0.0)
                }
            };
            let coefficient = if target > self.gain_db {
                self.attack
            } else {
                self.release
            };
            self.gain_db = glide(self.gain_db, target, coefficient);
            *sample *= self.factor.of(self.gain_db);
        }
        if self.detector < 1e-12 {
            self.detector = 0.0;
        }
    }

    /// The gain glides from where it is, with the new times.
    fn retune(&mut self, settings: &EffectSettings, sample_rate: f32) {
        let EffectSettings::Gate(settings) = settings else {
            return;
        };
        self.threshold_db = settings.threshold_db;
        self.slope = settings.ratio - 1.0;
        self.floor_db = -settings.max_reduction_db;
        (self.open_from, self.closed_below) = amplitudes(settings);
        self.hold = samples_in(settings.hold_ms, sample_rate, 0) as u32;
        self.hold_left = self.hold_left.min(self.hold);
        self.attack = smoothing(settings.attack_ms, sample_rate);
        self.release = smoothing(settings.release_ms, sample_rate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, peak, sine};

    fn gate(settings: GateSettings) -> Gate {
        settings.validate().unwrap();
        Gate::new(&settings, RATE)
    }

    #[test]
    fn leaves_the_voice_alone_and_lowers_quiet_parts_by_the_ratio() {
        let mut gate = gate(GateSettings::default());
        // A tone above the threshold passes untouched.
        let mut loud = sine(200.0, 0.1, 0.5);
        let reference = loud.clone();
        gate.process(&mut loud);
        assert_eq!(loud, reference);
        // 4 dB under the threshold (-54 dBFS peak): ratio 3 removes 8 dB, after the hold time.
        let mut quiet = sine(200.0, from_dbfs(-54.0), 1.0);
        gate.process(&mut quiet);
        assert!((gate.reduction_db() - 8.0).abs() < 0.3, "{}", gate.reduction_db());
        let settled = peak(&quiet[quiet.len() - 4800..]);
        assert!((to_dbfs(settled) - -62.0).abs() < 0.5, "{}", to_dbfs(settled));
    }

    #[test]
    fn never_lowers_more_than_its_range() {
        let mut gate = gate(GateSettings {
            max_reduction_db: 12.0,
            ..GateSettings::default()
        });
        let mut silence_like = sine(200.0, from_dbfs(-90.0), 1.0);
        gate.process(&mut silence_like);
        assert!((gate.reduction_db() - 12.0).abs() < 0.05);
    }

    #[test]
    fn holds_open_through_short_pauses() {
        let mut gate = gate(GateSettings {
            hold_ms: 200.0,
            ..GateSettings::default()
        });
        gate.process(&mut sine(200.0, 0.1, 0.2));
        // 150 ms of near silence: still inside the hold time.
        gate.process(&mut sine(200.0, from_dbfs(-80.0), 0.15));
        assert!(gate.reduction_db() < 0.01);
        // 450 ms more: closed (the detector takes about 70 ms to fall below the threshold, then
        // the hold time runs, then the release).
        gate.process(&mut sine(200.0, from_dbfs(-80.0), 0.45));
        assert!(gate.reduction_db() > 15.0);
        // The voice comes back: open again within a few milliseconds.
        gate.process(&mut sine(200.0, 0.1, 0.01));
        assert!(gate.reduction_db() < 0.5, "{}", gate.reduction_db());
    }
}
