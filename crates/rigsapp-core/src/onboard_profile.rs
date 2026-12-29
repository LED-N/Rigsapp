//! What a keyboard does by itself, from one of its onboard profiles: its lighting, what each key
//! does, and its competition mode, as a Fnatic STREAK keeps them. The interface builds it, the
//! service checks it and has it written.
//!
//! Not to be confused with [`light_show`](crate::light_show) and
//! [`keyboard_setup`](crate::keyboard_setup): those are Rigsapp's, and stop with it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::actions::Trigger;
use crate::light_show::{Colour, Stop};
use crate::macros::{Macro, Play, Step};

pub const MAX_SPEED: u8 = 100;
/// The most colours of a gradient or a fade.
pub const MAX_COLOURS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnboardEffect {
    /// A colour for each key ([`OnboardContent::colours`]).
    Still,
    /// Several colours across the keyboard.
    Gradient,
    /// Every key, up from black and down again.
    Pulse,
    /// Every key, from colour to colour.
    Fade,
    Wave,
    /// Drops that run across the keyboard.
    Rain,
    /// The key pressed lights up.
    Reactive,
    /// A ripple leaves the key pressed.
    Ripple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnboardStyle {
    /// The colours chosen.
    Chosen,
    Rainbow,
    Random,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnboardDirection {
    Right,
    Left,
    Down,
    Up,
}

impl OnboardEffect {
    pub const ALL: [Self; 8] = [
        Self::Still,
        Self::Gradient,
        Self::Pulse,
        Self::Fade,
        Self::Wave,
        Self::Rain,
        Self::Reactive,
        Self::Ripple,
    ];

    /// The styles it takes, the usual one first; none when there is no choice.
    pub fn styles(self) -> &'static [OnboardStyle] {
        use OnboardStyle::*;
        match self {
            Self::Still | Self::Gradient => &[],
            Self::Reactive | Self::Ripple => &[Chosen, Rainbow],
            Self::Pulse | Self::Wave | Self::Fade => &[Chosen, Rainbow, Random],
            Self::Rain => &[Chosen, Random],
        }
    }

    /// The most colours of its own it takes.
    pub fn colours(self) -> usize {
        match self {
            Self::Still => 0,
            Self::Gradient | Self::Fade => MAX_COLOURS,
            _ => 1,
        }
    }

    pub fn has_speed(self) -> bool {
        !matches!(self, Self::Still | Self::Gradient)
    }

    pub fn has_direction(self) -> bool {
        matches!(self, Self::Wave | Self::Rain)
    }

    /// It answers key presses.
    pub fn reacts(self) -> bool {
        matches!(self, Self::Reactive | Self::Ripple)
    }
}

/// An effect with its settings. Those it does not have are ignored: changing the effect on the
/// page and coming back loses nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnboardLight {
    pub effect: OnboardEffect,
    pub style: OnboardStyle,
    /// Its colours in the order of their places, from left to right or in time; an effect of
    /// one colour takes the first.
    pub stops: Vec<Stop>,
    /// 0 to 100.
    pub speed: u8,
    pub direction: OnboardDirection,
    /// When the key is let go, rather than pressed.
    pub on_release: bool,
}

impl Default for OnboardLight {
    fn default() -> Self {
        Self {
            effect: OnboardEffect::Still,
            style: OnboardStyle::Chosen,
            // Orange, then white: two colours to start a gradient from.
            stops: vec![
                Stop {
                    at: 0,
                    colour: Colour([0xFF, 0x59, 0x00]),
                },
                Stop {
                    at: 100,
                    colour: Colour([0xFF; 3]),
                },
            ],
            speed: 50,
            direction: OnboardDirection::Right,
            on_release: false,
        }
    }
}

impl OnboardLight {
    /// The style that counts: the one chosen when the effect has it, otherwise its usual one.
    pub fn style(&self) -> OnboardStyle {
        let styles = self.effect.styles();
        if styles.contains(&self.style) {
            self.style
        } else {
            styles.first().copied().unwrap_or(OnboardStyle::Chosen)
        }
    }

