//! 8BitDo's Ultimate 2 Wireless, by its cable or its receiver, on "X" (Windows): a record of 1592
//! bytes with three profiles, read and written by parts, then saved. The profile in use is
//! chosen on the controller; when none is, the first is set, ready for the profile button.
//!
//! Left out: macros, turbo, several buttons at once, names. The other models are left out too:
//! the Ultimate Bluetooth and 2.4G answer only after a switch to another mode, or in the
//! collection that Windows plays with, the format of the Pro 2 and Pro 3 was never checked on a
//! real one, and the Ultimate 2C has no settings on the PC.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{BUTTON, PERCENT, SIDES, ends, percent, press, units};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::field::Field;
use crate::small_makers::{Layout, Link, PROFILE, SmallMouse, silence};
use crate::transport::Transport;

pub const EIGHTBITDO: u16 = 0x2DC8;
pub const REPORT: u8 = 0x81;
const BY_CABLE: u16 = 0x310B;
const RECEIVER: u16 = 0x6013;
/// What the controller calls itself.
const ULTIMATE_2: u16 = 0x6012;

/// The usage page of its own collection.
pub fn page_of(product: u16) -> Option<u16> {
    match product {
        BY_CABLE => Some(0xFF7A),
        RECEIVER => Some(0xFFA0),
        _ => None,
    }
}

const LEN: usize = 64;
const CHUNK: usize = 45;
const HEADER: usize = 18;

const WRITE: u16 = 1;
const READ: u16 = 2;
const SAVE: u16 = 6;
const PLAYING: u16 = 7;
const SET_THEME: u16 = 0x40;
const THEME: u16 = 0x41;
const WHO: u16 = 0x100;
const SAVE_KEY: u16 = 0x123;
/// Asks the receiver for the controller behind it.
const BEHIND: [u8; 7] = [REPORT, 4, 0x21, 1, 0, 0, 6];

const RECORD: usize = 1592;
/// The macros of the three profiles, never written.
const MACROS: std::ops::Range<usize> = 500..1148;
/// The names, then what follows: never the state of the controller.
const NAMES: usize = 20;

fn may_write(at: usize, len: usize) -> bool {
    let end = at + len;
    (end <= 12 || at >= NAMES) && end <= RECORD && (end <= MACROS.start || at >= MACROS.end)
}

/// A part of the record is used only when it starts with this.
const ON: [u8; 4] = 0x2020_0911u32.to_le_bytes();
const OFF: [u8; 4] = 0x2019_0000u32.to_le_bytes();

/// Places of Rigsapp's own: the profile shown, then the theme of the lights with the colours of
/// each, together.
const SHOWN: (u32, usize) = (0x8000, 1);
const IN_LIGHTS: (u32, usize) = (0x9000, 1 + LIGHTS_LEN);
const LIGHTS_LEN: usize = 12 + 16 + 100;

fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |crc, byte| {
        (0..8).fold(crc ^ u16::from(*byte), |crc, _| {
            if crc & 1 == 0 { crc >> 1 } else { crc >> 1 ^ 0xA001 }
        })
    })
}

pub struct EightBitDo<T: Transport> {
    transport: T,
    is_receiver: bool,
    slot: usize,
    settle: Duration,
}

