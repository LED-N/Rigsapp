//! Flydigi's Apex 5 and Vader 5 Pro, by cable or receiver: whole profiles of 840 bytes and lights
//! of 380, sent in packets of 20, then saved. The controller has four profiles for a PC; only the
//! one in use can be read without changing it, so it is the only one ever asked for.
//!
//! Left out: macros and keys of the keyboard (a button that has one stays as it is), its names,
//! the profiles for a Switch, the polling rate and the Home button (not sure of either), the
//! screen, resets, the restart. The Vader 5 with a firmware from 7.2 speaks another protocol: it
//! is refused.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{ANOTHER_EFFECT, BUTTON, PERCENT, SIDES, TURBO, byte_ends, curve, ends, percent, press, sum, units};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::field::{Field, code_of, value_of};
use crate::small_makers::{LIGHT, Layout, Link, PROFILE, SmallMouse, silence};
use crate::transport::Transport;

pub const FLYDIGI: u16 = 0x37D7;
pub const USAGE_PAGE: u16 = 0xFFA0;
const APEX_5: u16 = 0x2501;
const VADER_5: u16 = 0x2401;

pub fn is_known(product: u16) -> bool {
    matches!(product, APEX_5 | VADER_5)
}

/// The Vader's reports have no number.
pub fn reports(product: u16) -> &'static [u8] {
    if product == APEX_5 { &[3] } else { &[0] }
}

const LEN: usize = 32;
const PACKET: usize = 20;
const MARK: [u8; 2] = [0x5A, 0xA5];

const WHO: u8 = 1;
const SETTINGS: u8 = 3;
const SWITCH: u8 = 19;
const PRECISION: u8 = 21;
const SENSITIVITY: u8 = 22;
const SLEEP: u8 = 23;
/// A trigger's effect, then the one that follows the vibration.
const EFFECT: u8 = 81;
const EFFECT_OF_VIBRATION: u8 = 82;
const STATUS: u8 = 161;
const USE_PROFILE: u8 = 162;
const READ_PROFILE: u8 = 163;
const WRITE_PROFILE: u8 = 164;
const WRITE_PROFILE_PACKET: u8 = 165;
const SAVE: u8 = 166;
const READ_LIGHTS: u8 = 167;
const WRITE_LIGHTS: u8 = 168;
const WRITE_LIGHTS_PACKET: u8 = 169;

/// The switches of [`SWITCH`] Rigsapp may change.
const SWITCHES: [u8; 7] = [1, 4, 5, 6, 7, 8, 9];

/// The only messages ever sent.
fn is_allowed(command: u8, payload: &[u8]) -> bool {
    match command {
        SWITCH => SWITCHES.contains(&payload[0]) && payload[1] <= 1,
        PRECISION | SENSITIVITY | SLEEP | EFFECT | EFFECT_OF_VIBRATION => true,
        WHO | SETTINGS | STATUS | WRITE_PROFILE_PACKET | SAVE | WRITE_LIGHTS_PACKET => true,
        // The profiles after these are for a Switch.
        USE_PROFILE | READ_PROFILE | WRITE_PROFILE | READ_LIGHTS | WRITE_LIGHTS => payload[0] < PROFILES,
        _ => false,
    }
}

const PROFILES: u8 = 4;
const PROFILE_LEN: usize = 840;
const LIGHTS_LEN: usize = 380;
const SETTINGS_LEN: usize = 8;

/// The places of the memory, each read and written whole.
const IN_PROFILE: (u32, usize) = (0, PROFILE_LEN);
const IN_LIGHTS: (u32, usize) = (0x1000, LIGHTS_LEN);
const IN_SETTINGS: (u32, usize) = (0x2000, SETTINGS_LEN);
const WHICH_PROFILE: (u32, usize) = (0x3000, 1);

pub struct Flydigi<T: Transport> {
    transport: T,
    is_apex: bool,
    /// The profile and lights as last read, with the profile they are of.
    profile: Option<(u8, Vec<u8>)>,
    lights: Option<(u8, Vec<u8>)>,
    settings: Vec<u8>,
    settle: Duration,
}

