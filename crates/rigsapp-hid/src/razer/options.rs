//! The settings: each is asked of the device, and shown when it answers.

use super::models::Rates;
use super::{Answer, KEPT, Razer, WORKING, word_at};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::transport::Transport;

const MIN_DPI: u16 = 100;
const DPI_STEP: u16 = 50;
const MAX_STEPS: usize = 5;
/// The DPI of a step added.
const STEPS: [u16; MAX_STEPS] = [400, 800, 1600, 3200, 6400];
/// The size steps are asked with; also what those of most mice are written with.
const STEPS_SIZE: u8 = 0x26;
const ALL_STEPS_SIZE: u8 = 0x50;

/// `(Hz, code)`.
const LEGACY_RATES: [(i32, u8); 3] = [(125, 8), (500, 2), (1000, 1)];
const EXTENDED_RATES: [(i32, u8); 7] = [
    (125, 0x40),
    (250, 0x20),
    (500, 0x10),
    (1000, 8),
    (2000, 4),
    (4000, 2),
    (8000, 1),
];

const SLEEP: (i32, i32, i32) = (60, 900, 60);
/// Percent; a byte says it out of 255.
const LOW_BATTERY: (i32, i32, i32) = (5, 25, 5);

/// How Rigsapp numbers the wheel's modes, Logitech's way: free, by notches, finer notches.
const WHEEL_MODES: [(i32, u8); 3] = [(1, 1), (2, 0), (3, 2)];

/// How many speeds a curve has a gain for.
const SPEEDS: usize = 250;
/// How many of them a request holds.
const SPEEDS_A_REQUEST: usize = 8;
/// The user's own curve, after the three ready-made ones.
const OWN_CURVE: u8 = 3;
/// The speeds the user gives a gain to, in percent.
const POINTS: [u8; 5] = [0, 20, 40, 70, 100];
const POINT: &str = "speed-curve-";
const GAIN: (i32, i32, i32) = (10, 150, 5);

/// Levels of the second kind of wheel, from 1 to 5: `(id, reading, writing)`.
const WHEEL_LEVELS: [(&str, u8, u8); 2] = [
    ("wheel-acceleration-level", 0xA2, 0x22),
    ("smart-reel-level", 0xA3, 0x23),
];

/// The two keys of which the last pressed wins, by HID usage.
const PAIRS: [(i32, u8, u8); 4] = [(1, 0x04, 0x07), (2, 0x1A, 0x16), (3, 0x50, 0x4F), (4, 0x52, 0x51)];

/// Switches of two bytes, the place then 0 or 1: `(id, class, reading, writing)`.
const SWITCHES: [(&str, u8, u8, u8); 3] = [
    ("wheel-acceleration", 0x02, 0x96, 0x16),
    ("smart-reel", 0x02, 0x97, 0x17),
    ("rapid-trigger-continuous", 0x02, 0xA0, 0x20),
];

struct Steps {
    /// From 0.
    active: usize,
    /// Sideways, up and down.
    values: Vec<(u16, u16)>,
}

impl Steps {
    fn decode(answer: &Answer) -> Option<Self> {
        let count = usize::from(answer[2]);
        if !(1..=MAX_STEPS).contains(&count) {
            return None;
        }
        let values = (0..count).map(|step| 3 + step * 7);
        let values: Vec<_> = values
            .map(|at| (word_at(answer, at + 1), word_at(answer, at + 3)))
            .collect();
        (values.iter().all(|value| value.0 > 0)).then_some(Self {
            active: usize::from(answer[1]).saturating_sub(1).min(count - 1),
            values,
        })
    }

    fn encode(&self) -> Vec<u8> {
        let mut args = vec![WORKING, self.active as u8 + 1, self.values.len() as u8];
        for (step, (x, y)) in (1u8..).zip(&self.values) {
            args.push(step);
            args.extend(x.to_be_bytes());
            args.extend(y.to_be_bytes());
            args.extend([0, 0]);
        }
        args
    }
}

struct OwnCurve {
    percents: [i32; POINTS.len()],
    /// The device has it already.
    stored: bool,
}

impl OwnCurve {
    fn points(&self) -> Vec<(f32, f32)> {
        POINTS
            .iter()
            .zip(self.percents)
            .map(|(&speed, percent)| (speed.max(1).into(), percent as f32 / 100.0))
            .collect()
    }
}

