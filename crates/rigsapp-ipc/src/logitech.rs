//! Logitech, Razer, Corsair, SteelSeries and HyperX devices, the mice of the small makers and the keyboards of Wooting
//! and Keychron, set in one way whatever their model: a list of settings, each with what the
//! device accepts, and the buttons that can do something else. A mouse of the device base also
//! gives its profiles' own settings in this shape ([`MouseDetails::settings`]).
//!
//! [`MouseDetails::settings`]: crate::protocol::MouseDetails::settings

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::protocol::{ButtonAction, LightingEffect};

/// One setting of a device, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSetting {
    /// What it is: "wheel-mode", "equalizer-3"… The same on every device that has it. Not named
    /// `id`: a reply may hold none at its top.
    pub setting: String,
    /// More about it: the frequency of an equalizer's band (Hz), the DPI a vertical one goes
    /// with, where a light is.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub detail: u32,
    #[serde(flatten)]
    pub kind: SettingKind,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's signature.
fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// What a setting accepts, and its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SettingKind {
    Switch {
        on: bool,
    },
    /// One of `values`.
    Choice {
        values: Vec<i32>,
        value: i32,
    },
    Range {
        min: i32,
        max: i32,
        step: i32,
        value: i32,
    },
    /// A light, with the kinds of effect it accepts, as [`MouseZone::effects`].
    ///
    /// [`MouseZone::effects`]: crate::protocol::MouseZone::effects
    Light {
        effects: Vec<String>,
        effect: LightingEffect,
    },
    #[serde(other)]
    Unknown,
}

/// What a setting is given: a number (a switch: 0 or 1), or an effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Number(i32),
    Light(LightingEffect),
}

impl SettingKind {
    /// Shows `value` before the device has it. `false`: not a value of this kind.
    pub fn show(&mut self, value: &SettingValue) -> bool {
        match (self, value) {
            (Self::Switch { on }, SettingValue::Number(value)) => *on = *value != 0,
            (Self::Choice { value: shown, .. } | Self::Range { value: shown, .. }, SettingValue::Number(value)) => {
                *shown = *value;
            }
            (Self::Light { effect, .. }, SettingValue::Light(value)) => *effect = value.clone(),
            _ => return false,
        }
        true
    }

    pub fn value(&self) -> Option<SettingValue> {
        match self {
            Self::Switch { on } => Some(SettingValue::Number(i32::from(*on))),
            Self::Choice { value, .. } | Self::Range { value, .. } => Some(SettingValue::Number(*value)),
            Self::Light { effect, .. } => Some(SettingValue::Light(effect.clone())),
            Self::Unknown => None,
        }
    }
}

/// A device of these makers whose settings can be read ([`State::logitech`]).
///
/// [`State::logitech`]: crate::protocol::State::logitech
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogitechDevice {
    /// Names it in the requests; the same from one day to the next.
    pub key: String,
    /// "Logitech", "Razer", "Corsair", "SteelSeries", "HyperX", "PlayStation" or a small maker's name; `name` does not repeat it.
    pub maker: String,
    pub name: String,
    /// "mouse", "keyboard", "headset"…; none: not said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Its id in the device base, when it is one of its mice: it has a page already, and only
    /// what is outside its profiles is here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// `false`: asleep, switched off or out of range; what was last read still shows.
    pub connected: bool,
}

/// What such a device lets Rigsapp set ([`RequestBody::Logitech`]).
///
/// [`RequestBody::Logitech`]: crate::protocol::RequestBody::Logitech
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogitechDetails {
    #[serde(flatten)]
    pub device: LogitechDevice,
    pub settings: Vec<DeviceSetting>,
    pub controls: Vec<DeviceControl>,
    /// None: its lights, if any, are among the settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<DeviceLighting>,
    /// None: its keys always act at the same depth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<DeviceDepth>,
    /// Everything it is given is written in its own memory, for good.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keeps: bool,
    /// Its buttons can only be clicks or change the DPI: no key, no action of the PC.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clicks_only: bool,
    /// Its buttons send one key at a time: no combination.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_keys: bool,
    /// It does not say how it is set, or not fully: a setting the user did not choose is shown as
    /// on a new one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guessed: bool,
    /// Every change is refused: Rigsapp does not know yet how to write in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// All that a button of such a mouse, or of a SteelSeries one, can do by itself; empty: the usual for its maker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ButtonAction>,
    /// The maker's program that runs, and may set the device back its own way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_app: Option<String>,
    /// Changes shown here wait to be written in the device's memory, a second after the last one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
    /// Why the last change was not written, until the next one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_written: Option<String>,
}

