//! GameSir's registers: the Cyclone 2, the G7 Pro 8K PC and the Tarantula Pro 8K. Each profile
//! is a bank of bytes, read and written by address; a bank takes its writes only while its
//! profile is in use, so the one in use is the only one touched.
//!
//! Requests are reports 0x0F, answers reports 0x10. The controller listens for as long as it is
//! told, once a second, that a program is there. Left out: firmware (0x17, 0xFC), the sticks'
//! calibration (0xFD) and its raw memory (0x08, 0x12).

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{ANOTHER_EFFECT, BUTTON, PERCENT, SIDES, TURBO, curve, ends, press};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::field::{Field, code_of, period_of, speed_of, value_of};
use crate::small_makers::{Layout, Link, PROFILE, SmallMouse, silence, together};
use crate::transport::Transport;

pub const GAMESIR: u16 = 0x3537;
pub const USAGE_PAGE: u16 = 0xFFF0;
pub const REPORT: u8 = 0x0F;
const ANSWER: u8 = 0x10;
/// Sticks, buttons and battery, many times a second.
const STATE: u8 = 0x12;
const LEN: usize = 64;

const WRITE: u8 = 3;
const READ: u8 = 4;
const READ_ANSWER: u8 = 5;
const DONE: u8 = 6;
const SWITCH: u8 = 7;
const WHICH: u8 = 0x0B;
const WHICH_ANSWER: u8 = 0x0C;
const HERE: u8 = 0xF2;

/// The most bytes of one message.
const CHUNK: usize = 48;

/// Places: the profile in use, the lights, the effect in use, and which profile that is.
const LIGHTS: u32 = 0x20_0000;
const EFFECT: u32 = 0x21_0000;
const WHICH_PROFILE: u32 = 0xFF_0000;
const PROFILES: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Model {
    Cyclone2,
    G7Pro8k,
    Tarantula8k,
}

fn model(product: u16) -> Option<Model> {
    Some(match product {
        0x101D | 0x1053 | 0x102A | 0x100B => Model::Cyclone2,
        0x10C5..=0x10C8 | 0x1032 | 0x1033 | 0x10B7 | 0x10B9 | 0x1034 | 0x1035 | 0x0913 | 0x0914 => Model::G7Pro8k,
        0x103D | 0x10FF => Model::Tarantula8k,
        _ => return None,
    })
}

pub fn is_known(product: u16) -> bool {
    model(product).is_some()
}

pub struct GameSir<T: Transport> {
    transport: T,
    profile: u8,
    /// When it was last told that Rigsapp is there.
    told: Option<Instant>,
    settle: Duration,
}

