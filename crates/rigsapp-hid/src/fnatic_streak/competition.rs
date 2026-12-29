//! The competition mode of a STREAK, switched by its Fnatic key: some keys do nothing any more
//! (Windows, Alt…), and the keyboard shows one colour.
//!
//! ```text
//! 15 bytes                  a bit per key turned off, by its number
//! random R G B              the first firmwares
//! R G B random brightness   the next ones (brightness 1 to 100)
//! ```

use std::collections::BTreeSet;

use super::keys::FN_LAYER;
use crate::color::Rgb;

const MASK_LEN: usize = 15;
pub const MAX_BRIGHTNESS: u8 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Competition {
    /// The keys that do nothing, by their numbers.
    pub off: BTreeSet<u8>,
    pub colour: Rgb,
    /// Colours at random instead.
    pub random: bool,
    /// `None`: this keyboard has no such setting.
    pub brightness: Option<u8>,
}

impl Competition {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let (mask, light) = bytes.split_at_checked(MASK_LEN)?;
        let off = (0..FN_LAYER)
            .filter(|key| mask[usize::from(key / 8)] & (1 << (key % 8)) != 0)
            .collect();
        let (colour, random, brightness) = match *light {
            [random, red, green, blue] => (Rgb::new(red, green, blue), random, None),
            [red, green, blue, random, brightness] => (Rgb::new(red, green, blue), random, Some(brightness)),
            _ => return None,
        };
        Some(Self {
            off,
            colour,
            random: random != 0,
            brightness,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![0; MASK_LEN];
        for &key in self.off.iter().filter(|&&key| key < FN_LAYER) {
            bytes[usize::from(key / 8)] |= 1 << (key % 8);
        }
        let colour = self.colour.to_bytes();
        match self.brightness {
            None => {
                bytes.push(self.random.into());
                bytes.extend(colour);
            }
            Some(brightness) => {
                bytes.extend(colour);
                bytes.extend([self.random.into(), brightness.min(MAX_BRIGHTNESS)]);
            }
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_are_read_and_written() {
        for brightness in [None, Some(80)] {
            let mode = Competition {
                off: BTreeSet::from([0, 76, 85, 104]),
                colour: Rgb::new(0xFF, 0x59, 1),
                random: false,
                brightness,
            };
            let bytes = mode.to_bytes();
            assert_eq!(bytes.len(), 19 + usize::from(brightness.is_some()));
            assert_eq!((bytes[0], bytes[9], bytes[10], bytes[13]), (1, 0x10, 0x20, 1));
            assert_eq!(Competition::parse(&bytes), Some(mode));
        }
        assert_eq!(Competition::parse(&[0; 18]), None);
        assert_eq!(Competition::parse(&[0; 21]), None);
    }
}
