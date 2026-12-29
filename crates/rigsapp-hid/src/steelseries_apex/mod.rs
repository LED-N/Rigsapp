//! SteelSeries Apex keyboards: a colour per key, and for some how deep each key acts, what it
//! does, and the small screen. What each model has and takes is in [`boards`].
//!
//! This page is about the Apex Pro TKL Gen 3, wired (1038:1642), the only one tried. All of that lives in the keyboard's RAM until it is
//! replugged; its five profiles ([`onboard`]) are what it goes back to, read and written in
//! [`memory`].
//!
//! Written from documentation: the protocol reference of Apex Control
//! (github.com/Rikearon/apex-control, `docs/PROTOCOL.md`, CC BY 4.0), checked by its author on
//! a US keyboard with firmware 1.19.7. Nothing copied; **not tried yet on an ISO keyboard**.
//!
//! Reports have no ID (a write starts with 0x00); 64 bytes for output and input reports, 644
//! for the feature report:
//!
//! ```text
//! output  4B                       lighting driven by a program (harmless to repeat)
//! feature 40 nn [key R G B] × nn   the colour of nn keys (91 at most), each by its HID usage;
//!                                  a key left out keeps its colour
//! output  41                       the keyboard shows its own lighting again
//! output  90 00                    firmware; reply 90 00 "1.19.7"
//! output  F2, F5                   layout, region; reply F2|F5 error value
//! feature 1F 81 [640 bytes]        the screen: 5 rows of 128 columns of 8 points, top one first
//! output  1F 82                    the keyboard shows its own screen again
//! ```
//!
//! The keys' depths are in [`tuning`], their actions in [`bindings`], the macros a profile holds
//! in [`macros`].
//!
//! Neither the polling rate (fixed at 1000 Hz) nor the brightness of the screen can be set on
//! this model: no command is documented, and SteelSeries GG has no such setting for it.
//!
//! No brightness command: the colours sent are dimmed instead ([`dimmed`]).
//!
//! [`access`] lists every report Rigsapp may send, and refuses the others: the firmware's
//! update, the region (`75`, written to its memory each time)…

pub mod bindings;
pub mod boards;
mod discovery;
pub mod keys;
pub mod macros;
pub mod memory;
pub mod onboard;
pub mod tuning;
mod turn;
pub(crate) mod wireless;

use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

pub use bindings::{Action, Actions, Layer};
pub use boards::{Board, TKL_GEN3};
pub use discovery::{ApexEndpoint, USAGE, USAGE_PAGE, find_endpoints, without_idle_receivers};
pub use macros::{KeyMacro, KeyMacros, MacroError};
pub use memory::{Memory, MemoryBackup};
pub use onboard::{ImageError, PROFILES, ProfileImage, SCREEN_LEN};
pub use tuning::{KeyDepth, TapPair, Tuning};

use boards::{Depths, Dialect, Remap, Stored};

use crate::color::Rgb;
use crate::key_colours::KeyColours;
use crate::transport::{Transport, TransportError};

/// The collection has no report IDs: Windows wants a 0 first.
pub const REPORT_ID: u8 = 0x00;
/// Sizes without the report ID.
pub const OUTPUT_LEN: usize = 64;
pub const FEATURE_LEN: usize = 644;

/// Brightness goes from 0 (off) to this (full): the same levels as the Corsair keyboards.
pub const MAX_BRIGHTNESS: u8 = 3;

/// How long a reply may take.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(500);

/// More would mean a flood of reports: give up draining and send anyway.
const MAX_DRAINED: usize = 64;

mod command {
    pub const SET_KEYS: u8 = 0x40;
    pub const OWN_LIGHTING: u8 = 0x41;
    pub const DIRECT: u8 = 0x4B;
    pub const FIRMWARE: u8 = 0x90;
    pub const LAYOUT: u8 = 0xF2;
    pub const REGION: u8 = 0xF5;
}

/// The US `\` key, and the ISO key left of Enter: one key on any board, two usages.
const US_BACKSLASH: u8 = 0x31;
const ISO_HASH: u8 = 0x32;

/// `colour` at brightness `level`: the keyboard has no such command, so the colours sent are
/// dimmed. The levels are spaced for the eye (an eighth and two fifths of the light), and a
/// colour that is not black never becomes black above level 0.
pub fn dimmed(colour: Rgb, level: u8) -> Rgb {
    let share: u16 = match level {
        0 => 0,
        1 => 32,
        2 => 102,
        _ => 255,
    };
    let [red, green, blue] = colour
        .to_bytes()
        .map(|value| (u16::from(value) * share).div_ceil(255) as u8);
    Rgb::new(red, green, blue)
}

/// The two kinds of report the keyboard takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Output,
    Feature,
}

/// What a report does to the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    /// Changes its RAM: undone by a replug.
    Volatile,
    /// Writes one of its five profiles, in its memory. Refused by `command`: only
    /// [`ApexDevice::write_profile`] and [`ApexDevice::restore_profile`], which need a backup,
    /// send it.
    Flash,
}

