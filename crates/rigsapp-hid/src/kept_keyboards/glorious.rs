//! Glorious's keyboards on their maker's firmware: GMMK Pro, GMMK 2, GMMK 3, 3 Pro and HE, GMMK
//! Numpad, GMBK 75% and GMMK Eternal 96, by their cable.
//!
//! None of them tells a setting, not even to its maker's program: what Rigsapp gave the keyboard
//! stands for what it holds ([`KeptKeyboard::given`]), and the rest reads as on a new one. Most
//! take several settings at once, or every key at once: a change also puts what Rigsapp does not
//! know back as on a new keyboard, and the page says so. A profile chosen on the keyboard itself
//! is not seen.
//!
//! What a key does is given for the first layer of the profile in use.
//!
//! Left out: the effects and colours of the lights (only one is documented), macros, the other
//! layers, the keys of the GMMK 3 Pro Wireless (what its knob does is unclear, and it is sent with
//! them) and of the GMBK, and the depth key by key. By radio, none of this is known to work.

use std::collections::BTreeMap;
use std::thread::sleep;
use std::time::Duration;

use super::{BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, PROFILE, Shown, accepted, refused};
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Error, Light};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::Image;
use crate::transport::Transport;

pub const MAKER: &str = "Glorious";
pub const VENDORS: [u16; 3] = [0x320F, 0x342D, 0x3794];

const PROFILES: u8 = 3;
const LAYERS: u8 = 3;

const SLEEP: &str = "auto-sleep";
const REPORT_RATE: &str = "report-rate";
const DEBOUNCE: &str = "key-debounce";
const SIDE_LIGHTS: &str = "side-lights";
const DEPTH: &str = "key-depth";
const RAPID: &str = "key-rapid";

/// What was given, by profile (0: the whole keyboard) and by one of these. Each is one byte, but
/// for the keys: the usage of each, then its [`Remap`] in four bytes.
type Place = (u8, u8);
const IN_USE: Place = (0, 0);
const RATE: Place = (0, 1);
const MINUTES: Place = (0, 2);
const WAIT: u8 = 3;
const LEVEL: u8 = 4;
const SIDES: u8 = 5;
const KEYS: u8 = 6;
const PRESS: u8 = 7;
const AGAIN: u8 = 8;

/// Minutes; 255: never.
const NEVER: u8 = 255;
const SLEEPS: [u8; 5] = [3, 7, 15, 30, NEVER];
const WAITS: [u8; 3] = [2, 8, 16];
const BRIGHTEST: u8 = 20;

/// The rates by their code.
const RATES: [i32; 4] = [1000, 500, 250, 125];
const HE_RATES: [i32; 7] = [8000, 4000, 2000, 1000, 500, 250, 125];
/// Tenths of a millimetre.
const DEEPEST: u8 = 36;
const LARGEST_AGAIN: u8 = 20;
const BOTTOM: u8 = 37;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pro,
    Two,
    Three,
    Wireless,
    Numpad,
    He { by_radio_too: bool },
    Gmbk,
    Eternal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    /// The GMMK Pro: 75 % too, with other keys than the GMMK 3.
    Pro,
    P65,
    P75,
    P96,
    P100,
    Pad,
}

#[derive(Debug, Clone, Copy)]
struct Model {
    name: &'static str,
    kind: Kind,
    size: Size,
    iso: bool,
    /// Later boards, where two sources disagree on the keys of `/` and `\`.
    is_late: bool,
}

const HE_SIZES: [Size; 3] = [Size::P65, Size::P75, Size::P100];

fn known(vendor: u16, product: u16) -> Option<Model> {
    let model = |name, kind, size, iso| {
        Some(Model {
            name,
            kind,
            size,
            iso,
            is_late: false,
        })
    };
    let he = |pro: bool, wireless: bool, size: usize, iso: bool| {
        let name = match (pro, wireless) {
            (true, true) => "GMMK 3 Pro HE Wireless",
            (true, false) => "GMMK 3 Pro HE",
            _ => "GMMK 3 HE",
        };
        model(name, Kind::He { by_radio_too: wireless }, HE_SIZES[size], iso)
    };
    match (vendor, product) {
        (0x320F, 0x5044) => model("GMMK Pro", Kind::Pro, Size::Pro, false),
        (0x320F, 0x5046 | 0x5093) => model("GMMK Pro", Kind::Pro, Size::Pro, true),
        (0x320F, 0x5092) => {
            let model = model("GMMK Pro", Kind::Pro, Size::Pro, false);
            model.map(|model| Model { is_late: true, ..model })
        }
        (0x320F, 0x5045) => model("GMMK 2", Kind::Two, Size::P65, false),
        (0x320F, 0x504A) => model("GMMK 2", Kind::Two, Size::P65, true),
        (0x320F, 0x504B) => model("GMMK 2", Kind::Two, Size::P96, false),
        (0x320F, 0x505A) => model("GMMK 2", Kind::Two, Size::P96, true),
        (0x320F, 0x5088) => model("GMMK Numpad", Kind::Numpad, Size::Pad, false),
        // Each run goes from the largest to the smallest, ISO nine numbers further.
        (0x342D, 0xE3C5..=0xE3D6) => {
            let iso = product >= 0xE3CE;
            let place = usize::from((product - 0xE3C5) % 9);
            let size = [Size::P100, Size::P75, Size::P65][place % 3];
            match place / 3 {
                0 => model("GMMK 3 Pro", Kind::Three, size, iso),
                1 => model("GMMK 3", Kind::Three, size, iso),
                _ => model("GMMK 3 Pro Wireless", Kind::Wireless, size, iso),
            }
        }
        // From the smallest to the largest, ISO 0x15 further.
        (0x342D, 0xE3D7..=0xE3DF | 0xE3EC..=0xE3F4) => {
            let iso = product >= 0xE3EC;
            let place = usize::from(product - if iso { 0xE3EC } else { 0xE3D7 });
            he(place < 6, place < 3, place % 3, iso)
        }
        (0x3794, 0xB300..=0xB308 | 0xB320..=0xB328) => {
            let place = usize::from(product & 0x0F);
            he(place < 6, (3..6).contains(&place), place % 3, product >= 0xB320)
        }
        (0x3794, 0xB310..=0xB31B | 0xB330..=0xB33B) => {
            let iso = product >= 0xB330;
            match product & 0x0F {
                place @ 0..=2 => he(true, false, place.into(), iso),
                place @ (3 | 5 | 7) => he(true, true, usize::from(place - 3) / 2, iso),
                place @ 9..=11 => he(false, false, usize::from(place - 9), iso),
                _ => None,
            }
        }
        (0x3794, 0xB000 | 0xB001) => model("GMBK 75%", Kind::Gmbk, Size::P75, product == 0xB001),
        (0x3794, 0xB010 | 0xB011) => model("GMMK Eternal", Kind::Eternal, Size::P96, product == 0xB011),
        _ => None,
    }
}

