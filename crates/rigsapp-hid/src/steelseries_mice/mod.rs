//! SteelSeries mice: Rival, Aerox, Prime and Sensei Pro, of the last generations.
//!
//! A command is an output report of 64 bytes on the vendor's collection: what is set, then its
//! values. The receiver of most wireless mice wants one bit more in the first byte ([`RADIO`]), and
//! answers each command.
//!
//! **These mice do not say how they are set.** What is shown is what a new mouse does, changed by
//! what the user chose ([`settings`], [`buttons`]), and only what the user touched is ever sent.
//! Everything stays in the working memory: the command that keeps it for good is never sent, so a
//! mouse turned off and on again is as its owner left it, and Rigsapp gives it what the user chose.
//!
//! Written from the documentation of other projects (rivalcfg, OpenMouse, OpenRGB), without any
//! of these mice: tried on [`SimulatedRival`](crate::fake::SimulatedRival) only.

pub mod buttons;
mod discovery;
mod lights;
pub mod models;
mod settings;
#[cfg(test)]
mod tests;

use std::thread;
use std::time::{Duration, Instant};

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

pub use discovery::{RivalEndpoint, find_endpoints, unknown};
use models::{Battery, DpiLayout, Link, Model, Rate, Sensor, Sleep};
pub use settings::is_dpi;

pub const VENDOR_ID: u16 = 0x1038;

/// A report, with the report ID (0) in front.
pub(crate) const REPORT_LEN: usize = 65;
/// Added to the first byte of a command that goes by radio.
pub(crate) const RADIO: u8 = 0x40;
pub(crate) const ASK_BATTERY: u8 = 0x92;
pub(crate) const ASK_OLD_BATTERY: [u8; 2] = [0xAA, 0x01];
/// The DPI steps of a Rival Pro, as it keeps them.
pub(crate) const ASK_STEPS: u8 = 0xB4;
const SLEEP: u8 = 0x29;
const BRIGHTNESS: u8 = 0x23;
const WIDE_BRIGHTNESS: u8 = 0x5F;
const REACTIVE: u8 = 0x26;

/// Between two commands.
const PAUSE: Duration = Duration::from_millis(50);
const ANSWER: Duration = Duration::from_millis(500);

/// The receiver is there, but not its mouse.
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
    pub fn has_battery(&self) -> bool {
        self.battery != Battery::None
    }

    /// Whether Rigsapp may send this command, as it is without [`RADIO`]: a setting of this model,
    /// or a question. Everything else is refused before anything is sent: keeping for good (09, 11,
    /// 59), what it does when it is plugged in (27), firmware, resets, pairing.
    fn takes(&self, packet: &[u8]) -> bool {
        let starts = |command: &[u8]| packet.starts_with(command);
        let rate = match self.rate {
            Rate::One { command, .. } | Rate::Two { command, .. } => command,
        };
        let asks = match self.battery {
            Battery::None => false,
            Battery::Steps | Battery::StateAndPercent => packet == [ASK_BATTERY],
            Battery::Percent => packet == ASK_OLD_BATTERY,
        } || (self.tells_steps() && packet == [ASK_STEPS]);
        asks || starts(self.dpi.command)
            || starts(rate)
            || self.buttons.as_ref().is_some_and(|buttons| starts(buttons.command))
            || self.lights.as_ref().is_some_and(|leds| {
                leds.breath.is_some_and(|breath| starts(breath.command))
                    || leds.paint.command().is_some_and(starts)
                    || leds.paint.together() == packet.first().copied()
                    || leds.rainbow.is_some_and(|rainbow| starts(rainbow.command()))
                    || (leds.reactive && starts(&[REACTIVE]))
            })
            || match self.brightness {
                models::Brightness::None => false,
                models::Brightness::Wide => starts(&[WIDE_BRIGHTNESS]),
                models::Brightness::Four(commands) => commands.iter().any(|command| starts(command)),
                _ => starts(&[BRIGHTNESS]),
            }
            || self.plain_effect.is_some_and(starts)
            || match self.sleep {
                Sleep::None => false,
                Sleep::Milliseconds => starts(&[SLEEP]),
                Sleep::Seconds(command) => starts(command),
            }
    }

    /// Its DPI steps can be read: how high it is lifted is with them, and must stay as it is.
    fn tells_steps(&self) -> bool {
        self.dpi.layout == DpiLayout::Full(2)
    }
}

/// The DPI steps a mouse said it has: sideways, and what goes with each.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Told {
    count: usize,
    chosen: usize,
    /// Of the five places: both ways, then the lifting bytes.
    steps: Vec<(u16, u16, [u8; 2])>,
}

pub struct Mouse<T: Transport> {
    transport: T,
    model: &'static Model,
    link: Link,
    pause: Duration,
    told: Option<Told>,
}

impl<T: Transport> Mouse<T> {
    /// An error that [`is_silence`] tells: its receiver is there, not the mouse.
    pub fn connect(transport: T, model: &'static Model, link: Link) -> Result<Self, Error> {
        Self::with_pause(transport, model, link, PAUSE)
    }

    /// As [`Mouse::connect`]; a simulated mouse needs no time.
    pub fn with_pause(transport: T, model: &'static Model, link: Link, pause: Duration) -> Result<Self, Error> {
        let mut mouse = Self {
            transport,
            model,
            link,
            pause,
            told: None,
        };
        // The answer of the mouse itself: a receiver without it says nothing, or nonsense.
        if matches!(link, Link::Receiver | Link::Plain) && model.battery != Battery::None {
            mouse.battery()?;
        }
        if model.tells_steps() {
            mouse.told = mouse.ask_steps()?;
        }
        Ok(mouse)
    }

