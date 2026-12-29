//! The decks of Mirabox and of those who sell them under their name (Ajazz, VSDinside…).
//!
//! No report IDs. Every command starts with "CRT" and two zeros, in packets of 512 or 1024 bytes:
//! `DIS` wakes the screen, `LIG` its brightness, `BAT` announces the size of a JPEG and its key
//! before the JPEG itself, `STP` shows what came, `CONNECT` says someone is there, `LBLIG` and
//! `SETLB` the lights around it, `CLE DC` leaves it. The N1 is a keypad of its own until `MOD`
//! gives it to the PC, and is made one again when it is left. Its answers start with "ACK": a code
//! for what was touched, and 1 or 0.
//!
//! `LOG`, which replaces the picture it keeps for itself, is never sent.

use super::models::Mirabox;
use super::{Event, Held, Model};

/// The first ones take smaller packets.
fn packet(kind: Mirabox) -> usize {
    match kind {
        Mirabox::Akp153 | Mirabox::Akp815 | Mirabox::M293 => 512,
        _ => 1024,
    }
}

/// The modes of the N1: its own keys, or what the PC says.
const KEYPAD: &[u8] = b"MOD\0\x001";
const DRIVEN: &[u8] = b"MOD\0\x003";

const START: &[u8] = b"\0CRT\0\0";

fn command(kind: Mirabox, text: &[u8]) -> Vec<u8> {
    let mut report = START.to_vec();
    report.extend(text);
    report.resize(packet(kind) + 1, 0);
    report
}

/// Whether this report may be sent; `picture`: a part of a JPEG just announced.
pub(super) fn may_write(report: &[u8], picture: bool) -> bool {
    if picture {
        return report.first() == Some(&0);
    }
    let Some(command) = report.strip_prefix(START) else {
        return false;
    };
    let named = [
        &b"DIS\0\0"[..],
        b"LIG\0\0",
        b"BAT\0\0",
        b"STP\0\0",
        b"CONNECT\0",
        b"LBLIG",
        b"SETLB",
        b"CLE\0\0DC",
        KEYPAD,
        DRIVEN,
    ];
    named.iter().any(|name| command.starts_with(name))
}

pub(super) fn wake(kind: Mirabox) -> Vec<Vec<u8>> {
    let mode = (kind == Mirabox::N1).then(|| command(kind, DRIVEN));
    mode.into_iter()
        .chain([command(kind, b"DIS"), command(kind, b"LIG")])
        .collect()
}

pub(super) fn brightness(kind: Mirabox, percent: u8) -> Vec<u8> {
    command(kind, &[b'L', b'I', b'G', 0, 0, percent])
}

pub(super) fn show(kind: Mirabox) -> Option<Vec<u8>> {
    // The M18 shows each picture as it comes, and would drop some of them.
    (kind != Mirabox::M18).then(|| command(kind, b"STP"))
}

pub(super) fn keep_alive(kind: Mirabox) -> Vec<u8> {
    command(kind, b"CONNECT")
}

pub(super) fn leave(kind: Mirabox) -> Vec<Vec<u8>> {
    let mode = (kind == Mirabox::N1).then(|| command(kind, KEYPAD));
    std::iter::once(command(kind, b"CLE\0\0DC")).chain(mode).collect()
}

/// The lights around the device; their brightness goes to 100, or 60 on the N4 Pro.
pub(super) fn glow(kind: Mirabox, count: u8, colour: [u8; 3]) -> [Vec<u8>; 2] {
    let mut colours = b"SETLB".to_vec();
    colours.extend(colour.repeat(usize::from(count)));
    let full = if kind == Mirabox::N4Pro { 60 } else { 100 };
    [
        command(kind, &[b'L', b'B', b'L', b'I', b'G', full]),
        command(kind, &colours),
    ]
}

/// The announcement of a picture, and its parts.
pub(super) fn key(kind: Mirabox, key: u8, picture: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    numbered(kind, key_number(kind, key), picture)
}

/// The same for the screen beside a dial: they come before the keys.
pub(super) fn dial(kind: Mirabox, dial: u8, picture: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    numbered(kind, dial + 1, picture)
}

fn numbered(kind: Mirabox, number: u8, picture: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut header = b"BAT".to_vec();
    header.extend((picture.len() as u32).to_be_bytes());
    header.push(number);
    let parts = picture
        .chunks(packet(kind))
        .map(|chunk| {
            let mut report = vec![0];
            report.extend(chunk);
            report.resize(packet(kind) + 1, 0);
            report
        })
        .collect();
    (command(kind, &header), parts)
}

