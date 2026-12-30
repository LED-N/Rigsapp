//! AULA's magnetic MINI60HE MAX, by its cable or by its receiver.
//!
//! Everything is in a few blocks, read and written a piece at a time: `[AA, command, length,
//! address (2), 0, last piece, 0, data…]`, answered by `[55, …]` with the same command and
//! address. The two ways differ by the length of their reports and by the pauses the receiver
//! needs. What starts with `FA` comes unasked.
//!
//! Left out: its "stability" and "turbo" modes (what they do is not written down), calibration,
//! the second colour of the effects, macros and four-step keys.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, Shown, accepted, merged, mostly, not_kept, refused};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

/// The vendor is a maker of chips, shared with other keyboards.
pub const VENDOR: u16 = 0x0C45;
const CABLE: (u16, (u16, u16)) = (0x80A1, (0xFF68, 0x61));
const RECEIVER: (u16, (u16, u16)) = (0xFEFC, (0xFF80, 1));
const NAME: &str = "MINI60HE MAX";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Way {
    Cable,
    Receiver,
}

pub fn way(product_id: u16, page: (u16, u16)) -> Option<Way> {
    match (product_id, page) {
        CABLE => Some(Way::Cable),
        RECEIVER => Some(Way::Receiver),
        _ => None,
    }
}

const HEAD: usize = 8;
const ASKS: u8 = 0xAA;
const ANSWERS: u8 = 0x55;
const TRIES: usize = 3;
const PATIENCE: Duration = Duration::from_millis(1200);

/// The pauses; none in the tests.
#[derive(Debug, Clone, Copy, Default)]
struct Pace {
    piece: Duration,
    block: Duration,
    /// After the colours of the keys, which take longer to be kept.
    colours: Duration,
}

impl Way {
    /// The length of a report, without its number.
    fn len(self) -> usize {
        match self {
            Self::Cable => 64,
            Self::Receiver => 32,
        }
    }

    fn pace(self) -> Pace {
        let [piece, block, colours] = match self {
            Self::Cable => [0, 20, 20],
            Self::Receiver => [25, 180, 300],
        }
        .map(Duration::from_millis);
        Pace { piece, block, colours }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Info,
    Game,
    Jobs(Layer),
    Lights,
    Colours,
    Magnetic,
}

impl Block {
    /// Those Rigsapp writes, each with its place in an [`Image`].
    const KEPT: [(Self, u32); 6] = [
        (Self::Game, 1),
        (Self::Jobs(Layer::Alone), 2),
        (Self::Jobs(Layer::WithFn), 3),
        (Self::Magnetic, 4),
        (Self::Colours, 5),
        (Self::Lights, 6),
    ];

