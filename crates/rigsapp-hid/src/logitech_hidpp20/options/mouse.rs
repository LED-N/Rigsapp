//! Settings of the mice: wheels, pointer, clicks, vibrations.

use super::{DeviceOption, Family, OptionValue, byte, number, word};
use crate::logitech_hidpp20::error::Error;
use crate::logitech_hidpp20::onboard::{LiftOff, Link};
use crate::logitech_hidpp20::{DpiList, DpiSegment, Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const SMART_SHIFT_GET: u8 = 0x0;
pub(crate) const SMART_SHIFT_SET: u8 = 0x1;
pub(crate) const SMART_SHIFT_2_CAPABILITIES: u8 = 0x0;
pub(crate) const SMART_SHIFT_2_GET: u8 = 0x1;
pub(crate) const SMART_SHIFT_2_SET: u8 = 0x2;
pub(crate) const HI_RES_SCROLLING_GET: u8 = 0x0;
pub(crate) const HI_RES_SCROLLING_SET: u8 = 0x1;
pub(crate) const WHEEL_CAPABILITIES: u8 = 0x0;
pub(crate) const WHEEL_GET: u8 = 0x1;
pub(crate) const WHEEL_SET: u8 = 0x2;
pub(crate) const THUMB_WHEEL_INFO: u8 = 0x0;
pub(crate) const THUMB_WHEEL_GET: u8 = 0x1;
pub(crate) const THUMB_WHEEL_SET: u8 = 0x2;
pub(crate) const POINTER_SPEED_GET: u8 = 0x0;
pub(crate) const POINTER_SPEED_SET: u8 = 0x1;
pub(crate) const ANGLE_SNAPPING_GET: u8 = 0x0;
pub(crate) const ANGLE_SNAPPING_SET: u8 = 0x1;
pub(crate) const MODE_STATUS_GET: u8 = 0x0;
pub(crate) const MODE_STATUS_SET: u8 = 0x1;
pub(crate) const HAPTIC_GET: u8 = 0x1;
pub(crate) const HAPTIC_SET: u8 = 0x2;
pub(crate) const FORCE_COUNT: u8 = 0x0;
pub(crate) const FORCE_INFO: u8 = 0x1;
pub(crate) const FORCE_GET: u8 = 0x2;
pub(crate) const FORCE_SET: u8 = 0x3;

/// The wheel never leaves its notches by itself.
const ALWAYS_NOTCHED: u8 = 0xFF;
const WHEEL_MODES: [i32; 2] = [1, 2];
/// Highest speed that frees the wheel, on the scale of Logitech's own software.
const WHEEL_RELEASE_MAX: i32 = 50;

const WHEEL_DIVERTED: u8 = 0x01;
const WHEEL_HIGH_RESOLUTION: u8 = 0x02;
const WHEEL_INVERTED: u8 = 0x04;
const WHEEL_CAN_INVERT: u8 = 0x08;

/// Pointer speed: 256 is the mouse's own.
const POINTER_SPEED_RANGE: (i32, i32, i32) = (18, 199, 1);

const HYBRID_SWITCHES: u8 = 0x01;
const SURFACE: u8 = 0x06;

const HAPTIC_ON: u8 = 0x01;
const HAPTIC_BATTERY_SAVING: u8 = 0x02;

const SENSOR: u8 = 0;

pub(super) fn families<T: Transport>() -> Vec<Family<T>> {
    vec![
        Family {
            feature: feature::ADJUSTABLE_DPI,
            read: read_dpi,
            write: write_dpi,
        },
        Family {
            feature: feature::EXTENDED_ADJUSTABLE_DPI,
            read: read_dpi,
            write: write_dpi,
        },
        Family {
            feature: feature::POINTER_SPEED,
            read: read_pointer_speed,
            write: write_pointer_speed,
        },
        Family {
            feature: feature::ADJUSTABLE_REPORT_RATE,
            read: read_rate,
            write: write_rate,
        },
        Family {
            feature: feature::EXTENDED_REPORT_RATE,
            read: read_rate,
            write: write_rate,
        },
        Family {
            feature: feature::SMART_SHIFT,
            read: read_smart_shift,
            write: write_smart_shift,
        },
        Family {
            feature: feature::SMART_SHIFT_2,
            read: read_smart_shift_2,
            write: write_smart_shift_2,
        },
        Family {
            feature: feature::HI_RES_WHEEL,
            read: read_wheel,
            write: write_wheel,
        },
        Family {
            feature: feature::HI_RES_SCROLLING,
            read: |device| {
                let on = device
                    .call(feature::HI_RES_SCROLLING, HI_RES_SCROLLING_GET, &[])?
                    .params()[0]
                    != 0;
                Ok(vec![DeviceOption::switch("wheel-high-resolution", on)])
            },
            write: |device, _, value| {
                let on = byte(number(value)?)?;
                device
                    .call(feature::HI_RES_SCROLLING, HI_RES_SCROLLING_SET, &[on])
                    .map(drop)
            },
        },
        Family {
            feature: feature::THUMB_WHEEL,
            read: read_thumb_wheel,
            write: write_thumb_wheel,
        },
        Family {
            feature: feature::HAPTIC,
            read: read_haptic,
            write: write_haptic,
        },
        Family {
            feature: feature::FORCE_SENSING_BUTTON,
            read: read_force,
            write: write_force,
        },
        Family {
            feature: feature::ANGLE_SNAPPING,
            read: |device| {
                let on = device.call(feature::ANGLE_SNAPPING, ANGLE_SNAPPING_GET, &[])?.params()[0] != 0;
                Ok(vec![DeviceOption::switch("angle-snapping", on)])
            },
            write: |device, _, value| {
                let on = byte(number(value)?)?;
                device
                    .call(feature::ANGLE_SNAPPING, ANGLE_SNAPPING_SET, &[on])
                    .map(drop)
            },
        },
        Family {
            feature: feature::MODE_STATUS,
            read: read_mode_status,
            write: write_mode_status,
        },
    ]
}

/// The mouse has onboard profiles: its DPI and report rate are set there, and a live value
/// would be lost at the first press of a DPI button.
fn has_profiles<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<bool, Error> {
    Ok(device.feature_index(feature::ONBOARD_PROFILES)?.is_some())
}

/// The whole span of a DPI list and its smallest step; a value between two is brought to the
/// nearest one.
fn dpi_span(list: &DpiList) -> (i32, i32, i32) {
    let mut span = (i32::MAX, 0, i32::MAX);
    for segment in list.segments() {
        let (min, max, step) = match *segment {
            DpiSegment::Value(value) => (value, value, 0),
            DpiSegment::Range { min, max, step } => (min, max, step),
        };
        span.0 = span.0.min(min.into());
        span.1 = span.1.max(max.into());
        if step != 0 {
            span.2 = span.2.min(step.into());
        }
    }
    if span.2 == i32::MAX {
        span.2 = 1;
    }
    span
}

fn dpi_option(id: &str, list: &DpiList, value: u16) -> DeviceOption {
    let only_values = list
        .segments()
        .iter()
        .all(|segment| matches!(segment, DpiSegment::Value(_)));
    if only_values {
        let values: Vec<i32> = list
            .segments()
            .iter()
            .filter_map(|segment| match *segment {
                DpiSegment::Value(value) => Some(value.into()),
                DpiSegment::Range { .. } => None,
            })
            .collect();
        return DeviceOption::choice(id, values, value.into());
    }
    DeviceOption::range(id, dpi_span(list), value.into())
}

fn read_dpi<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    if has_profiles(device)? {
        return Ok(Vec::new());
    }
    let list = device.dpi_list(SENSOR)?;
    if !device.has_extended_dpi_only()? {
        let dpi = device.sensor_dpi(SENSOR)?.current;
        return Ok(vec![dpi_option("dpi", &list, dpi)]);
    }
    let can = device.extended_dpi_capabilities(SENSOR)?;
    let now = device.extended_dpi(SENSOR)?;
    let mut options = vec![dpi_option("dpi", &list, now.x)];
    if can.vertical {
        let vertical = device.extended_dpi_list(SENSOR, 1)?;
        options.push(dpi_option("dpi-vertical", &vertical, now.y));
    }
    if let Some(lift_off) = now.lift_off.filter(|_| can.lift_off) {
        options.push(DeviceOption::choice("lift-off", [1, 2, 3], lift_off.to_wire().into()));
    }
    Ok(options)
}

