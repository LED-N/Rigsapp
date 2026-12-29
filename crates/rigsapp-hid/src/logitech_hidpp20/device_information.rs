//! Device Information / firmware versions (0x0003).

use std::fmt;

use super::error::Error;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_DEVICE_INFO: u8 = 0x0;
pub(crate) const GET_FW_INFO: u8 = 0x1;

/// What a firmware entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareType {
    MainApplication,
    Bootloader,
    Hardware,
    Other(u8),
}

impl From<u8> for FirmwareType {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::MainApplication,
            1 => Self::Bootloader,
            2 => Self::Hardware,
            other => Self::Other(other),
        }
    }
}

impl fmt::Display for FirmwareType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MainApplication => f.write_str("main application"),
            Self::Bootloader => f.write_str("bootloader"),
            Self::Hardware => f.write_str("hardware"),
            Self::Other(value) => write!(f, "entity type {value}"),
        }
    }
}

/// One firmware entity (application, bootloader, hardware revision…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareEntity {
    pub index: u8,
    pub kind: FirmwareType,
    /// Short firmware name, e.g. "U1".
    pub prefix: String,
    /// Version number and revision, BCD-encoded: shown in hexadecimal they read as decimal.
    pub number: u8,
    pub revision: u8,
    pub build: u16,
    /// Whether this entity is the one currently running.
    pub active: bool,
    pub transport_pid: u16,
}

impl FirmwareEntity {
    /// Version in Logitech's usual `NN.RR.BBBBB` form, e.g. `71.01.B0021`.
    pub fn version(&self) -> String {
        format!("{:02X}.{:02X}.B{:04X}", self.number, self.revision, self.build)
    }
}

impl fmt::Display for FirmwareEntity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.prefix.is_empty() {
            f.write_str(&self.version())
        } else {
            write!(f, "{} {}", self.prefix, self.version())
        }
    }
}

impl<T: Transport> Hidpp20Device<T> {
    /// Every firmware entity of the device.
    pub fn firmware_entities(&mut self) -> Result<Vec<FirmwareEntity>, Error> {
        let count = self.call(feature::DEVICE_INFORMATION, GET_DEVICE_INFO, &[])?.params()[0];
        // Collecting an iterator of `Result`s into `Result<Vec<_>, _>` stops at the first error.
        (0..count).map(|index| self.firmware_entity(index)).collect()
    }

    /// Serial-like ID of this unit, in hexadecimal (bytes 1-4 of getDeviceInfo, from feature
    /// version 1); `None` when the device leaves it blank.
    pub fn unit_id(&mut self) -> Result<Option<String>, Error> {
        let reply = self.call(feature::DEVICE_INFORMATION, GET_DEVICE_INFO, &[])?;
        let id = &reply.params()[1..5];
        if id.iter().all(|&byte| byte == 0x00) || id.iter().all(|&byte| byte == 0xFF) {
            return Ok(None);
        }
        Ok(Some(id.iter().map(|byte| format!("{byte:02X}")).collect()))
    }

    /// The device's own product IDs, one for each way it connects (Bluetooth, receiver, cable):
    /// behind a receiver, whose USB ID is the receiver's, they tell the model.
    pub fn product_ids(&mut self) -> Result<Vec<u16>, Error> {
        let reply = self.call(feature::DEVICE_INFORMATION, GET_DEVICE_INFO, &[])?;
        // One bit for each connection: two of Bluetooth, the receiver, the cable. Their IDs
        // follow in this order, without a gap.
        let count = (reply.params()[6] & 0x0F).count_ones().min(3) as usize;
        Ok((0..count)
            .map(|index| reply.u16_at(7 + 2 * index))
            .filter(|&id| id != 0)
            .collect())
    }

    pub fn firmware_entity(&mut self, index: u8) -> Result<FirmwareEntity, Error> {
        let reply = self.call(feature::DEVICE_INFORMATION, GET_FW_INFO, &[index])?;
        let params = reply.params();
        let prefix = String::from_utf8_lossy(&params[1..4])
            .trim_end_matches(['\0', ' '])
            .to_owned();
        Ok(FirmwareEntity {
            index,
            kind: params[0].into(),
            prefix,
            number: params[4],
            revision: params[5],
            build: reply.u16_at(6),
            active: params[8] & 0x01 != 0,
            transport_pid: reply.u16_at(9),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    #[test]
    fn reads_firmware_entities() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x0003, 0x03)
            .expect_call(0x03, 0, &[], &[2])
            .expect_call(
                0x03,
                1,
                &[0],
                &[0x00, b'U', b'1', b' ', 0x71, 0x01, 0x00, 0x21, 0x01, 0xC0, 0x8B],
            )
            .expect_call(
                0x03,
                1,
                &[1],
                &[0x01, b'B', b'L', 0x00, 0x05, 0x02, 0x00, 0x10, 0x00, 0xC0, 0x8B],
            );
        let mut device = Hidpp20Device::new(fake, DEVICE);

        let entities = device.firmware_entities().unwrap();
        assert_eq!(
            entities[0],
            FirmwareEntity {
                index: 0,
                kind: FirmwareType::MainApplication,
                prefix: "U1".to_owned(),
                number: 0x71,
                revision: 0x01,
                build: 0x0021,
                active: true,
                transport_pid: 0xC08B,
            }
        );
        assert_eq!(entities[0].to_string(), "U1 71.01.B0021");
        assert_eq!(entities[1].kind, FirmwareType::Bootloader);
        assert_eq!(entities[1].prefix, "BL");
        assert!(!entities[1].active);
        device.transport.assert_script_done();
    }
}
