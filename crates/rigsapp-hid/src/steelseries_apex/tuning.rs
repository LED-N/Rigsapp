//! How deep each key acts: the point where it presses, Rapid Trigger, a second deeper action,
//! and Rapid Tap (two opposed keys). All of it in the keyboard's RAM: a replug brings back its
//! own profile.
//!
//! ```text
//! feature 38 61 44 ll [key h l] × 68   point where the key acts; ll = 00, or 02 for the second
//!                                      action (h l = FF FF: none)
//! feature 38 62 44 [key mode] × 68     Rapid Trigger: mode 0 off, 2 on
//! feature 38 65 44 [key tenths] × 68   how far the key moves back to be released, or down again
//! output  38 66 on                     Rapid Tap
//! output  38 67 nn [i key key mode 0 0] × nn   its pairs, 10 at most
//! ```

use std::collections::BTreeMap;

use super::keys::adjustable;

/// The depth of a key, in tenths of a millimetre: 1 to this.
pub const MAX_DEPTH: u8 = 40;
/// Rapid Trigger's distance, in tenths of a millimetre: the keyboard's own setting is 2.
pub const DEFAULT_RAPID: u8 = 2;
/// Where a key acts when nothing says otherwise.
pub const DEFAULT_DEPTH: u8 = 18;
pub const MAX_PAIRS: usize = 10;
/// The ways Rapid Tap may settle two keys held together: the last one pressed counts (0),
/// always the first of the pair (1), always the second (2), neither (3).
pub const MAX_TAP_MODE: u8 = 3;

/// What the sensor of a model reads at each depth, from 0.1 mm: `(release, press)`.
pub(super) type SensorTable = [(u8, u8); MAX_DEPTH as usize];

/// Apex Pro TKL Gen 3, by cable.
#[rustfmt::skip]
pub(super) static SENSOR: SensorTable = [
    (4, 4), (3, 4), (4, 5), (5, 7), (7, 8), (8, 10), (10, 11), (11, 13), (13, 15), (15, 17),
    (17, 19), (19, 22), (22, 24), (24, 27), (27, 30), (30, 34), (34, 37), (37, 40), (40, 44), (44, 49),
    (49, 54), (54, 59), (59, 65), (65, 72), (72, 79), (79, 86), (86, 94), (94, 103), (103, 113), (113, 124),
    (124, 136), (136, 148), (148, 164), (164, 180), (180, 189), (189, 199), (199, 209), (209, 219), (211, 219), (213, 219),
];
/// Apex Pro TKL (2023), by cable.
#[rustfmt::skip]
pub(super) static SENSOR_2023: SensorTable = [
    (5, 5), (4, 5), (5, 6), (6, 8), (8, 10), (10, 12), (12, 14), (14, 16), (16, 18), (18, 21),
    (21, 24), (24, 27), (27, 30), (29, 33), (33, 36), (36, 39), (40, 43), (42, 47), (47, 52), (52, 57),
    (57, 62), (62, 68), (68, 74), (74, 81), (81, 88), (87, 95), (95, 104), (104, 114), (114, 124), (123, 134),
    (134, 147), (147, 161), (161, 175), (174, 189), (189, 197), (197, 206), (206, 215), (215, 224), (217, 224), (219, 224),
];
/// Apex Pro TKL Wireless Gen 3.
#[rustfmt::skip]
pub(super) static SENSOR_WIRELESS: SensorTable = [
    (4, 4), (3, 4), (4, 5), (5, 7), (7, 8), (8, 10), (10, 12), (12, 14), (14, 16), (16, 18),
    (18, 20), (20, 22), (22, 25), (25, 28), (28, 31), (31, 34), (34, 38), (38, 41), (41, 45), (45, 49),
    (49, 54), (54, 59), (59, 65), (65, 71), (71, 78), (78, 85), (85, 93), (93, 102), (102, 112), (112, 122),
    (122, 134), (134, 147), (147, 162), (162, 177), (177, 186), (186, 196), (196, 206), (206, 216), (208, 216), (210, 216),
];
/// No action at that depth.
const NONE: (u8, u8) = (0xFF, 0xFF);

/// `(release, press)` for a depth in tenths of a millimetre.
pub(super) fn sensor(table: &SensorTable, depth: Option<u8>) -> (u8, u8) {
    depth.map_or(NONE, |depth| table[usize::from(depth.clamp(1, MAX_DEPTH)) - 1])
}

