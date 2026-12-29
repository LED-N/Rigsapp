//! What the mouse uses now (its RAM): after a write to the active profile, and the changes
//! that only last until a profile switch or a replug. Nothing here writes the onboard memory.

use rigsapp_core::device_db::{DeviceSpec, LedZoneSpec};
use rigsapp_hid::Transport;
use rigsapp_hid::logitech_hidpp20::onboard::{LED_SLOT_COUNT, LedEffect, LiftOff, Link, Profile};
use rigsapp_hid::logitech_hidpp20::{Error as HidppError, Hidpp20Device, Hidpp20ErrorCode, OnboardMode};

use super::DPI_SENSOR;
use crate::Error;
use crate::onboard::OnboardState;
use crate::open::optional;

/// One setting of a profile just written, as the mouse uses it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveChange {
    /// The DPI of slot `slot` (0-based); `applied`: Rigsapp set it, else the mouse used it
    /// already.
    Dpi {
        slot: usize,
        dpi: u16,
        applied: bool,
    },
    /// The effect of a lighting zone (its ID in the device file).
    Lighting {
        zone: String,
        applied: bool,
    },
    /// Interval between two reports, in ms; `in_use: false`: used after a replug only (no live
    /// change in onboard mode).
    ReportRate {
        interval: u8,
        in_use: bool,
    },
    /// As above, for a mouse with a rate for each connection: the one in use now, in Hz.
    ReportRateHz(Option<u16>),

    Buttons,
}

/// What [`apply_live`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Live {
    /// Not the active profile: the change applies when it becomes active.
    NotActive,
    Active(Vec<LiveChange>),
}

/// After a write of profile `number`: when it is the active profile, checks each changed
/// setting on the mouse and applies live what the mouse does not show yet.
pub fn apply_live<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    number: u8,
    before: &Profile,
    after: &Profile,
) -> Result<Live, Error> {
    show_live(hidpp, spec, number, before, after, &[])
}

/// As [`apply_live`], for a profile not written yet: `before` is what the mouse shows now
/// (its profile, or what it was last made to show), `after` what it should show.
/// `removed_dpi_slots`: the DPI slots (0-based) removed from `before` to `after`, in the
/// order they were: the slot in use follows its DPI value down.
pub fn show_live<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    number: u8,
    before: &Profile,
    after: &Profile,
    removed_dpi_slots: &[usize],
) -> Result<Live, Error> {
    if hidpp.onboard_mode()? != OnboardMode::Onboard || OnboardState::read(hidpp)?.active != Some(number) {
        return Ok(Live::NotActive);
    }
    let mut changes = Vec::new();

    // The DPI slots with what goes with them on newer mice.
    let sensor = |profile: &Profile| (profile.dpi_slots(), profile.dpi_y_slots(), profile.lift_off());
    if sensor(before) != sensor(after) {
        let slots = after.dpi_slots();
        let current = usize::from(hidpp.onboard_current_dpi_index()?);
        let slot = dpi_slot_after(after, current, removed_dpi_slots);
        if let Some(dpi) = slots.get(slot).copied().flatten() {
            if slot != current {
                hidpp.set_onboard_current_dpi_index(u8::try_from(slot).map_err(|_| "DPI slot out of range")?)?;
            }
            let vertical = after.dpi_y_slots().and_then(|slots| slots.get(slot).copied().flatten());
            let applied = match vertical {
                Some(vertical) => show_extended(hidpp, dpi, vertical, after.lift_off())?,
                None => {
                    let differs = hidpp.sensor_dpi(DPI_SENSOR)?.current != dpi;
                    if differs {
                        hidpp.set_sensor_dpi(DPI_SENSOR, dpi)?;
                    }
                    differs
                }
            };
            changes.push(LiveChange::Dpi { slot, dpi, applied });
        }
    }

    for slot in 0..LED_SLOT_COUNT {
        let Some(effect) = after
            .led(slot)
            .filter(|effect| before.led(slot).as_ref() != Some(effect))
        else {
            continue;
        };
        let Some(zone) = spec
            .leds
            .iter()
            .find(|led| led.profile_slot.map(usize::from) == Some(slot))
        else {
            continue;
        };
        // A mouse whose light Rigsapp cannot change live shows it once the profile is written.
        let applied = hidpp.led_zone_effect(zone.zone).ok() != Some(effect)
            && optional(hidpp.set_led_zone_effect(zone.zone, &effect))?.is_some();
        changes.push(LiveChange::Lighting {
            zone: zone.id.clone(),
            applied,
        });
    }

    if before.report_interval_ms() != after.report_interval_ms() {
        let interval = after.report_interval_ms();
        changes.push(LiveChange::ReportRate {
            interval,
            in_use: hidpp.report_interval_ms()? == interval,
        });
    }

    let rates = |profile: &Profile| [Link::Wireless, Link::Wired].map(|link| profile.report_rate_hz(link));
    if rates(before) != rates(after) {
        changes.push(LiveChange::ReportRateHz(
            optional(hidpp.live_report_rate_hz())?.flatten(),
        ));
    }

    let buttons_changed = (0..16).any(|slot| {
        before.binding(slot) != after.binding(slot) || before.shift_binding(slot) != after.shift_binding(slot)
    });
    if buttons_changed {
        changes.push(LiveChange::Buttons);
    }
    Ok(Live::Active(changes))
}

