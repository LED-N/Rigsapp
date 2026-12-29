//! The keys of a Razer keyboard: their numbers, where they are lit, how deep they act.
//!
//! Rigsapp names a key as it does on the other keyboards it drives, by Logitech's number
//! (`rigsapp_ipc::key_usage`): its HID usage less 3, the modifiers from 104. The lights that are
//! no key have numbers of their own, which no Logitech keyboard uses.

use super::{Answer, KEPT, Razer, WORKING, word_at};
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

pub const LOGO_LIGHT: u8 = 210;
pub const WHEEL_LIGHT: u8 = 211;
/// The keys M1 to M6.
pub const MACRO_LIGHTS: u8 = 190;
pub const DIAL_LIGHT: u8 = 196;
pub const LEFT_BAR: u8 = 200;
pub const RIGHT_BAR: u8 = 201;
pub const WRIST_REST: u8 = 202;
/// Lights without a name, or the keys of a keypad, up to 239.
pub const FIRST_PLAIN_LIGHT: u8 = 220;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Full,
    /// Without the numeric keypad.
    Tenkeyless,
    /// Without the column of three either (75 %).
    Compact,
    /// Letters and digits only (60 %).
    Mini,
}

/// `(Razer's number, HID usage)`; the letters and digits follow each other in rows.
#[rustfmt::skip]
const KEYS: &[(u8, u8)] = &[
    (1, 0x35), (2, 0x1E), (3, 0x1F), (4, 0x20), (5, 0x21), (6, 0x22), (7, 0x23), (8, 0x24), (9, 0x25), (10, 0x26),
    (11, 0x27), (12, 0x2D), (13, 0x2E), (15, 0x2A), (16, 0x2B),
    (17, 0x14), (18, 0x1A), (19, 0x08), (20, 0x15), (21, 0x17), (22, 0x1C), (23, 0x18), (24, 0x0C), (25, 0x12),
    (26, 0x13), (27, 0x2F), (28, 0x30), (29, 0x31), (30, 0x39),
    (31, 0x04), (32, 0x16), (33, 0x07), (34, 0x09), (35, 0x0A), (36, 0x0B), (37, 0x0D), (38, 0x0E), (39, 0x0F),
    (40, 0x33), (41, 0x34), (42, 0x32), (43, 0x28), (44, 0xE1), (45, 0x64),
    (46, 0x1D), (47, 0x1B), (48, 0x06), (49, 0x19), (50, 0x05), (51, 0x11), (52, 0x10), (53, 0x36), (54, 0x37),
    (55, 0x38), (57, 0xE5), (58, 0xE0), (59, 0xE7), (60, 0xE2), (61, 0x2C), (62, 0xE6), (64, 0xE4),
    (75, 0x49), (76, 0x4C), (79, 0x50), (80, 0x4A), (81, 0x4D), (83, 0x52), (84, 0x51), (85, 0x4B), (86, 0x4E),
    (89, 0x4F),
    (90, 0x53), (91, 0x5F), (92, 0x5C), (93, 0x59), (95, 0x54), (96, 0x60), (97, 0x5D), (98, 0x5A), (99, 0x62),
    (100, 0x55), (101, 0x61), (102, 0x5E), (103, 0x5B), (104, 0x63), (105, 0x56), (106, 0x57), (108, 0x58),
    (110, 0x29), (112, 0x3A), (113, 0x3B), (114, 0x3C), (115, 0x3D), (116, 0x3E), (117, 0x3F), (118, 0x40),
    (119, 0x41), (120, 0x42), (121, 0x43), (122, 0x44), (123, 0x45), (124, 0x46), (125, 0x47), (126, 0x48),
    (127, 0xE3), (129, 0x65),
];

/// Where a plain full-size keyboard has its lights: `(row, first column, HID usages)`.
#[rustfmt::skip]
const PLACES: &[(u8, u8, &[u8])] = &[
    (0, 1, &[0x29]),
    (0, 3, &[0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48]),
    (1, 1, &[0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x49, 0x4A, 0x4B,
             0x53, 0x54, 0x55, 0x56]),
    (2, 1, &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0x4C, 0x4D, 0x4E,
             0x5F, 0x60, 0x61, 0x57]),
    (3, 1, &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x32, 0x28]),
    (3, 18, &[0x5C, 0x5D, 0x5E]),
    (4, 1, &[0xE1, 0x64, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5]),
    (4, 16, &[0x52]),
    (4, 18, &[0x59, 0x5A, 0x5B, 0x58]),
    (5, 1, &[0xE0, 0xE3, 0xE2]),
    (5, 7, &[0x2C]),
    (5, 11, &[0xE6]),
    (5, 13, &[0x65, 0xE4, 0x50, 0x51, 0x4F]),
    (5, 19, &[0x62, 0x63]),
];

