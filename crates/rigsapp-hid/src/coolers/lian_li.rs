//! Lian Li UNI FAN hubs: four groups of fans, each driven by the motherboard's own signal or by
//! a program. Given back, a group follows the motherboard again.
//!
//! Lights: each group plays an effect of its own, and takes the colours red, blue, green. How
//! many fans a group has is not told: the most it can have are lit.

use std::thread::sleep;
use std::time::Duration;

use super::discovery::LianLi;
use super::lights::{Effect, Played};
use super::{Channel, Cooler, Error, Family, Program, Reading, be};
use crate::color::Rgb;
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

const REPORT: u8 = 0xE0;
const WHO_DRIVES: u8 = 0x10;
const SPEED: u8 = 0x20;
/// Two commands too close together: the second one is lost.
const APART: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 100 });
/// The same for lights.
const LIGHTS_APART: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 10 });

const FANS_LIT: u8 = 0x10;
const COLOURS: u8 = 0x30;
const STILL: u8 = 0x01;
const BREATHING: u8 = 0x02;

fn kind<T>(cooler: &Cooler<T>) -> LianLi {
    match cooler.model.family {
        Family::LianLi(kind) => kind,
        _ => LianLi::V2,
    }
}

fn register(kind: LianLi) -> u8 {
    match kind {
        LianLi::Sl => 0x31,
        LianLi::Al => 0x42,
        LianLi::SlInfinity | LianLi::V2 => 0x62,
    }
}

fn allowed(report: &[u8]) -> bool {
    match report {
        [REPORT, WHO_DRIVES, 0x31 | 0x42 | 0x62, who] => {
            (0..4).any(|group| *who == 0x10 << group || *who == 0x11 << group)
        }
        // The slowest is `FAN_FLOOR` with the lowest of the three scales.
        [REPORT, 0x20..=0x23, 0, speed] => (27..=100).contains(speed),
        _ => false,
    }
}

/// A speed is a share of the fans' range, on a scale of each generation.
fn byte(kind: LianLi, percent: u8) -> u8 {
    let percent = f32::from(percent);
    let value = match kind {
        LianLi::Sl | LianLi::Al => (800.0 + 11.0 * percent) / 19.0,
        LianLi::SlInfinity => (250.0 + 17.5 * percent) / 20.0,
        LianLi::V2 => (200.0 + 19.0 * percent) / 21.0,
    };
    value as u8
}

fn allowed_light(report: &[u8]) -> bool {
    match report {
        // How many fans each group has.
        [REPORT, FANS_LIT, 0x32, 0x04 | 0x14 | 0x24 | 0x34]
        | [REPORT, FANS_LIT, 0x34]
        | [REPORT, FANS_LIT, 0x40 | 0x60, 1..=4, 4]
        | [REPORT, FANS_LIT, 0x60, 0x06 | 0x16 | 0x26 | 0x36] => true,
        [
            REPORT,
            0x10..=0x17,
            STILL | BREATHING | 0x04 | 0x05 | 0x28 | 0x35,
            0..=2 | 0xFE | 0xFF,
            0,
            0..=3,
        ] => true,
        [REPORT, 0x30..=0x37, colours @ ..] => colours.len() <= 6 * 16 * 3 && colours.len() % 3 == 0,
        _ => false,
    }
}

fn send<T: Transport>(cooler: &mut Cooler<T>, report: [u8; 4]) -> Result<(), Error> {
    if !allowed(&report) {
        return Err(Error::Blocked(report.to_vec()));
    }
    cooler.io.write(&report)?;
    sleep(APART);
    Ok(())
}

pub(super) fn read<T: Transport>(cooler: &mut Cooler<T>) -> Result<Reading, Error> {
    let report = cooler.io.read_input(REPORT)?;
    let first = if kind(cooler) == LianLi::V2 { 2 } else { 1 };
    let channels = (0..4u8)
        .map(|id| Channel {
            id,
            pump: false,
            name: None,
            rpm: be(&report, first + 2 * usize::from(id)),
            speed: None,
        })
        // Nothing says what is plugged in: a group that stands still may be empty.
        .filter(|channel| {
            channel.rpm.is_some_and(|rpm| rpm > 0) || cooler.asked.iter().any(|(id, _)| *id == channel.id)
        })
        .collect();
    Ok(Reading {
        liquid_c: None,
        probes: Vec::new(),
        channels,
    })
}

