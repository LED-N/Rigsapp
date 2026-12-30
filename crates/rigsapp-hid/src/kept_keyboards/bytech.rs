//! AULA's magnetic HERO 68 XS, by its cable or its 2.4 GHz receiver.
//!
//! A message is 63 bytes, `[command, argument, kind, pages, page, length, data (56)…, check]`, and
//! the answer begins the same. By the cable, it fits in one report (number 9). By the receiver, it
//! goes 14 bytes at a time, and each side confirms every part it gets.
//!
//! What each key has is in tables of records that begin with the number of the key: a read sends
//! the numbers, a write the whole records. The keyboard has several profiles, and only says what
//! is in the one in use: a backup goes through them all, then comes back.
//!
//! The receiver's USB number may be that of other models: a keyboard that does not say it is this
//! one is refused.
//!
//! Left out: two keys that exclude each other (the numbers of the choices are not written down),
//! the four-step, held and toggled keys, the areas that never act at both ends of a key, macros,
//! the delay before sleep (its unit is not known), and calibration.

use std::time::{Duration, Instant};

use super::aula::{FN, decode, encode, plain};
use super::{
    BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, PROFILE, Shown, accepted, merged, mostly, not_kept, refused,
};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, is_silence, silence};
use crate::transport::Transport;

pub const VENDOR: u16 = 0x372E;
pub const USAGE: (u16, u16) = (0xFF60, 0x61);
pub const REPORT: u8 = 9;
const CABLE: u16 = 0x103E;
const RECEIVER: u16 = 0x106C;

/// The one model known, as it names itself.
const MODEL: [u8; 6] = [0x12, 0, 0, 0, 0, 0x10];

const LEN: usize = 63;
const DATA: usize = 6;
const DATA_MAX: usize = 56;
/// The length of a part by the receiver, without the report's number, and what it holds.
const PART_LEN: usize = 19;
const PART_MAX: usize = 14;
const PART: u8 = 0x66;
const TRIES: usize = 3;
const PATIENCE: Duration = Duration::from_millis(1000);
/// How long the receiver has to confirm a part.
const CONFIRM: Duration = Duration::from_millis(100);

/// The commands that read; those that write have the same number without this bit.
const READS: u8 = 0x80;
const WHO: u8 = 0x82;
const WHO_MODEL: u8 = 1;
const WHO_FIRMWARE: u8 = 2;
const WHO_MORE: u8 = 0x0F;
const SETTING: u8 = 0x84;
const BATTERY: u8 = 0x87;
const IN_USE: u8 = 0x90;

const LIGHTS: u8 = 0x01;
const SIDES: u8 = 0x06;
const NO_WINDOWS: u8 = 0x15;
const RATE: u8 = 0x17;
const SWAP: u8 = 0x21;
/// The settings Rigsapp changes, and their length.
const SETTINGS: [(u8, usize); 5] = [(LIGHTS, 7), (SIDES, 7), (NO_WINDOWS, 1), (RATE, 1), (SWAP, 1)];

/// What every key has a record of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    Jobs(Layer),
    Colours,
    Depths,
    Rapid,
}

impl Table {
    const ALL: [Self; 5] = [
        Self::Jobs(Layer::Alone),
        Self::Jobs(Layer::WithFn),
        Self::Colours,
        Self::Depths,
        Self::Rapid,
    ];

    /// The command that reads it, its argument, and the length of a record without the key.
    fn request(self) -> (u8, u8, usize) {
        match self {
            Self::Jobs(Layer::Alone) => (0x83, 0, 4),
            Self::Jobs(Layer::WithFn) => (0x83, 1, 4),
            Self::Colours => (0x86, 0, 3),
            // `[micrometres (2), 0]`.
            Self::Depths => (0x93, 0, 3),
            // `[on, down (2), up (2), 0]`, in micrometres.
            Self::Rapid => (0x99, 0, 6),
        }
    }
}

fn allowed(command: u8, argument: u8) -> bool {
    let is_table = |known: u8| {
        Table::ALL
            .iter()
            .any(|table| (table.request().0, table.request().1) == (known, argument))
    };
    match command {
        WHO => matches!(argument, WHO_MODEL | WHO_FIRMWARE | WHO_MORE),
        BATTERY => argument == 0,
        _ => match command | READS {
            SETTING => SETTINGS.iter().any(|(setting, _)| *setting == argument),
            IN_USE => argument == 0,
            known => is_table(known),
        },
    }
}

/// In the order of the keyboard's codes.
const RATES: [i32; 7] = [1000, 500, 250, 125, 8000, 4000, 2000];
const USUAL_PROFILES: u8 = 3;

/// The bytes of a zone's lights: the effect, all the colours or one, red, green, blue, the
/// brightness, the speed.
const EFFECT: usize = 0;
const EVERY_COLOUR: usize = 1;
const COLOUR: usize = 2;
const BRIGHT: usize = 5;
const SPEED: usize = 6;
const ALL_COLOURS: u8 = 7;
const BRIGHTEST: u8 = 20;
const FASTEST: u8 = 4;
const SIDES_STEADY: u8 = 3;

const OFF: u8 = 0;
const BREATHING: u8 = 2;
const WAVE: u8 = 3;
const REACTIVE: u8 = 4;
const RIPPLES: u8 = 7;
const STARS: u8 = 8;
const KEY_BY_KEY: u8 = 19;
/// Rigsapp's number of each effect: those of AULA's other keyboards, then the ones they lack.
const EFFECTS: [i32; 20] = [
    100, 101, 102, 103, 112, 105, 106, 107, 108, 119, 120, 121, 109, 113, 114, 115, 116, 117, 118, 199,
];