impl<T: Transport> Flydigi<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            is_apex: product == APEX_5,
            profile: None,
            lights: None,
            settings: Vec::new(),
            settle: Duration::from_millis(500),
        }
    }

    fn send(&mut self, command: u8, payload: &[u8]) -> Result<(), Error> {
        if !is_allowed(command, payload) {
            return Err(Error::Refused(
                "this message is never sent to this controller".to_owned(),
            ));
        }
        let mut message = vec![MARK[0], MARK[1], command, payload.len() as u8];
        message.extend(payload);
        match command {
            // These say their length alone, without a sum; the second says a longer one.
            EFFECT => {}
            EFFECT_OF_VIBRATION => message[3] = 11,
            _ => {
                message[3] += 2;
                message.push(sum(&message[2..]));
            }
        }
        let numbered = usize::from(self.is_apex);
        let mut report = vec![0; LEN + 1 - numbered];
        report[0] = if self.is_apex { 3 } else { 0 };
        report[1..=message.len()].copy_from_slice(&message);
        Ok(self.transport.write(&report)?)
    }

    /// The next answer to `command`, from its command byte. What it says of its sticks many times
    /// a second is skipped.
    fn next(&mut self, command: u8, until: Instant) -> Result<Option<Vec<u8>>, Error> {
        let numbered = usize::from(self.is_apex);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match self.transport.read(left)? {
                Some(report) => {
                    let body = report.get(numbered..).unwrap_or_default();
                    if body.len() >= 26 && body[..2] == MARK && body[2] == command {
                        return Ok(Some(body[2..].to_vec()));
                    }
                }
                None => break,
            }
        }
        Ok(None)
    }

    fn ask(&mut self, command: u8, payload: &[u8], wait_ms: u64) -> Result<Vec<u8>, Error> {
        for _ in 0..3 {
            self.send(command, payload)?;
            if let Some(answer) = self.next(command, Instant::now() + Duration::from_millis(wait_ms))? {
                return Ok(answer);
            }
        }
        Err(silence())
    }

    /// The profile in use; asking for another would put it in use.
    fn in_use(&mut self) -> Result<u8, Error> {
        let profile = self.ask(STATUS, &[], 500)?[3];
        if profile < PROFILES {
            Ok(profile)
        } else {
            Err(Error::Refused("the controller uses a profile for a Switch".to_owned()))
        }
    }

    fn read_blob(&mut self, command: u8, len: usize) -> Result<(u8, Vec<u8>), Error> {
        let total = len / PACKET;
        for _ in 0..3 {
            let profile = self.in_use()?;
            self.send(command, &[profile, PACKET as u8])?;
            let until = Instant::now() + Duration::from_millis(1500);
            let mut packets: Vec<Option<Vec<u8>>> = vec![None; total];
            while packets.contains(&None) {
                let Some(answer) = self.next(command, until)? else {
                    break;
                };
                if usize::from(answer[1]) != total {
                    return Err(Error::Refused("the controller keeps another format".to_owned()));
                }
                if answer[3] == profile
                    && let Some(packet) = packets.get_mut(usize::from(answer[2]))
                {
                    *packet = Some(answer[4..4 + PACKET].to_vec());
                }
            }
            if let Some(whole) = packets.into_iter().collect::<Option<Vec<_>>>() {
                return Ok((profile, whole.concat()));
            }
        }
        Err(silence())
    }

    /// Sends what changed, then saves the profile in use, lights included.
    fn write_blob(&mut self, commands: (u8, u8), before: Option<(u8, Vec<u8>)>, bytes: &[u8]) -> Result<(), Error> {
        let changed = || Error::Refused("the controller changed profile: read it again".to_owned());
        let (profile, before) = before.ok_or_else(changed)?;
        if self.in_use()? != profile {
            return Err(changed());
        }
        let packets: Vec<(&[u8], bool)> = bytes
            .chunks(PACKET)
            .zip(before.chunks(PACKET))
            .map(|(now, before)| (now, now != before))
            .collect();
        let mut at = 0;
        for run in packets.chunk_by(|a, b| a.1 == b.1) {
            if run[0].1 {
                self.ask(commands.0, &[profile, at as u8, run.len() as u8, PACKET as u8], 500)?;
                for (index, (packet, _)) in run.iter().enumerate() {
                    let mut payload = vec![index as u8];
                    payload.extend(*packet);
                    self.ask(commands.1, &payload, 500)?;
                }
            }
            at += run.len();
        }
        // The mark of this version of the profile: another one each time, never "empty".
        let tag = match &self.profile {
            Some((_, bytes)) => u16::from_le_bytes([bytes[225], bytes[226]]).wrapping_add(1),
            None => 1,
        };
        let tag = if tag == 0xFFFF { 1 } else { tag };
        self.ask(SAVE, &tag.to_le_bytes(), 10_000)?;
        Ok(())
    }

    /// A trigger's effect is kept by the profile, but starts only when it is sent. Reading the
    /// profile stops it too.
    fn start_effects(&mut self) -> Result<(), Error> {
        let Some((_, profile)) = self.profile.clone().filter(|_| self.is_apex) else {
            return Ok(());
        };
        sleep(self.settle);
        for (side, effect) in profile[FORCE..FORCE + 40].chunks_exact(20).enumerate() {
            let side = side as u8 + 1;
            let [start, a, b, c, matched, ..] = effect[10..] else {
                continue;
            };
            let some = |value: u8| value.max(1);
            let matched = u8::from(matched == 1);
            let payload = match effect[0] {
                1 => vec![1, side, 1, start, some(a), matched],
                2 => vec![1, side, 2, start, some(a), some(b), some(c), matched],
                3 => vec![1, side, 3, start, a, some(b), 0, matched],
                4 => vec![1, side, 4, start, 255, 1],
                5 => {
                    let bound = [
                        side, 2, effect[2], effect[3], effect[4], effect[5], effect[6], effect[7],
                    ];
                    self.ask(EFFECT_OF_VIBRATION, &bound, 500)?;
                    continue;
                }
                _ => vec![1, side, 0],
            };
            self.ask(EFFECT, &payload, 500)?;
        }
        Ok(())
    }
}

impl<T: Transport + Send> Link for Flydigi<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match (place, len) {
            IN_PROFILE => {
                let read = self.read_blob(READ_PROFILE, PROFILE_LEN)?;
                self.profile = Some(read.clone());
                self.start_effects()?;
                Ok(read.1)
            }
            IN_LIGHTS => {
                let read = self.read_blob(READ_LIGHTS, LIGHTS_LEN)?;
                self.lights = Some(read.clone());
                Ok(read.1)
            }
            IN_SETTINGS => {
                self.settings = self.ask(SETTINGS, &[], 500)?[3..3 + SETTINGS_LEN].to_vec();
                Ok(self.settings.clone())
            }
            WHICH_PROFILE => Ok(vec![self.in_use()?]),
            _ => Err(Error::Refused("unknown place".to_owned())),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        match (place, bytes.len()) {
            IN_PROFILE => {
                let before = self.profile.clone();
                self.write_blob((WRITE_PROFILE, WRITE_PROFILE_PACKET), before, bytes)
            }
            IN_LIGHTS => {
                let before = self.lights.clone();
                self.write_blob((WRITE_LIGHTS, WRITE_LIGHTS_PACKET), before, bytes)
            }
            IN_SETTINGS => {
                let before = self.settings.clone();
                for bit in SWITCHES {
                    // Two pairs of bytes: which it has, which are on.
                    let (at, mask) = (1 + usize::from((bit - 1) / 8) * 2, 1 << ((bit - 1) % 8));
                    let on = bytes[at] & mask;
                    if before.get(at).is_some_and(|before| before & mask != on) {
                        self.ask(SWITCH, &[bit, u8::from(on != 0)], 500)?;
                    }
                }
                for (at, command) in [(4, SLEEP), (6, PRECISION), (7, SENSITIVITY)] {
                    if before.get(at) != Some(&bytes[at]) {
                        self.ask(command, &[bytes[at]], 500)?;
                    }
                }
                Ok(())
            }
            WHICH_PROFILE => {
                self.ask(USE_PROFILE, bytes, 1000)?;
                self.profile = None;
                self.lights = None;
                Ok(())
            }
            _ => Err(Error::Refused("unknown place".to_owned())),
        }
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let raw = self.ask(WHO, &[], 500)?[9];
        let level = raw & 0x0F;
        if level > 5 {
            return Ok(None);
        }
        let is_charging = raw >> 4 == 1;
        Ok(Some(BatteryStatus {
            feature: 0,
            level: if is_charging {
                BatteryLevel::Unknown
            } else {
                BatteryLevel::Percent(level * 20)
            },
            charging: if is_charging {
                Charging::Charging
            } else {
                Charging::Discharging
            },
            raw: [raw, 0, 0, 0],
        }))
    }
}