/// What `report` (its ID first) does to `board`; `None`: Rigsapp must not send it.
///
/// This is the allow-list of this family (principle 5): everything else is refused before it
/// reaches the keyboard. Data must be zero-padded to the full length.
pub fn access(board: &Board, kind: Kind, report: &[u8]) -> Option<Access> {
    let [REPORT_ID, bytes @ ..] = report else { return None };
    if bytes.len() != length(board, kind) || bytes.is_empty() {
        return None;
    }
    // The command and what follows it, up to `used` bytes; the rest must be zeros.
    let (access, used) = match board.dialect {
        Dialect::Gg { direct } => gg_access(board, direct, kind, bytes)?,
        Dialect::First => match (kind, bytes) {
            (Kind::Output, [0x3B | 0x69, ..]) => (Access::Volatile, 1),
            (Kind::Output, [command::FIRMWARE, ..]) => (Access::Read, 1),
            (Kind::Feature, [0x3A, count, ..]) => (Access::Volatile, colours_len(board, *count)?),
            (Kind::Feature, [0x61, ..]) => (Access::Volatile, 1 + SCREEN_LEN),
            _ => return None,
        },
        Dialect::Receiver => wireless_access(board, kind, bytes, 0)?,
        Dialect::Cable => wireless_access(board, kind, bytes, 0x40)?,
        Dialect::EightZones => match (kind, bytes) {
            (Kind::Output, [0x21, 0xFF, ..]) => (Access::Volatile, 2 + 3 * 8),
            (Kind::Output, [0x22, 0xFF, ..]) => (Access::Volatile, 2),
            _ => return None,
        },
        Dialect::TenZones => match (kind, bytes) {
            (Kind::Output, [0x0A, 0x00, 0..=100, ..]) => (Access::Volatile, 3),
            (Kind::Output, [0x0B, 0x00, ..]) => (Access::Volatile, 2 + 3 * 10),
            _ => return None,
        },
    };
    let rest = bytes.get(used..)?;
    rest.iter().all(|&byte| byte == 0).then_some(access)
}

/// The size of a report, without its ID.
fn length(board: &Board, kind: Kind) -> usize {
    match kind {
        Kind::Output if board.dialect == Dialect::TenZones => 32,
        Kind::Output => OUTPUT_LEN,
        Kind::Feature => board.feature_len,
    }
}

/// How much of a report `count` colours take; `None`: more than this keyboard has keys.
fn colours_len(board: &Board, count: u8) -> Option<usize> {
    // 91 on the TKL Gen 3, as its documentation says; the others have no such number.
    let most = board.leds().count().max(91);
    (1..=most)
        .contains(&usize::from(count))
        .then_some(2 + 4 * usize::from(count))
}

fn gg_access(board: &Board, direct: bool, kind: Kind, bytes: &[u8]) -> Option<(Access, usize)> {
    let actions = |layer: u8, count: u8| {
        let keys = match layer {
            0 | 1 => board.rebindable().len(),
            2 if board.has_second() => 68,
            _ => return false,
        };
        // Whole, or cut in full reports and what is left.
        let (count, each) = (usize::from(count), bindings::keys_per_report(board.feature_len));
        count > 0 && (count == keys.min(each) || (keys > each && count == keys % each))
    };
    let depths = matches!(board.depths, Depths::Wired(_));
    let known = board.stored == Stored::Image;
    let tried = board.product_id == TKL_GEN3.product_id;
    Some(match (kind, bytes) {
        (Kind::Output, [command::OWN_LIGHTING, ..]) => (Access::Volatile, 1),
        (Kind::Output, [command::DIRECT, ..]) if direct => (Access::Volatile, 1),
        (Kind::Output, [command::FIRMWARE, ..]) => (Access::Read, 1),
        (Kind::Output, [command::LAYOUT | command::REGION, ..]) if tried => (Access::Read, 1),
        (Kind::Output, [0x1F, 0x82, ..]) if board.has_screen() => (Access::Volatile, 2),
        // The Fn key: one of those it can be.
        (Kind::Output, [0x35, key, ..]) if board.rebindable().contains(key) => (Access::Volatile, 2),
        (Kind::Output, [0x38, 0x66, 0 | 1, ..]) if depths => (Access::Volatile, 3),
        (Kind::Output, [0x38, 0x67, count @ 0..=10, ..]) if depths => (Access::Volatile, 3 + 6 * usize::from(*count)),
        (Kind::Output, [0xB2, 0..PROFILES, ..]) if board.writes => (Access::Volatile, 2),
        (Kind::Output, [0x02, 0x01, 0x80..=0x84, ..]) if board.writes => (Access::Flash, 3),
        (Kind::Output, [0xB1, 0..PROFILES, ..]) if board.writes => (Access::Flash, 2),
        (Kind::Feature, [command::SET_KEYS, count, ..]) => (Access::Volatile, colours_len(board, *count)?),
        (Kind::Feature, [0x1F, 0x81, ..]) if board.has_screen() => (Access::Volatile, 2 + SCREEN_LEN),
        (Kind::Feature, [0x38, 0x61, 68, 0 | 2, ..]) if depths => (Access::Volatile, 4 + 3 * 68),
        (Kind::Feature, [0x38, 0x62 | 0x65, 68, ..]) if depths => (Access::Volatile, 3 + 2 * 68),
        (Kind::Feature, [0x36, layer, count, ..]) if actions(*layer, *count) => {
            (Access::Volatile, 3 + 6 * usize::from(*count))
        }
        (Kind::Feature, [0xB6, 0..=2, count @ 1..=91, ..]) if board.remap != Remap::None => {
            (Access::Read, 3 + 6 * usize::from(*count))
        }
        (Kind::Feature, [0x83, 0x01, 0x80..=0x84, ..]) if known && in_profile(bytes) => (Access::Read, 9),
        (Kind::Feature, [0x03, 0x01, 0x80..=0x84, low, high, ..]) if board.writes && in_profile(bytes) => {
            (Access::Flash, 9 + usize::from(u16::from_le_bytes([*low, *high])))
        }
        _ => return None,
    })
}

