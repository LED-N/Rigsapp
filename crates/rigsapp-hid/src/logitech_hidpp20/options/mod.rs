//! Settings a Logitech device keeps outside the onboard profiles: the wheel of an MX mouse, a
//! keyboard's backlight, a headset's sidetone… They are found by asking the device which
//! features it has, never by its model: a device Rigsapp has never heard of shows what it has.
//!
//! [`Hidpp20Device::read_options`] gives them all, [`Hidpp20Device::set_option`] changes one: a
//! value outside what the device accepts is refused before anything is sent, and the value is
//! read back. The parts of a setting Rigsapp does not know are written back as they were read.
//!
//! The function numbers and layouts come from the documentation of other projects (Solaar,
//! OpenMouse). Written and tested without any of these devices.

pub(super) mod headset;
pub(super) mod keyboard;
mod lighting;
pub(super) mod mouse;
pub(super) mod touchpad;

use std::fmt;

use super::error::Error;
use super::onboard::LedEffect;
use super::{Hidpp20Device, feature};
use crate::hyperx_headsets::models::{MICROPHONE_MUTED, PLAYBACK_MUTED};
use crate::transport::Transport;

/// What a setting accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionKind {
    /// 0 or 1.
    Switch,
    /// One of these values.
    Choice(Vec<i32>),
    Range {
        min: i32,
        max: i32,
        step: i32,
    },
    /// A lighting zone: the effect IDs it lists.
    Light(Vec<u16>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionValue {
    Number(i32),
    Light(LedEffect),
}

impl OptionValue {
    pub fn number(self) -> Option<i32> {
        match self {
            Self::Number(value) => Some(value),
            Self::Light(_) => None,
        }
    }
}

impl fmt::Display for OptionValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(value) => value.fmt(f),
            Self::Light(effect) => effect.fmt(f),
        }
    }
}

impl From<i32> for OptionValue {
    fn from(value: i32) -> Self {
        Self::Number(value)
    }
}

/// One setting of a device, as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceOption {
    /// What it is: "wheel-mode", "equalizer-3"… The same on every device that has it.
    pub id: String,
    pub kind: OptionKind,
    pub value: OptionValue,
    /// More about it: the frequency of an equalizer's band (Hz), a control's own task.
    pub detail: u32,
}

impl DeviceOption {
    pub fn new(id: impl Into<String>, kind: OptionKind, value: impl Into<OptionValue>) -> Self {
        Self {
            id: id.into(),
            kind,
            value: value.into(),
            detail: 0,
        }
    }

    pub fn switch(id: &str, on: bool) -> Self {
        Self::new(id, OptionKind::Switch, i32::from(on))
    }

    pub fn range(id: impl Into<String>, (min, max, step): (i32, i32, i32), value: i32) -> Self {
        Self::new(id, OptionKind::Range { min, max, step }, value)
    }

    pub fn choice(id: impl Into<String>, values: impl Into<Vec<i32>>, value: i32) -> Self {
        Self::new(id, OptionKind::Choice(values.into()), value)
    }

    #[must_use]
    pub fn with_detail(mut self, detail: u32) -> Self {
        self.detail = detail;
        self
    }

    /// Rigsapp gives this setting back to a device that comes back. Changing computer is an
    /// action, not a setting: done again by itself, it would send the device away.
    /// A mute neither: it would come back by surprise.
    pub fn is_remembered(&self) -> bool {
        ![CHANGE_HOST, MICROPHONE_MUTED, PLAYBACK_MUTED].contains(&self.id.as_str())
    }

    /// Whether the device takes `value` for this setting.
    pub fn accepts(&self, value: OptionValue) -> bool {
        match (&self.kind, value) {
            (OptionKind::Switch, OptionValue::Number(value)) => matches!(value, 0 | 1),
            (OptionKind::Choice(values), OptionValue::Number(value)) => values.contains(&value),
            (&OptionKind::Range { min, max, step }, OptionValue::Number(value)) => {
                (min..=max).contains(&value) && (value == max || (value - min) % step.max(1) == 0)
            }
            (OptionKind::Light(ids), OptionValue::Light(effect)) => {
                !matches!(effect, LedEffect::Unknown(_)) && ids.contains(&u16::from(effect.encode()[0]))
            }
            _ => false,
        }
    }
}

