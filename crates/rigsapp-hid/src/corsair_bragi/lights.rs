//! What the lights show. A device in software mode has no effect of its own: Rigsapp draws each
//! picture and sends it, once for a still one, several times a second for the others.

use super::before::Paint;
use super::keys::{code_of, number_of};
use super::models::{Model, Parts};
use super::{Bragi, resource};
pub use crate::drawn_lights::{FRAME_MS, moves};
use crate::drawn_lights::{Lamp, SPREAD, choices, colour_of};
use crate::logitech_hidpp20::{Direction, Error, Light, Lights};
use crate::razer::keys::place_of;
use crate::transport::Transport;

/// The numbers of the lights that are under no key, beside those of the other makers.
pub const LOGO: u8 = crate::razer::keys::LOGO_LIGHT;
pub const WHEEL: u8 = crate::razer::keys::WHEEL_LIGHT;
pub const SIDE: u8 = 203;
pub const FRONT: u8 = 204;
pub const BOTTOM: u8 = 205;
pub const DPI: u8 = 206;
pub const MICROPHONE: u8 = 207;
/// The strips and logos of a keyboard.
pub const EDGE: u8 = 208;
pub const BACK: u8 = 216;
/// Lights without a name.
const PLAIN: u8 = crate::razer::keys::FIRST_PLAIN_LIGHT;

/// What starts the colours of a resource that says what it holds.
const COLOURS: [u8; 2] = [0x12, 0];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lamps {
    /// The number of each light, in the device's order; 0: one that stays off.
    List(&'static [u8]),
    /// A light under each key, at its code; then those that are elsewhere: `(number, lights)`.
    Keys(&'static [(u8, &'static [u8])]),
}

/// The lights of a model, and how their colours are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leds {
    handle: u8,
    resource: u8,
    /// How many colours are sent.
    pub(super) count: u8,
    /// Every red, then every green, then every blue.
    planar: bool,
    /// Of a device of before Bragi, which has no resource.
    pub(super) paint: Paint,
    lamps: Lamps,
}

const fn planar(numbers: &'static [u8]) -> Leds {
    Leds {
        handle: 0,
        resource: resource::PLAIN_COLOURS,
        count: numbers.len() as u8,
        planar: true,
        paint: Paint::Triples,
        lamps: Lamps::List(numbers),
    }
}

const fn listed(handle: u8, count: u8, numbers: &'static [u8]) -> Leds {
    Leds {
        handle,
        resource: resource::COLOURS,
        count,
        planar: false,
        paint: Paint::Triples,
        lamps: Lamps::List(numbers),
    }
}

/// Of a device of before Bragi.
const fn early(paint: Paint, numbers: &'static [u8]) -> Leds {
    Leds {
        paint,
        ..listed(0, numbers.len() as u8, numbers)
    }
}

const fn keys(handle: u8, count: u8, others: &'static [(u8, &'static [u8])]) -> Leds {
    Leds {
        handle,
        resource: resource::COLOURS,
        count,
        planar: false,
        paint: Paint::Triples,
        lamps: Lamps::Keys(others),
    }
}

pub const NONE: Leds = planar(&[]);
pub const DPI_ONLY: Leds = planar(&[DPI]);
pub const WHEEL_ONLY: Leds = planar(&[WHEEL]);
pub const LOGO_AND_DPI: Leds = planar(&[LOGO, DPI]);
pub const DPI_AND_LOGO: Leds = planar(&[DPI, LOGO]);
pub const LOGO_AND_BOTTOM: Leds = planar(&[LOGO, BOTTOM]);
pub const LOGO_WHEEL_DPI: Leds = planar(&[LOGO, WHEEL, DPI]);
pub const LOGO_WHEEL_BOTTOM: Leds = planar(&[LOGO, WHEEL, BOTTOM]);
pub const HARPOON: Leds = planar(&[DPI, LOGO]);
pub const SCIMITAR: Leds = planar(&[LOGO, WHEEL, FRONT, SIDE, DPI]);
pub const SCIMITAR_RADIO: Leds = planar(&[LOGO, SIDE, DPI, DPI]);
pub const IRONCLAW: Leds = planar(&[LOGO, WHEEL, FRONT, DPI, DPI, DPI]);
#[rustfmt::skip]
pub const DARK_CORE: Leds = planar(&[WHEEL, SIDE, SIDE, SIDE, SIDE, SIDE, LOGO, SIDE, DPI, DPI, DPI, DPI]);
/// The logo, a light that says how the headset is, the microphone.
pub const VIRTUOSO: Leds = planar(&[LOGO, 0, MICROPHONE]);

