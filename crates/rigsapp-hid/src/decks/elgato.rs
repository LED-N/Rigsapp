//! Elgato Stream Decks. Every report's first byte is its ID.
//!
//! - Pictures, output report 0x02, 1024 bytes: `02 07 key last size(2) part(2)` then the JPEG
//!   (`0B` instead of `07`: the Neo's small screen; `0C`: a part of the touch strip). The first
//!   model and the Mini have an older form, in BMP: `02 01 part 00 last key+1`, 16 bytes in all.
//! - Settings, feature report 0x03, 32 bytes: `02` its own logo, `06` the colour of a touch
//!   sensor, `08` the brightness (`05 55 AA D1 01` and `0B 63` on the older ones, 17 bytes).
//! - What it says, input report 0x01: keys, touches of the strip, dials.
//!
//! Its picture kept for when nothing drives it, and its own sleep, are never written.

use super::picture::Picture;
use super::{Event, Model};
use crate::decks::models::Family;

/// Bytes of an output report.
const PACKET: usize = 1024;
/// Of the first Stream Deck, which takes a picture in two halves.
const FIRST_PACKET: usize = 8191;

pub(super) fn old(model: &Model) -> bool {
    matches!(model.family, Family::ElgatoFirst | Family::ElgatoMini)
}

/// Whether this output report may be sent.
pub(super) fn may_write(model: &Model, report: &[u8]) -> bool {
    match report {
        [0x02, 0x01, ..] => old(model),
        [0x02, 0x07 | 0x0B | 0x0C | 0x0F | 0x10, ..] => !old(model),
        _ => false,
    }
}

/// Whether this feature report may be sent.
pub(super) fn may_set(model: &Model, report: &[u8]) -> bool {
    match report {
        [0x05, 0x55, 0xAA, 0xD1, 0x01, 0..=100, ..] | [0x0B, 0x63, ..] => old(model),
        [0x03, 0x02 | 0x06, ..] | [0x03, 0x08, 0..=100, ..] => !old(model),
        _ => false,
    }
}

fn padded(report: &[u8], length: usize) -> Vec<u8> {
    let mut report = report.to_vec();
    report.resize(length, 0);
    report
}

pub(super) fn brightness(model: &Model, percent: u8) -> Vec<u8> {
    if old(model) {
        padded(&[0x05, 0x55, 0xAA, 0xD1, 0x01, percent], 17)
    } else {
        padded(&[0x03, 0x08, percent], 32)
    }
}

/// Its logo again, as when nothing drives it.
pub(super) fn logo(model: &Model) -> Vec<u8> {
    if old(model) {
        padded(&[0x0B, 0x63], 17)
    } else {
        padded(&[0x03, 0x02], 32)
    }
}

pub(super) fn sensor_colour(key: u8, [red, green, blue]: [u8; 3]) -> Vec<u8> {
    padded(&[0x03, 0x06, key, red, green, blue], 32)
}

/// The two lights of a dial: its ring, then the dial itself.
pub(super) fn dial_colour(dial: u8, colour: [u8; 3]) -> [Vec<u8>; 2] {
    const SEGMENTS: usize = 24;
    let mut ring = vec![0x02, 0x0F, dial];
    ring.extend(colour.repeat(SEGMENTS));
    let mut knob = vec![0x02, 0x10, dial];
    knob.extend(colour);
    [padded(&ring, PACKET), padded(&knob, PACKET)]
}

pub(super) fn key(model: &Model, key: u8, picture: &[u8]) -> Vec<Vec<u8>> {
    match model.family {
        Family::ElgatoFirst => {
            let half = picture.len().div_ceil(2);
            old_key(mirrored(model, key), picture, half, 1, FIRST_PACKET)
        }
        Family::ElgatoMini => old_key(key, picture, PACKET - 16, 0, PACKET),
        _ => parts(picture, PACKET - 8, |part, last, size| {
            let ([low, high], [part, part_high]) = (size.to_le_bytes(), part.to_le_bytes());
            vec![0x02, 0x07, key, last, low, high, part, part_high]
        }),
    }
}

/// The first model counts each row from the right.
fn mirrored(model: &Model, key: u8) -> u8 {
    let column = key % model.columns;
    key - column + model.columns - 1 - column
}