/// By its cable, a wireless keyboard takes the same commands `0x40` lower.
fn wireless_access(board: &Board, kind: Kind, bytes: &[u8], lower: u8) -> Option<(Access, usize)> {
    let deep = matches!(board.depths, Depths::Wireless { .. });
    let by_cable = lower != 0;
    // Its own number in its memory, which the two do not name alike.
    let first_profile: [u8; 2] = if by_cable { [3, 1] } else { [1, 11] };
    if let (Kind::Feature, [0x83, file @ .., _]) = (kind, &bytes[..4])
        && deep
        && file == first_profile
    {
        let part = usize::from(u16::from_le_bytes([bytes[5], bytes[6]]));
        let whole = bytes[3..5] == [0, 2] && part % wireless::CHUNK == 0 && part < wireless::IMAGE_LEN;
        return whole.then_some((Access::Read, 7));
    }
    let command = bytes[0].checked_add(lower)?;
    Some(match (kind, command, &bytes[1..]) {
        (Kind::Output, 0x62, _) => (Access::Volatile, 1),
        (Kind::Output, 0xD2, _) => (Access::Read, 1),
        (Kind::Output, 0x57, [0 | 1, ..]) if board.has_tap() => (Access::Volatile, 2),
        (Kind::Output, 0x58, [count @ 0..=10, ..]) if board.has_tap() => {
            (Access::Volatile, 2 + 6 * usize::from(*count))
        }
        (Kind::Feature, 0x61, [count, ..]) => (Access::Volatile, colours_len(board, *count)?),
        (Kind::Feature, 0x4A, _) if board.has_screen() => (Access::Volatile, 1 + SCREEN_LEN),
        (Kind::Feature, 0x4B, _) if board.has_screen() => (Access::Volatile, 1),
        (Kind::Feature, 0x6F, [0, 68, ..]) if deep => (Access::Volatile, 3 + 3 * 68),
        (Kind::Feature, 0x76 | 0x77, [68, ..]) if deep => (Access::Volatile, 2 + 2 * 68),
        _ => return None,
    })
}

/// The part of a profile a report names (size, offset) is inside it, and fits the report.
fn in_profile(bytes: &[u8]) -> bool {
    let size = usize::from(u16::from_le_bytes([bytes[3], bytes[4]]));
    let offset = u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]) as usize;
    (1..=500).contains(&size) && offset < onboard::IMAGE_LEN && offset + size <= onboard::IMAGE_LEN
}

/// Everything that can go wrong while talking to the keyboard.
#[derive(Debug)]
pub enum Error {
    Transport(TransportError),
    /// The report is not in Rigsapp's allow-list: it was not sent.
    Blocked(u8),
    /// It was not this program's turn to talk to the keyboard: nothing was sent.
    Busy(String),
    /// The keyboard refused this command.
    Refused(u8),
    /// This model has no such setting.
    NotOnThisModel,
    /// No reply within the timeout to this request.
    Timeout(u8),
    /// A profile that is not one, or that Rigsapp does not know how to change.
    Image(ImageError),
    /// A backup file that cannot be read.
    Format(String),
    /// The profile changed since the backup was taken: nothing was written.
    StaleBackup,
    /// A profile could not be written; the old one is back.
    NotWritten(String),
    /// A profile (0 to 4) could not be written, nor the old one put back.
    Damaged(u8, String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => write!(f, "{error}"),
            Self::Blocked(command) => write!(
                f,
                "refused to send command {command:02X} to the keyboard: it is not in Rigsapp's list of allowed commands"
            ),
            Self::Busy(why) => write!(f, "the keyboard is busy ({why}): try again in a moment"),
            Self::Refused(command) => write!(f, "the keyboard refused a setting (command {command:02X})"),
            Self::NotOnThisModel => f.write_str("this keyboard does not have that"),
            Self::Timeout(command) => write!(f, "no reply from the keyboard (request {command:02X})"),
            Self::Image(error) => write!(f, "{error}"),
            Self::Format(what) => f.write_str(what),
            Self::StaleBackup => f.write_str("the profile changed since its backup was taken: nothing was written"),
            Self::NotWritten(why) => write!(f, "the keyboard did not keep the profile, the old one is back ({why})"),
            Self::Damaged(profile, why) => write!(
                f,
                "profile {} of the keyboard may be damaged ({why}): restore its backup",
                profile + 1
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::Image(error) => Some(error),
            _ => None,
        }
    }
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

impl From<ImageError> for Error {
    fn from(error: ImageError) -> Self {
        Self::Image(error)
    }
}

/// How many times a question is asked again: this firmware does not always answer.
const TRIES: usize = 3;
/// How many times its answer is looked at each time.
const LOOKS: usize = 5;

/// An Apex keyboard, reached through any [`Transport`].
pub struct ApexDevice<T: Transport> {
    transport: T,
    board: &'static Board,
    timeout: Duration,
    /// Between two settings, and before an answer is read back.
    pace: Duration,
}

impl<T: Transport> ApexDevice<T> {
    /// The Apex Pro TKL Gen 3, by cable.
    pub fn new(transport: T) -> Self {
        Self::of(&TKL_GEN3, transport)
    }