impl<T: Transport> EightBitDo<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            is_receiver: product == RECEIVER,
            slot: 0,
            settle: Duration::from_millis(100),
        }
    }

    fn send(&mut self, command: u16, sub: u16, at: usize, len: usize, data: &[u8]) -> Result<(), Error> {
        let is_allowed = match command {
            READ => at + len <= RECORD,
            WRITE => may_write(at, len) && len == data.len(),
            SAVE => sub == SAVE_KEY,
            PLAYING => sub <= 1,
            SET_THEME => (theme::DYNAMIC..=theme::OFF).contains(&sub),
            THEME | WHO => true,
            _ => false,
        };
        if !is_allowed || len > CHUNK {
            return Err(Error::Refused(
                "this message is never sent to this controller".to_owned(),
            ));
        }
        let mut report = vec![0; LEN];
        report[..2].copy_from_slice(&[REPORT, 4]);
        report[HEADER..HEADER + data.len()].copy_from_slice(data);
        // A read gives the sum of the room it leaves.
        let sum = if len == 0 {
            0
        } else {
            crc(&report[HEADER..HEADER + len])
        };
        for (index, value) in [command, sub, len as u16, sum].into_iter().enumerate() {
            report[2 + 2 * index..4 + 2 * index].copy_from_slice(&value.to_le_bytes());
        }
        let total = if matches!(command, READ | WRITE) { RECORD } else { 0 };
        report[10..14].copy_from_slice(&(total as u32).to_le_bytes());
        report[14..18].copy_from_slice(&(at as u32).to_le_bytes());
        Ok(self.transport.write(&report)?)
    }

    /// The next answer that starts like this.
    fn next(&mut self, start: &[u8], wait: Duration) -> Result<Option<Vec<u8>>, Error> {
        let until = Instant::now() + wait;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match self.transport.read(left)? {
                Some(report) if report.len() >= HEADER && report.starts_with(start) => return Ok(Some(report)),
                Some(_) => {}
                None => break,
            }
        }
        Ok(None)
    }

    fn ask(&mut self, command: u16, sub: u16, at: usize, len: usize, data: &[u8]) -> Result<Vec<u8>, Error> {
        let [low, high] = command.to_le_bytes();
        for _ in 0..3 {
            self.send(command, sub, at, len, data)?;
            if let Some(answer) = self.next(&[2, 4, 4, 0, low, high], Duration::from_millis(500))? {
                return Ok(answer);
            }
        }
        Err(silence())
    }

    fn read_record(&mut self, at: usize, len: usize) -> Result<Vec<u8>, Error> {
        let mut read = Vec::new();
        while read.len() < len {
            let wanted = CHUNK.min(len - read.len());
            let answer = self.ask(READ, 0, at + read.len(), wanted, &[])?;
            let got = usize::from(u16::from_le_bytes([answer[6], answer[7]])).min(wanted);
            match answer.get(HEADER..HEADER + got) {
                Some(part) if got > 0 => read.extend(part),
                _ => return Err(Error::Refused("the controller keeps another format".to_owned())),
            }
        }
        Ok(read)
    }

    /// Writes these parts, then saves. As its app does, it stops playing meanwhile.
    fn write_record(&mut self, parts: &[(usize, &[u8])]) -> Result<(), Error> {
        self.ask(PLAYING, 0, 0, 0, &[])?;
        let written = self.write_parts(parts);
        // It plays again even after a failure.
        self.ask(PLAYING, 1, 0, 0, &[])?;
        written
    }

    fn write_parts(&mut self, parts: &[(usize, &[u8])]) -> Result<(), Error> {
        for (at, bytes) in parts {
            for (index, chunk) in bytes.chunks(CHUNK).enumerate() {
                let answer = self.ask(WRITE, 0, at + index * CHUNK, chunk.len(), chunk)?;
                if usize::from(answer[6]) != chunk.len() {
                    return Err(Error::Refused("the controller did not take it all".to_owned()));
                }
            }
        }
        sleep(self.settle);
        self.send(SAVE, SAVE_KEY, 0, 0, &[])?;
        let [low, high] = SAVE.to_le_bytes();
        self.next(&[2, 4, 4, 0, low, high], Duration::from_secs(4))?
            .map(|_| ())
            .ok_or_else(silence)
    }

    /// Where the three parts of the lights are, in the order of [`IN_LIGHTS`].
    fn light_parts(&self) -> [(usize, usize); 3] {
        [
            (1208 + 12 * self.slot, 12),
            (1244 + 16 * self.slot, 16),
            (1292 + 100 * self.slot, 100),
        ]
    }

    /// What the receiver says of its controller; nothing when it is off or on its cable.
    fn behind(&mut self) -> Result<Vec<u8>, Error> {
        for _ in 0..2 {
            self.transport.write(&{
                let mut report = [0; LEN];
                report[..BEHIND.len()].copy_from_slice(&BEHIND);
                report
            })?;
            let answer = self.next(&[2, 4, 4, 0, 0x21, 1], Duration::from_millis(500))?;
            if let Some(answer) = answer.filter(|answer| answer.len() > 24) {
                return Ok(answer);
            }
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for EightBitDo<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match (place, len) {
            SHOWN => Ok(vec![self.slot as u8]),
            IN_LIGHTS => {
                let mut all = vec![self.ask(THEME, 0, 0, 0, &[])?[HEADER]];
                for (at, len) in self.light_parts() {
                    all.extend(self.read_record(at, len)?);
                }
                Ok(all)
            }
            _ => self.read_record(place as usize, len),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) == IN_LIGHTS {
            let before = self.read(IN_LIGHTS.0, IN_LIGHTS.1)?;
            let mut from = 1;
            let mut changed: Vec<(usize, &[u8])> = Vec::new();
            for (at, len) in self.light_parts() {
                if bytes[from..from + len] != before[from..from + len] {
                    changed.push((at, &bytes[from..from + len]));
                }
                from += len;
            }
            if !changed.is_empty() {
                self.write_record(&changed)?;
            }
            if bytes[0] != before[0] {
                self.ask(SET_THEME, bytes[0].into(), 0, 0, &[])?;
            }
            return Ok(());
        }
        let at = place as usize;
        if !may_write(at, bytes.len()) {
            return Err(Error::Refused("unknown place".to_owned()));
        }
        // Set in a profile that is off: it comes into use too, with a name if it never had one.
        let flag_at = 4 * self.slot;
        let flag = self.read_record(flag_at, 4)?;
        let mut parts = vec![(at, bytes)];
        let mut name = [0; 32];
        if at >= NAMES && bytes.starts_with(&ON) && flag != ON {
            if flag != OFF {
                for (index, letter) in "RigsApp".encode_utf16().enumerate() {
                    name[2 * index..2 * index + 2].copy_from_slice(&letter.to_be_bytes());
                }
                parts.push((NAMES + 32 * self.slot, &name));
            }
            parts.push((flag_at, &ON));
        }
        self.write_record(&parts)
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if !self.is_receiver {
            return Ok(None);
        }
        let level = self.behind()?[18];
        Ok((level <= 100).then_some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(level),
            charging: Charging::Discharging,
            raw: [level, 0, 0, 0],
        }))
    }
}

