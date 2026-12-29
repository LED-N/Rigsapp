//! ASUS' ROG and TUF mice, by their cable, their receiver or the ROG Omni receiver. One command
//! reads a page of settings, another writes a single value, and `50 03` keeps everything.
//!
//! A place is one of those pages, reduced to what Rigsapp may change: what the mouse says of
//! itself (battery, voltage) is not part of it, or a backup would never read the same twice.
//! Writing a place sends one command for each value that differs.

mod models;

use models::{
    BATTERY, BREATHING, COLOURED, COMET, CYCLE, DARK, EVERY_ZONE, HARPE_II_RECEIVER, LOGO, LiftOff, Model, OWN_COLOURS,
    RAINBOW, RAINBOW_EFFECT, RATES, STATIC, UNDER, WHEEL, model,
};

use super::buttons::{Button, Buttons, role};
use super::field::{Field, Steps, code_of, value_of};
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEPS, LIGHT, Layout, Link, PROFILE, SmallMouse, silence};
use crate::asus::{ASUS, Channel, OMNI, OMNI_MOUSE};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const USAGE_PAGE: u16 = 0xFF01;

/// Whether such a mouse, or a receiver, listens on this collection.
pub fn is_known(vendor: u16, product: u16, (page, usage): (u16, u16)) -> bool {
    let is_receiver = [OMNI, HARPE_II_RECEIVER].contains(&product);
    vendor == ASUS && page == USAGE_PAGE && (is_receiver || (usage == 1 && model(product, None).is_some()))
}

/// The number of the reports the mouse is sent.
pub fn reports(product: u16) -> &'static [u8] {
    match product {
        OMNI | HARPE_II_RECEIVER => &[OMNI_MOUSE],
        _ => &[0],
    }
}

/// What is read at once.
const STATE: u32 = 1;
const SENSOR: u32 = 2;
const STEPS: u32 = 3;
const PACE: u32 = 4;
const MOTION: u32 = 5;
const LIFT: u32 = 6;
const POWER: u32 = 7;
const LIGHTS: u32 = 8;
const ZONE_MODE: u32 = 9;
const KEYS: u32 = 10;
const SIDE_KEYS: u32 = 11;

/// The profile, the DPI step in use from 1, and how many are.
const STATE_PLACE: (u32, usize) = (STATE, 3);
/// The report rate among [`RATES`], the debounce, the path made straight, its turn on two bytes.
const SENSOR_PLACE: (u32, usize) = (SENSOR, 5);
/// A step: its DPI, then its colour.
const STEP_LEN: usize = 5;
const PACE_PLACE: (u32, usize) = (PACE, 2);
const MOTION_PLACE: (u32, usize) = (MOTION, 1);
const LIFT_PLACE: (u32, usize) = (LIFT, 1);
/// The delay before it sleeps, the low battery it warns of, the kind of battery, and whether it
/// lights up once full.
const POWER_PLACE: (u32, usize) = (POWER, 4);
/// A zone: mode, brightness, red, green, blue, direction, any colour, pace.
const ZONE_LEN: usize = 8;
/// On, its report rate, its DPI.
const ZONE_MODE_PLACE: (u32, usize) = (ZONE_MODE, 4);
const KEYS_PLACE: (u32, usize) = (KEYS, 16);
const SIDE_KEYS_PLACE: (u32, usize) = (SIDE_KEYS, 12);

/// The mouse's codes for the delay before it sleeps, in seconds.
const SLEEPS: [(u8, i32); 6] = [(0, 60), (1, 120), (2, 180), (3, 300), (4, 600), (0xFF, 0)];
/// How fast the rainbow turns, in percent.
const PACES: [(u8, i32); 3] = [(9, 0), (7, 50), (5, 100)];

const READ: u8 = 0x12;
const WRITE: u8 = 0x51;
const KEEP: [u8; 2] = [0x50, 0x03];

fn is_allowed(request: &[u8]) -> bool {
    match *request {
        [READ, ..] | [0x50, 0x02 | 0x03, ..] | [0x7D, 0x20, 0x02] => true,
        // The lift-off distance only: the rest of it is the calibration.
        [WRITE, 0x35, 0xFF, 0, 0xFF, _] | [WRITE, 0x35, 0, 0, _] => true,
        [WRITE, 0x21 | 0x28 | 0x31 | 0x37 | 0x44, ..] => true,
        [WRITE, 0x42, 0, 0, 0] => true,
        _ => false,
    }
}