/// The live DPI in both directions, and the lift-off distance, of a mouse that has them.
/// `false`: it used them already.
fn show_extended<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    x: u16,
    y: u16,
    lift_off: Option<LiftOff>,
) -> Result<bool, Error> {
    let can = hidpp.extended_dpi_capabilities(DPI_SENSOR)?;
    let now = hidpp.extended_dpi(DPI_SENSOR)?;
    let same = now.x == x
        && (!can.vertical || now.y == y)
        && (!can.lift_off || lift_off.is_none() || now.lift_off == lift_off);
    if !same {
        hidpp.set_extended_dpi(DPI_SENSOR, x, y, lift_off)?;
    }
    Ok(!same)
}

/// The DPI slot (0-based) in use once the profile is `after`, when it was `current` and
/// `removed` slots were taken out since (in this order): it moves down with its DPI; removed
/// itself, the next slot takes its place, or the default one after the last.
pub fn dpi_slot_after(after: &Profile, current: usize, removed: &[usize]) -> usize {
    let moved = removed
        .iter()
        .fold(current, |slot, &removed| if removed < slot { slot - 1 } else { slot });
    if after.dpi_slots().get(moved).copied().flatten().is_some() {
        moved
    } else {
        usize::from(after.default_dpi_slot())
    }
}

/// Sets the sensor's live DPI only (nothing written): a DPI button, a profile switch or a
/// replug brings the profile's back. Returns the DPI read back.
pub fn set_live_dpi<T: Transport>(hidpp: &mut Hidpp20Device<T>, dpi: u16) -> Result<u16, Error> {
    let supported = hidpp.dpi_list(DPI_SENSOR)?;
    if !supported.contains(dpi) {
        return Err(Error::Message(format!(
            "{dpi} DPI is not supported (supported: {supported})"
        )));
    }
    let shown = hidpp.set_sensor_dpi(DPI_SENSOR, dpi)?.current;
    if shown != dpi {
        return Err(Error::Message(format!(
            "the device reports {shown} DPI instead of {dpi}"
        )));
    }
    Ok(shown)
}

/// Shows `effect` on `zones` until a profile switch or a replug (nothing written). Returns, for
/// each zone, the effect read back (`None`: the mouse does not say).
pub fn set_live_lighting<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    zones: &[LedZoneSpec],
    effect: &LedEffect,
) -> Result<Vec<Option<LedEffect>>, Error> {
    let mut shown = Vec::new();
    for zone in zones {
        hidpp.set_led_zone_effect(zone.zone, effect)?;
        shown.push(hidpp.led_zone_effect(zone.zone).ok());
    }
    Ok(shown)
}

pub fn set_live_report_interval<T: Transport>(hidpp: &mut Hidpp20Device<T>, interval: u8) -> Result<u8, Error> {
    let shown = match hidpp.set_report_interval_ms(interval) {
        Err(HidppError::Hidpp20 {
            code: Hidpp20ErrorCode::InvalidArgument,
            ..
        }) if optional(hidpp.onboard_mode())? == Some(OnboardMode::Onboard) => {
            return Err(Error::Message(
                "the device refuses live report-rate changes in onboard mode: \
                 the rate comes from the active profile"
                    .to_owned(),
            ));
        }
        other => other?,
    };
    if shown != interval {
        return Err(Error::Message(format!(
            "the device reports {} instead of {}",
            rigsapp_hid::logitech_hidpp20::format_rate(shown),
            rigsapp_hid::logitech_hidpp20::format_rate(interval)
        )));
    }
    Ok(shown)
}

/// A DPI slot selected by [`select_dpi_slot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotSelected {
    /// The active profile (1-based).
    pub profile: u8,
    /// The slot (0-based) and its DPI, read back.
    pub slot: usize,
    pub dpi: u16,
}

/// Makes DPI slot `slot` (0-based) of the active profile the live one, as the DPI buttons do.
/// Nothing is written: the profile's default slot comes back on a profile switch.
pub fn select_dpi_slot<T: Transport>(hidpp: &mut Hidpp20Device<T>, slot: usize) -> Result<SlotSelected, Error> {
    match optional(hidpp.onboard_mode())? {
        Some(OnboardMode::Onboard) => {}
        Some(_) => {
            return Err(Error::Message(
                "the device is not in onboard mode: DPI slots belong to the onboard profiles".to_owned(),
            ));
        }
        None => return Err(Error::Message("this device has no onboard profiles".to_owned())),
    }
    let state = OnboardState::read(hidpp)?;
    let number = state.resolve(None)?;
    let profile = state.read_profile(hidpp, number)?;
    let Some(dpi) = profile.dpi_slots().get(slot).copied().flatten() else {
        return Err(Error::Message(format!(
            "DPI slot {} of profile {number} is unused",
            slot + 1
        )));
    };
    hidpp.set_onboard_current_dpi_index(u8::try_from(slot).map_err(|_| "DPI slot out of range")?)?;
    let selected = usize::from(hidpp.onboard_current_dpi_index()?);
    let live = hidpp.sensor_dpi(DPI_SENSOR)?.current;
    if selected != slot || live != dpi {
        return Err(Error::Message(format!(
            "expected slot {} with {dpi} DPI, the mouse shows slot {} with {live} DPI",
            slot + 1,
            selected + 1
        )));
    }
    Ok(SlotSelected {
        profile: number,
        slot,
        dpi,
    })
}
