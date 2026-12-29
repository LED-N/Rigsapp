//! Lighting zones (0x8070) of a device without onboard profiles, such as a G213 or a G733: they
//! last until it is unplugged or turned off, then Rigsapp shows them again.

use super::{DeviceOption, Family, OptionKind, OptionValue};
use crate::color::Rgb;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::{Error, ZoneLocation, feature};
use crate::transport::Transport;

pub(super) fn family<T: Transport>() -> Family<T> {
    Family {
        feature: feature::COLOR_LED_EFFECTS,
        read: |device| {
            // A keyboard with a colour for each key has them all in `live_lights`.
            if device.feature_index(feature::ONBOARD_PROFILES)?.is_some() || device.has_older_key_lights()? {
                return Ok(Vec::new());
            }
            let count = device.led_effects_info()?.zone_count;
            let mut options = Vec::new();
            for zone in 0..count.min(8) {
                let ids = device.led_zone_effect_ids(zone)?;
                let location = device.led_zone_info(zone)?.location;
                // Not every device says what it shows: white stands for "unknown".
                let shown = device.led_zone_effect(zone).unwrap_or(LedEffect::Fixed {
                    color: Rgb::new(0xFF, 0xFF, 0xFF),
                });
                options.push(
                    DeviceOption::new(
                        format!("light-{zone}"),
                        OptionKind::Light(ids),
                        OptionValue::Light(shown),
                    )
                    .with_detail(location_code(location)),
                );
            }
            Ok(options)
        },
        write: |device, option, value| {
            let zone = super::suffix(&option.id)?;
            match value {
                OptionValue::Light(effect) => device.set_led_zone_effect(zone, &effect),
                OptionValue::Number(_) => Err(Error::Malformed("a light takes an effect")),
            }
        },
    }
}

/// Where the zone sits, as the device numbers it.
fn location_code(location: ZoneLocation) -> u32 {
    match location {
        ZoneLocation::Unknown => 0,
        ZoneLocation::Primary => 1,
        ZoneLocation::Logo => 2,
        ZoneLocation::Left => 3,
        ZoneLocation::Right => 4,
        ZoneLocation::Combined => 5,
        ZoneLocation::PrimaryN(n) => 5 + u32::from(n),
        ZoneLocation::Other(code) => code.into(),
    }
}
