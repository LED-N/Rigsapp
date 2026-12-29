//! Recent Corsair mice, keyboards and headsets, and their receivers: the protocol iCUE calls
//! Bragi. (Its older keyboards speak another one, [`corsair_nxp`](crate::corsair_nxp); its older
//! mice, pads and headsets too, but are led the same way: `before.rs`.)
//!
//! A request is an output report; the answer starts with the same command byte:
//!
//! ```text
//! older     00 | 08+n command…             answer  .. command status data…
//! newer     00 | n 01 01 command…          answer  .. .. .. command status data…
//! headsets  02 | 08+n command…             answer  .. | .. command status data…
//! ```
//!
//! `n` is 0 for what is plugged in, and a place behind a receiver. The commands: `01 pp 00 v…`
//! sets the property `pp`, `02 pp` asks for it, `0D h rr` opens the resource `rr` (colours, what
//! the buttons do…), `06 h length…` and `07 h …` write to it, `08 h` reads it, `05 01 h` closes it.
//!
//! What a device does by itself is stored in it, and Rigsapp never writes there: [`allowed`]
//! refuses the resources that hold it, firmware and resets. Instead the device is put in its
//! software mode, where it does what the program says (colours, which buttons it only tells) as
//! long as that one calls it now and then, and goes back to its own ways afterwards.
//!
//! Only vendor-defined collections are opened. Written from the documentation of another project
//! (OpenLinkHub), without any of these devices: tried on
//! [`SimulatedBragi`](crate::fake::SimulatedBragi) only.

mod before;
mod discovery;
mod events;
pub mod keys;
pub mod lights;
pub mod models;
mod options;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::exclusive::Exclusive;
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

pub use discovery::{BragiEndpoint, find_endpoints, unknown};
pub use events::Heard;
pub use keys::KeyDepth;
use models::Model;
pub use options::{BRIGHTNESS, DISABLE_WINDOWS, DPI, DPI_STEPS, dpi_step, is_kept_by_rigsapp};

pub const VENDOR_ID: u16 = 0x1B1C;

/// How long an answer may take: by radio, longer than by cable.
const WAIT: Duration = Duration::from_millis(500);
/// A report's length when the collection does not say it.
const DEFAULT_LEN: usize = 65;

/// Two programs that ask at once would read each other's answers.
static EXCHANGE: Mutex<()> = Mutex::new(());
const EXCHANGE_NAME: &str = r"Local\Rigsapp.CorsairExchange";
const EXCHANGE_WAIT: Duration = Duration::from_secs(3);

const SET: u8 = 0x01;
const GET: u8 = 0x02;
const CLOSE: u8 = 0x05;
const WRITE: u8 = 0x06;
const WRITE_MORE: u8 = 0x07;
const READ: u8 = 0x08;
const DESCRIBE: u8 = 0x09;
const OPEN: u8 = 0x0D;
const HELLO: u8 = 0x12;
const LOGIN: u8 = 0x1B;

/// The properties.
pub(crate) mod property {
    pub const RATE: u8 = 0x01;
    pub const BRIGHTNESS: u8 = 0x02;
    pub const MODE: u8 = 0x03;
    pub const LIFT_OFF: u8 = 0x06;
    pub const ANGLE_SNAPPING: u8 = 0x07;
    pub const SLEEP: u8 = 0x0D;
    pub const SLEEP_AFTER: u8 = 0x0E;
    /// Set with the one before on a mouse.
    pub const SLEEP_TOO: u8 = 0x37;
    pub const BATTERY: u8 = 0x0F;
    pub const CHARGE: u8 = 0x10;
    pub const FIRMWARE: u8 = 0x13;
    pub const RIPPLE: u8 = 0x14;
    pub const DPI: u8 = 0x20;
    pub const DPI_X: u8 = 0x21;
    pub const DPI_Y: u8 = 0x22;
    pub const SURFACE: u8 = 0x3C;
    pub const LOCK_LIGHT: u8 = 0x45;
    pub const SIDETONE: u8 = 0x46;
    pub const SIDETONE_LEVEL: u8 = 0x47;
    pub const BLOCKED_KEYS: u8 = 0x4A;
    pub const QUICK_CLICKS: u8 = 0xB0;
    pub const NOISE_CANCELLING: u8 = 0xD1;
    pub const GAME_MODE: u8 = 0xE1;
    pub const TAP: u8 = 0xFB;
    pub const TAP_MODE: u8 = 0xFC;
    pub const TAP_FIRST: u8 = 0xFE;
    pub const TAP_SECOND: u8 = 0xFF;
}
use property as p;

