//! Settings of the headsets that speak HID++ 2.0 (G PRO X, G733, G535, G935): sidetone, the
//! equalizer the headset computes itself, the time before it turns off.

use super::{DeviceOption, Family, OptionValue, byte, number};
use crate::logitech_hidpp20::error::Error;
use crate::logitech_hidpp20::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const SIDETONE_GET: u8 = 0x0;
pub(crate) const SIDETONE_SET: u8 = 0x1;
pub(crate) const EQUALIZER_INFO: u8 = 0x0;
pub(crate) const EQUALIZER_BANDS: u8 = 0x1;
pub(crate) const EQUALIZER_GET: u8 = 0x2;
pub(crate) const EQUALIZER_SET: u8 = 0x3;
pub(crate) const AUTO_OFF_GET: u8 = 0x1;
pub(crate) const AUTO_OFF_SET: u8 = 0x2;

/// Bands of one reply to the list of frequencies.
const BANDS_PER_PAGE: u8 = 7;
/// The most one reply holds.
const MAX_BANDS: u8 = 15;
/// Before the gains in a write: used now, and kept by the headset.
const EQUALIZER_KEEP: u8 = 0x02;

pub(super) fn families<T: Transport>() -> Vec<Family<T>> {
    vec![
        Family {
            feature: feature::SIDETONE,
            read: |device| {
                let level = device.call(feature::SIDETONE, SIDETONE_GET, &[])?.params()[0];
                Ok(vec![DeviceOption::range(
                    "sidetone",
                    (0, 100, 1),
                    level.min(100).into(),
                )])
            },
            write: |device, _, value| {
                device
                    .call(feature::SIDETONE, SIDETONE_SET, &[byte(number(value)?)?])
                    .map(drop)
            },
        },
        Family {
            feature: feature::EQUALIZER,
            read: read_equalizer,
            write: write_equalizer,
        },
        Family {
            feature: feature::ADC_MEASUREMENT,
            read: |device| {
                // The first version only gives the battery.
                if device.feature_version(feature::ADC_MEASUREMENT)? < 2 {
                    return Ok(Vec::new());
                }
                let minutes = device.call(feature::ADC_MEASUREMENT, AUTO_OFF_GET, &[])?.params()[0];
                Ok(vec![DeviceOption::range("auto-off", (0, 255, 1), minutes.into())])
            },
            write: |device, _, value| {
                device
                    .call(feature::ADC_MEASUREMENT, AUTO_OFF_SET, &[byte(number(value)?)?])
                    .map(drop)
            },
        },
    ]
}

fn read_equalizer<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let info = device.call(feature::EQUALIZER, EQUALIZER_INFO, &[])?;
    let signed = |byte: u8| i32::from(i8::from_ne_bytes([byte]));
    let params = info.params();
    let count = params[0].min(MAX_BANDS);
    let span = i32::from(params[1]);
    let min = if params[3] == 0 { -span } else { signed(params[3]) };
    let max = if params[4] == 0 { span } else { signed(params[4]) };
    if count == 0 || min >= max {
        return Ok(Vec::new());
    }
    let mut frequencies = Vec::new();
    for first in (0..count).step_by(BANDS_PER_PAGE.into()) {
        let page = device.call(feature::EQUALIZER, EQUALIZER_BANDS, &[first])?;
        frequencies.extend((0..usize::from(BANDS_PER_PAGE)).map(|band| page.u16_at(1 + 2 * band)));
    }
    let gains = device.call(feature::EQUALIZER, EQUALIZER_GET, &[0])?;
    Ok((0..count)
        .zip(frequencies)
        .map(|(band, frequency)| {
            let gain = signed(gains.params()[usize::from(band)]).clamp(min, max);
            DeviceOption::range(format!("equalizer-{band}"), (min, max, 1), gain).with_detail(frequency.into())
        })
        .collect())
}

fn write_equalizer<T: Transport>(
    device: &mut Hidpp20Device<T>,
    option: &DeviceOption,
    value: OptionValue,
) -> Result<(), Error> {
    let band = usize::from(super::suffix(&option.id)?);
    let count = usize::from(device.call(feature::EQUALIZER, EQUALIZER_INFO, &[])?.params()[0].min(MAX_BANDS));
    let gains = device.call(feature::EQUALIZER, EQUALIZER_GET, &[0])?;
    let mut params = vec![EQUALIZER_KEEP];
    params.extend_from_slice(&gains.params()[..count]);
    let gain = i8::try_from(number(value)?).map_err(|_| Error::Malformed("gain out of range"))?;
    let [gain] = gain.to_ne_bytes();
    *params
        .get_mut(1 + band)
        .ok_or(Error::Malformed("unknown equalizer band"))? = gain;
    device.call(feature::EQUALIZER, EQUALIZER_SET, &params).map(drop)
}
