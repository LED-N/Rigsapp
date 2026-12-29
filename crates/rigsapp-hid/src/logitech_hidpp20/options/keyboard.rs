//! Settings of the keyboards: function keys, backlight, keys turned off, layout, computers.

use super::{CHANGE_HOST, DeviceOption, Family, OptionValue, byte, number, word};
use crate::logitech_hidpp20::error::Error;
use crate::logitech_hidpp20::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const FN_GET: u8 = 0x0;
pub(crate) const FN_SET: u8 = 0x1;
pub(crate) const HOSTS_INFO_GET: u8 = 0x0;
pub(crate) const BACKLIGHT_GET: u8 = 0x0;
pub(crate) const BACKLIGHT_SET: u8 = 0x1;
pub(crate) const BACKLIGHT_LEVELS: u8 = 0x2;
pub(crate) const BACKLIGHT_TIMED_GET: u8 = 0x1;
pub(crate) const BACKLIGHT_TIMED_SET: u8 = 0x2;
pub(crate) const DISABLE_KEYS_CAPABILITIES: u8 = 0x0;
pub(crate) const DISABLE_KEYS_GET: u8 = 0x1;
pub(crate) const DISABLE_KEYS_SET: u8 = 0x2;
pub(crate) const PLATFORM_GET: u8 = 0x0;
pub(crate) const PLATFORM_DESCRIPTOR: u8 = 0x1;
pub(crate) const PLATFORM_SET: u8 = 0x3;
pub(crate) const DUAL_PLATFORM_GET: u8 = 0x0;
pub(crate) const DUAL_PLATFORM_SET: u8 = 0x2;
pub(crate) const HOST_GET: u8 = 0x0;
pub(crate) const HOST_SET: u8 = 0x1;
pub(crate) const RAPID_TRIGGER_GET: u8 = 0x1;
pub(crate) const RAPID_TRIGGER_SET: u8 = 0x2;
pub(crate) const KEY_PRIORITY_GET: u8 = 0x4;
pub(crate) const KEY_PRIORITY_SET: u8 = 0x5;
pub(crate) const BRIGHTNESS_INFO: u8 = 0x0;
pub(crate) const BRIGHTNESS_GET: u8 = 0x1;
pub(crate) const BRIGHTNESS_SET: u8 = 0x2;

/// "This computer", where a keyboard keeps a setting for each one.
const CURRENT_HOST: u8 = 0xFF;

/// The keys a keyboard can turn off, by their bit.
const DISABLED_KEYS: [(u8, &str); 5] = [
    (0x01, "disable-caps-lock"),
    (0x02, "disable-num-lock"),
    (0x04, "disable-scroll-lock"),
    (0x08, "disable-insert"),
    (0x10, "disable-windows"),
];

/// What the keys of the RAPID keyboards do all together; how deep each one acts is set in a table that
/// nobody has described in full.
const ANALOG_SWITCHES: [(&str, u8, u8); 2] = [
    ("rapid-trigger", RAPID_TRIGGER_GET, RAPID_TRIGGER_SET),
    ("key-priority", KEY_PRIORITY_GET, KEY_PRIORITY_SET),
];

const BACKLIGHT_OFF: i32 = 0xFF;
const BACKLIGHT_MODE_MANUAL: u8 = 3;
const BACKLIGHT_CAN_AUTO: u8 = 0x08;
const BACKLIGHT_CAN_MANUAL: u8 = 0x20;
/// Backlight durations count in steps of this many seconds.
const BACKLIGHT_STEP_S: i32 = 5;
const BACKLIGHT_DURATION: (i32, i32, i32) = (5, 600, BACKLIGHT_STEP_S);