/// Where things are in a profile.
pub(super) const KEYS: usize = 13;
pub(super) const STICKS: usize = 109;
pub(super) const TRIGGERS: usize = 123;
pub(super) const MOTION: usize = 137;
pub(super) const VIBRATION: usize = 145;
pub(super) const TRIGGER_MOTORS: usize = 154;
const FORCE: usize = 185;
const STICKS_PLAYED: usize = 790;

/// Every button with its place in the table; the last ones cannot be the job of another.
pub(super) const BUTTONS: [(&str, u8, i32); 25] = [
    ("a", 4, press::A),
    ("b", 5, press::B),
    ("x", 7, press::X),
    ("y", 8, press::Y),
    ("up", 0, press::UP),
    ("down", 2, press::DOWN),
    ("left", 3, press::LEFT),
    ("right", 1, press::RIGHT),
    ("lb", 10, press::LEFT_BUMPER),
    ("rb", 11, press::RIGHT_BUMPER),
    ("lt", 12, press::LEFT_TRIGGER),
    ("rt", 13, press::RIGHT_TRIGGER),
    ("ls", 14, press::LEFT_STICK),
    ("rs", 15, press::RIGHT_STICK),
    ("view", 6, press::VIEW),
    ("menu", 9, press::MENU),
    ("home", 27, press::HOME),
    ("m1", 18, press::OWN),
    ("m2", 19, press::OWN),
    ("m3", 20, press::OWN),
    ("m4", 21, press::OWN),
    ("m5", 22, press::OWN),
    ("m6", 23, press::OWN),
    ("c", 16, press::OWN),
    ("z", 17, press::OWN),
];
pub(super) const ITSELF: u8 = 255;

/// The buttons another one can stand for, with their numbers.
fn jobs() -> Vec<(u8, i32)> {
    BUTTONS
        .iter()
        .filter(|(_, _, job)| *job != press::OWN)
        .map(|&(_, code, job)| (code, job))
        .collect()
}

/// The first settings of a profile are at the same place in the older controllers: `whole` is how
/// much of it each reads.
pub(super) fn job(whole: (u32, usize), name: &str, code: u8) -> Field {
    let at = KEYS + 3 * usize::from(code);
    let codes = jobs();
    let back = codes.clone();
    let mut choices = vec![press::OWN];
    choices.extend(codes.iter().map(|&(_, job)| job));
    Field::new(
        format!("{BUTTON}{name}"),
        OptionKind::Choice(choices),
        whole,
        // A macro or a key of the keyboard: not shown, so never lost.
        move |bytes| match bytes[at] {
            target if target == ITSELF || target == code => Some(press::OWN),
            target => value_of(&codes, target),
        },
        move |bytes, job| {
            bytes[at] = if job == press::OWN {
                ITSELF
            } else {
                code_of(&back, job)?
            };
            Some(())
        },
    )
}

/// Presses again and again while held.
pub(super) fn turbo(whole: (u32, usize), name: &str, code: u8) -> Field {
    let at = KEYS + 3 * usize::from(code);
    Field::new(
        format!("{TURBO}{name}"),
        OptionKind::Switch,
        whole,
        move |bytes| Some(i32::from(bytes[at + 1] != 0)),
        move |bytes, on| {
            if on != 0 && bytes[at] == ITSELF {
                bytes[at] = code;
            }
            bytes[at + 1] = u8::from(on != 0);
            if bytes[at + 2] == 0 {
                bytes[at + 2] = 10;
            }
            Some(())
        },
    )
}

/// What the controller plays of a stick's curve: its height at nine places, from 50 to 150. The
/// curve goes from the start to the end by two points, each placed between them, of 127.
fn played(start: i32, end: i32, points: [u8; 4]) -> [u8; 9] {
    let [x1, y1, x2, y2] = points.map(f64::from);
    let (start, end) = (f64::from(start), f64::from(end));
    let across = |x: f64| (start + (end - start) * x / 127.0).round();
    let up = |y: f64| (100.0 * y / 127.0).round();
    let nodes = [(start, 0.0), (across(x1), up(y1)), (across(x2), up(y2)), (end, 100.0)];
    std::array::from_fn(|index| {
        let x = index as f64 * 12.5;
        let height = if x <= start {
            0.0
        } else {
            nodes
                .windows(2)
                .find(|pair| x <= pair[1].0 && pair[0].0 < pair[1].0)
                .map_or(100.0, |pair| {
                    let [(x0, y0), (x1, y1)] = [pair[0], pair[1]];
                    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
                })
        };
        height.clamp(0.0, 100.0) as u8 + 50
    })
}

