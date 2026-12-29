//! NZXT Kraken coolers. The pump and the fans follow the liquid's temperature by themselves,
//! also once Rigsapp is gone: 40 speeds, from 20 to 59 °C, given at once (X3, Z and later), or
//! 36 points one by one (X2 generation: X42, X52, X62, X72).
//!
//! Lights: they play an effect of their own, one per channel (logo, ring, what is plugged in).

use super::lights::{Effect, Played, grb};
use super::{Channel, Cooler, Curve, Error, Family, Program, Reading, be, floor, le};
use crate::color::Rgb;
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

pub(super) const PUMP: u8 = 0;
const FAN: u8 = 1;

const SETTINGS: u8 = 0x70;
const CURVE: u8 = 0x72;
const ASK_STATUS: u8 = 0x74;
const STATUS: u8 = 0x75;
/// Kraken X2.
const X2_STATUS: u8 = 0x04;
const X2_SPEED: [u8; 2] = [0x02, 0x4D];
const X2_BASE: [u8; 2] = [0xC0, 0x80];
/// Since its third firmware, it keeps a curve.
const X2_CURVES_SINCE: u8 = 3;

pub(super) const EFFECT: [u8; 2] = [0x2A, 0x04];
/// Each light its own colour, then shows them.
const COLOURS: [u8; 2] = [0x26, 0x04];
const SHOW: [u8; 2] = [0x26, 0x06];
const X2_LIGHT: [u8; 2] = [0x02, 0x4C];
/// In an effect's packet: direction, how many colours, something of each effect, how many
/// lights, and always 3.
const FOOTER: usize = 0x37;
/// Lights of the Plus 2024, and of what is plugged in a Control Hub.
const RING: u8 = 24;

fn allowed(report: &[u8]) -> bool {
    match report {
        [SETTINGS, 0x02, 0x01, 0xB8, 0x03] | [SETTINGS, 0x01] | [ASK_STATUS, 0x01] => true,
        [CURVE, channel @ 1..=2, _, _, speeds @ ..] => {
            let least = floor(*channel == 1);
            speeds.len() == 40 && speeds.iter().all(|speed| (least..=100).contains(speed)) && speeds[39] == 100
        }
        [0x26 | 0x2A, ..] => allowed_light(report),
        [0x02, 0x4C, 0 | 0x10, 0..=2 | 6, _, colours @ ..] => colours.len() == 27,
        [0x02, 0x4D, 0x40 | 0xC0..=0xE3, _, speed] => (super::PUMP_FLOOR..=100).contains(speed),
        [0x02, 0x4D, 0x00 | 0x80..=0xA3, _, speed] => (super::FAN_FLOOR..=100).contains(speed),
        _ => false,
    }
}

/// Effects and colours, one channel (a bit) at a time: nothing that keeps them.
pub(super) fn allowed_light(report: &[u8]) -> bool {
    let one = |channel: u8| channel.count_ones() == 1 && channel <= 0x10;
    match report {
        [0x2A, 0x04, channel, same, 0..=2 | 7, rest @ ..] => channel == same && one(*channel) && rest.len() == 59,
        [0x26, 0x04, channel, 0, colours @ ..] => one(*channel) && colours.len() == 3 * usize::from(RING),
        [0x26, 0x06, channel, 0, 1, 0, 0, RING, 0, 0, 0x80, 0, 0x32, 0, 0, 1] => one(*channel),
        _ => false,
    }
}

pub(super) fn start<T: Transport>(cooler: &mut Cooler<T>) -> Result<(), Error> {
    // Its status, twice a second.
    cooler.send(&[SETTINGS, 0x02, 0x01, 0xB8, 0x03], allowed)?;
    cooler.send(&[SETTINGS, 0x01], allowed)
}

