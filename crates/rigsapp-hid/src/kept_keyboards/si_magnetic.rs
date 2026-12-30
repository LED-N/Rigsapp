//! AULA's magnetic WIN60 HE and WIN68 HE, by their cable.
//!
//! A message is 63 bytes, `[command, argument, page (2), length, data…]`, in report 1. What each
//! key has is in tables of 132 places, read and written whole, a page at a time; the depths are
//! read one key at a time and written with a mask of keys. The place of a key is `22 × row +
//! column`.
//!
//! Three models share one USB number: the keyboard says which one it is, and any other is
//! refused.
//!
//! A new keyboard answers zeros for the jobs of its keys, and still works: zeros mean "as it is
//! new". A written table gives every key its own job, as its maker's program does.
//!
//! Left out: two keys that exclude each other (what the four choices do is not written down), the
//! second colour and the direction of the effects, the music effect, the kind of switch under each
//! key, the locks of the game mode (the keyboard does not say them), macros, four-step keys and
//! calibration.

use std::time::{Duration, Instant};

use super::{BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, Shown, accepted, merged, mostly, not_kept, refused};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, is_silence, silence};
use crate::transport::Transport;

pub const NUMBERS: (u16, u16) = (0x2E3C, 0xC365);
pub const USAGE: (u16, u16) = (0xFF1B, 0x91);
pub const REPORT: u8 = 1;

const LEN: usize = 63;
const DATA: usize = 5;
const TRIES: usize = 3;
const PATIENCE: Duration = Duration::from_millis(500);
/// How long the keyboard has to confirm what it was given. What counts is what it says next.
const CONFIRM: Duration = Duration::from_millis(200);

const WHO: u8 = 0x01;
const LIGHTS: u8 = 0x07;
const COLOURS: u8 = 0x09;
const EFFECTS: u8 = 0x0A;
const NAME: u8 = 0x0D;
const MUSIC: u8 = 0x17;
const JOBS: u8 = 0x18;
const TRIGGERS: u8 = 0x21;
const DEAD_ZONES: u8 = 0x26;

/// The argument of a read, for the tables that have several.
const READS: u8 = 0x80;
/// Which of the two sets of colours is shown.
const SHOWN_COLOURS: u8 = 0x20;

/// What [`TRIGGERS`] is about, in the first byte of its data; the three modes write.
const FIXED: u8 = 0;
const RAPID: u8 = 12;
const RAPID_BOTH: u8 = 13;
const TRAVEL_LIMITS: u8 = 4;
const TRIGGER: u8 = 5;
const RATE: u8 = 9;
/// The length its messages announce, whatever they hold.
const TRIGGER_LEN: u8 = 24;

/// Set in the keyboard's features.
const HAS_COLOURS: u8 = 0x02;
const HAS_RATE: u8 = 0x08;
const HAS_DEAD_ZONES: u8 = 0x10;
const IS_PRECISE: u8 = 0x01;

const COLUMNS: u8 = 22;
const PLACES: usize = 132;

/// The bytes of the lights: the effect, the brightness, the speed, the colour, the second one,
/// the direction, whether all the colours are shown.
const LIGHTS_LEN: usize = 11;
const EFFECT: usize = 0;
const BRIGHT: usize = 1;
const SPEED: usize = 2;
const COLOUR: usize = 3;
const EVERY_COLOUR: usize = 10;
const BRIGHTEST: u8 = 4;
const FASTEST: u8 = 4;

const STEADY: u8 = 0;
const BREATHING: u8 = 1;
const WAVE: u8 = 2;
const REACTIVE: u8 = 6;
const RIPPLES: u8 = 8;
const STARS: u8 = 9;
const KEY_BY_KEY: u8 = 10;
/// The effects, and Rigsapp's number of each: those of AULA's other keyboards when they have it.
const EFFECT_NUMBERS: [(u8, i32); 15] = [
    (STEADY, 101),
    (BREATHING, 102),
    (WAVE, 121),
    (3, 122),
    (4, 123),
    (REACTIVE, 112),
    (7, 124),
    (RIPPLES, 107),
    (STARS, 108),
    (KEY_BY_KEY, 199),
    (11, 125),
    (12, 126),
    (14, 127),
    (15, 128),
    (16, 129),
];

const REPORT_RATE: &str = "report-rate";
const LIGHT_EFFECT: &str = "light-effect";
const LIGHT_SPEED: &str = "light-speed";
const RAINBOW_LIGHT: &str = "rainbow-light";
const TOP_DEAD_ZONE: &str = "top-dead-zone";
const BOTTOM_DEAD_ZONE: &str = "bottom-dead-zone";
/// The largest one offered, in hundredths of a millimetre.
const DEAD_ZONE_MAX: i32 = 50;

/// The Fn key's own job: without it, a layer could not be reached any more.
const FN: [u8; 4] = [1, 0xFA, 0, 0];

/// Where each key is, and its HID usage; Fn is not one of them.
type Keys = &'static [(u8, u8)];

struct Model {
    name: &'static str,
    /// In the text the keyboard says of itself.
    says: &'static str,
    /// Where Fn is.
    fn_place: u8,
    /// The keys only this one has, or has elsewhere than the other.
    more: Keys,
}

const MODELS: [Model; 2] = [
    Model {
        name: "WIN60 HE",
        says: "SI2825",
        fn_place: 122,
        more: &[(100, 0xE5), (120, 0x65), (121, 0xE4)],
    },
    Model {
        name: "WIN68 HE",
        says: "SI2828",
        fn_place: 121,
        more: &[
            (38, 0x49),
            (60, 0x4C),
            (82, 0x4B),
            (101, 0xE5),
            (103, 0x52),
            (104, 0x4E),
            (122, 0xE4),
            (124, 0x50),
            (125, 0x51),
            (126, 0x4F),
        ],
    },
];

