//! Razer mice and keyboards, and one of its headsets ([`headset`], another protocol).
//!
//! A request is a feature report of 90 bytes; the device answers in the same one, read back a
//! little later:
//!
//! ```text
//! status id 0 0 0 size class command | 80 bytes of arguments | checksum 0
//! ```
//!
//! `id` must be the one the model expects, otherwise it says nothing. A command whose bit 7 is
//! set reads. A device tells neither its features nor their limits, but refuses what it does not
//! know: Rigsapp asks for each setting, and shows those that are answered. What cannot be asked
//! (the highest DPI, where the lights are) comes from [`models`].
//!
//! Most writes start with where they go: 0 is the working memory, gone when the device is turned
//! off, the other numbers its permanent one. Rigsapp only writes to 0, and [`access`] refuses the
//! rest before anything is sent, as it does firmware, resets and the mode that hands the keys to a
//! program. A few settings have no such number (report rate, sleep, how high it is lifted): the
//! device keeps those as it sees fit.
//!
//! Written from the documentation of other projects (OpenRazer, OpenMouse, OpenRGB, EasyRazer),
//! without any of these devices: tried on [`SimulatedRazer`](crate::fake::SimulatedRazer) only.
//! Most models answer on their mouse or keyboard collection: [`discovery`] says how it is opened
//! without seeing what is clicked or typed.

pub mod buttons;
mod discovery;
pub mod headset;
pub mod keys;
mod lights;
pub mod models;
mod options;

use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::exclusive::Exclusive;
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

pub use buttons::{Remap, Special};
pub use discovery::{Kind, RazerEndpoint, find_endpoints, out_of_reach};
pub use keys::KeyDepth;
use models::Model;

pub const VENDOR_ID: u16 = 0x1532;

/// A report, without the report ID (0) in front.
pub(crate) const REPORT_LEN: usize = 90;
pub(crate) const ARGS_LEN: usize = 80;
const ARGS: usize = 8;
const CHECKSUM: usize = 88;

pub(crate) const STATUS_NEW: u8 = 0;
pub(crate) const STATUS_BUSY: u8 = 1;
pub(crate) const STATUS_OK: u8 = 2;
pub(crate) const STATUS_FAILED: u8 = 3;
/// The receiver does not hear the device.
pub(crate) const STATUS_SILENT: u8 = 4;
pub(crate) const STATUS_UNSUPPORTED: u8 = 5;

/// Bit 7 of a command: it reads.
#[cfg_attr(not(any(test, feature = "fake")), allow(dead_code))]
pub(crate) const READ: u8 = 0x80;
/// The working memory: the only place Rigsapp writes to.
const WORKING: u8 = 0;
/// The first profile of the permanent one: what a device does by itself. Only read.
const KEPT: u8 = 1;

/// The transaction ids models use, the most common first.
const TRANSACTIONS: [u8; 4] = [0x1F, 0x3F, 0x9F, 0xFF];

/// Between a request and its answer: by radio it takes longer.
const WIRED_WAIT: Duration = Duration::from_millis(5);
const RADIO_WAIT: Duration = Duration::from_millis(35);
/// How often an answer that is not there yet is read again.
const PATIENCE: u32 = 12;

/// Two programs that ask at once would read each other's answers.
static EXCHANGE: Mutex<()> = Mutex::new(());
const EXCHANGE_NAME: &str = r"Local\Rigsapp.RazerExchange";
const EXCHANGE_WAIT: Duration = Duration::from_secs(3);

/// What a request does to the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    /// Until it is turned off.
    Volatile,
    /// A setting without a place of its own: the device may keep it.
    Setting,
}

