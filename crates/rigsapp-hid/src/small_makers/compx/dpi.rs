//! How a DPI is written in a CompX mouse: it depends on the sensor.
//!
//! A step is `[x, y, flags, sum]`, with the high bits of both axes and how to read them in the
//! flags; the newest sensor takes `[x low, x high, y low, y high, flags, sum]` elsewhere.

use super::{SUM, seal};

/// Where the steps of the newest sensor are.
const WIDE_AT: u32 = 0x1B00;
const AT: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    /// By 50, then by 100 above 30,000.
    By50,
    /// By 50 all the way.
    Flat50,
    /// By 10, by 50 above 10,000, by 100 above 30,000.
    By10,
    /// PAW3395SE: by 50 up to 10,000, then by 100, in a table with holes.
    Holes,
    /// From the smallest, by 100.
    From(i32),
    /// By 10, 100 then 200: PixArt's OM76.
    Om76,
    /// Two whole bytes for each axis, by 2 above 42,000.
    Wide,
}

impl Scale {
    pub fn place(self, step: u32) -> (u32, usize) {
        match self {
            Self::Wide => (WIDE_AT + 6 * (step - 1), 6),
            _ => (AT + 4 * (step - 1), 4),
        }
    }

    pub fn step(self) -> i32 {
        match self {
            Self::By10 | Self::Om76 => 10,
            Self::From(_) => 100,
            Self::Wide => 2,
            Self::By50 | Self::Flat50 | Self::Holes => 50,
        }
    }

    /// The number of an axis (10 bits) and its two flags.
    fn encode(self, dpi: i32) -> Option<(i32, u8)> {
        let half = |by: i32| (dpi + by / 2) / by;
        Some(match self {
            Self::Flat50 => (half(50) - 1, 0),
            Self::By50 if dpi > 30_000 => (half(100) - 1, 1),
            Self::By50 => (half(50) - 1, 0),
            Self::By10 if dpi > 30_000 => (half(100) - 201, 3),
            Self::By10 if dpi > 10_000 => (half(50).max(201) - 201, 2),
            Self::By10 => (dpi / 10 - 1, 0),
            Self::Holes => {
                let (count, flag) = if dpi > 10_000 { (half(100), 2) } else { (half(50), 0) };
                (codes().nth(usize::try_from(count - 1).ok()?)?, flag)
            }
            Self::From(min) => ((dpi - min + 50) / 100, 0),
            Self::Om76 if dpi > 30_000 => (half(200), 3),
            Self::Om76 if dpi > 10_000 => (half(100), 2),
            Self::Om76 => (dpi / 10 - 1, 0),
            Self::Wide => return None,
        })
    }

    fn decode(self, count: i32, flags: u8) -> Option<i32> {
        Some(match (self, flags) {
            (Self::Flat50 | Self::By50, 0) => (count + 1) * 50,
            (Self::By50, 1) => (count + 1) * 100,
            (Self::By10 | Self::Om76, 0) => (count + 1) * 10,
            (Self::By10, 2) => 10_050 + count * 50,
            (Self::By10, 3) => 20_100 + count * 100,
            (Self::Holes, 0 | 2) => {
                let index = i32::try_from(codes().position(|code| code == count)?).ok()? + 1;
                index * if flags == 0 { 50 } else { 100 }
            }
            (Self::From(min), 0) => min + count * 100,
            (Self::Om76, 2) => count * 100,
            (Self::Om76, 3) => count * 200,
            _ => return None,
        })
    }

