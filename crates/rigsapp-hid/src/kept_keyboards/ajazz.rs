//! Ajazz's AK820 Pro, by its cable or its 2.4 GHz receiver.
//!
//! It never tells its settings: Rigsapp remembers what it gave it, and shows the rest as on a new
//! keyboard. By the cable, a block goes in feature reports of 64 bytes, between an announcement
//! and an end, and the keyboard answers the end with the sum of what it received. By the
//! receiver, it goes 28 bytes at a time, and each report comes back.
//!
//! What the keys do is a table of all of them, sent whole: a change also gives back what they did
//! on a new keyboard to those Rigsapp did not set.
//!
//! Left out: macros, the screen, its clock, and the keys' colours by the receiver.

use std::collections::BTreeMap;
use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, Shown, accepted, mostly, refused};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

pub const VENDOR: u16 = 0x0C45;
const CABLE: [u16; 2] = [0x8009, 0x800A];
const RECEIVER: [u16; 2] = [0xFDFD, 0xFEFE];
const CABLE_PAGE: u16 = 0xFF13;
const RECEIVER_PAGE: u16 = 0xFF60;
/// The length of the cable's report, with its number.
pub const CABLE_LEN: usize = 65;
/// That of the receiver's: another of its collections has the same page and longer reports.
pub const RECEIVER_LEN: usize = 33;
const CHUNK: usize = 28;
const TRIES: usize = 3;
const PACE: Duration = Duration::from_millis(35);
const PATIENCE: Duration = Duration::from_millis(450);

const KEEP: u8 = 0xF0;
const END: u8 = 0x02;
const BEGIN: u8 = 0x18;
const PING: u8 = 0x20;
const MARK: [u8; 2] = [0xAA, 0x55];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Cable,
    Receiver,
}

pub fn way(product: u16, usage_page: u16) -> Option<Way> {
    if CABLE.contains(&product) && usage_page == CABLE_PAGE {
        Some(Way::Cable)
    } else if RECEIVER.contains(&product) && usage_page == RECEIVER_PAGE {
        Some(Way::Receiver)
    } else {
        None
    }
}

/// What it can be given, with its number in an [`Image`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Block {
    Lights = 1,
    System = 2,
    Keys = 3,
    KeysWithFn = 4,
    Colours = 5,
}

impl Block {
    const ALL: [Self; 5] = [Self::Lights, Self::System, Self::Keys, Self::KeysWithFn, Self::Colours];

    fn by_cable(self) -> u8 {
        match self {
            Self::Lights => 0x13,
            Self::System => 0x17,
            Self::Keys => 0x11,
            Self::KeysWithFn => 0x27,
            Self::Colours => 0x23,
        }
    }

    fn by_receiver(self) -> Option<u8> {
        match self {
            Self::Lights => Some(0x05),
            Self::System => Some(0x07),
            Self::Keys => Some(0x10),
            Self::KeysWithFn => Some(0x12),
            Self::Colours => None,
        }
    }

    /// As on a new keyboard.
    fn as_new(self) -> Vec<u8> {
        let mut bytes = match self {
            Self::Lights => vec![0x0B, 0xFF, 0, 0, 0, 0, 0, 0, 1, FASTEST, 3, 0, 0, 0],
            Self::System => vec![0, 1, 0, 0, 0, 0, 2, 0, 2, 0, 0, 0, 0, 0],
            Self::Keys | Self::KeysWithFn | Self::Colours => vec![0; TABLE - 2],
        };
        bytes.extend(MARK);
        bytes
    }
}

/// Four bytes for each of 144 places.
const TABLE: usize = 576;
const EFFECT: usize = 0;
const COLOUR: usize = 1;
const RAINBOW: usize = 8;
const BRIGHT: usize = 9;
const PACED: usize = 10;
const TOWARDS: usize = 11;
/// Of the brightness and of the speed.
const FASTEST: u8 = 5;