pub(super) fn read<T: Transport>(cooler: &mut Cooler<T>) -> Result<Reading, Error> {
    if cooler.model.family == Family::KrakenX2 {
        let status = x2_status(cooler)?;
        return Ok(Reading {
            liquid_c: Some(f32::from(status[1]) + f32::from(status[2]) / 10.0),
            probes: Vec::new(),
            channels: vec![channel(PUMP, be(&status, 5), None), channel(FAN, be(&status, 3), None)],
        });
    }
    if cooler.model.family != Family::KrakenX3 {
        cooler.send(&[ASK_STATUS, 0x01], allowed)?;
    }
    let status = cooler.receive(|report| report.len() >= 26 && report[0] == STATUS)?;
    if status[15..17] == [0xFF, 0xFF] {
        return Err(Error::Unexpected("the cooler's own thermometer has failed"));
    }
    let mut channels = vec![channel(PUMP, le(&status, 17), Some(status[19]))];
    if cooler.model.fans > 0 {
        channels.push(channel(FAN, le(&status, 23), Some(status[25])));
    }
    Ok(Reading {
        liquid_c: Some(f32::from(status[15]) + f32::from(status[16]) / 10.0),
        probes: Vec::new(),
        channels,
    })
}

fn x2_status<T: Transport>(cooler: &mut Cooler<T>) -> Result<Vec<u8>, Error> {
    cooler.receive(|report| report.len() >= 15 && report[0] == X2_STATUS)
}

fn channel(id: u8, rpm: Option<u16>, speed: Option<u8>) -> Channel {
    Channel {
        id,
        pump: id == PUMP,
        name: None,
        rpm,
        speed: speed.filter(|speed| *speed <= 100),
    }
}

pub(super) fn set<T: Transport>(cooler: &mut Cooler<T>, programs: &[(u8, Program)]) -> Result<(), Error> {
    for (id, program) in programs {
        let pump = *id == PUMP;
        if *id > FAN || (!pump && cooler.model.fans == 0) {
            continue;
        }
        if cooler.model.family == Family::KrakenX2 {
            set_x2(cooler, pump, program)?;
            continue;
        }
        let mut report = vec![CURVE];
        report.extend_from_slice(match (cooler.model.family, pump) {
            (Family::Kraken2023, true) => &[1, 1, 0],
            (Family::Kraken2023, false) => &[2, 1, 1],
            (_, true) => &[1, 0, 0],
            (_, false) => &[2, 0, 0],
        });
        let curve = program.curve();
        report.extend((20..=Curve::FULL_SPEED_AT).map(|temperature| curve.liquid(temperature, floor(pump))));
        cooler.send(&report, allowed)?;
    }
    Ok(())
}

/// Channel and how many lights it has.
fn channels(cooler: u16) -> &'static [(u8, u8)] {
    match cooler {
        0x3008 => &[(1, 40)],
        0x3012 => &[(1, 8), (2, 8)],
        0x3014 => &[(1, RING)],
        _ => &[(1, 40), (2, 8), (4, 1)],
    }
}

pub(super) fn light<T: Transport>(cooler: &mut Cooler<T>, light: &Light) -> Result<(), Error> {
    let played = Played::of(light);
    if cooler.model.family == Family::KrakenX2 {
        return light_x2(cooler, &played);
    }
    for &(channel, lights) in channels(cooler.model.product_id) {
        match played.effect {
            Effect::Still(colour) if cooler.model.product_id == 0x3014 && takes_still(cooler) => {
                for report in still(channel, colour) {
                    cooler.send(&report, allowed)?;
                }
            }
            _ => cooler.send(&effect(channel, lights, &played), allowed)?,
        }
    }
    Ok(())
}

/// How long a step of an effect lasts, from the slowest to the fastest.
pub(super) fn step(effect: Effect, speed: u8) -> [u8; 2] {
    let steps: [u16; 5] = match effect {
        Effect::Still(_) => [0x32; 5],
        Effect::Breathing(_) => [0x28, 0x1E, 0x14, 0x0A, 0x04],
        Effect::Cycle => [0x50, 0x3C, 0x28, 0x14, 0x0A],
        Effect::Wave => [0x15E, 0x12C, 0xFA, 0x96, 0x50],
    };
    steps[usize::from(speed.min(4))].to_le_bytes()
}