/// The shapes of a stick, by the first of their two points.
pub(super) const SHAPES: [(i32, u8, [u8; 2]); 3] = [
    (curve::STRAIGHT, 0, [63, 63]),
    (curve::QUICK, 1, [64, 96]),
    (curve::STEADY, 2, [64, 32]),
];

fn stick(fields: &mut Vec<Field>, side: usize) {
    let prefix = format!("{}-stick", SIDES[side]);
    let at = STICKS + 7 * side;
    let play = STICKS_PLAYED + 12 * side;
    let refresh = move |bytes: &mut [u8]| {
        let points = [bytes[at + 2], bytes[at + 3], bytes[at + 4], bytes[at + 5]];
        let nine = played(i32::from(bytes[at + 1]), 100 - i32::from(bytes[play + 11]), points);
        bytes[play] = bytes[at];
        bytes[play + 1..play + 10].copy_from_slice(&nine);
    };
    let both = ends(
        &prefix,
        IN_PROFILE,
        100,
        // Past 100, they say something else than a dead zone.
        move |bytes| {
            let (start, edge) = (bytes[at + 1], bytes[play + 11]);
            (start <= 100 && edge <= 100).then_some([i32::from(start), 100 - i32::from(edge)])
        },
        move |bytes, [start, end]| {
            bytes[at + 1] = u8::try_from(start).ok()?;
            bytes[play + 11] = u8::try_from(100 - end).ok()?;
            Some(())
        },
    );
    fields.extend(both.map(|field| field.sealed(refresh)));
    fields.push(
        Field::new(
            format!("{prefix}-curve"),
            OptionKind::Choice(vec![curve::STRAIGHT, curve::QUICK, curve::STEADY, curve::OWN]),
            IN_PROFILE,
            move |bytes| match bytes[at] {
                _ if bytes[at + 1] > 100 => None,
                3 => Some(curve::OWN),
                code => SHAPES.iter().find(|shape| shape.1 == code).map(|shape| shape.0),
            },
            move |bytes, value| {
                bytes[at] = 3;
                if value != curve::OWN {
                    let (_, code, [x, y]) = *SHAPES.iter().find(|shape| shape.0 == value)?;
                    bytes[at] = code;
                    bytes[at + 2..at + 6].copy_from_slice(&[x, y, 127, 127]);
                }
                Some(())
            },
        )
        .sealed(refresh),
    );
    fields.push(Field::codes(
        format!("{prefix}-square"),
        IN_PROFILE,
        play + 10,
        &[(1, 0), (0, 1)],
    ));
}

/// The effects of a trigger that pushes back, by their number.
pub mod effect {
    pub const NONE: i32 = 0;
    /// Resists all along, as a gas pedal.
    pub const PEDAL: i32 = 1;
    /// Shakes past a point, as a machine gun.
    pub const MACHINE_GUN: i32 = 2;
    /// Resists, then gives way.
    pub const SHOT: i32 = 3;
    /// Stops there: a click.
    pub const WALL: i32 = 4;
    /// Shakes with the game's vibration.
    pub const VIBRATION: i32 = 5;
}

/// A setting of an effect: where it is in the 20 bytes of its trigger, what it reaches there, and
/// what it has at first.
struct Knob {
    effect: i32,
    name: &'static str,
    at: usize,
    most: i32,
    first: u8,
}

const KNOBS: [Knob; 15] = [
    Knob {
        effect: effect::PEDAL,
        name: "start",
        at: 10,
        most: 192,
        first: 50,
    },
    Knob {
        effect: effect::PEDAL,
        name: "strength",
        at: 11,
        most: 255,
        first: 40,
    },
    Knob {
        effect: effect::MACHINE_GUN,
        name: "start",
        at: 10,
        most: 192,
        first: 50,
    },
    Knob {
        effect: effect::MACHINE_GUN,
        name: "pressure",
        at: 11,
        most: 255,
        first: 25,
    },
    Knob {
        effect: effect::MACHINE_GUN,
        name: "strength",
        at: 12,
        most: 255,
        first: 20,
    },
    Knob {
        effect: effect::MACHINE_GUN,
        name: "speed",
        at: 13,
        most: 255,
        first: 20,
    },
    Knob {
        effect: effect::SHOT,
        name: "start",
        at: 10,
        most: 192,
        first: 50,
    },
    Knob {
        effect: effect::SHOT,
        name: "travel",
        at: 11,
        most: 255,
        first: 30,
    },
    Knob {
        effect: effect::SHOT,
        name: "strength",
        at: 12,
        most: 255,
        first: 40,
    },
    Knob {
        effect: effect::WALL,
        name: "start",
        at: 10,
        most: 200,
        first: 60,
    },
    Knob {
        effect: effect::VIBRATION,
        name: "travel",
        at: 4,
        most: 200,
        first: 50,
    },
    Knob {
        effect: effect::VIBRATION,
        name: "pressure",
        at: 2,
        most: 255,
        first: 10,
    },
    Knob {
        effect: effect::VIBRATION,
        name: "strength",
        at: 3,
        most: 200,
        first: 50,
    },
    Knob {
        effect: effect::VIBRATION,
        name: "speed",
        at: 7,
        most: 255,
        first: 20,
    },
    // Not a level: only its first value counts.
    Knob {
        effect: effect::WALL,
        name: "",
        at: 11,
        most: 255,
        first: 255,
    },
];

