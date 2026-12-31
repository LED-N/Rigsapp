//! AULA's F75, F87, F99 and H108 keyboards, by their cable or their 2.4 GHz receiver.
//!
//! By the cable, whole blocks go through one feature report of 520 bytes: `[6, command, argument,
//! 0, packets, packet, length, length, data…]`; a read is the same header, then the report read
//! back. By the receiver, the same blocks go 14 bytes at a time. The receiver only takes the block
//! of the lights and of sleep: the keys and their colours need the cable. A keyboard on its cable
//! says nothing through its receiver.
//!
//! The USB numbers belong to the chip and to the receiver, which other brands use too: a keyboard
//! that does not say it is one of [`MODELS`] is refused.
//!
//! The documentation tells of a keyboard left with damaged settings by transfers that followed
//! each other too closely: every write waits before and after, is read again, and a block that
//! does not look right is never written.
//!
//! Left out: macros, the lights on the sides, the knob, the battery.

use std::thread::sleep;
use std::time::Duration;

use super::{
    BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, Live, Shown, accepted, colour_in, mostly, not_kept, refused,
};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

pub const MAKER: &str = "AULA";
pub const CABLE: (u16, u16) = (0x258A, 0x010C);
pub const RECEIVER: (u16, u16) = (0x3554, 0xFA09);
const CABLE_REPORT: u8 = 6;
/// The length of the cable's report, with its number.
pub const CABLE_LEN: usize = HEADER + BLOCK_MAX;
pub const RECEIVER_REPORT: u8 = 0x13;
const RECEIVER_LEN: usize = 20;
/// The settings of a keyboard behind its receiver are saved apart: they hold less.
const BY_RECEIVER: &str = "receiver";

const HEADER: usize = 8;
const BLOCK_MAX: usize = 512;
const CHUNK: usize = 14;
const TRIES: usize = 3;

/// The colours of a program: the keyboard shows them, keeps nothing, and goes back to its own
/// lights by itself a moment after the last ones (OpenRGB).
const LIVE_COLOURS: u8 = 0x08;
const LEAVES_MS: u32 = 1500;
/// The models it is described for.
const LIT_LIVE: [[u8; 2]; 3] = [[0, 0xCD], [1, 0x0B], [0, 0xA4]];

/// A block, with its number in an [`Image`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Identity,
    Config,
    Keys(Layer),
    Colours,
    Palette,
}

impl Block {
    const KEPT: [Self; 5] = [
        Self::Config,
        Self::Keys(Layer::Alone),
        Self::Keys(Layer::WithFn),
        Self::Colours,
        Self::Palette,
    ];

    /// The command that reads it by the cable, its argument and its length.
    fn by_cable(self) -> (u8, u8, usize) {
        match self {
            Self::Identity => (0x82, 1, 6),
            Self::Config => (0x84, 0, CONFIG_LEN),
            Self::Keys(Layer::Alone) => (0x83, 0, BLOCK_MAX),
            Self::Keys(Layer::WithFn) => (0x83, 1, BLOCK_MAX),
            Self::Colours => (0x86, 0, 3 * COLOURED),
            Self::Palette => (0x8A, 0, BLOCK_MAX),
        }
    }

    fn by_receiver(self) -> Option<(u8, usize)> {
        match self {
            Self::Identity => Some((0x05, 6)),
            Self::Config => Some((0x44, CONFIG_LEN)),
            _ => None,
        }
    }

    fn place(self) -> u32 {
        match self {
            Self::Identity => 0,
            Self::Config => 1,
            Self::Keys(Layer::Alone) => 2,
            Self::Keys(Layer::WithFn) => 3,
            Self::Colours => 4,
            Self::Palette => 5,
        }
    }

    /// Whether this can be such a block: its last bytes say so.
    fn looks_right(self, bytes: &[u8]) -> bool {
        const END: [u8; 2] = [0x5A, 0xA5];
        match self {
            Self::Identity => bytes[..4] == [3, 0, 0, 0],
            Self::Config => {
                bytes.ends_with(&END) && bytes[EFFECT] <= 40 && bytes[EFFECTS..][..2 * 18].chunks(2).all(is_pace)
            }
            Self::Keys(_) => bytes.ends_with(&END),
            Self::Palette => bytes[506..508] == END,
            Self::Colours => true,
        }
    }

    /// The bytes the keyboard changes by itself: the knob's turns, and what it is doing.
    fn is_its_own(self, at: usize) -> bool {
        self == Self::Config && matches!(at, 0x1A | 0x38 | 0x39)
    }

    fn is_same(self, one: &[u8], other: &[u8]) -> bool {
        one.len() == other.len()
            && one
                .iter()
                .zip(other)
                .enumerate()
                .all(|(at, (one, other))| one == other || self.is_its_own(at))
    }
}

fn is_pace(pair: &[u8]) -> bool {
    pair[0] <= 9 && pair[1] >> 4 <= FASTEST && pair[1] & 0x0F <= 9
}

const CONFIG_LEN: usize = 128;
/// 1: the keys show their own colours.
const KEY_BY_KEY: usize = 0x09;
const EFFECT: usize = 0x0A;
const SLEEP: usize = 0x18;
/// Two bytes for each effect from the first: brightness, then `speed << 4 | colour`.
const EFFECTS: usize = 0x3A;
const KEY_BY_KEY_BRIGHTNESS: usize = 0x75;
const FASTEST: u8 = 4;
/// The colour of an effect that takes them all.
const RAINBOW: u8 = 7;
const SLEEP_STEP_S: i32 = 30;
const SLEEPS: [i32; 10] = [0, 60, 90, 120, 180, 240, 300, 600, 900, 1200];

/// How many places have a colour: all the reds, then the greens and the blues.
const COLOURED: usize = 126;
/// The seven colours of each effect, from the effect 0.
const PALETTE_STEP: usize = 21;
const NEW_PALETTE: [Rgb; 7] = [
    Rgb::new(255, 0, 0),
    Rgb::new(0, 255, 0),
    Rgb::new(0, 0, 255),
    Rgb::new(255, 255, 0),
    Rgb::new(255, 0, 255),
    Rgb::new(0, 255, 255),
    Rgb::new(255, 255, 255),
];

const STEADY: u8 = 1;
const BREATHING: u8 = 2;
const WAVE: u8 = 3;
const RIPPLES: u8 = 7;
const STARS: u8 = 8;
const REACTIVE: u8 = 12;
const LAST_EFFECT: u8 = 18;
/// These only come in all the colours.
const ALWAYS_RAINBOW: [u8; 4] = [WAVE, 15, 16, 17];

