//! Redragon's wired mice with a Holtek chip: the M607, the M612, the M711, the M719, the
//! M724, the M808, the M901 and the M908.
//!
//! 16-byte feature report 2: `[2, F2, address, length]` asks for eight bytes of the memory,
//! `[2, F3, address, length, 0, 0, 0, data]` writes them, between a frame that opens the memory
//! and one that closes it. Five profiles, each with its DPI, its buttons and its rate.

use std::ops::Range;
use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, left, role};
use super::field::{Field, code_of, dpi_from, period_of, speed_of, value_of};
use super::{DPI_ACTIVE, DPI_STEP, LIGHT, Layout, Link, PROFILE, SmallMouse, silence, together};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const HOLTEK: u16 = 0x04D9;
pub const USAGE: (u16, u16) = (0xFFA0, 1);
pub const REPORT: u8 = 2;
const FRAME: usize = 16;

const READ: u8 = 0xF2;
const WRITE: u8 = 0xF3;
const APPLY: u8 = 0xF1;
/// Opens the memory, or closes it.
const OPEN: u8 = 0xF5;
const CHUNK: usize = 8;

/// The parts that take a new value, all told after each change.
const PARTS: [u8; 5] = [4, 1, 2, 8, 0x10];
/// Told first when another profile is chosen.
const PROFILES: u8 = 1;

struct Model {
    product: u16,
    name: &'static str,
    /// What the mouse adds to an address when it answers. `None`: nobody noted it, so its first
    /// answer says it.
    base: Option<u8>,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    M607,
    M612,
    M711,
    M719,
    M724,
    M808,
    M901,
    M908,
}

impl Kind {
    /// The first ones: the same memory, with other numbers for the DPI.
    const fn is_older(self) -> bool {
        matches!(self, Self::M607 | Self::M711 | Self::M719)
    }
}

const fn model(product: u16, name: &'static str, base: Option<u8>, kind: Kind) -> Model {
    Model {
        product,
        name,
        base,
        kind,
    }
}

const MODELS: [Model; 8] = [
    model(0xFC38, "M607 Griffin", None, Kind::M607),
    model(0xFC30, "M711 Cobra", None, Kind::M711),
    model(0xFC4F, "M719 Invader", None, Kind::M719),
    model(0xFC61, "M612 Predator", Some(0x32), Kind::M612),
    model(0xFC7A, "M724", Some(0x32), Kind::M724),
    model(0xFC5F, "M808 Storm", Some(0x60), Kind::M808),
    model(0xFC5E, "M901 Perdition", Some(0x60), Kind::M901),
    model(0xFC4D, "M908 Impact", Some(0x60), Kind::M908),
];

fn known(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.product == product)
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == HOLTEK && known(product).is_some()
}

const LIFT: u32 = 0x2A;
const PROFILE_IN_USE: u32 = 0x2C;
const RATES: u32 = 0x32;
/// Where each profile starts: its DPI, then its buttons.
const STARTS: [u32; 5] = [0x42, 0x102, 0x1B2, 0x262, 0x312];
const PROFILE_LEN: u32 = 0xA0;
const BUTTONS: u32 = 0x40;
const LAMPS: u32 = 0x446;
const LAMPS_END: u32 = 0x470;
const PROFILE_LAMP: u32 = 0x448;
const LAMP_LEN: u32 = 8;

/// Places in the profile in use: from its start, its rate, its light.
const IN_PROFILE: u32 = 0x1_0000;
const RATE: u32 = 0x2_0000;
const LAMP: u32 = 0x3_0000;

/// All that is ever written, besides the profiles themselves.
const WRITTEN: [Range<u32>; 3] = [LIFT..LIFT + 4, RATES..RATES + 10, LAMPS..LAMPS_END];

fn is_setting(address: u32, len: usize) -> bool {
    let end = address + len as u32;
    let profiles = STARTS.map(|start| start..start + PROFILE_LEN);
    let mut known = WRITTEN.into_iter().chain(profiles);
    known.any(|range| range.contains(&address) && end <= range.end)
}

