//! The models: what the device says is only its number.

/// WLMouse's vendor number, the one several makers share, and Lamzu's own.
pub const WLMOUSE: u16 = 0x36A7;
pub const ODM: u16 = 0x373E;
pub const LAMZU: u16 = 0x37B0;
pub const HITSCAN: u16 = 0x3770;
pub(super) use super::super::compx::G_WOLVES;

const UP_TO_1K: &[i32] = &[125, 250, 500, 1000];
const FROM_500: &[i32] = &[500, 1000, 2000, 4000, 8000];
const ALL: &[i32] = &[125, 250, 500, 1000, 2000, 4000, 8000];
const TWO: &[i32] = &[500, 1000];

/// Whose program these mice have: the settings are not all the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Common,
    /// WLMouse's second generation: more settings.
    V2,
    Hitscan,
    GWolves,
}

#[derive(Debug, Clone, Copy)]
pub struct Model {
    pub maker: &'static str,
    pub name: &'static str,
    /// Who takes its commands: some, by their cable, are where a receiver would be.
    pub target: u8,
    /// Lowest, highest, by how much.
    pub dpi: (i32, i32, i32),
    pub steps: u8,
    pub rates: &'static [i32],
    pub lowest_lift: i32,
    pub has_hyper: bool,
    pub kind: Kind,
}

const fn base(maker: &'static str, name: &'static str, rates: &'static [i32], max_dpi: i32) -> Model {
    Model {
        maker,
        name,
        target: 2,
        dpi: (50, max_dpi, 50),
        steps: 6,
        rates,
        lowest_lift: 7,
        has_hyper: true,
        kind: Kind::Common,
    }
}

const WLMOUSE_MODELS: &[(&[u16], &str)] = &[
    (&[0xA860, 0xA861], "Beast G"),
    (&[0xA863, 0xA864], "Huan"),
    (&[0xA866, 0xA867], "Beast Miao"),
    (&[0xA868, 0xA869], "Beast Mini Pro"),
    (&[0xA870, 0xA871], "Beast X Pro"),
    (&[0xA872, 0xA873], "Strider"),
    (&[0xA874, 0xA875], "Ying"),
    (&[0xA878, 0xA879], "Sword X"),
    (&[0xA880, 0xA881], "Beast Max"),
    (&[0xA883, 0xA884], "Beast X"),
    (&[0xA885, 0xA886], "Beast Mini"),
];
/// Its receiver for any of them, up to 1000 Hz.
const WLMOUSE_RECEIVER: u16 = 0xA882;

/// Lamzu's: up to 1000 Hz, faster, and the newest, faster with a 50,000 DPI sensor.
const LAMZU_1K: &[(&[u16], &str)] = &[
    (&[0x0003], "1K receiver"),
    (&[0x0005, 0x000B], "Tachi"),
    (&[0x0007, 0x000D], "Paro Aurora"),
    (&[0x0009, 0x000F], "Inca 8K"),
    (&[0x0011, 0x0013], "Maya"),
    (&[0x0017, 0x0019], "Thorn"),
    (&[0x001C], "Tachi Lite"),
    (&[0x001F], "Maya X V2"),
    (&[0x0021], "Thorn V2"),
    (&[0x0025], "Atlantis OG Champion"),
    (&[0x0028, 0x002B], "Atlantis Mini"),
];
const LAMZU_8K: &[(&[u16], &str)] = &[
    (&[0x0001], "8K receiver"),
    (&[0x000C], "Tachi"),
    (&[0x000E], "Paro Aurora"),
    (&[0x0010], "Inca 8K"),
    (&[0x0015, 0x003C], "Maya"),
    (&[0x001B], "Thorn"),
    (&[0x001E], "Tachi Lite"),
    (&[0x0023], "Thorn V2"),
    (&[0x0027], "Atlantis OG Champion"),
    (&[0x002A, 0x003E, 0x003F], "Atlantis Mini"),
    (&[0x002C], "Maya M"),
    (&[0x0034, 0x0038], "DM198"),
    (&[0x003A, 0x003B], "Maya X"),
];
const LAMZU_50K: &[(&[u16], &str)] = &[
    (&[0x002E, 0x0036, 0x0048], "8K receiver"),
    (&[0x0030, 0x0032, 0x0040], "Thorn V2"),
    (&[0x0042], "Orcus"),
    (&[0x0044], "Maya X"),
    (&[0x0046, 0x0054], "Atlantis Mini"),
    (&[0x0050], "Maya"),
    (&[0x0052], "Maya M"),
    (&[0x0056], "Orcus V2"),
    (&[0x0058], "LX11"),
    (&[0x005A], "Inca V2"),
];

