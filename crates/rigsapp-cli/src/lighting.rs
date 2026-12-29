//! `rate` and `led`: report rate and lighting.

use rigsapp_core::device_db::LedZoneSpec;
use rigsapp_devices::mouse::{self, Edit};
use rigsapp_hid::logitech_hidpp20::onboard::{Brightness, LED_SLOT_COUNT, LedEffect, Rgb};
use rigsapp_hid::logitech_hidpp20::{effect_name, format_rate};

use crate::args::{Args, Persistence};
use crate::device::{OpenDevice, dynamic_lighting_summary, optional, print_field, warn_about_dynamic_lighting};
use crate::memory::{OnboardState, onboard_option};
use crate::writes::write_and_apply;
use crate::{CliResult, usage_error};

/// Period of animated effects when none is given (what G HUB wrote on the user's mouse).
const DEFAULT_PERIOD_MS: u16 = 8000;
/// Accepted animation periods.
const PERIOD_RANGE_MS: std::ops::RangeInclusive<u16> = 1000..=20000;

pub fn rate(device: &mut OpenDevice, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let requested = onboard_option(&mut args)?;
    let persistence = args.persistence();
    match args.positionals()?.as_slice() {
        ["get"] => rate_get(device, requested),
        ["set", hz] => {
            let interval = parse_rate(hz)?;
            match persistence {
                Persistence::Ram if requested.is_none() => rate_set_live(device, interval),
                Persistence::Ram => Err("--ram changes the live rate: it does not take --onboard".into()),
                Persistence::Permanent => rate_set_permanent(device, requested, interval),
            }
        }
        _ => Err(usage_error()),
    }
}

/// Permanent change, written to the profile in the onboard memory.
fn rate_set_permanent(device: &mut OpenDevice, requested: Option<u8>, interval: u8) -> CliResult {
    let number = OnboardState::read(&mut device.hidpp)?.resolve(requested)?;
    if let Some(after) = write_and_apply(device, number, &[Edit::ReportInterval(interval)])? {
        print_field(&format!("Profile {number}"), format_rate(after.report_interval_ms()));
    }
    Ok(())
}

/// "1000", "1000hz" or "1000 Hz" → interval in ms (1000 Hz = 1 ms … 125 Hz = 8 ms).
pub fn parse_rate(text: &str) -> Result<u8, String> {
    let digits = text.trim().trim_end_matches(['h', 'H', 'z', 'Z']).trim();
    let invalid = || format!("invalid report rate: {text} (expected 1000, 500, 250 or 125)");
    let hz: f64 = digits.parse().map_err(|_| invalid())?;
    (1..=8u8)
        .find(|&interval| (1000.0 / f64::from(interval) - hz).abs() < 1.0)
        .ok_or_else(invalid)
}

fn rate_get(device: &mut OpenDevice, requested: Option<u8>) -> CliResult {
    let hidpp = &mut device.hidpp;
    if let Some(current) = optional(hidpp.report_interval_ms())? {
        print_field("Report rate", format!("{} (live)", format_rate(current)));
        print_field("Supported", hidpp.report_intervals()?);
    }
    if optional(hidpp.onboard_mode())?.is_some() {
        let state = OnboardState::read(hidpp)?;
        let number = state.resolve(requested)?;
        let profile = state.read_profile(hidpp, number)?;
        print_field(
            &format!("Profile {number}"),
            format!(
                "{} (stored in internal memory)",
                format_rate(profile.report_interval_ms())
            ),
        );
    }
    Ok(())
}

fn rate_set_live(device: &mut OpenDevice, interval: u8) -> CliResult {
    let shown = mouse::set_live_report_interval(&mut device.hidpp, interval)?;
    print_field(
        "Report rate",
        format!("{} (read back from the device)", format_rate(shown)),
    );
    println!();
    println!("Temporary change: nothing was written to the device's memory. The active profile's");
    println!("rate comes back on a profile switch or a replug.");
    Ok(())
}

pub fn led(device: &mut OpenDevice, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let requested = onboard_option(&mut args)?;
    let persistence = args.persistence();
    match args.positionals()?.as_slice() {
        ["get"] => led_get(device, requested),
        ["set", zone, effect @ ..] => {
            let zones = resolve_zones(device, zone)?;
            let effect = parse_effect(effect)?;
            match persistence {
                Persistence::Ram if requested.is_none() => led_set_live(device, &zones, &effect),
                Persistence::Ram => Err("--ram changes the live lighting: it does not take --onboard".into()),
                Persistence::Permanent => led_set_permanent(device, requested, &zones, &effect),
            }
        }
        _ => Err(usage_error()),
    }
}

