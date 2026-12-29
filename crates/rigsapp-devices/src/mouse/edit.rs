//! A change to an onboard profile, as the user asks it, and what the mouse accepts. Pure: the
//! changes are checked and made on a [`Profile`] in memory, without talking to the mouse.
//!
//! A change is kept as what it does (this DPI in this slot…), not as the bytes it gives: the
//! service gathers a user's changes for a second, then makes them again on the profile read
//! just before writing, so a write by another program meanwhile is never undone.

use std::ops::RangeInclusive;

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::Transport;
use rigsapp_hid::logitech_hidpp20::onboard::{
    AnalogButton, BUNNY_HOP_MS, ButtonBinding, LedEffect, LiftOff, Link, MouseButtons, Profile, SleepDelays,
};
use rigsapp_hid::logitech_hidpp20::{
    AnalogLimits, DpiList, Hidpp20Device, OnboardDescription, ReportIntervals, format_rate,
};

use super::DPI_SENSOR;
use crate::Error;
use crate::open::optional;

/// The two layers of bindings of a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Normal,
    /// While the G-shift button is held.
    GShift,
}

/// One change to an onboard profile. Slots and buttons count from 0. Each one sets a value:
/// making it twice gives the same profile (the service relies on it). Removing a DPI slot is
/// therefore not one: [`Edit::removing_dpi_slot`] gives the changes that do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// The DPI of one slot (in use, or the one right after the last in use).
    Dpi { slot: usize, dpi: u16 },
    /// All the slots: 1 to 5 values, the others become unused.
    DpiSlots(Vec<u16>),
    /// The slot selected when the profile becomes active (plugged in, chosen…).
    DefaultDpiSlot(usize),
    /// The slot used while the DPI shift ("sniper") button is held.
    ShiftDpiSlot(usize),
    /// Interval between two reports, in ms (1 = 1000 Hz).
    ReportInterval(u8),
    /// Reports per second over one connection, on a mouse that has a rate for each.
    ReportRate { link: Link, hertz: u16 },
    /// The vertical DPI of one slot in use.
    DpiVertical { slot: usize, dpi: u16 },
    /// How high the lifted mouse still follows its move, in every slot.
    LiftOff(LiftOff),
    /// How long a wheel turn repeats a jump (`None`: not at all).
    BunnyHop(Option<u16>),
    /// How a main button clicks (0 left, 1 right).
    Analog { button: usize, part: AnalogPart },
    /// The effect of one LED slot of the profile.
    Lighting { slot: usize, effect: LedEffect },
    /// What a button does (`slot`: its binding slot in the profile).
    Button {
        slot: usize,
        layer: Layer,
        binding: ButtonBinding,
    },
    /// Straightens small sideways moves.
    AngleSnapping(bool),
    /// What a wireless mouse left alone does.
    Sleep(SleepDelays),
    /// The profile's name; empty: none.
    Name(String),
}

/// One setting of a main button that measures how far it is pressed, in the mouse's steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalogPart {
    /// How far it is pressed before it clicks.
    ClickPoint(u8),
    /// How far it comes back up before it can click again; `None`: all the way.
    RapidTrigger(Option<u8>),
    /// How strongly the click is felt; 0: not at all.
    Haptics(u8),
}

/// The effects the zone of one LED slot accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotEffects {
    /// LED slot of the profile.
    pub slot: usize,
    /// The zone it lights (feature 0x8070).
    pub zone: u8,
    /// The effect IDs the zone lists; `None` when the mouse does not say.
    pub effect_ids: Option<Vec<u16>>,
}

/// What the mouse accepts, read from it before changes are checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub description: OnboardDescription,
    /// The DPI values the sensor accepts.
    pub dpi: DpiList,
    /// `None`: the mouse has no adjustable report rate.
    pub report_intervals: Option<ReportIntervals>,
    /// The rates of a mouse that has one for each connection (empty: it has not).
    pub wireless_rates: Vec<u16>,
    pub wired_rates: Vec<u16>,
    /// The vertical DPI values, where the sensor has them apart.
    pub dpi_vertical: Option<DpiList>,
    /// The mouse sets how high it still follows its move.
    pub lift_off: bool,
    /// The steps of the main buttons that measure how far they are pressed.
    pub analog: Option<AnalogLimits>,
    /// The LED slots the device file gives a zone.
    pub lighting: Vec<SlotEffects>,
}

