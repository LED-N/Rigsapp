//! Backups of the onboard memory, as text files.
//!
//! A backup holds every writable sector (profile directory, profiles, macro pages) plus the
//! ROM sectors for reference, and enough about the device to refuse restoring it elsewhere.
//! It is written by hand as TOML, sector bytes in hexadecimal, and read back with the `toml`
//! crate (its serializer is left out: the format is small and fixed).
//!
//! ```toml
//! format = 1
//! device = "Logitech G502 HERO"
//! usb_id = "046D:C08B"
//! …
//! [[sector]]
//! address = 0x0001
//! data = """
//! 01 01 00 B0 04 60 09 80 0C 00 19 00 00 FF FF FF
//! …"""
//! ```

use std::fmt::Write as _;

use serde::Deserialize;

use super::{FormatError, Sector};
use crate::backup_file::{BackupIdentity, parse_hex, write_hex_block};
use crate::logitech_hidpp20::OnboardDescription;

const FORMAT_VERSION: u32 = 1;

/// The content of one sector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectorData {
    pub sector: Sector,
    pub bytes: Vec<u8>,
}

/// Everything read from a device's onboard memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardMemory {
    pub description: OnboardDescription,
    /// Writable sectors first (0 to `sector_count - 1`), then the ROM sectors that could be read.
    pub sectors: Vec<SectorData>,
}

