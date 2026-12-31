use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::thread;
use std::time::Duration;

use super::proto::{Message, Value};
use super::{
    BRIGHTNESS, KeptKeyboard, Live, PROFILE, Shown, accepted, colour_in, from_percent, merged, not_kept, refused,
    to_percent,
};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::KeyDepth;
use crate::razer::keys::number_of;
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

pub const WOOTING: u16 = 0x31E3;
pub const MAKER: &str = "Wooting";
/// Its output reports, by size.
pub const REPORTS: &[u8] = &[1, 2, 3, 4, 5, 6];
const SIZES: [usize; 6] = [32, 62, 254, 510, 1022, 2046];

const TIMEOUT: Duration = Duration::from_millis(500);
/// Between the steps of a change of profile, as Wootility does.
const SETTLE: Duration = Duration::from_millis(100);
const OK: u8 = 0x88;

/// The requests Rigsapp may send.
mod ask {
    pub const VERSION: u8 = 0x01;
    pub const SERIAL: u8 = 0x03;
    pub const SAVE_LIGHTS: u8 = 0x08;
    pub const PROFILE: u8 = 0x0B;
    pub const DEVICE: u8 = 0x13;
    pub const ACTIVATE: u8 = 0x17;
    /// Its own lights again, after colours of a program.
    pub const OWN_LIGHTS: u8 = 0x20;
    pub const BEGIN: u8 = 0x21;
    pub const COLOURS: u8 = 0x23;
    pub const MORE_COLOURS: u8 = 0x24;
    pub const RELOAD: u8 = 0x26;
    pub const BASE: u8 = 0x27;
    pub const DEPTHS: u8 = 0x31;
    pub const LIGHTS: u8 = 0x32;
    pub const GLOBAL: u8 = 0x33;
    pub const ADVANCED: u8 = 0x34;
    pub const SAVE_ADVANCED: u8 = 0x35;
    pub const NAME: u8 = 0x37;
    pub const RAPID: u8 = 0x3D;

    pub const ALL: [u8; 19] = [
        VERSION,
        SERIAL,
        SAVE_LIGHTS,
        PROFILE,
        DEVICE,
        ACTIVATE,
        OWN_LIGHTS,
        BEGIN,
        COLOURS,
        MORE_COLOURS,
        RELOAD,
        BASE,
        DEPTHS,
        LIGHTS,
        GLOBAL,
        ADVANCED,
        SAVE_ADVANCED,
        NAME,
        RAPID,
    ];
}

/// The colours of a program, shown until [`ask::OWN_LIGHTS`]: Wooting's RGB SDK, made for this.
const LIVE_COLOURS: u8 = 0x0B;
/// The report that holds them, and how many rows there are.
const LIVE_REPORT: usize = 5;
const LIVE_ROWS: usize = 6;

/// The blocks of a profile, and the global one: `(request, block to write)`.
const COLOURS: (u8, u8) = (ask::COLOURS, 0x0E);
const MORE_COLOURS: (u8, u8) = (ask::MORE_COLOURS, 0x0F);
const BASE: (u8, u8) = (ask::BASE, 0x11);
const DEPTHS: (u8, u8) = (ask::DEPTHS, 0x15);
const LIGHTS: (u8, u8) = (ask::LIGHTS, 0x16);
const GLOBAL: (u8, u8) = (ask::GLOBAL, 0x17);
const ADVANCED: (u8, u8) = (ask::ADVANCED, 0x18);
const RAPID: (u8, u8) = (ask::RAPID, 0x1D);
/// In the order Wootility sends them.
const OF_THE_LIGHTS: [(u8, u8); 3] = [LIGHTS, COLOURS, MORE_COLOURS];
const OF_A_PROFILE: [(u8, u8); 7] = [BASE, DEPTHS, RAPID, LIGHTS, COLOURS, MORE_COLOURS, ADVANCED];

const MAX_PROFILES: u8 = 4;
/// Where the global settings are in an [`Image`]; a profile's block is at `slot << 8 | request`.
const GLOBAL_PLACE: u32 = 0xFF00 | ask::GLOBAL as u32;

const COLUMNS: usize = 21;
const ROWS_A_PAGE: usize = 3;
/// How many keys share one Rapid Trigger setting, and one part of the advanced keys.
const A_GROUP: usize = 10;

const TRAVEL: u8 = 40;
const DEPTH_ZERO: u64 = 16384;

const TACHYON: &str = "tachyon";
const DEBOUNCE: &str = "debounce-filter";
const INVERT_NUM_LOCK: &str = "invert-num-lock";
const LIGHTS_SLEEP: &str = "lights-sleep";
const DIM_AFTER: &str = "lights-dim-minutes";
const OFF_AFTER: &str = "lights-off-minutes";
/// The keys that push each other out, by HID usage: A and D, W and S.
const OPPOSITES: [(&str, u8, u8); 2] = [("opposite-left-right", 0x04, 0x07), ("opposite-up-down", 0x1A, 0x16)];
/// What the keyboard's own numbers mean, by Rigsapp's: off, last pressed, first key, second key,
/// neither, both.
const OPPOSITE_MODES: [Option<u64>; 6] = [None, Some(4), Some(2), Some(3), Some(1), Some(0)];

const SOCD: u32 = 5;
const WAVE: u32 = 1;
const BREATH: u32 = 3;
const CYCLE: u32 = 4;
const ANALOG_BOMB: u32 = 9;

/// Where the keys are, by HID usage; 0: nothing. `(row, first column, usages)`
type Places = &'static [(u8, u8, &'static [u8])];

#[rustfmt::skip]
const FULL: Places = &[
    (0, 0, &[0x29, 0, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x48, 0x47]),
    (1, 0, &[0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x49, 0x4A, 0x4B,
             0x53, 0x54, 0x55, 0x56]),
    (2, 0, &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0x4C, 0x4D, 0x4E,
             0x5F, 0x60, 0x61, 0x57]),
    (3, 0, &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x32, 0x28, 0, 0, 0,
             0x5C, 0x5D, 0x5E]),
    (4, 0, &[0xE1, 0x64, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0, 0xE5, 0, 0x52, 0,
             0x59, 0x5A, 0x5B, 0x58]),
    (5, 0, &[0xE0, 0xE3, 0xE2, 0, 0, 0, 0x2C, 0, 0, 0, 0xE6, 0xE7, 0, 0xE4, 0x50, 0x51, 0x4F, 0, 0x62, 0x63]),
];

#[rustfmt::skip]
const EIGHTY: Places = &[
    (0, 0, &[0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0, 0x42, 0x43, 0x44, 0x45, 0, 0x46, 0x48]),
    (1, 0, &[0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0, 0x2A, 0x49, 0x4A]),
    (2, 0, &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0, 0x31, 0x4C, 0x4D]),
    (3, 0, &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x32, 0, 0x28]),
    (4, 0, &[0xE1, 0x64, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0, 0, 0xE5, 0x52]),
    (5, 0, &[0xE0, 0xE3, 0xE2, 0, 0, 0, 0x2C, 0, 0, 0, 0xE6, 0xE7, 0, 0, 0x50, 0x51, 0x4F]),
];

