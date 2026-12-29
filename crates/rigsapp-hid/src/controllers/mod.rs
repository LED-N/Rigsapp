//! The settings that game controllers keep themselves, as in their makers' own apps: dead zones,
//! response curves, triggers, vibration, buttons, paddles, lights, profiles.
//!
//! Each protocol is a [`Link`](crate::small_makers::Link), as for the mice of the small makers:
//! same list of settings, same backup before the first change, same reading back after each
//! write. A paddle's or a button's job is a plain choice among the buttons of a controller.
//!
//! Only the makers' own HID collections are opened, Sony's aside: its controllers have a single one,
//! the gamepad's, which Rigsapp already reads. A controller that speaks only as an Xbox one
//! (Xbox, GameSir G7 SE and G7 Pro, PowerA...) has none under Windows: nothing here can reach it.
//!
//! Written from documentation (the npm package gamesir-hid, gamesir-linux-tools, GameGent,
//! flydigictl, 8BitDo protocol notes: facts only, no code), and tried on simulated controllers
//! only.

pub mod dualsense_edge;
pub mod eightbitdo;
pub mod flydigi;
pub mod flydigi_v1;
pub mod gamesir;
pub mod nova;
pub mod nova_lite;
pub mod sony;

use crate::hid_transport::HidTransport;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::{Field, SmallMouse};

/// A protocol, shared by the controllers that speak it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// GameSir's registers: Cyclone 2, G7 Pro 8K PC, Tarantula Pro 8K.
    GameSir,
    /// GameSir's Nova 2 Lite.
    NovaLite,
    /// GameSir's Super Nova and Tarantula Pro.
    Nova,
    EightBitDo,
    /// Flydigi's Apex 5 and Vader 5.
    Flydigi,
    /// Flydigi's models before them.
    FlydigiV1,
    /// The profiles of Sony's DualSense Edge.
    DualSenseEdge,
}

/// Every USB vendor with such a controller.
pub fn vendors() -> [u16; 5] {
    [
        dualsense_edge::SONY,
        gamesir::GAMESIR,
        eightbitdo::EIGHTBITDO,
        flydigi::FLYDIGI,
        flydigi_v1::CYPRESS,
    ]
}

/// The protocol of this collection, when it is where such a controller listens.
pub fn family(vendor: u16, product: u16, usage_page: u16, interface: i32) -> Option<Family> {
    match vendor {
        gamesir::GAMESIR if gamesir::is_known(product) => {
            (usage_page == gamesir::USAGE_PAGE).then_some(Family::GameSir)
        }
        gamesir::GAMESIR if nova_lite::is_known(product) => {
            (usage_page == nova_lite::USAGE_PAGE).then_some(Family::NovaLite)
        }
        gamesir::GAMESIR if nova::is_known(product) => (usage_page == nova::USAGE_PAGE).then_some(Family::Nova),
        eightbitdo::EIGHTBITDO => (eightbitdo::page_of(product)? == usage_page).then_some(Family::EightBitDo),
        flydigi::FLYDIGI if flydigi::is_known(product) => {
            (usage_page == flydigi::USAGE_PAGE).then_some(Family::Flydigi)
        }
        // By its cable only.
        dualsense_edge::SONY if product == dualsense_edge::EDGE => {
            (usage_page == 1 && interface >= 0).then_some(Family::DualSenseEdge)
        }
        flydigi_v1::CYPRESS if product == flydigi_v1::PRODUCT => {
            (interface == flydigi_v1::INTERFACE && usage_page >= 0xFF00).then_some(Family::FlydigiV1)
        }
        _ => None,
    }
}

impl Family {
    /// The numbers of the reports it is sent.
    pub(crate) fn reports(self, product: u16) -> &'static [u8] {
        match self {
            Self::GameSir => &[gamesir::REPORT],
            Self::NovaLite => &[0],
            Self::Nova => &[nova::REPORT],
            Self::EightBitDo => &[eightbitdo::REPORT],
            Self::Flydigi => flydigi::reports(product),
            Self::FlydigiV1 => &[flydigi_v1::REPORT],
            Self::DualSenseEdge => dualsense_edge::REPORTS,
        }
    }

    pub(crate) fn connect(self, transport: HidTransport, product: u16) -> Result<SmallMouse, Error> {
        match self {
            Self::GameSir => gamesir::connect(gamesir::GameSir::new(transport), product),
            Self::NovaLite => nova_lite::connect(nova_lite::NovaLite::new(transport)),
            Self::Nova => nova::connect(nova::Nova::new(transport)),
            Self::EightBitDo => eightbitdo::connect(eightbitdo::EightBitDo::new(transport, product)),
            Self::Flydigi => flydigi::connect(flydigi::Flydigi::new(transport, product)),
            Self::FlydigiV1 => flydigi_v1::connect(flydigi_v1::FlydigiV1::new(transport)),
            Self::DualSenseEdge => dualsense_edge::connect(dualsense_edge::Edge::new(transport)),
        }
    }
}