fn write_dpi<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let value = number(value)?;
    let as_dpi = |value: i32| u16::try_from(value).map_err(|_| Error::Refused(format!("{value} is not a DPI")));
    if !device.has_extended_dpi_only()? {
        return device.set_sensor_dpi(SENSOR, as_dpi(value)?).map(drop);
    }
    let now = device.extended_dpi(SENSOR)?;
    match option.id.as_str() {
        "lift-off" => device.set_extended_dpi(SENSOR, now.x, now.y, LiftOff::from_wire(byte(value)?)),
        "dpi-vertical" => device.set_extended_dpi(SENSOR, now.x, as_dpi(value)?, None),
        _ => {
            let x = as_dpi(value)?;
            // Both directions stay the same while the user has not told them apart.
            let y = if now.y == now.x { x } else { now.y };
            device.set_extended_dpi(SENSOR, x, y, None)
        }
    }
}

fn read_pointer_speed<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let raw = i32::from(device.call(feature::POINTER_SPEED, POINTER_SPEED_GET, &[])?.u16_at(0));
    let percent = (raw * 100 + 128) / 256;
    Ok(vec![DeviceOption::range("pointer-speed", POINTER_SPEED_RANGE, percent)])
}

fn write_pointer_speed<T: Transport>(
    device: &mut Hidpp20Device<T>,
    _: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let raw = word((number(value)? * 256 + 50) / 100)?;
    device.call(feature::POINTER_SPEED, POINTER_SPEED_SET, &raw).map(drop)
}

