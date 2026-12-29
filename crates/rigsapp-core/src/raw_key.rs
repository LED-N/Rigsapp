//! A key as Windows' Raw Input names it, and as the HID tables do. No I/O: the service reads
//! presses for the lighting that reacts to them, the window for the test of a keyboard.

use std::collections::BTreeSet;

/// What Windows says of a key: its position ("scan code", set 1) on one of the keyboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RawKey {
    /// Windows' number for the keyboard.
    pub keyboard: usize,
    pub scan: u16,
    /// The code came after an `E0`, or an `E1`: another key than without.
    pub prefix: Prefix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Prefix {
    None,
    E0,
    E1,
}

/// The keys held down now: Windows repeats "pressed" while one is, and only the first counts.
#[derive(Debug, Default)]
pub struct Held(BTreeSet<RawKey>);

impl Held {
    /// `true`: just pressed.
    pub fn change(&mut self, key: RawKey, down: bool) -> bool {
        if down {
            self.0.insert(key)
        } else {
            self.0.remove(&key);
            false
        }
    }

    /// What comes next may have missed a release.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The HID usage of the key, `None` for one no keyboard light is known for.
pub fn usage(key: RawKey) -> Option<u8> {
    // From scan code 0x01 on; 0: none.
    const PLAIN: [u8; 0x58] = [
        0x29, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x2B, // Esc to Tab
        0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x28, 0xE0, // Q to Enter, Ctrl
        0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x35, 0xE1, 0x31, // A to #, Shift
        0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5, // Z to right Shift
        0x55, 0xE2, 0x2C, 0x39, // keypad *, Alt, space, caps lock
        0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x53, 0x47, // F1 to F10, the locks
        0x5F, 0x60, 0x61, 0x56, 0x5C, 0x5D, 0x5E, 0x57, 0x59, 0x5A, 0x5B, 0x62, 0x63, // keypad
        0, 0, 0x64, 0x44, 0x45, // the key beside the left Shift, F11, F12
    ];
    match key.prefix {
        Prefix::None => {
            let place = usize::from(key.scan).checked_sub(1)?;
            PLAIN.get(place).copied().filter(|&usage| usage != 0)
        }
        Prefix::E1 => (key.scan == 0x1D).then_some(0x48),
        Prefix::E0 => Some(match key.scan {
            0x1C => 0x58,
            0x1D => 0xE4,
            0x35 => 0x54,
            0x37 => 0x46,
            0x38 => 0xE6,
            0x46 => 0x48,
            0x47 => 0x4A,
            0x48 => 0x52,
            0x49 => 0x4B,
            0x4B => 0x50,
            0x4D => 0x4F,
            0x4F => 0x4D,
            0x50 => 0x51,
            0x51 => 0x4E,
            0x52 => 0x49,
            0x53 => 0x4C,
            0x5B => 0xE3,
            0x5C => 0xE7,
            0x5D => 0x65,
            _ => return None,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(scan: u16, prefix: Prefix) -> RawKey {
        RawKey {
            keyboard: 1,
            scan,
            prefix,
        }
    }

    #[test]
    fn positions_become_usages() {
        let plain = |scan| usage(key(scan, Prefix::None));
        for (scan, expected) in [
            (0x01, 0x29),
            (0x0F, 0x2B),
            (0x10, 0x14),
            (0x1C, 0x28),
            (0x1D, 0xE0),
            (0x1E, 0x04),
            (0x2A, 0xE1),
            (0x2B, 0x31),
            (0x2C, 0x1D),
            (0x36, 0xE5),
            (0x39, 0x2C),
            (0x3B, 0x3A),
            (0x44, 0x43),
            (0x47, 0x5F),
            (0x53, 0x63),
            (0x56, 0x64),
            (0x58, 0x45),
        ] {
            assert_eq!(plain(scan), Some(expected), "{scan:#x}");
        }
        assert_eq!(
            (plain(0), plain(0x54), plain(0x59), plain(0xFFFF)),
            (None, None, None, None)
        );
        assert_eq!(usage(key(0x48, Prefix::E0)), Some(0x52));
        assert_eq!(usage(key(0x1D, Prefix::E1)), Some(0x48));
        // The Shift that Windows' driver makes up around the arrows.
        assert_eq!(usage(key(0x2A, Prefix::E0)), None);
    }

    #[test]
    fn a_key_held_counts_once() {
        let mut held = Held::default();
        let a = key(0x1E, Prefix::None);
        assert!(held.change(a, true));
        assert!(!held.change(a, true));
        assert!(!held.change(a, false));
        assert!(held.change(a, true));
        held.clear();
        assert!(held.change(a, true));
    }
}
