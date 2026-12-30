//! Mice of the RongYuan platform (USB vendor 3151): Attack Shark X3 Pro, R2 and R3, Ajazz AJ159
//! Apex and AJ179 Pro, Lingbao M5 Pro, Angry Miao Infinity .100, set by programs such as "Attack Shark Driver v4".
//!
//! Written from public descriptions of the protocol, none of whose code is used:
//! OpenMouse-Project/mouse-protocol (AGPL-3.0; an X3 Pro answered every read there),
//! lucasbrito-wdt/attack-shark-configurator (GPL-3.0; read from the maker's software) and
//! dniminenn/sharkfin (GPL-3.0; macros of the same maker's keyboards). An X3 Pro (3015) said what
//! it is to Rigsapp; **its settings were not read nor written yet.**
//!
//! Everything goes through one feature report of 64 bytes, without a report ID, on the vendor
//! collection FFFF:0002 of USB interface 2: byte 0 is the command, bytes 1 to 6 its arguments,
//! byte 7 a checksum of the seven before, the data from byte 8. A question is sent, then the
//! same report is read back. A short answer is the question with its value put in, so a value of
//! 0 is the very question, as when it is not understood: the profile in use, 0 for most, is read
//! in the settings block rather than by its own command. Through its receiver, the mouse is
//! reached by a few commands of the receiver's own (`Link::Receiver`).
//!
//! One model has two circuits, with other commands ([`Dialect`]). The USB IDs do not tell them
//! apart, nor one model from another: only the number the mouse gives itself does
//! ([`BlockMouse::identify`]).
//!
//! The mouse keeps every setting it is given: there is no "until it is unplugged" here. A write
//! needs a [`Backup`] of the mouse, changes only what differs, and is read back.

use std::fmt;
use std::thread;
use std::time::Duration;

use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList};
use crate::transport::{Transport, TransportError};

mod backup;
pub mod config;
pub mod macros;

pub use backup::Backup;
pub use config::{Action, Config, Delay, MAX_STAGES, RATES, SLOTS, Stage};

pub const VENDOR: u16 = 0x3151;
pub const USAGE_PAGE: u16 = 0xFFFF;
pub const USAGE: u16 = 0x0002;
const INTERFACE: i32 = 2;

/// The report, without the report ID.
pub const REPORT_LEN: usize = 64;
pub type Block = [u8; REPORT_LEN];

/// USB IDs of the receivers. Which one comes with which mouse is not known for all: 402D
/// and 503D were seen with an X3 Pro (503D with an R2 and a Fantech WG14P too, which is not
/// known here), 5007 and 5045 with other mice of the platform.
const RECEIVERS: [u16; 4] = [0x402D, 0x503D, 0x5007, 0x5045];
/// USB IDs of the mice by their cable.
const CABLES: [u16; 4] = [0x4026, 0x402A, 0x503A, 0x5043];

/// How long after a question its answer is read, and between two tries.
const READ_PAUSE: Duration = Duration::from_millis(10);
/// The mouse stores what it was given.
const STORE_PAUSE: Duration = Duration::from_millis(100);
/// Between two looks at the receiver's state.
const RELAY_PAUSE: Duration = Duration::from_millis(50);
const RELAY_TRIES: usize = 12;
const READ_TRIES: usize = 4;
/// How often a question is asked again through a receiver, which loses some.
const ASK_TRIES: usize = 3;
/// Where the settings block of both dialects says which profile is in use.
const OPTIONS_PROFILE: usize = 8;

/// The two command sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// Most settings in one block, read and written whole.
    Block,
    /// A command for each setting.
    Single,
}

/// A model, by the number it gives itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub id: u32,
    pub dialect: Dialect,
    pub min_dpi: u16,
    pub max_dpi: u16,
    pub dpi_step: u16,
    /// How high it may be lifted before its sensor stops, in tenths of a millimetre, in the
    /// order of the mouse's numbers.
    pub lift_offs: &'static [u8],
    /// Its number of DPI stages never changes: those not in use are at 0.
    pub empty_stages: bool,
    /// The mouse's own profiles, as the maker's software offers them.
    pub profiles: u8,
    /// It keeps macros, in a way that is known.
    pub macros: bool,
    /// Where some of its settings are is Angry Miao's own (see [`config`]).
    pub infinity: bool,
}

