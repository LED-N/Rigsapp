//! Corsair Commander Core, Core XT and iCUE LINK System Hub: memories with a number
//! ("endpoints"), opened, read or written, then closed.
//!
//! The hub plays its own profile ("hardware mode") until a program drives it ("software mode"),
//! which must then say everything itself: the speeds of every fan, and the lights. So Rigsapp
//! only lights a hub whose fans it drives. Its stored profile is never written.

use super::lights::picture;
use super::{Channel, Cooler, Error, Family, Program, Reading, le, zeros};
use crate::color::Rgb;
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

const MODE: [u8; 3] = [0x01, 0x03, 0x00];
const HARDWARE: u8 = 0x01;
const SOFTWARE: u8 = 0x02;
const OPEN: [u8; 2] = [0x0D, 0x01];
const CLOSE: [u8; 3] = [0x05, 0x01, 0x01];
const READ: [u8; 2] = [0x08, 0x01];
const WRITE: [u8; 2] = [0x06, 0x01];
/// The colours have a channel of their own, left open.
const OPEN_COLOURS: [u8; 2] = [0x0D, 0x00];
const WRITE_COLOURS: [u8; 2] = [0x06, 0x00];
const MORE_COLOURS: [u8; 2] = [0x07, 0x00];

/// Endpoints.
const SPEEDS: u8 = 0x17;
const SET_SPEEDS: u8 = 0x18;
const FANS: u8 = 0x1A;
const LIGHTS: u8 = 0x20;
const TEMPERATURES: u8 = 0x21;
const COLOURS: u8 = 0x22;
const LINK_DEVICES: u8 = 0x36;
/// What [`SET_SPEEDS`] holds.
const SPEEDS_TYPE: [u8; 2] = [0x07, 0x00];
/// The same for [`COLOURS`].
const COLOURS_TYPE: [u8; 2] = [0x12, 0x00];

/// Where a command starts in a report, and an answer's count.
fn layout(family: Family) -> (usize, usize) {
    if family == Family::Link { (3, 6) } else { (2, 5) }
}

fn length(family: Family) -> usize {
    match family {
        Family::Link => 513,
        Family::CommanderXt => 385,
        _ => 65,
    }
}

fn allowed(report: &[u8]) -> bool {
    let command = match report {
        [0, 0x08, rest @ ..] if report.len() < 513 => rest,
        [0, 0x00, 0x01, rest @ ..] if report.len() == 513 => rest,
        _ => return false,
    };
    match command {
        [0x01, 0x03, 0x00, HARDWARE | SOFTWARE, rest @ ..]
        | [
            0x0D | 0x08,
            0x01,
            SPEEDS | SET_SPEEDS | FANS | LIGHTS | TEMPERATURES | LINK_DEVICES,
            rest @ ..,
        ]
        | [
            0x05,
            0x01,
            0x01,
            SPEEDS | SET_SPEEDS | FANS | LIGHTS | TEMPERATURES | COLOURS | LINK_DEVICES,
            rest @ ..,
        ]
        | [0x0D, 0x00, COLOURS, rest @ ..] => zeros(rest),
        [0x06, 0x00, _, _, 0, 0, 0x12, 0x00, ..] | [0x07, 0x00, ..] => true,
        [0x06, 0x01, low, high, 0, 0, 0x07, 0x00, count, rest @ ..] => {
            let speeds = usize::from(*count) * 4;
            usize::from(u16::from_le_bytes([*low, *high])) == speeds + 3
                && speeds <= rest.len()
                && zeros(&rest[speeds..])
                && rest[..speeds]
                    .chunks(4)
                    .all(|fan| fan[1] == 0 && (super::FAN_FLOOR..=100).contains(&fan[2]) && fan[3] == 0)
        }
        _ => false,
    }
}

fn transfer<T: Transport>(cooler: &mut Cooler<T>, command: &[u8], data: &[u8]) -> Result<Vec<u8>, Error> {
    let family = cooler.model.family;
    let (start, count) = layout(family);
    let mut report = vec![0; length(family)];
    if family == Family::Link {
        report[2] = 0x01;
    } else {
        report[1] = 0x08;
    }
    let middle = start + command.len();
    if middle + data.len() > report.len() {
        return Err(Error::Unexpected("too many fans"));
    }
    report[start..middle].copy_from_slice(command);
    report[middle..middle + data.len()].copy_from_slice(data);
    cooler.send(&report, allowed)?;
    // The Commander Core repeats the command; nothing says that the LINK hub does.
    let echo = (family != Family::Link).then_some(1);
    cooler.receive(|answer| answer.len() > count + 1 && echo.is_none_or(|echo| answer[echo] == command[0]))
}

