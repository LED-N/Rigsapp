//! Fnatic miniSTREAK (2F0E:0102): a colour per key shown for a moment, and its four profiles
//! (lighting, what each key does, the competition mode). The full-size STREAK (2F0E:0101) and
//! the miniSTREAK SPEED (2F0E:0103) are described as speaking the same way; they have no device
//! file yet.
//!
//! Written from descriptions of the protocol: the notes of leddy by Hanna Czenczek
//! (github.com/XanClic/leddy, `doc.txt`, GPL-3.0), OpenRGB's detector (GPL-2.0-or-later), which
//! follows them, and what Fnatic OP 2.0.31 sends. Nothing copied; **not tried yet on a
//! keyboard**.
//!
//! Requests and replies are cut into packets of 64 bytes, without report ID (a write starts
//! with 0x00):
//!
//! ```text
//! packet   command, length of the message (24 bits, little-endian), offset of this part (the
//!          same), 57 bytes of the message at most, zeros
//!
//! 0B              firmware: build (16 bits, little-endian), minor, major
//! 14              shape of the keyboard: 1 US, 2 UK (ISO), 3 BR, 4 JP, 5 KR, 6 Mac
//! 13              the active profile
//! 06 pp nn        reads property nn of profile pp (1 to 4)
//! 05 pp nn data   writes it, for good
//! 04 pp           profile pp becomes the active one
//! 0F lighting     shows this lighting. The keyboard goes back to its active profile by itself a
//!                 couple of seconds later, unless 07 comes
//! 07              a program is still there; answers what happened on the keyboard
//!
//! property 02     lighting (see [`Effect`])
//!          03     competition mode (see [`Competition`])
//!          0A + k what key k does (see [`keys`]); 0A + 120 + k: with the Fn key
//! ```
//!
//! A reply repeats the command, then the data. When it takes several packets, the keyboard
//! waits for `FE` after each one. Commands 08, 09 and 0E load another firmware: never sent.
//!
//! [`access`] lists every request Rigsapp may send, and refuses the others.

mod competition;
mod discovery;
mod effect;
pub mod keys;
mod memory;

use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use competition::{Competition, MAX_BRIGHTNESS as MAX_COMPETITION_BRIGHTNESS};
pub use discovery::{StreakEndpoint, find_endpoints};
pub use effect::{Direction, Effect, FadeStyle, Format, Layers, MAX_SPEED, MAX_STOPS, Stop, Style};
pub use memory::{Memory, MemoryBackup, ProfileImage};

use crate::color::Rgb;
use crate::exclusive::Exclusive;
use crate::key_colours::KeyColours;
use crate::steelseries_apex::dimmed;
use crate::transport::{Transport, TransportError};

/// The collection has no report IDs: Windows wants a 0 first.
pub const REPORT_ID: u8 = 0x00;
/// A packet, without the report ID.
pub const PACKET_LEN: usize = 64;
/// How much of a request a packet carries.
const PART_LEN: usize = 57;
/// LED indices of a miniSTREAK.
pub const LED_COUNT: u8 = 106;
/// Profiles in the keyboard's memory, numbered from 1.
pub const PROFILES: u8 = 4;

/// What a program shows must be renewed at least this often. The documentation says the
/// keyboard waits "a couple of seconds": well under that.
pub const KEEP_ALIVE: Duration = Duration::from_millis(500);

/// The key left of Enter: under Enter's top on an ISO keyboard, above Enter on a US one. The
/// device file has the first; both get its colour, whichever keyboard is plugged in.
const ISO_HASH: u8 = 76;
const US_BACKSLASH: u8 = 81;

/// How long it has to take a picture in. Going on without its answer is harmless; the pictures
/// just come slower.
const SETTLE: Duration = Duration::from_millis(100);
/// How long the keyboard has to answer.
const TIMEOUT: Duration = Duration::from_millis(1_000);
/// No reply we know of is longer: a macro of 200 steps takes 606 bytes.
const MAX_REPLY: usize = 16 * 1024;

pub(crate) mod command {
    pub const USE_PROFILE: u8 = 0x04;
    pub const SET: u8 = 0x05;
    pub const GET: u8 = 0x06;
    pub const ALIVE: u8 = 0x07;
    pub const FIRMWARE: u8 = 0x0B;
    pub const SHOW: u8 = 0x0F;
    pub const ACTIVE: u8 = 0x13;
    pub const SHAPE: u8 = 0x14;
    pub const NEXT: u8 = 0xFE;