/// A part of the record as it plays: as on a new profile while it is not used.
fn used(bytes: &[u8], new: &[u8]) -> Vec<u8> {
    if bytes.starts_with(&ON) {
        bytes.to_vec()
    } else {
        [&ON, new].concat()
    }
}

/// A setting of such a part.
fn setting(
    id: impl Into<String>,
    kind: OptionKind,
    whole: (u32, usize),
    new: &[u8],
    get: impl Fn(&[u8]) -> Option<i32> + Send + 'static,
    put: impl Fn(&mut [u8], i32) -> Option<()> + Send + 'static,
) -> Field {
    assert_eq!(new.len() + 4, whole.1);
    let (new, again) = (new.to_vec(), new.to_vec());
    Field::new(
        id,
        kind,
        whole,
        move |bytes| get(&used(bytes, &new)),
        move |bytes, value| {
            let mut part = used(bytes, &again);
            put(&mut part, value)?;
            bytes.copy_from_slice(&part);
            Some(())
        },
    )
}

/// The buttons in their order in the record.
const BUTTONS: [(&str, u32); 22] = [
    ("a", 0x2000),
    ("b", 0x1000),
    ("x", 0x10),
    ("y", 0x20),
    ("lb", 0x400),
    ("rb", 0x800),
    ("lt", 0x4000),
    ("rt", 0x8000),
    ("ls", 0x2),
    ("rs", 0x4),
    ("view", 0x8),
    ("menu", 0x1),
    ("star", 0x1_0000),
    ("home", 0x2_0000),
    ("up", 0x200),
    ("down", 0x100),
    ("left", 0x80),
    ("right", 0x40),
    ("pr", 0),
    ("pl", 0),
    ("l4", 0),
    ("r4", 0),
];

