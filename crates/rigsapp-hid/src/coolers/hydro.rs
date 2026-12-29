//! Corsair Hydro Platinum, Pro XT and Elite RGB: 64-byte packets with a CRC-8 (polynomial 7),
//! `3F, sequence and feature, command, data…, CRC`. The whole cooling is given at once: two
//! fans with feature 0, the third one with feature 3, and the pump's speed among three. Each
//! fan follows seven points of the liquid's temperature by itself, also once Rigsapp is gone.
//!
//! Lights: features 1 to 3 say how the pictures are laid out, 4 to 6 are the colours, twenty
//! lights each. The pump's sixteen come first, then the fans'.

use std::thread::sleep;
use std::time::Duration;

use super::lights::picture;
use super::{Channel, Cooler, Curve, Error, FAN_FLOOR, Program, Reading, balanced, le};
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

pub(super) const PUMP: u8 = 0;
const COOLING: u8 = 0b000;
const THIRD_FAN: u8 = 0b011;
const STATUS: u8 = 0xFF;
const SET_COOLING: u8 = 0x14;

/// Where the data starts in a report (report ID 0 first).
const DATA: usize = 4;
const PREFIX: [u8; 8] = [0x00, 0xFF, 0x05, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
/// In the data: each fan's mode (0: its curve), then its curve.
const FAN_MODE: [usize; 2] = [8, 14];
const FAN_CURVE: [usize; 2] = [27, 41];
const PUMP_MODE: usize = 20;
const CURVE_LENGTH: usize = 26;
const POINTS: usize = 7;

/// The first of the three features that lay the pictures out, and of those with colours.
const LAYOUT: u8 = 0b001;
const COLOURS: u8 = 0b100;
/// Lights in one packet.
const LIGHTS: usize = 20;
const PUMP_LIGHTS: usize = 16;

/// What the features of [`LAYOUT`] hold for a program that draws every light: what each does,
/// then the lights in their order.
fn layout(part: u8) -> [u8; 61] {
    let mut layout = [0xFF; 61];
    if part == 0 {
        layout[..2].copy_from_slice(&[1, 1]);
        layout[15..19].fill(0x7F);
        for place in (20..=45).step_by(5) {
            layout[place] = 0;
        }
    } else {
        let first = (part - 1) * 40;
        for (place, light) in (first..first + 40).enumerate() {
            layout[place] = light;
        }
    }
    layout
}

/// The lights of the pump and of each fan. Only the Platinum came with lit fans; those of the
/// others are plugged elsewhere.
fn groups(product_id: u16) -> &'static [usize] {
    match product_id {
        0x0C17 | 0x0C18 => &[PUMP_LIGHTS, 4, 4],
        0x0C19 => &[PUMP_LIGHTS, 16, 16],
        _ => &[PUMP_LIGHTS],
    }
}

fn crc(payload: &[u8]) -> u8 {
    payload.iter().fold(0, |crc, &byte| {
        (0..8).fold(
            crc ^ byte,
            |crc, _| {
                if crc & 0x80 == 0 { crc << 1 } else { (crc << 1) ^ 7 }
            },
        )
    })
}

pub(super) fn allowed(report: &[u8]) -> bool {
    report.len() == 65
        && report[..2] == [0, 0x3F]
        && crc(&report[2..]) == 0
        && match (report[2] & 7, report[3]) {
            (COOLING, STATUS) => report[4..64].iter().all(|&byte| byte == 0),
            (COOLING | THIRD_FAN, SET_COOLING) => report[DATA..DATA + 8] == PREFIX,
            (feature @ LAYOUT..=THIRD_FAN, _) => report[3..64] == layout(feature - LAYOUT),
            (COLOURS..=0b110, _) => report[3 + 3 * LIGHTS] == 0,
            _ => false,
        }
}

fn exchange<T: Transport>(cooler: &mut Cooler<T>, feature: u8, command: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
    transfer(cooler, feature, &[&[command], data].concat())
}

fn transfer<T: Transport>(cooler: &mut Cooler<T>, feature: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
    cooler.sequence = cooler.sequence % 31 + 1;
    let mut report = [0; 65];
    report[1] = 0x3F;
    report[2] = cooler.sequence << 3 | feature;
    report[3..3 + data.len()].copy_from_slice(data);
    report[64] = crc(&report[2..64]);
    cooler.send(&report, allowed)?;
    cooler.receive(|answer| answer.len() == 64 && crc(&answer[1..]) == 0 && answer.iter().any(|&byte| byte != 0))
}

