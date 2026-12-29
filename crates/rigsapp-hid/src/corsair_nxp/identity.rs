//! Identity of the keyboard (field 0x01): always the first packet sent.
//!
//! ```text
//! 0      0x0E
//! 1      0x01, or 0x00 when the keyboard waits in its bootloader (no firmware running)
//! 8-9    firmware version, little-endian (0x0205 = "2.05")
//! 10-11  bootloader version, little-endian
//! 12-13  USB vendor ID, little-endian
//! 14-15  USB product ID, little-endian
//! 16     poll interval in ms (1, 2, 4, 8): the switch at the back of the K70
//! 20     device type: 0xC0 keyboard, 0xC1 mouse, 0xC2 mouse pad
//! 23     physical layout: 0 ANSI, 1 ISO, 2 ABNT, 3 JIS, 4 Dubeolsik
//! ```
//!
//! The layout is the shape of the board, not its language: a French AZERTY board says ISO.

use std::fmt;

use super::{CorsairNxpDevice, Error, Packet, STORED_SETTLE, command, field};
use crate::transport::Transport;

/// Firmware from which colours have 8 bits per channel; older ones only have 3 (9-bit
/// colours, a different packet format that Rigsapp does not implement).
const FIRST_24_BIT_FIRMWARE: u16 = 0x0120;

/// Attempts of the identity query: some keyboards answer with zeros right after power-on.
const IDENTITY_ATTEMPTS: usize = 3;

/// Shape of the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicalLayout {
    Ansi,
    Iso,
    Abnt,
    Jis,
    Dubeolsik,
    Unknown(u8),
}

impl PhysicalLayout {
    fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Ansi,
            1 => Self::Iso,
            2 => Self::Abnt,
            3 => Self::Jis,
            4 => Self::Dubeolsik,
            other => Self::Unknown(other),
        }
    }
}

impl fmt::Display for PhysicalLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ansi => f.write_str("ANSI"),
            Self::Iso => f.write_str("ISO"),
            Self::Abnt => f.write_str("ABNT"),
            Self::Jis => f.write_str("JIS"),
            Self::Dubeolsik => f.write_str("Dubeolsik (Korean)"),
            Self::Unknown(byte) => write!(f, "unknown (0x{byte:02X})"),
        }
    }
}

/// What the identity reply says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// The keyboard waits for a firmware in its bootloader.
    pub bootloader_mode: bool,
    pub firmware: u16,
    pub bootloader: u16,
    pub vendor_id: u16,
    pub product_id: u16,
    pub poll_interval_ms: u8,
    pub device_type: u8,
    pub layout: PhysicalLayout,
}

impl Identity {
    fn parse(reply: &Packet) -> Self {
        let le = |offset: usize| u16::from_le_bytes([reply[offset], reply[offset + 1]]);
        Self {
            bootloader_mode: reply[1] == 0x00,
            firmware: le(8),
            bootloader: le(10),
            vendor_id: le(12),
            product_id: le(14),
            poll_interval_ms: reply[16],
            device_type: reply[20],
            layout: PhysicalLayout::from_byte(reply[23]),
        }
    }

    /// All zeros: what some keyboards answer right after power-on.
    fn is_blank(&self) -> bool {
        self.firmware == 0 && self.vendor_id == 0 && self.product_id == 0
    }

    pub fn device_type_name(&self) -> Option<&'static str> {
        match self.device_type {
            0xC0 => Some("keyboard"),
            0xC1 => Some("mouse"),
            0xC2 => Some("mouse pad"),
            _ => None,
        }
    }

    /// Whether this is the device with that USB ID.
    pub fn is_device(&self, vendor_id: u16, product_id: u16) -> bool {
        self.vendor_id == vendor_id && self.product_id == product_id
    }
}

/// 0x0205 → "2.05", the way Corsair writes versions.
pub fn format_version(version: u16) -> String {
    let [major, minor] = version.to_be_bytes();
    format!("{major:X}.{minor:02X}")
}