const LIGHT_EFFECT: &str = "light-effect";
const SPEED: &str = "light-speed";
const AUTO_SLEEP: &str = "auto-sleep";
const RAINBOW_LIGHT: &str = "rainbow-light";
/// The effects of [`LIGHT_EFFECT`] are numbered from here: other keyboards have other lists.
const FIRST_EFFECT: i32 = 100;
const SHOWN_KEY_BY_KEY: i32 = 199;

/// A place in the keyboard's tables, and the HID usage of the key there.
type Key = (u8, u8);

/// Columns of six from the top left. The function keys are apart.
const COMMON: [Key; 55] = [
    (0, 0x29),
    (1, 0x35),
    (2, 0x2B),
    (3, 0x39),
    (4, 0xE1),
    (5, 0xE0),
    (7, 0x1E),
    (8, 0x14),
    (9, 0x04),
    (10, 0x1D),
    (11, 0xE3),
    (13, 0x1F),
    (14, 0x1A),
    (15, 0x16),
    (16, 0x1B),
    (17, 0xE2),
    (19, 0x20),
    (20, 0x08),
    (21, 0x07),
    (22, 0x06),
    (25, 0x21),
    (26, 0x15),
    (27, 0x09),
    (28, 0x19),
    (31, 0x22),
    (32, 0x17),
    (33, 0x0A),
    (34, 0x05),
    (35, 0x2C),
    (37, 0x23),
    (38, 0x1C),
    (39, 0x0B),
    (40, 0x11),
    (43, 0x24),
    (44, 0x18),
    (45, 0x0D),
    (46, 0x10),
    (49, 0x25),
    (50, 0x0C),
    (51, 0x0E),
    (52, 0x36),
    (53, 0xE6),
    (55, 0x26),
    (56, 0x12),
    (57, 0x0F),
    (58, 0x37),
    (61, 0x27),
    (62, 0x13),
    (63, 0x33),
    (64, 0x38),
    (67, 0x2D),
    (68, 0x2F),
    (69, 0x34),
    (73, 0x2E),
    (74, 0x30),
];
const COMMON_END: [Key; 2] = [(79, 0x2A), (81, 0x28)];

const F75: &[Key] = &[
    (70, 0xE5),
    (75, 0x31),
    (76, 0x64),
    (77, 0x50),
    (82, 0x52),
    (83, 0x51),
    (85, 0x4C),
    (86, 0x4B),
    (87, 0x4E),
    (88, 0x4D),
    (89, 0x4F),
];
const F87: &[Key] = &[
    (65, 0x65),
    (80, 0x31),
    (82, 0xE5),
    (83, 0xE4),
    (84, 0x46),
    (85, 0x49),
    (86, 0x4C),
    (89, 0x50),
    (90, 0x47),
    (91, 0x4A),
    (92, 0x4D),
    (94, 0x52),
    (95, 0x51),
    (96, 0x48),
    (97, 0x4B),
    (98, 0x4E),
    (101, 0x4F),
];
const H108_PAD: &[Key] = &[
    (103, 0x53),
    (104, 0x5F),
    (105, 0x5C),
    (106, 0x59),
    (107, 0x62),
    (109, 0x54),
    (110, 0x60),
    (111, 0x5D),
    (112, 0x5A),
    (115, 0x55),
    (116, 0x61),
    (117, 0x5E),
    (118, 0x5B),
    (119, 0x63),
    (121, 0x56),
    (122, 0x57),
    (124, 0x58),
];
const F99: &[Key] = &[
    (65, 0xE4),
    (78, 0x4C),
    (80, 0x31),
    (82, 0xE5),
    (83, 0x50),
    (88, 0x52),
    (89, 0x51),
    (90, 0x4A),
    (96, 0x4D),
    (102, 0x4B),
    (108, 0x4E),
];
const F99_PRO: &[Key] = &[
    (80, 0x31),
    (82, 0xE5),
    (83, 0x50),
    (84, 0x4C),
    (85, 0x4A),
    (86, 0x4B),
    (87, 0x4E),
    (88, 0x52),
    (89, 0x51),
    (90, 0x47),
];
const F99_PAD: &[Key] = &[
    (91, 0x53),
    (92, 0x5F),
    (93, 0x5C),
    (94, 0x59),
    (95, 0x4F),
    (97, 0x54),
    (98, 0x60),
    (99, 0x5D),
    (100, 0x5A),
    (101, 0x62),
    (103, 0x55),
    (104, 0x61),
    (105, 0x5E),
    (106, 0x5B),
    (107, 0x63),
    (109, 0x56),
    (110, 0x57),
    (112, 0x58),
];

struct Model {
    /// The last two of the six bytes it says of itself.
    id: [u8; 2],
    name: &'static str,
    /// Where F1 is; the others follow, six places apart.
    f1: u8,
    more: [&'static [Key]; 2],
    brightest: u8,
    /// The effect that goes with [`KEY_BY_KEY`].
    key_by_key: u8,
}

const fn model(id: [u8; 2], name: &'static str, f1: u8, more: [&'static [Key]; 2], brightest: u8) -> Model {
    Model {
        id,
        name,
        f1,
        more,
        brightest,
        key_by_key: match id {
            [1, 0x0B] | [_, 0x66] => 18,
            [1, 0x58] => 19,
            _ => 21,
        },
    }
}

static MODELS: [Model; 9] = [
    model([0, 0xCD], "F75", 12, [F75, &[]], 9),
    model([0, 0x8F], "F87", 12, [F87, &[]], 4),
    model([1, 0x0B], "F87 Pro", 12, [F87, &[]], 4),
    model([0, 0xA9], "F87 Pro", 12, [F87, &[]], 4),
    model([0, 0x66], "F87 TK", 12, [F87, &[]], 4),
    model([0, 0xA4], "F99", 6, [F99, F99_PAD], 4),
    model([0, 0x9A], "F99", 6, [F99, F99_PAD], 4),
    model([1, 0x58], "F99 Pro", 12, [F99_PRO, F99_PAD], 9),
    model([3, 0x7C], "H108", 12, [F87, H108_PAD], 4),
];

impl Model {
    fn keys(&self) -> Vec<Key> {
        let functions = (0..12u8).map(|n| (self.f1 + 6 * n, 0x3A + n));
        COMMON
            .into_iter()
            .chain(COMMON_END)
            .chain(functions)
            .chain(self.more.into_iter().flatten().copied())
            .collect()
    }