    /// Properties of a profile.
    pub const LIGHTING: u8 = 0x02;
    pub const COMPETITION: u8 = 0x03;
    pub const FIRST_KEY: u8 = 0x0A;
    /// The last key of the Fn layer.
    pub const LAST_KEY: u8 = 0x0A + 239;
}

/// What a request does to the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    /// Undone by itself, or by the keyboard's own buttons.
    Volatile,
    /// Writes one of its profiles. Refused everywhere but in [`StreakDevice::write_profile`]
    /// and [`StreakDevice::restore_profile`].
    Flash,
}

/// What `request` (not cut into packets yet) does; `None`: Rigsapp must not send it.
///
/// This is the allow-list of this family (principle 5): everything else is refused before it
/// reaches the keyboard.
pub fn access(request: &[u8]) -> Option<Access> {
    use command::{ACTIVE, ALIVE, COMPETITION, FIRMWARE, FIRST_KEY, GET, LAST_KEY, LIGHTING, NEXT, SET, SHAPE, SHOW};
    match request {
        [FIRMWARE | ACTIVE | SHAPE | NEXT] => Some(Access::Read),
        [GET, 1..=PROFILES, LIGHTING | COMPETITION | FIRST_KEY..=LAST_KEY] => Some(Access::Read),
        [ALIVE] | [command::USE_PROFILE, 1..=PROFILES] => Some(Access::Volatile),
        [SHOW, effect @ ..]
            if Effect::parse(effect, Format::V1)
                .or(Effect::parse(effect, Format::V2))
                .is_some()
                || Layers::parse(effect).is_some() =>
        {
            Some(Access::Volatile)
        }
        [
            SET,
            1..=PROFILES,
            LIGHTING | COMPETITION | FIRST_KEY..=LAST_KEY,
            data @ ..,
        ] if !data.is_empty() => Some(Access::Flash),
        _ => None,
    }
}

/// The keyboard's own program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Firmware {
    pub major: u8,
    pub minor: u8,
    pub build: u16,
}

impl fmt::Display for Firmware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.build)
    }
}

/// Whether the keyboard has the keys of a US keyboard or those of an ISO one, which has one
/// more left of W/Z and another around Enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Us,
    Iso,
}

/// The HID usage of the key lit by LED index `led`: a position on a US keyboard. `None`: no
/// key there, or one that types nothing (Fn, Fn lock, the signature plate).
pub fn usage_of(led: u8) -> Option<u8> {
    /// By LED index: the matrix goes down each column, left to right.
    const USAGES: [u8; 100] = [
        0x00, 0x29, 0x35, 0x2B, 0x39, 0xE1, 0xE0, // Fn lock, Esc, `, Tab, Caps, Shift, Ctrl
        0x3A, 0x1E, 0x14, 0x04, 0x64, 0xE3, // F1 1 Q A < Win
        0x3B, 0x1F, 0x1A, 0x16, 0x1D, 0xE2, // F2 2 W S Z Alt
        0x3C, 0x20, 0x08, 0x07, 0x1B, 0x00, // F3 3 E D X
        0x3D, 0x21, 0x15, 0x09, 0x06, 0x00, // F4 4 R F C
        0x3E, 0x22, 0x17, 0x0A, 0x19, 0x2C, // F5 5 T G V Space
        0x3F, 0x23, 0x1C, 0x0B, 0x05, 0x00, // F6 6 Y H B
        0x40, 0x24, 0x18, 0x0D, 0x11, 0x00, // F7 7 U J N
        0x41, 0x25, 0x0C, 0x0E, 0x10, 0x00, // F8 8 I K M
        0x42, 0x26, 0x12, 0x0F, 0x36, 0xE6, // F9 9 O L , AltGr
        0x27, 0x2D, 0x13, 0x33, 0x37, 0x38, // 0 - P ; . /
        0x43, 0x2E, 0x2F, 0x34, 0x00, 0x00, // F10 = [ ' (none) Fn
        0x44, 0x00, 0x30, 0x32, 0xE5, 0x65, // F11 (none) ] # Shift Menu
        0x45, 0x2A, 0x31, 0x28, 0xE4, // F12 Backspace \ Enter Ctrl
        0x50, 0x51, 0x4F, 0x52, // left, down, right, up
        0x4C, 0x49, 0x46, 0x00, 0x00, 0x47, 0x4A, 0x4D, // Del Ins PrtSc (none ×2) ScrLk Home End
        0x4E, 0x00, 0x48, 0x4B, // PgDn (none) Pause PgUp
    ];
    USAGES.get(usize::from(led)).copied().filter(|&usage| usage != 0)
}