/// The resources Rigsapp writes to: none outlives the software mode.
mod resource {
    pub const PLAIN_COLOURS: u8 = 0x01;
    pub const KEYS: u8 = 0x02;
    pub const COLOURS: u8 = 0x22;
    /// The devices behind a receiver; only read.
    pub const PAIRED: u8 = 0x24;
    pub const PRESS: u8 = 0x32;
    pub const SECOND_PRESS: u8 = 0x33;
    pub const RELEASE: u8 = 0x38;
    pub const SECOND_RELEASE: u8 = 0x39;
    pub const ALL: [u8; 8] = [
        PLAIN_COLOURS,
        KEYS,
        COLOURS,
        PAIRED,
        PRESS,
        SECOND_PRESS,
        RELEASE,
        SECOND_RELEASE,
    ];
}

const READABLE: [u8; 25] = [
    p::RATE,
    p::BRIGHTNESS,
    p::MODE,
    p::LIFT_OFF,
    p::ANGLE_SNAPPING,
    p::SLEEP,
    p::SLEEP_AFTER,
    p::BATTERY,
    p::CHARGE,
    p::FIRMWARE,
    p::RIPPLE,
    p::DPI,
    p::DPI_X,
    p::DPI_Y,
    p::SURFACE,
    p::GAME_MODE,
    p::SIDETONE,
    p::SIDETONE_LEVEL,
    p::BLOCKED_KEYS,
    p::SLEEP_TOO,
    p::QUICK_CLICKS,
    p::NOISE_CANCELLING,
    p::TAP,
    p::TAP_MODE,
    p::LOCK_LIGHT,
];
/// Never written: they only say how the device is.
const STATES: [u8; 2] = [p::BATTERY, p::CHARGE];

/// Whether Rigsapp may send this command.
fn allowed(command: &[u8]) -> bool {
    let known = |property: u8| {
        READABLE.contains(&property) && !STATES.contains(&property) || [p::TAP_FIRST, p::TAP_SECOND].contains(&property)
    };
    let handle = |handle: u8| handle <= 2;
    match *command {
        [GET, property] => READABLE.contains(&property),
        // 1: by itself, 2: by the program, 6: the same for a keyboard by radio.
        [SET, p::MODE, 0, mode] => matches!(mode, 1 | 2 | 6),
        // 0x13 is the firmware's number when it is read, a switch of the newest mice when it is
        // written.
        [SET, p::FIRMWARE | p::RIPPLE, 1, on] => on <= 1,
        [SET, p::MODE | p::FIRMWARE | p::RIPPLE, ..] => false,
        [SET, property, 0, ..] => known(property) && (4..=7).contains(&command.len()),
        // A resource is two bytes: the stored ones end in 6D.
        [OPEN, at, resource] => handle(at) && resource::ALL.contains(&resource),
        [WRITE, at, _, _, _, _, ..] | [WRITE_MORE, at, _, ..] => handle(at),
        [READ | DESCRIBE, at] | [CLOSE, 1, at] => handle(at),
        [HELLO] | [LOGIN, 1, _, _, _, _] => true,
        _ => false,
    }
}

/// How a request is wrapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Older,
    Newer,
    /// The newest keyboards, by their cable.
    NewerKeyboard,
    /// The newest receivers, for themselves.
    NewerReceiver,
    Headset,
    /// The mice and pads of before Bragi: `before.rs`.
    Early,
    /// The headsets of before.
    EarlyHeadset,
}

impl Dialect {
    /// Of before Bragi: nothing of it can be asked.
    pub fn is_early(self) -> bool {
        matches!(self, Self::Early | Self::EarlyHeadset)
    }