    /// The commands that read and write it, and its length.
    fn request(self) -> (u8, Option<u8>, usize) {
        match self {
            Self::Info => (0x10, None, 56),
            Self::Game => (0x11, Some(0x21), 56),
            Self::Jobs(Layer::Alone) => (0x12, Some(0x22), 4 * SLOTS),
            Self::Lights => (0x13, Some(0x23), 16),
            Self::Colours => (0x14, Some(0x24), 4 * SLOTS),
            Self::Jobs(Layer::WithFn) => (0x16, Some(0x26), 4 * SLOTS),
            Self::Magnetic => (0x17, Some(0x27), TRIGGER * SLOTS),
        }
    }
}

const SLOTS: usize = 128;
const TRIGGER: usize = 8;

/// In [`Block::Game`]: the bytes Rigsapp knows, the only ones it changes.
const LOCKS: usize = 1;
const SLEEP_MIN: usize = 3;
const RATE: usize = 5;
const MAC: usize = 6;
const TOP: usize = 8;
const BOTTOM: usize = 9;
const EVERY: usize = 17;
const GAME_BYTES: [usize; 7] = [LOCKS, SLEEP_MIN, RATE, MAC, TOP, BOTTOM, EVERY];
const RATES: [i32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];
const SLEEPS_S: [i32; 7] = [0, 60, 120, 300, 600, 900, 1800];
const DEAD_ZONE_MAX: i32 = 100;

/// In [`Block::Lights`].
const EFFECT: usize = 0;
const COLOUR: usize = 1;
const EVERY_COLOUR: usize = 8;
const BRIGHT: usize = 9;
const SPEED: usize = 10;
const WAY: usize = 11;
const HIGHEST: u8 = 5;

const DARK: u8 = 0;
const STEADY: u8 = 1;
const BREATHING: u8 = 2;
const WAVE: u8 = 3;
const CYCLE: u8 = 4;
const RIPPLES: u8 = 5;
const REACTIVE: u8 = 6;
const STARS: u8 = 8;
const KEY_BY_KEY: u8 = 20;
/// Rigsapp's number of each effect, in order: those of AULA's other keyboards when they have it.
const EFFECT_NUMBERS: [i32; 21] = [
    100, 101, 102, 103, 130, 107, 112, 131, 108, 132, 122, 133, 134, 135, 136, 137, 138, 110, 139, 124, 199,
];
/// The effects that go somewhere.
const MOVING: [u8; 5] = [WAVE, 11, 12, 13, 16];

/// In a key's eight bytes of [`Block::Magnetic`]: the kind of switch, two switches, then the
/// depth, the press and the release in hundredths of a millimetre.
const THROUGH: u8 = 1;
/// The longest press, in tenths of a millimetre, and the longest Rapid Trigger.
const TRAVEL: u8 = 38;
const RAPID_MAX: u8 = 20;

const JOB_MOUSE: u8 = 1;
const JOB_KEY: u8 = 2;
const JOB_MEDIA: u8 = 3;
const JOB_PAIR: u8 = 0x0B;

const REPORT_RATE: &str = "report-rate";
const AUTO_SLEEP: &str = "auto-sleep";
const EVERY_KEY: &str = "every-key";
const MAC_KEYS: &str = "mac-keys";
const TOP_DEAD_ZONE: &str = "top-dead-zone";
const BOTTOM_DEAD_ZONE: &str = "bottom-dead-zone";
const RAPID_THROUGH: &str = "rapid-through";
const LIGHT_EFFECT: &str = "light-effect";
const LIGHT_SPEED: &str = "light-speed";
const LIGHT_DIRECTION: &str = "light-direction";
const RAINBOW_LIGHT: &str = "rainbow-light";
const LOCK_IDS: [(&str, u8); 3] = [("disable-windows", 1), ("disable-alt-tab", 2), ("disable-alt-f4", 4)];

/// Two keys that answer each other: A and D, W and S.
const PAIRS: [(&str, u8, u8); 2] = [("opposite-left-right", 0x04, 0x07), ("opposite-up-down", 0x1A, 0x16)];
/// Rigsapp's choices for them (the last one pressed, the first of the two, the second, neither),
/// as the keyboard numbers them.
const PAIR_MODES: [(i32, u8); 4] = [(1, 3), (2, 1), (3, 2), (4, 4)];

/// Where each key is, and its HID usage. Fn (85) is not one of them.
#[rustfmt::skip]
const KEYS: [(u8, u8); 60] = [
    (0, 0x29), (17, 0x1E), (18, 0x1F), (19, 0x20), (20, 0x21), (21, 0x22), (22, 0x23), (23, 0x24),
    (24, 0x25), (25, 0x26), (26, 0x27), (27, 0x2D), (28, 0x2E), (92, 0x2A),
    (32, 0x2B), (33, 0x14), (34, 0x1A), (35, 0x08), (36, 0x15), (37, 0x17), (38, 0x1C), (39, 0x18),
    (40, 0x0C), (41, 0x12), (42, 0x13), (43, 0x2F), (44, 0x30), (76, 0x31),
    (48, 0x39), (49, 0x04), (50, 0x16), (51, 0x07), (52, 0x09), (53, 0x0A), (54, 0x0B), (55, 0x0D),
    (56, 0x0E), (57, 0x0F), (58, 0x33), (59, 0x34), (60, 0x28),
    (64, 0xE1), (65, 0x1D), (66, 0x1B), (67, 0x06), (68, 0x19), (69, 0x05), (70, 0x11), (71, 0x10),
    (72, 0x36), (73, 0x37), (74, 0x38), (75, 0xE5),
    (80, 0xE0), (81, 0xE3), (82, 0xE2), (83, 0x2C), (84, 0xE6), (86, 0x65), (87, 0xE4),
];

/// The only requests Rigsapp sends. Factory reset is `0F`, calibration `64` to `6A`, firmware `80`
/// to `86`.
fn allowed(message: &[u8]) -> bool {
    let len = usize::from(message[2]);
    let end = usize::from(u16::from_le_bytes([message[3], message[4]])) + len;
    let whole = message[0] == ASKS && message[5] == 0 && message[6] <= 1 && message[7] == 0;
    let about = |(block, _): &(Block, u32)| {
        let (read, write, size) = block.request();
        let asks = message[1] == read && message[HEAD..].iter().all(|byte| *byte == 0);
        (asks || Some(message[1]) == write) && end <= size
    };
    whole && (1..=message.len() - HEAD).contains(&len) && [(Block::Info, 0)].iter().chain(&Block::KEPT).any(about)
}

fn slot_of(usage: u8) -> usize {
    let key = KEYS.iter().find(|(_, known)| *known == usage);
    usize::from(key.map_or(0, |(slot, _)| *slot))
}

fn job_at(jobs: &[u8], slot: usize) -> [u8; 4] {
    [0, 1, 2, 3].map(|at| jobs[4 * slot + at])
}

fn set_job(jobs: &mut [u8], slot: usize, job: [u8; 4]) {
    jobs[4 * slot..4 * slot + 4].copy_from_slice(&job);
}

fn encode(job: Remap) -> Option<[u8; 4]> {
    match job {
        Remap::Nothing => Some([JOB_KEY, 0, 0, 0]),
        Remap::Key { usage: 0, modifiers: 0 } => None,
        Remap::Key { usage, modifiers } => Some([JOB_KEY, modifiers, usage, 0]),
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            Some([JOB_MEDIA, low, high, 0])
        }
        Remap::Mouse(button @ 1..=5) => Some([JOB_MOUSE, 0, 1 << (button - 1), 0]),
        _ => None,
    }
}

/// `None`: something else.
fn decode(job: [u8; 4]) -> Option<Remap> {
    match job {
        [JOB_KEY, 0, 0, 0] => Some(Remap::Nothing),
        [JOB_KEY, modifiers, usage, 0] => Some(Remap::Key { usage, modifiers }),
        [JOB_MEDIA, low, high, 0] => Some(Remap::Media(u16::from_le_bytes([low, high]))),
        [JOB_MOUSE, 0, button @ (1 | 2 | 4 | 8 | 16), 0] => u8::try_from(button.ilog2() + 1).ok().map(Remap::Mouse),
        _ => None,
    }
}