const REPORT_RATE: &str = "report-rate";
const DISABLE_WINDOWS: &str = "disable-windows";
const WASD_SWAP: &str = "wasd-swap";
const LIGHT_EFFECT: &str = "light-effect";
const LIGHT_SPEED: &str = "light-speed";
const RAINBOW_LIGHT: &str = "rainbow-light";
const SIDE_LIGHTS: &str = "side-lights";

/// The longest press of the shortest of these switches: the keyboard does not say its own.
const TRAVEL: u8 = 33;
/// A tenth of a millimetre.
const TENTH: u16 = 100;

/// The number of each key and its HID usage; Fn is not one of them.
const KEYS: [(u8, u8); 67] = [
    (0x01, 0x29),
    (0x0F, 0x1E),
    (0x10, 0x1F),
    (0x11, 0x20),
    (0x12, 0x21),
    (0x13, 0x22),
    (0x14, 0x23),
    (0x15, 0x24),
    (0x16, 0x25),
    (0x17, 0x26),
    (0x18, 0x27),
    (0x19, 0x2D),
    (0x1A, 0x2E),
    (0x1B, 0x2A),
    (0x62, 0x49),
    (0x1C, 0x2B),
    (0x1D, 0x14),
    (0x1E, 0x1A),
    (0x1F, 0x08),
    (0x20, 0x15),
    (0x21, 0x17),
    (0x22, 0x1C),
    (0x23, 0x18),
    (0x24, 0x0C),
    (0x25, 0x12),
    (0x26, 0x13),
    (0x27, 0x2F),
    (0x28, 0x30),
    (0x29, 0x31),
    (0x63, 0x4C),
    (0x2A, 0x39),
    (0x2B, 0x04),
    (0x2C, 0x16),
    (0x2D, 0x07),
    (0x2E, 0x09),
    (0x2F, 0x0A),
    (0x30, 0x0B),
    (0x31, 0x0D),
    (0x32, 0x0E),
    (0x33, 0x0F),
    (0x34, 0x33),
    (0x35, 0x34),
    (0x36, 0x28),
    (0x66, 0x4B),
    (0x37, 0xE1),
    (0x38, 0x1D),
    (0x39, 0x1B),
    (0x3A, 0x06),
    (0x3B, 0x19),
    (0x3C, 0x05),
    (0x3D, 0x11),
    (0x3E, 0x10),
    (0x3F, 0x36),
    (0x40, 0x37),
    (0x41, 0x38),
    (0x42, 0xE5),
    (0x4A, 0x52),
    (0x67, 0x4E),
    (0x43, 0xE0),
    (0x44, 0xE3),
    (0x45, 0xE2),
    (0x46, 0x2C),
    (0x47, 0xE6),
    (0x49, 0xE4),
    (0x4C, 0x50),
    (0x4B, 0x51),
    (0x4D, 0x4F),
];

/// Where a piece of an [`Image`] is: the profile, then a setting, or a table and its key.
fn setting_place(profile: u8, setting: u8) -> u32 {
    u32::from(profile) << 24 | u32::from(setting)
}

fn table_place(profile: u8, table: usize) -> u32 {
    u32::from(profile) << 24 | 0x1_0000 | u32::try_from(table).unwrap_or_default()
}

pub fn is_known(product_id: u16) -> bool {
    matches!(product_id, CABLE | RECEIVER)
}

/// What came from the receiver.
enum Heard {
    /// It got this part: `(sequence, part)`.
    Confirmed(u8, u8),
    Message(Vec<u8>),
}

pub struct Bytech<T> {
    transport: T,
    by_receiver: bool,
    sequence: u8,
    /// The parts of the message being received.
    parts: Vec<u8>,
    firmware: String,
    profiles: u8,
    original: Option<Image>,
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

fn check(message: &[u8]) -> u8 {
    0xFF - REPORT.wrapping_add(sum(&message[..LEN - 1]))
}

/// One part of a message, or, without data, the confirmation of one.
fn part(sequence: u8, total: u8, index: u8, data: &[u8]) -> Vec<u8> {
    let bit = |shift: u8| (sequence >> shift & 1) << 7;
    let len = u8::try_from(data.len()).unwrap_or_default();
    let mut part = vec![PART, bit(2) | total, bit(1) | index, bit(0) | len];
    part.extend(data);
    part.push(sum(&part));
    part.resize(PART_LEN, 0);
    part.insert(0, REPORT);
    part
}

impl<T: Transport + Send> Bytech<T> {
    pub fn connect(transport: T, product_id: u16) -> Result<Self, Error> {
        let mut keyboard = Self {
            transport,
            by_receiver: product_id == RECEIVER,
            sequence: 1,
            parts: Vec::new(),
            firmware: String::new(),
            profiles: USUAL_PROFILES,
            original: None,
        };
        let who = keyboard.ask(WHO, WHO_MODEL, &[0; 6])?;
        if who[..6] != MODEL {
            return Err(refused(format!(
                "this keyboard is not one Rigsapp knows ({:02X?})",
                &who[..6]
            )));
        }
        let firmware = keyboard.ask(WHO, WHO_FIRMWARE, &[0; 2])?;
        keyboard.firmware = format!("{}.{:02x}0", firmware[1], firmware[0]);
        if let Some(more) = answered(keyboard.ask(WHO, WHO_MORE, &[]))?
            && (1..=8).contains(&more[18])
        {
            keyboard.profiles = more[18];
        }
        Ok(keyboard)
    }

