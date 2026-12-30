//! Keyboards and mice of which only the lights are known, one maker after the other: MSI,
//! AORUS, NZXT, Advance, Cherry, Lenovo Legion, Alienware, Mountain, Ducky, Dark Project, ROCCAT
//! and the first Cooler Master ones.
//!
//! None of them tells its lights: what Rigsapp gave stands for what the device shows, and the
//! rest reads as on a new one ([`Link::given`]). A change sends the whole picture again. Those
//! that forget it without power get it back each time they are opened ([`Link::recall`]).

use std::thread::sleep;
use std::time::Duration;

use super::field::Field;
use super::{Image, Layout, Link, SmallMouse, silence, unknown_place};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

/// The effects of every such device, as the page names them.
pub const EFFECTS: i32 = 1000;

const OFF: u8 = 0;
const STEADY: u8 = 1;
const BREATHING: u8 = 2;
const CYCLE: u8 = 3;
const WAVE: u8 = 4;
const REACTIVE: u8 = 5;
const RIPPLE: u8 = 6;
const RAIN: u8 = 7;
const SNAKE: u8 = 8;
const STARS: u8 = 9;
const AURORA: u8 = 10;
const RADAR: u8 = 11;
const TORNADO: u8 = 12;
const FIRE: u8 = 13;
const SPIRAL: u8 = 20;
const METEOR: u8 = 22;
const DIMMING: u8 = 23;
const FLASH: u8 = 24;
const DOUBLE_FLASH: u8 = 25;
const LASER: u8 = 26;
const DRIFTING: u8 = 27;
const FADING_TRACE: u8 = 28;
const RAINBOW_BREATHING: u8 = 29;
const SCANNER: u8 = 30;
const MATRIX: u8 = 31;
const MORPH: u8 = 32;
const CURVE: u8 = 33;
const RANDOM: u8 = 34;
const HORIZON: u8 = 35;
const FILL: u8 = 36;
const STAR_TREK: u8 = 37;
const FLICKER: u8 = 38;
const ENRAPTURED: u8 = 39;
const SURFING: u8 = 40;
const ONE_COLOUR_WAVE: u8 = 41;
const RADIATION: u8 = 42;
const LOOP: u8 = 43;
const TWO_COLOUR_STARS: u8 = 44;
const ROLLING: u8 = 45;
const CIRCLE: u8 = 46;
const PULSE: u8 = 47;
const YETI: u8 = 48;
const MAKERS_OWN: u8 = 49;

/// What an effect takes.
const C: u16 = 1;
const SECOND: u16 = 2;
const S: u16 = 4;
const B: u16 = 8;
const RAINBOW: u16 = 16;
/// Left and right, up and down.
const LR: u16 = 32;
const UD: u16 = 64;
const TURNS: u16 = 128;

struct Effect {
    shown: u8,
    raw: u8,
    takes: u16,
}

const fn effect(shown: u8, raw: u8, takes: u16) -> Effect {
    Effect { shown, raw, takes }
}

/// Where each choice is among the bytes kept.
const EFFECT: usize = 0;
const COLOUR: usize = 1;
const COLOUR_2: usize = 4;
const BRIGHTNESS: usize = 7;
const SPEED: usize = 8;
const DIRECTION: usize = 9;
const IN_RAINBOW: usize = 10;
const TURN: usize = 11;
const LEN: usize = 12;
const WHOLE: (u32, usize) = (0, LEN);

const LEFT: u8 = 1;
const UP: u8 = 2;
const DOWN: u8 = 3;

/// The choices, with the effect they are for.
struct Look<'a> {
    effect: &'a Effect,
    colour: Rgb,
    second: Rgb,
    brightness: u8,
    /// From 0, the slowest.
    speed: u8,
    direction: u8,
    is_rainbow: bool,
    turns_left: bool,
}

impl Look<'_> {
    fn is(&self, shown: u8) -> bool {
        self.effect.shown == shown
    }

    fn takes(&self, what: u16) -> bool {
        self.effect.takes & what != 0
    }
}

enum Step {
    Feature(Vec<u8>),
    Output(Vec<u8>),
    /// The device answers each of these.
    Asked(Vec<u8>),
    Wait(u64),
    /// Until a ROCCAT keyboard says that it is done with the previous report.
    Ready,
}

struct Model {
    maker: &'static str,
    name: &'static str,
    vendor: u16,
    products: &'static [u16],
    /// `None`: any page of the maker's own.
    page: Option<u16>,
    usage: Option<u16>,
    interface: i32,
    is_keyboard: bool,
    reports: &'static [u8],
    effects: &'static [Effect],
    /// The highest, and the step; 0: it cannot be set.
    brightness: (u8, u8),
    speeds: u8,
    send: fn(&Look, u16) -> Vec<Step>,
    /// It forgets its lights without power.
    forgets: bool,
}

/// A report of this length, number first, with these bytes in it.
fn report(number: u8, len: usize, pieces: &[(usize, &[u8])]) -> Vec<u8> {
    let mut report = vec![0; len];
    report[0] = number;
    for (at, bytes) in pieces {
        report[*at..*at + bytes.len()].copy_from_slice(bytes);
    }
    report
}

/// 64 bytes, without a number.
fn plain(pieces: &[(usize, &[u8])]) -> Vec<u8> {
    let mut report = report(0, 65, &[]);
    for (at, bytes) in pieces {
        report[1 + at..1 + at + bytes.len()].copy_from_slice(bytes);
    }
    report
}

/// The nearest of the seven colours of a palette: red, yellow, green, cyan, blue, magenta, white.
fn nearest(colour: Rgb) -> u8 {
    const PALETTE: [[i32; 3]; 7] = [
        [255, 0, 0],
        [255, 255, 0],
        [0, 255, 0],
        [0, 255, 255],
        [0, 0, 255],
        [255, 0, 255],
        [255, 255, 255],
    ];
    let bytes = colour.to_bytes().map(i32::from);
    // A dark colour is its bright one: the brightness is another setting.
    let most = bytes.into_iter().max().unwrap_or(0).max(1);
    let far = |one: &[i32; 3]| -> i32 { one.iter().zip(bytes).map(|(a, b)| (a - b * 255 / most).pow(2)).sum() };
    (0u8..)
        .zip(&PALETTE)
        .min_by_key(|(_, one)| far(one))
        .map_or(6, |(index, _)| index)
}

/// The Vigor GK30: seven colours, kept without power.
fn vigor(look: &Look, _product: u16) -> Vec<Step> {
    let mut colour = if look.takes(C) { nearest(look.colour) } else { 0 };
    if look.is(BREATHING) {
        colour = if look.is_rainbow { 0 } else { colour + 1 };
    }
    let direction = u8::from(look.takes(LR) && look.direction != LEFT);
    let bytes = [
        0xFF,
        look.effect.raw,
        colour,
        direction,
        1 + look.speed,
        look.brightness,
    ];
    vec![Step::Feature(report(7, 8, &[(1, &bytes)])), Step::Wait(10)]
}