/// Its first row is the digits', the second one of the others.
#[rustfmt::skip]
const SIXTY: Places = &[
    (1, 0, &[0x29, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A]),
    (2, 0, &[0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31]),
    (3, 0, &[0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x32, 0x28]),
    (4, 0, &[0xE1, 0x64, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0, 0xE5]),
    (5, 0, &[0xE0, 0xE3, 0xE2, 0, 0, 0, 0x2C, 0, 0, 0, 0xE6, 0x65, 0xE4]),
];

/// The Fn key, which has no HID usage: `(row, column)`.
type FnKey = (u8, u8);

/// The recent keyboard with this USB product number; its last digit tells how it is plugged in.
fn model(product_id: u16) -> Option<(&'static str, Places, FnKey)> {
    Some(match product_id & 0xFFF0 {
        0x1230 => ("Two HE", FULL, (5, 12)),
        0x1310 => ("60HE", SIXTY, (5, 13)),
        0x1320 => ("60HE+", SIXTY, (5, 13)),
        0x1340 => ("60HE v2", SIXTY, (5, 13)),
        0x1400 => ("80HE", EIGHTY, (5, 12)),
        0x1410 => ("80HE+", EIGHTY, (5, 12)),
        _ => return None,
    })
}

pub fn is_known(product_id: u16) -> bool {
    model(product_id).is_some()
}

#[derive(Debug, Clone, Copy)]
struct Key {
    number: u8,
    usage: u8,
    row: u8,
    column: u8,
}

/// A block of a profile, and what to write in it.
type Page = ((u8, u8), Message);

impl Key {
    /// Its number in the blocks of depths.
    fn index(self) -> u8 {
        self.row << 5 | self.column
    }
}

/// How the keyboard counts depths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    /// Firmware before 2.13: 1/64 mm, in one byte.
    Coarse,
    /// 1/4096 mm from [`DEPTH_ZERO`].
    Fine,
}

impl Unit {
    /// A finer depth is never this small, and a coarse one never above a byte.
    fn of(raw: u64) -> Self {
        if raw <= 0xFF { Self::Coarse } else { Self::Fine }
    }

    fn raw(self, tenths: u8) -> u64 {
        let tenths = u64::from(tenths);
        match self {
            // 0.1 mm is 7 for the keyboard, though 6 is nearer.
            Self::Coarse => ((tenths * 64 + 5) / 10).clamp(7, 0xFF),
            // 4 mm is 16383 above zero: 0.3 mm is 1229, and 1.6 mm 6553, as in Wootility.
            Self::Fine => DEPTH_ZERO + (tenths * 16383 + 20) / 40,
        }
    }

    fn tenths(self, raw: u64) -> u8 {
        let (above, a_mm) = match self {
            Self::Coarse => (raw, 64),
            Self::Fine => (raw.saturating_sub(DEPTH_ZERO), 4096),
        };
        u8::try_from((above * 10 + a_mm / 2) / a_mm)
            .unwrap_or(TRAVEL)
            .min(TRAVEL)
    }

    /// Whether a key may act there. Wootility starts at 0.1 mm: less, or more than a whole press,
    /// is a number Rigsapp misreads.
    fn is_depth(self, raw: u64) -> bool {
        self.tenths(raw) >= 1 && raw <= self.raw(TRAVEL)
    }

    fn is_sensitivity(self, raw: u64) -> bool {
        let zero = if self == Self::Coarse { 0 } else { DEPTH_ZERO };
        raw > zero && raw <= self.raw(TRAVEL)
    }

    /// A coarse depth as Wootility writes it for a newer firmware: 96 becomes 22552.
    fn finer(raw: u64) -> u64 {
        DEPTH_ZERO + (raw * 16383 + 127) / 255
    }

    /// The field of the keys' depths, and how far a depth is above its key's number.
    fn place(self) -> (u32, u32) {
        match self {
            Self::Coarse => (2, 8),
            Self::Fine => (4, 16),
        }
    }
}

fn from_565(raw: u64) -> Rgb {
    let raw = u16::try_from(raw & 0xFFFF).unwrap_or_default();
    let part = |shift: u16, bits: u16| {
        let value = (raw >> shift) & ((1 << bits) - 1);
        let wide = value << (8 - bits) | value >> (2 * bits - 8);
        wide.to_le_bytes()[0]
    };
    Rgb::new(part(11, 5), part(5, 6), part(0, 5))
}

fn to_565(colour: Rgb) -> u64 {
    u64::from(colour.red >> 3) << 11 | u64::from(colour.green >> 2) << 5 | u64::from(colour.blue >> 3)
}

/// A Rapid Trigger setting as a group of keys holds it: its own values, or on or off.
type Rapid = Vec<(u32, Value)>;

const RAPID_OFF: (u32, Value) = (3, Value::Number(0));
/// On, as sensitive as the profile says, whether or not the profile turns it on for every key.
const RAPID_ON: (u32, Value) = (3, Value::Number(1));

pub struct Wooting<T> {
    transport: T,
    product_id: u16,
    keys: Vec<Key>,
    fn_key: u8,
    american: bool,
    serial: Option<String>,
    firmware: Option<String>,
    settle: Duration,
}

impl<T: Transport + Send> Wooting<T> {
    /// Asks the keyboard who it is.
    pub fn connect(transport: T, product_id: u16, serial: Option<String>) -> Result<Self, Error> {
        let (_, places, (row, column)) =
            model(product_id).ok_or_else(|| refused("this Wooting keyboard is not known"))?;
        let mut keyboard = Self {
            transport,
            product_id,
            keys: Vec::new(),
            fn_key: row << 5 | column,
            american: false,
            serial,
            firmware: None,
            settle: SETTLE,
        };
        if let Some(version) = keyboard.ask(ask::VERSION, [0; 2])? {
            let part = |at: usize| version.get(at).copied().unwrap_or_default();
            keyboard.firmware = Some(format!("{}.{}.{}", part(6), part(7), part(8)));
        }
        // 0: American keys, 1: European ones, 3 and 4: the same with the space bar in parts.
        let layout = keyboard
            .ask(ask::DEVICE, [0; 2])?
            .and_then(|answer| answer.get(9).copied());
        let european = matches!(layout, Some(1 | 4));
        keyboard.american = matches!(layout, Some(0 | 3));
        let there = |usage: u8| match usage {
            0 => false,
            0x64 | 0x32 => european,
            0x31 => !european,
            _ => true,
        };
        for &(row, first, usages) in places {
            for (column, &usage) in (first..).zip(usages) {
                if there(usage) {
                    keyboard.keys.push(Key {
                        number: number_of(usage),
                        usage,
                        row,
                        column,
                    });
                }
            }
        }
        Ok(keyboard)
    }