    /// Sends one message and returns the data of its answer, all of its places.
    fn ask(&mut self, command: u8, argument: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        self.ask_page(command, argument, (1, 0), data)
    }

    fn ask_page(&mut self, command: u8, argument: u8, pages: (u8, u8), data: &[u8]) -> Result<Vec<u8>, Error> {
        if !allowed(command, argument) || data.len() > DATA_MAX {
            return Err(refused(format!(
                "request {command:02X} {argument:02X} is not one Rigsapp may send"
            )));
        }
        let len = u8::try_from(data.len()).unwrap_or_default();
        let mut message = vec![command, argument, 0, pages.0, pages.1, len];
        message.extend(data);
        message.resize(LEN, 0);
        message[LEN - 1] = check(&message);
        for _ in 0..TRIES {
            while self.transport.read(Duration::ZERO)?.is_some() {}
            self.parts.clear();
            if self.by_receiver {
                self.send_in_parts(&message)?;
            } else {
                self.transport.write(&[&[REPORT], message.as_slice()].concat())?;
            }
            let end = Instant::now() + PATIENCE;
            while let Some(heard) = self.hear(end)? {
                if let Heard::Message(answer) = heard
                    && answer[..2] == message[..2]
                    && answer[3..5] == message[3..5]
                {
                    return Ok(answer[DATA..LEN - 1].to_vec());
                }
            }
        }
        Err(silence())
    }

    fn send_in_parts(&mut self, message: &[u8]) -> Result<(), Error> {
        let whole = [&[REPORT], message].concat();
        let total = u8::try_from(whole.len().div_ceil(PART_MAX)).unwrap_or_default();
        for (index, data) in (1..).zip(whole.chunks(PART_MAX)) {
            let sequence = self.sequence;
            self.sequence = (sequence + 1) % 8;
            let mut confirmed = false;
            for _ in 0..TRIES {
                self.transport.write(&part(sequence, total, index, data))?;
                let end = Instant::now() + CONFIRM;
                while let Some(heard) = self.hear(end)? {
                    if matches!(heard, Heard::Confirmed(s, i) if (s, i) == (sequence, index)) {
                        confirmed = true;
                        break;
                    }
                }
                if confirmed {
                    break;
                }
            }
            if !confirmed {
                return Err(silence());
            }
        }
        Ok(())
    }

    /// The next thing the keyboard says, before `end`.
    fn hear(&mut self, end: Instant) -> Result<Option<Heard>, Error> {
        while let Some(report) = self.transport.read(end.saturating_duration_since(Instant::now()))? {
            let Some((&REPORT, body)) = report.split_first() else {
                continue;
            };
            if !self.by_receiver {
                if body.len() >= LEN && body[LEN - 1] == check(body) {
                    return Ok(Some(Heard::Message(body[..LEN].to_vec())));
                }
                continue;
            }
            if body.len() < PART_LEN || body[0] != PART {
                continue;
            }
            let sequence = body[1] >> 7 << 2 | body[2] >> 7 << 1 | body[3] >> 7;
            let (total, index, len) = (body[1] & 0x7F, body[2] & 0x7F, usize::from(body[3] & 0x7F));
            if len > PART_MAX || body[4 + len] != sum(&body[..4 + len]) {
                continue;
            }
            if len == 0 {
                return Ok(Some(Heard::Confirmed(sequence, index)));
            }
            self.transport.write(&part(sequence, total, index, &[]))?;
            if index == 1 {
                self.parts.clear();
            }
            // A part said again, or the end of a message whose beginning was missed.
            if self.parts.len() != PART_MAX * (usize::from(index).saturating_sub(1)) {
                continue;
            }
            self.parts.extend(&body[4..4 + len]);
            if index == total {
                let message = std::mem::take(&mut self.parts);
                if message.len() == LEN && message[LEN - 1] == check(&message) {
                    return Ok(Some(Heard::Message(message)));
                }
            }
        }
        Ok(None)
    }

    /// `None`: this keyboard does not answer for it.
    fn setting(&mut self, setting: u8) -> Result<Option<Vec<u8>>, Error> {
        let len = SETTINGS
            .iter()
            .find(|(known, _)| *known == setting)
            .map(|(_, len)| *len);
        let answer = answered(self.ask(SETTING, setting, &[]))?;
        Ok(answer.map(|mut answer| {
            answer.truncate(len.unwrap_or_default());
            answer
        }))
    }

    /// Writes a setting unless the keyboard already has it, and reads it again.
    fn write_setting(&mut self, setting: u8, wanted: &[u8]) -> Result<bool, Error> {
        let before = self.setting(setting)?.ok_or_else(silence)?;
        if before == wanted {
            return Ok(false);
        }
        if before.len() != wanted.len() {
            return Err(refused("this setting does not have the right length"));
        }
        self.ask(SETTING & !READS, setting, wanted)?;
        let now = self.setting(setting)?.ok_or_else(silence)?;
        // The speed of an effect that does not move goes back to zero.
        let compared = if wanted.len() > SPEED { SPEED } else { wanted.len() };
        if now[..compared] == wanted[..compared] {
            Ok(true)
        } else {
            Err(not_kept("the change"))
        }
    }

