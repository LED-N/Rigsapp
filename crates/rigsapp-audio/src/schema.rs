//! What each setting of an effect is: its unit, its range, the step it moves by, whether a
//! slider for it should be logarithmic (frequencies, times, ratios), and whether it is one of
//! the effect's main settings (always shown; the others wait behind "more settings"). An
//! interface builds its sliders from it; `validate` checks presets against the same ranges,
//! written once, here.

/// What a setting is measured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// A gain or a reduction.
    Db,
    /// A level: 0 dBFS is full scale.
    Dbfs,
    Hz,
    Ms,
    Seconds,
    /// Shown as `3:1`.
    Ratio,
    /// From 0 to 1.
    Probability,
    DbPerOctave,
    /// The width of a filter: higher is narrower.
    Q,
}

impl Unit {
    /// Its name for an interface (the local channel's `unit`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Db => "db",
            Self::Dbfs => "dbfs",
            Self::Hz => "hz",
            Self::Ms => "ms",
            Self::Seconds => "seconds",
            Self::Ratio => "ratio",
            Self::Probability => "probability",
            Self::DbPerOctave => "db-per-octave",
            Self::Q => "q",
        }
    }
}

/// One setting of an effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spec {
    /// Its key in the preset file.
    pub key: &'static str,
    pub unit: Unit,
    pub min: f32,
    pub max: f32,
    /// Values are rounded to it, and shown with as many decimals.
    pub step: f32,
    /// A slider should move evenly in ratios rather than in differences (`min` > 0).
    pub log: bool,
    /// One of the settings an interface always shows (one to three per effect).
    pub main: bool,
}

impl Spec {
    /// The highest value at `sample_rate`: frequencies stay a little under half of it.
    pub fn max_at(&self, sample_rate: f32) -> f32 {
        if self.unit == Unit::Hz {
            self.max.min(crate::dsp::max_frequency(sample_rate))
        } else {
            self.max
        }
    }

    /// `value` rounded to the step.
    pub fn round(&self, value: f32) -> f32 {
        let rounded = (value / self.step).round() * self.step;
        // Rounding in binary leaves 0.30000001 for 0.3: through the shortest decimal form
        // that only has the step's decimals, the file gets 0.3.
        let decimals = decimals(self.step);
        format!("{rounded:.decimals$}").parse().unwrap_or(rounded)
    }
}

/// How many decimals `step` has (0.05: 2).
fn decimals(step: f32) -> usize {
    let mut decimals = 0;
    let mut scaled = step;
    while decimals < 6 && (scaled - scaled.round()).abs() > 1e-4 {
        scaled *= 10.0;
        decimals += 1;
    }
    decimals
}

/// Checks every setting against its spec: a number within its range at `sample_rate`.
pub fn check_specs(specs: &[Spec], value: impl Fn(&str) -> Option<f32>, sample_rate: f32) -> Result<(), String> {
    for spec in specs {
        if let Some(value) = value(spec.key) {
            crate::dsp::check(spec.key, value, spec.min, spec.max_at(sample_rate))?;
        }
    }
    Ok(())
}

/// Writes, for a settings struct, its specs (`SPECS`), and `get` and `set` by key, from one list
/// of its fields: `key: Unit, min, max, step`, then flags: `log` for a logarithmic slider,
/// `main` for a main setting.
///
/// A Rust macro works on the code's syntax, like a C++ preprocessor macro, but it is checked:
/// `$field:ident` must be a name, `$min:expr` an expression, and the code it writes compiles
/// like hand-written code (a misspelled field is an error).
macro_rules! settings_fields {
    ($settings:ty { $($field:ident: $unit:ident, $min:expr, $max:expr, $step:expr $(, $flag:ident)*;)* }) => {
        impl $settings {
            pub const SPECS: &'static [$crate::schema::Spec] = &[$(
                $crate::schema::Spec {
                    key: stringify!($field),
                    unit: $crate::schema::Unit::$unit,
                    min: $min,
                    max: $max,
                    step: $step,
                    log: settings_fields!(@has log; $($flag)*),
                    main: settings_fields!(@has main; $($flag)*),
                },
            )*];

            /// The setting `key`, if it has one.
            pub fn get(&self, key: &str) -> Option<f32> {
                match key {
                    $(stringify!($field) => Some(self.$field),)*
                    _ => None,
                }
            }

            /// Sets `key` (not checked: see `validate`); `false` if it has no such setting.
            pub fn set(&mut self, key: &str, value: f32) -> bool {
                match key {
                    $(stringify!($field) => {
                        self.$field = value;
                        true
                    })*
                    _ => false,
                }
            }
        }
    };
    // Whether a flag is in the list. A macro cannot compare two names directly: each rule
    // looks at the first one, by pattern (`log` matches only the word `log`), then the rest.
    (@has log; log $($rest:ident)*) => { true };
    (@has main; main $($rest:ident)*) => { true };
    (@has $wanted:ident; $first:ident $($rest:ident)*) => { settings_fields!(@has $wanted; $($rest)*) };
    (@has $wanted:ident;) => { false };
}

pub(crate) use settings_fields;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_to_the_step_without_binary_leftovers() {
        let spec = Spec {
            key: "x",
            unit: Unit::Db,
            min: -10.0,
            max: 10.0,
            step: 0.1,
            log: false,
            main: false,
        };
        assert_eq!(spec.round(0.31), 0.3);
        assert_eq!(spec.round(0.3).to_string(), "0.3");
        assert_eq!(spec.round(-2.04), -2.0);
        let whole = Spec { step: 1.0, ..spec };
        assert_eq!(whole.round(109.6), 110.0);
        let fine = Spec { step: 0.01, ..spec };
        assert_eq!(fine.round(std::f32::consts::FRAC_1_SQRT_2).to_string(), "0.71");
        assert_eq!(decimals(0.05), 2);
        assert_eq!(decimals(12.0), 0);
    }
}
