//! The settings of these headsets, as the [`DeviceOption`]s of every Logitech device: they take
//! the same names, and are found the same way, by the features the headset lists.
//!
//! Left out: the microphone's mute (the headset has a button, and Rigsapp mutes any microphone
//! in Windows), the equalizer of the PRO X 2 (0x0636: writing it takes filter coefficients
//! computed for the headset's own processor, which cannot be checked without one) and the voice
//! effects (their values are not understood).

use super::{Centurion, feature};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use crate::transport::Transport;

/// A headset's equalizer has ten bands or so; one frame holds no more than this.
const MAX_BANDS: usize = 11;
const BAND_LEN: usize = 5;
/// The sound played, as opposed to the microphone's.
const PLAYED: u8 = 0;

/// The light's effects as the headset numbers them, and as the other Logitech devices do.
const FIXED: (u16, u16) = (0, 0x01);
const CYCLE: (u16, u16) = (1, 0x03);
const BREATHING: (u16, u16) = (3, 0x0A);
const OFF: u16 = 0x00;
/// The light's one zone.
const ZONE: u8 = 0;

struct Family<T: Transport> {
    feature: u16,
    /// The value read back is the one written. Otherwise the nearest one the headset has.
    exact: bool,
    read: fn(&mut Centurion<T>) -> Result<Vec<DeviceOption>, Error>,
    write: fn(&mut Centurion<T>, &DeviceOption, OptionValue) -> Result<(), Error>,
}

/// A feature that is only on or off: read by its function 0, written by its function 1.
macro_rules! switch_family {
    ($feature:expr, $id:expr) => {
        Family {
            feature: $feature,
            exact: true,
            read: |headset| {
                let on = byte_at(&headset.call($feature, 0, &[])?, 0)?;
                Ok(vec![DeviceOption::switch($id, on != 0)])
            },
            write: |headset, _, value| headset.call($feature, 1, &[to_byte(number(value)?)?]).map(drop),
        }
    };
}

