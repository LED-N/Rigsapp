//! What a button of these mice does: a record of four bytes, and the keys it types, kept apart in
//! 32 bytes for each button.

use super::super::buttons::left;
use super::super::field::{code_of, value_of};
use super::{is_sealed, seal};
use crate::razer::{Remap, Special};

pub(super) const RECORDS: u32 = 0x60;
pub(super) const SHORTCUTS: u32 = 0x100;
const SHORTCUT_LEN: usize = 32;
/// A button's record, then what it types: this and its number.
pub(in super::super) const BUTTON: u32 = 0x2_0000;
pub(super) const BUTTONS: u32 = 16;
pub(super) const RECORD_LEN: usize = 4;
pub(in super::super) const BUTTON_LEN: usize = RECORD_LEN + SHORTCUT_LEN;
/// The kind of a button that types what is kept apart.
pub(super) const TYPES: u8 = 5;

pub(super) const fn shortcut(button: u32) -> u32 {
    SHORTCUTS + SHORTCUT_LEN as u32 * button
}

/// Whether what is there is a shortcut, or nothing: anything else is not Rigsapp's to replace.
pub(super) fn is_free(slot: &[u8]) -> bool {
    let is_empty = |empty| slot.iter().all(|byte| *byte == empty);
    let events = 3 * usize::from(slot[0]);
    is_empty(0xFF) || is_empty(0) || slot.get(..events + 2).is_some_and(is_sealed)
}

const CLICKS: [(u8, i32); 5] = [(1, 1), (2, 2), (4, 3), (8, 4), (0x10, 5)];
/// A modifier, a key or a media key goes down (these), then up (half of it).
const MODIFIER: u8 = 0x80;
const KEY: u8 = 0x81;
const MEDIA: u8 = 0x82;
const UP: u8 = 0x40;

pub(in super::super) fn decode(bytes: &[u8]) -> Option<Remap> {
    let (record, types) = bytes.split_at_checked(RECORD_LEN)?;
    if !is_sealed(record) {
        return None;
    }
    Some(match record[..3] {
        [0, 0, 0] => Remap::Nothing,
        [1, click, 0] => Remap::Mouse(value_of(&CLICKS, click)? as u8),
        [2, 1, _] => Remap::Special(Special::DpiCycle),
        [2, 2, _] => Remap::Special(Special::DpiUp),
        [2, 3, _] => Remap::Special(Special::DpiDown),
        [3, 1, 0] => Remap::Special(Special::TiltLeft),
        [3, 2, 0] => Remap::Special(Special::TiltRight),
        [TYPES, 0, 0] => typed(types)?,
        _ => return None,
    })
}

/// One key with its modifiers, or a media key.
fn typed(bytes: &[u8]) -> Option<Remap> {
    let (&count, events) = bytes.split_first()?;
    let events = events.get(..3 * usize::from(count))?;
    let mut key = None;
    let mut modifiers = 0;
    for event in events.chunks(3) {
        match *event {
            [MEDIA, low, high] => return Some(Remap::Media(u16::from_le_bytes([low, high]))),
            [MODIFIER, bit, _] => modifiers |= bit,
            [KEY, usage, _] if key.replace(usage).is_some() => return None,
            _ => {}
        }
    }
    let usage = match key {
        Some(usage) => usage,
        // A modifier by itself.
        None if modifiers.count_ones() == 1 => 0xE0 + modifiers.trailing_zeros() as u8,
        None => return None,
    };
    Some(Remap::Key { usage, modifiers })
}

pub(in super::super) fn encode(job: Remap) -> Option<Vec<u8>> {
    let mut record = match job {
        Remap::Nothing => vec![0, 0, 0, 0],
        Remap::Mouse(button) => vec![1, code_of(&CLICKS, button.into())?, 0, 0],
        Remap::Special(Special::DpiCycle) => vec![2, 1, 0, 0],
        Remap::Special(Special::DpiUp) => vec![2, 2, 0, 0],
        Remap::Special(Special::DpiDown) => vec![2, 3, 0, 0],
        Remap::Special(Special::TiltLeft) => vec![3, 1, 0, 0],
        Remap::Special(Special::TiltRight) => vec![3, 2, 0, 0],
        Remap::Special(_) => return None,
        Remap::Key { .. } | Remap::Media(_) => vec![TYPES, 0, 0, 0],
    };
    seal(&mut record);
    let down: Vec<[u8; 3]> = match job {
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            vec![[MEDIA, low, high]]
        }
        Remap::Key { usage, modifiers } => {
            let modifiers = left(modifiers);
            let bits = (0..4).map(|bit| 1 << bit).filter(|bit| modifiers & bit != 0);
            let mut down: Vec<[u8; 3]> = bits.map(|bit| [MODIFIER, bit, 0]).collect();
            if usage < 0xE0 {
                down.push([KEY, usage, 0]);
            }
            down
        }
        _ => return Some(record),
    };
    let up = down.iter().map(|[kind, a, b]| [kind - UP, *a, *b]);
    let mut types = vec![2 * down.len() as u8];
    types.extend(down.iter().copied().chain(up).flatten());
    types.push(0);
    seal(&mut types);
    record.extend(types);
    record.resize(BUTTON_LEN, 0);
    Some(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_modifier_fits() {
        let all = Remap::Key {
            usage: 4,
            modifiers: 0x0F,
        };
        let bytes = encode(all).unwrap();
        assert_eq!((bytes.len(), decode(&bytes)), (BUTTON_LEN, Some(all)));
        let alone = Remap::Key {
            usage: 0xE1,
            modifiers: 2,
        };
        assert_eq!(decode(&encode(alone).unwrap()), Some(alone));
    }
}
