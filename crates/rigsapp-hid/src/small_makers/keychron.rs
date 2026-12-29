//! Keychron's mice (M, G, LM and BM series) that its Launcher sets on their own collection: 63-byte
//! commands for the reading and the buttons, 20-byte ones for the settings.
//!
//! The first ones, at 1000 Hz, are set on a channel that is not their maker's own: Rigsapp does
//! not open it, and does not show them.

use std::time::{Duration, Instant};

use super::buttons::{Button, Buttons, role};
use super::field::{Field, degrees, fill, flag, kind_of, value_of};
use super::{DPI_ACTIVE, DPI_STEP, DPI_STEPS, Layout, Link, PROFILE as PROFILE_ID, SmallMouse, silence, unknown_place};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const KEYCHRON: u16 = 0x3434;
pub const USAGE: (u16, u16) = (0xFFC1, 1);

const LONG: u8 = 0xB3;
const SHORT: u8 = 0xB5;
pub const REPORTS: &[u8] = &[LONG, SHORT];
const LONG_LEN: usize = 64;
const SHORT_LEN: usize = 21;
const TIMEOUT: Duration = Duration::from_millis(1000);

const RECEIVERS: [u16; 8] = [0xD024, 0xD026, 0xD027, 0xD028, 0xD029, 0xD030, 0xD031, 0xD05A];

