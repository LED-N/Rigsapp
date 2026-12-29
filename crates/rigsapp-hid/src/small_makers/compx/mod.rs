//! The CompX chips (Nordic and Sonix mice made with their kit): Lamzu, Pulsar, ATK, VXE, VGN,
//! Scyrox, G-Wolves, Teevolution, Zaopin, GravaStar, Attack Shark, Endgame Gear's wireless ones…
//!
//! A 16-byte frame, `[command, status, address (2), length, data (10), sum]`, in report 8: one
//! command reads the memory of the mouse, one writes it. Each setting there is one byte followed
//! by its complement to 0x55, so a place that holds something else is known not to be a setting.

mod dpi;
pub(super) mod keys;
mod models;

use std::time::Duration;

pub use models::COMPX;
pub(super) use models::{ARESON, ATK, CORSAIR, DAREU, ENDGAME, G_WOLVES, PULSAR, by_feature, is_known};
use models::{Extra, Model};

use super::buttons::{Button, Buttons, role};
use super::field::Field;
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, DPI_STEPS, Layout, Link, PROFILE, silence, together};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const REPORT: u8 = 0x08;
/// How the mice that take feature reports answer.
const FEATURE_ANSWER: u8 = 0x09;
const FRAME: usize = 16;
const DATA: usize = 5;
const SUM: u8 = 0x55;

mod command {
    pub const WHO: u8 = 0x01;
    /// A program talks to the mouse, or no longer does.
    pub const HOLD: u8 = 0x03;
    pub const BATTERY: u8 = 0x04;
    pub const WRITE: u8 = 0x07;
    pub const READ: u8 = 0x08;
    pub const GET_PROFILE: u8 = 0x0E;
    pub const SET_PROFILE: u8 = 0x0F;
    pub const MODEL: u8 = 0x10;
    pub const SET_RECEIVER_LIGHT: u8 = 0x14;
    pub const GET_RECEIVER_LIGHT: u8 = 0x15;
    pub const SET_LONG_RANGE: u8 = 0x16;
    pub const GET_LONG_RANGE: u8 = 0x17;
}

/// Places that are not addresses: a command to read, one to write.
const PROFILE_PLACE: u32 = 0x1_0000 | (command::GET_PROFILE as u32) << 8 | command::SET_PROFILE as u32;
const RECEIVER_LIGHT: u32 = 0x1_0000 | (command::GET_RECEIVER_LIGHT as u32) << 8 | command::SET_RECEIVER_LIGHT as u32;
const LONG_RANGE: u32 = 0x1_0000 | (command::GET_LONG_RANGE as u32) << 8 | command::SET_LONG_RANGE as u32;

/// The only bytes of its memory Rigsapp writes: the settings, and the DPI of the newest sensor.
/// Macros come further; the keys a button types are written with it, see [`keys`].
const SETTINGS: std::ops::Range<u32> = 0..0x100;
const WIDE_DPI: std::ops::Range<u32> = 0x1B00..0x1B30;

/// Makes the bytes add up to 0x55.
pub(super) fn seal(bytes: &mut [u8]) {
    if let Some((last, rest)) = bytes.split_last_mut() {
        *last = rest.iter().fold(SUM, |left, byte| left.wrapping_sub(*byte));
    }
}

pub(super) fn is_sealed(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) == SUM
}

pub struct Compx<T: Transport> {
    transport: T,
    /// Asked by feature reports, answered by input reports.
    by_feature: bool,
    timeout: Duration,
    /// Between two writes: the memory takes a moment.
    settle: Duration,
    /// Saves its settings only when its profile changes.
    flushes: bool,
    is_held: bool,
}

/// Who the mouse says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Who {
    pub cid: u8,
    pub mid: u8,
    /// The most reports a second it can send the way it is connected.
    pub max_rate: i32,
}

impl<T: Transport> Compx<T> {
    pub fn new(transport: T, by_feature: bool) -> Self {
        Self {
            transport,
            by_feature,
            timeout: Duration::from_millis(600),
            settle: Duration::from_millis(20),
            flushes: false,
            is_held: false,
        }
    }

    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn without_waiting(mut self) -> Self {
        (self.timeout, self.settle) = (Duration::ZERO, Duration::ZERO);
        self
    }