pub struct Asus<T: Transport> {
    channel: Channel<T>,
    model: &'static Model,
    /// Its receiver goes above 1000 Hz.
    is_fast: bool,
}

impl<T: Transport> Asus<T> {
    fn ask(&mut self, request: &[u8], same: usize) -> Result<Vec<u8>, Error> {
        match self.channel.ask(request, same) {
            // A mouse that sleeps refuses everything: a setting it does not have is not a silence.
            Err(Error::Refused(_)) if request != [READ, 0] && self.channel.ask(&[READ, 0], 2).is_err() => {
                Err(silence())
            }
            answer => answer,
        }
    }

    /// A page of the settings, at least this long.
    fn page(&mut self, request: &[u8], len: usize) -> Result<Vec<u8>, Error> {
        let same = if request[1] == 4 { 3 } else { 2 };
        let answer = self.ask(request, same)?;
        match answer.len() {
            there if there < len => Err(Error::Malformed("answer too short")),
            _ => Ok(answer),
        }
    }

    fn give(&mut self, what: &[u8]) -> Result<(), Error> {
        self.ask(&[&[WRITE], what].concat(), 2).map(|_| ())
    }

    /// One of the numbered values of the sensor.
    fn give_value(&mut self, number: usize, value: &[u8]) -> Result<(), Error> {
        self.give(&[&[0x31, number as u8, 0], value].concat())
    }

    fn read_state(&mut self) -> Result<Vec<u8>, Error> {
        let page = self.page(&[READ, 0], 12)?;
        let step = page[11] + u8::from(self.model.from_zero);
        let steps = page.get(18).copied().filter(|_| self.model.counts_steps);
        Ok(vec![page[10], step, steps.unwrap_or(0)])
    }

    fn write_state(&mut self, before: &[u8], after: &[u8]) -> Result<(), Error> {
        if after[0] != before[0] {
            self.ask(&[0x50, 0x02, after[0]], 2)?;
            // The rest was the other profile's.
            let now = self.read_state()?;
            return self.write_state(&[after[0], now[1], now[2]], after);
        }
        if after[2] != before[2] {
            let steps = self.read_steps()?;
            self.give_value(0x0A, &[after[2]])?;
            // It may forget them then.
            for (step, record) in steps.chunks_exact(STEP_LEN).enumerate() {
                self.give_step(step, record)?;
            }
        }
        if after[1] != before[1] {
            self.give_value(9, &[after[1] - u8::from(self.model.from_zero)])?;
        }
        Ok(())
    }

    fn read_sensor(&mut self) -> Result<Vec<u8>, Error> {
        let at = 4 + self.model.stages * 2;
        let page = self.page(&[READ, 4, 0], at + 8)?;
        let rate = match page[at] >> 4 {
            fast if self.is_fast && fast > 0 => fast,
            _ => page[at] & 7,
        };
        Ok(vec![rate, page[at + 2], page[at + 4], page[at + 6], page[at + 7]])
    }

    fn write_sensor(&mut self, before: &[u8], after: &[u8]) -> Result<(), Error> {
        for (place, number) in [(0, 0), (1, 1), (2, 2)] {
            if after[place] != before[place] {
                self.give_value(self.model.stages + number, &[after[place]])?;
            }
        }
        if after[3..] != before[3..] {
            self.give_value(0x0B, &after[3..])?;
        }
        Ok(())
    }

    /// In DPI, not as the mouse counts.
    fn read_steps(&mut self) -> Result<Vec<u8>, Error> {
        let stages = self.model.stages;
        let (which, stride) = if self.model.has_xy { (2, 4) } else { (0, 2) };
        let steps = self.page(&[READ, 4, which], 4 + stages * stride)?;
        let colours = match self.model.has_dpi_colours {
            true => self.page(&[READ, 4, 3], 4 + stages * 3)?.split_off(4),
            false => vec![0; stages * 3],
        };
        let unit = self.model.dpi.2;
        let mut bytes = Vec::new();
        for step in 0..stages {
            let at = 4 + stride * step;
            let dpi = (i32::from(u16::from_le_bytes([steps[at], steps[at + 1]])) + 1) * unit;
            bytes.extend(u16::try_from(dpi).unwrap_or(0).to_le_bytes());
            bytes.extend(&colours[3 * step..3 * step + 3]);
        }
        Ok(bytes)
    }