/// Codes of the lift-off, in tenths of a millimetre.
type Heights = &'static [(u8, i32)];
const TWO: Heights = &[(1, 10), (2, 20)];
const THREE: Heights = &[(3, 7), (1, 10), (2, 20)];
const FOUR: Heights = &[(2, 9), (3, 12), (4, 14), (5, 16)];
const ELEVEN: Heights = &[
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

/// A button that not all have: its number in the mouse, and what it does when new.
type More = &'static [(u8, u8, Remap)];
const PAGE_UP: Remap = Remap::Key {
    usage: 0x4B,
    modifiers: 0,
};
const PAGE_DOWN: Remap = Remap::Key {
    usage: 0x4E,
    modifiers: 0,
};
const LEFT_TILT: Remap = Remap::Special(Special::TiltLeft);
const RIGHT_TILT: Remap = Remap::Special(Special::TiltRight);
const CYCLE: Remap = Remap::Special(Special::DpiCycle);
const NONE: More = &[];
const TILT: More = &[(9, role::TILT_LEFT, LEFT_TILT), (8, role::TILT_RIGHT, RIGHT_TILT)];
const M6_TILT: More = &[(8, role::TILT_LEFT, LEFT_TILT), (9, role::TILT_RIGHT, RIGHT_TILT)];
const TWO_SIDES: More = &[
    (6, role::RIGHT_BACK, Remap::Mouse(4)),
    (5, role::RIGHT_FORWARD, Remap::Mouse(5)),
];
const PAGES: More = &[(6, role::RIGHT_BACK, PAGE_DOWN), (5, role::RIGHT_FORWARD, PAGE_UP)];
const THUMB: More = &[(7, role::SIDE, PAGE_DOWN)];
const FIFTH_THUMB: More = &[(5, role::SIDE, PAGE_DOWN)];
const FIFTH_DPI: More = &[(5, role::DPI, CYCLE)];
const SEVENTH_DPI: More = &[(7, role::DPI, CYCLE)];

struct Model {
    product: u16,
    name: &'static str,
    dpi: (i32, i32),
    max_rate: i32,
    lifts: Heights,
    /// The number of its back button: the forward one has the other of 3 and 4.
    back: u8,
    more: More,
    has_light: bool,
}

const fn model(product: u16, name: &'static str, lifts: Heights, back: u8, more: More) -> Model {
    Model {
        product,
        name,
        dpi: (50, 30_000),
        max_rate: 8000,
        lifts,
        back,
        more,
        has_light: false,
    }
}

impl Model {
    const fn slow(mut self, min: i32, max: i32) -> Self {
        self.dpi = (min, max);
        self.max_rate = 1000;
        self
    }

    const fn up_to(mut self, max: i32) -> Self {
        self.dpi.1 = max;
        self
    }

    const fn lit(mut self) -> Self {
        self.has_light = true;
        self
    }
}

const BACK: u8 = 3;
const FORWARD: u8 = 4;

const MODELS: [Model; 57] = [
    model(0xD033, "M3", TWO, FORWARD, NONE).slow(100, 26_000).lit(),
    model(0xD035, "M1", TWO, FORWARD, TWO_SIDES).slow(100, 26_000).lit(),
    model(0xD036, "M3 Mini", TWO, FORWARD, NONE).slow(100, 26_000),
    model(0xD03B, "M2", TWO, FORWARD, NONE).slow(100, 26_000),
    model(0xD03D, "M2 Mini", TWO, FORWARD, NONE).slow(100, 26_000),
    model(0xD03F, "M6", TWO, FORWARD, M6_TILT).slow(100, 26_000),
    model(0xD043, "M4", TWO, BACK, NONE).slow(100, 26_000),
    model(0xD044, "M7", TWO, FORWARD, THUMB).slow(100, 26_000),
    model(0xD048, "M5 8K", THREE, BACK, NONE),
    model(0xD049, "M6 8K", THREE, FORWARD, TILT),
    model(0xD04A, "M3 KM", TWO, FORWARD, NONE).slow(50, 26_000).lit(),
    model(0xD04C, "M3 Combo", &[], FORWARD, FIFTH_THUMB).slow(50, 12_000),
    model(0xD04D, "M2 Mini Combo", TWO, BACK, NONE).slow(50, 26_000),
    model(0xD04E, "M3 Combo", &[], FORWARD, FIFTH_THUMB).slow(50, 12_000),
    model(0xD04F, "M3 Mini", &[], FORWARD, NONE).slow(50, 12_000),
    model(0xD050, "M3 8K", THREE, BACK, THUMB),
    model(0xD051, "M3 Mini 8K", THREE, BACK, NONE),
    model(0xD052, "M2 8K", THREE, BACK, NONE),
    model(0xD053, "M4 8K", THREE, BACK, NONE),
    model(0xD054, "M1 8K", THREE, FORWARD, PAGES),
    model(0xD055, "M2 Mini 8K", THREE, BACK, NONE),
    model(0xD056, "M7 8K", THREE, BACK, THUMB),
    model(0xD058, "BM22", &[], BACK, FIFTH_DPI).slow(100, 2400),
    model(0xD059, "M1", TWO, FORWARD, TWO_SIDES).slow(100, 26_000).lit(),
    model(0xD060, "M6", THREE, BACK, TILT).slow(100, 26_000),
    model(0xD061, "BM24", &[], BACK, FIFTH_DPI).slow(100, 2400),
    model(0xD062, "BM25", &[], BACK, FIFTH_DPI).slow(100, 2400),
    model(0xD063, "BM26", &[], 0, NONE).slow(100, 2400),
    model(0xD064, "M6", &[], BACK, TILT).slow(50, 12_000),
    model(0xD067, "M6 SE", &[], BACK, TILT).slow(50, 12_000),
    model(0xD068, "M5", &[], FORWARD, NONE).slow(50, 12_000),
    model(0xD069, "M7", &[], FORWARD, THUMB).slow(50, 12_000),
    model(0xD06B, "LM7", TWO, BACK, NONE).up_to(26_000),
    model(0xD06C, "LM7 Ultra", THREE, BACK, NONE),
    model(0xD06D, "G4", THREE, BACK, NONE),
    model(0xD06E, "G3", THREE, BACK, NONE),
    model(0xD06F, "G5", THREE, BACK, NONE),
    model(0xD070, "BM27", &[], FORWARD, SEVENTH_DPI).slow(100, 2400),
    model(0xD073, "M5 SE", &[], FORWARD, SEVENTH_DPI).slow(100, 2400),
    model(0xD074, "G3 HE", THREE, BACK, NONE),
    model(0xD075, "M8", THREE, BACK, NONE),
    model(0xD076, "M3 V2", TWO, FORWARD, NONE).up_to(26_000).lit(),
    model(0xD079, "BM28", &[], FORWARD, SEVENTH_DPI).slow(100, 2400),
    model(0xD080, "G4 HE", THREE, BACK, NONE),
    model(0xD082, "BM28 8K", &[], BACK, FIFTH_DPI).up_to(6000),
    model(0xD083, "G3 HE", FOUR, BACK, NONE).up_to(40_000),
    model(0xD084, "T1 HE", &[], FORWARD, SEVENTH_DPI).slow(100, 2400),
    model(0xD086, "G6 HE", ELEVEN, FORWARD, NONE).up_to(40_000),
    model(0xD087, "G5 HE", THREE, BACK, NONE).up_to(40_000),
    model(0xD08A, "M6 HE", THREE, FORWARD, TILT),
    model(0xD08C, "G10 HE", THREE, BACK, NONE),
    model(0xD091, "M8 HE", THREE, BACK, NONE),
    model(0xD092, "G9 HE", THREE, BACK, NONE),
    model(0xD09D, "G6 HE", ELEVEN, FORWARD, NONE).up_to(40_000),
    model(0xD0A2, "G6 HE", ELEVEN, FORWARD, NONE).up_to(40_000),
    model(0xD0A3, "G3 HE", ELEVEN, BACK, NONE).up_to(40_000),
    model(JAMES_DONKEY, "RSR7 Ultra+", THREE, BACK, NONE),
];
/// Another maker's, on the same base.
const JAMES_DONKEY: u16 = 0xD085;

fn find(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.product == product)
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == KEYCHRON && (RECEIVERS.contains(&product) || find(product).is_some())
}

// The places: a part of what the mouse says of itself, or a command of its own.
const PROFILE: u32 = 1;
const DPI: u32 = 2;
const SENSOR: u32 = 3;
const ANGLE: u32 = 4;
const DEBOUNCE: u32 = 5;
const SLEEP: u32 = 6;
const RATE: u32 = 7;
const LIGHT: u32 = 8;
const CLICKS: u32 = 9;
/// Then the number of the button.
const BUTTON: u32 = 0x100;

const STEPS: usize = 5;
/// The step in use, how many, the steps, those of the vertical axis and what tells them apart.
const DPI_LEN: usize = 2 + 2 * STEPS + VERTICAL_LEN;
const VERTICAL_LEN: usize = 2 * STEPS + 8;
const GEARS: usize = 6;
/// The gear in use, how many, and the rate of each.
const RATE_LEN: usize = 2 + GEARS;
/// The lift-off's code and level, the flags, and the sensor's top speed.
const SENSOR_LEN: usize = 4;
const LIGHT_LEN: usize = 6;
const CLICK: usize = 22;
/// What is set in each click's record: the rest is what its sensor measures.
const CLICK_LEN: usize = 14;
const RECORD: usize = 8;