fn families<T: Transport>() -> Vec<Family<T>> {
    vec![
        Family {
            feature: feature::SIDETONE,
            exact: false,
            read: |headset| {
                let steps = sidetone_steps(headset)?;
                let reply = headset.call(feature::SIDETONE, 0, &[])?;
                let at = if headset.version(feature::SIDETONE) >= 2 { 3 } else { 2 };
                let step = i32::from(byte_at(&reply, at)?);
                let percent = (step * 100 + (steps - 1) / 2) / (steps - 1);
                Ok(vec![DeviceOption::range("sidetone", (0, 100, 1), percent.min(100))])
            },
            write: |headset, _, value| {
                let steps = sidetone_steps(headset)?;
                let step = to_byte((number(value)? * (steps - 1) + 50) / 100)?;
                let params: &[u8] = if headset.version(feature::SIDETONE) >= 2 {
                    &[1, 0xFF, step]
                } else {
                    &[1, step]
                };
                headset.call(feature::SIDETONE, 1, params).map(drop)
            },
        },
        Family {
            feature: feature::MIX,
            exact: true,
            read: |headset| {
                let mix = byte_at(&headset.call(feature::MIX, 0, &[])?, 0)?;
                Ok(vec![DeviceOption::range("mix", (0, 255, 1), mix.into())])
            },
            write: |headset, _, value| headset.call(feature::MIX, 1, &[to_byte(number(value)?)?]).map(drop),
        },
        Family {
            feature: feature::AUTO_OFF,
            exact: true,
            read: |headset| {
                let (timers, at) = auto_off_timers(headset)?;
                Ok(vec![DeviceOption::range("auto-off", (0, 255, 1), timers[at].into())])
            },
            write: |headset, _, value| {
                let (mut timers, at) = auto_off_timers(headset)?;
                timers[at] = to_byte(number(value)?)?;
                headset.call(feature::AUTO_OFF, 1, &timers).map(drop)
            },
        },
        Family {
            feature: feature::MICROPHONE_GAIN,
            exact: true,
            read: |headset| {
                let limits = headset.call(feature::MICROPHONE_GAIN, 0, &[])?;
                let (min, max) = (signed(byte_at(&limits, 0)?), signed(byte_at(&limits, 1)?));
                let gain = signed(byte_at(&headset.call(feature::MICROPHONE_GAIN, 1, &[])?, 0)?);
                if min >= max {
                    return Ok(Vec::new());
                }
                Ok(vec![DeviceOption::range("microphone-gain", (min, max, 1), gain)])
            },
            write: |headset, _, value| {
                let gain = i8::try_from(number(value)?).map_err(|_| Error::Malformed("gain out of range"))?;
                headset.call(feature::MICROPHONE_GAIN, 2, &gain.to_be_bytes()).map(drop)
            },
        },
        switch_family!(feature::MICROPHONE_SNR, "microphone-snr"),
        Family {
            feature: feature::NOISE_REDUCTION,
            exact: true,
            read: |headset| {
                let on = byte_at(&headset.call(feature::NOISE_REDUCTION, 0, &[])?, 0)?;
                let mut options = vec![DeviceOption::switch("microphone-noise", on != 0)];
                // A headset without levels refuses.
                match headset.call(feature::NOISE_REDUCTION, 2, &[]) {
                    Ok(level) => options.push(DeviceOption::choice(
                        "microphone-noise-level",
                        [0, 1, 2, 3],
                        byte_at(&level, 0)?.into(),
                    )),
                    Err(Error::Hidpp20 { .. }) => {}
                    Err(error) => return Err(error),
                }
                Ok(options)
            },
            write: |headset, option, value| {
                let function = if option.id == "microphone-noise" { 1 } else { 3 };
                headset
                    .call(feature::NOISE_REDUCTION, function, &[to_byte(number(value)?)?])
                    .map(drop)
            },
        },
        switch_family!(feature::BATTERY_SAVER, "eco"),
        switch_family!(feature::DO_NOT_DISTURB, "do-not-disturb"),
        Family {
            feature: feature::LIGHTING,
            exact: true,
            read: read_light,
            write: write_light,
        },
        Family {
            feature: feature::EQUALIZER,
            exact: false,
            read: |headset| {
                let Some(equalizer) = Equalizer::read(headset)? else {
                    return Ok(Vec::new());
                };
                let limits = (equalizer.min, equalizer.max, 1);
                let bands = equalizer.bands.iter().enumerate();
                Ok(bands
                    .map(|(index, band)| {
                        DeviceOption::range(format!("equalizer-{index}"), limits, equalizer.gain(band))
                            .with_detail(u16::from_be_bytes([band[0], band[1]]).into())
                    })
                    .collect())
            },
            write: |headset, option, value| {
                let mut equalizer = Equalizer::read(headset)?.ok_or(Error::Malformed("the equalizer is gone"))?;
                let index = option
                    .id
                    .rsplit('-')
                    .next()
                    .and_then(|index| index.parse::<usize>().ok());
                let raw = equalizer.raw(number(value)?)?;
                let band = index
                    .and_then(|index| equalizer.bands.get_mut(index))
                    .ok_or(Error::Malformed("unknown equalizer band"))?;
                band[3..].copy_from_slice(&raw);
                // The other bands, and what is not a gain, go back as they were.
                let mut params = vec![PLAYED, equalizer.preset, 0];
                params.extend(equalizer.bands.iter().flatten());
                headset.call(feature::EQUALIZER, 2, &params).map(drop)
            },
        },
    ]
}

/// The equalizer 0x020D from its version 2: bands of 5 bytes (frequency, filter, gain), the gain
/// being a step between the lowest and the highest one.
struct Equalizer {
    min: i32,
    max: i32,
    steps: i32,
    preset: u8,
    bands: Vec<[u8; BAND_LEN]>,
}

impl Equalizer {
    fn read<T: Transport>(headset: &mut Centurion<T>) -> Result<Option<Self>, Error> {
        // The earlier versions are laid out otherwise, and their write is not documented.
        if headset.version(feature::EQUALIZER) < 2 {
            return Ok(None);
        }
        let info = headset.call(feature::EQUALIZER, 0, &[])?;
        let (min, max) = (signed(byte_at(&info, 2)?), signed(byte_at(&info, 3)?));
        let steps = i32::from(u16::from_be_bytes([byte_at(&info, 4)?, byte_at(&info, 5)?]));
        if min >= max || steps < 2 {
            return Ok(None);
        }
        let preset = byte_at(&headset.call(feature::EQUALIZER, 3, &[PLAYED])?, 0)?;
        let reply = headset.call(feature::EQUALIZER, 1, &[PLAYED, preset])?;
        // After a first byte (which sound it is); a frequency of 0 ends the list.
        let bands: Vec<[u8; BAND_LEN]> = reply
            .get(1..)
            .unwrap_or_default()
            .chunks_exact(BAND_LEN)
            .map_while(|band| <[u8; BAND_LEN]>::try_from(band).ok())
            .take_while(|band| band[..2] != [0, 0])
            .collect();
        Ok((1..=MAX_BANDS).contains(&bands.len()).then_some(Self {
            min,
            max,
            steps,
            preset,
            bands,
        }))
    }