const JOBS: [(u32, i32); 18] = [
    (0x2000, press::A),
    (0x1000, press::B),
    (0x10, press::X),
    (0x20, press::Y),
    (0x400, press::LEFT_BUMPER),
    (0x800, press::RIGHT_BUMPER),
    (0x4000, press::LEFT_TRIGGER),
    (0x8000, press::RIGHT_TRIGGER),
    (0x2, press::LEFT_STICK),
    (0x4, press::RIGHT_STICK),
    (0x8, press::VIEW),
    (0x1, press::MENU),
    (0x2_0000, press::HOME),
    (0x40_0000, press::SHARE),
    (0x200, press::UP),
    (0x100, press::DOWN),
    (0x80, press::LEFT),
    (0x40, press::RIGHT),
];

fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn buttons(slot: usize) -> Vec<Field> {
    let whole = ((224 + 92 * slot) as u32, 92);
    let new: Vec<u8> = BUTTONS.iter().flat_map(|(_, code)| code.to_le_bytes()).collect();
    BUTTONS
        .iter()
        .enumerate()
        .map(|(index, &(name, own))| {
            let at = 4 + 4 * index;
            let mut choices = vec![press::OWN];
            choices.extend(JOBS.iter().map(|job| job.1));
            if own != 0 {
                choices.push(press::NOTHING);
            }
            setting(
                format!("{BUTTON}{name}"),
                OptionKind::Choice(choices),
                whole,
                &new,
                move |bytes| match number(bytes, at) {
                    code if code == own => Some(press::OWN),
                    0 => Some(press::NOTHING),
                    code => JOBS.iter().find(|job| job.0 == code).map(|job| job.1),
                },
                move |bytes, value| {
                    let code = match value {
                        press::OWN => own,
                        press::NOTHING => 0,
                        value => JOBS.iter().find(|job| job.1 == value)?.0,
                    };
                    bytes[at..at + 4].copy_from_slice(&code.to_le_bytes());
                    Some(())
                },
            )
        })
        .collect()
}

/// Where each stick or trigger starts and ends to count.
fn both_ends(what: &str, at: usize, whole: i32, new: [u8; 4]) -> Vec<Field> {
    SIDES
        .into_iter()
        .enumerate()
        .flat_map(|(side, name)| {
            let from = 4 + 2 * side;
            ends(
                &format!("{name}-{what}"),
                (at as u32, 8),
                whole,
                move |bytes| {
                    let part = used(bytes, &new);
                    Some([part[from].into(), part[from + 1].into()])
                },
                move |bytes, both| {
                    let mut part = used(bytes, &new);
                    for (at, value) in both.into_iter().enumerate() {
                        part[from + at] = u8::try_from(value).ok()?;
                    }
                    bytes.copy_from_slice(&part);
                    Some(())
                },
            )
        })
        .collect()
}

fn vibration(slot: usize) -> Vec<Field> {
    let whole = ((116 + 12 * slot) as u32, 12);
    let full = 1f32.to_le_bytes();
    let new = [full, full].concat();
    let mut fields = Vec::new();
    for (side, name) in SIDES.into_iter().enumerate() {
        let at = 4 + 4 * side;
        fields.push(setting(
            format!("vibration-{name}"),
            PERCENT,
            whole,
            &new,
            move |bytes| {
                let part = f32::from_bits(number(bytes, at));
                (0.0..=1.0).contains(&part).then(|| (part * 100.0).round() as i32)
            },
            move |bytes, value| {
                bytes[at..at + 4].copy_from_slice(&(value as f32 / 100.0).to_le_bytes());
                Some(())
            },
        ));
    }
    // The least and the most the motors of the triggers turn.
    let whole = ((1148 + 8 * slot) as u32, 8);
    for (side, name) in SIDES.into_iter().enumerate() {
        let at = 4 + 2 * side;
        for (which, end) in [(0, "-least"), (1, "")] {
            fields.push(setting(
                format!("{name}-trigger-vibration{end}"),
                PERCENT,
                whole,
                &[1, 100, 1, 100],
                move |bytes| Some(bytes[at + which].into()).filter(|value| *value <= 100),
                move |bytes, value| {
                    bytes[at + which] = u8::try_from(value).ok()?;
                    if bytes[at] > bytes[at + 1] {
                        bytes[at + 1 - which] = bytes[at + which];
                    }
                    Some(())
                },
            ));
        }
    }
    fields
}