pub(super) fn families<T: Transport>() -> Vec<Family<T>> {
    vec![
        Family {
            feature: feature::FN_INVERSION,
            read: |device| read_fn(device, feature::FN_INVERSION),
            write: |device, _, value| write_fn(device, feature::FN_INVERSION, value),
        },
        Family {
            feature: feature::NEW_FN_INVERSION,
            read: |device| read_fn(device, feature::NEW_FN_INVERSION),
            write: |device, _, value| write_fn(device, feature::NEW_FN_INVERSION, value),
        },
        Family {
            feature: feature::HOST_FN_INVERSION,
            read: read_host_fn,
            write: write_host_fn,
        },
        Family {
            feature: feature::BACKLIGHT_2,
            read: read_backlight,
            write: write_backlight,
        },
        Family {
            feature: feature::BACKLIGHT_3,
            read: |device| {
                let seconds = device.call(feature::BACKLIGHT_3, BACKLIGHT_TIMED_GET, &[])?.u16_at(0);
                Ok(vec![DeviceOption::range(
                    "backlight-time",
                    (0, 1000, 1),
                    i32::from(seconds).min(1000),
                )])
            },
            write: |device, _, value| {
                let [high, low] = word(number(value)?)?;
                device
                    .call(feature::BACKLIGHT_3, BACKLIGHT_TIMED_SET, &[high, low, 9])
                    .map(drop)
            },
        },
        Family {
            feature: feature::BRIGHTNESS_CONTROL,
            read: read_brightness,
            write: |device, _, value| {
                device
                    .call(feature::BRIGHTNESS_CONTROL, BRIGHTNESS_SET, &word(number(value)?)?)
                    .map(drop)
            },
        },
        Family {
            feature: feature::DISABLE_KEYS,
            read: read_disabled_keys,
            write: write_disabled_keys,
        },
        Family {
            feature: feature::ANALOG_KEYS,
            read: |device| {
                let mut switches = Vec::new();
                for (id, get, _) in ANALOG_SWITCHES {
                    let on = device.call(feature::ANALOG_KEYS, get, &[])?.params()[0] != 0;
                    switches.push(DeviceOption::switch(id, on));
                }
                Ok(switches)
            },
            write: |device, option, value| {
                let (_, _, set) = ANALOG_SWITCHES
                    .into_iter()
                    .find(|(id, ..)| *id == option.id)
                    .ok_or(Error::Malformed("not a switch of these keys"))?;
                device
                    .call(feature::ANALOG_KEYS, set, &[byte(number(value)?)?])
                    .map(drop)
            },
        },
        Family {
            feature: feature::MULTI_PLATFORM,
            read: read_platform,
            write: write_platform,
        },
        Family {
            feature: feature::DUAL_PLATFORM,
            read: |device| {
                let platform = device.call(feature::DUAL_PLATFORM, DUAL_PLATFORM_GET, &[])?.params()[0];
                Ok(vec![DeviceOption::choice("os-pair", [0, 1], platform.into())])
            },
            write: |device, _, value| {
                device
                    .call(feature::DUAL_PLATFORM, DUAL_PLATFORM_SET, &[byte(number(value)?)?])
                    .map(drop)
            },
        },
        Family {
            feature: feature::CHANGE_HOST,
            read: |device| {
                let reply = device.call(feature::CHANGE_HOST, HOST_GET, &[])?;
                let (count, current) = (reply.params()[0], reply.params()[1]);
                if count < 2 {
                    return Ok(Vec::new());
                }
                let hosts: Vec<i32> = (0..i32::from(count)).collect();
                Ok(vec![DeviceOption::choice(CHANGE_HOST, hosts, current.into())])
            },
            write: |device, _, value| {
                match device.call(feature::CHANGE_HOST, HOST_SET, &[byte(number(value)?)?]) {
                    // It leaves without a word.
                    Ok(_) | Err(Error::Timeout { .. }) => Ok(()),
                    Err(error) => Err(error),
                }
            },
        },
    ]
}

fn read_fn<T: Transport>(device: &mut Hidpp20Device<T>, feature: u16) -> Result<Vec<DeviceOption>, Error> {
    let on = device.call(feature, FN_GET, &[])?.params()[0] & 1 != 0;
    Ok(vec![DeviceOption::switch("fn-lock", on)])
}

fn write_fn<T: Transport>(device: &mut Hidpp20Device<T>, feature: u16, value: OptionValue) -> Result<(), Error> {
    device.call(feature, FN_SET, &[byte(number(value)?)?]).map(drop)
}

