//! What a button does in an onboard profile: 4 bytes per button.
//!
//! ```text
//! 80 01 MM MM   mouse buttons, u16 BE bitmask (0x0001 left, 0x0002 right, 0x0004 middle…)
//! 80 02 MD KK   keyboard key KK (HID usage) with modifiers MD (0x01 Ctrl, 0x02 Shift, 0x04 Alt, 0x08 Win)
//! 80 03 CC CC   consumer control (media, volume…), u16 BE HID usage
//! 90 FF FF FF   special function FF (DPI, profile, G-shift…), the other bytes are 0xFF
//! 0T PP OO OO   macro in memory type T, page PP, at offset OOOO (BE)
//! FF FF FF FF   disabled
//! ```

use std::fmt;

use super::Sector;
use crate::hid_usage;

const TYPE_HID: u8 = 0x80;
const TYPE_SPECIAL: u8 = 0x90;
const TYPE_DISABLED: u8 = 0xFF;
const HID_MOUSE: u8 = 0x01;
const HID_KEYBOARD: u8 = 0x02;
const HID_CONSUMER: u8 = 0x03;

/// Mouse buttons sent by a binding, one bit per button (bit 0 = button 1 = left).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseButtons(pub u16);

impl MouseButtons {
    pub const LEFT: Self = Self(0x0001);
    pub const RIGHT: Self = Self(0x0002);
    pub const MIDDLE: Self = Self(0x0004);
    pub const BACK: Self = Self(0x0008);
    pub const FORWARD: Self = Self(0x0010);

    /// Single button number `number` (1 = left … 16).
    pub fn button(number: u8) -> Option<Self> {
        (1..=16).contains(&number).then(|| Self(1 << (number - 1)))
    }
}

impl fmt::Display for MouseButtons {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const NAMES: [&str; 5] = ["left", "right", "middle", "back", "forward"];
        let mut separator = "";
        for bit in 0..16 {
            if self.0 & (1 << bit) == 0 {
                continue;
            }
            match NAMES.get(bit) {
                Some(name) => write!(f, "{separator}{name} button")?,
                None => write!(f, "{separator}mouse button {}", bit + 1)?,
            }
            separator = " + ";
        }
        if separator.is_empty() {
            f.write_str("no mouse button")?;
        }
        Ok(())
    }
}

/// Modifier keys held with a key: the standard HID modifier byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyModifiers(pub u8);

impl KeyModifiers {
    pub const CTRL: u8 = 0x01;
    pub const SHIFT: u8 = 0x02;
    pub const ALT: u8 = 0x04;
    pub const WIN: u8 = 0x08;

    /// Names in the order they are written, e.g. `ctrl+shift+t`. Right-hand modifiers
    /// (bits 4-7) are named apart.
    const NAMES: [(u8, &str); 8] = [
        (0x01, "ctrl"),
        (0x02, "shift"),
        (0x04, "alt"),
        (0x08, "win"),
        (0x10, "rightctrl"),
        (0x20, "rightshift"),
        (0x40, "rightalt"),
        (0x80, "rightwin"),
    ];

    /// Modifier bit of a name (case-insensitive).
    pub fn bit(name: &str) -> Option<u8> {
        Self::NAMES
            .iter()
            .find(|&&(_, known)| known.eq_ignore_ascii_case(name))
            .map(|&(bit, _)| bit)
    }
}

/// Special functions handled by the mouse itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialAction {
    None,
    WheelLeft,
    WheelRight,
    DpiUp,
    DpiDown,
    DpiCycle,
    DpiDefault,
    DpiShift,
    ProfileNext,
    ProfilePrevious,
    ProfileCycle,
    GShift,
    Other(u8),
}

impl SpecialAction {
    /// `(code, action, CLI name)`, the name being what `rigsapp-cli button set` accepts.
    const TABLE: [(u8, Self, &str); 12] = [
        (0x00, Self::None, "none"),
        (0x01, Self::WheelLeft, "wheel-left"),
        (0x02, Self::WheelRight, "wheel-right"),
        (0x03, Self::DpiUp, "dpi-up"),
        (0x04, Self::DpiDown, "dpi-down"),
        (0x05, Self::DpiCycle, "dpi-cycle"),
        (0x06, Self::DpiDefault, "dpi-default"),
        (0x07, Self::DpiShift, "dpi-shift"),
        (0x08, Self::ProfileNext, "profile-next"),
        (0x09, Self::ProfilePrevious, "profile-previous"),
        (0x0A, Self::ProfileCycle, "profile-cycle"),
        (0x0B, Self::GShift, "g-shift"),
    ];

    pub fn from_code(code: u8) -> Self {
        Self::TABLE
            .iter()
            .find(|&&(known, _, _)| known == code)
            .map_or(Self::Other(code), |&(_, action, _)| action)
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Other(code) => code,
            known => Self::TABLE
                .iter()
                .find(|&&(_, action, _)| action == known)
                .map_or(0, |&(code, _, _)| code),
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::TABLE
            .iter()
            .find(|&&(_, _, known)| known.eq_ignore_ascii_case(name))
            .map(|&(_, action, _)| action)
    }

