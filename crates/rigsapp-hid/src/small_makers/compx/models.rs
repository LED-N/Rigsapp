//! The models that speak CompX's protocol: they say who they are by two numbers, the maker's and
//! the model's, which start again for each USB vendor.

use super::Who;
use super::dpi::Scale;

pub const COMPX: u16 = 0x3554;
pub const PULSAR: u16 = 0x3710;
pub const ATK: u16 = 0x373B;
pub const G_WOLVES: u16 = 0x33E4;
pub const ENDGAME: u16 = 0x3367;
/// Areson's, used by several makers for their first wireless mice.
pub const ARESON: u16 = 0x25A7;

pub const DAREU: u16 = 0x260D;
/// Only its SABRE v2 PRO: every other Corsair speaks another protocol.
pub const CORSAIR: u16 = 0x1B1C;

/// What some have and others do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extra {
    /// Four profiles.
    Profiles,
    /// Each DPI step has its colour.
    Colours,
    DpiLight,
    LightsOffMoving,
    /// The sensor at its fastest all the time.
    Performance,
    Hyper,
    /// Two ways of running the sensor.
    LowPower,
    /// Three of them.
    SensorMode,
    AngleTuning,
    /// The wheel ignores a turn the other way for a moment.
    WheelGuard,
    LongRange,
    ReceiverLight,
    /// Magnetic clicks.
    Magnetic,
    SleepTwice,
    NoDpiButton,
    /// Saves its settings only when its profile changes.
    Flushes,
    /// Must be told that a program talks to it.
    Held,
    /// Only its speed, its report rate and its sleep are known.
    Basic,
}
use Extra::*;

#[derive(Debug, Clone)]
pub struct Model {
    pub maker: &'static str,
    pub name: String,
    pub scale: Scale,
    pub dpi: (i32, i32),
    pub steps: u8,
    pub max_rate: i32,
    /// The code of each height, in tenths of a millimetre.
    pub lift: &'static [(u8, i32)],
    pub max_debounce: i32,
    /// By ten seconds.
    pub sleep: &'static [u8],
    pub sleep_at: u32,
    pub extras: &'static [Extra],
}

impl Model {
    pub fn has(&self, extra: Extra) -> bool {
        self.extras.contains(&extra)
    }
}

/// Older sensors.
const TWO_HEIGHTS: &[(u8, i32)] = &[(1, 10), (2, 20)];
/// PAW3950.
const THREE_HEIGHTS: &[(u8, i32)] = &[(3, 7), (1, 10), (2, 20)];
/// PAW3955.
const FIVE_HEIGHTS: &[(u8, i32)] = &[(1, 7), (2, 9), (3, 12), (4, 14), (5, 16)];
/// ATK's best sensors: a tenth at a time.
const ATK_HEIGHTS: &[(u8, i32)] = &[
    (1, 7),
    (2, 8),
    (3, 9),
    (4, 10),
    (5, 11),
    (6, 12),
    (7, 13),
    (8, 14),
    (9, 15),
    (10, 16),
    (11, 17),
];

const SLEEP: &[u8] = &[1, 3, 6, 12, 30, 60, 90];
const SLEEP_AT: u32 = 173;

const BASE: Model = Model {
    maker: "",
    name: String::new(),
    scale: Scale::Flat50,
    dpi: (50, 26_000),
    steps: 8,
    max_rate: 8000,
    lift: TWO_HEIGHTS,
    max_debounce: 15,
    sleep: SLEEP,
    sleep_at: SLEEP_AT,
    extras: &[],
};

fn named(maker: &'static str, name: impl Into<String>) -> Model {
    Model {
        maker,
        name: name.into(),
        ..BASE
    }
}

/// The USB products of the CompX vendor id that are ATK's, VXE's or VGN's.
const ATK_PRODUCTS: [u16; 7] = [0xF502, 0xF506, 0xF50A, 0xF58A, 0xF58C, 0xF58E, 0xF58F];
/// The first receiver of the VXE R1 SE keeps the settings in another way.
pub const OTHER_RECEIVER: (u16, u16) = (ATK, 0x1085);

pub fn is_atk(vendor: u16, product: u16) -> bool {
    vendor == ATK || vendor == COMPX && ATK_PRODUCTS.contains(&product)
}

/// Endgame Gear's wireless mice: not its wired 8K ones, which speak something else.
const ENDGAME_PRODUCTS: [(u16, &str); 7] = [
    (0x1962, "OP1we"),
    (0x1972, "OP1we"),
    (0x1961, "OP1we"),
    (0x1970, "OP1we"),
    (0x1960, "XM2we"),
    (0x1968, "XM2we"),
    (0x1982, "XM2we"),
];