/// The Clutch GM11: each report ends with a sum.
fn clutch(look: &Look, _product: u16) -> Vec<Step> {
    let send = |bytes: &[u8]| {
        let mut packet = report(0, 9, &[(1, bytes)]);
        packet[8] = 0xFF - packet[1..8].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        [Step::Feature(packet), Step::Wait(5)]
    };
    let mut steps = Vec::from(send(&[3, 3, 0x0F, 0xF2, 0x40]));
    if look.is(OFF) {
        steps.extend(send(&[5]));
        return steps;
    }
    let mode = look.effect.raw;
    steps.extend(send(&[0x85, mode]));
    steps.extend(send(&[5, mode, 0, look.brightness]));
    let parameter = if look.is(STEADY) {
        // Seven colours it knows, then the one chosen.
        let mut palette = vec![0; 33];
        palette[1..22].copy_from_slice(&[
            255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 255, 255, 255, 255,
        ]);
        palette[22..25].copy_from_slice(&look.colour.to_bytes());
        palette[32] = 0xD0;
        steps.extend(send(&[0x10, 0, 0x18]));
        steps.extend([Step::Output(palette), Step::Wait(5)]);
        7
    } else {
        let low = match (look.takes(C), look.is_rainbow) {
            (true, true) => 0,
            (true, false) => 1 + nearest(look.colour),
            _ => u8::from(look.direction == DOWN),
        };
        (1 + look.speed) << 4 | low
    };
    steps.extend(send(&[5, mode, 8, parameter]));
    steps
}

fn aorus(look: &Look, _product: u16) -> Vec<Step> {
    let [red, green, blue] = look.colour.to_bytes();
    let brightness = if look.is(OFF) { 0 } else { look.brightness };
    let speed = [0x16, 0x10, 0x0A, 0x05, 0][usize::from(look.speed.min(4))];
    let bytes = [look.effect.raw, brightness, red, green, blue, speed];
    vec![Step::Feature(report(0xCC, 8, &[(1, &bytes)]))]
}

/// Mice with an Instant Microelectronics chip: 16 shades of each colour.
fn instant(look: &Look, _product: u16) -> Vec<Step> {
    let mut steps = Vec::new();
    if look.takes(C) {
        let [red, green, blue] = look.colour.to_bytes().map(|part| 15 - part / 16);
        for zone in (0..=10).step_by(2) {
            let bytes = [0x14, zone << 4 | green, red << 4 | blue];
            steps.push(Step::Feature(report(7, 8, &[(1, &bytes)])));
        }
    }
    let mode = look.effect.raw;
    // The left is 0 for it.
    let direction = u8::from(look.takes(LR) && look.direction != LEFT);
    let bytes = [
        0x13,
        0xFF,
        mode << 4 | look.speed,
        direction << 4 | 0x0B,
        0x0F - look.brightness,
        mode & 0xF0,
    ];
    steps.push(Step::Feature(report(7, 8, &[(1, &bytes)])));
    steps
}

fn nzxt(look: &Look, _product: u16) -> Vec<Step> {
    let colour = if look.is(OFF) { [0; 3] } else { look.colour.to_bytes() };
    let mut packet = report(0x43, 64, &[(1, &[0xAE, 0, 0x10, 2, 0x3F]), (24, &[6])]);
    for lamp in 0..6 {
        packet[25 + 4 * lamp..][..3].copy_from_slice(&colour);
    }
    vec![Step::Output(packet)]
}

fn cherry(look: &Look, _product: u16) -> Vec<Step> {
    let packet = |command: u8, bytes: &[u8]| {
        let mut packet = report(4, 64, &[(3, &[command]), (8, bytes)]);
        if !bytes.is_empty() {
            packet[4] = bytes.len() as u8;
            packet[7] = 0x55;
        }
        let sum: u16 = packet[3..].iter().map(|&byte| u16::from(byte)).sum();
        packet[1..3].copy_from_slice(&sum.to_le_bytes());
        Step::Asked(packet)
    };
    let [red, green, blue] = look.colour.to_bytes();
    let brightness = if look.is(OFF) { 0 } else { look.brightness };
    let mode = [
        0,
        look.effect.raw,
        brightness,
        4 - look.speed.min(4),
        0,
        u8::from(look.is_rainbow),
        red,
        green,
        blue,
    ];
    vec![packet(1, &[]), packet(6, &mode), packet(2, &[])]
}

fn legion(look: &Look, _product: u16) -> Vec<Step> {
    // Its own colours, for the effects with several.
    const PALETTE: [u8; 30] = [
        255, 0, 0, 0, 255, 255, 255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 255, 0, 0, 0, 255,
        255, 0,
    ];
    let mut packet = plain(&[
        (0, &[1, look.effect.raw, look.brightness, look.speed]),
        (0x10, &PALETTE),
    ]);
    if look.takes(C) {
        packet[0x11..0x14].copy_from_slice(&look.colour.to_bytes());
    }
    if look.takes(SECOND) {
        packet[0x15..0x18].copy_from_slice(&look.second.to_bytes());
    }
    vec![
        Step::Feature(report(0, 9, &[(1, &[0x14, 0, 0x5A])])),
        Step::Output(packet),
    ]
}

fn alienware(look: &Look, _product: u16) -> Vec<Step> {
    let [red, green, blue] = look.colour.to_bytes();
    let [red_2, green_2, blue_2] = look.second.to_bytes();
    let kind = match look.effect.shown {
        MORPH => 2,
        WAVE => 3,
        _ => 1,
    };
    let direction = [1, 2, 4, 3][usize::from(look.direction.min(3))];
    let speed = [0x2D, 0x19, 0x0A][usize::from(look.speed.min(2))];
    let mode = [
        5,
        1,
        look.effect.raw,
        red,
        green,
        blue,
        red_2,
        green_2,
        blue_2,
        speed,
        0x0A,
        0,
        1,
        kind,
        direction,
    ];
    let done = [5, 1, 0, 0, 0, 0, 0, 0, 0, 0x10, 0x0A, 1, 2, 1];
    vec![
        Step::Output(plain(&[(0, &mode)])),
        Step::Output(plain(&[(0, &done)])),
        Step::Wait(20),
    ]
}

const FULL: u8 = 0xFF;

/// Left, right, up and down of Mountain; it numbers the turns of a tornado further.
fn mountain_direction(look: &Look) -> u8 {
    if look.is(TORNADO) {
        return if look.turns_left { 0x0A } else { 9 };
    }
    [0, 4, 6, 2][usize::from(look.direction.min(3))]
}