    /// For the tests.
    #[must_use]
    pub fn without_waiting(mut self) -> Self {
        self.settle = Duration::ZERO;
        self
    }

    /// Sends a request and returns its answer, from the first of `D1 DA`; `None`: this keyboard
    /// does not know it.
    fn ask(&mut self, request: u8, [slot, start]: [u8; 2]) -> Result<Option<Vec<u8>>, Error> {
        if !ask::ALL.contains(&request) {
            return Err(refused(format!("request {request:02X} is not one Rigsapp may send")));
        }
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.transport
            .send_feature(&[1, 0xD1, 0xDA, request, slot, 0, start, 0])?;
        // The keyboard also says things by itself.
        for _ in 0..32 {
            let Some(report) = self.transport.read(TIMEOUT)? else {
                return Err(silence());
            };
            if let Some([0xD1, 0xDA, command, status, ..]) = report.get(1..)
                && *command == request
            {
                return Ok((*status == OK).then(|| report[1..].to_vec()));
            }
        }
        Err(silence())
    }

    /// A request that changes something.
    fn tell(&mut self, request: u8, slot: u8) -> Result<(), Error> {
        match self.ask(request, [slot, 0])? {
            Some(_) => Ok(()),
            None => Err(refused(format!("the keyboard refused request {request:02X}"))),
        }
    }

    /// One block; `None`: this keyboard has none of this kind.
    fn block_part(&mut self, request: u8, slot: u8, start: u8) -> Result<Option<Message>, Error> {
        let Some(answer) = self.ask(request, [slot, start])? else {
            return Ok(None);
        };
        let short = Error::Malformed("a block of the keyboard is cut short");
        let Some(&[low, high]) = answer.get(4..6) else {
            return Err(short);
        };
        let len = usize::from(u16::from_le_bytes([low, high]));
        Message::read(answer.get(6..6 + len).ok_or(short)?).map(Some)
    }

    fn block(&mut self, (request, _): (u8, u8), slot: u8) -> Result<Option<Message>, Error> {
        let Some(mut whole) = self.block_part(request, slot, 0)? else {
            return Ok(None);
        };
        if request != ask::ADVANCED {
            return Ok(Some(whole));
        }
        // It comes in parts: each says how many keys there are in all.
        let total = whole.number_or_zero(3);
        let mut items = whole.messages(1)?;
        while (items.len() as u64) < total {
            let start = u8::try_from(items.len()).map_err(|_| Error::Malformed("too many advanced keys"))?;
            let more = self.block_part(request, slot, start)?.unwrap_or_default().messages(1)?;
            if more.is_empty() {
                return Err(Error::Malformed("the keyboard does not give all its advanced keys"));
            }
            items.extend(more);
        }
        whole = Message::default();
        for item in &items {
            whole.push_message(1, item);
        }
        Ok(Some(whole))
    }

    fn needed(&mut self, block: (u8, u8), slot: u8) -> Result<Message, Error> {
        self.block(block, slot)?
            .ok_or_else(|| refused("this keyboard does not have this setting"))
    }

    fn send_block(&mut self, command: u8, flags: u8, body: &[u8]) -> Result<(), Error> {
        let place = SIZES.iter().position(|size| body.len() + 6 <= *size);
        let (Some(place), Ok(len)) = (place, u16::try_from(body.len())) else {
            return Err(refused("this is more than the keyboard takes at once"));
        };
        let mut report = vec![0; SIZES[place] + 1];
        let [low, high] = len.to_le_bytes();
        report[..7].copy_from_slice(&[REPORTS[place], 0xD1, 0xDA, command, flags, low, high]);
        report[7..7 + body.len()].copy_from_slice(body);
        Ok(self.transport.write(&report)?)
    }

    /// Writes a whole block for good, unless it is already so, and reads it again.
    fn write_block(&mut self, block: (u8, u8), slot: u8, body: &Message) -> Result<bool, Error> {
        if OF_THE_LIGHTS.contains(&block) {
            return Ok(self.write_lights(slot, &[(block, body.clone())])? > 0);
        }
        if self
            .block(block, slot)?
            .as_ref()
            .is_some_and(|now| same(block, now, body))
        {
            return Ok(false);
        }
        let command = block.1;
        let kept = 1 | slot << 1;
        match block {
            GLOBAL => {
                if body.bytes().len() > SIZES[0] - 6 {
                    return Err(refused("this is more than the keyboard takes at once"));
                }
                self.send_block(command, kept, &body.bytes())?;
            }
            ADVANCED => {
                let items = body.messages(1)?;
                let parts: Vec<&[Message]> = if items.is_empty() {
                    vec![&[]]
                } else {
                    items.chunks(A_GROUP).collect()
                };
                for (part, some) in parts.iter().enumerate() {
                    let mut message = Message::default();
                    for item in *some {
                        message.push_message(1, item);
                    }
                    message.set_number(2, (part * A_GROUP) as u64);
                    message.set_number(3, items.len() as u64);
                    // The request below keeps them all.
                    self.send_block(command, slot << 1, &message.bytes())?;
                }
                self.tell(ask::SAVE_ADVANCED, slot)?;
            }
            _ => self.send_block(command, kept, &body.bytes())?,
        }
        self.check(block, slot, body)?;
        Ok(true)
    }

    /// Writes the light and the colours of a profile, together as Wootility does: those not in
    /// `wanted` as they are. Returns how many were different.
    fn write_lights(&mut self, slot: u8, wanted: &[Page]) -> Result<usize, Error> {
        let mut all = Vec::new();
        let mut changed = 0;
        for block in OF_THE_LIGHTS {
            let now = self.block(block, slot)?;
            let new = wanted.iter().find(|(known, _)| *known == block).map(|(_, body)| body);
            match (now, new) {
                (Some(now), Some(new)) if !same(block, &now, new) => {
                    changed += 1;
                    all.push((block, new.clone()));
                }
                (Some(now), _) => all.push((block, now)),
                (None, Some(_)) => return Err(refused("this keyboard does not have this setting")),
                (None, None) => {}
            }
        }
        if changed == 0 {
            return Ok(0);
        }
        for (block, body) in &all {
            self.send_block(block.1, slot << 1, &body.bytes())?;
        }
        self.tell(ask::SAVE_LIGHTS, slot)?;
        for (block, body) in &all {
            self.check(*block, slot, body)?;
        }
        Ok(changed)
    }

    /// Whether the keyboard now says what it was given.
    fn check(&mut self, block: (u8, u8), slot: u8, body: &Message) -> Result<(), Error> {
        match self.told(block, slot, body)? {
            None => Ok(()),
            Some(told) => Err(not_kept(&format!(
                "what was written ({:02X}): sent{}, told{told}",
                block.0,
                in_hex(&body.bytes())
            ))),
        }
    }

