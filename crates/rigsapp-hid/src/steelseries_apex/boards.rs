//! The Apex keyboards, and how each of them is talked to. They share an idea (a colour for each
//! key, named by its HID usage) and a vendor collection, not the commands: five generations of
//! them. Everything here but the Apex Pro TKL Gen 3 by cable is **from documentation, not tried
//! by Rigsapp**: OpenRGB, OpenGG, steelseriesgg-rs, apex-tux and the OpenRGB plugin for the Apex
//! Pro Mini, read for the facts; nothing copied.
//!
//! ```text
//!            lighting                      its own again   screen            its own again
//! Gg         feature 40 nn [key R G B]     output 41       feature 1F 81 …   output 1F 82
//! First      feature 3A nn [key R G B]     output 3B       feature 61 …      output 69
//! Receiver   feature 61 nn [key R G B]     output 62       feature 4A …      feature 4B
//! Cable      feature 21 nn [key R G B]     output 22       feature 0A …      feature 0B
//! EightZones output  21 FF [R G B] × 8     output 22 FF
//! TenZones   output  0A 00 brightness, 0B 00 [R G B] × 10    only a replug
//! ```

use super::tuning::{SENSOR, SENSOR_2023, SensorTable};
use super::{keys, onboard};

/// The commands a keyboard knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialect {
    /// `direct`: a program says first that it drives the lighting (`4B`).
    Gg { direct: bool },
    /// The first Apex Pro, 7 and 5, and those of 2024 that keep their name.
    First,
    /// A wireless keyboard through its receiver.
    Receiver,
    /// The same by its cable.
    Cable,
    /// Apex 3 TKL: eight zones.
    EightZones,
    /// Apex 3: ten zones.
    TenZones,
}

/// What has a light of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lights {
    /// 86 keys, function row included.
    Tkl,
    /// The same, and the media button beside the screen.
    TklMedia,
    /// With the numeric pad, and the logo in place of the media button.
    Full,
    /// No function row nor arrows.
    Mini,
    /// Numbered from the left.
    Zones(u8),
}

/// How the bits of a picture of the screen are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bits {
    /// Bytes of 8 points one above the other: as Rigsapp draws them.
    Columns,
    /// Bytes of 8 points side by side, the leftmost one first.
    Rows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Depths {
    None,
    /// With a second action deeper, and Rapid Tap.
    Wired(&'static SensorTable),
    /// `tap`: Rapid Tap too, which only the receiver is known to take.
    Wireless {
        tap: bool,
    },
}

/// The keys that can do something else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Remap {
    None,
    Tkl,
    Mini,
}

/// What of its memory tells what it does by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stored {
    None,
    /// [`onboard`].
    Image,
    /// [`super::wireless`].
    Wireless,
}

/// One keyboard, by its USB ID.
#[derive(Debug, PartialEq, Eq)]
pub struct Board {
    pub product_id: u16,
    pub(super) dialect: Dialect,
    pub(super) lights: Lights,
    pub(super) screen: Option<Bits>,
    pub(super) depths: Depths,
    pub(super) remap: Remap,
    pub(super) stored: Stored,
    /// Rigsapp may write in the profiles of its memory, when asked.
    pub(super) writes: bool,
    /// Size of a feature report, without its ID.
    pub(super) feature_len: usize,
    /// The ID of the same keyboard by its cable, for the receiver of a wireless one.
    pub cable: Option<u16>,
}

/// Apex Pro TKL Gen 3, by cable.
pub static TKL_GEN3: Board = Board {
    product_id: 0x1642,
    dialect: Dialect::Gg { direct: true },
    lights: Lights::TklMedia,
    screen: Some(Bits::Columns),
    depths: Depths::Wired(&SENSOR),
    remap: Remap::Tkl,
    stored: Stored::Image,
    writes: true,
    feature_len: 644,
    cable: None,
};