impl OnboardMemory {
    pub fn sector(&self, sector: Sector) -> Option<&[u8]> {
        self.sectors
            .iter()
            .find(|data| data.sector == sector)
            .map(|data| data.bytes.as_slice())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardBackup {
    pub identity: BackupIdentity,
    pub memory: OnboardMemory,
}

/// Layout of the file, for deserialization. `deny_unknown_fields`: a typo is an error.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupFile {
    format: u32,
    device: String,
    usb_id: String,
    unit_id: Option<String>,
    firmware: Option<String>,
    created: String,
    memory_model: u8,
    profile_format: u8,
    macro_format: u8,
    profile_count: u8,
    rom_profile_count: u8,
    button_count: u8,
    sector_count: u8,
    sector_size: u16,
    mechanical_layout: u8,
    connector: u8,
    sector: Vec<SectorEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SectorEntry {
    address: u16,
    data: String,
}

impl OnboardBackup {
    pub fn to_text(&self) -> String {
        let description = &self.memory.description;
        let mut text = String::new();
        // `write!` into a `String` cannot fail: the results are deliberately ignored.
        let _ = writeln!(
            text,
            "# Rigsapp backup of a device's onboard memory (profiles and macros)."
        );
        let _ = writeln!(text, "# Restore it with: rigsapp-cli memory restore <this file>");
        let _ = writeln!(text, "format = {FORMAT_VERSION}");
        self.identity.write_toml(&mut text);
        let _ = writeln!(text, "memory_model = {}", description.memory_model);
        let _ = writeln!(text, "profile_format = {}", description.profile_format);
        let _ = writeln!(text, "macro_format = {}", description.macro_format);
        let _ = writeln!(text, "profile_count = {}", description.profile_count);
        let _ = writeln!(text, "rom_profile_count = {}", description.profile_count_oob);
        let _ = writeln!(text, "button_count = {}", description.button_count);
        let _ = writeln!(text, "sector_count = {}", description.sector_count);
        let _ = writeln!(text, "sector_size = {}", description.sector_size);
        let _ = writeln!(text, "mechanical_layout = 0x{:02X}", description.mechanical_layout);
        let _ = writeln!(text, "connector = {}", description.connector);
        for data in &self.memory.sectors {
            let _ = writeln!(text, "\n[[sector]]");
            let _ = writeln!(text, "address = 0x{:04X}", data.sector.raw());
            write_hex_block(&mut text, "data", &data.bytes);
        }
        text
    }

    pub fn from_text(text: &str) -> Result<Self, FormatError> {
        let file: BackupFile =
            toml::from_str(text).map_err(|error| FormatError::new(format!("not a Rigsapp backup: {error}")))?;
        if file.format != FORMAT_VERSION {
            return Err(FormatError::new(format!(
                "backup format {} is not supported (expected {FORMAT_VERSION})",
                file.format
            )));
        }
        let identity =
            BackupIdentity::from_fields(file.device, &file.usb_id, file.unit_id, file.firmware, file.created)
                .map_err(FormatError::new)?;
        let mut sectors: Vec<SectorData> = Vec::with_capacity(file.sector.len());
        for entry in &file.sector {
            let sector = Sector::from_raw(entry.address);
            if sectors.iter().any(|data| data.sector == sector) {
                return Err(FormatError::new(format!("sector {sector} appears twice")));
            }
            let bytes = parse_hex(&entry.data).map_err(|what| FormatError::new(format!("sector {sector}: {what}")))?;
            if bytes.len() != usize::from(file.sector_size) {
                return Err(FormatError::new(format!(
                    "sector {sector} holds {} bytes instead of {}",
                    bytes.len(),
                    file.sector_size
                )));
            }
            sectors.push(SectorData { sector, bytes });
        }
        Ok(Self {
            identity,
            memory: OnboardMemory {
                description: OnboardDescription {
                    memory_model: file.memory_model,
                    profile_format: file.profile_format,
                    macro_format: file.macro_format,
                    profile_count: file.profile_count,
                    profile_count_oob: file.rom_profile_count,
                    button_count: file.button_count,
                    sector_count: file.sector_count,
                    sector_size: file.sector_size,
                    mechanical_layout: file.mechanical_layout,
                    connector: file.connector,
                },
                sectors,
            },
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const G502_BACKUP: &str = include_str!("testdata/g502-hero-sample.toml");

    pub(crate) fn g502_backup() -> OnboardBackup {
        OnboardBackup::from_text(G502_BACKUP).expect("valid test backup")
    }

    #[test]
    fn reads_a_real_backup() {
        let backup = g502_backup();
        assert_eq!(backup.identity.device, "Logitech G502 HERO");
        assert_eq!(
            (backup.identity.vendor_id, backup.identity.product_id),
            (0x046D, 0xC08B)
        );
        let description = backup.memory.description;
        assert_eq!((description.profile_format, description.sector_size), (2, 256));
        assert_eq!(backup.memory.sectors.len(), 16 + 6);
        assert!(backup.memory.sector(Sector::writable(5)).is_some());
        assert!(backup.memory.sector(Sector::rom(5)).is_some());
    }

    #[test]
    fn writes_what_it_reads() {
        let backup = g502_backup();
        let text = backup.to_text();
        assert_eq!(OnboardBackup::from_text(&text), Ok(backup));
    }

    #[test]
    fn escapes_strings() {
        let mut backup = g502_backup();
        backup.identity.device = "Mouse \"Pro\" \\ 2".to_owned();
        let text = backup.to_text();
        assert_eq!(
            OnboardBackup::from_text(&text).unwrap().identity.device,
            backup.identity.device
        );
    }

    #[test]
    fn rejects_damaged_backups() {
        let short_sector = G502_BACKUP.replacen("FF FF E5 DA", "FF FF E5", 1);
        let bad_hex = G502_BACKUP.replacen("FF FF E5 DA", "FF FF E5 DG", 1);
        let duplicate = G502_BACKUP.replacen("address = 0x0001", "address = 0x0000", 1);
        let typo = G502_BACKUP.replacen("sector_size", "sectorsize", 1);
        let future = G502_BACKUP.replacen("format = 1", "format = 2", 1);
        let bad_usb_id = G502_BACKUP.replacen("046D:C08B", "046D-C08B", 1);
        for text in [short_sector, bad_hex, duplicate, typo, future, bad_usb_id] {
            assert_ne!(text, G502_BACKUP, "the test edit must apply");
            assert!(OnboardBackup::from_text(&text).is_err());
        }
    }
}