pub struct Holtek<T: Transport> {
    transport: T,
    base: Option<u8>,
    settle: Duration,
}

impl<T: Transport> Holtek<T> {
    /// `None`: not one of these.
    pub fn new(transport: T, product: u16) -> Option<Self> {
        Some(Self {
            transport,
            base: known(product)?.base,
            settle: Duration::from_millis(30),
        })
    }

    fn send(&mut self, start: &[u8], data: &[u8]) -> Result<(), Error> {
        let mut frame = [0; FRAME];
        frame[0] = REPORT;
        frame[1..=start.len()].copy_from_slice(start);
        frame[8..8 + data.len()].copy_from_slice(data);
        self.transport.send_feature(&frame)?;
        sleep(self.settle);
        Ok(())
    }

    fn read_part(&mut self, address: u32, len: usize) -> Result<Vec<u8>, Error> {
        let [low, high, ..] = address.to_le_bytes();
        for _ in 0..3 {
            self.send(&[READ, low, high, len as u8], &[])?;
            let answer = self.transport.read_feature(REPORT)?;
            let base = self.base.or_else(|| Some(answer.get(3)?.wrapping_sub(high)));
            let from = base.unwrap_or_default().wrapping_add(high);
            let expected = [REPORT, 8, low, from, len as u8, 0, 0xFA, 0xFA];
            let is_right = |start: &[u8]| start[..5] == expected[..5] && start[6..] == expected[6..];
            if let Some((start, data)) = answer.split_at_checked(8)
                && is_right(start)
                && data.len() >= len
            {
                self.base = base;
                return Ok(data[..len].to_vec());
            }
        }
        Err(silence())
    }

    fn read_at(&mut self, address: u32, len: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::with_capacity(len);
        while bytes.len() < len {
            let part = (len - bytes.len()).min(CHUNK);
            bytes.extend(self.read_part(address + bytes.len() as u32, part)?);
        }
        Ok(bytes)
    }

    fn write_at(&mut self, address: u32, bytes: &[u8]) -> Result<(), Error> {
        for (index, part) in bytes.chunks(CHUNK).enumerate() {
            let [low, high, ..] = (address + (CHUNK * index) as u32).to_le_bytes();
            self.send(&[WRITE, low, high, part.len() as u8], part)?;
        }
        Ok(())
    }

    fn apply(&mut self) -> Result<(), Error> {
        PARTS.iter().try_for_each(|part| self.send(&[APPLY, 2, *part], &[]))
    }

    fn profile(&mut self) -> Result<u32, Error> {
        let profile = u32::from(self.read_at(PROFILE_IN_USE, 1)?[0]);
        if profile >= STARTS.len() as u32 {
            return Err(Error::Malformed("the mouse is on a profile it cannot have"));
        }
        Ok(profile)
    }
}

/// Where a place is while this profile is in use.
fn address(place: u32, profile: u32) -> u32 {
    match place {
        LAMP.. => PROFILE_LAMP + LAMP_LEN * profile,
        RATE.. => RATES + 2 * profile,
        IN_PROFILE.. => STARTS[profile as usize] + (place - IN_PROFILE),
        _ => place,
    }
}