/// A key's depth, press and release.
fn trigger(magnetic: &[u8], slot: usize) -> [u16; 3] {
    [2, 4, 6].map(|at| u16::from_le_bytes([magnetic[TRIGGER * slot + at], magnetic[TRIGGER * slot + at + 1]]))
}

fn shown_depths(magnetic: &[u8]) -> Vec<KeyDepth> {
    let tenths = |hundredths: u16, max: u8| {
        let rounded = hundredths.saturating_add(5) / 10;
        u8::try_from(rounded).unwrap_or(u8::MAX).clamp(1, max)
    };
    // A place with no kind of switch has no key.
    let keys = KEYS
        .iter()
        .filter(|(slot, _)| magnetic[TRIGGER * usize::from(*slot)] != 0);
    let depths = keys.map(|(slot, usage)| {
        let [depth, press, _] = trigger(magnetic, usize::from(*slot));
        KeyDepth {
            key: number_of(*usage),
            press: tenths(depth, TRAVEL),
            rapid: if press == 0 { 0 } else { tenths(press, RAPID_MAX) },
        }
    });
    depths.collect()
}

/// Whether the keys with a Rapid Trigger have it over their whole travel; `None`: none has one.
fn is_through(magnetic: &[u8]) -> Option<bool> {
    let mut rapid = KEYS
        .iter()
        .map(|(slot, _)| usize::from(*slot))
        .filter(|slot| trigger(magnetic, *slot)[1] != 0)
        .peekable();
    rapid.peek()?;
    Some(rapid.all(|slot| magnetic[TRIGGER * slot + 1] & THROUGH != 0))
}

/// How two opposite keys answer each other, in Rigsapp's numbers.
fn pair_choice(jobs: &[u8], one: u8, other: u8) -> i32 {
    let job = job_at(jobs, slot_of(one));
    let is_whole = job_at(jobs, slot_of(other)) == job;
    let choice = |mode: u8| PAIR_MODES.iter().find(|(_, known)| *known == mode).map(|(id, _)| *id);
    match job {
        [JOB_PAIR, mode, first, second] if is_whole && (first, second) == (one, other) => choice(mode),
        [JOB_PAIR, mode, first, second] if is_whole && (first, second) == (other, one) => {
            choice(mode).map(|choice| match choice {
                2 => 3,
                3 => 2,
                same => same,
            })
        }
        _ => None,
    }
    .unwrap_or(0)
}

pub struct Hfd<T> {
    transport: T,
    way: Way,
    pace: Pace,
    firmware: String,
    original: Option<Image>,
}

impl<T: Transport + Send> Hfd<T> {
    pub fn connect(transport: T, way: Way) -> Result<Self, Error> {
        Self::with_pace(transport, way, way.pace())
    }

    fn with_pace(transport: T, way: Way, pace: Pace) -> Result<Self, Error> {
        let mut keyboard = Self {
            transport,
            way,
            pace,
            firmware: String::new(),
            original: None,
        };
        let info = keyboard.block(Block::Info)?;
        if u16::from_le_bytes([info[4], info[5]]) != VENDOR {
            return Err(refused("this keyboard is not one Rigsapp knows"));
        }
        keyboard.firmware = format!("{:x}.{:02x}", info[9], info[8]);
        Ok(keyboard)
    }

    /// Sends one piece and returns the data of its answer.
    fn exchange(&mut self, command: u8, at: usize, len: usize, is_last: bool, data: &[u8]) -> Result<Vec<u8>, Error> {
        let [low, high] = u16::try_from(at).unwrap_or(u16::MAX).to_le_bytes();
        let said = u8::try_from(len).unwrap_or_default();
        let mut message = vec![ASKS, command, said, low, high, 0, u8::from(is_last), 0];
        message.extend(data);
        message.resize(self.way.len(), 0);
        if !allowed(&message) {
            return Err(refused(format!(
                "request {:02X?} is not one Rigsapp may send",
                &message[..HEAD]
            )));
        }
        let expected = if data.is_empty() { len } else { 0 };
        for _ in 0..TRIES {
            while self.transport.read(Duration::ZERO)?.is_some() {}
            self.transport.write(&[&[0], message.as_slice()].concat())?;
            let end = Instant::now() + PATIENCE;
            while let Some(answer) = self.transport.read(end.saturating_duration_since(Instant::now()))? {
                let is_it = answer.len() >= HEAD + expected
                    && (answer[0], answer[1]) == (ANSWERS, command)
                    && answer[3..5] == [low, high]
                    && usize::from(answer[2]) >= expected;
                if is_it {
                    return Ok(answer[HEAD..HEAD + expected].to_vec());
                }
            }
        }
        Err(silence())
    }

    fn block(&mut self, block: Block) -> Result<Vec<u8>, Error> {
        let (read, _, size) = block.request();
        let room = self.way.len() - HEAD;
        let mut bytes = Vec::with_capacity(size);
        while bytes.len() < size {
            if !bytes.is_empty() {
                sleep(self.pace.piece);
            }
            let len = room.min(size - bytes.len());
            let is_last = bytes.len() + len == size;
            bytes.extend(self.exchange(read, bytes.len(), len, is_last, &[])?);
        }
        sleep(self.pace.block);
        Ok(bytes)
    }