pub const GLAIVE: Leds = early(Paint::Zones(&[1, 2, 6]), &[FRONT, LOGO, SIDE]);
pub const HARPOON_PRO: Leds = early(Paint::Zones(&[3]), &[LOGO]);
pub const EARLY_IRONCLAW: Leds = early(Paint::Zones(&[2, 4]), &[LOGO, WHEEL]);
pub const M65_PRO: Leds = early(Paint::Zones(&[1, 2, 3]), &[WHEEL, LOGO, DPI]);
pub const M65_ELITE: Leds = early(Paint::Zones(&[2, 3, 4]), &[LOGO, DPI, WHEEL]);
pub const NIGHTSWORD: Leds = early(Paint::Zones(&[1, 2, 4, 6]), &[FRONT, LOGO, WHEEL, BACK]);
pub const EARLY_SCIMITAR: Leds = early(Paint::Zones(&[1, 2, 3, 4, 5]), &[FRONT, LOGO, DPI, WHEEL, SIDE]);
pub const EARLY_SABRE: Leds = early(Paint::Zones(&[1, 2, 3, 4]), &[BOTTOM, LOGO, DPI, WHEEL]);
/// An M65 and a HARPOON RGB: where each zone is was not told.
pub const EARLY_PLAIN: Leds = early(Paint::Zones(&[1, 2, 3]), &[PLAIN; 3]);
pub const MM800: Leds = early(Paint::Triples, ONE_BY_ONE);
/// The logo is in the middle of the strip.
pub const ST100: Leds = early(Paint::Triples, &[EDGE, EDGE, EDGE, EDGE, LOGO, EDGE, EDGE, EDGE, EDGE]);
pub const HS80_USB: Leds = early(Paint::Headset, &[LOGO]);
pub const VOID_ELITE: Leds = early(Paint::Headset, &[PLAIN, PLAIN + 1]);
/// Its two halves, then its logo.
pub const MM700: Leds = planar(&[PLAIN, PLAIN + 1, LOGO]);
#[rustfmt::skip]
const ONE_BY_ONE: &[u8] = &[
    PLAIN, PLAIN + 1, PLAIN + 2, PLAIN + 3, PLAIN + 4, PLAIN + 5, PLAIN + 6, PLAIN + 7, PLAIN + 8, PLAIN + 9,
    PLAIN + 10, PLAIN + 11, PLAIN + 12, PLAIN + 13, PLAIN + 14,
];

pub const HS80_MAX: Leds = listed(0, 2, &[LOGO, MICROPHONE]);
pub const VOID_V2: Leds = listed(0, 6, &[PLAIN, PLAIN + 1]);
pub const VIRTUOSO_MAX: Leds = listed(0, 6, &[LOGO; 6]);

#[rustfmt::skip]
const ZONES: [u8; 11] = [
    0, PLAIN, PLAIN + 1, PLAIN + 2, PLAIN + 3, PLAIN + 4, PLAIN + 5, PLAIN + 6, PLAIN + 7, PLAIN + 8, PLAIN + 9,
];
pub const K55_CORE: Leds = listed(1, 11, &ZONES);
pub const K55_CORE_TKL: Leds = listed(1, 9, ZONES.split_at(9).0);
/// The first one says that the Windows key is locked.
pub const K55_PRO: Leds = planar(ZONES.split_at(6).0);
/// Every key of a keyboard that takes one colour after the other.
pub const PLANAR: Leds = Leds {
    handle: 0,
    resource: resource::PLAIN_COLOURS,
    count: 137,
    planar: true,
    paint: Paint::Triples,
    lamps: Lamps::Keys(&[]),
};