fn trigger_effect(fields: &mut Vec<Field>, side: usize) {
    let prefix = format!("{}-trigger-effect", SIDES[side]);
    let base = FORCE + 20 * side;
    // What the vibration effect keeps twice, and what never changes.
    let seal = move |bytes: &mut [u8]| {
        if i32::from(bytes[base]) == effect::VIBRATION {
            bytes[base + 5..base + 7].copy_from_slice(&[1, 1]);
            bytes[base + 10] = bytes[base + 4];
            bytes[base + 11] = bytes[base + 7];
            bytes[base + 12..base + 14].copy_from_slice(&[1, 90]);
        }
    };
    fields.push(
        Field::new(
            prefix.clone(),
            OptionKind::Choice((effect::NONE..=effect::VIBRATION).collect()),
            IN_PROFILE,
            move |bytes| Some(i32::from(bytes[base])),
            move |bytes, value| {
                if i32::from(bytes[base]) == value {
                    return Some(());
                }
                bytes[base] = u8::try_from(value).ok()?;
                bytes[base + 1] = if value == effect::VIBRATION { 2 } else { 0 };
                if value != effect::NONE {
                    bytes[base + 10..base + 20].fill(0);
                    // The game sees nothing before the start.
                    bytes[base + 14] = 1;
                }
                for knob in KNOBS.iter().filter(|knob| knob.effect == value) {
                    bytes[base + knob.at] = knob.first;
                }
                Some(())
            },
        )
        .sealed(seal),
    );
    for name in ["start", "travel", "pressure", "strength", "speed"] {
        let knob = move |bytes: &[u8]| {
            KNOBS
                .iter()
                .find(|knob| knob.effect == i32::from(bytes[base]) && knob.name == name)
        };
        fields.push(
            Field::new(
                format!("{prefix}-{name}"),
                PERCENT,
                IN_PROFILE,
                move |bytes| {
                    let knob = knob(bytes)?;
                    Some(percent(i32::from(bytes[base + knob.at]), knob.most)).filter(|value| *value <= 100)
                },
                move |bytes, value| {
                    let knob = knob(bytes)?;
                    let least = if knob.name == "start" { 0 } else { 1 };
                    bytes[base + knob.at] = u8::try_from(units(value, knob.most).max(least)).ok()?;
                    Some(())
                },
            )
            .sealed(seal),
        );
    }
}

/// The least and the most a motor turns, at two bytes that stay in this order.
fn window(fields: &mut Vec<Field>, whole: (u32, usize), id: &str, at: usize) {
    for (which, id) in [(0, format!("{id}-least")), (1, id.to_owned())] {
        fields.push(Field::new(
            id,
            PERCENT,
            whole,
            move |bytes| Some(percent(i32::from(bytes[at + which]), 255)),
            move |bytes, value| {
                bytes[at + which] = u8::try_from(units(value, 255)).ok()?;
                if bytes[at] > bytes[at + 1] {
                    bytes[at + 1 - which] = bytes[at + which];
                }
                Some(())
            },
        ));
    }
}

/// One of the switches of the controller, when it has it.
fn switch(id: &str, number: usize) -> Field {
    let (at, mask) = ((number - 1) / 8 * 2, 1u8 << ((number - 1) % 8));
    Field::new(
        id,
        OptionKind::Switch,
        IN_SETTINGS,
        move |bytes| (bytes[at] & mask != 0).then_some(i32::from(bytes[at + 1] & mask != 0)),
        move |bytes, on| {
            bytes[at + 1] = bytes[at + 1] & !mask | if on == 0 { 0 } else { mask };
            Some(())
        },
    )
}

/// The lights are ten pictures shown in turn, which Rigsapp draws. The controller also keeps the
/// name of the effect they come from.
pub(super) struct Lights {
    pub leds: usize,
    /// The numbers of the effects.
    pub off: u8,
    pub breathing: u8,
    pub fixed: u8,
    pub rainbow: u8,
    /// Where the colour of a light is in a picture, counted in colours.
    pub place: fn(frame: usize, led: usize) -> usize,
}

const LIGHTS: Lights = Lights {
    leds: LEDS,
    off: 0,
    breathing: 3,
    fixed: 4,
    rainbow: 6,
    place: |frame, led| frame * LEDS + led,
};

const LEDS: usize = 12;
pub(super) const FRAMES: usize = 10;
pub(super) const FRAMES_AT: usize = 20;