impl<T: Transport + Send> Link for Holtek<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let profile = if place < IN_PROFILE { 0 } else { self.profile()? };
        self.read_at(address(place, profile), len)
    }

    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        let profile = self.profile()?;
        let places: Vec<(u32, usize)> = places
            .iter()
            .map(|&(place, len)| (address(place, profile), len))
            .collect();
        together(&places, u32::MAX, 4, |address, len| self.read_at(address, len))
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let profile = if place < IN_PROFILE { 0 } else { self.profile()? };
        let address = address(place, profile);
        if !is_setting(address, bytes.len()) {
            return Err(Error::Refused("this place of the memory is not a setting".to_owned()));
        }
        if place == PROFILE_IN_USE {
            // The maker's program does this one without opening the memory.
            self.write_at(address, bytes)?;
            self.send(&[APPLY, 2, PROFILES], &[])?;
            return self.apply();
        }
        self.send(&[OPEN, 0], &[])?;
        let written = self.write_at(address, bytes).and_then(|()| self.apply());
        // Left open, the mouse no longer answers.
        let closed = self.send(&[OPEN, 1], &[]);
        written.and(closed)
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Holtek<T>, product: u16) -> Result<SmallMouse, Error> {
    let model = known(product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    link.profile()?;
    let list = buttons(model.kind);
    let layout = Layout {
        maker: "Redragon",
        name: model.name.to_owned(),
        fields: fields(model.kind),
        buttons: (!list.is_empty()).then_some(Buttons {
            list,
            decode,
            encode: match model.kind {
                Kind::M612 => encode_without_media,
                Kind::M908 => encode_single,
                _ => encode,
            },
        }),
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// The sensor's number for 200 DPI, 300… up to 6200: a bit less than the half.
#[rustfmt::skip]
const CODES: [u8; 61] = [
    4, 6, 9, 11, 13, 15, 18, 20, 22, 24, 27, 29, 31, 33, 36, 38, 40, 43, 45, 47, 49, 52, 54, 56, 58, 61, 63,
    65, 67, 70, 72, 74, 77, 79, 81, 83, 86, 88, 90, 92, 95, 97, 99, 102, 104, 106, 108, 111, 113, 115, 117,
    120, 122, 124, 127, 129, 131, 133, 135, 138, 140,
];

/// The M612's, in the order of its numbers, from 14. From the 94th, a number counts double.
#[rustfmt::skip]
const M612_DPI: [u16; 146] = [
    500, 570, 600, 640, 680, 700, 760, 800, 830, 870, 900, 950, 980, 1000, 1060, 1100, 1140, 1170, 1200, 1250,
    1300, 1330, 1360, 1400, 1440, 1480, 1500, 1550, 1600, 1630, 1670, 1700, 1740, 1780, 1800, 1860, 1900, 1930,
    1970, 2000, 2050, 2090, 2100, 2160, 2200, 2240, 2280, 2300, 2350, 2400, 2430, 2470, 2500, 2540, 2580, 2600,
    2660, 2700, 2730, 2770, 2800, 2850, 2880, 2900, 2960, 3000, 3040, 3070, 3100, 3150, 3200, 3230, 3260, 3300,
    3340, 3380, 3400, 3450, 3500, 3530, 3570, 3600, 3640, 3680, 3700, 3760, 3800, 3830, 3870, 3900, 3950, 3990,
    4000, 4100, 4180, 4250, 4330, 4400, 4480, 4560, 4630, 4700, 4780, 4860, 4940, 5000, 5100, 5160, 5240, 5300,
    5400, 5470, 5540, 5600, 5700, 5770, 5850, 5900, 6000, 6080, 6150, 6230, 6300, 6380, 6460, 6530, 6600, 6680,
    6760, 6840, 6900, 7000, 7060, 7140, 7200, 7300, 7370, 7440, 7500, 7600, 7670, 7750, 7800, 7900, 7980, 8000,
];
const M612_DOUBLE: u16 = 93;

/// The M607's, the M711's and the M719's, from 100 DPI to 5000.
#[rustfmt::skip]
const OLDER_CODES: [u8; 50] = [
    2, 4, 6, 8, 11, 13, 15, 18, 20, 22, 25, 27, 29, 32, 34, 36, 39, 41, 43, 46, 48, 50, 52, 55, 57, 59, 62, 64,
    66, 69, 71, 73, 76, 78, 80, 83, 85, 87, 90, 92, 94, 97, 99, 101, 104, 106, 108, 111, 113, 115,
];

/// Each DPI, with its number and in the high byte whether that one counts double.
fn dpi_table(kind: Kind) -> Vec<(i32, u16)> {
    const DOUBLE: u16 = 0x100;
    if kind == Kind::M612 {
        let code = |index: u16| {
            if index < M612_DOUBLE {
                14 + index
            } else {
                (index - 39) | DOUBLE
            }
        };
        return M612_DPI
            .iter()
            .zip(0..)
            .map(|(dpi, index)| (i32::from(*dpi), code(index)))
            .collect();
    }
    if kind.is_older() {
        // Above, the number of the half counts double.
        let most = if kind == Kind::M607 { 7200 } else { 10_000 };
        let code = |dpi: i32| u16::from(OLDER_CODES[(dpi / 100 - 1) as usize]);
        let low = (100..=5000).step_by(100).map(|dpi| (dpi, code(dpi)));
        let high = (5200..=most).step_by(200).map(|dpi| (dpi, code(dpi / 2) | DOUBLE));
        return low.chain(high).collect();
    }
    let low = CODES.iter().zip(2..).map(|(code, dpi)| (100 * dpi, u16::from(*code)));
    let half = |dpi: i32| u16::from(CODES[(dpi / 200 - 2) as usize]);
    let mut table: Vec<_> = low
        .chain((6400..=12_400).step_by(200).map(|dpi| (dpi, half(dpi) | DOUBLE)))
        .collect();
    if kind == Kind::M808 {
        table.retain(|(dpi, _)| *dpi <= 6200);
    }
    table
}

const STEP_LEN: usize = 5;

fn fields(kind: Kind) -> Vec<Field> {
    let numbers: [(u8, i32); 5] = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)];
    let mut fields = vec![
        Field::codes(PROFILE, (PROFILE_IN_USE, 2), 0, &numbers),
        Field::codes(DPI_ACTIVE, (IN_PROFILE, 1), 0, &numbers),
    ];
    let table = dpi_table(kind);
    let step = if kind == Kind::M612 { 10 } else { 100 };
    fields.extend((0..5).map(|index| {
        dpi_from(
            format!("{DPI_STEP}{}", index + 1),
            (IN_PROFILE + 2 + 6 * index, STEP_LEN),
            table.clone(),
            step,
            |bytes| Some(u16::from_be_bytes([bytes[2], bytes[1]])),
            |bytes, code| {
                let [double, code] = code.to_be_bytes();
                // Y goes with X.
                bytes[1..].copy_from_slice(&[code, double, code, double]);
                Some(())
            },
        )
    }));
    fields.push(Field::codes(
        "report-rate",
        (RATE, 2),
        0,
        &[(8, 125), (4, 250), (2, 500), (1, 1000)],
    ));
    match kind {
        Kind::M612 => {
            let whole = (LAMPS, (LAMPS_END - LAMPS) as usize);
            fields.push(Field::light(LIGHT, &[0, 1, 0x0A], whole, light_m612, set_light_m612));
        }
        Kind::M724 => {
            fields.push(Field::codes("lift-off", (LIFT, 2), 0, &[(0, 1), (1, 2), (2, 3)]));
            let whole = (LAMP, LAMP_LEN as usize);
            fields.push(Field::light(
                LIGHT,
                &[0, 1, 3, 0x0A],
                whole,
                |bytes| light(&M724_LIGHTS, bytes),
                |bytes, effect| set_light(&M724_LIGHTS, bytes, effect),
            ));
        }
        Kind::M607 | Kind::M711 | Kind::M719 => {
            let whole = (LAMP, LAMP_LEN as usize);
            fields.push(Field::light(
                LIGHT,
                &[0, 1, 3, 0x0A],
                whole,
                |bytes| light(&OLDER_LIGHTS, bytes),
                |bytes, effect| set_light(&OLDER_LIGHTS, bytes, effect),
            ));
        }
        Kind::M808 | Kind::M908 => {
            let whole = (LAMP, LAMP_LEN as usize);
            fields.push(Field::light(
                LIGHT,
                &[0, 1, 3, 0x0A],
                whole,
                |bytes| light(&M908_LIGHTS, bytes),
                |bytes, effect| set_light(&M908_LIGHTS, bytes, effect),
            ));
        }
        // Where its light is, nobody knows.
        Kind::M901 => {}
    }
    fields
}

/// The mode and the kind of each effect.
struct Lights {
    fixed: [u8; 2],
    breathing: [u8; 2],
    cycle: [u8; 2],
    /// What the last byte always is: then the speed is always the same too, and there is no
    /// brightness.
    end: Option<u8>,
}

const M724_LIGHTS: Lights = Lights {
    fixed: [1, 1],
    breathing: [2, 1],
    cycle: [3, 1],
    end: None,
};
const M908_LIGHTS: Lights = Lights {
    fixed: [1, 2],
    breathing: [1, 4],
    cycle: [1, 8],
    end: Some(2),
};
/// Those of the M908, with a speed and a brightness.
const OLDER_LIGHTS: Lights = Lights {
    end: None,
    ..M908_LIGHTS
};

const SPEEDS: usize = 8;
/// The speed of the ones that have only one.
const ONE_SPEED: u8 = 4;

/// Three levels.
fn brightness_of(level: u8) -> Option<Brightness> {
    Brightness::percent([33, 66, 100][usize::from(level.clamp(1, 3)) - 1])
}

fn level_of(brightness: Brightness) -> u8 {
    brightness.value().div_ceil(34).clamp(1, 3)
}

/// From 8, the slowest, to 1.
fn period(speed: u8) -> u16 {
    period_of(SPEEDS - usize::from(speed.clamp(1, 8)), SPEEDS)
}

fn speed(period: u16) -> u8 {
    (SPEEDS - speed_of(period, SPEEDS)) as u8
}

/// `[on, red, green, blue, mode, speed, kind, brightness]`.
fn light(lights: &Lights, bytes: &[u8]) -> Option<LedEffect> {
    let &[_, red, green, blue, mode, pace, kind, level] = bytes else {
        return None;
    };
    let color = Rgb::new(red, green, blue);
    let period_ms = period(pace);
    let brightness = if lights.end.is_some() {
        Brightness::percent(100)?
    } else {
        brightness_of(level)?
    };
    Some(match [mode, kind] {
        [0, _] => LedEffect::Off,
        now if now == lights.fixed => LedEffect::Fixed { color },
        now if now == lights.breathing => LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        },
        now if now == lights.cycle => LedEffect::Cycle { period_ms, brightness },
        _ => LedEffect::Unknown([mode; 11]),
    })
}