    /// The gain of a band, to the nearest dB.
    fn gain(&self, band: &[u8; BAND_LEN]) -> i32 {
        let raw = i32::from(u16::from_be_bytes([band[3], band[4]])).min(self.steps - 1);
        let last = self.steps - 1;
        self.min + (raw * (self.max - self.min) + last / 2) / last
    }

    fn raw(&self, gain: i32) -> Result<[u8; 2], Error> {
        let span = self.max - self.min;
        let raw = ((gain - self.min) * (self.steps - 1) + span / 2) / span;
        u16::try_from(raw)
            .map(u16::to_be_bytes)
            .map_err(|_| Error::Malformed("gain out of range"))
    }
}

/// How many levels the sidetone has: asked from its version 2, one per percent before.
fn sidetone_steps<T: Transport>(headset: &mut Centurion<T>) -> Result<i32, Error> {
    if headset.version(feature::SIDETONE) < 2 {
        return Ok(101);
    }
    let steps = headset.call(feature::SIDETONE, 2, &[])?.get(2).copied().unwrap_or(0);
    Ok(if steps < 2 { 101 } else { steps.into() })
}

/// The timers as they are sent, and which one is the user's: the others go back as they were
/// (the headset refuses zeros).
fn auto_off_timers<T: Transport>(headset: &mut Centurion<T>) -> Result<(Vec<u8>, usize), Error> {
    let (len, at) = match headset.version(feature::AUTO_OFF) {
        0..=2 => (1, 0),
        3 => (2, 1),
        _ => (3, 0),
    };
    let reply = headset.call(feature::AUTO_OFF, 0, &[])?;
    let timers = reply.get(..len).ok_or(Error::Malformed("a timer is missing"))?;
    Ok((timers.to_vec(), at))
}

fn read_light<T: Transport>(headset: &mut Centurion<T>) -> Result<Vec<DeviceOption>, Error> {
    let info = headset.call(feature::LIGHTING, 1, &[ZONE])?;
    let count = usize::from(byte_at(&info, 0)?);
    let listed: Vec<u16> = info[1..]
        .chunks_exact(4)
        .take(count)
        .map(|effect| u16::from_be_bytes([effect[0], effect[1]]))
        .collect();
    let mut effects = Vec::new();
    for (own, common) in [FIXED, CYCLE, BREATHING] {
        if listed.contains(&own) {
            if common == FIXED.1 {
                effects.push(OFF);
            }
            effects.push(common);
        }
    }
    if effects.is_empty() {
        return Ok(Vec::new());
    }
    let shown = headset.call(feature::LIGHTING, 2, &[ZONE])?;
    let shown = shown.get(1..10).ok_or(Error::Malformed("an effect cut short"))?;
    let kind = OptionKind::Light(effects);
    Ok(vec![DeviceOption::new(
        "light-0",
        kind,
        OptionValue::Light(decode_effect(shown)),
    )])
}

fn write_light<T: Transport>(headset: &mut Centurion<T>, _: &DeviceOption, value: OptionValue) -> Result<(), Error> {
    let OptionValue::Light(effect) = value else {
        return Err(Error::Malformed("a light takes an effect"));
    };
    // How deep the colours of the cycle are stays as it was.
    let now = headset.call(feature::LIGHTING, 2, &[ZONE])?;
    let depth = match now.get(1..10) {
        Some(shown) if u16::from_be_bytes([shown[0], shown[1]]) == CYCLE.0 => shown[5],
        _ => 0xFF,
    };
    let effect = encode_effect(&effect, depth).ok_or(Error::Malformed("an effect the headset does not have"))?;
    let mut params = vec![ZONE];
    params.extend_from_slice(&effect);
    headset.call(feature::LIGHTING, 3, &params).map(drop)
}