    fn give_step(&mut self, step: usize, record: &[u8]) -> Result<(), Error> {
        let dpi = i32::from(u16::from_le_bytes([record[0], record[1]]));
        let code = self.code_of_dpi(dpi)?;
        let colour = if self.model.has_dpi_colours { &record[2..5] } else { &[] };
        self.give_value(step, &[&code, colour].concat())
    }

    fn code_of_dpi(&self, dpi: i32) -> Result<[u8; 2], Error> {
        let (min, max, unit) = self.model.dpi;
        let code = u16::try_from(dpi / unit - 1);
        match code {
            Ok(code) if (min..=max).contains(&dpi) => Ok(code.to_le_bytes()),
            _ => Err(Error::Refused(format!("this mouse does not go to {dpi} DPI"))),
        }
    }

    fn read_lights(&mut self) -> Result<Vec<u8>, Error> {
        let zones = self.model.zones;
        let mut bytes = Vec::new();
        if self.model.zones_together {
            let page = self.page(&[READ, 3, 0], 23)?;
            for zone in zones {
                let at = 4 + 5 * usize::from(*zone);
                bytes.extend(&page[at..at + 5]);
                bytes.extend(&page[20..23]);
            }
            return Ok(bytes);
        }
        for zone in zones {
            let page = self.page(&[READ, 3, *zone], 13)?;
            bytes.extend(&page[4..9]);
            bytes.extend(&page[10..13]);
        }
        Ok(bytes)
    }

    fn write_lights(&mut self, before: &[u8], after: &[u8]) -> Result<(), Error> {
        // Else Windows or Armoury Crate would keep hold of them.
        if self.model.goes_dark {
            self.give(&[0x42, 0, 0, 0])?;
        }
        let first = &after[..ZONE_LEN];
        if self.model.zones.len() > 1 && after.chunks_exact(ZONE_LEN).all(|zone| zone == first) {
            return self.give(&[&[0x28, EVERY_ZONE, 0], first].concat());
        }
        let zones = before.chunks_exact(ZONE_LEN).zip(after.chunks_exact(ZONE_LEN));
        for (zone, (before, after)) in self.model.zones.iter().zip(zones) {
            if before != after {
                self.give(&[&[0x28, *zone, 0], after].concat())?;
            }
        }
        Ok(())
    }

    fn write_keys(&mut self, own: &[u16], before: &[u8], after: &[u8]) -> Result<(), Error> {
        for (own, (before, after)) in own.iter().zip(before.chunks_exact(2).zip(after.chunks_exact(2))) {
            if before != after {
                self.give(&[&[0x21, 0, 0], own.to_le_bytes().as_slice(), after].concat())?;
            }
        }
        Ok(())
    }
}