impl<T: Transport> CorsairNxpDevice<T> {
    /// The keyboard's identity, read once and then remembered.
    pub fn identity(&mut self) -> Result<Identity, Error> {
        if let Some(identity) = self.identity {
            return Ok(identity);
        }
        let request = [command::READ, field::IDENTITY];
        let mut last_error = None;
        for attempt in 0..IDENTITY_ATTEMPTS {
            if attempt > 0 {
                self.pause(STORED_SETTLE);
            }
            // Byte 1 is 0x00 instead of the echoed field in bootloader mode.
            let reply = self.query(&request, |reply| {
                reply[0] == command::READ && matches!(reply[1], field::IDENTITY | 0x00) && reply[2..4] == [0, 0]
            });
            match reply.map(|reply| Identity::parse(&reply)) {
                Ok(identity) if !identity.is_blank() || identity.bootloader_mode => {
                    self.identity = Some(identity);
                    return Ok(identity);
                }
                Ok(_) => last_error = Some(Error::Malformed("the identity reply holds only zeros".to_owned())),
                Err(Error::Timeout(packet)) => last_error = Some(Error::Timeout(packet)),
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| Error::Malformed("no identity".to_owned())))
    }

    /// The identity, after checking that Rigsapp can drive this keyboard.
    pub(super) fn drivable_identity(&mut self) -> Result<Identity, Error> {
        let identity = self.identity()?;
        if identity.bootloader_mode {
            return Err(Error::Refused(
                "the keyboard is in its bootloader (no firmware running): replug it, or let iCUE repair it".to_owned(),
            ));
        }
        if identity.firmware < FIRST_24_BIT_FIRMWARE {
            return Err(Error::Refused(format!(
                "firmware {} uses 9-bit colours, which Rigsapp does not support (1.20 or later needed)",
                format_version(identity.firmware)
            )));
        }
        Ok(identity)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn reads_the_identity_once() {
        let mut transport = keyboard();
        expect_identity(&mut transport);
        let mut device = device(transport);
        let identity = device.identity().unwrap();
        assert_eq!(
            identity,
            Identity {
                bootloader_mode: false,
                firmware: 0x0205,
                bootloader: 0x0011,
                vendor_id: 0x1B1C,
                product_id: 0x1B33,
                poll_interval_ms: 1,
                device_type: 0xC0,
                layout: PhysicalLayout::Iso,
            }
        );
        assert_eq!(format_version(identity.firmware), "2.05");
        assert_eq!(identity.device_type_name(), Some("keyboard"));
        assert!(identity.is_device(0x1B1C, 0x1B33));
        // Remembered: no second request (the script would fail on it).
        assert_eq!(device.identity().unwrap(), identity);
        assert!(device.drivable_identity().is_ok());
        device.transport.assert_script_done();
    }

    #[test]
    fn retries_while_the_keyboard_answers_zeros_or_nothing() {
        let mut transport = keyboard();
        transport
            .expect(request(&[0x0E, 0x01]), vec![reply(&[0x0E, 0x01])])
            .expect(request(&[0x0E, 0x01]), vec![]);
        expect_identity(&mut transport);
        let mut device = device(transport);
        assert_eq!(device.identity().unwrap().firmware, 0x0205);
        device.transport.assert_script_done();
    }

    #[test]
    fn gives_up_after_three_attempts() {
        let mut transport = keyboard();
        for _ in 0..3 {
            transport.expect(request(&[0x0E, 0x01]), vec![reply(&[0x0E, 0x01])]);
        }
        let mut device = device(transport);
        assert!(matches!(device.identity(), Err(Error::Malformed(_))));
    }

    #[test]
    fn refuses_keyboards_it_cannot_drive() {
        let mut bootloader = K70_IDENTITY.to_vec();
        bootloader[1] = 0x00;
        let mut old = K70_IDENTITY.to_vec();
        old[8..10].copy_from_slice(&[0x19, 0x01]);
        for identity in [bootloader, old] {
            let mut transport = keyboard();
            transport.expect(request(&[0x0E, 0x01]), vec![reply(&identity)]);
            let mut device = device(transport);
            assert!(matches!(device.drivable_identity(), Err(Error::Refused(_))));
        }
    }
}