/// Permanent change, written to the LED slots of the profile in the onboard memory.
fn led_set_permanent(
    device: &mut OpenDevice,
    requested: Option<u8>,
    zones: &[LedZoneSpec],
    effect: &LedEffect,
) -> CliResult {
    let slots = zones
        .iter()
        .map(|zone| {
            zone.profile_slot
                .map(|slot| (zone.id.clone(), usize::from(slot)))
                .ok_or_else(|| format!("zone {} has no LED slot in the onboard profiles", zone.id))
        })
        .collect::<Result<Vec<(String, usize)>, String>>()?;
    warn_about_dynamic_lighting(device);
    let number = OnboardState::read(&mut device.hidpp)?.resolve(requested)?;
    let edits: Vec<Edit> = slots
        .iter()
        .map(|&(_, slot)| Edit::Lighting { slot, effect: *effect })
        .collect();
    if let Some(after) = write_and_apply(device, number, &edits)? {
        for (id, slot) in &slots {
            if let Some(stored) = after.led(*slot) {
                print_field(id, format!("{stored} (profile {number})"));
            }
        }
    }
    Ok(())
}

/// `logo`, `dpi`… from the device file, or `all`.
pub fn resolve_zones(device: &OpenDevice, name: &str) -> Result<Vec<LedZoneSpec>, String> {
    if name.eq_ignore_ascii_case("all") {
        return Ok(device.spec.leds.clone());
    }
    device.spec.led(name).cloned().map(|zone| vec![zone]).ok_or_else(|| {
        let known: Vec<&str> = device.spec.leds.iter().map(|led| led.id.as_str()).collect();
        format!("unknown lighting zone \"{name}\" (zones: {}, all)", known.join(", "))
    })
}

/// `off` | `fixed RRGGBB` | `breathing RRGGBB [ms] [%]` | `cycle [ms] [%]`.
pub fn parse_effect(words: &[&str]) -> Result<LedEffect, String> {
    let period = |word: Option<&&str>| -> Result<u16, String> {
        let Some(word) = word else { return Ok(DEFAULT_PERIOD_MS) };
        let value: u16 = word
            .trim_end_matches("ms")
            .parse()
            .map_err(|_| format!("invalid period: {word} (milliseconds)"))?;
        if PERIOD_RANGE_MS.contains(&value) {
            Ok(value)
        } else {
            Err(format!(
                "period {value} ms out of range ({} to {} ms)",
                PERIOD_RANGE_MS.start(),
                PERIOD_RANGE_MS.end()
            ))
        }
    };
    let brightness = |word: Option<&&str>| -> Result<Brightness, String> {
        let Some(word) = word else { return Ok(Brightness::FULL) };
        word.trim_end_matches('%')
            .parse::<u8>()
            .ok()
            .and_then(Brightness::percent)
            .ok_or_else(|| format!("invalid brightness: {word} (1 to 100 %)"))
    };
    let color = |word: Option<&&str>| -> Result<Rgb, String> {
        word.ok_or_else(|| "missing colour (RRGGBB)".to_owned())?.parse::<Rgb>()
    };
    let effect = match words {
        ["off"] => LedEffect::Off,
        ["fixed", rest @ ..] if rest.len() == 1 => LedEffect::Fixed {
            color: color(rest.first())?,
        },
        ["breathing", rest @ ..] if (1..=3).contains(&rest.len()) => LedEffect::Breathing {
            color: color(rest.first())?,
            period_ms: period(rest.get(1))?,
            brightness: brightness(rest.get(2))?,
        },
        ["cycle", rest @ ..] if rest.len() <= 2 => LedEffect::Cycle {
            period_ms: period(rest.first())?,
            brightness: brightness(rest.get(1))?,
        },
        _ => {
            return Err(
                "expected an effect: off | fixed RRGGBB | breathing RRGGBB [ms] [%] | cycle [ms] [%]".to_owned(),
            );
        }
    };
    Ok(effect)
}

fn led_set_live(device: &mut OpenDevice, zones: &[LedZoneSpec], effect: &LedEffect) -> CliResult {
    warn_about_dynamic_lighting(device);
    let shown = mouse::set_live_lighting(&mut device.hidpp, zones, effect)?;
    for (zone, shown) in zones.iter().zip(shown) {
        match shown {
            Some(shown) => print_field(&zone.id, format!("{shown} (read back from the device)")),
            None => print_field(&zone.id, effect),
        }
    }
    println!();
    println!("Temporary change: nothing was written to the device's memory. The active profile's");
    println!("lighting comes back on a profile switch or a replug.");
    Ok(())
}