/// The number Rigsapp gives the key of this HID usage.
pub fn number_of(usage: u8) -> u8 {
    if usage >= 0xE0 { usage - 0x78 } else { usage - 3 }
}

/// The number of a key on an IBM keyboard, which several makers use besides Razer.
pub(crate) fn ibm_number(usage: u8) -> Option<u8> {
    KEYS.iter()
        .find(|(_, known)| *known == usage)
        .map(|(number, _)| *number)
}

/// Where a key is on a plain full-size keyboard: `(row, column)`.
pub(crate) fn place_of(usage: u8) -> Option<(u8, u8)> {
    PLACES.iter().find_map(|&(row, first, usages)| {
        let column = usages.iter().position(|known| *known == usage)?;
        Some((row, first + u8::try_from(column).ok()?))
    })
}

impl Layout {
    fn has(self, usage: u8) -> bool {
        let numpad = matches!(usage, 0x53..=0x63);
        let editing = matches!(usage, 0x46..=0x4E);
        match self {
            Self::Full => true,
            Self::Tenkeyless => !numpad,
            // Which of these it keeps depends on the model: those of the arrows' side.
            Self::Compact => !numpad && !matches!(usage, 0x46..=0x48),
            Self::Mini => !numpad && !editing && !matches!(usage, 0x3A..=0x45 | 0x4F..=0x52 | 0x35),
        }
    }

    /// `(Rigsapp's number, Razer's)` of each key.
    pub fn keys(self) -> impl Iterator<Item = (u8, u8)> {
        KEYS.iter()
            .filter(move |(_, usage)| self.has(*usage))
            .map(|&(razer, usage)| (number_of(usage), razer))
    }

    /// Razer's number of a key.
    pub fn razer(self, number: u8) -> Option<u8> {
        self.keys().find(|&(known, _)| known == number).map(|(_, razer)| razer)
    }

    /// `(Rigsapp's number, row, column)` of the light under each key.
    pub(super) fn lit(self) -> impl Iterator<Item = (u8, u8, u8)> {
        PLACES.iter().flat_map(move |&(row, first, usages)| {
            (first..)
                .zip(usages)
                .filter(move |(_, usage)| self.has(**usage))
                .map(move |(column, &usage)| (number_of(usage), row, column))
        })
    }
}

/// How deep a key acts, in tenths of a millimetre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyDepth {
    /// Rigsapp's number.
    pub key: u8,
    pub press: u8,
    /// Rapid trigger: how little it takes to let it go and press it again; 0: off.
    pub rapid: u8,
}

/// A tenth of a millimetre, as the keyboard counts.
const TENTH: u16 = 1638;
/// The least a key comes back up before it is let go.
const LEAST_RELEASE: u16 = 256;
/// How many keys one request takes.
const DEPTHS: usize = 15;
const RAPIDS: usize = 13;
const GET_DEPTH: u8 = 0x99;
const GET_RAPID: u8 = 0x9A;
/// Rapid trigger is no coarser than this.
pub const MAX_RAPID: u8 = 10;

fn tenths(value: u16) -> u8 {
    u8::try_from((value + TENTH / 2) / TENTH).unwrap_or(u8::MAX)
}

/// The entries of `size` bytes that follow the two first bytes of an answer, by Razer's number.
fn entries(answer: &Answer, size: usize) -> impl Iterator<Item = (u8, usize)> {
    (2..answer.len() - size).step_by(size).map(|at| (answer[at], at))
}

impl<T: Transport> Razer<T> {
    /// How deep each key acts now; empty: its keys are not analog, or it does not say.
    pub fn depths(&mut self) -> Result<Vec<KeyDepth>, Error> {
        self.depths_in(WORKING)
    }

    /// How deep each acts when no program changed it.
    pub fn own_depths(&mut self) -> Result<Vec<KeyDepth>, Error> {
        self.depths_in(KEPT)
    }