/// Everything that can go wrong while talking to the keyboard.
#[derive(Debug)]
pub enum Error {
    Transport(TransportError),
    /// The request is not in Rigsapp's allow-list: it was not sent.
    Blocked(u8),
    /// Another program was talking to the keyboard: nothing was sent.
    Busy(String),
    /// The keyboard did not answer this command in time.
    Timeout(u8),
    /// It answered something else than what this command asks.
    BadReply(u8),
    /// It says nothing of this property of a profile.
    EmptyProperty {
        profile: u8,
        property: u8,
    },
    /// A firmware of this major version: Rigsapp does not know how it keeps its lighting.
    UnknownFirmware(u8),
    /// The property read back is not the one written: the one before was put back.
    NotTaken(u8),
    Backup(String),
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
            Self::Timeout(command) => write!(f, "the keyboard did not answer command {command:02X}"),
            Self::BadReply(command) => write!(f, "the keyboard's answer to command {command:02X} makes no sense"),
            Self::EmptyProperty { profile, property } => write!(
                f,
                "the keyboard says nothing about property {property:02X} of its profile {profile}"
            ),
            Self::UnknownFirmware(major) => write!(
                f,
                "Rigsapp does not know how firmware {major} of this keyboard keeps its settings: nothing was sent"
            ),
            Self::NotTaken(property) => write!(
                f,
                "the keyboard did not keep what was written (property {property:02X}): what it had was put back"
            ),
            Self::Backup(error) => write!(f, "{error}"),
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

static EXCHANGE: Mutex<()> = Mutex::new(());

/// Held from a request to the end of its reply: the service talks to the keyboard from two
/// threads (its lighting's, and the devices' for its profiles) and `rigsapp-cli` beside it, each
/// with its own handle, and the packets of two requests must not mix.
fn alone() -> Result<Exclusive, Error> {
    /// Longer than the longest reply.
    const WAIT: Duration = Duration::from_secs(5);
    Exclusive::take(&EXCHANGE, r"Local\Rigsapp.StreakExchange", WAIT).map_err(Error::Busy)
}

/// A miniSTREAK, reached through any [`Transport`].
pub struct StreakDevice<T: Transport> {
    transport: T,
    /// Once asked. `Some(None)`: it did not answer.
    firmware: Option<Option<Firmware>>,
}

impl<T: Transport> StreakDevice<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            firmware: None,
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Asked once.
    pub fn firmware(&mut self) -> Result<Firmware, Error> {
        if let Some(Some(known)) = self.firmware {
            return Ok(known);
        }
        let reply = self.ask(&[command::FIRMWARE]);
        if matches!(reply, Err(Error::Timeout(_))) {
            self.firmware = Some(None);
        }
        let &[low, high, minor, major, ..] = reply?.as_slice() else {
            return Err(Error::BadReply(command::FIRMWARE));
        };
        let firmware = Firmware {
            major,
            minor,
            build: u16::from_le_bytes([low, high]),
        };
        self.firmware = Some(Some(firmware));
        Ok(firmware)
    }

    /// How its firmware writes a lighting down.
    pub fn format(&mut self) -> Result<Format, Error> {
        let major = self.firmware()?.major;
        Format::of(major).ok_or(Error::UnknownFirmware(major))
    }

    /// `None`: a shape Rigsapp has no description of.
    pub fn shape(&mut self) -> Result<Option<Shape>, Error> {
        Ok(match self.ask(&[command::SHAPE])?.first() {
            Some(1 | 5) => Some(Shape::Us),
            Some(2) => Some(Shape::Iso),
            _ => None,
        })
    }

    /// The profile it uses, from 1.
    pub fn active_profile(&mut self) -> Result<u8, Error> {
        match self.ask(&[command::ACTIVE])?.first() {
            Some(&profile @ 1..=PROFILES) => Ok(profile),
            _ => Err(Error::BadReply(command::ACTIVE)),
        }
    }