    fn change_lights(&mut self, zone: u8, change: impl FnOnce(&mut [u8])) -> Result<(), Error> {
        let mut lights = self.setting(zone)?.ok_or_else(silence)?;
        change(&mut lights);
        self.write_setting(zone, &lights)?;
        Ok(())
    }

    /// The records of these keys, one after the other, without the numbers of the keys.
    fn records(&mut self, table: Table, keys: &[u8]) -> Result<Vec<u8>, Error> {
        let (command, argument, len) = table.request();
        let batches: Vec<&[u8]> = keys.chunks(DATA_MAX / (2 + len)).collect();
        let total = u8::try_from(batches.len()).unwrap_or_default();
        let mut records = Vec::with_capacity(keys.len() * len);
        for (page, batch) in (0..).zip(batches) {
            let numbers: Vec<u8> = batch.iter().flat_map(|key| [0, *key]).collect();
            let answer = self.ask_page(command, argument, (total, page), &numbers)?;
            for (key, record) in batch.iter().zip(answer.chunks_exact(2 + len)) {
                if record[..2] != [0, *key] {
                    return Err(Error::Malformed("the keyboard answered for another key"));
                }
                records.extend(&record[2..]);
            }
        }
        Ok(records)
    }

    fn table(&mut self, table: Table) -> Result<Vec<u8>, Error> {
        self.records(table, &KEYS.map(|(key, _)| key))
    }

    /// Writes the records that differ from what the keyboard has, and reads them again.
    fn write_table(&mut self, table: Table, wanted: &[u8]) -> Result<bool, Error> {
        let (command, argument, len) = table.request();
        let before = self.table(table)?;
        if before.len() != wanted.len() {
            return Err(refused("this table does not have the right length"));
        }
        let changed: Vec<(u8, &[u8])> = KEYS
            .iter()
            .zip(before.chunks(len).zip(wanted.chunks(len)))
            .filter(|(_, (before, wanted))| before != wanted)
            .map(|((key, _), (_, wanted))| (*key, wanted))
            .collect();
        if changed.is_empty() {
            return Ok(false);
        }
        let batches: Vec<_> = changed.chunks(DATA_MAX / (2 + len)).collect();
        let total = u8::try_from(batches.len()).unwrap_or_default();
        for (page, batch) in (0..).zip(batches) {
            let data: Vec<u8> = batch
                .iter()
                .flat_map(|(key, record)| [&[0, *key], *record].concat())
                .collect();
            self.ask_page(command & !READS, argument, (total, page), &data)?;
        }
        let keys: Vec<u8> = changed.iter().map(|(key, _)| *key).collect();
        let sent: Vec<u8> = changed.iter().flat_map(|(_, record)| *record).copied().collect();
        if self.records(table, &keys)? == sent {
            Ok(true)
        } else {
            Err(not_kept("the change"))
        }
    }

    fn profile(&mut self) -> Result<u8, Error> {
        Ok(self.ask(IN_USE, 0, &[])?[0])
    }

    fn switch_to(&mut self, profile: u8) -> Result<(), Error> {
        if self.profile()? == profile {
            return Ok(());
        }
        self.ask(IN_USE & !READS, 0, &[profile])?;
        if self.profile()? == profile {
            Ok(())
        } else {
            Err(refused("the keyboard did not change profile"))
        }
    }

    /// Does `work` in each profile, then goes back to the one in use, even after an error.
    fn in_each_profile(&mut self, mut work: impl FnMut(&mut Self, u8) -> Result<(), Error>) -> Result<(), Error> {
        let in_use = self.profile()?;
        let mut done = Ok(());
        for profile in 0..self.profiles {
            done = self.switch_to(profile).and_then(|()| work(self, profile));
            if done.is_err() {
                break;
            }
        }
        done.and(self.switch_to(in_use))
    }

    fn options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        if self.profiles > 1 {
            let in_use = i32::from(self.profile()?) + 1;
            let all: Vec<i32> = (1..=i32::from(self.profiles)).collect();
            options.push(DeviceOption::choice(PROFILE, all, in_use));
        }
        if let Some(code) = self.setting(RATE)?
            && let Some(rate) = RATES.get(usize::from(code[0]))
        {
            let mut rates = RATES;
            rates.sort_unstable();
            options.push(DeviceOption::choice(REPORT_RATE, rates, *rate));
        }
        for (setting, id) in [(NO_WINDOWS, DISABLE_WINDOWS), (SWAP, WASD_SWAP)] {
            if let Some(value) = self.setting(setting)? {
                options.push(DeviceOption::switch(id, value[0] != 0));
            }
        }
        if let Some(lights) = self.setting(LIGHTS)?
            && let Some(effect) = EFFECTS.get(usize::from(lights[EFFECT]))
        {
            options.push(DeviceOption::choice(LIGHT_EFFECT, EFFECTS, *effect));
            if lights[EFFECT] != OFF {
                let brightness = lights[BRIGHT].min(BRIGHTEST);
                options.push(DeviceOption::range(
                    BRIGHTNESS,
                    (0, i32::from(BRIGHTEST), 1),
                    i32::from(brightness),
                ));
            }
            if !matches!(lights[EFFECT], OFF | 1 | KEY_BY_KEY) {
                let speed = i32::from(lights[SPEED].min(FASTEST)) * 100 / i32::from(FASTEST);
                options.push(DeviceOption::range(
                    LIGHT_SPEED,
                    (0, 100, 100 / i32::from(FASTEST)),
                    speed,
                ));
            }
            if !matches!(lights[EFFECT], OFF | KEY_BY_KEY) {
                options.push(DeviceOption::switch(RAINBOW_LIGHT, lights[EVERY_COLOUR] == ALL_COLOURS));
            }
        }
        if let Some(sides) = self.setting(SIDES)? {
            options.push(DeviceOption::switch(SIDE_LIGHTS, sides[EFFECT] != OFF));
        }
        Ok(options)
    }