impl<T: Transport> GameSir<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            profile: 0,
            told: None,
            settle: Duration::from_millis(20),
        }
    }

    #[cfg(test)]
    fn without_waiting(mut self) -> Self {
        self.settle = Duration::ZERO;
        self
    }

    /// The only messages ever sent.
    fn send(&mut self, message: &[u8]) -> Result<(), Error> {
        if !matches!(message, [WRITE | READ | SWITCH | WHICH | HERE, ..]) {
            return Err(Error::Refused("this message is never sent to a controller".to_owned()));
        }
        let mut report = [0; LEN];
        report[0] = REPORT;
        report[1..=message.len()].copy_from_slice(message);
        Ok(self.transport.write(&report)?)
    }

    fn ask(&mut self, message: &[u8], is_it: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        for _ in 0..5 {
            if self.told.is_none_or(|told| told.elapsed() > Duration::from_millis(800)) {
                self.send(&[HERE, 0])?;
                self.told = Some(Instant::now());
                sleep(self.settle);
            }
            self.send(message)?;
            let sent = Instant::now();
            while let Some(left) = Duration::from_millis(200).checked_sub(sent.elapsed()) {
                match self.transport.read(left)? {
                    Some(answer) if answer.len() > 6 && answer[0] == ANSWER && is_it(&answer[1..]) => {
                        return Ok(answer[1..].to_vec());
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }
        Err(silence())
    }

    /// It is not told apart from "I am busy", which asks for the same message again.
    fn order(&mut self, message: &[u8]) -> Result<(), Error> {
        self.ask(message, |answer| answer[0] == DONE && answer[1] != 1)?;
        // Messages that follow too closely are dropped.
        sleep(self.settle);
        Ok(())
    }

    fn which_profile(&mut self) -> Result<u8, Error> {
        let profile = self.ask(&[WHICH], |answer| answer[0] == WHICH_ANSWER)?[1];
        self.profile = profile;
        Ok(profile)
    }

    fn address(&mut self, place: u32) -> Result<(u8, u16), Error> {
        let at = place as u16;
        match place & 0xFF_0000 {
            0 if (1..=PROFILES).contains(&self.profile) => Ok((self.profile, at)),
            0 => Err(Error::Refused("the controller is on its Shift layer".to_owned())),
            LIGHTS => Ok((0x20, at)),
            EFFECT => {
                let effect = self.registers(0x20, 0, 1)?[0];
                if effect > 4 {
                    return Err(Error::Malformed("an unknown light effect"));
                }
                Ok((0x20, 1 + u16::from(effect) * EFFECT_LEN as u16 + at))
            }
            _ => Err(Error::Refused("unknown place".to_owned())),
        }
    }

    fn registers(&mut self, bank: u8, at: u16, len: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::with_capacity(len);
        while bytes.len() < len {
            let count = (len - bytes.len()).min(CHUNK) as u8;
            let [high, low] = (at + bytes.len() as u16).to_be_bytes();
            let answer = self.ask(&[READ, bank, high, low, count], |answer| {
                answer[..5] == [READ_ANSWER, bank, high, low, count] && answer.len() >= 5 + usize::from(count)
            })?;
            bytes.extend(&answer[5..5 + usize::from(count)]);
        }
        Ok(bytes)
    }
}

impl<T: Transport + Send> Link for GameSir<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if place == WHICH_PROFILE {
            return Ok(vec![self.which_profile()?]);
        }
        let (bank, at) = self.address(place)?;
        self.registers(bank, at, len)
    }

    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        together(places, LIGHTS, 16, |place, len| self.read(place, len))
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if place == WHICH_PROFILE {
            if !matches!(bytes, [1..=PROFILES]) {
                return Err(Error::Refused("no such profile".to_owned()));
            }
            self.order(&[SWITCH, bytes[0]])?;
            // It answers with the former one for a moment.
            for _ in 0..10 {
                if self.which_profile()? == bytes[0] {
                    break;
                }
                sleep(self.settle * 2);
            }
            return Ok(());
        }
        let (bank, at) = self.address(place)?;
        for (index, chunk) in bytes.chunks(CHUNK).enumerate() {
            let [high, low] = (at + (index * CHUNK) as u16).to_be_bytes();
            let mut message = vec![WRITE, bank, high, low, chunk.len() as u8];
            message.extend(chunk);
            self.order(&message)?;
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.which_profile()?;
        for _ in 0..50 {
            let Some(state) = self.transport.read(Duration::from_millis(200))? else {
                break;
            };
            if state.len() > 36 && state[0] == STATE {
                let (is_charging, percent) = (state[35] != 0, state[36]);
                return Ok((percent <= 100).then_some(BatteryStatus {
                    feature: 0,
                    level: BatteryLevel::Percent(percent),
                    charging: if is_charging {
                        Charging::Charging
                    } else {
                        Charging::Discharging
                    },
                    raw: [state[35], percent, 0, 0],
                }));
            }
        }
        Ok(None)
    }
}

/// Its buttons, in the order of their records.
const BUTTONS: [(&str, u8, i32); 16] = [
    ("up", 1, press::UP),
    ("down", 2, press::DOWN),
    ("left", 3, press::LEFT),
    ("right", 4, press::RIGHT),
    ("lb", 5, press::LEFT_BUMPER),
    ("rb", 6, press::RIGHT_BUMPER),
    ("ls", 7, press::LEFT_STICK),
    ("rs", 8, press::RIGHT_STICK),
    ("a", 9, press::A),
    ("b", 10, press::B),
    ("x", 11, press::X),
    ("y", 12, press::Y),
    ("home", 13, press::HOME),
    ("view", 14, press::VIEW),
    ("menu", 15, press::MENU),
    ("share", 16, press::SHARE),
];
const TRIGGERS: [(u8, i32); 2] = [(0x13, press::LEFT_TRIGGER), (0x14, press::RIGHT_TRIGGER)];
const FIRST_BUTTON: u32 = 0x40;
const BUTTON_LEN: u32 = 7;

/// What a button can become; its Home button cannot be given.
fn jobs() -> Vec<(u8, i32)> {
    let mut jobs: Vec<(u8, i32)> = vec![(0, press::OWN)];
    let buttons = BUTTONS.iter().filter(|(name, ..)| *name != "home");
    jobs.extend(buttons.map(|&(_, code, job)| (code, job)));
    jobs.extend(TRIGGERS);
    jobs.push((0xFF, press::NOTHING));
    jobs
}

