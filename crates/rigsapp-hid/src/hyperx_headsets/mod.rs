//! The wireless HyperX headsets other than the Cloud Alpha Wireless ([`crate::hyperx`]).
//!
//! A command goes to the dongle in a report: a few fixed bytes, the command, its value
//! ([`models`]). The answer repeats the command. A setting that is not told is shown as on a new
//! headset until the user chooses.
//!
//! Never sent: pairing keys, firmware, equalizer (Rigsapp leaves it alone), and the questions that
//! change something by themselves.
//!
//! Written from the documentation of another project (HyperHeadset), without any of these headsets:
//! tried on [`SimulatedCloud`](crate::fake::SimulatedCloud) only.

mod discovery;
pub mod models;
#[cfg(test)]
mod tests;

use std::thread;
use std::time::{Duration, Instant};

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::hid_transport::HidTransport;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::transport::Transport;

pub use discovery::{CloudEndpoint, find_endpoints};
use models::{Battery, MINUTES, Model, Setting, Values};

const ANSWER: Duration = Duration::from_millis(500);
/// Some dongles lose what comes too fast.
const PAUSE: Duration = Duration::from_millis(20);
/// An empty cell and a full one, and what a cell that charges is above.
const CELL_MV: (u16, u16) = (3328, 3970);
const CHARGING_MV: u16 = 4116;

/// The dongle is there, but not its headset.
pub fn is_silence(error: &Error) -> bool {
    matches!(error, Error::Timeout { .. })
}

fn silence() -> Error {
    Error::Timeout {
        feature_index: 0,
        function: 0,
    }
}

impl Setting {
    /// How a value is sent; `None`: this setting does not take it.
    fn sent(&self, value: i32) -> Option<Vec<u8>> {
        match self.values {
            Values::Switch => matches!(value, 0 | 1).then(|| vec![value as u8]),
            Values::Range(min, max) => {
                let value = i8::try_from(value).ok()?;
                (min..=max).contains(&value).then(|| value.to_be_bytes().to_vec())
            }
            Values::Minutes => MINUTES.contains(&value).then(|| vec![value as u8]),
            Values::MinutesAsSeconds => MINUTES
                .contains(&value)
                .then(|| ((value * 60) as u16).to_be_bytes().to_vec()),
        }
    }

    fn told(&self, answer: &[u8]) -> Option<i32> {
        let first = *answer.first()?;
        match self.values {
            Values::Switch => matches!(first, 0 | 1).then_some(first.into()),
            Values::Range(min, max) => {
                let value = i8::from_be_bytes([first]);
                (min..=max).contains(&value).then_some(value.into())
            }
            Values::Minutes => Some(first.into()),
            Values::MinutesAsSeconds => Some(i32::from(u16::from_be_bytes([first, *answer.get(1)?])) / 60),
        }
    }

    fn option(&self, value: i32) -> DeviceOption {
        match self.values {
            Values::Switch => DeviceOption::switch(self.id, value != 0),
            Values::Range(min, max) => DeviceOption::range(self.id, (min.into(), max.into(), 1), value),
            Values::Minutes | Values::MinutesAsSeconds => {
                // Another program may have set another delay: it is shown as it is.
                let mut all = MINUTES.to_vec();
                if let Err(at) = all.binary_search(&value) {
                    all.insert(at, value);
                }
                DeviceOption::choice(self.id, all, value)
            }
        }
    }
}

impl Model {
    /// Whether Rigsapp may send this report: a documented question, or a setting of this model with
    /// a value it takes. Everything else is refused before anything is sent.
    fn takes(&self, report: &[u8]) -> bool {
        let dialect = &self.dialect;
        let asked = report.strip_prefix(dialect.ask).is_some_and(|rest| match rest {
            [command] => self.questions().any(|known| known == *command),
            _ => false,
        });
        let set = report.strip_prefix(dialect.set).and_then(<[u8]>::split_first);
        let set = set.is_some_and(|(command, values)| {
            let setting = self.settings.iter().find(|setting| setting.set == *command);
            setting.is_some_and(|setting| {
                let value = setting.told(values);
                value.and_then(|value| setting.sent(value)).as_deref() == Some(values)
            })
        });
        asked || set
    }

    fn questions(&self) -> impl Iterator<Item = u8> {
        let battery = match self.dialect.battery {
            Battery::Percent { command, charge, .. } => [Some(command), Some(charge)],
            Battery::Millivolts { command } => [Some(command), None],
        };
        let link = self.dialect.link.map(|(command, _)| command);
        let settings = self.settings.iter().filter_map(|setting| setting.ask);
        battery.into_iter().flatten().chain(link).chain(settings)
    }
}

impl CloudEndpoint {
    /// Finds the collection that answers. When none does, a silence tells the most: the headset is
    /// off.
    pub fn connect(&self) -> Result<Cloud<HidTransport>, Error> {
        let mut why = None;
        for writer in 0..self.paths.len() {
            let tried = self.open(writer).map_err(Error::from).and_then(|transport| {
                let mut cloud = Cloud::new(transport, self.model);
                cloud.battery().map(|_| cloud)
            });
            match tried {
                Ok(cloud) => return Ok(cloud),
                Err(error) if why.is_none() || is_silence(&error) => why = Some(error),
                Err(_) => {}
            }
        }
        Err(why.unwrap_or_else(silence))
    }
}

pub struct Cloud<T: Transport> {
    transport: T,
    model: &'static Model,
    /// Its commands are feature reports.
    by_feature: bool,
    pause: Duration,
}

impl<T: Transport> Cloud<T> {
    pub fn new(transport: T, model: &'static Model) -> Self {
        Self::with_pause(transport, model, PAUSE)
    }