/// The collection that takes the settings: its page and its usage, then its report.
fn collection(kind: Kind) -> ((u16, u16), &'static [u8]) {
    match kind {
        Kind::He { .. } => ((0xFFFF, 2), &[0]),
        Kind::Eternal => ((0xFF60, 0x61), &[9]),
        _ => ((0xFF01, 1), &[7]),
    }
}

pub fn is_known(vendor: u16, product: u16, page: (u16, u16)) -> bool {
    known(vendor, product).is_some_and(|model| collection(model.kind).0 == page)
}

/// The report that takes the settings.
pub fn reports(vendor: u16, product: u16) -> &'static [u8] {
    known(vendor, product).map_or(&[], |model| collection(model.kind).1)
}

/// No key there.
const NO: u8 = 0xFF;
/// The Fn key.
const FN: u8 = 0xA0;

const LETTERS_Q: [u8; 12] = [0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30];
const LETTERS_A: [u8; 11] = [0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34];
const LETTERS_Z: [u8; 10] = [0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38];
const DIGITS: [u8; 13] = [
    0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A,
];

/// Puts `usages` in a row of positions.
fn lay(matrix: &mut [u8], first: usize, usages: &[u8]) {
    matrix[first..first + usages.len()].copy_from_slice(usages);
}

/// A position, and the code of the media key the knob is there.
type Knob = &'static [(usize, u8)];

/// What each position of a matrix types on a new keyboard, and its knob.
fn matrix(model: Model) -> Option<(Vec<u8>, Knob)> {
    let functions: Vec<u8> = (0x3A..=0x45).collect();
    let mut keys;
    match model.kind {
        Kind::Pro | Kind::Two => {
            keys = vec![NO; 120];
            keys[0] = 0x29;
            lay(&mut keys, 1, &functions);
            keys[13] = 0x46;
            keys[20] = 0x35;
            lay(&mut keys, 21, &DIGITS);
            keys[40] = 0x2B;
            lay(&mut keys, 41, &LETTERS_Q);
            keys[53] = 0x31;
            keys[60] = 0x39;
            lay(&mut keys, 61, &LETTERS_A);
            lay(&mut keys, 72, &[0x32, 0x28]);
            keys[80] = 0xE1;
            if model.kind == Kind::Pro && !model.iso {
                lay(&mut keys, 81, &LETTERS_Z);
                lay(&mut keys, 91, &[0xE5, 0x64]);
            } else {
                keys[81] = 0x64;
                lay(&mut keys, 82, &LETTERS_Z);
                keys[92] = 0xE5;
            }
            keys[93] = 0x52;
            lay(&mut keys, 100, &[0xE0, 0xE3, 0xE2]);
            keys[105] = 0x2C;
            if model.size == Size::P96 {
                lay(&mut keys, 14, &[0x4C, 0x49, 0x4B, 0x4E]);
                lay(&mut keys, 34, &[0x53, 0x54, 0x55, 0x56]);
                lay(&mut keys, 54, &[0x5F, 0x60, 0x61]);
                lay(&mut keys, 74, &[0x5C, 0x5D, 0x5E, 0x57]);
                lay(&mut keys, 94, &[0x59, 0x5A, 0x5B]);
                lay(&mut keys, 109, &[0xE6, FN, 0xE4, 0x50, 0x51, 0x4F, 0x62, 0x63, 0x58]);
                return Some((keys, &[]));
            }
            keys[34] = 0x4C;
            keys[54] = 0x4B;
            keys[74] = 0x4E;
            keys[94] = 0x4D;
            lay(&mut keys, 108, &[0xE6, FN, 0xE4, NO, 0x50, 0x51, 0x4F]);
            if model.size == Size::P65 {
                (keys[0], keys[20]) = (0x35, 0x29);
            }
            Some((keys, &[(14, 2)]))
        }
        Kind::Three => {
            keys = vec![NO; 126];
            keys[0] = 0x29;
            lay(&mut keys, 2, &functions);
            lay(&mut keys, 14, &[0x46, 0x47, 0x48]);
            keys[21] = 0x35;
            lay(&mut keys, 22, &DIGITS);
            lay(&mut keys, 35, &[0x49, 0x4A, 0x4B, 0x53, 0x54, 0x55, 0x56]);
            keys[42] = 0x2B;
            lay(&mut keys, 43, &LETTERS_Q);
            lay(&mut keys, 55, &[0x31, 0x4C, 0x4D, 0x4E, 0x5F, 0x60, 0x61, 0x57]);
            keys[63] = 0x39;
            lay(&mut keys, 64, &LETTERS_A);
            lay(&mut keys, 75, &[0x32, 0x28]);
            lay(&mut keys, 80, &[0x5C, 0x5D, 0x5E]);
            lay(&mut keys, 84, &[0xE1, 0x64]);
            lay(&mut keys, 86, &LETTERS_Z);
            keys[97] = 0xE5;
            keys[99] = 0x52;
            lay(&mut keys, 101, &[0x59, 0x5A, 0x5B, 0x58, 0xE0, 0xE3, 0xE2]);
            keys[110] = 0x2C;
            lay(
                &mut keys,
                115,
                &[0xE6, FN, 0x65, 0xE4, 0x50, 0x51, 0x4F, 0x62, NO, 0x63],
            );
            let has_no_turn = model.name == "GMMK 3 Pro" && model.size == Size::P100 && !model.iso;
            let knob: Knob = if has_no_turn {
                &[(20, 2)]
            } else {
                &[(17, 4), (18, 3), (20, 2)]
            };
            Some((keys, knob))
        }
        Kind::Numpad => {
            keys = vec![
                0x53, 0x54, 0x55, 0x56, 0x5F, 0x60, 0x61, 0x57, 0x5C, 0x5D, 0x5E, NO, 0x59, 0x5A, 0x5B, 0x58, 0x62,
            ];
            keys.extend([NO, NO, 0x63]);
            Some((keys, &[(11, 2)]))
        }
        _ => None,
    }
}