    pub fn of(board: &'static Board, transport: T) -> Self {
        Self {
            transport,
            board,
            timeout: DEFAULT_TIMEOUT,
            pace: Duration::from_millis(5),
        }
    }

    /// For the tests: a simulated keyboard answers at once.
    #[cfg(any(test, feature = "fake"))]
    pub fn without_pauses(mut self) -> Self {
        self.pace = Duration::ZERO;
        self
    }

    pub fn board(&self) -> &'static Board {
        self.board
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// The firmware's version ("1.19.7"); `None` when the reply holds no text, or when this
    /// keyboard is not known to tell it.
    pub fn firmware(&mut self) -> Result<Option<String>, Error> {
        // The first generation answers with the version alone.
        let skipped = match self.board.dialect {
            Dialect::Gg { .. } => 2,
            Dialect::First => 0,
            _ => return Ok(None),
        };
        let reply = self.request(command::FIRMWARE)?;
        let text: String = reply
            .iter()
            .skip(skipped)
            .take_while(|byte| byte.is_ascii_graphic())
            .map(|&byte| char::from(byte))
            .collect();
        Ok((!text.is_empty()).then_some(text))
    }

    /// The shape of the board as the keyboard numbers it: 0 US, 1 European (ISO), 2 Japanese.
    /// `None`: it answered with an error.
    pub fn layout(&mut self) -> Result<Option<u8>, Error> {
        self.value(command::LAYOUT)
    }

    /// The region its keycaps are for, as the keyboard numbers it (6: France).
    pub fn region(&mut self) -> Result<Option<u8>, Error> {
        self.value(command::REGION)
    }

    /// Only the keyboard tried is asked.
    fn value(&mut self, command: u8) -> Result<Option<u8>, Error> {
        if self.board.product_id != TKL_GEN3.product_id {
            return Ok(None);
        }
        let reply = self.request(command)?;
        Ok(match reply.as_slice() {
            [_, 0, value, ..] => Some(*value),
            _ => None,
        })
    }

    /// Shows `colours` at `brightness` (0 off to [`MAX_BRIGHTNESS`]), every key at once: from
    /// then on the keyboard shows what programs send it, until [`ApexDevice::release`] or a
    /// replug.
    pub fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
        let zones = |head: &[u8]| {
            let mut report = head.to_vec();
            for colour in self.board.leds().filter_map(|led| colours.get(led)) {
                report.extend(dimmed(colour, brightness).to_bytes());
            }
            report
        };
        let command = match self.board.dialect {
            Dialect::EightZones => return self.command(Kind::Output, &zones(&[0x21, 0xFF])),
            Dialect::TenZones => {
                let report = zones(&[0x0B, 0x00]);
                let _turn = turn::take()?;
                self.command(Kind::Output, &[0x0A, 0x00, 100])?;
                return self.command(Kind::Output, &report);
            }
            Dialect::Gg { .. } => command::SET_KEYS,
            Dialect::First => 0x3A,
            Dialect::Receiver => 0x61,
            Dialect::Cable => 0x21,
        };
        // One turn for both reports: an effect takes thirty a second.
        let _turn = turn::take()?;
        if self.board.dialect == (Dialect::Gg { direct: true }) {
            self.write(command::DIRECT)?;
        }
        let mut keys: Vec<(u8, Rgb)> = self
            .board
            .leds()
            .filter_map(|led| Some((self.board.usage_of(led)?, dimmed(colours.get(led)?, brightness))))
            .collect();
        // One key, which the device file has under one of its two usages.
        let hash = keys
            .iter()
            .find(|(usage, _)| *usage == ISO_HASH)
            .map(|(_, colour)| *colour);
        if let (Some(hash), Some(us)) = (hash, keys.iter_mut().find(|(usage, _)| *usage == US_BACKSLASH))
            && us.1 == Rgb::BLACK
        {
            us.1 = hash;
        }
        let mut report = vec![command, keys.len() as u8];
        for (usage, colour) in keys {
            report.push(usage);
            report.extend(colour.to_bytes());
        }
        self.command(Kind::Feature, &report)?;
        if self.board.is_wireless() {
            remember_lighting(self.board, Some(report));
        }
        Ok(())
    }

    /// The keyboard shows its own lighting again (its onboard profile's).
    /// [`Error::NotOnThisModel`]: only a replug does that.
    pub fn release(&mut self) -> Result<(), Error> {
        let command: &[u8] = match self.board.dialect {
            Dialect::Gg { .. } => &[command::OWN_LIGHTING],
            Dialect::First => &[0x3B],
            Dialect::Receiver => &[0x62],
            Dialect::Cable => &[0x22],
            Dialect::EightZones => &[0x22, 0xFF],
            Dialect::TenZones => return Err(Error::NotOnThisModel),
        };
        if self.board.is_wireless() {
            remember_lighting(self.board, None);
        }
        self.command(Kind::Output, command)
    }