impl Limits {
    /// The rates of one connection (empty: the mouse has no rate for each).
    pub fn rates(&self, link: Link) -> &[u16] {
        match link {
            Link::Wireless => &self.wireless_rates,
            Link::Wired => &self.wired_rates,
        }
    }

    pub fn read<T: Transport>(hidpp: &mut Hidpp20Device<T>, spec: &DeviceSpec) -> Result<Self, Error> {
        let description = hidpp.onboard_description()?;
        let dpi = hidpp.dpi_list(DPI_SENSOR)?;
        let report_intervals = optional(hidpp.report_intervals())?;
        let mut rates = |link| optional(hidpp.report_rates_hz(link)).map(Option::unwrap_or_default);
        let (wireless_rates, wired_rates) = (rates(Link::Wireless)?, rates(Link::Wired)?);
        let extended = optional(hidpp.extended_dpi_capabilities(DPI_SENSOR))?;
        let dpi_vertical = match extended {
            Some(can) if can.vertical => Some(hidpp.extended_dpi_list(DPI_SENSOR, 1)?),
            _ => None,
        };
        let analog = optional(hidpp.analog_limits())?;
        let mut lighting = Vec::new();
        for led in &spec.leds {
            let Some(slot) = led.profile_slot else { continue };
            lighting.push(SlotEffects {
                slot: usize::from(slot),
                zone: led.zone,
                effect_ids: optional(hidpp.led_zone_effect_ids(led.zone))?,
            });
        }
        Ok(Self {
            description,
            dpi,
            report_intervals,
            wireless_rates,
            wired_rates,
            dpi_vertical,
            lift_off: extended.is_some_and(|can| can.lift_off),
            analog,
            lighting,
        })
    }
}

impl Edit {
    /// The changes that remove DPI slot `slot` (0-based) of `profile`: the slots left, and
    /// the default and shift slots where their DPI value is now (`DpiSlots` alone would leave
    /// them on the slot number they had, so on another value).
    pub fn removing_dpi_slot(profile: &Profile, limits: &Limits, slot: usize) -> Result<Vec<Self>, Error> {
        let mut after = profile.clone();
        after.remove_dpi_slot(slot)?;
        let mut edits = vec![
            Self::DpiSlots(after.dpi_slots().iter().map_while(|dpi| *dpi).collect()),
            Self::DefaultDpiSlot(usize::from(after.default_dpi_slot())),
        ];
        if limits.description.has_dpi_shift() {
            edits.push(Self::ShiftDpiSlot(usize::from(after.shift_dpi_slot())));
        }
        Ok(edits)
    }