/// The depth these thresholds stand for: the nearest one, when another program chose its own.
pub(super) fn depth(table: &SensorTable, release: u8, press: u8) -> Option<u8> {
    if (release, press) == NONE || press == 0 {
        return None;
    }
    let exact = table.iter().position(|&pair| pair == (release, press));
    let nearest = || {
        (0..table.len()).min_by_key(|&index| {
            let (low, high) = table[index];
            (press.abs_diff(high), release.abs_diff(low))
        })
    };
    exact.or_else(nearest).map(|index| index as u8 + 1)
}

/// One key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyDepth {
    /// Where it acts, in tenths of a millimetre.
    pub press: u8,
    /// Rapid Trigger: how far it moves back to be released (or down to act again), in tenths
    /// of a millimetre; `None`: off.
    pub rapid: Option<u8>,
    /// Protection: a key pressed next to it makes it harder to press for a moment. See
    /// [`KeyDepth::release_mode`]: a guess, still to be tried on a keyboard.
    pub shield: bool,
    /// Where its second action happens; `None`: it has none.
    pub second: Option<u8>,
}

impl Default for KeyDepth {
    fn default() -> Self {
        Self {
            press: DEFAULT_DEPTH,
            rapid: None,
            shield: false,
            second: None,
        }
    }
}

impl KeyDepth {
    /// How the keyboard is told what a key does once pressed: 2 is Rapid Trigger. The firmware
    /// also takes 3 and 4, which no documentation explains; the profile has nothing else to say
    /// which keys are protected, so they are taken for that: alone, and with Rapid Trigger.
    pub(super) fn release_mode(self) -> u8 {
        match (self.rapid.is_some(), self.shield) {
            (false, false) => 0,
            (true, false) => 2,
            (false, true) => 3,
            (true, true) => 4,
        }
    }

    /// Whether Rapid Trigger is on, and the protection.
    pub(super) fn from_release_mode(mode: u8) -> (bool, bool) {
        (!matches!(mode, 0 | 3), matches!(mode, 3 | 4))
    }
}

/// Two keys that Rapid Tap never lets act together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapPair {
    pub first: u8,
    pub second: u8,
    /// 0 to [`MAX_TAP_MODE`].
    pub mode: u8,
    /// Both act when both are pressed to the bottom.
    pub both: bool,
}

/// The depth of every adjustable key, and Rapid Tap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tuning {
    /// By HID usage; a key left out is as [`KeyDepth::default`].
    pub keys: BTreeMap<u8, KeyDepth>,
    pub tap: bool,
    pub pairs: Vec<TapPair>,
}

impl Tuning {
    pub fn key(&self, usage: u8) -> KeyDepth {
        self.keys.get(&usage).copied().unwrap_or_default()
    }

    /// The reports that set all this, features first, without the report ID nor the padding.
    pub(super) fn reports(&self, table: &SensorTable) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let block = |header: &[u8], of: &dyn Fn(KeyDepth) -> Vec<u8>| {
            let mut report = header.to_vec();
            for usage in adjustable() {
                report.push(usage);
                report.extend(of(self.key(usage)));
            }
            report
        };
        let thresholds = |depth: Option<u8>| {
            let (release, press) = sensor(table, depth);
            vec![press, release]
        };
        let features = vec![
            block(&[0x38, 0x61, 68, 0x00], &|key| thresholds(Some(key.press))),
            block(&[0x38, 0x61, 68, 0x02], &|key| thresholds(key.second)),
            block(&[0x38, 0x65, 68], &|key| vec![key.rapid.unwrap_or(DEFAULT_RAPID)]),
            block(&[0x38, 0x62, 68], &|key| vec![key.release_mode()]),
        ];
        let mut pairs = vec![0x38, 0x67, self.pairs.len().min(MAX_PAIRS) as u8];
        for (index, pair) in self.pairs.iter().take(MAX_PAIRS).enumerate() {
            pairs.extend([index as u8, pair.first, pair.second, pair.flags(), 0, 0]);
        }
        (features, vec![pairs, vec![0x38, 0x66, u8::from(self.tap)]])
    }
}

impl TapPair {
    pub(super) fn flags(self) -> u8 {
        self.mode.min(MAX_TAP_MODE) | if self.both { 0x80 } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_depth_keeps_through_the_sensor_values() {
        for table in [&SENSOR, &SENSOR_2023, &SENSOR_WIRELESS] {
            for tenths in 1..=MAX_DEPTH {
                let (release, press) = sensor(table, Some(tenths));
                assert!(release <= press);
                assert_eq!(depth(table, release, press), Some(tenths));
            }
        }
        assert_eq!(depth(&SENSOR, 0xFF, 0xFF), None);
        assert_eq!(depth(&SENSOR, 0, 0), None);
        // Another program's own values: the nearest.
        assert_eq!(depth(&SENSOR, 36, 41), Some(18));
    }
}
