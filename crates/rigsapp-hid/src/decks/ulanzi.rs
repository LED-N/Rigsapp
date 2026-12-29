//! Ulanzi D200 and D200X. No report IDs, packets of 1024 bytes: `7C 7C`, the command, the length
//! of what follows, then it.
//!
//! The pictures of the keys go together, in a ZIP archive with a list (`manifest.json`):
//! command 1 for all the keys, 0x0D for some. The wide tile shows its picture once command 6 says
//! so, and that command, sent now and then, also tells the deck that someone is there. Command
//! 2 makes it say when a dial or a plain button is used; 0x0A is the brightness.

use super::picture::zip;
use super::{Event, Held, Model};

const PACKET: usize = 1024;
const HEADER: usize = 8;

const ALL_KEYS: u16 = 0x0001;
const LISTEN: u16 = 0x0002;
const TILE: u16 = 0x0006;
const BRIGHTNESS: u16 = 0x000A;
const SOME_KEYS: u16 = 0x000D;

fn packet(command: u16, length: usize, data: &[u8]) -> Vec<u8> {
    let mut report = vec![0, 0x7C, 0x7C];
    report.extend(command.to_be_bytes());
    report.extend((length as u32).to_le_bytes());
    report.extend(data);
    report.resize(PACKET + 1, 0);
    report
}

/// Whether this report may be sent; `following`: the rest of an archive.
pub(super) fn may_write(report: &[u8], following: bool) -> bool {
    if following {
        return report.first() == Some(&0);
    }
    match report {
        [0, 0x7C, 0x7C, high, low, ..] => matches!(
            u16::from_be_bytes([*high, *low]),
            ALL_KEYS | LISTEN | TILE | BRIGHTNESS | SOME_KEYS
        ),
        _ => false,
    }
}

pub(super) fn listen() -> Vec<u8> {
    packet(LISTEN, 0, &[])
}

pub(super) fn brightness(percent: u8) -> Vec<u8> {
    let text = percent.to_string();
    packet(BRIGHTNESS, text.len(), text.as_bytes())
}

/// The wide tile shows the picture it was given, and nothing over it.
pub(super) fn tile() -> Vec<u8> {
    let text = b"2|0|0|00:00:00|0";
    packet(TILE, text.len(), text)
}

/// The place of the wide tile, after the 13 keys.
pub(super) const WIDE: u8 = 13;

/// The packets that show `pictures` (PNG): the first says what they are, the others follow.
pub(super) fn keys(model: &Model, pictures: &[(u8, Vec<u8>)], all: bool, turn: u32) -> Vec<Vec<u8>> {
    let archive = archive(model, pictures, turn);
    let (first, rest) = archive.split_at(archive.len().min(PACKET - HEADER));
    let mut packets = vec![packet(if all { ALL_KEYS } else { SOME_KEYS }, archive.len(), first)];
    packets.extend(rest.chunks(PACKET).map(|chunk| {
        let mut report = vec![0];
        report.extend(chunk);
        report.resize(PACKET + 1, 0);
        report
    }));
    packets
}

fn archive(model: &Model, pictures: &[(u8, Vec<u8>)], turn: u32) -> Vec<u8> {
    let mut list = String::from("{");
    let mut files = Vec::new();
    for (index, (key, png)) in pictures.iter().enumerate() {
        // A name it has not seen yet: it may keep the pictures it knows by their name.
        let name = format!("icons/{key}-{turn}.png");
        if index > 0 {
            list.push(',');
        }
        let (column, row) = (key % model.columns, key / model.columns);
        list.push_str(&format!(
            r#""{column}_{row}":{{"State":0,"ViewParam":[{{"Icon":"{name}"}}]}}"#
        ));
        files.push((name, png.clone()));
    }
    list.push('}');
    files.push(("manifest.json".to_owned(), list.into_bytes()));
    // The deck loses its way when one of the packets that follow starts with 0 or 7C: a file it
    // does not look at, put first and made longer, moves the others.
    let mut moved = 0;
    loop {
        let mut all = vec![("dummy.txt".to_owned(), vec![b'x'; moved])];
        all.extend(files.iter().cloned());
        let archive = zip(&all);
        let safe = archive
            .iter()
            .skip(PACKET - HEADER)
            .step_by(PACKET)
            .all(|&byte| byte != 0 && byte != 0x7C);
        if safe || moved > 2 * PACKET {
            return archive;
        }
        moved += 1;
    }
}

pub(super) fn events(model: &Model, report: &[u8], held: &mut Held) -> Vec<Event> {
    let [0x7C, 0x7C, 0x01, 0x01, _, _, _, _, _, index, marker, value, ..] = *report else {
        return Vec::new();
    };
    match (marker, index) {
        (1, 0..WIDE) => held.key(index, value != 0).into_iter().collect(),
        (1, WIDE) => (value != 0).then_some(Event::Info).into_iter().collect(),
        (1, 15 | 16) => held.key(model.keys + index - 15, value != 0).into_iter().collect(),
        (2, 17..=19) => {
            let dial = index - 17;
            match value {
                0 | 1 => held.dial(dial, value != 0).into_iter().collect(),
                2 | 4 => vec![Event::Turn { dial, by: -1 }],
                3 | 5 => vec![Event::Turn { dial, by: 1 }],
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}