fn everest(look: &Look, _product: u16) -> Vec<Step> {
    // Its modes are numbered in one order to choose them, in another to set them.
    let index = match look.effect.shown {
        STEADY => 0,
        WAVE => 1,
        TORNADO => 2,
        BREATHING => 3,
        REACTIVE => 4,
        MATRIX => 5,
        _ => 8,
    };
    let speeds: [u8; 5] = match look.effect.shown {
        WAVE | TORNADO => [10, 9, 8, 7, 6],
        BREATHING | REACTIVE => [5, 4, 3, 1, 0],
        _ => [20, 15, 10, 5, 0],
    };
    let speed = speeds[usize::from(look.speed.min(4))];
    let (first, second) = (look.colour.to_bytes(), look.second.to_bytes());
    let two = look.takes(SECOND) && look.second != look.colour;
    let mut details = report(0, 65, &[(1, &[0x14, 0x2C, look.effect.raw, 0, speed, look.brightness])]);
    match look.effect.shown {
        OFF => details[5..10].copy_from_slice(&[FULL, 100, FULL, FULL, FULL]),
        STEADY => {
            details[5] = FULL;
            details[8..10].copy_from_slice(&[FULL, FULL]);
            details[10..13].copy_from_slice(&first);
        }
        WAVE | TORNADO => {
            details[8] = mountain_direction(look);
            if look.is_rainbow {
                details[7] = 2;
                details[9] = 2;
                details[11] = FULL;
            } else {
                details[10..12].copy_from_slice(&[1, 0x64]);
                details[12..15].copy_from_slice(&first);
            }
            details[15] = FULL;
        }
        BREATHING => {
            details[7] = match (look.is_rainbow, two) {
                (true, _) => 2,
                (_, true) => 0x10,
                _ => 0,
            };
            details[8..10].copy_from_slice(&[FULL, FULL]);
            details[10..13].copy_from_slice(&first);
            details[13..16].copy_from_slice(&second);
        }
        _ => {
            details[8..10].copy_from_slice(&[FULL, FULL]);
            details[10..13].copy_from_slice(&first);
            details[19..22].copy_from_slice(&second);
        }
    }
    vec![
        Step::Output(report(0, 65, &[(1, &[0x14, 0, 0, 0, 1, index])])),
        Step::Wait(200),
        Step::Output(details),
        Step::Wait(10),
        Step::Output(report(0, 65, &[(1, &[0x13, 0x55, 0, 0, index])])),
        Step::Wait(200),
    ]
}

fn everest_60(look: &Look, _product: u16) -> Vec<Step> {
    let mode = look.effect.raw;
    let two = look.takes(SECOND) && look.second != look.colour;
    let speed = if look.is(STEADY) { 0x32 } else { look.speed * 25 };
    let colours = match (look.is_rainbow, two) {
        (true, _) => 2,
        (_, true) => 0x10,
        _ => 0,
    };
    let mut details = vec![0x17, 0x46, 0x23, 0xEA, mode, 0, speed, look.brightness * 25];
    details.extend([colours, mountain_direction(look), 0]);
    if !look.is_rainbow {
        details.extend(look.colour.to_bytes());
        if two {
            details.extend(look.second.to_bytes());
        }
    }
    let select = [0x16, 0x46, 0x23, 0xEA, 1, 0, 0, 0, mode];
    let send = |bytes: &[u8]| Step::Feature(report(0, 65, &[(1, bytes)]));
    vec![
        send(&select),
        Step::Wait(10),
        send(&details),
        Step::Wait(10),
        send(&[0x1A, 0x46, 0x23, 0xEA, mode]),
        Step::Wait(10),
    ]
}

/// The Ducky One RGB, which answers.
fn ducky_one(look: &Look, _product: u16) -> Vec<Step> {
    let send = |bytes: &[u8]| [Step::Asked(plain(&[(0, bytes)])), Step::Wait(10)];
    let [red, green, blue] = look.colour.to_bytes();
    let code = look.effect.raw;
    let mut steps = Vec::from(send(&[0x41, 1]));
    if look.is(OFF) || look.is(STEADY) {
        steps.extend(send(&[0x51, 0x28, 0, 0, 0xFE]));
        if look.is(STEADY) {
            steps.extend(send(&[0x41, 2]));
            steps.extend(send(&[0xC0, 0xF0, 0, 0, 1]));
            steps.extend(send(&[0xC0, 0, 0, 0, red, green, blue]));
        }
        return steps;
    }
    // From the slowest, and two bytes of which only the maker's own values are known.
    let (speeds, flag, parameter): (&[u8], u8, u8) = match look.effect.shown {
        BREATHING => (&[0x46, 0x3C, 0x37, 0x31, 0x2C, 0x26, 0x1C], 0x20, FULL),
        CYCLE => (&[0x5A, 0x50, 0x3C, 0x31, 0x28, 0x1E, 0x14], 0, FULL),
        REACTIVE => (&[0x50, 0x46, 0x41, 0x38, 0x2D, 0x14], 0, FULL),
        WAVE => (&[0x50, 0x48, 0x42, 0x3C, 0x36, 0x30, 0x2C], 2, 0x0A),
        AURORA => (&[0xB4, 0xB3, 0x96, 0x78, 0x6C, 0x66, 0x62], 0, FULL),
        RIPPLE => (&[0xB3, 0x96, 0x78, 0x6C, 0x66, 0x62, 0x60], 0, FULL),
        RAIN => (&[0x46, 0x41, 0x3C, 0x38, 0x32, 0x28, 0x1E], 0, 0x33),
        SNAKE => (&[0x41, 0x3B, 0x36, 0x31, 0x2D, 0x29, 0x25], 0, 4),
        _ => (&[0], 0x80, FULL),
    };
    let speed = speeds[usize::from(look.speed.min(6)) * (speeds.len() - 1) / 6];
    let flag = if look.is_rainbow { flag | 0x80 } else { flag };
    let mut details = vec![0x51, 0x2B, 2, 0, code, speed, flag, parameter];
    if look.is(CYCLE) {
        details.extend([FULL, 0x59]);
        details.resize(64, 0);
    } else {
        details.extend([FULL, FULL, red, green, blue]);
        details.extend(look.second.to_bytes());
        details.resize(64, FULL);
    }
    steps.extend(send(&[0x51, 0x28, 0, 0, code]));
    // The wave and the rain only start the second time.
    for _ in 0..if look.is(WAVE) || look.is(RAIN) { 2 } else { 1 } {
        steps.extend(send(&details));
        steps.extend(send(&[0x52, 0x28]));
        steps.extend([
            Step::Asked(plain(&[(0, &[0x51, 0x28, 0, 0, 0xE1]), (17, &[code])])),
            Step::Wait(50),
        ]);
    }
    steps
}

/// The One 2 RGB and the Shine 7: the colour of each key, forgotten without power.
fn ducky_one_2(look: &Look, _product: u16) -> Vec<Step> {
    let colour = if look.is(OFF) { [0; 3] } else { look.colour.to_bytes() };
    let mut stream = colour.into_iter().cycle();
    let mut packets = vec![
        plain(&[(0, &[0x41, 1])]),
        plain(&[(0, &[0x56, 0x81, 0, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0xAA, 0xAA, 0xAA, 0xAA])]),
    ];
    for number in 0..8 {
        let mut packet = plain(&[(0, &[0x56, 0x83, number])]);
        let mut from = 5;
        if number == 0 {
            packet[5] = 1;
            packet[9..13].copy_from_slice(&[0x80, 1, 0, 0xC1]);
            packet[17..21].fill(FULL);
            from = 0x19;
        }
        for (byte, part) in packet[from..].iter_mut().zip(&mut stream) {
            *byte = part;
        }
        packets.push(packet);
    }
    packets.push(plain(&[(0, &[0x51, 0x28, 0, 0, FULL])]));
    packets
        .into_iter()
        .flat_map(|packet| [Step::Output(packet), Step::Wait(2)])
        .collect()
}