const STEADY: u8 = 1;
const REACTIVE: u8 = 2;
const STARS: u8 = 4;
const BREATHING: u8 = 7;
const CYCLE: u8 = 8;
const WAVE: u8 = 0x0A;
const RIPPLES: u8 = 0x0F;
const LAST_EFFECT: u8 = 0x13;
const KEY_BY_KEY: u8 = 0x80;

const LIGHT_EFFECT: &str = "light-effect";
const SPEED: &str = "light-speed";
const RAINBOW_LIGHT: &str = "rainbow-light";
const AUTO_SLEEP: &str = "auto-sleep";
/// The effects of [`LIGHT_EFFECT`] are numbered from here: other keyboards have other lists.
const FIRST_EFFECT: i32 = 370;
const SHOWN_KEY_BY_KEY: i32 = 399;
const SLEEPS: [i32; 4] = [0, 60, 300, 1800];
const SLEEP: usize = 6;
/// The switches of the system block, by place.
const SWITCHES: [(&str, usize); 4] = [
    ("disable-windows", 2),
    ("disable-alt-f4", 3),
    ("disable-alt-tab", 4),
    ("fn-lock", 5),
];

/// Where each key is in the tables, its HID usage, and whether its job with Fn can change.
#[rustfmt::skip]
const PLACES: [(u8, u8, bool); 80] = [
    (1, 0x29, false), (2, 0x3A, true), (3, 0x3B, true), (4, 0x3C, true), (5, 0x3D, true), (6, 0x3E, true), (7, 0x3F, true), (8, 0x40, true), (9, 0x41, true), (10, 0x42, true), (11, 0x43, true), (12, 0x44, true), (13, 0x45, true), (119, 0x4C, false), (19, 0x35, true), (20, 0x1E, true), (21, 0x1F, true), (22, 0x20, true), (23, 0x21, true), (24, 0x22, true), (25, 0x23, true), (26, 0x24, true), (27, 0x25, true), (28, 0x26, true), (29, 0x27, true), (30, 0x2D, true), (31, 0x2E, true), (103, 0x2A, false), (117, 0x4A, false), (37, 0x2B, true), (38, 0x14, true), (39, 0x1A, true), (40, 0x08, true), (41, 0x15, true), (42, 0x17, true), (43, 0x1C, true), (44, 0x18, true), (45, 0x0C, true), (46, 0x12, true), (47, 0x13, true), (48, 0x2F, true), (49, 0x30, true), (67, 0x31, false), (118, 0x4B, true), (55, 0x39, true), (56, 0x04, true), (57, 0x16, true), (58, 0x07, true), (59, 0x09, true), (60, 0x0A, true), (61, 0x0B, true), (62, 0x0D, true), (63, 0x0E, true), (64, 0x0F, true), (65, 0x33, true), (66, 0x34, true), (85, 0x28, true), (121, 0x4E, true), (73, 0xE1, true), (74, 0x1D, true), (75, 0x1B, true), (76, 0x06, true), (77, 0x19, true), (78, 0x05, true), (79, 0x11, true), (80, 0x10, true), (81, 0x36, true), (82, 0x37, true), (83, 0x38, true), (84, 0xE5, true), (101, 0x52, true), (91, 0xE0, true), (92, 0xE3, false), (93, 0xE2, true), (94, 0x2C, true), (95, 0xE6, true), (98, 0xE4, true), (99, 0x50, true), (100, 0x51, true), (102, 0x4F, true)
];

/// `None`: the keyboard cannot do it, or Rigsapp is not sure of how.
fn encode(job: Remap) -> Option<[u8; 4]> {
    match job {
        Remap::Key { usage, modifiers } => Some([2, modifiers, usage, 0]),
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            Some([3, low, high, 0])
        }
        Remap::Nothing | Remap::Mouse(_) | Remap::Special(_) => None,
    }
}

fn decode(entry: &[u8]) -> Job {
    match *entry {
        [0, 0, 0, 0] => Job::Own,
        [2, modifiers, usage, 0] => Job::Other(Remap::Key { usage, modifiers }),
        [3, low, high, 0] => Job::Other(Remap::Media(u16::from_le_bytes([low, high]))),
        _ => Job::Unknown,
    }
}