impl<T: Transport + Send> Link for Asus<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let bytes = match place {
            STATE => self.read_state()?,
            SENSOR => self.read_sensor()?,
            STEPS => self.read_steps()?,
            PACE => {
                let page = self.page(&[READ, 4, 1], 7)?;
                vec![page[4], page[6]]
            }
            MOTION => vec![self.page(&[READ, 4, 4], 5)?[4]],
            LIFT => vec![self.page(&[READ, 6], 8)?[7]],
            POWER => {
                let page = self.page(&[READ, 7], 12)?;
                let more = if self.model.has_charge_light {
                    [page[10], page[11]]
                } else {
                    [0; 2]
                };
                vec![page[5], page[6], more[0], more[1]]
            }
            LIGHTS => self.read_lights()?,
            ZONE_MODE => {
                let page = self.page(&[READ, 0x14], 8)?;
                let code = u16::from_le_bytes([page[6], page[7]]);
                let dpi = (i32::from(code) + 1) * self.model.dpi.2;
                let [low, high] = u16::try_from(dpi).unwrap_or(0).to_le_bytes();
                vec![page[4], page[5], low, high]
            }
            KEYS => self.page(&[READ, 5, 0], 20)?[4..20].to_vec(),
            SIDE_KEYS => self.page(&[READ, 5, 1], 16)?[4..16].to_vec(),
            _ => return Err(Error::Refused("this mouse has nothing there".to_owned())),
        };
        match bytes.len() == len {
            true => Ok(bytes),
            false => Err(Error::Malformed("answer too short")),
        }
    }

    fn write(&mut self, place: u32, after: &[u8]) -> Result<(), Error> {
        let before = self.read(place, after.len())?;
        match place {
            STATE => self.write_state(&before, after)?,
            SENSOR => self.write_sensor(&before, after)?,
            STEPS => {
                let steps = before.chunks_exact(STEP_LEN).zip(after.chunks_exact(STEP_LEN));
                for (step, (before, after)) in steps.enumerate() {
                    if before != after {
                        self.give_step(step, after)?;
                    }
                }
            }
            PACE => {
                for index in 0..2 {
                    if before[index] != after[index] {
                        self.give_value(7 + index, &after[index..=index])?;
                    }
                }
            }
            MOTION => self.give_value(0x12, after)?,
            LIFT if self.model.lift_off == LiftOff::Short => self.give(&[0x35, 0, 0, after[0]])?,
            LIFT => self.give(&[0x35, 0xFF, 0, 0xFF, after[0]])?,
            POWER => {
                let more = if self.model.has_charge_light { &after[2..] } else { &[] };
                self.give(&[&[0x37, 0, 0, after[0], 0, after[1]], more].concat())?;
            }
            LIGHTS => self.write_lights(&before, after)?,
            ZONE_MODE => {
                let dpi = i32::from(u16::from_le_bytes([after[2], after[3]]));
                let [low, high] = self.code_of_dpi(dpi)?;
                self.give(&[0x44, 0, 0, after[0], after[1], low, high])?;
            }
            KEYS => self.write_keys(&OWN_KEYS, &before, after)?,
            SIDE_KEYS => self.write_keys(&OWN_SIDE_KEYS, &before, after)?,
            _ => return Err(Error::Refused("this command is never sent to this mouse".to_owned())),
        }
        self.ask(&KEEP, 2).map(|_| ())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if !self.model.has_battery {
            return Ok(None);
        }
        let page = self.page(&[READ, 7], 10)?;
        let percent = if self.model.in_quarters {
            page[4].saturating_mul(25)
        } else {
            page[4]
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level: match percent {
                0..=100 => BatteryLevel::Percent(percent),
                _ => BatteryLevel::Unknown,
            },
            charging: match page[9] {
                0 => Charging::Discharging,
                _ if percent == 100 => Charging::Full,
                _ => Charging::Charging,
            },
            raw: [page[4], page[9], page[7], page[8]],
        }))
    }
}

/// The records of the first page, in its order: the wheel's two turns are left as they are.
const OWN_KEYS: [u16; 8] = [0x01F0, 0x01F1, 0x01F2, 0x01E4, 0x01E5, 0x01E6, 0x01E8, 0x01E9];
const KEY_ROLES: [(u8, Remap); 6] = [
    (role::LEFT, Remap::Mouse(1)),
    (role::RIGHT, Remap::Mouse(2)),
    (role::MIDDLE, Remap::Mouse(3)),
    (role::BACK, Remap::Mouse(4)),
    (role::FORWARD, Remap::Mouse(5)),
    (role::DPI, Remap::Special(Special::DpiCycle)),
];
const OWN_SIDE_KEYS: [u16; 6] = [0x01EA, 0x01EB, 0x01EC, 0x01ED, 0x01EE, 0x01EF];
const OFF: u16 = 0x01FF;
/// Lowers the speed while it is held; how much is the mouse's own business.
const TARGET: u16 = 0x01E7;
const TARGET_DPI: u16 = 400;
/// The media keys, and the page of HID they are.
const MEDIA: [(u16, u16); 7] = [
    (0x00F0, 0xCD),
    (0x00F1, 0xB7),
    (0x00F2, 0xB6),
    (0x00F3, 0xB5),
    (0x00F4, 0xE2),
    (0x00F5, 0xEA),
    (0x00F6, 0xE9),
];
const CTRL: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;
const WINDOWS: u8 = 8;
/// The only keys pressed together that it knows, which take the place of F13 to F24.
const TOGETHER: [(u16, u8, u8); 12] = [
    (0x0068, 0x2B, ALT),
    (0x0069, 0x3D, ALT),
    (0x006A, 0x07, WINDOWS),
    (0x006B, 0x08, WINDOWS),
    (0x006C, 0x0F, WINDOWS),
    (0x006D, 0x2B, WINDOWS),
    (0x006E, 0x19, WINDOWS),
    (0x006F, 0x06, CTRL),
    (0x0070, 0x19, CTRL),
    (0x0071, 0x1D, CTRL),
    (0x0072, 0x29, CTRL | SHIFT),
    (0x0073, 0x10, WINDOWS),
];