fn set_light(lights: &Lights, bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let ([mode, kind], color, pace) = match effect {
        LedEffect::Off => ([0, 0], None, None),
        LedEffect::Fixed { color } => (lights.fixed, Some(color), None),
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => (lights.breathing, Some(color), Some((period_ms, brightness))),
        LedEffect::Cycle { period_ms, brightness } => (lights.cycle, None, Some((period_ms, brightness))),
        LedEffect::Unknown(_) => return None,
    };
    bytes[0] = 1;
    if let Some(color) = color {
        bytes[1..4].copy_from_slice(&color.to_bytes());
    }
    bytes[4] = mode;
    bytes[6] = kind;
    if let Some(end) = lights.end {
        bytes[5] = if pace.is_some() { ONE_SPEED } else { 0 };
        bytes[7] = end;
    } else if let Some((period_ms, brightness)) = pace {
        bytes[5] = speed(period_ms);
        bytes[7] = level_of(brightness);
    } else {
        // It may have been dark.
        bytes[7] = bytes[7].clamp(1, 3);
    }
    Some(())
}

/// The M612 keeps each effect apart, after one byte that says which is shown.
const M612_FIXED: (u8, usize) = (0x10, 0x468 - LAMPS as usize);
const M612_BREATHING: (u8, usize) = (4, 0x458 - LAMPS as usize);
const M612_OFF: u8 = 0x20;