    /// Sends one command and returns what it answers, `[command, status, …]`, its sum checked.
    fn ask(&mut self, command: u8, address: u16, len: u8, data: &[u8]) -> Result<[u8; FRAME], Error> {
        if !allowed(command) || data.len() > FRAME - DATA - 1 {
            return Err(Error::Refused(format!(
                "command 0x{command:02X} is never sent to this mouse"
            )));
        }
        let mut frame = [0; FRAME + 1];
        frame[0] = REPORT;
        let [high, low] = address.to_be_bytes();
        frame[1..6].copy_from_slice(&[command, 0, high, low, len]);
        frame[6..6 + data.len()].copy_from_slice(data);
        // The report's number counts too.
        seal(&mut frame);
        for _ in 0..3 {
            while self.transport.read(Duration::ZERO)?.is_some() {}
            if self.by_feature {
                self.transport.send_feature(&frame)?;
            } else {
                self.transport.write(&frame)?;
            }
            // What the mouse says by itself comes in the same report.
            for _ in 0..8 {
                let Some(report) = self.transport.read(self.timeout)? else {
                    break;
                };
                let Some((&id, answer)) = report.split_first() else {
                    continue;
                };
                let Some(answer) = answer.first_chunk::<FRAME>() else {
                    continue;
                };
                let expected = if self.by_feature { FEATURE_ANSWER } else { REPORT };
                let is_memory = matches!(command, command::READ | command::WRITE);
                if id != expected || answer[0] != command || is_memory && answer[2..4] != [high, low] {
                    continue;
                }
                if answer[1] != 0 {
                    return Err(Error::Refused(format!(
                        "the mouse answers error {} to command 0x{command:02X}",
                        answer[1]
                    )));
                }
                return Ok(*answer);
            }
        }
        Err(silence())
    }

    pub fn who(&mut self) -> Result<Who, Error> {
        // The first four bytes are a number for the makers' own use.
        let answer = self.ask(command::WHO, 0, 8, &[0x52, 0x69, 0x67, 0x73, 0, 0, 0, 0])?;
        let [.., cid, mid, kind, _receiver, _, _, _] = answer;
        if (cid, mid) == (0, 0) {
            // Its receiver answers, and no mouse is awake.
            return Err(silence());
        }
        let max_rate = match kind {
            1 => 4000,
            3 | 5 => 8000,
            4 => 2000,
            _ => 1000,
        };
        Ok(Who { cid, mid, max_rate })
    }

    /// The same for ATK and VXE, which number their models apart.
    fn atk_model(&mut self) -> Result<(u8, u8), Error> {
        let answer = self.ask(command::MODEL, 0, 0, &[])?;
        match (answer[DATA], answer[DATA + 1]) {
            (0, 0) => Err(silence()),
            model => Ok(model),
        }
    }

    fn read_memory(&mut self, address: u32, len: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::with_capacity(len);
        while bytes.len() < len {
            let at = address_at(address, bytes.len())?;
            let part = (len - bytes.len()).min(self.chunk());
            let answer = self.ask(command::READ, at, part as u8, &[])?;
            bytes.extend_from_slice(&answer[DATA..DATA + part]);
        }
        Ok(bytes)
    }

    fn write_memory(&mut self, address: u32, bytes: &[u8]) -> Result<(), Error> {
        for (index, part) in bytes.chunks(self.chunk()).enumerate() {
            let at = address_at(address, index * self.chunk())?;
            self.ask(command::WRITE, at, part.len() as u8, part)?;
            std::thread::sleep(self.settle);
        }
        Ok(())
    }

    fn write_button(&mut self, button: u32, bytes: &[u8]) -> Result<(), Error> {
        let (record, types) = bytes
            .split_at_checked(keys::RECORD_LEN)
            .ok_or(Error::Malformed("a button's record is too short"))?;
        if record[0] == keys::TYPES {
            // First what it types: the button never types something else in between.
            let at = keys::shortcut(button);
            if !keys::is_free(&self.read_memory(at, types.len())?) {
                return Err(Error::Refused("this mouse keeps something else there".to_owned()));
            }
            self.write_memory(at, types)?;
        }
        self.write_memory(keys::RECORDS + 4 * button, record)?;
        self.save()
    }