/// `(number, HID usage)` of the keys of a keyboard that takes them one by one.
fn numbered(model: Model) -> Vec<(u8, u8)> {
    let mut keys = Vec::new();
    let mut run = |first: u8, usages: &[u8]| keys.extend((first..).zip(usages.iter().copied()));
    match model.kind {
        Kind::He { .. } => {
            // Column by column, six numbers each.
            run(2, &[0x2B, 0x39, 0xE1, 0xE0]);
            run(7, &[0x1E, 0x14, 0x04]);
            run(13, &[0x1F, 0x1A, 0x16, 0x1D, 0xE3]);
            run(19, &[0x20, 0x08, 0x07, 0x1B, 0xE2]);
            run(25, &[0x21, 0x15, 0x09, 0x06]);
            run(31, &[0x22, 0x17, 0x0A, 0x19, 0x2C]);
            run(37, &[0x23, 0x1C, 0x0B, 0x05]);
            run(43, &[0x24, 0x18, 0x0D, 0x11, 0xE6]);
            run(49, &[0x25, 0x0C, 0x0E, 0x10]);
            run(55, &[0x26, 0x12, 0x0F, 0x36]);
            run(61, &[0x27, 0x13, 0x33, 0x37]);
            run(67, &[0x2D, 0x2F, 0x34, 0x38]);
            run(73, &[0x2E, 0x30]);
            run(76, &[0xE5]);
            run(79, &[0x2A]);
            if model.iso {
                run(10, &[0x64]);
                run(80, &[0x28, 0x32]);
            } else {
                run(80, &[0x31, 0x28]);
            }
            if model.size == Size::P65 {
                run(1, &[0x29]);
            } else {
                run(0, &[0x29, 0x35]);
                for column in 1..=12u8 {
                    run(6 * column + 6, &[0x39 + column]);
                }
            }
            match model.size {
                Size::P65 => {
                    run(77, &[0x50]);
                    run(82, &[0x52, 0x51]);
                    run(87, &[0x4B, 0x4E, 0x4F]);
                }
                Size::P75 => {
                    run(77, &[0x50]);
                    run(82, &[0x52, 0x51]);
                    run(85, &[0x4C, 0x4B, 0x4E, 0x4D, 0x4F]);
                }
                _ => {
                    run(59, &[0x65]);
                    run(65, &[0xE4]);
                    run(71, &[0x50]);
                    run(77, &[0x51]);
                    run(82, &[0x52, 0x4F, 0x46, 0x49, 0x4C, 0x5F, 0x5C, 0x59]);
                    run(90, &[0x47, 0x4A, 0x4D, 0x60, 0x5D, 0x5A]);
                    run(96, &[0x48, 0x4B, 0x4E, 0x61, 0x5E, 0x5B]);
                    run(104, &[0x53, 0x55, 0x63, 0x62]);
                    run(110, &[0x54, 0x56, 0x57, 0x58]);
                }
            }
        }
        // Its modifiers are left alone: nobody knows how to give them back.
        Kind::Eternal => {
            let functions: Vec<u8> = (0x3A..=0x45).collect();
            run(1, &[0x29]);
            run(2, &functions);
            run(14, &[0x35]);
            run(15, &DIGITS);
            run(28, &[0x2B]);
            run(29, &LETTERS_Q);
            run(42, &[0x39]);
            run(43, &LETTERS_A);
            run(54, &[0x28]);
            run(56, &LETTERS_Z);
            run(70, &[0x2C]);
            run(74, &[0x52, 0x51, 0x50, 0x4F]);
            run(78, &[0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x63, 0x62]);
            run(86, &[0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x61]);
            run(95, &[0x46, 0x47, 0x48, 0x49, 0x4C, 0x4A, 0x4D, 0x4B, 0x4E, 0x65]);
            if model.iso {
                run(105, &[0x64, 0x32]);
            } else {
                run(41, &[0x31]);
            }
        }
        _ => {}
    }
    keys
}

/// Whether a keyboard of this size has this key: they share their matrix.
fn is_there(model: Model, usage: u8) -> bool {
    let on = |sizes: &[Size]| sizes.contains(&model.size);
    let is_three = model.kind == Kind::Three;
    match usage {
        FN | NO => false,
        0x31 => !model.iso && !model.is_late,
        0x38 => !model.is_late,
        0x32 | 0x64 => model.iso,
        0x35 | 0x3A..=0x45 => !on(&[Size::P65]),
        0x46 => on(&[Size::Pro, Size::P96, Size::P100]),
        0x49 | 0x53..=0x63 => on(&[Size::P96, Size::P100, Size::Pad]),
        0x47 | 0x48 | 0x4A | 0x65 => on(&[Size::P100]),
        0x4C => !(is_three && on(&[Size::P65])),
        0x4D => !on(&[Size::P96]) && !(is_three && on(&[Size::P65])),
        0xE4 => on(&[Size::Pro, Size::P96, Size::P100]),
        _ => true,
    }
}

const MODIFIERS: std::ops::RangeInclusive<u8> = 0xE0..=0xE7;

/// The key and the modifiers held with it, a modifier alone being a key.
fn key_of(usage: u8, modifiers: u8) -> Option<(u8, u8)> {
    match (usage, modifiers) {
        (0, one) if one.is_power_of_two() => Some((0xE0 + one.trailing_zeros() as u8, 0)),
        (0, _) => None,
        (usage, held) if MODIFIERS.contains(&usage) => (held & !(1 << (usage - 0xE0)) == 0).then_some((usage, 0)),
        // Only those of the left have a code.
        (usage, held) => (held & 0xF0 == 0).then_some((usage, held)),
    }
}

const PLAYER: u16 = 0x183;
/// The media keys by their code.
const MEDIA: [u16; 8] = [PLAYER, 0xCD, 0xE2, 0xE9, 0xEA, 0xB7, 0xB6, 0xB5];

