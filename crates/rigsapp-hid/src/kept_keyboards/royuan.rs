//! Keyboards with a RongYuan (ROYUAN) chip: Akko, MonsGeek, Attack Shark, Epomaker, YUNZII,
//! Skyloong, MSI's STRIKE 700 HE and many more ([`royuan_models`](super::royuan_models)).
//!
//! A request is a feature report of 64 bytes, `[command, …]`, with `0xFF` less the sum of what
//! precedes it at byte 7 (8 for the lights). The answer is the next feature report read; it begins
//! with the command, but for the tables, which are bare: one read too early is the one before.
//!
//! Two generations have other numbers for the same commands, and what reads something in one may
//! write in the other: a keyboard that says a number Rigsapp does not know is left alone.
//!
//! What each key does is read in the keyboard itself, before Rigsapp changes anything: that is how
//! Rigsapp knows which key is where.
//!
//! By cable only. Left out: macros, the four-step keys, mod-tap, toggle, snap tap, calibration,
//! dead zones, the Fn layer of a Mac, screens, and the lights that follow the music.

use std::thread::sleep;
use std::time::Duration;

use super::royuan_models::{self as models, Dialect, Model};
use super::{
    BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, PROFILE, Shown, accepted, merged, mostly, not_kept, refused,
};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

/// What the page calls a brand Rigsapp has no name for: the maker of the chip.
const MAKER: &str = "RongYuan";
pub const USAGE: (u16, u16) = (0xFFFF, 2);
/// The report number included.
pub const REPORT_LEN: usize = 65;
const LEN: usize = 64;
const SUM: usize = 7;
const DATA: usize = 8;
const TRIES: usize = 6;

/// How many places the tables have; no keyboard has as many keys.
const PLACES: usize = 128;
/// Those with a colour.
const COLOURED: usize = 126;

const IDENTITY: u8 = 0x8F;
const SET_LIGHTS: u8 = 0x07;
const GET_LIGHTS: u8 = 0x87;
const SET_SIDES: u8 = 0x08;
const GET_SIDES: u8 = 0x88;
const SET_DEPTH: u8 = 0x65;
const GET_DEPTH: u8 = 0xE5;
/// Of the newer ones: how fine their depths are.
const GET_FEATURES: u8 = 0xE6;
const SET_EXTRAS: u8 = 0x09;
const GET_EXTRAS: u8 = 0x89;
const SET_COLOURS: u8 = 0x0C;
const GET_COLOURS: u8 = 0x8C;
/// The keys' colours are kept in several places: the first one is used.
const COLOURS_SLOT: u8 = 0;

const OFF: u8 = 0;
const STEADY: u8 = 1;
const BREATHING: u8 = 2;
const CYCLE: u8 = 3;
const WAVE: u8 = 4;
const RIPPLE: u8 = 5;
const RAINDROPS: u8 = 6;
const REACTIVE: u8 = 8;
const KEY_BY_KEY: u8 = 13;
/// Without those that need the maker's program (music, screen, animations).
const EFFECTS: [u8; 19] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 18, 19];
const BRIGHTEST: u8 = 4;
/// White is written so: the makers' programs do.
const WHITE: [u8; 3] = [0xFA, 0xFF, 0xFA];

const LIGHT_EFFECT: &str = "light-effect";
const SPEED: &str = "light-speed";
const RAINBOW_LIGHT: &str = "rainbow-light";
const SIDE_LIGHTS: &str = "side-lights";
const REPORT_RATE: &str = "report-rate";
const DEBOUNCE: &str = "key-debounce";
const AUTO_SLEEP: &str = "auto-sleep";
const WASD_SWAP: &str = "wasd-swap";
const STILL_RAPID: &str = "rapid-steady";
/// The effects of [`LIGHT_EFFECT`] are numbered from here: other keyboards have other lists.
const FIRST_EFFECT: i32 = 340;
const NEW_RATES: [i32; 7] = [8000, 4000, 2000, 1000, 500, 250, 125];
const OLD_RATES: [i32; 6] = [8000, 4000, 2000, 1000, 500, 125];
const SLEEPS: [i32; 7] = [60, 120, 300, 600, 900, 1800, 3600];
const MAX_DEBOUNCE: i32 = 50;

/// The tables of the depths.
const PRESS: u8 = 0;
const RELEASE: u8 = 1;
const RAPID_PRESS: u8 = 2;
const RAPID_RELEASE: u8 = 3;
const MODES: u8 = 7;
const DEPTHS: [u8; 5] = [PRESS, RELEASE, RAPID_PRESS, RAPID_RELEASE, MODES];
const RAPID: u8 = 0x80;

/// The places of an [`Image`]: the profile in use, what is common to all profiles, then what each
/// has (its number in the lowest byte).
const CHOSEN_PLACE: u32 = 0;
const RATE_PLACE: u32 = 0x100;
const DEBOUNCE_PLACE: u32 = 0x200;
const SLEEP_PLACE: u32 = 0x300;
const EXTRAS_PLACE: u32 = 0x400;
const COLOURS_PLACE: u32 = 0x500;
const LIGHTS_PLACE: u32 = 0x600;
const SIDES_PLACE: u32 = 0x700;
const KEYS_PLACE: u32 = 0x1000;
const FN_PLACE: u32 = 0x1100;
/// And the table's number in the second byte.
const DEPTHS_PLACE: u32 = 0x2000;

/// A kind of setting that is one short piece, and its commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Profile,
    Rate,
    Debounce,
    Sleep,
    Extras,
    Lights,
    Sides,
}

impl Block {
    /// `(read, write, where it is in the answer, where in the request, length)`.
    fn frame(self, dialect: Dialect) -> Option<(u8, u8, usize, usize, usize)> {
        let new = dialect == Dialect::New;
        Some(match (self, new) {
            (Self::Profile, true) => (0x84, 0x04, 1, 1, 1),
            (Self::Profile, false) => (0x85, 0x05, 1, 1, 1),
            (Self::Rate, true) => (0x83, 0x03, 2, 2, 1),
            (Self::Rate, false) => (0x84, 0x04, 2, 2, 1),
            (Self::Debounce, true) => (0x86, 0x06, 1, 1, 1),
            (Self::Debounce, false) => (0x91, 0x11, 2, 2, 1),
            (Self::Sleep, true) => (0x91, 0x11, 8, 8, 8),
            (Self::Sleep, false) => (0x92, 0x12, 1, 8, 8),
            (Self::Extras, true) => (GET_EXTRAS, SET_EXTRAS, 1, 1, 5),
            (Self::Extras, false) => return None,
            (Self::Lights, _) => (GET_LIGHTS, SET_LIGHTS, 1, 1, 7),
            (Self::Sides, _) => (GET_SIDES, SET_SIDES, 1, 1, 7),
        })
    }

    fn place(self, profile: u8) -> u32 {
        match self {
            Self::Profile => CHOSEN_PLACE,
            Self::Rate => RATE_PLACE,
            Self::Debounce => DEBOUNCE_PLACE,
            Self::Sleep => SLEEP_PLACE,
            Self::Extras => EXTRAS_PLACE + u32::from(profile),
            Self::Lights => LIGHTS_PLACE + u32::from(profile),
            Self::Sides => SIDES_PLACE + u32::from(profile),
        }
    }
}