/// What stands for the own jobs of [`OWN_SIDE_KEYS`]: no media key has these numbers.
const SIDE_JOBS: u16 = 0xFF00;

fn decode(record: &[u8]) -> Option<Remap> {
    let code = u16::from_le_bytes([*record.first()?, *record.get(1)?]);
    if let Some(index) = OWN_KEYS.iter().take(KEY_ROLES.len()).position(|own| *own == code) {
        return Some(KEY_ROLES[index].1);
    }
    if let Some(index) = OWN_SIDE_KEYS.iter().position(|own| *own == code) {
        return Some(side_button(index));
    }
    if let Some((_, usage)) = MEDIA.iter().find(|(known, _)| *known == code) {
        return Some(Remap::Media(*usage));
    }
    if let Some(&(_, usage, modifiers)) = TOGETHER.iter().find(|(known, ..)| *known == code) {
        return Some(Remap::Key { usage, modifiers });
    }
    Some(match code {
        0 | OFF => Remap::Nothing,
        TARGET => Remap::Special(Special::Sniper(TARGET_DPI)),
        0x04..=0x67 | 0x74..=0xDF => Remap::Key {
            usage: code as u8,
            modifiers: 0,
        },
        0xE0..=0xE7 => Remap::Key {
            usage: 0,
            modifiers: 1 << (code - 0xE0),
        },
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    let code = match job {
        Remap::Nothing => OFF,
        Remap::Special(Special::Sniper(_)) => TARGET,
        Remap::Media(usage) if usage >= SIDE_JOBS => *OWN_SIDE_KEYS.get(usize::from(usage - SIDE_JOBS))?,
        Remap::Media(usage) => MEDIA.iter().find(|(_, known)| *known == usage)?.0,
        Remap::Key { usage: 0, modifiers } if modifiers.is_power_of_two() => 0xE0 + modifiers.trailing_zeros() as u16,
        Remap::Key { usage, modifiers: 0 } => match usage {
            // F13 to F24 mean something else to it.
            0x04..=0x67 | 0x74..=0xDF => usage.into(),
            _ => return None,
        },
        Remap::Key { usage, modifiers } => {
            let known = TOGETHER
                .iter()
                .find(|&&(_, key, with)| (key, with) == (usage, modifiers));
            known?.0
        }
        job => OWN_KEYS[KEY_ROLES.iter().position(|(_, own)| *own == job)?],
    };
    Some(code.to_le_bytes().to_vec())
}

/// Opens the mouse on `channel`; `product` is its own number, or its receiver's.
pub fn connect<T: Transport + Send + 'static>(
    transport: T,
    product: u16,
    usb_name: Option<&str>,
) -> Result<SmallMouse, Error> {
    let channel = Channel::new(transport, reports(product)[0], is_allowed);
    open(channel, product, usb_name)
}

fn open<T: Transport + Send + 'static>(
    mut channel: Channel<T>,
    product: u16,
    usb_name: Option<&str>,
) -> Result<SmallMouse, Error> {
    let mouse = match product {
        OMNI => {
            let paired = channel.paired()?;
            let mouse = paired.into_iter().find(|(_, report)| *report == OMNI_MOUSE);
            // Only a keyboard is paired with it.
            mouse.ok_or_else(silence)?.0
        }
        _ => product,
    };
    let Some(model) = model(mouse, usb_name) else {
        return Err(Error::Refused(format!(
            "a ROG mouse Rigsapp does not know ({mouse:04X})"
        )));
    };
    let state = channel.ask(&[READ, 0], 2).map_err(|error| match error {
        Error::Refused(_) => silence(),
        error => error,
    })?;
    if state.get(10).is_none_or(|profile| *profile >= model.profiles) {
        return Err(Error::Malformed("not the answer of this mouse"));
    }
    let is_fast = product == OMNI
        && channel
            .ask(&[0x7D, 0x20, 0x02], 2)
            .is_ok_and(|answer| answer.get(4) == Some(&1));
    let layout = Layout {
        maker: "ASUS",
        name: model.name.to_owned(),
        fields: fields(model, is_fast),
        buttons: Some(buttons(model)),
        has_battery: model.has_battery,
        probes: true,
        ..Layout::default()
    };
    let link = Asus {
        channel,
        model,
        is_fast,
    };
    Ok(SmallMouse::new(link, layout))
}

