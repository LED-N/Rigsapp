//! Color LED effects (0x8070): lighting zones and the effects each one supports.
//!
//! In onboard mode the lighting comes from the active profile, whose LED effects use the same
//! 11-byte format (see `onboard::LedEffect`). `setZoneEffect` only changes what the zone
//! shows right now: its persistence byte is always 0, so nothing is stored.

use std::fmt;

use super::error::Error;
use super::onboard::{LED_EFFECT_LEN, LedEffect};
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_INFO: u8 = 0x0;
pub(crate) const GET_ZONE_INFO: u8 = 0x1;
pub(crate) const GET_ZONE_EFFECT_INFO: u8 = 0x2;
pub(crate) const SET_ZONE_EFFECT: u8 = 0x3;
pub(crate) const GET_ZONE_EFFECT: u8 = 0xE;

/// Last byte of setZoneEffect: 0 asks for a volatile change. Rigsapp never sends anything
/// else (Logitech's tools use 1 to also store the effect).
const PERSISTENCE_VOLATILE: u8 = 0x00;

/// Where a zone sits on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneLocation {
    Unknown,
    Primary,
    Logo,
    Left,
    Right,
    Combined,
    /// Primary zones 1 to 6 of devices with several.
    PrimaryN(u8),
    Other(u16),
}

impl From<u16> for ZoneLocation {
    fn from(value: u16) -> Self {
        match value {
            0 => Self::Unknown,
            1 => Self::Primary,
            2 => Self::Logo,
            3 => Self::Left,
            4 => Self::Right,
            5 => Self::Combined,
            // 6..=11 fit in a u8: the subtraction cannot truncate.
            6..=11 => Self::PrimaryN((value - 5) as u8),
            other => Self::Other(other),
        }
    }
}

impl fmt::Display for ZoneLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("unknown location"),
            Self::Primary => f.write_str("primary"),
            Self::Logo => f.write_str("logo"),
            Self::Left => f.write_str("left"),
            Self::Right => f.write_str("right"),
            Self::Combined => f.write_str("combined"),
            Self::PrimaryN(n) => write!(f, "primary {n}"),
            Self::Other(value) => write!(f, "location 0x{value:04X}"),
        }
    }
}

/// Effect IDs as the firmware reports them.
pub fn effect_name(id: u16) -> &'static str {
    match id {
        0x00 => "off",
        0x01 => "fixed",
        0x02 => "pulse",
        0x03 => "cycle",
        0x04 => "wave",
        0x05 => "starlight",
        0x06 => "light on press",
        0x07 => "audio visualizer",
        0x08 | 0x09 => "demo",
        0x0A => "breathing",
        0x0B => "ripple",
        0x0C => "custom",
        _ => "?",
    }
}

