//! SteelSeries headsets: Arctis Nova and GameBuds.
//!
//! A command is a report on the vendor's collection of the headset or of its dongle: what is set,
//! then its value ([`models`]). Most say how they are set when they are asked; a setting that is not
//! told is shown as it is on a new headset, until the user chooses.
//!
//! Everything stays in the working memory: the command that keeps it for good (09) is never sent.
//! A headset turned off and on again is as its owner left it, and Rigsapp gives it what the user
//! chose. A change to one band of the equalizer sends all ten, and the volumes of a stream go
//! together: the others are those it told, or those the caller knows ([`Arctis::knows`]).
//!
//! Written from the documentation of other projects (HeadsetControl, Arctis Sound Manager, the
//! crates openseries-gg and arctis7-controls: facts only), without any of these headsets: tried on [`SimulatedArctis`](crate::fake::SimulatedArctis) only.

mod discovery;
mod equalizer;
pub mod models;
mod screen;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::thread;
use std::time::{Duration, Instant};

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::transport::Transport;

pub use discovery::{ArctisEndpoint, find_endpoints};
use equalizer::{BANDS, FREQUENCIES, Gains, Wire};
use models::{Form, Model, STATE, STREAMS, Setting, State, TAPS, Values};
pub use screen::{HEIGHT as SCREEN_HEIGHT, StationScreen, WIDTH as SCREEN_WIDTH, has_screen};

const ANSWER: Duration = Duration::from_millis(500);
/// Between the name of a curve and its bands, which are lost otherwise.
const AFTER_NAME: Duration = Duration::from_millis(600);
/// What fits in a report of 64 bytes: a longer command is a feature report.
const SHORT: usize = 64;
/// The start of the ids of its bands.
pub const EQUALIZER: &str = "equalizer-";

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

impl Model {
    /// Whether Rigsapp may send this: a documented question, or a setting of this model with a value
    /// it takes. Everything else is refused before anything is sent: keeping for good, firmware,
    /// pairing.
    fn takes(&self, packet: &[u8]) -> bool {
        let Some((&command, values)) = packet.split_first() else {
            return false;
        };
        let asks = values.is_empty() && self.asks.iter().any(|ask| ask.command == command)
            || self.state.questions().contains(&packet);
        let sets = |setting: &Setting| {
            let is_value = |code: &u8| setting.values.shown(*code).is_some();
            match (setting.form, values) {
                (Form::Plain, [code]) => is_value(code),
                (Form::Switched { then, .. }, [on @ (0 | 1), level, last @ ..]) => {
                    *level > 0 && is_value(level) && last == then && (*on == 1 || *level == 1)
                }
                (Form::Then(last), [code, rest @ ..]) => is_value(code) && rest == last,
                (Form::After(first), [head, code]) => *head == first && is_value(code),
                (Form::Apart { .. }, [on @ (0 | 1), 0, level]) => is_value(level) && (*on == 1) == (*level > 0),
                (Form::Seconds, [0, high, low]) => {
                    let seconds = u16::from_be_bytes([*high, *low]);
                    seconds % 60 == 0 && u8::try_from(seconds / 60).is_ok_and(|minutes| is_value(&minutes))
                }
                (Form::Stream(_), [first, second, rest @ ..]) => {
                    first == second && rest.len() == 2 && values.iter().all(is_value)
                }
                (Form::Tone(tones), values) => tones.iter().any(|tone| tone.bytes() == values),
                (Form::Tap(at), values) => values.len() == TAPS.len() && is_value(&values[at - TAPS.start]),
                _ => false,
            }
        };
        asks || self
            .settings
            .iter()
            .any(|setting| setting.command == command && sets(setting))
            || self.is_curve(packet)
    }

    /// One of the packets of a curve: read back, it is the same to the last byte.
    fn is_curve(&self, packet: &[u8]) -> bool {
        let Some(equalizer) = &self.equalizer else {
            return false;
        };
        let flat = equalizer.packets(&Gains::default());
        let Some(rank) = flat
            .iter()
            .position(|known| known[0] == packet[0] && known.len() == packet.len())
        else {
            return false;
        };
        let bands = match equalizer.wire {
            Wire::Gains { .. } | Wire::Slot { .. } => BANDS,
            Wire::Filters { .. } | Wire::Whole => 6 * BANDS,
        };
        let gains = packet
            .len()
            .checked_sub(bands)
            .and_then(|at| equalizer.read(&packet[at..]));
        flat[rank] == packet || gains.is_some_and(|gains| equalizer.packets(&gains)[rank] == packet)
    }
}

