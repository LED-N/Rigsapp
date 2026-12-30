mod discovery;

use std::fmt;
use std::time::{Duration, Instant};

pub use discovery::{DongleCollection, DongleEndpoint, collections, find_dongles};

use crate::battery::{BatteryLevel, BatteryReading, BatteryStatus, Charging};
use crate::transport::{Transport, TransportError};

pub const VENDOR_ID: u16 = 0x03F0;

/// How a dongle is spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    CloudIii,
    CloudAlpha,
}

impl Dialect {
    /// The ID of its reports, both ways.
    pub const fn report_id(self) -> u8 {
        match self {
            Self::CloudIii => REPORT_ID,
            Self::CloudAlpha => alpha::REPORT_ID,
        }
    }

    /// Whether Rigsapp can change the headset's own settings.
    pub const fn has_settings(self) -> bool {
        matches!(self, Self::CloudAlpha)
    }

    /// The request of a read.
    fn read_request(self, command: u8) -> Vec<u8> {
        match self {
            Self::CloudIii => {
                let mut report = vec![0; REPORT_LEN];
                report[..2].copy_from_slice(&[REPORT_ID, command]);
                report
            }
            Self::CloudAlpha => vec![alpha::REPORT_ID, alpha::HEADER, command, 0],
        }
    }

    /// Whether `report` answers `command`.
    fn answers(self, report: &[u8], command: u8) -> bool {
        match self {
            Self::CloudIii => report.starts_with(&[REPORT_ID, command]),
            Self::CloudAlpha => report.starts_with(&[alpha::REPORT_ID, alpha::HEADER, command]) && report.len() > 3,
        }
    }

    /// The commands that read the link, the battery and the charge.
    const fn status_commands(self) -> [u8; 3] {
        match self {
            Self::CloudIii => [command::CONNECTED, command::BATTERY, command::CHARGING],
            Self::CloudAlpha => [alpha::LINK, alpha::BATTERY, alpha::CHARGE],
        }
    }
}

/// A headset Rigsapp knows, by its dongle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub product_id: u16,
    pub name: &'static str,
    pub dialect: Dialect,
}

/// The dongles Rigsapp reads.
pub const DONGLES: &[Model] = &[
    Model {
        product_id: 0x0C9D,
        name: "HyperX Cloud III Wireless",
        dialect: Dialect::CloudIii,
    },
    Model {
        product_id: 0x05B7,
        name: "HyperX Cloud III Wireless",
        dialect: Dialect::CloudIii,
    },
    Model {
        product_id: 0x098D,
        name: "HyperX Cloud Alpha Wireless",
        dialect: Dialect::CloudAlpha,
    },
    Model {
        product_id: 0x1743,
        name: "HyperX Cloud Alpha Wireless",
        dialect: Dialect::CloudAlpha,
    },
    Model {
        product_id: 0x1765,
        name: "HyperX Cloud Alpha Wireless",
        dialect: Dialect::CloudAlpha,
    },
];

/// The USB interface that takes the requests.
pub const INTERFACE: i32 = 3;
/// The Cloud III's reports.
pub const REPORT_ID: u8 = 0x66;
/// The length of a request to a Cloud III, report ID included. (Windows completes the shorter
/// ones of the Cloud Alpha to the size its collection takes.)
pub const REPORT_LEN: usize = 62;

/// How long a reply may take.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);

/// More would mean a flood of reports: give up draining and send anyway.
const MAX_DRAINED: usize = 64;

/// How many times a setting is read back before it is said not to have been taken: it goes
/// through the air to the headset.
const READ_BACKS: usize = 4;
const READ_BACK_PAUSE: Duration = Duration::from_millis(60);

/// The longest automatic switch-off Rigsapp sets, in minutes.
pub const MAX_AUTO_OFF: u8 = 60;

/// The Cloud III's requests (reads), echoed at the start of their reply.
pub mod command {
    pub const CONNECTED: u8 = 0x82;
    pub const BATTERY: u8 = 0x89;
    pub const CHARGING: u8 = 0x8A;
}

/// What the Cloud III's dongle sends unasked.
pub mod event {
    pub const MUTE: u8 = 0x0A;
    pub const CONNECTED: u8 = 0x0B;
    pub const CHARGING: u8 = 0x0C;
    pub const BATTERY: u8 = 0x0D;
}

/// The Cloud Alpha's reports: `21 BB cc vv`.
mod alpha {
    pub const REPORT_ID: u8 = 0x21;
    pub const HEADER: u8 = 0xBB;

    pub const LINK: u8 = 0x03;
    pub const SIDETONE: u8 = 0x05;
    pub const SIDETONE_VOLUME: u8 = 0x06;
    pub const AUTO_OFF: u8 = 0x07;
    pub const MICROPHONE_PLUGGED: u8 = 0x08;
    pub const VOICE_PROMPTS: u8 = 0x09;
    pub const MUTE: u8 = 0x0A;
    pub const BATTERY: u8 = 0x0B;
    pub const CHARGE: u8 = 0x0C;

