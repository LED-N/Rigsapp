//! The settings. A device is asked for each one its model has, and shown as new when it does not
//! say how it is: some can only be told.
//!
//! In software mode a mouse no longer changes its DPI when its button is pressed: Rigsapp keeps
//! the steps, and sets the DPI ([`is_kept_by_rigsapp`]).

use super::keys::code_of;
use super::models::{Feature, Model, Parts};
use super::{Bragi, property as p};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::transport::Transport;

pub const DPI: &str = "dpi";
pub const DPI_STEPS: &str = "dpi-steps";
const DPI_STEP: &str = "dpi-step-";
pub const BRIGHTNESS: &str = "brightness";
pub const DISABLE_WINDOWS: &str = "disable-windows";
const TAP: &str = "last-key-wins";
const SLEEP: &str = "auto-sleep";
const AUTO_OFF: &str = "auto-off";
const SIDETONE: &str = "sidetone";
const LIFT_OFF: &str = "lift-off";
const ANGLE_SNAPPING: &str = "angle-snapping";
const QUICK_CLICKS: &str = "quick-clicks";
const RATE: &str = "report-rate";

/// The DPI of each step until the user says otherwise, and how many there are.
const STEPS: [i32; 5] = [800, 1600, 3200, 6400, 400];
const FIRST_STEPS: i32 = 3;
const DPI_GRAIN: i32 = 50;
const FIRST_DPI: i32 = 800;

/// `(Hz, code)`.
const RATES: [(i32, u8); 7] = [(125, 1), (250, 2), (500, 3), (1000, 4), (2000, 5), (4000, 6), (8000, 7)];
/// `(Rigsapp's number, the device's)`: 0 very low, 1 low, 2 middle, 3 high.
const LIFTS: [(i32, u8); 3] = [(1, 2), (2, 3), (3, 4)];
const ULTRA_LIFTS: [(i32, u8); 3] = [(0, 7), (1, 2), (2, 3)];
/// Seconds; minutes for a headset, which can also stay on.
const SLEEPS: (i32, i32, i32) = (60, 3600, 60);
const OFF_AFTER: (i32, i32, i32) = (0, 60, 5);
const PERCENT: (i32, i32, i32) = (0, 100, 5);

/// The keys of which the last pressed wins, by HID usage: A and D, W and S, the arrows.
const PAIRS: [(i32, u8, u8); 4] = [(1, 0x04, 0x07), (2, 0x1A, 0x16), (3, 0x50, 0x4F), (4, 0x52, 0x51)];

/// Switches with a property each: `(id, feature, property, second byte)`.
const SWITCHES: [(&str, Feature, u8, u8); 5] = [
    (ANGLE_SNAPPING, Feature::AngleSnapping, p::ANGLE_SNAPPING, 0),
    (QUICK_CLICKS, Feature::QuickClicks, p::QUICK_CLICKS, 0),
    ("motion-sync", Feature::NewSensor, p::FIRMWARE, 1),
    ("ripple-control", Feature::NewSensor, p::RIPPLE, 1),
    ("noise-cancelling", Feature::NoiseCancelling, p::NOISE_CANCELLING, 0),
];
/// What a keyboard keeps from being typed: `(id, bit)`.
const BLOCKED: [(&str, u8); 4] = [
    (DISABLE_WINDOWS, 1),
    ("disable-alt-tab", 2),
    ("disable-alt-f4", 4),
    ("disable-shift-tab", 8),
];

/// The id of a DPI step, from 1.
pub fn dpi_step(step: i32) -> String {
    format!("{DPI_STEP}{step}")
}

/// Whether Rigsapp alone knows this setting: nothing is sent when it changes.
pub fn is_kept_by_rigsapp(id: &str) -> bool {
    id == DPI_STEPS || id.starts_with(DPI_STEP)
}

fn number(value: OptionValue) -> Result<i32, Error> {
    value
        .number()
        .ok_or_else(|| Error::Refused("this setting takes a number".to_owned()))
}

fn in_range(value: i32, (min, max, step): (i32, i32, i32)) -> i32 {
    if value >= max {
        max
    } else {
        min + (value - min).max(0) / step * step
    }
}

fn lifts(model: &Model) -> &'static [(i32, u8)] {
    if model.has(Feature::LiftOffUltraLow) {
        &ULTRA_LIFTS
    } else {
        &LIFTS
    }
}