/// Reply to getInfo. The capability fields are kept as received (big-endian): sources
/// disagree on their byte order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedEffectsInfo {
    pub zone_count: u8,
    pub nv_capabilities: u16,
    pub ext_capabilities: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedZoneInfo {
    pub zone: u8,
    pub location: ZoneLocation,
    pub effect_count: u8,
    /// 1 = can persist, 2 = can be volatile, 3 = both.
    pub persistence: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedZoneEffectInfo {
    pub zone: u8,
    pub index: u8,
    pub effect_id: u16,
    pub capabilities: u16,
    pub default_period_ms: u16,
}

impl<T: Transport> Hidpp20Device<T> {
    /// The mouse has the newer lighting feature only: read there, never shown live.
    fn has_rgb_effects_only(&mut self) -> Result<bool, Error> {
        Ok(self.feature_index(feature::COLOR_LED_EFFECTS)?.is_none()
            && self.feature_index(feature::RGB_EFFECTS)?.is_some())
    }

    pub fn led_effects_info(&mut self) -> Result<LedEffectsInfo, Error> {
        if self.has_rgb_effects_only()? {
            return self.rgb_effects_info();
        }
        let reply = self.call(feature::COLOR_LED_EFFECTS, GET_INFO, &[])?;
        Ok(LedEffectsInfo {
            zone_count: reply.params()[0],
            nv_capabilities: reply.u16_at(1),
            ext_capabilities: reply.u16_at(3),
        })
    }

    pub fn led_zone_info(&mut self, zone: u8) -> Result<LedZoneInfo, Error> {
        if self.has_rgb_effects_only()? {
            return self.rgb_zone_info(zone);
        }
        let reply = self.call(feature::COLOR_LED_EFFECTS, GET_ZONE_INFO, &[zone])?;
        let params = reply.params();
        if params[0] != zone {
            return Err(Error::Malformed("the zone info is for another zone"));
        }
        Ok(LedZoneInfo {
            zone,
            location: reply.u16_at(1).into(),
            effect_count: params[3],
            persistence: params[4],
        })
    }

    pub fn led_zone_effect_info(&mut self, zone: u8, index: u8) -> Result<LedZoneEffectInfo, Error> {
        let reply = self.call(feature::COLOR_LED_EFFECTS, GET_ZONE_EFFECT_INFO, &[zone, index])?;
        let params = reply.params();
        if params[0] != zone || params[1] != index {
            return Err(Error::Malformed("the effect info is for another zone or effect"));
        }
        Ok(LedZoneEffectInfo {
            zone,
            index,
            effect_id: reply.u16_at(2),
            capabilities: reply.u16_at(4),
            default_period_ms: reply.u16_at(6),
        })
    }

    /// Effect currently shown by a zone (not supported by every device).
    pub fn led_zone_effect(&mut self, zone: u8) -> Result<LedEffect, Error> {
        let reply = self.call(feature::COLOR_LED_EFFECTS, GET_ZONE_EFFECT, &[zone])?;
        let params = reply.params();
        if params[0] != zone {
            return Err(Error::Malformed("the effect is for another zone"));
        }
        let bytes: [u8; LED_EFFECT_LEN] = params[1..=LED_EFFECT_LEN]
            .try_into()
            .expect("slice of LED_EFFECT_LEN bytes");
        Ok(LedEffect::decode(bytes))
    }

    /// Effect IDs `zone` accepts.
    pub fn led_zone_effect_ids(&mut self, zone: u8) -> Result<Vec<u16>, Error> {
        if self.has_rgb_effects_only()? {
            return self.rgb_zone_effect_ids(zone);
        }
        let count = self.led_zone_info(zone)?.effect_count;
        (0..count)
            .map(|index| Ok(self.led_zone_effect_info(zone, index)?.effect_id))
            .collect()
    }

    /// Shows `effect` on `zone` until the next profile switch or replug (RAM only).
    ///
    /// The zone must exist and list the effect; an unknown effect is never sent.
    pub fn set_led_zone_effect(&mut self, zone: u8, effect: &LedEffect) -> Result<(), Error> {
        if matches!(effect, LedEffect::Unknown(_)) {
            return Err(Error::Refused(
                "an effect Rigsapp does not understand cannot be sent".to_owned(),
            ));
        }
        if self.has_rgb_effects_only()? {
            return Err(Error::FeatureNotSupported(feature::COLOR_LED_EFFECTS));
        }
        let zones = self.led_effects_info()?.zone_count;
        if zone >= zones {
            return Err(Error::Refused(format!(
                "there is no lighting zone {zone} ({zones} zones)"
            )));
        }
        let bytes = effect.encode();

        let Some(index) = self
            .led_zone_effect_ids(zone)?
            .iter()
            .position(|&id| id == u16::from(bytes[0]))
            .and_then(|index| u8::try_from(index).ok())
        else {
            return Err(Error::Refused(format!(
                "lighting zone {zone} does not support \"{effect}\""
            )));
        };
        let mut params = [0; LED_EFFECT_LEN + 2];
        params[0] = zone;
        params[1] = index;
        params[2..=LED_EFFECT_LEN].copy_from_slice(&bytes[1..]);
        params[LED_EFFECT_LEN + 1] = PERSISTENCE_VOLATILE;
        self.call(feature::COLOR_LED_EFFECTS, SET_ZONE_EFFECT, &params)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};
    use crate::logitech_hidpp20::onboard::Rgb;

    #[test]
    fn reads_zones_and_effects() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8070, 0x02)
            .expect_call(0x02, 0, &[], &[0x02, 0x00, 0x01, 0x00, 0x01])
            .expect_call(0x02, 1, &[0x01], &[0x01, 0x00, 0x02, 0x04, 0x03])
            .expect_call(
                0x02,
                2,
                &[0x01, 0x03],
                &[0x01, 0x03, 0x00, 0x0A, 0x00, 0x07, 0x0F, 0xA0],
            )
            .expect_call(0x02, 0xE, &[0x01], &[0x01, 0x01, 0xFF, 0x00, 0x00]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let info = device.led_effects_info().unwrap();
        assert_eq!(
            (info.zone_count, info.nv_capabilities, info.ext_capabilities),
            (2, 1, 1)
        );
        let zone = device.led_zone_info(1).unwrap();
        assert_eq!(
            (zone.location, zone.effect_count, zone.persistence),
            (ZoneLocation::Logo, 4, 3)
        );
        let effect = device.led_zone_effect_info(1, 3).unwrap();
        assert_eq!((effect.effect_id, effect.default_period_ms), (0x0A, 4000));
        assert_eq!(effect_name(effect.effect_id), "breathing");
        assert_eq!(
            device.led_zone_effect(1).unwrap(),
            LedEffect::Fixed {
                color: Rgb::new(0xFF, 0, 0)
            }
        );
        device.transport.assert_script_done();
    }

    /// Script of the checks `set_led_zone_effect` makes on zone 1 of a two-zone device whose
    /// zone 1 lists the effect IDs `ids` (the G502 lists off, fixed, breathing 0x0A, cycle 0x03).
    fn expect_zone_checks(fake: &mut FakeTransport, ids: &[u8]) {
        let count = u8::try_from(ids.len()).unwrap();
        fake.expect_call(0x02, 0, &[], &[0x02, 0x00, 0x03, 0x00, 0x00])
            .expect_call(0x02, 1, &[0x01], &[0x01, 0x00, 0x02, count, 0x00]);
        for (index, &id) in (0..).zip(ids) {
            fake.expect_call(0x02, 2, &[0x01, index], &[0x01, index, 0x00, id]);
        }
    }

    #[test]
    fn sets_a_volatile_zone_effect() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8070, 0x02);
        expect_zone_checks(&mut fake, &[0x00, 0x01, 0x0A, 0x03]);
        // Zone, the effect's place in the zone's list (fixed: 1), its 10 parameters, then the
        // persistence byte: 0 = volatile.
        fake.expect_call(0x02, 3, &[0x01, 0x01, 0xFF, 0x80, 0x00, 0, 0, 0, 0, 0, 0, 0, 0x00], &[]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let orange = LedEffect::Fixed {
            color: Rgb::new(0xFF, 0x80, 0x00),
        };
        device.set_led_zone_effect(1, &orange).unwrap();
        device.transport.assert_script_done();
    }

    #[test]
    fn names_the_effect_by_its_place_in_the_zone_list() {
        // As on the G502 HERO: breathing (0x0A) is the third effect of the list.
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8070, 0x02);
        expect_zone_checks(&mut fake, &[0x00, 0x01, 0x0A, 0x03]);
        fake.expect_call(
            0x02,
            3,
            &[0x01, 0x02, 0x00, 0xDC, 0xFF, 0x1F, 0x40, 0x00, 0x00, 0, 0, 0, 0x00],
            &[],
        );
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let breathing = LedEffect::Breathing {
            color: Rgb::new(0x00, 0xDC, 0xFF),
            period_ms: 8000,
            brightness: crate::logitech_hidpp20::onboard::Brightness::FULL,
        };
        device.set_led_zone_effect(1, &breathing).unwrap();
        device.transport.assert_script_done();
    }

    #[test]
    fn refuses_unknown_effects_missing_zones_and_unlisted_effects() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8070, 0x02)
            .expect_call(0x02, 0, &[], &[0x02, 0x00, 0x03, 0x00, 0x00]);
        expect_zone_checks(&mut fake, &[0x00, 0x01]);
        let mut device = Hidpp20Device::new(fake, DEVICE);

        let mut ripple = [0; LED_EFFECT_LEN];
        ripple[0] = 0x0B;
        let breathing = LedEffect::Breathing {
            color: Rgb::new(1, 2, 3),
            period_ms: 4000,
            brightness: crate::logitech_hidpp20::onboard::Brightness::FULL,
        };
        for (zone, effect) in [(1, LedEffect::Unknown(ripple)), (2, LedEffect::Off), (1, breathing)] {
            let error = device.set_led_zone_effect(zone, &effect).unwrap_err();
            assert!(matches!(error, Error::Refused(_)), "{error}");
        }
        device.transport.assert_script_done();
        assert!(
            device.transport.written.iter().all(|report| report[3] >> 4 != 3),
            "setZoneEffect is never sent"
        );
    }

    #[test]
    fn checks_that_replies_match_the_request() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8070, 0x02)
            .expect_call(0x02, 1, &[0x01], &[0x00, 0x00, 0x01, 0x04, 0x03]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert!(matches!(device.led_zone_info(1), Err(Error::Malformed(_))));
        assert_eq!(ZoneLocation::from(7), ZoneLocation::PrimaryN(2));
    }
}
