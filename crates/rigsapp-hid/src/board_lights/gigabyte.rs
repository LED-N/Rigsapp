//! Gigabyte RGB Fusion 2: feature reports of 64 bytes that start with 0xCC. Every group of lights
//! is emptied, headers included; then one still effect for each, and "show them". What stores it
//! (0x5E, 0x47), the order of the colours (0x33) and the length of the strips (0x34) are never
//! sent.
//!
//! Emptying them matters: the effect the chip starts with, or one of another program, may be set
//! for every group and hide what each is told. Gigabyte's own program and the others all do it.
//!
//! The chip has two collections in its page, 0xFF89. Windows lists 0x10 first, which refuses all
//! of this: only 0xCC takes it.

use std::time::Duration;

use super::{Board, Error};
use crate::coolers::single;
use crate::listing::Collection;
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

pub(super) const REPORT: u8 = 0xCC;
const EFFECT: u8 = 0x20;
/// Of the ninth group and those after it.
const MORE_EFFECT: u8 = 0x90;
const SHOW: u8 = 0x28;
const FOLLOW_THE_SOUND: u8 = 0x31;
const PICTURES_FROM_THE_PC: u8 = 0x32;
/// Windows' Dynamic Lighting sets the lights: on the chips that have it, effects change nothing
/// meanwhile.
const LIT_BY_WINDOWS: u8 = 0x48;
const WHO_ARE_YOU: u8 = 0x60;
const STILL: u8 = 1;
/// The time it takes to stop waiting for pictures.
const SETTLE: Duration = Duration::from_millis(50);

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
            FOLLOW_THE_SOUND | PICTURES_FROM_THE_PC | LIT_BY_WINDOWS | WHO_ARE_YOU,
            0,
        ] => true,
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

/// Whether Windows can set the lights.
pub(super) fn start<T: Transport>(board: &mut Board<T>) -> Result<bool, Error> {
    // One that says nothing of itself may still take a light.
    let said = Said::read(board);
    let by_windows = said.as_ref().is_ok_and(Said::knows_windows);
    board.said = Some(match said {
        Ok(said) => said.to_string(),
        Err(error) => format!("it says nothing of itself ({error})"),
    });
    Ok(by_windows)
}

/// The lights are Rigsapp's: no longer those of Windows, of the sound, or of a program that
/// draws. `anew`: nor of the effects set before.
pub(super) fn take<T: Transport>(board: &mut Board<T>, by_windows: bool, anew: bool) -> Result<(), Error> {
    if by_windows {
        send(board, &[REPORT, LIT_BY_WINDOWS, 0])?;
    }
    send(board, &[REPORT, FOLLOW_THE_SOUND, 0])?;
    send(board, &[REPORT, PICTURES_FROM_THE_PC, 0])?;
    if !anew {
        return Ok(());
    }
    std::thread::sleep(SETTLE);
    for number in 0..groups(board.product) {
        send(board, &[REPORT, group(number)[0], 0])?;
    }
    show(board)
}

fn show<T: Transport>(board: &mut Board<T>) -> Result<(), Error> {
    let [low, high] = mask(groups(board.product));
    send(board, &[REPORT, SHOW, low, high])
}

pub(super) fn light<T: Transport>(board: &mut Board<T>, light: &Light, ms: u64) -> Result<(), Error> {
    let [r, g, b] = single(light, ms).to_bytes();
    for number in 0..groups(board.product) {
        let [command, low, high] = group(number);
        let effect = [REPORT, command, low, high, 0, 0, 0, 0, 0, 0, 0, STILL, 255, 0, b, g, r];
        send(board, &effect)?;
    }
    show(board)
}