    /// Writes a block unless the keyboard already has it, and reads it again.
    fn write_block(&mut self, block: Block, wanted: &[u8]) -> Result<bool, Error> {
        let before = self.block(block)?;
        let (_, Some(write), _) = block.request() else {
            return Err(refused("this is not a setting"));
        };
        if before.len() != wanted.len() {
            return Err(refused("this block does not have the right length"));
        }
        let mut wanted = wanted.to_vec();
        if block == Block::Game {
            // The rest may be anything: it stays as it is.
            let known = GAME_BYTES.map(|at| (at, wanted[at]));
            wanted.clone_from(&before);
            for (at, byte) in known {
                wanted[at] = byte;
            }
        }
        if before == wanted {
            return Ok(false);
        }
        let room = self.way.len() - HEAD;
        for (piece, data) in wanted.chunks(room).enumerate() {
            if piece > 0 {
                sleep(self.pace.piece);
            }
            let at = piece * room;
            self.exchange(write, at, data.len(), at + data.len() == wanted.len(), data)?;
        }
        sleep(match block {
            Block::Colours => self.pace.colours,
            _ => self.pace.block,
        });
        let now = self.block(block)?;
        let is_kept = match block {
            Block::Game => GAME_BYTES.iter().all(|at| now[*at] == wanted[*at]),
            _ => now == wanted,
        };
        if is_kept { Ok(true) } else { Err(not_kept("the change")) }
    }

    fn change(&mut self, block: Block, change: impl FnOnce(&mut [u8])) -> Result<(), Error> {
        let mut bytes = self.block(block)?;
        change(&mut bytes);
        if block == Block::Lights {
            // What its maker's program always writes there.
            (bytes[4], bytes[14], bytes[15]) = (0xFF, 0xAA, 0x55);
        }
        self.write_block(block, &bytes)?;
        Ok(())
    }

    /// What was in this block before Rigsapp.
    fn before(&self, block: Block) -> Option<&[u8]> {
        let place = Block::KEPT.iter().find(|(known, _)| *known == block)?.1;
        let pieces = &self.original.as_ref()?.pieces;
        let bytes = pieces.iter().find(|(at, _)| *at == place).map(|(_, bytes)| bytes)?;
        (bytes.len() == block.request().2).then_some(bytes)
    }

    /// The job a key had before Rigsapp; a pair of opposite keys is a setting, not a job.
    fn own_job(&self, layer: Layer, slot: usize) -> Option<[u8; 4]> {
        let job = job_at(self.before(Block::Jobs(layer))?, slot);
        Some(if job[0] == JOB_PAIR { [0; 4] } else { job })
    }

    /// Takes a key out of its pair of opposite keys, if it has one: both do their own job again.
    fn part(&self, jobs: &mut [u8], slot: usize) {
        let job = job_at(jobs, slot);
        if job[0] != JOB_PAIR {
            return;
        }
        for place in 0..SLOTS {
            if job_at(jobs, place) == job {
                set_job(jobs, place, self.own_job(Layer::Alone, place).unwrap_or_default());
            }
        }
    }

    fn jobs(&self, layer: Layer, jobs: &[u8]) -> Vec<KeyJob> {
        let shown = KEYS.iter().map(|(slot, usage)| {
            let slot = usize::from(*slot);
            let now = job_at(jobs, slot);
            let own = self.own_job(layer, slot);
            let job = match decode(now) {
                _ if own == Some(now) || now == [0; 4] || now[0] == JOB_PAIR => Job::Own,
                Some(job) => Job::Other(job),
                // Before its first backup, a function of the keyboard is the key's own.
                None if own.is_none() => Job::Own,
                None => Job::Unknown,
            };
            KeyJob {
                layer,
                key: number_of(*usage),
                job,
            }
        });
        shown.collect()
    }

    fn options(game: &[u8], lights: &[u8], jobs: &[u8], magnetic: &[u8]) -> Vec<DeviceOption> {
        let mut options = Vec::new();
        if let Some(rate) = RATES.get(usize::from(game[RATE])) {
            options.push(DeviceOption::choice(REPORT_RATE, RATES, *rate));
        }
        for (id, one, other) in PAIRS {
            options.push(DeviceOption::choice(id, [0, 1, 2, 3, 4], pair_choice(jobs, one, other)));
        }
        if let Some(through) = is_through(magnetic) {
            options.push(DeviceOption::switch(RAPID_THROUGH, through));
        }
        for (id, at) in [(TOP_DEAD_ZONE, TOP), (BOTTOM_DEAD_ZONE, BOTTOM)] {
            let value = i32::from(game[at]).min(DEAD_ZONE_MAX);
            options.push(DeviceOption::range(id, (0, DEAD_ZONE_MAX, 1), value));
        }
        for (id, bit) in LOCK_IDS {
            options.push(DeviceOption::switch(id, game[LOCKS] & bit != 0));
        }
        options.push(DeviceOption::switch(EVERY_KEY, game[EVERY] != 0));
        options.push(DeviceOption::switch(MAC_KEYS, game[MAC] == 1));
        let nap = 60 * i32::from(game[SLEEP_MIN]);
        let mut naps = SLEEPS_S.to_vec();
        if !naps.contains(&nap) {
            naps.push(nap);
            naps.sort_unstable();
        }
        options.push(DeviceOption::choice(AUTO_SLEEP, naps, nap));

        let effect = lights[EFFECT];
        if let Some(number) = EFFECT_NUMBERS.get(usize::from(effect)) {
            options.push(DeviceOption::choice(LIGHT_EFFECT, EFFECT_NUMBERS, *number));
        }
        let level =
            |id: &str, value: u8| DeviceOption::range(id, (0, i32::from(HIGHEST), 1), i32::from(value.min(HIGHEST)));
        options.push(level(BRIGHTNESS, lights[BRIGHT]));
        if !matches!(effect, DARK | STEADY | KEY_BY_KEY) {
            options.push(level(LIGHT_SPEED, lights[SPEED]));
            options.push(DeviceOption::switch(RAINBOW_LIGHT, lights[EVERY_COLOUR] != 0));
        }
        if MOVING.contains(&effect) {
            // Which of the two is to the right is a guess.
            options.push(DeviceOption::choice(
                LIGHT_DIRECTION,
                [0, 1],
                i32::from(lights[WAY] != 0),
            ));
        }
        options
    }

