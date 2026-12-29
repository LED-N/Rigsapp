//! What a key of a STREAK does, as a profile keeps it, and how its keys are numbered.
//!
//! ```text
//! 01                              its own key
//! 02 key                          another key
//! 04 01 [min] [max] [step] × n    a macro (min and max, 16 bits each: 0); a step is a key
//!                                 (+ 80: pressed, otherwise let go) and the time since the
//!                                 step before in ms (16 bits)
//! ```
//!
//! Numbers of two bytes are little-endian. Other types exist (a text, media keys, another
//! profile, orders for Fnatic OP); Fnatic OP does not offer them all for a keyboard, and what
//! their data is made of is not known: they are kept as they are.
//!
//! A key is numbered along the rows, left to right, 15 a row; what it does with Fn is
//! property 120 further.

use super::{Shape, usage_of};

/// From a key's number to the one of what it does with Fn.
pub const FN_LAYER: u8 = 120;

const OWN: u8 = 1;
const OTHER_KEY: u8 = 2;
const MACRO: u8 = 4;
/// A macro whose pauses are its own.
const AS_RECORDED: u8 = 1;
const PRESSED: u8 = 0x80;

/// A macro's steps: more would not be kept by Rigsapp's own macros either.
pub const MAX_STEPS: usize = 400;

/// The LED under each key, by the key's number: 15 a row, 0 where there is none.
#[rustfmt::skip]
const LEDS: [u8; 105] = [
    1, 7, 13, 19, 25, 31, 37, 43, 49, 55, 67, 73, 79, 90, 93, // Esc, F1 to F12, PrtSc, Scroll
    2, 8, 14, 20, 26, 32, 38, 44, 50, 56, 61, 62, 68, 0, 80, // ` 1 to 0 - = (JP) Backspace
    3, 9, 15, 21, 27, 33, 39, 45, 51, 57, 63, 69, 75, 81, 89, // Tab Q to P [ ] \ Insert
    4, 10, 16, 22, 28, 34, 40, 46, 52, 58, 64, 70, 76, 82, 88, // Caps A to L ; ' # Enter Delete
    5, 11, 17, 23, 29, 35, 41, 47, 53, 59, 65, 66, 0, 77, 87, // Shift < Z to M , . / (JP) Shift Up
    6, 12, 18, 0, 0, 36, 0, 0, 0, 60, 78, 72, 83, 84, 85, // Ctrl Win Alt Space AltGr Menu Fn Ctrl ← ↓
    0, 98, 94, 99, 95, 96, 0, 0, 0, 0, 0, 0, 0, 0, 86, // Pause Home PgUp End PgDn →
];
/// Left as they are: without its Fn key, the keyboard could not reach what goes with it.
const FN_KEY: u8 = 86;
/// Only on a US keyboard, and only on an ISO one.
const US_ONLY: u8 = 43;
const ISO_ONLY: [u8; 2] = [57, 61];

/// The number of the key above LED `led`; `None`: no key a profile can change.
pub fn key_of(led: u8, shape: Shape) -> Option<u8> {
    // The device's file has the ISO key; a US keyboard has another at almost the same place.
    let led = if led == super::ISO_HASH && shape == Shape::Us {
        super::US_BACKSLASH
    } else {
        led
    };
    let key = LEDS.iter().position(|&under| under == led && led != 0)?;
    let key = u8::try_from(key).ok()?;
    let missing = match shape {
        Shape::Us => ISO_ONLY.contains(&key),
        Shape::Iso => key == US_ONLY,
    };
    (key != FN_KEY && !missing).then_some(key)
}

/// The HID usage of key `key`.
pub fn usage_of_key(key: u8) -> Option<u8> {
    LEDS.get(usize::from(key))
        .filter(|&&led| led != 0)
        .and_then(|&led| usage_of(led))
}

/// The key that types HID usage `usage`, whichever its shape: a macro can press a key the
/// keyboard does not have, its number means the same.
pub fn key_with_usage(usage: u8) -> Option<u8> {
    (0..FN_LAYER).find(|&key| usage_of_key(key) == Some(usage))
}