fn light_m612(bytes: &[u8]) -> Option<LedEffect> {
    let color = |at: usize| Rgb::new(bytes[at + 1], bytes[at + 2], bytes[at + 3]);
    Some(match bytes[0] {
        M612_OFF => LedEffect::Off,
        shown if shown == M612_FIXED.0 => LedEffect::Fixed {
            color: color(M612_FIXED.1),
        },
        shown if shown == M612_BREATHING.0 => {
            let at = M612_BREATHING.1;
            LedEffect::Breathing {
                color: color(at),
                period_ms: period(bytes[at + 5]),
                brightness: brightness_of(bytes[at + 7])?,
            }
        }
        other => LedEffect::Unknown([other; 11]),
    })
}

fn set_light_m612(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let mut paint = |at: usize, color: Rgb| bytes[at + 1..at + 4].copy_from_slice(&color.to_bytes());
    bytes[0] = match effect {
        LedEffect::Off => M612_OFF,
        LedEffect::Fixed { color } => {
            let (shown, at) = M612_FIXED;
            paint(at, color);
            bytes[at + 7] = bytes[at + 7].clamp(1, 3);
            shown
        }
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => {
            let (shown, at) = M612_BREATHING;
            paint(at, color);
            bytes[at + 5] = speed(period_ms);
            bytes[at + 7] = level_of(brightness);
            shown
        }
        _ => return None,
    };
    Some(())
}

