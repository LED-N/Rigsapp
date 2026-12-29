//! The macros of a profile: played by the keyboard itself, Rigsapp closed or not. No input or
//! output here.
//!
//! They stand one after the other in their part of the profile, zeros after the last one:
//!
//! ```text
//! 77 mode count:2 01 times wait:2   then `count` steps of 4 bytes:
//!     02 usage 01 down              a key (HID usage), 1 pressed, 0 released
//!     00 button 00 down             a mouse button
//!     04 00 ms:2                    a pause
//! ```
//!
//! A key plays one when its action on the normal layer is `71 00 00 start:2`, `start` counted
//! in words of 4 bytes from the beginning of that part. The keyboard takes no macro in its RAM:
//! only a profile holds them.
//!
//! Facts from the captures of SteelSeries GG described by gglinux (`docs/PROTOCOLS.md`,
//! GPL-3.0: documentation only). What they do not show is not written: a macro on the Fn layer
//! or on a deeper press, another mouse button than the left one, media keys, the wheel. A part
//! that holds anything else is never rewritten.

use std::collections::BTreeMap;
use std::fmt;

/// Bytes of a profile's macros, all together.
pub const ROOM: usize = 9_600;
/// What GG writes between two plays when the user chose nothing.
pub const DEFAULT_PAUSE: u16 = 15;
/// The only mouse button seen in a macro: the left one.
pub const LEFT_BUTTON: u8 = 1;

const TAG: u8 = 0x77;
const HEADER: usize = 8;
const STEP: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Once,
    /// This many times per press.
    Times(u8),
    /// Again and again while the key is held.
    WhileHeld,
    /// Again and again until the key is pressed a second time.
    UntilPressedAgain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Key { usage: u8, down: bool },
    Button { button: u8, down: bool },
    Wait { ms: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyMacro {
    pub repeat: Repeat,
    /// Between two plays, in ms.
    pub pause: u16,
    pub events: Vec<Event>,
}

/// The macros of a profile, by the HID usage of the key that plays them.
pub type KeyMacros = BTreeMap<u8, KeyMacro>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroError {
    /// This profile holds macros written another way: they are left alone.
    Unknown,
    /// They do not all fit.
    Room,
}

impl fmt::Display for MacroError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unknown => "this profile holds macros Rigsapp cannot read: choose another one",
            Self::Room => "the macros do not all fit in this profile",
        })
    }
}

impl std::error::Error for MacroError {}

impl KeyMacro {
    /// The bytes it takes of [`ROOM`].
    pub fn size(&self) -> usize {
        HEADER + STEP * self.events.len()
    }

    fn write(&self, bytes: &mut Vec<u8>) {
        let (mode, times) = match self.repeat {
            Repeat::Once => (1, 1),
            Repeat::Times(times) => (2, times),
            Repeat::WhileHeld => (3, 1),
            Repeat::UntilPressedAgain => (4, 1),
        };
        // `ROOM` holds fewer steps than a `u16` counts.
        let [count_low, count_high] = (self.events.len() as u16).to_le_bytes();
        let [pause_low, pause_high] = self.pause.to_le_bytes();
        bytes.extend([TAG, mode, count_low, count_high, 1, times, pause_low, pause_high]);
        for event in &self.events {
            bytes.extend(match *event {
                Event::Key { usage, down } => [2, usage, 1, u8::from(down)],
                Event::Button { button, down } => [0, button, 0, u8::from(down)],
                Event::Wait { ms } => {
                    let [low, high] = ms.to_le_bytes();
                    [4, 0, low, high]
                }
            });
        }
    }