    /// Those whose trouble is not known; three misbehave on the F87 Pro.
    fn has_effect(&self, effect: u8) -> bool {
        effect <= LAST_EFFECT
            && effect != self.key_by_key
            && !(self.key_by_key == LAST_EFFECT && matches!(effect, 6 | 9 | 14))
    }
}

/// What a key types when it is new; the modifiers are a bit each.
pub(super) fn plain(usage: u8) -> [u8; 4] {
    match usage {
        0xE0..=0xE7 => [0, 1 << (usage - 0xE0), 0, 0],
        _ => [0, 0, 0, usage],
    }
}

/// The Fn key: without it, a layer could not be reached any more.
pub(super) const FN: u8 = 0x0D;

pub(super) fn encode(job: Remap) -> Option<[u8; 4]> {
    match job {
        Remap::Nothing => Some([0; 4]),
        Remap::Key { usage, modifiers } if usage >= 0xE0 => {
            Some([0, modifiers | 1u8.checked_shl(u32::from(usage) - 0xE0)?, 0, 0])
        }
        Remap::Key { usage, modifiers } => Some([0, modifiers, 0, usage]),
        Remap::Media(usage) => {
            let [high, low] = usage.to_be_bytes();
            Some([2, 0, high, low])
        }
        // Left, right and wheel click: the numbers of the others are not known.
        Remap::Mouse(button @ 1..=3) => Some([5, 1 << (button - 1), 0, 0]),
        Remap::Mouse(_) | Remap::Special(_) => None,
    }
}

pub(super) fn decode(entry: [u8; 4]) -> Option<Remap> {
    Some(match entry {
        [0, 0, 0, 0] => Remap::Nothing,
        [0, modifiers, 0, 0] => Remap::Key {
            usage: 0xE0 + u8::try_from(modifiers.ilog2()).ok()?,
            modifiers,
        },
        [0, modifiers, 0, usage] => Remap::Key { usage, modifiers },
        [2, 0, high, low] => Remap::Media(u16::from_be_bytes([high, low])),
        [5, mask @ (1 | 2 | 4), 0, 0] => Remap::Mouse(u8::try_from(mask.ilog2()).ok()? + 1),
        _ => return None,
    })
}

fn entry(keys: &[u8], (place, _): Key) -> [u8; 4] {
    let at = 4 * usize::from(place);
    [keys[at], keys[at + 1], keys[at + 2], keys[at + 3]]
}

fn colour_at(planes: &[u8], place: u8) -> Rgb {
    let at = usize::from(place);
    Rgb::new(planes[at], planes[COLOURED + at], planes[2 * COLOURED + at])
}

fn far(one: Rgb, other: Rgb) -> u32 {
    let (one, other) = (one.to_bytes(), other.to_bytes());
    one.iter()
        .zip(other)
        .map(|(one, other)| u32::from(one.abs_diff(other)).pow(2))
        .sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Cable,
    Receiver,
}

pub struct Aula<T> {
    transport: T,
    way: Way,
    model: &'static Model,
    keys: Vec<Key>,
    /// Whether the keyboard has a second table of keys, for Fn.
    has_fn: bool,
    settle: Duration,
    original: Option<Image>,
}

impl<T: Transport + Send> Aula<T> {
    pub fn connect(transport: T, way: Way) -> Result<Self, Error> {
        Self::with_pace(transport, way, Duration::from_millis(20))
    }

    fn with_pace(transport: T, way: Way, settle: Duration) -> Result<Self, Error> {
        let mut keyboard = Self {
            transport,
            way,
            model: &MODELS[0],
            keys: Vec::new(),
            has_fn: false,
            settle,
            original: None,
        };
        let who = keyboard.block(Block::Identity)?;
        keyboard.model = MODELS
            .iter()
            .find(|model| who[4..6] == model.id)
            .ok_or_else(|| refused(format!("this keyboard is not one Rigsapp knows ({who:02X?})")))?;
        keyboard.keys = keyboard.model.keys();
        if way == Way::Cable {
            // One that does not know the second table would give the first again.
            let alone = keyboard.block(Block::Keys(Layer::Alone))?;
            let with_fn = keyboard.block(Block::Keys(Layer::WithFn));
            keyboard.has_fn = with_fn.is_ok_and(|with_fn| with_fn != alone);
        }
        Ok(keyboard)
    }

    fn block(&mut self, block: Block) -> Result<Vec<u8>, Error> {
        let mut last = silence();
        for _ in 0..TRIES {
            let read = match self.way {
                Way::Cable => self.read_by_cable(block),
                Way::Receiver => self.read_by_receiver(block),
            };
            match read {
                Ok(bytes) if block.looks_right(&bytes) => return Ok(bytes),
                Ok(_) => last = Error::Malformed("the keyboard's settings do not look right"),
                Err(error @ Error::Refused(_)) => return Err(error),
                Err(error) => last = error,
            }
            sleep(self.settle * 4);
        }
        Err(last)
    }

    fn send_by_cable(&mut self, command: u8, argument: u8, len: usize, data: &[u8]) -> Result<(), Error> {
        let [low, high, ..] = len.to_le_bytes();
        let mut report = vec![CABLE_REPORT, command, argument, 0, 1, 0, low, high];
        report.extend(data);
        report.resize(CABLE_LEN, 0);
        sleep(self.settle);
        Ok(self.transport.send_feature(&report)?)
    }

    fn read_by_cable(&mut self, block: Block) -> Result<Vec<u8>, Error> {
        let (command, argument, len) = block.by_cable();
        self.send_by_cable(command, argument, len, &[])?;
        sleep(self.settle);
        let answer = self.transport.read_feature(CABLE_REPORT)?;
        if answer.len() < HEADER + len || answer[..3] != [CABLE_REPORT, command, argument] {
            return Err(silence());
        }
        Ok(answer[HEADER..HEADER + len].to_vec())
    }