fn features(slot: usize) -> Vec<Field> {
    let whole = ((200 + 8 * slot) as u32, 8);
    let bit = |id: &str, mask: u32| {
        setting(
            id,
            OptionKind::Switch,
            whole,
            &[0; 4],
            move |bytes| Some(i32::from(number(bytes, 4) & mask != 0)),
            move |bytes, on| {
                let now = number(bytes, 4) & !mask | if on == 0 { 0 } else { mask };
                bytes[4..].copy_from_slice(&now.to_le_bytes());
                Some(())
            },
        )
    };
    const STICKS: u32 = 0x10;
    const WITH_DPAD: u32 = 0x100;
    vec![
        bit("left-stick-invert-x", 1),
        bit("left-stick-invert-y", 2),
        bit("right-stick-invert-x", 4),
        bit("right-stick-invert-y", 8),
        bit("swap-triggers", 0x80),
        bit("trigger-vibration", 0x8000),
        setting(
            "swap-sticks",
            OptionKind::Choice(vec![0, 1, 3]),
            whole,
            &[0; 4],
            |bytes| match number(bytes, 4) & (STICKS | WITH_DPAD) {
                0 => Some(0),
                WITH_DPAD => Some(1),
                STICKS => Some(3),
                _ => None,
            },
            |bytes, value| {
                let swapped = [0, WITH_DPAD, 0, STICKS][usize::try_from(value).ok()?];
                let now = number(bytes, 4) & !(STICKS | WITH_DPAD) | swapped;
                bytes[4..].copy_from_slice(&now.to_le_bytes());
                Some(())
            },
        ),
    ]
}

/// The motion sensor used as a stick. Its part is on only while it is used.
fn motion(slot: usize) -> Vec<Field> {
    let whole = ((1172 + 12 * slot) as u32, 12);
    const KEY: usize = 4;
    const WAY: usize = 8;
    const SENSITIVITY: usize = 9;
    const START: usize = 10;
    const STICK: usize = 11;
    const HELD_BY: [i32; 6] = [
        press::LEFT_TRIGGER,
        press::RIGHT_TRIGGER,
        press::LEFT_BUMPER,
        press::RIGHT_BUMPER,
        press::LEFT_STICK,
        press::RIGHT_STICK,
    ];
    let is_on = |bytes: &[u8]| bytes.starts_with(&ON);
    vec![
        Field::new(
            "motion-output",
            OptionKind::Choice(vec![0, 1, 2]),
            whole,
            move |bytes| match bytes[STICK] {
                _ if !is_on(bytes) => Some(0),
                2 => Some(1),
                1 => Some(2),
                _ => None,
            },
            move |bytes, value| {
                if value == 0 {
                    bytes[..4].copy_from_slice(&OFF);
                    return Some(());
                }
                // Never used: held by the right trigger, as in its app.
                if !JOBS.iter().any(|job| job.0 == number(bytes, KEY)) {
                    bytes[KEY..KEY + 4].copy_from_slice(&0x8000u32.to_le_bytes());
                }
                bytes[WAY] = if bytes[WAY] == 2 { 2 } else { 1 };
                if !(1..=10).contains(&bytes[SENSITIVITY]) || bytes[START] > 100 {
                    bytes[SENSITIVITY] = 10;
                    bytes[START] = 40;
                }
                bytes[..4].copy_from_slice(&ON);
                bytes[STICK] = if value == 1 { 2 } else { 1 };
                Some(())
            },
        ),
        Field::codes("motion", whole, WAY, &[(1, 1), (2, 2)]).only_if(is_on),
        Field::new(
            "motion-button",
            OptionKind::Choice(HELD_BY.to_vec()),
            whole,
            |bytes| JOBS.iter().find(|job| job.0 == number(bytes, KEY)).map(|job| job.1),
            |bytes, value| {
                let code = JOBS.iter().find(|job| job.1 == value)?.0;
                bytes[KEY..KEY + 4].copy_from_slice(&code.to_le_bytes());
                Some(())
            },
        )
        .only_if(is_on),
        Field::new(
            "motion-sensitivity",
            PERCENT_BY_TEN,
            whole,
            |bytes| Some(i32::from(bytes[SENSITIVITY]) * 10),
            |bytes, value| {
                bytes[SENSITIVITY] = u8::try_from(value / 10).ok()?;
                Some(())
            },
        )
        .only_if(is_on),
        Field::range("motion-start", whole, START, (0, 100, 1), 1).only_if(is_on),
    ]
}