/// The kind and the code of a job in the whole table of the keys.
fn in_table(job: Remap) -> Option<[u8; 2]> {
    Some(match job {
        Remap::Nothing => [1, 0],
        Remap::Key { usage, modifiers } => match key_of(usage, modifiers)? {
            (usage, 0) if MODIFIERS.contains(&usage) => [2, usage],
            (usage, 0) => [1, usage],
            (usage, held) => [0xE0 | held, usage],
        },
        Remap::Media(usage) => [3, MEDIA.iter().position(|media| *media == usage)? as u8],
        Remap::Mouse(button @ 1..=5) => [9, button],
        Remap::Mouse(_) | Remap::Special(_) => return None,
    })
}

fn for_he(job: Remap) -> Option<[u8; 4]> {
    Some(match job {
        Remap::Nothing => [0; 4],
        Remap::Key { usage, modifiers } => match key_of(usage, modifiers)? {
            (usage, 0) if MODIFIERS.contains(&usage) => [0, usage, 0, 0],
            (usage, 0) => [0, 0, usage, 0],
            // One at most.
            (usage, held) if held.is_power_of_two() => [0, 0xE0 + held.trailing_zeros() as u8, usage, 0],
            _ => return None,
        },
        Remap::Media(usage) if MEDIA.contains(&usage) => {
            let [low, high] = usage.to_le_bytes();
            [3, 0, low, high]
        }
        // The left click has a second byte nobody explains.
        Remap::Mouse(button @ 2..=5) => [1, 0, [0xF1, 0xF2, 0xF4, 0xF3][usize::from(button - 2)], 0],
        _ => return None,
    })
}

fn for_eternal(job: Remap) -> Option<[u8; 4]> {
    Some(match job {
        Remap::Nothing => [0; 4],
        Remap::Key { usage, modifiers } => match key_of(usage, modifiers)? {
            (usage, _) if MODIFIERS.contains(&usage) => return None,
            (usage, held) => [0, held, 0, usage],
        },
        Remap::Media(usage) if MEDIA.contains(&usage) => {
            let [high, low] = usage.to_be_bytes();
            [2, 0, high, low]
        }
        Remap::Mouse(button @ 1..=5) => [1, [1, 2, 3, 5, 4][usize::from(button - 1)], 0, 0],
        _ => return None,
    })
}

/// How a job is kept on this PC.
pub(super) fn kept(job: Remap) -> Option<[u8; 4]> {
    Some(match job {
        Remap::Nothing => [0; 4],
        Remap::Key { usage, modifiers } => [1, usage, modifiers, 0],
        Remap::Media(usage) => {
            let [high, low] = usage.to_be_bytes();
            [2, high, low, 0]
        }
        Remap::Mouse(button) => [3, button, 0, 0],
        Remap::Special(_) => return None,
    })
}

pub(super) fn from_kept(bytes: [u8; 4]) -> Option<Remap> {
    Some(match bytes {
        [0, ..] => Remap::Nothing,
        [1, usage, modifiers, _] => Remap::Key { usage, modifiers },
        [2, high, low, _] => Remap::Media(u16::from_be_bytes([high, low])),
        [3, button, ..] => Remap::Mouse(button),
        _ => return None,
    })
}

/// The commands Rigsapp may send. Firmware, factory reset, calibration and user data are not
/// among them.
fn is_allowed(kind: Kind, frame: &[u8]) -> bool {
    match kind {
        Kind::He { .. } => frame.len() == 65 && matches!(frame[..2], [0, 0x04 | 0x05 | 0x12 | 0x13 | 0x1A | 0x1D]),
        Kind::Gmbk => matches!(frame[..2], [7, 0x01 | 0x11]),
        Kind::Eternal => frame.len() == 64 && matches!(frame[..3], [9, 0x04, 0x17 | 0x1E | 0x23] | [9, 0x03 | 0x10, 0]),
        _ => matches!(frame[..2], [7, 0x01 | 0x03 | 0x07 | 0x08]),
    }
}

