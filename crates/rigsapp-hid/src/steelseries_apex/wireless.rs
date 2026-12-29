//! What the wireless Apex Pro TKL Gen 3 takes for its keys, and the part of its memory that says
//! what it does by itself. Other commands than by cable alone, and an answer (`command status`)
//! to each.
//!
//! ```text
//! receiver  cable
//! 6F        2F     00 44 [key low high] × 68   where each key acts
//! 76        36     44 [key on] × 68            Rapid Trigger
//! 77        37     44 [key tenths] × 68        its distance; refused while it is off everywhere
//! 58        -      nn [i key key mode 0 0]     Rapid Tap's pairs
//! 57        -      on                          Rapid Tap
//! ```
//!
//! It answers none of them while a program shows colours: the lighting is given back first, and
//! at least 31 ms go between two.
//!
//! Read from its memory (feature `83`, 24 parts of 512 bytes), never written:
//!
//! ```text
//!     0  CRC-32 of 8..12280     12055  Rapid Trigger, a bit per key
//!     4  schema (19)            12068  its distance, 70
//! 10998  depths, 70 × 2         12226  Rapid Tap: 10 × (key key mode 0 0)
//! 11278  one depth for all, and which of 20    12276  Rapid Tap on
//! ```

use std::time::Duration;

use super::keys::{self, ADJUSTABLE_SLOTS, at_slot};
use super::tuning::{self, DEFAULT_RAPID, KeyDepth, MAX_PAIRS, SENSOR_WIRELESS, TapPair, Tuning};

/// Between two commands.
pub(super) const PACE: Duration = Duration::from_millis(31);
pub(super) const TIMEOUT: Duration = Duration::from_secs(2);

pub(super) const IMAGE_LEN: usize = 12_288;
pub(crate) const CHUNK: usize = 512;

const SCHEMA: u32 = 19;
const DEPTHS: usize = 10_998;
const SAME_FOR_ALL: usize = 11_278;
const RAPID_ON: usize = 12_055;
const RAPID: usize = 12_068;
const TAP: usize = 12_226;
const TAP_ON: usize = 12_276;
const CRC_END: usize = 12_280;

/// What "one for all" stands for, from level 1: pairs as those of the depths.
#[rustfmt::skip]
const LEVELS: [(u8, u8); 20] = [
    (4, 4), (3, 4), (5, 7), (8, 10), (12, 14), (16, 18), (20, 22), (25, 28), (31, 34), (38, 41),
    (45, 49), (54, 59), (65, 71), (78, 85), (93, 102), (112, 122), (134, 147), (162, 162), (196, 206), (210, 216),
];

/// The feature reports that set `tuning`, then the output ones; without ID nor padding.
pub(super) fn reports(tuning: &Tuning, tap: bool) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let by_cable = if tap { 0 } else { 0x40 };
    let block = |header: &[u8], of: &dyn Fn(KeyDepth) -> Vec<u8>| {
        let mut report = header.to_vec();
        report[0] -= by_cable;
        report.push(68);
        for usage in keys::adjustable() {
            report.push(usage);
            report.extend(of(tuning.key(usage)));
        }
        report
    };
    let mut features = vec![
        block(&[0x6F, 0], &|key| {
            let (low, high) = tuning::sensor(&SENSOR_WIRELESS, Some(key.press));
            vec![low, high]
        }),
        block(&[0x76], &|key| vec![u8::from(key.rapid.is_some())]),
    ];
    if tuning.keys.values().any(|key| key.rapid.is_some()) {
        features.push(block(&[0x77], &|key| vec![key.rapid.unwrap_or(DEFAULT_RAPID)]));
    }
    let mut outputs = Vec::new();
    if tap {
        let mut pairs = vec![0x58, tuning.pairs.len().min(MAX_PAIRS) as u8];
        for (index, pair) in tuning.pairs.iter().take(MAX_PAIRS).enumerate() {
            pairs.extend([index as u8, pair.first, pair.second, pair.flags(), 0, 0]);
        }
        outputs = vec![pairs, vec![0x57, u8::from(tuning.tap)]];
    }
    (features, outputs)
}