    /// Reads a block just written, which may take the keyboard a moment; what it says instead,
    /// if that is something else.
    fn told(&mut self, block: (u8, u8), slot: u8, wanted: &Message) -> Result<Option<String>, Error> {
        let mut now = None;
        for wait in [Duration::ZERO, self.settle, self.settle] {
            thread::sleep(wait);
            now = self.block(block, slot)?;
            if now.as_ref().is_some_and(|now| same(block, now, wanted)) {
                return Ok(None);
            }
        }
        Ok(Some(now.map_or(" nothing".to_owned(), |now| in_hex(&now.bytes()))))
    }

    fn slot(&mut self) -> Result<u8, Error> {
        let answer = self.ask(ask::PROFILE, [0; 2])?;
        answer
            .and_then(|answer| answer.get(6).copied())
            .filter(|slot| *slot < MAX_PROFILES)
            .ok_or(Error::Malformed("the keyboard does not say its profile"))
    }

    /// The profiles in use, from 0.
    fn slots(&mut self) -> Result<Vec<u8>, Error> {
        let mut slots = Vec::new();
        for slot in 0..MAX_PROFILES {
            let answer = self.ask(ask::NAME, [slot, 0])?;
            if answer.is_some_and(|answer| answer.get(4..6).is_some_and(|len| len != [0, 0])) {
                slots.push(slot);
            }
        }
        let active = self.slot()?;
        if !slots.contains(&active) {
            slots.push(active);
            slots.sort_unstable();
        }
        Ok(slots)
    }

    /// Rapid Trigger of each key that does not follow the profile, by the key's number there.
    fn rapid_keys(groups: &Message) -> Result<BTreeMap<u8, Rapid>, Error> {
        let mut keys = BTreeMap::new();
        for group in groups.messages(1)? {
            let mut rest = group.clone();
            rest.remove(1);
            for key in group.numbers(1)? {
                let key = u8::try_from(key).map_err(|_| Error::Malformed("a key's number is too big"))?;
                keys.insert(key, rest.0.clone());
            }
        }
        Ok(keys)
    }

    fn rapid_groups(keys: &BTreeMap<u8, Rapid>) -> Message {
        let mut kinds: Vec<(&Rapid, Vec<u64>)> = Vec::new();
        for (key, rapid) in keys {
            match kinds.iter_mut().find(|(known, _)| *known == rapid) {
                Some((_, keys)) => keys.push(u64::from(*key)),
                None => kinds.push((rapid, vec![u64::from(*key)])),
            }
        }
        let mut groups = Message::default();
        for (rapid, keys) in kinds {
            for keys in keys.chunks(A_GROUP) {
                let mut group = Message::default();
                group.push_packed(1, keys.iter().copied());
                group.0.extend(rapid.iter().cloned());
                groups.push_message(1, &group);
            }
        }
        groups
    }

    fn depth_keys(block: &Message) -> Result<BTreeMap<u8, u64>, Error> {
        let mut keys = BTreeMap::new();
        for (field, shift) in [Unit::Coarse.place(), Unit::Fine.place()] {
            for part in block.messages(field)? {
                for pair in part.numbers(1)? {
                    keys.insert(pair.to_le_bytes()[0], pair >> shift);
                }
            }
        }
        Ok(keys)
    }

    fn depth_block(unit: Unit, keys: &BTreeMap<u8, u64>) -> Message {
        let mut block = Message::default();
        if keys.is_empty() {
            return block;
        }
        let (field, shift) = unit.place();
        let pairs = keys.iter().map(|(key, raw)| raw << shift | u64::from(*key));
        // Each as this firmware itself writes it.
        let part = match unit {
            Unit::Coarse => {
                let mut part = Message::default();
                part.push_packed(1, pairs);
                part
            }
            Unit::Fine => Message::of_numbers(&pairs.map(|pair| (1, pair)).collect::<Vec<_>>()),
        };
        block.push_message(field, &part);
        block
    }

    fn state(&mut self, slot: u8) -> Result<Option<Depths>, Error> {
        let (Some(block), Some(depths)) = (self.block(BASE, slot)?, self.block(DEPTHS, slot)?) else {
            return Ok(None);
        };
        // Firmware before 2.10 has no such block: its keys follow the profile.
        let rapid = self.block(RAPID, slot)?;
        self.depths_of(block, &depths, rapid)
    }

    /// The depths that three blocks say, counted as this firmware writes them.
    fn depths_of(&self, block: Message, depths: &Message, rapid: Option<Message>) -> Result<Option<Depths>, Error> {
        let Some(base) = block.message(1)? else {
            return Ok(None);
        };
        let mut state = Depths {
            has_rapid: rapid.is_some(),
            rapid: Self::rapid_keys(&rapid.unwrap_or_default())?,
            unit: Unit::of(base.number_or_zero(1)),
            known: depths.0.iter().all(|(field, _)| matches!(field, 2 | 4)),
            keys: Self::depth_keys(depths)?,
            base,
            block,
        };
        if state.unit == Unit::Coarse && self.counts_finely() {
            state.refine();
        }
        Ok(Some(state))
    }

    /// Whether every depth makes sense: otherwise none is shown, and none is written.
    fn understands(&self, state: &Depths) -> bool {
        state.known
            && self.keys.iter().all(|key| {
                state.unit.is_depth(state.press(key.index()))
                    && state
                        .rapid_of(key.index())
                        .is_none_or(|raw| state.unit.is_sensitivity(raw))
            })
    }

    /// The blocks of depths as the keyboard gave them.
    fn told_depths(&mut self, slot: u8) -> Result<String, Error> {
        let mut told = format!(
            "depths not understood, firmware {}, profile {}",
            self.firmware.as_deref().unwrap_or("not told"),
            slot + 1
        );
        for block in [BASE, DEPTHS, RAPID] {
            let _ = write!(told, "; {:02X}:", block.0);
            match self.block(block, slot)? {
                Some(message) => told.push_str(&in_hex(&message.bytes())),
                None => told.push_str(" none"),
            }
        }
        Ok(told)
    }

    fn shown_depths(&self, state: &Depths) -> Vec<KeyDepth> {
        self.keys
            .iter()
            .map(|key| KeyDepth {
                key: key.number,
                press: state.unit.tenths(state.press(key.index())),
                rapid: state
                    .rapid_of(key.index())
                    .map_or(0, |raw| state.unit.tenths(raw).max(1)),
            })
            .collect()
    }

    /// The colour of every place, row by row; `None`: this keyboard keeps none.
    fn colours(&mut self, slot: u8) -> Result<Option<Vec<Vec<u64>>>, Error> {
        let mut rows = Vec::new();
        for page in [COLOURS, MORE_COLOURS] {
            let Some(page) = self.block(page, slot)? else {
                return Ok(None);
            };
            let page: Vec<Vec<u64>> = page
                .messages(1)?
                .iter()
                .map(|row| row.numbers(1))
                .collect::<Result<_, _>>()?;
            if page.len() != ROWS_A_PAGE || page.iter().any(|row| row.len() != COLUMNS) {
                return Ok(None);
            }
            rows.extend(page);
        }
        Ok(Some(rows))
    }