    /// The next thing the keyboard says about `command` through its receiver.
    fn heard(&mut self, command: u8) -> Result<Option<Vec<u8>>, Error> {
        for _ in 0..64 {
            let Some(answer) = self.transport.read(self.settle * 25)? else {
                return Ok(None);
            };
            if answer.len() >= RECEIVER_LEN
                && answer[..2] == [RECEIVER_REPORT, command]
                && answer[RECEIVER_LEN - 1] == sum(&answer[..RECEIVER_LEN - 1])
            {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    fn say(&mut self, command: u8, packets: usize, packet: usize, data: Option<&[u8]>) -> Result<(), Error> {
        let small = |number: usize| u8::try_from(number).unwrap_or_default();
        let kind = data.map_or(0, |data| 0x10 | small(data.len()));
        let mut report = vec![RECEIVER_REPORT, command, small(packets), small(packet), kind];
        report.extend(data.unwrap_or_default());
        report.resize(RECEIVER_LEN - 1, 0);
        report.push(sum(&report));
        Ok(self.transport.write(&report)?)
    }

    fn read_by_receiver(&mut self, block: Block) -> Result<Vec<u8>, Error> {
        let (command, len) = block.by_receiver().ok_or_else(by_cable_only)?;
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.say(command, 1, 0, None)?;
        let mut parts: Vec<Option<Vec<u8>>> = Vec::new();
        while parts.is_empty() || parts.iter().any(Option::is_none) {
            let answer = self.heard(command)?.ok_or_else(silence)?;
            let (packets, packet, size) = (
                usize::from(answer[2]),
                usize::from(answer[3]),
                usize::from(answer[4] & 0x0F),
            );
            if packet >= packets || size > CHUNK || !(parts.is_empty() || parts.len() == packets) {
                return Err(Error::Malformed("the receiver mixed its answers"));
            }
            parts.resize(packets, None);
            parts[packet] = Some(answer[5..5 + size].to_vec());
        }
        let mut bytes = parts.into_iter().flatten().flatten().collect::<Vec<u8>>();
        if bytes.len() < len {
            return Err(Error::Malformed("the receiver's answer is too short"));
        }
        bytes.truncate(len);
        Ok(bytes)
    }

    fn write_by_receiver(&mut self, block: Block, bytes: &[u8]) -> Result<(), Error> {
        // The one block it takes, under another number than to read it.
        if block != Block::Config {
            return Err(by_cable_only());
        }
        const WRITE: u8 = 0x04;
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let chunks = bytes.chunks(CHUNK);
        let packets = chunks.len();
        for (packet, chunk) in chunks.enumerate() {
            // The F99 Pro says nothing back: it is given time instead.
            if self.model.key_by_key == 19 {
                self.say(WRITE, packets, packet, Some(chunk))?;
                sleep(self.settle);
                continue;
            }
            let mut heard = false;
            for _ in 0..TRIES {
                self.say(WRITE, packets, packet, Some(chunk))?;
                heard = self
                    .heard(WRITE)?
                    .is_some_and(|answer| usize::from(answer[3]) == packet);
                if heard {
                    break;
                }
            }
            if !heard {
                return Err(silence());
            }
        }
        Ok(())
    }

    /// Writes a block unless the keyboard already has it, and reads it again.
    fn write_block(&mut self, block: Block, wanted: &[u8]) -> Result<bool, Error> {
        if !block.looks_right(wanted) || block == Block::Identity {
            return Err(Error::Malformed(
                "these settings do not look right: nothing was written",
            ));
        }
        let before = self.block(block)?;
        if block.is_same(&before, wanted) {
            return Ok(false);
        }
        let mut last = not_kept("the change");
        for _ in 0..TRIES {
            sleep(self.settle * 10);
            let written = match self.way {
                Way::Cable => {
                    let (command, argument, len) = block.by_cable();
                    self.send_by_cable(command & 0x7F, argument, len, wanted)
                }
                Way::Receiver => self.write_by_receiver(block, wanted),
            };
            sleep(self.settle * 18);
            // A keyboard that is still busy refuses, and may have it all the same.
            match self.block(block) {
                Ok(now) if block.is_same(&now, wanted) => return Ok(true),
                Ok(_) => {}
                Err(error) => last = error,
            }
            if let Err(error) = written {
                last = error;
            }
        }
        Err(last)
    }

    fn change_config(&mut self, change: impl FnOnce(&Model, &mut [u8])) -> Result<(), Error> {
        let mut config = self.block(Block::Config)?;
        change(self.model, &mut config);
        self.write_block(Block::Config, &config)?;
        Ok(())
    }

    fn options(&self, config: &[u8]) -> Vec<DeviceOption> {
        let mut options = Vec::new();
        let effect = config[EFFECT];
        let key_by_key = config[KEY_BY_KEY] == 1;
        let has_colours = self.way == Way::Cable;
        let shown = if key_by_key {
            SHOWN_KEY_BY_KEY
        } else {
            FIRST_EFFECT + i32::from(effect)
        };
        let mut effects: Vec<i32> = (0..=LAST_EFFECT)
            .filter(|effect| self.model.has_effect(*effect))
            .map(|effect| FIRST_EFFECT + i32::from(effect))
            .collect();
        if has_colours || key_by_key {
            effects.push(SHOWN_KEY_BY_KEY);
        }
        if !effects.contains(&shown) {
            effects.push(shown);
        }
        options.push(DeviceOption::choice(LIGHT_EFFECT, effects, shown));
        if let Some(at) = brightness_place(config) {
            let brightest = i32::from(self.model.brightest.max(config[at]));
            options.push(DeviceOption::range(
                BRIGHTNESS,
                (0, brightest, 1),
                i32::from(config[at]),
            ));
        }
        if let Some(at) = pace_place(config)
            && effect != STEADY
        {
            let speed = i32::from(config[at] >> 4) * 100 / i32::from(FASTEST);
            options.push(DeviceOption::range(
                SPEED,
                (0, 100, 100 / i32::from(FASTEST)),
                speed.min(100),
            ));
        }
        if let Some(at) = pace_place(config)
            && !ALWAYS_RAINBOW.contains(&effect)
        {
            options.push(DeviceOption::switch(RAINBOW_LIGHT, config[at] & 0x0F == RAINBOW));
        }
        let sleep = i32::from(config[SLEEP]) * SLEEP_STEP_S;
        let mut sleeps = SLEEPS.to_vec();
        if !sleeps.contains(&sleep) {
            sleeps.push(sleep);
        }
        options.push(DeviceOption::choice(AUTO_SLEEP, sleeps, sleep));
        options
    }

    fn lights(&self) -> Lights {
        let mut kinds = vec![LightKind::Off, LightKind::Breathing, LightKind::Wave];
        kinds.extend([LightKind::Ripple, LightKind::Reactive, LightKind::Starlight]);
        let mut keys = Vec::new();
        if self.way == Way::Cable {
            kinds.insert(1, LightKind::Colours);
            keys.extend(self.keys.iter().map(|(_, usage)| number_of(*usage)));
        }
        Lights::of_kinds(&kinds, keys)
    }

    /// The seven colours an effect may take: what the receiver does not say is what a new
    /// keyboard has.
    fn palette_of(&mut self, effect: u8) -> [Rgb; 7] {
        if self.way == Way::Receiver {
            return NEW_PALETTE;
        }
        let Ok(palette) = self.block(Block::Palette) else {
            return NEW_PALETTE;
        };
        let first = PALETTE_STEP * usize::from(effect);
        std::array::from_fn(|n| {
            let at = first + 3 * n;
            Rgb::new(palette[at], palette[at + 1], palette[at + 2])
        })
    }

    fn light(&mut self, config: &[u8]) -> Result<Option<Light>, Error> {
        if config[KEY_BY_KEY] == 1 {
            if self.way == Way::Receiver {
                return Ok(None);
            }
            let planes = self.block(Block::Colours)?;
            let colours = self
                .keys
                .iter()
                .map(|(place, usage)| (number_of(*usage), colour_at(&planes, *place)));
            let (everywhere, keys) = mostly(colours.collect());
            return Ok(Some(Light::Colours { everywhere, keys }));
        }
        let effect = config[EFFECT];
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        if effect == 0 {
            return Ok(Some(Light::Off));
        }
        if effect == WAVE {
            return Ok(Some(Light::Wave {
                period_ms,
                brightness,
                direction: Direction::Right,
            }));
        }
        let chosen = pace_place(config).map(|at| usize::from(config[at] & 0x0F));
        let Some(colour) = chosen.and_then(|chosen| self.palette_of(effect).get(chosen).copied()) else {
            return Ok(None);
        };
        Ok(match effect {
            STEADY if self.way == Way::Cable => Some(Light::Colours {
                everywhere: colour,
                keys: Vec::new(),
            }),
            BREATHING => Some(Light::Breathing {
                colour,
                period_ms,
                brightness,
            }),
            RIPPLES => Some(Light::Ripple { colour }),
            STARS => Some(Light::Starlight { colour }),
            REACTIVE => Some(Light::Reactive { colour }),
            _ => None,
        })
    }

    /// The place, among an effect's seven colours, of this one: written there if it is not yet.
    fn place_of(&mut self, effect: u8, colour: Rgb) -> Result<u8, Error> {
        let palette = self.palette_of(effect);
        let nearest = (0u8..).zip(palette).min_by_key(|(_, known)| far(*known, colour));
        let (nearest, known) = nearest.unwrap_or_default();
        if known == colour {
            return Ok(nearest);
        }
        if self.way == Way::Receiver {
            return Ok(nearest);
        }
        let mut whole = self.block(Block::Palette)?;
        let first = PALETTE_STEP * usize::from(effect);
        whole[first..first + 3].copy_from_slice(&colour.to_bytes());
        self.write_block(Block::Palette, &whole)?;
        Ok(0)
    }

    fn jobs(&mut self) -> Result<Vec<KeyJob>, Error> {
        let mut jobs = Vec::new();
        for layer in self.layers() {
            let now = self.block(Block::Keys(layer))?;
            for &key in &self.keys {
                let entry = entry(&now, key);
                if entry[0] == FN {
                    continue;
                }
                let job = match self.own(layer, key) {
                    Some(own) if own == entry => Job::Own,
                    // Never changed by Rigsapp.
                    None => Job::Own,
                    Some(_) => decode(entry).map_or(Job::Unknown, Job::Other),
                };
                jobs.push(KeyJob {
                    layer,
                    key: number_of(key.1),
                    job,
                });
            }
        }
        Ok(jobs)
    }

    fn layers(&self) -> Vec<Layer> {
        match (self.way, self.has_fn) {
            (Way::Receiver, _) => Vec::new(),
            (Way::Cable, false) => vec![Layer::Alone],
            (Way::Cable, true) => vec![Layer::Alone, Layer::WithFn],
        }
    }

    /// What a key did before Rigsapp; `None`: not known, for a key with Fn.
    fn own(&self, layer: Layer, key: Key) -> Option<[u8; 4]> {
        let place = Block::Keys(layer).place();
        let image = self.original.as_ref();
        let saved = image.and_then(|image| image.pieces.iter().find(|(at, _)| *at == place));
        match (saved, layer) {
            (Some((_, bytes)), _) if bytes.len() == BLOCK_MAX => Some(entry(bytes, key)),
            (_, Layer::Alone) => Some(plain(key.1)),
            (_, Layer::WithFn) => None,
        }
    }
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

fn by_cable_only() -> Error {
    refused("this needs the keyboard's cable")
}

/// Where the brightness of what is shown is; `None`: the lights are off.
fn brightness_place(config: &[u8]) -> Option<usize> {
    if config[KEY_BY_KEY] == 1 {
        return Some(KEY_BY_KEY_BRIGHTNESS);
    }
    pace_place(config).map(|at| at - 1)
}

/// Where the speed and the colour of the effect shown are.
fn pace_place(config: &[u8]) -> Option<usize> {
    let effect = config[EFFECT];
    (config[KEY_BY_KEY] != 1 && (1..=LAST_EFFECT).contains(&effect))
        .then(|| EFFECTS + 2 * (usize::from(effect) - 1) + 1)
}

impl<T: Transport + Send> KeptKeyboard for Aula<T> {
    fn maker(&self) -> &'static str {
        MAKER
    }

    fn name(&self) -> &str {
        self.model.name
    }

    fn serial(&self) -> Option<&str> {
        (self.way == Way::Receiver).then_some(BY_RECEIVER)
    }

    fn firmware(&self) -> Option<&str> {
        None
    }

    fn remember(&mut self, original: Image) {
        self.original = Some(original);
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let config = self.block(Block::Config)?;
        Ok(Shown {
            options: self.options(&config),
            lights: Some(self.lights()),
            light: self.light(&config)?,
            jobs: self.jobs()?,
            ..Shown::default()
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let mut config = self.block(Block::Config)?;
        let number = accepted(&self.options(&config), id, value)?;
        let small = u8::try_from(number).unwrap_or_default();
        let pace = pace_place(&config);
        match id {
            LIGHT_EFFECT if number == SHOWN_KEY_BY_KEY => {
                config[KEY_BY_KEY] = 1;
                config[EFFECT] = self.model.key_by_key;
            }
            LIGHT_EFFECT => {
                config[KEY_BY_KEY] = 0;
                config[EFFECT] = u8::try_from(number - FIRST_EFFECT).unwrap_or_default();
            }
            AUTO_SLEEP => config[SLEEP] = u8::try_from(number / SLEEP_STEP_S).unwrap_or_default(),
            BRIGHTNESS => {
                if let Some(at) = brightness_place(&config) {
                    config[at] = small;
                }
            }
            SPEED => {
                if let Some(at) = pace {
                    config[at] = ((small / (100 / FASTEST)) << 4) | config[at] & 0x0F;
                }
            }
            RAINBOW_LIGHT => {
                if let Some(at) = pace {
                    config[at] = config[at] & 0xF0 | if number == 1 { RAINBOW } else { 0 };
                }
            }
            _ => return Err(refused(format!("this keyboard has no setting \"{id}\""))),
        }
        self.write_block(Block::Config, &config)?;
        Ok(())
    }

    fn set_depths(&mut self, _wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        Err(refused("this keyboard's keys have no depth to set"))
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        if !self.lights().accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let (effect, colour) = match light {
            Light::Off => (0, None),
            Light::Colours { everywhere, keys } => {
                let mut planes = self.block(Block::Colours)?;
                for &(place, usage) in &self.keys {
                    let number = number_of(usage);
                    let own = keys.iter().rev().find(|(key, _)| *key == number);
                    let colour = own.map_or(*everywhere, |(_, colour)| *colour).to_bytes();
                    for (plane, part) in colour.into_iter().enumerate() {
                        planes[COLOURED * plane + usize::from(place)] = part;
                    }
                }
                self.write_block(Block::Colours, &planes)?;
                return self.change_config(|model, config| {
                    config[KEY_BY_KEY] = 1;
                    config[EFFECT] = model.key_by_key;
                    if config[KEY_BY_KEY_BRIGHTNESS] == 0 {
                        config[KEY_BY_KEY_BRIGHTNESS] = model.brightest;
                    }
                });
            }
            Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
            Light::Wave { .. } => (WAVE, None),
            Light::Ripple { colour } => (RIPPLES, Some(*colour)),
            Light::Reactive { colour } => (REACTIVE, Some(*colour)),
            Light::Starlight { colour } => (STARS, Some(*colour)),
            Light::Cycle { .. } | Light::Painted { .. } => return Err(refused("the keyboard cannot show this light")),
        };
        let place = colour.map(|colour| self.place_of(effect, colour)).transpose()?;
        self.change_config(|model, config| {
            config[KEY_BY_KEY] = 0;
            config[EFFECT] = effect;
            if let Some(at) = pace_place(config) {
                if let Some(place) = place {
                    config[at] = config[at] & 0xF0 | place;
                }
                if config[at - 1] == 0 {
                    config[at - 1] = model.brightest;
                }
            }
        })
    }

    fn remap(&mut self, layer: Layer, number: u8, to: Option<Remap>) -> Result<(), Error> {
        let key = self.keys.iter().copied().find(|(_, usage)| number_of(*usage) == number);
        let key = key.filter(|_| self.layers().contains(&layer));
        let key = key.ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?;
        let wanted = match to {
            Some(to) => Some(encode(to).ok_or_else(|| refused("this keyboard cannot do that with a key"))?),
            None => self.own(layer, key),
        };
        let Some(wanted) = wanted else { return Ok(()) };
        let mut keys = self.block(Block::Keys(layer))?;
        if entry(&keys, key)[0] == FN {
            return Err(refused("this key cannot be changed from Rigsapp"));
        }
        let at = 4 * usize::from(key.0);
        keys[at..at + 4].copy_from_slice(&wanted);
        self.write_block(Block::Keys(layer), &keys)?;
        Ok(())
    }

    fn live(&self) -> Option<Live> {
        let is_known = self.way == Way::Cable && LIT_LIVE.contains(&self.model.id);
        let keys = self.keys.iter().map(|(_, usage)| number_of(*usage)).collect();
        is_known.then(|| Live {
            leaves_ms: LEAVES_MS,
            ..Live::drawn(keys, 100)
        })
    }

    fn show_live(&mut self, _: &Light, picture: &[(u8, Rgb)], _: &[(u8, Rgb)]) -> Result<(), Error> {
        if self.live().is_none() {
            return Err(by_cable_only());
        }
        let mut colours = vec![0; 3 * COLOURED];
        for (place, usage) in &self.keys {
            if let Some(colour) = colour_in(picture, number_of(*usage)) {
                colours[3 * usize::from(*place)..][..3].copy_from_slice(&colour.to_bytes());
            }
        }
        self.send_by_cable(LIVE_COLOURS, 0, colours.len(), &colours)
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = Vec::new();
        for block in Block::KEPT {
            let there = match block {
                Block::Config => true,
                Block::Keys(layer) => self.layers().contains(&layer),
                _ => self.way == Way::Cable,
            };
            if there {
                pieces.push((block.place(), self.block(block)?));
            }
        }
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let blocks = image
            .pieces
            .iter()
            .map(|(place, bytes)| {
                let block = Block::KEPT.into_iter().find(|block| block.place() == *place);
                block
                    .filter(|block| block.by_cable().2 == bytes.len() && block.looks_right(bytes))
                    .map(|block| (block, bytes))
                    .ok_or_else(|| refused("this backup is not from this model"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut changed = 0;
        for (block, bytes) in blocks {
            changed += usize::from(self.write_block(block, bytes)?);
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    struct Fake {
        who: [u8; 6],
        config: Vec<u8>,
        keys: [Vec<u8>; 2],
        colours: Vec<u8>,
        palette: Vec<u8>,
        /// The last colours of a program.
        live: Vec<u8>,
        /// Every command that writes.
        writes: Vec<u8>,
        /// How many writes it will still miss.
        deaf: u8,
        queue: Vec<Vec<u8>>,
    }

    fn new_config() -> Vec<u8> {
        let mut config = vec![0; CONFIG_LEN];
        config[1..9].copy_from_slice(&[3, 3, 1, 0, 0, 4, 4, 7]);
        config[EFFECT] = STEADY;
        config[SLEEP] = 10;
        for pair in config[EFFECTS..0x7E].chunks_mut(2) {
            pair.copy_from_slice(&[4, 0x47]);
        }
        config[126..].copy_from_slice(&[0x5A, 0xA5]);
        config
    }

    fn fake(who: [u8; 2]) -> Fake {
        let model = MODELS.iter().find(|model| model.id == who).unwrap_or(&MODELS[0]);
        let mut alone = vec![0; BLOCK_MAX];
        for (place, usage) in model.keys() {
            alone[4 * usize::from(place)..][..4].copy_from_slice(&plain(usage));
        }
        alone[4 * 59] = FN;
        alone[510..].copy_from_slice(&[0x5A, 0xA5]);
        let mut with_fn = vec![0; BLOCK_MAX];
        // Esc: back to a new keyboard, which Rigsapp leaves alone.
        with_fn[..4].copy_from_slice(&[7, 0, 0, 4]);
        with_fn[510..].copy_from_slice(&[0x5A, 0xA5]);
        let mut palette = vec![0; BLOCK_MAX];
        for effect in palette[PALETTE_STEP..PALETTE_STEP * 19].chunks_mut(PALETTE_STEP) {
            for (part, colour) in effect.chunks_mut(3).zip(NEW_PALETTE) {
                part.copy_from_slice(&colour.to_bytes());
            }
        }
        palette[506..508].copy_from_slice(&[0x5A, 0xA5]);
        Fake {
            who: [3, 0, 0, 0, who[0], who[1]],
            config: new_config(),
            keys: [alone, with_fn],
            colours: vec![0; 3 * COLOURED],
            palette,
            live: Vec::new(),
            writes: Vec::new(),
            deaf: 0,
            queue: Vec::new(),
        }
    }

    fn by_cable(state: &mut Fake, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (CABLE_LEN, CABLE_REPORT));
        let len = usize::from(u16::from_le_bytes([report[6], report[7]]));
        let held = match report[1] & 0x7F {
            2 => return Some([&report[..HEADER], &state.who[..], &[0; 506]].concat()),
            4 => &mut state.config,
            3 => &mut state.keys[usize::from(report[2])],
            6 => &mut state.colours,
            0x0A => &mut state.palette,
            8 => {
                assert_eq!(report[..HEADER], [6, 8, 0, 0, 1, 0, 0x7A, 1]);
                state.live = report[HEADER..HEADER + len].to_vec();
                return None;
            }
            other => panic!("command {other:02X}"),
        };
        assert_eq!(held.len(), len);
        if report[1] < 0x80 {
            state.writes.push(report[1]);
            if state.deaf > 0 {
                state.deaf -= 1;
            } else {
                held.copy_from_slice(&report[HEADER..HEADER + len]);
            }
            return None;
        }
        let mut answer = [&report[..HEADER], &held[..]].concat();
        answer.resize(CABLE_LEN, 0);
        Some(answer)
    }

    /// The fake transport gives one answer to a report: the others wait here.
    fn by_receiver(state: &mut Fake, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[19]), (RECEIVER_LEN, sum(&report[..19])));
        let packet = usize::from(report[3]);
        match report[1] {
            0x05 => {
                let mut answer = vec![RECEIVER_REPORT, 5, 1, 0, 6];
                answer.extend(state.who);
                answer.resize(19, 0);
                answer.push(sum(&answer));
                Some(answer)
            }
            0x04 => {
                assert_eq!((report[2], report[4] >> 4), (10, 1));
                let len = usize::from(report[4] & 0x0F);
                state.config[CHUNK * packet..][..len].copy_from_slice(&report[5..5 + len]);
                state.writes.push(4);
                Some(report.to_vec())
            }
            other => {
                state.queue.push(vec![other]);
                None
            }
        }
    }

    fn open(who: [u8; 2]) -> (Aula<Answering<Fake>>, Answering<Fake>) {
        let fake = Answering::new(fake(who), by_cable);
        let keyboard = Aula::with_pace(fake.clone(), Way::Cable, Duration::ZERO).unwrap();
        (keyboard, fake)
    }

    fn value(keyboard: &mut Aula<Answering<Fake>>, id: &str) -> Option<i32> {
        let shown = keyboard.read().unwrap();
        shown.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn no_place_nor_key_comes_twice() {
        for model in &MODELS {
            let keys = model.keys();
            for (at, key) in keys.iter().enumerate() {
                let twice = keys[..at].iter().any(|other| other.0 == key.0 || other.1 == key.1);
                assert!(!twice, "{} {key:02X?}", model.name);
                assert!(usize::from(key.0) < COLOURED && key.0 != 59);
            }
        }
    }

    #[test]
    fn another_keyboard_with_this_chip_is_refused() {
        let fake = Answering::new(fake([0, 0x42]), by_cable);
        let refused = Aula::with_pace(fake.clone(), Way::Cable, Duration::ZERO);
        assert!(matches!(refused.err(), Some(Error::Refused(_))));
        assert!(fake.state().writes.is_empty());
    }

    #[test]
    fn an_f75_says_its_settings() {
        let (mut keyboard, fake) = open([0, 0xCD]);
        assert_eq!((keyboard.maker(), keyboard.name()), ("AULA", "F75"));
        assert_eq!(value(&mut keyboard, LIGHT_EFFECT), Some(101));
        assert_eq!(value(&mut keyboard, BRIGHTNESS), Some(4));
        assert_eq!(value(&mut keyboard, AUTO_SLEEP), Some(300));
        assert_eq!(value(&mut keyboard, SPEED), None);
        keyboard.set_option(LIGHT_EFFECT, 105.into()).unwrap();
        keyboard.set_option(SPEED, 25.into()).unwrap();
        keyboard.set_option(BRIGHTNESS, 9.into()).unwrap();
        keyboard.set_option(RAINBOW_LIGHT, 0.into()).unwrap();
        keyboard.set_option(AUTO_SLEEP, 0.into()).unwrap();
        assert!(keyboard.set_option(AUTO_SLEEP, 45.into()).is_err());
        let state = fake.state();
        assert_eq!((state.config[EFFECT], state.config[SLEEP]), (5, 0));
        assert_eq!(state.config[EFFECTS + 8..][..2], [9, 0x10]);
        assert_eq!(state.writes, [4; 5]);
    }

    #[test]
    fn an_effect_takes_a_colour_of_its_own() {
        let (mut keyboard, fake) = open([1, 0x0B]);
        let blue = Light::Reactive {
            colour: Rgb::new(0, 0, 255),
        };
        keyboard.set_light(&blue).unwrap();
        assert_eq!(fake.state().writes, [4]);
        assert_eq!(keyboard.read().unwrap().light, Some(blue));
        let orange = Light::Breathing {
            colour: Rgb::new(255, 100, 0),
            period_ms: 4000,
            brightness: 100,
        };
        keyboard.set_light(&orange).unwrap();
        assert_eq!(fake.state().writes, [4, 0x0A, 4]);
        assert_eq!(keyboard.read().unwrap().light, Some(orange));
    }

    #[test]
    fn every_key_has_its_colour() {
        let (mut keyboard, fake) = open([1, 0x58]);
        let light = Light::Colours {
            everywhere: Rgb::new(1, 2, 3),
            keys: vec![(number_of(0x3A), Rgb::new(255, 0, 9))],
        };
        keyboard.set_light(&light).unwrap();
        assert_eq!(keyboard.read().unwrap().light, Some(light));
        let state = fake.state();
        assert_eq!((state.colours[12], state.colours[138], state.colours[264]), (255, 0, 9));
        assert_eq!((state.config[KEY_BY_KEY], state.config[EFFECT]), (1, 19));
    }

    #[test]
    fn the_colours_of_a_program_are_not_written() {
        let (mut keyboard, fake) = open([0, 0xCD]);
        let live = keyboard.live().unwrap();
        assert!(live.leaves_ms >= 1000 && !live.by_itself);
        let esc = number_of(0x29);
        keyboard
            .show_live(&Light::Off, &[(esc, Rgb::new(1, 2, 3))], &[])
            .unwrap();
        assert_eq!(fake.state().live[..6], [1, 2, 3, 0, 0, 0]);
        assert!(fake.state().writes.is_empty());
        // Those it is not described for keep their own light.
        for who in [[0, 0x8F], [3, 0x7C]] {
            let (mut keyboard, _) = open(who);
            assert!(keyboard.live().is_none() && keyboard.show_live(&Light::Off, &[], &[]).is_err());
        }
    }

    #[test]
    fn a_key_gets_another_job_and_its_own_back() {
        let (mut keyboard, fake) = open([0, 0x8F]);
        let original = keyboard.read_image().unwrap();
        keyboard.remember(original.clone());
        let caps = number_of(0x39);
        let copy = Remap::Key {
            usage: 0x06,
            modifiers: 1,
        };
        keyboard.remap(Layer::Alone, caps, Some(copy)).unwrap();
        keyboard.remap(Layer::WithFn, caps, Some(Remap::Media(0xE9))).unwrap();
        assert_eq!(fake.state().keys[0][12..16], [0, 1, 0, 6]);
        assert_eq!(fake.state().keys[1][12..16], [2, 0, 0, 0xE9]);
        let jobs = keyboard.read().unwrap().jobs;
        let others: Vec<_> = jobs.iter().filter(|job| job.job != Job::Own).collect();
        assert_eq!(others.len(), 2);
        assert_eq!(others[0].job, Job::Other(copy));
        assert_eq!(keyboard.put_back(&original).unwrap(), 2);
        keyboard.remap(Layer::Alone, caps, Some(Remap::Nothing)).unwrap();
        keyboard.remap(Layer::Alone, caps, None).unwrap();
        assert_eq!(keyboard.read_image().unwrap(), original);
        assert!(keyboard.remap(Layer::Alone, caps, Some(Remap::Mouse(4))).is_err());
    }

    #[test]
    fn a_missed_write_is_done_again_and_a_damaged_block_is_not_written() {
        let (mut keyboard, fake) = open([0, 0xCD]);
        fake.state().deaf = 1;
        keyboard.set_option(LIGHT_EFFECT, 102.into()).unwrap();
        assert_eq!(fake.state().writes, [4, 4]);
        fake.state().deaf = 9;
        assert!(keyboard.set_option(LIGHT_EFFECT, 103.into()).is_err());
        fake.state().writes.clear();
        fake.state().config[127] = 0;
        assert!(keyboard.read().is_err());
        assert!(keyboard.set_option(LIGHT_EFFECT, 103.into()).is_err());
        assert!(fake.state().writes.is_empty());
    }

    /// The receiver sends a block in several reports: one for each read of the transport.
    struct Radio(Answering<Fake>);

    impl Transport for Radio {
        fn can_write(&self, report_id: u8) -> bool {
            report_id == RECEIVER_REPORT
        }

        fn write(&mut self, report: &[u8]) -> Result<(), crate::transport::TransportError> {
            self.0.write(report)?;
            let mut state = self.0.state();
            let asked: Vec<Vec<u8>> = std::mem::take(&mut state.queue);
            for command in asked {
                assert_eq!(command, [0x44]);
                let packets: Vec<Vec<u8>> = state
                    .config
                    .chunks(CHUNK)
                    .enumerate()
                    .map(|(packet, chunk)| {
                        let mut answer = vec![RECEIVER_REPORT, 0x44, 10, packet as u8, chunk.len() as u8];
                        answer.extend(chunk);
                        answer.resize(19, 0);
                        answer.push(sum(&answer));
                        answer
                    })
                    .collect();
                state.queue = packets;
            }
            Ok(())
        }

        fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, crate::transport::TransportError> {
            if let Some(answer) = self.0.read(timeout)? {
                return Ok(Some(answer));
            }
            let mut state = self.0.state();
            Ok((!state.queue.is_empty()).then(|| state.queue.remove(0)))
        }
    }

    #[test]
    fn the_receiver_only_takes_the_lights_and_the_sleep() {
        let fake = Answering::new(fake([0, 0xCD]), by_receiver);
        let mut keyboard = Aula::with_pace(Radio(fake.clone()), Way::Receiver, Duration::ZERO).unwrap();
        let shown = keyboard.read().unwrap();
        assert!(shown.jobs.is_empty() && !shown.lights.unwrap().kinds().contains(&LightKind::Colours));
        keyboard.set_option(AUTO_SLEEP, 600.into()).unwrap();
        assert_eq!(fake.state().config[SLEEP], 20);
        assert_eq!(fake.state().writes.len(), 10);
        let red = Light::Ripple {
            colour: Rgb::new(250, 10, 0),
        };
        keyboard.set_light(&red).unwrap();
        let shown = Light::Ripple {
            colour: Rgb::new(255, 0, 0),
        };
        assert_eq!(keyboard.read().unwrap().light, Some(shown));
        assert!(keyboard.remap(Layer::Alone, 1, None).is_err());
        assert_eq!(keyboard.read_image().unwrap().pieces.len(), 1);
    }
}