fn numbers(codes: &[(i32, u8)]) -> Vec<i32> {
    codes.iter().map(|(number, _)| *number).collect()
}

fn from_code(codes: &[(i32, u8)], code: Option<u8>) -> Option<i32> {
    codes.iter().find(|known| Some(known.1) == code).map(|known| known.0)
}

fn to_code(codes: &[(i32, u8)], number: i32) -> Result<u8, Error> {
    let known = codes.iter().find(|known| known.0 == number);
    known
        .map(|known| known.1)
        .ok_or_else(|| Error::Refused("the device does not have this value".to_owned()))
}

impl<T: Transport> Bragi<T> {
    /// Everything that can be set, as it is now.
    pub fn read_options(&mut self, model: &Model) -> Result<Vec<DeviceOption>, Error> {
        if model.dialect.is_early() {
            return Ok(untold(model));
        }
        let mut options = Vec::new();
        match model.parts {
            Parts::Mouse { dpi, max_rate, .. } => {
                let range = (dpi.0.into(), dpi.1.into(), DPI_GRAIN);
                let property = if model.has(Feature::TwoDpi) { p::DPI_X } else { p::DPI };
                let now = self.word(property)?.map(i32::from).filter(|dpi| *dpi >= range.0);
                options.push(DeviceOption::range(
                    DPI,
                    range,
                    in_range(now.unwrap_or(FIRST_DPI), range),
                ));
                options.extend(steps(range));
                self.read_rate(max_rate, &mut options)?;
                if model.has(Feature::LiftOff) {
                    let lifts = lifts(model);
                    let now = from_code(lifts, self.byte(p::LIFT_OFF)?);
                    options.push(DeviceOption::choice(LIFT_OFF, numbers(lifts), now.unwrap_or(1)));
                }
            }
            Parts::Keyboard { max_rate, .. } => {
                self.read_rate(max_rate, &mut options)?;
                if model.has(Feature::Tap) {
                    options.push(DeviceOption::choice(TAP, vec![0, 1, 2, 3, 4], 0));
                }
                let blocked = self.byte(p::BLOCKED_KEYS)?.unwrap_or(0);
                options.extend(BLOCKED.map(|(id, bit)| DeviceOption::switch(id, blocked & bit != 0)));
            }
            Parts::Lights => {}
            Parts::Headset => {
                let off = self.byte(p::SIDETONE)?.is_none_or(|off| off != 0);
                let level = self.word(p::SIDETONE_LEVEL)?.map_or(0, |level| i32::from(level / 10));
                let level = if off { 0 } else { in_range(level, PERCENT) };
                options.push(DeviceOption::range(SIDETONE, PERCENT, level));
            }
        }
        for (id, feature, property, second) in SWITCHES {
            if model.has(feature) {
                // The two of the second kind share their number with something else when read.
                let now = if second == 0 { self.byte(property)? } else { None };
                options.push(DeviceOption::switch(id, now == Some(1)));
            }
        }
        if model.has(Feature::NewSensor) {
            let now = self.byte(p::SURFACE)?.filter(|surface| *surface <= 5).unwrap_or(0);
            options.push(DeviceOption::choice("surface", vec![0, 1, 2, 3, 4, 5], now.into()));
        }
        if super::lights::lights(model).is_some()
            && let Some(now) = self.word(p::BRIGHTNESS)?
        {
            options.push(DeviceOption::range(
                BRIGHTNESS,
                PERCENT,
                in_range(i32::from(now / 10), PERCENT),
            ));
        }
        if model.has(Feature::Battery) {
            self.read_sleep(model, &mut options)?;
        }
        Ok(options)
    }

    fn read_rate(&mut self, max: u16, options: &mut Vec<DeviceOption>) -> Result<(), Error> {
        let rates: Vec<i32> = numbers(&RATES).into_iter().filter(|rate| *rate <= max.into()).collect();
        let now = from_code(&RATES, self.byte(p::RATE)?).filter(|rate| rates.contains(rate));
        options.push(DeviceOption::choice(RATE, rates, now.unwrap_or(1000)));
        Ok(())
    }