    fn shown_depths(&mut self) -> Result<Vec<KeyDepth>, Error> {
        let tenths = |bytes: &[u8]| {
            let rounded = u16::from_be_bytes([bytes[0], bytes[1]]).saturating_add(TENTH / 2) / TENTH;
            u8::try_from(rounded).unwrap_or(u8::MAX).max(1)
        };
        let depths = self.table(Table::Depths)?;
        let rapid = self.table(Table::Rapid)?;
        let records = depths.chunks_exact(3).zip(rapid.chunks_exact(6));
        let shown = KEYS.iter().zip(records).map(|((_, usage), (depth, rapid))| KeyDepth {
            key: number_of(*usage),
            press: tenths(depth),
            rapid: if rapid[0] == 0 { 0 } else { tenths(&rapid[1..]) },
        });
        Ok(shown.collect())
    }

    fn light(&mut self) -> Result<Option<Light>, Error> {
        let Some(lights) = self.setting(LIGHTS)? else {
            return Ok(None);
        };
        let colour = Rgb::new(lights[COLOUR], lights[COLOUR + 1], lights[COLOUR + 2]);
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        let one_colour = lights[EVERY_COLOUR] != ALL_COLOURS;
        Ok(match lights[EFFECT] {
            OFF => Some(Light::Off),
            KEY_BY_KEY => {
                let colours = self.table(Table::Colours)?;
                let colours = KEYS
                    .iter()
                    .zip(colours.chunks_exact(3))
                    .map(|((_, usage), colour)| (number_of(*usage), Rgb::new(colour[0], colour[1], colour[2])));
                let (everywhere, keys) = mostly(colours.collect());
                Some(Light::Colours { everywhere, keys })
            }
            WAVE => Some(Light::Wave {
                period_ms,
                brightness,
                direction: Direction::Right,
            }),
            1 if one_colour => Some(Light::Colours {
                everywhere: colour,
                keys: Vec::new(),
            }),
            BREATHING if one_colour => Some(Light::Breathing {
                colour,
                period_ms,
                brightness,
            }),
            REACTIVE if one_colour => Some(Light::Reactive { colour }),
            RIPPLES if one_colour => Some(Light::Ripple { colour }),
            STARS if one_colour => Some(Light::Starlight { colour }),
            _ => None,
        })
    }

    fn lights() -> Lights {
        let kinds = [
            LightKind::Off,
            LightKind::Colours,
            LightKind::Breathing,
            LightKind::Wave,
            LightKind::Ripple,
            LightKind::Reactive,
            LightKind::Starlight,
        ];
        Lights::of_kinds(&kinds, KEYS.map(|(_, usage)| number_of(usage)).to_vec())
    }

    /// What was at this place before Rigsapp, in the profile in use.
    fn before(&self, place: u32) -> Option<&[u8]> {
        let pieces = &self.original.as_ref()?.pieces;
        let piece = pieces.iter().find(|(at, _)| *at == place);
        piece.map(|(_, bytes)| bytes.as_slice())
    }

    /// What a key did before Rigsapp; `None`: not known, for a key with Fn.
    fn own(&self, profile: u8, layer: Layer, at: usize) -> Option<[u8; 4]> {
        let table = Table::ALL.iter().position(|table| *table == Table::Jobs(layer))?;
        let saved = self
            .before(table_place(profile, table))
            .and_then(|jobs| jobs.get(4 * at..4 * at + 4));
        match (saved, layer) {
            (Some(saved), _) => saved.try_into().ok(),
            (None, Layer::Alone) => Some(plain(KEYS[at].1)),
            (None, Layer::WithFn) => None,
        }
    }

    fn jobs(&mut self) -> Result<Vec<KeyJob>, Error> {
        let profile = self.profile()?;
        let mut jobs = Vec::new();
        for layer in [Layer::Alone, Layer::WithFn] {
            let table = self.table(Table::Jobs(layer))?;
            for (at, (entry, (_, usage))) in table.chunks_exact(4).zip(KEYS).enumerate() {
                let entry = [entry[0], entry[1], entry[2], entry[3]];
                if entry[0] == FN {
                    continue;
                }
                let job = match self.own(profile, layer, at) {
                    Some(own) if own != entry => decode(entry).map_or(Job::Unknown, Job::Other),
                    // The same, or a key with Fn that Rigsapp never changed.
                    _ => Job::Own,
                };
                jobs.push(KeyJob {
                    layer,
                    key: number_of(usage),
                    job,
                });
            }
        }
        Ok(jobs)
    }
}

