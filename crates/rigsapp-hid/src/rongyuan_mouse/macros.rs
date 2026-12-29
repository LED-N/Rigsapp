//! Macros as the mouse keeps them: how many times to play (two bytes), then each press and
//! release with the pause after it: `code, down | ms`, or `code, down, ms (two bytes)`. Four
//! zero bytes end it.

pub const PAGE_LEN: usize = 56;
pub(super) const PAGES: u8 = 5;
/// The longest macro, less its end.
pub const MAX_LEN: usize = 252;
/// Places for macros that Rigsapp uses. How many the mouse has is not known.
pub const PLACES: u8 = 16;

/// The bit of a press, in the second byte of an event.
pub const DOWN: u8 = 0x80;
/// The code of the left button; the others follow. Below: keys, by HID usage.
pub const MOUSE: u8 = 0xF0;

/// Where the events of a stored macro end.
pub fn end(bytes: &[u8]) -> Option<usize> {
    let mut at = 2;
    loop {
        let event = bytes.get(at..at + 4)?;
        if event == [0; 4] {
            return Some(at);
        }
        at += if event[1] & !DOWN == 0 { 4 } else { 2 };
    }
}

pub(super) fn ended(bytes: &[u8]) -> bool {
    end(bytes).is_some()
}
