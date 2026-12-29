//! NZXT's fan hubs: Smart Device V1 and Grid+ V3 (one fan per report), then Smart Device V2,
//! RGB & Fan Controller, Control Hub and the H1 V2 case. They hold the last speed they were
//! given, and have no behaviour of their own.
//!
//! Lights: they play an effect of their own on each channel.

use super::lights::{Effect, Played, grb};
use super::{Channel, Cooler, Error, Family, Program, Reading, be, kraken, le};
use crate::color::Rgb;
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

/// The pump of the H1 V2, which only its own firmware drives: shown, never set.
const H1_PUMP: u8 = 0x40;
/// Lights of a Smart Device V1.
const LIGHTS: usize = 40;
/// How many bytes of them its first packet holds.
const FIRST: usize = 57;

fn allowed(report: &[u8]) -> bool {
    match report {
        [0x01, 0x5C | 0x5D] | [0x60, 0x02, 0x01, 0xE8, 0x03, 0x01, 0xE8, 0x03] | [0x60, 0x03] | [0x66, 0x01] => true,
        [0x02, 0x4B, 0..=2 | 7, 0, _, colours @ ..] => colours.len() == FIRST,
        [0x03, colours @ ..] => colours.len() == 3 * LIGHTS - FIRST,
        [
            0x28,
            0x03,
            channel,
            0,
            0..=2 | 7,
            0..=4,
            0,
            0,
            count @ 0..=8,
            0,
            colours @ ..,
        ] => channel.count_ones() == 1 && *channel <= 0x20 && colours.len() == 3 * usize::from(*count),
        [0x26 | 0x2A, ..] => kraken::allowed_light(report),
        [0x02, 0x4D, 0..=5, 0, super::FAN_FLOOR..=100] => true,
        [0x62, 0x01, mask, speeds @ ..] => {
            // One fan at a time, and nothing said of the others.
            speeds.len() == 5
                && mask.count_ones() == 1
                && speeds.iter().enumerate().all(|(fan, speed)| {
                    if mask >> fan == 1 {
                        (super::FAN_FLOOR..=100).contains(speed)
                    } else {
                        *speed == 0
                    }
                })
        }
        _ => false,
    }
}

pub(super) fn start<T: Transport>(cooler: &mut Cooler<T>) -> Result<(), Error> {
    if cooler.model.family == Family::NzxtOld {
        cooler.send(&[0x01, 0x5C], allowed)?;
        return cooler.send(&[0x01, 0x5D], allowed);
    }
    // Its status, twice a second.
    cooler.send(&[0x60, 0x02, 0x01, 0xE8, 0x03, 0x01, 0xE8, 0x03], allowed)?;
    let detect: &[u8] = if cooler.model.family == Family::NzxtHub {
        &[0x66, 0x01]
    } else {
        &[0x60, 0x03]
    };
    cooler.send(detect, allowed)
}

pub(super) fn read<T: Transport>(cooler: &mut Cooler<T>) -> Result<Reading, Error> {
    let mut channels: Vec<Channel> = Vec::new();
    let fan = |id: u8, rpm: Option<u16>, speed: Option<u8>| Channel {
        id,
        pump: false,
        name: None,
        rpm,
        speed: speed.filter(|speed| *speed <= 100),
    };
    match cooler.model.family {
        Family::NzxtOld => {
            // Each fan in turn. Some may come twice before the last one does.
            let mut seen = 0u8;
            for _ in 0..usize::from(cooler.model.fans) * 2 {
                let report = cooler.receive(|report| report.len() >= 16 && report[0] == 0x04)?;
                let id = report[15] >> 4;
                if id >= cooler.model.fans || seen >> id & 1 == 1 {
                    continue;
                }
                seen |= 1 << id;
                if report[15] & 3 != 0 {
                    channels.push(fan(id, be(&report, 3), None));
                }
                if seen.count_ones() == u32::from(cooler.model.fans) {
                    break;
                }
            }
            channels.sort_by_key(|channel| channel.id);
        }
        Family::NzxtH1 => {
            let status = cooler.receive(|report| report.len() >= 31 && report[..2] == [0x75, 0x02])?;
            channels.push(Channel {
                pump: true,
                ..fan(H1_PUMP, le(&status, 17), None)
            });
            for id in 0..2u8 {
                let at = usize::from(id) * 5;
                if status[21 + usize::from(id)] != 0 {
                    channels.push(fan(id, le(&status, 23 + at), Some(status[25 + at])));
                }
            }
        }
        _ => {
            let status = cooler.receive(|report| report.len() >= 46 && report[..2] == [0x67, 0x02])?;
            for id in 0..cooler.model.fans {
                let index = usize::from(id);
                if status[16 + index] != 0 {
                    channels.push(fan(id, le(&status, 24 + 2 * index), Some(status[40 + index])));
                }
            }
        }
    }
    Ok(Reading {
        liquid_c: None,
        probes: Vec::new(),
        channels,
    })
}