/// PixArt PAW3395.
const P3395: Model = Model {
    id: 0,
    dialect: Dialect::Block,
    min_dpi: 50,
    max_dpi: 26_000,
    dpi_step: 50,
    lift_offs: &[10, 20],
    empty_stages: false,
    profiles: 5,
    macros: true,
    infinity: false,
};
/// PixArt PAW3950.
const P3950: Model = Model {
    max_dpi: 42_000,
    lift_offs: &[7, 10, 20],
    ..P3395
};

/// Which device file each number belongs to is said there (`runtime_ids`).
const MODELS: [Model; 12] = [
    // Attack Shark X3 Pro.
    Model { id: 1660, ..P3395 },
    Model {
        id: 3015,
        dialect: Dialect::Single,
        ..P3395
    },
    // Attack Shark R2.
    Model { id: 1893, ..P3950 },
    Model { id: 3009, ..P3950 },
    // Attack Shark R3.
    Model { id: 1643, ..P3395 },
    Model { id: 3485, ..P3395 },
    Model { id: 3309, ..P3950 },
    Model { id: 3310, ..P3950 },
    // Ajazz AJ159 Apex.
    Model {
        id: 1755,
        empty_stages: true,
        ..P3950
    },
    // Ajazz AJ179 Pro.
    Model {
        id: 1851,
        empty_stages: true,
        ..P3395
    },
    // Lingbao M5 Pro.
    Model { id: 2285, ..P3395 },
    // Angry Miao Infinity .100. Its software says low, medium and high: the heights are those of
    // its sensor in other mice.
    Model {
        id: 2222,
        max_dpi: 30_000,
        profiles: 2,
        macros: false,
        infinity: true,
        ..P3950
    },
];

impl Model {
    pub fn of(id: u32) -> Option<Self> {
        MODELS.into_iter().find(|model| model.id == id)
    }
}

/// How the mouse is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Cable,
    Receiver,
}

#[derive(Debug)]
pub enum Error {
    Transport(TransportError),
    /// The receiver says that its mouse is asleep, switched off or out of range.
    Asleep,
    /// Nothing usable came back for this command; how what came back begins, if anything did.
    NoAnswer(u8, Option<[u8; 9]>),
    /// The mouse says it is this model, which Rigsapp does not know.
    UnknownModel(u32),
    /// Rigsapp never sends this command.
    Blocked(u8),
    /// A value the mouse does not take.
    Refused(String),
    /// Read back, the settings are not those written.
    NotKept(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => write!(f, "{error}"),
            Self::Asleep => f.write_str("the mouse does not answer: asleep, switched off or out of range (move it)"),
            Self::NoAnswer(command, None) => write!(f, "the mouse did not answer request 0x{command:02X}"),
            Self::NoAnswer(command, Some(heard)) => {
                write!(
                    f,
                    "the mouse did not answer request 0x{command:02X} (it said {heard:02X?})"
                )
            }
            Self::UnknownModel(id) => write!(f, "mouse model {id} is not known"),
            Self::Blocked(command) => write!(f, "request 0x{command:02X} is not one Rigsapp may send"),
            Self::Refused(why) => f.write_str(why),
            Self::NotKept(what) => write!(f, "the mouse did not keep the change ({what})"),
        }
    }
}

impl std::error::Error for Error {}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

/// What a command does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    /// Kept in the mouse: only sent by [`BlockMouse::write`] and what is around it.
    Store,
}

/// The commands Rigsapp may send, by name.
mod command {
    // The receiver's own.
    pub const RELAY_STATE: u8 = 0xF7;
    pub const RELAY_TARGET: u8 = 0xF6;
    pub const RELAY_READ: u8 = 0xFC;
    /// Arguments of `RELAY_TARGET`.
    pub const MOUSE: u8 = 5;
    pub const NOBODY: u8 = 0;

    pub const IDENTITY: u8 = 0x8F;