    /// Shows `screen` (see the module's documentation) until another one or
    /// [`ApexDevice::release_screen`].
    pub fn show_screen(&mut self, screen: &[u8; SCREEN_LEN]) -> Result<(), Error> {
        let mut report: Vec<u8> = match self.board.dialect {
            Dialect::Gg { .. } => vec![0x1F, 0x81],
            Dialect::First => vec![0x61],
            Dialect::Receiver => vec![0x4A],
            Dialect::Cable => vec![0x0A],
            Dialect::EightZones | Dialect::TenZones => return Err(Error::NotOnThisModel),
        };
        report.extend(self.board.arranged(screen));
        self.command(Kind::Feature, &report)
    }

    /// The keyboard shows its own screen again.
    pub fn release_screen(&mut self) -> Result<(), Error> {
        match self.board.dialect {
            Dialect::Gg { .. } => self.command(Kind::Output, &[0x1F, 0x82]),
            Dialect::First => self.command(Kind::Output, &[0x69]),
            Dialect::Receiver => self.command(Kind::Feature, &[0x4B]),
            Dialect::Cable => self.command(Kind::Feature, &[0x0B]),
            Dialect::EightZones | Dialect::TenZones => Err(Error::NotOnThisModel),
        }
    }

    /// What it does by itself, as the profile it starts with says; `None`: this model does not
    /// tell, or not in a way Rigsapp knows. Only reads.
    pub fn own_tuning(&mut self) -> Result<Option<Tuning>, Error> {
        match (self.board.stored, self.board.depths) {
            (Stored::Image, Depths::Wired(_)) => Ok(Some(self.read_profile(0)?.tuning(self.board))),
            (Stored::Wireless, _) => self.read_wireless_profile().map(|image| wireless::tuning_in(&image)),
            _ => Ok(None),
        }
    }

    fn read_wireless_profile(&mut self) -> Result<Vec<u8>, Error> {
        let file: [u8; 2] = if self.board.dialect == Dialect::Cable {
            [3, 1]
        } else {
            [1, 11]
        };
        let mut image = Vec::with_capacity(wireless::IMAGE_LEN);
        while image.len() < wireless::IMAGE_LEN {
            let _turn = turn::take()?;
            let mut request = vec![0x83, file[0], file[1]];
            request.extend((wireless::CHUNK as u16).to_le_bytes());
            request.extend((image.len() as u32).to_le_bytes());
            self.acknowledged(Kind::Feature, &request, Access::Read)?;
            match self.transport.read_feature(REPORT_ID)?.as_slice() {
                [0x83, 0, data @ ..] if data.len() >= wireless::CHUNK => image.extend(&data[..wireless::CHUNK]),
                _ => return Err(Error::Timeout(0x83)),
            }
        }
        Ok(image)
    }

    /// Sends a command a wireless keyboard answers, and waits for its answer.
    fn acknowledged(&mut self, kind: Kind, request: &[u8], expected: Access) -> Result<(), Error> {
        let answer = self.answer(kind, request, wireless::TIMEOUT, expected)?;
        if !self.pace.is_zero() {
            thread::sleep(wireless::PACE);
        }
        match answer.get(1) {
            Some(0) => Ok(()),
            _ => Err(Error::Refused(request[0])),
        }
    }

    /// The battery of a wireless keyboard, as it says it: percent, and whether it charges.
    /// `None`: it says nothing sensible. The scale is the one of SteelSeries' mice: no
    /// documentation measured it on a keyboard.
    pub fn battery(&mut self) -> Result<Option<(u8, bool)>, Error> {
        let command = match self.board.dialect {
            Dialect::Receiver => 0xD2,
            Dialect::Cable => 0x92,
            _ => return Ok(None),
        };
        let reply = self.request_with(&[command], self.timeout, Access::Read)?;
        let state = reply.get(1).copied().unwrap_or_default();
        let steps = state & 0x7F;
        Ok((1..=21).contains(&steps).then(|| ((steps - 1) * 5, state & 0x80 != 0)))
    }

    /// Sets how deep every key acts, Rapid Trigger, and Rapid Tap.
    pub fn tune(&mut self, tuning: &Tuning) -> Result<(), Error> {
        let table = match self.board.depths {
            Depths::Wired(table) => table,
            Depths::Wireless { tap } => return self.tune_wireless(tuning, tap),
            Depths::None => return Err(Error::NotOnThisModel),
        };
        let (features, outputs) = tuning.reports(table);
        for (kind, reports) in [(Kind::Feature, features), (Kind::Output, outputs)] {
            for report in reports {
                self.command(kind, &report)?;
                thread::sleep(self.pace);
            }
        }
        Ok(())
    }

