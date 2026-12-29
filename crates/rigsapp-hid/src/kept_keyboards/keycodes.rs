//! The numbers QMK gives to what a key does, for the jobs Rigsapp offers.

use crate::razer::Remap;

/// The key does what it does a layer below.
pub const TRANSPARENT: u16 = 1;

/// `(HID usage of the consumer page, keycode)`: mute, louder, softer, next, previous, stop, play.
const MEDIA: [(u16, u16); 7] = [
    (0xE2, 0xA8),
    (0xE9, 0xA9),
    (0xEA, 0xAA),
    (0xB5, 0xAB),
    (0xB6, 0xAC),
    (0xB7, 0xAD),
    (0xCD, 0xAE),
];
/// The modifiers of a key are the right ones.
const RIGHT: u16 = 0x10;

/// Whether a keycode is a plain key, whose number is its HID usage.
pub fn plain_key(code: u16) -> Option<u8> {
    let usage = u8::try_from(code).ok()?;
    matches!(usage, 0x04..=0xA4 | 0xE0..=0xE7).then_some(usage)
}

/// `None`: QMK cannot do it, or Rigsapp is not sure of its number.
pub fn encode(job: Remap) -> Option<u16> {
    match job {
        Remap::Nothing => Some(0),
        Remap::Media(wanted) => MEDIA.iter().find(|(usage, _)| *usage == wanted).map(|(_, code)| *code),
        Remap::Key { usage, modifiers } => {
            let (mut usage, mut modifiers) = (usage, modifiers);
            if usage == 0 {
                // The modifiers alone: one of them is the key.
                usage = 0xE0 + u8::try_from(modifiers.checked_ilog2()?).ok()?;
            }
            if usage >= 0xE0 {
                modifiers &= !(1u8.checked_shl(u32::from(usage) - 0xE0)?);
            }
            plain_key(u16::from(usage))?;
            let sides = (modifiers & 0x0F, modifiers >> 4);
            let modifiers = match sides {
                (left, 0) => u16::from(left),
                (0, right) => u16::from(right) | RIGHT,
                _ => return None,
            };
            Some(modifiers << 8 | u16::from(usage))
        }
        Remap::Mouse(_) | Remap::Special(_) => None,
    }
}

/// `None`: something Rigsapp does not offer.
pub fn decode(code: u16) -> Option<Remap> {
    if code == 0 {
        return Some(Remap::Nothing);
    }
    if let Some((usage, _)) = MEDIA.iter().find(|(_, known)| *known == code) {
        return Some(Remap::Media(*usage));
    }
    let usage = plain_key(code & 0xFF)?;
    let [_, modifiers] = code.to_le_bytes();
    if modifiers >= 0x20 {
        return None;
    }
    let own = if usage >= 0xE0 { 1 << (usage - 0xE0) } else { 0 };
    let modifiers = match modifiers {
        right if right & 0x10 != 0 => right << 4,
        left => left,
    };
    Some(Remap::Key {
        usage,
        modifiers: modifiers | own,
    })
}