pub(super) fn set<T: Transport>(cooler: &mut Cooler<T>, programs: &[(u8, Program)]) -> Result<(), Error> {
    for (id, program) in programs {
        if *id >= cooler.model.fans {
            continue;
        }
        let speed = program.speed(false);
        if cooler.model.family == Family::NzxtOld {
            cooler.send(&[0x02, 0x4D, *id, 0, speed], allowed)?;
        } else {
            let mut report = [0x62, 0x01, 1 << id, 0, 0, 0, 0, 0];
            report[3 + usize::from(*id)] = speed;
            cooler.send(&report, allowed)?;
        }
    }
    Ok(())
}

pub(super) fn light<T: Transport>(cooler: &mut Cooler<T>, light: &Light) -> Result<(), Error> {
    let played = Played::of(light);
    match cooler.model.family {
        Family::NzxtOld => light_old(cooler, &played),
        Family::NzxtHub => (0..5).try_for_each(|channel| light_hub(cooler, 1 << channel, &played)),
        _ => {
            let channels = if cooler.model.product_id == 0x2020 { 6 } else { 2 };
            (0..channels).try_for_each(|channel| {
                let colours = played.colours();
                let count = colours.len() as u8;
                let mut report = vec![0x28, 0x03, 1 << channel, 0];
                report.extend_from_slice(&[mode(played.effect), played.speed, 0, 0, count, 0]);
                report.extend(colours.into_iter().flat_map(grb));
                cooler.send(&report, allowed)
            })
        }
    }
}

fn mode(effect: Effect) -> u8 {
    match effect {
        Effect::Still(_) => 0,
        Effect::Cycle => 1,
        Effect::Wave => 2,
        Effect::Breathing(_) => 7,
    }
}

/// Two packets per colour, for every light.
fn light_old<T: Transport>(cooler: &mut Cooler<T>, played: &Played) -> Result<(), Error> {
    let mut colours = played.colours();
    if colours.is_empty() {
        colours.push(Rgb::new(0, 0, 0));
    }
    for (number, colour) in colours.into_iter().enumerate() {
        let lights = grb(colour).repeat(LIGHTS);
        let first = [
            &[0x02, 0x4B, mode(played.effect), 0, played.speed | (number as u8) << 5][..],
            &lights[..FIRST],
        ];
        cooler.send(&first.concat(), allowed)?;
        cooler.send(&[&[0x03], &lights[FIRST..]].concat(), allowed)?;
    }
    Ok(())
}

/// The Control Hub: as the last Krakens, with other footers.
fn light_hub<T: Transport>(cooler: &mut Cooler<T>, channel: u8, played: &Played) -> Result<(), Error> {
    let (mode, footer, colours): (u8, [u8; 5], _) = match played.effect {
        Effect::Still(colour) if kraken::takes_still(cooler) => {
            for report in kraken::still(channel, colour) {
                cooler.send(&report, allowed)?;
            }
            return Ok(());
        }
        // From a colour to the same.
        Effect::Still(colour) => (1, [2, 8, 0x18, 3, 0], vec![colour; 2]),
        // Its own breathing is not documented: a fade to black and back is one.
        Effect::Breathing(colour) => (1, [2, 8, 0x18, 3, 0], vec![colour, Rgb::new(0, 0, 0)]),
        Effect::Cycle => (1, [6, 8, 0x18, 3, 0], played.colours()),
        Effect::Wave => (2, [0, 0, 0, 0x12, 3], Vec::new()),
    };
    let step = match played.effect {
        Effect::Wave => kraken::step(Effect::Wave, played.speed),
        _ => kraken::step(Effect::Cycle, played.speed),
    };
    let mut report = [0; 64];
    report[..2].copy_from_slice(&kraken::EFFECT);
    report[2..5].copy_from_slice(&[channel, channel, mode]);
    report[5..7].copy_from_slice(&step);
    for (place, colour) in colours.into_iter().enumerate() {
        report[7 + 3 * place..10 + 3 * place].copy_from_slice(&grb(colour));
    }
    report[56..61].copy_from_slice(&footer);
    cooler.send(&report, allowed)
}