fn led_get(device: &mut OpenDevice, requested: Option<u8>) -> CliResult {
    let hidpp = &mut device.hidpp;
    if let Some(info) = optional(hidpp.led_effects_info())? {
        print_field(
            "Zones",
            format!(
                "{} (NV capabilities 0x{:04X}, extended capabilities 0x{:04X})",
                info.zone_count, info.nv_capabilities, info.ext_capabilities
            ),
        );
        for zone in 0..info.zone_count {
            let zone_info = hidpp.led_zone_info(zone)?;
            let name = device
                .spec
                .leds
                .iter()
                .find(|led| led.zone == zone)
                .map_or_else(String::new, |led| format!("{} = ", led.id));
            let mut effects = Vec::new();
            for index in 0..zone_info.effect_count {
                let effect = hidpp.led_zone_effect_info(zone, index)?;
                effects.push(format!(
                    "{}:{} (id 0x{:02X}, caps 0x{:04X}, {} ms)",
                    effect.index,
                    effect_name(effect.effect_id),
                    effect.effect_id,
                    effect.capabilities,
                    effect.default_period_ms
                ));
            }
            print_field(
                &format!("Zone {zone}"),
                format!(
                    "{name}{}, persistence 0x{:02X}, {} effects",
                    zone_info.location, zone_info.persistence, zone_info.effect_count
                ),
            );
            for effect in effects {
                print_field("", effect);
            }
            match hidpp.led_zone_effect(zone) {
                Ok(effect) => print_field("", format!("now showing: {effect}")),
                Err(error) => print_field("", format!("now showing: not readable ({error})")),
            }
        }
    }
    if optional(hidpp.onboard_mode())?.is_some() {
        let state = OnboardState::read(hidpp)?;
        let number = state.resolve(requested)?;
        let profile = state.read_profile(hidpp, number)?;
        for slot in 0..LED_SLOT_COUNT {
            if let Some(effect) = profile.led(slot) {
                let name = device
                    .spec
                    .leds
                    .iter()
                    .find(|led| led.profile_slot.map(usize::from) == Some(slot))
                    .map_or_else(|| format!("slot {slot}"), |led| led.id.clone());
                let label = if slot == 0 {
                    format!("Profile {number}")
                } else {
                    String::new()
                };
                print_field(&label, format!("{name}: {effect}"));
            }
        }
    }
    if let Some(count) = optional(hidpp.indicator_count())? {
        for index in 0..count {
            let info = hidpp.indicator_info(index)?;
            let label = if index == 0 { "Indicators" } else { "" };
            print_field(
                label,
                format!(
                    "{}: {}, {} LED(s), modes 0x{:04X}",
                    index, info.kind, info.physical_count, info.modes
                ),
            );
        }
        let software = hidpp.indicators_under_software_control()?;
        print_field(
            "",
            format!("driven by {}", if software { "software" } else { "the firmware" }),
        );
    }
    print_field(
        "Windows",
        format!("Dynamic Lighting {}", dynamic_lighting_summary(device)),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_report_rates() {
        assert_eq!(parse_rate("1000"), Ok(1));
        assert_eq!(parse_rate("500Hz"), Ok(2));
        assert_eq!(parse_rate("125 hz"), Ok(8));
        assert_eq!(parse_rate("333"), Ok(3));
        assert!(parse_rate("2000").is_err());
        assert!(parse_rate("fast").is_err());
    }

    #[test]
    fn parses_effects() {
        assert_eq!(parse_effect(&["off"]), Ok(LedEffect::Off));
        assert_eq!(
            parse_effect(&["fixed", "FF8000"]),
            Ok(LedEffect::Fixed {
                color: Rgb::new(0xFF, 0x80, 0x00)
            })
        );
        assert_eq!(
            parse_effect(&["breathing", "00dcff", "4000", "50%"]),
            Ok(LedEffect::Breathing {
                color: Rgb::new(0x00, 0xDC, 0xFF),
                period_ms: 4000,
                brightness: Brightness::percent(50).unwrap()
            })
        );
        assert_eq!(
            parse_effect(&["cycle"]),
            Ok(LedEffect::Cycle {
                period_ms: DEFAULT_PERIOD_MS,
                brightness: Brightness::FULL
            })
        );
        for bad in [
            &["fixed"][..],
            &["fixed", "red"],
            &["cycle", "50"],
            &["cycle", "4000", "0"],
            &["breathing", "FF0000", "4000", "50", "x"],
            &["rainbow"],
        ] {
            assert!(parse_effect(bad).is_err(), "{bad:?}");
        }
    }
}