fn buttons(model: &Model) -> Buttons {
    let record = |(place, len): (u32, usize), index: usize, role: u8, own: Remap| Button {
        role,
        place,
        len,
        at: 2 * index,
        own,
    };
    let first = KEY_ROLES.iter().enumerate();
    let mut list: Vec<Button> = first
        .map(|(index, &(role, own))| record(KEYS_PLACE, index, role, own))
        .collect();
    if model.has_side_buttons {
        list.extend((0..6).map(|index| record(SIDE_KEYS_PLACE, index, role::SIDE + index as u8, side_button(index))));
    }
    Buttons { list, decode, encode }
}

/// Side button `index` of the Spatha: no other mouse has such a job, so this stands for it.
fn side_button(index: usize) -> Remap {
    Remap::Media(SIDE_JOBS + index as u16)
}

fn fields(model: &'static Model, is_fast: bool) -> Vec<Field> {
    let mut fields = Vec::new();
    if model.profiles > 1 {
        let codes: Vec<_> = (0..model.profiles).map(|code| (code, i32::from(code) + 1)).collect();
        fields.push(Field::codes(PROFILE, STATE_PLACE, 0, &codes));
    }
    let stages = model.stages;
    if model.counts_steps {
        let range = (2, stages as i32, 1);
        fields.push(Field::range(DPI_STEPS, STATE_PLACE, 2, range, 1));
    }
    if model.can_switch_step {
        let codes: Vec<_> = (1..=stages as u8).map(|step| (step, step.into())).collect();
        fields.push(Field::codes(DPI_ACTIVE, STATE_PLACE, 1, &codes));
    }
    let steps_place = (STEPS, stages * STEP_LEN);
    let steps = Steps {
        whole: steps_place,
        count: 0,
        first: 0,
        stride: STEP_LEN,
        x: 0,
        has_y: false,
        is_big_endian: false,
        most: stages,
        range: model.dpi,
    };
    fields.extend(steps.values());
    if model.has_dpi_colours {
        fields.extend((0..stages).map(|step| {
            let id = format!("{DPI_COLOUR}{}", step + 1);
            Field::colour(id, steps_place, STEP_LEN * step + 2, |_| {})
        }));
    }
    let (first, last) = model.rates;
    let last = if is_fast { RATES.len() - 1 } else { last };
    let rates: Vec<_> = (first..=last).map(|index| (index as u8, RATES[index])).collect();
    fields.push(Field::codes("report-rate", SENSOR_PLACE, 0, &rates));
    if model.has_debounce {
        let codes: Vec<_> = (2..=7u8).map(|code| (code, i32::from(code) * 4 + 4)).collect();
        fields.push(Field::codes("debounce", SENSOR_PLACE, 1, &codes));
    }
    match model.lift_off {
        LiftOff::None => {}
        LiftOff::Usual | LiftOff::Short => fields.push(Field::codes("lift-off", LIFT_PLACE, 0, &[(0, 1), (1, 3)])),
    }
    if model.has_snapping {
        fields.push(Field::switch("angle-snapping", SENSOR_PLACE, 2));
    }
    if let (most @ 1.., step) = model.angle {
        fields.push(Field::new(
            "rotation",
            OptionKind::Range {
                min: -most,
                max: most,
                step,
            },
            SENSOR_PLACE,
            move |bytes| Some(i32::from(i16::from_le_bytes([bytes[3], bytes[4]]))).filter(|turn| turn.abs() <= most),
            |bytes, turn| {
                bytes[3..5].copy_from_slice(&i16::try_from(turn).ok()?.to_le_bytes());
                Some(())
            },
        ));
    }
    if model.has_motion_sync {
        fields.push(Field::switch("motion-sync", MOTION_PLACE, 0));
    }
    if model.has_acceleration {
        fields.push(Field::range("acceleration", PACE_PLACE, 0, (0, 9, 1), 1));
        fields.push(Field::range("deceleration", PACE_PLACE, 1, (0, 9, 1), 1));
    }
    if model.has_zone_mode {
        fields.push(Field::switch("zone-mode", ZONE_MODE_PLACE, 0));
        fields.push(Field::codes("zone-rate", ZONE_MODE_PLACE, 1, &rates));
        let steps = Steps {
            whole: ZONE_MODE_PLACE,
            most: 1,
            first: 2,
            ..steps
        };
        fields.extend(steps.values().into_iter().map(|mut field| {
            field.id = "zone-dpi".to_owned();
            field
        }));
    }
    fields.extend(lights(model));
    if model.has_battery {
        fields.push(Field::codes("auto-sleep", POWER_PLACE, 0, &SLEEPS));
        fields.push(if model.in_quarters {
            Field::range("low-battery", POWER_PLACE, 1, (0, 100, 25), 25)
        } else {
            Field::range("low-battery", POWER_PLACE, 1, (0, 50, 10), 1)
        });
    }
    if model.has_charge_light {
        fields.push(Field::switch("light-when-charged", POWER_PLACE, 3));
    }
    fields
}

