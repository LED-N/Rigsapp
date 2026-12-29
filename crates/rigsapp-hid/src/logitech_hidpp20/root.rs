//! Root feature (0x0000), always at index 0: protocol version and feature lookup.

use std::fmt;

use super::error::{Error, Hidpp10ErrorCode};
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_FEATURE: u8 = 0x0;
pub(crate) const GET_PROTOCOL_VERSION: u8 = 0x1;

/// Arbitrary byte the device must echo back in its protocol version reply.
const PING_DATA: u8 = 0x5A;

/// HID++ protocol version reported by the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolVersion {
    pub major: u8,
    pub minor: u8,
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl<T: Transport> Hidpp20Device<T> {
    /// Asks the device which HID++ version it speaks.
    ///
    /// A HID++ 1.0 device does not know this function and answers with a 1.0 "invalid
    /// sub-ID" error (0x8F), which is reported as version 1.0.
    pub fn protocol_version(&mut self) -> Result<ProtocolVersion, Error> {
        match self.call(feature::ROOT, GET_PROTOCOL_VERSION, &[0x00, 0x00, PING_DATA]) {
            Ok(reply) if reply.params()[2] == PING_DATA => Ok(ProtocolVersion {
                major: reply.params()[0],
                minor: reply.params()[1],
            }),
            Ok(_) => Err(Error::Malformed(
                "the protocol version reply does not echo the ping data",
            )),
            Err(Error::Hidpp10 {
                code: Hidpp10ErrorCode::InvalidSubId,
                ..
            }) => Ok(ProtocolVersion { major: 1, minor: 0 }),
            Err(error) => Err(error),
        }
    }

    /// Index of `feature_id`, straight from the device (`None` when unsupported).
    pub(crate) fn root_get_feature(&mut self, feature_id: u16) -> Result<Option<u8>, Error> {
        let reply = self.call(feature::ROOT, GET_FEATURE, &feature_id.to_be_bytes())?;
        let index = reply.params()[0];
        // Index 0 belongs to Root itself: for any other feature it means "not supported".
        Ok((index != 0).then_some(index))
    }

    /// Version of `feature_id` on this device (0: the first one, or one that does not say).
    pub(crate) fn feature_version(&mut self, feature_id: u16) -> Result<u8, Error> {
        let reply = self.call(feature::ROOT, GET_FEATURE, &feature_id.to_be_bytes())?;
        Ok(reply.params()[2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport, fsw, long, short};

    #[test]
    fn reads_protocol_version() {
        let mut fake = FakeTransport::new();
        fake.expect_call(0x00, 1, &[0x00, 0x00, 0x5A], &[0x04, 0x02, 0x5A]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let version = device.protocol_version().unwrap();
        assert_eq!(version, ProtocolVersion { major: 4, minor: 2 });
        assert_eq!(version.to_string(), "4.2");
    }

    #[test]
    fn reports_hidpp10_devices_as_version_1_0() {
        let mut fake = FakeTransport::new();
        fake.expect(
            long(0x00, fsw(1), &[0x00, 0x00, 0x5A]),
            vec![short(0x8F, 0x00, &[fsw(1), 0x01])],
        );
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(
            device.protocol_version().unwrap(),
            ProtocolVersion { major: 1, minor: 0 }
        );
    }

    #[test]
    fn rejects_a_ping_that_is_not_echoed() {
        let mut fake = FakeTransport::new();
        fake.expect_call(0x00, 1, &[0x00, 0x00, 0x5A], &[0x04, 0x02, 0x00]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert!(matches!(device.protocol_version(), Err(Error::Malformed(_))));
    }

    #[test]
    fn looks_features_up() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x2201, 0x0B)
            .expect_feature_lookup(0x8100, 0x00);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.feature_index(0x2201).unwrap(), Some(0x0B));
        assert_eq!(device.feature_index(0x8100).unwrap(), None);
        assert_eq!(
            device.feature_index(0x0000).unwrap(),
            Some(0x00),
            "Root needs no lookup"
        );
        device.transport.assert_script_done();
    }
}