/// Whether Rigsapp may send this request.
fn allowed(dialect: Dialect, request: &[u8]) -> bool {
    let [command, first, second, third, ..] = *request else {
        return false;
    };
    let new = dialect == Dialect::New;
    let has_keys = dialect != Dialect::OldLights;
    let blocks = [
        Block::Profile,
        Block::Rate,
        Block::Debounce,
        Block::Sleep,
        Block::Extras,
        Block::Lights,
        Block::Sides,
    ];
    let small = blocks
        .iter()
        .filter_map(|block| block.frame(dialect))
        .any(|(read, write, ..)| command == read || command == write);
    small
        || match command {
            IDENTITY => true,
            GET_FEATURES => new,
            // The keys: which profile, which page or place.
            0x8A => new && first < 4 && second == 0xFF && third < 8 && request[4] == 0,
            0x0A => new && first < 4 && usize::from(second) < PLACES && request[6] == 0,
            0x90 if new => first == 0 && second < 4 && third == 0xFF && request[4] < 8,
            0x10 => new && first == 0 && second < 4 && usize::from(third) < PLACES,
            0x89 | 0x90 => has_keys && first < 16 && second < 8,
            0x13 | 0x15 => !new && has_keys && first < 16 && usize::from(second) < PLACES,
            GET_COLOURS => new && first == COLOURS_SLOT && second == 0xFF && third < 6,
            SET_COLOURS => new && first == COLOURS_SLOT && second == 0xFF && third < 7,
            GET_DEPTH => has_keys && DEPTHS.contains(&first) && second == 1 && third < 4,
            SET_DEPTH => has_keys && DEPTHS.contains(&first) && second == 0 && usize::from(third) < PLACES,
            _ => false,
        }
}

fn encode(job: Remap) -> Option<[u8; 4]> {
    Some(match job {
        Remap::Nothing => [0; 4],
        Remap::Key { usage, modifiers } => {
            // One modifier only: the others would take the place of the key.
            let modifier = match modifiers {
                0 => 0,
                one if one.is_power_of_two() => 0xE0 + u8::try_from(one.trailing_zeros()).ok()?,
                _ => return None,
            };
            match usage {
                0 => [0, 0, modifier, 0],
                0xE0..=0xE7 => [0, 0, usage, 0],
                _ => [0, modifier, usage, 0],
            }
        }
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            [3, 0, low, high]
        }
        Remap::Mouse(button @ 1..=5) => [1, 0, 0xEF + button, 0],
        Remap::Mouse(_) | Remap::Special(_) => return None,
    })
}

fn decode(entry: [u8; 4]) -> Option<Remap> {
    Some(match entry {
        [0, 0, 0, 0] => Remap::Nothing,
        [0, 0, usage @ 0xE0..=0xE7, 0] => Remap::Key {
            usage,
            modifiers: 1 << (usage - 0xE0),
        },
        [0, 0, usage, 0] => Remap::Key { usage, modifiers: 0 },
        [0, modifier @ 0xE0..=0xE7, usage, 0] if usage != 0 => Remap::Key {
            usage,
            modifiers: 1 << (modifier - 0xE0),
        },
        [3, 0, low, high] => Remap::Media(u16::from_le_bytes([low, high])),
        [1, 0, button @ 0xF0..=0xF4, 0] => Remap::Mouse(button - 0xEF),
        _ => return None,
    })
}

fn entry(table: &[u8], place: usize) -> [u8; 4] {
    let at = 4 * place;
    [table[at], table[at + 1], table[at + 2], table[at + 3]]
}

/// `(place, HID usage)` of the keys in the table of what they do: plain keys, each once.
fn keys_of(table: &[u8]) -> Vec<(usize, u8)> {
    let mut keys: Vec<(usize, u8)> = Vec::new();
    for place in 0..PLACES.min(COLOURED) {
        if let [0, 0, usage @ (0x04..=0x73 | 0x87..=0x8B | 0x90..=0x91 | 0xE0..=0xE7), 0] = entry(table, place)
            && !keys.iter().any(|(_, known)| *known == usage)
        {
            keys.push((place, usage));
        }
    }
    keys
}

fn small(number: usize) -> u8 {
    u8::try_from(number).unwrap_or_default()
}

pub struct Royuan<T> {
    transport: T,
    model: Model,
    firmware: String,
    /// How many units a millimetre has; `None`: its depths are not shown.
    units: Option<u16>,
    keys: Vec<(usize, u8)>,
    /// The settings of its generation it does not answer for.
    missing: Vec<Block>,
    settle: Duration,
    /// The last bare table read, which an answer that comes too early repeats.
    last: Vec<u8>,
    original: Option<Image>,
}

impl<T: Transport + Send> Royuan<T> {
    pub fn connect(transport: T, vendor: u16, product: u16) -> Result<Self, Error> {
        Self::with_pace(transport, (vendor, product), Duration::from_millis(10))
    }

    fn with_pace(transport: T, numbers: (u16, u16), settle: Duration) -> Result<Self, Error> {
        let mut keyboard = Self {
            transport,
            model: Model {
                id: 0,
                brand: "",
                name: "",
                dialect: Dialect::OldLights,
                swapped: false,
                travel: None,
                has_rates: false,
                has_side_lights: false,
                is_wireless: false,
                profiles: 1,
            },
            firmware: String::new(),
            units: None,
            keys: Vec::new(),
            missing: Vec::new(),
            settle,
            last: Vec::new(),
            original: None,
        };
        let who = keyboard.ask(&[IDENTITY])?;
        let id = u32::from_le_bytes([who[1], who[2], who[3], who[4]]);
        let version = u16::from_le_bytes([who[7], who[8]]);
        keyboard.model = models::find(numbers, id)
            .ok_or_else(|| refused(format!("this keyboard is not one Rigsapp knows ({id})")))?;
        keyboard.firmware = format!("{:X}.{:02X}", version >> 8, version & 0xFF);
        if keyboard.model.travel.is_some() {
            keyboard.units = keyboard.units(version);
        }
        if keyboard.model.dialect != Dialect::OldLights {
            let profile = keyboard.profile()?;
            let table = keyboard.table(Layer::Alone, profile)?;
            keyboard.keys = keys_of(&table);
        }
        for block in [Block::Sides, Block::Rate, Block::Debounce, Block::Sleep, Block::Extras] {
            if keyboard.has(block) && keyboard.block(block).is_err() {
                keyboard.missing.push(block);
            }
        }
        Ok(keyboard)
    }

    fn has(&self, block: Block) -> bool {
        self.blocks().contains(&block) || self.common_blocks().contains(&block)
    }

    fn units(&mut self, version: u16) -> Option<u16> {
        if self.model.dialect != Dialect::New {
            return Some(10);
        }
        match self.ask(&[GET_FEATURES]) {
            Ok(features) if features[1] == 0xAA => match features[2] {
                1 => Some(100),
                2 => Some(200),
                // Its number is not sure: a wrong one would give wrong depths.
                _ => None,
            },
            _ => Some(match version {
                0x500.. => 200,
                0x300.. => 100,
                _ => 10,
            }),
        }
    }