fn whole_sum(bytes: &[u8]) -> u8 {
    0xFF - bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

fn he_frame(command: u8, arguments: &[u8], more: &[(usize, u8)]) -> Vec<u8> {
    let mut frame = vec![0; 65];
    frame[1] = command;
    frame[2..2 + arguments.len()].copy_from_slice(arguments);
    for &(at, byte) in more {
        frame[1 + at] = byte;
    }
    frame[8] = whole_sum(&frame[1..8]);
    frame
}

fn eternal_frame(command: u8, what: u8, data: &[u8]) -> Vec<u8> {
    let mut frame = vec![9, command, what, 0, 1, 0, data.len() as u8];
    frame.extend_from_slice(data);
    frame.resize(63, 0);
    frame.push(whole_sum(&frame));
    frame
}

/// Millimetres as the keyboard counts them: from 0.1 mm on.
fn as_depth(tenths: u8) -> u8 {
    tenths.saturating_sub(1).max(1)
}

pub struct Glorious<T> {
    transport: T,
    model: Model,
    given: BTreeMap<Place, Vec<u8>>,
    /// Between two frames.
    settle: Duration,
}

impl<T: Transport> Glorious<T> {
    pub fn connect(transport: T, vendor: u16, product: u16) -> Result<Self, Error> {
        let model = known(vendor, product).ok_or_else(|| refused("an unknown model"))?;
        let settle = Duration::from_millis(if model.kind == Kind::Eternal { 40 } else { 550 });
        Ok(Self {
            transport,
            model,
            given: BTreeMap::new(),
            settle,
        })
    }

    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn without_waiting(mut self) -> Self {
        self.settle = Duration::ZERO;
        self
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), Error> {
        if !is_allowed(self.model.kind, frame) {
            return Err(refused("this command is never sent to this keyboard"));
        }
        if self.model.kind == Kind::Eternal {
            self.transport.write(frame)?;
        } else {
            self.transport.send_feature(frame)?;
        }
        sleep(self.settle);
        Ok(())
    }

    fn is_table(&self) -> bool {
        matches!(
            self.model.kind,
            Kind::Pro | Kind::Two | Kind::Three | Kind::Wireless | Kind::Numpad
        )
    }

    fn has_sleep(&self) -> bool {
        !matches!(self.model.kind, Kind::Pro | Kind::Two | Kind::Numpad)
    }

    /// The byte given, or the one of a new keyboard.
    fn byte(&self, place: Place) -> u8 {
        let given = self.given.get(&place).and_then(|bytes| bytes.first());
        given.copied().unwrap_or(match (place, self.model.kind) {
            (IN_USE, _) => 1,
            (RATE, Kind::He { .. }) => 3,
            (MINUTES, Kind::Eternal) => NEVER,
            (MINUTES, _) => 7,
            ((_, WAIT), Kind::Eternal) if !self.model.iso => 8,
            ((_, WAIT), _) => 16,
            ((_, LEVEL), _) => BRIGHTEST,
            ((_, SIDES), _) => 1,
            ((_, PRESS), _) => 20,
            _ => 0,
        })
    }

    fn profile(&self) -> u8 {
        self.byte(IN_USE)
    }

    /// Where the debounce time is: the Eternal has one for all its profiles.
    fn wait_place(&self, profile: u8) -> Place {
        (if self.model.kind == Kind::Eternal { 0 } else { profile }, WAIT)
    }

    fn rates(&self) -> &'static [i32] {
        match self.model.kind {
            Kind::He { .. } => &HE_RATES,
            _ => &RATES,
        }
    }

    /// The options, each with the place it is from.
    fn options(&self) -> Vec<(DeviceOption, Place)> {
        let profile = self.profile();
        let rates = self.rates();
        let rate = rates.get(usize::from(self.byte(RATE))).copied().unwrap_or(1000);
        let mut slowest_first = rates.to_vec();
        slowest_first.reverse();
        let mut options = vec![
            (
                DeviceOption::choice(PROFILE, (1..=i32::from(PROFILES)).collect::<Vec<_>>(), profile.into()),
                IN_USE,
            ),
            (DeviceOption::choice(REPORT_RATE, slowest_first, rate), RATE),
        ];
        if self.has_sleep() {
            let seconds = |minutes: u8| if minutes == NEVER { 0 } else { 60 * i32::from(minutes) };
            let sleeps: Vec<i32> = SLEEPS.iter().map(|minutes| seconds(*minutes)).collect();
            let now = seconds(self.byte(MINUTES));
            options.push((DeviceOption::choice(SLEEP, sleeps, now), MINUTES));
        }
        if self.is_table() || self.model.kind == Kind::Eternal {
            let place = self.wait_place(profile);
            let now = i32::from(self.byte(place));
            options.push((DeviceOption::choice(DEBOUNCE, WAITS.map(i32::from), now), place));
        }
        if self.is_table() {
            let level = i32::from(self.byte((profile, LEVEL)));
            options.push((
                DeviceOption::range(BRIGHTNESS, (0, 100, 5), level * 100 / i32::from(BRIGHTEST)),
                (profile, LEVEL),
            ));
            let is_on = self.byte((profile, SIDES)) == 1;
            options.push((DeviceOption::switch(SIDE_LIGHTS, is_on), (profile, SIDES)));
        }
        if matches!(self.model.kind, Kind::He { .. }) {
            let (press, again) = ((profile, PRESS), (profile, AGAIN));
            options.push((
                DeviceOption::range(DEPTH, (1, DEEPEST.into(), 1), self.byte(press).into()),
                press,
            ));
            options.push((
                DeviceOption::range(RAPID, (0, LARGEST_AGAIN.into(), 1), self.byte(again).into()),
                again,
            ));
        }
        options
    }

    /// The debounce time and the lights of one layer.
    fn properties(&self, profile: u8, layer: u8) -> Vec<u8> {
        let mut frame = vec![0; 264];
        frame[..5].copy_from_slice(&[7, 0x07, profile, layer, 1]);
        frame[6] = 1;
        frame[7] = 1 - self.byte((profile, SIDES)).min(1);
        frame[8] = self.byte((profile, LEVEL));
        if self.model.kind == Kind::Wireless {
            frame[9] = self.byte(RATE);
        }
        frame[10] = self.byte((profile, WAIT));
        if self.has_sleep() {
            frame[11] = self.byte(MINUTES);
        }
        frame
    }

    fn send_properties(&mut self, profile: u8) -> Result<(), Error> {
        (1..=LAYERS).try_for_each(|layer| self.send(&self.properties(profile, layer)))
    }

    fn send_everywhere(&mut self) -> Result<(), Error> {
        (1..=PROFILES).try_for_each(|profile| self.send_properties(profile))
    }

    fn send_rate(&mut self) -> Result<(), Error> {
        let code = self.byte(RATE);
        match self.model.kind {
            Kind::He { .. } => (0..PROFILES).try_for_each(|profile| self.send(&he_frame(0x04, &[profile, code], &[]))),
            Kind::Gmbk => self.send_gmbk(),
            Kind::Eternal => self.send(&eternal_frame(0x04, 0x17, &[code])),
            Kind::Wireless => self.send_everywhere(),
            _ => {
                let mut frame = vec![0; 264];
                frame[..2].copy_from_slice(&[7, 0x08]);
                (frame[8], frame[9]) = (code, 1);
                if self.has_sleep() {
                    frame[11] = self.byte(MINUTES);
                }
                self.send(&frame)
            }
        }
    }

    /// Everything a GMBK takes at once: the Windows key works, on a PC, and the knob is as it came.
    fn send_gmbk(&mut self) -> Result<(), Error> {
        let rate = [0, 1, 3, 7][usize::from(self.byte(RATE).min(3))];
        let minutes = Some(self.byte(MINUTES)).filter(|minutes| *minutes != NEVER);
        (1..=PROFILES).try_for_each(|profile| self.send(&[7, 0x11, profile, 0, 0, rate, 2, minutes.unwrap_or(0), 0]))
    }

    fn send_sleep(&mut self) -> Result<(), Error> {
        let minutes = Some(self.byte(MINUTES)).filter(|minutes| *minutes != NEVER);
        let seconds = 60 * u16::from(minutes.unwrap_or(0));
        match self.model.kind {
            Kind::He { by_radio_too } => {
                // The deep sleep stays off.
                let mut more: Vec<(usize, u8)> = [12, 13, 14, 15, 18, 19].map(|at| (at, 0xFF)).to_vec();
                let [low, high] = seconds.to_le_bytes();
                for at in if by_radio_too { &[8, 10, 16][..] } else { &[16] } {
                    more.extend([(*at, low), (at + 1, high)]);
                }
                self.send(&he_frame(0x12, &[], &more))
            }
            Kind::Gmbk => self.send_gmbk(),
            Kind::Eternal => self.send(&eternal_frame(0x04, 0x23, &seconds.to_be_bytes())),
            Kind::Wireless => self.send_everywhere(),
            _ => {
                self.send_rate()?;
                self.send_everywhere()
            }
        }
    }

    fn send_profile(&mut self) -> Result<(), Error> {
        let profile = self.profile();
        match self.model.kind {
            Kind::He { .. } => self.send(&he_frame(0x05, &[profile - 1, 0], &[])),
            Kind::Eternal => self.send(&eternal_frame(0x10, 0, &[profile - 1])),
            _ => {
                let mut frame = vec![7, 0x01, profile, 1];
                frame.resize(64, 0);
                self.send(&frame)
            }
        }
    }

    fn send_depth(&mut self) -> Result<(), Error> {
        let profile = self.profile();
        let press = as_depth(self.byte((profile, PRESS)));
        let again = self.byte((profile, AGAIN));
        self.send_profile()?;
        // Its own depths, not one of the ready-made sets.
        self.send(&he_frame(0x1D, &[3], &[]))?;
        let mut more = vec![(8, press), (25, as_depth(BOTTOM))];
        if again > 0 {
            more.extend([(9, as_depth(again)), (10, as_depth(again))]);
        }
        let is_rapid = if again > 0 { 0x80 } else { 0 };
        self.send(&he_frame(0x1A, &[profile - 1, 0, is_rapid, press, 1, 0], &more))
    }

    /// The keys that can be changed, by their HID usage.
    fn keys(&self) -> Vec<u8> {
        let model = self.model;
        match matrix(model) {
            Some((matrix, _)) => matrix.into_iter().filter(|usage| is_there(model, *usage)).collect(),
            None => numbered(model).into_iter().map(|(_, usage)| usage).collect(),
        }
    }

    /// The jobs given in the profile in use.
    fn jobs(&self) -> Vec<(u8, Remap)> {
        let given = self.given.get(&(self.profile(), KEYS)).map_or(&[][..], Vec::as_slice);
        let jobs = given.chunks_exact(5);
        jobs.filter_map(|one| Some((one[0], from_kept([one[1], one[2], one[3], one[4]])?)))
            .collect()
    }

    /// Every key at once.
    fn send_table(&mut self) -> Result<(), Error> {
        let Some((mut codes, knob)) = matrix(self.model) else {
            return Err(refused("this keyboard's keys cannot be changed from Rigsapp"));
        };
        let is_96 = self.model.size == Size::P96;
        let mut kinds: Vec<u8> = codes
            .iter()
            .map(|usage| match *usage {
                _ if is_96 => 1,
                NO => NO,
                usage if MODIFIERS.contains(&usage) => 2,
                _ => 1,
            })
            .collect();
        for &(at, code) in knob {
            (kinds[at], codes[at]) = (3, code);
        }
        let own = codes.clone();
        for (usage, job) in self.jobs() {
            let at = own.iter().position(|code| *code == usage);
            if let (Some(at), Some([kind, code])) = (at, in_table(job)) {
                (kinds[at], codes[at]) = (kind, code);
            }
        }
        let mut frame = vec![7, 0x03, self.profile(), 1, 0, 0, 0, 0];
        frame.extend(kinds);
        frame.extend(codes);
        frame.resize(264, 0);
        self.send(&frame)?;
        if matches!(self.model.kind, Kind::Pro | Kind::Numpad) {
            self.send_profile()?;
            self.send_profile()?;
        }
        Ok(())
    }
}

