//! Data formats of the onboard memory (feature 0x8100, Onboard profiles): sector addresses,
//! CRC, profile directory, profiles, button bindings, LED effects and backups.
//!
//! Pure data: nothing here talks to a device, so every format is tested byte by byte. The
//! device functions that read and write this memory live in `onboard_profiles.rs`.
//!
//! The memory is a set of sectors of `sector_size` bytes (from the device's description),
//! each ending with a CRC. Writable memory holds the profile directory (page 0), the user
//! profiles (pages 1 to `profile_count`) and macros (higher pages); a separate ROM holds the
//! factory profiles.

mod backup;
mod binding;
mod crc;
mod directory;
mod led_effect;
mod macros;
mod profile;

use std::fmt;

pub use crate::backup_file::BackupIdentity;
pub use crate::color::Rgb;
pub use backup::{OnboardBackup, OnboardMemory, SectorData};
pub use binding::{ButtonBinding, KeyModifiers, MouseButtons, SpecialAction};
pub use crc::{crc16_ccitt, sector_crc_ok, stored_crc};
pub use directory::{DirectoryEntry, parse_directory, with_profile_enabled};
pub use led_effect::{Brightness, LED_EFFECT_LEN, LedEffect};
pub use macros::{MACRO_FORMAT, MacroOp, PlacedMacro, Span, StoredMacro, place_macro, read_macro};
pub use profile::{
    ANALOG_BUTTONS, AnalogButton, BINDING_SLOTS, BUNNY_HOP_MS, DPI_SLOT_COUNT, LED_SLOT_COUNT, LiftOff, Link, Profile,
    SUPPORTED_FORMATS, SleepDelays, rate_from_index, rate_to_index,
};

/// Onboard-memory data (from a device or a backup file) that does not have the expected shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError(String);

impl FormatError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FormatError {}

/// Address of a sector, as the device encodes it: memory type in the high byte (0 = writable,
/// 1 = ROM with the factory profiles), page in the low byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sector(u16);

impl Sector {
    /// Directory of the user profiles.
    pub const DIRECTORY: Self = Self(0x0000);
    /// Directory of the factory profiles.
    pub const ROM_DIRECTORY: Self = Self(0x0100);

    const ROM_FLAG: u16 = 0x0100;

    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Page `page` of the writable memory.
    pub const fn writable(page: u8) -> Self {
        Self(page as u16)
    }

    /// Page `page` of the ROM.
    pub const fn rom(page: u8) -> Self {
        Self(Self::ROM_FLAG | page as u16)
    }

    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Memory type: 0 for writable memory, 1 for ROM.
    pub const fn memory_type(self) -> u8 {
        self.0.to_be_bytes()[0]
    }

    pub const fn page(self) -> u8 {
        self.0.to_be_bytes()[1]
    }

    pub const fn is_rom(self) -> bool {
        self.memory_type() != 0
    }
}

impl fmt::Display for Sector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:04X}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_memory_type_and_page() {
        assert_eq!(Sector::writable(3).raw(), 0x0003);
        assert_eq!(Sector::rom(1).raw(), 0x0101);
        assert_eq!((Sector::rom(1).memory_type(), Sector::rom(1).page()), (1, 1));
        assert!(Sector::ROM_DIRECTORY.is_rom() && !Sector::DIRECTORY.is_rom());
        assert_eq!(Sector::rom(2).to_string(), "0x0102");
    }
}