    /// Tells the mouse that a program talks to it, or no longer does.
    fn hold(&mut self, on: bool) -> Result<(), Error> {
        for _ in 0..20 {
            let answer = self.ask(command::HOLD, 0, 0, &[u8::from(on)])?;
            // Its receiver is busy.
            if answer[9] == 1 {
                std::thread::sleep(self.settle / 2);
                continue;
            }
            if on && answer[DATA] != 1 {
                return Err(silence());
            }
            self.is_held = on;
            return Ok(());
        }
        Err(silence())
    }

    fn chunk(&self) -> usize {
        if self.by_feature { 8 } else { 10 }
    }

    fn save(&mut self) -> Result<(), Error> {
        if !self.flushes {
            return Ok(());
        }
        let now = self.ask(command::GET_PROFILE, 0, 0, &[])?[DATA];
        for profile in [u8::from(now == 0), now] {
            self.ask(command::SET_PROFILE, 0, 1, &[profile])?;
            std::thread::sleep(self.settle * 10);
        }
        if self.ask(command::GET_PROFILE, 0, 0, &[])?[DATA] != now {
            return Err(Error::Refused("the mouse did not come back to its profile".to_owned()));
        }
        Ok(())
    }
}

impl<T: Transport> Drop for Compx<T> {
    fn drop(&mut self) {
        if self.is_held {
            // It is no longer there: nothing else to do.
            let _ = self.hold(false);
        }
    }
}

/// Every command Rigsapp sends; pairing, factory reset and firmware are not among them.
fn allowed(command: u8) -> bool {
    use command::*;
    matches!(
        command,
        WHO | HOLD
            | BATTERY
            | WRITE
            | READ
            | GET_PROFILE
            | SET_PROFILE
            | MODEL
            | SET_RECEIVER_LIGHT
            | GET_RECEIVER_LIGHT
            | SET_LONG_RANGE
            | GET_LONG_RANGE
    )
}

/// The number of the button this place is about.
fn button_at(place: u32) -> Option<u32> {
    place.checked_sub(keys::BUTTON).filter(|button| *button < keys::BUTTONS)
}

fn address_at(address: u32, more: usize) -> Result<u16, Error> {
    u16::try_from(address as usize + more).map_err(|_| Error::Malformed("no such address"))
}

impl<T: Transport + Send> Link for Compx<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if place < 0x1_0000 {
            return self.read_memory(place, len);
        }
        if let Some(button) = button_at(place) {
            let mut bytes = self.read_memory(keys::RECORDS + 4 * button, keys::RECORD_LEN)?;
            if bytes[0] == keys::TYPES {
                bytes.extend(self.read_memory(keys::shortcut(button), keys::BUTTON_LEN - keys::RECORD_LEN)?);
            }
            bytes.resize(keys::BUTTON_LEN, 0);
            return Ok(bytes);
        }
        let answer = self.ask((place >> 8) as u8, 0, 0, &[])?;
        Ok(answer[DATA..DATA + len.min(10)].to_vec())
    }

    /// Neighbours are read together: a frame carries ten bytes.
    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        together(places, 0x1_0000, 4, |place, len| self.read(place, len))
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if let Some(button) = button_at(place) {
            return self.write_button(button, bytes);
        }
        let end = place + bytes.len() as u32;
        match place {
            PROFILE_PLACE => {
                self.ask(command::SET_PROFILE, 0, 1, bytes)?;
                // Every setting changes with it.
                std::thread::sleep(self.settle * 5);
                return Ok(());
            }
            RECEIVER_LIGHT | LONG_RANGE => {
                self.ask(place as u8, 0, 10, bytes)?;
                std::thread::sleep(self.settle);
                return Ok(());
            }
            _ if SETTINGS.contains(&place) && end <= SETTINGS.end => {}
            _ if WIDE_DPI.contains(&place) && end <= WIDE_DPI.end => {}
            _ => return Err(Error::Refused("this place of the memory is not a setting".to_owned())),
        }
        self.write_memory(place, bytes)?;
        self.save()
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let answer = self.ask(command::BATTERY, 0, 0, &[])?;
        let [percent, charging, high, low] = [0, 1, 2, 3].map(|at| answer[DATA + at]);
        Ok(Some(BatteryStatus {
            feature: 0,
            level: if percent <= 100 {
                BatteryLevel::Percent(percent)
            } else {
                BatteryLevel::Unknown
            },
            charging: match (charging, percent) {
                (0, _) => Charging::Discharging,
                (_, 100) => Charging::Full,
                _ => Charging::Charging,
            },
            raw: [percent, charging, high, low],
        }))
    }
}