    fn send(&mut self, request: &[u8]) -> Result<(), Error> {
        if !allowed(self.model.dialect, &{
            let mut whole = request.to_vec();
            whole.resize(LEN, 0);
            whole
        }) {
            return Err(refused(format!(
                "request {:02X} is not one Rigsapp may send",
                request[0]
            )));
        }
        let mut report = vec![0];
        report.extend(request);
        report.resize(REPORT_LEN, 0);
        let sum_at = if matches!(request[0], SET_LIGHTS | SET_SIDES) {
            DATA
        } else {
            SUM
        };
        let sum = report[1..=sum_at].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        report[1 + sum_at] = 0xFF - sum;
        self.transport.send_feature(&report)?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Vec<u8>, Error> {
        let mut answer = self.transport.read_feature(0)?;
        answer.resize(LEN, 0);
        Ok(answer)
    }

    /// Asks something whose answer begins with the command.
    fn ask(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        for attempt in 0..TRIES {
            if attempt % 3 == 0 {
                self.send(request)?;
            }
            sleep(self.settle * if attempt == 0 { 1 } else { 5 });
            let answer = self.receive()?;
            if answer[0] == request[0] {
                return Ok(answer);
            }
        }
        Err(silence())
    }

    /// Asks a page of a table, which comes bare.
    fn page(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        self.send(request)?;
        sleep(self.settle * 2);
        let mut page = self.receive()?;
        if page == self.last {
            // The same twice, or too early.
            sleep(self.settle * 5);
            page = self.receive()?;
        }
        self.last.clone_from(&page);
        Ok(page)
    }

    /// Asks something of the keyboard for good, and leaves it the time to keep it.
    fn give(&mut self, request: &[u8]) -> Result<(), Error> {
        // Akko's older ones stop answering when a change is followed or preceded too closely.
        let slow = self.model.dialect != Dialect::New && self.model.swapped;
        if slow {
            sleep(self.settle * 50);
        }
        self.send(request)?;
        sleep(self.settle * if slow { 150 } else { 10 });
        Ok(())
    }

    fn block(&mut self, block: Block) -> Result<Vec<u8>, Error> {
        let Some((read, _, at, _, len)) = block.frame(self.model.dialect) else {
            return Err(refused("this keyboard has no such setting"));
        };
        Ok(self.ask(&[read])?[at..at + len].to_vec())
    }

    fn write_block(&mut self, block: Block, wanted: &[u8]) -> Result<bool, Error> {
        if self.block(block)? == wanted {
            return Ok(false);
        }
        let Some((_, write, _, at, len)) = block.frame(self.model.dialect) else {
            return Err(refused("this keyboard has no such setting"));
        };
        if wanted.len() != len {
            return Err(refused("this is not what the keyboard expects"));
        }
        let mut request = vec![write];
        request.resize(at, 0);
        request.extend(wanted);
        self.give(&request)?;
        if self.block(block)? != wanted {
            return Err(not_kept("the change"));
        }
        Ok(true)
    }

    /// The older magnetic ones count four layers in each profile.
    fn profile_step(&self) -> u8 {
        let steps = self.model.dialect == Dialect::Old && self.model.travel.is_some();
        if steps { 4 } else { 1 }
    }

    fn profile(&mut self) -> Result<u8, Error> {
        let profile = self.block(Block::Profile)?[0] / self.profile_step();
        if profile >= 4 {
            return Err(Error::Malformed("the keyboard's profile does not look right"));
        }
        Ok(profile)
    }

    fn write_profile(&mut self, profile: u8) -> Result<bool, Error> {
        if profile == self.profile()? {
            return Ok(false);
        }
        self.write_block(Block::Profile, &[profile * self.profile_step()])
    }

    /// What every key does, four bytes a place.
    fn table(&mut self, layer: Layer, profile: u8) -> Result<Vec<u8>, Error> {
        let new = self.model.dialect == Dialect::New;
        let mut table = Vec::new();
        for page in 0..8 {
            let request = match (layer, new) {
                (Layer::Alone, true) => vec![0x8A, profile, 0xFF, page, 0],
                (Layer::WithFn, true) => vec![0x90, 0, profile, 0xFF, page],
                (Layer::Alone, false) => vec![0x89, profile * self.profile_step(), page],
                (Layer::WithFn, false) => vec![0x90, profile, page],
            };
            table.extend(self.page(&request)?);
        }
        Ok(table)
    }

    fn write_key(&mut self, layer: Layer, profile: u8, place: usize, job: [u8; 4]) -> Result<(), Error> {
        let place = small(place);
        let mut request = match (layer, self.model.dialect == Dialect::New) {
            (Layer::Alone, true) => vec![0x0A, profile, place, 0, 0, 1, 0, 0],
            (Layer::WithFn, true) => vec![0x10, 0, profile, place, 0, 0, 0, 0],
            (Layer::Alone, false) => vec![0x13, profile * self.profile_step(), place, 0, 0, 0, 0, 0],
            (Layer::WithFn, false) => vec![0x15, profile, place, 0, 0, 0, 0, 0],
        };
        request.extend(job);
        self.give(&request)
    }

    fn write_table(&mut self, layer: Layer, profile: u8, wanted: &[u8]) -> Result<bool, Error> {
        let before = self.table(layer, profile)?;
        if before == wanted {
            return Ok(false);
        }
        for place in 0..PLACES {
            if entry(&before, place) != entry(wanted, place) {
                self.write_key(layer, profile, place, entry(wanted, place))?;
            }
        }
        if self.table(layer, profile)? != wanted {
            return Err(not_kept("the change"));
        }
        Ok(true)
    }

    /// Two bytes a key on the newer ones, but for the modes.
    fn depth_width(&self, table: u8) -> usize {
        if self.model.dialect == Dialect::New && table != MODES {
            2
        } else {
            1
        }
    }

    fn depths(&mut self, table: u8) -> Result<Vec<u16>, Error> {
        let width = self.depth_width(table);
        let mut bytes = Vec::new();
        for page in 0..small(2 * width) {
            bytes.extend(self.page(&[GET_DEPTH, table, 1, page])?);
        }
        Ok(match width {
            1 => bytes.into_iter().map(u16::from).collect(),
            _ => bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect(),
        })
    }

    /// Writes what differs, the last one saying that it is over.
    fn write_depths(&mut self, wanted: &[(u8, Vec<u16>)]) -> Result<bool, Error> {
        let mut changes = Vec::new();
        for (table, wanted) in wanted {
            for (place, (before, after)) in self.depths(*table)?.into_iter().zip(wanted).enumerate() {
                if before != *after {
                    changes.push((*table, small(place), *after));
                }
            }
        }
        let count = changes.len();
        for (n, (table, place, value)) in changes.into_iter().enumerate() {
            let is_last = u8::from(n + 1 == count);
            let mut request = vec![SET_DEPTH, table, 0, place, is_last, 0, 0, 0];
            request.extend(&value.to_le_bytes()[..self.depth_width(table)]);
            self.send(&request)?;
            sleep(self.settle);
        }
        if count == 0 {
            return Ok(false);
        }
        sleep(self.settle * 20);
        for (table, wanted) in wanted {
            if self.depths(*table)? != *wanted {
                return Err(not_kept("the depths"));
            }
        }
        Ok(true)
    }

    fn to_tenths(&self, units: u16, raw: u16) -> u8 {
        let (units, raw) = (u32::from(units), u32::from(raw));
        let tenths = match self.model.dialect {
            Dialect::New => (raw * 10 + units / 2) / units,
            _ => raw + 1,
        };
        u8::try_from(tenths).unwrap_or(u8::MAX)
    }

    fn units_of(&self, units: u16, tenths: u8) -> u16 {
        match self.model.dialect {
            Dialect::New => u16::from(tenths) * units / 10,
            _ => u16::from(tenths).saturating_sub(1),
        }
    }

    /// The depths of the keys; empty when they do not look like some: the unit would be wrong.
    fn shown_depths(&mut self) -> Result<Vec<KeyDepth>, Error> {
        let (Some(units), Some(travel)) = (self.units, self.model.travel) else {
            return Ok(Vec::new());
        };
        let press = self.depths(PRESS)?;
        let rapid = self.depths(RAPID_PRESS)?;
        let modes = self.depths(MODES)?;
        let mut shown = Vec::new();
        for &(place, usage) in &self.keys {
            let deep = self.to_tenths(units, press[place]);
            if deep == 0 || deep > travel + 7 {
                return Ok(Vec::new());
            }
            let is_rapid = modes[place] & u16::from(RAPID) != 0;
            let rapid = self.to_tenths(units, rapid[place]).clamp(1, 40);
            shown.push(KeyDepth {
                key: number_of(usage),
                press: deep.min(travel),
                rapid: if is_rapid { rapid } else { 0 },
            });
        }
        Ok(shown)
    }

    fn colours(&mut self) -> Result<Vec<u8>, Error> {
        let mut colours = Vec::new();
        for page in 0..6 {
            colours.extend(self.page(&[GET_COLOURS, COLOURS_SLOT, 0xFF, page])?);
        }
        colours.truncate(3 * COLOURED);
        Ok(colours)
    }

    fn write_colours(&mut self, wanted: &[u8]) -> Result<bool, Error> {
        if self.colours()? == wanted {
            return Ok(false);
        }
        let pages = wanted.chunks(LEN - DATA);
        let count = pages.len();
        for (n, page) in pages.enumerate() {
            let is_last = u8::from(n + 1 == count);
            let mut request = vec![
                SET_COLOURS,
                COLOURS_SLOT,
                0xFF,
                small(n),
                small(page.len()),
                is_last,
                0,
                0,
            ];
            request.extend(page);
            self.send(&request)?;
            sleep(self.settle);
        }
        sleep(self.settle * 20);
        if self.colours()? != wanted {
            return Err(not_kept("the colours"));
        }
        Ok(true)
    }

    fn has_key_colours(&self) -> bool {
        self.model.dialect == Dialect::New && !self.keys.is_empty()
    }

    fn slowest(&self) -> u8 {
        if self.model.dialect == Dialect::New { 4 } else { 5 }
    }

    fn rainbow(&self) -> u8 {
        if self.model.swapped { 7 } else { 8 }
    }

    fn one_colour(&self) -> u8 {
        if self.model.swapped { 8 } else { 7 }
    }

    /// Akko's older ones do not know "off": the light stays, with no brightness.
    fn is_off(&self, lights: &[u8]) -> bool {
        lights[0] == OFF || (self.model.dialect != Dialect::New && self.model.swapped && lights[2] == 0)
    }

    fn rates(&self) -> &'static [i32] {
        match self.model.dialect {
            Dialect::New => &NEW_RATES,
            _ => &OLD_RATES,
        }
    }