    /// Shows `colours` at `brightness` (0 off to 3 full: no such command, the colours are
    /// dimmed), until [`KEEP_ALIVE`] is not kept any more.
    ///
    /// A keyboard that does not tell its firmware is taken for a first version, the only one
    /// other programs know: a picture it does not understand changes nothing in it.
    pub fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
        let format = match self.firmware {
            Some(None) => Format::V1,
            _ => match self.format() {
                Err(Error::Timeout(_)) => Format::V1,
                format => format?,
            },
        };
        self.show_as(&Effect::Still(Box::new(shades(colours, brightness))), format)
    }

    /// The keyboard plays `effect` by itself, until [`KEEP_ALIVE`] is not kept any more.
    pub fn play(&mut self, effect: &Effect) -> Result<(), Error> {
        let format = self.format()?;
        self.show_as(effect, format)
    }

    /// Returns once the keyboard has taken it in. It does not answer a lighting, but does
    /// answer the request that comes next: without that, pictures sent one after the other
    /// could reach it while it still works on the one before.
    fn show_as(&mut self, effect: &Effect, format: Format) -> Result<(), Error> {
        self.show_bytes(&effect.to_bytes(format))
    }

    /// See [`Layers`].
    pub fn play_layers(&mut self, layers: &Layers) -> Result<(), Error> {
        match self.format()? {
            Format::V1 => Err(Error::UnknownFirmware(1)),
            Format::V2 => self.show_bytes(&layers.to_bytes()),
        }
    }

    fn show_bytes(&mut self, lighting: &[u8]) -> Result<(), Error> {
        let mut request = vec![command::SHOW];
        request.extend(lighting);
        check(&request, Access::Volatile)?;
        let _alone = alone()?;
        self.send(&request)?;
        self.settle()
    }

    /// What was shown stays a little longer.
    pub fn keep_alive(&mut self) -> Result<(), Error> {
        let _alone = alone()?;
        self.settle()
    }

    /// Says that a program is still there, and waits for the answer.
    fn settle(&mut self) -> Result<(), Error> {
        check(&[command::ALIVE], Access::Volatile)?;
        // Answers to other requests: Windows gives them to every program.
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.send(&[command::ALIVE])?;
        let deadline = Instant::now() + SETTLE;
        while let Some(packet) = self
            .transport
            .read(deadline.saturating_duration_since(Instant::now()))?
        {
            if packet.first() == Some(&command::ALIVE) {
                break;
            }
        }
        Ok(())
    }

    /// Profile `profile` (1 to 4) becomes the one the keyboard uses, as with its own keys.
    pub fn use_profile(&mut self, profile: u8) -> Result<(), Error> {
        self.tell(&[command::USE_PROFILE, profile], Access::Volatile)
    }

    /// Property `property` of `profile`, as the keyboard keeps it.
    fn property(&mut self, profile: u8, property: u8) -> Result<Vec<u8>, Error> {
        let data = self.ask(&[command::GET, profile, property])?;
        if data.is_empty() {
            return Err(Error::EmptyProperty { profile, property });
        }
        Ok(data)
    }

    /// **Writes** a property.
    fn set_property(&mut self, profile: u8, property: u8, data: &[u8]) -> Result<(), Error> {
        let mut request = vec![command::SET, profile, property];
        request.extend(data);
        self.tell(&request, Access::Flash)
    }

    /// Sends a request that has no answer, or whose answer does not matter.
    fn tell(&mut self, request: &[u8], expected: Access) -> Result<(), Error> {
        check(request, expected)?;
        let _alone = alone()?;
        self.send(request)
    }

    /// Sends a request that only reads; returns the data of the reply.
    fn ask(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        check(request, Access::Read)?;
        let _alone = alone()?;
        // Answers to other requests: Windows gives them to every program.
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.send(request)?;
        let command = request[0];
        let deadline = Instant::now() + TIMEOUT;
        let mut reply = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let packet = self.transport.read(left)?.ok_or(Error::Timeout(command))?;
            let Some((header, part)) = packet.split_at_checked(PACKET_LEN - PART_LEN) else {
                continue;
            };
            if header[0] != command || length_of(&header[4..7]) != reply.len() {
                continue;
            }
            let length = length_of(&header[1..4]);
            if length == 0 {
                // Nothing to say: up to the caller.
                return Ok(Vec::new());
            }
            if length > MAX_REPLY || length <= reply.len() {
                return Err(Error::BadReply(command));
            }
            reply.extend(&part[..part.len().min(length - reply.len())]);
            if length > PART_LEN {
                check(&[command::NEXT], Access::Read)?;
                self.send(&[command::NEXT])?;
            }
            if reply.len() == length {
                break;
            }
        }
        if reply.remove(0) != command {
            return Err(Error::BadReply(command));
        }
        Ok(reply)
    }

    /// Cuts `request`, already checked, into packets.
    fn send(&mut self, request: &[u8]) -> Result<(), Error> {
        for (index, part) in request.chunks(PART_LEN).enumerate() {
            let mut report = [0u8; 1 + PACKET_LEN];
            report[1] = request[0];
            report[2..5].copy_from_slice(&length_bytes(request.len()));
            report[5..8].copy_from_slice(&length_bytes(index * PART_LEN));
            report[8..8 + part.len()].copy_from_slice(part);
            self.transport.write(&report)?;
        }
        Ok(())
    }
}

