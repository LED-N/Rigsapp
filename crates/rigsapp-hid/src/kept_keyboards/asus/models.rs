//! ASUS' keyboards by their USB number, and where their lights are.

/// What a keyboard is, as far as its settings go.
#[derive(Debug, Clone, Copy)]
pub(super) struct Model {
    pub products: &'static [u16],
    pub name: &'static str,
    /// The USB interface that takes the settings, when it is known.
    pub interface: Option<i32>,
    pub size: Size,
    /// Where the charge is in its answer, without a cable.
    pub battery: Option<usize>,
    pub screen: Screen,
    pub paces: Paces,
    /// Some of its effects are sent in several parts.
    pub in_parts: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    None,
    Small,
    /// Its animations are one page of several.
    Colour,
}

/// Its bytes for slow, middling and fast.
pub(super) type Paces = [u8; 3];

const USUAL: Paces = [255, 30, 10];
const SHORT: Paces = [12, 8, 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Size {
    Azoth,
    /// The full size, by its bottom row.
    ScopeII,
    Flare,
    TufK7,
    /// The same without its number pad, and without the keys above the arrows.
    ScopeTkl,
    Claymore,
    P96,
    P96Rx,
    TufK3GenII,
    Falchion,
    FalchionRx,
    Ace75,
    /// The TUF K1: full size, five zones and no light of a key.
    Zones,
}

const CHARGE: usize = 5;
/// The Falchion has a gauge of ten steps where the others have their charge.
const FALCHION_CHARGE: usize = 10;

const PLAIN: Model = Model {
    products: &[],
    name: "",
    interface: Some(1),
    size: Size::Flare,
    battery: None,
    screen: Screen::None,
    paces: USUAL,
    in_parts: false,
};
const AZOTH: Model = Model {
    // Its cable, then its receiver or the Omni one.
    products: &[0x1A83, 0x1A85],
    name: "ROG Azoth",
    size: Size::Azoth,
    battery: Some(CHARGE),
    screen: Screen::Small,
    in_parts: true,
    ..PLAIN
};
const FALCHION: Model = Model {
    products: &[0x193C, 0x193E],
    name: "ROG Falchion",
    size: Size::Falchion,
    battery: Some(FALCHION_CHARGE),
    ..PLAIN
};
const FALCHION_RX: Model = Model {
    products: &[0x1B04],
    name: "ROG Falchion RX",
    interface: None,
    size: Size::FalchionRx,
    in_parts: true,
    ..FALCHION
};
const SCOPE_II_96: Model = Model {
    products: &[0x1AAE, 0x1AB0],
    name: "ROG Strix Scope II 96 Wireless",
    size: Size::P96,
    battery: Some(CHARGE),
    in_parts: true,
    ..PLAIN
};
const SCOPE_II: Model = Model {
    products: &[0x1AB3],
    name: "ROG Strix Scope II",
    size: Size::ScopeII,
    in_parts: true,
    ..PLAIN
};
const SCOPE_RX_TKL: Model = Model {
    products: &[0x1A05],
    name: "ROG Strix Scope RX TKL",
    interface: None,
    size: Size::ScopeTkl,
    ..PLAIN
};
const TUF_K3: Model = Model {
    products: &[0x194B],
    name: "TUF Gaming K3",
    size: Size::TufK7,
    paces: SHORT,
    ..PLAIN
};
const TUF_K3_GEN_II: Model = Model {
    products: &[0x1B30],
    name: "TUF Gaming K3 Gen II",
    size: Size::TufK3GenII,
    ..TUF_K3
};

pub(super) static MODELS: &[Model] = &[
    AZOTH,
    Model {
        products: &[0x1C24, 0x1C25],
        name: "ROG Azoth X",
        ..AZOTH
    },
    Model {
        products: &[0x1B3F, 0x1B42],
        name: "ROG Azoth Extreme",
        screen: Screen::Colour,
        ..AZOTH
    },
    Model {
        products: &[0x1CEF, 0x1CF1],
        name: "ROG Azoth Extreme SE",
        screen: Screen::Colour,
        ..AZOTH
    },
    SCOPE_II,
    Model {
        products: &[0x1AB5],
        name: "ROG Strix Scope II RX",
        ..SCOPE_II
    },
    SCOPE_II_96,
    Model {
        products: &[0x1B78, 0x1B7A],
        name: "ROG Strix Scope II 96 RX Wireless",
        size: Size::P96Rx,
        ..SCOPE_II_96
    },
    Model {
        products: &[0x1951, 0x1A55, 0x1B12],
        name: "ROG Strix Scope RX",
        interface: None,
        ..PLAIN
    },
    SCOPE_RX_TKL,
    Model {
        products: &[0x1A07],
        name: "ROG Strix Scope RX TKL Wireless",
        battery: Some(CHARGE),
        ..SCOPE_RX_TKL
    },
    Model {
        products: &[0x1875, 0x18AF, 0x18CF],
        name: "ROG Strix Flare",
        interface: None,
        size: Size::TufK7,
        ..PLAIN
    },
    Model {
        products: &[0x19FE],
        name: "ROG Strix Flare II",
        ..PLAIN
    },
    Model {
        products: &[0x19FC],
        name: "ROG Strix Flare II Animate",
        ..PLAIN
    },
    Model {
        products: &[0x196B],
        name: "ROG Claymore II",
        interface: None,
        size: Size::Claymore,
        battery: Some(CHARGE),
        paces: SHORT,
        ..PLAIN
    },
    FALCHION,
    Model {
        products: &[0x1A64],
        name: "ROG Falchion Ace",
        interface: None,
        battery: None,
        ..FALCHION
    },
    FALCHION_RX,
    Model {
        products: &[0x1B06],
        name: "ROG Falchion RX Low Profile",
        ..FALCHION_RX
    },
    Model {
        products: &[0x1B7E],
        name: "ROG Falchion Ace HFX",
        battery: None,
        ..FALCHION_RX
    },
    Model {
        products: &[0x1C7D],
        name: "ROG Falchion Ace 75 HE",
        size: Size::Ace75,
        battery: None,
        ..FALCHION_RX
    },
    Model {
        products: &[0x1945],
        name: "TUF Gaming K1",
        interface: Some(2),
        size: Size::Zones,
        paces: [0, 1, 2],
        ..PLAIN
    },
    TUF_K3,
    TUF_K3_GEN_II,
    Model {
        products: &[0x1C60, 0x1C5E],
        name: "TUF Gaming K3 Gen II Hatsune Miku Edition",
        ..TUF_K3_GEN_II
    },
    Model {
        products: &[0x1B3A],
        name: "TX98",
        ..TUF_K3_GEN_II
    },
];

pub(super) fn model(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.products.contains(&product))
}