pub struct Ajazz<T> {
    transport: T,
    way: Way,
    pace: Duration,
    given: BTreeMap<Block, Vec<u8>>,
}

impl<T: Transport + Send> Ajazz<T> {
    pub fn connect(transport: T, way: Way) -> Result<Self, Error> {
        Self::with_pace(transport, way, PACE)
    }

    fn with_pace(transport: T, way: Way, pace: Duration) -> Result<Self, Error> {
        let mut keyboard = Self {
            transport,
            way,
            pace,
            given: BTreeMap::new(),
        };
        if way == Way::Receiver {
            // Its receiver stays when the keyboard is off.
            keyboard.charge()?;
        }
        Ok(keyboard)
    }

    fn by_cable(&mut self, report: &[u8], waits: bool) -> Result<Vec<u8>, Error> {
        let mut whole = vec![0];
        whole.extend(report);
        whole.resize(CABLE_LEN, 0);
        sleep(self.pace);
        self.transport.send_feature(&whole)?;
        sleep(self.pace);
        Ok(if waits {
            self.transport.read_feature(0)?
        } else {
            Vec::new()
        })
    }

    fn order(&mut self, command: u8, argument: u8, count: usize) -> Result<Vec<u8>, Error> {
        let mut report = [0; 10];
        report[..3].copy_from_slice(&[4, command, argument]);
        report[8..].copy_from_slice(&u16::try_from(count).unwrap_or_default().to_le_bytes());
        self.by_cable(&report, true)
    }