fn effect(channel: u8, lights: u8, played: &Played) -> [u8; 64] {
    let (mode, related) = match played.effect {
        Effect::Still(_) => (0, 0),
        Effect::Cycle => (1, 8),
        Effect::Wave => (2, 0),
        Effect::Breathing(_) => (7, 8),
    };
    let mut report = [0; 64];
    report[..2].copy_from_slice(&EFFECT);
    report[2..5].copy_from_slice(&[channel, channel, mode]);
    report[5..7].copy_from_slice(&step(played.effect, played.speed));
    let colours = played.colours();
    for (place, colour) in colours.iter().enumerate() {
        report[7 + 3 * place..10 + 3 * place].copy_from_slice(&grb(*colour));
    }
    report[FOOTER..FOOTER + 5].copy_from_slice(&[0, colours.len() as u8, related, lights, 3]);
    report
}

/// Whether the packet of [`still`] fits in its reports: the documentation shows one longer than
/// those of most of the brand's devices.
pub(super) fn takes_still<T: Transport>(cooler: &Cooler<T>) -> bool {
    let needed = COLOURS.len() + 2 + 3 * usize::from(RING);
    cooler.io.output_len(COLOURS[0]).is_none_or(|length| length >= needed)
}

/// The colour of each light, then the order to show them.
pub(super) fn still(channel: u8, colour: Rgb) -> [Vec<u8>; 2] {
    let mut colours = COLOURS.to_vec();
    colours.extend_from_slice(&[channel, 0]);
    colours.extend(std::iter::repeat_n(grb(colour), RING.into()).flatten());
    let mut show = SHOW.to_vec();
    show.extend_from_slice(&[channel, 0, 1, 0, 0, RING, 0, 0, 0x80, 0, 0x32, 0, 0, 1]);
    [colours, show]
}

/// One packet per colour, on the logo and the ring.
fn light_x2<T: Transport>(cooler: &mut Cooler<T>, played: &Played) -> Result<(), Error> {
    let mode = match played.effect {
        Effect::Still(_) => 0,
        Effect::Cycle => 1,
        Effect::Wave => 2,
        Effect::Breathing(_) => 6,
    };
    let mut colours = played.colours();
    if colours.is_empty() {
        colours.push(Rgb::new(0, 0, 0));
    }
    for (number, colour) in colours.iter().enumerate() {
        let mut report = X2_LIGHT.to_vec();
        report.extend_from_slice(&[0, mode, played.speed | (number as u8) << 5]);
        // The logo's, then the eight of the ring.
        report.extend(grb(*colour));
        report.extend(std::iter::repeat_n(colour.to_bytes(), 8).flatten());
        cooler.send(&report, allowed)?;
    }
    Ok(())
}

fn set_x2<T: Transport>(cooler: &mut Cooler<T>, pump: bool, program: &Program) -> Result<(), Error> {
    let base = X2_BASE[usize::from(!pump)];
    let curves = x2_status(cooler)?[11] >= X2_CURVES_SINCE;
    let command = |channel: u8, temperature: u8, speed: u8| [X2_SPEED[0], X2_SPEED[1], channel, temperature, speed];
    if !curves {
        return cooler.send(&command(base & 0x70, 0, program.speed(pump)), allowed);
    }
    let curve = program.curve();
    let temperatures = (20..50).chain((50..60).step_by(2)).chain([60]);
    for (point, temperature) in temperatures.enumerate() {
        let report = command(base + point as u8, temperature, curve.liquid(temperature, floor(pump)));
        cooler.send(&report, allowed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_else_is_ever_sent() {
        assert!(!allowed(&[0x36, 0x03]));
        assert!(!allowed(&[0x72, 1, 0, 0, 30]));
        let mut curve = vec![0x72, 1, 0, 0];
        curve.extend([60; 40]);
        assert!(!allowed(&curve), "a curve ends at full speed");
        curve[43] = 100;
        assert!(allowed(&curve));
        curve[4] = 30;
        assert!(!allowed(&curve), "a pump never this slow");
        assert!(!allowed(&[0x02, 0x4C, 0, 0, 0]));
        assert!(!allowed(&[0x26, 0x05, 1, 0]));
        assert!(!allowed(&[0x02, 0x4D, 0x80, 20, 5]));
    }
}