/// The computer the keyboard is on, for a setting it keeps for each one.
fn current_host<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<u8, Error> {
    if device.feature_index(feature::HOSTS_INFO)?.is_none() {
        return Ok(CURRENT_HOST);
    }
    Ok(device.call(feature::HOSTS_INFO, HOSTS_INFO_GET, &[])?.params()[3])
}

fn read_host_fn<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let host = current_host(device)?;
    let on = device.call(feature::HOST_FN_INVERSION, FN_GET, &[host])?.params()[1] & 1 != 0;
    Ok(vec![DeviceOption::switch("fn-lock", on)])
}

fn write_host_fn<T: Transport>(
    device: &mut Hidpp20Device<T>,
    _: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let host = current_host(device)?;
    device
        .call(feature::HOST_FN_INVERSION, FN_SET, &[host, byte(number(value)?)?])
        .map(drop)
}

/// The backlight as the keyboard gives it (little-endian, unlike the rest of HID++).
struct Backlight {
    enabled: u8,
    options: u8,
    supported: u8,
    level: u8,
    /// Hands away, hands near, on external power: in steps of 5 seconds.
    durations: [u16; 3],
}

impl Backlight {
    fn read<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Self, Error> {
        let reply = device.call(feature::BACKLIGHT_2, BACKLIGHT_GET, &[])?;
        let params = reply.params();
        let word = |at: usize| u16::from_le_bytes([params[at], params[at + 1]]);
        Ok(Self {
            enabled: params[0],
            options: params[1],
            supported: params[2],
            level: params[5],
            durations: [word(6), word(8), word(10)],
        })
    }

    fn mode(&self) -> u8 {
        (self.options >> 3) & 0x03
    }

    fn write<T: Transport>(&self, device: &mut Hidpp20Device<T>) -> Result<(), Error> {
        let level = if self.mode() == BACKLIGHT_MODE_MANUAL {
            self.level
        } else {
            0
        };
        let mut params = vec![self.enabled, self.options, 0xFF, level];
        for duration in self.durations {
            params.extend_from_slice(&duration.to_le_bytes());
        }
        device.call(feature::BACKLIGHT_2, BACKLIGHT_SET, &params).map(drop)
    }
}

const DURATION_IDS: [&str; 3] = ["backlight-hands-away", "backlight-hands-near", "backlight-plugged-in"];

fn read_backlight<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let now = Backlight::read(device)?;
    let mut modes = vec![BACKLIGHT_OFF];
    if now.supported & BACKLIGHT_CAN_AUTO != 0 {
        modes.push(1);
    }
    if now.supported & BACKLIGHT_CAN_MANUAL != 0 {
        modes.push(BACKLIGHT_MODE_MANUAL.into());
    }
    if modes.len() == 1 {
        modes.push(0);
    }
    let mode = if now.enabled == 0 {
        BACKLIGHT_OFF
    } else {
        now.mode().into()
    };
    if !modes.contains(&mode) {
        modes.push(mode);
    }
    let mut options = vec![DeviceOption::choice("backlight", modes, mode)];
    // The level and the durations came with version 3 of the feature.
    if device.feature_version(feature::BACKLIGHT_2)? < 3 {
        return Ok(options);
    }
    if now.supported & BACKLIGHT_CAN_MANUAL != 0 {
        let levels = device.call(feature::BACKLIGHT_2, BACKLIGHT_LEVELS, &[])?.params()[0];
        if levels > 1 {
            let max = i32::from(levels - 1);
            options.push(DeviceOption::range(
                "backlight-level",
                (0, max, 1),
                i32::from(now.level).min(max),
            ));
        }
    }
    for (id, duration) in DURATION_IDS.into_iter().zip(now.durations) {
        let seconds = i32::from(duration).saturating_mul(BACKLIGHT_STEP_S);
        let (min, max, _) = BACKLIGHT_DURATION;
        options.push(DeviceOption::range(id, BACKLIGHT_DURATION, seconds.clamp(min, max)));
    }
    Ok(options)
}