    fn give_by_cable(&mut self, block: Block, bytes: &[u8]) -> Result<(), Error> {
        let mut bytes = bytes.to_vec();
        if block == Block::System {
            // The mark ends the report here, not the settings.
            bytes.truncate(bytes.len() - MARK.len());
            bytes.resize(CABLE_LEN - 1 - MARK.len(), 0);
            bytes.extend(MARK);
        }
        let sum = bytes
            .iter()
            .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)))
            .to_le_bytes();
        for _ in 0..TRIES {
            let count = bytes.len().div_ceil(CABLE_LEN - 1);
            self.order(BEGIN, 0, usize::from(block == Block::Lights))?;
            self.order(block.by_cable(), u8::from(block == Block::System), count)?;
            for part in bytes.chunks(CABLE_LEN - 1) {
                self.by_cable(part, false)?;
            }
            let told = self.order(END, 0, 0)?;
            if told.get(4..6) == Some(&sum[..]) || block == Block::Lights {
                if block != Block::System {
                    self.order(KEEP, 0, 0)?;
                }
                return Ok(());
            }
        }
        Err(refused("the keyboard did not take the change"))
    }

    /// Sends a report through the receiver, which sends it back.
    fn by_receiver(&mut self, command: u8, number: usize, part: &[u8]) -> Result<Vec<u8>, Error> {
        let small = |number: usize| u8::try_from(number).unwrap_or_default();
        let mut report = vec![0, command, small(part.len()), small(number)];
        report.extend(part);
        report.resize(RECEIVER_LEN - 1, 0);
        report.push(report.iter().fold(0, |sum: u8, byte| sum.wrapping_add(*byte)));
        for _ in 0..TRIES {
            while self.transport.read(Duration::ZERO)?.is_some() {}
            self.transport.write(&report)?;
            let end = Instant::now() + PATIENCE;
            while let Some(answer) = self.transport.read(end.saturating_duration_since(Instant::now()))? {
                if answer.len() > 3 && answer[..3] == report[1..4] {
                    return Ok(answer);
                }
            }
        }
        Err(silence())
    }

    fn charge(&mut self) -> Result<u8, Error> {
        Ok(self.by_receiver(PING, 0, &[])?[3])
    }

    fn give(&mut self, block: Block, bytes: Vec<u8>) -> Result<(), Error> {
        match self.way {
            Way::Cable => self.give_by_cable(block, &bytes)?,
            Way::Receiver => {
                let command = block
                    .by_receiver()
                    .ok_or_else(|| refused("the keys' colours need the keyboard's cable"))?;
                for (number, part) in bytes.chunks(CHUNK).enumerate() {
                    self.by_receiver(command, number, part)?;
                }
            }
        }
        self.given.insert(block, bytes);
        Ok(())
    }

    fn block(&self, block: Block) -> Vec<u8> {
        self.given.get(&block).cloned().unwrap_or_else(|| block.as_new())
    }

    fn options(&self) -> Vec<DeviceOption> {
        let (lights, system) = (self.block(Block::Lights), self.block(Block::System));
        let mut effects: Vec<i32> = (0..=i32::from(LAST_EFFECT))
            .map(|effect| FIRST_EFFECT + effect)
            .collect();
        if self.way == Way::Cable {
            effects.push(SHOWN_KEY_BY_KEY);
        }
        let effect = match lights[EFFECT] {
            KEY_BY_KEY => SHOWN_KEY_BY_KEY,
            effect => FIRST_EFFECT + i32::from(effect),
        };
        let mut options = vec![
            DeviceOption::choice(LIGHT_EFFECT, effects, effect),
            DeviceOption::range(BRIGHTNESS, (0, i32::from(FASTEST), 1), i32::from(lights[BRIGHT])),
            DeviceOption::range(SPEED, (0, 100, 20), 20 * i32::from(lights[PACED])),
            DeviceOption::switch(RAINBOW_LIGHT, lights[RAINBOW] != 0),
            DeviceOption::choice(AUTO_SLEEP, SLEEPS, SLEEPS[usize::from(system[SLEEP] & 3)]),
        ];
        options.extend(SWITCHES.map(|(id, at)| DeviceOption::switch(id, system[at] != 0)));
        options
    }

    fn lights(&self) -> Lights {
        let keys = PLACES.iter().filter(|_| self.way == Way::Cable);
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
            keys.map(|(_, usage, _)| number_of(*usage)).collect(),
        )
    }

    fn light(&self) -> Option<Light> {
        let lights = self.block(Block::Lights);
        let colour = Rgb::new(lights[COLOUR], lights[COLOUR + 1], lights[COLOUR + 2]);
        let one_colour = lights[RAINBOW] == 0;
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        match lights[EFFECT] {
            0 => Some(Light::Off),
            KEY_BY_KEY => {
                let colours = self.block(Block::Colours);
                let of_keys = PLACES.iter().map(|&(place, usage, _)| {
                    let colour = &colours[4 * usize::from(place)..][1..4];
                    (number_of(usage), Rgb::new(colour[0], colour[1], colour[2]))
                });
                let (everywhere, keys) = mostly(of_keys.collect());
                Some(Light::Colours { everywhere, keys })
            }
            CYCLE => Some(Light::Cycle { period_ms, brightness }),
            WAVE if !one_colour => Some(Light::Wave {
                period_ms,
                brightness,
                direction: if lights[TOWARDS] == 0 {
                    Direction::Right
                } else {
                    Direction::Left
                },
            }),
            STEADY if one_colour => Some(Light::Colours {
                everywhere: colour,
                keys: Vec::new(),
            }),
            BREATHING if one_colour => Some(Light::Breathing {
                colour,
                period_ms,
                brightness,
            }),
            RIPPLES if one_colour => Some(Light::Ripple { colour }),
            REACTIVE if one_colour => Some(Light::Reactive { colour }),
            STARS if one_colour => Some(Light::Starlight { colour }),
            _ => None,
        }
    }
}

fn table_of(layer: Layer) -> Block {
    match layer {
        Layer::Alone => Block::Keys,
        Layer::WithFn => Block::KeysWithFn,
    }
}