impl<T: Transport + Send> KeptKeyboard for Glorious<T> {
    fn maker(&self) -> &'static str {
        MAKER
    }

    fn name(&self) -> &str {
        self.model.name
    }

    fn serial(&self) -> Option<&str> {
        None
    }

    fn firmware(&self) -> Option<&str> {
        None
    }

    fn given(&self) -> Option<Image> {
        let pieces = self.given.iter();
        let pieces = pieces.map(|(&(profile, what), bytes)| (u32::from(profile) << 8 | u32::from(what), bytes.clone()));
        Some(Image {
            pieces: pieces.collect(),
        })
    }

    fn recall(&mut self, given: Image) {
        for (place, bytes) in given.pieces {
            let [_, _, profile, what] = place.to_be_bytes();
            let is_right = match what {
                KEYS => bytes.len() % 5 == 0,
                _ => bytes.len() == 1,
            };
            let is_profile = (profile, what) != IN_USE || (1..=PROFILES).contains(&bytes[0]);
            if is_right && is_profile && profile <= PROFILES {
                self.given.insert((profile, what), bytes);
            }
        }
    }

    fn guesses(&self) -> Vec<String> {
        let options = self.options().into_iter();
        let unknown = options.filter(|(_, place)| !self.given.contains_key(place));
        unknown.map(|(option, _)| option.id).collect()
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let jobs = self.jobs();
        let job = |usage: u8| jobs.iter().find(|(key, _)| *key == usage).map(|(_, job)| *job);
        Ok(Shown {
            options: self.options().into_iter().map(|(option, _)| option).collect(),
            jobs: self
                .keys()
                .into_iter()
                .map(|usage| KeyJob {
                    layer: Layer::Alone,
                    key: number_of(usage),
                    job: job(usage).map_or(Job::Own, Job::Other),
                })
                .collect(),
            ..Shown::default()
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let options = self.options();
        let list: Vec<DeviceOption> = options.iter().map(|(option, _)| option.clone()).collect();
        let number = accepted(&list, id, value)?;
        let place = options
            .iter()
            .find(|(option, _)| option.id == id)
            .map(|(_, place)| *place);
        let place = place.ok_or_else(|| refused("this keyboard has no such setting"))?;
        let byte = match id {
            REPORT_RATE => self.rates().iter().position(|rate| *rate == number).unwrap_or(0) as i32,
            SLEEP if number == 0 => NEVER.into(),
            SLEEP => number / 60,
            BRIGHTNESS => number * i32::from(BRIGHTEST) / 100,
            _ => number,
        };
        let byte = u8::try_from(byte).map_err(|_| refused("this value does not fit"))?;
        let before = self.given.insert(place, vec![byte]);
        let sent = match id {
            PROFILE => self.send_profile(),
            REPORT_RATE => self.send_rate(),
            SLEEP => self.send_sleep(),
            DEBOUNCE if self.model.kind == Kind::Eternal => {
                let micros = 1000 * u16::from(byte);
                self.send(&eternal_frame(0x04, 0x1E, &micros.to_be_bytes()))
            }
            DEPTH | RAPID => self.send_depth(),
            _ => self.send_properties(self.profile()),
        };
        if sent.is_err() {
            match before {
                Some(before) => self.given.insert(place, before),
                None => self.given.remove(&place),
            };
        }
        sent
    }

    fn set_depths(&mut self, _wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        Err(refused("this keyboard has one depth for all its keys"))
    }

    fn set_light(&mut self, _light: &Light) -> Result<(), Error> {
        Err(refused("the effects of this keyboard cannot be changed from Rigsapp"))
    }

    fn remap(&mut self, layer: Layer, number: u8, to: Option<Remap>) -> Result<(), Error> {
        let usage = self.keys().into_iter().find(|usage| number_of(*usage) == number);
        let usage = usage
            .filter(|_| layer == Layer::Alone)
            .ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?;
        let own = Remap::Key { usage, modifiers: 0 };
        let job = to.unwrap_or(own);
        let cannot = || refused("this keyboard cannot do that with a key");
        let frame = match self.model.kind {
            Kind::He { .. } | Kind::Eternal => {
                let numbered = numbered(self.model);
                let place = numbered.iter().find(|(_, key)| *key == usage).map(|(place, _)| *place);
                let place = place.ok_or_else(cannot)?;
                Some(if self.model.kind == Kind::Eternal {
                    let [a, b, c, d] = for_eternal(job).ok_or_else(cannot)?;
                    eternal_frame(0x03, 0, &[0, place, a, b, c, d])
                } else {
                    let code = for_he(job).ok_or_else(cannot)?;
                    let more: Vec<(usize, u8)> = (8..).zip(code).collect();
                    he_frame(0x13, &[self.profile() - 1, place, 0, 0], &more)
                })
            }
            _ => {
                in_table(job).ok_or_else(cannot)?;
                None
            }
        };
        let place = (self.profile(), KEYS);
        let before = self.given.get(&place).cloned();
        let mut jobs = self.jobs();
        jobs.retain(|(key, _)| *key != usage);
        jobs.extend(to.map(|to| (usage, to)));
        let bytes = jobs.iter().filter_map(|(key, job)| {
            let [a, b, c, d] = kept(*job)?;
            Some([*key, a, b, c, d])
        });
        self.given.insert(place, bytes.flatten().collect());
        let sent = match frame {
            Some(frame) => self.send(&frame),
            None => self.send_table(),
        };
        if sent.is_err() {
            match before {
                Some(before) => self.given.insert(place, before),
                None => self.given.remove(&place),
            };
        }
        sent
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        Err(refused("this keyboard never tells how it is set"))
    }

    fn put_back(&mut self, _image: &Image) -> Result<usize, Error> {
        Err(refused("there is no copy of what this keyboard holds"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    type Sent = Vec<Vec<u8>>;

    fn open(vendor: u16, product: u16) -> (Glorious<Answering<Sent>>, Answering<Sent>) {
        let fake = Answering::new(Sent::new(), |sent, frame| {
            sent.push(frame.to_vec());
            None
        });
        let keyboard = Glorious::connect(fake.clone(), vendor, product).unwrap();
        (keyboard.without_waiting(), fake)
    }

    fn every() -> Vec<(u16, u16, Model)> {
        let ids = VENDORS
            .into_iter()
            .flat_map(|vendor| (0..=u16::MAX).map(move |product| (vendor, product)));
        ids.filter_map(|(vendor, product)| Some((vendor, product, known(vendor, product)?)))
            .collect()
    }

    #[test]
    fn the_models_are_those_of_the_documentation() {
        let every = every();
        assert_eq!(every.len(), 9 + 18 + 54 + 2 + 2);
        let is = |vendor, product, name, size, iso| {
            let model = known(vendor, product).unwrap();
            assert_eq!((model.name, model.size, model.iso), (name, size, iso), "{product:X}");
        };
        is(0x342D, 0xE3C6, "GMMK 3 Pro", Size::P75, false);
        is(0x342D, 0xE3D3, "GMMK 3", Size::P65, true);
        is(0x342D, 0xE3CC, "GMMK 3 Pro Wireless", Size::P75, false);
        is(0x342D, 0xE3D7, "GMMK 3 Pro HE Wireless", Size::P65, false);
        is(0x342D, 0xE3F1, "GMMK 3 Pro HE", Size::P100, true);
        is(0x342D, 0xE3DE, "GMMK 3 HE", Size::P75, false);
        is(0x3794, 0xB317, "GMMK 3 Pro HE Wireless", Size::P100, false);
        is(0x3794, 0xB305, "GMMK 3 Pro HE Wireless", Size::P100, false);
        is(0x3794, 0xB302, "GMMK 3 Pro HE", Size::P100, false);
        is(0x3794, 0xB33A, "GMMK 3 HE", Size::P75, true);
        is(0x3794, 0xB308, "GMMK 3 HE", Size::P100, false);
        // Their bootloaders.
        for (vendor, products) in [
            (0x320F, 0xB007..=0xB010),
            (0x3794, 0xB002..=0xB003),
            (0x3794, 0xB012..=0xB012),
        ] {
            assert!(products.into_iter().all(|product| known(vendor, product).is_none()));
        }
    }

    #[test]
    fn no_key_comes_twice_and_each_size_has_its_own() {
        for (vendor, product, model) in every() {
            let (keyboard, _) = open(vendor, product);
            let mut keys = keyboard.keys();
            let count = keys.len();
            keys.sort_unstable();
            keys.dedup();
            assert_eq!(keys.len(), count, "{product:X}");
            let expected = match (model.kind, model.size) {
                (Kind::Gmbk | Kind::Wireless, _) => 0,
                (Kind::Pro, _) => 81 - usize::from(model.is_late) * 2,
                (Kind::Two, Size::P65) => 66,
                (Kind::Two, _) => 98,
                (Kind::Numpad, _) => 17,
                (Kind::Three | Kind::He { .. }, Size::P65) => 64,
                (Kind::Three | Kind::He { .. }, Size::P75) => 79,
                (Kind::Three | Kind::He { .. }, _) => 103,
                (Kind::Eternal, _) => 96,
            };
            assert_eq!(count, expected + usize::from(model.iso && expected > 0), "{product:X}");
            let mut places: Vec<u8> = numbered(model).into_iter().map(|(place, _)| place).collect();
            let count = places.len();
            places.sort_unstable();
            places.dedup();
            assert_eq!(places.len(), count, "{product:X}");
        }
    }

    #[test]
    fn a_key_goes_with_all_the_others() {
        let (mut keyboard, fake) = open(0x320F, 0x5044);
        let caps = number_of(0x39);
        let copy = Remap::Key {
            usage: 0x06,
            modifiers: 1,
        };
        keyboard.remap(Layer::Alone, caps, Some(copy)).unwrap();
        {
            let sent = fake.state();
            assert_eq!(sent.len(), 3);
            let frame = &sent[0];
            assert_eq!((frame.len(), &frame[..4]), (264, &[7, 3, 1, 1][..]));
            assert_eq!((frame[8 + 60], frame[128 + 60]), (0xE1, 0x06));
            // The left Shift, the knob, a place without a key and the Fn key.
            assert_eq!((frame[8 + 80], frame[128 + 80]), (2, 0xE1));
            assert_eq!((frame[8 + 14], frame[128 + 14]), (3, 2));
            assert_eq!((frame[8 + 103], frame[128 + 103]), (0xFF, 0xFF));
            assert_eq!((frame[8 + 109], frame[128 + 109]), (1, 0xA0));
            assert_eq!(sent[1][..4], [7, 1, 1, 1]);
        }
        let shown = keyboard.read().unwrap();
        let changed: Vec<&KeyJob> = shown.jobs.iter().filter(|one| one.job != Job::Own).collect();
        assert_eq!((changed.len(), changed[0].job), (1, Job::Other(copy)));
        keyboard.remap(Layer::Alone, caps, None).unwrap();
        let sent = fake.state();
        assert_eq!((sent[3][8 + 60], sent[3][128 + 60]), (1, 0x39));
    }

    #[test]
    fn the_sleep_of_a_gmmk_3_goes_everywhere() {
        let (mut keyboard, fake) = open(0x342D, 0xE3C6);
        keyboard.set_option(BRIGHTNESS, 50.into()).unwrap();
        fake.state().clear();
        keyboard.set_option(SLEEP, 900.into()).unwrap();
        let sent = fake.state();
        assert_eq!(sent.len(), 10);
        assert_eq!((&sent[0][..2], sent[0][11]), (&[7, 8][..], 15));
        assert!(sent[1..].iter().all(|frame| frame[1] == 7 && frame[11] == 15));
        // What was chosen for a profile stays.
        assert_eq!((sent[1][8], sent[4][8]), (10, 20));
    }

    #[test]
    fn an_he_has_a_depth() {
        let (mut keyboard, fake) = open(0x342D, 0xE3DB);
        keyboard.set_option(DEPTH, 12.into()).unwrap();
        keyboard.set_option(RAPID, 3.into()).unwrap();
        keyboard
            .remap(Layer::Alone, number_of(0x04), Some(Remap::Nothing))
            .unwrap();
        let sent = fake.state();
        assert_eq!(sent.len(), 7);
        let depth = &sent[5][1..];
        assert_eq!(depth[..7], [0x1A, 0, 0, 0x80, 11, 1, 0]);
        assert_eq!((depth[8], depth[9], depth[10], depth[25]), (11, 2, 2, 36));
        assert_eq!(depth[..8].iter().map(|byte| u32::from(*byte)).sum::<u32>() & 0xFF, 0xFF);
        assert_eq!(sent[6][1..5], [0x13, 0, 9, 0]);
    }

    #[test]
    fn an_eternal_and_a_gmbk_take_their_own_frames() {
        let (mut keyboard, fake) = open(0x3794, 0xB010);
        keyboard.set_option(DEBOUNCE, 2.into()).unwrap();
        keyboard.set_option(PROFILE, 3.into()).unwrap();
        {
            let sent = fake.state();
            assert_eq!(sent[0][..9], [9, 4, 0x1E, 0, 1, 0, 2, 0x07, 0xD0]);
            assert_eq!(sent[1][..8], [9, 0x10, 0, 0, 1, 0, 1, 2]);
            assert_eq!((sent[0].len(), sent[0][63]), (64, whole_sum(&sent[0][..63])));
        }
        let (mut keyboard, fake) = open(0x3794, 0xB000);
        keyboard.set_option(REPORT_RATE, 125.into()).unwrap();
        assert_eq!(fake.state()[2], [7, 0x11, 3, 0, 0, 7, 2, 7, 0]);
    }

    #[test]
    fn what_it_was_given_comes_back() {
        let (mut keyboard, _) = open(0x342D, 0xE3DB);
        assert!(keyboard.guesses().contains(&DEPTH.to_owned()));
        keyboard.set_option(PROFILE, 2.into()).unwrap();
        keyboard.set_option(DEPTH, 12.into()).unwrap();
        keyboard
            .remap(Layer::Alone, number_of(0x04), Some(Remap::Mouse(4)))
            .unwrap();
        let given = keyboard.given().unwrap();
        let (mut keyboard, _) = open(0x342D, 0xE3DB);
        keyboard.recall(given);
        assert_eq!(keyboard.jobs(), [(0x04, Remap::Mouse(4))]);
        assert_eq!((keyboard.byte((2, PRESS)), keyboard.profile()), (12, 2));
        assert_eq!(keyboard.guesses(), [REPORT_RATE, SLEEP, RAPID]);
    }

    #[test]
    fn nothing_dangerous_can_be_sent() {
        let (mut keyboard, fake) = open(0x342D, 0xE3DB);
        for command in [0x02, 0x16, 0x1B, 0x1C, 0x1E] {
            assert!(keyboard.send(&he_frame(command, &[], &[])).is_err());
        }
        let (mut keyboard, _) = open(0x3794, 0xB010);
        for command in [0x11, 0x71] {
            assert!(keyboard.send(&eternal_frame(command, 0, &[])).is_err());
        }
        assert!(fake.state().is_empty());
        let shift = Remap::Key {
            usage: 0xE1,
            modifiers: 0,
        };
        assert!(keyboard.remap(Layer::Alone, number_of(0x04), Some(shift)).is_err());
    }
}