fn write_backlight<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let mut backlight = Backlight::read(device)?;
    let value = number(value)?;
    match option.id.as_str() {
        "backlight" => {
            backlight.enabled = u8::from(value != BACKLIGHT_OFF);
            if value != BACKLIGHT_OFF {
                backlight.options = (backlight.options & 0x07) | (byte(value)? << 3);
            }
        }
        "backlight-level" => {
            // A level only exists in manual mode.
            backlight.enabled = 1;
            backlight.options = (backlight.options & 0x07) | (BACKLIGHT_MODE_MANUAL << 3);
            backlight.level = byte(value)?;
        }
        id => {
            let place = DURATION_IDS
                .iter()
                .position(|known| *known == id)
                .ok_or(Error::Malformed("unknown backlight setting"))?;
            backlight.durations[place] =
                u16::try_from(value / BACKLIGHT_STEP_S).map_err(|_| Error::Malformed("duration out of range"))?;
        }
    }
    backlight.write(device)
}

fn read_brightness<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let info = device.call(feature::BRIGHTNESS_CONTROL, BRIGHTNESS_INFO, &[])?;
    let (max, min) = (i32::from(info.u16_at(0)), i32::from(info.u16_at(4)));
    if max <= min {
        return Ok(Vec::new());
    }
    let now = device.call(feature::BRIGHTNESS_CONTROL, BRIGHTNESS_GET, &[])?.u16_at(0);
    Ok(vec![DeviceOption::range(
        "brightness",
        (min, max, 1),
        i32::from(now).clamp(min, max),
    )])
}

fn read_disabled_keys<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let can = device
        .call(feature::DISABLE_KEYS, DISABLE_KEYS_CAPABILITIES, &[])?
        .params()[0];
    let now = device.call(feature::DISABLE_KEYS, DISABLE_KEYS_GET, &[])?.params()[0];
    Ok(DISABLED_KEYS
        .into_iter()
        .filter(|(bit, _)| can & bit != 0)
        .map(|(bit, id)| DeviceOption::switch(id, now & bit != 0))
        .collect())
}

fn write_disabled_keys<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let now = device.call(feature::DISABLE_KEYS, DISABLE_KEYS_GET, &[])?.params()[0];
    let (bit, _) = DISABLED_KEYS
        .into_iter()
        .find(|(_, id)| *id == option.id)
        .ok_or(Error::Malformed("unknown key"))?;
    let keys = if number(value)? != 0 { now | bit } else { now & !bit };
    device.call(feature::DISABLE_KEYS, DISABLE_KEYS_SET, &[keys]).map(drop)
}

/// Each system the keyboard knows: its number there, and the systems it stands for (a mask).
fn platforms<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<(Vec<(u8, u16)>, u8), Error> {
    let info = device.call(feature::MULTI_PLATFORM, PLATFORM_GET, &[])?;
    let (flags, count, current) = (info.params()[0], info.params()[2], info.params()[6]);
    if flags & 0x02 == 0 {
        return Ok((Vec::new(), current));
    }
    let mut known: Vec<(u8, u16)> = Vec::new();
    for index in 0..count.min(16) {
        let descriptor = device.call(feature::MULTI_PLATFORM, PLATFORM_DESCRIPTOR, &[index])?;
        let (platform, systems) = (descriptor.params()[0], descriptor.u16_at(2));
        if systems != 0 && known.iter().all(|&(number, _)| number != platform) {
            known.push((platform, systems));
        }
    }
    Ok((known, current))
}

fn read_platform<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let (platforms, current) = platforms(device)?;
    let now = platforms.iter().find(|&&(number, _)| number == current);
    let Some(&(_, systems)) = now.filter(|_| platforms.len() > 1) else {
        return Ok(Vec::new());
    };
    let values: Vec<i32> = platforms.iter().map(|&(_, systems)| systems.into()).collect();
    Ok(vec![DeviceOption::choice("os", values, systems.into())])
}

fn write_platform<T: Transport>(
    device: &mut Hidpp20Device<T>,
    _: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let wanted = number(value)?;
    let (platforms, _) = platforms(device)?;
    let &(platform, _) = platforms
        .iter()
        .find(|&&(_, systems)| i32::from(systems) == wanted)
        .ok_or(Error::Malformed("unknown system"))?;
    device
        .call(feature::MULTI_PLATFORM, PLATFORM_SET, &[CURRENT_HOST, platform])
        .map(drop)
}