impl<T: Transport + Send> KeptKeyboard for Ajazz<T> {
    fn maker(&self) -> &'static str {
        "Ajazz"
    }

    fn name(&self) -> &'static str {
        "AK820 Pro"
    }

    fn serial(&self) -> Option<&str> {
        None
    }

    fn firmware(&self) -> Option<&str> {
        None
    }

    fn given(&self) -> Option<Image> {
        let pieces = self.given.iter().map(|(block, bytes)| (*block as u32, bytes.clone()));
        Some(Image {
            pieces: pieces.collect(),
        })
    }

    fn recall(&mut self, given: Image) {
        for (place, bytes) in given.pieces {
            let block = Block::ALL.into_iter().find(|block| *block as u32 == place);
            let Some(block) = block.filter(|block| block.as_new().len() == bytes.len()) else {
                continue;
            };
            let is_right = block != Block::Lights
                || (bytes[EFFECT] <= LAST_EFFECT || bytes[EFFECT] == KEY_BY_KEY)
                    && bytes[BRIGHT] <= FASTEST
                    && bytes[PACED] <= FASTEST;
            if is_right {
                self.given.insert(block, bytes);
            }
        }
    }

    fn guesses(&self) -> Vec<String> {
        let mut ids = Vec::new();
        if !self.given.contains_key(&Block::Lights) {
            ids.extend([LIGHT_EFFECT, BRIGHTNESS, SPEED, RAINBOW_LIGHT]);
        }
        if !self.given.contains_key(&Block::System) {
            ids.push(AUTO_SLEEP);
            ids.extend(SWITCHES.map(|(id, _)| id));
        }
        ids.into_iter().map(str::to_owned).collect()
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if self.way == Way::Cable {
            return Ok(None);
        }
        let percent = self.charge()?;
        Ok((1..=100).contains(&percent).then_some(BatteryStatus {
            level: BatteryLevel::Percent(percent),
            charging: Charging::Unknown(0),
            feature: 0,
            raw: [percent, 0, 0, 0],
        }))
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let jobs = [Layer::Alone, Layer::WithFn].into_iter().flat_map(|layer| {
            let table = self.block(table_of(layer));
            PLACES
                .iter()
                .filter(move |(_, _, with_fn)| layer == Layer::Alone || *with_fn)
                .map(move |&(place, usage, _)| KeyJob {
                    layer,
                    key: number_of(usage),
                    job: decode(&table[4 * usize::from(place)..][..4]),
                })
        });
        Ok(Shown {
            jobs: jobs.collect(),
            options: self.options(),
            lights: Some(self.lights()),
            light: self.light(),
            ..Shown::default()
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let number = accepted(&self.options(), id, value)?;
        let byte = u8::try_from(number).unwrap_or_default();
        let mut lights = self.block(Block::Lights);
        let mut system = self.block(Block::System);
        match id {
            LIGHT_EFFECT if number == SHOWN_KEY_BY_KEY => lights[EFFECT] = KEY_BY_KEY,
            LIGHT_EFFECT => lights[EFFECT] = u8::try_from(number - FIRST_EFFECT).unwrap_or(STEADY),
            BRIGHTNESS => lights[BRIGHT] = byte,
            SPEED => lights[PACED] = byte / 20,
            RAINBOW_LIGHT => lights[RAINBOW] = byte,
            AUTO_SLEEP => {
                let place = SLEEPS.iter().position(|time| *time == number);
                system[SLEEP] = u8::try_from(place.unwrap_or(2)).unwrap_or(2);
                return self.give(Block::System, system);
            }
            _ => {
                let switch = SWITCHES.iter().find(|(known, _)| *known == id);
                let (_, at) = switch.ok_or_else(|| refused(format!("this keyboard has no setting \"{id}\"")))?;
                system[*at] = byte;
                return self.give(Block::System, system);
            }
        }
        self.give(Block::Lights, lights)
    }

    fn set_depths(&mut self, _wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        Err(refused("this keyboard's keys have no depth to set"))
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        if !self.lights().accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let mut lights = self.block(Block::Lights);
        let mut colours = None;
        let (effect, colour) = match light {
            Light::Off => (0, None),
            Light::Colours { everywhere, keys } if keys.is_empty() => (STEADY, Some(*everywhere)),
            Light::Colours { everywhere, keys } => {
                let mut table = self.block(Block::Colours);
                for (place, usage, _) in PLACES {
                    let own = keys.iter().rev().find(|(key, _)| *key == number_of(usage));
                    let [red, green, blue] = own.map_or(*everywhere, |(_, colour)| *colour).to_bytes();
                    table[4 * usize::from(place)..][..4].copy_from_slice(&[place, red, green, blue]);
                }
                colours = Some(table);
                (KEY_BY_KEY, None)
            }
            Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
            Light::Cycle { .. } => (CYCLE, None),
            Light::Wave { direction, .. } => {
                lights[TOWARDS] = u8::from(*direction == Direction::Left);
                lights[RAINBOW] = 1;
                (WAVE, None)
            }
            Light::Ripple { colour } => (RIPPLES, Some(*colour)),
            Light::Reactive { colour } => (REACTIVE, Some(*colour)),
            Light::Starlight { colour } => (STARS, Some(*colour)),
            Light::Painted { .. } => return Err(refused("the keyboard cannot show this light")),
        };
        lights[EFFECT] = effect;
        if let Some(colour) = colour {
            lights[RAINBOW] = 0;
            lights[COLOUR..COLOUR + 3].copy_from_slice(&colour.to_bytes());
        }
        if effect != 0 && lights[BRIGHT] == 0 {
            lights[BRIGHT] = FASTEST;
        }
        self.give(Block::Lights, lights)?;
        if let Some(colours) = colours {
            self.give(Block::Colours, colours)?;
        }
        Ok(())
    }

    fn remap(&mut self, layer: Layer, key: u8, to: Option<Remap>) -> Result<(), Error> {
        let place = PLACES.iter().find(|(_, usage, _)| number_of(*usage) == key);
        let place = place.filter(|(_, _, with_fn)| layer == Layer::Alone || *with_fn);
        let (place, ..) = place.ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?;
        let entry = match to {
            None => [0; 4],
            Some(to) => encode(to).ok_or_else(|| refused("this keyboard cannot do that with a key"))?,
        };
        let mut table = self.block(table_of(layer));
        table[4 * usize::from(*place)..][..4].copy_from_slice(&entry);
        self.give(table_of(layer), table)
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        Err(refused("this keyboard does not tell its settings"))
    }

    fn put_back(&mut self, _image: &Image) -> Result<usize, Error> {
        Err(refused("this keyboard does not tell its settings"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    #[derive(Default)]
    struct Fake {
        /// What it was given, by command.
        kept: BTreeMap<u8, Vec<u8>>,
        command: u8,
        left: usize,
        ended: Vec<u8>,
    }

    fn cable(state: &mut Fake, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (CABLE_LEN, 0));
        let report = &report[1..];
        let mut told = report.to_vec();
        if state.left > 0 {
            state.left -= 1;
            state.kept.get_mut(&state.command).unwrap().extend(report);
            return None;
        }
        assert_eq!(report[0], 4);
        match report[1] {
            BEGIN => {}
            END => {
                let bytes = &state.kept[&state.command];
                let sum: u16 = bytes.iter().map(|byte| u16::from(*byte)).sum();
                told[4..6].copy_from_slice(&sum.to_le_bytes());
            }
            KEEP => state.ended.push(state.command),
            0x11 | 0x13 | 0x17 | 0x23 | 0x27 => {
                state.command = report[1];
                state.left = usize::from(report[8]);
                state.kept.insert(state.command, Vec::new());
            }
            other => panic!("command {other:02X}"),
        }
        Some(told)
    }

    fn receiver(state: &mut Fake, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (RECEIVER_LEN, 0));
        let sum = report[..RECEIVER_LEN - 1]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        assert_eq!(report[RECEIVER_LEN - 1], sum);
        let mut told = report[1..].to_vec();
        match told[0] {
            PING => told[3] = 64,
            command => {
                let kept = state.kept.entry(command).or_default();
                kept.truncate(CHUNK * usize::from(told[2]));
                kept.extend(&told[3..3 + usize::from(told[1])]);
            }
        }
        Some(told)
    }

    type Board = Ajazz<Answering<Fake>>;

    fn open(way: Way) -> (Board, Answering<Fake>) {
        let answer = if way == Way::Cable { cable } else { receiver };
        let device = Answering::new(Fake::default(), answer);
        (Ajazz::with_pace(device.clone(), way, Duration::ZERO).unwrap(), device)
    }

    fn value(keyboard: &mut Board, id: &str) -> i32 {
        let shown = keyboard.read().unwrap();
        let option = shown.options.iter().find(|option| option.id == id).unwrap();
        option.value.number().unwrap()
    }

    #[test]
    fn settings_are_remembered_since_it_does_not_tell_them() {
        let (mut keyboard, device) = open(Way::Cable);
        assert_eq!(keyboard.guesses().len(), 9);
        for (id, number) in [
            (LIGHT_EFFECT, FIRST_EFFECT + 5),
            (BRIGHTNESS, 2),
            (SPEED, 80),
            (RAINBOW_LIGHT, 0),
            (AUTO_SLEEP, 1800),
            ("disable-windows", 1),
            ("fn-lock", 1),
        ] {
            keyboard.set_option(id, number.into()).unwrap();
            assert_eq!(value(&mut keyboard, id), number, "{id}");
        }
        assert!(keyboard.guesses().is_empty());
        let state = device.state();
        assert_eq!(state.kept[&0x13][..12], [5, 255, 0, 0, 0, 0, 0, 0, 0, 2, 4, 0]);
        assert_eq!(state.kept[&0x13][14..16], MARK);
        assert_eq!(state.kept[&0x17][..9], [0, 1, 1, 0, 0, 1, 3, 0, 2]);
        assert_eq!(state.kept[&0x17][62..], MARK);
        drop(state);

        let given = keyboard.given().unwrap();
        let (mut again, _) = open(Way::Cable);
        again.recall(given);
        assert_eq!(value(&mut again, AUTO_SLEEP), 1800);
    }

    #[test]
    fn colours_go_key_by_key_by_the_cable_only() {
        let light = Light::Colours {
            everywhere: Rgb::new(1, 2, 3),
            keys: vec![(number_of(0x1A), Rgb::new(255, 0, 0))],
        };
        let (mut keyboard, device) = open(Way::Cable);
        keyboard.set_light(&light).unwrap();
        assert_eq!(keyboard.read().unwrap().light, Some(light.clone()));
        let table = device.state().kept[&0x23].clone();
        assert_eq!((table.len(), &table[4 * 39..][..4]), (TABLE, &[39, 255, 0, 0][..]));
        assert_eq!(table[TABLE - 2..], MARK);
        assert!(open(Way::Receiver).0.set_light(&light).is_err());
    }

    #[test]
    fn keys_change_by_the_receiver_too() {
        let (mut keyboard, device) = open(Way::Receiver);
        let battery = keyboard.battery().unwrap().unwrap();
        assert_eq!(battery.level, BatteryLevel::Percent(64));
        let louder = Remap::Media(0xE9);
        keyboard.remap(Layer::Alone, number_of(0x39), Some(louder)).unwrap();
        let table = device.state().kept[&0x10].clone();
        assert_eq!((table.len(), &table[4 * 55..][..4]), (TABLE, &[3, 0xE9, 0, 0][..]));
        let job = |keyboard: &mut Board| {
            let shown = keyboard.read().unwrap();
            shown.jobs.iter().find(|job| job.key == number_of(0x39)).unwrap().job
        };
        assert_eq!(job(&mut keyboard), Job::Other(louder));
        keyboard.remap(Layer::Alone, number_of(0x39), None).unwrap();
        assert_eq!(job(&mut keyboard), Job::Own);
        // Esc with Fn belongs to the keyboard.
        assert!(keyboard.remap(Layer::WithFn, number_of(0x29), Some(louder)).is_err());
    }
}