/// The colours of the rainbow, from 0 to 1.
fn rainbow(place: f32) -> Rgb {
    let part = |shift: f32| {
        let away = ((place + shift).fract() * 6.0 - 3.0).abs() - 1.0;
        (away.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Rgb::new(part(0.0), part(2.0 / 3.0), part(1.0 / 3.0))
}

/// How long the ten pictures take, supposing that the controller counts in tenths of a second.
const TENTHS: u32 = 100;

impl Lights {
    pub fn effect_of(&self, bytes: &[u8]) -> Option<LedEffect> {
        let period_ms = u16::try_from((u32::from(bytes[5]) * TENTHS).clamp(1000, 10_000)).ok()?;
        let brightness = Brightness::percent(bytes[6].clamp(1, 100))?;
        let colour = |frame: usize| {
            let at = FRAMES_AT + (self.place)(frame, 0) * 3;
            Rgb::new(bytes[at], bytes[at + 1], bytes[at + 2])
        };
        Some(match bytes[8] {
            effect if effect == self.off => LedEffect::Off,
            effect if effect == self.fixed => LedEffect::Fixed { color: colour(0) },
            effect if effect == self.breathing => LedEffect::Breathing {
                color: colour(FRAMES / 2),
                period_ms,
                brightness,
            },
            effect if effect == self.rainbow => LedEffect::Cycle { period_ms, brightness },
            _ => ANOTHER_EFFECT,
        })
    }

    pub fn draw(&self, bytes: &mut [u8], effect: LedEffect) -> Option<()> {
        let (mode, timing) = match effect {
            LedEffect::Off => (self.off, None),
            LedEffect::Fixed { .. } => (self.fixed, None),
            LedEffect::Breathing {
                period_ms, brightness, ..
            } => (self.breathing, Some((period_ms, brightness))),
            LedEffect::Cycle { period_ms, brightness } => (self.rainbow, Some((period_ms, brightness))),
            LedEffect::Unknown(_) => return None,
        };
        if let Some((period_ms, brightness)) = timing {
            bytes[5] = u8::try_from(u32::from(period_ms) / TENTHS).ok()?.max(1);
            bytes[6] = brightness.value();
        }
        // The first and last picture shown.
        bytes[3..5].copy_from_slice(&[0, FRAMES as u8 - 1]);
        bytes[8] = mode;
        for frame in 0..FRAMES {
            for led in 0..self.leds {
                let colour = match effect {
                    LedEffect::Fixed { color } => color,
                    LedEffect::Breathing { color, .. } => {
                        let from_top = frame.abs_diff(FRAMES / 2);
                        let dim = |part: u8| (usize::from(part) * (FRAMES / 2 - from_top) / (FRAMES / 2)) as u8;
                        Rgb::from_bytes(color.to_bytes().map(dim))
                    }
                    LedEffect::Cycle { .. } => rainbow(led as f32 / self.leds as f32 + frame as f32 / FRAMES as f32),
                    _ => Rgb::new(0, 0, 0),
                };
                let at = FRAMES_AT + (self.place)(frame, led) * 3;
                bytes[at..at + 3].copy_from_slice(&colour.to_bytes());
            }
        }
        Some(())
    }
}

fn light_fields() -> [Field; 3] {
    let knows = |bytes: &[u8]| usize::from(bytes[7]) == LEDS;
    [
        Field::light(
            LIGHT,
            &[0, 1, 0x0A, 3],
            IN_LIGHTS,
            move |bytes| LIGHTS.effect_of(bytes).filter(|_| knows(bytes)),
            |bytes, effect| LIGHTS.draw(bytes, effect),
        ),
        // The other effects have their own.
        Field::new(
            "light-brightness",
            PERCENT,
            IN_LIGHTS,
            |bytes| {
                (![LIGHTS.off, LIGHTS.breathing, LIGHTS.rainbow].contains(&bytes[8]) && bytes[6] <= 100)
                    .then_some(i32::from(bytes[6]))
            },
            |bytes, value| {
                bytes[6] = u8::try_from(value).ok()?;
                Some(())
            },
        ),
        Field::switch("light-with-vibration", IN_LIGHTS, 9),
    ]
}

/// Where a trigger starts and ends to count; the two points of its curve follow.
pub(super) fn trigger_ends(fields: &mut Vec<Field>, whole: (u32, usize), side: &str, at: usize) {
    let straight = move |bytes: &mut [u8]| {
        let (start, end) = (bytes[at + 1], bytes[at + 6]);
        bytes[at + 2..at + 6].copy_from_slice(&[start, start, end, end]);
    };
    let ends = byte_ends(&format!("{side}-trigger"), whole, 255, [at + 1, at + 6]);
    fields.extend(ends.map(|field| field.sealed(straight)));
}

/// The motors of the grips.
pub(super) fn vibration(fields: &mut Vec<Field>, whole: (u32, usize)) {
    fields.push(Field::codes("vibration", whole, VIBRATION, &[(255, 0), (0, 1)]));
    for (side, name) in SIDES.into_iter().enumerate() {
        window(fields, whole, &format!("vibration-{name}"), VIBRATION + 2 + 4 * side);
    }
}

/// The motors of the triggers.
pub(super) fn trigger_vibration(fields: &mut Vec<Field>, whole: (u32, usize)) {
    let shared = |id: &str, at: usize, most: i32| {
        let both = [TRIGGER_MOTORS + 1 + at, TRIGGER_MOTORS + 15 + at];
        Field::new(
            id,
            PERCENT,
            whole,
            move |bytes| Some(percent(i32::from(bytes[both[0]]), most)).filter(|value| *value <= 100),
            move |bytes, value| {
                for at in both {
                    bytes[at] = u8::try_from(units(value, most)).ok()?;
                }
                Some(())
            },
        )
    };
    fields.extend([
        Field::codes("trigger-vibration", whole, TRIGGER_MOTORS, &[(255, 0), (0, 1)]),
        shared("trigger-vibration-strength", 5, 100),
        shared("trigger-vibration-threshold", 3, 255),
    ]);
    for (side, name) in SIDES.into_iter().enumerate() {
        window(
            fields,
            whole,
            &format!("{name}-trigger-vibration"),
            TRIGGER_MOTORS + 2 + 14 * side,
        );
    }
}

/// The controller's own movement, turned into a stick's.
pub(super) fn motion(fields: &mut Vec<Field>, whole: (u32, usize)) {
    fields.extend([
        Field::codes("motion-output", whole, MOTION, &[(0, 0), (1, 1), (2, 2)]).sealed(|bytes| {
            // As its app does: a wheel for the left stick, an aim for the right one.
            bytes[MOTION + 6] = u8::from(bytes[MOTION] == 1);
            // A new controller also starts it with Up.
            if bytes[MOTION + 7] == 0 {
                bytes[MOTION + 7] = 255;
            }
        }),
        Field::codes("motion", whole, MOTION + 2, &[(1, 1), (0, 2)]),
        Field::codes("motion-button", whole, MOTION + 1, &jobs()),
        Field::range("motion-start", whole, MOTION + 3, (0, 100, 1), 1),
        Field::range("motion-sensitivity", whole, MOTION + 4, (0, 100, 1), 1)
            .sealed(|bytes| bytes[MOTION + 5] = bytes[MOTION + 4]),
    ]);
}

fn fields(is_apex: bool, has_lights: bool) -> Vec<Field> {
    let mut fields = vec![Field::codes(
        PROFILE,
        WHICH_PROFILE,
        0,
        &[(0, 1), (1, 2), (2, 3), (3, 4)],
    )];
    for (name, code, _) in BUTTONS {
        if !(is_apex && matches!(name, "c" | "z")) {
            fields.push(job(IN_PROFILE, name, code));
        }
    }
    fields.extend(
        BUTTONS[..12]
            .iter()
            .map(|&(name, code, _)| turbo(IN_PROFILE, name, code)),
    );
    for (side, name) in SIDES.into_iter().enumerate() {
        stick(&mut fields, side);
        trigger_ends(&mut fields, IN_PROFILE, name, TRIGGERS + 7 * side);
        if is_apex {
            trigger_effect(&mut fields, side);
        }
    }
    vibration(&mut fields, IN_PROFILE);
    if !is_apex {
        trigger_vibration(&mut fields, IN_PROFILE);
    }
    motion(&mut fields, IN_PROFILE);
    fields.extend([
        Field::range("sleep-minutes", IN_SETTINGS, 4, (0, 60, 1), 1),
        Field::codes(
            "stick-precision",
            IN_SETTINGS,
            6,
            &[(1, 8), (4, 9), (2, 10), (5, 11), (3, 12), (6, 14), (7, 16)],
        ),
        Field::codes(
            "stick-speed",
            IN_SETTINGS,
            7,
            &[(20, 1), (19, 2), (18, 3), (17, 4), (16, 5), (15, 6), (14, 7)],
        ),
        switch("profile-shortcut", 1),
        switch("turbo-shortcut", 4),
        switch("stick-steady", 5),
        switch("stick-calibration", 6),
        switch("stick-rebound", 7),
    ]);
    if is_apex {
        fields.extend([switch("screen-status", 8), switch("screen-always", 9)]);
    }
    if has_lights {
        fields.extend(light_fields());
    }
    fields
}

pub fn connect<T: Transport + Send + 'static>(mut link: Flydigi<T>) -> Result<SmallMouse, Error> {
    let who = link.ask(WHO, &[], 500)?;
    let (model, firmware) = (who[3], who[13]);
    let name = match model {
        128 | 129 | 133..=136 if link.is_apex => "Apex 5",
        130 | 144 | 145 if !link.is_apex && firmware == 0x71 => "Vader 5 Pro",
        130 | 144 | 145 => {
            return Err(Error::Refused(
                "this Vader 5 Pro has a firmware from 7.2, which speaks another language".to_owned(),
            ));
        }
        _ => return Err(Error::Refused(format!("unknown Flydigi controller, number {model}"))),
    };
    // The lights of a model may have another format.
    let has_lights = match link.read_blob(READ_LIGHTS, LIGHTS_LEN) {
        Ok(_) => true,
        Err(Error::Refused(_)) => false,
        Err(error) => return Err(error),
    };
    let layout = Layout {
        maker: "Flydigi",
        name: name.to_owned(),
        fields: fields(link.is_apex, has_lights),
        has_battery: true,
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
        in_use: u8,
        /// What it runs, and what it would find again after being off.
        profile: Vec<u8>,
        lights: Vec<u8>,
        saved: (Vec<u8>, Vec<u8>),
        settings: Vec<u8>,
        writes_at: usize,
        effects: Vec<Vec<u8>>,
    }

    impl Pad {
        fn new() -> Self {
            let mut profile = vec![0; PROFILE_LEN];
            for key in profile[KEYS..STICKS].chunks_exact_mut(3) {
                key[0] = ITSELF;
            }
            for side in 0..2 {
                profile[STICKS + 7 * side..][..7].copy_from_slice(&[0, 0, 63, 63, 127, 127, 127]);
                profile[TRIGGERS + 7 * side..][..7].copy_from_slice(&[0, 0, 0, 0, 255, 255, 255]);
                profile[STICKS_PLAYED + 12 * side..][..12]
                    .copy_from_slice(&[0, 50, 62, 75, 87, 100, 112, 125, 137, 150, 0, 0]);
            }
            profile[MOTION..][..8].copy_from_slice(&[0, 12, 0, 4, 25, 20, 0, 0]);
            profile[VIBRATION..][..9].copy_from_slice(&[0, 0, 60, 255, 50, 0, 80, 255, 50]);
            let mut lights = vec![0; LIGHTS_LEN];
            lights[3..9].copy_from_slice(&[0, 9, 20, 60, 12, 7]);
            Self {
                in_use: 1,
                saved: (profile.clone(), lights.clone()),
                profile,
                lights,
                settings: vec![0xFB, 0x7B, 1, 0, 15, 0, 2, 17],
                writes_at: 0,
                effects: Vec::new(),
            }
        }
    }

    fn answer(pad: &mut Pad, report: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (LEN, 3));
        let (command, len) = (report[3], usize::from(report[4]));
        let payload = &report[5..3 + len.max(2)];
        if !matches!(command, EFFECT | EFFECT_OF_VIBRATION) {
            assert_eq!(report[3 + len], sum(&report[3..3 + len]));
        }
        let mut body = vec![0, 1];
        match command {
            WHO => {
                body = vec![0, 0, 128, 2, 0, 0, 0, 0, 4, 0, 0, 0, 0x70, 0x45];
            }
            SETTINGS => {
                body = vec![0, 0];
                body.extend(&pad.settings);
            }
            STATUS => body = vec![0, 0, pad.in_use, 1, 0, 1, 0, 1, 0, 1, 0],
            USE_PROFILE => pad.in_use = payload[0],
            READ_PROFILE | READ_LIGHTS => {
                assert_eq!(payload, [pad.in_use, 20]);
                let bytes = if command == READ_PROFILE {
                    &pad.profile
                } else {
                    &pad.lights
                };
                let total = bytes.len() / PACKET;
                return bytes
                    .chunks(PACKET)
                    .enumerate()
                    .map(|(index, packet)| {
                        let mut reply = vec![4, 0x5A, 0xA5, command, total as u8, index as u8, pad.in_use];
                        reply.extend(packet);
                        reply.resize(LEN, 0);
                        reply
                    })
                    .collect();
            }
            WRITE_PROFILE | WRITE_LIGHTS => pad.writes_at = usize::from(payload[1]),
            WRITE_PROFILE_PACKET | WRITE_LIGHTS_PACKET => {
                let at = (pad.writes_at + usize::from(payload[0])) * PACKET;
                let into = if command == WRITE_PROFILE_PACKET {
                    &mut pad.profile
                } else {
                    &mut pad.lights
                };
                into[at..at + PACKET].copy_from_slice(&payload[1..]);
            }
            SAVE => {
                pad.profile[225..227].copy_from_slice(payload);
                pad.saved = (pad.profile.clone(), pad.lights.clone());
            }
            SWITCH => {
                let (at, mask) = (1 + usize::from(payload[0] - 1) / 8 * 2, 1 << ((payload[0] - 1) % 8));
                pad.settings[at] = pad.settings[at] & !mask | if payload[1] == 0 { 0 } else { mask };
            }
            SLEEP => pad.settings[4] = payload[0],
            PRECISION => pad.settings[6] = payload[0],
            SENSITIVITY => pad.settings[7] = payload[0],
            EFFECT | EFFECT_OF_VIBRATION => pad.effects.push(report[3..16].to_vec()),
            _ => panic!("unknown message {command}"),
        }
        let mut reply = vec![4, 0x5A, 0xA5, command];
        reply.extend(body);
        reply.resize(LEN, 0);
        vec![reply]
    }

    fn pad() -> (SmallMouse, Answering<Pad>) {
        let fake = Answering::with_many(Pad::new(), answer);
        let mut link = Flydigi::new(fake.clone(), APEX_5);
        link.settle = Duration::ZERO;
        (connect(link).unwrap(), fake)
    }

    #[test]
    fn a_new_curve_is_played_as_the_factory_one() {
        assert_eq!(
            played(0, 100, [63, 63, 127, 127]),
            [50, 62, 75, 87, 100, 112, 125, 137, 150]
        );
        // Six tenths without an answer.
        let nine = played(60, 100, [63, 63, 127, 127]);
        assert_eq!(nine[..5], [50; 5]);
        assert_eq!(nine[8], 150);
        assert!(nine.is_sorted());
    }

    #[test]
    fn each_setting_is_kept_and_saved() {
        let (mut pad, fake) = pad();
        assert_eq!(pad.name(), "Apex 5");
        for (id, value) in [
            ("button-m1", press::A),
            ("button-m1", press::OWN),
            ("turbo-b", 1),
            ("left-stick-start", 12),
            ("left-stick-end", 95),
            ("right-stick-curve", curve::QUICK),
            ("right-stick-square", 0),
            ("right-trigger-end", 60),
            ("vibration-left", 70),
            ("vibration-left-least", 80),
            ("vibration", 0),
            ("left-trigger-effect", effect::MACHINE_GUN),
            ("left-trigger-effect-speed", 50),
            ("right-trigger-effect", effect::VIBRATION),
            ("right-trigger-effect-strength", 80),
            ("motion-output", 2),
            ("motion", 1),
            ("sleep-minutes", 0),
            ("stick-precision", 12),
            ("screen-always", 1),
            ("light-with-vibration", 1),
            ("light-brightness", 40),
            ("profile", 3),
        ] {
            let now = pad.set_option(id, value.into()).unwrap();
            assert_eq!(now.value, value.into(), "{id}");
        }
        let state = fake.state();
        assert_eq!((&state.saved.0, &state.saved.1), (&state.profile, &state.lights));
        let side = &state.profile[FORCE + 20..FORCE + 40];
        assert_eq!(side[..8], [5, 2, 10, 160, 50, 1, 1, 20]);
        assert!(
            state
                .effects
                .iter()
                .any(|sent| sent[..3] == [EFFECT, 8, 1] && sent[4] == 2)
        );
        assert!(
            state
                .effects
                .iter()
                .any(|sent| sent[..4] == [EFFECT_OF_VIBRATION, 11, 2, 2])
        );
    }

    #[test]
    fn lights_are_drawn_and_recognised() {
        let (mut pad, _) = pad();
        let color = Rgb::new(200, 100, 50);
        let brightness = Brightness::percent(60).unwrap();
        for effect in [
            LedEffect::Fixed { color },
            LedEffect::Breathing {
                color,
                period_ms: 3000,
                brightness,
            },
            LedEffect::Cycle {
                period_ms: 5000,
                brightness,
            },
            LedEffect::Off,
        ] {
            let kept = pad.set_option(LIGHT, OptionValue::Light(effect)).unwrap();
            assert_eq!(kept.value, OptionValue::Light(effect));
        }
        assert_eq!(rainbow(0.0), Rgb::new(255, 0, 0));
        assert_eq!(rainbow(1.0 / 3.0), Rgb::new(0, 255, 0));
    }

    #[test]
    fn a_macro_is_left_alone() {
        let (mut pad, fake) = pad();
        fake.state().profile[KEYS + 3 * 18] = 32;
        let image = pad.read_image().unwrap();
        assert!(pad.options(&image).iter().all(|option| option.id != "button-m1"));
    }

    #[test]
    fn nothing_else_is_sent() {
        for command in 0..=0xFF {
            let known = [
                1, 3, 19, 21, 22, 23, 81, 82, 161, 162, 163, 164, 165, 166, 167, 168, 169,
            ];
            assert_eq!(is_allowed(command, &[1, 0]), known.contains(&command), "{command}");
        }
        for profile in PROFILES..=0xFF {
            assert!(!is_allowed(USE_PROFILE, &[profile]));
        }
        for number in [0, 2, 3, 10] {
            assert!(!is_allowed(SWITCH, &[number, 1]));
        }
    }
}