    /// The DPI of the horizontal axis.
    pub fn get(self, bytes: &[u8]) -> Option<i32> {
        if bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) != SUM {
            return None;
        }
        match (self, bytes) {
            (Self::Wide, [low, high, .., flags, _]) => {
                let count = i32::from(u16::from_le_bytes([*low, *high])) + 1;
                Some(count * if flags & 1 == 1 { 2 } else { 1 })
            }
            (_, &[x, _, flags, _]) => {
                let count = i32::from(x) | (i32::from(flags >> 2 & 3) << 8);
                self.decode(count, flags & 3)
            }
            _ => None,
        }
    }

    /// Both axes, or the horizontal one alone when they differ.
    pub fn put(self, bytes: &mut [u8], dpi: i32) -> Option<()> {
        match (self, &mut *bytes) {
            (Self::Wide, [x0, x1, y0, y1, flags, _]) => {
                let double = dpi > 42_000;
                let same = [*x0, *x1] == [*y0, *y1];
                let count = dpi / if double { 2 } else { 1 } - 1;
                let [low, high] = u16::try_from(count).ok()?.to_le_bytes();
                (*x0, *x1) = (low, high);
                *flags = (*flags & 0x10) | u8::from(double);
                if same {
                    (*y0, *y1) = (low, high);
                    *flags = u8::from(double) * 0x11;
                }
            }
            (_, [x, y, flags, _]) => {
                let (count, bits) = self.encode(dpi)?;
                let [_, _, high, low] = u32::try_from(count).ok().filter(|count| *count < 1024)?.to_be_bytes();
                let nibble = high << 2 | bits;
                let same = *x == *y && *flags & 0x0F == *flags >> 4;
                *x = low;
                *flags = (*flags & 0xF0) | nibble;
                if same {
                    *y = low;
                    *flags = nibble << 4 | nibble;
                }
            }
            _ => return None,
        }
        seal(bytes);
        Some(())
    }
}

/// The numbers the PAW3395SE knows: three in twenty are missing.
fn codes() -> impl Iterator<Item = i32> {
    (1..=235).filter(|code| match code {
        6 => true,
        7 => false,
        // 13, 20, 26, 33, 40…
        _ => (code * 3 + 2) / 20 * 20 / 3 != *code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(scale: Scale, dpi: i32) -> (Vec<u8>, Option<i32>) {
        let len = scale.place(1).1;
        let mut bytes = vec![0; len];
        scale.put(&mut bytes, dpi).unwrap();
        let back = scale.get(&bytes);
        (bytes, back)
    }

    #[test]
    fn known_bytes() {
        // 800, 1600 and 26,000 DPI by 50.
        assert_eq!(round_trip(Scale::Flat50, 800).0, [15, 15, 0, 0x37]);
        assert_eq!(round_trip(Scale::Flat50, 26_000).0, [0x07, 0x07, 0x88, 0xBF]);
        assert_eq!(round_trip(Scale::By10, 800).0, [79, 79, 0, 0xB7]);
        assert_eq!(round_trip(Scale::Wide, 800).0, [0x1F, 3, 0x1F, 3, 0, 0x11]);
    }

    #[test]
    fn every_scale_comes_back() {
        for (scale, dpis) in [
            (Scale::Flat50, &[50, 12_800, 26_000, 30_000][..]),
            (Scale::By50, &[50, 30_000, 30_100, 42_000]),
            (Scale::By10, &[10, 10_000, 10_050, 30_000, 30_100, 42_000]),
            (Scale::Holes, &[200, 300, 350, 400, 10_000, 10_100, 18_000]),
            (Scale::From(200), &[200, 1600, 16_000]),
            (Scale::Om76, &[10, 10_000, 10_100, 30_000, 30_200, 45_000]),
            (Scale::Wide, &[50, 1600, 42_000, 60_000]),
        ] {
            for &dpi in dpis {
                assert_eq!(round_trip(scale, dpi).1, Some(dpi), "{scale:?} {dpi}");
            }
        }
        assert_eq!(codes().take(8).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 8, 9]);
        assert!(codes().all(|code| ![7, 13, 20, 26, 33, 40, 226, 233].contains(&code)));
        assert_eq!(codes().count(), 200);
    }

    #[test]
    fn another_vertical_speed_is_kept() {
        let mut bytes = [15, 31, 0, 0];
        seal(&mut bytes);
        Scale::Flat50.put(&mut bytes, 1000).unwrap();
        assert_eq!((bytes[0], bytes[1]), (19, 31));
        assert_eq!(Scale::Flat50.get(&bytes), Some(1000));
        bytes[3] ^= 1;
        assert_eq!(Scale::Flat50.get(&bytes), None, "a wrong sum");
    }
}
