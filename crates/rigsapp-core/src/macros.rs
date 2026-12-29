//! Macros: keys, mouse buttons and pauses played one after the other. The same ones go in a
//! mouse's own memory (`rigsapp_devices::mouse`: they then play without Rigsapp) or are played
//! by the service (`crate::actions`). No input or output here.
//!
//! Keys are HID usages: a place on a US keyboard, as everywhere in Rigsapp.

use serde::{Deserialize, Serialize};

pub const MAX_STEPS: usize = 200;
/// The longest pause, in ms.
pub const MAX_WAIT: u16 = 60_000;
/// A macro that repeats must last at least this long each time: without a pause it would flood
/// the program in front.
pub const MIN_LOOP_MS: u32 = 10;
pub const MAX_NAME_LEN: usize = 40;

/// How a macro plays when its button is pressed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Play {
    #[default]
    Once,
    /// Again and again while the button is held.
    WhileHeld,
    /// Again and again until the button is pressed a second time.
    UntilPressedAgain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Step {
    /// A key (HID usage) pressed (`down`) or released.
    Key {
        usage: u8,
        down: bool,
    },
    /// A mouse button: 1 left, 2 right, 3 wheel, 4 back, 5 forward.
    Button {
        button: u8,
        down: bool,
    },
    /// A media key (HID consumer usage).
    Media {
        usage: u16,
        down: bool,
    },
    /// The wheel, up (above 0) or down.
    Wheel {
        by: i8,
    },
    Wait {
        ms: u16,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Macro {
    pub name: String,
    #[serde(default)]
    pub play: Play,
    pub steps: Vec<Step>,
    /// Played when the button is released, after `steps` ([`Play::Once`] only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub release: Vec<Step>,
}

impl Macro {
    /// What plays, without its name: two macros that do the same are the same to a device.
    pub fn plays_like(&self, other: &Self) -> bool {
        (self.play, &self.steps, &self.release) == (other.play, &other.steps, &other.release)
    }

    /// With every key and button left pressed at the end released: a macro never leaves a key
    /// stuck. In a sequence, what `steps` holds may be released by `release`.
    pub fn closed(mut self) -> Self {
        let whole: Vec<Step> = self.steps.iter().chain(&self.release).copied().collect();
        let last = if self.release.is_empty() {
            &mut self.steps
        } else {
            &mut self.release
        };
        last.extend(held(&whole).into_iter().rev().map(released));
        self
    }

    pub fn check(&self) -> Result<(), String> {
        check_name(&self.name)?;
        if self.steps.is_empty() {
            return Err("a macro needs at least one step".to_owned());
        }
        if self.steps.len() + self.release.len() > MAX_STEPS {
            return Err(format!("a macro has {MAX_STEPS} steps at most"));
        }
        if self.play != Play::Once && !self.release.is_empty() {
            return Err("only a macro played once does something else on release".to_owned());
        }
        for step in self.steps.iter().chain(&self.release) {
            match *step {
                Step::Key { usage, .. } if usage < 0x04 || (0xA5..0xE0).contains(&usage) || usage > 0xE7 => {
                    return Err(format!("0x{usage:02X} is not a key"));
                }
                Step::Button { button, .. } if !(1..=5).contains(&button) => {
                    return Err("a macro presses mouse buttons 1 to 5".to_owned());
                }
                Step::Media { usage: 0, .. } => return Err("no media key chosen".to_owned()),
                Step::Wheel { by: 0 } => return Err("the wheel turns up or down".to_owned()),
                Step::Wait { ms } if ms == 0 || ms > MAX_WAIT => {
                    return Err(format!("a pause lasts 1 to {MAX_WAIT} ms"));
                }
                _ => {}
            }
        }
        if !held(&self.steps.iter().chain(&self.release).copied().collect::<Vec<_>>()).is_empty() {
            return Err("a key or a button is never released".to_owned());
        }
        if self.play != Play::Once && self.duration_ms() < MIN_LOOP_MS {
            return Err(format!("a macro that repeats needs at least {MIN_LOOP_MS} ms of pause"));
        }
        Ok(())
    }

    /// The pauses of `steps`, together.
    pub fn duration_ms(&self) -> u32 {
        self.steps
            .iter()
            .map(|step| match step {
                Step::Wait { ms } => u32::from(*ms),
                _ => 0,
            })
            .sum()
    }
}

/// What `steps` press and never release, in the order pressed.
pub fn held(steps: &[Step]) -> Vec<Step> {
    let mut held: Vec<Step> = Vec::new();
    for &step in steps {
        match step {
            Step::Key { down, .. } | Step::Button { down, .. } | Step::Media { down, .. } => {
                let pressed = pressed(step);
                held.retain(|other| *other != pressed);
                if down {
                    held.push(pressed);
                }
            }
            Step::Wheel { .. } | Step::Wait { .. } => {}
        }
    }
    held
}

fn pressed(step: Step) -> Step {
    with_down(step, true)
}

pub fn released(step: Step) -> Step {
    with_down(step, false)
}

fn with_down(step: Step, down: bool) -> Step {
    match step {
        Step::Key { usage, .. } => Step::Key { usage, down },
        Step::Button { button, .. } => Step::Button { button, down },
        Step::Media { usage, .. } => Step::Media { usage, down },
        other => other,
    }
}

/// The name of a macro or of an action: shown on one line, not a file name.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err("a name is needed, on one line".to_owned());
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(format!("a name has {MAX_NAME_LEN} characters at most"));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const fn key(usage: u8, down: bool) -> Step {
        Step::Key { usage, down }
    }

    pub fn copy() -> Macro {
        Macro {
            name: "Copy".to_owned(),
            play: Play::Once,
            steps: vec![key(0xE0, true), key(0x06, true), key(0x06, false), key(0xE0, false)],
            release: Vec::new(),
        }
    }

    #[test]
    fn keys_left_pressed_are_released_in_reverse() {
        let mut stuck = copy();
        stuck.steps.truncate(2);
        assert!(stuck.check().is_err());
        assert_eq!(stuck.closed(), copy());
        assert_eq!(copy().closed(), copy());

        // Held while the button is, released with it.
        let hold = Macro {
            name: "Run".to_owned(),
            steps: vec![key(0xE1, true), key(0x1A, true)],
            release: vec![key(0x1A, false)],
            ..Macro::default()
        };
        assert_eq!(hold.clone().closed().release, [key(0x1A, false), key(0xE1, false)]);
        assert_eq!(hold.closed().check(), Ok(()));
    }

    #[test]
    fn refuses_what_no_device_can_play() {
        let with = |step| Macro {
            steps: vec![step],
            ..copy()
        };
        for step in [
            Step::Wait { ms: 0 },
            Step::Wait { ms: 60_001 },
            Step::Wheel { by: 0 },
            Step::Button { button: 6, down: false },
            Step::Media { usage: 0, down: false },
            key(0x00, false),
            key(0xE8, false),
        ] {
            assert!(with(step).check().is_err(), "{step:?}");
        }
        assert!(
            Macro {
                steps: vec![],
                ..copy()
            }
            .check()
            .is_err()
        );
        assert!(
            Macro {
                steps: vec![Step::Wait { ms: 1 }; 201],
                ..copy()
            }
            .check()
            .is_err()
        );
        for name in ["", " Copy", "a\nb", &"x".repeat(41)] {
            assert!(
                Macro {
                    name: name.to_owned(),
                    ..copy()
                }
                .check()
                .is_err(),
                "{name:?}"
            );
        }
    }

    #[test]
    fn a_macro_that_repeats_needs_a_pause() {
        let mut looped = Macro {
            play: Play::WhileHeld,
            ..copy()
        };
        assert!(looped.check().is_err());
        looped.steps.push(Step::Wait { ms: 10 });
        assert_eq!(looped.check(), Ok(()));
        looped.release = vec![Step::Wait { ms: 1 }];
        assert!(looped.check().is_err());
    }

    #[test]
    fn reads_as_it_is_written() {
        let text = serde_json::to_string(&copy()).unwrap();
        assert!(text.contains(r#"{"do":"key","usage":224,"down":true}"#), "{text}");
        assert_eq!(serde_json::from_str::<Macro>(&text).unwrap(), copy());
    }
}