fn read_rate<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    if has_profiles(device)? {
        return Ok(Vec::new());
    }
    let hertz = |interval: u8| 1000 / i32::from(interval.max(1));
    let (rates, now): (Vec<i32>, i32) = if device.feature_index(feature::ADJUSTABLE_REPORT_RATE)?.is_some() {
        let mut rates: Vec<i32> = device.report_intervals()?.iter().map(hertz).collect();
        rates.reverse();
        (rates, hertz(device.report_interval_ms()?))
    } else {
        let mut rates = device.report_rates_hz(Link::Wireless)?;
        if rates.is_empty() {
            rates = device.report_rates_hz(Link::Wired)?;
        }
        let now = device
            .live_report_rate_hz()?
            .ok_or(Error::Malformed("unknown report rate"))?;
        (rates.into_iter().map(i32::from).collect(), now.into())
    };
    Ok(vec![DeviceOption::choice("report-rate", rates, now)])
}

fn write_rate<T: Transport>(device: &mut Hidpp20Device<T>, _: &DeviceOption, value: OptionValue) -> Result<(), Error> {
    let hertz = number(value)?.max(1);
    if device.feature_index(feature::ADJUSTABLE_REPORT_RATE)?.is_some() {
        return device.set_report_interval_ms(byte(1000 / hertz)?).map(drop);
    }
    let hertz = u16::try_from(hertz).map_err(|_| Error::Refused(format!("{hertz} Hz is not a report rate")))?;
    device.set_live_report_rate_hz(hertz)
}

/// The settings both generations of the ratchet wheel share: its mode, and the speed that
/// frees it (0: never).
fn wheel_options(params: &[u8]) -> Vec<DeviceOption> {
    let release = match params[1] {
        ALWAYS_NOTCHED => 0,
        speed => i32::from(speed).min(WHEEL_RELEASE_MAX),
    };
    vec![
        DeviceOption::choice("wheel-mode", WHEEL_MODES, params[0].into()),
        DeviceOption::range("wheel-release", (0, WHEEL_RELEASE_MAX, 1), release),
    ]
}