/// `None` for a silence: this keyboard has no such thing.
fn answered(answer: Result<Vec<u8>, Error>) -> Result<Option<Vec<u8>>, Error> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(error) if is_silence(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

impl<T: Transport + Send> KeptKeyboard for Bytech<T> {
    fn maker(&self) -> &'static str {
        super::aula::MAKER
    }

    fn name(&self) -> &'static str {
        "HERO 68 XS"
    }

    fn serial(&self) -> Option<&str> {
        None
    }

    fn firmware(&self) -> Option<&str> {
        Some(&self.firmware)
    }

    fn remember(&mut self, original: Image) {
        self.original = Some(original);
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let answer = self.ask(BATTERY, 0, &[])?;
        let (percent, state) = (answer[0].min(100), answer[1]);
        Ok(Some(BatteryStatus {
            level: BatteryLevel::Percent(percent),
            charging: match state {
                state if state & 0x0F != 0 => Charging::Full,
                0 => Charging::Discharging,
                _ => Charging::Charging,
            },
            feature: 0,
            raw: [percent, state, 0, 0],
        }))
    }

    fn read(&mut self) -> Result<Shown, Error> {
        Ok(Shown {
            options: self.options()?,
            depths: self.shown_depths()?,
            travel: TRAVEL,
            lights: Some(Self::lights()),
            light: self.light()?,
            jobs: self.jobs()?,
            trouble: None,
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let number = accepted(&self.options()?, id, value)?;
        let small = u8::try_from(number).unwrap_or_default();
        let code = |list: &[i32]| {
            let place = list.iter().position(|known| *known == number);
            u8::try_from(place.unwrap_or_default()).unwrap_or_default()
        };
        match id {
            PROFILE => self.switch_to(small - 1),
            REPORT_RATE => self.write_setting(RATE, &[code(&RATES)]).map(drop),
            DISABLE_WINDOWS => self.write_setting(NO_WINDOWS, &[small]).map(drop),
            WASD_SWAP => self.write_setting(SWAP, &[small]).map(drop),
            LIGHT_EFFECT => self.change_lights(LIGHTS, |lights| lights[EFFECT] = code(&EFFECTS)),
            BRIGHTNESS => self.change_lights(LIGHTS, |lights| lights[BRIGHT] = small),
            LIGHT_SPEED => self.change_lights(LIGHTS, |lights| lights[SPEED] = small / (100 / FASTEST)),
            RAINBOW_LIGHT => self.change_lights(LIGHTS, |lights| {
                lights[EVERY_COLOUR] = if number == 1 { ALL_COLOURS } else { 0 };
            }),
            SIDE_LIGHTS => {
                let place = setting_place(self.profile()?, SIDES);
                let own = self.before(place).map(|sides| sides[EFFECT]).filter(|own| *own != OFF);
                self.change_lights(SIDES, |sides| {
                    sides[EFFECT] = if number == 1 { own.unwrap_or(SIDES_STEADY) } else { OFF };
                })
            }
            _ => Err(refused(format!("this keyboard has no setting \"{id}\""))),
        }
    }

    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        let Some(wanted) = wanted else {
            // As they were before Rigsapp.
            let profile = self.profile()?;
            for (at, table) in Table::ALL.into_iter().enumerate() {
                if matches!(table, Table::Depths | Table::Rapid)
                    && let Some(before) = self.before(table_place(profile, at)).map(<[u8]>::to_vec)
                {
                    self.write_table(table, &before)?;
                }
            }
            return Ok(());
        };
        let now = self.shown_depths()?;
        let after = merged(&now, wanted, TRAVEL, 1)?;
        let mut depths = self.table(Table::Depths)?;
        let mut rapid = self.table(Table::Rapid)?;
        let records = depths.chunks_exact_mut(3).zip(rapid.chunks_exact_mut(6));
        for ((before, after), (depth, rapid)) in now.iter().zip(&after).zip(records) {
            let units = |tenths: u8| (u16::from(tenths) * TENTH).to_be_bytes();
            if before.press != after.press {
                depth[..2].copy_from_slice(&units(after.press));
            }
            if before.rapid != after.rapid {
                rapid[0] = u8::from(after.rapid != 0);
                if after.rapid != 0 {
                    rapid[1..3].copy_from_slice(&units(after.rapid));
                    rapid[3..5].copy_from_slice(&units(after.rapid));
                }
            }
        }
        self.write_table(Table::Depths, &depths)?;
        self.write_table(Table::Rapid, &rapid)?;
        Ok(())
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        let cannot = || refused("the keyboard cannot show this light");
        if !Self::lights().accepts(light) {
            return Err(cannot());
        }
        let (effect, colour) = match light {
            Light::Off => (OFF, None),
            Light::Colours { everywhere, keys } => {
                let colours: Vec<u8> = KEYS
                    .iter()
                    .flat_map(|(_, usage)| {
                        let own = keys.iter().rev().find(|(key, _)| *key == number_of(*usage));
                        own.map_or(*everywhere, |(_, colour)| *colour).to_bytes()
                    })
                    .collect();
                self.write_table(Table::Colours, &colours)?;
                (KEY_BY_KEY, None)
            }
            Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
            Light::Wave { .. } => (WAVE, None),
            Light::Ripple { colour } => (RIPPLES, Some(*colour)),
            Light::Reactive { colour } => (REACTIVE, Some(*colour)),
            Light::Starlight { colour } => (STARS, Some(*colour)),
            Light::Cycle { .. } | Light::Painted { .. } => return Err(cannot()),
        };
        self.change_lights(LIGHTS, |lights| {
            lights[EFFECT] = effect;
            if let Some(colour) = colour {
                lights[EVERY_COLOUR] = 0;
                lights[COLOUR..COLOUR + 3].copy_from_slice(&colour.to_bytes());
            }
            if effect != OFF && lights[BRIGHT] == 0 {
                lights[BRIGHT] = BRIGHTEST;
            }
        })
    }

    fn remap(&mut self, layer: Layer, key: u8, to: Option<Remap>) -> Result<(), Error> {
        let at = KEYS.iter().position(|(_, usage)| number_of(*usage) == key);
        let at = at.ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?;
        let profile = self.profile()?;
        let wanted = match to {
            Some(to) => Some(encode(to).ok_or_else(|| refused("this keyboard cannot do that with a key"))?),
            None => self.own(profile, layer, at),
        };
        let Some(wanted) = wanted else { return Ok(()) };
        let mut jobs = self.table(Table::Jobs(layer))?;
        if jobs[4 * at] == FN {
            return Err(refused("this key cannot be changed from Rigsapp"));
        }
        jobs[4 * at..4 * at + 4].copy_from_slice(&wanted);
        self.write_table(Table::Jobs(layer), &jobs)?;
        Ok(())
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = Vec::new();
        self.in_each_profile(|keyboard, profile| {
            for (setting, _) in SETTINGS {
                if let Some(bytes) = keyboard.setting(setting)? {
                    pieces.push((setting_place(profile, setting), bytes));
                }
            }
            for (at, table) in Table::ALL.into_iter().enumerate() {
                pieces.push((table_place(profile, at), keyboard.table(table)?));
            }
            Ok(())
        })?;
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let piece = |place: u32| image.pieces.iter().find(|(at, _)| *at == place).map(|(_, bytes)| bytes);
        let known = |place: u32| {
            (0..self.profiles).any(|profile| {
                SETTINGS
                    .iter()
                    .any(|(setting, _)| setting_place(profile, *setting) == place)
                    || (0..Table::ALL.len()).any(|table| table_place(profile, table) == place)
            })
        };
        if !image.pieces.iter().all(|(place, _)| known(*place)) {
            return Err(refused("this backup is not from this model"));
        }
        let mut changed = 0;
        self.in_each_profile(|keyboard, profile| {
            for (at, table) in Table::ALL.into_iter().enumerate() {
                if let Some(bytes) = piece(table_place(profile, at)) {
                    changed += usize::from(keyboard.write_table(table, bytes)?);
                }
            }
            for (setting, _) in SETTINGS {
                if let Some(bytes) = piece(setting_place(profile, setting)) {
                    changed += usize::from(keyboard.write_setting(setting, bytes)?);
                }
            }
            Ok(())
        })?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::fake::Answering;

    /// What it keeps, by profile, command and argument (and key).
    #[derive(Default)]
    struct Fake {
        profile: u8,
        kept: BTreeMap<(u8, u8, u8, u8), Vec<u8>>,
        writes: usize,
        parts: Vec<u8>,
        by_receiver: bool,
    }

    fn new_record(command: u8, argument: u8, key: u8) -> Vec<u8> {
        let usage = KEYS.iter().find(|known| known.0 == key).unwrap().1;
        match (command, argument) {
            (0x83, 0) => plain(usage).to_vec(),
            (0x83, _) => vec![0; 4],
            (0x86, _) => vec![0, 0, 9],
            (0x93, _) => vec![0x07, 0xD0, 0],
            _ => vec![0, 0x01, 0xF4, 0x01, 0xF4, 0],
        }
    }

    fn reply(state: &mut Fake, message: &[u8]) -> Vec<u8> {
        assert_eq!((message.len(), message[LEN - 1]), (LEN, check(message)));
        let mut told = message.to_vec();
        let (command, argument, len) = (message[0], message[1], usize::from(message[5]));
        let data = &message[DATA..DATA + len];
        let is_write = command & READS == 0;
        state.writes += usize::from(is_write);
        match command | READS {
            WHO => match argument {
                WHO_MODEL => told[DATA..DATA + 6].copy_from_slice(&MODEL),
                WHO_FIRMWARE => told[DATA..DATA + 2].copy_from_slice(&[0x17, 1]),
                _ => told[DATA + 18] = 2,
            },
            BATTERY => told[DATA..DATA + 2].copy_from_slice(&[64, 0x10]),
            IN_USE if is_write => state.profile = data[0],
            IN_USE => told[DATA] = state.profile,
            SETTING => {
                let name = (state.profile, SETTING, argument, 0);
                if is_write {
                    state.kept.insert(name, data.to_vec());
                }
                let new = match argument {
                    LIGHTS => vec![3, 7, 255, 0, 0, 20, 2],
                    SIDES => vec![2, 7, 0, 0, 0, 4, 2],
                    _ => vec![0],
                };
                let value = state.kept.get(&name).unwrap_or(&new);
                told[DATA..DATA + value.len()].copy_from_slice(value);
            }
            reading => {
                let table = Table::ALL.iter().find(|table| table.request().0 == reading).unwrap();
                let len = table.request().2;
                let step = if is_write { 2 + len } else { 2 };
                for (n, asked) in data.chunks(step).enumerate() {
                    let name = (state.profile, reading, argument, asked[1]);
                    if is_write {
                        state.kept.insert(name, asked[2..].to_vec());
                    } else {
                        let new = new_record(reading, argument, asked[1]);
                        let record = state.kept.get(&name).unwrap_or(&new);
                        let at = DATA + n * (2 + len);
                        told[at..at + 2].copy_from_slice(asked);
                        told[at + 2..at + 2 + len].copy_from_slice(record);
                    }
                }
            }
        }
        told[LEN - 1] = check(&told);
        told
    }

    fn answer(state: &mut Fake, report: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!(report[0], REPORT);
        if !state.by_receiver {
            return vec![[&[REPORT], reply(state, &report[1..]).as_slice()].concat()];
        }
        assert_eq!(report.len(), 1 + PART_LEN);
        let len = usize::from(report[4] & 0x7F);
        if len == 0 {
            return Vec::new();
        }
        let sequence = report[2] >> 7 << 2 | report[3] >> 7 << 1 | report[4] >> 7;
        let (total, index) = (report[2] & 0x7F, report[3] & 0x7F);
        let mut told = vec![part(sequence, total, index, &[])];
        state.parts.extend(&report[5..5 + len]);
        if index == total {
            let whole = std::mem::take(&mut state.parts);
            let answer = reply(state, &whole[1..]);
            told.extend((1..).zip(answer.chunks(PART_MAX)).map(|(n, data)| part(n, 5, n, data)));
        }
        told
    }

    fn hero(product_id: u16) -> (Bytech<Answering<Fake>>, Answering<Fake>) {
        let state = Fake {
            by_receiver: product_id == RECEIVER,
            ..Fake::default()
        };
        let device = Answering::with_many(state, answer);
        (Bytech::connect(device.clone(), product_id).unwrap(), device)
    }

    fn value(shown: &Shown, id: &str) -> Option<i32> {
        shown.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn only_these_requests_are_sent() {
        // Factory reset, calibration, macros and what makes keys work together are not in it.
        for command in [0x11, 0x94, 0x14, 0x05, 0x85, 0x12, 0x92, 0x02, 0x07, 0x08, 0x15] {
            assert!(
                (0..=u8::MAX).all(|argument| !allowed(command, argument)),
                "{command:02X}"
            );
        }
        assert!(!allowed(0x04, 0x19));
        assert!(allowed(0x04, RATE) && allowed(0x03, 1) && !allowed(0x03, 2));
    }

    #[test]
    fn a_message_is_checked_as_the_documentation_shows() {
        let mut message = vec![0x82, 1, 0, 1, 0, 6];
        message.resize(LEN, 0);
        assert_eq!(check(&message), 0x6C);
        message[DATA..DATA + 6].copy_from_slice(&MODEL);
        assert_eq!(check(&message), 0x4A);
    }

    #[test]
    fn settings_are_kept_by_the_cable_and_by_the_receiver() {
        for product_id in [CABLE, RECEIVER] {
            let (mut keyboard, _device) = hero(product_id);
            assert_eq!(keyboard.firmware(), Some("1.170"));
            let battery = keyboard.battery().unwrap().unwrap();
            assert_eq!(
                (battery.level, battery.charging),
                (BatteryLevel::Percent(64), Charging::Charging)
            );
            for (id, before, after) in [
                (REPORT_RATE, 1000, 8000),
                (DISABLE_WINDOWS, 0, 1),
                (WASD_SWAP, 0, 1),
                (LIGHT_EFFECT, 103, 119),
                (BRIGHTNESS, 20, 5),
                (LIGHT_SPEED, 50, 100),
                (RAINBOW_LIGHT, 1, 0),
                (SIDE_LIGHTS, 1, 0),
                (PROFILE, 1, 2),
            ] {
                assert_eq!(value(&keyboard.read().unwrap(), id), Some(before), "{id}");
                keyboard.set_option(id, after.into()).unwrap();
                assert_eq!(value(&keyboard.read().unwrap(), id), Some(after), "{id}");
            }
        }
    }

    #[test]
    fn depths_colours_and_jobs_go_to_the_right_keys_and_back() {
        let (mut keyboard, device) = hero(CABLE);
        let original = keyboard.read_image().unwrap();
        keyboard.remember(original.clone());
        assert_eq!(device.state().writes, 2, "to the second profile and back");
        assert_eq!(device.state().profile, 0);

        let shown = keyboard.read().unwrap();
        let w = number_of(0x1A);
        assert_eq!((shown.depths.len(), shown.jobs.len()), (67, 134));
        assert!(shown.jobs.iter().all(|job| job.job == Job::Own));
        let depth = KeyDepth {
            key: w,
            press: 8,
            rapid: 2,
        };
        keyboard.set_depths(Some(&[depth])).unwrap();
        assert!(keyboard.read().unwrap().depths.contains(&depth));
        assert_eq!(device.state().kept[&(0, 0x93, 0, 0x1E)], [0x03, 0x20, 0]);

        let light = Light::Colours {
            everywhere: Rgb::new(1, 2, 3),
            keys: vec![(w, Rgb::new(255, 0, 0))],
        };
        keyboard.set_light(&light).unwrap();
        assert_eq!(keyboard.read().unwrap().light, Some(light));

        let volume = Remap::Key {
            usage: 0x3A,
            modifiers: 0,
        };
        keyboard.remap(Layer::WithFn, w, Some(volume)).unwrap();
        let jobs = keyboard.read().unwrap().jobs;
        let changed: Vec<_> = jobs.into_iter().filter(|job| job.job != Job::Own).collect();
        assert_eq!(
            changed,
            [KeyJob {
                layer: Layer::WithFn,
                key: w,
                job: Job::Other(volume)
            }]
        );

        assert_eq!(keyboard.put_back(&original).unwrap(), 5);
        assert_eq!(keyboard.read_image().unwrap(), original);
        assert_eq!(keyboard.put_back(&original).unwrap(), 0);
    }
}
