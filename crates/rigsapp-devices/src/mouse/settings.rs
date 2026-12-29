//! The settings only newer Logitech mice keep in their profiles (a report rate for each
//! connection, a vertical DPI, a lift-off distance, buttons that measure how far they are
//! pressed…), as a list of [`DeviceOption`]s: the same shape as the settings a device keeps
//! outside its profiles, so that whoever shows them needs to know none of them.

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::logitech_hidpp20::onboard::{
    ANALOG_BUTTONS, BUNNY_HOP_MS, ButtonBinding, LiftOff, Link, MouseButtons, Profile,
};
use rigsapp_hid::logitech_hidpp20::options::DeviceOption;

use super::edit::{AnalogPart, Edit, Limits};
use crate::Error;

const LINKS: [(&str, Link); 2] = [("wireless-rate", Link::Wireless), ("wired-rate", Link::Wired)];
const LIFT_OFF: &str = "lift-off";
const BUNNY_HOP: &str = "bunny-hop";
/// Followed by the DPI slot, from 1.
const DPI_VERTICAL: &str = "dpi-vertical-";
const BUTTONS: [&str; ANALOG_BUTTONS] = ["left", "right"];

/// What `profile` holds of these settings, with what the mouse accepts.
pub fn profile_settings(profile: &Profile, limits: &Limits) -> Vec<DeviceOption> {
    let mut settings = Vec::new();
    if let Some(most) = limits.analog {
        for (button, name) in BUTTONS.into_iter().enumerate() {
            let Some(now) = profile.analog_button(button) else {
                continue;
            };
            let trigger = if now.rapid_trigger_on { now.rapid_trigger } else { 0 };
            for (part, min, max, value) in [
                ("click-point", 1, most.click_point, now.click_point),
                ("rapid-trigger", 0, most.rapid_trigger, trigger),
                ("haptics", 0, most.haptics, now.haptics),
            ] {
                settings.push(DeviceOption::range(
                    format!("{name}-{part}"),
                    (min, max.into(), 1),
                    i32::from(value),
                ));
            }
        }
    }
    for (id, link) in LINKS {
        let rates = limits.rates(link);
        if let Some(hertz) = profile.report_rate_hz(link)
            && rates.len() > 1
        {
            let values: Vec<i32> = rates.iter().copied().map(i32::from).collect();
            settings.push(DeviceOption::choice(id, values, hertz.into()));
        }
    }
    if let Some(distance) = profile.lift_off()
        && limits.lift_off
    {
        let values = LiftOff::ALL.map(|distance| i32::from(distance.to_wire()));
        settings.push(DeviceOption::choice(LIFT_OFF, values, distance.to_wire().into()));
    }
    if let (Some(slots), Some(list)) = (profile.dpi_y_slots(), &limits.dpi_vertical) {
        let (min, max) = (list.nearest(0), list.nearest(u16::MAX));
        for (slot, (y, x)) in slots.into_iter().zip(profile.dpi_slots()).enumerate() {
            let (Some(y), Some(x)) = (y, x) else { break };
            settings.push(
                DeviceOption::range(
                    format!("{DPI_VERTICAL}{}", slot + 1),
                    (min.into(), max.into(), 1),
                    i32::from(y),
                )
                .with_detail(x.into()),
            );
        }
    }
    if let Some(ms) = profile.bunny_hop_ms() {
        settings.push(DeviceOption::range(
            BUNNY_HOP,
            (0, i32::from(*BUNNY_HOP_MS.end()), 10),
            ms.map_or(0, i32::from),
        ));
    }
    settings
}

/// The change that gives setting `id` this value. A DPI or a time between two the mouse takes
/// becomes the nearest one; whether it has the setting is checked when the change is made.
pub fn setting_edit(limits: &Limits, id: &str, value: i32) -> Result<Edit, Error> {
    let unknown = || Error::Message(format!("this mouse has no setting \"{id}\""));
    let out_of_range = |_| Error::Message(format!("{value} is out of range for \"{id}\""));
    if let Some((_, link)) = LINKS.into_iter().find(|(known, _)| *known == id) {
        let hertz = u16::try_from(value).map_err(out_of_range)?;
        return Ok(Edit::ReportRate { link, hertz });
    }
    if let Some(slot) = id.strip_prefix(DPI_VERTICAL) {
        let slot: usize = slot.parse().map_err(|_| unknown())?;
        let dpi = u16::try_from(value).map_err(out_of_range)?;
        return Ok(Edit::DpiVertical {
            slot: slot.checked_sub(1).ok_or_else(unknown)?,
            dpi: limits.dpi_vertical.as_ref().ok_or_else(unknown)?.nearest(dpi),
        });
    }
    let byte = u8::try_from(value);
    match id {
        LIFT_OFF => {
            let distance = LiftOff::from_wire(byte.map_err(out_of_range)?);
            return Ok(Edit::LiftOff(distance.ok_or_else(unknown)?));
        }
        BUNNY_HOP => {
            let ms = u16::try_from(value).map_err(out_of_range)?;
            let (min, max) = (*BUNNY_HOP_MS.start(), *BUNNY_HOP_MS.end());
            let ms = (ms >= min / 2).then(|| (ms.clamp(min, max) + 5) / 10 * 10);
            return Ok(Edit::BunnyHop(ms));
        }
        _ => {}
    }
    let (name, part) = id.split_once('-').ok_or_else(unknown)?;
    let button = BUTTONS.iter().position(|known| *known == name).ok_or_else(unknown)?;
    let value = byte.map_err(out_of_range)?;
    let part = match part {
        "click-point" => AnalogPart::ClickPoint(value),
        "rapid-trigger" => AnalogPart::RapidTrigger((value != 0).then_some(value)),
        "haptics" => AnalogPart::Haptics(value),
        _ => return Err(unknown()),
    };
    Ok(Edit::Analog { button, part })
}

/// Puts the buttons of a model nobody has tried in the order its own factory profile shows:
/// the clicks, back and forward are told by what they do. A wrong order in the device base
/// would give a change to another button.
pub fn order_buttons(spec: &mut DeviceSpec, factory: &Profile) {
    const TOLD: [(&str, MouseButtons); 5] = [
        ("left", MouseButtons::LEFT),
        ("right", MouseButtons::RIGHT),
        ("middle", MouseButtons::MIDDLE),
        ("g4", MouseButtons::BACK),
        ("g5", MouseButtons::FORWARD),
    ];
    for (id, does) in TOLD {
        let mut slots = (0..factory.binding_slots())
            .filter(|&slot| factory.binding(slot) == Some(ButtonBinding::Mouse(does)))
            .filter_map(|slot| u8::try_from(slot).ok());
        let (Some(found), None) = (slots.next(), slots.next()) else {
            continue;
        };
        let Some(button) = spec.buttons.iter().position(|button| button.id == id) else {
            continue;
        };
        let was = spec.buttons[button].index;
        if let Some(other) = spec.buttons.iter_mut().find(|other| other.index == found) {
            other.index = was;
        }
        spec.buttons[button].index = found;
    }
}