fn check(request: &[u8], expected: Access) -> Result<(), Error> {
    if access(request) == Some(expected) {
        Ok(())
    } else {
        Err(Error::Blocked(request.first().copied().unwrap_or_default()))
    }
}

/// 24 bits, little-endian. No request comes near that.
fn length_bytes(value: usize) -> [u8; 3] {
    let [low, middle, high, ..] = value.to_le_bytes();
    [low, middle, high]
}

fn length_of(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .rev()
        .fold(0, |value, &byte| value << 8 | usize::from(byte))
}

/// `colours` dimmed, for every LED.
fn shades(colours: &KeyColours, brightness: u8) -> KeyColours {
    let mut shades = KeyColours::default();
    for led in 0..LED_COUNT {
        shades.set(led, dimmed(colours.get(led).unwrap_or(Rgb::BLACK), brightness));
    }
    shades
}

/// The colour of every LED in index order.
fn lit(colours: &KeyColours) -> Vec<Rgb> {
    let colour_of = |led| colours.get(led).unwrap_or(Rgb::BLACK);
    (0..LED_COUNT)
        .map(|led| {
            let colour = colour_of(led);
            if led == US_BACKSLASH && colour == Rgb::BLACK {
                colour_of(ISO_HASH)
            } else {
                colour
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::fake::SimulatedStreak;

    const RED: Rgb = Rgb::new(0xFF, 0, 0);

    #[test]
    fn shows_colours_until_it_is_left_alone() {
        for (keyboard, packets) in [(SimulatedStreak::mini(), 7), (SimulatedStreak::second(), 2)] {
            let mut streak = StreakDevice::new(keyboard);
            let mut colours = KeyColours::default();
            colours.set(10, RED);
            colours.set(ISO_HASH, RED);
            streak.format().unwrap();
            streak.transport_mut().packets = 0;
            streak.show(&colours, 3).unwrap();
            assert_eq!(streak.transport().packets, packets);
            let shown = streak.transport().shown.clone().unwrap();
            assert_eq!(shown.len(), 106);
            assert_eq!((shown[10], shown[ISO_HASH as usize], shown[0]), (RED, RED, Rgb::BLACK));
            assert_eq!(shown[US_BACKSLASH as usize], RED, "one key, two indices");

            streak.transport_mut().wait(KEEP_ALIVE);
            streak.keep_alive().unwrap();
            streak.transport_mut().wait(KEEP_ALIVE);
            assert!(streak.transport().shown.is_some());
            streak.transport_mut().wait(Duration::from_secs(5));
            assert!(streak.transport().shown.is_none(), "back to its profile");

            streak.show(&colours, 1).unwrap();
            assert_eq!(streak.transport().shown.as_ref().unwrap()[10], Rgb::new(32, 0, 0));
            assert!(streak.transport().unknown.is_empty() && streak.transport().stored == 0);
        }
    }

    #[test]
    fn each_picture_waits_until_the_one_before_is_taken_in() {
        for keyboard in [SimulatedStreak::mini(), SimulatedStreak::second()] {
            let mut streak = StreakDevice::new(keyboard);
            for level in 1..=30 {
                streak.show(&KeyColours::uniform(Rgb::new(level, 0, 0)), 3).unwrap();
            }
            let keyboard = streak.transport();
            assert_eq!((keyboard.renewed, keyboard.overrun), (30, 0));
            assert_eq!(keyboard.shown.as_ref().unwrap()[5], Rgb::new(30, 0, 0));
        }
    }

    #[test]
    fn plays_an_effect_by_itself() {
        let wave = Effect::Wave {
            style: Style::Rainbow,
            speed: 50,
            direction: Direction::Left,
        };
        for keyboard in [SimulatedStreak::mini(), SimulatedStreak::second()] {
            let mut streak = StreakDevice::new(keyboard);
            streak.play(&wave).unwrap();
            assert_eq!(streak.transport().plays, Some(wave.clone()));
            streak.show(&KeyColours::uniform(RED), 3).unwrap();
            assert_eq!(streak.transport().plays, None);
            assert!(streak.transport().unknown.is_empty() && streak.transport().stored == 0);
        }
    }

    #[test]
    fn reads_what_the_keyboard_says_of_itself() {
        let mut streak = StreakDevice::new(SimulatedStreak::mini());
        // An answer nobody read, and one to another program.
        streak.keep_alive().unwrap();
        streak.transport_mut().say(&[0x14, 1]);
        assert_eq!(streak.shape().unwrap(), Some(Shape::Iso));
        assert_eq!(streak.firmware().unwrap().to_string(), "1.4.7");
        assert_eq!(streak.format().unwrap(), Format::V1);
        assert_eq!(streak.active_profile().unwrap(), 1);
        streak.use_profile(3).unwrap();
        assert_eq!(streak.active_profile().unwrap(), 3);
        assert!(matches!(streak.use_profile(0), Err(Error::Blocked(0x04))));
        assert!(streak.transport().unknown.is_empty());
    }

    #[test]
    fn a_keyboard_that_says_nothing_can_still_be_lit() {
        let mut streak = StreakDevice::new(SimulatedStreak::mini());
        streak.transport_mut().silent = true;
        assert!(matches!(streak.firmware(), Err(Error::Timeout(0x0B))));
        streak.show(&KeyColours::uniform(RED), 3).unwrap();
        assert_eq!(streak.transport().shown.as_ref().unwrap()[5], RED);
        // A firmware nobody described: no guess.
        let mut keyboard = SimulatedStreak::mini();
        keyboard.version[3] = 7;
        let mut streak = StreakDevice::new(keyboard);
        assert!(matches!(
            streak.show(&KeyColours::uniform(RED), 3),
            Err(Error::UnknownFirmware(7))
        ));
    }

    #[test]
    fn each_key_has_its_usage() {
        let leds: Vec<u8> = (0..=u8::MAX).filter(|&led| usage_of(led).is_some()).collect();
        let usages: BTreeSet<u8> = leds.iter().filter_map(|&led| usage_of(led)).collect();
        // The 87 keys of a US keyboard but Fn, and the two an ISO one adds.
        assert_eq!((leds.len(), usages.len()), (88, 88));
        // Some, from the documentation's list.
        for (led, usage) in [
            (1, 0x29),
            (36, 0x2C),
            (60, 0xE6),
            (70, 0x34),
            (78, 0x65),
            (82, 0x28),
            (87, 0x52),
            (90, 0x46),
            (99, 0x4B),
        ] {
            assert_eq!(usage_of(led), Some(usage), "LED {led}");
        }
        for none in [0, 24, 72, 91, 97, 103, 105] {
            assert_eq!(usage_of(none), None, "LED {none}");
        }
    }

    /// Whatever is not listed is refused; what writes to the keyboard's memory is told apart.
    #[test]
    fn only_listed_requests_are_allowed() {
        for command in 0..=u8::MAX {
            let alone = match command {
                0x07 => Some(Access::Volatile),
                0x0B | 0x13 | 0x14 | 0xFE => Some(Access::Read),
                _ => None,
            };
            assert_eq!(access(&[command]), alone, "{command:02X}");
            for argument in 0..=u8::MAX {
                let expected = (command == 0x04 && (1..=4).contains(&argument)).then_some(Access::Volatile);
                assert_eq!(access(&[command, argument]), expected, "{command:02X} {argument:02X}");
                // The properties described of a profile, and no other.
                let known = (1..=4).contains(&command) && matches!(argument, 2 | 3 | 0x0A..=0xF9);
                assert_eq!(access(&[0x06, command, argument]), known.then_some(Access::Read));
                assert_eq!(access(&[0x05, command, argument, 1]), known.then_some(Access::Flash));
                assert_eq!(access(&[0x05, command, argument]), None, "nothing to write");
            }
            assert_eq!(access(&[0x0F, command, 0, 1, 2, 3, 50]).is_some(), command == 0x06);
        }
        let mut show = vec![0x0F, 0x03];
        show.resize(2 + 3 * 106, 9);
        assert_eq!(access(&show), Some(Access::Volatile));
        assert_eq!(access(&show[..show.len() - 1]), None, "too short");
        assert_eq!(access(&[]), None);
    }
}