    pub fn names() -> impl Iterator<Item = &'static str> {
        Self::TABLE.iter().map(|&(_, _, name)| name)
    }
}

impl fmt::Display for SpecialAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("no action"),
            Self::WheelLeft => f.write_str("wheel left"),
            Self::WheelRight => f.write_str("wheel right"),
            Self::DpiUp => f.write_str("DPI up"),
            Self::DpiDown => f.write_str("DPI down"),
            Self::DpiCycle => f.write_str("DPI cycle"),
            Self::DpiDefault => f.write_str("default DPI"),
            Self::DpiShift => f.write_str("DPI shift (sniper)"),
            Self::ProfileNext => f.write_str("next profile"),
            Self::ProfilePrevious => f.write_str("previous profile"),
            Self::ProfileCycle => f.write_str("cycle profiles"),
            Self::GShift => f.write_str("G-shift"),
            Self::Other(code) => write!(f, "special function 0x{code:02X}"),
        }
    }
}

/// What a button does.
///
/// A Rust `enum` can carry data in each variant: this is a tagged union, like `std::variant`,
/// and `match` must handle every variant or the code does not compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonBinding {
    Mouse(MouseButtons),
    Key {
        modifiers: KeyModifiers,
        usage: u8,
    },
    Consumer(u16),
    Special(SpecialAction),
    Macro {
        sector: Sector,
        offset: u16,
    },
    Disabled,
    /// Bytes Rigsapp does not understand, kept as they are.
    Unknown([u8; 4]),
}

impl ButtonBinding {
    pub fn key(usage: u8, modifiers: KeyModifiers) -> Self {
        let own = if (0xE0..=0xE7).contains(&usage) {
            1 << (usage - 0xE0)
        } else {
            0
        };
        Self::Key {
            modifiers: KeyModifiers(modifiers.0 | own),
            usage,
        }
    }

    /// Decodes 4 bytes. Anything that would not encode back to the very same bytes is kept
    /// as [`ButtonBinding::Unknown`]: rewriting a profile never alters bindings by accident.
    pub fn decode(bytes: [u8; 4]) -> Self {
        let decoded = match bytes {
            [TYPE_HID, HID_MOUSE, high, low] => Self::Mouse(MouseButtons(u16::from_be_bytes([high, low]))),
            [TYPE_HID, HID_KEYBOARD, modifiers, usage] => Self::Key {
                modifiers: KeyModifiers(modifiers),
                usage,
            },
            [TYPE_HID, HID_CONSUMER, high, low] => Self::Consumer(u16::from_be_bytes([high, low])),
            [TYPE_SPECIAL, code, _, _] => Self::Special(SpecialAction::from_code(code)),
            [TYPE_DISABLED, ..] => Self::Disabled,
            [memory_type @ 0x00..=0x0F, page, high, low] => Self::Macro {
                sector: Sector::from_raw(u16::from_be_bytes([memory_type, page])),
                offset: u16::from_be_bytes([high, low]),
            },
            _ => Self::Unknown(bytes),
        };
        if decoded.encode() == bytes {
            decoded
        } else {
            Self::Unknown(bytes)
        }
    }

    pub fn encode(&self) -> [u8; 4] {
        match *self {
            Self::Mouse(MouseButtons(mask)) => {
                let [high, low] = mask.to_be_bytes();
                [TYPE_HID, HID_MOUSE, high, low]
            }
            Self::Key { modifiers, usage } => [TYPE_HID, HID_KEYBOARD, modifiers.0, usage],
            Self::Consumer(usage) => {
                let [high, low] = usage.to_be_bytes();
                [TYPE_HID, HID_CONSUMER, high, low]
            }
            Self::Special(action) => [TYPE_SPECIAL, action.code(), 0xFF, 0xFF],
            Self::Macro { sector, offset } => {
                let [memory_type, page] = sector.raw().to_be_bytes();
                let [high, low] = offset.to_be_bytes();
                [memory_type, page, high, low]
            }
            Self::Disabled => [TYPE_DISABLED; 4],
            Self::Unknown(bytes) => bytes,
        }
    }
}