    /// The colour of most keys, and the others.
    fn light_of_keys(&self, rows: &[Vec<u64>]) -> (Rgb, Vec<(u8, Rgb)>) {
        let colours: Vec<(u8, u64)> = self
            .keys
            .iter()
            .map(|key| (key.number, rows[usize::from(key.row)][usize::from(key.column)]))
            .collect();
        let count = |colour: u64| colours.iter().filter(|(_, other)| *other == colour).count();
        let everywhere = colours
            .iter()
            .map(|(_, colour)| *colour)
            .max_by_key(|&colour| (count(colour), colour));
        let everywhere = everywhere.unwrap_or_default();
        let others = colours.iter().filter(|(_, colour)| *colour != everywhere);
        (
            from_565(everywhere),
            others.map(|&(key, colour)| (key, from_565(colour))).collect(),
        )
    }

    fn light(&self, core: &Message, rows: &[Vec<u64>]) -> Result<Option<Light>, Error> {
        if core.message(1)?.unwrap_or_default().number_or_zero(1) == 0 {
            return Ok(Some(Light::Off));
        }
        let layers = core.message(4)?.unwrap_or_default().messages(1)?;
        let mut moving = layers.iter().filter(|layer| !layer.has(ANALOG_BOMB));
        let layer = moving.next();
        if moving.next().is_some() {
            return Ok(None);
        }
        let (everywhere, keys) = self.light_of_keys(rows);
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        let Some(layer) = layer else {
            return Ok(Some(Light::Colours { everywhere, keys }));
        };
        Ok(if let Some(wave) = layer.message(WAVE)? {
            Some(Light::Wave {
                period_ms,
                brightness,
                direction: match wave.number_or_zero(3) {
                    0 => Direction::Left,
                    1 => Direction::Right,
                    2 => Direction::Up,
                    _ => Direction::Down,
                },
            })
        } else if layer.has(BREATH) {
            Some(Light::Breathing {
                colour: everywhere,
                period_ms,
                brightness,
            })
        } else if layer.has(CYCLE) {
            Some(Light::Cycle { period_ms, brightness })
        } else {
            None
        })
    }

    fn lights() -> Lights {
        Lights::of_kinds(
            &[
                LightKind::Off,
                LightKind::Colours,
                LightKind::Breathing,
                LightKind::Cycle,
                LightKind::Wave,
            ],
            Vec::new(),
        )
    }

    /// The pages of colours with these.
    fn painted(&mut self, slot: u8, everywhere: Rgb, some: &[(u8, Rgb)]) -> Result<Vec<Page>, Error> {
        let mut rows = self
            .colours(slot)?
            .ok_or_else(|| refused("this keyboard keeps no colours"))?;
        for row in &mut rows {
            row.fill(to_565(everywhere));
        }
        for (number, colour) in some {
            let key = self.keys.iter().find(|key| key.number == *number);
            let key = key.ok_or_else(|| refused("this keyboard has no such key"))?;
            rows[usize::from(key.row)][usize::from(key.column)] = to_565(*colour);
        }
        let pages = [COLOURS, MORE_COLOURS].into_iter().zip(rows.chunks(ROWS_A_PAGE));
        Ok(pages
            .map(|(page, rows)| {
                let mut message = Message::default();
                for row in rows {
                    let mut packed = Message::default();
                    packed.push_packed(1, row.iter().copied());
                    message.push_message(1, &packed);
                }
                (page, message)
            })
            .collect())
    }

    /// The matrix numbers of two opposite keys.
    fn pair(&self, (_, first, second): (&str, u8, u8)) -> Option<(u8, u8)> {
        let index = |usage: u8| self.keys.iter().find(|key| key.usage == usage).map(|key| key.index());
        Some((index(first)?, index(second)?))
    }

    /// What the advanced keys do with a pair, as [`OPPOSITE_MODES`] numbers it; `None`: something
    /// Rigsapp leaves alone.
    fn opposite(items: &[Message], (first, second): (u8, u8)) -> Result<Option<i32>, Error> {
        let mut found = Some(0);
        for item in items {
            if item.number_or_zero(9) != 0 {
                continue;
            }
            let key = item.number_or_zero(8);
            let socd = item.message(SOCD)?;
            let other = socd.as_ref().map(|socd| socd.number_or_zero(1));
            let (first, second) = (u64::from(first), u64::from(second));
            let turned = (key, other) == (second, Some(first));
            if (key, other) == (first, Some(second)) || turned {
                let mode = match (socd.map_or(0, |socd| socd.number_or_zero(2)), turned) {
                    (2, true) => 3,
                    (3, true) => 2,
                    (mode, _) => mode,
                };
                let place = OPPOSITE_MODES.iter().position(|known| *known == Some(mode));
                found = place.and_then(|place| i32::try_from(place).ok());
            } else if key == first || key == second {
                return Ok(None);
            }
        }
        Ok(found)
    }

    fn set_opposite(&mut self, slot: u8, pair: (u8, u8), wanted: usize) -> Result<(), Error> {
        let (first, second) = (u64::from(pair.0), u64::from(pair.1));
        let mut items = self.needed(ADVANCED, slot)?.messages(1)?;
        if Self::opposite(&items, pair)?.is_none() {
            return Err(refused("these keys already do something else, set in Wootility"));
        }
        items.retain(|item| {
            let key = item.number_or_zero(8);
            item.number_or_zero(9) != 0 || (key != first && key != second)
        });
        if let Some(mode) = OPPOSITE_MODES[wanted] {
            let mut item = Message::default();
            item.push_message(SOCD, &Message::of_numbers(&[(1, second), (2, mode), (3, 0)]));
            item.set_number(8, first);
            item.set_number(9, 0);
            items.push(item);
        }
        let mut whole = Message::default();
        for item in &items {
            whole.push_message(1, item);
        }
        self.write_block(ADVANCED, slot, &whole)?;
        Ok(())
    }