/// A record of a button: is it remapped, then up to three codes. `own` is what some paddles
/// hold when they are new.
fn job(name: &str, place: u32, own: Option<u8>) -> Field {
    let codes = jobs();
    let back = codes.clone();
    Field::new(
        format!("{BUTTON}{name}"),
        OptionKind::Choice(codes.iter().map(|&(_, job)| job).collect()),
        (place, 4),
        move |record| match *record {
            [0, ..] => Some(press::OWN),
            [_, code, ..] if Some(code) == own => Some(press::OWN),
            // A combination, or a key: left as it is, and not shown.
            [_, code, 0, 0] => value_of(&codes, code),
            _ => None,
        },
        move |record, job| {
            let code = code_of(&back, job)?;
            let record_of = match (job, own) {
                (press::OWN, None) => [0; 4],
                (press::OWN, Some(own)) => [1, own, 0, 0],
                _ => [1, code, 0, 0],
            };
            record.copy_from_slice(&record_of);
            Some(())
        },
    )
}

/// The points of each shape at full strength, for a curve of three points and one of five.
type Points = [u8; 10];
const STRAIGHT_3: Points = [0x28, 0x29, 0x80, 0x80, 0xD7, 0xD6, 0, 0, 0, 0];
const PRECISE_3: Points = [0x5E, 0x17, 0xB0, 0x4F, 0xE8, 0xA1, 0, 0, 0, 0];
const S_3: Points = [0x28, 0x4D, 0x80, 0x80, 0xD7, 0xB3, 0, 0, 0, 0];
const STRAIGHT_5: Points = [18, 19, 65, 67, 128, 128, 190, 188, 237, 236];
const PRECISE_5: Points = [64, 10, 122, 38, 176, 79, 217, 133, 245, 191];
const S_5: Points = [18, 54, 66, 94, 128, 128, 189, 161, 237, 201];

/// The points of a shape at this strength: at 50 % it is straight, below it bends the other way.
fn points(shape: i32, strength: u8, count: usize) -> Option<Points> {
    let whole = match (shape, count) {
        (curve::STRAIGHT, 3) => return Some(STRAIGHT_3),
        (curve::STRAIGHT, _) => return Some(STRAIGHT_5),
        (curve::PRECISE, 3) => PRECISE_3,
        (curve::PRECISE, _) => PRECISE_5,
        (curve::S, 3) => S_3,
        (curve::S, _) => S_5,
        _ => return None,
    };
    let strength = u32::from(strength.min(100));
    let mut points = whole;
    for (point, whole) in points.chunks_exact_mut(2).zip(whole.chunks_exact(2)) {
        let mix = |a: u8, b: u8| ((u32::from(a) * strength + u32::from(b) * (100 - strength) + 50) / 100) as u8;
        point[0] = mix(whole[0], whole[1]);
        point[1] = mix(whole[1], whole[0]);
    }
    Some(points)
}

/// A curve from the byte that turns it on: its shape, its strength, then its points.
fn curve_fields(prefix: &str, place: u32, count: usize) -> [Field; 2] {
    // The curves of three points have a first one that never moves.
    let first = if count == 3 { 5 } else { 3 };
    let whole = (place, first + count * 2);
    let shape = Field::new(
        format!("{prefix}-curve"),
        OptionKind::Choice(vec![curve::STRAIGHT, curve::PRECISE, curve::S, curve::OWN]),
        whole,
        |bytes| Some(i32::from(bytes[1])).filter(|shape| (0..=3).contains(shape)),
        move |bytes, shape| {
            bytes[0] = 1;
            bytes[1] = u8::try_from(shape).ok()?;
            if shape != curve::OWN {
                bytes[2] = 100;
                bytes[first..].copy_from_slice(&points(shape, 100, count)?[..count * 2]);
            }
            Some(())
        },
    );
    let strength = Field::new(
        format!("{prefix}-curve-strength"),
        PERCENT,
        whole,
        // The straight one has none, nor the one drawn by hand.
        |bytes| (matches!(bytes[1], 1 | 2) && bytes[2] <= 100).then_some(i32::from(bytes[2])),
        move |bytes, strength| {
            let strength = u8::try_from(strength).ok()?;
            let points = points(i32::from(bytes[1]), strength, count)?;
            bytes[2] = strength;
            bytes[first..].copy_from_slice(&points[..count * 2]);
            Some(())
        },
    );
    [shape, strength]
}