const MODE: usize = 0;
const BRIGHT: usize = 1;
const COLOUR: usize = 2;
const BACKWARDS: usize = 5;
const ANY_COLOUR: usize = 6;
const SPEED: usize = 7;

fn lights(model: &'static Model) -> Vec<Field> {
    let zones = model.zones.len();
    if zones == 0 {
        return Vec::new();
    }
    let whole = (LIGHTS, zones * ZONE_LEN);
    let most = i32::from(model.most_bright);
    let mut fields: Vec<Field> = model
        .zones
        .iter()
        .enumerate()
        .map(|(index, zone)| {
            let id = match *zone {
                _ if zones == 1 => LIGHT,
                LOGO => "logo-light",
                WHEEL => "wheel-light",
                UNDER => "under-light",
                _ => LIGHT,
            };
            let at = index * ZONE_LEN;
            let get = move |bytes: &[u8]| light(model, bytes.get(at..at + ZONE_LEN)?);
            Field::light(id, &[0, 1, 3, 0x0A], whole, get, move |bytes, effect| {
                set_light(model, bytes.get_mut(at..at + ZONE_LEN)?, effect)
            })
        })
        .collect();
    let every = |change: fn(&mut [u8], u8)| {
        move |bytes: &mut [u8], value: u8| {
            bytes.chunks_exact_mut(ZONE_LEN).for_each(|zone| change(zone, value));
        }
    };
    // The brightness of a light that moves goes with it.
    let set = every(|zone, value| zone[BRIGHT] = value);
    let has_own_brightness = |mode: u8| ![BREATHING, CYCLE].contains(&mode);
    fields.push(
        Field::new(
            "brightness",
            OptionKind::Range {
                min: 0,
                max: 100,
                step: 100 / most.clamp(1, 20),
            },
            whole,
            move |bytes| Some(i32::from(bytes[BRIGHT]) * 100 / most),
            move |bytes, percent| {
                set(bytes, u8::try_from((percent * most + 50) / 100).ok()?);
                Some(())
            },
        )
        .only_if(move |bytes| has_own_brightness(bytes[MODE]) && bytes[MODE] <= BATTERY),
    );
    if model.modes.is_empty() {
        return fields;
    }
    let mut codes = vec![(STATIC, OWN_COLOURS), (BREATHING, OWN_COLOURS), (CYCLE, OWN_COLOURS)];
    codes.extend([(DARK, OWN_COLOURS)]);
    let own = codes.len();
    codes.extend(model.modes);
    let back = codes.clone();
    fields.push(Field::new(
        "light-effect",
        super::field::kind_of(&codes),
        whole,
        // They play on every zone at once.
        move |bytes| value_of(&codes, bytes[MODE]),
        move |bytes, effect| {
            let mode = if effect == OWN_COLOURS {
                STATIC
            } else {
                code_of(&back[own..], effect)?
            };
            let mut zone: [u8; ZONE_LEN] = bytes.first_chunk().copied()?;
            zone[MODE] = mode;
            zone[BRIGHT] = zone[BRIGHT].max(1);
            zone[BACKWARDS..].fill(0);
            if zone[COLOUR..COLOUR + 3] == [0; 3] {
                zone[COLOUR..COLOUR + 3].fill(0xFF);
            }
            if effect == RAINBOW_EFFECT {
                zone[SPEED] = PACES[1].0;
            }
            bytes
                .chunks_exact_mut(ZONE_LEN)
                .for_each(|shown| shown.copy_from_slice(&zone));
            Some(())
        },
    ));
    let coloured = move |mode: u8| {
        model
            .modes
            .iter()
            .any(|(code, effect)| *code == mode && COLOURED.contains(effect))
    };
    let get = |bytes: &[u8]| {
        Some(LedEffect::Fixed {
            color: colour_of(bytes),
        })
    };
    if model.modes.iter().any(|(_, effect)| COLOURED.contains(effect)) {
        fields.push(
            Field::light("effect-colour", &[1], whole, get, |bytes, effect| {
                let LedEffect::Fixed { color } = effect else {
                    return None;
                };
                for zone in bytes.chunks_exact_mut(ZONE_LEN) {
                    zone[COLOUR..COLOUR + 3].copy_from_slice(&color.to_bytes());
                }
                Some(())
            })
            .only_if(move |bytes| coloured(bytes[MODE])),
        );
    }
    if has_rainbow(model) {
        let set = every(|zone, value| zone[SPEED] = value);
        fields.push(
            Field::new(
                "light-speed",
                OptionKind::Range {
                    min: 0,
                    max: 100,
                    step: 50,
                },
                whole,
                |bytes| value_of(&PACES, bytes[SPEED]).or(Some(50)),
                move |bytes, percent| {
                    set(bytes, code_of(&PACES, percent)?);
                    Some(())
                },
            )
            .only_if(|bytes| bytes[MODE] == RAINBOW),
        );
        let set = every(|zone, value| zone[BACKWARDS] = value);
        fields.push(
            Field::new(
                "light-backwards",
                OptionKind::Switch,
                whole,
                |bytes| Some(i32::from(bytes[BACKWARDS] == 1)),
                move |bytes, on| {
                    set(bytes, on as u8);
                    Some(())
                },
            )
            .only_if(|bytes| [RAINBOW, COMET].contains(&bytes[MODE])),
        );
        let set = every(|zone, value| zone[ANY_COLOUR] = value);
        fields.push(
            Field::new(
                "rainbow-light",
                OptionKind::Switch,
                whole,
                |bytes| Some(i32::from(bytes[ANY_COLOUR] == 1)),
                move |bytes, on| {
                    set(bytes, on as u8);
                    Some(())
                },
            )
            .only_if(|bytes| bytes[MODE] == COMET),
        );
    }
    fields
}