fn dark_project(look: &Look, _product: u16) -> Vec<Step> {
    const KEYS: usize = 101;
    let [red, green, blue] = if look.is(OFF) { [0; 3] } else { look.colour.to_bytes() };
    let mut first = report(8, 256, &[(1, &[7, 0, 0, 0])]);
    first[5..5 + KEYS].fill(red);
    first[107..107 + KEYS].fill(green);
    let mut second = report(8, 256, &[(1, &[7, 0, 1, 0])]);
    second[5..5 + KEYS].fill(blue);
    vec![Step::Output(first), Step::Output(second)]
}

/// How long the report of a ROCCAT keyboard is, and how many keys it colours at a time.
fn vulcan_shape(product: u16) -> (usize, usize) {
    match product {
        0x3124 | 0x69A0 => (26, 5),
        0x314C => (365, 1),
        0x30F7 | 0x311A => (371, 12),
        0x2EE2 => (542, 1),
        _ => (377, 1),
    }
}

fn vulcan(look: &Look, product: u16) -> Vec<Step> {
    let (len, column) = vulcan_shape(product);
    let mut packet = report(0x11, len, &[]);
    let head = if len > 255 {
        packet[1..3].copy_from_slice(&(len as u16).to_le_bytes());
        3
    } else {
        packet[1] = len as u8;
        2
    };
    // Its brightness goes from 1 to 69.
    let brightness = (u32::from(look.brightness) * 69 / 100).max(1) as u8;
    packet[head + 1] = look.effect.raw;
    packet[head + 2] = 1 + look.speed;
    packet[head + 3] = brightness;
    let colour = if look.is(OFF) { [0; 3] } else { look.colour.to_bytes() };
    for keys in packet[9..len - 2].chunks_exact_mut(3 * column) {
        for (part, keys) in colour.into_iter().zip(keys.chunks_exact_mut(column)) {
            keys.fill(part);
        }
    }
    let sum: u32 = packet[..len - 2].iter().map(|&byte| u32::from(byte)).sum();
    packet[len - 2..].copy_from_slice(&(sum as u16).to_le_bytes());
    vec![Step::Ready, Step::Feature(packet)]
}

/// The CK530, CK550 and CK552.
fn cooler_master(look: &Look, _product: u16) -> Vec<Step> {
    let send = |bytes: &[u8]| Step::Asked(plain(&[(0, bytes)]));
    if look.is(OFF) {
        return vec![send(&[0x51, 0x28, 0, 0, 0x10]), send(&[0x41, 0x80])];
    }
    let at = usize::from(look.speed.min(4));
    let [red, green, blue] = look.colour.to_bytes();
    let bright = look.brightness;
    let (turn, turn_2) = if look.turns_left {
        ([0xFF, 0xFE, 0xFD, 0xFC, 0xFC][at], [4, 8, 8, 0x0C, 0][at])
    } else {
        ([0, 1, 2, 3, 4][at], [0x0C, 8, 8, 4, 0][at])
    };
    let mut details = vec![0x56, 0x83, 0, 0, 1, 0, 0, 0, 0, look.effect.raw, 0, 0xC1];
    match look.effect.shown {
        WAVE => {
            let direction = [0, 4, 6, 2][usize::from(look.direction.min(3))];
            details.extend([[0x17, 0x0D, 7, 9, 8][at], 0, 0, 0, FULL, FULL, FULL, bright]);
            details.extend([0, direction, [1, 4, 6, 0x0C, 0x11][at], 0, 0, 4, 8]);
        }
        CYCLE => details.extend([[0x10, 0x0C, 8, 4, 0][at], 0, 0, 0, 0x40, 0, FULL, bright, 0, 0, 3]),
        BREATHING => {
            details.extend([[8, 0x0A, 0x0C, 7, 9][at], 0, 0, 0, red, green, blue, bright]);
            details.extend([1, 0, [1, 2, 4, 4, 9][at]]);
        }
        CIRCLE => {
            details.extend([4, 0, 0, 0, 0, 0, FULL, bright, 0, 0, turn, 0]);
            details.extend([0, turn_2, 0, 4, 0xA0, 0, 0x30]);
        }
        TORNADO => {
            details.extend([4, 0, 0, 0, 0, 0, FULL, bright, 0, 0, turn, 0]);
            details.extend([0, turn_2, 0, 0, 0x30, 0, 0x10]);
        }
        _ => details.extend([0, 0, 0, 0, red, green, blue, bright]),
    }
    let kind = if look.is(WAVE) { 0x99 } else { 0x88 };
    vec![
        send(&[0x41, 0x80]),
        send(&[0x52]),
        send(&[0x56, 0x81, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, kind, kind, kind, kind]),
        send(&details),
        send(&[0x41, 0x80]),
        send(&[0x51, 0x28, 0, 0, FULL]),
    ]
}

const CHERRY_COMMON: [Effect; 10] = [
    effect(WAVE, 0, S | B | C | RAINBOW),
    effect(CYCLE, 1, S | B),
    effect(BREATHING, 2, S | B | C | RAINBOW),
    effect(STEADY, 3, C | B),
    effect(ROLLING, 0x0A, S | B),
    effect(CURVE, 0x0C, S | B | C | RAINBOW),
    effect(SCANNER, 0x0F, B | C | RAINBOW),
    effect(RADIATION, 0x12, S | B | C | RAINBOW),
    effect(RIPPLE, 0x13, S | B | C | RAINBOW),
    effect(REACTIVE, 0x15, S | B | C | RAINBOW),
];

const CHERRY_MORE: [Effect; 15] = [
    effect(WAVE, 0, S | B | C | RAINBOW),
    effect(CYCLE, 1, S | B),
    effect(BREATHING, 2, S | B | C | RAINBOW),
    effect(STEADY, 3, C | B),
    effect(RADAR, 4, S | B | C | RAINBOW),
    effect(TORNADO, 5, S | B | C | RAINBOW),
    effect(FIRE, 6, S | B | C | RAINBOW),
    effect(STARS, 7, S | B | RAINBOW),
    effect(ROLLING, 0x0A, S | B),
    effect(RAIN, 0x0B, S | B | C | RAINBOW),
    effect(CURVE, 0x0C, S | B | C | RAINBOW),
    effect(SCANNER, 0x0F, B | C | RAINBOW),
    effect(RADIATION, 0x12, S | B | C | RAINBOW),
    effect(RIPPLE, 0x13, S | B | C | RAINBOW),
    effect(REACTIVE, 0x15, S | B | C | RAINBOW),
];

const fn cherry_board(name: &'static str, products: &'static [u16], effects: &'static [Effect]) -> Model {
    Model {
        maker: "Cherry",
        name,
        vendor: 0x046A,
        products,
        page: Some(0xFF1C),
        usage: None,
        interface: 1,
        is_keyboard: true,
        reports: &[4],
        effects,
        brightness: (4, 1),
        speeds: 5,
        send: cherry,
        forgets: false,
    }
}

const VULCAN: [Effect; 4] = [
    effect(MAKERS_OWN, 2, B),
    effect(STEADY, 1, C | B),
    effect(WAVE, 0x0A, S | B),
    effect(OFF, 1, 0),
];

const fn vulcan_board(name: &'static str, vendor: u16, products: &'static [u16]) -> Model {
    Model {
        maker: "ROCCAT",
        name,
        vendor,
        products,
        page: Some(0xFF01),
        usage: None,
        interface: 1,
        is_keyboard: true,
        reports: &[4, 0x11],
        effects: &VULCAN,
        brightness: (100, 5),
        speeds: 11,
        send: vulcan,
        forgets: false,
    }
}