pub struct Arctis<T: Transport> {
    transport: T,
    model: &'static Model,
    pause: Duration,
    /// Its settings as far as they are known, for those that are sent together.
    known: HashMap<String, i32>,
}

/// What a headset answered, by question.
type Answers = Vec<(u8, Vec<u8>)>;

impl<T: Transport> Arctis<T> {
    pub fn new(transport: T, model: &'static Model) -> Self {
        Self::with_pause(transport, model, Duration::from_millis(model.pause_ms))
    }

    /// As [`Arctis::new`]; a simulated headset needs no time.
    pub fn with_pause(transport: T, model: &'static Model, pause: Duration) -> Self {
        Self {
            transport,
            model,
            pause,
            known: HashMap::new(),
        }
    }

    pub fn model(&self) -> &'static Model {
        self.model
    }

    /// The transport underneath, for the tests that look at what was sent.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    fn send(&mut self, packet: &[u8]) -> Result<(), Error> {
        if !self.model.takes(packet) {
            return Err(Error::Refused(format!(
                "command {:02X} is not one of those Rigsapp may send",
                packet.first().copied().unwrap_or(0)
            )));
        }
        // The transport adds the zeros that this collection wants.
        let report = [&[self.model.report_id], packet].concat();
        if self.model.by_feature || packet.len() > SHORT {
            self.transport.send_feature(&report)?;
        } else {
            self.transport.write(&report)?;
        }
        Ok(())
    }

    /// Without the report ID, when it answers `command`.
    fn answer<'a>(&self, report: &'a [u8], command: u8) -> Option<&'a [u8]> {
        let values = match self.model.report_id {
            0 => report,
            id => report.strip_prefix(&[id])?,
        };
        values.starts_with(&[command]).then_some(values)
    }

    fn ask(&mut self, command: u8, by_feature: bool) -> Result<Vec<u8>, Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.send(&[command])?;
        if by_feature {
            thread::sleep(self.pause);
            let report = self.transport.read_feature(self.model.report_id)?;
            return self.answer(&report, command).map(<[u8]>::to_vec).ok_or_else(silence);
        }
        let end = Instant::now() + ANSWER;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let report = self.transport.read(left)?.ok_or_else(silence)?;
            if let Some(answer) = self.answer(&report, command) {
                return Ok(answer.to_vec());
            }
        }
    }

    /// The answer to what a headset says about itself; one whose answers do not repeat the question
    /// sends nothing else.
    fn ask_state(&mut self) -> Result<Vec<u8>, Error> {
        let mut state = Vec::new();
        for question in self.model.state.questions() {
            if self.model.state.repeats() {
                state.extend(self.ask(question[0], false)?);
                continue;
            }
            while self.transport.read(Duration::ZERO)?.is_some() {}
            self.send(question)?;
            let answer = self.transport.read(ANSWER)?.ok_or_else(silence)?;
            // The two answers of a station, side by side.
            state.extend(&answer[..answer.len().min(16)]);
            thread::sleep(self.pause);
        }
        Ok(state)
    }

    /// `None`: it has none. An error that [`is_silence`] tells: the headset is off.
    pub fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if !self.model.has_battery() {
            return Ok(None);
        }
        let state = self.ask_state()?;
        self.status(&state).map(Some)
    }

    fn status(&self, state: &[u8]) -> Result<BatteryStatus, Error> {
        let at = |place: usize| state.get(place).copied().ok_or(Error::Malformed("state too short"));
        let (level, full, charging) = match self.model.state {
            State::Wired => return Err(Error::Malformed("no battery")),
            State::Dongle { battery, full } => {
                let charging = at(battery + 1)?;
                // Known but not connected, or nobody to say whether it charges.
                if matches!(at(1)?, 1 | 2) || charging == 0 {
                    return Err(silence());
                }
                (at(battery)?, full, charging == 1)
            }
            State::Station { full } => match at(14)? {
                1 => return Err(silence()),
                state => (at(5)?, full, state == 2),
            },
            State::Omni => {
                if at(13)? != 8 {
                    return Err(silence());
                }
                (at(5)?, 100, at(14)? == 2)
            }
            State::First => {
                if at(1)? == 1 {
                    return Err(silence());
                }
                (at(2)?, 100, false)
            }
            State::Seven => match at(1)? {
                0 => return Err(silence()),
                level => (level, 100, false),
            },
            State::Nine => {
                // A voltage: its low byte goes from 64 to 9A.
                if at(1)? != 1 {
                    return Err(silence());
                }
                (at(3)?.saturating_sub(0x64), 0x9A - 0x64, false)
            }
            State::Pro => {
                if at(0)? != 4 {
                    return Err(silence());
                }
                (at(16)?, 4, false)
            }
            State::Buds => {
                // Each one: 3 when it is out of its case and connected. The first to run out counts.
                let buds = [(at(3)?, at(5)?), (at(4)?, at(6)?)];
                let worn = buds.iter().filter(|(state, _)| *state == 3).map(|(_, level)| *level);
                (worn.min().ok_or_else(silence)?, 100, false)
            }
        };
        let percent = (u32::from(level.min(full)) * 100 / u32::from(full)) as u8;
        Ok(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            charging: match (charging, percent) {
                (true, 100) => Charging::Full,
                (true, _) => Charging::Charging,
                (false, _) => Charging::Discharging,
            },
            raw: [1, 2, 3, 4].map(|place| state.get(place).copied().unwrap_or(0)),
        })
    }

    /// Its settings, and the ids of those it did not tell: they are shown as on a new headset.
    pub fn read_options(&mut self) -> Result<(Vec<DeviceOption>, Vec<String>), Error> {
        let mut answers = Answers::new();
        if self.model.has_battery() {
            let state = self.ask_state()?;
            self.status(&state)?;
            answers.push((STATE, state));
        }
        for ask in self.model.asks {
            // One that is not answered, or not in this way, takes nothing from the others.
            match self.ask(ask.command, ask.by_feature) {
                Ok(answer) => answers.push((ask.command, answer)),
                Err(error) if is_silence(&error) || ask.by_feature => {}
                Err(error) => return Err(error),
            }
        }
        let mut untold = Vec::new();
        let mut options = Vec::new();
        for setting in self.model.settings {
            let value = told(setting, &answers);
            // The other gestures would be sent with it: they must be known.
            if value.is_none() && matches!(setting.form, Form::Tap(_)) {
                continue;
            }
            if value.is_none() {
                untold.push(setting.id.to_owned());
            }
            options.push(option(setting, value.unwrap_or(setting.factory)));
        }
        if let Some(equalizer) = &self.model.equalizer {
            let answer = |(command, at): (u8, usize)| {
                let (_, answer) = answers.iter().find(|(asked, _)| *asked == command)?;
                answer.get(at..)
            };
            let gains = match equalizer.wire {
                // Another curve may play than the user's own: flat, or one whose bands are not told.
                Wire::Slot { told, .. } if answer(told).is_some_and(|slot| slot[0] == 0) => Some(Gains::default()),
                Wire::Slot { told, .. } if answer(told).is_some_and(|slot| slot[0] != equalizer::OWN_SLOT) => None,
                _ => equalizer.told.and_then(answer).and_then(|bands| equalizer.read(bands)),
            };
            for (band, gain) in gains.unwrap_or_default().into_iter().enumerate() {
                let option = DeviceOption::range(
                    format!("{EQUALIZER}{band}"),
                    (-equalizer.limit, equalizer.limit, 1),
                    gain,
                );
                if gains.is_none() {
                    untold.push(option.id.clone());
                }
                options.push(option.with_detail(FREQUENCIES[band].into()));
            }
        }
        self.knows(&options);
        Ok((options, untold))
    }

    /// How it is set, as the caller knows it: what it does not tell, but was given.
    pub fn knows(&mut self, options: &[DeviceOption]) {
        self.known.extend(
            options
                .iter()
                .filter_map(|option| Some((option.id.clone(), option.value.number()?))),
        );
    }

    fn gains(&self) -> Gains {
        std::array::from_fn(|band| self.known.get(&format!("{EQUALIZER}{band}")).copied().unwrap_or(0))
    }

    /// Changes bands of the equalizer, all in one go: each `equalizer-` option with its gain.
    pub fn set_bands(&mut self, bands: &[(String, OptionValue)]) -> Result<Vec<DeviceOption>, Error> {
        let equalizer = self.model.equalizer.as_ref();
        let equalizer = equalizer.ok_or_else(|| Error::Refused("this headset has no equalizer".to_owned()))?;
        let mut gains = self.gains();
        let mut changed = Vec::new();
        for (id, value) in bands {
            let band = id.strip_prefix(EQUALIZER).and_then(|band| band.parse::<usize>().ok());
            let (Some(band), Some(gain)) = (band.filter(|band| *band < BANDS), value.number()) else {
                return Err(Error::Refused(format!("this headset has no \"{id}\"")));
            };
            gains[band] = gain;
            let limits = (-equalizer.limit, equalizer.limit, 1);
            changed.push(DeviceOption::range(id.clone(), limits, gain).with_detail(FREQUENCIES[band].into()));
        }
        if !equalizer.accepts(&gains) {
            return Err(Error::Refused(format!("the equalizer goes to {} dB", equalizer.limit)));
        }
        let packets = equalizer.packets(&gains);
        for (sent, packet) in packets.iter().enumerate() {
            self.send(packet)?;
            let named = sent == 0 && matches!(equalizer.wire, Wire::Filters { .. });
            thread::sleep(if named && !self.pause.is_zero() {
                AFTER_NAME
            } else {
                self.pause
            });
        }
        self.knows(&changed);
        Ok(changed)
    }

    pub fn set_option(&mut self, id: &str, value: OptionValue) -> Result<DeviceOption, Error> {
        if id.starts_with(EQUALIZER) {
            let changed = self.set_bands(&[(id.to_owned(), value)])?.pop();
            return changed.ok_or(Error::Malformed("no band changed"));
        }
        let setting = self.model.settings.iter().find(|setting| setting.id == id);
        let setting = setting.ok_or_else(|| Error::Refused(format!("this headset has no \"{id}\"")))?;
        let OptionValue::Number(number) = value else {
            return Err(Error::Refused(format!("\"{id}\" takes a number")));
        };
        let code = setting.values.sent(number);
        let code = code.ok_or_else(|| Error::Refused(format!("{number} is not a value of \"{id}\"")))?;
        let mut packet = vec![setting.command];
        match setting.form {
            Form::Plain => packet.push(code),
            Form::Switched { then, .. } => {
                packet.extend([u8::from(code > 0), code.max(1)]);
                packet.extend(then);
            }
            Form::Then(last) => {
                packet.push(code);
                packet.extend(last);
            }
            Form::After(first) => packet.extend([first, code]),
            Form::Apart { .. } => packet.extend([u8::from(code > 0), 0, code]),
            Form::Seconds => {
                packet.push(0);
                packet.extend((u16::from(code) * 60).to_be_bytes());
            }
            Form::Stream(rank) => {
                let mut volumes = STREAMS.map(|id| {
                    let known = self.known.get(id).copied();
                    known.and_then(|volume| u8::try_from(volume).ok()).unwrap_or(100)
                });
                volumes[rank] = code;
                packet.push(volumes[0]);
                packet.extend(volumes);
            }
            Form::Tone(tones) => {
                let tone = tones.get(usize::from(code)).ok_or(Error::Malformed("unknown curve"))?;
                packet.extend(tone.bytes());
            }
            Form::Tap(at) => {
                let state = self.ask(STATE, false)?;
                let mut taps = taps(&state).ok_or_else(silence)?.to_vec();
                // With the dongle and with Bluetooth alike, as SteelSeries' own program does.
                taps[at - TAPS.start..][..2].fill(code);
                packet.extend(taps);
            }
        }
        self.send(&packet)?;
        thread::sleep(self.pause);
        self.known.insert(id.to_owned(), number);
        Ok(option(setting, number))
    }
}