fn has_rainbow(model: &Model) -> bool {
    model.modes.iter().any(|(_, effect)| *effect == RAINBOW_EFFECT)
}

fn colour_of(zone: &[u8]) -> Rgb {
    Rgb::new(zone[COLOUR], zone[COLOUR + 1], zone[COLOUR + 2])
}

/// `None` while an effect of `light-effect` takes its place. The mouse has one pace only: 0.
fn light(model: &Model, zone: &[u8]) -> Option<LedEffect> {
    let color = colour_of(zone);
    let percent = u32::from(zone[BRIGHT]) * 100 / u32::from(model.most_bright);
    let Some(brightness) = Brightness::percent(percent.min(100) as u8) else {
        return Some(LedEffect::Off);
    };
    let period_ms = 0;
    Some(match zone[MODE] {
        STATIC => LedEffect::Fixed { color },
        BREATHING => LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        },
        CYCLE => LedEffect::Cycle { period_ms, brightness },
        DARK => LedEffect::Off,
        _ => return None,
    })
}

fn set_light(model: &Model, zone: &mut [u8], effect: LedEffect) -> Option<()> {
    let level = |brightness: Brightness| {
        let level = (u32::from(brightness.value()) * u32::from(model.most_bright) + 50) / 100;
        level.max(1) as u8
    };
    zone[BACKWARDS..].fill(0);
    match effect {
        LedEffect::Off if model.goes_dark => zone[MODE] = DARK,
        LedEffect::Off => {
            zone[MODE] = STATIC;
            zone[BRIGHT] = 0;
        }
        LedEffect::Fixed { color } => {
            zone[MODE] = STATIC;
            if zone[BRIGHT] == 0 {
                zone[BRIGHT] = model.most_bright;
            }
            zone[COLOUR..COLOUR + 3].copy_from_slice(&color.to_bytes());
        }
        LedEffect::Breathing { color, brightness, .. } => {
            zone[MODE] = BREATHING;
            zone[BRIGHT] = level(brightness);
            zone[COLOUR..COLOUR + 3].copy_from_slice(&color.to_bytes());
        }
        LedEffect::Cycle { brightness, .. } => {
            zone[MODE] = CYCLE;
            zone[BRIGHT] = level(brightness);
        }
        LedEffect::Unknown(_) => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests;