/// Asks the mouse who it is, and says where its settings are.
pub fn connect<T: Transport + Send + 'static>(
    mut link: Compx<T>,
    vendor: u16,
    product: u16,
    usb_name: Option<&str>,
) -> Result<super::SmallMouse, Error> {
    let (who, model) = if models::is_told_by_number(vendor) {
        let model = models::by_number(vendor, product);
        let max_rate = model.as_ref().map_or(1000, |model| model.max_rate);
        link.battery()?;
        (
            Who {
                cid: 0,
                mid: 0,
                max_rate,
            },
            model,
        )
    } else if models::is_atk(vendor, product) {
        // The rate its connection allows comes from the other question, which not all answer.
        let (cid, mid) = link.atk_model()?;
        let max_rate = link.who().map_or(1000, |who| who.max_rate);
        (Who { cid, mid, max_rate }, models::atk_model(vendor, cid, mid))
    } else {
        let who = match link.who() {
            // Pulsar's first ones may not answer this, and nothing else has these numbers.
            Err(error) if super::is_silence(&error) && vendor == ARESON && link.battery().is_ok() => Who {
                cid: 0,
                mid: 0,
                max_rate: 1000,
            },
            who => who?,
        };
        (who, models::model(vendor, product, who, usb_name))
    };
    let Some(model) = model else {
        return Err(Error::Refused(format!(
            "this model ({}, {}) is not one Rigsapp knows",
            who.cid, who.mid
        )));
    };
    link.flushes = model.has(Extra::Flushes);
    if model.has(Extra::Held) {
        link.hold(true)?;
    }
    let mut layout = layout(&model, who.max_rate);
    // An answer to the profile question is not for every mouse.
    if model.has(Extra::Profiles) && link.read(PROFILE_PLACE, 1).is_err() {
        layout.fields.retain(|field| field.id != PROFILE);
    }
    for (extra, place) in [(Extra::LongRange, LONG_RANGE), (Extra::ReceiverLight, RECEIVER_LIGHT)] {
        if model.has(extra) && link.read(place, 1).is_err() {
            layout.fields.retain(|field| field.place != place);
        }
    }
    Ok(super::SmallMouse::new(link, layout))
}

/// One byte and its complement at `place`: anything else there is not a setting.
pub(super) fn sealed(field: Field) -> Field {
    field.only_if(is_sealed).sealed(seal)
}

fn switch(id: &str, place: u32) -> Field {
    sealed(Field::switch(id, (place, 2), 0))
}

pub(super) fn codes(id: &str, place: u32, codes: &[(u8, i32)]) -> Field {
    sealed(Field::codes(id, (place, 2), 0, codes))
}

pub(super) fn range(id: &str, place: u32, bounds: (i32, i32, i32), scale: i32) -> Field {
    sealed(Field::range(id, (place, 2), 0, bounds, scale))
}

const RATES: [(u8, i32); 7] = [
    (0x08, 125),
    (0x04, 250),
    (0x02, 500),
    (0x01, 1000),
    (0x10, 2000),
    (0x20, 4000),
    (0x40, 8000),
];

/// The brightness of the DPI light, from 1 to 10.
const BRIGHTNESS: [(u8, i32); 10] = [
    (0x10, 1),
    (0x1E, 2),
    (0x3C, 3),
    (0x5A, 4),
    (0x80, 5),
    (0x96, 6),
    (0xB4, 7),
    (0xD2, 8),
    (0xE6, 9),
    (0xFF, 10),
];