/// The computer an Easy-Switch device is on: the device leaves this one when it changes.
pub const CHANGE_HOST: &str = "change-host";

/// The settings of one feature.
struct Family<T: Transport> {
    feature: u16,
    read: fn(&mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error>,
    /// Writes one of the settings `read` gives, already checked.
    write: fn(&mut Hidpp20Device<T>, &DeviceOption, OptionValue) -> Result<(), Error>,
}

/// Every family, in the order they are shown.
fn families<T: Transport>() -> Vec<Family<T>> {
    let mut families = mouse::families();
    families.extend(keyboard::families());
    families.push(touchpad::family());
    families.extend(headset::families());
    families.push(lighting::family());
    families
}

/// The number at the end of an id ("equalizer-3").
fn suffix(id: &str) -> Result<u8, Error> {
    id.rsplit('-')
        .next()
        .and_then(|number| number.parse().ok())
        .ok_or(Error::Malformed("a setting without its number"))
}

fn number(value: OptionValue) -> Result<i32, Error> {
    value
        .number()
        .ok_or_else(|| Error::Refused("this setting takes a number".to_owned()))
}

/// One byte of a request; the value was checked against what the device accepts.
fn byte(value: i32) -> Result<u8, Error> {
    u8::try_from(value).map_err(|_| Error::Refused(format!("{value} does not fit in a byte")))
}

fn word(value: i32) -> Result<[u8; 2], Error> {
    u16::try_from(value)
        .map(u16::to_be_bytes)
        .map_err(|_| Error::Refused(format!("{value} does not fit in 16 bits")))
}

impl<T: Transport> Hidpp20Device<T> {
    /// The settings the device has, with their values now. A feature the device lists but does
    /// not answer for is left out: the others still show.
    pub fn read_options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options: Vec<DeviceOption> = Vec::new();
        for family in families() {
            if self.feature_index(family.feature)?.is_none() {
                continue;
            }
            match (family.read)(self) {
                // Two features may give the same setting (an old and a new one): the first wins.
                Ok(found) => {
                    for option in found {
                        if options.iter().all(|known| known.id != option.id) {
                            options.push(option);
                        }
                    }
                }
                Err(Error::Hidpp20 { .. } | Error::Malformed(_) | Error::FeatureNotSupported(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(options)
    }

    /// Changes one setting and returns it as the device now gives it.
    pub fn set_option(&mut self, id: &str, value: OptionValue) -> Result<DeviceOption, Error> {
        for family in families() {
            if self.feature_index(family.feature)?.is_none() {
                continue;
            }
            let options = match (family.read)(self) {
                Ok(options) => options,
                Err(Error::Hidpp20 { .. } | Error::Malformed(_) | Error::FeatureNotSupported(_)) => continue,
                Err(error) => return Err(error),
            };
            let Some(option) = options.into_iter().find(|option| option.id == id) else {
                continue;
            };
            if !option.accepts(value) {
                return Err(Error::Refused(format!(
                    "the device does not take {value:?} for \"{id}\""
                )));
            }
            // A light that is not readable shows what was asked last, not what it is: it is
            // always sent.
            if option.value == value && !matches!(value, OptionValue::Light(_)) {
                return Ok(option);
            }
            (family.write)(self, &option, value)?;
            if id == CHANGE_HOST {
                // The device is gone with it.
                return Ok(DeviceOption { value, ..option });
            }
            if family.feature == feature::COLOR_LED_EFFECTS {
                return Ok(DeviceOption { value, ..option });
            }
            let shown = (family.read)(self)?.into_iter().find(|option| option.id == id);
            return match shown {
                Some(shown) if shown.value == value => Ok(shown),
                Some(shown) => Err(Error::Refused(format!(
                    "the device keeps {:?} for \"{id}\" instead of {value:?}",
                    shown.value
                ))),
                None => Err(Error::Malformed("the setting is gone after being changed")),
            };
        }
        Err(Error::Refused(format!("this device has no setting \"{id}\"")))
    }
}

#[cfg(test)]
mod tests;