/// Where a model keeps what moves from one to another.
struct Map {
    /// Two bytes for each end, in tenths of a percent.
    is_wide: bool,
    trigger: u32,
    trigger_stride: u32,
    stick: u32,
    stick_stride: u32,
    /// The back and extra buttons, and their code when it is what they hold when new.
    extra: &'static [(&'static str, u32, Option<u8>)],
    /// Whether the View and Menu buttons can be given.
    has_view: bool,
    rates: &'static [(u8, i32)],
}

const RATES: [(u8, i32); 6] = [(0, 250), (1, 500), (2, 1000), (3, 2000), (4, 4000), (5, 8000)];

const CYCLONE_2: Map = Map {
    is_wide: false,
    trigger: 0x1F1,
    trigger_stride: 0x1C,
    stick: 0x227,
    stick_stride: 0x20,
    extra: &[("l4", 0xB2, None), ("r4", 0x151, None)],
    has_view: true,
    rates: RATES.first_chunk::<3>().unwrap(),
};
const G7_PRO_8K: Map = Map {
    is_wide: true,
    trigger: 0x357,
    trigger_stride: 0x20,
    stick: 0x395,
    stick_stride: 0x24,
    extra: &[
        ("l4", 0xB2, Some(0x11)),
        ("r4", 0x15B, Some(0x12)),
        ("l5", 0x204, Some(0x1F)),
        ("r5", 0x2AD, Some(0x20)),
    ],
    has_view: false,
    rates: &RATES,
};
const TARANTULA_8K: Map = Map {
    trigger: 0x357 + 0x34D,
    stick: 0x395 + 0x34D,
    extra: &[
        ("l4", 0xB2, Some(0x11)),
        ("r4", 0x15B, Some(0x12)),
        ("c1", 0x204, Some(0x1F)),
        ("c2", 0x2AD, Some(0x20)),
        ("c3", 0x356, Some(0x21)),
        ("c4", 0x3FF, Some(0x22)),
        ("t1", 0x4A8, Some(0x23)),
        ("t2", 0x551, Some(0x24)),
        ("t3", 0x5FA, Some(0x25)),
    ],
    has_view: true,
    ..G7_PRO_8K
};

/// The byte that turns the ends on, both ends, then both of what is given at each.
fn ends_of(prefix: &str, place: u32, is_wide: bool) -> Vec<Field> {
    let size = if is_wide { 2 } else { 1 };
    let whole = (place - 1, 1 + size * 4);
    let pair = |name: &str, first: usize| {
        let (get, put) = (
            move |bytes: &[u8]| {
                let at = |index: usize| {
                    let at = first + index * size;
                    bytes[at..at + size]
                        .iter()
                        .fold(0, |value, byte| value << 8 | i32::from(*byte))
                };
                Some([at(0), at(1)])
            },
            move |bytes: &mut [u8], both: [i32; 2]| {
                bytes[0] = 1;
                for (index, value) in both.into_iter().enumerate() {
                    let at = first + index * size;
                    let value = u16::try_from(value).ok()?.to_be_bytes();
                    bytes[at..at + size].copy_from_slice(&value[2 - size..]);
                }
                Some(())
            },
        );
        ends(name, whole, if is_wide { 1000 } else { 100 }, get, put)
    };
    let mut fields: Vec<Field> = pair(prefix, 1).into();
    fields.extend(pair(&format!("{prefix}-given"), 1 + size * 2));
    fields
}