/// Its sisters of the same generation: what their switches read at each depth is not known.
/// Their firmware keeps its profiles in the same layout, and reads and writes them with the same
/// commands ([steelseriesgg-rs], a study of the firmware: never tried on one).
///
/// [steelseriesgg-rs]: https://github.com/Ven0m0/steelseriesgg-rs
const fn gen3_sister(product_id: u16) -> Board {
    Board {
        product_id,
        dialect: Dialect::Gg { direct: true },
        lights: Lights::TklMedia,
        screen: Some(Bits::Columns),
        depths: Depths::None,
        remap: Remap::Tkl,
        stored: Stored::Image,
        writes: true,
        feature_len: 644,
        cable: None,
    }
}

/// Without a screen, nor a depth that is documented.
const fn plain(product_id: u16, mini: bool) -> Board {
    Board {
        product_id,
        dialect: Dialect::Gg { direct: false },
        lights: if mini { Lights::Mini } else { Lights::Tkl },
        screen: None,
        depths: Depths::None,
        remap: if mini { Remap::Mini } else { Remap::Tkl },
        stored: Stored::None,
        writes: false,
        feature_len: 512,
        cable: None,
    }
}

const fn first(product_id: u16, lights: Lights, screen: Bits) -> Board {
    Board {
        product_id,
        dialect: Dialect::First,
        lights,
        screen: Some(screen),
        depths: Depths::None,
        remap: Remap::None,
        stored: Stored::None,
        writes: false,
        feature_len: 642,
        cable: None,
    }
}

/// A wireless keyboard: by its receiver when `cable` is given.
const fn wireless(product_id: u16, cable: Option<u16>, lights: Lights, screen: Option<Bits>, gen3: bool) -> Board {
    let by_receiver = cable.is_some();
    Board {
        product_id,
        dialect: if by_receiver { Dialect::Receiver } else { Dialect::Cable },
        lights,
        screen,
        depths: if gen3 {
            Depths::Wireless { tap: by_receiver }
        } else {
            Depths::None
        },
        remap: Remap::None,
        stored: if gen3 { Stored::Wireless } else { Stored::None },
        writes: false,
        feature_len: 641,
        cable,
    }
}

const fn zones(product_id: u16, count: u8, dialect: Dialect) -> Board {
    Board {
        product_id,
        dialect,
        lights: Lights::Zones(count),
        screen: None,
        depths: Depths::None,
        remap: Remap::None,
        stored: Stored::None,
        writes: false,
        // Never used: they take output reports only.
        feature_len: 0,
        cable: None,
    }
}

static OTHERS: [Board; 23] = [
    // Apex Pro TKL Gen 3: the Cyber and the Steel.
    gen3_sister(0x1660),
    gen3_sister(0x1662),
    // Apex Pro TKL (2023), by cable. Its profiles were read and written back by others on a real
    // one, firmware 1.19.7 (https://github.com/OpenMouse-Project/keyboard-protocol).
    Board {
        product_id: 0x1628,
        dialect: Dialect::Gg { direct: false },
        lights: Lights::Tkl,
        screen: Some(Bits::Rows),
        depths: Depths::Wired(&SENSOR_2023),
        remap: Remap::Tkl,
        stored: Stored::Image,
        writes: true,
        feature_len: 644,
        cable: None,
    },
    // Apex Pro Mini, and its Gen 3.
    plain(0x161E, true),
    plain(0x1648, true),
    // Apex 9 TKL and Mini.
    plain(0x1634, false),
    plain(0x1620, true),
    // Apex Pro, Apex Pro TKL (2019), Apex 7, Apex 7 TKL, Apex 5.
    first(0x1610, Lights::Full, Bits::Rows),
    first(0x1614, Lights::Tkl, Bits::Rows),
    first(0x1612, Lights::Full, Bits::Rows),
    first(0x1618, Lights::Tkl, Bits::Rows),
    first(0x161C, Lights::Full, Bits::Rows),
    // Apex Pro Gen 3, Apex 5 (2024), Apex 7 (2024).
    first(0x1640, Lights::Full, Bits::Columns),
    first(0x1650, Lights::Full, Bits::Columns),
    first(0x1652, Lights::Full, Bits::Columns),
    // Apex Pro TKL Wireless (2023), its Gen 3, Apex Pro Mini Wireless.
    wireless(0x1630, Some(0x1632), Lights::Tkl, Some(Bits::Rows), false),
    wireless(0x1632, None, Lights::Tkl, Some(Bits::Rows), false),
    wireless(0x1644, Some(0x1646), Lights::TklMedia, Some(Bits::Columns), true),
    wireless(0x1646, None, Lights::TklMedia, Some(Bits::Columns), true),
    wireless(0x1624, Some(0x1626), Lights::Mini, None, false),
    wireless(0x1626, None, Lights::Mini, None, false),
    // Apex 3 TKL and Apex 3.
    zones(0x1622, 8, Dialect::EightZones),
    zones(0x161A, 10, Dialect::TenZones),
];