fn read_endpoint<T: Transport>(cooler: &mut Cooler<T>, endpoint: u8) -> Result<Vec<u8>, Error> {
    transfer(cooler, &CLOSE, &[endpoint])?;
    transfer(cooler, &OPEN, &[endpoint])?;
    let mut answer = transfer(cooler, &READ, &[endpoint])?;
    if endpoint == LINK_DEVICES {
        // The list of a full chain takes a second report.
        let more = transfer(cooler, &READ, &[endpoint])?;
        answer.extend_from_slice(more.get(4..).unwrap_or_default());
    }
    transfer(cooler, &CLOSE, &[endpoint])?;
    let (_, count) = layout(cooler.model.family);
    Ok(answer.split_off(count))
}

fn drive<T: Transport>(cooler: &mut Cooler<T>, software: bool) -> Result<(), Error> {
    transfer(cooler, &MODE, &[if software { SOFTWARE } else { HARDWARE }])?;
    cooler.driven = software;
    // Its colours are asked for again with each change.
    cooler.lit = false;
    Ok(())
}

/// Number, whether it is a pump, and its name.
type Plugged = (u8, bool, Option<&'static str>);

/// What is plugged in.
fn devices<T: Transport>(cooler: &mut Cooler<T>) -> Result<Vec<Plugged>, Error> {
    if cooler.model.family != Family::Link {
        let fans = read_endpoint(cooler, FANS)?;
        let core = cooler.model.family == Family::CommanderCore;
        let count = usize::from(fans[0]).min(fans.len() - 1).min(7);
        // 7: it turns; 2: something is there that does not.
        return Ok((0..count)
            .filter(|&fan| matches!(fans[fan + 1], 0x07 | 0x02))
            .map(|fan| (fan as u8, core && fan == 0, None))
            .collect());
    }
    Ok(chain(cooler)?
        .into_iter()
        .filter_map(|(id, kind)| link_device(kind).map(|(pump, name)| (id, pump, Some(name))))
        .collect())
}

/// What is on a LINK hub's chain: number and type.
fn chain<T: Transport>(cooler: &mut Cooler<T>) -> Result<Vec<(u8, u8)>, Error> {
    let list = read_endpoint(cooler, LINK_DEVICES)?;
    let mut found = Vec::new();
    let mut at = 1;
    for id in 1..=list[0] {
        let Some(entry) = list.get(at..at + 8) else { break };
        at += 8 + usize::from(entry[7]);
        if entry[7] != 0 {
            found.push((id, entry[2]));
        }
    }
    Ok(found)
}

/// How many lights each of those has. Those not listed have none, or do not tell theirs.
fn link_lights(kind: u8) -> usize {
    match kind {
        1 => 34,
        2 => 18,
        3 | 15 => 8,
        7 | 17 => 20,
        9 => 24,
        10 | 12 | 25 => 22,
        13 => 16,
        _ => 0,
    }
}

/// Those with a speed. Unknown ones are left alone.
fn link_device(kind: u8) -> Option<(bool, &'static str)> {
    Some(match kind {
        1 => (false, "QX RGB"),
        2 => (false, "LX RGB"),
        3 => (false, "RX RGB MAX"),
        4 => (false, "RX MAX"),
        7 => (true, "H-series AIO"),
        10 => (false, "XG3 HYBRID"),
        12 => (true, "XD5 ELITE"),
        15 => (false, "RX RGB"),
        16 => (false, "VRM"),
        17 => (true, "TITAN"),
        19 => (false, "RX"),
        25 => (true, "XD6 ELITE"),
        // Also the power supplies (11): their fan protects them.
        _ => return None,
    })
}

pub(super) fn read<T: Transport>(cooler: &mut Cooler<T>) -> Result<Reading, Error> {
    // It only answers a program that drives it: given back at once unless fans are set.
    let ours = cooler.driven;
    if !ours {
        drive(cooler, true)?;
    }
    let reading = measure(cooler);
    if !ours {
        drive(cooler, false)?;
    }
    reading
}

fn measure<T: Transport>(cooler: &mut Cooler<T>) -> Result<Reading, Error> {
    let link = cooler.model.family == Family::Link;
    let devices = devices(cooler)?;
    let speeds = read_endpoint(cooler, SPEEDS)?;
    let temperatures = read_endpoint(cooler, TEMPERATURES)?;
    let rpm = |id: u8| {
        let index = usize::from(id);
        if index >= usize::from(speeds[0]) {
            return None;
        }
        if link {
            // A state first: 0 when the speed is known.
            let at = 1 + index * 3;
            (*speeds.get(at)? == 0).then(|| le(&speeds, at + 1)).flatten()
        } else {
            le(&speeds, 1 + index * 2)
        }
    };
    let temperature = |index: usize| {
        let at = 1 + index * 3;
        if index >= usize::from(temperatures[0]) || *temperatures.get(at)? != 0 {
            return None;
        }
        Some(f32::from(le(&temperatures, at + 1)?) / 10.0).filter(|c| *c > 1.0)
    };
    let channels: Vec<_> = devices
        .iter()
        .map(|&(id, pump, name)| Channel {
            id,
            pump,
            name,
            rpm: rpm(id),
            speed: None,
        })
        .collect();
    let pump = channels
        .iter()
        .find(|channel| channel.pump)
        .map(|channel| usize::from(channel.id));
    let liquid_c = pump.and_then(temperature);
    let probes = (0..usize::from(temperatures[0]))
        .filter(|&index| Some(index) != pump)
        .filter_map(|index| Some((index as u8, temperature(index)?)))
        .collect();
    Ok(Reading {
        liquid_c,
        probes,
        channels,
    })
}

/// The speeds of every fan: a driven hub no longer knows its own.
pub(super) fn set<T: Transport>(cooler: &mut Cooler<T>) -> Result<(), Error> {
    if !cooler.driven {
        drive(cooler, true)?;
    }
    let devices = devices(cooler)?;
    if devices.is_empty() {
        return Err(Error::Unexpected("no fan on the hub"));
    }
    let mut data = SPEEDS_TYPE.to_vec();
    data.push(devices.len() as u8);
    for &(id, pump, _) in &devices {
        let asked = cooler.asked.iter().find(|(asked, _)| *asked == id);
        let default = Program::Speed(if pump { 80 } else { super::LEFT_AT });
        let speed = asked.map_or(&default, |(_, program)| program).speed(pump);
        data.extend_from_slice(&[id, 0, speed, 0]);
    }
    let mut content = ((data.len()) as u16).to_le_bytes().to_vec();
    content.extend_from_slice(&[0, 0]);
    content.extend_from_slice(&data);
    transfer(cooler, &CLOSE, &[SET_SPEEDS])?;
    transfer(cooler, &OPEN, &[SET_SPEEDS])?;
    let answer = transfer(cooler, &WRITE, &content)?;
    transfer(cooler, &CLOSE, &[SET_SPEEDS])?;
    let (_, count) = layout(cooler.model.family);
    if answer[count - 3] != 0 {
        return Err(Error::Unexpected("the hub refused the speeds"));
    }
    Ok(())
}

pub(super) fn release<T: Transport>(cooler: &mut Cooler<T>) -> Result<(), Error> {
    drive(cooler, false)
}

fn counts<T: Transport>(cooler: &mut Cooler<T>) -> Result<Vec<usize>, Error> {
    if cooler.model.family == Family::Link {
        return Ok(chain(cooler)?.into_iter().map(|(_, kind)| link_lights(kind)).collect());
    }
    // A count, then a state (2: something is plugged in) and how many lights it has.
    let told = read_endpoint(cooler, LIGHTS)?;
    Ok(told[1..]
        .chunks_exact(4)
        .take(told[0].min(7).into())
        .map(|entry| match le(entry, 2) {
            Some(count) if entry[0] == 2 => usize::from(count).min(204),
            _ => 0,
        })
        .collect())
}

/// How bright so many lights on a LINK hub may be: past some, they ask more than its sockets
/// give. The documented limits are for one socket; which one a light is on is not told.
fn share(lights: usize) -> f32 {
    match lights {
        ..=238 => 1.0,
        239..=340 => 0.66,
        341..=442 => 0.33,
        _ => 0.1,
    }
}

pub(super) fn light<T: Transport>(cooler: &mut Cooler<T>, light: &Light, ms: u64) -> Result<(), Error> {
    if !cooler.lit {
        cooler.counts = counts(cooler)?;
        transfer(cooler, &CLOSE, &[COLOURS])?;
        transfer(cooler, &OPEN_COLOURS, &[COLOURS])?;
        cooler.lit = true;
    }
    let mut colours = picture(&cooler.counts, light, ms);
    if colours.is_empty() {
        return Ok(());
    }
    if cooler.model.family == Family::Link {
        let share = share(colours.len());
        for colour in &mut colours {
            let [r, g, b] = colour.to_bytes().map(|part| (f32::from(part) * share) as u8);
            *colour = Rgb::new(r, g, b);
        }
    }
    let mut content = (colours.len() as u16 * 3 + 2).to_le_bytes().to_vec();
    content.extend_from_slice(&[0, 0]);
    content.extend_from_slice(&COLOURS_TYPE);
    content.extend(colours.iter().flat_map(|colour| colour.to_bytes()));
    let family = cooler.model.family;
    let room = length(family) - layout(family).0 - WRITE_COLOURS.len();
    for (part, content) in content.chunks(room).enumerate() {
        transfer(cooler, if part == 0 { &WRITE_COLOURS } else { &MORE_COLOURS }, content)?;
    }
    Ok(())
}