    pub const SET_SIDETONE: u8 = 0x10;
    pub const SET_AUTO_OFF: u8 = 0x12;
    pub const SET_VOICE_PROMPTS: u8 = 0x13;
    pub const SET_MUTE: u8 = 0x15;

    /// Unasked reports go from here up; requests and their replies stay below.
    pub const FIRST_EVENT: u8 = 0x20;
    pub const SIDETONE_EVENT: u8 = 0x22;
    pub const MUTE_EVENT: u8 = 0x23;
    pub const LINK_EVENT: u8 = 0x24;
    pub const BATTERY_EVENT: u8 = 0x25;
    pub const CHARGE_EVENT: u8 = 0x26;
}

/// The model behind a known dongle.
pub fn model(product_id: u16) -> Option<&'static Model> {
    DONGLES.iter().find(|model| model.product_id == product_id)
}

/// What a report does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    /// Changes a setting of the headset. Whether it keeps it once switched off is not
    /// documented: sent only when the user changes that setting.
    Setting,
}

/// What `report` does, if Rigsapp may send it: `None` for everything else.
///
/// This is the allow-list of this family (principle 5), like `classify` for the Corsair
/// keyboards: what it does not know is refused before it reaches the dongle.
pub fn access(dialect: Dialect, report: &[u8]) -> Option<Access> {
    match (dialect, report) {
        (
            Dialect::CloudIii,
            [
                REPORT_ID,
                command::CONNECTED | command::BATTERY | command::CHARGING,
                rest @ ..,
            ],
        ) if report.len() == REPORT_LEN && rest.iter().all(|&byte| byte == 0) => Some(Access::Read),
        (
            Dialect::CloudAlpha,
            [
                alpha::REPORT_ID,
                alpha::HEADER,
                alpha::LINK
                | alpha::SIDETONE
                | alpha::SIDETONE_VOLUME
                | alpha::AUTO_OFF
                | alpha::MICROPHONE_PLUGGED
                | alpha::VOICE_PROMPTS
                | alpha::MUTE
                | alpha::BATTERY
                | alpha::CHARGE,
                0,
            ],
        ) => Some(Access::Read),
        (
            Dialect::CloudAlpha,
            [
                alpha::REPORT_ID,
                alpha::HEADER,
                alpha::SET_SIDETONE | alpha::SET_VOICE_PROMPTS | alpha::SET_MUTE,
                0 | 1,
            ]
            | [alpha::REPORT_ID, alpha::HEADER, alpha::SET_AUTO_OFF, 0..=MAX_AUTO_OFF],
        ) => Some(Access::Setting),
        _ => None,
    }
}

/// A setting of the headset, and its new value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    /// The user's own voice in the headset.
    Sidetone(bool),
    /// Switches itself off after this many minutes without sound; 0: never.
    AutoOff(u8),
    /// The voice that says "power on", "battery low"…
    VoicePrompts(bool),
    MicrophoneMuted(bool),
}

impl Setting {
    /// The report that sets it.
    fn request(self) -> [u8; 4] {
        let (command, value) = match self {
            Self::Sidetone(on) => (alpha::SET_SIDETONE, u8::from(on)),
            Self::AutoOff(minutes) => (alpha::SET_AUTO_OFF, minutes),
            Self::VoicePrompts(on) => (alpha::SET_VOICE_PROMPTS, u8::from(on)),
            Self::MicrophoneMuted(muted) => (alpha::SET_MUTE, u8::from(muted)),
        };
        [alpha::REPORT_ID, alpha::HEADER, command, value]
    }

    /// The command that reads it back, and what it then says.
    fn read_back(self) -> (u8, Report) {
        match self {
            Self::Sidetone(on) => (alpha::SIDETONE, Report::Sidetone(on)),
            Self::AutoOff(minutes) => (alpha::AUTO_OFF, Report::AutoOff(minutes)),
            Self::VoicePrompts(on) => (alpha::VOICE_PROMPTS, Report::VoicePrompts(on)),
            Self::MicrophoneMuted(muted) => (alpha::MUTE, Report::MicrophoneMuted(muted)),
        }
    }
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let on = |on| if on { "on" } else { "off" };
        match *self {
            Self::Sidetone(value) => write!(f, "sidetone {}", on(value)),
            Self::AutoOff(0) => f.write_str("automatic switch-off never"),
            Self::AutoOff(minutes) => write!(f, "automatic switch-off after {minutes} min"),
            Self::VoicePrompts(value) => write!(f, "voice prompts {}", on(value)),
            Self::MicrophoneMuted(value) => write!(f, "microphone mute {}", on(value)),
        }
    }
}

