//! A profile as the keyboard keeps it in its memory: what it goes back to when it is plugged
//! in. Five of them, 12 324 bytes each; no input or output here.
//!
//! A profile is only ever changed from what was read: the parts nobody documents (zones,
//! the keyboard's own lighting) and those Rigsapp does not set stay byte for byte.
//!
//! ```text
//!     0  schema (3)              1084  depth of each key: 70 press, 70 release
//!     4  name, 24 bytes          1306  second depth: 70 press, 70 release (FF: none)
//!    28  own lighting            1446  Rapid Trigger mode, 70
//!    40  keys lit with Fn, 32    1516  Rapid Trigger distance, 70
//!    76  the Fn key              1660  second actions, 70 × 5
//!    80  actions, 100 × 5        2010  screen, 640
//!   580  Fn actions, 100 × 5     2650  Rapid Tap: 10 × (key key mode 0 0), on
//!  1080  device schema (8)       2704  macros · 12304 GUID · 12320 CRC
//! ```

use std::fmt;
use std::ops::Range;

use super::bindings::{Action, Actions, Layer, MACRO};
use super::boards::{Board, Depths};
use super::keys::{ADJUSTABLE_SLOTS, ALL_SLOTS, at_slot};
use super::macros::{self, KeyMacro, KeyMacros, MacroError, ROOM};
use super::tuning::{self, DEFAULT_RAPID, KeyDepth, MAX_PAIRS, TapPair, Tuning};

/// How many profiles the keyboard keeps.
pub const PROFILES: u8 = 5;
pub const IMAGE_LEN: usize = 12_324;
/// The screen: 128 × 40, one bit per pixel.
pub const SCREEN_LEN: usize = 640;

/// The parts kept byte for byte, and shown as such: nobody documents what is in them.
pub const UNKNOWN_PARTS: [(&str, Range<usize>); 4] = [
    ("Lighting", 28..FN_LIT),
    ("Depth zones", 1224..SECOND),
    ("Protection", 1586..1660),
    ("GUID", 12_304..CRC),
];

const SCHEMA: u32 = 3;
const DEVICE_SCHEMA: u32 = 8;
const NAME: usize = 4;
const NAME_LEN: usize = 24;
/// How much of a profile holds its name.
pub(super) const NAME_END: usize = NAME + NAME_LEN;
const FN_LIT: usize = 40;
const FN_KEY: usize = 76;
/// What the keys do on the normal layer.
pub(super) const ACTIONS: Range<usize> = 80..580;
const AT_DEVICE_SCHEMA: usize = 1080;
const PRESS: usize = 1084;
const SECOND: usize = 1306;
const RAPID_MODE: usize = 1446;
const RAPID: usize = 1516;
const SCREEN: usize = 2010;
const TAP: usize = 2650;
const TAP_PAIR_LEN: usize = 5;
/// The macros: [`ROOM`] bytes.
const MACROS: usize = 2704;
const CRC: usize = 12_320;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    Length(usize),
    /// Another firmware writes its profiles another way: not touched.
    Schema(u32, u32),
    /// The profile is damaged, or was not read whole.
    Crc,
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(length) => write!(f, "a keyboard profile has {IMAGE_LEN} bytes, this one {length}"),
            Self::Schema(schema, device) => write!(
                f,
                "this keyboard writes its profiles in a format Rigsapp does not know ({schema}/{device})"
            ),
            Self::Crc => f.write_str("the profile is damaged (its checksum is wrong)"),
        }
    }
}

impl std::error::Error for ImageError {}

/// See the module's documentation. Always whole, its checksum right.
#[derive(Clone, PartialEq, Eq)]
pub struct ProfileImage(Vec<u8>);

impl fmt::Debug for ProfileImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ProfileImage({:?})", self.name())
    }
}