fn release_byte(value: i32) -> Result<u8, Error> {
    if value == 0 { Ok(ALWAYS_NOTCHED) } else { byte(value) }
}

fn read_smart_shift<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let reply = device.call(feature::SMART_SHIFT, SMART_SHIFT_GET, &[])?;
    Ok(wheel_options(reply.params()))
}

fn write_smart_shift<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    // 0 leaves a value as it is: the third byte is the mouse's own default.
    let mut params = [0; 3];
    match option.id.as_str() {
        "wheel-mode" => params[0] = byte(number(value)?)?,
        _ => params[1] = release_byte(number(value)?)?,
    }
    device.call(feature::SMART_SHIFT, SMART_SHIFT_SET, &params).map(drop)
}

fn read_smart_shift_2<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let has_force = device
        .call(feature::SMART_SHIFT_2, SMART_SHIFT_2_CAPABILITIES, &[])?
        .params()[0]
        & 0x01
        != 0;
    let reply = device.call(feature::SMART_SHIFT_2, SMART_SHIFT_2_GET, &[])?;
    let mut options = wheel_options(reply.params());
    if has_force {
        options.push(DeviceOption::range(
            "wheel-force",
            (1, 100, 1),
            reply.params()[2].clamp(1, 100).into(),
        ));
    }
    Ok(options)
}

fn write_smart_shift_2<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    // The three go together: the two others are sent as the mouse has them.
    let reply = device.call(feature::SMART_SHIFT_2, SMART_SHIFT_2_GET, &[])?;
    let mut params = [reply.params()[0], reply.params()[1], reply.params()[2]];
    let value = number(value)?;
    match option.id.as_str() {
        "wheel-mode" => params[0] = byte(value)?,
        "wheel-force" => params[2] = byte(value)?,
        _ => params[1] = release_byte(value)?,
    }
    device
        .call(feature::SMART_SHIFT_2, SMART_SHIFT_2_SET, &params)
        .map(drop)
}

fn read_wheel<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let can = device.call(feature::HI_RES_WHEEL, WHEEL_CAPABILITIES, &[])?.params()[1];
    let mode = device.call(feature::HI_RES_WHEEL, WHEEL_GET, &[])?.params()[0];
    let mut options = vec![DeviceOption::switch(
        "wheel-high-resolution",
        mode & WHEEL_HIGH_RESOLUTION != 0,
    )];
    if can & WHEEL_CAN_INVERT != 0 {
        options.push(DeviceOption::switch("wheel-invert", mode & WHEEL_INVERTED != 0));
    }
    Ok(options)
}

fn with_bit(byte: u8, bit: u8, on: bool) -> u8 {
    if on { byte | bit } else { byte & !bit }
}

fn write_wheel<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let mode = device.call(feature::HI_RES_WHEEL, WHEEL_GET, &[])?.params()[0];
    let bit = if option.id == "wheel-invert" {
        WHEEL_INVERTED
    } else {
        WHEEL_HIGH_RESOLUTION
    };
    // Never sent to a program instead of Windows: with nobody listening, the wheel is dead.
    let mode = with_bit(mode, bit, number(value)? != 0) & !WHEEL_DIVERTED;
    device.call(feature::HI_RES_WHEEL, WHEEL_SET, &[mode]).map(drop)
}

fn read_thumb_wheel<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let can_invert = device.call(feature::THUMB_WHEEL, THUMB_WHEEL_INFO, &[])?.u16_at(4) & 1 != 0;
    if !can_invert {
        return Ok(Vec::new());
    }
    let inverted = device.call(feature::THUMB_WHEEL, THUMB_WHEEL_GET, &[])?.params()[1] & 1 != 0;
    Ok(vec![DeviceOption::switch("thumb-wheel-invert", inverted)])
}