/// The headset's settings; `None`: it did not say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    pub sidetone: Option<bool>,
    /// As the headset gives it: its range is not known.
    pub sidetone_volume: Option<u8>,
    /// In minutes; 0: never.
    pub auto_off: Option<u8>,
    pub voice_prompts: Option<bool>,
    pub microphone_muted: Option<bool>,
    /// The removable microphone is plugged into the headset.
    pub microphone_plugged: Option<bool>,
}

/// What one report from the dongle says: a reply or an unasked report, read alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// The headset is on and linked to its dongle (`true`), or off or out of range.
    Connected(bool),
    /// The battery's percentage; `None`: the dongle has none to give.
    Battery(Option<u8>),
    Charging(Charging),
    Sidetone(bool),
    SidetoneVolume(u8),
    AutoOff(u8),
    VoicePrompts(bool),
    MicrophoneMuted(bool),
    MicrophonePlugged(bool),
    /// Anything else: an unknown value, another report.
    Other,
}

/// Reads a report from the dongle, report ID first.
pub fn decode(report: &[u8]) -> Report {
    // `*report` matches the slice itself: `[a, b, ..]` needs at least two bytes, like a
    // length check and a `switch` in one.
    match *report {
        [REPORT_ID, command::CONNECTED | event::CONNECTED, state, ..] => match state {
            0 => Report::Connected(false),
            1 => Report::Connected(true),
            _ => Report::Other,
        },
        [REPORT_ID, command::BATTERY | event::BATTERY, high, low, percent, ..] => {
            let usable = (high, low) != (0, 0) && percent <= 100;
            Report::Battery(usable.then_some(percent))
        }
        [REPORT_ID, command::CHARGING | event::CHARGING, state, ..] => Report::Charging(charging(state)),
        [alpha::REPORT_ID, alpha::HEADER, command, value, ref rest @ ..] => decode_alpha(command, value, rest),
        _ => Report::Other,
    }
}

fn charging(state: u8) -> Charging {
    match state {
        0 => Charging::Discharging,
        1 => Charging::Charging,
        2 => Charging::Full,
        other => Charging::Unknown(other),
    }
}

fn decode_alpha(command: u8, value: u8, rest: &[u8]) -> Report {
    let switch = |report: fn(bool) -> Report| match value {
        0 => report(false),
        1 => report(true),
        _ => Report::Other,
    };
    match command {
        alpha::LINK | alpha::LINK_EVENT => match value {
            1 => Report::Connected(false),
            2 => Report::Connected(true),
            _ => Report::Other,
        },
        alpha::BATTERY | alpha::BATTERY_EVENT => {
            // Neither a level nor a voltage: nothing was measured.
            let empty = value == 0 && rest.iter().take(2).all(|&byte| byte == 0);
            Report::Battery((value <= 100 && !empty).then_some(value))
        }
        alpha::CHARGE | alpha::CHARGE_EVENT => Report::Charging(charging(value)),
        alpha::SIDETONE | alpha::SIDETONE_EVENT => switch(Report::Sidetone),
        alpha::SIDETONE_VOLUME => Report::SidetoneVolume(value),
        alpha::AUTO_OFF => Report::AutoOff(value),
        alpha::MICROPHONE_PLUGGED => switch(Report::MicrophonePlugged),
        alpha::VOICE_PROMPTS => switch(Report::VoicePrompts),
        alpha::MUTE | alpha::MUTE_EVENT => switch(Report::MicrophoneMuted),
        _ => Report::Other,
    }
}

/// `report` answers a request (Rigsapp's or another program's); otherwise the dongle sent it
/// unasked.
pub fn is_reply(report: &[u8]) -> bool {
    match *report {
        [REPORT_ID, command, ..] => command >= 0x80,
        [alpha::REPORT_ID, alpha::HEADER, command, ..] => command < alpha::FIRST_EVENT,
        _ => false,
    }
}

/// The value bytes of a report (three at most, completed with zeros): kept raw with the
/// battery, for the log.
pub fn values(report: &[u8]) -> [u8; 3] {
    let start = if report.first() == Some(&alpha::REPORT_ID) {
        3
    } else {
        2
    };
    std::array::from_fn(|index| report.get(start + index).copied().unwrap_or(0))
}