    /// Makes this change on `profile`, after checking it against what the mouse accepts.
    /// Nothing is changed when it is refused.
    pub fn apply(&self, profile: &mut Profile, limits: &Limits) -> Result<(), Error> {
        let supported = |dpi: u16| accepted(&limits.dpi, dpi);
        match self {
            Self::Dpi { slot, dpi } => {
                supported(*dpi)?;
                profile.set_dpi(*slot, *dpi)?;
            }
            Self::DpiSlots(values) => {
                for &dpi in values {
                    supported(dpi)?;
                }
                profile.set_dpi_slots(values)?;
            }
            Self::DefaultDpiSlot(slot) => profile.set_default_dpi_slot(*slot)?,
            Self::ShiftDpiSlot(slot) => {
                if !limits.description.has_dpi_shift() {
                    return Err(Error::Message("this mouse has no DPI shift button".to_owned()));
                }
                profile.set_shift_dpi_slot(*slot)?;
            }
            Self::ReportInterval(interval) => match limits.report_intervals {
                None => return Err(Error::Message("this mouse has no adjustable report rate".to_owned())),
                Some(intervals) if !intervals.contains(*interval) => {
                    return Err(Error::Message(format!(
                        "{} is not supported (supported: {intervals})",
                        format_rate(*interval)
                    )));
                }
                Some(_) => profile.set_report_interval_ms(*interval)?,
            },
            Self::ReportRate { link, hertz } => {
                let rates = limits.rates(*link);
                if !rates.contains(hertz) {
                    return Err(Error::Message(format!("{hertz} Hz is not supported")));
                }
                profile.set_report_rate_hz(*link, *hertz)?;
            }
            Self::DpiVertical { slot, dpi } => {
                let list = limits.dpi_vertical.as_ref();
                accepted(list.ok_or("this mouse has one DPI for both directions")?, *dpi)?;
                profile.set_dpi_y(*slot, *dpi)?;
            }
            Self::LiftOff(distance) => {
                if !limits.lift_off {
                    return Err(Error::Message("this mouse has no lift-off distance to set".to_owned()));
                }
                profile.set_lift_off(*distance)?;
            }
            Self::BunnyHop(ms) => {
                if ms.is_some_and(|ms| !BUNNY_HOP_MS.contains(&ms)) {
                    return Err(Error::Message("bunny hop goes from 100 to 1000 ms".to_owned()));
                }
                profile.set_bunny_hop_ms(*ms)?;
            }
            Self::Analog { button, part } => {
                const NONE: &str = "this mouse's buttons have no click point to set";
                let most = limits.analog.ok_or(NONE)?;
                let now = profile.analog_button(*button).ok_or(NONE)?;
                let step = |value: u8, range: RangeInclusive<u8>| {
                    if range.contains(&value) {
                        Ok(value)
                    } else {
                        Err(Error::Message(format!(
                            "the mouse has no step {value} for this setting"
                        )))
                    }
                };
                let set = match *part {
                    AnalogPart::ClickPoint(value) => AnalogButton {
                        click_point: step(value, 1..=most.click_point)?,
                        ..now
                    },
                    AnalogPart::RapidTrigger(None) => AnalogButton {
                        rapid_trigger_on: false,
                        ..now
                    },
                    AnalogPart::RapidTrigger(Some(value)) => AnalogButton {
                        rapid_trigger: step(value, 1..=most.rapid_trigger)?,
                        rapid_trigger_on: true,
                        ..now
                    },
                    AnalogPart::Haptics(value) => AnalogButton {
                        haptics: step(value, 0..=most.haptics)?,
                        ..now
                    },
                };
                profile.set_analog_button(*button, set)?;
            }
            Self::Lighting { slot, effect } => {
                if matches!(effect, LedEffect::Unknown(_)) {
                    return Err(Error::Message(
                        "an effect Rigsapp does not understand cannot be written".to_owned(),
                    ));
                }
                let zone = limits
                    .lighting
                    .iter()
                    .find(|zone| zone.slot == *slot)
                    .ok_or_else(|| format!("no lighting zone uses LED slot {slot} of the profiles"))?;
                let id = u16::from(effect.encode()[0]);
                if zone.effect_ids.as_ref().is_some_and(|ids| !ids.contains(&id)) {
                    return Err(Error::Message(format!(
                        "lighting zone {} does not support \"{effect}\"",
                        zone.zone
                    )));
                }
                profile.set_led(*slot, effect)?;
            }
            Self::Button { slot, layer, binding } => {
                let count = usize::from(limits.description.button_count).min(profile.binding_slots());
                if *slot >= count {
                    return Err(Error::Message(format!("the mouse reports no button {slot}")));
                }
                let mut changed = profile.clone();
                match layer {
                    Layer::Normal => changed.set_binding(*slot, *binding)?,
                    Layer::GShift => {
                        if !limits.description.has_g_shift() {
                            return Err(Error::Message("this mouse has no G-shift layer".to_owned()));
                        }
                        changed.set_shift_binding(*slot, *binding)?;
                    }
                }
                keeps_a_left_click(&changed, count)?;
                *profile = changed;
            }
            Self::AngleSnapping(on) => profile.set_angle_snapping(*on)?,
            Self::Sleep(delays) => profile.set_sleep(*delays)?,
            Self::Name(name) => profile.set_name(name)?,
        }
        Ok(())
    }
}

fn accepted(list: &DpiList, dpi: u16) -> Result<(), Error> {
    if list.contains(dpi) {
        return Ok(());
    }
    Err(Error::Message(format!(
        "{dpi} DPI is not supported (supported: {list})"
    )))
}

/// Refuses a profile in which no button sends the left click any more: the mouse would
/// become unusable for clicking until restored from another mouse or the keyboard.
pub fn keeps_a_left_click(profile: &Profile, button_count: usize) -> Result<(), Error> {
    let has_left = (0..button_count).any(|slot| {
        matches!(profile.binding(slot), Some(ButtonBinding::Mouse(buttons)) if buttons.0 & MouseButtons::LEFT.0 != 0)
    });
    if has_left {
        Ok(())
    } else {
        Err(Error::Message(
            "at least one button must keep the left click".to_owned(),
        ))
    }
}