    /// How many of its colours count: none with a rainbow.
    pub fn colours_used(&self) -> usize {
        if self.style() == OnboardStyle::Chosen {
            self.stops.len().min(self.effect.colours())
        } else {
            0
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if self.speed > MAX_SPEED {
            return Err(format!("speed {}: 0 to {MAX_SPEED}", self.speed));
        }
        if self.stops.len() > MAX_COLOURS {
            return Err(format!("{} colours: {MAX_COLOURS} at most", self.stops.len()));
        }
        if self.stops.iter().any(|stop| stop.at > 100) || !self.stops.is_sorted_by_key(|stop| stop.at) {
            return Err("the colours of an effect are in order, from 0 to 100".to_owned());
        }
        if self.stops.is_empty() && self.style() == OnboardStyle::Chosen && self.effect.colours() > 0 {
            return Err("this effect needs a colour".to_owned());
        }
        Ok(())
    }
}

/// Keys pressed and let go, with pauses: what a macro of the keyboard is. Written as a short
/// text, since a profile may hold many: `+E0 +06 ~20 -06 -E0` (HID usages, ms).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Strokes(pub Vec<Step>);

impl fmt::Display for Strokes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut gap = "";
        for step in &self.0 {
            match step {
                Step::Key { usage, down: true } => write!(f, "{gap}+{usage:02X}")?,
                Step::Key { usage, down: false } => write!(f, "{gap}-{usage:02X}")?,
                Step::Wait { ms } => write!(f, "{gap}~{ms}")?,
                // `check` refuses the others.
                Step::Button { .. } | Step::Media { .. } | Step::Wheel { .. } => continue,
            }
            gap = " ";
        }
        Ok(())
    }
}

impl FromStr for Strokes {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let steps = text.split_ascii_whitespace().map(|word| {
            let wrong = || format!("\"{word}\" is not a step of a macro");
            let (sign, rest) = word.split_at_checked(1).ok_or_else(wrong)?;
            let usage = || u8::from_str_radix(rest, 16).map_err(|_| wrong());
            match sign {
                "+" => Ok(Step::Key {
                    usage: usage()?,
                    down: true,
                }),
                "-" => Ok(Step::Key {
                    usage: usage()?,
                    down: false,
                }),
                "~" => Ok(Step::Wait {
                    ms: rest.parse().map_err(|_| wrong())?,
                }),
                _ => Err(wrong()),
            }
        });
        steps.collect::<Result<_, _>>().map(Self)
    }
}

impl Serialize for Strokes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Strokes {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl Strokes {
    /// What a macro of the user's does, for the keyboard to play it: only keys and pauses, once.
    pub fn of_macro(from: &Macro) -> Result<Self, String> {
        if from.play != Play::Once || !from.release.is_empty() {
            return Err("this keyboard only plays a macro once, when the key is pressed".to_owned());
        }
        if from
            .steps
            .iter()
            .any(|step| !matches!(step, Step::Key { .. } | Step::Wait { .. }))
        {
            return Err("a macro of this keyboard only presses keys: no mouse, wheel or media key".to_owned());
        }
        Ok(Self(from.steps.clone()).tidy())
    }

    /// Pauses in a row added up, and none at the end: the keyboard has one before each key.
    pub fn tidy(self) -> Self {
        let mut steps: Vec<Step> = Vec::new();
        for step in self.0 {
            match (steps.last_mut(), step) {
                (Some(Step::Wait { ms }), Step::Wait { ms: more }) => *ms = ms.saturating_add(more),
                _ => steps.push(step),
            }
        }
        while let Some(Step::Wait { .. }) = steps.last() {
            steps.pop();
        }
        Self(steps)
    }

    /// The shortcut that stands for an action of the PC, on a keyboard that has no key above
    /// F12 to send: F1 to F12 with Ctrl, Shift and Alt, or with Ctrl, Shift and Windows. The
    /// service asks Windows for it as for the action's own key.
    pub fn of_trigger(trigger: Trigger) -> Self {
        Self::combination(shortcut_of(trigger))
    }

    /// A key with the modifiers held around it.
    pub fn combination(keys: Trigger) -> Self {
        let mut held = keys.keys();
        held.pop();
        let key = |usage, down| Step::Key { usage, down };
        let presses = held.iter().map(|&usage| key(usage, true));
        let releases = held.iter().rev().map(|&usage| key(usage, false));
        Self(
            presses
                .chain([key(keys.usage, true), Step::Wait { ms: 20 }, key(keys.usage, false)])
                .chain(releases)
                .collect(),
        )
    }