/// Everything that can go wrong while talking to a dongle.
#[derive(Debug)]
pub enum Error {
    Transport(TransportError),
    /// The request is not in Rigsapp's allow-list: it was not sent.
    Blocked(String),
    /// No reply within the timeout to this request.
    Timeout(String),
    /// The headset is switched off or out of range: it cannot be set.
    HeadsetOff,
    /// Rigsapp cannot set this headset.
    NoSettings,
    /// The headset took the setting, then read back otherwise.
    NotKept(Setting),
    /// The dongle took the request in no way: neither as an output report (nor through the control
    /// channel, when that one hung) nor as a feature report.
    NotTaken {
        output: TransportError,
        feature: TransportError,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => write!(f, "{error}"),
            Self::Blocked(report) => write!(
                f,
                "refused to send {report} to the dongle: it is not in Rigsapp's list of allowed requests"
            ),
            Self::Timeout(report) => write!(f, "no reply from the dongle (request {report})"),
            Self::HeadsetOff => f.write_str("the headset is switched off or out of range"),
            Self::NoSettings => f.write_str("Rigsapp cannot change this headset's settings"),
            Self::NotKept(setting) => write!(f, "the headset did not keep the setting ({setting})"),
            Self::NotTaken { output, feature } => write!(
                f,
                "the dongle took no request: as an output report ({output}), as a feature report ({feature})"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            _ => None,
        }
    }
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

/// The first bytes of a report, in hexadecimal, without the trailing zeros.
pub fn describe(report: &[u8]) -> String {
    let end = report.iter().rposition(|&byte| byte != 0).map_or(0, |last| last + 1);
    let shown = &report[..end.clamp(2.min(report.len()), report.len().min(16))];
    let hex: Vec<String> = shown.iter().map(|byte| format!("{byte:02X}")).collect();
    let more = if end > 16 { " …" } else { "" };
    format!("{}{more}", hex.join(" "))
}

/// How a dongle takes its requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Output,
    /// Output reports through the control channel: the usual one hung once.
    Control,
    Feature,
}

/// A HyperX dongle, reached through any [`Transport`].
pub struct Dongle<T: Transport> {
    transport: T,
    dialect: Dialect,
    timeout: Duration,
    /// How the requests go: the first way the dongle took.
    way: Way,
    /// The replies since the last [`Dongle::read`] or [`Dongle::settings`] began, raw.
    replies: Vec<Vec<u8>>,
}

impl<T: Transport> Dongle<T> {
    pub fn new(transport: T, dialect: Dialect) -> Self {
        Self {
            transport,
            dialect,
            timeout: DEFAULT_TIMEOUT,
            way: Way::Output,
            replies: Vec::new(),
        }
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// Whether the dongle took the requests only as feature reports.
    pub fn by_feature(&self) -> bool {
        self.way == Way::Feature
    }

    /// Whether the dongle let its output reports hang, and took them through the control channel.
    pub fn by_control(&self) -> bool {
        self.way == Way::Control
    }

    /// The replies of the last [`Dongle::read`] or [`Dongle::settings`], raw, in order: for
    /// the log and the report.
    pub fn last_replies(&self) -> &[Vec<u8>] {
        &self.replies
    }

    /// Whether the headset is on, then its battery and charge. A headset that is off gives
    /// [`BatteryReading::HeadsetOff`], without asking more.
    pub fn read(&mut self) -> Result<BatteryReading, Error> {
        self.replies.clear();
        let [link, battery, charge] = self.dialect.status_commands();
        let connected = self.request(link)?;
        if decode(&connected) == Report::Connected(false) {
            return Ok(BatteryReading::HeadsetOff);
        }
        let battery = self.request(battery)?;
        let charge = self.request(charge)?;
        let level = match decode(&battery) {
            Report::Battery(Some(percent)) => BatteryLevel::Percent(percent),
            _ => BatteryLevel::Unknown,
        };
        let charging = match decode(&charge) {
            Report::Charging(charging) => charging,
            _ => Charging::Unknown(values(&charge)[0]),
        };
        let [first, second, third] = values(&battery);
        Ok(BatteryReading::Status(BatteryStatus {
            feature: 0,
            level,
            charging,
            raw: [first, second, third, values(&charge)[0]],
        }))
    }

    /// The headset's own settings; `None`: it is switched off or out of range. A setting it
    /// does not answer for is left out.
    pub fn settings(&mut self) -> Result<Option<Settings>, Error> {
        if !self.dialect.has_settings() {
            return Err(Error::NoSettings);
        }
        self.replies.clear();
        if !self.is_on()? {
            return Ok(None);
        }
        let mut settings = Settings::default();
        for command in [
            alpha::SIDETONE,
            alpha::SIDETONE_VOLUME,
            alpha::AUTO_OFF,
            alpha::VOICE_PROMPTS,
            alpha::MUTE,
            alpha::MICROPHONE_PLUGGED,
        ] {
            let reply = match self.request(command) {
                Ok(reply) => reply,
                Err(Error::Timeout(_)) => continue,
                Err(error) => return Err(error),
            };
            match decode(&reply) {
                Report::Sidetone(on) => settings.sidetone = Some(on),
                Report::SidetoneVolume(volume) => settings.sidetone_volume = Some(volume),
                Report::AutoOff(minutes) => settings.auto_off = Some(minutes),
                Report::VoicePrompts(on) => settings.voice_prompts = Some(on),
                Report::MicrophoneMuted(muted) => settings.microphone_muted = Some(muted),
                Report::MicrophonePlugged(plugged) => settings.microphone_plugged = Some(plugged),
                _ => {}
            }
        }
        Ok(Some(settings))
    }

    /// Changes one setting of the headset, then reads it back. `false`: it had this value
    /// already, and nothing was sent.
    pub fn set(&mut self, setting: Setting) -> Result<bool, Error> {
        if !self.dialect.has_settings() {
            return Err(Error::NoSettings);
        }
        if !self.is_on()? {
            return Err(Error::HeadsetOff);
        }
        let (command, wanted) = setting.read_back();
        // A headset that cannot say the setting could not be checked after: not changed.
        if decode(&self.request(command)?) == wanted {
            return Ok(false);
        }
        let report = setting.request();
        if access(self.dialect, &report) != Some(Access::Setting) {
            return Err(Error::Blocked(describe(&report)));
        }
        self.send(&report)?;
        for attempt in 0..READ_BACKS {
            if attempt > 0 {
                std::thread::sleep(READ_BACK_PAUSE);
            }
            if decode(&self.request(command)?) == wanted {
                return Ok(true);
            }
        }
        Err(Error::NotKept(setting))
    }

    fn is_on(&mut self) -> Result<bool, Error> {
        let [link, _, _] = self.dialect.status_commands();
        Ok(decode(&self.request(link)?) != Report::Connected(false))
    }

    /// Sends one read and returns its reply, raw. Reports waiting from before are dropped
    /// first; others that arrive meanwhile (unasked reports, another program's replies) are
    /// skipped: the listener hears them on its own handle.
    pub fn request(&mut self, command: u8) -> Result<Vec<u8>, Error> {
        let report = self.dialect.read_request(command);
        if access(self.dialect, &report) != Some(Access::Read) {
            return Err(Error::Blocked(describe(&report)));
        }
        for _ in 0..MAX_DRAINED {
            if self.transport.read(Duration::ZERO)?.is_none() {
                break;
            }
        }
        self.send(&report)?;
        let deadline = Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let Some(reply) = self.transport.read(remaining)? else {
                return Err(Error::Timeout(describe(&report)));
            };
            if self.dialect.answers(&reply, command) {
                self.replies.push(reply.clone());
                return Ok(reply);
            }
        }
    }