    pub mod block {
        pub const FIRMWARE: u8 = 0x80;
        /// Asked of the Infinity only.
        pub const PROFILE: u8 = 0x85;
        pub const OPTIONS: u8 = 0xD3;
        pub const DPI: u8 = 0xD4;
        pub const KEYS: u8 = 0xD0;
        pub const MACRO: u8 = 0x96;
        pub const SET_PROFILE: u8 = 0x05;
        pub const SET_OPTIONS: u8 = 0x53;
        pub const SET_DPI: u8 = 0x54;
        pub const SET_KEY: u8 = 0x50;
        pub const SET_MACRO: u8 = 0x16;
    }

    pub mod single {
        pub const OPTIONS: u8 = 0x9F;
        pub const DPI: u8 = 0x90;
        pub const KEYS: u8 = 0x81;
        pub const MACRO: u8 = 0x83;
        pub const SET_KEY: u8 = 0x00;
        pub const SET_PROFILE: u8 = 0x02;
        pub const SET_MACRO: u8 = 0x03;
        pub const SET_DPI: u8 = 0x10;
    }
}
use command::{block, single};

/// Whether Rigsapp may send `command` to a mouse of this dialect, and what it does; `None`:
/// never (reset, pairing, firmware…). The same number is not the same command in both.
pub fn access(dialect: Option<Dialect>, command: u8) -> Option<Access> {
    match (dialect, command) {
        (_, command::RELAY_STATE | command::RELAY_TARGET | command::RELAY_READ | command::IDENTITY) => {
            Some(Access::Read)
        }
        (
            Some(Dialect::Block),
            block::FIRMWARE | block::PROFILE | block::OPTIONS | block::DPI | block::KEYS | block::MACRO,
        )
        | (Some(Dialect::Single), single::OPTIONS | single::DPI | single::KEYS | single::MACRO) => Some(Access::Read),
        (
            Some(Dialect::Block),
            block::SET_PROFILE | block::SET_OPTIONS | block::SET_DPI | block::SET_KEY | block::SET_MACRO,
        )
        | (Some(Dialect::Single), single::SET_KEY | single::SET_PROFILE | single::SET_MACRO | single::SET_DPI) => {
            Some(Access::Store)
        }
        (Some(Dialect::Single), _) if config::SINGLE_SETS.iter().any(|(_, _, set)| *set == command) => {
            Some(Access::Store)
        }
        _ => None,
    }
}

/// The command and its arguments (bytes 0 to 6), the checksum, then the data.
fn request(arguments: &[u8], data: &[u8]) -> Block {
    let mut report = [0; REPORT_LEN];
    report[..arguments.len()].copy_from_slice(arguments);
    let sum = report[..7].iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
    report[7] = 0xFF - sum;
    report[8..8 + data.len()].copy_from_slice(data);
    report
}

/// What the receiver says of its mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relay {
    pub online: bool,
    /// Its battery in %, when it says one. Whether it charges is not said.
    pub battery: Option<u8>,
    can_send: bool,
    can_read: bool,
}

/// What the mouse says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub id: u32,
    /// The whole answer, for a report on a mouse that Rigsapp does not know.
    pub raw: [u8; 16],
}

/// A mouse, or the receiver of one.
pub struct BlockMouse<T> {
    transport: T,
    link: Link,
    model: Option<Model>,
    pause: fn(Duration),
}

impl<T: Transport> BlockMouse<T> {
    pub fn new(transport: T, link: Link) -> Self {
        Self {
            transport,
            link,
            model: None,
            pause: thread::sleep,
        }
    }

    /// For the tests: a simulated mouse needs no time.
    #[cfg(any(test, feature = "fake"))]
    pub fn new_without_pauses(transport: T, link: Link) -> Self {
        Self {
            pause: |_| {},
            ..Self::new(transport, link)
        }
    }

    #[cfg(any(test, feature = "fake"))]
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    pub fn link(&self) -> Link {
        self.link
    }

    fn send(&mut self, report: &Block, expected: Access) -> Result<(), Error> {
        if access(self.model.map(|model| model.dialect), report[0]) != Some(expected) {
            return Err(Error::Blocked(report[0]));
        }
        let mut bytes = [0; REPORT_LEN + 1];
        bytes[1..].copy_from_slice(report);
        Ok(self.transport.send_feature(&bytes)?)
    }