    pub fn model(&self) -> &'static Model {
        self.model
    }

    /// The transport underneath, for the tests that look at what was sent.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    fn check(&self, packet: &[u8]) -> Result<(), Error> {
        if self.model.takes(packet) {
            return Ok(());
        }
        Err(Error::Refused(format!(
            "command {:02X} is not one of those Rigsapp may send",
            packet.first().copied().unwrap_or(0)
        )))
    }

    /// As [`Mouse::tell`], as a feature report: how the older mice take what is long.
    fn tell_feature(&mut self, packet: &[u8]) -> Result<(), Error> {
        self.check(packet)?;
        self.transport.send_feature(&[&[0], packet].concat())?;
        thread::sleep(self.pause);
        Ok(())
    }

    fn send(&mut self, packet: &[u8]) -> Result<(), Error> {
        self.check(packet)?;
        if packet.len() >= REPORT_LEN {
            return Err(Error::Refused("this command is too long for the mouse".to_owned()));
        }
        let mut report = [0; REPORT_LEN];
        report[1..=packet.len()].copy_from_slice(packet);
        if self.link == Link::Receiver {
            report[1] |= RADIO;
        }
        self.transport.write(&report)?;
        Ok(())
    }

    /// Sends a command that sets something, and leaves the mouse the time to do it.
    fn tell(&mut self, packet: &[u8]) -> Result<(), Error> {
        self.send(packet)?;
        if self.link == Link::Receiver {
            // It answers when the mouse has it, which says nothing more.
            self.transport.read(self.pause)?;
        }
        thread::sleep(self.pause);
        Ok(())
    }

    /// Sends a question, and returns the first report that `reads` understands.
    fn ask<A>(&mut self, packet: &[u8], reads: impl Fn(&[u8]) -> Option<A>) -> Result<A, Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.send(packet)?;
        let end = Instant::now() + ANSWER;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.transport.read(left)? {
                Some(report) => {
                    if let Some(answer) = reads(&report) {
                        return Ok(answer);
                    }
                }
                None => return Err(silence()),
            }
        }
    }

    /// `None`: it has none.
    pub fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        // By radio, the answer may start with the command as it was sent.
        let is_answer = |report: &[u8]| report.first().is_some_and(|first| first & !RADIO == ASK_BATTERY);
        let status = |percent: u8, charging, report: &[u8]| {
            let mut raw = [0; 4];
            for (to, from) in raw.iter_mut().zip(report) {
                *to = *from;
            }
            BatteryStatus {
                feature: 0,
                level: BatteryLevel::Percent(percent),
                charging: match (charging, percent) {
                    (Some(true), 100) => Charging::Full,
                    (Some(true), _) => Charging::Charging,
                    (Some(false), _) => Charging::Discharging,
                    (None, _) => Charging::Unknown(raw[1]),
                },
                raw,
            }
        };
        let read = match self.model.battery {
            Battery::None => return Ok(None),
            Battery::Steps => self.ask(&[ASK_BATTERY], |report| {
                let level = *report.get(1).filter(|_| is_answer(report))?;
                let step = level & 0x7F;
                // Out of these, the receiver does not hear its mouse.
                Some(
                    (1..=21)
                        .contains(&step)
                        .then(|| status((step - 1) * 5, Some(level & 0x80 != 0), report)),
                )
            })?,
            Battery::StateAndPercent => self.ask(&[ASK_BATTERY], |report| {
                // What its state means is not documented; it may come after the command.
                let values = if is_answer(report) { report.get(1..)? } else { report };
                let percent = *values.get(1)?;
                Some((percent <= 100).then(|| status(percent, None, values)))
            })?,
            Battery::Percent => self.ask(&ASK_OLD_BATTERY, |report| {
                let values = report.strip_prefix(&[ASK_OLD_BATTERY[0]]).unwrap_or(report);
                let (percent, charging) = (*values.first()?, *values.get(2)?);
                Some((percent <= 100).then(|| status(percent, Some(charging != 0), values)))
            })?,
        };
        read.map(Some).ok_or_else(silence)
    }

    /// The steps of a Rival Pro. `None`: it did not answer, or not in the way that is documented.
    fn ask_steps(&mut self) -> Result<Option<Told>, Error> {
        let Sensor::Raw(least, most) = self.model.dpi.sensor else {
            return Ok(None);
        };
        let read = |report: &[u8]| {
            let values = report.strip_prefix(&[ASK_STEPS])?;
            // Perhaps with a state before.
            (0..=1).find_map(|skip| told(values.get(skip..)?, (least, most)))
        };
        match self.ask(&[ASK_STEPS], read) {
            Ok(told) => Ok(Some(told)),
            Err(error) if is_silence(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn told(values: &[u8], (least, most): (i32, i32)) -> Option<Told> {
    let (count, chosen) = (usize::from(*values.first()?), usize::from(*values.get(1)?));
    let steps: Vec<_> = values
        .get(2..32)?
        .chunks_exact(6)
        .map(|step| {
            let word = |at: usize| u16::from_le_bytes([step[at], step[at + 1]]);
            (word(0), word(2), [step[4], step[5]])
        })
        .collect();
    let is_dpi = |dpi: u16| (least..=most).contains(&i32::from(dpi));
    let makes_sense = (1..=5).contains(&count)
        && chosen < count
        && steps[..count].iter().all(|step| is_dpi(step.0) && is_dpi(step.1));
    makes_sense.then_some(Told { count, chosen, steps })
}