const ACK: u8 = 0xE4;

/// What this very mouse can do.
#[derive(Debug, Clone, Copy, Default)]
struct Features {
    gears: bool,
    top_speed: bool,
    angle: bool,
    magnetic: bool,
    both_clicks: bool,
    vertical: bool,
    gears_by_link: bool,
    levels: bool,
}

impl Features {
    fn new([first, second, third, fourth]: [u8; 4]) -> Self {
        Self {
            gears: first & 0x10 != 0,
            top_speed: first & 0x80 != 0,
            angle: second & 0x04 != 0,
            magnetic: second & 0x68 != 0,
            both_clicks: second & 0x08 != 0,
            vertical: third & 0x01 != 0,
            gears_by_link: third & 0x02 != 0,
            levels: fourth & 0x10 != 0,
        }
    }
}

pub struct Keychron<T: Transport> {
    transport: T,
    timeout: Duration,
    /// By cable, by its receiver or by Bluetooth: some settings are kept for each.
    mode: usize,
    version: u16,
    features: Features,
    /// What each button does when new, by its number.
    own: Vec<(u8, Remap)>,
}

impl<T: Transport> Keychron<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            timeout: TIMEOUT,
            mode: 0,
            version: 0,
            features: Features::default(),
            own: Vec::new(),
        }
    }

    /// The mouse answers with the next number, then what it was asked.
    fn ask(&mut self, report: u8, payload: &[u8], is_it: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        let mut packet = vec![0; if report == LONG { LONG_LEN } else { SHORT_LEN }];
        packet[0] = report;
        packet[1..=payload.len()].copy_from_slice(payload);
        for _ in 0..2 {
            while self.transport.read(Duration::ZERO)?.is_some() {}
            self.transport.write(&packet)?;
            let end = Instant::now() + self.timeout;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                match self.transport.read(left)? {
                    Some(answer) if answer.first() == Some(&(report + 1)) && is_it(&answer[1..]) => {
                        return Ok(answer[1..].to_vec());
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }
        Err(silence())
    }

    fn get(&mut self, report: u8, payload: &[u8], len: usize) -> Result<Vec<u8>, Error> {
        let answer = self.ask(report, payload, |answer| answer.first() == payload.first())?;
        if answer.len() < len {
            return Err(Error::Malformed("a short answer"));
        }
        Ok(answer)
    }

    fn set(&mut self, report: u8, payload: &[u8]) -> Result<(), Error> {
        let command = payload[0];
        let answer = self.ask(report, payload, |answer| {
            matches!(answer, [ACK, _, said, ..] if *said == command)
                || report == SHORT && answer.first() == Some(&command)
        })?;
        match answer[..] {
            [ACK, code, ..] if code != 0 => Err(Error::Refused(format!(
                "the mouse refused command {command:02X} (code {code})"
            ))),
            _ => Ok(()),
        }
    }

    fn status(&mut self) -> Result<Vec<u8>, Error> {
        self.get(LONG, &[0x06], 62)
    }

    /// The two clicks' records, left then right.
    fn clicks(&mut self) -> Result<[Vec<u8>; 2], Error> {
        let answer = self.get(LONG, &[0x65], 2 + 2 * CLICK)?;
        let mut records = answer[2..2 + 2 * CLICK].chunks(CLICK);
        let left = records.clone().find(|record| record[0] == 0);
        let right = records.find(|record| record[0] == 2);
        match (left, right) {
            (Some(left), Some(right)) => Ok([left.to_vec(), right.to_vec()]),
            _ => Err(Error::Malformed("the clicks are not where they should be")),
        }
    }
}

/// The number of the button at this place.
fn button_index(place: u32) -> Result<u8, Error> {
    let index = place.checked_sub(BUTTON).ok_or_else(unknown_place)?;
    u8::try_from(index).map_err(|_| unknown_place())
}

impl<T: Transport + Send> Link for Keychron<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let bytes = match place {
            PROFILE => vec![self.status()?[1]],
            DEBOUNCE => vec![self.status()?[17]],
            SLEEP => vec![self.status()?[18]],
            ANGLE => vec![self.status()?[55]],
            SENSOR => {
                let status = self.status()?;
                vec![status[15] & 3, status[61] & 0x0F, status[15] & 0x5C, status[52] & 1]
            }
            DPI if self.features.vertical => {
                let all = self.get(LONG, &[0x49], 45)?;
                let active = all[1 + self.mode] & 0x0F;
                [
                    &[active, all[4]],
                    &all[5..5 + 2 * STEPS],
                    &all[21..21 + 2 * STEPS],
                    &all[37..45],
                ]
                .concat()
            }
            DPI => {
                let status = self.status()?;
                let mut bytes = vec![status[2 + self.mode] & 0x0F, status[16]];
                bytes.extend(&status[5..5 + 2 * STEPS]);
                bytes.resize(DPI_LEN, 0);
                bytes
            }
            RATE if self.features.gears_by_link => {
                let all = self.get(SHORT, &[0x4B], 5 + 2 * GEARS)?;
                let set = usize::from(self.mode == 1);
                [&[all[1 + set], all[3 + set]], &all[5 + set * GEARS..][..GEARS]].concat()
            }
            RATE => {
                let status = self.status()?;
                [&[status[2 + self.mode] >> 4, status[49]], &status[43..43 + GEARS]].concat()
            }
            LIGHT => {
                let light = self.ask(SHORT, &[0x23], |answer| answer.first() == Some(&0x21))?;
                light
                    .get(1..=LIGHT_LEN)
                    .ok_or(Error::Malformed("a short answer"))?
                    .to_vec()
            }
            CLICKS => {
                let clicks = self.clicks()?;
                clicks
                    .iter()
                    .flat_map(|record| [&record[..9], &record[12..17]].concat())
                    .collect()
            }
            button => {
                let index = button_index(button)?;
                let answer = self.ask(LONG, &[0x62, index], |answer| answer.starts_with(&[0x62, index]))?;
                let mut record = answer
                    .get(3..3 + RECORD)
                    .ok_or(Error::Malformed("a short answer"))?
                    .to_vec();
                if record[0] == 0 {
                    // Nobody changed it.
                    let own = self.own.iter().find(|(known, _)| *known == index);
                    record = own.and_then(|(_, own)| encode(*own)).unwrap_or(record);
                }
                record
            }
        };
        if bytes.len() == len {
            Ok(bytes)
        } else {
            Err(Error::Malformed("a short answer"))
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        match place {
            PROFILE => self.set(SHORT, &[0x0E, bytes[0]]),
            DEBOUNCE => self.set(SHORT, &[0x43, bytes[0]]),
            SLEEP => self.set(SHORT, &[0x0A, 1, bytes[0]]),
            ANGLE => self.set(SHORT, &[0x42, 0, 0, 0, 0, 0, 0, 0, 0, 2, bytes[0]]),
            SENSOR => {
                let on = |bit: u8| if bytes[2] & bit != 0 { 1 } else { 2 };
                let mut packet = vec![
                    0x42,
                    bytes[0],
                    on(4),
                    on(8),
                    on(0x10),
                    0,
                    3 - on(0x40),
                    0,
                    1 + bytes[3],
                    0,
                    0,
                    0,
                ];
                if self.features.levels {
                    packet[1] = 0;
                    packet[11] = bytes[1];
                }
                if !self.features.top_speed {
                    packet[8] = 0;
                }
                self.set(SHORT, &packet)
            }
            DPI if self.features.vertical => {
                let mut packet = [0; 45];
                packet[0] = 0x48;
                // The old firmware puts the rate beside the step, and reads neither from here.
                let active = if self.version >= FLAGS_WITH_VERSION {
                    bytes[0]
                } else {
                    bytes[0] << 4 | bytes[0]
                };
                packet[1..4].fill(active);
                packet[4] = bytes[1];
                packet[5..5 + 2 * STEPS].copy_from_slice(&bytes[2..2 + 2 * STEPS]);
                packet[21..21 + 2 * STEPS].copy_from_slice(&bytes[2 + 2 * STEPS..2 + 4 * STEPS]);
                packet[37..].copy_from_slice(&bytes[2 + 4 * STEPS..]);
                self.set(LONG, &packet)
            }
            DPI => {
                let mut packet = vec![0x40, bytes[0], bytes[0], bytes[0]];
                packet.extend(&bytes[2..2 + 2 * STEPS]);
                packet.push(bytes[1]);
                self.set(SHORT, &packet)
            }
            RATE if self.features.gears_by_link => {
                let mut packet = self.get(SHORT, &[0x4B], 5 + 2 * GEARS)?;
                packet.truncate(5 + 2 * GEARS);
                packet[0] = 0x4A;
                let set = usize::from(self.mode == 1);
                packet[1 + set] = bytes[0];
                packet[3 + set] = bytes[1];
                packet[5 + set * GEARS..][..GEARS].copy_from_slice(&bytes[2..]);
                self.set(SHORT, &packet)
            }
            RATE => {
                let mut packet = vec![0x41, bytes[0], bytes[0]];
                packet.extend(&bytes[2..]);
                packet.push(bytes[1]);
                self.set(SHORT, &packet)
            }
            LIGHT => self.set(SHORT, &[&[0x24], bytes].concat()),
            CLICKS => {
                let now = self.clicks()?;
                let mut packet = vec![0x55, 2];
                for (mut record, new) in now.into_iter().zip(bytes.chunks(CLICK_LEN)) {
                    record[..9].copy_from_slice(&new[..9]);
                    record[12..17].copy_from_slice(&new[9..]);
                    record[17..].fill(0);
                    packet.extend(record);
                }
                self.set(LONG, &packet)
            }
            button => {
                let mut packet = vec![0x52, button_index(button)?, 0];
                packet.extend(bytes);
                self.set(LONG, &packet)
            }
        }
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let battery = self.status()?[19];
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent((battery & 0x7F).min(100)),
            charging: if battery & 0x80 == 0 {
                Charging::Discharging
            } else {
                Charging::Charging
            },
            raw: [battery, 0, 0, 0],
        }))
    }
}