    fn tune_wireless(&mut self, tuning: &Tuning, tap: bool) -> Result<(), Error> {
        // No picture of the lighting may come before the end: the answers would stop.
        let _turn = turn::take()?;
        let release = if self.board.dialect == Dialect::Cable {
            0x22
        } else {
            0x62
        };
        self.command(Kind::Output, &[release])?;
        if !self.pace.is_zero() {
            thread::sleep(wireless::PACE);
        }
        let (features, outputs) = wireless::reports(tuning, tap);
        let sent = features
            .iter()
            .map(|report| (Kind::Feature, report))
            .chain(outputs.iter().map(|report| (Kind::Output, report)))
            .try_for_each(|(kind, report)| self.acknowledged(kind, report, Access::Volatile));
        // The lighting comes back, whether the keyboard took everything or not.
        if let Some(report) = lighting_of(self.board) {
            self.command(Kind::Feature, &report)?;
        }
        sent
    }

    /// What every key does on `layer`.
    pub fn actions(&mut self, layer: Layer) -> Result<Actions, Error> {
        let mut actions = Actions::new();
        for keys in layer
            .keys(self.board)
            .chunks(bindings::keys_per_report(self.board.feature_len).max(1))
        {
            actions.extend(self.exchange(&bindings::read_report(layer, keys), |reply| {
                bindings::parse_reply(layer, keys, reply)
            })?);
        }
        Ok(actions)
    }

    /// Sets what every key does on `layer`; those `actions` leaves out do their own.
    ///
    /// The Fn layer holds the keyboard's own shortcuts, which nothing brings back but a replug:
    /// give it the actions read from it, changed.
    pub fn set_actions(&mut self, layer: Layer, actions: &Actions) -> Result<(), Error> {
        let keys = layer.keys(self.board);
        for report in bindings::write_reports(layer, &keys, actions, self.board.feature_len) {
            self.command(Kind::Feature, &report)?;
            thread::sleep(self.pace);
        }
        Ok(())
    }

    /// The key that opens the Fn layer.
    pub fn set_fn_key(&mut self, usage: u8) -> Result<(), Error> {
        self.command(Kind::Output, &[0x35, usage])
    }

    fn write(&mut self, command: u8) -> Result<(), Error> {
        self.command(Kind::Output, &[command])
    }

    /// Sends a report, given without its ID nor the zeros that complete it.
    fn command(&mut self, kind: Kind, bytes: &[u8]) -> Result<(), Error> {
        self.command_as(kind, bytes, &[Access::Read, Access::Volatile])
    }

    fn command_as(&mut self, kind: Kind, bytes: &[u8], expected: &[Access]) -> Result<(), Error> {
        let _turn = turn::take()?;
        self.send(kind, bytes, expected)
    }

    fn send(&mut self, kind: Kind, bytes: &[u8], expected: &[Access]) -> Result<(), Error> {
        let mut report = vec![REPORT_ID];
        report.extend(bytes);
        report.resize(report.len().max(1 + length(self.board, kind)), 0);
        if !access(self.board, kind, &report).is_some_and(|access| expected.contains(&access)) {
            return Err(Error::Blocked(bytes.first().copied().unwrap_or_default()));
        }
        match kind {
            Kind::Output => self.transport.write(&report)?,
            Kind::Feature => self.transport.send_feature(&report)?,
        }
        Ok(())
    }

    /// Sends a feature report and reads its answer back; `parse` knows it from the answer to
    /// another command (`None`).
    fn exchange<R>(&mut self, request: &[u8], parse: impl Fn(&[u8]) -> Option<R>) -> Result<R, Error> {
        for _ in 0..TRIES {
            let _turn = turn::take()?;
            self.send(Kind::Feature, request, &[Access::Read])?;
            for _ in 0..LOOKS {
                thread::sleep(self.pace);
                if let Some(answer) = parse(&self.transport.read_feature(REPORT_ID)?) {
                    return Ok(answer);
                }
            }
        }
        Err(Error::Timeout(request.first().copied().unwrap_or_default()))
    }

    /// Sends one read and returns its reply; asks again when none comes.
    fn request(&mut self, command: u8) -> Result<Vec<u8>, Error> {
        let mut tries = 1;
        loop {
            match self.request_with(&[command], self.timeout, Access::Read) {
                Err(Error::Timeout(_)) if tries < TRIES => tries += 1,
                result => return result,
            }
        }
    }

    /// Sends a request, once, and returns the input report that answers it. Reports waiting from
    /// before are dropped first, and what another program asked is skipped. The turn lasts until
    /// the answer: nothing else is sent while the keyboard works on it.
    fn request_with(&mut self, request: &[u8], timeout: Duration, expected: Access) -> Result<Vec<u8>, Error> {
        self.answer(Kind::Output, request, timeout, expected)
    }

    fn answer(&mut self, kind: Kind, request: &[u8], timeout: Duration, expected: Access) -> Result<Vec<u8>, Error> {
        let _turn = turn::take()?;
        for _ in 0..MAX_DRAINED {
            if self.transport.read(Duration::ZERO)?.is_none() {
                break;
            }
        }
        self.command_as(kind, request, &[expected])?;
        // The first generation answers without repeating the question: a version, "4.8.1".
        let bare = self.board.dialect == Dialect::First;
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.transport.read(remaining)? {
                Some(reply) if reply.first() == request.first() => return Ok(reply),
                Some(reply) if bare && reply.first().is_some_and(u8::is_ascii_digit) => return Ok(reply),
                Some(_) => {}
                None => return Err(Error::Timeout(request[0])),
            }
        }
    }
}