    fn depths_in(&mut self, profile: u8) -> Result<Vec<KeyDepth>, Error> {
        let model = self.model;
        let Some(layout) = model.layout.filter(|_| model.travel > 0) else {
            return Ok(Vec::new());
        };
        let keys: Vec<(u8, u8)> = layout.keys().collect();
        let mut depths = Vec::with_capacity(keys.len());
        for some in keys.chunks(DEPTHS) {
            let mut args = vec![0, profile];
            args.extend(some.iter().map(|&(_, razer)| razer));
            let Some(answer) = self.ask(0x02, GET_DEPTH, 0x50, &args)? else {
                return Ok(Vec::new());
            };
            for &(key, razer) in some {
                // A key this layout lacks (the ISO ones) is not answered.
                let found = entries(&answer, 5).find(|&(known, _)| known == razer);
                let press = found.map_or(0, |(_, at)| tenths(word_at(&answer, at + 3)));
                if press > 0 {
                    depths.push(KeyDepth { key, press, rapid: 0 });
                }
            }
        }
        for some in depths.chunks_mut(RAPIDS) {
            let numbers: Vec<u8> = some.iter().filter_map(|depth| layout.razer(depth.key)).collect();
            let args = [&[0, profile], numbers.as_slice()].concat();
            let Some(answer) = self.ask(0x02, GET_RAPID, 0x50, &args)? else {
                break;
            };
            for depth in some {
                let razer = layout.razer(depth.key);
                let found = entries(&answer, 6).find(|&(known, _)| Some(known) == razer);
                if let Some((_, at)) = found.filter(|&(_, at)| answer[at + 1] != 0) {
                    depth.rapid = tenths(word_at(&answer, at + 2)).max(1);
                }
            }
        }
        Ok(depths)
    }

    /// Sets how deep these keys act, and returns all of them as the keyboard now gives them.
    pub fn set_depths(&mut self, wanted: &[KeyDepth]) -> Result<Vec<KeyDepth>, Error> {
        let model = self.model;
        let layout = model
            .layout
            .filter(|_| model.travel > 0)
            .ok_or_else(|| Error::Refused("the keys of this keyboard have one depth".to_owned()))?;
        let mut keys = Vec::with_capacity(wanted.len());
        for depth in wanted {
            let razer = layout
                .razer(depth.key)
                .ok_or_else(|| Error::Refused(format!("this keyboard has no key {}", depth.key)))?;
            if !(1..=model.travel).contains(&depth.press) || depth.rapid > MAX_RAPID {
                return Err(Error::Refused(format!(
                    "a key acts from 0.1 to {}.{} mm, rapid trigger up to 1 mm",
                    model.travel / 10,
                    model.travel % 10
                )));
            }
            keys.push((razer, *depth));
        }
        for some in keys.chunks(DEPTHS) {
            let mut args = vec![0, WORKING];
            for (razer, depth) in some {
                let press = u16::from(depth.press) * TENTH;
                let release = press.saturating_sub(TENTH).max(LEAST_RELEASE);
                args.push(*razer);
                args.extend(release.to_be_bytes());
                args.extend(press.to_be_bytes());
            }
            self.tell_exactly(0x02, 0x19, &args)?;
        }
        for some in keys.chunks(RAPIDS) {
            let mut args = vec![0, WORKING];
            for (razer, depth) in some {
                // Off, 0 leaves the values it had.
                let rapid = (u16::from(depth.rapid) * TENTH).to_be_bytes();
                args.extend([*razer, u8::from(depth.rapid > 0)]);
                args.extend(rapid);
                args.extend(rapid);
            }
            self.tell_exactly(0x02, 0x1A, &args)?;
        }
        self.depths()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_one_number_and_one_light() {
        let keys: Vec<(u8, u8)> = Layout::Full.keys().collect();
        for (at, key) in keys.iter().enumerate() {
            assert!(
                keys[..at].iter().all(|other| other.0 != key.0 && other.1 != key.1),
                "{key:?}"
            );
        }
        let lit: Vec<(u8, u8, u8)> = Layout::Full.lit().collect();
        for (at, light) in lit.iter().enumerate() {
            assert!(
                lit[..at].iter().all(|other| (other.1, other.2) != (light.1, light.2)),
                "{light:?}"
            );
            assert!(keys.iter().any(|key| key.0 == light.0), "{light:?}");
        }
        // All but the right Windows key, which these keyboards replace by Fn.
        assert_eq!(lit.len() + 1, keys.len());
        assert_eq!(Layout::Mini.keys().count(), 63);
        assert_eq!(number_of(0xE1), 105);
    }
}