const COOLER_MASTER: [Effect; 7] = [
    effect(WAVE, 0x32, S | B | LR | UD),
    effect(STEADY, 1, C | B),
    effect(BREATHING, 0x30, C | S | B),
    effect(CYCLE, 0x31, S | B),
    effect(CIRCLE, 0x34, S | B | TURNS),
    effect(TORNADO, 0x83, S | B | TURNS),
    effect(OFF, 0, 0),
];

const fn cooler_master_board(name: &'static str, products: &'static [u16]) -> Model {
    Model {
        maker: "Cooler Master",
        name,
        vendor: 0x2516,
        products,
        page: Some(0xFF00),
        usage: Some(1),
        interface: 1,
        is_keyboard: true,
        reports: &[0],
        effects: &COOLER_MASTER,
        brightness: (255, 15),
        speeds: 5,
        send: cooler_master,
        forgets: true,
    }
}

const ONE_COLOUR: [Effect; 2] = [effect(STEADY, 0, C), effect(OFF, 0, 0)];

const fn ducky_2(name: &'static str, products: &'static [u16]) -> Model {
    Model {
        maker: "Ducky",
        name,
        vendor: 0x04D9,
        products,
        page: None,
        usage: None,
        interface: 1,
        is_keyboard: true,
        reports: &[0],
        effects: &ONE_COLOUR,
        brightness: (0, 0),
        speeds: 0,
        send: ducky_one_2,
        forgets: true,
    }
}