/// From this version on, the mouse says what it can do with it; before, in its status.
const FLAGS_WITH_VERSION: u16 = 6;

pub fn connect<T: Transport + Send + 'static>(mut link: Keychron<T>, product: u16) -> Result<SmallMouse, Error> {
    let mut product = product;
    let is_receiver = RECEIVERS.contains(&product);
    if is_receiver {
        let paired = link.get(SHORT, &[0x03], 7)?;
        let there = paired[2..]
            .chunks_exact(5)
            .take(paired[1].into())
            .find(|mouse| mouse[4] == 1);
        product = match there {
            Some(mouse) => u16::from_le_bytes([mouse[2], mouse[3]]),
            None => return Err(silence()),
        };
    }
    let model = find(product).ok_or_else(|| Error::Refused(format!("an unknown Keychron model, {product:04X}")))?;
    let version = link.get(SHORT, &[0x02, is_receiver.into()], 16)?;
    link.version = u16::from_le_bytes([version[1], version[2]]);
    link.mode = usize::from(version[9] & 7).min(2);
    let status = link.status()?;
    link.features = Features::new(if link.version >= FLAGS_WITH_VERSION {
        [version[11], version[12], version[13], version[15]]
    } else {
        [status[26], status[53], status[60], 0]
    });
    let buttons = buttons(model);
    link.own = buttons
        .list
        .iter()
        .map(|button| ((button.place - BUTTON) as u8, button.own))
        .collect();
    let layout = Layout {
        maker: if product == JAMES_DONKEY {
            "James Donkey"
        } else {
            "Keychron"
        },
        name: model.name.to_owned(),
        fields: fields(model, link.features, &status),
        buttons: Some(buttons),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const RATES: [(u8, i32); GEARS] = [(0, 125), (1, 500), (2, 1000), (3, 2000), (4, 4000), (5, 8000)];

fn numbers(count: usize) -> Vec<(u8, i32)> {
    (0..count as u8).map(|index| (index, i32::from(index) + 1)).collect()
}

fn fields(model: &Model, features: Features, status: &[u8]) -> Vec<Field> {
    let mut fields = Vec::new();
    let profiles = usize::from(status[50]).min(5);
    if profiles > 1 {
        fields.push(Field::codes(PROFILE_ID, (PROFILE, 1), 0, &numbers(profiles)));
    }
    fields.extend(dpi_fields(model, features.vertical));
    fields.push(rate(model, features.gears));
    let sensor = (SENSOR, SENSOR_LEN);
    let height = usize::from(features.levels);
    let mut lifts = model.lifts.to_vec();
    if features.levels {
        lifts.sort_unstable();
        let count = usize::from(status[61] >> 4);
        if count > 0 {
            lifts.truncate(count);
        }
    }
    if !lifts.is_empty() {
        lifts.sort_unstable_by_key(|(_, tenths)| *tenths);
        fields.push(Field::codes("lift-off-mm", sensor, height, &lifts));
        fields.push(flag("motion-sync", sensor, 2, 0x10));
        fields.push(flag("angle-snapping", sensor, 2, 0x08));
        fields.push(flag("ripple-control", sensor, 2, 0x04));
    }
    if features.top_speed {
        fields.push(Field::switch("high-performance", sensor, 3));
    }
    fields.push(flag("wheel-invert", sensor, 2, 0x40));
    if features.angle {
        fields.push(degrees((ANGLE, 1), 0, 90));
    }
    fields.push(Field::range("debounce", (DEBOUNCE, 1), 0, (0, 20, 1), 1));
    if features.magnetic {
        fields.extend(clicks(features.both_clicks));
    }
    let minutes = [1u8, 3, 5, 10, 15, 30, 60, 120, 240].map(|minutes| (minutes, i32::from(minutes) * 60));
    fields.push(Field::codes("auto-sleep", (SLEEP, 1), 0, &minutes));
    if model.has_light {
        fields.push(light());
    }
    fields
}

fn dpi_fields(model: &Model, has_vertical: bool) -> Vec<Field> {
    let whole = (DPI, DPI_LEN);
    let (min, max) = model.dpi;
    let mut fields = vec![
        Field::new(
            DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: STEPS as i32,
                step: 1,
            },
            whole,
            |bytes| Some(bytes[1].into()).filter(|steps| (1..=STEPS as i32).contains(steps)),
            |bytes, steps| {
                let before = usize::from(bytes[1]).clamp(1, STEPS);
                fill(bytes, (2, 2), before, steps as usize);
                fill(bytes, (2 + 2 * STEPS, 2), before, steps as usize);
                bytes[1] = steps as u8;
                Some(())
            },
        ),
        Field::codes(DPI_ACTIVE, whole, 0, &numbers(STEPS)),
    ];
    fields.extend((0..STEPS).map(|index| {
        let at = 2 + 2 * index;
        let vertical = at + 2 * STEPS;
        Field::new(
            format!("{DPI_STEP}{}", index + 1),
            OptionKind::Range { min, max, step: 50 },
            whole,
            move |bytes| Some(u16::from_le_bytes([bytes[at], bytes[at + 1]]).into()).filter(|dpi| *dpi > 0),
            move |bytes, dpi| {
                let dpi = u16::try_from(dpi).ok()?.to_le_bytes();
                // The two axes move together as long as they are the same.
                if has_vertical && bytes[at..at + 2] == bytes[vertical..vertical + 2] {
                    bytes[vertical..vertical + 2].copy_from_slice(&dpi);
                }
                bytes[at..at + 2].copy_from_slice(&dpi);
                Some(())
            },
        )
    }));
    fields
}