    fn receive(&mut self) -> Result<Block, Error> {
        let mut report = [0; REPORT_LEN];
        let bytes = self.transport.read_feature(0)?;
        let length = bytes.len().min(REPORT_LEN);
        report[..length].copy_from_slice(&bytes[..length]);
        Ok(report)
    }

    /// The receiver's state; asks nothing of the mouse.
    pub fn relay(&mut self) -> Result<Relay, Error> {
        let mut state = [0; REPORT_LEN];
        state[0] = command::RELAY_STATE;
        self.send(&state, Access::Read)?;
        (self.pause)(READ_PAUSE);
        let answer = self.receive()?;
        Ok(Relay {
            // Nothing at all is no state: a receiver that says nothing has no mouse.
            online: answer[4] == 0 && answer != [0; REPORT_LEN],
            battery: Some(answer[2]).filter(|level| (1..=100).contains(level)),
            can_send: answer[5] == 1,
            can_read: answer[0] == 1,
        })
    }

    fn wait_relay(&mut self, command: u8, ready: fn(&Relay) -> bool) -> Result<(), Error> {
        for _ in 0..RELAY_TRIES {
            let state = self.relay()?;
            if !state.online {
                return Err(Error::Asleep);
            }
            if ready(&state) {
                return Ok(());
            }
            (self.pause)(RELAY_PAUSE);
        }
        Err(Error::NoAnswer(command, None))
    }

    /// Whom the receiver passes the next commands to.
    fn target(&mut self, who: u8) -> Result<(), Error> {
        let mut target = [0; REPORT_LEN];
        target[..2].copy_from_slice(&[command::RELAY_TARGET, who]);
        self.send(&target, Access::Read)
    }

    /// Sends a command to the mouse, by its receiver if it is behind one.
    fn deliver(&mut self, report: &Block, expected: Access) -> Result<(), Error> {
        if self.link == Link::Receiver {
            self.wait_relay(report[0], |state| state.can_send)?;
            self.target(command::MOUSE)?;
            (self.pause)(READ_PAUSE);
        }
        self.send(report, expected)
    }

    /// Asks the mouse, and returns its answer. Every answer starts with its command, but for
    /// the buttons and the macros (`echo` false).
    fn ask(&mut self, arguments: &[u8], echo: bool) -> Result<Block, Error> {
        let mut tries = 0;
        loop {
            tries += 1;
            match self.ask_once(arguments, echo) {
                // Nothing at all: the receiver lost it. Its relay is let go, then asked again.
                Err(Error::NoAnswer(_, None)) if echo && self.link == Link::Receiver && tries < ASK_TRIES => {
                    self.target(command::NOBODY)?;
                    (self.pause)(RELAY_PAUSE);
                }
                answer => return answer,
            }
        }
    }

    fn ask_once(&mut self, arguments: &[u8], echo: bool) -> Result<Block, Error> {
        let question = request(arguments, &[]);
        let mut heard = None;
        self.deliver(&question, Access::Read)?;
        for _ in 0..READ_TRIES {
            (self.pause)(READ_PAUSE);
            if self.link == Link::Receiver {
                match self.wait_relay(question[0], |state| state.can_read) {
                    // Nothing more comes: what came before is all there is.
                    Err(Error::NoAnswer(..)) if heard.is_some() => break,
                    ready => ready?,
                }
                let mut read = [0; REPORT_LEN];
                read[0] = command::RELAY_READ;
                self.send(&read, Access::Read)?;
                (self.pause)(READ_PAUSE);
            }
            let answer = self.receive()?;
            // By cable, the question itself comes back until the mouse has answered; later too, if
            // it does not know it.
            if answer != question && answer != [0; REPORT_LEN] && (!echo || answer[0] == question[0]) {
                return Ok(answer);
            }
            if answer != [0; REPORT_LEN] {
                let mut start = [0; 9];
                start.copy_from_slice(&answer[..9]);
                heard = Some(start);
                if answer == question && self.link == Link::Receiver {
                    break;
                }
            }
        }
        Err(Error::NoAnswer(question[0], heard))
    }