fn old_key(key: u8, picture: &[u8], room: usize, first: u16, packet: usize) -> Vec<Vec<u8>> {
    let mut packets = parts(picture, room, |part, last, _| {
        let mut header = vec![0x02, 0x01, (part + first) as u8, 0, last, key + 1];
        header.resize(16, 0);
        header
    });
    for report in &mut packets {
        report.resize(packet, 0);
    }
    packets
}

/// The Neo's small screen.
pub(super) fn info(picture: &[u8]) -> Vec<Vec<u8>> {
    parts(picture, PACKET - 8, |part, last, size| {
        let ([low, high], [part, part_high]) = (size.to_le_bytes(), part.to_le_bytes());
        vec![0x02, 0x0B, 0, last, low, high, part, part_high]
    })
}

/// A part of the touch strip: where it is and how big, then its picture.
pub(super) fn strip(place: [u16; 4], picture: &[u8]) -> Vec<Vec<u8>> {
    parts(picture, PACKET - 16, |part, last, size| {
        let mut header = vec![0x02, 0x0C];
        header.extend(place.iter().flat_map(|value| value.to_le_bytes()));
        header.push(last);
        header.extend(part.to_le_bytes());
        header.extend(size.to_le_bytes());
        header.push(0);
        header
    })
}

/// `data` cut to fit, each part after its header (its number, 1 for the last, its size).
fn parts(data: &[u8], room: usize, header: impl Fn(u16, u8, u16) -> Vec<u8>) -> Vec<Vec<u8>> {
    let count = data.len().div_ceil(room);
    data.chunks(room)
        .enumerate()
        .map(|(part, chunk)| {
            let mut report = header(part as u16, u8::from(part + 1 == count), chunk.len() as u16);
            report.extend(chunk);
            report.resize(report.len().max(PACKET), 0);
            report
        })
        .collect()
}

/// The strip of the + XL, always sent whole: how a part of it is placed once turned is not
/// known for sure.
pub(super) fn whole_strip(model: &Model) -> Option<Picture> {
    let shape = model.dial_screen?;
    (model.id == "stream-deck-plus-xl").then(|| {
        Picture::plain(
            usize::from(shape.width) * usize::from(model.dial_screens),
            usize::from(shape.height),
            [0; 3],
        )
    })
}

/// What an input report says; `held` is what was, kept up to date.
pub(super) fn events(model: &Model, report: &[u8], held: &mut super::Held) -> Vec<Event> {
    if report.first() != Some(&0x01) {
        return Vec::new();
    }
    if old(model) {
        let states = report[1..].iter().take(usize::from(model.keys));
        let mut events = Vec::new();
        for (key, &state) in (0u8..).zip(states) {
            let key = if model.family == Family::ElgatoFirst {
                mirrored(model, key)
            } else {
                key
            };
            events.extend(held.key(key, state != 0));
        }
        return events;
    }
    let (Some(&command), Some(data)) = (report.get(1), report.get(4..)) else {
        return Vec::new();
    };
    match command {
        0x00 => (0..model.inputs())
            .zip(data)
            .filter_map(|(key, &state)| held.key(key, state != 0))
            .collect(),
        0x02 => touch(model, data).into_iter().collect(),
        0x03 => {
            let Some((&kind, values)) = data.split_first() else {
                return Vec::new();
            };
            let dials = (0..model.dials).zip(values);
            match kind {
                0 => dials.filter_map(|(dial, &state)| held.dial(dial, state != 0)).collect(),
                1 => dials
                    .filter(|&(_, &by)| by != 0)
                    .map(|(dial, &by)| Event::Turn { dial, by: by as i8 })
                    .collect(),
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

fn touch(model: &Model, data: &[u8]) -> Option<Event> {
    let width = model.dial_screen?.width;
    let number = |at: usize| Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
    let x = number(2)?;
    let dial = u8::try_from(x / width).ok()?.min(model.dial_screens - 1);
    match data.first()? {
        1 => Some(Event::Tap { dial, long: false }),
        2 => Some(Event::Tap { dial, long: true }),
        3 => {
            let end = number(6)?;
            (end != x).then_some(Event::Swipe { forward: end < x })
        }
        _ => None,
    }
}