static MODELS: &[Model] = &[
    Model {
        maker: "MSI",
        name: "Vigor GK30",
        vendor: 0x0DB0,
        products: &[0x0B30],
        page: Some(0xFF01),
        usage: Some(1),
        interface: 1,
        is_keyboard: true,
        reports: &[7],
        effects: &[
            effect(WAVE, 0x30, S | B | LR),
            effect(STEADY, 0x10, C | B),
            effect(BREATHING, 0x20, C | RAINBOW | S | B),
            effect(METEOR, 0x40, S | B | LR),
            effect(RIPPLE, 0x50, S | B),
            effect(DIMMING, 0x60, C | S | B),
            effect(OFF, 0, 0),
        ],
        brightness: (3, 1),
        speeds: 3,
        send: vigor,
        forgets: false,
    },
    Model {
        maker: "MSI",
        name: "Clutch GM11",
        vendor: 0x0DB0,
        products: &[0x0D11],
        page: Some(0xFF00),
        usage: Some(0xFF00),
        interface: 2,
        is_keyboard: false,
        reports: &[0],
        effects: &[
            effect(WAVE, 1, S | B | UD),
            effect(STEADY, 2, C | B),
            effect(BREATHING, 3, C | RAINBOW | S | B),
            effect(RADAR, 4, S | B | UD),
            effect(HORIZON, 5, S | B | UD),
            effect(RIPPLE, 6, S | B | UD),
            effect(REACTIVE, 7, C | RAINBOW | S | B),
            effect(OFF, 0, 0),
        ],
        brightness: (255, 15),
        speeds: 3,
        send: clutch,
        forgets: false,
    },
    Model {
        maker: "AORUS",
        name: "M2",
        vendor: 0x1044,
        products: &[0x7A40],
        page: Some(0xFF01),
        usage: Some(1),
        interface: 3,
        is_keyboard: false,
        reports: &[0xCC],
        effects: &[
            effect(CYCLE, 3, S | B),
            effect(STEADY, 1, C | B),
            effect(BREATHING, 2, C | S | B),
            effect(FLASH, 4, C | S | B),
            effect(DOUBLE_FLASH, 5, C | S | B),
            effect(OFF, 1, 0),
        ],
        brightness: (100, 5),
        speeds: 5,
        send: aorus,
        forgets: false,
    },
    Model {
        maker: "NZXT",
        name: "Lift",
        vendor: 0x1E71,
        products: &[0x2100],
        page: Some(0xFFCA),
        usage: Some(1),
        interface: -1,
        is_keyboard: false,
        reports: &[0x43],
        effects: &[effect(STEADY, 0, C), effect(OFF, 0, 0)],
        brightness: (0, 0),
        speeds: 0,
        send: nzxt,
        forgets: true,
    },
    Model {
        maker: "Advance",
        name: "GTA 250",
        vendor: 0x30FA,
        products: &[0x1030],
        page: Some(0xFF01),
        usage: Some(1),
        interface: 1,
        is_keyboard: false,
        reports: &[7],
        effects: &[
            effect(WAVE, 7, S | LR),
            effect(CYCLE, 6, S),
            effect(BREATHING, 8, C | S),
            effect(RAINBOW_BREATHING, 1, S),
            effect(FILL, 3, S | B | LR),
            effect(LOOP, 4, S | B | LR),
            effect(ENRAPTURED, 0xBB, S),
            effect(FLICKER, 0xB8, S),
            effect(RIPPLE, 0xBA, S | LR),
            effect(STAR_TREK, 0xB9, S),
            effect(OFF, 0xFF, 0),
        ],
        brightness: (7, 1),
        speeds: 6,
        send: instant,
        forgets: false,
    },
    cherry_board("MX Board 3.0S", &[0x0079, 0x0083], &CHERRY_COMMON),
    cherry_board("MX Board 2.0S", &[0x01A6, 0x00C4], &CHERRY_COMMON),
    cherry_board("MV Board 3.0", &[0x00C7], &CHERRY_COMMON),
    cherry_board("MX Board 1.0 TKL", &[0x00AC], &CHERRY_MORE),
    cherry_board("MX Board 1.0", &[0x00D3], &CHERRY_MORE),
    cherry_board("MX Board 8.0", &[0x00B7], &CHERRY_MORE),
    cherry_board("MX Board 10.0", &[0x00BB], &CHERRY_MORE),
    cherry_board("MX Board 10.0N", &[0x00DF, 0x00E2], &CHERRY_MORE),
    cherry_board("G80-3000 TKL", &[0x00C5], &CHERRY_MORE),
    cherry_board("G80-3000N TKL", &[0x00DD, 0x00E0], &CHERRY_MORE),
    cherry_board("G80-3000N", &[0x00DE, 0x00E1], &CHERRY_MORE),
    Model {
        maker: "Lenovo",
        name: "Legion K500",
        vendor: 0x17EF,
        products: &[0x60D5],
        page: None,
        usage: None,
        interface: 3,
        is_keyboard: true,
        reports: &[0],
        effects: &[
            effect(SPIRAL, 2, S | B),
            effect(STEADY, 1, C | B),
            effect(BREATHING, 7, C | S | B),
            effect(RAINBOW_BREATHING, 8, S | B),
            effect(LASER, 3, S | B),
            effect(DRIFTING, 4, S | B),
            effect(FADING_TRACE, 5, C | S | B),
            effect(STARS, 9, C | S | B),
            effect(TWO_COLOUR_STARS, 0x0A, C | SECOND | S | B),
            effect(SURFING, 0x0B, S | B),
        ],
        brightness: (2, 1),
        speeds: 4,
        send: legion,
        forgets: false,
    },
    Model {
        maker: "Alienware",
        name: "AW510K",
        vendor: 0x04F2,
        products: &[0x1830],
        page: Some(0xFF00),
        usage: Some(1),
        interface: 2,
        is_keyboard: true,
        reports: &[0],
        effects: &[
            effect(WAVE, 0x10, S | LR | UD),
            effect(STEADY, 0x13, C),
            effect(BREATHING, 7, C | S),
            effect(PULSE, 2, C | S),
            effect(MORPH, 3, C | SECOND | S),
            effect(CYCLE, 8, S),
            effect(ONE_COLOUR_WAVE, 0x0F, C | S | LR | UD),
            effect(SCANNER, 0x11, C | S),
            effect(OFF, 0, 0),
        ],
        brightness: (0, 0),
        speeds: 3,
        send: alienware,
        forgets: false,
    },
    Model {
        maker: "Alienware",
        name: "AW410K",
        vendor: 0x04F2,
        products: &[0x1968],
        page: Some(0xFF00),
        usage: Some(1),
        interface: 2,
        is_keyboard: true,
        reports: &[0],
        effects: &[
            effect(WAVE, 0x10, S | LR | UD),
            effect(STEADY, 0x13, C),
            effect(BREATHING, 7, C | S),
            effect(PULSE, 2, C | S),
            effect(MORPH, 3, C | SECOND | S),
            effect(ONE_COLOUR_WAVE, 0x0F, C | S | LR | UD),
            effect(OFF, 0, 0),
        ],
        brightness: (0, 0),
        speeds: 3,
        send: alienware,
        forgets: false,
    },
    Model {
        maker: "Mountain",
        name: "Everest",
        vendor: 0x3282,
        products: &[1],
        page: Some(0xFF00),
        usage: Some(1),
        interface: 3,
        is_keyboard: true,
        reports: &[0],
        effects: &[
            effect(WAVE, 4, C | RAINBOW | S | B | LR | UD),
            effect(STEADY, 0, C | B),
            effect(TORNADO, 7, C | RAINBOW | S | B | TURNS),
            effect(BREATHING, 1, C | SECOND | RAINBOW | S | B),
            effect(REACTIVE, 3, C | SECOND | S | B),
            effect(MATRIX, 9, C | SECOND | S | B),
            effect(OFF, 0x0C, 0),
        ],
        brightness: (100, 5),
        speeds: 5,
        send: everest,
        forgets: false,
    },
    Model {
        maker: "Mountain",
        name: "Everest 60",
        vendor: 0x3282,
        products: &[5, 6],
        page: Some(0xFFFF),
        usage: Some(1),
        interface: 2,
        is_keyboard: true,
        reports: &[0],
        effects: &[
            effect(WAVE, 2, C | RAINBOW | S | B | LR | UD),
            effect(STEADY, 1, C | B),
            effect(TORNADO, 3, C | RAINBOW | S | B | TURNS),
            effect(BREATHING, 4, C | SECOND | RAINBOW | S | B),
            effect(REACTIVE, 5, C | SECOND | S | B),
            effect(MATRIX, 6, C | SECOND | S | B),
            effect(YETI, 8, C | SECOND | S | B),
            effect(OFF, 9, 0),
        ],
        brightness: (4, 1),
        speeds: 5,
        send: everest_60,
        forgets: false,
    },
    Model {
        maker: "Ducky",
        name: "One RGB",
        vendor: 0x04D9,
        products: &[0x0245],
        page: Some(0xFF00),
        usage: None,
        interface: 1,
        is_keyboard: true,
        reports: &[0],
        effects: &[
            effect(WAVE, 5, C | SECOND | RAINBOW | S),
            effect(STEADY, 0, C),
            effect(BREATHING, 2, C | S),
            effect(CYCLE, 3, S),
            effect(REACTIVE, 4, C | RAINBOW | S),
            effect(AURORA, 6, C | SECOND | RAINBOW | S),
            effect(RIPPLE, 7, C | RAINBOW | S),
            effect(RAIN, 8, C | RAINBOW | S),
            effect(SNAKE, 9, C | RAINBOW | S),
            effect(RANDOM, 1, 0),
            effect(OFF, 0, 0),
        ],
        brightness: (0, 0),
        speeds: 7,
        send: ducky_one,
        forgets: false,
    },
    ducky_2("One 2 RGB or Shine 7", &[0x0348]),
    ducky_2("One 2 RGB TKL", &[0x0356]),
    Model {
        maker: "Dark Project",
        name: "KD3B V2",
        vendor: 0x195D,
        products: &[0x2061],
        page: Some(0xFFC2),
        usage: Some(4),
        interface: 2,
        is_keyboard: true,
        reports: &[8],
        effects: &[effect(STEADY, 0, C), effect(OFF, 0, 0)],
        brightness: (0, 0),
        speeds: 0,
        send: dark_project,
        forgets: true,
    },
    vulcan_board("Vulcan Pro", 0x1E7D, &[0x30F7]),
    vulcan_board("Vulcan TKL Pro", 0x1E7D, &[0x311A]),
    vulcan_board("Pyro", 0x1E7D, &[0x314C]),
    vulcan_board("Magma", 0x1E7D, &[0x3124]),
    vulcan_board("Magma Mini", 0x1E7D, &[0x69A0]),
    vulcan_board("Vulcan II Max", 0x1E7D, &[0x2EE2]),
    vulcan_board("Vulcan II", 0x1E7D, &[0x2F4E]),
    vulcan_board("Vulcan II", 0x10F5, &[0x501B]),
    cooler_master_board("CK530", &[0x009F]),
    cooler_master_board("CK530 V2", &[0x0147]),
    cooler_master_board("CK550", &[0x0145, 0x007F]),
];

/// The makers of these devices.
pub const VENDORS: [u16; 13] = [
    0x0DB0, 0x1044, 0x1E71, 0x30FA, 0x046A, 0x17EF, 0x04F2, 0x3282, 0x04D9, 0x195D, 0x1E7D, 0x10F5, 0x2516,
];

fn model(vendor: u16, product: u16) -> Option<&'static Model> {
    MODELS
        .iter()
        .find(|model| model.vendor == vendor && model.products.contains(&product))
}

pub fn is_known(vendor: u16, product: u16, (page, usage): (u16, u16), interface: i32) -> bool {
    model(vendor, product).is_some_and(|model| {
        model.page.map_or(page >= 0xFF00, |its| its == page)
            && model.usage.is_none_or(|its| its == usage)
            && (model.interface < 0 || model.interface == interface)
    })
}

pub fn is_keyboard(vendor: u16, product: u16) -> bool {
    model(vendor, product).is_some_and(|model| model.is_keyboard)
}

pub fn reports(vendor: u16, product: u16) -> &'static [u8] {
    model(vendor, product).map_or(&[], |model| model.reports)
}

struct Lamps<T> {
    transport: T,
    model: &'static Model,
    product: u16,
    look: [u8; LEN],
    is_given: bool,
}