/// The buttons whose own job Rigsapp can give back: not the one that clicks three times, nor the
/// one that changes the light or the profile.
fn buttons(kind: Kind) -> Vec<Button> {
    const DPI_UP: Remap = Remap::Special(Special::DpiUp);
    const DPI_DOWN: Remap = Remap::Special(Special::DpiDown);
    let mut list: Vec<(u32, u8, Remap)> = vec![
        (0, role::LEFT, Remap::Mouse(1)),
        (1, role::RIGHT, Remap::Mouse(2)),
        (2, role::MIDDLE, Remap::Mouse(3)),
    ];
    const DPI_CYCLE: Remap = Remap::Special(Special::DpiCycle);
    if matches!(kind, Kind::M607 | Kind::M711 | Kind::M719 | Kind::M724) {
        list.extend([(3, role::FORWARD, Remap::Mouse(5)), (4, role::BACK, Remap::Mouse(4))]);
    }
    match kind {
        Kind::M607 | Kind::M724 => list.push((5, role::DPI, DPI_CYCLE)),
        Kind::M711 => list.extend([(5, role::DPI_UP, DPI_UP), (6, role::DPI_DOWN, DPI_DOWN)]),
        // The fifth is the one that clicks three times.
        Kind::M719 => list.push((7, role::DPI, DPI_CYCLE)),
        Kind::M612 => list.extend([
            // Which of the two is in front, nobody noted.
            (4, role::FORWARD, Remap::Mouse(5)),
            (5, role::BACK, Remap::Mouse(4)),
            (6, role::DPI_UP, DPI_UP),
            (7, role::DPI_DOWN, DPI_DOWN),
        ]),
        Kind::M908 => {
            list.extend([(4, role::DPI_UP, DPI_UP), (5, role::DPI_DOWN, DPI_DOWN)]);
            // 1 to 0, then plus and minus of the keypad.
            let usages = (0x1E..=0x27).chain([0x57, 0x56]);
            list.extend(usages.zip(0..).map(|(usage, side)| {
                (
                    6 + u32::from(side),
                    role::SIDE + side,
                    Remap::Key { usage, modifiers: 0 },
                )
            }));
        }
        // Nobody knows where they are.
        Kind::M808 | Kind::M901 => return Vec::new(),
    }
    list.into_iter()
        .map(|(slot, role, own)| Button {
            role,
            place: IN_PROFILE + BUTTONS + 4 * slot,
            len: 4,
            at: 0,
            own,
        })
        .collect()
}

const CLICKS: [(u8, i32); 5] = [(0x81, 1), (0x82, 2), (0x83, 3), (0x84, 4), (0x85, 5)];
const KEYS: u8 = 0x8F;
const ONE_KEY: u8 = 0x90;
const MEDIA: u8 = 0x8E;