fn layout(model: &Model, max_rate: i32) -> Layout {
    let mut fields = Vec::new();
    if model.has(Extra::Profiles) {
        fields.push(Field::codes(
            PROFILE,
            (PROFILE_PLACE, 1),
            0,
            &[(0, 1), (1, 2), (2, 3), (3, 4)],
        ));
    }
    let steps = i32::from(model.steps);
    let scale = model.scale;
    fields.push(range(DPI_STEPS, 2, (1, steps, 1), 1));
    let places: Vec<(u8, i32)> = (0..model.steps).map(|step| (step, i32::from(step) + 1)).collect();
    fields.push(codes(DPI_ACTIVE, 4, &places));
    for step in 1..=u32::from(model.steps) {
        let (min, max) = model.dpi;
        fields.push(Field::new(
            format!("{DPI_STEP}{step}"),
            OptionKind::Range {
                min,
                max,
                step: scale.step(),
            },
            scale.place(step),
            move |bytes| scale.get(bytes),
            move |bytes, dpi| scale.put(bytes, dpi),
        ));
    }
    if model.has(Extra::Colours) {
        for step in 1..=u32::from(model.steps) {
            let colour = Field::colour(format!("{DPI_COLOUR}{step}"), (44 + 4 * (step - 1), 4), 0, seal);
            fields.push(colour.only_if(is_sealed));
        }
    }
    let max_rate = max_rate.min(model.max_rate);
    let rates: Vec<(u8, i32)> = RATES.into_iter().filter(|(_, rate)| *rate <= max_rate).collect();
    fields.push(codes("report-rate", 0, &rates));
    if !model.lift.is_empty() {
        fields.push(codes("lift-off-mm", 10, model.lift));
    }
    if !model.has(Extra::Basic) {
        fields.push(range("debounce", 169, (0, model.max_debounce, 1), 1));
        fields.push(switch("motion-sync", 171));
        fields.push(switch("angle-snapping", 175));
        fields.push(switch("ripple-control", 177));
    }
    if model.has(Extra::AngleTuning) {
        fields.push(angle());
    }
    if model.has(Extra::SensorMode) {
        fields.push(codes("sensor-mode", 185, &[(0, 0), (1, 1), (2, 2)]));
    }
    if model.has(Extra::LowPower) {
        fields.push(switch("high-performance", 185));
    }
    if model.has(Extra::Hyper) {
        fields.push(switch("hyper-mode", 185));
    }
    if model.has(Extra::Performance) {
        fields.push(switch("performance", 181));
    }
    if model.has(Extra::WheelGuard) {
        fields.push(range("wheel-guard", 6, (0, 1000, 10), 10));
    }
    if model.has(Extra::Basic) {
        fields.push(switched_sleep(model));
    } else if !model.sleep.is_empty() {
        fields.push(sleep(model));
    }
    if model.has(Extra::DpiLight) {
        fields.push(dpi_light());
        fields.push(codes("dpi-light-brightness", 78, &BRIGHTNESS));
        fields.push(range("dpi-light-speed", 80, (1, 5, 1), 1));
    }
    if model.has(Extra::LightsOffMoving) {
        fields.push(switch("lights-off-moving", 179));
    }
    if model.has(Extra::LongRange) {
        fields.push(Field::switch("long-range", (LONG_RANGE, 1), 0));
    }
    if model.has(Extra::ReceiverLight) {
        let modes = [(0, 0), (1, 1), (2, 2), (3, 3)];
        fields.push(Field::codes("receiver-light", (RECEIVER_LIGHT, 1), 0, &modes));
    }
    if model.has(Extra::Magnetic) {
        for (side, point, rapid) in [("left", 239, 245), ("right", 241, 247)] {
            // Stored from 0.
            let level: Vec<(u8, i32)> = (0..20).map(|code| (code, i32::from(code) + 1)).collect();
            fields.push(codes(&format!("{side}-click-point"), point, &level));
            let mut levels: Vec<(u8, i32)> = vec![(0, 0)];
            levels.extend((1..=10).map(|level| (0x80 | level, i32::from(level))));
            fields.push(codes(&format!("{side}-rapid-trigger"), rapid, &levels));
        }
    }
    Layout {
        maker: model.maker,
        name: model.name.clone(),
        fields,
        buttons: Some(buttons(model)),
        has_battery: true,
        ..Layout::default()
    }
}