impl<T: Transport> Lamps<T> {
    fn show(&mut self, bytes: &[u8; LEN]) -> Result<(), Error> {
        let effect = self
            .model
            .effects
            .iter()
            .find(|effect| effect.shown == bytes[EFFECT])
            .ok_or_else(silence)?;
        let colour = |at: usize| Rgb::new(bytes[at], bytes[at + 1], bytes[at + 2]);
        let look = Look {
            effect,
            colour: colour(COLOUR),
            second: colour(COLOUR_2),
            brightness: bytes[BRIGHTNESS].min(self.model.brightness.0),
            speed: bytes[SPEED].min(self.model.speeds).saturating_sub(1),
            direction: bytes[DIRECTION],
            is_rainbow: bytes[IN_RAINBOW] != 0 && effect.takes & RAINBOW != 0,
            turns_left: bytes[TURN] != 0,
        };
        for step in (self.model.send)(&look, self.product) {
            self.run(step)?;
        }
        Ok(())
    }

    fn run(&mut self, step: Step) -> Result<(), Error> {
        match step {
            Step::Feature(report) => self.transport.send_feature(&report)?,
            Step::Output(report) => self.transport.write(&report)?,
            Step::Wait(ms) => sleep(Duration::from_millis(ms)),
            Step::Asked(report) => {
                while self.transport.read(Duration::ZERO)?.is_some() {}
                self.transport.write(&report)?;
                // Silent, it may have done it all the same; "FF AA" is a refusal.
                let answer = self.transport.read(Duration::from_millis(200))?;
                if answer.is_some_and(|answer| answer.starts_with(&[0xFF, 0xAA])) {
                    return Err(silence());
                }
            }
            Step::Ready => {
                for _ in 0..40 {
                    if self.transport.read_feature(4)?.get(1) == Some(&1) {
                        return Ok(());
                    }
                    sleep(Duration::from_millis(25));
                }
                return Err(silence());
            }
        }
        Ok(())
    }
}

impl<T: Transport + Send> Link for Lamps<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != WHOLE {
            return Err(unknown_place());
        }
        Ok(self.look.to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) != WHOLE {
            return Err(unknown_place());
        }
        let look: [u8; LEN] = bytes.try_into().map_err(|_| silence())?;
        self.show(&look)?;
        self.look = look;
        self.is_given = true;
        Ok(())
    }

    fn given(&self) -> Option<Image> {
        let pieces = self.is_given.then(|| (0, self.look.to_vec()));
        Some(Image {
            pieces: pieces.into_iter().collect(),
        })
    }

    fn recall(&mut self, given: Image) {
        let look = given.get(0, LEN).and_then(|bytes| <[u8; LEN]>::try_from(bytes).ok());
        let Some(look) = look else { return };
        self.look = look;
        self.is_given = true;
        if self.model.forgets {
            // It may be gone again: the next change says so.
            let _ = self.show(&look);
        }
    }

    /// It never says anything: even what was given is only what it should show.
    fn is_guess(&self, _place: u32) -> bool {
        true
    }
}

/// The settings of a model, each shown for the effects that take it.
fn fields(model: &'static Model) -> Vec<Field> {
    let taking = move |what: u16| {
        move |bytes: &[u8]| {
            let effect = model.effects.iter().find(|effect| effect.shown == bytes[EFFECT]);
            effect.is_some_and(|effect| effect.takes & what == what)
        }
    };
    let coloured = move |what: u16| {
        let takes = taking(what);
        let rainbow = taking(RAINBOW);
        move |bytes: &[u8]| takes(bytes) && !(rainbow(bytes) && bytes[IN_RAINBOW] != 0)
    };
    let has = |what: u16| model.effects.iter().any(|effect| effect.takes & what != 0);
    let effects: Vec<(u8, i32)> = model
        .effects
        .iter()
        .map(|effect| (effect.shown, EFFECTS + i32::from(effect.shown)))
        .collect();
    let mut fields = vec![Field::codes("light-effect", WHOLE, EFFECT, &effects)];
    if has(RAINBOW) {
        fields.push(Field::switch("rainbow-light", WHOLE, IN_RAINBOW).only_if(taking(RAINBOW)));
    }
    if has(C) {
        fields.push(Field::colour("effect-colour", WHOLE, COLOUR, |_| {}).only_if(coloured(C)));
    }
    if has(SECOND) {
        fields.push(Field::colour("effect-colour-2", WHOLE, COLOUR_2, |_| {}).only_if(coloured(SECOND)));
    }
    let (most, step) = model.brightness;
    if most > 0 {
        let range = (i32::from(step), i32::from(most), i32::from(step));
        fields.push(Field::range("brightness", WHOLE, BRIGHTNESS, range, 1).only_if(taking(B)));
    }
    if model.speeds > 0 {
        let range = (1, i32::from(model.speeds), 1);
        fields.push(Field::range("light-speed", WHOLE, SPEED, range, 1).only_if(taking(S)));
    }
    // To the right, to the left, upwards, downwards.
    let directions: Vec<i32> = [(0, LR), (LEFT, LR), (UP, UD), (DOWN, UD)]
        .into_iter()
        .filter(|(_, way)| has(*way))
        .map(|(direction, _)| i32::from(direction))
        .collect();
    if !directions.is_empty() {
        let takes = [taking(LR), taking(UD)];
        let direction = Field::new(
            "light-direction",
            OptionKind::Choice(directions),
            WHOLE,
            |bytes| Some(i32::from(bytes[DIRECTION])),
            |bytes, value| {
                bytes[DIRECTION] = u8::try_from(value).ok()?;
                Some(())
            },
        );
        fields.push(direction.only_if(move |bytes| takes.iter().any(|takes| takes(bytes))));
    }
    if has(TURNS) {
        fields.push(Field::switch("light-backwards", WHOLE, TURN).only_if(taking(TURNS)));
    }
    fields
}

/// Whether one of the collections of a model whose documentation names no page takes none of what
/// it is sent, from how long its `(output, feature)` reports are: another of them is the one.
pub fn is_deaf(vendor: u16, product: u16, (output, feature): (usize, usize)) -> bool {
    let Some(model) = model(vendor, product).filter(|model| model.page.is_none()) else {
        return false;
    };
    let look = Look {
        effect: &model.effects[0],
        colour: Rgb::new(0, 0, 0),
        second: Rgb::new(0, 0, 0),
        brightness: model.brightness.0,
        speed: 0,
        direction: 0,
        is_rainbow: false,
        turns_left: false,
    };
    (model.send)(&look, product).iter().any(|step| match step {
        Step::Feature(_) => feature == 0,
        Step::Output(_) | Step::Asked(_) => output == 0,
        Step::Wait(_) | Step::Ready => false,
    })
}