    fn options(&mut self, slot: u8) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        let slots = self.slots()?;
        if slots.len() > 1 {
            let slots: Vec<i32> = slots.into_iter().map(|slot| i32::from(slot) + 1).collect();
            options.push(DeviceOption::choice(PROFILE, slots, i32::from(slot) + 1));
        }
        if let Some(base) = self.block(BASE, slot)?.unwrap_or_default().message(1)? {
            options.push(DeviceOption::switch(TACHYON, base.is_on(5)));
        }
        if let Some(items) = self.block(ADVANCED, slot)? {
            let items = items.messages(1)?;
            for opposite in OPPOSITES {
                let Some(pair) = self.pair(opposite) else {
                    continue;
                };
                if let Some(mode) = Self::opposite(&items, pair)? {
                    options.push(DeviceOption::choice(opposite.0, [0, 1, 2, 3, 4, 5], mode));
                }
            }
        }
        if let Some(core) = self.block(LIGHTS, slot)? {
            let raw = core.message(1)?.unwrap_or_default().number_or_zero(1);
            let raw = u8::try_from(raw).unwrap_or(u8::MAX);
            options.push(DeviceOption::range(BRIGHTNESS, (0, 100, 1), to_percent(raw)));
        }
        if let Some(global) = self.block(GLOBAL, 0)? {
            if let Some(sleep) = global.message(1)? {
                options.push(DeviceOption::switch(LIGHTS_SLEEP, sleep.is_on(3)));
                for (id, field) in [(DIM_AFTER, 1), (OFF_AFTER, 2)] {
                    let minutes = i32::try_from(sleep.number_or_zero(field)).unwrap_or(0);
                    // Wootility's own limits are not documented.
                    if (1..=60).contains(&minutes) {
                        options.push(DeviceOption::range(id, (1, 60, 1), minutes));
                    }
                }
            }
            options.push(DeviceOption::switch(INVERT_NUM_LOCK, global.is_on(2)));
            options.push(DeviceOption::switch(DEBOUNCE, global.is_on(3)));
        }
        Ok(options)
    }

    fn activate(&mut self, slot: u8) -> Result<(), Error> {
        if self.slot()? == slot {
            return Ok(());
        }
        self.tell(ask::BEGIN, 0)?;
        self.tell(ask::ACTIVATE, slot)?;
        thread::sleep(self.settle);
        self.tell(ask::RELOAD, slot)?;
        thread::sleep(self.settle);
        if self.slot()? == slot {
            Ok(())
        } else {
            Err(refused("the keyboard stayed on its profile"))
        }
    }

    fn known_depths(&mut self, slot: u8) -> Result<Depths, Error> {
        let state = self
            .state(slot)?
            .ok_or_else(|| refused("this keyboard does not give its depths"))?;
        if self.understands(&state) {
            Ok(state)
        } else {
            Err(refused(
                "the depths of this keyboard are not understood: they stay as they are",
            ))
        }
    }

    /// Writes what is different; returns how many blocks were.
    fn write_depths(&mut self, slot: u8, state: Depths) -> Result<usize, Error> {
        let mut changed = 0;
        if state.has_rapid {
            let groups = Self::rapid_groups(&state.rapid);
            let most = if self.counts_finely() { 30 } else { 10 };
            if groups.0.len() > most {
                return Err(refused(
                    "too many different Rapid Trigger settings for this keyboard: give more keys the same one",
                ));
            }
            changed += usize::from(self.write_block(RAPID, slot, &groups)?);
        }
        let mut block = state.block;
        block.set_message(1, &state.base);
        changed += usize::from(self.write_block(BASE, slot, &block)?);
        let depths = Self::depth_block(state.unit, &state.keys);
        changed += usize::from(self.write_block(DEPTHS, slot, &depths)?);
        Ok(changed)
    }

    /// Through all the depths: they are in the same block, and may have to be counted anew.
    fn change_base(&mut self, slot: u8, change: impl FnOnce(&mut Message)) -> Result<(), Error> {
        let mut state = self.known_depths(slot)?;
        change(&mut state.base);
        self.write_depths(slot, state)?;
        Ok(())
    }

    fn change_brightness(&mut self, slot: u8, raw: u8) -> Result<(), Error> {
        let mut core = self.needed(LIGHTS, slot)?;
        let mut base = core.message(1)?.unwrap_or_default();
        base.set_number(1, u64::from(raw));
        core.set_message(1, &base);
        self.write_block(LIGHTS, slot, &core)?;
        Ok(())
    }

    fn change_global(&mut self, change: impl FnOnce(&mut Message) -> Result<(), Error>) -> Result<(), Error> {
        let mut global = self.needed(GLOBAL, 0)?;
        change(&mut global)?;
        self.write_block(GLOBAL, 0, &global)?;
        Ok(())
    }
}

fn in_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, " {byte:02X}");
        text
    })
}

/// The depths of a profile: the general ones, and those of the keys that have their own.
struct Depths {
    /// The whole block of `base`.
    block: Message,
    base: Message,
    unit: Unit,
    /// Whether every part of the keys' depths is one Rigsapp knows.
    known: bool,
    keys: BTreeMap<u8, u64>,
    rapid: BTreeMap<u8, Rapid>,
    has_rapid: bool,
}

impl Depths {
    fn press(&self, index: u8) -> u64 {
        self.keys
            .get(&index)
            .copied()
            .unwrap_or_else(|| self.base.number_or_zero(1))
    }

    /// Counts everything the finer way. Depths that make no sense stay so.
    fn refine(&mut self) {
        let finer = |message: &mut Message, field: u32| {
            if let Some(raw @ 1..=0xFF) = message.number(field) {
                message.set_number(field, Unit::finer(raw));
            }
        };
        if !self.keys.values().all(|raw| (1..=0xFF).contains(raw)) {
            return;
        }
        finer(&mut self.base, 1);
        finer(&mut self.base, 4);
        for raw in self.keys.values_mut() {
            *raw = Unit::finer(*raw);
        }
        for (field, value) in self.rapid.values_mut().flatten() {
            if *field == 2
                && let Value::Bytes(bytes) = value
                && let Ok(mut config) = Message::read(bytes)
            {
                finer(&mut config, 1);
                finer(&mut config, 2);
                *bytes = config.bytes();
            }
        }
        self.unit = Unit::Fine;
    }

    /// `None`: this key has no Rapid Trigger.
    fn rapid_of(&self, index: u8) -> Option<u64> {
        let own = self.rapid.get(&index);
        let config = own.and_then(|own| {
            own.iter().find_map(|(field, value)| match value {
                Value::Bytes(bytes) if *field == 2 => Message::read(bytes).ok()?.number(1),
                _ => None,
            })
        });
        if config.is_some() {
            return config;
        }
        let off = own.is_some_and(|own| own.is_empty() || own.contains(&RAPID_OFF));
        let on = own.is_some_and(|own| own.contains(&RAPID_ON));
        (on || !off && self.base.is_on(3)).then(|| self.base.number_or_zero(4))
    }
}

/// Whether two blocks say the same: the keyboard may write one in another way.
fn same((request, _): (u8, u8), one: &Message, other: &Message) -> bool {
    type Read = Wooting<crate::hid_transport::HidTransport>;
    match request {
        ask::DEPTHS => matches!((Read::depth_keys(one), Read::depth_keys(other)), (Ok(one), Ok(other)) if one == other),
        ask::RAPID => matches!((Read::rapid_keys(one), Read::rapid_keys(other)), (Ok(one), Ok(other)) if one == other),
        ask::COLOURS | ask::MORE_COLOURS => {
            let rows = |page: &Message| -> Result<Vec<Vec<u64>>, Error> {
                page.messages(1)?.iter().map(|row| row.numbers(1)).collect()
            };
            matches!((rows(one), rows(other)), (Ok(one), Ok(other)) if one == other)
        }
        _ => plain(one) == plain(other),
    }
}

