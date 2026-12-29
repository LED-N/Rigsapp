//! Profile directory (page 0): which sectors hold profiles, and which profiles are enabled.
//!
//! ```text
//! SS SS EE RR   one entry per profile: sector (BE), enabled (0 or 1), reserved
//! FF FF …       end of the list, then 0xFF padding up to the CRC
//! ```
//!
//! The profile button only cycles through enabled profiles.

use super::Sector;
use super::crc::{crc16_ccitt, sector_crc_ok};

const ENTRY_LEN: usize = 4;
const END_MARKER: u16 = 0xFFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub sector: Sector,
    pub enabled: bool,
}

/// Entries of a directory sector, up to the end marker. The two CRC bytes are never read as
/// an entry.
pub fn parse_directory(sector: &[u8]) -> Vec<DirectoryEntry> {
    let body = &sector[..sector.len().saturating_sub(2)];
    body.chunks_exact(ENTRY_LEN)
        .map(|entry| (u16::from_be_bytes([entry[0], entry[1]]), entry[2]))
        .take_while(|&(raw, _)| raw != END_MARKER)
        .map(|(raw, enabled)| DirectoryEntry {
            sector: Sector::from_raw(raw),
            enabled: enabled != 0,
        })
        .collect()
}

/// The directory sector `sector` with profile `number` (1-based, in directory order) enabled
/// or disabled, and its CRC computed again. Only that profile's "enabled" byte and the CRC
/// change; the sector must hold a valid CRC to start with (Rigsapp never builds on a sector it
/// cannot check).
pub fn with_profile_enabled(sector: &[u8], number: u8, enabled: bool) -> Result<Vec<u8>, String> {
    if !sector_crc_ok(sector) {
        return Err("the profile directory has a wrong CRC: Rigsapp will not build on it".to_owned());
    }
    let count = parse_directory(sector).len();
    let index = usize::from(number)
        .checked_sub(1)
        .filter(|&index| index < count)
        .ok_or_else(|| format!("there is no profile {number} (profiles 1 to {count})"))?;
    let mut bytes = sector.to_vec();
    bytes[index * ENTRY_LEN + 2] = u8::from(enabled);
    let body = bytes.len() - 2;
    let crc = crc16_ccitt(&bytes[..body]);
    bytes[body..].copy_from_slice(&crc.to_be_bytes());
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_directory_of_a_g502() {
        let mut sector = vec![
            0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x01, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x05,
            0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00,
        ];
        sector.resize(256, 0xFF);
        let entries = parse_directory(&sector);
        assert_eq!(entries.len(), 5);
        assert_eq!(
            entries[1],
            DirectoryEntry {
                sector: Sector::writable(2),
                enabled: true
            }
        );
        assert!(entries.iter().filter(|entry| entry.enabled).count() == 1);
    }

    #[test]
    fn stops_before_the_crc_without_end_marker() {
        let sector = [0x00, 0x01, 0x01, 0x00, 0x00, 0x02];
        assert_eq!(parse_directory(&sector).len(), 1);
        assert!(parse_directory(&[]).is_empty());
    }

    fn g502_directory() -> Vec<u8> {
        let mut sector = vec![
            0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x01, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x05,
            0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00,
        ];
        sector.resize(256, 0xFF);
        let crc = crc16_ccitt(&sector[..254]);
        sector[254..].copy_from_slice(&crc.to_be_bytes());
        sector
    }

    #[test]
    fn enables_and_disables_one_profile() {
        let before = g502_directory();
        let after = with_profile_enabled(&before, 3, true).unwrap();
        assert!(sector_crc_ok(&after));
        let enabled: Vec<bool> = parse_directory(&after).iter().map(|entry| entry.enabled).collect();
        assert_eq!(enabled, [false, true, true, false, false]);
        // Only the "enabled" byte of profile 3 and the CRC changed.
        let changed: Vec<usize> = (0..before.len()).filter(|&at| before[at] != after[at]).collect();
        assert_eq!(&changed[..1], [10]);
        assert!(changed[1..].iter().all(|&at| at >= 254), "{changed:?}");

        let back = with_profile_enabled(&after, 3, false).unwrap();
        assert_eq!(back, before);
        // Already so: the same bytes.
        assert_eq!(with_profile_enabled(&before, 2, true).unwrap(), before);
    }

    #[test]
    fn refuses_what_it_cannot_check() {
        let directory = g502_directory();
        assert!(with_profile_enabled(&directory, 0, true).is_err());
        assert!(with_profile_enabled(&directory, 6, true).is_err());
        let mut broken = directory;
        broken[3] ^= 1;
        assert!(with_profile_enabled(&broken, 1, true).unwrap_err().contains("CRC"));
    }
}