fn fields(map: &Map) -> Vec<Field> {
    let ends_len: u32 = if map.is_wide { 8 } else { 4 };
    let codes: Vec<(u8, i32)> = (1..=PROFILES).map(|profile| (profile, profile.into())).collect();
    let mut fields = vec![
        Field::codes(PROFILE, (WHICH_PROFILE, 1), 0, &codes),
        Field::range("vibration-left", (0x20, 1), 0, (0, 100, 5), 1),
        Field::range("vibration-right", (0x21, 1), 0, (0, 100, 5), 1),
        Field::codes("report-rate", (0x2E, 1), 0, map.rates),
    ];
    if !map.is_wide {
        fields.push(Field::switch("dpad-no-diagonal", (0x2B, 1), 0));
        fields.push(Field::switch("swap-abxy", (0x2C, 1), 0));
    }
    for (index, (name, ..)) in BUTTONS.iter().enumerate() {
        let place = FIRST_BUTTON + BUTTON_LEN * index as u32;
        let is_told = match *name {
            "home" => false,
            "view" | "menu" => map.has_view,
            _ => true,
        };
        if is_told {
            fields.push(job(name, place + 2, None));
        }
    }
    for &(name, place, own) in map.extra {
        fields.push(job(name, place, own));
    }
    for (side, name) in SIDES.into_iter().enumerate() {
        let place = map.trigger + map.trigger_stride * side as u32;
        let prefix = format!("{name}-trigger");
        fields.extend(ends_of(&prefix, place, map.is_wide));
        fields.push(job(["lt", "rt"][side], place + ends_len, None));
        let after = place + ends_len + 5;
        fields.push(Field::new(
            format!("{prefix}-hair"),
            OptionKind::Choice(vec![0, 1, 2]),
            (after, 3),
            |bytes| match bytes[0] {
                0x81 => Some(1),
                0x82 => Some(2),
                mode if mode & 0x80 == 0 => Some(0),
                _ => None,
            },
            |bytes, mode| {
                let record = match mode {
                    0 => [0, 10, 90],
                    1 => [0x81, 1, 100],
                    2 => [0x82, 10, 90],
                    _ => return None,
                };
                bytes.copy_from_slice(&record);
                Some(())
            },
        ));
        fields.extend(curve_fields(&prefix, after + 3, 3));
    }
    for (side, name) in SIDES.into_iter().enumerate() {
        let place = map.stick + map.stick_stride * side as u32;
        let prefix = format!("{name}-stick");
        fields.push(Field::switch(format!("{prefix}-square"), (place, 1), 0));
        fields.extend(ends_of(&prefix, place + 2, map.is_wide));
        let points = if map.is_wide { 5 } else { 3 };
        fields.extend(curve_fields(&prefix, place + 2 + ends_len, points));
        // The curve has room for five points on every model.
        let axes = place + 2 + ends_len + 13;
        for (at, axis) in ["x", "y"].into_iter().enumerate() {
            let flip = Field::switch(format!("{prefix}-invert-{axis}"), (axes, 3), at + 1);
            fields.push(flip.sealed(|bytes| bytes[0] = 1));
        }
    }
    fields
}

/// The motion sensor used as a stick or a mouse, of the Cyclone 2.
fn motion() -> Vec<Field> {
    const AIM: u32 = 614;
    let mut held: Vec<(u8, i32)> = jobs()
        .into_iter()
        .filter(|(_, job)| !matches!(*job, press::OWN | press::NOTHING))
        .collect();
    held.push((0xFF, press::NOTHING));
    let axes = (AIM + 21, 6);
    let with_axes = |field: Field| field.sealed(|bytes| bytes[0] = 1);
    vec![
        Field::codes("motion", (AIM, 1), 0, &[(0, 0), (1, 1), (2, 2), (3, 3)]),
        Field::codes("motion-button", (AIM + 1, 1), 0, &held),
        with_axes(Field::codes("motion-output", axes, 5, &[(1, 1), (2, 2), (4, 4)])),
        with_axes(Field::switch("motion-invert-x", axes, 1)),
        with_axes(Field::switch("motion-invert-y", axes, 2)),
    ]
}

/// An effect: how many frames, what plays them, how fast, how bright, then eight frames of five
/// colours.
const EFFECT_LEN: usize = 124;
const FRAMES: usize = 4;
const FRAME_LEN: usize = 15;
const PLAYS: u8 = 5;
const SPEEDS: usize = 20;
/// The colours a cycle goes through.
const CYCLE: [[u8; 3]; 6] = [
    [255, 0, 0],
    [255, 255, 0],
    [0, 255, 0],
    [0, 255, 255],
    [0, 0, 255],
    [255, 0, 255],
];

fn effect(bytes: &[u8]) -> Option<LedEffect> {
    let (count, brightness) = (usize::from(bytes[0]), bytes[3].min(100));
    if brightness == 0 {
        return Some(LedEffect::Off);
    }
    let frames: Vec<&[u8]> = bytes[FRAMES..].chunks_exact(FRAME_LEN).take(count).collect();
    let colour = |frame: &[u8]| -> Option<[u8; 3]> {
        let first: [u8; 3] = frame[..3].try_into().ok()?;
        frame.chunks_exact(3).all(|one| one == first).then_some(first)
    };
    let colours: Option<Vec<[u8; 3]>> = frames.into_iter().map(colour).collect();
    // The fastest is 1.
    let period_ms = period_of(SPEEDS - usize::from(bytes[2]).clamp(1, SPEEDS), SPEEDS);
    let brightness = Brightness::percent(brightness)?;
    Some(match colours.as_deref() {
        // A fixed colour carries its own brightness.
        Some([one]) if brightness.value() == 100 => LedEffect::Fixed {
            color: Rgb::from_bytes(*one),
        },
        Some([one, [0, 0, 0]]) => LedEffect::Breathing {
            color: Rgb::from_bytes(*one),
            period_ms,
            brightness,
        },
        Some(colours) if colours == CYCLE => LedEffect::Cycle { period_ms, brightness },
        _ => ANOTHER_EFFECT,
    })
}