    /// Gives the mouse a setting, which it keeps.
    fn store(&mut self, arguments: &[u8], data: &[u8]) -> Result<(), Error> {
        self.deliver(&request(arguments, data), Access::Store)?;
        (self.pause)(STORE_PAUSE);
        Ok(())
    }

    /// Asks the mouse what it is. Nothing else is asked or sent before.
    pub fn identity(&mut self) -> Result<Identity, Error> {
        let answer = self.ask(&[command::IDENTITY], true)?;
        let mut raw = [0; 16];
        raw.copy_from_slice(&answer[..16]);
        Ok(Identity {
            id: u32::from_le_bytes([answer[1], answer[2], answer[3], answer[4]]),
            raw,
        })
    }

    /// The model, from what the mouse says it is; its own commands may be sent from then on.
    pub fn identify(&mut self) -> Result<Model, Error> {
        let id = self.identity()?.id;
        let model = Model::of(id).ok_or(Error::UnknownModel(id))?;
        self.model = Some(model);
        Ok(model)
    }

    fn known_model(&mut self) -> Result<Model, Error> {
        match self.model {
            Some(model) => Ok(model),
            None => self.identify(),
        }
    }

    fn known_dialect(&mut self) -> Result<Dialect, Error> {
        self.known_model().map(|model| model.dialect)
    }

    /// "3.00".
    pub fn firmware(&mut self) -> Result<String, Error> {
        let (low, high) = match self.known_dialect()? {
            Dialect::Block => {
                let answer = self.ask(&[block::FIRMWARE], true)?;
                (answer[1], answer[2])
            }
            Dialect::Single => {
                let raw = self.identity()?.raw;
                (raw[5], raw[6])
            }
        };
        Ok(format!("{high:X}.{low:02X}"))
    }

    /// The settings block.
    fn read_options(&mut self) -> Result<Block, Error> {
        match self.known_dialect()? {
            Dialect::Block => self.ask(&[block::OPTIONS], true),
            Dialect::Single => self.ask(&[single::OPTIONS], true),
        }
    }

    /// The profile in use (from 0).
    pub fn profile(&mut self) -> Result<u8, Error> {
        let options = self.read_options()?;
        self.profile_in(&options)
    }

    /// The profile in use, from the settings block just read.
    fn profile_in(&mut self, options: &Block) -> Result<u8, Error> {
        if !self.known_model()?.infinity {
            return Ok(options[OPTIONS_PROFILE]);
        }
        // Nobody saw that byte change on the Infinity, whose software asks by the command.
        match self.ask(&[block::PROFILE], true) {
            Ok(answer) => Ok(answer[1]),
            // The question itself: profile 0.
            Err(Error::NoAnswer(_, Some(heard))) if heard[..] == request(&[block::PROFILE], &[])[..9] => Ok(0),
            Err(error) => Err(error),
        }
    }

    /// Everything Rigsapp sets, of the profile in use.
    pub fn read(&mut self) -> Result<Config, Error> {
        let model = self.known_model()?;
        let options = self.read_options()?;
        let profile = self.profile_in(&options)?;
        let dpi = self.read_dpi(profile)?;
        let actions = self.read_actions(profile)?;
        Config::new(model, profile, options, dpi, actions).map_err(Error::Refused)
    }

    fn read_dpi(&mut self, profile: u8) -> Result<Block, Error> {
        let command = match self.known_dialect()? {
            Dialect::Block => block::DPI,
            Dialect::Single => single::DPI,
        };
        self.ask(&[command, profile], true)
    }

    fn read_actions(&mut self, profile: u8) -> Result<[Action; SLOTS], Error> {
        // The 16 places in one answer, without the command before them.
        let question: &[u8] = match self.known_dialect()? {
            Dialect::Block => &[block::KEYS, profile],
            Dialect::Single => &[single::KEYS, profile, 1],
        };
        let mut bytes = self.ask(question, false)?;
        // No action begins so high: this answers an earlier question.
        if bytes[0] >= 0x80 {
            bytes = self.ask(question, false)?;
        }
        if bytes[0] >= 0x80 {
            let mut start = [0; 9];
            start.copy_from_slice(&bytes[..9]);
            return Err(Error::NoAnswer(question[0], Some(start)));
        }
        let mut actions = [Action::default(); SLOTS];
        for (action, bytes) in actions.iter_mut().zip(bytes.chunks_exact(4)) {
            action.0.copy_from_slice(bytes);
        }
        Ok(actions)
    }