    /// As [`Cloud::new`]; a simulated headset needs no time.
    pub fn with_pause(transport: T, model: &'static Model, pause: Duration) -> Self {
        Self {
            transport,
            model,
            by_feature: model.dialect.by_feature,
            pause,
        }
    }

    pub fn model(&self) -> &'static Model {
        self.model
    }

    fn send(&mut self, report: &[u8]) -> Result<(), Error> {
        if !self.model.takes(report) {
            return Err(Error::Refused(
                "this command is not one of those Rigsapp may send".to_owned(),
            ));
        }
        // The transport adds the zeros that this collection wants.
        if !self.by_feature {
            match self.transport.write(report) {
                Ok(()) => return Ok(()),
                // Some dongles only take feature reports: Windows' error text is translated, so
                // any failure tries them.
                Err(error) => self.transport.send_feature(report).map_err(|_| error)?,
            }
            self.by_feature = true;
            return Ok(());
        }
        Ok(self.transport.send_feature(report)?)
    }

    /// What follows the command in the answer.
    fn ask(&mut self, command: u8) -> Result<Vec<u8>, Error> {
        let dialect = &self.model.dialect;
        thread::sleep(self.pause);
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.send(&[dialect.ask, &[command]].concat())?;
        let end = Instant::now() + ANSWER;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let report = self.transport.read(left)?.ok_or_else(silence)?;
            let rest = if dialect.by_feature {
                // The answer's own bytes stand between the report ID and the command.
                report
                    .starts_with(dialect.answer)
                    .then(|| report.get(dialect.ask.len()..))
                    .flatten()
            } else {
                report.strip_prefix(dialect.answer)
            };
            if let Some(values) = rest.and_then(|rest| rest.strip_prefix(&[command])) {
                return Ok(values.to_vec());
            }
        }
    }

    /// An error that [`is_silence`] tells: the headset is off.
    pub fn battery(&mut self) -> Result<BatteryStatus, Error> {
        if let Some((command, on)) = self.model.dialect.link
            && self.ask(command)?.first() != Some(&on)
        {
            return Err(silence());
        }
        let short = || Error::Malformed("battery answer too short");
        let (percent, charging, raw) = match self.model.dialect.battery {
            Battery::Percent {
                command,
                at,
                has_state,
                charge,
            } => {
                let told = self.ask(command)?;
                let percent = *told.get(at).ok_or_else(short)?;
                let is_empty = has_state && told[..at].iter().all(|state| *state == 0);
                // No cell is ever told empty or overfull: nobody is there.
                if is_empty || !(1..=100).contains(&percent) {
                    return Err(silence());
                }
                let state = match self.ask(charge) {
                    Ok(told) => told.first().copied().ok_or_else(short)?,
                    Err(error) if is_silence(&error) => 0,
                    Err(error) => return Err(error),
                };
                let charging = match state {
                    0 => Charging::Discharging,
                    1 => Charging::Charging,
                    2 => Charging::Full,
                    3 => Charging::Error,
                    other => Charging::Unknown(other),
                };
                (BatteryLevel::Percent(percent), charging, told)
            }
            Battery::Millivolts { command } => {
                let told = self.ask(command)?;
                let &[high, low, ..] = told.as_slice() else {
                    return Err(short());
                };
                let millivolts = u16::from_be_bytes([high, low]);
                if millivolts == 0 {
                    return Err(silence());
                }
                if millivolts >= CHARGING_MV {
                    (BatteryLevel::Unknown, Charging::Charging, told)
                } else {
                    let (empty, full) = CELL_MV;
                    let above = u32::from(millivolts.clamp(empty, full) - empty);
                    let percent = (5 + above * 95 / u32::from(full - empty)) as u8;
                    let level = BatteryLevel::Estimated { millivolts, percent };
                    (level, Charging::Discharging, told)
                }
            }
        };
        let mut first = [0; 4];
        for (to, from) in first.iter_mut().zip(raw) {
            *to = from;
        }
        Ok(BatteryStatus {
            feature: 0,
            level: percent,
            charging,
            raw: first,
        })
    }

    /// Its settings, and the ids of those it did not tell: they are shown as on a new headset.
    pub fn read_options(&mut self) -> Result<(Vec<DeviceOption>, Vec<&'static str>), Error> {
        let mut untold = Vec::new();
        let mut options = Vec::new();
        for setting in self.model.settings {
            let value = self.told(setting)?;
            if value.is_none() {
                untold.push(setting.id);
            }
            options.push(setting.option(value.unwrap_or(setting.factory)));
        }
        Ok((options, untold))
    }

    /// One that is not answered takes nothing from the others.
    fn told(&mut self, setting: &Setting) -> Result<Option<i32>, Error> {
        let Some(command) = setting.ask else {
            return Ok(None);
        };
        match self.ask(command) {
            Ok(answer) => Ok(setting.told(&answer)),
            Err(error) if is_silence(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Returns the setting as the headset now tells it.
    pub fn set_option(&mut self, id: &str, value: OptionValue) -> Result<DeviceOption, Error> {
        let setting = self.model.settings.iter().find(|setting| setting.id == id);
        let setting = setting.ok_or_else(|| Error::Refused(format!("this headset has no \"{id}\"")))?;
        let number = value.number();
        let number = number.ok_or_else(|| Error::Refused(format!("\"{id}\" takes a number")))?;
        let values = setting
            .sent(number)
            .ok_or_else(|| Error::Refused(format!("{number} is not a value of \"{id}\"")))?;
        thread::sleep(self.pause);
        self.send(&[self.model.dialect.set, &[setting.set], &values].concat())?;
        let now = self.told(setting)?.unwrap_or(number);
        Ok(setting.option(now))
    }
}