/// The effect's number, then 7 bytes of its own.
fn decode_effect(bytes: &[u8]) -> LedEffect {
    let color = Rgb::from_bytes([bytes[2], bytes[3], bytes[4]]);
    let brightness = |value: u8| Brightness::percent(value).unwrap_or(Brightness::FULL);
    match u16::from_be_bytes([bytes[0], bytes[1]]) {
        id if id == FIXED.0 && color == Rgb::new(0, 0, 0) => LedEffect::Off,
        id if id == FIXED.0 => LedEffect::Fixed { color },
        id if id == CYCLE.0 => LedEffect::Cycle {
            brightness: brightness(bytes[2]),
            period_ms: u16::from_be_bytes([bytes[3], bytes[4]]),
        },
        id if id == BREATHING.0 => LedEffect::Breathing {
            color,
            brightness: brightness(bytes[5]),
            period_ms: u16::from_be_bytes([bytes[6], bytes[7]]),
        },
        // The wave, two colours: shown as an effect Rigsapp does not know.
        _ => LedEffect::Unknown([0xFF; 11]),
    }
}

fn encode_effect(effect: &LedEffect, depth: u8) -> Option<[u8; 9]> {
    let mut bytes = [0; 9];
    let id = match *effect {
        LedEffect::Off => FIXED.0,
        LedEffect::Fixed { color } => {
            bytes[2..5].copy_from_slice(&color.to_bytes());
            FIXED.0
        }
        LedEffect::Cycle { period_ms, brightness } => {
            bytes[2] = brightness.value();
            bytes[3..5].copy_from_slice(&period_ms.to_be_bytes());
            bytes[5] = depth;
            CYCLE.0
        }
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => {
            bytes[2..5].copy_from_slice(&color.to_bytes());
            bytes[5] = brightness.value();
            bytes[6..8].copy_from_slice(&period_ms.to_be_bytes());
            BREATHING.0
        }
        LedEffect::Unknown(_) => return None,
    };
    bytes[..2].copy_from_slice(&id.to_be_bytes());
    Some(bytes)
}

fn byte_at(reply: &[u8], at: usize) -> Result<u8, Error> {
    reply.get(at).copied().ok_or(Error::Malformed("an answer cut short"))
}

fn signed(byte: u8) -> i32 {
    i8::from_be_bytes([byte]).into()
}

fn number(value: OptionValue) -> Result<i32, Error> {
    value.number().ok_or(Error::Malformed("this setting takes a number"))
}

fn to_byte(value: i32) -> Result<u8, Error> {
    u8::try_from(value).map_err(|_| Error::Malformed("a value that does not fit in a byte"))
}

impl<T: Transport> Centurion<T> {
    /// The settings the headset has, with their values now. One it lists but does not answer for
    /// is left out.
    pub fn read_options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        for family in families() {
            if !self.has(family.feature) {
                continue;
            }
            match (family.read)(self) {
                Ok(found) => options.extend(found),
                Err(Error::Hidpp20 { .. } | Error::Malformed(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(options)
    }

    /// Changes one setting and returns it as the headset now gives it. The value it already has
    /// is not sent: some refuse it.
    pub fn set_option(&mut self, id: &str, value: OptionValue) -> Result<DeviceOption, Error> {
        for family in families() {
            if !self.has(family.feature) {
                continue;
            }
            let options = match (family.read)(self) {
                Ok(options) => options,
                Err(Error::Hidpp20 { .. } | Error::Malformed(_)) => continue,
                Err(error) => return Err(error),
            };
            let Some(option) = options.into_iter().find(|option| option.id == id) else {
                continue;
            };
            if !option.accepts(value) {
                return Err(Error::Refused(format!(
                    "the headset does not take {value:?} for \"{id}\""
                )));
            }
            if option.value == value {
                return Ok(option);
            }
            (family.write)(self, &option, value)?;
            let shown = (family.read)(self)?
                .into_iter()
                .find(|option| option.id == id)
                .ok_or(Error::Malformed("the setting is gone after being changed"))?;
            let taken = shown.value == value || (!family.exact && is_nearer(&shown, &option, value));
            return if taken {
                Ok(shown)
            } else {
                Err(Error::Malformed("the headset did not take the new value"))
            };
        }
        Err(Error::Refused(format!("this headset has no setting \"{id}\"")))
    }
}

/// Whether the value went towards the one asked for: a headset with few levels takes the nearest.
fn is_nearer(now: &DeviceOption, before: &DeviceOption, asked: OptionValue) -> bool {
    match (now.value.number(), before.value.number(), asked.number()) {
        (Some(now), Some(before), Some(asked)) => {
            (now - asked).abs() <= (before - asked).abs() && (now - asked).abs() < 10
        }
        _ => false,
    }
}