impl LogitechDetails {
    /// Shows `edit` before the device has it; whether anything changed.
    pub fn show_ahead(&mut self, edit: &LogitechEdit) -> bool {
        match edit {
            LogitechEdit::Setting { setting, value } => self
                .settings
                .iter_mut()
                .find(|known| known.setting == *setting)
                .is_some_and(|known| known.kind.value().as_ref() != Some(value) && known.kind.show(value)),
            LogitechEdit::Control { control, job } => self
                .controls
                .iter_mut()
                .find(|known| known.control == *control)
                .is_some_and(|known| {
                    let changed = known.job != *job;
                    known.job.clone_from(job);
                    changed
                }),
            LogitechEdit::Lighting { light } => self.lighting.as_mut().is_some_and(|lighting| {
                let changed = lighting.light != *light;
                lighting.light.clone_from(light);
                changed
            }),
            LogitechEdit::Depth { keys } => self.depth.as_mut().is_some_and(|depth| {
                // Their own depths: the device knows them.
                let mut changed = keys.is_empty();
                for one in &mut depth.keys {
                    if let Some(new) = keys.iter().find(|new| new.key == one.key && *new != one) {
                        *one = *new;
                        changed = true;
                    }
                }
                changed
            }),
            LogitechEdit::Unknown => false,
        }
    }
}

/// How deep the keys of an analog keyboard act, in tenths of a millimetre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDepth {
    /// How far a key goes down.
    pub travel: u8,
    pub keys: Vec<KeyTravel>,
}

/// Keys have the same numbers here as for the lights ([`key_usage`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyTravel {
    pub key: u8,
    pub press: u8,
    /// How far it comes back up to be let go, then down to be pressed again (Rapid Trigger); 0:
    /// it is let go where it acts.
    pub rapid: u8,
}

/// A button or a key that can do something else: while Rigsapp runs, or once told, for the
/// controls of [`RAZER_BUTTONS`] and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceControl {
    /// Logitech's number for it (0x0053: back), the same on every device; [`THUMB_WHEEL`]: the
    /// wheel under the thumb; from [`RAZER_BUTTONS`] on, Razer's, and from
    /// [`CORSAIR_BUTTONS`] on, Corsair's; from [`SMALL_BUTTONS`] on, a small maker's, and from
    /// [`KEPT_KEYS`] on, the keys of a keyboard that keeps their work;
    /// from [`STEELSERIES_BUTTONS`] on, SteelSeries'.
    pub control: u16,
    /// It can also do something for each way the mouse goes while it is held.
    pub gestures: bool,
    /// None: what it does by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<ControlJob>,
}

/// The wheel under the thumb is no button of the device's: `left` and `right` are what it does
/// at each notch, turned to the back and to the front.
pub const THUMB_WHEEL: u16 = 0;

/// The keys G1, G2… of a gaming keyboard, three times over: M1, M2 and M3 choose which of the
/// three each one does. `(set, key)`, both from 1. As soon as one of them has a job, the keyboard
/// leaves them all to Rigsapp: those without a job do nothing.
pub fn game_key(set: u8, key: u8) -> u16 {
    0x1000 * u16::from(set) + u16::from(key)
}

/// The other way round; `None`: not one of these keys.
pub fn game_key_of(control: u16) -> Option<(u8, u8)> {
    let (set, key) = (control >> 12, control & 0xFFF);
    let known = (1..=GAME_KEY_SETS.into()).contains(&set) && (1..=32).contains(&key);
    known.then(|| (u8::try_from(set).unwrap_or(0), u8::try_from(key).unwrap_or(0)))
}

pub const GAME_KEY_SETS: u8 = 3;

/// The key MR of a gaming keyboard.
pub const RECORD_KEY: u16 = 0x1200;