    /// The reports it is sent.
    pub(crate) fn report_ids(self) -> &'static [u8] {
        match self {
            Self::Headset => &[2],
            Self::EarlyHeadset => &before::HEADSET_REPORTS,
            _ => &[0],
        }
    }

    pub(crate) fn report_id(self) -> u8 {
        if self == Self::Headset { 2 } else { 0 }
    }

    /// What comes before the command.
    fn head(self, target: u8) -> Vec<u8> {
        match self {
            Self::Older => vec![0, 8 | target],
            Self::Headset => vec![2, 8 | target],
            Self::Newer => vec![0, target, 1, 1],
            Self::NewerKeyboard => vec![0, target, 1, 0],
            Self::NewerReceiver => vec![0, target, 1, 2],
            // Their packets are whole.
            Self::Early | Self::EarlyHeadset => Vec::new(),
        }
    }

    /// Where the command is in an answer, without its report ID.
    fn command_at(self) -> usize {
        match self {
            Self::Older | Self::Headset => 1,
            _ => 3,
        }
    }

    fn needs_login(self) -> bool {
        !(self.is_early() || matches!(self, Self::Older | Self::Headset))
    }
}

/// The receiver is there, but not its device; or nothing answers at all.
pub fn is_silence(error: &Error) -> bool {
    matches!(error, Error::Timeout { .. })
}

/// A device behind a receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paired {
    pub product_id: u16,
    /// Its place in the requests.
    pub target: u8,
    /// Only to tell two devices apart, never shown.
    pub serial: String,
}

/// A device, or a receiver.
pub struct Bragi<T: Transport> {
    transport: T,
    dialect: Dialect,
    target: u8,
    /// How long a report is.
    len: usize,
    wait: Duration,
}

impl<T: Transport> Bragi<T> {
    /// What answers at `target`: 0 for what is plugged in, or [`Paired::target`].
    pub fn new(transport: T, dialect: Dialect, target: u8) -> Self {
        let len = transport.output_len(dialect.report_id()).unwrap_or(DEFAULT_LEN);
        Self {
            transport,
            dialect,
            target,
            len: len.max(DEFAULT_LEN),
            wait: WAIT,
        }
    }

    /// Says who asks (the newest ones expect it), and checks that it answers. An error that
    /// [`is_silence`] tells: its receiver is there, not the device.
    pub fn connect(transport: T, dialect: Dialect, target: u8) -> Result<Self, Error> {
        let mut device = Self::new(transport, dialect, target);
        if dialect.is_early() {
            return Ok(device);
        }
        device.log_in()?;
        device.get(p::MODE)?;
        Ok(device)
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    fn log_in(&mut self) -> Result<(), Error> {
        if self.dialect.needs_login() {
            // Any four bytes do: they only tell one program's turn from another's.
            let [a, b, c, d] = std::process::id().to_le_bytes();
            self.ask(&[LOGIN, 1, a | 1, b, c, d])?;
        }
        Ok(())
    }

    /// Tells the device that Rigsapp is still there; in software mode, it wants to hear it
    /// every so often.
    pub fn hello(&mut self, model: &Model) -> Result<(), Error> {
        if self.dialect.is_early() {
            return self.is_there(model);
        }
        self.hello_receiver()
    }

    /// The same, to a receiver.
    pub fn hello_receiver(&mut self) -> Result<(), Error> {
        self.ask(&[HELLO]).map(|_| ())
    }

    /// Puts it in the software mode, unless it is.
    pub fn drive(&mut self, by_radio_keyboard: bool) -> Result<(), Error> {
        if self.dialect.is_early() {
            return self.lead(true);
        }
        self.log_in()?;
        let mode = if by_radio_keyboard { 6 } else { 2 };
        self.set(p::MODE, 0, &[mode])
    }

    /// Gives it back to itself: its stored colours, buttons and DPI.
    pub fn release(&mut self) -> Result<(), Error> {
        if self.dialect.is_early() {
            return self.lead(false);
        }
        self.set(p::MODE, 0, &[1])
    }

    pub fn firmware(&mut self) -> Result<Option<(u8, u8, u16)>, Error> {
        let answer = self.get(p::FIRMWARE)?;
        Ok(answer
            .filter(|data| data.len() >= 4)
            .map(|data| (data[0], data[1], u16::from_le_bytes([data[2], data[3]]))))
    }

    /// `None`: it has none, or does not say.
    pub fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if self.dialect.is_early() {
            return self.headset_battery();
        }
        let Some(level) = self.word(p::BATTERY)? else {
            return Ok(None);
        };
        let charge = self.byte(p::CHARGE)?.unwrap_or(0);
        Ok(battery_status(level, charge))
    }