    fn options(&mut self, profile: u8, lights: &[u8]) -> Result<Vec<DeviceOption>, Error> {
        let shown_profile = i32::from(profile) + 1;
        let profiles = i32::from(self.model.profiles).max(shown_profile);
        let mut options = Vec::new();
        if profiles > 1 {
            options.push(DeviceOption::choice(
                PROFILE,
                Vec::from_iter(1..=profiles),
                shown_profile,
            ));
        }
        let mode = if self.is_off(lights) { OFF } else { lights[0] };
        let mut effects = EFFECTS.map(|effect| FIRST_EFFECT + i32::from(effect)).to_vec();
        if self.has_key_colours() {
            effects.push(FIRST_EFFECT + i32::from(KEY_BY_KEY));
        }
        let shown = FIRST_EFFECT + i32::from(mode);
        if !effects.contains(&shown) {
            effects.push(shown);
        }
        options.push(DeviceOption::choice(LIGHT_EFFECT, effects, shown));
        if mode != OFF {
            let level = i32::from(lights[2].min(BRIGHTEST));
            options.push(DeviceOption::range(BRIGHTNESS, (0, i32::from(BRIGHTEST), 1), level));
        }
        if ![OFF, STEADY, KEY_BY_KEY].contains(&mode) {
            let (slowest, step) = (self.slowest(), 100 / i32::from(self.slowest()));
            let speed = step * i32::from(slowest - lights[1].min(slowest));
            options.push(DeviceOption::range(SPEED, (0, 100, step), speed));
        }
        if ![OFF, CYCLE, KEY_BY_KEY].contains(&mode) {
            options.push(DeviceOption::switch(RAINBOW_LIGHT, lights[3] & 0x0F == self.rainbow()));
        }
        if self.has(Block::Sides) {
            let sides = self.block(Block::Sides)?;
            options.push(DeviceOption::switch(SIDE_LIGHTS, sides[0] != OFF));
        }
        if self.has(Block::Rate) {
            let rates = self.rates();
            let code = usize::from(self.block(Block::Rate)?[0]);
            if let Some(rate) = rates.get(code) {
                options.push(DeviceOption::choice(REPORT_RATE, rates, *rate));
            }
        }
        if self.has(Block::Debounce) {
            let debounce = i32::from(self.block(Block::Debounce)?[0]);
            if debounce <= MAX_DEBOUNCE {
                options.push(DeviceOption::range(DEBOUNCE, (0, MAX_DEBOUNCE, 1), debounce));
            }
        }
        if self.has(Block::Sleep) {
            let sleep = self.block(Block::Sleep)?;
            let seconds = i32::from(u16::from_le_bytes([sleep[2], sleep[3]]));
            let mut sleeps = SLEEPS.to_vec();
            if !sleeps.contains(&seconds) {
                sleeps.push(seconds);
                sleeps.sort_unstable();
            }
            options.push(DeviceOption::choice(AUTO_SLEEP, sleeps, seconds));
        }
        if self.has(Block::Extras) {
            let extras = self.block(Block::Extras)?;
            options.push(DeviceOption::switch(WASD_SWAP, extras[4] == 1));
            if self.units.is_some() && extras[3] <= 5 {
                let steady = 25 * i32::from(extras[3]);
                options.push(DeviceOption::range(STILL_RAPID, (0, 125, 25), steady));
            }
        }
        Ok(options)
    }

    fn lights(&self) -> Lights {
        let keys = self.keys.iter().filter(|_| self.has_key_colours());
        Lights::of_kinds(
            &[
                LightKind::Off,
                LightKind::Colours,
                LightKind::Breathing,
                LightKind::Cycle,
                LightKind::Wave,
                LightKind::Ripple,
                LightKind::Reactive,
                LightKind::Starlight,
            ],
            keys.map(|(_, usage)| number_of(*usage)).collect(),
        )
    }

    fn light(&mut self, lights: &[u8]) -> Result<Option<Light>, Error> {
        if self.is_off(lights) {
            return Ok(Some(Light::Off));
        }
        let colour = shown_colour([lights[4], lights[5], lights[6]]);
        let kind = lights[3] & 0x0F;
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        Ok(match lights[0] {
            CYCLE => Some(Light::Cycle { period_ms, brightness }),
            KEY_BY_KEY if self.has_key_colours() && lights[3] >> 4 == COLOURS_SLOT => {
                let colours = self.colours()?;
                let of_keys = self.keys.iter().map(|&(place, usage)| {
                    let at = 3 * place;
                    (
                        number_of(usage),
                        shown_colour([colours[at], colours[at + 1], colours[at + 2]]),
                    )
                });
                let (everywhere, keys) = mostly(of_keys.collect());
                Some(Light::Colours { everywhere, keys })
            }
            WAVE if kind == self.rainbow() && lights[3] >> 4 < 2 => Some(Light::Wave {
                period_ms,
                brightness,
                direction: if lights[3] >> 4 == 0 {
                    Direction::Right
                } else {
                    Direction::Left
                },
            }),
            // A rainbow, or one of the keyboard's own colours.
            _ if kind != self.one_colour() => None,
            STEADY => Some(Light::Colours {
                everywhere: colour,
                keys: Vec::new(),
            }),
            BREATHING => Some(Light::Breathing {
                colour,
                period_ms,
                brightness,
            }),
            RIPPLE => Some(Light::Ripple { colour }),
            REACTIVE => Some(Light::Reactive { colour }),
            RAINDROPS => Some(Light::Starlight { colour }),
            _ => None,
        })
    }

    fn own_job(&self, layer: Layer, profile: u8, place: usize) -> Option<[u8; 4]> {
        let at = u32::from(profile)
            + match layer {
                Layer::Alone => KEYS_PLACE,
                Layer::WithFn => FN_PLACE,
            };
        let pieces = &self.original.as_ref()?.pieces;
        let (_, table) = pieces.iter().find(|(place, _)| *place == at)?;
        (table.len() == 4 * PLACES).then(|| entry(table, place))
    }