    fn read_sleep(&mut self, model: &Model, options: &mut Vec<DeviceOption>) -> Result<(), Error> {
        let data = self.get(p::SLEEP_AFTER)?;
        let ms = data.and_then(|data| Some(u32::from_le_bytes(data.get(..4)?.try_into().ok()?)));
        let seconds = ms
            .and_then(|ms| i32::try_from(ms / 1000).ok())
            .filter(|seconds| *seconds > 0);
        if let Parts::Headset = model.parts {
            let stays_on = self.byte(p::SLEEP)? == Some(0);
            let minutes = if stays_on { 0 } else { seconds.unwrap_or(900) / 60 };
            options.push(DeviceOption::range(AUTO_OFF, OFF_AFTER, in_range(minutes, OFF_AFTER)));
        } else {
            options.push(DeviceOption::range(
                SLEEP,
                SLEEPS,
                in_range(seconds.unwrap_or(900), SLEEPS),
            ));
        }
        Ok(())
    }

    /// Changes a setting; the device must be in software mode. Returns it as it is now.
    pub fn set_option(
        &mut self,
        model: &Model,
        option: &DeviceOption,
        value: OptionValue,
    ) -> Result<DeviceOption, Error> {
        if !option.accepts(value) {
            return Err(Error::Refused("the device does not have this value".to_owned()));
        }
        let asked = number(value)?;
        if model.dialect.is_early() && !is_kept_by_rigsapp(&option.id) {
            self.set_early(model, &option.id, asked)?;
            return Ok(DeviceOption {
                value,
                ..option.clone()
            });
        }
        let ms = |seconds: i32| (u32::try_from(seconds).unwrap_or(0) * 1000).to_le_bytes();
        match option.id.as_str() {
            id if is_kept_by_rigsapp(id) => {}
            DPI => self.set_dpi(model, u16::try_from(asked).unwrap_or(0))?,
            RATE => self.set(p::RATE, 0, &[to_code(&RATES, asked)?])?,
            LIFT_OFF => self.set(p::LIFT_OFF, 0, &[to_code(lifts(model), asked)?])?,
            TAP => self.set_tap(asked)?,
            SIDETONE => {
                self.set(p::SIDETONE, 0, &[u8::from(asked == 0)])?;
                if asked > 0 {
                    let level = u16::try_from(asked * 10).unwrap_or(0);
                    self.set(p::SIDETONE_LEVEL, 0, &level.to_le_bytes())?;
                }
            }
            "surface" => self.set(p::SURFACE, 0, &[u8::try_from(asked).unwrap_or(0)])?,
            BRIGHTNESS => {
                let level = u16::try_from(asked * 10).unwrap_or(0);
                self.set(p::BRIGHTNESS, 0, &level.to_le_bytes())?;
            }
            AUTO_OFF => {
                self.set(p::SLEEP, 0, &[u8::from(asked > 0)])?;
                if asked > 0 {
                    self.set(p::SLEEP_AFTER, 0, &ms(asked * 60))?;
                }
            }
            SLEEP => {
                self.set(p::SLEEP, 0, &[1])?;
                // Only the mice have the first one.
                if !model.is_keyboard() {
                    self.ask(&[&[super::SET, p::SLEEP_TOO, 0], &ms(asked)[..]].concat())?;
                }
                self.set(p::SLEEP_AFTER, 0, &ms(asked))?;
            }
            id => {
                if let Some((_, bit)) = BLOCKED.iter().find(|(known, _)| *known == id) {
                    self.block(model, *bit, asked == 1)?;
                } else if let Some(&(.., property, second)) = SWITCHES.iter().find(|(known, ..)| *known == id) {
                    self.set(property, second, &[u8::from(asked == 1)])?;
                } else {
                    return Err(Error::Refused("the device does not have this setting".to_owned()));
                }
            }
        }
        Ok(DeviceOption {
            value,
            ..option.clone()
        })
    }

    fn set_early(&mut self, model: &Model, id: &str, asked: i32) -> Result<(), Error> {
        match id {
            DPI => self.set_first_step(u16::try_from(asked).unwrap_or(0)),
            LIFT_OFF => self.set_lift_off(model, to_code(lifts(model), asked)?),
            ANGLE_SNAPPING => self.set_angle_snapping(asked == 1),
            QUICK_CLICKS => self.set_quick_clicks(model, asked == 1),
            SIDETONE => self.own_voice(asked),
            _ => Err(Error::Refused("the device does not have this setting".to_owned())),
        }
    }