/// A key without a HID usage: Fn, Copilot, a logo.
const FN: u8 = 0;
/// The columns of one row of lights, then the HID usages there.
type Row = (&'static [u8], &'static [u8]);

#[rustfmt::skip]
const FULL: [Row; 5] = [
    (&[0, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18],
     &[0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48]),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 21, 22],
     &[0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x49, 0x4A, 0x4B,
       0x53, 0x54, 0x55, 0x56]),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 21, 22],
     &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0x4C, 0x4D, 0x4E,
       0x5F, 0x60, 0x61, 0x57]),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 15, 19, 20, 21],
     &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x28, 0x5C, 0x5D, 0x5E]),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 15, 17, 19, 20, 21, 22],
     &[0xE1, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5, 0x52, 0x59, 0x5A, 0x5B, 0x58]),
];
const FULL_BOTTOM: &[u8] = &[
    0xE0, 0xE3, 0xE2, 0x2C, 0xE6, FN, 0x65, 0xE4, 0x50, 0x51, 0x4F, 0x62, 0x63,
];
#[rustfmt::skip]
const SCOPE_II_BOTTOM: Row = (
    &[0, 1, 2, 5, 6, 7, 9, 11, 12, 15, 16, 17, 18, 19, 21],
    &[0xE0, 0xE3, 0xE2, 0x2C, 0x2C, 0x2C, 0xE6, FN, 0x65, 0xE4, 0x50, 0x51, 0x4F, 0x62, 0x63],
);
const FLARE_BOTTOM: Row = (&[0, 2, 3, 6, 9, 11, 12, 15, 16, 17, 18, 19, 21], FULL_BOTTOM);
const K7_BOTTOM: Row = (&[0, 1, 2, 6, 9, 11, 12, 15, 16, 17, 18, 19, 21], FULL_BOTTOM);

#[rustfmt::skip]
const P96: [Row; 5] = [
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
     &[0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x49, 0x4C, 0x4B, 0x4E]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18],
     &[0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x53, 0x54, 0x55, 0x56]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18],
     &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0x5F, 0x60, 0x61, 0x57]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 16, 17],
     &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x28, 0x5C, 0x5D, 0x5E]),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 18],
     &[0xE1, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5, 0x52, 0x59, 0x5A, 0x5B, 0x58]),
];
#[rustfmt::skip]
const P96_BOTTOM: Row = (
    &[0, 1, 2, 5, 6, 7, 10, 11, 12, 13, 14, 15, 16, 17],
    &[0xE0, 0xE3, 0xE2, 0x2C, 0x2C, 0x2C, 0xE6, FN, 0xE4, 0x50, 0x51, 0x4F, 0x62, 0x63],
);
#[rustfmt::skip]
const P96_RX_BOTTOM: Row = (
    &[0, 1, 2, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 16, 17],
    &[0xE0, 0xE3, 0xE2, 0x2C, 0x2C, 0x2C, 0x2C, 0x2C, 0xE6, FN, 0xE4, 0x50, 0x51, 0x4F, 0x62, 0x63],
);

#[rustfmt::skip]
const TUF_K3_ROWS: [Row; 6] = [
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18],
     &[0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x49, 0x4C, 0x4B, 0x4E]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 18], P96[1].1),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 18], P96[2].1),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 14, 15, 16, 17], P96[3].1),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 14, 15, 16, 17, 18], P96[4].1),
    (&[0, 1, 2, 6, 10, 11, 13, 14, 15, 16, 17],
     &[0xE0, 0xE3, 0xE2, 0x2C, FN, 0xE4, 0x50, 0x51, 0x4F, 0x62, 0x63]),
];