    /// The devices of this receiver that it hears or not; reads them all in one list.
    ///
    /// `short`: the receiver of the K65 PLUS says less of its only device.
    pub fn paired(&mut self, short: bool) -> Result<Vec<Paired>, Error> {
        let list = match self.read_list(short) {
            // Some receivers only tell it to a program that drives them.
            Ok(None) => {
                self.drive(false)?;
                self.read_list(short)?
            }
            other => other?,
        };
        Ok(list.map_or_else(Vec::new, |list| decode_paired(&list, self.dialect, short)))
    }

    fn read_list(&mut self, short: bool) -> Result<Option<Vec<u8>>, Error> {
        // What another program left open.
        self.ask(&[CLOSE, 1, 0])?;
        if self.ask(&[OPEN, 0, resource::PAIRED])?.is_none() {
            return Ok(None);
        }
        self.ask(&[DESCRIBE, 0])?;
        let mut list = self.ask(&[READ, 0])?;
        if let Some(list) = &mut list {
            // A long list comes in several answers.
            while !short && list_is_cut(list) {
                match self.ask(&[READ, 0])? {
                    Some(more) if !more.is_empty() => list.extend(more),
                    _ => break,
                }
            }
        }
        self.ask(&[CLOSE, 1, 0])?;
        Ok(list)
    }

    fn get(&mut self, property: u8) -> Result<Option<Vec<u8>>, Error> {
        self.ask(&[GET, property])
    }

    fn byte(&mut self, property: u8) -> Result<Option<u8>, Error> {
        Ok(self.get(property)?.and_then(|data| data.first().copied()))
    }

    fn word(&mut self, property: u8) -> Result<Option<u16>, Error> {
        Ok(self
            .get(property)?
            .and_then(|data| Some(u16::from_le_bytes([*data.first()?, *data.get(1)?]))))
    }

    /// Changes a property, or says that the device did not take it.
    fn set(&mut self, property: u8, second: u8, value: &[u8]) -> Result<(), Error> {
        self.tell(&[&[SET, property, second], value].concat())
    }

    fn tell(&mut self, command: &[u8]) -> Result<(), Error> {
        match self.ask(command)? {
            Some(_) => Ok(()),
            None => Err(Error::Refused("the device does not take this setting".to_owned())),
        }
    }

    /// Opens a resource for writing; `false`: this device does not have it.
    fn open(&mut self, handle: u8, resource: u8) -> Result<bool, Error> {
        self.ask(&[CLOSE, 1, handle])?;
        Ok(self.ask(&[OPEN, handle, resource])?.is_some())
    }

    fn close(&mut self, handle: u8) -> Result<(), Error> {
        self.ask(&[CLOSE, 1, handle]).map(|_| ())
    }

    /// Writes `data` to the resource open at `handle`; `length`: what is said of its size.
    fn write_open(&mut self, handle: u8, length: usize, data: &[u8]) -> Result<(), Error> {
        let room = self.len - self.dialect.head(self.target).len();
        let length = u32::try_from(length).map_err(|_| Error::NoUsableReport { params_len: length })?;
        let (first, rest) = data.split_at(data.len().min(room - 6));
        self.tell(&[&[WRITE, handle], &length.to_le_bytes()[..], first].concat())?;
        for more in rest.chunks(room - 2) {
            self.tell(&[&[WRITE_MORE, handle], more].concat())?;
        }
        Ok(())
    }

    /// Writes a whole resource.
    fn write_resource(&mut self, handle: u8, resource: u8, data: &[u8]) -> Result<(), Error> {
        if !self.open(handle, resource)? {
            return Err(Error::Refused("the device does not take this setting".to_owned()));
        }
        let written = self.write_open(handle, data.len(), data);
        self.close(handle)?;
        written
    }

