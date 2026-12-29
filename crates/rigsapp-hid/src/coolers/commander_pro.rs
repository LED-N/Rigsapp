//! Corsair Commander Pro: `command, data…` in 64 bytes, answered in 16 (`status, data…`).
//!
//! Lights: two channels of up to 204, whose number it does not tell. It takes back its own
//! 20 s after the last command.

use super::lights::picture;
use super::{Channel, Cooler, Error, Program, Reading, be, zeros};
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

const PROBES: u8 = 0x10;
const TEMPERATURE: u8 = 0x11;
const FANS: u8 = 0x20;
const RPM: u8 = 0x21;
const SET_SPEED: u8 = 0x23;
/// Colours of some lights: channel, first one, how many, which of red, green and blue.
const COLOURS: u8 = 0x32;
/// Shows them.
const SHOW: u8 = 0x33;
/// Who lights a channel.
const LIT_BY: u8 = 0x38;
const ITSELF: u8 = 1;
const PROGRAM: u8 = 2;

const CHANNELS: u8 = 2;
/// Six fans of the brand have fewer. Those beyond keep what they show.
const LIGHTS: usize = 150;
const AT_ONCE: usize = 50;
/// Lights the rainbow goes round.
const RING: usize = 30;

pub(super) fn allowed(report: &[u8]) -> bool {
    match report {
        [0, PROBES | FANS, rest @ ..] => zeros(rest),
        [0, TEMPERATURE, 0..=3, rest @ ..] | [0, RPM, 0..=5, rest @ ..] => zeros(rest),
        [0, SET_SPEED, 0..=5, super::FAN_FLOOR..=100, rest @ ..] => zeros(rest),
        [0, LIT_BY, 0..CHANNELS, ITSELF | PROGRAM, rest @ ..] | [0, SHOW, 0xFF, rest @ ..] => zeros(rest),
        [0, COLOURS, 0..CHANNELS, first, count, 0..=2, rest @ ..] => {
            let count = usize::from(*count);
            count <= AT_ONCE && usize::from(*first) + count <= LIGHTS && zeros(&rest[count..])
        }
        _ => false,
    }
}

fn exchange<T: Transport>(cooler: &mut Cooler<T>, command: &[u8]) -> Result<Vec<u8>, Error> {
    let mut report = vec![0; 65];
    report[1..=command.len()].copy_from_slice(command);
    cooler.send(&report, allowed)?;
    let answer = cooler.receive(|answer| answer.len() >= 7)?;
    if answer[0] != 0 {
        return Err(Error::Unexpected("the hub refused a command"));
    }
    Ok(answer)
}

pub(super) fn start<T: Transport>(cooler: &mut Cooler<T>) -> Result<(), Error> {
    let fans = exchange(cooler, &[FANS])?;
    // 1: by voltage (three pins), 2: by PWM (four pins).
    cooler.plugged = (0..6)
        .filter(|&fan| matches!(fans[usize::from(fan) + 1], 1 | 2))
        .collect();
    Ok(())
}

pub(super) fn read<T: Transport>(cooler: &mut Cooler<T>) -> Result<Reading, Error> {
    let connected = exchange(cooler, &[PROBES])?;
    let mut reading = Reading::default();
    for probe in (0..4u8).filter(|&probe| connected[usize::from(probe) + 1] == 1) {
        let answer = exchange(cooler, &[TEMPERATURE, probe])?;
        let hundredths = be(&answer, 1).ok_or(Error::Unexpected("a short temperature"))?;
        reading.probes.push((probe, f32::from(hundredths) / 100.0));
    }
    for fan in cooler.plugged.clone() {
        let answer = exchange(cooler, &[RPM, fan])?;
        reading.channels.push(Channel {
            id: fan,
            pump: false,
            name: None,
            rpm: be(&answer, 1),
            speed: None,
        });
    }
    Ok(reading)
}

pub(super) fn set<T: Transport>(cooler: &mut Cooler<T>, programs: &[(u8, Program)]) -> Result<(), Error> {
    for (fan, program) in programs {
        if cooler.plugged.contains(fan) {
            exchange(cooler, &[SET_SPEED, *fan, program.speed(false)])?;
        }
    }
    Ok(())
}

pub(super) fn light<T: Transport>(cooler: &mut Cooler<T>, light: &Light, ms: u64) -> Result<(), Error> {
    if !cooler.lit {
        for channel in 0..CHANNELS {
            exchange(cooler, &[LIT_BY, channel, PROGRAM])?;
        }
        cooler.lit = true;
    }
    let colours = picture(&[RING; LIGHTS / RING], light, ms);
    for channel in 0..CHANNELS {
        for (part, colours) in colours.chunks(AT_ONCE).enumerate() {
            for which in 0..3u8 {
                let first = (part * AT_ONCE) as u8;
                let mut command = vec![COLOURS, channel, first, colours.len() as u8, which];
                command.extend(colours.iter().map(|colour| colour.to_bytes()[usize::from(which)]));
                exchange(cooler, &command)?;
            }
        }
    }
    exchange(cooler, &[SHOW, 0xFF]).map(drop)
}

pub(super) fn own_light<T: Transport>(cooler: &mut Cooler<T>) -> Result<(), Error> {
    if std::mem::take(&mut cooler.lit) {
        for channel in 0..CHANNELS {
            exchange(cooler, &[LIT_BY, channel, ITSELF])?;
        }
    }
    Ok(())
}