/// How the device numbers the picture of a key.
fn key_number(kind: Mirabox, key: u8) -> u8 {
    let at = usize::from(key);
    match kind {
        Mirabox::Akp153 | Mirabox::M293S => [13, 10, 7, 4, 1, 16, 14, 11, 8, 5, 2, 17, 15, 12, 9, 6, 3, 18][at],
        Mirabox::Akp815 => 15 - key,
        Mirabox::Akp03 | Mirabox::N3 | Mirabox::Mini => key + 1,
        // Rows from the bottom.
        Mirabox::M18 | Mirabox::M293 | Mirabox::M293V3 | Mirabox::M3 | Mirabox::N4 | Mirabox::N4Pro => {
            [11, 12, 13, 14, 15, 6, 7, 8, 9, 10, 1, 2, 3, 4, 5][at]
        }
        Mirabox::Xl => 25 + key % 8 - key / 8 * 8,
        // The three small screens at the top come last.
        Mirabox::N1 if key < 3 => 16 + key,
        Mirabox::N1 => key - 2,
    }
}

/// The key a code stands for.
fn key_of(kind: Mirabox, model: &Model, code: u8) -> Option<u8> {
    let key = match kind {
        Mirabox::Akp153 | Mirabox::Akp815 | Mirabox::M293S | Mirabox::N1 => {
            (0..model.keys).find(|&key| key_number(kind, key) == code)
        }
        _ => (1..=model.keys).contains(&code).then(|| code - 1),
    };
    key.filter(|key| !model.silent.contains(key))
}

/// What a code beyond the keys stands for.
enum Part {
    /// A plain button.
    Button(u8),
    Dial(u8),
    Turn(u8, i8),
    /// A lever pushed to one side: it says when it comes back.
    Lever(u8, i8),
    Touch(u8),
    Swipe(bool),
}

fn part_of(kind: Mirabox, code: u8) -> Option<Part> {
    use Part::{Button, Dial, Lever, Swipe, Touch, Turn};
    let dials: &[(u8, u8)] = match kind {
        // For each dial: the code of a press, and that of a turn to the left (then to the right).
        Mirabox::Akp03 | Mirabox::N3 => &[(0x33, 0x90), (0x35, 0x50), (0x34, 0x60)],
        Mirabox::N4 | Mirabox::N4Pro => &[(0x37, 0xA0), (0x35, 0x50), (0x33, 0x90), (0x36, 0x70)],
        // From the top.
        Mirabox::M3 => &[(0x35, 0x50), (0x33, 0x90), (0x37, 0xA0)],
        Mirabox::N1 => &[(0x23, 0x32)],
        _ => &[],
    };
    for (dial, &(press, left)) in (0..).zip(dials) {
        match code {
            _ if code == press => return Some(Dial(dial)),
            _ if code == left => return Some(Turn(dial, -1)),
            _ if code == left + 1 => return Some(Turn(dial, 1)),
            _ => {}
        }
    }
    Some(match (kind, code) {
        (Mirabox::Akp03 | Mirabox::N3 | Mirabox::M18, 0x25) => Button(0),
        (Mirabox::Akp03 | Mirabox::N3 | Mirabox::M18, 0x30 | 0x31) => Button(code - 0x2F),
        (Mirabox::N1, 0x1E | 0x1F) => Button(code - 0x1E),
        (Mirabox::Xl | Mirabox::Mini, 0x21..=0x26) => {
            let second = code >= 0x24;
            // The Mini names them the other way round.
            let dial = u8::from(second != (kind == Mirabox::Mini));
            match (code - 0x21) % 3 {
                0 => Lever(dial, -1),
                1 => Dial(dial),
                _ => Lever(dial, 1),
            }
        }
        (Mirabox::N4 | Mirabox::N4Pro, 0x40..=0x43) => Touch(code - 0x40),
        (Mirabox::N4 | Mirabox::N4Pro, 0x38 | 0x39) => Swipe(code == 0x39),
        _ => return None,
    })
}

pub(super) fn events(kind: Mirabox, model: &Model, report: &[u8], held: &mut Held) -> Vec<Event> {
    if !report.starts_with(b"ACK\0\0OK\0\0") {
        return Vec::new();
    }
    let (Some(&code), Some(&state)) = (report.get(9), report.get(10)) else {
        return Vec::new();
    };
    let down = state != 0;
    if let Some(key) = key_of(kind, model, code) {
        return pressed(down, |down| held.key(key, down));
    }
    match part_of(kind, code) {
        Some(Part::Button(button)) => pressed(down, |down| held.key(model.keys + button, down)),
        Some(Part::Dial(dial)) => pressed(down, |down| held.dial(dial, down)),
        Some(Part::Turn(dial, by)) => vec![Event::Turn { dial, by }],
        Some(Part::Lever(dial, by)) if down => vec![Event::Turn { dial, by }],
        Some(Part::Touch(dial)) if !down => vec![Event::Tap { dial, long: false }],
        Some(Part::Swipe(forward)) if !down => vec![Event::Swipe { forward }],
        _ => Vec::new(),
    }
}

/// Some models, and some versions of the same one, only say "pressed", without the 1: what is
/// let go without having been held was a whole press.
fn pressed(down: bool, mut hold: impl FnMut(bool) -> Option<Event>) -> Vec<Event> {
    match hold(down) {
        Some(event) => vec![event],
        None => [!down, down].into_iter().filter_map(hold).collect(),
    }
}