impl ProfileImage {
    pub fn new(bytes: Vec<u8>) -> Result<Self, ImageError> {
        if bytes.len() != IMAGE_LEN {
            return Err(ImageError::Length(bytes.len()));
        }
        let schemas = (word(&bytes, 0), word(&bytes, AT_DEVICE_SCHEMA));
        if schemas != (SCHEMA, DEVICE_SCHEMA) {
            return Err(ImageError::Schema(schemas.0, schemas.1));
        }
        if word(&bytes, CRC) != crc(&bytes[..CRC]) {
            return Err(ImageError::Crc);
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn name(&self) -> String {
        name_in(&self.0)
    }

    /// At most 23 ASCII characters are kept; the others become `?`.
    pub fn set_name(&mut self, name: &str) {
        let field = &mut self.0[NAME..NAME_END];
        field.fill(0);
        for (to, from) in field[..NAME_LEN - 1].iter_mut().zip(name.chars()) {
            *to = if from.is_ascii_graphic() || from == ' ' {
                from as u8
            } else {
                b'?'
            };
        }
        self.seal();
    }

    /// The key that opens the Fn layer.
    pub fn fn_key(&self) -> u8 {
        self.0[FN_KEY]
    }

    pub fn set_fn_key(&mut self, usage: u8) {
        self.0[FN_KEY..FN_KEY + 4].copy_from_slice(&[usage, 0, 0, 0]);
        self.seal();
    }

    /// `board`: the keyboard it comes from, whose switches read in their own way. One whose
    /// switches nobody documented gives nothing.
    pub fn tuning(&self, board: &Board) -> Tuning {
        let Depths::Wired(table) = board.depths else {
            return Tuning::default();
        };
        let keys = adjustable_slots()
            .map(|(slot, usage)| {
                let depth = |at: usize| tuning::depth(table, self.0[at + ADJUSTABLE_SLOTS + slot], self.0[at + slot]);
                let (rapid, shield) = KeyDepth::from_release_mode(self.0[RAPID_MODE + slot]);
                let key = KeyDepth {
                    press: depth(PRESS).unwrap_or(tuning::DEFAULT_DEPTH),
                    rapid: rapid.then(|| match self.0[RAPID + slot] {
                        0 => DEFAULT_RAPID,
                        tenths => tenths.min(tuning::MAX_DEPTH),
                    }),
                    shield,
                    second: depth(SECOND),
                };
                (usage, key)
            })
            .collect();
        let pairs = self.0[TAP..TAP + MAX_PAIRS * TAP_PAIR_LEN]
            .chunks_exact(TAP_PAIR_LEN)
            .filter(|pair| pair[0] != 0 && pair[1] != 0)
            .map(|pair| TapPair {
                first: pair[0],
                second: pair[1],
                mode: pair[2] & 0x7F,
                both: pair[2] & 0x80 != 0,
            })
            .collect();
        Tuning {
            keys,
            tap: self.0[TAP + MAX_PAIRS * TAP_PAIR_LEN] != 0,
            pairs,
        }
    }

    /// Only what differs is written: thresholds another program chose, which are none of
    /// Rigsapp's depths, stay as they are on the keys the user left alone.
    /// Nothing on a keyboard whose switches nobody documented.
    pub fn set_tuning(&mut self, board: &Board, tuning: &Tuning) {
        let Depths::Wired(table) = board.depths else {
            return;
        };
        let before = self.tuning(board);
        for (slot, usage) in adjustable_slots() {
            let (old, new) = (before.key(usage), tuning.key(usage));
            for (at, old, new) in [
                (PRESS, Some(old.press), Some(new.press)),
                (SECOND, old.second, new.second),
            ] {
                if old != new {
                    let (release, press) = tuning::sensor(table, new);
                    self.0[at + slot] = press;
                    self.0[at + ADJUSTABLE_SLOTS + slot] = release;
                }
            }
            if (old.rapid, old.shield) != (new.rapid, new.shield) {
                self.0[RAPID_MODE + slot] = new.release_mode();
                self.0[RAPID + slot] = new.rapid.unwrap_or(DEFAULT_RAPID);
            }
        }
        if (before.tap, &before.pairs) != (tuning.tap, &tuning.pairs) {
            let pairs = &mut self.0[TAP..TAP + MAX_PAIRS * TAP_PAIR_LEN];
            pairs.fill(0);
            for (to, pair) in pairs.chunks_exact_mut(TAP_PAIR_LEN).zip(&tuning.pairs) {
                to.copy_from_slice(&[pair.first, pair.second, pair.flags(), 0, 0]);
            }
            self.0[TAP + MAX_PAIRS * TAP_PAIR_LEN] = u8::from(tuning.tap);
        }
        self.seal();
    }

    pub fn actions(&self, layer: Layer) -> Actions {
        layer_slots(layer)
            .map(|(at, usage)| {
                let mut bytes = [0; 5];
                bytes.copy_from_slice(&self.0[at..at + 5]);
                (usage, Action::from_bytes(bytes, usage, layer))
            })
            .collect()
    }

    /// The keys `actions` leaves out stay as they are.
    pub fn set_actions(&mut self, layer: Layer, actions: &Actions) {
        for (at, usage) in layer_slots(layer) {
            if let Some(action) = actions.get(&usage) {
                self.0[at..at + 5].copy_from_slice(&action.to_bytes(usage, layer));
                if layer == Layer::Fn {
                    // The keys that do something with Fn are those lit while it is held.
                    let (byte, bit) = (FN_LIT + usize::from(usage / 8), 1 << (usage % 8));
                    if *action == Action::Own {
                        self.0[byte] &= !bit;
                    } else {
                        self.0[byte] |= bit;
                    }
                }
            }
        }
        self.seal();
    }

    /// The keys that play a macro of this profile; `None`: it holds some written another way.
    pub fn macros(&self) -> Option<KeyMacros> {
        let all = macros::read_all(&self.0[MACROS..MACROS + ROOM])?;
        self.macro_keys()
            .map(|(_, usage, start)| Some((usage, all.get(&start)?.clone())))
            .collect()
    }

    /// The keys of the normal layer that play a macro: where their action is, and the word it
    /// starts at.
    fn macro_keys(&self) -> impl Iterator<Item = (usize, u8, u16)> {
        layer_slots(Layer::Normal).filter_map(|(at, usage)| Some((at, usage, macro_start(&self.0[at..at + 5])?)))
    }

    /// These keys play these macros, on the normal layer. The other keys keep what they do,
    /// their macro included; a macro no key plays any more goes. With an error, nothing changed.
    pub fn set_macros(&mut self, new: &KeyMacros) -> Result<(), MacroError> {
        let Some(old) = macros::read_all(&self.0[MACROS..MACROS + ROOM]) else {
            return if new.is_empty() {
                Ok(())
            } else {
                Err(MacroError::Unknown)
            };
        };
        let elsewhere = [Layer::Fn, Layer::Second]
            .into_iter()
            .flat_map(layer_slots)
            .any(|(at, _)| self.0[at] == MACRO);
        let kept: Vec<(usize, u16)> = self
            .macro_keys()
            .filter(|(_, usage, _)| !new.contains_key(usage))
            .map(|(at, _, start)| (at, start))
            .collect();
        if elsewhere || kept.iter().any(|(_, start)| !old.contains_key(start)) {
            return if new.is_empty() {
                Ok(())
            } else {
                Err(MacroError::Unknown)
            };
        }
        let mut placed: Vec<(Vec<usize>, &KeyMacro)> = old
            .iter()
            .map(|(start, one)| {
                (
                    kept.iter().filter(|(_, of)| of == start).map(|&(at, _)| at).collect(),
                    one,
                )
            })
            .collect();
        placed.extend(layer_slots(Layer::Normal).filter_map(|(at, usage)| Some((vec![at], new.get(&usage)?))));
        placed.retain(|(keys, _)| !keys.is_empty());
        let (bytes, starts) = macros::write_all(placed.iter().map(|&(_, one)| one))?;
        for ((keys, _), start) in placed.iter().zip(starts) {
            let [low, high] = start.to_le_bytes();
            for &at in keys {
                self.0[at..at + 5].copy_from_slice(&[MACRO, 0, 0, low, high]);
            }
        }
        self.0[MACROS..MACROS + ROOM].copy_from_slice(&bytes);
        self.seal();
        Ok(())
    }

    /// The picture of its screen, in columns whatever the order of `board`.
    pub fn screen(&self, board: &Board) -> [u8; SCREEN_LEN] {
        let mut screen = [0; SCREEN_LEN];
        screen.copy_from_slice(&self.0[SCREEN..SCREEN + SCREEN_LEN]);
        board.in_columns(&screen)
    }

    pub fn set_screen(&mut self, board: &Board, screen: &[u8; SCREEN_LEN]) {
        self.0[SCREEN..SCREEN + SCREEN_LEN].copy_from_slice(&board.arranged(screen));
        self.seal();
    }

    fn seal(&mut self) {
        let crc = crc(&self.0[..CRC]);
        self.0[CRC..].copy_from_slice(&crc.to_le_bytes());
    }

    /// Any bytes, given the right checksum: the simulated keyboard's RAM.
    #[cfg(any(test, feature = "fake"))]
    pub(crate) fn sealed(bytes: Vec<u8>) -> Self {
        let mut image = Self(bytes);
        image.seal();
        image
    }

    /// A made-up factory profile, for the simulated keyboard and the tests.
    #[cfg(any(test, feature = "fake"))]
    pub fn factory(number: u8) -> Self {
        let mut image = Self(vec![0; IMAGE_LEN]);
        image.0[0] = SCHEMA as u8;
        image.0[AT_DEVICE_SCHEMA] = DEVICE_SCHEMA as u8;
        image.0[SECOND..SECOND + 2 * ADJUSTABLE_SLOTS].fill(0xFF);
        image.0[RAPID..RAPID + ADJUSTABLE_SLOTS].fill(DEFAULT_RAPID);
        let (release, press) = tuning::sensor(&tuning::SENSOR, Some(tuning::DEFAULT_DEPTH));
        image.0[PRESS..PRESS + ADJUSTABLE_SLOTS].fill(press);
        image.0[PRESS + ADJUSTABLE_SLOTS..PRESS + 2 * ADJUSTABLE_SLOTS].fill(release);
        // Something in a part nobody documents: it must survive every change.
        image.0[1590..1596].copy_from_slice(b"shield");
        for layer in Layer::ALL {
            let own = layer
                .keys(&super::boards::TKL_GEN3)
                .into_iter()
                .map(|key| (key, Action::Own))
                .collect();
            image.set_actions(layer, &own);
        }
        let shortcuts: [(u8, [u8; 4]); 9] = [
            (0x42, [1, 0, 0, 0]),
            (0x43, [2, 1, 0, 0]),
            (0x44, [3, 1, 0, 0]),
            (0x45, [4, 1, 0, 0]),
            (0xE3, [5, 0, 0, 0]),
            (0x12, [6, 0, 0, 0]),
            (0x0C, [7, 0, 0, 0]),
            (0x17, [8, 0, 0, 0]),
            (0x14, [10, 0, 0, 0]),
        ];
        let shortcuts = shortcuts.map(|(key, codes)| (key, Action::Keyboard(codes)));
        image.set_actions(Layer::Fn, &shortcuts.into_iter().collect());
        image.set_fn_key(0xF0);
        image.set_name(&format!("Config {number}"));
        image
    }
}

/// Where the macro this action plays starts, if it is one, as documented.
fn macro_start(action: &[u8]) -> Option<u16> {
    match *action {
        [MACRO, 0, 0, low, high] => Some(u16::from_le_bytes([low, high])),
        _ => None,
    }
}

/// The keys that play a macro, in a part of a profile that starts at [`ACTIONS`].
pub(super) fn macro_keys_in(actions: &[u8]) -> Vec<u8> {
    layer_slots(Layer::Normal)
        .filter_map(|(at, usage)| {
            let at = at - ACTIONS.start;
            macro_start(actions.get(at..at + 5)?).map(|_| usage)
        })
        .collect()
}

/// The name in the first [`NAME_END`] bytes of a profile, or more.
pub(super) fn name_in(bytes: &[u8]) -> String {
    bytes[NAME..NAME_END]
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| {
            if byte.is_ascii_graphic() || byte == b' ' {
                char::from(byte)
            } else {
                '?'
            }
        })
        .collect()
}

/// Where each adjustable key is in the lists of the profile.
fn adjustable_slots() -> impl Iterator<Item = (usize, u8)> {
    (0..ADJUSTABLE_SLOTS).filter_map(|slot| Some((slot, at_slot(slot)?)))
}

/// The offset of each key's action on `layer`.
fn layer_slots(layer: Layer) -> impl Iterator<Item = (usize, u8)> {
    let (start, slots) = match layer {
        Layer::Normal => (ACTIONS.start, ALL_SLOTS),
        Layer::Fn => (580, ALL_SLOTS),
        Layer::Second => (1660, ADJUSTABLE_SLOTS),
    };
    (0..slots).filter_map(move |slot| Some((start + 5 * slot, at_slot(slot)?)))
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The CRC-32 of the keyboard's chip: polynomial 0x04C11DB7, from all ones, not reflected, over
/// little-endian words.
fn crc(bytes: &[u8]) -> u32 {
    bytes.chunks_exact(4).fold(u32::MAX, |crc, chunk| {
        (0..32).fold(crc ^ word(chunk, 0), |crc, _| {
            (crc << 1) ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::boards::TKL_GEN3;
    use super::super::macros::{DEFAULT_PAUSE, Event, Repeat};
    use super::*;

    #[test]
    fn the_checksum_is_the_chip_s() {
        // The value ST documents for one word, 0x12345678.
        assert_eq!(crc(&0x1234_5678_u32.to_le_bytes()), 0xDF8A_8A2B);
    }

    #[test]
    fn what_is_set_is_read_and_the_rest_stays() {
        let factory = ProfileImage::factory(1);
        let mut image = factory.clone();
        let mut tuning = image.tuning(&TKL_GEN3);
        assert_eq!((tuning.keys.len(), tuning.key(0x04)), (68, KeyDepth::default()));
        assert!(!tuning.tap && tuning.pairs.is_empty());
        tuning.keys.insert(
            0x1A,
            KeyDepth {
                press: 4,
                rapid: Some(1),
                shield: true,
                second: Some(35),
            },
        );
        tuning.keys.insert(
            0x15,
            KeyDepth {
                shield: true,
                ..KeyDepth::default()
            },
        );
        tuning.tap = true;
        tuning.pairs.push(TapPair {
            first: 0x04,
            second: 0x07,
            mode: 1,
            both: true,
        });
        image.set_tuning(&TKL_GEN3, &tuning);
        assert_eq!(image.tuning(&TKL_GEN3), tuning);

        image.set_actions(Layer::Normal, &[(0x39, Action::Keys([0xE0, 0, 0, 0]))].into());
        assert_eq!(image.actions(Layer::Normal)[&0x39], Action::Keys([0xE0, 0, 0, 0]));
        assert_eq!(image.actions(Layer::Normal)[&0x04], Action::Own);
        image.set_actions(Layer::Fn, &[(0x04, Action::Media(0xCD))].into());
        assert_eq!(image.actions(Layer::Fn)[&0x45], Action::Keyboard([4, 1, 0, 0]));
        image.set_name("Jeu é");
        assert_eq!(image.name(), "Jeu ?");
        image.set_screen(&TKL_GEN3, &[0x55; SCREEN_LEN]);
        assert_eq!(image.screen(&TKL_GEN3), [0x55; SCREEN_LEN]);
        // Still whole.
        assert_eq!(ProfileImage::new(image.0.clone()).unwrap(), image);

        // Everything put back: the same bytes as at first.
        image.set_tuning(&TKL_GEN3, &factory.tuning(&TKL_GEN3));
        image.set_actions(Layer::Normal, &factory.actions(Layer::Normal));
        image.set_actions(Layer::Fn, &factory.actions(Layer::Fn));
        image.set_name("Config 1");
        image.set_screen(&TKL_GEN3, &factory.screen(&TKL_GEN3));
        assert_eq!(image.0, factory.0);
    }

    fn typing(usage: u8, steps: usize) -> KeyMacro {
        KeyMacro {
            repeat: Repeat::Once,
            pause: DEFAULT_PAUSE,
            events: vec![Event::Key { usage, down: true }, Event::Key { usage, down: false }]
                .into_iter()
                .cycle()
                .take(steps)
                .collect(),
        }
    }

    #[test]
    fn a_key_plays_a_macro_of_the_profile() {
        const O: u8 = 0x12;
        const P: u8 = 0x13;
        let factory = ProfileImage::factory(1);
        assert_eq!(factory.macros(), Some(KeyMacros::new()));
        let mut image = factory.clone();
        // As in the documentation: 18 steps, then the second macro at word 20.
        let both: KeyMacros = [(O, typing(0x04, 18)), (P, typing(0x05, 2))].into();
        image.set_macros(&both).unwrap();
        assert_eq!(image.macros().unwrap(), both);
        let actions = image.actions(Layer::Normal);
        assert_eq!(
            [actions[&O], actions[&P]].map(|action| match action {
                Action::Other(MACRO, [0, 0, low, high]) => u16::from_le_bytes([low, high]),
                other => panic!("{other:?}"),
            }),
            [0, 20]
        );
        assert_eq!(ProfileImage::new(image.0.clone()).unwrap(), image);

        // One key does something else: the other's macro moves to the beginning, and stays.
        let mut fewer = image.clone();
        fewer.set_actions(Layer::Normal, &[(O, Action::Own)].into());
        fewer.set_macros(&KeyMacros::new()).unwrap();
        assert_eq!(fewer.macros().unwrap(), [(P, typing(0x05, 2))].into());
        assert_eq!(fewer.actions(Layer::Normal)[&P], Action::Other(MACRO, [0; 4]));
        // And the last one: the profile is as at first.
        fewer.set_actions(Layer::Normal, &[(P, Action::Own)].into());
        fewer.set_macros(&KeyMacros::new()).unwrap();
        assert_eq!(fewer, factory);
        // Another one added beside.
        image.set_macros(&[(0x04, typing(0x06, 4))].into()).unwrap();
        assert_eq!(image.macros().unwrap().len(), 3);
    }

    #[test]
    fn macros_written_another_way_are_left_alone() {
        let one: KeyMacros = [(0x12, typing(0x04, 2))].into();
        let mut odd = ProfileImage::factory(1);
        odd.0[MACROS] = 0x55;
        odd.seal();
        // Known macros, but a key with Fn plays one: never seen.
        let mut with_fn = ProfileImage::factory(1);
        with_fn.set_macros(&one).unwrap();
        with_fn.set_actions(Layer::Fn, &[(0x05, Action::Other(MACRO, [0; 4]))].into());
        // A key whose macro is not there.
        let mut lost = ProfileImage::factory(1);
        lost.set_actions(Layer::Normal, &[(0x05, Action::Other(MACRO, [0, 0, 9, 0]))].into());
        for image in [odd, with_fn, lost] {
            let mut after = image.clone();
            assert_eq!(after.set_macros(&one), Err(MacroError::Unknown));
            assert_eq!(after.set_macros(&KeyMacros::new()), Ok(()));
            assert_eq!(after, image);
        }
    }

    #[test]
    fn a_damaged_or_foreign_profile_is_refused() {
        let good = ProfileImage::factory(2).0;
        assert_eq!(
            ProfileImage::new(good[1..].to_vec()),
            Err(ImageError::Length(IMAGE_LEN - 1))
        );
        let mut damaged = good.clone();
        damaged[3000] ^= 1;
        assert_eq!(ProfileImage::new(damaged), Err(ImageError::Crc));
        let mut newer = good;
        newer[0] = 4;
        assert_eq!(ProfileImage::new(newer), Err(ImageError::Schema(4, 8)));
    }
}
