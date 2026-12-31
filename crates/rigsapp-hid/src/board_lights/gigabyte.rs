//! Gigabyte RGB Fusion 2: feature reports of 64 bytes that start with 0xCC. Every group of lights
//! is emptied, headers included; then one still effect for each, and "show them". What stores it
//! (0x5E, 0x47) and the order of the colours (0x33) are never sent.
//!
//! A rainbow or a scene has a colour for each light: the 5 V headers then show Rigsapp's pictures,
//! and the other groups their one colour. The chip only lights the first 32 of a header unless it
//! is told that there are more (0x34), which every program does each time it starts: it is for
//! pictures only, and the lengths it had are put back afterwards. Written from the documentation;
//! **no picture was seen on a real one yet**.
//!
//! Emptying them matters: the effect the chip starts with, or one of another program, may be set
//! for every group and hide what each is told. Gigabyte's own program and the others all do it.
//!
//! The chip has two collections in its page, 0xFF89. Windows lists 0x10 first, which refuses all
//! of this: only 0xCC takes it.

use std::time::Duration;

use super::{Board, Error};
use crate::color::Rgb;
use crate::coolers::lights::picture;
use crate::coolers::single;
use crate::listing::Collection;
use crate::logitech_hidpp20::{Light, LightKind};
use crate::transport::Transport;

pub(super) const REPORT: u8 = 0xCC;
const EFFECT: u8 = 0x20;
/// Of the ninth group and those after it.
const MORE_EFFECT: u8 = 0x90;
const SHOW: u8 = 0x28;
const FOLLOW_THE_SOUND: u8 = 0x31;
/// Followed by the headers that wait for them, one bit each.
const PICTURES_FROM_THE_PC: u8 = 0x32;
/// How many lights the headers have, in four bits each: 32, 64, 256, 512 or 1024 at most.
const LENGTHS: u8 = 0x34;
/// Windows' Dynamic Lighting sets the lights: on the chips that have it, effects change nothing
/// meanwhile.
const LIT_BY_WINDOWS: u8 = 0x48;
const WHO_ARE_YOU: u8 = 0x60;
/// The order of the colours of the newest chip's other headers.
const OTHER_ORDERS: u8 = 0x61;
const STILL: u8 = 1;
/// The time it takes to stop waiting for pictures.
const SETTLE: Duration = Duration::from_millis(50);

/// Lights in a piece of a picture.
const PIECE: usize = 19;
/// Of a header, in pictures: three pieces, more than a cooler and its fans have. For strips said to
/// be longer, twice that.
const LIGHTS: usize = 3 * PIECE;
/// Of one that is left at 32.
const SHORT: usize = 32;
/// Lights the rainbow goes round: as many as most fans have.
const RING: usize = 12;
const RINGS: [usize; (2 * LIGHTS).div_ceil(RING)] = [RING; (2 * LIGHTS).div_ceil(RING)];

/// Something with a colour for each light: its bit for pictures, where they are sent, its group.
/// The first two on every chip; then those of the newest, the last two on the board itself.
const HEADERS: [(u8, u8, u8); 6] = [
    (0x01, 0x58, 5),
    (0x02, 0x59, 6),
    (0x08, 0x62, 7),
    (0x10, 0x63, 8),
    (0x20, 0x64, 9),
    (0x40, 0x65, 10),
];
/// Those of [`HEADERS`] for the user's own strips.
const PLUGGED: usize = 4;

/// It alone has eleven groups; the others have eight.
const NEWEST: u16 = 0x5711;

pub(super) fn is_its_own(collection: &Collection) -> bool {
    (collection.usage_page, collection.usage) == (0xFF89, 0xCC)
}

fn groups(product: u16) -> u8 {
    if product == NEWEST { 11 } else { 8 }
}

/// One bit for each group.
fn mask(groups: u8) -> [u8; 2] {
    ((1u16 << groups) - 1).to_le_bytes()
}

/// The command of a group, and its bit.
fn group(number: u8) -> [u8; 3] {
    let [low, high] = (1u16 << number).to_le_bytes();
    let command = if number < 8 {
        EFFECT + number
    } else {
        MORE_EFFECT + number - 8
    };
    [command, low, high]
}