/// A message without its zeros, which may be left out; the messages in it too.
fn plain(message: &Message) -> Vec<(u32, Value)> {
    message
        .0
        .iter()
        .filter(|(_, value)| *value != Value::Number(0))
        .map(|(field, value)| {
            let value = match value {
                Value::Bytes(bytes) => match Message::read(bytes) {
                    Ok(inner) if inner.bytes() == *bytes => Value::Bytes(Message(plain(&inner)).bytes()),
                    _ => value.clone(),
                },
                _ => value.clone(),
            };
            (*field, value)
        })
        .collect()
}

impl<T: Transport + Send> KeptKeyboard for Wooting<T> {
    fn maker(&self) -> &'static str {
        MAKER
    }

    fn name(&self) -> &str {
        model(self.product_id).map_or("Keyboard", |(name, ..)| name)
    }

    fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    fn firmware(&self) -> Option<&str> {
        self.firmware.as_deref()
    }

    fn can_change(&self) -> bool {
        self.counts_finely()
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let slot = self.slot()?;
        let options = self.options(slot)?;
        let state = self.state(slot)?.filter(|state| self.understands(state));
        let trouble = match state {
            Some(_) => None,
            None => Some(self.told_depths(slot)?),
        };
        let depths = state.map(|state| self.shown_depths(&state));
        let (mut lights, mut light) = (None, None);
        if let Some(core) = self.block(LIGHTS, slot)?
            && let Some(rows) = self.colours(slot)?
        {
            light = self.light(&core, &rows)?;
            let mut all = Self::lights();
            all.keys = self.keys.iter().map(|key| key.number).collect();
            all.country = self.american.then_some(1);
            lights = Some(all);
        }
        Ok(Shown {
            options,
            travel: if depths.is_some() { TRAVEL } else { 0 },
            depths: depths.unwrap_or_default(),
            lights,
            light,
            jobs: Vec::new(),
            trouble,
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let slot = self.slot()?;
        let number = accepted(&self.options(slot)?, id, value)?;
        let raw = u64::try_from(number).unwrap_or_default();
        if let Some(opposite) = OPPOSITES.into_iter().find(|(known, ..)| *known == id) {
            let pair = self
                .pair(opposite)
                .ok_or_else(|| refused("this keyboard lacks these keys"))?;
            return self.set_opposite(slot, pair, usize::try_from(number).unwrap_or_default());
        }
        match id {
            PROFILE => self.activate(u8::try_from(number - 1).unwrap_or_default()),
            TACHYON => self.change_base(slot, |base| base.set_number(5, raw)),
            BRIGHTNESS => self.change_brightness(slot, from_percent(number)),
            INVERT_NUM_LOCK => self.change_global(|global| {
                global.set_number(2, raw);
                Ok(())
            }),
            DEBOUNCE => self.change_global(|global| {
                global.set_number(3, raw);
                Ok(())
            }),
            _ => {
                let field = match id {
                    DIM_AFTER => 1,
                    OFF_AFTER => 2,
                    _ => 3,
                };
                self.change_global(|global| {
                    let mut sleep = global.message(1)?.unwrap_or_default();
                    sleep.set_number(field, raw);
                    global.set_message(1, &sleep);
                    Ok(())
                })
            }
        }
    }

    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        let slot = self.slot()?;
        let mut state = self.known_depths(slot)?;
        let Some(wanted) = wanted else {
            state.keys.clear();
            state.rapid.clear();
            self.write_depths(slot, state)?;
            return Ok(());
        };
        let now = self.shown_depths(&state);
        let all = merged(&now, wanted, TRAVEL, 1)?;
        let first = all.first().ok_or_else(|| refused("this keyboard has no known key"))?;
        let uniform = all
            .iter()
            .all(|key| (key.press, key.rapid) == (first.press, first.rapid));
        if uniform || !state.has_rapid {
            if all.iter().any(|key| key.rapid != first.rapid) {
                return Err(refused(
                    "with this firmware, Rapid Trigger is the same for every key; Wootility can update it",
                ));
            }
            // Finer steps than those shown stay, unless they are what changes.
            if now.iter().zip(&all).any(|(before, after)| before.rapid != after.rapid) {
                state.base.set_number(3, u64::from(first.rapid != 0));
                if first.rapid != 0 {
                    state.base.set_number(4, state.unit.raw(first.rapid));
                }
                state.rapid.clear();
            }
        }
        if uniform {
            if now.iter().zip(&all).any(|(before, after)| before.press != after.press) {
                state.base.set_number(1, state.unit.raw(first.press));
                state.keys.clear();
            }
        } else {
            let base = state.base.number_or_zero(1);
            for ((key, before), after) in self.keys.iter().zip(&now).zip(&all) {
                if before.press != after.press {
                    match state.unit.raw(after.press) {
                        raw if raw == base => state.keys.remove(&key.index()),
                        raw => state.keys.insert(key.index(), raw),
                    };
                }
            }
            if state.has_rapid {
                self.set_rapid(&mut state, &now, &all);
            }
        }
        self.write_depths(slot, state)?;
        Ok(())
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        let mut lights = Self::lights();
        lights.keys = self.keys.iter().map(|key| key.number).collect();
        if !lights.accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let slot = self.slot()?;
        if *light == Light::Off {
            return self.change_brightness(slot, 0);
        }
        let mut core = self.needed(LIGHTS, slot)?;
        let mut base = core.message(1)?.unwrap_or_default();
        if base.number_or_zero(1) == 0 {
            base.set_number(1, 255);
            core.set_message(1, &base);
        }
        let known = core.message(4)?.unwrap_or_default().messages(1)?;
        let kept = |field: u32| -> Result<Message, Error> {
            let same = known.iter().find(|layer| layer.has(field));
            Ok(same
                .map(|layer| layer.message(field))
                .transpose()?
                .flatten()
                .unwrap_or_default())
        };
        let mut layers = Message::default();
        let moving = match light {
            Light::Wave { direction, .. } => {
                let mut wave = kept(WAVE)?;
                if wave.number_or_zero(2) == 0 {
                    wave = Message::of_numbers(&[(1, 0), (2, 16), (3, 0)]);
                }
                wave.set_number(
                    3,
                    match direction {
                        Direction::Left => 0,
                        Direction::Up => 2,
                        Direction::Down => 3,
                        Direction::Right | Direction::Outwards => 1,
                    },
                );
                Some((WAVE, wave))
            }
            Light::Breathing { .. } => {
                let mut breath = kept(BREATH)?;
                if breath.number_or_zero(1) == 0 {
                    breath = Message::of_numbers(&[(1, 15), (3, 0)]);
                }
                Some((BREATH, breath))
            }
            Light::Cycle { .. } => {
                let mut cycle = kept(CYCLE)?;
                if cycle.number_or_zero(2) == 0 {
                    cycle = Message::of_numbers(&[(1, 0), (2, 48)]);
                }
                Some((CYCLE, cycle))
            }
            _ => None,
        };
        for (field, effect) in moving
            .into_iter()
            .chain([(ANALOG_BOMB, Message::of_numbers(&[(1, 127), (2, 0)]))])
        {
            let mut layer = Message::default();
            layer.push_message(field, &effect);
            layers.push_message(1, &layer);
        }
        core.set_message(4, &layers);
        let mut wanted = match light {
            Light::Colours { everywhere, keys } => self.painted(slot, *everywhere, keys)?,
            Light::Breathing { colour, .. } => self.painted(slot, *colour, &[])?,
            _ => Vec::new(),
        };
        wanted.push((LIGHTS, core));
        self.write_lights(slot, &wanted)?;
        Ok(())
    }

    fn live(&self) -> Option<Live> {
        let keys = self.keys.iter().map(|key| key.number).collect();
        self.can_change().then(|| Live::drawn(keys, 50))
    }

    fn lend(&mut self) -> Result<(), Error> {
        self.tell(ask::BEGIN, 0)
    }

    fn show_live(&mut self, _: &Light, picture: &[(u8, Rgb)], before: &[(u8, Rgb)]) -> Result<(), Error> {
        if picture == before {
            return Ok(());
        }
        let mut report = vec![0; SIZES[LIVE_REPORT - 1] + 1];
        report[..4].copy_from_slice(&[LIVE_REPORT as u8, 0xD1, 0xDA, LIVE_COLOURS]);
        let mut put = |row: u8, column: u8, colour: Rgb| {
            let at = 4 + 2 * (usize::from(row) * COLUMNS + usize::from(column));
            let [low, high, ..] = to_565(colour).to_le_bytes();
            report[at..at + 2].copy_from_slice(&[low, high]);
        };
        // The Fn key has no number: it goes with its neighbour.
        let (fn_row, fn_column) = (self.fn_key >> 5, self.fn_key & 0x1F);
        let mut beside = None;
        for key in self.keys.iter().filter(|key| usize::from(key.row) < LIVE_ROWS) {
            let Some(colour) = colour_in(picture, key.number) else {
                continue;
            };
            put(key.row, key.column, colour);
            if key.row == fn_row && key.column < fn_column {
                beside = Some(colour);
            }
        }
        if let Some(colour) = beside {
            put(fn_row, fn_column, colour);
        }
        Ok(self.transport.write(&report)?)
    }

    fn take_back(&mut self, _own: &Image) -> Result<(), Error> {
        self.tell(ask::OWN_LIGHTS, 0)
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = Vec::new();
        for slot in self.slots()? {
            for block in OF_A_PROFILE {
                if let Some(message) = self.block(block, slot)? {
                    pieces.push((u32::from(slot) << 8 | u32::from(block.0), message.bytes()));
                }
            }
        }
        if let Some(message) = self.block(GLOBAL, 0)? {
            pieces.push((GLOBAL_PLACE, message.bytes()));
        }
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let slots = self.slots()?;
        let mut wanted = Vec::new();
        for (place, bytes) in &image.pieces {
            let message = Message::read(bytes)?;
            if *place == GLOBAL_PLACE {
                wanted.push((GLOBAL, 0, message));
                continue;
            }
            let block = OF_A_PROFILE
                .into_iter()
                .find(|(request, _)| u32::from(*request) == place & 0xFF);
            let slot = u8::try_from(place >> 8).ok().filter(|slot| slots.contains(slot));
            let (Some(block), Some(slot)) = (block, slot) else {
                return Err(refused("this backup has a profile this keyboard does not have"));
            };
            wanted.push((block, slot, message));
        }
        let mut changed = 0;
        for slot in slots {
            let (its, others): (Vec<_>, Vec<_>) = wanted
                .into_iter()
                .partition(|(block, known, _)| *known == slot && *block != GLOBAL);
            wanted = others;
            let find = |block| {
                its.iter()
                    .find(|(known, ..)| *known == block)
                    .map(|(.., body)| body.clone())
            };
            // A backup from before an update of the keyboard: its depths are counted the new way.
            let mut older = None;
            if self.counts_finely()
                && let (Some(base), Some(depths)) = (find(BASE), find(DEPTHS))
                && Unit::of(base.message(1)?.unwrap_or_default().number_or_zero(1)) == Unit::Coarse
            {
                older = self.depths_of(base, &depths, find(RAPID))?;
                if !older.as_ref().is_some_and(|older| self.understands(older)) {
                    return Err(refused("the depths of this backup are not understood"));
                }
            }
            let refined = older.is_some();
            if let Some(older) = older {
                changed += self.write_depths(slot, older)?;
            }
            let mut lights = Vec::new();
            for (block, _, message) in its {
                if OF_THE_LIGHTS.contains(&block) {
                    lights.push((block, message));
                } else if !(refined && [BASE, DEPTHS, RAPID].contains(&block)) {
                    changed += usize::from(self.write_block(block, slot, &message)?);
                }
            }
            changed += self.write_lights(slot, &lights)?;
        }
        for (block, slot, message) in wanted {
            changed += usize::from(self.write_block(block, slot, &message)?);
        }
        Ok(changed)
    }
}