/// A Razer device's buttons, by Razer's number after this one (1 left, 2 right, 3 middle, 4 back,
/// 5 forward…). The device does the work itself, until it is turned off.
pub const RAZER_BUTTONS: u16 = 0x5000;
/// The same buttons while the one that does "hypershift" is held.
pub const RAZER_HYPERSHIFT: u16 = 0x6000;
/// The keys of a Razer keyboard, by the number they have for the lights ([`key_usage`]).
pub const RAZER_KEYS: u16 = 0x7000;
/// A Corsair mouse's buttons, by Rigsapp's number after this one; the service does their work.
pub const CORSAIR_BUTTONS: u16 = 0x8000;
/// The dial of a Corsair keyboard, by the way it turns.
pub const CORSAIR_DIAL_LEFT: u16 = 0x80F0;
pub const CORSAIR_DIAL_RIGHT: u16 = 0x80F1;
/// The keys of a Corsair keyboard, by the number they have for the lights.
pub const CORSAIR_KEYS: u16 = 0x9000;
/// The buttons of a small maker's mouse, by Rigsapp's number after this one (1 left, 2 right,
/// 3 middle, 4 back, 5 forward, 6 DPI). The mouse keeps their work in its memory.
pub const SMALL_BUTTONS: u16 = 0xA000;
/// In front of the number of a SteelSeries mouse's button, by the same roles.
pub const STEELSERIES_BUTTONS: u16 = 0xC000;
/// The keys of a keyboard that keeps their work in its memory, by the number they have for the
/// lights; then the same with its Fn key held.
pub const KEPT_KEYS: u16 = 0xB000;
pub const KEPT_FN_KEYS: u16 = 0xB100;
/// Its knob, by the way it turns, as a key.
pub const KEPT_KNOB_LEFT: u8 = 0xF0;
pub const KEPT_KNOB_RIGHT: u8 = 0xF1;
/// What only Razer's controls do, as [`ButtonAction::Special`], beside "dpi-up", "dpi-down",
/// "dpi-cycle", "dpi-shift" (a Corsair mouse has these four too), "wheel-left" and "wheel-right".
pub const HYPERSHIFT: &str = "hypershift";
pub const WHEEL_MODE: &str = "wheel-mode";

/// The lights of a device that Rigsapp drives while it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceLighting {
    /// The kinds of [`DeviceLight`] it takes.
    pub effects: Vec<String>,
    /// Whether an effect takes a duration and a brightness; without, they are ignored, and a
    /// wave goes right or left only.
    pub paced: bool,
    /// The keys that can have a colour of their own, by Logitech's number ([`key_usage`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<u8>,
    /// The country of the keyboard's layout, by Logitech's number (1: United States).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<u8>,
    /// None: the device lights itself, as it was left in its memory. A device that keeps
    /// everything always says it, [`DeviceLight::Unknown`] when it is not one of these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<DeviceLight>,
}

/// What such a device shows. Colours are written `RRGGBB`, brightness is in percent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum DeviceLight {
    Off,
    /// One colour everywhere, but for some keys: colour → keys.
    Fixed {
        color: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        keys: BTreeMap<String, Vec<u8>>,
    },
    Breathing {
        color: String,
        period_ms: u16,
        brightness: u8,
    },
    Cycle {
        period_ms: u16,
        brightness: u8,
    },
    Wave {
        period_ms: u16,
        brightness: u8,
        /// "right", "left", "up", "down" or "outwards".
        direction: String,
    },
    /// Circles that start from each key pressed.
    Ripple {
        color: String,
    },
    /// Each key lights up when it is pressed.
    Reactive {
        color: String,
    },
    /// Lights that come and go here and there.
    Starlight {
        color: String,
    },
    #[serde(other)]
    Unknown,
}

impl DeviceLight {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Fixed { .. } => "fixed",
            Self::Breathing { .. } => "breathing",
            Self::Cycle { .. } => "cycle",
            Self::Wave { .. } => "wave",
            Self::Ripple { .. } => "ripple",
            Self::Reactive { .. } => "reactive",
            Self::Starlight { .. } => "starlight",
            Self::Unknown => "unknown",
        }
    }

    /// The colour of one key; `None`: this light gives none to the keys.
    pub fn key_colour(&self, key: u8) -> Option<&str> {
        let Self::Fixed { color, keys } = self else { return None };
        let own = keys.iter().find(|(_, keys)| keys.contains(&key));
        Some(own.map_or(color, |(colour, _)| colour))
    }

    /// Gives `colour` to some keys. Nothing for a light that is not one of colours.
    pub fn paint(&mut self, painted: &[u8], colour: &str) {
        let Self::Fixed { color, keys } = self else { return };
        for known in keys.values_mut() {
            known.retain(|key| !painted.contains(key));
        }
        if color != colour {
            let same = keys.entry(colour.to_owned()).or_default();
            same.extend(painted);
            same.sort_unstable();
        }
        keys.retain(|_, keys| !keys.is_empty());
    }
}

/// The HID usage of the key Logitech numbers `key`: which key it is, whatever is printed on it.
/// `None`: a light that is no such key (a logo, G1, a media key).
pub fn key_usage(key: u8) -> Option<u8> {
    match key {
        1..=98 => Some(key + 3),
        // Ctrl, Shift, Alt, Windows; the left ones first.
        104..=111 => Some(key + 0x78),
        _ => None,
    }
}

/// What a control does instead of its own work. The service does it, or the device for Razer's;
/// a macro of a device's memory is refused, and [`ButtonAction::Special`] is for Razer's and Corsair's only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlJob {
    /// Pressed without moving the mouse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press: Option<ButtonAction>,
    /// Held while the mouse goes that way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<ButtonAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub down: Option<ButtonAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<ButtonAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<ButtonAction>,
}