/// The gestures, unless the earbuds that have them are away: then they are all empty.
fn taps(state: &[u8]) -> Option<&[u8]> {
    state.get(TAPS).filter(|taps| taps[..6].iter().any(|job| *job != 0))
}

fn told(setting: &Setting, answers: &Answers) -> Option<i32> {
    let (command, at) = setting.told?;
    let (_, answer) = answers.iter().find(|(asked, _)| *asked == command)?;
    match setting.form {
        Form::Switched { on, .. } | Form::Apart { on } if *answer.get(on)? == 0 => return Some(0),
        Form::Tap(_) => {
            taps(answer)?;
        }
        _ => {}
    }
    setting.values.shown(*answer.get(at)?)
}

fn option(setting: &Setting, value: i32) -> DeviceOption {
    match setting.values {
        Values::Switch { .. } => DeviceOption::switch(setting.id, value != 0),
        Values::Range(min, max) => DeviceOption::range(setting.id, (min.into(), max.into(), 1), value),
        Values::Steps(codes) => DeviceOption::range(setting.id, (0, codes.len() as i32 - 1, 1), value),
        Values::Choice(all) => {
            let shown: Vec<i32> = all.iter().map(|(shown, _)| *shown).collect();
            DeviceOption::choice(setting.id, shown, value)
        }
    }
}