const PERCENT_BY_TEN: OptionKind = OptionKind::Range {
    min: 10,
    max: 100,
    step: 10,
};

/// The themes of the lights, by their number in the controller.
mod theme {
    /// Two colours that follow the sticks.
    pub const DYNAMIC: u16 = 2;
    /// Two colours that turn.
    pub const WHEEL: u16 = 3;
    /// A colour for each light.
    pub const OWN: u16 = 4;
    pub const OFF: u16 = 5;
}

fn lights() -> Vec<Field> {
    // Where each theme's part is in the whole, and what it has on a new profile.
    const DYNAMIC: usize = 1;
    const WHEEL: usize = 13;
    const OWN: usize = 29;
    let shown = |bytes: &[u8], theme: u16| u16::from(bytes[0]) == theme;
    // Blue, green, red, then nothing.
    let colour = move |id: &str, theme: u16, part: usize, at: usize, count: usize| {
        Field::light(
            id,
            &[1],
            IN_LIGHTS,
            move |bytes| {
                let at = part + at;
                let [blue, green, red] = [bytes[at], bytes[at + 1], bytes[at + 2]];
                (shown(bytes, theme) && bytes[part..].starts_with(&ON)).then_some(LedEffect::Fixed {
                    color: Rgb::new(red, green, blue),
                })
            },
            move |bytes, effect| {
                let LedEffect::Fixed { color } = effect else {
                    return None;
                };
                let [red, green, blue] = color.to_bytes();
                for index in 0..count {
                    let at = part + at + 4 * index;
                    bytes[at..at + 4].copy_from_slice(&[blue, green, red, 0]);
                }
                Some(())
            },
        )
    };
    vec![
        Field::new(
            "light-theme",
            OptionKind::Choice(vec![0, 1, 2, 3]),
            IN_LIGHTS,
            |bytes| match bytes[0].into() {
                theme::OFF => Some(0),
                theme::OWN => Some(1),
                theme::DYNAMIC => Some(2),
                theme::WHEEL => Some(3),
                _ => None,
            },
            |bytes, value| {
                let index = usize::try_from(value).ok()?;
                bytes[0] = *[theme::OFF, theme::OWN, theme::DYNAMIC, theme::WHEEL].get(index)? as u8;
                // A theme never used has no colours yet: those of a new profile.
                let two = |first: u32, second: u32| [first.to_le_bytes(), second.to_le_bytes()].concat();
                let (part, new) = match value {
                    1 => (OWN, 0x7E_3200u32.to_le_bytes().repeat(24)),
                    2 => (DYNAMIC, two(0x26_0032, 0x08_4E50)),
                    3 => (WHEEL, [two(0xCC_6200, 0xCC_0000), vec![7, 0, 0, 0]].concat()),
                    _ => return Some(()),
                };
                if !bytes[part..].starts_with(&ON) {
                    bytes[part..part + 4].copy_from_slice(&ON);
                    bytes[part + 4..part + 4 + new.len()].copy_from_slice(&new);
                }
                Some(())
            },
        ),
        colour("light-colour", theme::OWN, OWN, 4, 24),
        colour("light-moving", theme::DYNAMIC, DYNAMIC, 4, 1),
        colour("light-back", theme::DYNAMIC, DYNAMIC, 8, 1),
        colour("light-wheel", theme::WHEEL, WHEEL, 4, 1),
        colour("light-wheel-back", theme::WHEEL, WHEEL, 8, 1),
        Field::new(
            "light-speed",
            PERCENT,
            IN_LIGHTS,
            |bytes| Some(percent(bytes[WHEEL + 12].into(), 15)).filter(|value| (0..=100).contains(value)),
            |bytes, value| {
                bytes[WHEEL + 12] = u8::try_from(units(value, 15).max(1)).ok()?;
                Some(())
            },
        )
        .only_if(move |bytes| shown(bytes, theme::WHEEL)),
    ]
}

