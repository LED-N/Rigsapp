//! The settings of a Logitech device between the devices' crate and the local channel. No Win32
//! here.

use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use rigsapp_ipc::logitech::{DeviceSetting, SettingKind, SettingValue};

use crate::mouse::{effect_kinds, led_effect, lighting};

pub fn shown(option: &DeviceOption) -> DeviceSetting {
    let kind = match (&option.kind, option.value) {
        (OptionKind::Switch, OptionValue::Number(value)) => SettingKind::Switch { on: value != 0 },
        (OptionKind::Choice(values), OptionValue::Number(value)) => SettingKind::Choice {
            values: values.clone(),
            value,
        },
        (&OptionKind::Range { min, max, step }, OptionValue::Number(value)) => {
            SettingKind::Range { min, max, step, value }
        }
        (OptionKind::Light(ids), OptionValue::Light(effect)) => SettingKind::Light {
            effects: effect_kinds(Some(ids)),
            effect: lighting(Some(effect)),
        },
        _ => SettingKind::Unknown,
    };
    DeviceSetting {
        setting: option.id.clone(),
        detail: option.detail,
        kind,
    }
}

pub fn asked(value: &SettingValue) -> Result<OptionValue, String> {
    Ok(match value {
        SettingValue::Number(value) => OptionValue::Number(*value),
        SettingValue::Light(effect) => OptionValue::Light(led_effect(effect)?),
    })
}