    /// Asks, and returns what is answered after the status; `None`: the device does not know
    /// this command, or refuses it as it is.
    fn ask(&mut self, command: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        if !allowed(command) {
            return Err(Error::Blocked {
                feature_id: command.first().copied().unwrap_or_default().into(),
                function: command.get(1).copied().unwrap_or_default(),
            });
        }
        let request = [self.dialect.head(self.target).as_slice(), command].concat();
        if request.len() > self.len {
            return Err(Error::NoUsableReport {
                params_len: command.len(),
            });
        }
        let _turn = Exclusive::take(&EXCHANGE, EXCHANGE_NAME, EXCHANGE_WAIT)
            .map_err(|error| Error::Refused(format!("the Corsair device is busy: {error}")))?;
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.transport.write(&request)?;
        let end = Instant::now() + self.wait;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let Some(report) = self.transport.read(left)? else {
                return Err(Error::Timeout {
                    feature_index: command[0],
                    function: command.get(1).copied().unwrap_or_default(),
                });
            };
            if let Some((status, data)) = self.answer(&report, command[0]) {
                return Ok((status == 0).then(|| data.to_vec()));
            }
        }
    }

    /// The status and the data of an answer to `command`; `None`: it is something else.
    fn answer<'a>(&self, report: &'a [u8], command: u8) -> Option<(u8, &'a [u8])> {
        let report = match self.dialect {
            // Report 3 of a headset tells what happens to it.
            Dialect::Headset => report.split_first().filter(|(id, _)| **id != events::HEADSET)?.1,
            _ => report,
        };
        let at = self.dialect.command_at();
        (report.get(at) == Some(&command)).then_some(())?;
        Some((*report.get(at + 1)?, report.get(at + 2..)?))
    }
}

/// `level`: tenths of a percent.
fn battery_status(level: u16, charge: u8) -> Option<BatteryStatus> {
    let percent = u8::try_from(level / 10).ok().filter(|percent| *percent <= 100)?;
    let [low, high] = level.to_le_bytes();
    Some(BatteryStatus {
        feature: 0,
        level: BatteryLevel::Percent(percent),
        charging: match charge {
            1 => Charging::Charging,
            3 => Charging::Full,
            _ => Charging::Discharging,
        },
        raw: [low, high, charge, 0],
    })
}

/// Where the count of a list of devices is, then its entries.
const COUNT: usize = 2;

/// Whether the entries go on after the end of `list`.
fn list_is_cut(list: &[u8]) -> bool {
    let mut at = COUNT + 1;
    for _ in 0..list.get(COUNT).copied().unwrap_or(0) {
        match list.get(at + 7) {
            Some(serial) => at += 8 + usize::from(*serial),
            None => return true,
        }
    }
    at > list.len()
}

fn decode_paired(list: &[u8], dialect: Dialect, short: bool) -> Vec<Paired> {
    if short {
        // Maker, product, then its serial number after its length.
        let entry = list.get(COUNT + 1..COUNT + 6).filter(|_| list[COUNT] > 0);
        let product_id = entry.map(|entry| u16::from_le_bytes([entry[2], entry[3]]));
        return product_id
            .map(|product_id| Paired {
                product_id,
                target: 1,
                serial: String::new(),
            })
            .into_iter()
            .collect();
    }
    let count = list.get(COUNT).copied().unwrap_or(0).min(7);
    let mut paired = Vec::new();
    let mut at = COUNT + 1;
    for _ in 0..count {
        let Some(entry) = list.get(at..at + 8) else { break };
        let len = usize::from(entry[7]);
        let serial = list.get(at + 8..at + 8 + len).unwrap_or_default();
        at += 8 + len;
        if u16::from_le_bytes([entry[0], entry[1]]) != VENDOR_ID {
            continue;
        }
        paired.push(Paired {
            product_id: u16::from_le_bytes([entry[4], entry[5]]),
            // A device alone is the first, whatever its kind.
            target: if count == 1 || dialect != Dialect::Older {
                1
            } else {
                entry[6] & 7
            },
            serial: String::from_utf8_lossy(serial).trim_matches('\0').to_owned(),
        });
    }
    paired
}

/// The model of a device plugged in or paired.
pub fn model(product_id: u16) -> Option<&'static Model> {
    models::model(product_id)
}

#[cfg(test)]
mod tests;