/// What a button can stand for: the same numbers for every maker. The window has their names.
pub mod press {
    /// What it does on a new controller.
    pub const OWN: i32 = 0;
    pub const A: i32 = 1;
    pub const B: i32 = 2;
    pub const X: i32 = 3;
    pub const Y: i32 = 4;
    pub const LEFT_BUMPER: i32 = 5;
    pub const RIGHT_BUMPER: i32 = 6;
    pub const LEFT_TRIGGER: i32 = 7;
    pub const RIGHT_TRIGGER: i32 = 8;
    pub const LEFT_STICK: i32 = 9;
    pub const RIGHT_STICK: i32 = 10;
    pub const VIEW: i32 = 11;
    pub const MENU: i32 = 12;
    pub const HOME: i32 = 13;
    pub const SHARE: i32 = 14;
    pub const UP: i32 = 15;
    pub const DOWN: i32 = 16;
    pub const LEFT: i32 = 17;
    pub const RIGHT: i32 = 18;
    pub const TOUCHPAD: i32 = 19;
    pub const CROSS: i32 = 21;
    pub const CIRCLE: i32 = 22;
    pub const SQUARE: i32 = 23;
    pub const TRIANGLE: i32 = 24;
    pub const OPTIONS: i32 = 25;
    pub const NOTHING: i32 = 99;
}

/// How a stick or a trigger answers between its two ends.
pub mod curve {
    pub const STRAIGHT: i32 = 0;
    /// Slow at first: precise small moves.
    pub const PRECISE: i32 = 1;
    /// Slow at both ends.
    pub const S: i32 = 2;
    /// Drawn point by point in the maker's app.
    pub const OWN: i32 = 3;
    pub const QUICK: i32 = 4;
    pub const STEADY: i32 = 5;
    pub const DIGITAL: i32 = 6;
    pub const DYNAMIC: i32 = 7;
}

/// The names of the buttons, in their settings: "button-a", "turbo-a".
pub const BUTTON: &str = "button-";
pub const TURBO: &str = "turbo-";

/// Both sides, in the ids of their settings.
const SIDES: [&str; 2] = ["left", "right"];

const PERCENT: OptionKind = OptionKind::Range {
    min: 0,
    max: 100,
    step: 1,
};

/// The two ends of a stick or trigger never meet.
const GAP: i32 = 5;

/// How many units of the controller this percentage is, and back.
fn units(percent: i32, whole: i32) -> i32 {
    (percent * whole + 50) / 100
}

fn percent(units: i32, whole: i32) -> i32 {
    (units * 100 + whole / 2) / whole
}

/// Where a stick or a trigger starts to count, and where it counts whole, in percent. `get` and
/// `put` know where both are; an end that would pass the other stops before it.
fn ends(
    prefix: &str,
    place: (u32, usize),
    whole: i32,
    get: impl Fn(&[u8]) -> Option<[i32; 2]> + Copy + Send + 'static,
    put: impl Fn(&mut [u8], [i32; 2]) -> Option<()> + Copy + Send + 'static,
) -> [Field; 2] {
    let make = |which: usize, name: &str| {
        Field::new(
            format!("{prefix}-{name}"),
            PERCENT,
            place,
            move |bytes| Some(percent(get(bytes)?[which], whole)).filter(|value| (0..=100).contains(value)),
            move |bytes, value| {
                let mut both = get(bytes)?;
                let other = percent(both[1 - which], whole);
                let value = if which == 0 {
                    value.min(other - GAP).max(0)
                } else {
                    value.max(other + GAP).min(100)
                };
                both[which] = units(value, whole);
                put(bytes, both)
            },
        )
    };
    [make(0, "start"), make(1, "end")]
}

/// The same when each is one byte.
fn byte_ends(prefix: &str, place: (u32, usize), whole: i32, at: [usize; 2]) -> [Field; 2] {
    ends(
        prefix,
        place,
        whole,
        move |bytes| Some([i32::from(*bytes.get(at[0])?), i32::from(*bytes.get(at[1])?)]),
        move |bytes, both| {
            for (at, value) in at.into_iter().zip(both) {
                *bytes.get_mut(at)? = u8::try_from(value).ok()?;
            }
            Some(())
        },
    )
}

/// An effect of the controller Rigsapp does not make: left as it is.
const ANOTHER_EFFECT: LedEffect = LedEffect::Unknown([0xFF; 11]);

/// A sum of bytes, as some of them seal their messages.
fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_ends_never_meet() {
        let [start, end] = byte_ends("left-stick", (0, 2), 128, [0, 1]);
        let mut bytes = [13, 115];
        assert_eq!(start.value(&bytes), Some(10.into()));
        assert_eq!(end.value(&bytes), Some(90.into()));
        start.put(&mut bytes, 100.into()).unwrap();
        assert_eq!(start.value(&bytes), Some(85.into()));
        end.put(&mut bytes, 0.into()).unwrap();
        assert_eq!(end.value(&bytes), Some(90.into()));
        for value in 0..=100 {
            for whole in [100, 127, 128, 255, 1000] {
                assert_eq!(percent(units(value, whole), whole), value);
            }
        }
    }

    #[test]
    fn only_the_makers_own_collections_are_opened() {
        for page in [0x01, 0x0C, 0x0D] {
            for (vendor, product) in [
                (gamesir::GAMESIR, 0x101D),
                (gamesir::GAMESIR, 0x100F),
                (gamesir::GAMESIR, 0x103E),
                (eightbitdo::EIGHTBITDO, 0x310B),
                (flydigi::FLYDIGI, 0x2501),
                (flydigi_v1::CYPRESS, flydigi_v1::PRODUCT),
            ] {
                assert_eq!(family(vendor, product, page, 2), None);
            }
        }
        assert_eq!(family(gamesir::GAMESIR, 0x101D, 0xFFF0, 1), Some(Family::GameSir));
        assert_eq!(family(gamesir::GAMESIR, 0x0575, 0xFFF0, 1), None);
    }
}
