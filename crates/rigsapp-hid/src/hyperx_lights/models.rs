//! Which devices have lights that Rigsapp draws, and how each takes a picture.

use super::keys::{ORIGINS, ORIGINS_2_65, ORIGINS_60, ORIGINS_65, ORIGINS_CORE};
use crate::logitech_hidpp20::DeviceType;

/// The vendors of HyperX: Kingston, then HP.
pub const KINGSTON: u16 = 0x0951;
pub const HP: u16 = 0x03F0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// Feature reports: a start that says how many follow, then sixteen colours each.
    Marked,
    /// The same for the one light of a mouse.
    Mouse,
    /// The colours first, then what shows them.
    Microphone,
    /// The Alloy Origins Core.
    Core,
    /// Output reports of twenty colours after a start; `answers`: each is acknowledged.
    Recent { start: u8, answers: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lamps {
    Logo,
    /// The HID usage of the key at each position ([`super::keys`]).
    Keys(&'static [u8]),
    /// Zones from left to right.
    Across(u8),
    /// The rings of a microphone, from the top.
    Down {
        rows: u8,
        columns: u8,
    },
}

impl Lamps {
    pub fn count(self) -> usize {
        match self {
            Self::Logo => 1,
            Self::Keys(usages) => usages.len(),
            Self::Across(count) => count.into(),
            Self::Down { rows, columns } => usize::from(rows) * usize::from(columns),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    pub kind: DeviceType,
    pub products: &'static [(u16, u16)],
    /// The USB interface that takes the pictures.
    pub(super) interface: i32,
    pub(super) usage_page: Option<u16>,
    pub dialect: Dialect,
    pub(super) lamps: Lamps,
    /// How often a still picture is sent again, before the device goes back to its own light.
    pub keep_ms: u32,
}

const fn keyboard(
    name: &'static str,
    products: &'static [(u16, u16)],
    interface: i32,
    dialect: Dialect,
    lamps: Lamps,
) -> Model {
    Model {
        name,
        kind: DeviceType::Keyboard,
        products,
        interface,
        usage_page: None,
        dialect,
        lamps,
        keep_ms: 1000,
    }
}

const RECENT: Dialect = Dialect::Recent {
    start: 4,
    answers: false,
};

/// Its light is on the page of the mouse ([`crate::hyperx_haste`]).
pub const HASTE: Model = Model {
    name: "Pulsefire Haste",
    kind: DeviceType::Mouse,
    products: &[(KINGSTON, 0x1727), (HP, 0x0F8F)],
    interface: 3,
    usage_page: Some(0xFF90),
    dialect: Dialect::Mouse,
    lamps: Lamps::Logo,
    keep_ms: 50,
};

const QUADCAST_S: Model = Model {
    name: "QuadCast S",
    kind: DeviceType::Microphone,
    products: &[
        (KINGSTON, 0x171F),
        (HP, 0x0F8B),
        (HP, 0x068C),
        (HP, 0x0294),
        (HP, 0x028C),
        (HP, 0x048C),
        (HP, 0x0D8B),
    ],
    interface: 0,
    usage_page: None,
    dialect: Dialect::Microphone,
    lamps: Lamps::Down { rows: 2, columns: 1 },
    keep_ms: 50,
};

pub const MODELS: [Model; 10] = [
    keyboard(
        "Alloy Origins",
        &[(KINGSTON, 0x16E5), (HP, 0x0591)],
        3,
        Dialect::Marked,
        Lamps::Keys(&ORIGINS),
    ),
    keyboard(
        "Alloy Origins Core",
        &[(KINGSTON, 0x16E6), (HP, 0x098F)],
        2,
        Dialect::Core,
        Lamps::Keys(&ORIGINS_CORE),
    ),
    keyboard(
        "Alloy Origins 60",
        &[(KINGSTON, 0x1734), (HP, 0x0C8E)],
        3,
        Dialect::Marked,
        Lamps::Keys(&ORIGINS_60),
    ),
    keyboard(
        "Alloy Origins 65",
        &[(HP, 0x038F)],
        3,
        Dialect::Marked,
        Lamps::Keys(&ORIGINS_65),
    ),
    keyboard("Origins 2 65", &[(HP, 0x0CC2)], 3, RECENT, Lamps::Keys(&ORIGINS_2_65)),
    keyboard("Eve 1800", &[(HP, 0x08C2)], 2, RECENT, Lamps::Across(10)),
    HASTE,
    QUADCAST_S,
    Model {
        name: "DuoCast",
        products: &[(HP, 0x098C)],
        ..QUADCAST_S
    },
    Model {
        name: "QuadCast 2 S",
        kind: DeviceType::Microphone,
        products: &[(HP, 0x02B5)],
        interface: 1,
        usage_page: Some(0xFF13),
        dialect: Dialect::Recent {
            start: 6,
            answers: true,
        },
        lamps: Lamps::Down { rows: 9, columns: 12 },
        keep_ms: 1000,
    },
];

pub fn of(vendor: u16, product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.products.contains(&(vendor, product)))
}

/// Where a light of a ring is in the picture. The strip goes up a column and down the
/// next one; it starts at the bottom of the last but one.
pub(super) fn ring_light(rows: u8, row: u8, column: u8) -> usize {
    let (rows, row, column) = (usize::from(rows), usize::from(row), usize::from(column));
    if rows == 2 {
        return row;
    }
    let strip = 2 * rows * ((column / 2 + 1) % 6);
    if column % 2 == 0 {
        strip + rows - 1 - row
    } else {
        strip + rows + row
    }
}