pub(super) fn set<T: Transport>(cooler: &mut Cooler<T>, programs: &[(u8, Program)]) -> Result<(), Error> {
    let kind = kind(cooler);
    for (id, program) in programs.iter().filter(|(id, _)| *id < 4) {
        send(cooler, [REPORT, WHO_DRIVES, register(kind), 0x10 << id])?;
        send(cooler, [REPORT, SPEED + id, 0, byte(kind, program.speed(false))])?;
    }
    Ok(())
}

pub(super) fn release<T: Transport>(cooler: &mut Cooler<T>, ids: &[u8]) -> Result<(), Error> {
    let register = register(kind(cooler));
    for id in ids.iter().filter(|id| **id < 4) {
        send(cooler, [REPORT, WHO_DRIVES, register, 0x11 << id])?;
    }
    Ok(())
}

fn send_light<T: Transport>(cooler: &mut Cooler<T>, report: &[u8]) -> Result<(), Error> {
    if !allowed_light(report) {
        return Err(Error::Blocked(report.to_vec()));
    }
    cooler.io.write(report)?;
    sleep(LIGHTS_APART);
    Ok(())
}

/// Red, blue, green, no brighter than the maker lets the fans be: too much white overheats them.
fn limited(kind: LianLi, colour: Rgb) -> [u8; 3] {
    let [r, g, b] = colour.to_bytes().map(f32::from);
    let most = if kind == LianLi::Al { 459.0 } else { 460.0 };
    let share = (most / (r + g + b).max(1.0)).min(1.0);
    [r, b, g].map(|part| (part * share) as u8)
}

pub(super) fn light<T: Transport>(cooler: &mut Cooler<T>, light: &Light) -> Result<(), Error> {
    let kind = kind(cooler);
    let played = Played::of(light);
    let (effect, colour) = match (played.effect, kind) {
        (Effect::Still(colour), _) => (STILL, colour),
        (Effect::Breathing(colour), _) => (BREATHING, colour),
        (Effect::Cycle, LianLi::Al) => (0x35, Rgb::new(0, 0, 0)),
        (Effect::Wave, LianLi::Al) => (0x28, Rgb::new(0, 0, 0)),
        (Effect::Cycle, _) => (0x04, Rgb::new(0, 0, 0)),
        (Effect::Wave, _) => (0x05, Rgb::new(0, 0, 0)),
    };
    let speed = [2, 1, 0, 0xFF, 0xFE][usize::from(played.speed.min(4))];
    // A colour is already as bright as it must be.
    let brightness = match (played.effect, played.brightness) {
        (Effect::Still(_) | Effect::Breathing(_), _) | (_, 88..) => 0,
        (_, 63..) => 1,
        (_, 38..) => 2,
        _ => 3,
    };
    let colour = limited(kind, colour);
    if kind == LianLi::Sl {
        for group in 0..4 {
            send_light(cooler, &[REPORT, FANS_LIT, 0x32, group << 4 | 4])?;
        }
        // Each group apart.
        send_light(cooler, &[REPORT, FANS_LIT, 0x34])?;
    }
    for group in 0..4u8 {
        match kind {
            LianLi::Sl => {}
            LianLi::Al => send_light(cooler, &[REPORT, FANS_LIT, 0x40, group + 1, 4])?,
            LianLi::SlInfinity => send_light(cooler, &[REPORT, FANS_LIT, 0x60, group + 1, 4])?,
            LianLi::V2 => send_light(cooler, &[REPORT, FANS_LIT, 0x60, group << 4 | 6])?,
        }
        // Channel and how many lights it has: the AL's and the Infinity's groups have two, the
        // fans' then the edges'.
        let channels: &[(u8, usize)] = match kind {
            LianLi::Sl => &[(group, 4 * 16)],
            LianLi::V2 => &[(group, 6 * 16)],
            LianLi::SlInfinity => &[(2 * group, 4 * 16), (2 * group + 1, 4 * 16)],
            // Its rainbows are played by the fans' channel for both.
            LianLi::Al if !matches!(effect, STILL | BREATHING) => &[(2 * group, 4 * 8)],
            LianLi::Al => &[(2 * group, 4 * 8), (2 * group + 1, 4 * 12)],
        };
        for &(channel, lights) in channels {
            let mut report = vec![REPORT, COLOURS + channel];
            report.extend(colour.repeat(lights));
            send_light(cooler, &report)?;
            send_light(cooler, &[REPORT, FANS_LIT + channel, effect, speed, 0, brightness])?;
        }
    }
    Ok(())
}