/// The keys both have at the same place.
#[rustfmt::skip]
const KEYS: Keys = &[
    (22, 0x29), (23, 0x1E), (24, 0x1F), (25, 0x20), (26, 0x21), (27, 0x22), (28, 0x23), (29, 0x24),
    (30, 0x25), (31, 0x26), (32, 0x27), (33, 0x2D), (34, 0x2E), (36, 0x2A),
    (44, 0x2B), (45, 0x14), (46, 0x1A), (47, 0x08), (48, 0x15), (49, 0x17), (50, 0x1C), (51, 0x18),
    (52, 0x0C), (53, 0x12), (54, 0x13), (55, 0x2F), (56, 0x30), (58, 0x31),
    (66, 0x39), (68, 0x04), (69, 0x16), (70, 0x07), (71, 0x09), (72, 0x0A), (73, 0x0B), (74, 0x0D),
    (75, 0x0E), (76, 0x0F), (77, 0x33), (78, 0x34), (80, 0x28),
    (88, 0xE1), (90, 0x1D), (91, 0x1B), (92, 0x06), (93, 0x19), (94, 0x05), (95, 0x11), (96, 0x10),
    (97, 0x36), (98, 0x37), (99, 0x38),
    (110, 0xE0), (111, 0xE3), (112, 0xE2), (116, 0x2C), (119, 0xE6),
];

/// A table of 132 places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    Jobs(Layer),
    Colours(u8),
    DeadZones,
}

impl Table {
    const ALL: [Self; 5] = [
        Self::Jobs(Layer::Alone),
        Self::Jobs(Layer::WithFn),
        Self::Colours(0),
        Self::Colours(1),
        Self::DeadZones,
    ];

    /// Its command, the arguments that read and write it, how many bytes a place and a page have.
    fn request(self) -> (u8, u8, u8, usize, usize) {
        match self {
            Self::Jobs(Layer::Alone) => (JOBS, READS, 0, 4, 56),
            Self::Jobs(Layer::WithFn) => (JOBS, READS | 2, 2, 4, 56),
            Self::Colours(set) => (COLOURS, READS | set, set, 3, 54),
            Self::DeadZones => (DEAD_ZONES, 0, 1, 2, 58),
        }
    }
}

/// Where the pieces of an [`Image`] are; the tables follow each other.
const LIGHTS_PLACE: u32 = 1;
const TRIGGERS_PLACE: u32 = 2;
const RATE_PLACE: u32 = 3;
const TABLE_PLACE: u32 = 0x10;

/// The only requests Rigsapp sends. Factory reset is command 0x14; the same command as the depths
/// also forgets them all (6) and starts a calibration (8 and 15).
fn allowed(message: &[u8]) -> bool {
    match message[0] {
        WHO | NAME | EFFECTS => message[1..].iter().all(|byte| *byte == 0),
        LIGHTS => message[1] <= 1,
        MUSIC => message[1..] == [&[0, 0, 0, 2], [0; LEN - 5].as_slice()].concat(),
        COLOURS if message[1] == SHOWN_COLOURS => true,
        COLOURS | JOBS | DEAD_ZONES => Table::ALL.iter().any(|table| {
            let (command, read, write, ..) = table.request();
            command == message[0] && [read, write].contains(&message[1])
        }),
        TRIGGERS => match (message[4], message[DATA]) {
            (TRIGGER_LEN, about) => matches!(about, FIXED | RAPID | RAPID_BOTH | TRAVEL_LIMITS | TRIGGER),
            (0 | 1, about) => about == RATE,
            _ => false,
        },
        _ => false,
    }
}

/// How one key acts, in the keyboard's own unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Trigger {
    mode: u8,
    depth: u16,
    press: u16,
    release: u16,
}

impl Trigger {
    const LEN: usize = 7;

    fn to_bytes(self) -> [u8; Self::LEN] {
        let [depth, press, release] = [self.depth, self.press, self.release].map(u16::to_be_bytes);
        [
            self.mode, depth[0], depth[1], press[0], press[1], release[0], release[1],
        ]
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        let number = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
        Self {
            mode: bytes[0],
            depth: number(1),
            press: number(3),
            release: number(5),
        }
    }
}

pub struct SiMagnetic<T> {
    transport: T,
    model: &'static Model,
    keys: Vec<(u8, u8)>,
    firmware: String,
    features: u8,
    /// How many of the keyboard's units make a tenth of a millimetre.
    tenth: u16,
    /// The longest press, in tenths of a millimetre.
    travel: u8,
    effects: Vec<u8>,
    original: Option<Image>,
}

fn message(command: u8, argument: u8, data: &[u8]) -> Vec<u8> {
    let mut message = vec![command, argument, 0, 0, u8::try_from(data.len()).unwrap_or_default()];
    message.extend(data);
    message.resize(LEN, 0);
    message
}

fn trigger_message(len: u8, data: &[u8]) -> Vec<u8> {
    let mut message = message(TRIGGERS, 0, data);
    message[4] = len;
    message
}