fn put_effect(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let (colours, period, brightness): (Vec<[u8; 3]>, u16, u8) = match effect {
        // The effect it played is kept, dark.
        LedEffect::Off => {
            bytes[3] = 0;
            return Some(());
        }
        LedEffect::Fixed { color } => (vec![color.to_bytes()], 5000, 100),
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => (vec![color.to_bytes(), [0; 3]], period_ms, brightness.value()),
        LedEffect::Cycle { period_ms, brightness } => (CYCLE.to_vec(), period_ms, brightness.value()),
        LedEffect::Unknown(_) => return None,
    };
    bytes.fill(0);
    let speed = SPEEDS - speed_of(period, SPEEDS);
    bytes[..FRAMES].copy_from_slice(&[colours.len() as u8, PLAYS, speed as u8, brightness.max(1)]);
    for (frame, colour) in bytes[FRAMES..].chunks_exact_mut(FRAME_LEN).zip(colours) {
        frame.chunks_exact_mut(3).for_each(|one| one.copy_from_slice(&colour));
    }
    Some(())
}

fn cyclone_lights() -> Vec<Field> {
    const AFTER: u32 = LIGHTS + 1 + 5 * EFFECT_LEN as u32;
    let slots: Vec<(u8, i32)> = (0..4).map(|slot| (slot, i32::from(slot) + 1)).collect();
    vec![
        Field::codes("light-slot", (LIGHTS, 1), 0, &slots),
        Field::light("light", &[0, 1, 0x0A, 3], (EFFECT, EFFECT_LEN), effect, put_effect),
        Field::switch("light-with-sound", (AFTER, 1), 0),
        Field::switch("wake-when-lifted", (AFTER + 5, 1), 0),
        Field::codes("sleep-minutes", (AFTER + 6, 1), 0, &SLEEPS),
    ]
}

const SLEEPS: [(u8, i32); 5] = [(0, 0), (1, 1), (5, 5), (10, 10), (20, 20)];

/// The ring around the Home button of the G7 Pro 8K: an effect, its brightness, and the hue,
/// saturation and brightness of each quarter.
fn ring() -> Vec<Field> {
    const QUARTERS: usize = 0x0C;
    let get = |bytes: &[u8]| {
        let brightness = Brightness::percent(bytes[1].clamp(1, 100))?;
        Some(match bytes[0] {
            0 => LedEffect::Off,
            1 => {
                let first = &bytes[QUARTERS..QUARTERS + 4];
                let hue = u16::from_be_bytes([first[0], first[1]]);
                LedEffect::Fixed {
                    color: colour_of(hue, first[2], first[3]),
                }
            }
            3 => LedEffect::Cycle {
                period_ms: 5000,
                brightness,
            },
            _ => ANOTHER_EFFECT,
        })
    };
    let put = |bytes: &mut [u8], effect: LedEffect| {
        match effect {
            LedEffect::Off => bytes[0] = 0,
            LedEffect::Fixed { color } => {
                bytes[0] = 1;
                let (hue, saturation, value) = hue_of(color);
                let [high, low] = hue.to_be_bytes();
                for quarter in bytes[QUARTERS..].chunks_exact_mut(4) {
                    quarter.copy_from_slice(&[high, low, saturation, value]);
                }
                bytes[1] = bytes[1].max(1);
            }
            LedEffect::Cycle { brightness, .. } => {
                bytes[0] = 3;
                bytes[1] = brightness.value().max(1);
            }
            _ => return None,
        }
        Some(())
    };
    vec![
        Field::light("light", &[0, 1, 3], (LIGHTS, QUARTERS + 16), get, put),
        Field::switch("dock-on-off", (LIGHTS + 0xA0, 1), 0),
        Field::codes("sleep-minutes", (LIGHTS + 0xA1, 1), 0, &SLEEPS),
        Field::codes("dock-light", (LIGHTS + 0xA2, 1), 0, &[(0, 1), (1, 2)]),
        Field::range("dock-brightness", (LIGHTS + 0xA3, 1), 0, (0, 100, 5), 1),
    ]
}