    /// The macro in place `index`, as the mouse keeps it.
    pub fn read_macro(&mut self, index: u8) -> Result<Vec<u8>, Error> {
        let command = match self.known_dialect()? {
            Dialect::Block => block::MACRO,
            Dialect::Single => single::MACRO,
        };
        let mut bytes = Vec::new();
        for page in 0..macros::PAGES {
            let answer = match self.ask(&[command, index, page], false) {
                Ok(answer) => answer,
                // A page of zeros looks like no answer.
                Err(Error::NoAnswer(..)) => [0; REPORT_LEN],
                Err(error) => return Err(error),
            };
            // Some answer with the page alone, others after the command.
            let data = if answer[0] == command && answer[1] == index {
                &answer[8..]
            } else {
                &answer[..macros::PAGE_LEN]
            };
            bytes.extend_from_slice(&data[..macros::PAGE_LEN]);
            if macros::ended(&bytes) {
                break;
            }
        }
        Ok(bytes)
    }

    /// The places of the macros that buttons play, in any profile.
    pub fn macros_played(&mut self) -> Result<Vec<u8>, Error> {
        let mut played = Vec::new();
        for profile in 0..self.known_model()?.profiles {
            match self.read_actions(profile) {
                Ok(actions) => played.extend(actions.iter().filter_map(|action| action.macro_index())),
                // This mouse has fewer profiles.
                Err(Error::NoAnswer(..)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(played)
    }

    /// All that Rigsapp may change in the mouse, for a backup file: what the profiles say, and
    /// the macros their buttons play.
    pub fn back_up(&mut self) -> Result<Backup, Error> {
        let config = self.read()?;
        let mut backup = Backup::of(&config);
        let mut played: Vec<u8> = Vec::new();
        for profile in 0..self.known_model()?.profiles {
            // A profile this mouse does not have is not in the file; the one in use must be.
            let read = self
                .read_dpi(profile)
                .and_then(|dpi| Ok((dpi, self.read_actions(profile)?)));
            match read {
                Ok((dpi, actions)) => {
                    played.extend(actions.iter().filter_map(|action| action.macro_index()));
                    backup.add_profile(profile, dpi, actions);
                }
                Err(Error::NoAnswer(..)) if profile != config.profile() => {}
                Err(error) => return Err(error),
            }
        }
        played.sort_unstable();
        played.dedup();
        for index in played {
            backup.macros.push((index, self.read_macro(index)?));
        }
        Ok(backup)
    }

    /// Writes what differs between `before` (just read from the mouse) and `after`, then reads
    /// it all again. The backup proves that one was made: it must be of this model.
    pub fn write(&mut self, before: &Config, after: &Config, backup: &Backup) -> Result<Config, Error> {
        let dialect = self.known_dialect()?;
        if backup.dialect() != dialect || after.dialect() != dialect || before.dialect() != dialect {
            return Err(Error::Refused("the settings are of another model".to_owned()));
        }
        let profile = before.profile();
        if after.profile() != profile || self.profile()? != profile {
            return Err(Error::Refused("the mouse changed profile meanwhile".to_owned()));
        }
        if before.options() != after.options() {
            match dialect {
                Dialect::Block => self.store(&[block::SET_OPTIONS], &after.options_to_write()[8..])?,
                Dialect::Single => {
                    for (arguments, length) in after.single_sets(before) {
                        self.store(&arguments[..length], &[])?;
                    }
                }
            }
        }
        if before.dpi() != after.dpi() {
            let command = match dialect {
                Dialect::Block => block::SET_DPI,
                Dialect::Single => single::SET_DPI,
            };
            let dpi = after.dpi();
            // The Infinity's is always that of the profile in use.
            let of = if after.model().infinity { 0 } else { profile };
            self.store(&[command, of, dpi[2], dpi[3]], &dpi[8..])?;
        }
        for (slot, (was, now)) in (0_u8..).zip(before.actions().iter().zip(after.actions())) {
            if was != now {
                match dialect {
                    Dialect::Block => self.store(&[block::SET_KEY, profile, slot], &now.0)?,
                    Dialect::Single => self.store(&[single::SET_KEY, slot], &now.0)?,
                }
            }
        }
        let read = self.read()?;
        after.check_kept(&read).map_err(Error::NotKept)?;
        Ok(read)
    }

    /// Stores a macro in place `index`, and reads it back.
    pub fn write_macro(&mut self, index: u8, bytes: &[u8], backup: &Backup) -> Result<(), Error> {
        let Model { dialect, macros, .. } = self.known_model()?;
        if backup.dialect() != dialect {
            return Err(Error::Refused("the backup is of another model".to_owned()));
        }
        if !macros {
            return Err(Error::Refused("this mouse keeps no macro Rigsapp knows".to_owned()));
        }
        let mut whole = bytes.to_vec();
        if whole.len() > macros::MAX_LEN {
            return Err(Error::Refused("this macro is too long for the mouse".to_owned()));
        }
        // The end, on the last page too.
        whole.resize((whole.len() + 4).next_multiple_of(macros::PAGE_LEN), 0);
        let command = match dialect {
            Dialect::Block => block::SET_MACRO,
            Dialect::Single => single::SET_MACRO,
        };
        let pages = whole.chunks(macros::PAGE_LEN).count();
        for (page, data) in whole.chunks(macros::PAGE_LEN).enumerate() {
            let last = u8::from(page + 1 == pages);
            let page = u8::try_from(page).unwrap_or(u8::MAX);
            self.store(&[command, index, page, 56, last], data)?;
        }
        let read = self.read_macro(index)?;
        if read.get(..bytes.len()) != Some(bytes) || !macros::ended(&read) {
            return Err(Error::NotKept("the macro"));
        }
        Ok(())
    }

    /// Puts another of the mouse's profiles in use, as its own profile button does.
    pub fn use_profile(&mut self, profile: u8) -> Result<(), Error> {
        let model = self.known_model()?;
        if profile >= model.profiles {
            return Err(Error::Refused(format!("there is no profile {}", profile + 1)));
        }
        let command = match model.dialect {
            Dialect::Block => block::SET_PROFILE,
            Dialect::Single => single::SET_PROFILE,
        };
        // Angry Miao's software says how many there are too.
        let count = if model.infinity { model.profiles } else { 0 };
        self.store(&[command, profile, count], &[])?;
        if self.profile()? != profile {
            return Err(Error::NotKept("the profile in use"));
        }
        Ok(())
    }
}

/// Where a mouse of the platform, or its receiver, can be reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEndpoint {
    pub product_id: u16,
    pub link: Link,
    pub path: String,
    /// The USB device: see [`Collection::instance`].
    pub instance: String,
}

impl BlockEndpoint {
    fn of(collection: &Collection) -> Option<Self> {
        let link = if RECEIVERS.contains(&collection.product_id) {
            Link::Receiver
        } else if CABLES.contains(&collection.product_id) {
            Link::Cable
        } else {
            return None;
        };
        is_control(collection).then(|| Self {
            product_id: collection.product_id,
            link,
            path: collection.path.clone(),
            instance: collection.instance().to_owned(),
        })
    }

    pub fn open(&self) -> Result<BlockMouse<HidTransport>, Error> {
        let transport = HidTransport::open(&[CollectionSpec {
            path: &self.path,
            output_report_ids: &[0],
        }])?;
        Ok(BlockMouse::new(transport, self.link))
    }
}

/// Whether this is the collection the commands go through.
pub fn is_control(collection: &Collection) -> bool {
    collection.vendor_id == VENDOR
        && (collection.usage_page, collection.usage) == (USAGE_PAGE, USAGE)
        && collection.interface_number == INTERFACE
}

/// The mice and receivers of the platform plugged in, among the devices in `list`. Many
/// keyboards have the same USB vendor ID: those are left out, by their product ID.
pub fn find_endpoints(list: &HidList) -> Vec<BlockEndpoint> {
    list.collections().filter_map(BlockEndpoint::of).collect()
}

#[cfg(test)]
mod tests;