    /// The macro at the beginning of `bytes`; `None`: something else.
    fn read(bytes: &[u8]) -> Option<Self> {
        let [
            TAG,
            mode,
            count_low,
            count_high,
            1,
            times,
            pause_low,
            pause_high,
            steps @ ..,
        ] = bytes
        else {
            return None;
        };
        let repeat = match (mode, times) {
            (1, 1) => Repeat::Once,
            (2, 1..=u8::MAX) => Repeat::Times(*times),
            (3, 1) => Repeat::WhileHeld,
            (4, 1) => Repeat::UntilPressedAgain,
            _ => return None,
        };
        let count = usize::from(u16::from_le_bytes([*count_low, *count_high]));
        let events = steps
            .get(..STEP * count)?
            .chunks_exact(STEP)
            .map(|step| match *step {
                [2, usage, 1, down @ (0 | 1)] => Some(Event::Key { usage, down: down == 1 }),
                [0, button, 0, down @ (0 | 1)] if button != 0 => Some(Event::Button {
                    button,
                    down: down == 1,
                }),
                [4, 0, low, high] => Some(Event::Wait {
                    ms: u16::from_le_bytes([low, high]),
                }),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        (!events.is_empty()).then_some(Self {
            repeat,
            pause: u16::from_le_bytes([*pause_low, *pause_high]),
            events,
        })
    }
}

/// Every macro of `room`, by the word it starts at; `None`: it holds something else.
pub(super) fn read_all(room: &[u8]) -> Option<BTreeMap<u16, KeyMacro>> {
    let mut macros = BTreeMap::new();
    let mut at = 0;
    while room[at..].iter().any(|&byte| byte != 0) {
        let read = KeyMacro::read(&room[at..])?;
        let start = u16::try_from(at / STEP).ok()?;
        at += read.size();
        macros.insert(start, read);
    }
    Some(macros)
}

/// `macros` one after the other, and the word each starts at.
pub(super) fn write_all<'a>(macros: impl IntoIterator<Item = &'a KeyMacro>) -> Result<(Vec<u8>, Vec<u16>), MacroError> {
    let mut bytes = Vec::with_capacity(ROOM);
    let mut starts = Vec::new();
    for one in macros {
        starts.push(u16::try_from(bytes.len() / STEP).map_err(|_| MacroError::Room)?);
        if bytes.len() + one.size() > ROOM {
            return Err(MacroError::Room);
        }
        one.write(&mut bytes);
    }
    bytes.resize(ROOM, 0);
    Ok((bytes, starts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(usage: u8, ms: u16) -> [Event; 3] {
        [
            Event::Key { usage, down: true },
            Event::Wait { ms },
            Event::Key { usage, down: false },
        ]
    }

    fn sample(repeat: Repeat, pause: u16) -> KeyMacro {
        KeyMacro {
            repeat,
            pause,
            events: tap(0x04, 313).to_vec(),
        }
    }

    #[test]
    fn is_written_as_documented() {
        let mut held = sample(Repeat::WhileHeld, DEFAULT_PAUSE);
        held.events = vec![
            Event::Button {
                button: LEFT_BUTTON,
                down: true,
            },
            Event::Button {
                button: LEFT_BUTTON,
                down: false,
            },
        ];
        let several = [
            sample(Repeat::Once, DEFAULT_PAUSE),
            sample(Repeat::Times(3), 100),
            held,
            sample(Repeat::UntilPressedAgain, 200),
        ];
        let (bytes, starts) = write_all(&several).unwrap();
        assert_eq!(starts, [0, 5, 10, 14]);
        #[rustfmt::skip]
        let expected = [
            0x77, 1, 3, 0, 1, 1, 15, 0,   2, 4, 1, 1,  4, 0, 0x39, 1,  2, 4, 1, 0,
            0x77, 2, 3, 0, 1, 3, 100, 0,  2, 4, 1, 1,  4, 0, 0x39, 1,  2, 4, 1, 0,
            0x77, 3, 2, 0, 1, 1, 15, 0,   0, 1, 0, 1,  0, 1, 0, 0,
            0x77, 4, 3, 0, 1, 1, 200, 0,  2, 4, 1, 1,  4, 0, 0x39, 1,  2, 4, 1, 0,
        ];
        assert_eq!(bytes[..expected.len()], expected);
        assert_eq!(bytes.len(), ROOM);
        assert!(read_all(&bytes).unwrap().into_values().eq(several));
    }

    #[test]
    fn what_was_never_seen_is_not_read() {
        let (good, _) = write_all(&[sample(Repeat::Once, DEFAULT_PAUSE)]).unwrap();
        for (at, byte) in [
            (0, 0x78),
            (1, 5),
            (2, 0),
            (4, 2),
            (5, 2),
            (8, 3),
            (10, 0),
            (11, 2),
            (40, 1),
        ] {
            let mut odd = good.clone();
            odd[at] = byte;
            assert_eq!(read_all(&odd), None, "byte {at}");
        }
        assert_eq!(read_all(&[0; ROOM]), Some(BTreeMap::new()));
    }

    #[test]
    fn they_all_fit_or_none_is_written() {
        let long = KeyMacro {
            repeat: Repeat::Once,
            pause: DEFAULT_PAUSE,
            events: vec![Event::Wait { ms: 1 }; (ROOM - HEADER) / STEP],
        };
        let (bytes, _) = write_all([&long]).unwrap();
        assert_eq!(read_all(&bytes).unwrap()[&0], long);
        assert_eq!(write_all([&long, &long]), Err(MacroError::Room));
    }
}
