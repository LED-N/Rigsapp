//! Checksum that ends every sector of the onboard memory.

/// CRC-16/CCITT-FALSE: polynomial 0x1021, initial value 0xFFFF, no reflection, no final XOR.
///
/// Computed bit by bit: sectors are a few hundred bytes, a lookup table would be overkill.
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    const POLYNOMIAL: u16 = 0x1021;
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ POLYNOMIAL
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// CRC stored in the last two bytes of a sector (big-endian), or `None` if the sector is too
/// short to hold one.
pub fn stored_crc(sector: &[u8]) -> Option<u16> {
    let [.., high, low] = *sector else { return None };
    Some(u16::from_be_bytes([high, low]))
}

/// Whether the CRC stored at the end of `sector` matches its content.
pub fn sector_crc_ok(sector: &[u8]) -> bool {
    match stored_crc(sector) {
        Some(stored) => crc16_ccitt(&sector[..sector.len() - 2]) == stored,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_standard_check_value() {
        // Check value of CRC-16/CCITT-FALSE, from the catalogue of parametrised CRC algorithms.
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);
        assert_eq!(crc16_ccitt(&[]), 0xFFFF);
    }

    #[test]
    fn checks_the_crc_stored_at_the_end() {
        let mut sector = b"123456789".to_vec();
        sector.extend_from_slice(&[0x29, 0xB1]);
        assert_eq!(stored_crc(&sector), Some(0x29B1));
        assert!(sector_crc_ok(&sector));
        sector[0] ^= 1;
        assert!(!sector_crc_ok(&sector));
        assert!(!sector_crc_ok(&[0x12]));
    }
}