fn write_thumb_wheel<T: Transport>(
    device: &mut Hidpp20Device<T>,
    _: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    // Whether it scrolls or tells its turns stays as it is.
    let diverted = device.call(feature::THUMB_WHEEL, THUMB_WHEEL_GET, &[])?.params()[0] & 1;
    device
        .call(
            feature::THUMB_WHEEL,
            THUMB_WHEEL_SET,
            &[diverted, byte(number(value)?)?],
        )
        .map(drop)
}

fn read_haptic<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let reply = device.call(feature::HAPTIC, HAPTIC_GET, &[])?;
    let (flags, level) = (reply.params()[0], reply.params()[1]);
    let level = if flags & HAPTIC_ON == 0 { 0 } else { level.min(100) };
    Ok(vec![
        DeviceOption::range("haptic", (0, 100, 1), level.into()),
        DeviceOption::switch("haptic-battery-saving", flags & HAPTIC_BATTERY_SAVING != 0),
    ])
}

fn write_haptic<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let reply = device.call(feature::HAPTIC, HAPTIC_GET, &[])?;
    let (mut flags, mut level) = (reply.params()[0], reply.params()[1]);
    let value = number(value)?;
    if option.id == "haptic" {
        flags = with_bit(flags, HAPTIC_ON, value != 0);
        // Turned off, the strength is kept for when it comes back.
        if value != 0 {
            level = byte(value)?;
        }
    } else {
        flags = with_bit(flags, HAPTIC_BATTERY_SAVING, value != 0);
    }
    device.call(feature::HAPTIC, HAPTIC_SET, &[flags, level]).map(drop)
}

fn read_force<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let count = device.call(feature::FORCE_SENSING_BUTTON, FORCE_COUNT, &[])?.params()[0];
    let mut options = Vec::new();
    for button in 0..count.min(4) {
        let info = device.call(feature::FORCE_SENSING_BUTTON, FORCE_INFO, &[button])?;
        let (changeable, default, max, min) = (info.u16_at(0) & 1 != 0, info.u16_at(2), info.u16_at(4), info.u16_at(6));
        if !changeable || min >= max {
            continue;
        }
        let now = device
            .call(feature::FORCE_SENSING_BUTTON, FORCE_GET, &[button])?
            .u16_at(0);
        options.push(
            DeviceOption::range(
                format!("press-force-{button}"),
                (min.into(), max.into(), 1),
                now.clamp(min, max).into(),
            )
            .with_detail(default.into()),
        );
    }
    Ok(options)
}

fn write_force<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let button = super::suffix(&option.id)?;
    let [high, low] = word(number(value)?)?;
    device
        .call(feature::FORCE_SENSING_BUTTON, FORCE_SET, &[button, high, low])
        .map(drop)
}

/// The surface and the kind of click of the newest G mice. Older mice have this feature for
/// their power mode only, which no source documents well enough to change.
fn read_mode_status<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    if device.feature_index(feature::EXTENDED_ADJUSTABLE_DPI)?.is_none() {
        return Ok(Vec::new());
    }
    let status = device.call(feature::MODE_STATUS, MODE_STATUS_GET, &[])?.params()[1];
    let mut options = vec![DeviceOption::choice(
        "surface",
        [0, 1, 2],
        i32::from((status & SURFACE) >> 1),
    )];
    // Buttons that measure their travel have no mechanical switch to add.
    if device.feature_index(feature::ANALOG_BUTTONS)?.is_none() {
        options.push(DeviceOption::switch("hybrid-switches", status & HYBRID_SWITCHES != 0));
    }
    Ok(options)
}

fn write_mode_status<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let value = byte(number(value)?)?;
    // The last byte says which bits change: the others stay.
    let (bits, mask) = if option.id == "surface" {
        (value << 1, SURFACE)
    } else {
        (value, HYBRID_SWITCHES)
    };
    device
        .call(feature::MODE_STATUS, MODE_STATUS_SET, &[0, bits, 0, mask])
        .map(drop)
}