impl ControlJob {
    /// Whether it needs to know how the mouse moves.
    pub fn has_gestures(&self) -> bool {
        [&self.up, &self.down, &self.left, &self.right]
            .into_iter()
            .any(Option::is_some)
    }

    pub fn is_empty(&self) -> bool {
        self.press.is_none() && !self.has_gestures()
    }

    pub fn actions(&self) -> impl Iterator<Item = &ButtonAction> {
        [&self.press, &self.up, &self.down, &self.left, &self.right]
            .into_iter()
            .flatten()
    }
}

/// A change to such a device ([`RequestBody::EditLogitech`]).
///
/// [`RequestBody::EditLogitech`]: crate::protocol::RequestBody::EditLogitech
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum LogitechEdit {
    Setting {
        setting: String,
        value: SettingValue,
    },
    /// `null`: its own work again.
    Control {
        control: u16,
        job: Option<ControlJob>,
    },
    /// `null`: the device lights itself again.
    Lighting {
        light: Option<DeviceLight>,
    },
    /// How deep some keys act; none: every key its own depth again.
    Depth {
        keys: Vec<KeyTravel>,
    },
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_written_flat_and_read_back() {
        let setting = DeviceSetting {
            setting: "equalizer-1".to_owned(),
            detail: 80,
            kind: SettingKind::Range {
                min: -12,
                max: 12,
                step: 1,
                value: 3,
            },
        };
        let json = serde_json::to_string(&setting).unwrap();
        assert_eq!(
            json,
            r#"{"setting":"equalizer-1","detail":80,"kind":"range","min":-12,"max":12,"step":1,"value":3}"#
        );
        assert_eq!(serde_json::from_str::<DeviceSetting>(&json).unwrap(), setting);
        let newer: DeviceSetting = serde_json::from_str(r#"{"setting":"x","kind":"wave","value":[1]}"#).unwrap();
        assert_eq!(newer.kind, SettingKind::Unknown);
    }

    #[test]
    fn a_value_is_a_number_or_an_effect() {
        for (json, value) in [
            (
                r#"{"change":"setting","setting":"fn-lock","value":1}"#,
                SettingValue::Number(1),
            ),
            (
                r#"{"change":"setting","setting":"light-1","value":{"kind":"off"}}"#,
                SettingValue::Light(LightingEffect::Off),
            ),
        ] {
            let LogitechEdit::Setting { value: read, .. } = serde_json::from_str(json).unwrap() else {
                panic!("{json}");
            };
            assert_eq!(read, value);
        }
    }

    #[test]
    fn a_control_gets_its_own_work_back_with_null() {
        let edit: LogitechEdit = serde_json::from_str(r#"{"change":"control","control":195,"job":null}"#).unwrap();
        assert_eq!(
            edit,
            LogitechEdit::Control {
                control: 195,
                job: None
            }
        );
        let job: ControlJob = serde_json::from_str(r#"{"left":{"kind":"mouse","buttons":8}}"#).unwrap();
        assert!(job.has_gestures() && !job.is_empty());
    }

    #[test]
    fn the_colours_of_the_keys_survive_the_channel() {
        let mut light = DeviceLight::Fixed {
            color: "000000".to_owned(),
            keys: BTreeMap::new(),
        };
        light.paint(&[23, 1], "FF0000");
        light.paint(&[1], "00FF00");
        assert_eq!(
            (light.key_colour(23), light.key_colour(1), light.key_colour(2)),
            (Some("FF0000"), Some("00FF00"), Some("000000"))
        );
        let edit = LogitechEdit::Lighting {
            light: Some(light.clone()),
        };
        let json = serde_json::to_string(&edit).unwrap();
        assert_eq!(serde_json::from_str::<LogitechEdit>(&json).unwrap(), edit);
        // The colour of everything: no key of its own any more.
        light.paint(&[1, 23], "000000");
        assert_eq!(
            serde_json::to_string(&light).unwrap(),
            r#"{"kind":"fixed","color":"000000"}"#
        );
    }

    #[test]
    fn a_game_key_is_known_by_its_set_and_its_number() {
        assert_eq!(game_key(1, 1), 0x1001);
        assert_eq!(game_key_of(game_key(3, 5)), Some((3, 5)));
        assert_eq!((game_key_of(RECORD_KEY), game_key_of(0x00C3)), (None, None));
        assert_eq!(
            (key_usage(1), key_usage(105), key_usage(180)),
            (Some(4), Some(0xE1), None)
        );
    }
}