/// Whether this product may be one of these mice.
pub fn is_known(vendor: u16, product: u16) -> bool {
    match vendor {
        COMPX => {
            ATK_PRODUCTS.contains(&product) || COMPX_PRODUCTS.iter().any(|(products, _)| products.contains(&product))
        }
        // Pulsar's other mice have a protocol each.
        PULSAR => ![0x5405, 0x7401, 0x3404, 0x3409, 0x3410, 0x5402, 0x5403].contains(&product),
        DAREU => DAREU_PRODUCTS.iter().any(|(known, ..)| *known == product),
        CORSAIR => SABRE_PRODUCTS.iter().any(|(known, _)| *known == product),
        ATK => (vendor, product) != OTHER_RECEIVER,
        G_WOLVES => G_WOLVES_PRODUCTS.iter().any(|(known, _)| *known == product) || product == G_WOLVES_RECEIVER,
        ENDGAME => ENDGAME_PRODUCTS.iter().any(|(known, _)| *known == product),
        ARESON => matches!(product, 0xFA7B | 0xFA7C),
        _ => false,
    }
}

/// The mouse is asked by feature reports, and answers by input ones.
pub fn by_feature(vendor: u16) -> bool {
    matches!(vendor, ENDGAME | ARESON)
}

/// The product, whether it is the Wing, and the highest rate of this connection.
const DAREU_PRODUCTS: [(u16, bool, i32); 4] = [
    (0x1117, false, 1000),
    (0x1114, false, 4000),
    (0x1196, true, 8000),
    (0x1154, true, 8000),
];

/// Whether these are told apart by their USB number: they are not asked who they are.
pub fn is_told_by_number(vendor: u16) -> bool {
    matches!(vendor, DAREU | CORSAIR)
}

pub fn by_number(vendor: u16, product: u16) -> Option<Model> {
    match vendor {
        DAREU => dareu(product),
        CORSAIR => sabre(product),
        _ => None,
    }
}

/// By cable, then by receiver.
const SABRE_PRODUCTS: [(u16, &str); 6] = [
    (11048, "SABRE v2 PRO"),
    (11049, "SABRE v2 PRO MG"),
    (11045, "SABRE v2 PRO CF"),
    (11050, "SABRE v2 PRO"),
    (11060, "SABRE v2 PRO MG"),
    (11061, "SABRE v2 PRO CF"),
];

/// Its three lift-off heights have codes of their own, and nothing says how high they are.
fn sabre(product: u16) -> Option<Model> {
    let (_, name) = SABRE_PRODUCTS.iter().find(|(known, _)| *known == product)?;
    Some(Model {
        dpi: (100, 33_000),
        steps: 5,
        lift: &[],
        sleep: &[6, 18, 30, 60, 120, 180, 240],
        extras: &[NoDpiButton],
        ..named("Corsair", *name)
    })
}

fn dareu(product: u16) -> Option<Model> {
    let &(_, is_wing, max_rate) = DAREU_PRODUCTS.iter().find(|(known, ..)| *known == product)?;
    let model = Model {
        steps: 5,
        max_rate,
        lift: &[],
        sleep: &[0, 6, 18, 30, 60, 120, 180, 240],
        ..named("Dareu", if is_wing { "A950 Wing" } else { "A950 PRO Mg" })
    };
    Some(if is_wing {
        Model {
            dpi: (100, 30_000),
            extras: &[Basic, NoDpiButton],
            ..model
        }
    } else {
        Model {
            dpi: (100, 26_000),
            extras: &[Basic, DpiLight],
            ..model
        }
    })
}

/// Receivers that several models share: their name says nothing of the mouse.
const G_WOLVES_RECEIVER: u16 = 0x3854;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Brand {
    Lamzu,
    Scyrox,
    /// Scyrox's or Attack Shark's, by the maker's number.
    ScyroxV8s,
    Zaopin,
    Teevolution,
    Fantech,
    Vgn,
    GravaStar,
    Noir,
    Redragon,
    PulsarNordic,
}

const COMPX_PRODUCTS: [(&[u16], Brand); 11] = [
    (&[0xF50F, 0xF50D, 0xF510], Brand::Lamzu),
    (&[0xF5F6, 0xF5F7], Brand::Scyrox),
    (&[0xF515, 0xF517], Brand::ScyroxV8s),
    (&[0xF524, 0xF526, 0xF527], Brand::Zaopin),
    (&[0xF520, 0xF523, 0xF5BB, 0xF522], Brand::Teevolution),
    (&[0xF521], Brand::Fantech),
    (&[0xFB56, 0xFB57], Brand::Vgn),
    (&[0xF54B, 0xF575, 0xF548, 0xF577, 0xF576, 0xF549], Brand::GravaStar),
    (&[0xF500], Brand::Noir),
    (&[0xFB35, 0xFB36], Brand::Redragon),
    (&[0xF507, 0xF508, 0xF509], Brand::PulsarNordic),
];