/// The last colours each wireless keyboard was given by this program: setting its keys takes
/// them away.
static LIGHTING: Mutex<Vec<(u16, Vec<u8>)>> = Mutex::new(Vec::new());

fn remember_lighting(board: &Board, report: Option<Vec<u8>>) {
    let mut known = LIGHTING.lock().unwrap_or_else(PoisonError::into_inner);
    known.retain(|(product_id, _)| *product_id != board.product_id);
    known.extend(report.map(|report| (board.product_id, report)));
}

fn lighting_of(board: &Board) -> Option<Vec<u8>> {
    let known = LIGHTING.lock().unwrap_or_else(PoisonError::into_inner);
    known
        .iter()
        .find(|(product_id, _)| *product_id == board.product_id)
        .map(|(_, report)| report.clone())
}

#[cfg(test)]
mod other_tests;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::fake::SimulatedApex;

    fn output(bytes: &[u8]) -> Vec<u8> {
        let mut report = vec![0u8; 1 + OUTPUT_LEN];
        report[1..=bytes.len()].copy_from_slice(bytes);
        report
    }

    fn feature(bytes: &[u8]) -> Vec<u8> {
        let mut report = vec![0u8; 1 + FEATURE_LEN];
        report[1..=bytes.len()].copy_from_slice(bytes);
        report
    }

    #[test]
    fn each_led_index_is_one_key() {
        let usages: BTreeSet<u8> = TKL_GEN3.leds().filter_map(|led| TKL_GEN3.usage_of(led)).collect();
        assert_eq!((TKL_GEN3.leds().count(), usages.len()), (87, 87));
        assert!(TKL_GEN3.leds().all(|led| KeyColours::default().get(led).is_some()));
        assert_eq!(TKL_GEN3.usage_of(0x70), Some(0xE0));
        assert_eq!(TKL_GEN3.usage_of(0x79), Some(0xFB));
        for none in [0x00, 0x03, 0x46, 0x53, 0x65, 0x7A, 0xE0] {
            assert_eq!(TKL_GEN3.usage_of(none), None, "{none:02X}");
        }
    }

    #[test]
    fn shows_every_key_and_gives_the_lighting_back() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let mut colours = KeyColours::uniform(Rgb::new(0x20, 0x20, 0x20));
        colours.set(0x04, Rgb::new(0xFF, 0, 0));
        colours.set(0x70, Rgb::new(0, 0xFF, 0));
        apex.show(&colours, 3).unwrap();
        let keyboard = apex.transport();
        assert!(keyboard.direct);
        assert_eq!(keyboard.keys.len(), 87);
        assert_eq!(keyboard.keys[&0x04], Rgb::new(0xFF, 0, 0));
        assert_eq!(keyboard.keys[&0xE0], Rgb::new(0, 0xFF, 0));
        assert_eq!(keyboard.keys[&0xFB], Rgb::new(0x20, 0x20, 0x20));

        // Dimmed, then off.
        apex.show(&colours, 1).unwrap();
        assert_eq!(apex.transport().keys[&0x04], Rgb::new(32, 0, 0));
        apex.show(&colours, 0).unwrap();
        assert!(apex.transport().keys.values().all(|colour| *colour == Rgb::BLACK));

        apex.release().unwrap();
        assert!(!apex.transport().direct && apex.transport().keys.is_empty());
        assert!(apex.transport().unknown.is_empty());
    }

    #[test]
    fn the_key_left_of_enter_is_lit_under_both_its_usages() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let blue = Rgb::new(0, 0, 0xFF);
        let mut colours = KeyColours::default();
        colours.set(ISO_HASH, blue);
        apex.show(&colours, 3).unwrap();
        assert_eq!(apex.transport().keys[&US_BACKSLASH], blue);
        assert_eq!(apex.transport().keys[&ISO_HASH], blue);
    }

    #[test]
    fn reads_what_the_keyboard_says_of_itself() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        // Left by another program: skipped.
        apex.transport_mut().say(&[0xF2, 0x00, 0x02]);
        assert_eq!(apex.firmware().unwrap().as_deref(), Some("1.19.7"));
        assert_eq!(apex.layout().unwrap(), Some(1));
        assert_eq!(apex.region().unwrap(), Some(6));
        // It misses a question now and then.
        apex.transport_mut().missed = 2;
        assert_eq!(apex.firmware().unwrap().as_deref(), Some("1.19.7"));
        apex.transport_mut().silent = true;
        assert!(matches!(apex.firmware(), Err(Error::Timeout(0x90))));
    }

    #[test]
    fn brightness_keeps_a_colour_alive() {
        let faint = Rgb::new(1, 0, 0xFF);
        assert_eq!(dimmed(faint, 3), faint);
        assert_eq!(dimmed(faint, 1), Rgb::new(1, 0, 32));
        assert_eq!(dimmed(faint, 0), Rgb::BLACK);
    }

    #[test]
    fn sets_depths_actions_and_the_screen() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let mut tuning = apex.read_profile(0).unwrap().tuning(&TKL_GEN3);
        tuning.keys.insert(
            0x1A,
            KeyDepth {
                press: 5,
                rapid: Some(1),
                shield: true,
                second: Some(38),
            },
        );
        tuning.tap = true;
        tuning.pairs = vec![TapPair {
            first: 0x04,
            second: 0x07,
            mode: 2,
            both: false,
        }];
        apex.tune(&tuning).unwrap();
        assert_eq!(apex.transport().ram.tuning(&TKL_GEN3), tuning);

        let mut actions = apex.actions(Layer::Fn).unwrap();
        assert_eq!(actions[&0x45], Action::Keyboard([4, 1, 0, 0]));
        actions.insert(0x04, Action::Media(0xCD));
        apex.set_actions(Layer::Fn, &actions).unwrap();
        apex.set_actions(Layer::Second, &[(0x1A, Action::Keys([0xE1, 0x1A, 0, 0]))].into())
            .unwrap();
        apex.set_fn_key(0x65).unwrap_err();
        apex.set_fn_key(0xE7).unwrap();
        assert_eq!(apex.actions(Layer::Fn).unwrap(), actions);
        assert_eq!(
            apex.actions(Layer::Second).unwrap()[&0x1A],
            Action::Keys([0xE1, 0x1A, 0, 0])
        );
        assert_eq!(apex.transport().ram.fn_key(), 0xE7);

        apex.show_screen(&[0xAA; SCREEN_LEN]).unwrap();
        assert_eq!(apex.transport().screen, Some([0xAA; SCREEN_LEN]));
        apex.release_screen().unwrap();
        assert_eq!(apex.transport().screen, None);

        // A replug brings its own profile back: nothing was written to its memory.
        assert_eq!(apex.transport().erased, 0);
        apex.transport_mut().replug();
        assert_eq!(apex.actions(Layer::Fn).unwrap()[&0x04], Action::Own);
        assert!(apex.transport().unknown.is_empty());
    }

    #[test]
    fn asks_again_when_the_keyboard_answers_something_else() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        apex.transport_mut().stale_answers = 6;
        assert_eq!(apex.actions(Layer::Normal).unwrap().len(), 91);
        apex.transport_mut().stale_answers = 100;
        assert!(matches!(apex.actions(Layer::Normal), Err(Error::Timeout(0xB6))));
    }

    /// Whatever is not listed is refused, whatever the kind of report; what writes to the
    /// keyboard's memory is told apart.
    #[test]
    fn only_listed_reports_are_allowed() {
        use Access::{Flash, Read, Volatile};
        let of_output = |bytes: &[u8]| access(&TKL_GEN3, Kind::Output, &output(bytes));
        let of_feature = |bytes: &[u8]| access(&TKL_GEN3, Kind::Feature, &feature(bytes));
        for command in 0..=u8::MAX {
            let expected = match command {
                0x41 | 0x4B => Some(Volatile),
                0x90 | 0xF2 | 0xF5 => Some(Read),
                0xB1 => Some(Flash),
                0xB2 => Some(Volatile),
                _ => None,
            };
            assert_eq!(of_output(&[command]), expected, "output {command:02X}");
            let expected = (command == 0x40).then_some(Volatile);
            assert_eq!(
                of_feature(&[command, 1, 0x04, 1, 2, 3]).filter(|_| command != 0xB6),
                expected,
                "feature {command:02X}"
            );
            // The families of settings: only the documented ones.
            assert_eq!(
                of_output(&[0x38, command]).is_some(),
                matches!(command, 0x66 | 0x67),
                "output 38 {command:02X}"
            );
            assert_eq!(
                of_feature(&[0x38, command, 68]).is_some(),
                matches!(command, 0x61 | 0x62 | 0x65),
                "feature 38 {command:02X}: 83 writes the screen to its memory"
            );
            // Its memory: the five profiles only.
            let profile = (0x80..=0x84).contains(&command);
            assert_eq!(of_output(&[0x02, 0x01, command]), profile.then_some(Flash));
            assert_eq!(
                of_feature(&[0x03, 0x01, command, 1, 0, 0, 0, 0, 0, 9]),
                profile.then_some(Flash)
            );
            assert_eq!(of_feature(&[0x83, 0x01, command, 1, 0]), profile.then_some(Read));
        }
        assert_eq!(of_output(&[0x75, 6]), None, "the region");
        assert_eq!(of_output(&[0xB2, 5]), None, "no sixth profile");
        assert_eq!(of_output(&[0x90, 0x01]), None, "data after the command");
        assert_eq!(
            access(&TKL_GEN3, Kind::Output, &output(&[0x41])[..20]),
            None,
            "too short"
        );
        assert_eq!(of_feature(&[0x40, 0]), None, "no key");
        assert_eq!(of_feature(&[0x40, 92]), None, "too many keys");
        assert_eq!(of_feature(&[0x40, 1, 4, 1, 2, 3, 9]), None, "data after the keys");
        // Outside the profile.
        assert_eq!(of_feature(&[0x83, 0x01, 0x80, 1, 0, 0x24, 0x30]), None);
        assert_eq!(of_feature(&[0x83, 0x01, 0x80, 0xF5, 1]), None, "too long");
        assert_eq!(access(&TKL_GEN3, Kind::Feature, &[0x00, 0x40]), None, "too short");
        assert_eq!(access(&TKL_GEN3, Kind::Output, &[]), None);
    }
}