/// A step of a macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    /// The key's number.
    pub key: u8,
    pub down: bool,
    /// Since the step before.
    pub after_ms: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    Own,
    Key(u8),
    Macro(Vec<Stroke>),
}

impl KeyAction {
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Own => vec![OWN],
            Self::Key(key) => vec![OTHER_KEY, *key],
            Self::Macro(strokes) => {
                let mut bytes = vec![MACRO, AS_RECORDED, 0, 0, 0, 0];
                for stroke in strokes {
                    bytes.push(stroke.key | if stroke.down { PRESSED } else { 0 });
                    bytes.extend(stroke.after_ms.to_le_bytes());
                }
                bytes
            }
        }
    }

    /// `None`: something Rigsapp does not set.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [OWN, ..] => Some(Self::Own),
            [OTHER_KEY, key, ..] => Some(Self::Key(*key)),
            [MACRO, AS_RECORDED, _, _, _, _, steps @ ..] if steps.len() % 3 == 0 => Some(Self::Macro(
                steps
                    .chunks_exact(3)
                    .map(|step| Stroke {
                        key: step[0] & !PRESSED,
                        down: step[0] & PRESSED != 0,
                        after_ms: u16::from_le_bytes([step[1], step[2]]),
                    })
                    .collect(),
            )),
            _ => None,
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Own => true,
            Self::Key(key) => usage_of_key(*key).is_some(),
            Self::Macro(strokes) => {
                (1..=MAX_STEPS).contains(&strokes.len())
                    && strokes.iter().all(|stroke| usage_of_key(stroke.key).is_some())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn keys_leds_and_usages_agree() {
        // As Fnatic OP numbers them.
        for (key, led, usage) in [
            (0, 1, 0x29),
            (14, 93, 0x47),
            (29, 80, 0x2A),
            (31, 9, 0x14),
            (46, 10, 0x04),
            (58, 82, 0x28),
            (80, 36, 0x2C),
            (84, 60, 0xE6),
            (87, 83, 0xE4),
            (104, 86, 0x4F),
        ] {
            assert_eq!(key_of(led, Shape::Iso), Some(key));
            assert_eq!(usage_of_key(key), Some(usage), "key {key}");
            assert_eq!(key_with_usage(usage), Some(key));
        }
        let keys = |shape| {
            (0..=u8::MAX)
                .filter_map(|led| key_of(led, shape))
                .collect::<BTreeSet<u8>>()
        };
        assert_eq!((keys(Shape::Iso).len(), keys(Shape::Us).len()), (87, 86));
        assert_eq!(key_of(76, Shape::Us), Some(43));
        assert_eq!(key_of(11, Shape::Us), None);
        for none in [0, 72, 91, 92, 97, 103] {
            assert_eq!(key_of(none, Shape::Iso), None, "LED {none}");
        }
    }

    #[test]
    fn actions_are_written_and_read_back() {
        let copy = KeyAction::Macro(vec![
            Stroke {
                key: 75,
                down: true,
                after_ms: 0,
            },
            Stroke {
                key: 64,
                down: true,
                after_ms: 300,
            },
            Stroke {
                key: 64,
                down: false,
                after_ms: 20,
            },
            Stroke {
                key: 75,
                down: false,
                after_ms: 0,
            },
        ]);
        assert_eq!(copy.to_bytes()[..12], [4, 1, 0, 0, 0, 0, 0xCB, 0, 0, 0xC0, 0x2C, 1]);
        for action in [KeyAction::Own, KeyAction::Key(46), copy] {
            assert!(action.is_valid());
            assert_eq!(KeyAction::parse(&action.to_bytes()), Some(action));
        }
        assert_eq!(KeyAction::parse(&[8]), None, "a type Rigsapp does not set");
        assert_eq!(KeyAction::parse(&[]), None);
        assert!(!KeyAction::Key(28).is_valid() && !KeyAction::Macro(Vec::new()).is_valid());
    }
}