fn decode(bytes: &[u8]) -> Option<Remap> {
    Some(match bytes[..4] {
        [0, 0, 0, 0] => Remap::Nothing,
        [0x88, ..] => Remap::Special(Special::DpiCycle),
        [0x8A, ..] => Remap::Special(Special::DpiUp),
        [0x89, ..] => Remap::Special(Special::DpiDown),
        [KEYS, modifiers, usage, _] => Remap::Key { usage, modifiers },
        [ONE_KEY, _, usage, _] => Remap::Key { usage, modifiers: 0 },
        [MEDIA, 1, usage, _] => Remap::Media(usage.into()),
        [click, ..] => Remap::Mouse(value_of(&CLICKS, click)? as u8),
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    Some(match job {
        Remap::Nothing => vec![0; 4],
        Remap::Mouse(button) => vec![code_of(&CLICKS, button.into())?, 0, 0, 0],
        Remap::Special(Special::DpiCycle) => vec![0x88, 0, 0, 0],
        Remap::Special(Special::DpiUp) => vec![0x8A, 0, 0, 0],
        Remap::Special(Special::DpiDown) => vec![0x89, 0, 0, 0],
        Remap::Special(_) => return None,
        Remap::Key { usage, modifiers } => vec![KEYS, left(modifiers), usage, 0],
        // Only the usages of one byte are known to work.
        Remap::Media(usage) => vec![MEDIA, 1, u8::try_from(usage).ok()?, 0],
    })
}

/// The M908 has another kind for a key alone.
fn encode_single(job: Remap) -> Option<Vec<u8>> {
    match job {
        Remap::Key { usage, modifiers: 0 } => Some(vec![ONE_KEY, 0, usage, 0]),
        job => encode(job),
    }
}

fn encode_without_media(job: Remap) -> Option<Vec<u8>> {
    match job {
        Remap::Media(_) => None,
        job => encode(job),
    }
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Mouse {
        memory: Vec<u8>,
        base: u8,
        is_open: bool,
        writes: Vec<(usize, usize)>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (FRAME, REPORT));
        let at = usize::from(u16::from_le_bytes([report[2], report[3]]));
        let len = usize::from(report[4]);
        match report[1] {
            READ => {
                let mut reply = vec![2, 8, report[2], mouse.base + report[3], report[4], 0, 0xFA, 0xFA];
                reply.extend(&mouse.memory[at..at + len]);
                reply.resize(FRAME, 0);
                return Some(reply);
            }
            WRITE => {
                assert_eq!(mouse.is_open, at != PROFILE_IN_USE as usize);
                mouse.memory[at..at + len].copy_from_slice(&report[8..8 + len]);
                mouse.writes.push((at, len));
            }
            OPEN => mouse.is_open = report[2] == 0,
            APPLY => assert_eq!(report[2], 2),
            other => panic!("command {other:X} is never sent"),
        }
        None
    }

    fn mouse(product: u16) -> (SmallMouse, Answering<Mouse>) {
        let mut memory = vec![0; 0x500];
        memory[PROFILE_IN_USE as usize] = 1;
        for profile in 0..5 {
            let start = STARTS[profile] as usize;
            memory[RATES as usize + 2 * profile] = 1;
            for step in 0..5 {
                memory[start + 2 + 6 * step..][..5].copy_from_slice(&[1, 0x1F, 0, 0x1F, 0]);
            }
            for (slot, code) in [0x81, 0x82, 0x83, 0x99].into_iter().enumerate() {
                memory[start + 0x40 + 4 * slot] = code;
            }
            memory[PROFILE_LAMP as usize + 8 * profile..][..8].copy_from_slice(&[1, 1, 2, 3, 1, 0, 2, 2]);
        }
        let fake = Answering::new(
            Mouse {
                memory,
                base: known(product).unwrap().base.unwrap_or(0x47),
                is_open: false,
                writes: Vec::new(),
            },
            answer,
        );
        let mut link = Holtek::new(fake.clone(), product).unwrap();
        link.settle = Duration::ZERO;
        (connect(link, product).unwrap(), fake)
    }

    #[test]
    fn an_m908_is_read_and_changed_in_its_profile() {
        let (mut mouse, fake) = mouse(0xFC4D);
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", 2),
            ("dpi-active", 1),
            ("dpi-step-3", 1400),
            ("report-rate", 1000),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert!(fake.state().writes.is_empty());
        mouse.set_option("dpi-step-1", 12_400.into()).unwrap();
        mouse.set_option("report-rate", 500.into()).unwrap();
        let color = Rgb::new(9, 8, 7);
        let breathing = LedEffect::Breathing {
            color,
            period_ms: 3000,
            brightness: Brightness::percent(100).unwrap(),
        };
        mouse.set_option(LIGHT, OptionValue::Light(breathing)).unwrap();
        mouse
            .remap(role::SIDE, Some(Remap::Key { usage: 4, modifiers: 0 }))
            .unwrap();
        mouse.set_option("profile", 1.into()).unwrap();
        let state = fake.state();
        assert_eq!(
            state.writes,
            [(0x104, 5), (0x34, 2), (0x450, 8), (0x142 + 24, 4), (0x2C, 2)]
        );
        assert_eq!(state.memory[0x104..0x109], [1, 140, 1, 140, 1]);
        assert_eq!(state.memory[0x450..0x458], [1, 9, 8, 7, 1, 4, 4, 2]);
        assert!(!state.is_open);
    }

    #[test]
    fn an_m612_keeps_each_effect_apart() {
        let (mut mouse, fake) = mouse(0xFC61);
        let color = Rgb::new(9, 8, 7);
        mouse
            .set_option(LIGHT, OptionValue::Light(LedEffect::Fixed { color }))
            .unwrap();
        assert_eq!(fake.state().memory[0x446], 0x10);
        assert_eq!(fake.state().memory[0x468..0x470], [1, 9, 8, 7, 1, 0, 2, 2]);
        assert!(!mouse.can_do(Remap::Media(0xE9)));
        // The nearest it knows.
        let option = mouse.set_option("dpi-step-1", 510.into()).unwrap();
        assert_eq!(option.value, OptionValue::Number(500));
    }

    #[test]
    fn an_older_one_says_where_its_answers_start() {
        for (product, most) in [(0xFC38, 7200), (0xFC30, 10_000), (0xFC4F, 10_000)] {
            let (mut mouse, fake) = mouse(product);
            let image = mouse.read_image().unwrap();
            assert_eq!(number_of(&mouse.options(&image), "report-rate"), Some(1000));
            mouse.set_option("dpi-step-1", most.into()).unwrap();
            mouse.set_option("dpi-step-2", 800.into()).unwrap();
            let light = LedEffect::Cycle {
                period_ms: period(8),
                brightness: Brightness::percent(66).unwrap(),
            };
            mouse.set_option(LIGHT, OptionValue::Light(light)).unwrap();
            mouse.remap(role::BACK, Some(Remap::Nothing)).unwrap();
            let state = fake.state();
            let double = if most == 7200 { 0x53 } else { 0x73 };
            assert_eq!(state.memory[0x104..0x109], [1, double, 1, double, 1]);
            assert_eq!(state.memory[0x10A..0x10F], [1, 0x12, 0, 0x12, 0]);
            assert_eq!(state.memory[0x450..0x458], [1, 1, 2, 3, 1, 8, 8, 2]);
            assert_eq!(state.memory[0x152..0x156], [0; 4]);
        }
    }

    #[test]
    fn a_job_goes_back_and_forth() {
        for job in [
            Remap::Nothing,
            Remap::Mouse(5),
            Remap::Special(Special::DpiUp),
            Remap::Media(0xE9),
            Remap::Key { usage: 4, modifiers: 3 },
        ] {
            assert_eq!(decode(&encode(job).unwrap()), Some(job));
        }
        assert_eq!(decode(&[0x99, 0x81, 3, 0]), None);
    }

    #[test]
    fn only_the_settings_are_written() {
        assert!(is_setting(0x42, 0xA0) && is_setting(0x2C, 2) && is_setting(0x446, 42));
        for (address, len) in [(0, 2), (0x2E, 1), (0xE2, 1), (0x42, 0xA1), (0x470, 1)] {
            assert!(!is_setting(address, len), "{address:X}");
        }
        for kind in [Kind::M607, Kind::M612, Kind::M711, Kind::M808, Kind::M908] {
            assert!(dpi_table(kind).is_sorted_by(|a, b| a.0 < b.0));
        }
    }
}