pub(super) fn allowed(start: &[u8]) -> bool {
    let of_a_group = |of: &[u8]| (0..11).any(|number| group(number) == *of);
    let empties = |command| (0..11).any(|number| group(number)[0] == command);
    match start {
        [REPORT, command, 0] if empties(*command) => true,
        [
            REPORT,
            FOLLOW_THE_SOUND | PICTURES_FROM_THE_PC | LIT_BY_WINDOWS | WHO_ARE_YOU | OTHER_ORDERS,
            0,
        ] => true,
        [REPORT, PICTURES_FROM_THE_PC, headers] => headers & !0x7B == 0,
        [REPORT, LENGTHS, lengths @ ..] if lengths.len() == 3 => {
            lengths.iter().all(|two| two & 15 <= 4 && two >> 4 <= 4)
        }
        [REPORT, channel, low, high, count, colours @ ..] if HEADERS.iter().any(|header| header.1 == *channel) => {
            colours.len() == usize::from(*count)
                && colours.len() <= 3 * PIECE
                && usize::from(u16::from_le_bytes([*low, *high])) + colours.len() <= 3 * 2 * LIGHTS
        }
        [REPORT, SHOW, a, b] => [8, 11].map(mask).contains(&[*a, *b]),
        [REPORT, of @ .., 0, 0, 0, 0, 0, 0, 0, STILL, _, 0, _, _, _] => of_a_group(of),
        _ => false,
    }
}

fn send<T: Transport>(board: &mut Board<T>, start: &[u8]) -> Result<(), Error> {
    if !allowed(start) {
        return Err(Error::Blocked(start.to_vec()));
    }
    let mut report = [0; 64];
    report[..start.len()].copy_from_slice(start);
    board.io.send_feature(&report)?;
    Ok(())
}

/// What the chip says of itself.
struct Said(Vec<u8>);

impl Said {
    fn read<T: Transport>(board: &mut Board<T>) -> Result<Self, Error> {
        send(board, &[REPORT, WHO_ARE_YOU, 0])?;
        let report = board.io.read_feature(REPORT)?;
        // Its number may be missing.
        let said = report.strip_prefix(&[REPORT]).unwrap_or(&report);
        if said.len() < 39 || said[0] != 1 {
            return Err(Error::Unexpected("not what the chip says of itself"));
        }
        Ok(Self(said.to_vec()))
    }

    /// It can be set by Windows, whether it is now or not.
    fn knows_windows(&self) -> bool {
        self.0[10] & 2 != 0
    }
}

/// For the log: what a distant reader needs to understand a chip that shows nothing.
impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.0[11..39].iter().take_while(|&&byte| byte != 0);
        let name: String = name
            .map(|&byte| byte as char)
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .collect();
        write!(
            f,
            "{name}, Windows' lighting {}, report",
            if self.knows_windows() {
                "turned off"
            } else {
                "unknown to it"
            }
        )?;
        self.0.iter().try_for_each(|byte| write!(f, " {byte:02X}"))
    }
}

/// Where a colour goes for its red, green and blue. `None`: nothing is there.
fn order(said: &[u8], at: usize) -> Option<[usize; 3]> {
    let &[blue, green, red, 0] = said.get(at..at + 4)? else {
        return None;
    };
    let order = [red, green, blue].map(usize::from);
    let mut sorted = order;
    sorted.sort_unstable();
    (sorted == [0, 1, 2]).then_some(order)
}

struct Header {
    bit: u8,
    channel: u8,
    group: u8,
    order: [usize; 3],
    lights: usize,
}

/// What it takes to light it.
pub(super) struct Chip {
    /// Windows can set the lights.
    by_windows: bool,
    /// Those that take pictures.
    headers: Vec<Header>,
    /// As they were, and as pictures need them.
    lengths: [[u8; 3]; 2],
}

pub(super) fn start<T: Transport>(board: &mut Board<T>) -> Result<Chip, Error> {
    // One that says nothing of itself may still take a light.
    let said = Said::read(board);
    let mut chip = Chip {
        by_windows: said.as_ref().is_ok_and(Said::knows_windows),
        headers: Vec::new(),
        lengths: [[0; 3]; 2],
    };
    if let Ok(Said(said)) = &said {
        let own = [said[7], said[8], said[9]];
        // Rigsapp's may still be there, after the PC slept.
        chip.lengths = [board.lengths.unwrap_or(own), own];
        let mut orders = vec![order(said, 43), order(said, 47)];
        if board.product == NEWEST {
            send(board, &[REPORT, OTHER_ORDERS, 0])?;
            let others = board.io.read_feature(REPORT).unwrap_or_default();
            let others = others.strip_prefix(&[REPORT]).unwrap_or(&others);
            orders.extend([3, 7, 11, 15].map(|at| order(others, at)));
        }
        for (number, (order, (bit, channel, group))) in orders.into_iter().zip(HEADERS).enumerate() {
            let Some(order) = order else { continue };
            let two = &mut chip.lengths[1][number / 2];
            let shift = number % 2 * 4;
            let lights = match *two >> shift & 15 {
                0 if number < PLUGGED => {
                    *two |= 1 << shift;
                    LIGHTS
                }
                0 => SHORT,
                1 => LIGHTS,
                _ => 2 * LIGHTS,
            };
            chip.headers.push(Header {
                bit,
                channel,
                group,
                order,
                lights,
            });
        }
        if !allowed(&lengths(chip.lengths[0])) {
            // Not lengths after all.
            chip.headers.clear();
        }
    }
    board.said = Some(match said {
        Ok(said) => said.to_string(),
        Err(error) => format!("it says nothing of itself ({error})"),
    });
    Ok(chip)
}

