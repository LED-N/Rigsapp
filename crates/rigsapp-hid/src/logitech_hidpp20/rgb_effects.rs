//! RGB effects (0x8071): the lighting zones of newer devices, which have it instead of 0x8070.
//! Reads only: a mouse is lit through its onboard profile, which Rigsapp backs up first, and
//! what a keyboard shows while Rigsapp runs is in `live_lights.rs`.
//!
//! From the documentation of other projects (Solaar, libratbag): no such device was tried.

use super::color_led_effects::{LedEffectsInfo, LedZoneInfo};
use super::error::Error;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_INFO: u8 = 0x0;

/// "All" in getInfo: the device rather than a zone, a zone rather than an effect.
const ALL: u8 = 0xFF;

impl<T: Transport> Hidpp20Device<T> {
    pub(super) fn rgb_effects_info(&mut self) -> Result<LedEffectsInfo, Error> {
        let reply = self.call(feature::RGB_EFFECTS, GET_INFO, &[ALL, ALL, 0])?;
        Ok(LedEffectsInfo {
            zone_count: reply.params()[2],
            nv_capabilities: reply.u16_at(3),
            ext_capabilities: reply.u16_at(5),
        })
    }

    pub(super) fn rgb_zone_info(&mut self, zone: u8) -> Result<LedZoneInfo, Error> {
        let reply = self.call(feature::RGB_EFFECTS, GET_INFO, &[zone, ALL, 0])?;
        Ok(LedZoneInfo {
            zone,
            location: reply.u16_at(2).into(),
            effect_count: reply.params()[4],
            persistence: 0,
        })
    }

    /// Effect IDs `zone` accepts.
    pub(super) fn rgb_zone_effect_ids(&mut self, zone: u8) -> Result<Vec<u16>, Error> {
        let count = self.rgb_zone_info(zone)?.effect_count;
        (0..count)
            .map(|index| Ok(self.call(feature::RGB_EFFECTS, GET_INFO, &[zone, index, 0])?.u16_at(2)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::fake::{DEVICE, FakeTransport};
    use crate::logitech_hidpp20::onboard::LedEffect;
    use crate::logitech_hidpp20::{Error, Hidpp20Device, ZoneLocation};

    #[test]
    fn reads_the_zones_and_sends_no_effect() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8070, 0)
            .expect_feature_lookup(0x8071, 0x07)
            .expect_call(0x07, 0, &[0xFF, 0xFF, 0], &[0xFF, 0xFF, 0x01])
            .expect_call(0x07, 0, &[0, 0xFF, 0], &[0, 0xFF, 0x00, 0x01, 0x02])
            .expect_call(0x07, 0, &[0, 0xFF, 0], &[0, 0xFF, 0x00, 0x01, 0x02])
            .expect_call(0x07, 0, &[0, 0, 0], &[0, 0, 0x00, 0x00])
            .expect_call(0x07, 0, &[0, 1, 0], &[0, 1, 0x00, 0x01]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.led_effects_info().unwrap().zone_count, 1);
        assert_eq!(device.led_zone_info(0).unwrap().location, ZoneLocation::Primary);
        assert_eq!(device.led_zone_effect_ids(0).unwrap(), [0, 1]);
        let refused = device.set_led_zone_effect(0, &LedEffect::Off).unwrap_err();
        assert!(matches!(refused, Error::FeatureNotSupported(0x8070)), "{refused}");
        device.transport.assert_script_done();
    }
}