/// Which requests Rigsapp may send; `None`: refused.
fn access(class: u8, command: u8, args: &[u8]) -> Option<Access> {
    let working = |place: usize| args.get(place) == Some(&WORKING);
    match (class, command) {
        (0x00, 0x81 | 0x82 | 0x85 | 0xC0)
        | (0x02, 0x8C | 0x8D | 0x94 | 0x96 | 0x97 | 0x99 | 0x9A | 0xA0..=0xA3 | 0xB0)
        | (0x03, 0x80)
        | (0x04, 0x85 | 0x86)
        | (0x07, 0x80 | 0x81 | 0x83 | 0x84)
        | (0x0B, 0x85 | 0x90 | 0x91 | 0x93 | 0x94)
        | (0x0F, 0x82 | 0x84) => Some(Access::Read),
        // Buttons, keys, wheel, analog keys, DPI, sensor, lights.
        (0x02, 0x0C | 0x0D | 0x14 | 0x16 | 0x17 | 0x20..=0x23 | 0x30)
        | (0x03, 0x00)
        | (0x04, 0x05 | 0x06)
        | (0x0B, 0x10 | 0x11 | 0x13 | 0x14)
        | (0x0F, 0x02..=0x04)
            if working(0) =>
        {
            Some(Access::Volatile)
        }
        // The format of the values, then the place.
        (0x02, 0x19 | 0x1A) if working(0) && working(1) => Some(Access::Volatile),
        // Report rate, low battery, sleep; how high the mouse is lifted (0, then "sensor").
        (0x00, 0x05 | 0x40) | (0x07, 0x01 | 0x03) => Some(Access::Setting),
        (0x0B, 0x05 | 0x0B) if args.starts_with(&[0, 4]) => Some(Access::Setting),
        _ => None,
    }
}

/// The receiver is there, but not its device; or nothing answers at all.
pub fn is_silence(error: &Error) -> bool {
    matches!(error, Error::Timeout { .. })
}

/// The arguments of an answer.
type Answer = [u8; ARGS_LEN];

/// A mouse, a keyboard or a keypad.
pub struct Razer<T: Transport> {
    transport: T,
    model: &'static Model,
    transaction: u8,
    wait: Duration,
}

impl<T: Transport> Razer<T> {
    /// Finds the transaction id the device answers to. An error that [`is_silence`] tells: its
    /// receiver is there, not the device.
    pub fn connect(transport: T, model: &'static Model) -> Result<Self, Error> {
        let wait = if model.is_receiver { RADIO_WAIT } else { WIRED_WAIT };
        Self::with_wait(transport, model, wait)
    }

    /// As [`Razer::connect`]; a simulated device needs no time.
    pub fn with_wait(transport: T, model: &'static Model, wait: Duration) -> Result<Self, Error> {
        let mut device = Self {
            transport,
            model,
            transaction: model.transaction,
            wait,
        };
        let mut result = device.ask(0x00, 0x81, 2, &[]);
        for transaction in TRANSACTIONS {
            if result.is_ok() {
                break;
            }
            if transaction != model.transaction {
                device.transaction = transaction;
                result = device.ask(0x00, 0x81, 2, &[]);
            }
        }
        result.map(|_| device)
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn model(&self) -> &'static Model {
        self.model
    }

    pub fn firmware(&mut self) -> Result<Option<(u8, u8)>, Error> {
        let answer = self.ask(0x00, 0x81, 2, &[])?;
        Ok(answer.map(|answer| (answer[0], answer[1])))
    }

    /// Its serial number: only to tell two devices apart, never shown.
    pub fn serial(&mut self) -> Result<Option<String>, Error> {
        let Some(answer) = self.ask(0x00, 0x82, 0x16, &[])? else {
            return Ok(None);
        };
        let serial = String::from_utf8_lossy(&answer[..0x16]).into_owned();
        let serial = serial.trim_matches(|c: char| c == '\0' || c.is_whitespace());
        Ok((!serial.is_empty()).then(|| serial.to_owned()))
    }