const SPACE: (u8, &[u8]) = (0x2C - 3, &[0, 1]);
const PLAY: u8 = super::keys::PLAY;
pub const K70_CORE: Leds = keys(1, 123, &[(PLAY, &[72])]);
pub const CORE_TKL: Leds = keys(1, 125, &[]);
pub const CORE_TKL_RADIO: Leds = keys(1, 123, &[(PLAY, &[2])]);
pub const K70_PRO_TKL: Leds = keys(1, 131, &[]);
pub const K70_PRO: Leds = keys(1, 142, &[(LOGO, &[137, 138, 140, 141])]);
pub const K70_RGB_TKL: Leds = keys(0, 129, &[(LOGO, &[1, 3])]);
#[rustfmt::skip]
const MINI_EDGE: &[u8] = &[
    59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85,
];
pub const K70_PRO_MINI: Leds = keys(1, 123, &[SPACE, (EDGE, MINI_EDGE)]);
pub const K65_PRO_MINI: Leds = keys(0, 130, &[SPACE]);
pub const K65_RGB_MINI: Leds = keys(1, 123, &[SPACE, (0x50 - 3, &[109])]);
pub const K65_PLUS: Leds = keys(0, 123, &[SPACE]);
#[rustfmt::skip]
const K100_EDGE: &[u8] = &[
    137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154, 155, 156, 157, 158, 159,
    160, 161, 162, 163, 164, 165, 166, 167, 168, 169, 170, 171, 172, 173, 174, 175, 176, 177, 178, 179, 180, 181,
    190, 191, 192,
];
pub const K100: Leds = keys(1, 193, &[(EDGE, K100_EDGE)]);
pub const K100_AIR: Leds = keys(1, 137, &[(LOGO, &[135, 136])]);
pub const VANGUARD_96: Leds = keys(1, 137, &[]);
pub const VANGUARD_99: Leds = keys(1, 144, &[]);

/// The usage of a key, to know where it is.
fn usage_of(code: u8) -> u8 {
    match code {
        0x69..=0x70 => code - 0x69 + 0xE0,
        _ => code,
    }
}

fn lamps(model: &Model) -> Vec<Lamp> {
    let leds = &model.leds;
    match leds.lamps {
        Lamps::List(numbers) => {
            let step = SPREAD / numbers.len().max(1) as f32;
            (0u8..)
                .zip(numbers)
                .filter(|(_, number)| **number != 0)
                .map(|(at, &number)| Lamp {
                    number,
                    at,
                    x: f32::from(at) * step,
                    y: 0.0,
                })
                .collect()
        }
        Lamps::Keys(others) => {
            let Parts::Keyboard { layout, .. } = &model.parts else {
                return Vec::new();
            };
            let under_keys = layout.codes().filter(|code| *code < leds.count).filter_map(|at| {
                let number = number_of(at)?;
                let (y, x) = place_of(usage_of(at)).unwrap_or((0, 0));
                Some(Lamp {
                    number,
                    at,
                    x: x.into(),
                    y: y.into(),
                })
            });
            let elsewhere = others.iter().flat_map(|&(number, places)| {
                let key = code_of(number).and_then(|code| place_of(usage_of(code)));
                (0u8..).zip(places).map(move |(index, &at)| {
                    let across = f32::from(index) * SPREAD / places.len() as f32;
                    let (x, y) = key.map_or((across, 0.0), |(row, column)| (column.into(), row.into()));
                    Lamp { number, at, x, y }
                })
            });
            under_keys.chain(elsewhere).collect()
        }
    }
}

/// What the user can choose from; `None`: it has no light.
pub fn lights(model: &Model) -> Option<Lights> {
    choices(&lamps(model))
}

/// What a device shows before the user chose: a rainbow that stands still, near what it shows
/// when it is new.
pub fn first_light() -> Light {
    Light::Wave {
        period_ms: 0,
        brightness: 100,
        direction: Direction::Right,
    }
}

/// The colours to send to `model` when `light` has been showing for `ms`.
pub fn picture(model: &Model, light: &Light, ms: u64) -> Vec<u8> {
    let leds = &model.leds;
    let count = usize::from(leds.count);
    let mut picture = vec![0; count * 3];
    for lamp in lamps(model) {
        let at = usize::from(lamp.at);
        for (channel, part) in colour_of(&lamp, light, ms).to_bytes().into_iter().enumerate() {
            let place = if leds.planar {
                channel * count + at
            } else {
                at * 3 + channel
            };
            if let Some(place) = picture.get_mut(place) {
                *place = part;
            }
        }
    }
    picture
}

impl<T: Transport> Bragi<T> {
    /// Before the first picture, each time the device enters the software mode; `false`: it
    /// takes none.
    pub fn open_lights(&mut self, model: &Model) -> Result<bool, Error> {
        if model.dialect.is_early() {
            return self.lead_lights(model);
        }
        self.open(model.leds.handle, model.leds.resource)
    }

    /// Sends a [`picture`].
    pub fn show(&mut self, model: &Model, picture: &[u8]) -> Result<(), Error> {
        let leds = &model.leds;
        if model.dialect.is_early() {
            return self.paint(model, picture);
        }
        if leds.resource == resource::COLOURS {
            let data = [&COLOURS, picture].concat();
            self.write_open(leds.handle, data.len(), &data)
        } else {
            self.write_open(leds.handle, picture.len(), picture)
        }
    }
}