pub fn model(vendor: u16, product: u16, who: Who, usb_name: Option<&str>) -> Option<Model> {
    match vendor {
        COMPX => {
            let (_, brand) = COMPX_PRODUCTS
                .iter()
                .find(|(products, _)| products.contains(&product))?;
            compx(*brand, who)
        }
        PULSAR => Some(Model {
            scale: Scale::By10,
            dpi: (10, 32_000),
            lift: THREE_HEIGHTS,
            extras: &[Performance, LightsOffMoving, SleepTwice, Held],
            ..named("Pulsar", pulsar_name(who).or(usb_name).unwrap_or("Pulsar"))
        }),
        G_WOLVES => {
            let name = if product == G_WOLVES_RECEIVER {
                g_wolves_name(who.mid)?
            } else {
                G_WOLVES_PRODUCTS.iter().find(|(known, _)| *known == product)?.1
            };
            Some(Model {
                lift: THREE_HEIGHTS,
                sleep: &[],
                extras: if name == "HTS Plus Pro" {
                    &[NoDpiButton, Magnetic, Held]
                } else {
                    &[NoDpiButton, Held]
                },
                ..named("G-Wolves", name)
            })
        }
        ENDGAME => {
            let (_, name) = ENDGAME_PRODUCTS.iter().find(|(known, _)| *known == product)?;
            Some(Model {
                dpi: (50, 12_800),
                steps: 4,
                max_rate: 1000,
                ..named("Endgame Gear", *name)
            })
        }
        ARESON => Some(match (who.cid, who.mid) {
            (0x2A, 2) => Model {
                dpi: (100, 26_000),
                max_rate: 1000,
                extras: &[Performance, Held],
                ..named("Fallen", "Pantera Pro")
            },
            (0x27, 1) => Model {
                steps: 5,
                max_rate: 1000,
                sleep: &[],
                extras: &[Colours, Held],
                ..named("Lamzu", "Atlantis OG")
            },
            (0x08, 7) => Model {
                steps: 6,
                max_rate: 1000,
                extras: &[Colours, LightsOffMoving, Held],
                ..named("Ardor Gaming", "Ulta")
            },
            (0x57 | 0, _) => Model {
                dpi: (50, 20_000),
                max_rate: 1000,
                extras: &[Performance, SleepTwice, Held],
                ..named("Pulsar", usb_name.unwrap_or("X2 Wireless"))
            },
            _ => return None,
        }),
        _ => None,
    }
}

fn compx(brand: Brand, who: Who) -> Option<Model> {
    let Who { cid, mid, .. } = who;
    Some(match brand {
        Brand::Lamzu => Model {
            sleep: &[1, 3, 6, 30, 60, 180],
            extras: &[Profiles, Colours, LightsOffMoving, Performance, Hyper, Held],
            ..match (cid, mid) {
                (0x0B, 1) => named("Lamzu", "Atlantis OG V2"),
                (0x0B, 2) => named("Lamzu", "Atlantis Mini"),
                (0x0B, 3) => named("Lamzu", "Thorn"),
                (0x0B, 4) => named("Lamzu", "Maya"),
                (0x0B, 5) => named("Lamzu", "Paro"),
                (9, _) => named("Lamzu", "R'lyeh"),
                _ => named("Lamzu", "Lamzu"),
            }
        },
        Brand::Scyrox => Model {
            scale: Scale::By50,
            dpi: (50, 30_000),
            steps: 5,
            lift: THREE_HEIGHTS,
            max_debounce: 30,
            extras: &[AngleTuning, Performance, SleepTwice, Held],
            ..named("Scyrox", if matches!(mid, 2 | 12 | 13) { "V6" } else { "V8" })
        },
        Brand::ScyroxV8s if cid == 0x7C => Model {
            scale: Scale::Wide,
            dpi: (50, if mid == 0x13 { 60_000 } else { 52_000 }),
            lift: FIVE_HEIGHTS,
            extras: if mid == 0x13 {
                &[AngleTuning, LowPower, Performance, LongRange, DpiLight, Colours, Held]
            } else {
                &[AngleTuning, Performance, Held]
            },
            ..named(
                "Attack Shark",
                match mid {
                    0x0E => "RS3 Ultra",
                    0x13 => "V2 Air",
                    _ => return None,
                },
            )
        },
        Brand::ScyroxV8s => Model {
            scale: Scale::Wide,
            dpi: (50, 50_000),
            steps: 5,
            lift: FIVE_HEIGHTS,
            extras: &[AngleTuning, Performance, SleepTwice, Held],
            ..named("Scyrox", "V8S")
        },
        Brand::Zaopin => {
            let (name, dpi, lift) = match mid {
                1 => ("Z1 Pro", 26_000, TWO_HEIGHTS),
                2 | 11 => ("Z2", 26_000, TWO_HEIGHTS),
                3 => ("Z2 Mini", 26_000, TWO_HEIGHTS),
                4 => ("Z1 Pro Max", 30_000, THREE_HEIGHTS),
                5 => ("Z2 Max", 30_000, THREE_HEIGHTS),
                6 => ("Z2 Mini Max", 30_000, THREE_HEIGHTS),
                _ => return None,
            };
            Model {
                dpi: (50, dpi),
                lift,
                sleep: &[],
                extras: &[Held],
                ..named("Zaopin", name)
            }
        }
        Brand::Teevolution => Model {
            scale: Scale::By50,
            dpi: (50, 42_000),
            steps: 4,
            lift: THREE_HEIGHTS,
            max_debounce: 20,
            sleep: &[1, 3, 6, 12, 30, 60, 180],
            extras: &[Profiles, DpiLight, Colours, LowPower, Performance, Held],
            ..named("Teevolution", "Terra Pro")
        },
        Brand::Fantech => Model {
            max_rate: 4000,
            extras: &[Performance, Held],
            ..named("Fantech", "Helios II Pro")
        },
        Brand::Vgn => Model {
            lift: THREE_HEIGHTS,
            max_debounce: 30,
            extras: &[Performance, Held],
            ..named("VGN", "Dragonfly F2")
        },
        Brand::GravaStar => Model {
            scale: if mid > 2 { Scale::By50 } else { Scale::Flat50 },
            dpi: (50, if mid > 2 { 32_000 } else { 26_000 }),
            lift: if mid > 2 { THREE_HEIGHTS } else { TWO_HEIGHTS },
            sleep: &[1, 3, 6, 12, 18, 30, 60, 90],
            extras: &[Performance, Held],
            ..named("GravaStar", "Mercury")
        },
        Brand::Noir => Model {
            dpi: (400, 12_000),
            steps: 7,
            max_rate: 1000,
            lift: &[],
            sleep: &[],
            extras: &[Colours, Held],
            ..named("Noir", "M1 NEX")
        },
        Brand::Redragon => Model {
            scale: Scale::Om76,
            dpi: (10, 45_000),
            steps: 5,
            extras: &[Profiles, Colours, Held],
            ..named("Redragon", "M933 ULT")
        },
        Brand::PulsarNordic => Model {
            max_rate: 4000,
            // Where the others keep something else.
            sleep_at: 183,
            extras: &[LightsOffMoving, Held],
            ..named("Pulsar", nordic_name(mid)?)
        },
    })
}