impl fmt::Display for ButtonBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mouse(buttons) => write!(f, "{buttons}"),
            Self::Key { modifiers, usage } => {
                f.write_str("key ")?;
                for (bit, name) in KeyModifiers::NAMES {
                    if modifiers.0 & bit != 0 {
                        write!(f, "{name}+")?;
                    }
                }
                match hid_usage::keyboard_name(*usage) {
                    Some(name) => f.write_str(name),
                    None => write!(f, "0x{usage:02X}"),
                }
            }
            Self::Consumer(usage) => match hid_usage::consumer_name(*usage) {
                Some(name) => write!(f, "media {name}"),
                None => write!(f, "consumer control 0x{usage:04X}"),
            },
            Self::Special(action) => write!(f, "{action}"),
            Self::Macro { sector, offset } => write!(f, "macro (sector {sector}, offset {offset})"),
            Self::Disabled => f.write_str("disabled"),
            Self::Unknown(bytes) => write!(f, "unknown ({bytes:02X?})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_modifier_key_sets_its_own_bit() {
        // Left Ctrl alone, chosen in a list: sent in the modifier byte too.
        assert_eq!(
            ButtonBinding::key(0xE0, KeyModifiers::default()),
            ButtonBinding::Key {
                modifiers: KeyModifiers(KeyModifiers::CTRL),
                usage: 0xE0
            }
        );
        // Right Alt with Shift held.
        assert_eq!(
            ButtonBinding::key(0xE6, KeyModifiers(KeyModifiers::SHIFT)),
            ButtonBinding::Key {
                modifiers: KeyModifiers(0x40 | KeyModifiers::SHIFT),
                usage: 0xE6
            }
        );
        // Any other key is left as it is.
        assert_eq!(
            ButtonBinding::key(0x06, KeyModifiers(KeyModifiers::CTRL)),
            ButtonBinding::Key {
                modifiers: KeyModifiers(KeyModifiers::CTRL),
                usage: 0x06
            }
        );
    }

    #[test]
    fn decodes_the_bindings_found_on_a_g502() {
        let cases: [([u8; 4], ButtonBinding, &str); 8] = [
            (
                [0x80, 0x01, 0x00, 0x01],
                ButtonBinding::Mouse(MouseButtons::LEFT),
                "left button",
            ),
            (
                [0x80, 0x01, 0x00, 0x10],
                ButtonBinding::Mouse(MouseButtons::FORWARD),
                "forward button",
            ),
            (
                [0x90, 0x07, 0xFF, 0xFF],
                ButtonBinding::Special(SpecialAction::DpiShift),
                "DPI shift (sniper)",
            ),
            (
                [0x90, 0x0A, 0xFF, 0xFF],
                ButtonBinding::Special(SpecialAction::ProfileCycle),
                "cycle profiles",
            ),
            (
                [0x80, 0x02, 0x01, 0x06],
                ButtonBinding::Key {
                    modifiers: KeyModifiers(KeyModifiers::CTRL),
                    usage: 0x06,
                },
                "key ctrl+c",
            ),
            (
                [0x80, 0x02, 0x03, 0x2B],
                ButtonBinding::Key {
                    modifiers: KeyModifiers(KeyModifiers::CTRL | KeyModifiers::SHIFT),
                    usage: 0x2B,
                },
                "key ctrl+shift+tab",
            ),
            (
                [0x80, 0x03, 0x00, 0xE9],
                ButtonBinding::Consumer(0x00E9),
                "media volumeup",
            ),
            ([0xFF; 4], ButtonBinding::Disabled, "disabled"),
        ];
        for (bytes, binding, text) in cases {
            assert_eq!(ButtonBinding::decode(bytes), binding, "{bytes:02X?}");
            assert_eq!(binding.encode(), bytes);
            assert_eq!(binding.to_string(), text);
        }
    }

    #[test]
    fn decodes_macros_and_keeps_unknown_bytes() {
        let binding = ButtonBinding::decode([0x00, 0x06, 0x00, 0x20]);
        assert_eq!(
            binding,
            ButtonBinding::Macro {
                sector: Sector::writable(6),
                offset: 0x20
            }
        );
        // Unknown type, unknown HID subtype, special function with unexpected padding,
        // disabled with stray bytes: all preserved byte for byte.
        for bytes in [
            [0x40, 1, 2, 3],
            [0x80, 0x07, 0x00, 0x01],
            [0x90, 0x03, 0x00, 0x00],
            [0xFF, 0xFF, 0x00, 0xFF],
        ] {
            assert_eq!(ButtonBinding::decode(bytes), ButtonBinding::Unknown(bytes));
            assert_eq!(ButtonBinding::decode(bytes).encode(), bytes);
        }
    }

    #[test]
    fn names_special_actions_and_buttons() {
        assert_eq!(SpecialAction::from_name("DPI-UP"), Some(SpecialAction::DpiUp));
        assert_eq!(SpecialAction::from_code(0x42), SpecialAction::Other(0x42));
        assert_eq!(SpecialAction::Other(0x42).code(), 0x42);
        assert_eq!(MouseButtons::button(3), Some(MouseButtons::MIDDLE));
        assert_eq!(MouseButtons::button(17), None);
        assert_eq!(MouseButtons(0x0021).to_string(), "left button + mouse button 6");
        assert_eq!(KeyModifiers::bit("Alt"), Some(KeyModifiers::ALT));
    }
}