    pub fn check(&self) -> Result<(), String> {
        let whole = Macro {
            name: "macro".to_owned(),
            play: Play::Once,
            steps: self.0.clone(),
            release: Vec::new(),
        };
        whole.check()?;
        Self::of_macro(&whole).map(|_| ())
    }
}

/// Ctrl, Shift and Alt; Ctrl, Shift and Windows: in the HID modifier byte.
const WITH_ALT: u8 = 0x07;
const WITH_WINDOWS: u8 = 0x0B;

/// The shortcut a keyboard without F13 to F24 sends for `trigger`.
pub fn shortcut_of(trigger: Trigger) -> Trigger {
    Trigger {
        modifiers: if trigger.modifiers == 0 { WITH_ALT } else { WITH_WINDOWS },
        // F13 (0x68) goes with F1 (0x3A).
        usage: trigger.usage.saturating_sub(0x68) + 0x3A,
    }
}

/// What a key does instead of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "does", rename_all = "kebab-case", deny_unknown_fields)]
pub enum OnboardAction {
    /// Another key of this keyboard, by its id in the device base.
    Key {
        key: String,
    },
    Macro {
        strokes: Strokes,
    },
    /// Something Rigsapp does not know: left as it is.
    Unknown,
}

/// The mode a key of the keyboard switches: some keys do nothing any more, and it shows one
/// colour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Competition {
    /// The keys that do nothing, by id.
    pub off: BTreeSet<String>,
    pub colour: Colour,
    /// Colours at random instead.
    pub random: bool,
    /// 1 to 100; absent: this keyboard has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
}

/// One onboard profile. Keys are named by their id in the device base.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnboardContent {
    /// Absent: an effect Rigsapp does not know, left as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<OnboardLight>,
    /// Of [`OnboardEffect::Still`]; a key it does not name is off.
    #[serde(default)]
    pub colours: BTreeMap<String, Colour>,
    /// The keys that do not do their own thing.
    #[serde(default)]
    pub normal: BTreeMap<String, OnboardAction>,
    /// The same with the Fn key.
    #[serde(default, rename = "fn")]
    pub function: BTreeMap<String, OnboardAction>,
    /// Absent: a form Rigsapp does not know, left as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub competition: Option<Competition>,
}

impl OnboardContent {
    pub fn layer(&self, with_fn: bool) -> &BTreeMap<String, OnboardAction> {
        if with_fn { &self.function } else { &self.normal }
    }

    pub fn layer_mut(&mut self, with_fn: bool) -> &mut BTreeMap<String, OnboardAction> {
        if with_fn { &mut self.function } else { &mut self.normal }
    }