/// `None` for a silence: this keyboard has no such thing.
fn answered(answer: Result<Vec<u8>, Error>) -> Result<Option<Vec<u8>>, Error> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(error) if is_silence(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn number_of_effect(effect: u8) -> Option<i32> {
    let known = EFFECT_NUMBERS.iter().find(|(code, _)| *code == effect);
    known.map(|(_, number)| *number)
}

impl<T: Transport + Send> SiMagnetic<T> {
    pub fn connect(transport: T) -> Result<Self, Error> {
        let mut keyboard = Self {
            transport,
            model: &MODELS[0],
            keys: Vec::new(),
            firmware: String::new(),
            features: 0,
            tenth: 10,
            travel: 0,
            effects: Vec::new(),
            original: None,
        };
        let who = keyboard.ask(&message(NAME, 0, &[]), |answer| answer[3] == 0 && answer[4] != 0)?;
        let text: String = who[DATA..]
            .iter()
            .take_while(|byte| **byte != 0)
            .map(|byte| char::from(*byte))
            .collect();
        keyboard.model = MODELS
            .iter()
            .find(|model| text.contains(model.says))
            .ok_or_else(|| refused(format!("this keyboard is not one Rigsapp knows ({text})")))?;
        keyboard.keys = [KEYS, keyboard.model.more].concat();
        keyboard.keys.sort_unstable();
        keyboard.firmware = text
            .rsplit(',')
            .next()
            .unwrap_or_default()
            .trim_start_matches('V')
            .to_owned();

        let features = keyboard.ask(&message(WHO, 0, &[]), |answer| answer[4] == 0x11)?;
        keyboard.features = features[17];
        let limits = keyboard.ask(&trigger_message(TRIGGER_LEN, &[TRAVEL_LIMITS]), |answer| {
            answer[DATA] == TRAVEL_LIMITS
        })?;
        let unit = if limits[7] == 0 { 10 } else { u16::from(limits[7]) };
        let in_a_millimetre = if features[18] & IS_PRECISE == 0 { 100 } else { 1000 };
        keyboard.tenth = (in_a_millimetre / 10 / unit).max(1);
        let travel = u16::from_be_bytes([limits[9], limits[6]]) / keyboard.tenth;
        keyboard.travel = u8::try_from(travel).unwrap_or_default();
        if !(10..=60).contains(&keyboard.travel) {
            return Err(Error::Malformed("the keyboard's travel makes no sense"));
        }

        if let Some(list) = answered(keyboard.ask(&message(EFFECTS, 0, &[]), |answer| answer[4] >= 4))? {
            // The effects, two bytes that end them, the highest speed and brightness.
            let end = (DATA + usize::from(list[4]) - 4).min(LEN);
            keyboard.effects = list[DATA..end].to_vec();
            keyboard.effects.retain(|effect| number_of_effect(*effect).is_some());
        }
        if keyboard.has(HAS_COLOURS) {
            keyboard.effects.push(KEY_BY_KEY);
        }
        Ok(keyboard)
    }

    fn has(&self, feature: u8) -> bool {
        self.features & feature != 0
    }

    fn send(&mut self, message: &[u8]) -> Result<(), Error> {
        if message.len() != LEN || !allowed(message) {
            return Err(refused(format!(
                "request {:02X?} is not one Rigsapp may send",
                &message[..message.len().min(8)]
            )));
        }
        while self.transport.read(Duration::ZERO)?.is_some() {}
        Ok(self.transport.write(&[&[REPORT], message].concat())?)
    }

    /// The next message with this command, before `end`.
    fn hear(&mut self, command: u8, end: Instant) -> Result<Option<Vec<u8>>, Error> {
        while let Some(report) = self.transport.read(end.saturating_duration_since(Instant::now()))? {
            if let [REPORT, body @ ..] = report.as_slice()
                && body.len() >= LEN
                && body[0] == command
            {
                return Ok(Some(body[..LEN].to_vec()));
            }
        }
        Ok(None)
    }

    fn ask(&mut self, message: &[u8], is_answer: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        for _ in 0..TRIES {
            self.send(message)?;
            let end = Instant::now() + PATIENCE;
            while let Some(answer) = self.hear(message[0], end)? {
                if is_answer(&answer) {
                    return Ok(answer);
                }
            }
        }
        Err(silence())
    }

    fn give(&mut self, message: &[u8]) -> Result<(), Error> {
        self.send(message)?;
        self.hear(message[0], Instant::now() + CONFIRM)?;
        Ok(())
    }

    /// Reads a whole table: one request, then its pages come by themselves.
    fn table(&mut self, table: Table) -> Result<Vec<u8>, Error> {
        let (command, read, _, bytes, page_len) = table.request();
        let len = PLACES * bytes;
        for _ in 0..TRIES {
            self.send(&message(command, read, &[]))?;
            let mut pages: Vec<Option<Vec<u8>>> = vec![None; len.div_ceil(page_len)];
            let mut end = Instant::now() + PATIENCE;
            while let Some(answer) = self.hear(command, end)? {
                let page = usize::from(u16::from_be_bytes([answer[2], answer[3]]));
                let expected = page_len.min(len.saturating_sub(page * page_len));
                if answer[1] != read || page >= pages.len() || usize::from(answer[4]) != expected {
                    continue;
                }
                pages[page] = Some(answer[DATA..DATA + expected].to_vec());
                if pages.iter().all(Option::is_some) {
                    return Ok(pages.into_iter().flatten().flatten().collect());
                }
                end = Instant::now() + PATIENCE;
            }
        }
        Err(silence())
    }

    /// Writes a table unless the keyboard already has it, and reads it again.
    fn write_table(&mut self, table: Table, wanted: &[u8]) -> Result<bool, Error> {
        let before = self.table(table)?;
        if before.len() != wanted.len() {
            return Err(refused("this table does not have the right length"));
        }
        if self.told(table, &before) == self.told(table, wanted) {
            return Ok(false);
        }
        let wanted = self.told(table, wanted);
        let (command, _, write, _, page_len) = table.request();
        for (page, data) in (0u8..).zip(wanted.chunks(page_len)) {
            let mut message = message(command, write, data);
            message[3] = page;
            self.give(&message)?;
        }
        let now = self.table(table)?;
        if self.told(table, &now) == wanted {
            Ok(true)
        } else {
            Err(not_kept("the change"))
        }
    }

    /// A table with what its zeros mean: the job each key has when it is new.
    fn told(&self, table: Table, bytes: &[u8]) -> Vec<u8> {
        let mut told = bytes.to_vec();
        if table == Table::Jobs(Layer::Alone) {
            let own = self.keys.iter().map(|(place, usage)| (*place, [0, *usage, 0, 0]));
            for (place, job) in own.chain([(self.model.fn_place, FN)]) {
                let at = 4 * usize::from(place);
                if told[at..at + 4] == [0; 4] {
                    told[at..at + 4].copy_from_slice(&job);
                }
            }
        }
        told
    }

    fn lights_now(&mut self) -> Result<Vec<u8>, Error> {
        let answer = self.ask(&message(LIGHTS, 1, &[]), |answer| {
            answer[4] >= 11 && number_of_effect(answer[DATA]).is_some() || answer[4] == 12
        })?;
        Ok(answer[DATA..DATA + LIGHTS_LEN].to_vec())
    }

    fn write_lights(&mut self, wanted: &[u8]) -> Result<bool, Error> {
        if wanted.len() != LIGHTS_LEN {
            return Err(refused("these lights do not have the right length"));
        }
        if self.lights_now()? == wanted {
            return Ok(false);
        }
        // Its maker's program leaves the music effect before every other one.
        self.give(&message(MUSIC, 0, &[0, 0]))?;
        let mut data = wanted.to_vec();
        data.resize(14, 0);
        self.give(&message(LIGHTS, 0, &data))?;
        // The last byte is not among what the keyboard is known to say.
        if self.lights_now()?[..EVERY_COLOUR] == wanted[..EVERY_COLOUR] {
            Ok(true)
        } else {
            Err(not_kept("the change"))
        }
    }

    fn change_lights(&mut self, change: impl FnOnce(&mut [u8])) -> Result<(), Error> {
        let mut lights = self.lights_now()?;
        change(&mut lights);
        self.write_lights(&lights)?;
        Ok(())
    }

    fn shown_colours(&mut self) -> Result<u8, Error> {
        let answer = self.ask(&message(COLOURS, SHOWN_COLOURS, &[]), |answer| {
            answer[1] <= 1 && answer[4] == 0
        })?;
        Ok(answer[1])
    }

    fn triggers(&mut self) -> Result<Vec<Trigger>, Error> {
        let mut triggers = Vec::with_capacity(self.keys.len());
        for (place, _) in self.keys.clone() {
            let (row, column) = (place / COLUMNS, place % COLUMNS);
            let about = [TRIGGER, row, column];
            let answer = self.ask(&trigger_message(TRIGGER_LEN, &about), |answer| {
                (answer[DATA], answer[15], answer[16]) == (TRIGGER, row, column)
            })?;
            let number = |high: usize, low: usize| u16::from_be_bytes([answer[high], answer[low]]);
            triggers.push(Trigger {
                mode: answer[6],
                depth: number(11, 7),
                press: number(13, 9),
                release: number(14, 10),
            });
        }
        Ok(triggers)
    }

    /// Writes the keys that differ, those that act alike together, and reads them again.
    fn write_triggers(&mut self, wanted: &[Trigger]) -> Result<bool, Error> {
        let before = self.triggers()?;
        if before.len() != wanted.len() {
            return Err(refused("these depths are not for this keyboard"));
        }
        let mut groups: Vec<(Trigger, Vec<u8>)> = Vec::new();
        for ((before, wanted), (place, _)) in before.iter().zip(wanted).zip(&self.keys) {
            if before == wanted {
                continue;
            }
            if !matches!(wanted.mode, FIXED | RAPID | RAPID_BOTH) {
                return Err(refused("a key acts in a way Rigsapp does not know"));
            }
            match groups.iter_mut().find(|(trigger, _)| trigger == wanted) {
                Some((_, places)) => places.push(*place),
                None => groups.push((*wanted, vec![*place])),
            }
        }
        if groups.is_empty() {
            return Ok(false);
        }
        for (trigger, places) in groups {
            let mut data = vec![0; 1 + usize::from(COLUMNS)];
            data[0] = trigger.mode;
            for place in places {
                data[1 + usize::from(place % COLUMNS)] |= 1 << (place / COLUMNS);
            }
            let [depth, press, release] = [trigger.depth, trigger.press, trigger.release].map(u16::to_be_bytes);
            data.extend([depth[1], depth[1], press[1], release[1]]);
            data.extend([depth[0], depth[0], press[0], release[0]]);
            self.give(&trigger_message(TRIGGER_LEN, &data))?;
        }
        if self.triggers()? == wanted {
            Ok(true)
        } else {
            Err(not_kept("the change"))
        }
    }

    fn shown_depths(&mut self) -> Result<Vec<KeyDepth>, Error> {
        let (tenth, travel) = (self.tenth, self.travel);
        let tenths = |units: u16| {
            let rounded = units.saturating_add(tenth / 2) / tenth;
            u8::try_from(rounded).unwrap_or(u8::MAX).clamp(1, travel)
        };
        let triggers = self.triggers()?;
        let shown = self.keys.iter().zip(triggers).map(|((_, usage), trigger)| KeyDepth {
            key: number_of(*usage),
            press: tenths(trigger.depth),
            rapid: if trigger.mode == FIXED {
                0
            } else {
                tenths(trigger.press)
            },
        });
        Ok(shown.collect())
    }

    /// In kilohertz.
    fn rate(&mut self) -> Result<u8, Error> {
        let answer = self.ask(&trigger_message(1, &[RATE]), |answer| {
            answer[DATA] == RATE && answer[6] != 0
        })?;
        Ok(answer[6])
    }

    /// The keyboard starts again with its new rate.
    fn write_rate(&mut self, wanted: u8) -> Result<bool, Error> {
        if !matches!(wanted, 1 | 2 | 4 | 8) {
            return Err(refused("the keyboard does not have this rate"));
        }
        if self.rate()? == wanted {
            return Ok(false);
        }
        self.give(&trigger_message(0, &[RATE, 1, wanted]))?;
        Ok(true)
    }

    fn options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        if self.has(HAS_RATE)
            && let Some(rate) = match self.rate() {
                Err(error) if is_silence(&error) => None,
                rate => Some(rate?),
            }
        {
            options.push(DeviceOption::choice(
                REPORT_RATE,
                [1000, 2000, 4000, 8000],
                i32::from(rate) * 1000,
            ));
        }
        if self.has(HAS_DEAD_ZONES) {
            let table = self.table(Table::DeadZones)?;
            let at = 2 * usize::from(self.keys[0].0);
            for (id, value) in [(TOP_DEAD_ZONE, table[at]), (BOTTOM_DEAD_ZONE, table[at + 1])] {
                let value = i32::from(value).min(DEAD_ZONE_MAX);
                options.push(DeviceOption::range(id, (0, DEAD_ZONE_MAX, 1), value));
            }
        }
        let lights = self.lights_now()?;
        let effect = lights[EFFECT];
        if let Some(number) = number_of_effect(effect) {
            let numbers: Vec<i32> = self
                .effects
                .iter()
                .filter_map(|effect| number_of_effect(*effect))
                .collect();
            if numbers.contains(&number) {
                options.push(DeviceOption::choice(LIGHT_EFFECT, numbers, number));
            }
            let level = |value: u8, max: u8| i32::from(value.min(max));
            options.push(DeviceOption::range(
                BRIGHTNESS,
                (0, i32::from(BRIGHTEST), 1),
                level(lights[BRIGHT], BRIGHTEST),
            ));
            if !matches!(effect, STEADY | KEY_BY_KEY | 12) {
                options.push(DeviceOption::range(
                    LIGHT_SPEED,
                    (0, i32::from(FASTEST), 1),
                    level(lights[SPEED], FASTEST),
                ));
            }
            if !matches!(effect, STEADY | KEY_BY_KEY) {
                options.push(DeviceOption::switch(RAINBOW_LIGHT, lights[EVERY_COLOUR] != 0));
            }
        }
        Ok(options)
    }

    fn light(&mut self) -> Result<Option<Light>, Error> {
        let lights = self.lights_now()?;
        let colour = Rgb::new(lights[COLOUR], lights[COLOUR + 1], lights[COLOUR + 2]);
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        let one_colour = lights[EVERY_COLOUR] == 0;
        Ok(match lights[EFFECT] {
            _ if lights[BRIGHT] == 0 => Some(Light::Off),
            KEY_BY_KEY => {
                let shown = self.shown_colours()?;
                let table = self.table(Table::Colours(shown))?;
                let colours = self.keys.iter().map(|(place, usage)| {
                    let at = 3 * usize::from(*place);
                    (number_of(*usage), Rgb::new(table[at], table[at + 1], table[at + 2]))
                });
                let (everywhere, keys) = mostly(colours.collect());
                Some(Light::Colours { everywhere, keys })
            }
            WAVE => Some(Light::Wave {
                period_ms,
                brightness,
                direction: Direction::Right,
            }),
            STEADY => Some(Light::Colours {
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

    fn lights(&self) -> Lights {
        let has = |effect: u8| self.effects.contains(&effect);
        let kinds: Vec<LightKind> = [
            (true, LightKind::Off),
            (has(STEADY) || has(KEY_BY_KEY), LightKind::Colours),
            (has(BREATHING), LightKind::Breathing),
            (has(WAVE), LightKind::Wave),
            (has(RIPPLES), LightKind::Ripple),
            (has(REACTIVE), LightKind::Reactive),
            (has(STARS), LightKind::Starlight),
        ]
        .into_iter()
        .filter_map(|(has, kind)| has.then_some(kind))
        .collect();
        let keys = if has(KEY_BY_KEY) { self.keys.as_slice() } else { &[] };
        Lights::of_kinds(&kinds, keys.iter().map(|(_, usage)| number_of(*usage)).collect())
    }

    /// What was at this place before Rigsapp.
    fn before(&self, place: u32) -> Option<&[u8]> {
        let pieces = &self.original.as_ref()?.pieces;
        let piece = pieces.iter().find(|(at, _)| *at == place);
        piece.map(|(_, bytes)| bytes.as_slice())
    }

    /// The jobs the keys had before Rigsapp; `None`: not known, for the keys with Fn.
    fn own_jobs(&self, layer: Layer) -> Option<Vec<u8>> {
        let table = Table::Jobs(layer);
        match self.before(table_place(table)) {
            Some(before) if before.len() == 4 * PLACES => Some(self.told(table, before)),
            _ if layer == Layer::Alone => Some(self.told(table, &[0; 4 * PLACES])),
            _ => None,
        }
    }

    fn jobs(&mut self) -> Result<Vec<KeyJob>, Error> {
        let mut jobs = Vec::new();
        for layer in [Layer::Alone, Layer::WithFn] {
            let table = self.table(Table::Jobs(layer))?;
            let table = self.told(Table::Jobs(layer), &table);
            let own = self.own_jobs(layer);
            for (place, usage) in &self.keys {
                let at = 4 * usize::from(*place);
                let now = &table[at..at + 4];
                let job = match &own {
                    Some(own) if own[at..at + 4] != *now => match *now {
                        [0, usage, 0, 0] if usage != 0 => Job::Other(Remap::Key { usage, modifiers: 0 }),
                        _ => Job::Unknown,
                    },
                    // The same, or a key with Fn that Rigsapp never changed.
                    _ => Job::Own,
                };
                jobs.push(KeyJob {
                    layer,
                    key: number_of(*usage),
                    job,
                });
            }
        }
        Ok(jobs)
    }
}

fn table_place(table: Table) -> u32 {
    let at = Table::ALL.iter().position(|known| *known == table);
    TABLE_PLACE + u32::try_from(at.unwrap_or_default()).unwrap_or_default()
}

/// What a key can be given: another key. How the keyboard writes the rest is not known.
fn encode(job: Remap) -> Option<[u8; 4]> {
    match job {
        Remap::Key { usage: 0, modifiers } if modifiers.is_power_of_two() => {
            Some([0, 0xE0 + u8::try_from(modifiers.ilog2()).ok()?, 0, 0])
        }
        // A modifier alone may come with its own bit.
        Remap::Key { usage, modifiers }
            if usage != 0
                && (modifiers == 0 || usage >= 0xE0 && 1u8.checked_shl(u32::from(usage) - 0xE0) == Some(modifiers)) =>
        {
            Some([0, usage, 0, 0])
        }
        _ => None,
    }
}

impl<T: Transport + Send> KeptKeyboard for SiMagnetic<T> {
    fn maker(&self) -> &'static str {
        super::aula::MAKER
    }

    fn name(&self) -> &'static str {
        self.model.name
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

    fn read(&mut self) -> Result<Shown, Error> {
        Ok(Shown {
            options: self.options()?,
            depths: self.shown_depths()?,
            travel: self.travel,
            lights: Some(self.lights()),
            light: self.light()?,
            jobs: self.jobs()?,
            trouble: None,
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let number = accepted(&self.options()?, id, value)?;
        let small = u8::try_from(number).unwrap_or_default();
        match id {
            REPORT_RATE => self
                .write_rate(u8::try_from(number / 1000).unwrap_or_default())
                .map(drop),
            TOP_DEAD_ZONE | BOTTOM_DEAD_ZONE => {
                let mut table = self.table(Table::DeadZones)?;
                for (place, _) in &self.keys {
                    table[2 * usize::from(*place) + usize::from(id == BOTTOM_DEAD_ZONE)] = small;
                }
                self.write_table(Table::DeadZones, &table).map(drop)
            }
            LIGHT_EFFECT => {
                let effect = EFFECT_NUMBERS.iter().find(|(_, known)| *known == number);
                let effect = effect
                    .ok_or_else(|| refused("the keyboard does not have this effect"))?
                    .0;
                self.change_lights(|lights| lights[EFFECT] = effect)
            }
            BRIGHTNESS => self.change_lights(|lights| lights[BRIGHT] = small),
            LIGHT_SPEED => self.change_lights(|lights| lights[SPEED] = small),
            RAINBOW_LIGHT => self.change_lights(|lights| lights[EVERY_COLOUR] = small),
            _ => Err(refused(format!("this keyboard has no setting \"{id}\""))),
        }
    }

    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        let Some(wanted) = wanted else {
            // As they were before Rigsapp.
            if let Some(before) = self.before(TRIGGERS_PLACE).map(<[u8]>::to_vec) {
                let before: Vec<Trigger> = before.chunks_exact(Trigger::LEN).map(Trigger::from_bytes).collect();
                self.write_triggers(&before)?;
            }
            return Ok(());
        };
        let now = self.shown_depths()?;
        let after = merged(&now, wanted, self.travel, 1)?;
        let mut triggers = self.triggers()?;
        for ((before, after), trigger) in now.iter().zip(&after).zip(&mut triggers) {
            if before.press != after.press {
                trigger.depth = u16::from(after.press) * self.tenth;
            }
            if before.rapid != after.rapid {
                trigger.mode = if after.rapid == 0 { FIXED } else { RAPID };
                if after.rapid != 0 {
                    trigger.press = u16::from(after.rapid) * self.tenth;
                    trigger.release = trigger.press;
                }
            }
        }
        self.write_triggers(&triggers)?;
        Ok(())
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        let cannot = || refused("the keyboard cannot show this light");
        if !self.lights().accepts(light) {
            return Err(cannot());
        }
        let (effect, colour) = match light {
            Light::Off => return self.change_lights(|lights| lights[BRIGHT] = 0),
            Light::Colours { everywhere, keys } if keys.is_empty() && self.effects.contains(&STEADY) => {
                (STEADY, Some(*everywhere))
            }
            Light::Colours { everywhere, keys } => {
                let table = Table::Colours(self.shown_colours()?);
                let mut colours = self.table(table)?;
                for (place, usage) in &self.keys {
                    let own = keys.iter().rev().find(|(key, _)| *key == number_of(*usage));
                    let colour = own.map_or(*everywhere, |(_, colour)| *colour);
                    let at = 3 * usize::from(*place);
                    colours[at..at + 3].copy_from_slice(&colour.to_bytes());
                }
                self.write_table(table, &colours)?;
                (KEY_BY_KEY, None)
            }
            Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
            Light::Wave { .. } => (WAVE, None),
            Light::Ripple { colour } => (RIPPLES, Some(*colour)),
            Light::Reactive { colour } => (REACTIVE, Some(*colour)),
            Light::Starlight { colour } => (STARS, Some(*colour)),
            Light::Cycle { .. } | Light::Painted { .. } => return Err(cannot()),
        };
        self.change_lights(|lights| {
            lights[EFFECT] = effect;
            if let Some(colour) = colour {
                lights[EVERY_COLOUR] = 0;
                lights[COLOUR..COLOUR + 3].copy_from_slice(&colour.to_bytes());
            }
            if lights[BRIGHT] == 0 {
                lights[BRIGHT] = BRIGHTEST;
            }
        })
    }

    fn remap(&mut self, layer: Layer, key: u8, to: Option<Remap>) -> Result<(), Error> {
        let place = self.keys.iter().find(|(_, usage)| number_of(*usage) == key);
        let (place, _) = *place.ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?;
        let at = 4 * usize::from(place);
        let wanted: Vec<u8> = match to {
            Some(to) => encode(to)
                .ok_or_else(|| refused("this keyboard cannot do that with a key"))?
                .to_vec(),
            None => match self.own_jobs(layer) {
                Some(own) => own[at..at + 4].to_vec(),
                None => return Ok(()),
            },
        };
        let mut jobs = self.table(Table::Jobs(layer))?;
        jobs[at..at + 4].copy_from_slice(&wanted);
        self.write_table(Table::Jobs(layer), &jobs)?;
        Ok(())
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = vec![(LIGHTS_PLACE, self.lights_now()?)];
        let triggers = self.triggers()?;
        pieces.push((
            TRIGGERS_PLACE,
            triggers.into_iter().flat_map(Trigger::to_bytes).collect(),
        ));
        if self.has(HAS_RATE) {
            pieces.push((RATE_PLACE, vec![self.rate()?]));
        }
        for table in Table::ALL {
            let has = match table {
                Table::Jobs(_) => true,
                Table::Colours(_) => self.has(HAS_COLOURS),
                Table::DeadZones => self.has(HAS_DEAD_ZONES),
            };
            if has {
                pieces.push((table_place(table), self.table(table)?));
            }
        }
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let piece = |place: u32| image.pieces.iter().find(|(at, _)| *at == place).map(|(_, bytes)| bytes);
        let known = |place: u32| {
            [LIGHTS_PLACE, TRIGGERS_PLACE, RATE_PLACE].contains(&place)
                || Table::ALL.iter().any(|table| table_place(*table) == place)
        };
        let triggers = piece(TRIGGERS_PLACE);
        if !image.pieces.iter().all(|(place, _)| known(*place))
            || triggers.is_some_and(|bytes| bytes.len() != Trigger::LEN * self.keys.len())
        {
            return Err(refused("this backup is not from this model"));
        }
        let mut changed = 0;
        // Writing a set of colours shows it: the one in use goes last.
        let shown = match self.has(HAS_COLOURS) {
            true => self.shown_colours()?,
            false => 0,
        };
        let mut tables = Table::ALL;
        tables.sort_by_key(|table| *table == Table::Colours(shown));
        for table in tables {
            if let Some(bytes) = piece(table_place(table)) {
                changed += usize::from(self.write_table(table, bytes)?);
            }
        }
        if let Some(bytes) = triggers {
            let triggers: Vec<Trigger> = bytes.chunks_exact(Trigger::LEN).map(Trigger::from_bytes).collect();
            changed += usize::from(self.write_triggers(&triggers)?);
        }
        if let Some(bytes) = piece(LIGHTS_PLACE) {
            changed += usize::from(self.write_lights(bytes)?);
        }
        // Last: the keyboard starts again.
        if let Some([rate]) = piece(RATE_PLACE).map(Vec::as_slice) {
            changed += usize::from(self.write_rate(*rate)?);
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    struct Fake {
        text: &'static str,
        tables: Vec<Vec<u8>>,
        triggers: Vec<Trigger>,
        lights: Vec<u8>,
        rate: u8,
        shown: u8,
        writes: usize,
    }

    fn reply(state: &mut Fake, report: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!((report[0], report.len()), (REPORT, 1 + LEN));
        let asked = &report[1..];
        assert!(allowed(asked));
        let answer = |argument: u8, page: u8, data: &[u8]| {
            let mut told = message(asked[0], argument, data);
            told[3] = page;
            [&[REPORT], told.as_slice()].concat()
        };
        let data = &asked[DATA..];
        let table = Table::ALL.iter().position(|table| {
            let (command, read, write, ..) = table.request();
            command == asked[0] && [read, write].contains(&asked[1])
        });
        if let Some(at) = table {
            let (_, read, _, _, page_len) = Table::ALL[at].request();
            if asked[1] == read {
                let pages = state.tables[at].chunks(page_len);
                return (0..).zip(pages).map(|(page, data)| answer(read, page, data)).collect();
            }
            let start = usize::from(asked[3]) * page_len;
            let len = usize::from(asked[4]);
            state.tables[at][start..start + len].copy_from_slice(&data[..len]);
            if let Table::Colours(set) = Table::ALL[at] {
                state.shown = set;
            }
            state.writes += 1;
            return vec![answer(asked[1], asked[3], &[])];
        }
        vec![match (asked[0], asked[1]) {
            (NAME, _) => answer(0, 0, &[state.text.as_bytes(), &[0; 12]].concat()),
            (WHO, _) => {
                let mut told = vec![0; 17];
                told[12] = 0x7F;
                answer(0, 0, &told)
            }
            (EFFECTS, _) => answer(0, 0, &[2, 1, 3, 9, 4, 0, 14, 15, 6, 7, 11, 12, 16, 8, 0xA5, 0x5A, 4, 4]),
            (LIGHTS, 1) => answer(0, 0, &[state.lights.as_slice(), &[0]].concat()),
            (LIGHTS, _) => {
                assert_eq!(asked[4], 14);
                state.lights = data[..LIGHTS_LEN].to_vec();
                state.writes += 1;
                answer(0, 0, &[])
            }
            (COLOURS, _) => answer(state.shown, 0, &[]),
            (MUSIC, _) => answer(0, 0, &[]),
            (TRIGGERS, _) => match (data[0], asked[4]) {
                (TRAVEL_LIMITS, _) => answer(0, 0, &[TRAVEL_LIMITS, 0x54, 1, 1, 1, 8]),
                (TRIGGER, _) => {
                    let one = state.triggers[usize::from(data[1] * COLUMNS + data[2])];
                    let [depth, press, release] = [one.depth, one.press, one.release].map(u16::to_be_bytes);
                    answer(
                        0,
                        0,
                        &[
                            TRIGGER, one.mode, depth[1], depth[1], press[1], release[1], depth[0], depth[0], press[0],
                            release[0], data[1], data[2],
                        ],
                    )
                }
                (RATE, 1) => answer(0, 0, &[RATE, state.rate]),
                (RATE, _) => {
                    state.rate = data[2];
                    state.writes += 1;
                    return Vec::new();
                }
                (mode, _) => {
                    for (place, trigger) in state.triggers.iter_mut().enumerate() {
                        let (row, column) = (place / usize::from(COLUMNS), place % usize::from(COLUMNS));
                        if data[1 + column] >> row & 1 == 1 {
                            *trigger = Trigger {
                                mode,
                                depth: u16::from_be_bytes([data[27], data[23]]),
                                press: u16::from_be_bytes([data[29], data[25]]),
                                release: u16::from_be_bytes([data[30], data[26]]),
                            };
                        }
                    }
                    state.writes += 1;
                    answer(0, 0, &[])
                }
            },
            _ => panic!("{asked:02X?}"),
        }]
    }

    fn keyboard(text: &'static str) -> (SiMagnetic<Answering<Fake>>, Answering<Fake>) {
        let one = Trigger {
            mode: FIXED,
            depth: 170,
            press: 1,
            release: 1,
        };
        let state = Fake {
            text,
            tables: Table::ALL
                .iter()
                .map(|table| vec![if *table == Table::DeadZones { 2 } else { 0 }; PLACES * table.request().3])
                .collect(),
            triggers: vec![one; PLACES],
            lights: vec![KEY_BY_KEY, 4, 4, 255, 255, 255, 0, 0, 0, 0, 0],
            rate: 8,
            shown: 0,
            writes: 0,
        };
        let device = Answering::with_many(state, reply);
        (SiMagnetic::connect(device.clone()).unwrap(), device)
    }

    const WIN60: &str = "W669,34,KB,SI,SI2825KZHEARGB,V3.17.07";
    const WIN68: &str = "W669,34,KB,SI,SI2828HEARGB,V3.17.07";

    fn value(shown: &Shown, id: &str) -> Option<i32> {
        shown.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn what_forgets_or_calibrates_is_never_sent() {
        for about in (0..=u8::MAX).filter(|about| ![0, 4, 5, 12, 13].contains(about)) {
            assert!(!allowed(&trigger_message(TRIGGER_LEN, &[about])), "{about}");
        }
        assert!(!allowed(&message(0x14, 0, &[1])));
        for command in [0x08, 0x0E, 0x14, 0x19, 0x22, 0x24, 0x25] {
            assert!((0..=u8::MAX).all(|argument| !allowed(&message(command, argument, &[]))));
        }
        assert!(!allowed(&message(MUSIC, 0, &[1, 1])));
    }

    #[test]
    fn each_model_has_its_keys_and_another_is_refused() {
        for (text, name, keys) in [(WIN60, "WIN60 HE", 60), (WIN68, "WIN68 HE", 67)] {
            let (mut keyboard, _device) = keyboard(text);
            assert_eq!((keyboard.name(), keyboard.firmware()), (name, Some("3.17.07")));
            let shown = keyboard.read().unwrap();
            assert_eq!(
                (shown.depths.len(), shown.jobs.len(), shown.travel),
                (keys, 2 * keys, 34)
            );
            assert!(shown.jobs.iter().all(|job| job.job == Job::Own));
            assert!(shown.depths.iter().all(|depth| (depth.press, depth.rapid) == (17, 0)));
        }
        let other = Answering::with_many((), |(), report| {
            let mut told = message(NAME, 0, b"W669,34,KB,SI,KP-TE153,V1");
            told.insert(0, report[0]);
            vec![told]
        });
        assert!(SiMagnetic::connect(other).is_err());
    }

    #[test]
    fn settings_are_kept() {
        let (mut keyboard, device) = keyboard(WIN60);
        for (id, before, after) in [
            (TOP_DEAD_ZONE, 2, 10),
            (BOTTOM_DEAD_ZONE, 2, 25),
            (LIGHT_EFFECT, 199, 102),
            (BRIGHTNESS, 4, 2),
            (LIGHT_SPEED, 4, 1),
            (RAINBOW_LIGHT, 0, 1),
            (REPORT_RATE, 8000, 4000),
        ] {
            assert_eq!(value(&keyboard.read().unwrap(), id), Some(before), "{id}");
            keyboard.set_option(id, after.into()).unwrap();
            assert_eq!(value(&keyboard.read().unwrap(), id), Some(after), "{id}");
        }
        let zones = device.state().tables[4].clone();
        assert_eq!((&zones[44..46], &zones[..2]), (&[10, 25][..], &[2, 2][..]));
    }

    #[test]
    fn a_depth_is_sent_as_the_documentation_shows() {
        let (mut keyboard, device) = keyboard(WIN60);
        let all: Vec<KeyDepth> = keyboard.read().unwrap().depths;
        let deeper: Vec<KeyDepth> = all
            .iter()
            .map(|depth| KeyDepth {
                press: 30,
                rapid: 3,
                ..*depth
            })
            .collect();
        keyboard.set_depths(Some(&deeper)).unwrap();
        assert_eq!(device.state().writes, 1, "one message for all the keys");
        assert_eq!(keyboard.read().unwrap().depths, deeper);
        let one = device.state().triggers[22];
        assert_eq!((one.mode, one.depth, one.press, one.release), (RAPID, 300, 30, 30));
        assert_eq!(device.state().triggers[0].depth, 170, "not a key");
    }

    #[test]
    fn everything_goes_back_as_it_was() {
        let (mut keyboard, device) = keyboard(WIN68);
        let original = keyboard.read_image().unwrap();
        keyboard.remember(original.clone());
        let w = number_of(0x1A);
        let depth = KeyDepth {
            key: w,
            press: 8,
            rapid: 2,
        };
        keyboard.set_depths(Some(&[depth])).unwrap();
        assert!(keyboard.read().unwrap().depths.contains(&depth));

        let light = Light::Colours {
            everywhere: Rgb::new(1, 2, 3),
            keys: vec![(w, Rgb::new(255, 0, 0))],
        };
        keyboard.set_light(&light).unwrap();
        assert_eq!(keyboard.read().unwrap().light, Some(light));
        keyboard.set_light(&Light::Off).unwrap();
        assert_eq!(keyboard.read().unwrap().light, Some(Light::Off));

        let escape = Remap::Key {
            usage: 0x29,
            modifiers: 0,
        };
        for layer in [Layer::Alone, Layer::WithFn] {
            keyboard.remap(layer, w, Some(escape)).unwrap();
        }
        let changed = |shown: &Shown| shown.jobs.iter().filter(|job| job.job != Job::Own).count();
        assert_eq!(changed(&keyboard.read().unwrap()), 2);
        let jobs = device.state().tables[0].clone();
        assert_eq!(jobs[4 * 46..4 * 46 + 4], [0, 0x29, 0, 0]);
        assert_eq!(
            jobs[4 * 45..4 * 45 + 4],
            [0, 0x14, 0, 0],
            "the other keys keep their job"
        );
        assert_eq!(jobs[4 * 121..4 * 121 + 4], FN, "and Fn too");
        assert!(keyboard.remap(Layer::Alone, w, Some(Remap::Nothing)).is_err());

        assert_eq!(keyboard.put_back(&original).unwrap(), 5);
        let shown = keyboard.read().unwrap();
        assert_eq!(changed(&shown), 0);
        assert_eq!(keyboard.put_back(&original).unwrap(), 0);
    }
}