#[rustfmt::skip]
const CLAYMORE: [Row; 6] = [
    (&[0, 2, 3, 4, 5, 7, 8, 9, 10, 12, 13, 14, 15, 16, 17, 18], FULL[0].1),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 17, 18],
     &[0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x49, 0x4A, 0x4B]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 17, 18],
     &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0x4C, 0x4D, 0x4E]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13],
     &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x28]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 13, 17],
     &[0xE1, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5, 0x52]),
    (&[0, 1, 2, 4, 9, 10, 11, 13, 16, 17, 18],
     &[0xE0, 0xE3, 0xE2, 0x2C, 0xE6, FN, 0x65, 0xE4, 0x50, 0x51, 0x4F]),
];

const FIFTEEN: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14];
#[rustfmt::skip]
const SMALL: [Row; 3] = [
    (FIFTEEN, &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0x4C]),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 14],
     &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x28, 0x4B]),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
     &[0xE1, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5, 0x52, 0x4E]),
];
const SMALL_BOTTOM: &[u8] = &[0, 1, 2, 6, 9, 10, 11, 12, 13, 14];
const FALCHION_BOTTOM: &[u8] = &[0xE0, 0xE3, 0xE2, 0x2C, 0xE6, FN, 0xE4, 0x50, 0x51, 0x4F];
#[rustfmt::skip]
const FALCHION_ROWS: [Row; 5] = [
    (FIFTEEN, &[0x29, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x49]),
    SMALL[0], SMALL[1], SMALL[2],
    (SMALL_BOTTOM, FALCHION_BOTTOM),
];
#[rustfmt::skip]
const ACE_75: [Row; 6] = [
    (FIFTEEN, &[0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x4A, 0x4D]),
    (FIFTEEN, &[0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x49]),
    SMALL[0], SMALL[1], SMALL[2],
    (SMALL_BOTTOM, &[0xE0, 0xE3, 0xE2, 0x2C, 0xE6, FN, FN, 0x50, 0x51, 0x4F]),
];
/// The Azoth: its last column stands a little apart.
const APART: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15];
#[rustfmt::skip]
const AZOTH_ROWS: [Row; 6] = [
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
     &[0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45]),
    (APART, ACE_75[1].1),
    (APART, SMALL[0].1),
    (&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15], SMALL[1].1),
    (&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15], SMALL[2].1),
    (&[0, 1, 2, 6, 10, 11, 12, 13, 14, 15], FALCHION_BOTTOM),
];

const BACKSLASH: u8 = 0x31;
const QUOTE: u8 = 0x34;
const LEFT_SHIFT: u8 = 0xE1;

/// `(light, HID usage)` of each key: several lights are under a long one, and a usage of 0 is a
/// key that has none.
pub(super) fn keys(size: Size, is_iso: bool) -> Vec<(u8, u8)> {
    let with = |rows: &[Row], bottom: Row| [rows, &[bottom]].concat();
    // The Falchion RX leaves the row of the F keys it does not have.
    let first = u8::from(size == Size::FalchionRx);
    let rows = match size {
        Size::Azoth => AZOTH_ROWS.to_vec(),
        Size::ScopeII => with(&FULL, SCOPE_II_BOTTOM),
        Size::Flare | Size::ScopeTkl => with(&FULL, FLARE_BOTTOM),
        Size::TufK7 | Size::Zones => with(&FULL, K7_BOTTOM),
        Size::Claymore => CLAYMORE.to_vec(),
        Size::P96 => with(&P96, P96_BOTTOM),
        Size::P96Rx => with(&P96, P96_RX_BOTTOM),
        Size::TufK3GenII => TUF_K3_ROWS.to_vec(),
        Size::Falchion | Size::FalchionRx => FALCHION_ROWS.to_vec(),
        Size::Ace75 => ACE_75.to_vec(),
    };
    let mut keys = Vec::new();
    for (row, (columns, usages)) in (first..).zip(rows) {
        for (&column, &usage) in columns.iter().zip(usages) {
            let light = |column: u8| 8 * column + row;
            let is_missing =
                size == Size::ScopeTkl && (column > 18 || matches!(usage, 0x46..=0x48)) || is_iso && usage == BACKSLASH;
            if is_missing {
                continue;
            }
            // The key an ISO Claymore has more moves those of its row.
            let is_moved = is_iso && size == Size::Claymore && matches!(column, 1..=10) && light(column) & 7 == 4;
            keys.push((light(column + u8::from(is_moved)), usage));
            let after = if size == Size::TufK3GenII { 2 } else { 1 };
            match usage {
                QUOTE if is_iso => keys.push((light(column + after), 0x32)),
                LEFT_SHIFT if is_iso => keys.push((light(1), 0x64)),
                _ => {}
            }
        }
    }
    if size == Size::ScopeII {
        // Its logo.
        keys.push((0xA0, FN));
    }
    keys
}