/// What a profile of its memory says of the keys; `None`: damaged, or in another format.
pub(super) fn tuning_in(image: &[u8]) -> Option<Tuning> {
    let word = |at: usize| u32::from_le_bytes([image[at], image[at + 1], image[at + 2], image[at + 3]]);
    if image.len() != IMAGE_LEN || word(4) != SCHEMA || word(0) != crc32fast::hash(&image[8..CRC_END]) {
        return None;
    }
    let same = (image[SAME_FOR_ALL] != 0).then(|| {
        let level = usize::from(image[SAME_FOR_ALL + 1]).clamp(1, LEVELS.len());
        let (low, high) = LEVELS[level - 1];
        tuning::depth(&SENSOR_WIRELESS, low, high)
    });
    let keys = (0..ADJUSTABLE_SLOTS).filter_map(|slot| {
        let at = DEPTHS + 2 * slot;
        let own = tuning::depth(&SENSOR_WIRELESS, image[at], image[at + 1]);
        let rapid = image[RAPID_ON + slot / 8] >> (slot % 8) & 1 == 1;
        let key = KeyDepth {
            press: same.unwrap_or(own).unwrap_or(tuning::DEFAULT_DEPTH),
            rapid: rapid.then(|| match image[RAPID + slot] {
                0 => DEFAULT_RAPID,
                tenths => tenths.min(tuning::MAX_DEPTH),
            }),
            ..KeyDepth::default()
        };
        Some((at_slot(slot)?, key))
    });
    let pairs = image[TAP..TAP_ON]
        .chunks_exact(5)
        .filter(|pair| pair[0] != 0 && pair[1] != 0);
    Some(Tuning {
        keys: keys.collect(),
        tap: image[TAP_ON] != 0,
        pairs: pairs
            .map(|pair| TapPair {
                first: pair[0],
                second: pair[1],
                mode: pair[2] & 0x7F,
                both: pair[2] & 0x80 != 0,
            })
            .collect(),
    })
}

/// A made-up profile, for the tests: every key at 1.5 mm, `z` with Rapid Trigger.
#[cfg(any(test, feature = "fake"))]
pub(crate) fn factory() -> Vec<u8> {
    let mut image = vec![0; IMAGE_LEN];
    image[4] = SCHEMA as u8;
    for slot in 0..ADJUSTABLE_SLOTS {
        image[DEPTHS + 2 * slot] = 28;
        image[DEPTHS + 2 * slot + 1] = 31;
    }
    let slot = keys::slot_of(0x1A).unwrap_or_default();
    image[RAPID_ON + slot / 8] |= 1 << (slot % 8);
    image[RAPID + slot] = 3;
    let crc = crc32fast::hash(&image[8..CRC_END]);
    image[..4].copy_from_slice(&crc.to_le_bytes());
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_of_its_memory_says_what_the_keys_do() {
        let image = factory();
        let read = tuning_in(&image).unwrap();
        assert_eq!((read.keys.len(), read.key(0x04).press), (68, 15));
        assert_eq!((read.key(0x04).rapid, read.key(0x1A).rapid), (None, Some(3)));
        assert!(!read.tap && read.pairs.is_empty());

        let seal = |mut image: Vec<u8>| {
            let crc = crc32fast::hash(&image[8..CRC_END]);
            image[..4].copy_from_slice(&crc.to_le_bytes());
            image
        };
        // Level 11 of "one for all" is 2 mm.
        let mut same = image.clone();
        same[SAME_FOR_ALL..SAME_FOR_ALL + 2].copy_from_slice(&[1, 11]);
        assert_eq!(tuning_in(&same), None, "its checksum is wrong");
        assert_eq!(tuning_in(&seal(same)).unwrap().key(0x04).press, 20);
        let mut newer = image;
        newer[4] = 20;
        assert_eq!(tuning_in(&seal(newer)), None);
    }

    #[test]
    fn the_distance_is_left_out_while_rapid_trigger_is_off() {
        let commands = |reports: &(Vec<Vec<u8>>, Vec<Vec<u8>>)| -> Vec<u8> {
            reports.0.iter().chain(&reports.1).map(|report| report[0]).collect()
        };
        let mut tuning = Tuning::default();
        assert_eq!(commands(&reports(&tuning, true)), [0x6F, 0x76, 0x58, 0x57]);
        let rapid = KeyDepth {
            press: 15,
            rapid: Some(4),
            ..KeyDepth::default()
        };
        tuning.keys.insert(0x1A, rapid);
        let cable = reports(&tuning, false);
        assert_eq!(commands(&cable), [0x2F, 0x36, 0x37]);
        let at = 3 + 3 * keys::adjustable().position(|usage| usage == 0x1A).unwrap();
        assert_eq!(cable.0[0][at..at + 3], [0x1A, 28, 31]);
        assert!(cable.0.iter().all(|report| report.len() <= 641));
    }
}