pub(super) fn read<T: Transport>(cooler: &mut Cooler<T>) -> Result<Reading, Error> {
    let answer = exchange(cooler, COOLING, STATUS, &[])?;
    let channel = |id: u8, base: usize| Channel {
        id,
        pump: id == PUMP,
        name: None,
        rpm: le(&answer, base + 1),
        speed: Some(((u16::from(answer[base]) * 100 + 127) / 255) as u8),
    };
    let fans = [(1, 14), (2, 21), (3, 42)];
    let mut channels = vec![channel(PUMP, 28)];
    channels.extend(
        fans.iter()
            .take(cooler.model.fans.into())
            .map(|&(id, base)| channel(id, base)),
    );
    Ok(Reading {
        liquid_c: Some(f32::from(answer[8]) + f32::from(answer[7]) / 255.0),
        probes: Vec::new(),
        channels,
    })
}

/// Everything at once: a fan nobody set gets a balanced curve.
pub(super) fn set<T: Transport>(cooler: &mut Cooler<T>) -> Result<(), Error> {
    let of = |id: u8| {
        let asked = cooler.asked.iter().find(|(asked, _)| *asked == id);
        asked.map_or_else(|| balanced(id == PUMP), |(_, program)| program.clone())
    };
    let pump = match of(PUMP) {
        Program::Speed(speed) => pump_mode(speed),
        Program::Liquid(_) => 1,
    };
    let two = data([Some(of(1).curve()), Some(of(2).curve())], pump);
    let third = (cooler.model.fans > 2).then(|| data([Some(of(3).curve()), None], 0xFF));
    if let Some(third) = third {
        exchange(cooler, THIRD_FAN, SET_COOLING, &third)?;
    }
    exchange(cooler, COOLING, SET_COOLING, &two)?;
    Ok(())
}

/// Too fast, the cooler hangs.
const APART: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 5 });

pub(super) fn light<T: Transport>(cooler: &mut Cooler<T>, light: &Light, ms: u64) -> Result<(), Error> {
    if !cooler.lit {
        for part in 0..3 {
            transfer(cooler, LAYOUT + part, &layout(part))?;
            sleep(APART);
        }
        cooler.lit = true;
    }
    let colours = picture(groups(cooler.model.product_id), light, ms);
    for (part, colours) in colours.chunks(LIGHTS).enumerate() {
        // Blue first.
        let data: Vec<u8> = colours
            .iter()
            .flat_map(|colour| colour.to_bytes().into_iter().rev())
            .collect();
        transfer(cooler, COLOURS + part as u8, &data)?;
        sleep(APART);
    }
    Ok(())
}

/// Quiet, balanced, extreme.
fn pump_mode(speed: u8) -> u8 {
    match speed {
        ..=60 => 0,
        61..=85 => 1,
        _ => 2,
    }
}

fn data(fans: [Option<Curve>; 2], pump: u8) -> [u8; 60] {
    let mut data = [0; 60];
    data[..8].copy_from_slice(&PREFIX);
    data[PUMP_MODE] = pump;
    data[CURVE_LENGTH] = POINTS as u8;
    for (fan, curve) in fans.iter().enumerate() {
        let Some(curve) = curve else { continue };
        data[FAN_MODE[fan]] = 0;
        // Seven temperatures cover what a liquid ever reaches, the last at full speed.
        for (point, temperature) in [20, 28, 35, 41, 47, 53, Curve::FULL_SPEED_AT].into_iter().enumerate() {
            let speed = u16::from(curve.liquid(temperature, FAN_FLOOR));
            data[FAN_CURVE[fan] + 2 * point] = temperature;
            data[FAN_CURVE[fan] + 2 * point + 1] = ((speed * 255 + 50) / 100) as u8;
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_the_documented_one() {
        assert_eq!(crc(b"123456789"), 0xF4);
    }

    #[test]
    fn a_flat_curve_still_ends_at_full_speed() {
        let data = data([Some(Curve::flat(30)), None], 0);
        assert_eq!(data[27..41], [20, 77, 28, 77, 35, 77, 41, 77, 47, 77, 53, 77, 59, 255]);
        assert_eq!(data[41..55], [0; 14]);
    }
}
