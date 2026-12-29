//! What a macro or a text is for Windows: keys by their scan codes, as a keyboard sends them
//! (games read those), media keys by their virtual keys, the mouse, and characters. No Win32
//! here: `hands.rs` sends them.

use rigsapp_core::macros::Step;

/// One event of a keyboard or a mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    /// A key by its place: its code in set 1, `extended` for those behind an `E0`.
    Key { scan: u8, extended: bool, down: bool },
    /// A key by its Windows virtual key.
    Virtual { key: u8, down: bool },
    /// A mouse button: 1 left, 2 right, 3 wheel, 4 back, 5 forward.
    Button { button: u8, down: bool },
    /// Notches of the wheel, up above 0.
    Wheel { by: i8 },
    /// One UTF-16 unit, whatever the keyboard's layout.
    Character { unit: u16, down: bool },
}

const VK_TAB: u8 = 0x09;
const VK_RETURN: u8 = 0x0D;
const VK_PAUSE: u8 = 0x13;

/// `None`: a pause, or a key Windows has no code for.
pub fn of(step: Step) -> Option<Stroke> {
    match step {
        // Its scan code comes in several parts, which Windows does not take from a program.
        Step::Key { usage: 0x48, down } => Some(Stroke::Virtual { key: VK_PAUSE, down }),
        Step::Key { usage, down } => {
            let code = scan_code(usage)?;
            Some(Stroke::Key {
                scan: (code & 0xFF) as u8,
                extended: code > 0xFF,
                down,
            })
        }
        Step::Button { button, down } => Some(Stroke::Button { button, down }),
        Step::Media { usage, down } => media_key(usage).map(|key| Stroke::Virtual { key, down }),
        Step::Wheel { by } => Some(Stroke::Wheel { by }),
        Step::Wait { .. } => None,
    }
}

/// What writing `text` takes.
pub fn text(text: &str) -> Vec<Stroke> {
    let mut strokes = Vec::new();
    for unit in text.replace("\r\n", "\n").encode_utf16() {
        let key = match unit {
            0x0A => Some(VK_RETURN),
            0x09 => Some(VK_TAB),
            _ => None,
        };
        for down in [true, false] {
            strokes.push(match key {
                Some(key) => Stroke::Virtual { key, down },
                None => Stroke::Character { unit, down },
            });
        }
    }
    strokes
}

/// HID usage to scan code of set 1, `0xE0xx` for the extended keys (Microsoft's "USB HID to
/// PS/2 scan code translation table").
pub fn scan_code(usage: u8) -> Option<u16> {
    /// 0x04 (A) to 0x47 (Scroll Lock).
    const MAIN: [u16; 68] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, // A-P
        0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C, // Q-Z
        0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, // 1-0
        0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, // Enter to \
        0x2B, 0x27, 0x28, 0x29, 0x33, 0x34, 0x35, 0x3A, // # to Caps Lock
        0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, // F1-F12
        0xE037, 0x46, // Print Screen, Scroll Lock
    ];
    /// 0x49 (Insert) to 0x65 (Menu).
    const RIGHT: [u16; 29] = [
        0xE052, 0xE047, 0xE049, 0xE053, 0xE04F, 0xE051, // Insert to Page Down
        0xE04D, 0xE04B, 0xE050, 0xE048, // arrows: right, left, down, up
        0x45, 0xE035, 0x37, 0x4A, 0x4E, 0xE01C, // keypad: Num Lock to Enter
        0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49, 0x52, 0x53, // 1-9, 0, .
        0x56, 0xE05D, // the ISO key, Menu
    ];
    const FAR: [u16; 12] = [
        0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x76, // F13-F24
    ];
    const MODIFIERS: [u16; 8] = [0x1D, 0x2A, 0x38, 0xE05B, 0xE01D, 0x36, 0xE038, 0xE05C];
    let at = |table: &[u16], first: u8| table.get(usize::from(usage - first)).copied();
    match usage {
        0x04..=0x47 => at(&MAIN, 0x04),
        0x49..=0x65 => at(&RIGHT, 0x49),
        0x67 => Some(0x59),
        0x68..=0x73 => at(&FAR, 0x68),
        0x85 => Some(0x7E),
        0x87 => Some(0x73),
        0x88 => Some(0x70),
        0x89 => Some(0x7D),
        0x8A => Some(0x79),
        0x8B => Some(0x7B),
        0xE0..=0xE7 => at(&MODIFIERS, 0xE0),
        _ => None,
    }
}

/// HID consumer usage to Windows' virtual key.
fn media_key(usage: u16) -> Option<u8> {
    Some(match usage {
        0xE2 => 0xAD,
        0xEA => 0xAE,
        0xE9 => 0xAF,
        0xB5 => 0xB0,
        0xB6 => 0xB1,
        0xB7 => 0xB2,
        0xCD | 0xB0 | 0xB1 => 0xB3,
        0x18A => 0xB4,
        0x183 => 0xB5,
        0x194 => 0xB6,
        0x192 => 0xB7,
        0x221 => 0xAA,
        0x223 => 0xAC,
        0x224 => 0xA6,
        0x225 => 0xA7,
        0x226 => 0xA9,
        0x227 => 0xA8,
        0x22A => 0xAB,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(usage: u8) -> Option<(u8, bool)> {
        match of(Step::Key { usage, down: true })? {
            Stroke::Key { scan, extended, .. } => Some((scan, extended)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn keys_have_the_codes_of_their_place() {
        for (usage, wanted) in [
            (0x04, (0x1E, false)), // A
            (0x1D, (0x2C, false)), // Z
            (0x27, (0x0B, false)), // 0
            (0x28, (0x1C, false)), // Enter
            (0x39, (0x3A, false)), // Caps Lock
            (0x45, (0x58, false)), // F12
            (0x47, (0x46, false)), // Scroll Lock
            (0x4E, (0x51, true)),  // Page Down
            (0x52, (0x48, true)),  // up
            (0x58, (0x1C, true)),  // the keypad's Enter
            (0x63, (0x53, false)), // the keypad's dot
            (0x64, (0x56, false)), // < on an ISO keyboard
            (0x65, (0x5D, true)),  // Menu
            (0x73, (0x76, false)), // F24
            (0xE0, (0x1D, false)),
            (0xE6, (0x38, true)), // Alt Gr
        ] {
            assert_eq!(key(usage), Some(wanted), "0x{usage:02X}");
        }
        assert_eq!(key(0x66), None);
        assert_eq!(key(0xA0), None);
        let pause = Step::Key {
            usage: 0x48,
            down: false,
        };
        assert_eq!(of(pause), Some(Stroke::Virtual { key: 0x13, down: false }));
        assert_eq!(of(Step::Wait { ms: 5 }), None);
        let volume = Step::Media {
            usage: 0xE9,
            down: true,
        };
        assert_eq!(of(volume), Some(Stroke::Virtual { key: 0xAF, down: true }));
    }

    #[test]
    fn a_text_is_written_whatever_the_layout() {
        let strokes = text("é\r\n");
        let unit = u16::try_from(u32::from('é')).unwrap();
        assert_eq!(
            strokes,
            [
                Stroke::Character { unit, down: true },
                Stroke::Character { unit, down: false },
                Stroke::Virtual { key: 0x0D, down: true },
                Stroke::Virtual { key: 0x0D, down: false },
            ]
        );
        // Outside the basic plane: two units, each pressed and released.
        assert_eq!(text("👍").len(), 4);
    }
}