    pub fn set_dpi(&mut self, model: &Model, dpi: u16) -> Result<(), Error> {
        if model.dialect.is_early() {
            return self.set_first_step(dpi);
        }
        let properties: &[u8] = if model.has(Feature::TwoDpi) {
            &[p::DPI_X, p::DPI_Y]
        } else {
            &[p::DPI]
        };
        for &property in properties {
            self.set(property, 0, &dpi.to_le_bytes())?;
        }
        Ok(())
    }

    fn set_tap(&mut self, pair: i32) -> Result<(), Error> {
        let Some(&(_, first, second)) = PAIRS.iter().find(|(number, ..)| *number == pair) else {
            return self.set(p::TAP, 0, &[0]);
        };
        self.set(p::TAP, 0, &[1])?;
        // These keys have the same number here and there.
        self.set(p::TAP_FIRST, 0, &[code_of(first - 3).unwrap_or(first)])?;
        self.set(p::TAP_SECOND, 0, &[code_of(second - 3).unwrap_or(second)])?;
        // The last pressed.
        self.set(p::TAP_MODE, 0, &[0])
    }

    /// Whether the Windows key and a few shortcuts do nothing; `bits` of [`BLOCKED`].
    fn block(&mut self, model: &Model, bit: u8, on: bool) -> Result<(), Error> {
        let now = self.byte(p::BLOCKED_KEYS)?.unwrap_or(0);
        let bits = if on { now | bit } else { now & !bit };
        self.set(p::BLOCKED_KEYS, 0, &[bits])?;
        if model.dialect != super::Dialect::Older {
            // These also have a switch for all of them.
            self.set(p::GAME_MODE, 0, &[u8::from(bits != 0)])?;
        }
        // The light of the lock follows, where there is one.
        self.ask(&[super::SET, p::LOCK_LIGHT, 0, bits & 1]).map(|_| ())
    }

    /// What the brightness key does: the next of five levels; returns it.
    pub fn next_brightness(&mut self) -> Result<i32, Error> {
        let now = i32::from(self.word(p::BRIGHTNESS)?.unwrap_or(1000));
        let next = if now >= 1000 { 0 } else { (now / 250 + 1) * 250 };
        self.set(p::BRIGHTNESS, 0, &u16::try_from(next).unwrap_or(1000).to_le_bytes())?;
        Ok(next / 10)
    }

    /// What the lock key does.
    pub fn turn_windows_key(&mut self, model: &Model) -> Result<(), Error> {
        let locked = self.byte(p::BLOCKED_KEYS)?.unwrap_or(0) & 1 != 0;
        self.block(model, 1, !locked)
    }
}

/// The settings of a device of before Bragi, as when it is new: it tells none.
fn untold(model: &Model) -> Vec<DeviceOption> {
    let mut options = Vec::new();
    if let Parts::Mouse { dpi, .. } = model.parts
        && dpi.1 > 0
    {
        let range = (dpi.0.into(), dpi.1.into(), DPI_GRAIN);
        options.push(DeviceOption::range(DPI, range, FIRST_DPI));
        options.extend(steps(range));
    }
    if model.has(Feature::LiftOff) {
        options.push(DeviceOption::choice(LIFT_OFF, numbers(lifts(model)), 2));
    }
    for (id, feature) in [
        (ANGLE_SNAPPING, Feature::AngleSnapping),
        (QUICK_CLICKS, Feature::QuickClicks),
    ] {
        if model.has(feature) {
            options.push(DeviceOption::switch(id, false));
        }
    }
    if matches!(model.parts, Parts::Headset) && model.has(Feature::Battery) {
        options.push(DeviceOption::range(SIDETONE, PERCENT, 0));
    }
    options
}

fn steps(range: (i32, i32, i32)) -> Vec<DeviceOption> {
    let mut options = vec![DeviceOption::range(DPI_STEPS, (1, STEPS.len() as i32, 1), FIRST_STEPS)];
    options.extend((1..).zip(STEPS).map(|(step, dpi)| {
        let dpi = dpi.max(range.0);
        DeviceOption::range(dpi_step(step), range, dpi)
    }));
    options
}