fn number(value: OptionValue) -> Result<i32, Error> {
    value
        .number()
        .ok_or_else(|| Error::Refused("this setting takes a number".to_owned()))
}

fn suffix(id: &str) -> usize {
    id.rsplit('-')
        .next()
        .and_then(|number| number.parse().ok())
        .unwrap_or(0)
}

impl<T: Transport> Razer<T> {
    /// Everything that can be set, as it is now.
    pub fn read_options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        if self.model.max_dpi > 0 {
            self.read_pointer(&mut options)?;
        }
        if let Some((rates, now)) = self.rate()? {
            options.push(DeviceOption::choice("report-rate", rates, now));
        }
        if self.model.max_dpi > 0 {
            self.read_sensor(&mut options)?;
            if let Some(mode) = self.wheel_mode()? {
                let precise = self.model.dpi_by_steps;
                let modes = WHEEL_MODES.iter().filter(|(mode, _)| *mode < 3 || precise);
                let modes: Vec<i32> = modes.map(|&(mode, _)| mode).collect();
                options.push(DeviceOption::choice("wheel-mode", modes, mode));
            }
        }
        if self.model.travel > 0 {
            self.read_pair(&mut options)?;
        }
        for (id, class, reading, _) in SWITCHES {
            let concerned = if id.starts_with("rapid") {
                self.model.travel > 0
            } else {
                self.model.buttons.contains(&0x34)
            };
            if concerned && let Some(answer) = self.ask(class, reading, 2, &[WORKING])? {
                options.push(DeviceOption::switch(id, answer[1] != 0));
            }
        }
        if self.model.dpi_by_steps && self.model.buttons.contains(&0x34) {
            for (id, reading, _) in WHEEL_LEVELS {
                if let Some(answer) = self.ask(0x02, reading, 2, &[WORKING])? {
                    options.push(DeviceOption::range(id, (1, 5, 1), i32::from(answer[1].min(4)) + 1));
                }
            }
        }
        if let Some(percent) = self.brightness()? {
            options.push(DeviceOption::range("brightness", (0, 100, 1), percent));
        }
        if self.model.has_battery {
            if let Some(answer) = self.ask(0x07, 0x83, 2, &[])? {
                options.push(DeviceOption::range("auto-sleep", SLEEP, word_at(&answer, 0).into()));
            }
            if let Some(answer) = self.ask(0x07, 0x81, 2, &[])? {
                let percent = (i32::from(answer[0]) * 100 + 127) / 255;
                options.push(DeviceOption::range("low-battery", LOW_BATTERY, percent));
            }
        }
        Ok(options)
    }

    /// Changes one setting, one [`Self::read_options`] gives, and returns it as it is now.
    pub fn set_option(&mut self, option: &DeviceOption, value: OptionValue) -> Result<DeviceOption, Error> {
        if !option.accepts(value) {
            return Err(Error::Refused(format!(
                "the device does not take {value:?} for \"{}\"",
                option.id
            )));
        }
        self.write_option(&option.id, number(value)?)?;
        let now = self.read_options()?.into_iter().find(|now| now.id == option.id);
        let now = now.ok_or(Error::Malformed("a setting that is gone"))?;
        if now.value != value {
            return Err(Error::Refused(format!("the device kept \"{}\" as it was", option.id)));
        }
        Ok(now)
    }

    fn write_option(&mut self, id: &str, value: i32) -> Result<(), Error> {
        let byte = |value: i32| u8::try_from(value).map_err(|_| Error::Malformed("a value too large"));
        let dpi = |value: i32| u16::try_from(value).map_err(|_| Error::Malformed("a DPI too large"));
        if let Some(&(_, class, _, writing)) = SWITCHES.iter().find(|(known, ..)| *known == id) {
            return self.tell(class, writing, 2, &[WORKING, byte(value)?]);
        }
        if let Some(&(.., writing)) = WHEEL_LEVELS.iter().find(|(known, ..)| *known == id) {
            return self.tell(0x02, writing, 2, &[WORKING, byte(value - 1)?]);
        }
        match id {
            "dpi" | "dpi-vertical" => {
                let (x, y) = self.dpi()?.ok_or(Error::Malformed("no DPI"))?;
                let new = dpi(value)?;
                self.set_dpi(match id {
                    "dpi" if x == y => (new, new),
                    "dpi" => (new, y),
                    _ => (x, new),
                })
            }
            "dpi-steps" => {
                let mut steps = self.steps()?.ok_or(Error::Malformed("no DPI step"))?;
                let count = usize::from(byte(value)?);
                let max = self.model.max_dpi;
                steps.values.truncate(count);
                for &added in &STEPS[steps.values.len()..count] {
                    steps.values.push((added.min(max), added.min(max)));
                }
                steps.active = steps.active.min(count - 1);
                self.set_steps(&steps)
            }
            _ if id.starts_with("dpi-step-") => {
                let mut steps = self.steps()?.ok_or(Error::Malformed("no DPI step"))?;
                let new = dpi(value)?;
                let step = steps.values.get_mut(suffix(id).wrapping_sub(1));
                *step.ok_or(Error::Malformed("no such DPI step"))? = (new, new);
                self.set_steps(&steps)
            }
            "report-rate" => self.set_rate(value),
            "lift-off" => self.tell(0x0B, 0x0B, 4, &[0, 4, 1, byte(value - 1)?]),
            "lift-height" | "landing-height" => {
                let (lift, landing) = self.heights()?.ok_or(Error::Malformed("no height"))?;
                let new = byte(value)?;
                // Put down, it follows again lower than it stopped.
                let (lift, landing) = if id == "lift-height" {
                    (new, landing.min(new - 1))
                } else {
                    (lift.max(new + 1), new)
                };
                self.tell(0x0B, 0x0B, 4, &[0, 4, 4, 1])?;
                self.tell(0x0B, 0x05, 0x0A, &[0, 4, lift - 1, landing - 1])
            }
            "rotation" => {
                let degrees = i8::try_from(value).map_err(|_| Error::Malformed("an angle too large"))?;
                let [degrees] = degrees.to_be_bytes();
                self.tell(0x0B, 0x14, 3, &[WORKING, u8::from(value != 0), degrees])
            }
            "dynamic-sensitivity" => self.set_dynamic_sensitivity(byte(value)?),
            _ if id.starts_with(POINT) => {
                let mut points = self.own_curve()?.ok_or(Error::Malformed("no curve"))?;
                let point = points.percents.get_mut(suffix(id).wrapping_sub(1));
                *point.ok_or(Error::Malformed("no such speed"))? = value;
                self.write_own_curve(&points)
            }
            "wheel-mode" => {
                let mode = WHEEL_MODES.iter().find(|(known, _)| *known == value);
                let mode = mode.ok_or(Error::Malformed("no such wheel mode"))?.1;
                let writing = if self.model.dpi_by_steps { 0x30 } else { 0x14 };
                self.tell(0x02, writing, 2, &[WORKING, mode])
            }
            "last-key-wins" => {
                let layout = self.model.layout.ok_or(Error::Malformed("no keys"))?;
                let pair = PAIRS.iter().find(|(known, ..)| *known == value);
                let args = match pair {
                    Some(&(_, one, other)) => {
                        let razer = |usage| layout.razer(super::keys::number_of(usage));
                        let keys = razer(one).zip(razer(other));
                        let (one, other) = keys.ok_or(Error::Malformed("no such key"))?;
                        [WORKING, 1, one, other]
                    }
                    None => {
                        let now = self.ask(0x02, 0xA1, 4, &[WORKING])?;
                        now.map_or([WORKING, 0, 0, 0], |now| [WORKING, 0, now[2], now[3]])
                    }
                };
                self.tell(0x02, 0x21, 4, &args)
            }
            "brightness" => self.set_brightness(byte(value)?),
            "auto-sleep" => self.tell(0x07, 0x03, 2, &dpi(value)?.to_be_bytes()),
            "low-battery" => self.tell(0x07, 0x01, 2, &[byte(value * 255 / 100)?, 0]),
            _ => Err(Error::Refused(format!("no setting \"{id}\""))),
        }
    }

    fn read_pointer(&mut self, options: &mut Vec<DeviceOption>) -> Result<(), Error> {
        let bounds = (MIN_DPI.into(), self.model.max_dpi.into(), DPI_STEP.into());
        // One set elsewhere may not be on a step of ours.
        let max = self.model.max_dpi;
        let near = move |dpi: u16| {
            let dpi = dpi.clamp(MIN_DPI, max);
            i32::from((dpi + DPI_STEP / 2) / DPI_STEP * DPI_STEP)
        };
        if let Some((x, y)) = self.dpi()? {
            options.push(DeviceOption::range("dpi", bounds, near(x)));
            options.push(DeviceOption::range("dpi-vertical", bounds, near(y)).with_detail(x.into()));
        }
        if let Some(steps) = self.steps()? {
            let count = steps.values.len() as i32;
            options.push(DeviceOption::range("dpi-steps", (1, MAX_STEPS as i32, 1), count));
            for (step, (x, _)) in (1..).zip(steps.values) {
                options.push(DeviceOption::range(format!("dpi-step-{step}"), bounds, near(x)));
            }
        }
        Ok(())
    }

    fn read_sensor(&mut self, options: &mut Vec<DeviceOption>) -> Result<(), Error> {
        if self.model.lift_off
            && let Some(answer) = self.ask(0x0B, 0x85, 5, &[WORKING, 4])?
        {
            options.push(DeviceOption::choice(
                "lift-off",
                [1, 2, 3],
                i32::from(answer[2].min(2)) + 1,
            ));
        }
        if self.model.lift_heights
            && let Some((lift, landing)) = self.heights()?
        {
            options.push(DeviceOption::range("lift-height", (2, 26, 1), lift.into()));
            options.push(DeviceOption::range("landing-height", (1, 25, 1), landing.into()));
        }
        if let Some(answer) = self.ask(0x0B, 0x94, 3, &[WORKING])? {
            let degrees = if answer[1] == 0 {
                0
            } else {
                i8::from_be_bytes([answer[2]])
            };
            options.push(DeviceOption::range("rotation", (-44, 44, 1), degrees.into()));
        }
        if let Some(on) = self.ask(0x0B, 0x90, 2, &[WORKING])?
            && let Some(mode) = self.ask(0x0B, 0x91, 2, &[WORKING])?
        {
            let mode = if on[1] == 0 { 0 } else { i32::from(mode[1]) + 1 };
            let own = self.own_curve()?;
            let mut modes = vec![0, 1, 2, 3];
            if own.is_some() || !modes.contains(&mode) {
                modes.push(i32::from(OWN_CURVE) + 1);
            }
            options.push(DeviceOption::choice("dynamic-sensitivity", modes, mode));
            for (number, percent) in (1..).zip(own.iter().flat_map(|own| own.percents)) {
                options.push(DeviceOption::range(format!("{POINT}{number}"), GAIN, percent));
            }
        }
        Ok(())
    }

    fn dpi(&mut self) -> Result<Option<(u16, u16)>, Error> {
        if self.model.dpi_by_steps {
            let steps = self.steps()?;
            return Ok(steps.map(|steps| steps.values[steps.active]));
        }
        // Some keep nothing in the working memory until it is written.
        for place in [WORKING, KEPT] {
            let answer = self.ask(0x04, 0x85, 7, &[place])?;
            let dpi = answer.map(|answer| (word_at(&answer, 1), word_at(&answer, 3)));
            if let Some(dpi) = dpi.filter(|dpi| dpi.0 > 0 && dpi.1 > 0) {
                return Ok(Some(dpi));
            }
        }
        Ok(None)
    }

    fn set_dpi(&mut self, (x, y): (u16, u16)) -> Result<(), Error> {
        if self.model.dpi_by_steps {
            let mut steps = self.steps()?.ok_or(Error::Malformed("no DPI step"))?;
            let active = steps.active;
            steps.values[active] = (x, y);
            return self.set_steps(&steps);
        }
        let ([x1, x2], [y1, y2]) = (x.to_be_bytes(), y.to_be_bytes());
        self.tell(0x04, 0x05, 7, &[WORKING, x1, x2, y1, y2, 0, 0])
    }

    fn steps(&mut self) -> Result<Option<Steps>, Error> {
        let size = if self.model.dpi_by_steps {
            ALL_STEPS_SIZE
        } else {
            STEPS_SIZE
        };
        for place in [WORKING, KEPT] {
            let answer = self.ask(0x04, 0x86, size, &[place])?;
            if let Some(steps) = answer.as_ref().and_then(Steps::decode) {
                return Ok(Some(steps));
            }
        }
        Ok(None)
    }

    fn set_steps(&mut self, steps: &Steps) -> Result<(), Error> {
        let args = steps.encode();
        if self.model.dpi_by_steps {
            self.tell_exactly(0x04, 0x06, &args)
        } else {
            self.tell(0x04, 0x06, STEPS_SIZE, &args)
        }
    }

    /// The rates it has, and its own now, in Hz.
    fn rate(&mut self) -> Result<Option<(Vec<i32>, i32)>, Error> {
        let (rates, answer): (Vec<(i32, u8)>, _) = match self.model.rates {
            Rates::Legacy => {
                let answer = self.ask(0x00, 0x85, 1, &[])?;
                (LEGACY_RATES.to_vec(), answer.map(|answer| answer[0]))
            }
            Rates::Extended(max) => {
                let answer = self.ask(0x00, 0xC0, 2, &[])?;
                let rates = EXTENDED_RATES.iter().filter(|rate| rate.0 <= max.into());
                (rates.copied().collect(), answer.map(|answer| answer[1]))
            }
        };
        let now = rates.iter().find(|rate| Some(rate.1) == answer);
        Ok(now.map(|now| (rates.iter().map(|rate| rate.0).collect(), now.0)))
    }

    fn set_rate(&mut self, hertz: i32) -> Result<(), Error> {
        let code = |rates: &[(i32, u8)]| {
            let rate = rates.iter().find(|rate| rate.0 == hertz);
            rate.map(|rate| rate.1).ok_or(Error::Malformed("no such rate"))
        };
        match self.model.rates {
            Rates::Legacy => self.tell(0x00, 0x05, 1, &[code(&LEGACY_RATES)?]),
            // Told twice, as Razer's application does: once for now, once to be followed.
            Rates::Extended(_) => {
                let code = code(&EXTENDED_RATES)?;
                self.tell(0x00, 0x40, 2, &[0, code])?;
                self.tell(0x00, 0x40, 2, &[1, code])
            }
        }
    }

    /// How high it stops following when lifted, and how low it follows again.
    fn heights(&mut self) -> Result<Option<(u8, u8)>, Error> {
        let answer = self.ask(0x0B, 0x85, 5, &[WORKING, 4])?;
        Ok(answer.map(|answer| ((answer[3] + 1).clamp(2, 26), (answer[4] + 1).clamp(1, 25))))
    }

    /// 0: off; then the ready-made curves.
    fn set_dynamic_sensitivity(&mut self, mode: u8) -> Result<(), Error> {
        let Some(curve) = mode.checked_sub(1) else {
            return self.tell(0x0B, 0x10, 2, &[WORKING, 0]);
        };
        if curve == OWN_CURVE {
            let own = self.own_curve()?.ok_or(Error::Malformed("no curve"))?;
            if !own.stored {
                self.write_own_curve(&own)?;
            }
        } else {
            // Whether the device has them itself is not known: sent, they are the ones asked for.
            let gains = gains(curve).ok_or(Error::Malformed("no such curve"))?;
            self.write_curve(curve, &gains, &[])?;
        }
        self.tell(0x0B, 0x11, 2, &[WORKING, curve])?;
        self.tell(0x0B, 0x10, 2, &[WORKING, 1])
    }

    /// Only what differs from `known`, the gains the device has, when they are known.
    fn write_curve(&mut self, curve: u8, gains: &[f32], known: &[f32]) -> Result<(), Error> {
        for (part, gains) in (0..).zip(gains.chunks(SPEEDS_A_REQUEST)) {
            let first = part * SPEEDS_A_REQUEST;
            if known.get(first..first + gains.len()) == Some(gains) {
                continue;
            }
            let mut args = vec![WORKING, curve, SPEEDS as u8, first as u8, gains.len() as u8];
            args.extend(gains.iter().flat_map(|gain| gain.to_le_bytes()));
            self.tell(0x0B, 0x13, 0x25, &args)?;
        }
        Ok(())
    }

    /// The gains of the user's own curve at our five speeds.
    fn own_curve(&mut self) -> Result<Option<OwnCurve>, Error> {
        let mut percents = [0; POINTS.len()];
        for (percent, speed) in percents.iter_mut().zip(POINTS) {
            let index = usize::from(speed.max(1) - 1);
            let first = (index / SPEEDS_A_REQUEST * SPEEDS_A_REQUEST) as u8;
            let count = SPEEDS_A_REQUEST as u8;
            let asked = [WORKING, OWN_CURVE, SPEEDS as u8, first, count];
            let Some(answer) = self.ask(0x0B, 0x93, 0x25, &asked)? else {
                return Ok(None);
            };
            let at = 5 + index % SPEEDS_A_REQUEST * 4;
            let gain = f32::from_le_bytes([answer[at], answer[at + 1], answer[at + 2], answer[at + 3]]);
            // Not a number becomes 0.
            *percent = (gain * 100.0 / GAIN.2 as f32).round() as i32 * GAIN.2;
        }
        // Never written, or not by a program that knows how.
        let stored = percents.iter().all(|percent| (GAIN.0..=GAIN.1).contains(percent));
        Ok(Some(OwnCurve {
            percents: if stored { percents } else { [100, 110, 120, 135, 150] },
            stored,
        }))
    }

    fn write_own_curve(&mut self, own: &OwnCurve) -> Result<(), Error> {
        let gains = through(&own.points());
        let known = match self.own_curve()? {
            Some(before) if before.stored => through(&before.points()),
            _ => Vec::new(),
        };
        self.write_curve(OWN_CURVE, &gains, &known)
    }

    fn wheel_mode(&mut self) -> Result<Option<i32>, Error> {
        if !self.model.buttons.contains(&0x34) {
            return Ok(None);
        }
        let reading = if self.model.dpi_by_steps { 0xB0 } else { 0x94 };
        let answer = self.ask(0x02, reading, 2, &[WORKING])?;
        let mode = answer.and_then(|answer| WHEEL_MODES.iter().find(|mode| mode.1 == answer[1]));
        Ok(mode.map(|mode| mode.0))
    }

    /// Two keys that oppose each other: the last pressed lets the other go.
    fn read_pair(&mut self, options: &mut Vec<DeviceOption>) -> Result<(), Error> {
        let Some(layout) = self.model.layout else {
            return Ok(());
        };
        let Some(answer) = self.ask(0x02, 0xA1, 4, &[WORKING])? else {
            return Ok(());
        };
        let razer = |usage| layout.razer(super::keys::number_of(usage));
        let pairs = PAIRS
            .iter()
            .filter(|pair| razer(pair.1).is_some() && razer(pair.2).is_some());
        let mut values = vec![0];
        let mut now = 0;
        for &(value, one, other) in pairs {
            values.push(value);
            let keys = [Some(answer[2]), Some(answer[3])];
            if keys == [razer(one), razer(other)] || keys == [razer(other), razer(one)] {
                now = value;
            }
        }
        if answer[1] == 0 {
            now = 0;
        } else if now == 0 {
            // Another pair, chosen elsewhere.
            now = PAIRS.len() as i32 + 1;
            values.push(now);
        }
        options.push(DeviceOption::choice("last-key-wins", values, now));
        Ok(())
    }
}

