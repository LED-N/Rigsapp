//! ASRock Polychrome USB: reports of 64 bytes, each answered. Up to eight zones, that each
//! play an effect and tell which: read before the first change, written back at the end. The
//! command that stores everything (0x12) and those that change the headers (0x15) are never sent.

use super::{Board, Error};
use crate::color::Rgb;
use crate::coolers::lights::as_on_a_screen;
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

const SET_ZONE: u8 = 0x10;
const ZONE: u8 = 0x11;
const HEADER: u8 = 0x14;
/// What [`HEADER`] tells: which zones there are, how many lights each has, and those whose red
/// and green are the other way round.
const PRESENT: u8 = 1;
const COUNTS: u8 = 2;
const SWAPPED: u8 = 3;
const NO_ZONE: u8 = 0x1E;
const ZONES: u8 = 8;

const OFF: u8 = 0;
const STILL: u8 = 1;
const BREATHING: u8 = 2;
const CYCLE: u8 = 4;
const RAINBOW: u8 = 14;
const EFFECTS: u8 = 15;

pub(super) fn allowed(start: &[u8]) -> bool {
    match start {
        [0, ZONE, 0, zone] => *zone < ZONES,
        [0, HEADER, 0, what] => (PRESENT..=SWAPPED).contains(what),
        [0, SET_ZONE, 0, zone, effect, _, _, _, _, 0xFF] => *zone < ZONES && *effect < EFFECTS,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Zone {
    number: u8,
    swapped: bool,
    /// Its effect, three colours in its order, and speed, before Rigsapp.
    own: [u8; 5],
}

/// The answer has no report ID.
fn ask<T: Transport>(board: &mut Board<T>, start: &[u8]) -> Result<Vec<u8>, Error> {
    board.send(start, allowed)?;
    board.receive(|report| report.len() >= 11)
}

pub(super) fn read<T: Transport>(board: &mut Board<T>) -> Result<Vec<Zone>, Error> {
    let counts = ask(board, &[0, HEADER, 0, COUNTS])?;
    let present = ask(board, &[0, HEADER, 0, PRESENT])?[3];
    let swapped = ask(board, &[0, HEADER, 0, SWAPPED])?[3];
    let mut zones = Vec::new();
    for number in 0..ZONES {
        if counts[3 + usize::from(number)] == NO_ZONE || present >> number & 1 == 0 {
            continue;
        }
        let own = ask(board, &[0, ZONE, 0, number])?;
        if own[2] != number {
            return Err(Error::Unexpected("another zone"));
        }
        let mut own = [own[3], own[4], own[5], own[6], own[7]];
        if own[0] >= EFFECTS {
            // Pictures from a program that is gone: they cannot be shown again.
            own[0] = RAINBOW;
        }
        zones.push(Zone {
            number,
            swapped: swapped >> number & 1 == 1,
            own,
        });
    }
    if zones.is_empty() {
        return Err(Error::Unexpected("no zone"));
    }
    Ok(zones)
}

fn show<T: Transport>(board: &mut Board<T>, zone: u8, [effect, a, b, c, speed]: [u8; 5]) -> Result<(), Error> {
    ask(board, &[0, SET_ZONE, 0, zone, effect, a, b, c, speed, 0xFF]).map(drop)
}

/// From 1 s for a round (0: the fastest) to 20 s (255).
fn speed(period_ms: u16) -> u8 {
    (u32::from(period_ms.clamp(1000, 20_000) - 1000) * 255 / 19_000) as u8
}

pub(super) fn light<T: Transport>(board: &mut Board<T>, zones: &[Zone], light: &Light) -> Result<(), Error> {
    let black = Rgb::new(0, 0, 0);
    let (effect, colour, speed) = match light {
        Light::Colours { everywhere, .. } => (STILL, *everywhere, 0xE0),
        Light::Breathing {
            colour,
            period_ms,
            brightness,
        } => {
            let [r, g, b] = colour
                .to_bytes()
                .map(|part| (u16::from(part) * u16::from(*brightness) / 100) as u8);
            (BREATHING, Rgb::new(r, g, b), speed(*period_ms))
        }
        Light::Cycle { period_ms, .. } => (CYCLE, black, speed(*period_ms)),
        Light::Wave { period_ms, .. } => (RAINBOW, black, speed(*period_ms)),
        _ => (OFF, black, 0xE0),
    };
    let [r, g, b] = as_on_a_screen(colour).to_bytes();
    for zone in zones {
        let [first, second] = if zone.swapped { [r, g] } else { [g, r] };
        show(board, zone.number, [effect, first, second, b, speed])?;
    }
    Ok(())
}

pub(super) fn give_back<T: Transport>(board: &mut Board<T>, zones: &[Zone]) -> Result<(), Error> {
    zones.iter().try_for_each(|zone| show(board, zone.number, zone.own))
}