/// Every keyboard known.
pub fn all() -> impl Iterator<Item = &'static Board> {
    std::iter::once(&TKL_GEN3).chain(&OTHERS)
}

impl Board {
    /// The keyboard with this product ID (SteelSeries' vendor ID, 0x1038).
    pub fn of(product_id: u16) -> Option<&'static Self> {
        all().find(|board| board.product_id == product_id)
    }

    /// The HID usage of the key lit by LED index `led`; `None`: no key there, or a zone.
    ///
    /// The keyboards name their keys by HID usage, up to 0xFB. Rigsapp's LED indices, which the
    /// device files use, must stay below 144: a usage up to 0x64 is its own index, the
    /// modifiers (0xE0-0xE7) are 0x70-0x77, Fn (0xF0) 0x78, and 0xFB 0x79: the media button
    /// beside the screen, or the logo of a full-size keyboard. None of those is the usage of a
    /// key these keyboards have.
    pub fn usage_of(&self, led: u8) -> Option<u8> {
        let lit = match self.lights {
            Lights::Zones(_) => false,
            Lights::Tkl => matches!(led, 0x04..=0x45 | 0x49..=0x52 | 0x64 | 0x70..=0x78),
            Lights::TklMedia => matches!(led, 0x04..=0x45 | 0x49..=0x52 | 0x64 | 0x70..=0x79),
            Lights::Full => matches!(led, 0x04..=0x64 | 0x70..=0x79),
            Lights::Mini => matches!(led, 0x04..=0x34 | 0x36..=0x39 | 0x64 | 0x70..=0x78),
        };
        lit.then_some(match led {
            0x70..=0x77 => led - 0x70 + 0xE0,
            0x78 => 0xF0,
            0x79 => 0xFB,
            _ => led,
        })
    }

    /// Every LED index of this keyboard: a key's, or a zone's.
    pub fn leds(&self) -> impl Iterator<Item = u8> {
        (0..=u8::MAX).filter(|&led| match self.lights {
            Lights::Zones(count) => led < count,
            _ => self.usage_of(led).is_some(),
        })
    }

    /// Every key that can do something else than its own, in the keyboard's order.
    pub fn rebindable(&self) -> Vec<u8> {
        match self.remap {
            Remap::None => Vec::new(),
            Remap::Tkl => keys::rebindable().collect(),
            Remap::Mini => keys::mini().collect(),
        }
    }

    /// The depth of this key can be set.
    pub fn is_adjustable(&self, usage: u8) -> bool {
        self.depths != Depths::None && keys::is_adjustable(usage)
    }

    /// Some keys have a depth.
    pub fn has_depths(&self) -> bool {
        self.depths != Depths::None
    }

    /// A key can do a second thing, pressed further.
    pub fn has_second(&self) -> bool {
        matches!(self.depths, Depths::Wired(_))
    }

    /// Rapid Tap can be set.
    pub fn has_tap(&self) -> bool {
        matches!(self.depths, Depths::Wired(_) | Depths::Wireless { tap: true })
    }

    pub fn has_screen(&self) -> bool {
        self.screen.is_some()
    }

    /// Rigsapp reads and writes the profiles of its memory.
    pub fn has_memory(&self) -> bool {
        self.writes
    }

    /// A command gives it its own lighting back.
    pub fn has_own_lighting(&self) -> bool {
        self.dialect != Dialect::TenZones
    }

    /// The profiles of its memory can be read, as [`onboard::ProfileImage`].
    pub fn has_images(&self) -> bool {
        self.stored == Stored::Image
    }

    /// A keyboard with a battery.
    pub fn is_wireless(&self) -> bool {
        matches!(self.dialect, Dialect::Receiver | Dialect::Cable)
    }

    /// `screen`, as [`Bits::Columns`], in this keyboard's order.
    pub(super) fn arranged(&self, screen: &[u8; onboard::SCREEN_LEN]) -> [u8; onboard::SCREEN_LEN] {
        if self.screen != Some(Bits::Rows) {
            return *screen;
        }
        let mut rows = [0; onboard::SCREEN_LEN];
        for y in 0..40 {
            for x in 0..128 {
                if screen[y / 8 * 128 + x] >> (y % 8) & 1 == 1 {
                    rows[y * 16 + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        rows
    }

    /// The other way round of [`Self::arranged`].
    pub(super) fn in_columns(&self, screen: &[u8; onboard::SCREEN_LEN]) -> [u8; onboard::SCREEN_LEN] {
        if self.screen != Some(Bits::Rows) {
            return *screen;
        }
        let mut columns = [0; onboard::SCREEN_LEN];
        for y in 0..40 {
            for x in 0..128 {
                if screen[y * 16 + x / 8] & (0x80 >> (x % 8)) != 0 {
                    columns[y / 8 * 128 + x] |= 1 << (y % 8);
                }
            }
        }
        columns
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn each_board_is_found_and_has_its_lights() {
        let ids: BTreeSet<u16> = OTHERS.iter().map(|board| board.product_id).collect();
        assert_eq!(ids.len(), OTHERS.len());
        for (product_id, leds) in [
            (0x1642, 87),
            (0x1628, 86),
            (0x1640, 107),
            (0x161E, 63),
            (0x1622, 8),
            (0x161A, 10),
        ] {
            let board = Board::of(product_id).unwrap();
            assert_eq!(board.leds().count(), leds, "{product_id:04X}");
        }
        assert_eq!(Board::of(0x1234), None);
        for board in &OTHERS {
            // The three whose profiles are laid out as those of the one tried.
            assert_eq!(board.writes, matches!(board.product_id, 0x1628 | 0x1660 | 0x1662));
            assert!(!board.writes || board.stored == Stored::Image);
            if let Some(cable) = board.cable {
                let cable = Board::of(cable).unwrap();
                assert_eq!(cable.dialect, Dialect::Cable);
                assert_eq!((cable.lights, cable.screen), (board.lights, board.screen));
            }
            // A colour for each key fits one report.
            assert!(matches!(board.lights, Lights::Zones(_)) || 2 + 4 * board.leds().count() <= board.feature_len);
        }
    }

    #[test]
    fn a_zone_is_no_key() {
        let board = Board::of(0x161A).unwrap();
        assert_eq!(board.usage_of(4), None);
        assert!(!board.is_adjustable(4) && board.rebindable().is_empty());
        let full = Board::of(0x1610).unwrap();
        assert_eq!(full.usage_of(0x53), Some(0x53));
        assert_eq!(TKL_GEN3.usage_of(0x53), None);
    }

    #[test]
    fn a_picture_is_turned_for_the_keyboards_that_want_rows() {
        let mut screen = [0; onboard::SCREEN_LEN];
        // The point at (9, 17): third row of bytes, second bit.
        screen[2 * 128 + 9] = 1 << 1;
        let rows = Board::of(0x1628).unwrap().arranged(&screen);
        assert_eq!(rows[17 * 16 + 1], 0x40);
        assert_eq!(rows.iter().filter(|&&byte| byte != 0).count(), 1);
        assert_eq!(TKL_GEN3.arranged(&screen), screen);
        assert_eq!(TKL_GEN3.in_columns(&screen), screen);
        assert_eq!(Board::of(0x1628).unwrap().in_columns(&rows), screen);
    }
}