    /// `can_change`: the keys that can do something else, by id.
    pub fn check(&self, can_change: impl Fn(&str) -> bool) -> Result<(), String> {
        if let Some(light) = &self.light {
            light.check()?;
        }
        for (key, action) in self.normal.iter().chain(&self.function) {
            if !can_change(key) {
                return Err(format!("the key \"{key}\" cannot do anything else"));
            }
            match action {
                OnboardAction::Key { key: other } if !can_change(other) => {
                    return Err(format!("no key can do what \"{other}\" does"));
                }
                OnboardAction::Macro { strokes } => {
                    strokes.check().map_err(|error| format!("key \"{key}\": {error}"))?;
                }
                OnboardAction::Key { .. } | OnboardAction::Unknown => {}
            }
        }
        if let Some(competition) = &self.competition {
            if let Some(key) = competition.off.iter().find(|key| !can_change(key)) {
                return Err(format!("the key \"{key}\" cannot be turned off"));
            }
            if competition.brightness.is_some_and(|level| !(1..=100).contains(&level)) {
                return Err("the brightness of the competition mode goes from 1 to 100".to_owned());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::tests::copy;

    #[test]
    fn an_effect_only_uses_what_it_has() {
        let mut light = OnboardLight {
            style: OnboardStyle::Random,
            ..OnboardLight::default()
        };
        assert_eq!((light.style(), light.colours_used()), (OnboardStyle::Chosen, 0));
        light.effect = OnboardEffect::Ripple;
        assert_eq!((light.style(), light.colours_used()), (OnboardStyle::Chosen, 1));
        light.effect = OnboardEffect::Rain;
        assert_eq!((light.style(), light.colours_used()), (OnboardStyle::Random, 0));
        light.effect = OnboardEffect::Gradient;
        assert_eq!(light.colours_used(), 2);
        for effect in OnboardEffect::ALL {
            light.effect = effect;
            light.check().unwrap();
        }
    }

    #[test]
    fn refuses_what_no_keyboard_takes() {
        let with = |places: &[u8], speed| OnboardLight {
            effect: OnboardEffect::Gradient,
            stops: places
                .iter()
                .map(|&at| Stop {
                    at,
                    colour: Colour::BLACK,
                })
                .collect(),
            speed,
            ..OnboardLight::default()
        };
        assert!(with(&[0; 10], 100).check().is_ok());
        for wrong in [
            with(&[0; 11], 50),
            with(&[], 50),
            with(&[0, 100], 101),
            with(&[9, 3], 1),
            with(&[101], 1),
        ] {
            assert!(wrong.check().is_err(), "{wrong:?}");
        }
        let rainbow = OnboardLight {
            effect: OnboardEffect::Wave,
            style: OnboardStyle::Rainbow,
            ..with(&[], 50)
        };
        assert!(rainbow.check().is_ok(), "no colour needed");
    }

    #[test]
    fn a_macro_is_a_short_text() {
        let strokes = Strokes::of_macro(&copy()).unwrap();
        assert_eq!(strokes.to_string(), "+E0 +06 -06 -E0");
        assert_eq!(strokes.to_string().parse(), Ok(strokes));
        for wrong in ["E0", "+", "+G0", "~", "~99999", "é"] {
            assert!(wrong.parse::<Strokes>().is_err(), "{wrong}");
        }
        assert!("+04".parse::<Strokes>().unwrap().check().is_err(), "never let go");
        let pauses: Strokes = "+04 ~10 ~20 -04 ~50".parse().unwrap();
        assert_eq!(pauses.tidy().to_string(), "+04 ~30 -04");
        let mut click = copy();
        click.steps.push(Step::Button { button: 1, down: true });
        assert!(Strokes::of_macro(&click).is_err());
        let held = Macro {
            play: Play::WhileHeld,
            ..copy()
        };
        assert!(Strokes::of_macro(&held).is_err());
    }

    #[test]
    fn each_action_of_the_pc_has_a_shortcut_of_its_own() {
        let shortcuts: BTreeSet<String> = Trigger::all()
            .map(|trigger| {
                let strokes = Strokes::of_trigger(trigger);
                strokes.check().unwrap();
                strokes.to_string()
            })
            .collect();
        assert_eq!(shortcuts.len(), 24);
        let last = Trigger {
            usage: 0x73,
            modifiers: 0,
        };
        assert_eq!(
            Strokes::of_trigger(last).to_string(),
            "+E0 +E1 +E2 +45 ~20 -45 -E2 -E1 -E0"
        );
    }

    #[test]
    fn a_profile_is_checked_whole() {
        let mut profile = OnboardContent::default();
        profile
            .normal
            .insert("a".to_owned(), OnboardAction::Key { key: "b".to_owned() });
        profile.function.insert("a".to_owned(), OnboardAction::Unknown);
        profile.competition = Some(Competition {
            off: BTreeSet::from(["leftwin".to_owned()]),
            colour: Colour::BLACK,
            random: false,
            brightness: Some(100),
        });
        let keys = |key: &str| ["a", "b", "leftwin"].contains(&key);
        profile.check(keys).unwrap();
        assert!(profile.check(|key| key != "b").is_err());
        assert!(profile.check(|key| key != "leftwin").is_err());
        let json = serde_json::to_string(&profile).unwrap();
        assert_eq!(serde_json::from_str::<OnboardContent>(&json).unwrap(), profile);
        profile.competition.as_mut().unwrap().brightness = Some(0);
        assert!(profile.check(keys).is_err());
    }
}