pub fn connect<T: Transport + Send + 'static>(mut link: EightBitDo<T>) -> Result<SmallMouse, Error> {
    if link.is_receiver {
        link.behind()?;
    }
    let who = link.ask(WHO, 0, 0, 0, &[])?;
    let product = u16::from_le_bytes([who[HEADER + 4], who[HEADER + 5]]);
    if ![ULTIMATE_2, RECEIVER].contains(&product) {
        return Err(Error::Refused(format!(
            "unknown 8BitDo controller, number {product:04X}"
        )));
    }
    let state = link.read_record(16, 4)?;
    let (mode, in_use) = (state[0], usize::from(state[2]));
    if mode == 0 {
        return Err(Error::Refused("the controller is set for a Switch".to_owned()));
    }
    link.slot = if in_use < 3 { in_use } else { 0 };
    let slot = link.slot;
    let mut fields = vec![Field::codes(PROFILE, SHOWN, 0, &[(slot as u8, slot as i32 + 1)])];
    if in_use >= 3 {
        // Says that no profile is in use.
        fields.push(Field::codes("profile-none", SHOWN, 0, &[(slot as u8, 2)]));
    }
    fields.extend(buttons(slot));
    fields.extend(both_ends("stick", 152 + 8 * slot, 128, [17, 128, 17, 128]));
    fields.extend(both_ends("trigger", 176 + 8 * slot, 255, [0, 255, 0, 255]));
    fields.extend(vibration(slot));
    fields.extend(features(slot));
    fields.extend(motion(slot));
    fields.extend(lights());
    // Last: put back after what brings a profile into use.
    fields.push(Field::new(
        "profile-on",
        OptionKind::Switch,
        ((4 * slot) as u32, 4),
        |bytes| Some(i32::from(bytes == ON)),
        |bytes, on| {
            bytes.copy_from_slice(if on == 0 { &OFF } else { &ON });
            Some(())
        },
    ));
    let layout = Layout {
        maker: "8BitDo",
        name: "Ultimate 2 Wireless".to_owned(),
        fields,
        has_battery: link.is_receiver,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Pad {
        record: Vec<u8>,
        saved: Vec<u8>,
        theme: u8,
        plays: bool,
    }

    fn answer(pad: &mut Pad, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(report.len(), LEN);
        if report.starts_with(&BEHIND) {
            let mut reply = vec![2, 4, 4, 0, 0x21, 1];
            reply.resize(LEN, 0);
            reply[18] = 70;
            return Some(reply);
        }
        assert_eq!(report[..2], [REPORT, 4]);
        let word = |at: usize| u16::from_le_bytes([report[at], report[at + 1]]);
        let (command, sub, len) = (word(2), word(4), usize::from(word(6)));
        let at = usize::from(word(14));
        let data = &report[HEADER..HEADER + len];
        assert_eq!(word(8), if len == 0 { 0 } else { crc(data) });
        let mut said = Vec::new();
        match command {
            READ => said = pad.record[at..at + len].to_vec(),
            WRITE => {
                assert!(!pad.plays);
                pad.record[at..at + len].copy_from_slice(data);
            }
            SAVE => pad.saved = pad.record.clone(),
            PLAYING => pad.plays = sub == 1,
            THEME => said = vec![pad.theme],
            SET_THEME => pad.theme = sub as u8,
            WHO => said = vec![110, 0, 0, 0, 0x12, 0x60],
            _ => panic!("unknown message {command}"),
        }
        let mut reply = vec![2, 4, 4, 0];
        reply.extend(command.to_le_bytes());
        reply.extend((len.max(said.len()) as u16).to_le_bytes());
        reply.resize(HEADER, 0);
        reply.extend(said);
        reply.resize(LEN, 0);
        Some(reply)
    }

    /// Never set: everything erased, no profile in use.
    fn new_pad() -> Pad {
        let mut record = vec![0xFF; RECORD];
        record[16..20].copy_from_slice(&[3, 0, 3, 0]);
        Pad {
            saved: record.clone(),
            record,
            theme: 5,
            plays: true,
        }
    }

    fn pad(state: Pad) -> (SmallMouse, Answering<Pad>) {
        let fake = Answering::new(state, answer);
        let mut link = EightBitDo::new(fake.clone(), RECEIVER);
        link.settle = Duration::ZERO;
        (connect(link).unwrap(), fake)
    }

    #[test]
    fn a_new_controller_reads_as_its_own_profile() {
        let (mut pad, _) = pad(new_pad());
        let image = pad.read_image().unwrap();
        let options = pad.options(&image);
        let value = |id: &str| options.iter().find(|option| option.id == id).map(|option| option.value);
        assert_eq!(value("profile"), Some(1.into()));
        assert_eq!(value("profile-on"), Some(0.into()));
        assert_eq!(value("button-pl"), Some(press::OWN.into()));
        assert_eq!(value("left-stick-start"), Some(13.into()));
        assert_eq!(value("vibration-left"), Some(100.into()));
        assert_eq!(value("motion-output"), Some(0.into()));
        assert_eq!(value("motion"), None);
        assert_eq!(value("light-colour"), None);
        assert_eq!(pad.battery().unwrap().unwrap().level, BatteryLevel::Percent(70));
    }

    #[test]
    fn each_setting_is_kept_and_saved() {
        let (mut pad, fake) = pad(new_pad());
        for (id, value) in [
            ("button-pl", press::A),
            ("button-a", press::NOTHING),
            ("button-a", press::OWN),
            ("left-stick-start", 20),
            ("right-trigger-end", 60),
            ("vibration-right", 45),
            ("trigger-vibration", 1),
            ("left-trigger-vibration", 60),
            ("swap-sticks", 3),
            ("right-stick-invert-y", 1),
            ("motion-output", 2),
            ("motion", 2),
            ("motion-button", press::LEFT_TRIGGER),
            ("motion-sensitivity", 70),
            ("motion-start", 30),
            ("light-theme", 3),
            ("light-speed", 80),
        ] {
            assert_eq!(pad.set_option(id, value.into()).unwrap().value, value.into(), "{id}");
        }
        pad.set_option("light-theme", 1.into()).unwrap();
        let color = Rgb::new(10, 20, 30);
        let colour = OptionValue::Light(LedEffect::Fixed { color });
        assert_eq!(pad.set_option("light-colour", colour).unwrap().value, colour);
        let state = fake.state();
        assert!(state.plays);
        assert_eq!(state.saved, state.record);
        // The profile came into use with a name; the two others and the macros did not move.
        assert_eq!(state.record[..4], ON);
        assert_eq!(state.record[20..24], [0, b'R', 0, b'i']);
        assert_eq!(state.record[1388..1392], [30, 20, 10, 0]);
        assert!(state.record[4..12].iter().all(|byte| *byte == 0xFF));
        assert!(state.record[316..1148].iter().all(|byte| *byte == 0xFF));
        assert_eq!(state.record[200..208], [0x11, 9, 0x20, 0x20, 0x18, 0x80, 0, 0]);
    }

    #[test]
    fn a_backup_gives_all_back() {
        let (mut pad, fake) = pad(new_pad());
        let before = pad.read_image().unwrap();
        pad.set_option("button-l4", press::X.into()).unwrap();
        pad.put_back(&before).unwrap();
        assert_eq!(pad.read_image().unwrap(), before);
        assert_eq!(fake.state().record[..12], [0xFF; 12]);
    }

    #[test]
    fn nothing_else_is_sent() {
        let mut link = EightBitDo::new(Answering::new(new_pad(), |_, _| None), BY_CABLE);
        for command in 0..=0x400 {
            let known = [1, 2, 6, 7, 0x40, 0x41, 0x100].contains(&command);
            let sent = (0..=0x123).any(|sub| link.send(command, sub, 200, 4, &[0; 4]).is_ok());
            assert_eq!(sent, known, "{command}");
        }
        for (at, len) in [(12, 8), (10, 4), (496, 8), (600, 4), (1144, 8), (1590, 4)] {
            assert!(!may_write(at, len));
        }
        assert!(may_write(0, 12) && may_write(224 + 92 * 2, 92) && may_write(1492, 100));
        assert_eq!(crc(b"123456789"), 0x4B37);
    }
}
