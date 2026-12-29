//! The buttons of these mice: one record each, which the mouse follows by itself.

use crate::razer::Remap;

/// What each number of a button means, whatever the maker.
pub mod role {
    pub const LEFT: u8 = 1;
    pub const RIGHT: u8 = 2;
    pub const MIDDLE: u8 = 3;
    pub const BACK: u8 = 4;
    pub const FORWARD: u8 = 5;
    pub const DPI: u8 = 6;
    pub const DPI_UP: u8 = 7;
    pub const DPI_DOWN: u8 = 8;
    pub const PROFILE: u8 = 10;
    pub const TILT_LEFT: u8 = 14;
    pub const TILT_RIGHT: u8 = 15;
    pub const RIGHT_BACK: u8 = 16;
    pub const RIGHT_FORWARD: u8 = 17;
    /// The ones on the side that have no other name, from the first.
    pub const SIDE: u8 = 19;
}

pub struct Button {
    /// See [`role`].
    pub role: u8,
    /// What is read and written at once, and where the button's record is in it.
    pub place: u32,
    pub len: usize,
    pub at: usize,
    /// Its job when the mouse is new.
    pub own: Remap,
}

pub struct Buttons {
    pub list: Vec<Button>,
    /// A record, and maybe more after it; `None`: a job Rigsapp does not know.
    pub decode: fn(&[u8]) -> Option<Remap>,
    /// `None`: a job this mouse cannot do.
    pub encode: fn(Remap) -> Option<Vec<u8>>,
}

/// The modifiers of a key, for a mouse that does not tell the right ones from the left ones.
pub(super) fn left(modifiers: u8) -> u8 {
    (modifiers | modifiers >> 4) & 0x0F
}