const HITSCAN_MODELS: &[(&[u16], &str)] = &[
    (&[0x0136], "Hyperlight X"),
    (&[0x0194], "Hyperlight N"),
    (&[0x0300], "Hyperlight"),
];

const G_WOLVES_MODELS: &[(&[u16], &str)] = &[
    (&[0x3808, 0x3817], "HTM Plus"),
    (&[0x6808, 0x6817], "HSK Pro 2.0"),
    (&[0x5608, 0x5617], "HTX Ultra"),
    (&[0x3608, 0x3617], "Fenrir Pro"),
];

fn name(table: &[(&[u16], &'static str)], product: u16) -> Option<&'static str> {
    table
        .iter()
        .find(|(products, _)| products.contains(&product))
        .map(|(_, name)| *name)
}

pub fn model(vendor: u16, product: u16) -> Option<Model> {
    match vendor {
        WLMOUSE => wlmouse(product),
        LAMZU => name(LAMZU_1K, product)
            .map(|name| base("Lamzu", name, UP_TO_1K, 30_000))
            .or_else(|| name(LAMZU_8K, product).map(|name| base("Lamzu", name, FROM_500, 30_000)))
            .or_else(|| name(LAMZU_50K, product).map(|name| base("Lamzu", name, FROM_500, 50_000))),
        ODM => shared(product),
        HITSCAN => name(HITSCAN_MODELS, product).map(|name| Model {
            steps: 4,
            kind: Kind::Hitscan,
            ..base("Hitscan", name, FROM_500, 30_000)
        }),
        G_WOLVES => name(G_WOLVES_MODELS, product).map(|name| Model {
            steps: 7,
            has_hyper: false,
            kind: Kind::GWolves,
            ..base("G-Wolves", name, ALL, 30_000)
        }),
        _ => None,
    }
}

fn wlmouse(product: u16) -> Option<Model> {
    let of = |name, rates| base("WLMouse", name, rates, 30_000);
    match product {
        0xA856 | 0xA857 => Some(Model {
            dpi: (50, 50_000, 1),
            kind: Kind::V2,
            ..of("Beast X V2", ALL)
        }),
        WLMOUSE_RECEIVER => Some(of("1K receiver", UP_TO_1K)),
        _ => name(WLMOUSE_MODELS, product).map(|name| of(name, ALL)),
    }
}

/// The makers that share a vendor number.
fn shared(product: u16) -> Option<Model> {
    let vancer = |name, rates, max_dpi| Model {
        steps: 5,
        has_hyper: false,
        ..base("Vancer", name, rates, max_dpi)
    };
    let by_cable = |model| Model { target: 0, ..model };
    Some(match product {
        0x0016 => base("Lamzu", "Maya X V2", FROM_500, 30_000),
        0x001C | 0x001D => base("Lamzu", "Maya X", UP_TO_1K, 30_000),
        0x001E => base("Lamzu", "Maya X", FROM_500, 30_000),
        0x0098 | 0x0099 => base("RAWM", "Leviathan V4 GT", ALL, 45_000),
        0x006A => by_cable(base("CRDRAKO", "KO-ONE", ALL, 30_000)),
        0x006B => base("CRDRAKO", "KO-ONE", ALL, 30_000),
        0x0032 => by_cable(base("LunaFury", "LUNA33", UP_TO_1K, 30_000)),
        0x0033 => base("LunaFury", "LUNA33", ALL, 30_000),
        0x0054 => by_cable(Model {
            steps: 5,
            ..base("LunaFury", "TYPE33", ALL, 30_000)
        }),
        0x0084 => Model {
            steps: 5,
            ..base("LunaFury", "TYPE33", ALL, 30_000)
        },
        0x0046 => base("Attack Shark", "R5 Ultra", UP_TO_1K, 42_000),
        0x0047 => base("Attack Shark", "R5 Ultra", ALL, 42_000),
        0x0021 => base("Attack Shark", "R6", UP_TO_1K, 42_000),
        0x0022 => base("Attack Shark", "R6", ALL, 42_000),
        0x003A => base("Attack Shark", "R8", UP_TO_1K, 42_000),
        0x003B => base("Attack Shark", "R8", ALL, 42_000),
        0x0066 => vancer("Akitsu Medium 3950", TWO, 30_000),
        0x0067 => vancer("Akitsu Medium 3950", FROM_500, 30_000),
        0x0009 | 0x000A => Model {
            lowest_lift: 10,
            ..vancer("Akitsu 3395", if product == 0x0009 { TWO } else { FROM_500 }, 26_000)
        },
        0x003C | 0x003D => Model {
            maker: "Unius",
            ..vancer("Black Lotus", if product == 0x003C { TWO } else { FROM_500 }, 26_000)
        },
        _ => return None,
    })
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    model(vendor, product).is_some()
}