fn lengths([a, b, c]: [u8; 3]) -> [u8; 5] {
    [REPORT, LENGTHS, a, b, c]
}

impl Chip {
    /// Whether `light` is shown as pictures.
    pub fn paints(&self, light: &Light) -> bool {
        matches!(light.kind(), LightKind::Wave | LightKind::Painted) && !self.headers.is_empty()
    }
}

/// The lights are Rigsapp's: no longer those of Windows, of the sound, or of a program that
/// draws. `anew`: nor of the effects set before.
pub(super) fn take<T: Transport>(board: &mut Board<T>, chip: &Chip, anew: bool) -> Result<(), Error> {
    if chip.by_windows {
        send(board, &[REPORT, LIT_BY_WINDOWS, 0])?;
    }
    send(board, &[REPORT, FOLLOW_THE_SOUND, 0])?;
    if !anew && board.paints {
        // Pictures come all the time: asking for them again could show.
        return Ok(());
    }
    stop_pictures(board)?;
    if !anew {
        return Ok(());
    }
    std::thread::sleep(SETTLE);
    for number in 0..groups(board.product) {
        send(board, &[REPORT, group(number)[0], 0])?;
    }
    show(board)
}

/// The lengths are put back too.
fn stop_pictures<T: Transport>(board: &mut Board<T>) -> Result<(), Error> {
    send(board, &[REPORT, PICTURES_FROM_THE_PC, 0])?;
    if let Some(own) = board.lengths {
        send(board, &lengths(own))?;
        board.lengths = None;
    }
    board.paints = false;
    Ok(())
}

fn show<T: Transport>(board: &mut Board<T>) -> Result<(), Error> {
    let [low, high] = mask(groups(board.product));
    send(board, &[REPORT, SHOW, low, high])
}

pub(super) fn light<T: Transport>(board: &mut Board<T>, chip: &Chip, light: &Light, ms: u64) -> Result<(), Error> {
    let paints = chip.paints(light);
    if paints && !board.paints {
        board.paints = true;
        let [own, longer] = chip.lengths;
        if own != longer {
            // First: whatever fails, they are put back.
            board.lengths = Some(own);
            send(board, &lengths(longer))?;
        }
        let headers = chip.headers.iter().fold(0, |all, header| all | header.bit);
        send(board, &[REPORT, PICTURES_FROM_THE_PC, headers])?;
        std::thread::sleep(SETTLE);
    } else if !paints && board.paints {
        stop_pictures(board)?;
        std::thread::sleep(SETTLE);
    }
    let pictured: &[Header] = if paints { &chip.headers } else { &[] };
    one_colour(board, pictured, single(light, ms))?;
    if !paints {
        return Ok(());
    }
    let colours = picture(&RINGS, light, ms);
    chip.headers
        .iter()
        .try_for_each(|header| draw(board, header, &colours[..header.lights]))
}

/// Rigsapp no longer shows this picture: the headers would wait for the next one for ever. Its
/// brightest colour stays, everywhere.
pub(super) fn end_picture<T: Transport>(board: &mut Board<T>, light: &Light, ms: u64) -> Result<(), Error> {
    let brightest = |colour: &Rgb| colour.to_bytes().map(u16::from).iter().sum::<u16>();
    let colour = picture(&RINGS, light, ms).into_iter().max_by_key(brightest);
    stop_pictures(board)?;
    std::thread::sleep(SETTLE);
    one_colour(board, &[], colour.unwrap_or(single(light, ms)))
}

/// On every group but those of `pictured`.
fn one_colour<T: Transport>(board: &mut Board<T>, pictured: &[Header], colour: Rgb) -> Result<(), Error> {
    let [r, g, b] = colour.to_bytes();
    for number in (0..groups(board.product)).filter(|number| pictured.iter().all(|header| header.group != *number)) {
        let [command, low, high] = group(number);
        let effect = [REPORT, command, low, high, 0, 0, 0, 0, 0, 0, 0, STILL, 255, 0, b, g, r];
        send(board, &effect)?;
    }
    show(board)
}

fn draw<T: Transport>(board: &mut Board<T>, header: &Header, colours: &[Rgb]) -> Result<(), Error> {
    for (piece, colours) in colours.chunks(PIECE).enumerate() {
        let [low, high] = ((piece * PIECE * 3) as u16).to_le_bytes();
        let mut report = vec![REPORT, header.channel, low, high, colours.len() as u8 * 3];
        for colour in colours {
            let mut ordered = [0; 3];
            for (at, part) in header.order.into_iter().zip(colour.to_bytes()) {
                ordered[at] = part;
            }
            report.extend(ordered);
        }
        send(board, &report)?;
    }
    Ok(())
}