impl<T: Transport + Send> Wooting<T> {
    /// From 2.13: depths are finer, and the keyboard takes thirty groups instead of ten.
    fn counts_finely(&self) -> bool {
        let mut parts = self.firmware.as_deref().unwrap_or_default().split('.');
        let mut part = || {
            parts
                .next()
                .and_then(|part| part.parse::<u8>().ok())
                .unwrap_or_default()
        };
        (part(), part()) >= (2, 13)
    }

    /// Gives each changed key its Rapid Trigger, and leaves the others as they work now.
    fn set_rapid(&self, state: &mut Depths, now: &[KeyDepth], all: &[KeyDepth]) {
        // The keys' groups count without the profile's own switch, if some already do.
        let turned_on =
            !state.base.is_on(3) && now.iter().all(|key| key.rapid == 0) && all.iter().any(|key| key.rapid != 0);
        if turned_on {
            let without = self.keys.iter().zip(all).filter(|(_, key)| key.rapid == 0);
            for index in without.map(|(key, _)| key.index()).chain([self.fn_key]) {
                state.rapid.insert(index, vec![RAPID_OFF]);
            }
            state.base.set_number(3, 1);
        }
        for ((key, before), after) in self.keys.iter().zip(now).zip(all) {
            if before.rapid == after.rapid {
                continue;
            }
            let mut config = Message::of_numbers(&[(1, state.unit.raw(after.rapid))]);
            let own = state.rapid.get(&key.index()).cloned().unwrap_or_default();
            let known = own.iter().find_map(|(field, value)| match value {
                Value::Bytes(bytes) if *field == 2 => Message::read(bytes).ok(),
                _ => None,
            });
            // Whether it works all along the press stays as it was.
            if let Some(known) = known
                && let Some(continuous) = known.number(3)
            {
                config.set_number(3, continuous);
            }
            let rapid = match after.rapid {
                0 => RAPID_OFF,
                _ => (2, Value::Bytes(config.bytes())),
            };
            state.rapid.insert(key.index(), vec![rapid]);
        }
    }
}