fn nordic_name(mid: u8) -> Option<&'static str> {
    Some(match mid {
        1 => "Xlite Wireless",
        2 => "Xlite Mini Wireless",
        3 | 5 => "X2 Mini Wireless",
        4 | 6 => "X2 Wireless",
        7 | 0x10 | 0x11 => "Xlite V3",
        8 => "X2A Wireless",
        9 => "X2A Mini Wireless",
        0x0A => "X2 V2 Wireless",
        0x0B => "X2 V2 Mini Wireless",
        0x0C => "X2H Wireless",
        0x0D => "X2H Mini Wireless",
        0x0E => "Xlite V3 Mini",
        0x0F => "Xlite V3 Large",
        0x12..=0x15 => "X2 Custom",
        _ => return None,
    })
}

/// Special editions have the name of their model.
fn pulsar_name(who: Who) -> Option<&'static str> {
    if who.cid != 0x57 {
        return None;
    }
    Some(match who.mid {
        0x01..=0x06 | 0x09 | 0x0A | 0x0C..=0x10 | 0x2B | 0x2C | 0x52 | 0x55 | 0x56 | 0x5F | 0x60 | 0x82..=0x84 => {
            "X2 CrazyLight Mini"
        }
        0x07 | 0x25 | 0x28 => "TenZ Signature Edition",
        0x08 => "TenZ",
        0x0B | 0x2D..=0x42 => "X VSPO!",
        0x11 | 0x12 | 0x74 => "Xlite CrazyLight Mini",
        0x13 | 0x14 | 0x66 => "X3 CrazyLight Mini",
        0x15 | 0x16 => "X3 LHD CrazyLight Mini",
        0x17 | 0x18 | 0x61 | 0x75 => "X2H CrazyLight Mini",
        0x19 | 0x1A | 0x69 => "X2N CrazyLight Mini",
        0x1B | 0x29 | 0x2A | 0x46 | 0x4F..=0x51 | 0x53 | 0x54 | 0x57..=0x5A | 0x6D => "X2 CrazyLight Medium",
        0x1D | 0x4C | 0x62 | 0x77 => "X2H CrazyLight Medium",
        0x22 | 0x47 | 0x76 => "Xlite CrazyLight Medium",
        0x24 | 0x43 | 0x7E => "X2F",
        0x26 => "JV-X",
        0x27 => "Susanto-X",
        0x44 | 0x45 | 0x64 => "ZywOo The Chosen Mouse Gen.2",
        0x48 | 0x49 | 0x67 => "X3 CrazyLight Medium",
        0x4A | 0x4B | 0x68 => "X3 LHD CrazyLight Medium",
        0x4D | 0x4E | 0x6A => "X2N CrazyLight Medium",
        0x5B | 0x7F..=0x81 => "eS FS-1",
        0x5C => "BUZZ-X",
        0x5D => "STA-X",
        0x5E => "CARPE-X",
        0x63 => "Jinggg-X",
        0x65 => "Feinmann F01",
        0x6B | 0x6E => "TenZ 2.0 Mini",
        0x7A | 0x7B => "TenZ 2.0 Medium",
        0x70 | 0x78 => "Susanto-X 2.0 Large",
        0x7C | 0x7D => "Susanto-X 2.0 Medium",
        0x85 | 0x86 => "ZywOo The Chosen Mouse Gen.3 Mini",
        0x87 | 0x88 => "ZywOo The Chosen Mouse Gen.3 Medium",
        0x92 => "X2 CrazyLight 2 Mini",
        0x93 => "X2 CrazyLight 2 Medium",
        _ => return None,
    })
}