    /// `None`: it has none.
    pub fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if !self.model.has_battery {
            return Ok(None);
        }
        let Some(level) = self.ask(0x07, 0x80, 2, &[])? else {
            return Ok(None);
        };
        let charging = self.ask(0x07, 0x84, 2, &[])?.map_or(0, |answer| answer[1]);
        let percent = u8::try_from((u16::from(level[1]) * 100 + 127) / 255).unwrap_or(100);
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            charging: match charging {
                0 => Charging::Discharging,
                _ if percent == 100 => Charging::Full,
                _ => Charging::Charging,
            },
            raw: [level[0], level[1], charging, 0],
        }))
    }

    /// Changes something, or says that the device did not take it.
    fn tell(&mut self, class: u8, command: u8, size: u8, args: &[u8]) -> Result<(), Error> {
        match self.ask(class, command, size, args)? {
            Some(_) => Ok(()),
            None => Err(Error::Refused("the device does not take this setting".to_owned())),
        }
    }

    /// As [`Self::tell`], for a list: its size says where it ends.
    fn tell_exactly(&mut self, class: u8, command: u8, args: &[u8]) -> Result<(), Error> {
        let size = u8::try_from(args.len()).map_err(|_| Error::NoUsableReport { params_len: args.len() })?;
        self.tell(class, command, size, args)
    }

    /// Asks, and returns what is answered; `None`: the device does not know this command, or
    /// refuses it as it is.
    fn ask(&mut self, class: u8, command: u8, size: u8, args: &[u8]) -> Result<Option<Answer>, Error> {
        if access(class, command, args).is_none() {
            return Err(Error::Blocked {
                feature_id: class.into(),
                function: command,
            });
        }
        let request = encode(self.transaction, class, command, size, args)?;
        let _turn = Exclusive::take(&EXCHANGE, EXCHANGE_NAME, EXCHANGE_WAIT)
            .map_err(|error| Error::Refused(format!("the Razer device is busy: {error}")))?;
        self.transport.send_feature(&request)?;
        for attempt in 1..=PATIENCE {
            thread::sleep(self.wait * attempt.min(4));
            let answer = self.transport.read_feature(0)?;
            let Some(found) = Reply::decode(&answer)? else {
                continue;
            };
            // Another program's, or an older one: ours may come.
            if (found.class, found.command) != (class, command) {
                continue;
            }
            return match found.status {
                STATUS_OK => Ok(Some(found.args)),
                STATUS_FAILED | STATUS_UNSUPPORTED => Ok(None),
                STATUS_SILENT => Err(silent(class, command)),
                STATUS_NEW | STATUS_BUSY => continue,
                _ => Err(Error::Malformed("an unknown status")),
            };
        }
        Err(silent(class, command))
    }
}

fn silent(class: u8, command: u8) -> Error {
    Error::Timeout {
        feature_index: class,
        function: command,
    }
}

fn checksum(report: &[u8]) -> u8 {
    report[2..CHECKSUM].iter().fold(0, |sum, byte| sum ^ byte)
}

/// The report ID, then the report.
fn encode(transaction: u8, class: u8, command: u8, size: u8, args: &[u8]) -> Result<[u8; REPORT_LEN + 1], Error> {
    let mut request = [0; REPORT_LEN + 1];
    let report = &mut request[1..];
    report[1] = transaction;
    (report[5], report[6], report[7]) = (size, class, command);
    report
        .get_mut(ARGS..ARGS + args.len())
        .filter(|_| args.len() <= ARGS_LEN)
        .ok_or(Error::NoUsableReport { params_len: args.len() })?
        .copy_from_slice(args);
    report[CHECKSUM] = checksum(report);
    Ok(request)
}

struct Reply {
    status: u8,
    class: u8,
    command: u8,
    args: Answer,
}

impl Reply {
    /// `None`: nothing written yet.
    fn decode(report: &[u8]) -> Result<Option<Self>, Error> {
        let Some(report) = report.get(..REPORT_LEN) else {
            return Err(Error::Malformed("a report cut short"));
        };
        if report.iter().all(|&byte| byte == 0) {
            return Ok(None);
        }
        if report[0] == STATUS_OK && report[CHECKSUM] != checksum(report) {
            return Err(Error::Malformed("a wrong checksum"));
        }
        Ok(Some(Self {
            status: report[0],
            class: report[6],
            command: report[7],
            args: report[ARGS..ARGS + ARGS_LEN]
                .try_into()
                .map_err(|_| Error::Malformed("a report cut short"))?,
        }))
    }
}

/// A 16-bit number of an answer.
fn word_at(answer: &Answer, at: usize) -> u16 {
    u16::from_be_bytes([answer[at], answer[at + 1]])
}

#[cfg(test)]
mod tests;