/// A button of the mouse goes from one gear to the next: a rate that has none takes the place of
/// the one in use.
fn rate(model: &Model, can_change: bool) -> Field {
    let rates: Vec<(u8, i32)> = RATES.into_iter().filter(|(_, rate)| *rate <= model.max_rate).collect();
    let codes = rates.clone();
    Field::new(
        "report-rate",
        kind_of(&rates),
        (RATE, RATE_LEN),
        move |bytes| {
            let gear = usize::from(bytes[0]).min(GEARS - 1);
            value_of(&rates, bytes[2 + gear])
        },
        move |bytes, wanted| {
            let (code, _) = codes.iter().find(|(_, rate)| *rate == wanted)?;
            let count = usize::from(bytes[1]).clamp(1, GEARS);
            if let Some(gear) = bytes[2..2 + count].iter().position(|known| known == code) {
                bytes[0] = gear as u8;
            } else if can_change {
                *bytes.get_mut(2 + usize::from(bytes[0]))? = *code;
            } else {
                return None;
            }
            Some(())
        },
    )
}

/// The clicks go from 0 to 0.65 mm.
const TRAVEL: i32 = 65;

/// Of the clicks that measure how far they are pressed.
fn clicks(can_choose: bool) -> Vec<Field> {
    let whole = (CLICKS, 2 * CLICK_LEN);
    let word = |bytes: &[u8], at: usize| i32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
    let put =
        |bytes: &mut [u8], at: usize, value: i32| bytes[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
    let mut fields = Vec::new();
    if can_choose {
        fields.push(Field::new(
            "magnetic-clicks",
            OptionKind::Switch,
            whole,
            |bytes| match bytes[9] & 0x0F {
                1 => Some(0),
                2 => Some(1),
                _ => None,
            },
            |bytes, on| {
                for at in [9, 9 + CLICK_LEN] {
                    bytes[at] = bytes[at] & 0xF0 | (on as u8 + 1);
                }
                Some(())
            },
        ));
    }
    for (side, first) in [("left", 0), ("right", CLICK_LEN)] {
        let [point, back, mode, down, up] = [first + 5, first + 7, first + 9, first + 10, first + 12];
        fields.push(Field::new(
            format!("{side}-click-depth"),
            OptionKind::Range {
                min: 10,
                max: TRAVEL,
                step: 5,
            },
            whole,
            move |bytes| Some(word(bytes, point)).filter(|depth| (10..=TRAVEL).contains(depth)),
            move |bytes, depth| {
                put(bytes, point, depth);
                put(bytes, back, (depth - 10).max(5));
                // What is left under the click is all it can move by.
                let rapid = word(bytes, down).min(TRAVEL - depth);
                if rapid <= 0 {
                    bytes[mode] &= 0x0F;
                }
                put(bytes, down, rapid.max(1));
                put(bytes, up, rapid.max(1));
                Some(())
            },
        ));
        fields.push(Field::new(
            format!("{side}-rapid-depth"),
            OptionKind::Range {
                min: 0,
                max: 550,
                step: 50,
            },
            whole,
            move |bytes| match bytes[mode] >> 4 {
                0 => Some(0),
                1 => Some(word(bytes, down) * 10),
                _ => None,
            },
            move |bytes, micrometres| {
                let depth = (micrometres / 10).min(TRAVEL - word(bytes, point));
                bytes[mode] = bytes[mode] & 0x0F | if depth > 0 { 0x10 } else { 0 };
                put(bytes, down, depth.max(1));
                put(bytes, up, depth.max(1));
                Some(())
            },
        ));
    }
    fields
}

/// The slowest turn of an animated light, and the fastest.
const SLOWEST_MS: u32 = 10_000;
const FASTEST_MS: u32 = 1000;

fn light() -> Field {
    Field::light(
        "light",
        &[0, 1, 3, 0x0A],
        (LIGHT, LIGHT_LEN),
        |bytes| {
            let color = Rgb::from_bytes([bytes[3], bytes[4], bytes[5]]);
            let percent = (u32::from(bytes[1]) * 100).div_ceil(255).clamp(1, 100) as u8;
            let brightness = Brightness::percent(percent)?;
            let period_ms = (SLOWEST_MS - u32::from(bytes[2]) * (SLOWEST_MS - FASTEST_MS) / 255) as u16;
            Some(match bytes[0] {
                0 => LedEffect::Off,
                1 => LedEffect::Fixed { color },
                2 => LedEffect::Breathing {
                    color,
                    period_ms,
                    brightness,
                },
                3 => LedEffect::Cycle { period_ms, brightness },
                // A wave, and others of its maker's.
                other => LedEffect::Unknown([other; 11]),
            })
        },
        |bytes, effect| {
            let mut animate = |period_ms: u16, brightness: Brightness| {
                let period = u32::from(period_ms).clamp(FASTEST_MS, SLOWEST_MS);
                bytes[1] = (u32::from(brightness.value()) * 255 / 100) as u8;
                bytes[2] = ((SLOWEST_MS - period) * 255 / (SLOWEST_MS - FASTEST_MS)) as u8;
            };
            match effect {
                LedEffect::Off => bytes[0] = 0,
                LedEffect::Fixed { color } => {
                    bytes[..2].copy_from_slice(&[1, 255]);
                    bytes[3..].copy_from_slice(&color.to_bytes());
                }
                LedEffect::Breathing {
                    color,
                    period_ms,
                    brightness,
                } => {
                    animate(period_ms, brightness);
                    bytes[0] = 2;
                    bytes[3..].copy_from_slice(&color.to_bytes());
                }
                LedEffect::Cycle { period_ms, brightness } => {
                    animate(period_ms, brightness);
                    bytes[0] = 3;
                }
                LedEffect::Unknown(_) => return None,
            }
            Some(())
        },
    )
}

fn buttons(model: &Model) -> Buttons {
    let button = |index: u8, role: u8, own: Remap| Button {
        role,
        place: BUTTON + u32::from(index),
        len: RECORD,
        at: 0,
        own,
    };
    // Only this one follows the order of the system's buttons.
    let (right, middle) = if model.product == 0xD043 { (1, 2) } else { (2, 1) };
    let mut list = vec![
        button(0, role::LEFT, Remap::Mouse(1)),
        button(right, role::RIGHT, Remap::Mouse(2)),
        button(middle, role::MIDDLE, Remap::Mouse(3)),
    ];
    if model.back != 0 {
        list.push(button(model.back, role::BACK, Remap::Mouse(4)));
        list.push(button(BACK + FORWARD - model.back, role::FORWARD, Remap::Mouse(5)));
    }
    list.extend(model.more.iter().map(|&(index, role, own)| button(index, role, own)));
    Buttons { list, decode, encode }
}

fn decode(record: &[u8]) -> Option<Remap> {
    Some(match *record.get(..5)? {
        [1, bit @ (1 | 2 | 4 | 8 | 16), 0, 0, _] => Remap::Mouse(bit.trailing_zeros() as u8 + 1),
        [1, 0, 0, 0xFE, _] => LEFT_TILT,
        [1, 0, 0, 2, _] => RIGHT_TILT,
        [2, modifiers, usage, 0, _] => Remap::Key { usage, modifiers },
        [3, low, high, ..] => Remap::Media(u16::from_le_bytes([low, high])),
        [5, 1, ..] => CYCLE,
        [5, 2, ..] => Remap::Special(Special::DpiUp),
        [5, 3, ..] => Remap::Special(Special::DpiDown),
        [8, 7, modifiers, usage, _] => Remap::Key { usage, modifiers },
        [9, ..] => Remap::Nothing,
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    let mut record = match job {
        Remap::Mouse(button @ 1..=5) => vec![1, 1 << (button - 1)],
        LEFT_TILT => vec![1, 0, 0, 0xFE],
        RIGHT_TILT => vec![1, 0, 0, 2],
        Remap::Key { usage, modifiers } => vec![2, modifiers, usage],
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            vec![3, low, high]
        }
        CYCLE => vec![5, 1],
        Remap::Special(Special::DpiUp) => vec![5, 2],
        Remap::Special(Special::DpiDown) => vec![5, 3],
        Remap::Nothing => vec![9],
        _ => return None,
    };
    record.resize(RECORD, 0);
    Some(record)
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        status: [u8; 63],
        vertical: [u8; 63],
        clicks: Vec<u8>,
        buttons: [[u8; RECORD]; 16],
        flags: [u8; 4],
        light: [u8; LIGHT_LEN],
    }

    impl Mouse {
        fn new(flags: [u8; 4]) -> Self {
            let mut status = [0; 63];
            status[..20].copy_from_slice(&[
                6,
                1,
                0x20,
                0x31,
                0,
                0x90,
                1,
                0x20,
                3,
                0x40,
                6,
                0,
                0,
                0,
                0,
                0x14,
                3,
                2,
                5,
                0x80 | 64,
            ]);
            status[43..51].copy_from_slice(&[2, 3, 4, 5, 0, 0, 4, 3]);
            status[61] = 0xB3;
            let mut vertical = [0; 63];
            vertical[..5].copy_from_slice(&[0x49, 0, 1, 0, 3]);
            for first in [5, 21] {
                vertical[first..first + 6].copy_from_slice(&[0x90, 1, 0x20, 3, 0x40, 6]);
            }
            let mut clicks = vec![0; 2 * CLICK];
            for (record, id) in clicks.chunks_mut(CLICK).zip([2, 0]) {
                record[0] = id;
                record[5..9].copy_from_slice(&[30, 0, 20, 0]);
                record[10] = 77;
                record[12..17].copy_from_slice(&[0x12, 10, 0, 10, 0]);
                record[20] = 99;
            }
            Self {
                status,
                vertical,
                clicks,
                buttons: [[0; RECORD]; 16],
                flags,
                light: [4, 255, 128, 1, 2, 3],
            }
        }
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        let mut reply = match report[0] {
            LONG => vec![0xB4],
            SHORT => vec![0xB6],
            other => panic!("report {other:02X}"),
        };
        assert_eq!(report.len(), if report[0] == LONG { LONG_LEN } else { SHORT_LEN });
        let body = &report[1..];
        let done = [ACK, 0, body[0]];
        match (report[0], body[0]) {
            (SHORT, 0x02) => {
                assert_eq!(body[1], 1);
                let [a, b, c, d] = mouse.flags;
                reply.extend([2, 6, 0, 0, 0, 0x86, 0xD0, 0, 1, 1, 0, a, b, c, 0, d]);
            }
            (SHORT, 0x03) => reply.extend([3, 2, 0x34, 0x34, 0x33, 0xD0, 0, 0x34, 0x34, 0x86, 0xD0, 1]),
            (LONG, 0x06) => reply.extend(mouse.status),
            (LONG, 0x49) => reply.extend(mouse.vertical),
            (LONG, 0x48) => {
                mouse.vertical[1..45].copy_from_slice(&body[1..45]);
                reply.extend(done);
            }
            (SHORT, 0x41) => {
                assert_eq!(body[1], body[2]);
                mouse.status[3] = body[1] << 4 | mouse.status[3] & 0x0F;
                mouse.status[43..49].copy_from_slice(&body[3..9]);
                mouse.status[49] = body[9];
                reply.extend(done);
            }
            (SHORT, 0x42) => {
                if body[9] == 2 {
                    mouse.status[55] = body[10];
                } else {
                    let bits = [(2, 4), (3, 8), (4, 0x10)];
                    let on = bits
                        .iter()
                        .filter(|(at, _)| body[*at] == 1)
                        .map(|(_, bit)| bit)
                        .sum::<u8>();
                    mouse.status[15] = body[1] | on | if body[6] == 2 { 0x40 } else { 0 };
                    mouse.status[52] = body[8].saturating_sub(1);
                    mouse.status[61] = 0xB0 | body[11];
                }
                reply.extend(done);
            }
            (SHORT, 0x0A) => {
                assert_eq!(body[1], 1);
                mouse.status[18] = body[2];
                reply.push(0x0A);
            }
            (SHORT, 0x23) => {
                reply.push(0x21);
                reply.extend(mouse.light);
            }
            (SHORT, 0x24) => {
                mouse.light.copy_from_slice(&body[1..=LIGHT_LEN]);
                reply.extend(done);
            }
            (LONG, 0x65) => {
                reply.extend([0x65, 2]);
                reply.extend(&mouse.clicks);
            }
            (LONG, 0x55) => {
                // Left first, whatever the order in which they are read.
                for record in body[2..2 + 2 * CLICK].chunks(CLICK) {
                    let at = if record[0] == 2 { 0 } else { CLICK };
                    mouse.clicks[at..at + 17].copy_from_slice(&record[..17]);
                }
                reply.extend(done);
            }
            (LONG, 0x62) => {
                reply.extend([0x62, body[1], 0]);
                reply.extend(mouse.buttons[usize::from(body[1])]);
            }
            (LONG, 0x52) => {
                mouse.buttons[usize::from(body[1])].copy_from_slice(&body[3..3 + RECORD]);
                reply.extend(done);
            }
            (report, command) => panic!("{report:02X} {command:02X}"),
        }
        reply.resize(report.len(), 0);
        Some(reply)
    }

    #[test]
    fn a_magnetic_mouse_is_read_and_changed_through_its_receiver() {
        let fake = Answering::new(Mouse::new([0x90, 0x6C, 1, 0x10]), answer);
        let mut mouse = connect(Keychron::new(fake.clone()), 0xD05A).unwrap();
        assert_eq!((mouse.maker(), mouse.name()), ("Keychron", "G6 HE"));
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(64));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", 2),
            ("dpi-active", 2),
            ("dpi-steps", 3),
            ("dpi-step-3", 1600),
            ("report-rate", 8000),
            ("lift-off-mm", 9),
            ("motion-sync", 1),
            ("wheel-invert", 0),
            ("auto-sleep", 300),
            ("magnetic-clicks", 1),
            ("left-click-depth", 30),
            ("right-rapid-depth", 100),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("report-rate", 125.into()).unwrap();
        mouse.set_option("report-rate", 4000.into()).unwrap();
        mouse.set_option("dpi-step-1", 450.into()).unwrap();
        mouse.set_option("lift-off-mm", 17.into()).unwrap();
        mouse.set_option("wheel-invert", 1.into()).unwrap();
        mouse.set_option("rotation", (-5).into()).unwrap();
        mouse.set_option("auto-sleep", 60.into()).unwrap();
        // Only 0.05 mm is left under it.
        mouse.set_option("left-click-depth", 60.into()).unwrap();
        mouse.set_option("right-rapid-depth", 0.into()).unwrap();
        mouse
            .remap(role::BACK, Some(Remap::Key { usage: 6, modifiers: 1 }))
            .unwrap();
        let state = fake.state();
        assert_eq!((state.status[3], &state.status[43..47]), (0x21, &[2, 3, 4, 0][..]));
        assert_eq!(
            (&state.vertical[1..9], &state.vertical[21..23]),
            (&[1, 1, 1, 3, 0xC2, 1, 0x20, 3][..], &[0xC2, 1][..])
        );
        assert_eq!(
            (state.status[15], state.status[55], state.status[61], state.status[18]),
            (0x54, 251, 0xBB, 1)
        );
        assert_eq!(
            state.clicks[CLICK + 5..CLICK + 17],
            [60, 0, 50, 0, 0, 77, 0, 0x12, 5, 0, 5, 0]
        );
        assert_eq!(state.clicks[12..17], [2, 1, 0, 1, 0]);
        assert_eq!(state.buttons[4][..3], [2, 1, 6]);
    }

    #[test]
    fn every_model_has_its_own_buttons() {
        for model in &MODELS {
            let list = buttons(model).list;
            for (index, button) in list.iter().enumerate() {
                assert!(encode(button.own).is_some());
                assert!(
                    list[..index]
                        .iter()
                        .all(|other| other.place != button.place && other.role != button.role),
                    "{}",
                    model.name
                );
            }
        }
    }

    #[test]
    fn a_light_goes_back_and_forth() {
        let field = light();
        let mut bytes = [4, 255, 128, 1, 2, 3];
        for effect in [
            LedEffect::Off,
            LedEffect::Fixed {
                color: Rgb::from_bytes([9, 8, 7]),
            },
            LedEffect::Breathing {
                color: Rgb::from_bytes([1, 0, 255]),
                period_ms: 1000,
                brightness: Brightness::percent(50).unwrap(),
            },
        ] {
            let value = crate::logitech_hidpp20::options::OptionValue::Light(effect);
            field.put(&mut bytes, value).unwrap();
            assert_eq!(field.value(&bytes), Some(value));
        }
    }
}