    fn jobs(&mut self, profile: u8) -> Result<Vec<KeyJob>, Error> {
        let mut jobs = Vec::new();
        if self.keys.is_empty() {
            return Ok(jobs);
        }
        for layer in [Layer::Alone, Layer::WithFn] {
            let now = self.table(layer, profile)?;
            for &(place, usage) in &self.keys {
                let entry = entry(&now, place);
                let job = match self.own_job(layer, profile, place) {
                    Some(own) if own != entry => match decode(entry) {
                        // With Fn, this means: as without it.
                        Some(Remap::Nothing) if layer == Layer::WithFn => Job::Unknown,
                        known => known.map_or(Job::Unknown, Job::Other),
                    },
                    // As before Rigsapp, or never changed by it.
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

    fn blocks(&self) -> Vec<Block> {
        let mut blocks = vec![Block::Lights];
        if self.model.has_side_lights {
            blocks.push(Block::Sides);
        }
        if self.model.dialect == Dialect::New {
            blocks.push(Block::Extras);
        }
        blocks.retain(|block| !self.missing.contains(block));
        blocks
    }

    fn common_blocks(&self) -> Vec<Block> {
        let mut blocks = Vec::new();
        if self.model.has_rates {
            blocks.push(Block::Rate);
        }
        if self.model.travel.is_none() {
            blocks.push(Block::Debounce);
        }
        if self.model.is_wireless {
            blocks.push(Block::Sleep);
        }
        blocks.retain(|block| !self.missing.contains(block));
        blocks
    }

    /// What this profile has, once it is the one in use.
    fn read_profile(&mut self, profile: u8) -> Result<Vec<(u32, Vec<u8>)>, Error> {
        self.write_profile(profile)?;
        let mut pieces = Vec::new();
        for block in self.blocks() {
            pieces.push((block.place(profile), self.block(block)?));
        }
        if !self.keys.is_empty() {
            pieces.push((KEYS_PLACE + u32::from(profile), self.table(Layer::Alone, profile)?));
            pieces.push((FN_PLACE + u32::from(profile), self.table(Layer::WithFn, profile)?));
        }
        if self.units.is_some() {
            for table in DEPTHS {
                let depths = self.depths(table)?;
                let place = DEPTHS_PLACE + (u32::from(table) << 8) + u32::from(profile);
                pieces.push((place, depths.into_iter().flat_map(u16::to_le_bytes).collect()));
            }
        }
        Ok(pieces)
    }

    fn put_piece(&mut self, place: u32, bytes: &[u8]) -> Result<bool, Error> {
        let profile = place.to_le_bytes()[0];
        let common = self.common_blocks();
        if let Some(block) = common.into_iter().find(|block| block.place(0) == place) {
            return self.write_block(block, bytes);
        }
        if place == COLOURS_PLACE {
            return self.write_colours(bytes);
        }
        self.write_profile(profile)?;
        let blocks = self.blocks();
        if let Some(block) = blocks.into_iter().find(|block| block.place(profile) == place) {
            return self.write_block(block, bytes);
        }
        match place - u32::from(profile) {
            KEYS_PLACE => self.write_table(Layer::Alone, profile, bytes),
            FN_PLACE => self.write_table(Layer::WithFn, profile, bytes),
            depths => {
                let table = depths.to_le_bytes()[1] - DEPTHS_PLACE.to_le_bytes()[1];
                let pairs = bytes.chunks_exact(2);
                let wanted = pairs.map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
                self.write_depths(&[(table, wanted)])
            }
        }
    }

    /// The pieces an image of this keyboard has, and their lengths.
    fn expected(&self) -> Vec<(u32, usize)> {
        let length = |block: Block| block.frame(self.model.dialect).map_or(0, |(.., len)| len);
        let mut expected = vec![(CHOSEN_PLACE, 1)];
        for block in self.common_blocks() {
            expected.push((block.place(0), length(block)));
        }
        if self.has_key_colours() {
            expected.push((COLOURS_PLACE, 3 * COLOURED));
        }
        for profile in 0..4 {
            for block in self.blocks() {
                expected.push((block.place(profile), length(block)));
            }
            if !self.keys.is_empty() {
                expected.push((KEYS_PLACE + u32::from(profile), 4 * PLACES));
                expected.push((FN_PLACE + u32::from(profile), 4 * PLACES));
            }
            if self.units.is_some() {
                for table in DEPTHS {
                    let place = DEPTHS_PLACE + (u32::from(table) << 8) + u32::from(profile);
                    expected.push((place, 2 * PLACES));
                }
            }
        }
        expected
    }
}

fn shown_colour(bytes: [u8; 3]) -> Rgb {
    let [red, green, blue] = if bytes == WHITE { [0xFF; 3] } else { bytes };
    Rgb::new(red, green, blue)
}

fn sent_colour(colour: Rgb) -> [u8; 3] {
    match colour.to_bytes() {
        [0xFF, 0xFF, 0xFF] => WHITE,
        bytes => bytes,
    }
}

impl<T: Transport + Send> KeptKeyboard for Royuan<T> {
    fn maker(&self) -> &'static str {
        if self.model.brand.is_empty() {
            MAKER
        } else {
            self.model.brand
        }
    }

    fn name(&self) -> &str {
        self.model.name
    }

    fn serial(&self) -> Option<&str> {
        None
    }

    fn firmware(&self) -> Option<&str> {
        Some(&self.firmware)
    }

    fn remember(&mut self, original: Image) {
        // Where each key is: Rigsapp has not moved any there.
        let table = original.pieces.iter().find(|(place, _)| *place == KEYS_PLACE);
        if let Some((_, table)) = table.filter(|(_, table)| table.len() == 4 * PLACES)
            && !self.keys.is_empty()
        {
            self.keys = keys_of(table);
        }
        self.original = Some(original);
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let profile = self.profile()?;
        let lights = self.block(Block::Lights)?;
        let depths = self.shown_depths()?;
        Ok(Shown {
            options: self.options(profile, &lights)?,
            travel: self.model.travel.filter(|_| !depths.is_empty()).unwrap_or_default(),
            depths,
            lights: Some(self.lights()),
            light: self.light(&lights)?,
            jobs: self.jobs(profile)?,
            trouble: None,
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let profile = self.profile()?;
        let mut lights = self.block(Block::Lights)?;
        let number = accepted(&self.options(profile, &lights)?, id, value)?;
        let byte = u8::try_from(number).unwrap_or_default();
        match id {
            PROFILE => return self.write_profile(byte - 1).map(drop),
            LIGHT_EFFECT => {
                let mode = u8::try_from(number - FIRST_EFFECT).unwrap_or(STEADY);
                self.choose_mode(&mut lights, mode);
            }
            BRIGHTNESS => lights[2] = byte,
            SPEED => lights[1] = self.slowest() - byte / (100 / self.slowest()),
            RAINBOW_LIGHT => {
                let kind = if byte == 0 { self.one_colour() } else { self.rainbow() };
                lights[3] = lights[3] & 0xF0 | kind;
            }
            SIDE_LIGHTS => {
                let mut sides = self.block(Block::Sides)?;
                sides[0] = if byte == 0 { OFF } else { STEADY };
                if byte != 0 && sides[2] == 0 {
                    sides[2] = BRIGHTEST;
                }
                return self.write_block(Block::Sides, &sides).map(drop);
            }
            REPORT_RATE => {
                let code = self.rates().iter().position(|rate| *rate == number);
                return self.write_block(Block::Rate, &[small(code.unwrap_or(3))]).map(drop);
            }
            DEBOUNCE => return self.write_block(Block::Debounce, &[byte]).map(drop),
            AUTO_SLEEP => {
                let mut sleep = self.block(Block::Sleep)?;
                let wanted = u16::try_from(number).unwrap_or(120);
                // By Bluetooth, by its receiver, then the deep sleep of each, which comes after.
                for (n, time) in sleep.chunks_exact_mut(2).enumerate() {
                    let now = u16::from_le_bytes([time[0], time[1]]);
                    let wanted = if n < 2 { wanted } else { now.max(wanted) };
                    time.copy_from_slice(&wanted.to_le_bytes());
                }
                return self.write_block(Block::Sleep, &sleep).map(drop);
            }
            WASD_SWAP | STILL_RAPID => {
                let mut extras = self.block(Block::Extras)?;
                if id == WASD_SWAP {
                    extras[4] = byte;
                } else {
                    extras[3] = byte / 25;
                }
                return self.write_block(Block::Extras, &extras).map(drop);
            }
            _ => return Err(refused(format!("this keyboard has no setting \"{id}\""))),
        }
        self.write_block(Block::Lights, &lights)?;
        Ok(())
    }

    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        let now = self.shown_depths()?;
        let (Some(units), Some(travel), false) = (self.units, self.model.travel, now.is_empty()) else {
            return Err(refused("this keyboard's keys have no depth to set"));
        };
        let Some(wanted) = wanted else {
            // As they were before Rigsapp.
            let profile = self.profile()?;
            let of_depths = |(place, _): &&(u32, Vec<u8>)| *place >= DEPTHS_PLACE && place.to_le_bytes()[0] == profile;
            let original = self.original.as_ref();
            let pieces: Vec<_> = original
                .iter()
                .flat_map(|image| image.pieces.iter().filter(of_depths))
                .cloned()
                .collect();
            for (place, bytes) in pieces {
                if bytes.len() == 2 * PLACES {
                    self.put_piece(place, &bytes)?;
                }
            }
            return Ok(());
        };
        let after = merged(&now, wanted, travel, 1)?;
        let mut tables = Vec::new();
        for table in DEPTHS {
            tables.push((table, self.depths(table)?));
        }
        for ((&(place, _), before), after) in self.keys.iter().zip(&now).zip(&after) {
            for (table, values) in &mut tables {
                let value = &mut values[place];
                match *table {
                    PRESS | RELEASE if before.press != after.press => *value = self.units_of(units, after.press),
                    RAPID_PRESS | RAPID_RELEASE if after.rapid != 0 && before.rapid != after.rapid => {
                        *value = self.units_of(units, after.rapid);
                    }
                    MODES if after.rapid == 0 => *value &= !u16::from(RAPID),
                    MODES => *value |= u16::from(RAPID),
                    _ => {}
                }
            }
        }
        self.write_depths(&tables)?;
        Ok(())
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        if !self.lights().accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let mut lights = self.block(Block::Lights)?;
        let (mode, colour) = match light {
            Light::Off => (OFF, None),
            Light::Colours { everywhere, keys } if keys.is_empty() => (STEADY, Some(*everywhere)),
            Light::Colours { everywhere, keys } => {
                let mut colours = self.colours()?;
                for &(place, usage) in &self.keys {
                    let own = keys.iter().rev().find(|(key, _)| *key == number_of(usage));
                    let colour = own.map_or(*everywhere, |(_, colour)| *colour);
                    colours[3 * place..][..3].copy_from_slice(&sent_colour(colour));
                }
                self.write_colours(&colours)?;
                (KEY_BY_KEY, None)
            }
            Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
            Light::Cycle { .. } => (CYCLE, None),
            Light::Wave { .. } => (WAVE, None),
            Light::Ripple { colour } => (RIPPLE, Some(*colour)),
            Light::Reactive { colour } => (REACTIVE, Some(*colour)),
            Light::Starlight { colour } => (RAINDROPS, Some(*colour)),
            Light::Painted { .. } => return Err(refused("the keyboard cannot show this light")),
        };
        self.choose_mode(&mut lights, mode);
        if let Light::Wave { direction, .. } = light {
            lights[3] = u8::from(*direction == Direction::Left) << 4 | self.rainbow();
        }
        if let Some(colour) = colour {
            lights[3] = lights[3] & 0xF0 | self.one_colour();
            lights[4..7].copy_from_slice(&sent_colour(colour));
        }
        self.write_block(Block::Lights, &lights)?;
        Ok(())
    }

    fn remap(&mut self, layer: Layer, key: u8, to: Option<Remap>) -> Result<(), Error> {
        let place = self.keys.iter().find(|(_, usage)| number_of(*usage) == key);
        let place = place
            .ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?
            .0;
        let profile = self.profile()?;
        let wanted = match to {
            // With Fn, "nothing" means: as without it.
            Some(Remap::Nothing) if layer == Layer::WithFn => None,
            Some(to) => encode(to),
            None => match self.own_job(layer, profile, place) {
                Some(own) => Some(own),
                None => return Ok(()),
            },
        };
        let wanted = wanted.ok_or_else(|| refused("this keyboard cannot do that with a key"))?;
        let mut table = self.table(layer, profile)?;
        table[4 * place..4 * place + 4].copy_from_slice(&wanted);
        self.write_table(layer, profile, &table)?;
        Ok(())
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let chosen = self.profile()?;
        let mut pieces = vec![(CHOSEN_PLACE, vec![chosen])];
        for block in self.common_blocks() {
            pieces.push((block.place(0), self.block(block)?));
        }
        if self.has_key_colours() {
            pieces.push((COLOURS_PLACE, self.colours()?));
        }
        // Its lights and depths are only told for the profile in use.
        let mut read = Ok(());
        for profile in 0..self.model.profiles.max(chosen + 1) {
            match self.read_profile(profile) {
                Ok(more) => pieces.extend(more),
                Err(error) => {
                    read = Err(error);
                    break;
                }
            }
        }
        self.write_profile(chosen)?;
        read?;
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let expected = self.expected();
        let fits = |(place, bytes): &(u32, Vec<u8>)| expected.contains(&(*place, bytes.len()));
        if !image.pieces.iter().all(fits) {
            return Err(refused("this backup is not from this model"));
        }
        let chosen = self.profile()?;
        let mut changed = 0;
        for (place, bytes) in image.pieces.iter().filter(|(place, _)| *place != CHOSEN_PLACE) {
            changed += usize::from(self.put_piece(*place, bytes)?);
        }
        let wanted = image.pieces.iter().find(|(place, _)| *place == CHOSEN_PLACE);
        let wanted = wanted.map_or(chosen, |(_, bytes)| bytes[0].min(3));
        self.write_profile(wanted)?;
        Ok(changed + usize::from(wanted != chosen))
    }
}

impl<T: Transport + Send> Royuan<T> {
    fn choose_mode(&self, lights: &mut [u8], mode: u8) {
        if mode == OFF && self.model.dialect != Dialect::New && self.model.swapped {
            lights[0] = STEADY;
            lights[2] = 0;
            return;
        }
        if lights[0] != mode {
            // The upper half means something else for each.
            lights[3] &= 0x0F;
        }
        lights[0] = mode;
        if mode == KEY_BY_KEY {
            lights[3] = COLOURS_SLOT << 4;
            lights[4..7].copy_from_slice(&[0, 200, 200]);
        } else if lights[3] & 0x0F == 0 {
            lights[3] |= self.one_colour();
        }
        if mode != OFF && lights[2] == 0 {
            lights[2] = BRIGHTEST;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    /// A keyboard that answers from its memory, in one dialect or the other.
    struct Fake {
        id: u32,
        new: bool,
        profile: u8,
        rate: u8,
        debounce: u8,
        sleep: [u8; 8],
        extras: [u8; 5],
        lights: [u8; 7],
        sides: [u8; 7],
        keys: Vec<Vec<u8>>,
        with_fn: Vec<Vec<u8>>,
        colours: Vec<u8>,
        /// By profile, then by table.
        depths: Vec<Vec<Vec<u16>>>,
        writes: Vec<u8>,
        committed: bool,
        silent: Vec<u8>,
    }

    const A: usize = 9;

    fn answer(state: &mut Fake, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (REPORT_LEN, 0));
        let ask = &report[1..];
        let sum_at = if matches!(ask[0], SET_LIGHTS | SET_SIDES) { 8 } else { 7 };
        assert_eq!(
            ask[..=sum_at].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)),
            0xFF
        );
        if state.silent.contains(&ask[0]) {
            return Some(vec![0; LEN]);
        }
        let mut told = vec![0; LEN];
        told[0] = ask[0];
        let step = if state.new { 1 } else { 4 };
        let current = usize::from(state.profile / step);
        let mut put = |at: usize, bytes: &[u8]| told[at..at + bytes.len()].copy_from_slice(bytes);
        let page = |table: &[u8], page: u8| table[LEN * usize::from(page)..][..LEN].to_vec();
        match (ask[0], state.new) {
            (IDENTITY, _) => {
                put(1, &state.id.to_le_bytes());
                put(7, &[0x07, 0x04]);
            }
            (GET_FEATURES, true) => put(1, &[0xAA, 1]),
            (0x84, true) | (0x85, false) => put(1, &[state.profile]),
            (0x83, true) => put(2, &[state.rate]),
            (0x86, true) => put(1, &[state.debounce]),
            (0x91, false) => put(2, &[state.debounce]),
            (0x91, true) => put(8, &state.sleep),
            (0x92, false) => put(1, &state.sleep),
            (GET_EXTRAS, true) => put(1, &state.extras),
            (GET_LIGHTS, _) => put(1, &state.lights),
            (GET_SIDES, _) => put(1, &state.sides),
            (0x8A, true) => return Some(page(&state.keys[usize::from(ask[1])], ask[3])),
            (0x89, false) => return Some(page(&state.keys[usize::from(ask[1] / 4)], ask[2])),
            (0x90, true) => return Some(page(&state.with_fn[usize::from(ask[2])], ask[4])),
            (0x90, false) => return Some(page(&state.with_fn[usize::from(ask[1])], ask[2])),
            (GET_COLOURS, true) => return Some(page(&state.colours, ask[3])),
            (GET_DEPTH, new) => {
                let table = &state.depths[current][usize::from(ask[1])];
                let bytes: Vec<u8> = if new && ask[1] != MODES {
                    table.iter().flat_map(|value| value.to_le_bytes()).collect()
                } else {
                    table.iter().map(|value| value.to_le_bytes()[0]).collect()
                };
                return Some(page(&bytes, ask[3]));
            }
            (write, new) => {
                state.writes.push(write);
                match (write, new) {
                    (0x04, true) | (0x05, false) => state.profile = ask[1],
                    (0x03, true) => state.rate = ask[2],
                    (0x06, true) => state.debounce = ask[1],
                    (0x11, false) => state.debounce = ask[2],
                    (0x11, true) | (0x12, false) => state.sleep.copy_from_slice(&ask[8..16]),
                    (SET_EXTRAS, true) => state.extras.copy_from_slice(&ask[1..6]),
                    (SET_LIGHTS, _) => state.lights.copy_from_slice(&ask[1..8]),
                    (SET_SIDES, _) => state.sides.copy_from_slice(&ask[1..8]),
                    (0x0A | 0x13, _) => {
                        let profile = usize::from(if new { ask[1] } else { ask[1] / 4 });
                        state.keys[profile][4 * usize::from(ask[2])..][..4].copy_from_slice(&ask[8..12]);
                    }
                    (0x10 | 0x15, _) => {
                        let (profile, place) = if new { (ask[2], ask[3]) } else { (ask[1], ask[2]) };
                        state.with_fn[usize::from(profile)][4 * usize::from(place)..][..4].copy_from_slice(&ask[8..12]);
                    }
                    (SET_COLOURS, true) => {
                        let (at, len) = (56 * usize::from(ask[3]), usize::from(ask[4]));
                        state.colours[at..at + len].copy_from_slice(&ask[8..8 + len]);
                    }
                    (SET_DEPTH, _) => {
                        state.depths[current][usize::from(ask[1])][usize::from(ask[3])] =
                            u16::from_le_bytes([ask[8], ask[9]]);
                        state.committed = ask[4] == 1;
                    }
                    other => panic!("command {other:02X?}"),
                }
            }
        }
        Some(told)
    }

    type Board = Royuan<Answering<Fake>>;

    fn open(product: u16, id: u32, new: bool) -> (Board, Answering<Fake>) {
        let mut keys = vec![0; 4 * PLACES];
        // From A to Z, then the left Ctrl, then Fn, which is not a key like the others.
        for (n, usage) in (0x04..=0x1D).enumerate() {
            keys[4 * (A + n) + 2] = usage;
        }
        keys[4 * 100 + 2] = 0xE0;
        keys[4 * 101..][..4].copy_from_slice(&[10, 1, 0, 0]);
        let mut with_fn = vec![0; 4 * PLACES];
        with_fn[4 * A..][..4].copy_from_slice(&[3, 0, 0xE2, 0]);
        let depth = |table: u8| match (table, new) {
            (MODES, _) | (4..=6, _) => 0,
            (PRESS | RELEASE, true) => 200,
            (PRESS | RELEASE, false) => 19,
            (_, true) => 30,
            (_, false) => 2,
        };
        let depths: Vec<Vec<u16>> = (0..=MODES).map(|table| vec![depth(table); PLACES]).collect();
        let fake = Answering::new(
            Fake {
                id,
                new,
                profile: 0,
                rate: 3,
                debounce: 5,
                sleep: [120, 0, 120, 0, 0x90, 6, 0x90, 6],
                extras: [0, 0, 0, 1, 0],
                lights: [STEADY, 1, 4, if new { 8 } else { 7 }, 255, 0, 0],
                sides: [OFF, 0, 0, 7, 1, 2, 3],
                keys: vec![keys; 4],
                with_fn: vec![with_fn; 4],
                colours: vec![0; 6 * LEN],
                depths: vec![depths; 4],
                writes: Vec::new(),
                committed: false,
                silent: Vec::new(),
            },
            answer,
        );
        let board = Royuan::with_pace(fake.clone(), (0x3151, product), Duration::ZERO).unwrap();
        (board, fake)
    }

    fn m1() -> (Board, Answering<Fake>) {
        open(0x5030, 2949, true)
    }

    fn k85() -> (Board, Answering<Fake>) {
        open(0x502D, 1466, false)
    }

    fn value(keyboard: &mut Board, id: &str) -> Option<i32> {
        let shown = keyboard.read().unwrap();
        shown.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn only_these_requests_are_sent() {
        let sent = |dialect| -> Vec<u8> {
            (0..=0xFF)
                .filter(|&command| {
                    let mut plain = [0; LEN];
                    plain[0] = command;
                    let mut paged = plain;
                    paged[2] = 0xFF;
                    let mut of_fn = plain;
                    of_fn[3] = 0xFF;
                    let mut depths = plain;
                    depths[2] = 1;
                    [plain, paged, of_fn, depths]
                        .iter()
                        .any(|request| allowed(dialect, request))
                })
                .collect()
        };
        assert_eq!(
            sent(Dialect::New),
            [
                0x03, 0x04, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0C, 0x10, 0x11, 0x65, 0x83, 0x84, 0x86, 0x87, 0x88, 0x89,
                0x8A, 0x8C, 0x8F, 0x90, 0x91, 0xE5, 0xE6
            ]
        );
        assert_eq!(
            sent(Dialect::Old),
            [
                0x04, 0x05, 0x07, 0x08, 0x11, 0x12, 0x13, 0x15, 0x65, 0x84, 0x85, 0x87, 0x88, 0x89, 0x8F, 0x90, 0x91,
                0x92, 0xE5
            ]
        );
        assert_eq!(
            sent(Dialect::OldLights),
            [
                0x04, 0x05, 0x07, 0x08, 0x11, 0x12, 0x84, 0x85, 0x87, 0x88, 0x8F, 0x91, 0x92
            ]
        );
        let mut calibration = [0; LEN];
        calibration[..3].copy_from_slice(&[GET_DEPTH, 0xFE, 1]);
        assert!(!allowed(Dialect::New, &calibration));
    }

    #[test]
    fn an_unknown_number_is_left_alone() {
        let (_, fake) = m1();
        fake.state().id = 4_000_000;
        assert!(Royuan::with_pace(fake.clone(), (0x3151, 0x5030), Duration::ZERO).is_err());
        assert!(fake.state().writes.is_empty());
    }

    #[test]
    fn a_setting_it_does_not_answer_for_is_not_shown() {
        let (_, fake) = m1();
        fake.state().silent = vec![0x91, GET_EXTRAS];
        let mut keyboard = Royuan::with_pace(fake.clone(), (0x3151, 0x5030), Duration::ZERO).unwrap();
        assert_eq!(value(&mut keyboard, AUTO_SLEEP), None);
        assert_eq!(value(&mut keyboard, WASD_SWAP), None);
        assert_eq!(value(&mut keyboard, REPORT_RATE), Some(1000));
        let image = keyboard.read_image().unwrap();
        assert_eq!(keyboard.put_back(&image).unwrap(), 0);
    }

    #[test]
    fn a_newer_one_keeps_its_settings() {
        let (mut keyboard, fake) = m1();
        assert_eq!((keyboard.maker(), keyboard.name()), ("MonsGeek", "M1 V5 TMR"));
        assert_eq!(keyboard.firmware(), Some("4.07"));
        for (id, now, wanted) in [
            (LIGHT_EFFECT, 341, 344),
            (SPEED, 75, 25),
            (BRIGHTNESS, 4, 2),
            (RAINBOW_LIGHT, 0, 1),
            (REPORT_RATE, 1000, 8000),
            (AUTO_SLEEP, 120, 1800),
            (WASD_SWAP, 0, 1),
            (STILL_RAPID, 25, 100),
            (PROFILE, 1, 2),
        ] {
            assert_eq!(value(&mut keyboard, id), Some(now), "{id}");
            keyboard.set_option(id, wanted.into()).unwrap();
            assert_eq!(value(&mut keyboard, id), Some(wanted), "{id}");
        }
        assert_eq!(value(&mut keyboard, DEBOUNCE), None);
        let state = fake.state();
        assert_eq!(state.lights, [WAVE, 3, 2, 7, 255, 0, 0]);
        assert_eq!(state.sleep, [8, 7, 8, 7, 8, 7, 8, 7]);
        assert_eq!((state.rate, state.profile, state.extras), (0, 1, [0, 0, 0, 4, 1]));
    }

    #[test]
    fn lights_are_one_colour_or_a_colour_for_each_key() {
        let (mut keyboard, fake) = m1();
        let white = Light::Colours {
            everywhere: Rgb::new(255, 255, 255),
            keys: vec![(number_of(0x04), Rgb::new(255, 0, 0))],
        };
        keyboard.set_light(&white).unwrap();
        assert_eq!(keyboard.read().unwrap().light, Some(white));
        {
            let state = fake.state();
            assert_eq!(state.lights[0], KEY_BY_KEY);
            assert_eq!(state.colours[3 * A..][..6], [255, 0, 0, 0xFA, 0xFF, 0xFA]);
        }
        let wave = Light::Wave {
            period_ms: 4000,
            brightness: 100,
            direction: Direction::Left,
        };
        let steady = Light::Colours {
            everywhere: Rgb::new(1, 2, 3),
            keys: Vec::new(),
        };
        for light in [wave, steady, Light::Off] {
            keyboard.set_light(&light).unwrap();
            assert_eq!(keyboard.read().unwrap().light, Some(light));
        }
        // An older one has one colour for all.
        let (mut older, fake) = k85();
        assert!(older.read().unwrap().lights.unwrap().keys.is_empty());
        let breathing = Light::Breathing {
            colour: Rgb::new(0, 0, 9),
            period_ms: 4000,
            brightness: 100,
        };
        older.set_light(&breathing).unwrap();
        assert_eq!(older.read().unwrap().light, Some(breathing));
        assert_eq!(fake.state().lights, [BREATHING, 1, 4, 7, 0, 0, 9]);
    }

    #[test]
    fn depths_go_key_by_key_in_both_generations() {
        for ((mut keyboard, fake), press, rapid) in [(m1(), 120, 20), (k85(), 11, 1)] {
            let shown = keyboard.read().unwrap();
            assert_eq!((shown.travel, shown.depths.len()), (33, 27));
            let a = number_of(0x04);
            let before = shown.depths.iter().find(|depth| depth.key == a).copied();
            assert_eq!(before.map(|depth| (depth.press, depth.rapid)), Some((20, 0)));
            let original = keyboard.read_image().unwrap();
            keyboard.remember(original);
            let wanted = KeyDepth {
                key: a,
                press: 12,
                rapid: 2,
            };
            keyboard.set_depths(Some(&[wanted])).unwrap();
            assert!(keyboard.read().unwrap().depths.contains(&wanted));
            {
                let state = fake.state();
                let at = |table: u8| state.depths[0][usize::from(table)][A];
                assert_eq!(DEPTHS.map(at), [press, press, rapid, rapid, 0x80]);
                assert!(state.committed);
            }
            keyboard.set_depths(None).unwrap();
            assert_eq!(keyboard.read().unwrap().depths, shown.depths);
        }
    }

    #[test]
    fn depths_in_an_unknown_unit_are_not_shown() {
        let (mut keyboard, fake) = m1();
        fake.state().depths[0][0] = vec![2000; PLACES];
        assert!(keyboard.read().unwrap().depths.is_empty());
        assert!(keyboard.set_depths(None).is_err());
    }

    #[test]
    fn keys_change_and_go_back() {
        for (mut keyboard, fake) in [m1(), k85()] {
            let original = keyboard.read_image().unwrap();
            keyboard.remember(original.clone());
            let a = number_of(0x04);
            let job = |keyboard: &mut Board, layer: Layer| {
                let jobs = keyboard.read().unwrap().jobs;
                jobs.iter().find(|job| job.layer == layer && job.key == a).unwrap().job
            };
            assert_eq!(job(&mut keyboard, Layer::WithFn), Job::Own);
            let copy = Remap::Key {
                usage: 0x06,
                modifiers: 1,
            };
            for to in [copy, Remap::Media(0xCD), Remap::Mouse(4), Remap::Nothing] {
                keyboard.remap(Layer::Alone, a, Some(to)).unwrap();
                assert_eq!(job(&mut keyboard, Layer::Alone), Job::Other(to));
            }
            keyboard.remap(Layer::WithFn, a, Some(copy)).unwrap();
            assert_eq!(job(&mut keyboard, Layer::WithFn), Job::Other(copy));
            assert_eq!(fake.state().with_fn[0][4 * A..][..4], [0, 0xE0, 0x06, 0]);
            assert!(keyboard.remap(Layer::WithFn, a, Some(Remap::Nothing)).is_err());
            keyboard.remap(Layer::Alone, a, None).unwrap();
            assert_eq!(job(&mut keyboard, Layer::Alone), Job::Own);
            assert_eq!(keyboard.put_back(&original).unwrap(), 1);
            assert_eq!(keyboard.read_image().unwrap(), original);
        }
    }

    #[test]
    fn a_backup_puts_every_profile_back() {
        let (mut keyboard, fake) = m1();
        let original = keyboard.read_image().unwrap();
        assert_eq!(fake.state().profile, 0);
        keyboard.set_option(PROFILE, 2.into()).unwrap();
        keyboard.set_option(WASD_SWAP, 1.into()).unwrap();
        keyboard
            .remap(Layer::Alone, number_of(0x05), Some(Remap::Nothing))
            .unwrap();
        keyboard.set_option(REPORT_RATE, 125.into()).unwrap();
        keyboard.put_back(&original).unwrap();
        assert_eq!(keyboard.read_image().unwrap(), original);
        assert_eq!(fake.state().profile, 0);
        let (mut other, _) = k85();
        assert!(other.put_back(&original).is_err());
    }

    #[test]
    fn an_older_akko_is_turned_off_by_its_brightness() {
        let (mut keyboard, fake) = open(0x4015, 1042, false);
        assert_eq!((keyboard.maker(), keyboard.name()), ("Akko", "5075B Plus"));
        keyboard.set_light(&Light::Off).unwrap();
        assert_eq!(fake.state().lights[..3], [STEADY, 1, 0]);
        assert_eq!(keyboard.read().unwrap().light, Some(Light::Off));
        assert_eq!(value(&mut keyboard, SIDE_LIGHTS), Some(0));
        keyboard.set_option(SIDE_LIGHTS, 1.into()).unwrap();
        assert_eq!(fake.state().sides, [STEADY, 0, 4, 7, 1, 2, 3]);
        keyboard.set_option(DEBOUNCE, 8.into()).unwrap();
        assert_eq!(fake.state().debounce, 8);
    }
}