pub fn connect(transport: impl Transport + Send + 'static, vendor: u16, product: u16) -> Result<SmallMouse, Error> {
    let model = model(vendor, product).ok_or_else(silence)?;
    let first = &model.effects[0];
    let mut look = [0; LEN];
    look[EFFECT] = first.shown;
    look[COLOUR..COLOUR + 3].fill(255);
    look[COLOUR_2 + 2] = 255;
    look[BRIGHTNESS] = model.brightness.0;
    look[SPEED] = model.speeds.div_ceil(2);
    look[DIRECTION] = if first.takes & UD != 0 && first.takes & LR == 0 {
        UP
    } else {
        0
    };
    look[IN_RAINBOW] = u8::from(first.takes & RAINBOW != 0);
    let link = Lamps {
        transport,
        model,
        product,
        look,
        is_given: false,
    };
    let layout = Layout {
        maker: model.maker,
        name: model.name.to_owned(),
        fields: fields(model),
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::onboard::LedEffect;
    use crate::logitech_hidpp20::options::OptionValue;

    type Sent = Vec<Vec<u8>>;

    /// It takes everything and is always ready.
    fn device() -> Answering<Sent> {
        Answering::new(Vec::new(), |sent: &mut Sent, report| {
            sent.push(report.to_vec());
            None
        })
    }

    fn red() -> OptionValue {
        OptionValue::Light(LedEffect::Fixed {
            color: Rgb::new(255, 0, 0),
        })
    }

    fn sent_by(device: &Answering<Sent>) -> Sent {
        std::mem::take(&mut *device.state())
    }

    /// What every effect of every model sends has the right length, and nothing overflows.
    #[test]
    fn every_look_of_every_model() {
        for model in MODELS {
            for effect in model.effects {
                for speed in 0..model.speeds.max(1) {
                    for (is_rainbow, direction) in [(true, 0), (false, LEFT), (false, UP), (false, DOWN)] {
                        let look = Look {
                            effect,
                            colour: Rgb::new(255, 255, 255),
                            second: Rgb::new(0, 0, 255),
                            brightness: model.brightness.0,
                            speed,
                            direction,
                            is_rainbow,
                            turns_left: !is_rainbow,
                        };
                        for product in model.products {
                            for step in (model.send)(&look, *product) {
                                let (Step::Feature(sent) | Step::Output(sent) | Step::Asked(sent)) = step else {
                                    continue;
                                };
                                assert!(model.reports.contains(&sent[0]), "{} {:02X?}", model.name, sent);
                                assert!(
                                    [8, 9, 26, 33, 64, 65, 256, 365, 371, 377, 542].contains(&sent.len()),
                                    "{}",
                                    model.name
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn each_is_found_once_on_its_own_channel() {
        for (at, model) in MODELS.iter().enumerate() {
            assert!(VENDORS.contains(&model.vendor), "{}", model.name);
            for product in model.products {
                let again = MODELS[at + 1..]
                    .iter()
                    .any(|other| other.vendor == model.vendor && other.products.contains(product));
                assert!(!again, "{product:04X}");
            }
        }
        assert!(is_known(0x0DB0, 0x0B30, (0xFF01, 1), 1));
        assert!(!is_known(0x0DB0, 0x0B30, (0xFF01, 1), 0));
        assert!(is_known(0x04D9, 0x0348, (0xFF1C, 0x92), 1));
        assert!(!is_known(0x04D9, 0x0348, (1, 6), 1));
        for product in [(0x04D9, 0x0348), (0x17EF, 0x60D5)] {
            assert!(is_deaf(product.0, product.1, (0, 0)), "nothing goes in there");
            assert!(!is_deaf(product.0, product.1, (65, 65)));
        }
        assert!(!is_deaf(0x0DB0, 0x0B30, (0, 0)), "its page is known: no other to try");
        assert!(is_keyboard(0x0DB0, 0x0B30) && !is_keyboard(0x0DB0, 0x0D11));
    }

    #[test]
    fn a_vigor_shows_what_its_effect_takes() {
        let device = device();
        let mut board = connect(device.clone(), 0x0DB0, 0x0B30).unwrap();
        let image = board.read_image().unwrap();
        let options = board.options(&image);
        assert_eq!(number_of(&options, "light-effect"), Some(1004));
        assert_eq!(number_of(&options, "light-speed"), Some(2));
        assert_eq!(number_of(&options, "light-direction"), Some(0));
        assert!(options.iter().all(|option| option.id != "effect-colour"));
        assert!(options.iter().all(|option| board.guesses().contains(&option.id)));

        board.set_option("light-effect", OptionValue::Number(1001)).unwrap();
        board.set_option("effect-colour", red()).unwrap();
        assert_eq!(sent_by(&device).last().unwrap(), &[7, 0xFF, 0x10, 0, 0, 2, 3, 0]);
        let image = board.read_image().unwrap();
        assert!(board.options(&image).iter().all(|option| option.id != "light-speed"));

        // Breathing numbers its colours from 1.
        board.set_option("light-effect", OptionValue::Number(1002)).unwrap();
        assert_eq!(sent_by(&device).last().unwrap()[2..4], [0x20, 1]);
        board.set_option("rainbow-light", OptionValue::Number(1)).unwrap();
        assert_eq!(sent_by(&device).last().unwrap()[2..4], [0x20, 0]);
    }

    #[test]
    fn cherry_and_roccat_end_or_begin_with_a_sum() {
        let device = device();
        let mut board = connect(device.clone(), 0x046A, 0x00BB).unwrap();
        board.set_option("light-effect", OptionValue::Number(1003)).unwrap();
        let sent = sent_by(&device);
        assert_eq!(sent[0][..8], [4, 1, 0, 1, 0, 0, 0, 0]);
        assert_eq!(sent[2][..8], [4, 2, 0, 2, 0, 0, 0, 0]);
        assert_eq!(sent[1][3..12], [6, 9, 0, 0, 0x55, 0, 1, 4, 2]);
        let sum: u16 = sent[1][3..].iter().map(|&byte| u16::from(byte)).sum();
        assert_eq!(sent[1][1..3], sum.to_le_bytes());

        let look = Look {
            effect: &effect(STEADY, 1, C | B),
            colour: Rgb::new(1, 2, 3),
            second: Rgb::new(0, 0, 0),
            brightness: 100,
            speed: 0,
            direction: 0,
            is_rainbow: false,
            turns_left: false,
        };
        let steps = vulcan(&look, 0x3124);
        let Some(Step::Feature(sent)) = steps.last() else {
            panic!()
        };
        assert_eq!(sent[..9], [0x11, 26, 0, 1, 1, 69, 0, 0, 0]);
        assert_eq!(sent[9..24], [1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3]);
        assert_eq!(sent[24..], [144, 0]);
    }

    /// What forgets its lights gets them back when it is opened; what keeps them does not.
    #[test]
    fn given_again_only_to_what_forgets() {
        for (vendor, product, again) in [(0x1E71, 0x2100, true), (0x0DB0, 0x0B30, false)] {
            let device = device();
            let mut lamps = connect(device.clone(), vendor, product).unwrap();
            lamps.set_option("light-effect", OptionValue::Number(1001)).unwrap();
            lamps.set_option("effect-colour", red()).unwrap();
            let given = lamps.given().unwrap();
            let before = sent_by(&device);
            let mut lamps = connect(device.clone(), vendor, product).unwrap();
            assert_eq!(sent_by(&device).len(), 0);
            lamps.recall(given);
            assert_eq!(sent_by(&device).last(), before.last().filter(|_| again));
            assert_eq!(lamps.given().unwrap().pieces.len(), 1);
        }
    }

    #[test]
    fn a_ducky_that_refuses_is_not_said_to_be_set() {
        let device = Answering::new((), |(), _| Some(vec![0xFF, 0xAA]));
        let mut board = connect(device, 0x04D9, 0x0245).unwrap();
        assert!(board.set_option("light-effect", OptionValue::Number(1002)).is_err());
        assert!(board.given().unwrap().pieces.is_empty());
    }
}