/// A colour as its hue in degrees, its saturation and its brightness in percent.
pub(super) fn hue_of(color: Rgb) -> (u16, u8, u8) {
    let [red, green, blue] = color.to_bytes().map(i32::from);
    let most = red.max(green).max(blue);
    let spread = most - red.min(green).min(blue);
    let hue = match spread {
        0 => 0,
        _ if most == red => (60 * (green - blue) / spread).rem_euclid(360),
        _ if most == green => 120 + 60 * (blue - red) / spread,
        _ => 240 + 60 * (red - green) / spread,
    };
    let saturation = if most == 0 { 0 } else { (spread * 100 + most / 2) / most };
    (hue as u16, saturation as u8, percent_of_byte(most))
}

fn percent_of_byte(value: i32) -> u8 {
    ((value * 100 + 127) / 255) as u8
}

pub(super) fn colour_of(hue: u16, saturation: u8, value: u8) -> Rgb {
    let (hue, saturation) = (i32::from(hue % 360), i32::from(saturation.min(100)));
    let most = (i32::from(value.min(100)) * 255 + 50) / 100;
    let channel = |shift: i32| {
        // How far this channel is from the brightest, from 0 to 60.
        let far = (hue + shift).rem_euclid(360);
        let lack = (60 - (far - 180).abs() + 60).clamp(0, 60);
        (most - (most * saturation * lack + 3000) / 6000).clamp(0, 255) as u8
    };
    Rgb::new(channel(0), channel(240), channel(120))
}