/// How much further the pointer goes at each speed, from 1 to 250: straight lines between a few
/// points.
fn gains(curve: u8) -> Option<Vec<f32>> {
    const CLASSIC: &[(f32, f32)] = &[(0.0, 1.0), (20.0, 1.1), (40.0, 1.2), (70.0, 1.35), (100.0, 1.5)];
    const NATURAL: &[(f32, f32)] = &[(0.0, 1.0), (11.0, 1.45), (20.0, 1.5), (100.0, 1.5)];
    const JUMP: &[(f32, f32)] = &[(0.0, 1.0), (9.0, 1.0), (21.0, 1.5), (100.0, 1.5)];
    [CLASSIC, NATURAL, JUMP]
        .get(usize::from(curve))
        .map(|points| through(points))
}

fn through(points: &[(f32, f32)]) -> Vec<f32> {
    let gain = |speed: f32| {
        let after = points.iter().position(|point| point.0 >= speed);
        match after {
            None => points[points.len() - 1].1,
            Some(0) => points[0].1,
            Some(after) => {
                let (from, to) = (points[after - 1], points[after]);
                from.1 + (to.1 - from.1) * (speed - from.0) / (to.0 - from.0)
            }
        }
    };
    (1..=SPEEDS).map(|speed| gain(speed as f32)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_goes_through_its_points() {
        let classic = gains(0).unwrap();
        assert_eq!(classic.len(), 250);
        assert!((classic[19] - 1.1).abs() < 1e-6 && (classic[249] - 1.5).abs() < 1e-6);
        assert!(classic.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(gains(3).is_none());
    }
}
