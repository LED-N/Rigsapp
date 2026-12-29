//! The keys of an Apex Pro TKL Gen 3 as the keyboard numbers them.
//!
//! Its commands name a key by its HID usage; the profiles in its memory by its place in a table
//! (`SLOTS`). From the documentation (see the module above).

/// The usage of each place of the keyboard's own key table; 0: no key there.
#[rustfmt::skip]
pub(super) const SLOTS: [u8; 96] = [
    0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x89,
    0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31,
    0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x32, 0x28,
    0xE1, 0x64, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0x87, 0xE5,
    0xE0, 0xE3, 0xE2, 0x8B, 0x2C, 0x8A, 0x88, 0xE6, 0xE7, 0xF0, 0xE4, 0x2A, 0x00, 0x00,
    0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x49,
    0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x52, 0x50, 0x51, 0x4F, 0x00, 0xF5, 0xF6,
];

/// The places above the table: media buttons, like the last two of it.
pub(super) const ALL_SLOTS: usize = 100;

/// The first places are the magnetic switches.
pub(super) const ADJUSTABLE_SLOTS: usize = 70;

/// The screen's and the roller's buttons: the keyboard refuses other actions for them.
pub(super) fn reserved(usage: u8) -> bool {
    matches!(usage, 0xF1 | 0xF5..=0xF7 | 0xFE | 0xFF)
}

/// The usage at a place of the keyboard's table; `None`: no key, or not one of the user's.
pub(super) fn at_slot(slot: usize) -> Option<u8> {
    SLOTS.get(slot).copied().filter(|&usage| usage != 0 && !reserved(usage))
}

#[cfg(any(test, feature = "fake"))]
pub(crate) fn slot_of(usage: u8) -> Option<usize> {
    (0..SLOTS.len()).find(|&slot| at_slot(slot) == Some(usage))
}

/// Every key that can do something else than its own (91), in the keyboard's order.
pub fn rebindable() -> impl Iterator<Item = u8> {
    (0..SLOTS.len()).filter_map(at_slot)
}

/// The 68 keys whose depth is set (magnetic switches), in the keyboard's order: not the
/// function row, Esc, the arrows nor the block above them.
pub fn adjustable() -> impl Iterator<Item = u8> {
    (0..ADJUSTABLE_SLOTS).filter_map(at_slot)
}

/// The keys of a keyboard without a function row nor arrows that can do something else: those
/// above, with Esc in the corner instead of the key below it.
pub(super) fn mini() -> impl Iterator<Item = u8> {
    std::iter::once(0x29).chain(adjustable().filter(|&usage| usage != 0x35))
}

pub fn is_adjustable(usage: u8) -> bool {
    adjustable().any(|key| key == usage)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn has_the_documented_sets_of_keys() {
        let adjustable: BTreeSet<u8> = adjustable().collect();
        let documented: BTreeSet<u8> = (4..=40)
            .chain(42..=57)
            .chain([100, 240])
            .chain(135..=139)
            .chain(224..=231)
            .collect();
        assert_eq!(adjustable, documented);
        assert_eq!(adjustable.len(), 68);
        let all: BTreeSet<u8> = rebindable().collect();
        assert_eq!((all.len(), rebindable().count()), (91, 91));
        assert_eq!(mini().count(), 68);
        assert!(!is_adjustable(0x29) && !is_adjustable(0x4F), "Esc and the arrows");
    }
}