fn g_wolves_name(mid: u8) -> Option<&'static str> {
    Some(match mid {
        2 | 8 => "HTS Plus",
        4 | 6 => "Lycan",
        5 | 7 => "HTX Ultra",
        9 => "Fenrir Pro",
        10 => "HTX Mini",
        11 => "HTS Plus Pro",
        12 => "WARG",
        13 => "HTX Mini Asym",
        17 => "Fenrir Asym",
        _ => return None,
    })
}

const G_WOLVES_PRODUCTS: [(u16, &str); 12] = [
    (0x5618, "HTX Ultra"),
    (0x5619, "HTX Ultra"),
    (0x5219, "HTS Plus Pro"),
    (0x5418, "HTS Plus"),
    (0x5419, "HTS Plus"),
    (0x4718, "Lycan"),
    (0x4719, "Lycan"),
    (0x3619, "Fenrir Pro"),
    (0x2719, "HTX Mini"),
    (0x4219, "WARG"),
    (0x2619, "HTX Mini Asym"),
    (0x3519, "Fenrir Asym"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sensor {
    P3950Ultra,
    P3950,
    P3950DM,
    P3395Ultra,
    P3395,
    P3395SE,
    P3315,
    P3311,
    Core26k,
    P3955Master,
}

struct AtkModel {
    vendor: u16,
    who: (u8, u8),
    maker: &'static str,
    name: &'static str,
    sensor: Sensor,
    has_colours: bool,
    has_long_range: bool,
}

const fn atk(
    vendor: u16,
    who: (u8, u8),
    maker: &'static str,
    name: &'static str,
    sensor: Sensor,
    has_colours: bool,
    has_long_range: bool,
) -> AtkModel {
    AtkModel {
        vendor,
        who,
        maker,
        name,
        sensor,
        has_colours,
        has_long_range,
    }
}

pub fn atk_model(vendor: u16, cid: u8, mid: u8) -> Option<Model> {
    let known = ATK_MODELS
        .iter()
        .find(|known| known.vendor == vendor && known.who == (cid, mid))?;
    let (scale, dpi) = match known.sensor {
        Sensor::P3950Ultra => (Scale::By10, (10, 42_000)),
        Sensor::P3950 | Sensor::P3950DM => (Scale::By50, (50, 36_000)),
        Sensor::P3395Ultra | Sensor::P3395 => (Scale::By50, (100, 30_000)),
        Sensor::P3395SE => (Scale::Holes, (200, 18_000)),
        Sensor::P3315 => (Scale::From(200), (200, 16_000)),
        Sensor::P3311 => (Scale::From(200), (200, 15_000)),
        Sensor::Core26k => (Scale::By50, (50, 26_000)),
        Sensor::P3955Master => (Scale::Wide, (50, 40_000)),
    };
    let is_r1 = known.maker == "VXE" && known.name.starts_with("R1");
    // The makers' first mice, and the newest ones.
    let lift = match known.sensor {
        _ if is_r1 => TWO_HEIGHTS,
        Sensor::P3950 | Sensor::P3950DM => THREE_HEIGHTS,
        Sensor::P3950Ultra | Sensor::P3955Master | Sensor::P3395Ultra => ATK_HEIGHTS,
        _ => TWO_HEIGHTS,
    };
    let extras: &'static [Extra] = match (cid, known.has_colours, known.has_long_range) {
        (1, false, _) => &[
            Profiles,
            AngleTuning,
            SensorMode,
            WheelGuard,
            LongRange,
            DpiLight,
            ReceiverLight,
            Flushes,
        ],
        (1, true, _) => &[
            Profiles,
            AngleTuning,
            SensorMode,
            WheelGuard,
            LongRange,
            Colours,
            DpiLight,
            ReceiverLight,
            Flushes,
        ],
        (_, true, true) => &[Profiles, AngleTuning, Performance, LongRange, Colours, DpiLight],
        (_, true, false) => &[Profiles, AngleTuning, Performance, Colours, DpiLight],
        (_, false, true) => &[Profiles, AngleTuning, Performance, LongRange, DpiLight],
        (_, false, false) => &[Profiles, AngleTuning, Performance, DpiLight],
    };
    Some(Model {
        scale,
        dpi,
        steps: if is_r1 { 8 } else { 6 },
        lift,
        max_debounce: if is_r1 { 20 } else { 15 },
        sleep: &[3, 6, 12, 18, 30, 60, 120, 180],
        extras,
        ..named(known.maker, known.name)
    })
}

/// The products of the maker's own software, by its two numbers.
#[rustfmt::skip]
const ATK_MODELS: [AtkModel; 165] = [
    atk(0x3554, (2, 1), "VGN", "Dragonfly F1 Pro", Sensor::P3395, true, true),
    atk(0x3554, (2, 104), "VGN", "Dragonfly F1 Pro", Sensor::P3395, true, true),
    atk(0x3554, (2, 2), "VGN", "Dragonfly F1 Pro", Sensor::P3395, true, true),
    atk(0x3554, (2, 106), "VGN", "Dragonfly F1 MOBA", Sensor::P3395, true, true),
    atk(0x3554, (2, 33), "VGN", "Dragonfly F1 MOBA", Sensor::P3395, true, true),
    atk(0x3554, (2, 5), "VGN", "Dragonfly F1 MOBA", Sensor::P3395, true, true),
    atk(0x3554, (2, 6), "VGN", "Dragonfly F1 MOBA", Sensor::P3395, true, true),
    atk(0x3554, (2, 48), "VGN", "Dragonfly F1 Pro Max Elden", Sensor::P3395, true, true),
    atk(0x3554, (2, 52), "VGN", "Dragonfly F1 Pro Max JOJO", Sensor::P3395, true, true),
    atk(0x3554, (2, 105), "VGN", "Dragonfly F1 Pro Max", Sensor::P3395, true, true),
    atk(0x3554, (2, 3), "VGN", "Dragonfly F1 Pro Max", Sensor::P3395, true, true),
    atk(0x3554, (2, 4), "VGN", "Dragonfly F1 Pro Max", Sensor::P3395, true, true),
    atk(0x3554, (2, 20), "VGN", "Dragonfly F1S", Sensor::P3395, true, true),
    atk(0x3554, (2, 19), "VGN", "Dragonfly F1S", Sensor::P3395, true, true),
    atk(0x3554, (2, 27), "VXE", "R1 Pro Max", Sensor::P3395, true, true),
    atk(0x3554, (2, 28), "VXE", "R1 Pro Max", Sensor::P3395, true, true),
    atk(0x3554, (2, 34), "VXE", "R1 Pro Max", Sensor::P3395, true, true),
    atk(0x3554, (2, 7), "VXE", "R1 Pro", Sensor::P3395, true, true),
    atk(0x3554, (2, 8), "VXE", "R1 Pro", Sensor::P3395, true, true),
    atk(0x3554, (2, 116), "VXE", "R1 SE+", Sensor::P3395SE, true, true),
    atk(0x3554, (2, 31), "VXE", "R1 SE+", Sensor::P3395SE, true, true),
    atk(0x3554, (2, 32), "VXE", "R1 SE+", Sensor::P3395SE, true, true),
    atk(0x3554, (2, 29), "VXE", "R1 SE", Sensor::P3395SE, true, true),
    atk(0x3554, (2, 30), "VXE", "R1 SE", Sensor::P3395SE, true, true),
    atk(0x3554, (2, 11), "VXE", "R1", Sensor::P3395, true, true),
    atk(0x3554, (2, 12), "VXE", "R1", Sensor::P3395, true, true),
    atk(0x373B, (2, 36), "ATK", "F1 Pro", Sensor::P3950, true, true),
    atk(0x373B, (2, 37), "ATK", "F1 Pro Max", Sensor::P3950, true, true),
    atk(0x373B, (2, 38), "ATK", "X1 Pro", Sensor::P3950, true, true),
    atk(0x373B, (2, 39), "ATK", "X1 Pro Max", Sensor::P3950, true, true),
    atk(0x373B, (2, 40), "ATK", "Z1 Pro", Sensor::P3950, true, true),
    atk(0x373B, (2, 41), "ATK", "Z1 Pro Max", Sensor::P3950, true, true),
    atk(0x373B, (2, 42), "ATK", "F1 Ultimate", Sensor::P3950Ultra, false, true),
    atk(0x373B, (2, 43), "ATK", "X1 Ultra", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 44), "ATK", "FIERCE X", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 45), "ATK", "F1 Ultra", Sensor::P3950Ultra, false, true),
    atk(0x373B, (2, 46), "ATK", "X1 Ultimate", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 47), "ATK", "MAD R Major", Sensor::P3950, true, true),
    atk(0x373B, (2, 49), "ATK", "MAD R", Sensor::P3395, true, true),
    atk(0x373B, (2, 50), "ATK", "F1 Extreme", Sensor::P3950Ultra, false, true),
    atk(0x373B, (2, 53), "ATK", "Z1 Ultra", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 54), "ATK", "MAD R+", Sensor::P3395, true, true),
    atk(0x373B, (2, 55), "ATK", "MAD R Major+", Sensor::P3950, true, true),
    atk(0x373B, (2, 56), "ATK", "F1 Leviatan", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 57), "VXE", "R1 NK", Sensor::P3395SE, true, false),
    atk(0x373B, (2, 63), "VXE", "R1S+", Sensor::P3311, true, true),
    atk(0x373B, (2, 64), "ATK", "U2 Mini", Sensor::P3950, true, true),
    atk(0x373B, (2, 65), "ATK", "U2 Ultimate", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 66), "ATK", "U2 Ultra", Sensor::P3950, true, true),
    atk(0x373B, (2, 67), "VXE", "R1 NK", Sensor::P3395SE, true, false),
    atk(0x373B, (2, 72), "VXE", "V3 NK", Sensor::P3311, true, false),
    atk(0x373B, (2, 73), "VXE", "V3 Pro NK", Sensor::P3395SE, true, false),
    atk(0x373B, (2, 70), "ATK", "X1 Extreme", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 108), "ATK", "Y9 Pro Max", Sensor::P3950, false, true),
    atk(0x373B, (2, 76), "ATK", "X1 S NK", Sensor::P3395, true, false),
    atk(0x373B, (2, 77), "ATK", "X1 SE NK", Sensor::P3395SE, true, false),
    atk(0x373B, (2, 78), "ATK", "U2 Plus NK", Sensor::P3395, true, false),
    atk(0x373B, (2, 79), "ATK", "U2 NK", Sensor::P3395SE, true, false),
    atk(0x373B, (2, 83), "ATK", "A9 Plus NK", Sensor::P3395, false, false),
    atk(0x373B, (2, 84), "ATK", "A9 NK", Sensor::P3395SE, false, false),
    atk(0x373B, (2, 85), "ATK", "A9 Pro Max", Sensor::P3395Ultra, false, true),
    atk(0x373B, (2, 87), "ATK", "A9 Ultra", Sensor::P3950Ultra, false, true),
    atk(0x373B, (2, 88), "ATK", "A9 SE NK", Sensor::P3311, false, false),
    atk(0x373B, (2, 89), "ATK", "X1 Lite", Sensor::P3395, true, false),
    atk(0x373B, (2, 90), "ATK", "X1E", Sensor::P3395SE, true, true),
    atk(0x373B, (2, 92), "ATK", "U2 SE NK", Sensor::P3311, true, false),
    atk(0x373B, (2, 93), "VXE", "Dragonfly F1 V2 Plus NK", Sensor::P3395, true, false),
    atk(0x373B, (2, 94), "VXE", "Dragonfly F1 V2 NK", Sensor::P3395SE, true, false),
    atk(0x373B, (2, 95), "VXE", "Dragonfly F1 V2 SE NK", Sensor::P3311, true, false),
    atk(0x373B, (2, 99), "ATK", "A9", Sensor::P3395SE, false, true),
    atk(0x373B, (2, 100), "ATK", "U2 Pro Max", Sensor::P3395Ultra, true, true),
    atk(0x373B, (2, 96), "ATK", "Y9 Plus NK", Sensor::P3395, true, false),
    atk(0x373B, (2, 97), "ATK", "Y9 NK", Sensor::P3395SE, true, false),
    atk(0x373B, (2, 98), "ATK", "Y9 SE NK", Sensor::P3311, true, false),
    atk(0x373B, (2, 107), "ATK", "A9 X", Sensor::P3395SE, true, true),
    atk(0x373B, (1, 2), "ATK", "Duckbill Ultra", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 109), "ATK", "U2", Sensor::P3395SE, true, true),
    atk(0x373B, (2, 110), "VXE", "Dragonfly F1 V2 Pro Max", Sensor::P3395Ultra, true, true),
    atk(0x373B, (1, 3), "ATK", "A9 Ultimate", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 4), "ATK", "ZERO EX", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 5), "ATK", "Y9 Ultimate", Sensor::P3950Ultra, false, true),
    atk(0x373B, (2, 114), "VXE", "R1 Ultra", Sensor::P3395, true, true),
    atk(0x373B, (1, 6), "ATK", "A9 Ultra Max 2.0", Sensor::P3395Ultra, false, true),
    atk(0x373B, (1, 7), "ATK", "F1 Extreme 2.0", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 8), "ATK", "F1 Ultimate 2.0", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 9), "ATK", "X1 Extreme 2.0", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 10), "ATK", "X1 Ultimate 2.0", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 11), "ATK", "X1 Ultra Max 2.0", Sensor::P3395Ultra, true, true),
    atk(0x373B, (1, 12), "ATK", "F1 Ultra Max 2.0", Sensor::P3395Ultra, false, true),
    atk(0x373B, (1, 13), "ATK", "F1 Leviatan 2.0", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 15), "ATK", "A9 Ultra Max 2.0 Tri-Mode", Sensor::P3395Ultra, false, true),
    atk(0x373B, (2, 115), "ATK", "A9 NB Ultra", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 16), "ATK", "U2 Ultimate 2.0", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 17), "ATK", "U2 Mini 2.0", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 18), "ATK", "U2 Ultra Max 2.0", Sensor::P3395Ultra, true, true),
    atk(0x373B, (1, 20), "VXE", "R1 Ultra", Sensor::P3395Ultra, true, true),
    atk(0x373B, (1, 19), "ATK", "Z1 Ultimate 2.0", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 21), "ATK", "A9 Air", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 22), "ATK", "X1 Extreme GT", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 23), "ATK", "Ghost Extreme", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 24), "ATK", "Ghost Ultimate", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 117), "VXE", "R1 S NK", Sensor::P3311, true, false),
    atk(0x373B, (1, 25), "ATK", "Duckbill Extreme", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 120), "ATK", "A9 NB", Sensor::P3395SE, false, true),
    atk(0x373B, (2, 121), "VXE", "X3", Sensor::P3315, true, true),
    atk(0x373B, (2, 122), "VXE", "X3 Pro", Sensor::P3395SE, true, true),
    atk(0x373B, (2, 123), "VXE", "X3 Turbo", Sensor::P3395SE, true, true),
    atk(0x373B, (1, 26), "ATK", "ZERO", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 27), "ATK", "A9 Mini", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 28), "ATK", "A9 Mini", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 30), "ATK", "X Extreme", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 31), "ATK", "A9 Mini+", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 124), "ATK", "U2 Plus NK", Sensor::P3950Ultra, true, false),
    atk(0x373B, (2, 128), "ATK", "U2 Pro Max", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 33), "ATK", "F1 Ultra Max 2.0", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 38), "ATK", "A9 Ultra Max 2.0", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 37), "ATK", "A9 Ultra Max 2.0 Tri-Mode", Sensor::P3950Ultra, false, true),
    atk(0x373B, (2, 127), "VXE", "R1", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 125), "VXE", "R1 Pro", Sensor::P3950Ultra, true, true),
    atk(0x373B, (2, 126), "VXE", "R1 Pro Max", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 32), "ATK", "X1 Ultra Max 2.0", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 42), "ATK", "X1 Air+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 39), "ATK", "A9 Ultimate+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 40), "ATK", "A9 Air+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 45), "ATK", "X1 Extreme 2.0+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 46), "ATK", "X1 Ultimate 2.0+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 47), "ATK", "ZERO EX+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 48), "ATK", "Ghost Extreme+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 49), "ATK", "Ghost Ultimate+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 50), "ATK", "U2 Ultimate 2.0+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 51), "ATK", "U2 Mini 2.0+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 52), "ATK", "A9 Mini+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 53), "ATK", "A9 Ultimate+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 54), "ATK", "A9 Air+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 55), "ATK", "Phantom Ultimate", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 58), "ATK", "F1 V3 Extreme+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 59), "ATK", "F1 Ultimate 2.0+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 60), "ATK", "F1 V3 Leviatan+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 61), "ATK", "X1 Air+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 62), "ATK", "F1 V3 Ultimate+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 63), "ATK", "F1 V3 Ultimate+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 64), "ATK", "F1 V3 Ultimate+", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 129), "ATK", "A9 NB Ultra+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 66), "ATK", "Y9 Ultimate+", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 67), "ATK", "Z1 Ultimate 2.0+", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 75), "ATK", "A9 Ultimate Silent", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 76), "ATK", "X1 Ultimate 2.0 Silent", Sensor::P3955Master, true, true),
    atk(0x373B, (2, 130), "VXE", "R1 SE+ Silent", Sensor::P3395SE, true, false),
    atk(0x373B, (1, 71), "ATK", "A9 Wireless Charging", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 131), "ATK", "Flow 7", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 80), "ATK", "mouse", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 84), "ATK", "mouse", Sensor::P3955Master, false, true),
    atk(0x373B, (1, 85), "ATK", "F1 V3 Ultimate", Sensor::P3950Ultra, false, true),
    atk(0x373B, (1, 86), "ATK", "mouse", Sensor::P3955Master, true, true),
    atk(0x373B, (1, 87), "ATK", "X1 Ultra Max 2.0", Sensor::P3950DM, true, true),
    atk(0x373B, (1, 88), "ATK", "mouse", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 132), "ATK", "X1 S NK", Sensor::P3950Ultra, true, false),
    atk(0x373B, (1, 90), "ATK", "F1 V3 Pikachu Edition", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 133), "ATK", "MAD R", Sensor::P3950Ultra, true, true),
    atk(0x373B, (1, 91), "ATK", "A9 Mini Sprigatito Edition", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 134), "ATK", "A9 MAG", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 135), "ATK", "X1 MAG", Sensor::P3955Master, false, true),
    atk(0x373B, (2, 136), "VXE", "R1 SE+", Sensor::Core26k, true, true),
    atk(0x373B, (2, 137), "VXE", "R1 SE+ Silent", Sensor::Core26k, true, true),
    atk(0x373B, (1, 92), "ATK", "mouse", Sensor::P3955Master, false, true),
];