pub fn connect<T: Transport + Send + 'static>(mut link: GameSir<T>, product: u16) -> Result<SmallMouse, Error> {
    let model = model(product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    link.which_profile()?;
    let (name, map, others) = match model {
        Model::Cyclone2 => {
            let mut others = motion();
            others.extend(cyclone_lights());
            ("Cyclone 2", &CYCLONE_2, others)
        }
        Model::G7Pro8k => ("G7 Pro 8K PC", &G7_PRO_8K, ring()),
        Model::Tarantula8k => ("Tarantula Pro 8K", &TARANTULA_8K, Vec::new()),
    };
    let mut fields = fields(map);
    fields.extend(others);
    if model == Model::Cyclone2 {
        for (index, (name, ..)) in BUTTONS.iter().enumerate() {
            if !matches!(*name, "home" | "view" | "menu" | "share") {
                let place = FIRST_BUTTON + BUTTON_LEN * index as u32;
                fields.push(turbo(name, place));
            }
        }
    }
    let layout = Layout {
        maker: "GameSir",
        name: name.to_owned(),
        fields,
        has_battery: model == Model::Cyclone2,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// Presses again and again while held. A speed is given when there is none.
fn turbo(name: &str, place: u32) -> Field {
    Field::switch(format!("{TURBO}{name}"), (place, 2), 0).sealed(|bytes| {
        if bytes[1] == 0 {
            bytes[1] = 10;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    /// Four profiles of zeros, and lights.
    struct Pad {
        banks: std::collections::HashMap<u8, Vec<u8>>,
        profile: u8,
    }

    fn answer(pad: &mut Pad, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (LEN, REPORT));
        let mut reply = vec![0; LEN];
        reply[0] = ANSWER;
        let at = usize::from(u16::from_be_bytes([report[3], report[4]]));
        let len = usize::from(report[5]);
        match report[1] {
            READ => {
                let bytes = &pad.banks[&report[2]][at..at + len];
                reply[1..6].copy_from_slice(&[READ_ANSWER, report[2], report[3], report[4], report[5]]);
                reply[6..6 + len].copy_from_slice(bytes);
            }
            WRITE => {
                // A bank only takes its writes while it is in use.
                if report[2] == pad.profile || report[2] == 0x20 {
                    pad.banks.get_mut(&report[2]).unwrap()[at..at + len].copy_from_slice(&report[6..6 + len]);
                }
                reply[1] = DONE;
            }
            SWITCH => {
                pad.profile = report[2];
                reply[1] = DONE;
            }
            WHICH => reply[1..3].copy_from_slice(&[WHICH_ANSWER, pad.profile]),
            HERE => return None,
            other => panic!("message {other:#04X}"),
        }
        Some(reply)
    }

    fn pad(product: u16) -> SmallMouse {
        let mut banks: std::collections::HashMap<u8, Vec<u8>> =
            (1..=4).map(|profile| (profile, vec![0; 0x800])).collect();
        banks.insert(0x20, vec![0; 0x280]);
        let link = GameSir::new(Answering::new(Pad { banks, profile: 2 }, answer)).without_waiting();
        connect(link, product).unwrap()
    }

    fn number(pad: &mut SmallMouse, id: &str) -> Option<i32> {
        let image = pad.read_image().unwrap();
        let options = pad.options(&image);
        options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn a_setting_belongs_to_the_profile_in_use() {
        let mut pad = pad(0x101D);
        assert_eq!(number(&mut pad, PROFILE), Some(2));
        pad.set_option("vibration-left", 60.into()).unwrap();
        pad.set_option("left-stick-end", 95.into()).unwrap();
        pad.set_option("left-stick-start", 12.into()).unwrap();
        pad.set_option(PROFILE, 3.into()).unwrap();
        assert_eq!(number(&mut pad, "vibration-left"), Some(0));
        pad.set_option(PROFILE, 2.into()).unwrap();
        assert_eq!(number(&mut pad, "vibration-left"), Some(60));
        assert_eq!(number(&mut pad, "left-stick-start"), Some(12));
        assert_eq!(number(&mut pad, "left-stick-end"), Some(95));
    }

    #[test]
    fn paddles_take_a_button_and_give_it_back() {
        for product in [0x101D, 0x10C7, 0x103D] {
            let mut pad = pad(product);
            assert_eq!(number(&mut pad, "button-r4"), Some(press::OWN));
            pad.set_option("button-r4", press::A.into()).unwrap();
            assert_eq!(number(&mut pad, "button-r4"), Some(press::A));
            pad.set_option("button-r4", press::OWN.into()).unwrap();
            assert_eq!(number(&mut pad, "button-r4"), Some(press::OWN));
        }
    }

    #[test]
    fn a_curve_bends_with_its_strength() {
        for product in [0x101D, 0x10C7] {
            let mut pad = pad(product);
            assert_eq!(number(&mut pad, "left-stick-curve-strength"), None);
            pad.set_option("left-stick-curve", curve::PRECISE.into()).unwrap();
            assert_eq!(number(&mut pad, "left-stick-curve-strength"), Some(100));
            pad.set_option("left-stick-curve-strength", 70.into()).unwrap();
            assert_eq!(number(&mut pad, "left-stick-curve"), Some(curve::PRECISE));
            // The neighbour is untouched.
            assert_eq!(number(&mut pad, "left-stick-invert-x"), Some(0));
        }
        let [x, y, ..] = points(curve::PRECISE, 0, 3).unwrap();
        assert_eq!([x, y], [PRECISE_3[1], PRECISE_3[0]]);
    }

    #[test]
    fn its_lights_read_as_they_were_written() {
        let mut pad = pad(0x101D);
        let fixed = LedEffect::Fixed {
            color: Rgb::new(10, 200, 30),
        };
        let breathing = LedEffect::Breathing {
            color: Rgb::new(0, 0, 255),
            period_ms: 10_000,
            brightness: Brightness::percent(60).unwrap(),
        };
        let cycle = LedEffect::Cycle {
            period_ms: 1000,
            brightness: Brightness::percent(80).unwrap(),
        };
        pad.set_option("light-slot", 3.into()).unwrap();
        for effect in [fixed, breathing, cycle, LedEffect::Off] {
            let now = pad.set_option("light", OptionValue::Light(effect)).unwrap();
            assert_eq!(now.value, OptionValue::Light(effect));
        }
    }

    #[test]
    fn a_colour_comes_back_from_its_hue() {
        for bytes in [
            [255, 0, 0],
            [255, 128, 0],
            [0, 255, 0],
            [0, 64, 255],
            [128, 0, 255],
            [90, 90, 90],
            [0, 0, 0],
        ] {
            let (hue, saturation, value) = hue_of(Rgb::from_bytes(bytes));
            let back = colour_of(hue, saturation, value).to_bytes();
            for (a, b) in bytes.into_iter().zip(back) {
                assert!(a.abs_diff(b) <= 5, "{bytes:?} came back as {back:?}");
            }
            // Writing it again changes nothing: a value read is a value kept.
            assert_eq!(hue_of(Rgb::from_bytes(back)).2, value);
        }
    }

    #[test]
    fn nothing_else_is_sent() {
        let mut link = GameSir::new(Answering::new((), |(), _: &[u8]| None));
        for message in 0..=0xFF {
            let is_allowed = matches!(message, WRITE | READ | SWITCH | WHICH | HERE);
            assert_eq!(link.send(&[message, 0, 0]).is_ok(), is_allowed);
        }
    }
}
