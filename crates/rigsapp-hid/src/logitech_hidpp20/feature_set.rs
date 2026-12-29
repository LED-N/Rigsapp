//! FeatureSet (0x0001): enumeration of every feature of the device.

use std::fmt;

use super::error::Error;
use super::feature_names::feature_name;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_COUNT: u8 = 0x0;
pub(crate) const GET_FEATURE_ID: u8 = 0x1;

/// Type flags of a feature, as reported by FeatureSet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureFlags(u8);

impl FeatureFlags {
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Kept for compatibility, superseded by a newer feature.
    pub const fn obsolete(self) -> bool {
        self.0 & 0x80 != 0
    }

    /// Not meant to be used by end-user software.
    pub const fn hidden(self) -> bool {
        self.0 & 0x40 != 0
    }

    /// Engineering/test feature.
    pub const fn engineering(self) -> bool {
        self.0 & 0x20 != 0
    }

    pub const fn manufacturing_deactivatable(self) -> bool {
        self.0 & 0x10 != 0
    }

    pub const fn compliance_deactivatable(self) -> bool {
        self.0 & 0x08 != 0
    }
}

impl fmt::Display for FeatureFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let flags = [
            (self.obsolete(), "obsolete"),
            (self.hidden(), "hidden"),
            (self.engineering(), "engineering"),
            (self.manufacturing_deactivatable(), "manufacturing-deactivatable"),
            (self.compliance_deactivatable(), "compliance-deactivatable"),
        ];
        let mut separator = "";
        for (_, name) in flags.into_iter().filter(|&(set, _)| set) {
            write!(f, "{separator}{name}")?;
            separator = ", ";
        }
        Ok(())
    }
}

/// One row of the device's feature table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureEntry {
    pub index: u8,
    pub id: u16,
    pub version: u8,
    pub flags: FeatureFlags,
}

impl FeatureEntry {
    pub fn name(&self) -> Option<&'static str> {
        feature_name(self.id)
    }
}

impl<T: Transport> Hidpp20Device<T> {
    /// The complete feature table, Root (index 0) included.
    pub fn features(&mut self) -> Result<Vec<FeatureEntry>, Error> {
        // The count excludes Root: indices go from 0 (Root) to `count` included.
        let count = self.call(feature::FEATURE_SET, GET_COUNT, &[])?.params()[0];
        let mut entries = Vec::with_capacity(usize::from(count) + 1);
        for index in 0..=count {
            let reply = self.call(feature::FEATURE_SET, GET_FEATURE_ID, &[index])?;
            let params = reply.params();
            let entry = FeatureEntry {
                index,
                id: reply.u16_at(0),
                flags: FeatureFlags(params[2]),
                version: params[3],
            };
            // Later calls to these features skip the Root lookup.
            self.feature_indices.insert((self.device_index, entry.id), Some(index));
            entries.push(entry);
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    #[test]
    fn lists_every_feature_and_caches_their_indices() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x0001, 0x01)
            .expect_call(0x01, 0, &[], &[2])
            .expect_call(0x01, 1, &[0], &[0x00, 0x00, 0x00, 0x02])
            .expect_call(0x01, 1, &[1], &[0x00, 0x01, 0x00, 0x02])
            .expect_call(0x01, 1, &[2], &[0x22, 0x01, 0x60, 0x01]);
        let mut device = Hidpp20Device::new(fake, DEVICE);

        let features = device.features().unwrap();
        assert_eq!(features.len(), 3);
        assert_eq!(
            features[0],
            FeatureEntry {
                index: 0,
                id: 0x0000,
                version: 2,
                flags: FeatureFlags(0)
            }
        );
        assert_eq!(
            features[2],
            FeatureEntry {
                index: 2,
                id: 0x2201,
                version: 1,
                flags: FeatureFlags(0x60)
            }
        );
        assert_eq!(features[2].name(), Some("Adjustable DPI"));

        let flags = features[2].flags;
        assert!(flags.hidden() && flags.engineering() && !flags.obsolete());
        assert_eq!(flags.to_string(), "hidden, engineering");
        assert_eq!(features[0].flags.to_string(), "");

        // Known from the enumeration: no Root lookup is sent.
        assert_eq!(device.feature_index(0x2201).unwrap(), Some(2));
        device.transport.assert_script_done();
    }
}