    /// The next report the dongle sends (unasked, or a reply to anyone), raw; `None` after
    /// `timeout`. For the service's listener.
    pub fn next_report(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.transport.read(timeout)?)
    }

    /// Sends as an output report; when it hangs, the same one through the control channel; when
    /// the dongle refuses it, as a feature report; and from then on only the way that worked. (Windows says why in the user's language: any refusal counts.)
    fn send(&mut self, report: &[u8]) -> Result<(), Error> {
        match self.way {
            Way::Output => {}
            Way::Control => return Ok(self.transport.write_by_control(report)?),
            Way::Feature => return Ok(self.transport.send_feature(report)?),
        }
        let output = match self.transport.write(report) {
            Ok(()) => return Ok(()),
            Err(output @ TransportError::Io(_)) => output,
            Err(other) => return Err(other.into()),
        };
        if output.is_timeout() && self.transport.write_by_control(report).is_ok() {
            self.way = Way::Control;
            return Ok(());
        }
        match self.transport.send_feature(report) {
            Ok(()) => {
                self.way = Way::Feature;
                Ok(())
            }
            Err(feature) => Err(Error::NotTaken { output, feature }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeTransport;

    fn request(command: u8) -> Vec<u8> {
        let mut report = vec![0u8; REPORT_LEN];
        report[0] = REPORT_ID;
        report[1] = command;
        report
    }

    /// A report as the dongle sends it (64 bytes, zero-padded).
    fn reply(bytes: &[u8]) -> Vec<u8> {
        let mut report = bytes.to_vec();
        report.resize(64, 0);
        report
    }

    fn dongle() -> FakeTransport {
        FakeTransport::with_output_reports(&[REPORT_ID])
    }

    #[test]
    fn reads_the_battery_and_the_charge() {
        let mut transport = dongle();
        transport
            .expect(request(0x82), vec![reply(&[0x66, 0x82, 0x01])])
            .expect(request(0x89), vec![reply(&[0x66, 0x89, 0x0F, 0xA0, 0x57])])
            .expect(request(0x8A), vec![reply(&[0x66, 0x8A, 0x01])]);
        let mut dongle = Dongle::new(transport, Dialect::CloudIii);
        let reading = dongle.read().unwrap();
        assert_eq!(
            reading,
            BatteryReading::Status(BatteryStatus {
                feature: 0,
                level: BatteryLevel::Percent(87),
                charging: Charging::Charging,
                raw: [0x0F, 0xA0, 0x57, 0x01],
            })
        );
        assert_eq!(dongle.last_replies().len(), 3);
        assert!(!dongle.by_feature());
        dongle.transport.assert_script_done();
    }

    #[test]
    fn a_headset_switched_off_is_not_asked_more() {
        let mut transport = dongle();
        transport.expect(request(0x82), vec![reply(&[0x66, 0x82, 0x00])]);
        let mut dongle = Dongle::new(transport, Dialect::CloudIii);
        assert_eq!(dongle.read().unwrap(), BatteryReading::HeadsetOff);
        dongle.transport.assert_script_done();
    }

    #[test]
    fn a_battery_without_reading_is_unknown() {
        let mut transport = dongle();
        transport
            .expect(request(0x82), vec![reply(&[0x66, 0x82, 0x01])])
            .expect(request(0x89), vec![reply(&[0x66, 0x89, 0x00, 0x00, 0x57])])
            .expect(request(0x8A), vec![reply(&[0x66, 0x8A, 0x02])]);
        let mut dongle = Dongle::new(transport, Dialect::CloudIii);
        let BatteryReading::Status(status) = dongle.read().unwrap() else {
            panic!("a status")
        };
        assert_eq!(status.level, BatteryLevel::Unknown);
        assert_eq!(status.charging, Charging::Full);
    }

    #[test]
    fn other_reports_are_skipped() {
        let mut transport = dongle();
        // Before the request: dropped. Meanwhile: an unasked report, the mute button, and
        // another program's reply.
        transport.queue(reply(&[0x66, 0x0D, 0x0F, 0xA0, 0x10]));
        transport
            .expect(
                request(0x82),
                vec![
                    reply(&[0x66, 0x0B, 0x00]),
                    reply(&[0x66, 0x0A, 0x01]),
                    reply(&[0x66, 0x89, 0x0F, 0xA0, 0x40]),
                    reply(&[0x66, 0x82, 0x01]),
                ],
            )
            .expect(request(0x89), vec![reply(&[0x66, 0x89, 0x0F, 0xA0, 0x41])])
            .expect(request(0x8A), vec![reply(&[0x66, 0x8A, 0x00])]);
        let mut dongle = Dongle::new(transport, Dialect::CloudIii);
        let BatteryReading::Status(status) = dongle.read().unwrap() else {
            panic!("a status")
        };
        assert_eq!(status.level, BatteryLevel::Percent(65));
        assert_eq!(status.charging, Charging::Discharging);
    }

    #[test]
    fn a_dongle_that_refuses_output_reports_gets_feature_reports() {
        let mut transport = dongle().refusing_output_reports();
        transport.expect(request(0x82), vec![reply(&[0x66, 0x82, 0x00])]);
        let mut dongle = Dongle::new(transport, Dialect::CloudIii);
        assert_eq!(dongle.read().unwrap(), BatteryReading::HeadsetOff);
        assert!(dongle.by_feature());
        assert_eq!(dongle.transport.features, [request(0x82)]);
        assert!(dongle.transport.written.is_empty());
    }

    #[test]
    fn a_dongle_that_lets_output_reports_hang_gets_them_by_the_control_channel() {
        let mut transport = FakeTransport::with_output_reports(&[alpha::REPORT_ID]).hanging_output_reports();
        transport
            .expect(vec![0x21, 0xBB, 0x03, 0], vec![reply(&[0x21, 0xBB, 0x03, 0x02])])
            .expect(
                vec![0x21, 0xBB, 0x0B, 0],
                vec![reply(&[0x21, 0xBB, 0x0B, 64, 0x0F, 0x3C])],
            )
            .expect(vec![0x21, 0xBB, 0x0C, 0], vec![reply(&[0x21, 0xBB, 0x0C, 0x00])]);
        let mut dongle = Dongle::new(transport, Dialect::CloudAlpha);
        let BatteryReading::Status(status) = dongle.read().unwrap() else {
            panic!("a status")
        };
        assert_eq!(status.level, BatteryLevel::Percent(64));
        assert!(dongle.by_control() && !dongle.by_feature());
        assert_eq!(dongle.transport.controls.len(), 3);
        assert!(dongle.transport.features.is_empty());
        dongle.transport.assert_script_done();
    }

    #[test]
    fn no_reply_is_a_timeout() {
        let mut transport = dongle();
        transport.expect(request(0x82), vec![]);
        let mut dongle = Dongle::new(transport, Dialect::CloudIii);
        dongle.set_timeout(Duration::ZERO);
        assert!(matches!(dongle.read(), Err(Error::Timeout(report)) if report == "66 82"));
    }

    #[test]
    fn unasked_reports_read_like_replies() {
        assert_eq!(decode(&reply(&[0x66, 0x0B, 0x01])), Report::Connected(true));
        assert_eq!(decode(&reply(&[0x66, 0x0B, 0x00])), Report::Connected(false));
        assert_eq!(decode(&reply(&[0x66, 0x0B, 0x07])), Report::Other);
        assert_eq!(
            decode(&reply(&[0x66, 0x0C, 0x00])),
            Report::Charging(Charging::Discharging)
        );
        assert_eq!(
            decode(&reply(&[0x66, 0x0C, 0x09])),
            Report::Charging(Charging::Unknown(9))
        );
        assert_eq!(
            decode(&reply(&[0x66, 0x0D, 0x0E, 0x10, 0x05])),
            Report::Battery(Some(5))
        );
        assert_eq!(decode(&reply(&[0x66, 0x0D, 0x0E, 0x10, 0xC8])), Report::Battery(None));
        assert_eq!(decode(&reply(&[0x66, 0x0A, 0x01])), Report::Other);
        assert_eq!(decode(&[0x66, 0x89, 0x0E]), Report::Other, "too short");
        assert_eq!(decode(&reply(&[0x11, 0xFF, 0x04])), Report::Other, "another family");
    }

    /// Commands that change settings, reset or read the pairing key, or are unknown: none may
    /// ever be sent, and neither may the reads with a wrong length or padding.
    #[test]
    fn only_the_three_reads_are_allowed() {
        for command in 0..=u8::MAX {
            let allowed_command = matches!(command, 0x82 | 0x89 | 0x8A);
            assert_eq!(
                access(Dialect::CloudIii, &request(command)).is_some(),
                allowed_command,
                "command {command:02X}"
            );
        }
        for forbidden in [0x01, 0x02, 0x03, 0x04, 0x05, 0x1E, 0x83] {
            assert!(
                access(Dialect::CloudIii, &request(forbidden)).is_none(),
                "command {forbidden:02X}"
            );
        }
        let mut padded = request(0x89);
        padded[5] = 0x01;
        assert!(access(Dialect::CloudIii, &padded).is_none(), "data after the command");
        assert!(access(Dialect::CloudIii, &request(0x89)[..10]).is_none(), "too short");
        let mut other_id = request(0x89);
        other_id[0] = 0x67;
        assert!(access(Dialect::CloudIii, &other_id).is_none(), "another report ID");
    }

    #[test]
    fn a_forbidden_request_never_reaches_the_dongle() {
        // No script: any write would panic.
        let mut dongle = Dongle::new(dongle(), Dialect::CloudIii);
        for command in [0x01, 0x1E, 0x83] {
            assert!(matches!(dongle.request(command), Err(Error::Blocked(_))));
        }
        assert!(dongle.transport.written.is_empty());
        assert!(dongle.transport.features.is_empty());
    }

    fn alpha(command: u8, value: u8) -> Vec<u8> {
        vec![0x21, 0xBB, command, value]
    }

    /// As the dongle answers: more bytes than the value.
    fn alpha_reply(bytes: &[u8]) -> Vec<u8> {
        let mut report = vec![0x21, 0xBB];
        report.extend_from_slice(bytes);
        report.resize(20, 0);
        report
    }

    fn alpha_dongle(script: &[(u8, u8, &[u8])]) -> Dongle<FakeTransport> {
        let mut transport = FakeTransport::with_output_reports(&[0x21]);
        for &(command, value, reply) in script {
            transport.expect(alpha(command, value), vec![alpha_reply(reply)]);
        }
        let mut dongle = Dongle::new(transport, Dialect::CloudAlpha);
        dongle.set_timeout(Duration::ZERO);
        dongle
    }

    #[test]
    fn a_cloud_alpha_says_its_battery() {
        // 78 %, 3969 mV.
        let mut dongle = alpha_dongle(&[
            (0x03, 0, &[0x03, 2]),
            (0x0B, 0, &[0x0B, 78, 0x0F, 0x81]),
            (0x0C, 0, &[0x0C, 0]),
        ]);
        assert_eq!(
            dongle.read().unwrap(),
            BatteryReading::Status(BatteryStatus {
                feature: 0,
                level: BatteryLevel::Percent(78),
                charging: Charging::Discharging,
                raw: [78, 0x0F, 0x81, 0],
            })
        );
        dongle.transport.assert_script_done();

        let mut off = alpha_dongle(&[(0x03, 0, &[0x03, 1])]);
        assert_eq!(off.read().unwrap(), BatteryReading::HeadsetOff);
    }

    #[test]
    fn a_cloud_alpha_says_its_settings() {
        let mut dongle = alpha_dongle(&[
            (0x03, 0, &[0x03, 2]),
            (0x05, 0, &[0x05, 1]),
            (0x06, 0, &[0x06, 0x10]),
            (0x07, 0, &[0x07, 20]),
            // The voice prompts: the answer is another program's, then nothing.
            (0x09, 0, &[0x0B, 78, 0x0F, 0x81]),
            (0x0A, 0, &[0x0A, 0]),
            (0x08, 0, &[0x08, 1]),
        ]);
        assert_eq!(
            dongle.settings().unwrap(),
            Some(Settings {
                sidetone: Some(true),
                sidetone_volume: Some(0x10),
                auto_off: Some(20),
                voice_prompts: None,
                microphone_muted: Some(false),
                microphone_plugged: Some(true),
            })
        );
        assert_eq!(dongle.last_replies().len(), 6);

        let mut off = alpha_dongle(&[(0x03, 0, &[0x03, 1])]);
        assert_eq!(off.settings().unwrap(), None);
    }

    #[test]
    fn a_setting_is_sent_once_and_read_back() {
        let mut dongle = alpha_dongle(&[
            (0x03, 0, &[0x03, 2]),
            (0x05, 0, &[0x05, 0]),
            (0x10, 1, &[0x10, 1]),
            // The headset is a little late.
            (0x05, 0, &[0x05, 0]),
            (0x05, 0, &[0x05, 1]),
        ]);
        assert!(dongle.set(Setting::Sidetone(true)).unwrap());
        dongle.transport.assert_script_done();

        // Already so: nothing sent.
        let mut same = alpha_dongle(&[(0x03, 0, &[0x03, 2]), (0x07, 0, &[0x07, 30])]);
        assert!(!same.set(Setting::AutoOff(30)).unwrap());
        same.transport.assert_script_done();
    }

    #[test]
    fn a_setting_the_headset_does_not_keep_is_an_error() {
        let unchanged: (u8, u8, &[u8]) = (0x07, 0, &[0x07, 20]);
        let mut script = vec![(0x03, 0, &[0x03, 2][..]), unchanged, (0x12, 10, &[0x12, 10])];
        script.extend([unchanged; READ_BACKS]);
        let mut dongle = alpha_dongle(&script);
        assert!(matches!(
            dongle.set(Setting::AutoOff(10)),
            Err(Error::NotKept(Setting::AutoOff(10)))
        ));

        let mut off = alpha_dongle(&[(0x03, 0, &[0x03, 1])]);
        assert!(matches!(off.set(Setting::VoicePrompts(false)), Err(Error::HeadsetOff)));
        // Out of what Rigsapp sets: refused before it reaches the dongle.
        let mut long = alpha_dongle(&[(0x03, 0, &[0x03, 2]), unchanged]);
        assert!(matches!(long.set(Setting::AutoOff(61)), Err(Error::Blocked(_))));
        long.transport.assert_script_done();
        // A Cloud III is only read.
        let mut other = Dongle::new(super::tests::dongle(), Dialect::CloudIii);
        assert!(matches!(other.set(Setting::Sidetone(true)), Err(Error::NoSettings)));
        assert!(matches!(other.settings(), Err(Error::NoSettings)));
    }

    #[test]
    fn a_cloud_alpha_speaks_unasked() {
        assert_eq!(decode(&alpha_reply(&[0x24, 1])), Report::Connected(false));
        assert_eq!(decode(&alpha_reply(&[0x24, 2])), Report::Connected(true));
        assert_eq!(decode(&alpha_reply(&[0x24, 0])), Report::Other);
        assert_eq!(decode(&alpha_reply(&[0x25, 50, 0x0E, 0x10])), Report::Battery(Some(50)));
        assert_eq!(decode(&alpha_reply(&[0x25, 0])), Report::Battery(None));
        assert_eq!(decode(&alpha_reply(&[0x26, 1])), Report::Charging(Charging::Charging));
        assert_eq!(decode(&alpha_reply(&[0x23, 1])), Report::MicrophoneMuted(true));
        assert_eq!(decode(&alpha_reply(&[0x22, 0])), Report::Sidetone(false));
        assert_eq!(decode(&alpha_reply(&[0x22, 9])), Report::Other);
        assert_eq!(decode(&[0x21, 0xBB, 0x23]), Report::Other, "too short");
        assert!(!is_reply(&alpha_reply(&[0x23, 1])) && is_reply(&alpha_reply(&[0x0A, 1])));
        assert!(!is_reply(&reply(&[0x66, 0x0B, 1])) && is_reply(&reply(&[0x66, 0x82, 1])));
    }

    /// Every command with every value: only the reads and four settings may be sent.
    #[test]
    fn only_the_known_cloud_alpha_reports_are_allowed() {
        for command in 0..=u8::MAX {
            for value in 0..=u8::MAX {
                let expected = match command {
                    0x03 | 0x05..=0x0C if value == 0 => Some(Access::Read),
                    0x10 | 0x13 | 0x15 if value <= 1 => Some(Access::Setting),
                    0x12 if value <= 60 => Some(Access::Setting),
                    _ => None,
                };
                assert_eq!(
                    access(Dialect::CloudAlpha, &alpha(command, value)),
                    expected,
                    "{command:02X} {value:02X}"
                );
            }
        }
        assert_eq!(access(Dialect::CloudAlpha, &alpha_reply(&[0x0B])), None, "longer");
        assert_eq!(
            access(Dialect::CloudAlpha, &[0x21, 0xBA, 0x0B, 0]),
            None,
            "another header"
        );
        assert_eq!(access(Dialect::CloudAlpha, &request(0x89)), None, "another dialect");
        assert_eq!(access(Dialect::CloudIii, &alpha(0x0B, 0)), None, "another dialect");
    }
}