/// The degrees, then whether they count.
fn angle() -> Field {
    const RANGE: std::ops::RangeInclusive<i32> = -30..=30;
    Field::new(
        "rotation",
        OptionKind::Range {
            min: *RANGE.start(),
            max: *RANGE.end(),
            step: 1,
        },
        (189, 4),
        |bytes| {
            if !is_sealed(&bytes[..2]) || !is_sealed(&bytes[2..]) {
                return None;
            }
            let degrees = i32::from(i8::from_ne_bytes([bytes[0]]));
            Some(if bytes[2] == 0 { 0 } else { degrees }).filter(|degrees| RANGE.contains(degrees))
        },
        |bytes, degrees| {
            bytes[0] = i8::try_from(degrees).ok()?.to_ne_bytes()[0];
            bytes[2] = 1;
            seal(&mut bytes[..2]);
            seal(&mut bytes[2..]);
            Some(())
        },
    )
}

/// Off, steady or breathing: the effect and its own switch, four bytes further.
fn dpi_light() -> Field {
    Field::new(
        "dpi-light",
        OptionKind::Choice(vec![0, 1, 2]),
        (76, 8),
        |bytes| {
            if !is_sealed(&bytes[..2]) || !is_sealed(&bytes[6..]) {
                return None;
            }
            Some(if bytes[6] == 0 { 0 } else { i32::from(bytes[0]) })
        },
        |bytes, mode| {
            if mode > 0 {
                bytes[0] = u8::try_from(mode).ok()?;
                seal(&mut bytes[..2]);
            }
            bytes[6] = u8::from(mode > 0);
            seal(&mut bytes[6..]);
            Some(())
        },
    )
}

/// By ten seconds, after a switch of its own: 0 is never.
fn switched_sleep(model: &Model) -> Field {
    let kind = OptionKind::Choice(model.sleep.iter().map(|units| i32::from(*units) * 10).collect());
    Field::new(
        "auto-sleep",
        kind,
        (181, 4),
        |bytes| {
            let is_right = is_sealed(&bytes[..2]) && is_sealed(&bytes[2..]);
            is_right.then(|| if bytes[0] == 0 { 0 } else { i32::from(bytes[2]) * 10 })
        },
        |bytes, seconds| {
            bytes[0] = (seconds > 0).into();
            seal(&mut bytes[..2]);
            if seconds > 0 {
                bytes[2] = u8::try_from(seconds / 10).ok()?;
                seal(&mut bytes[2..]);
            }
            Some(())
        },
    )
}

/// By ten seconds. Some mice keep it twice.
fn sleep(model: &Model) -> Field {
    let twice = model.has(Extra::SleepTwice);
    let kind = OptionKind::Choice(model.sleep.iter().map(|units| i32::from(*units) * 10).collect());
    Field::new(
        "auto-sleep",
        kind,
        (model.sleep_at, if twice { 12 } else { 2 }),
        |bytes| is_sealed(&bytes[..2]).then(|| i32::from(bytes[0]) * 10),
        move |bytes, seconds| {
            bytes[0] = u8::try_from(seconds / 10).ok()?;
            seal(&mut bytes[..2]);
            if twice {
                bytes[10] = bytes[0];
                seal(&mut bytes[10..]);
            }
            Some(())
        },
    )
}

fn buttons(model: &Model) -> Buttons {
    let own = [
        (role::LEFT, Remap::Mouse(1)),
        (role::RIGHT, Remap::Mouse(2)),
        (role::MIDDLE, Remap::Mouse(3)),
        (role::BACK, Remap::Mouse(4)),
        (role::FORWARD, Remap::Mouse(5)),
        (role::DPI, Remap::Special(Special::DpiCycle)),
    ];
    Buttons {
        list: own
            .into_iter()
            .filter(|(role, _)| *role != role::DPI || !model.has(Extra::NoDpiButton))
            .map(|(role, own)| Button {
                role,
                place: keys::BUTTON + u32::from(role) - 1,
                len: keys::BUTTON_LEN,
                at: 0,
                own,
            })
            .collect(),
        decode: keys::decode,
        encode: keys::encode,
    }
}