    fn light(&mut self, lights: &[u8]) -> Result<Option<Light>, Error> {
        let colour = Rgb::new(lights[COLOUR], lights[COLOUR + 1], lights[COLOUR + 2]);
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        let one_colour = lights[EVERY_COLOUR] == 0;
        Ok(match lights[EFFECT] {
            DARK => Some(Light::Off),
            _ if lights[BRIGHT] == 0 => Some(Light::Off),
            KEY_BY_KEY => {
                let table = self.block(Block::Colours)?;
                let colours = KEYS.iter().map(|(slot, usage)| {
                    let at = 4 * usize::from(*slot);
                    (number_of(*usage), Rgb::new(table[at + 1], table[at + 2], table[at + 3]))
                });
                let (everywhere, keys) = mostly(colours.collect());
                Some(Light::Colours { everywhere, keys })
            }
            STEADY => Some(Light::Colours {
                everywhere: colour,
                keys: Vec::new(),
            }),
            CYCLE => Some(Light::Cycle { period_ms, brightness }),
            WAVE => Some(Light::Wave {
                period_ms,
                brightness,
                direction: if lights[WAY] == 0 {
                    Direction::Right
                } else {
                    Direction::Left
                },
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
        })
    }

    fn lights() -> Lights {
        let kinds = [
            LightKind::Off,
            LightKind::Colours,
            LightKind::Breathing,
            LightKind::Cycle,
            LightKind::Wave,
            LightKind::Ripple,
            LightKind::Reactive,
            LightKind::Starlight,
        ];
        Lights::of_kinds(&kinds, KEYS.iter().map(|(_, usage)| number_of(*usage)).collect())
    }
}

impl<T: Transport + Send> KeptKeyboard for Hfd<T> {
    fn maker(&self) -> &'static str {
        super::aula::MAKER
    }

    fn name(&self) -> &'static str {
        NAME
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
        let info = self.block(Block::Info)?;
        let (percent, charges) = (info[17].min(100), info[18]);
        Ok(Some(BatteryStatus {
            level: BatteryLevel::Percent(percent),
            charging: match (charges, percent) {
                (0, _) => Charging::Discharging,
                (_, 100) => Charging::Full,
                _ => Charging::Charging,
            },
            feature: 0,
            raw: [percent, charges, 0, 0],
        }))
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let game = self.block(Block::Game)?;
        let lights = self.block(Block::Lights)?;
        let alone = self.block(Block::Jobs(Layer::Alone))?;
        let with_fn = self.block(Block::Jobs(Layer::WithFn))?;
        let magnetic = self.block(Block::Magnetic)?;
        let mut jobs = self.jobs(Layer::Alone, &alone);
        jobs.extend(self.jobs(Layer::WithFn, &with_fn));
        Ok(Shown {
            options: Self::options(&game, &lights, &alone, &magnetic),
            depths: shown_depths(&magnetic),
            travel: TRAVEL,
            lights: Some(Self::lights()),
            light: self.light(&lights)?,
            jobs,
            trouble: None,
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let options = Self::options(
            &self.block(Block::Game)?,
            &self.block(Block::Lights)?,
            &self.block(Block::Jobs(Layer::Alone))?,
            &self.block(Block::Magnetic)?,
        );
        let number = accepted(&options, id, value)?;
        let small = u8::try_from(number).unwrap_or_default();
        let place = |list: &[i32]| {
            let at = list.iter().position(|known| *known == number);
            u8::try_from(at.unwrap_or_default()).unwrap_or_default()
        };
        if let Some((_, one, other)) = PAIRS.iter().find(|(known, ..)| *known == id) {
            let (one_slot, other_slot) = (slot_of(*one), slot_of(*other));
            let mode = PAIR_MODES.iter().find(|(choice, _)| *choice == number);
            let mut jobs = self.block(Block::Jobs(Layer::Alone))?;
            self.part(&mut jobs, one_slot);
            self.part(&mut jobs, other_slot);
            if let Some((_, mode)) = mode {
                for slot in [one_slot, other_slot] {
                    set_job(&mut jobs, slot, [JOB_PAIR, *mode, *one, *other]);
                }
            }
            return self.write_block(Block::Jobs(Layer::Alone), &jobs).map(drop);
        }
        if let Some((_, bit)) = LOCK_IDS.iter().find(|(known, _)| *known == id) {
            return self.change(Block::Game, |game| {
                game[LOCKS] = (game[LOCKS] & !bit) | if number == 0 { 0 } else { *bit };
            });
        }
        match id {
            REPORT_RATE => self.change(Block::Game, |game| game[RATE] = place(&RATES)),
            AUTO_SLEEP => self.change(Block::Game, |game| {
                game[SLEEP_MIN] = u8::try_from(number / 60).unwrap_or_default();
            }),
            EVERY_KEY => self.change(Block::Game, |game| game[EVERY] = small),
            MAC_KEYS => self.change(Block::Game, |game| game[MAC] = small),
            TOP_DEAD_ZONE => self.change(Block::Game, |game| game[TOP] = small),
            BOTTOM_DEAD_ZONE => self.change(Block::Game, |game| game[BOTTOM] = small),
            RAPID_THROUGH => self.change(Block::Magnetic, |magnetic| {
                for (slot, _) in KEYS {
                    let slot = usize::from(slot);
                    if trigger(magnetic, slot)[1] != 0 {
                        let switches = &mut magnetic[TRIGGER * slot + 1];
                        *switches = (*switches & !THROUGH) | (small * THROUGH);
                    }
                }
            }),
            LIGHT_EFFECT => self.change(Block::Lights, |lights| lights[EFFECT] = place(&EFFECT_NUMBERS)),
            BRIGHTNESS => self.change(Block::Lights, |lights| lights[BRIGHT] = small),
            LIGHT_SPEED => self.change(Block::Lights, |lights| lights[SPEED] = small),
            LIGHT_DIRECTION => self.change(Block::Lights, |lights| lights[WAY] = small),
            RAINBOW_LIGHT => self.change(Block::Lights, |lights| lights[EVERY_COLOUR] = small),
            _ => Err(refused(format!("this keyboard has no setting \"{id}\""))),
        }
    }

    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        let Some(wanted) = wanted else {
            // As they were before Rigsapp.
            if let Some(before) = self.before(Block::Magnetic).map(<[u8]>::to_vec) {
                self.write_block(Block::Magnetic, &before)?;
            }
            return Ok(());
        };
        let mut magnetic = self.block(Block::Magnetic)?;
        let now = shown_depths(&magnetic);
        let after = merged(&now, wanted, TRAVEL, 1)?;
        let through = is_through(&magnetic) == Some(true);
        for (slot, usage) in KEYS {
            let find = |list: &[KeyDepth]| list.iter().find(|depth| depth.key == number_of(usage)).copied();
            let (Some(before), Some(after)) = (find(&now), find(&after)) else {
                continue;
            };
            let bytes = &mut magnetic[TRIGGER * usize::from(slot)..][..TRIGGER];
            if before.press != after.press {
                bytes[2..4].copy_from_slice(&(10 * u16::from(after.press)).to_le_bytes());
            }
            if before.rapid != after.rapid {
                let rapid = (10 * u16::from(after.rapid.min(RAPID_MAX))).to_le_bytes();
                bytes[4..6].copy_from_slice(&rapid);
                bytes[6..8].copy_from_slice(&rapid);
                if after.rapid == 0 {
                    bytes[1] &= !THROUGH;
                } else if before.rapid == 0 && through {
                    // As the other keys.
                    bytes[1] |= THROUGH;
                }
            }
        }
        self.write_block(Block::Magnetic, &magnetic)?;
        Ok(())
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        if !Self::lights().accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let mut way = None;
        let (effect, colour) = match light {
            Light::Off => return self.change(Block::Lights, |lights| lights[EFFECT] = DARK),
            Light::Colours { everywhere, keys } if keys.is_empty() => (STEADY, Some(*everywhere)),
            Light::Colours { everywhere, keys } => {
                let mut colours = self.block(Block::Colours)?;
                for (slot, usage) in KEYS {
                    let own = keys.iter().rev().find(|(key, _)| *key == number_of(usage));
                    let colour = own.map_or(*everywhere, |(_, colour)| *colour);
                    let at = 4 * usize::from(slot);
                    colours[at] = slot;
                    colours[at + 1..at + 4].copy_from_slice(&colour.to_bytes());
                }
                self.write_block(Block::Colours, &colours)?;
                (KEY_BY_KEY, None)
            }
            Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
            Light::Cycle { .. } => (CYCLE, None),
            Light::Wave { direction, .. } => {
                way = Some(u8::from(*direction == Direction::Left));
                (WAVE, None)
            }
            Light::Ripple { colour } => (RIPPLES, Some(*colour)),
            Light::Reactive { colour } => (REACTIVE, Some(*colour)),
            Light::Starlight { colour } => (STARS, Some(*colour)),
            Light::Painted { .. } => return Err(refused("the keyboard cannot show this light")),
        };
        self.change(Block::Lights, |lights| {
            lights[EFFECT] = effect;
            if let Some(colour) = colour {
                lights[EVERY_COLOUR] = 0;
                lights[COLOUR..COLOUR + 3].copy_from_slice(&colour.to_bytes());
            }
            if let Some(way) = way {
                lights[WAY] = way;
            }
            if lights[BRIGHT] == 0 {
                lights[BRIGHT] = HIGHEST;
            }
        })
    }

    fn remap(&mut self, layer: Layer, key: u8, to: Option<Remap>) -> Result<(), Error> {
        let place = KEYS.iter().find(|(_, usage)| number_of(*usage) == key);
        let slot = usize::from(
            place
                .ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?
                .0,
        );
        let wanted = match to {
            Some(to) => encode(to).ok_or_else(|| refused("this keyboard cannot do that with a key"))?,
            None => self.own_job(layer, slot).unwrap_or_default(),
        };
        let mut jobs = self.block(Block::Jobs(layer))?;
        if layer == Layer::Alone {
            self.part(&mut jobs, slot);
        }
        set_job(&mut jobs, slot, wanted);
        self.write_block(Block::Jobs(layer), &jobs)?;
        Ok(())
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = Vec::new();
        for (block, place) in Block::KEPT {
            pieces.push((place, self.block(block)?));
        }
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let block_at = |place: u32| Block::KEPT.iter().find(|(_, at)| *at == place).map(|(block, _)| *block);
        let fits =
            |(place, bytes): &(u32, Vec<u8>)| block_at(*place).is_some_and(|block| bytes.len() == block.request().2);
        if !image.pieces.iter().all(fits) {
            return Err(refused("this backup is not from this model"));
        }
        let mut changed = 0;
        for (place, bytes) in &image.pieces {
            if let Some(block) = block_at(*place) {
                changed += usize::from(self.write_block(block, bytes)?);
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    struct Fake {
        blocks: Vec<(Block, Vec<u8>)>,
        len: usize,
        writes: usize,
        /// A byte that changes by itself.
        counter: u8,
    }

    impl Fake {
        fn get(&mut self, block: Block) -> &mut Vec<u8> {
            &mut self.blocks.iter_mut().find(|(known, _)| *known == block).unwrap().1
        }
    }

    fn reply(state: &mut Fake, report: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!((report[0], report.len()), (0, 1 + state.len));
        let asked = &report[1..];
        assert!(allowed(asked));
        state.counter = state.counter.wrapping_add(1);
        state.get(Block::Game)[30] = 0;
        let counter = state.counter;
        state.get(Block::Game)[30] = counter;
        let (at, len) = (
            usize::from(u16::from_le_bytes([asked[3], asked[4]])),
            usize::from(asked[2]),
        );
        let find = |(block, _): &&mut (Block, Vec<u8>)| {
            let (read, write, _) = block.request();
            read == asked[1] || write == Some(asked[1])
        };
        let (block, bytes) = state.blocks.iter_mut().find(find).unwrap();
        assert_eq!(asked[6] == 1, at + len == bytes.len(), "the last piece says so");
        let mut answer = asked.to_vec();
        answer[0] = ANSWERS;
        if block.request().0 == asked[1] {
            answer[HEAD..HEAD + len].copy_from_slice(&bytes[at..at + len]);
        } else {
            bytes[at..at + len].copy_from_slice(&asked[HEAD..HEAD + len]);
            state.writes += 1;
        }
        let mut unasked = vec![0; state.len];
        unasked[0] = 0xFA;
        vec![unasked, answer]
    }

    fn keyboard(way: Way) -> (Hfd<Answering<Fake>>, Answering<Fake>) {
        let mut blocks: Vec<(Block, Vec<u8>)> = [Block::Info]
            .into_iter()
            .chain(Block::KEPT.map(|(block, _)| block))
            .map(|block| (block, vec![0; block.request().2]))
            .collect();
        let info = &mut blocks[0].1;
        info[4..6].copy_from_slice(&VENDOR.to_le_bytes());
        info[8..10].copy_from_slice(&[0x53, 1]);
        info[17] = 92;
        for (block, bytes) in &mut blocks {
            match block {
                Block::Game => (bytes[SLEEP_MIN], bytes[RATE]) = (10, 6),
                // Two functions of the keyboard itself, on Escape alone and on Q with Fn.
                Block::Jobs(Layer::Alone) => set_job(bytes, 0, [0x0D, 0, 0, 1]),
                Block::Jobs(Layer::WithFn) => set_job(bytes, 33, [0x81, 2, 0, 0]),
                Block::Lights => {
                    bytes.copy_from_slice(&[WAVE, 9, 8, 7, 0xFF, 0, 0, 0, 0, 5, 3, 0, 0, 0, 0xAA, 0x55]);
                }
                Block::Magnetic => {
                    for (slot, _) in KEYS {
                        bytes[TRIGGER * usize::from(slot)..][..4].copy_from_slice(&[5, 2, 120, 0]);
                    }
                }
                _ => {}
            }
        }
        let state = Fake {
            blocks,
            len: way.len(),
            writes: 0,
            counter: 0,
        };
        let device = Answering::with_many(state, reply);
        let keyboard = Hfd::with_pace(device.clone(), way, Pace::default()).unwrap();
        (keyboard, device)
    }

    fn value(shown: &Shown, id: &str) -> Option<i32> {
        shown.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn only_known_blocks_are_read_and_written() {
        let known: Vec<u8> = [Block::Info]
            .into_iter()
            .chain(Block::KEPT.map(|(block, _)| block))
            .flat_map(|block| [Some(block.request().0), block.request().1])
            .flatten()
            .collect();
        for command in 0..=u8::MAX {
            let mut message = [0; 64];
            message[..3].copy_from_slice(&[ASKS, command, 8]);
            assert_eq!(allowed(&message), known.contains(&command), "{command:02X}");
        }
        let mut message = [0; 64];
        message[..5].copy_from_slice(&[ASKS, 0x23, 8, 12, 0]);
        assert!(!allowed(&message), "past the end of the lights");
        message[..5].copy_from_slice(&[ASKS, 0x13, 8, 0, 0]);
        message[20] = 1;
        assert!(!allowed(&message), "a read with data");
    }

    #[test]
    fn it_says_what_it_is_both_ways() {
        for way in [Way::Cable, Way::Receiver] {
            let (mut keyboard, device) = keyboard(way);
            assert_eq!(keyboard.firmware(), Some("1.53"));
            let battery = keyboard.battery().unwrap().unwrap();
            assert_eq!(battery.level, BatteryLevel::Percent(92));
            let shown = keyboard.read().unwrap();
            assert_eq!((shown.depths.len(), shown.jobs.len()), (60, 120));
            assert!(shown.depths.iter().all(|depth| (depth.press, depth.rapid) == (12, 0)));
            assert!(shown.jobs.iter().all(|job| job.job == Job::Own));
            assert_eq!(device.state().writes, 0);
        }
    }

    #[test]
    fn settings_are_kept() {
        let (mut keyboard, device) = keyboard(Way::Receiver);
        for (id, before, after) in [
            (REPORT_RATE, 8000, 1000),
            (AUTO_SLEEP, 600, 1800),
            (TOP_DEAD_ZONE, 0, 12),
            (BOTTOM_DEAD_ZONE, 0, 100),
            ("disable-alt-tab", 0, 1),
            ("disable-windows", 0, 1),
            ("disable-alt-tab", 1, 0),
            (EVERY_KEY, 0, 1),
            (MAC_KEYS, 0, 1),
            ("opposite-left-right", 0, 2),
            ("opposite-left-right", 2, 1),
            ("opposite-up-down", 0, 4),
            ("opposite-left-right", 1, 0),
            (LIGHT_DIRECTION, 0, 1),
            (LIGHT_EFFECT, 103, 102),
            (BRIGHTNESS, 5, 2),
            (LIGHT_SPEED, 3, 1),
            (RAINBOW_LIGHT, 0, 1),
        ] {
            assert_eq!(value(&keyboard.read().unwrap(), id), Some(before), "{id}");
            keyboard.set_option(id, after.into()).unwrap();
            assert_eq!(value(&keyboard.read().unwrap(), id), Some(after), "{id}");
        }
        let mut state = device.state();
        assert_eq!(state.get(Block::Game)[LOCKS], 1);
        let jobs = state.get(Block::Jobs(Layer::Alone)).clone();
        assert_eq!(job_at(&jobs, 34), [JOB_PAIR, 4, 0x1A, 0x16]);
        assert_eq!(job_at(&jobs, 50), [JOB_PAIR, 4, 0x1A, 0x16]);
        assert_eq!(job_at(&jobs, 49), [0; 4]);
        assert_eq!(job_at(&jobs, 0), [0x0D, 0, 0, 1]);
    }

    #[test]
    fn a_key_with_another_job_leaves_its_pair() {
        let (mut keyboard, _device) = keyboard(Way::Cable);
        keyboard.set_option("opposite-up-down", 1.into()).unwrap();
        keyboard
            .remap(Layer::Alone, number_of(0x1A), Some(Remap::Media(0xE9)))
            .unwrap();
        let shown = keyboard.read().unwrap();
        assert_eq!(value(&shown, "opposite-up-down"), Some(0));
        let others: Vec<&KeyJob> = shown.jobs.iter().filter(|job| job.job != Job::Own).collect();
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].job, Job::Other(Remap::Media(0xE9)));
    }

    #[test]
    fn a_job_is_read_as_it_was_written() {
        for job in [
            Remap::Nothing,
            Remap::Media(0x183),
            Remap::Mouse(1),
            Remap::Mouse(5),
            Remap::Key { usage: 4, modifiers: 3 },
            Remap::Key { usage: 0, modifiers: 8 },
        ] {
            assert_eq!(decode(encode(job).unwrap()), Some(job));
        }
        assert_eq!(decode([0x0D, 0, 0, 1]), None);
    }

    #[test]
    fn everything_goes_back_as_it_was() {
        let (mut keyboard, device) = keyboard(Way::Cable);
        let original = keyboard.read_image().unwrap();
        keyboard.remember(original.clone());
        let w = number_of(0x1A);
        let depth = |press, rapid| KeyDepth { key: w, press, rapid };
        keyboard.set_depths(Some(&[depth(8, 2)])).unwrap();
        assert_eq!(
            device.state().get(Block::Magnetic)[34 * TRIGGER..][..TRIGGER],
            [5, 2, 80, 0, 20, 0, 20, 0],
            "the kind of switch stays"
        );
        keyboard.set_option(RAPID_THROUGH, 1.into()).unwrap();
        assert_eq!(device.state().get(Block::Magnetic)[34 * TRIGGER + 1], 3);
        assert!(keyboard.read().unwrap().depths.contains(&depth(8, 2)));
        keyboard.set_depths(Some(&[depth(8, 0)])).unwrap();
        assert_eq!(value(&keyboard.read().unwrap(), RAPID_THROUGH), None);

        for light in [
            Light::Colours {
                everywhere: Rgb::new(1, 2, 3),
                keys: vec![(w, Rgb::new(255, 0, 0))],
            },
            Light::Reactive {
                colour: Rgb::new(9, 9, 1),
            },
            Light::Wave {
                period_ms: 4000,
                brightness: 100,
                direction: Direction::Left,
            },
            Light::Off,
        ] {
            keyboard.set_light(&light).unwrap();
            assert_eq!(keyboard.read().unwrap().light, Some(light));
        }

        let q = number_of(0x14);
        keyboard.remap(Layer::WithFn, q, Some(Remap::Nothing)).unwrap();
        keyboard.remap(Layer::WithFn, q, None).unwrap();
        let jobs = device.state().get(Block::Jobs(Layer::WithFn)).clone();
        assert_eq!(job_at(&jobs, 33), [0x81, 2, 0, 0], "its own function again");
        keyboard
            .remap(Layer::Alone, number_of(0x29), Some(Remap::Mouse(4)))
            .unwrap();
        keyboard.set_option(EVERY_KEY, 1.into()).unwrap();

        assert_eq!(keyboard.put_back(&original).unwrap(), 5);
        let shown = keyboard.read().unwrap();
        assert!(shown.jobs.iter().all(|job| job.job == Job::Own));
        assert_eq!(keyboard.put_back(&original).unwrap(), 0);
        let foreign = Image {
            pieces: vec![(9, vec![0; 16])],
        };
        assert!(keyboard.put_back(&foreign).is_err());
    }
}
