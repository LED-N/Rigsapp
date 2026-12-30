use rigsapp_ipc::{ButtonAction, DrawingPosition, LightingEffect, MouseButton, MouseDetails, MouseEdit, SettingValue};
use slint::{Color, SharedString};

use crate::keys::KeyNames;
use crate::{
    DpiSlot, LightingZone, MouseAction, MouseButtonRow, MouseCard, MouseDelay, MouseMore, ProfileChip, RateChoice,
};
use crate::{drawings, shapes};

/// What another effect starts from when the zone's has none.
const DEFAULT_COLOUR: &str = "FFFFFF";
const DEFAULT_BREATHING_MS: u16 = 4000;
const DEFAULT_BRIGHTNESS: u8 = 100;

/// The functions a button can have, unless the mouse says which ones it has.
const FUNCTIONS: [&str; 11] = [
    "dpi-up",
    "dpi-down",
    "dpi-cycle",
    "dpi-default",
    "dpi-shift",
    "profile-next",
    "profile-previous",
    "profile-cycle",
    "g-shift",
    "wheel-left",
    "wheel-right",
];

/// What the page knows of the mouse.
#[derive(Debug, Default)]
pub struct MouseView {
    details: Option<MouseDetails>,
    /// Why it could not be read, while it has not been.
    error: String,
    /// In RAM only: the lighting tried, by zone (the mouse cannot tell it: it shows only its
    /// profile's), until RAM only is left.
    ram_lighting: Vec<(String, LightingEffect)>,
}

impl MouseView {
    pub fn set(&mut self, mut details: MouseDetails) {
        self.error.clear();
        on_its_drawing(&mut details);
        self.details = Some(details);
    }

    /// Nothing to show (the service is gone, the mouse unplugged).
    pub fn clear(&mut self) {
        self.error.clear();
        self.details = None;
        self.ram_lighting.clear();
    }

    /// A mouse that keeps every change at once, and shows only its profile in use.
    pub fn keeps_all(&self) -> bool {
        self.details.as_ref().is_some_and(|details| details.tuning.is_some())
    }

    /// It could not be read. `false`: what was read before still shows.
    pub fn failed(&mut self, error: &str) -> bool {
        if self.details.is_some() {
            return false;
        }
        error.clone_into(&mut self.error);
        true
    }

    /// It could not be read so far.
    pub fn has_failed(&self) -> bool {
        !self.error.is_empty()
    }

    pub fn details(&self) -> Option<&MouseDetails> {
        self.details.as_ref()
    }

    /// The profile shown, if read.
    pub fn profile(&self) -> Option<u8> {
        self.details.as_ref().map(|details| details.profile)
    }

    /// A change of the user, shown at once (the service's answer shows it as it then is).
    /// `false`: nothing to show (unknown mouse, or nothing the page shows changes).
    pub fn show_ahead(&mut self, edit: &MouseEdit, ram: bool) -> bool {
        if ram && let MouseEdit::Lighting { zone, effect } = edit {
            self.ram_lighting.retain(|(tried, _)| tried != zone);
            self.ram_lighting.push((zone.clone(), effect.clone()));
            return true;
        }
        let Some(details) = self.details.as_mut() else {
            return false;
        };
        let before = details.clone();
        apply(details, edit, ram);
        if !ram && *details != before && changes_a_profile(edit) {
            details.pending = true;
            details.can_undo = true;
        }
        *details != before
    }

    /// The zones tried in RAM only, with the profile's own effect: what to show again when RAM
    /// only is left. Forgets them.
    pub fn leave_ram(&mut self) -> Vec<(String, LightingEffect)> {
        let tried = std::mem::take(&mut self.ram_lighting);
        let Some(details) = &self.details else {
            return Vec::new();
        };
        tried
            .into_iter()
            .filter_map(|(zone, _)| {
                let stored = details.zones.iter().find(|known| known.zone == zone)?;
                Some((zone, stored.effect.clone()))
            })
            .collect()
    }

    /// Whether DPI and lighting can be tried in RAM only: on the profile in use only.
    pub fn ram_possible(&self) -> bool {
        self.details.as_ref().is_some_and(|details| {
            // Such a mouse keeps all it is given.
            details.tuning.is_none()
            // Not while a change waits to be written: the write makes the mouse load its
            // profile again, over what is being tried.
            && details.onboard
                && !details.pending
                && profile_entry(details).is_some_and(|profile| profile.active && profile.valid)
        })
    }

    pub fn card(&self, present: bool, ram: bool) -> MouseCard {
        let Some(details) = &self.details else {
            return MouseCard {
                present,
                error: self.error.as_str().into(),
                ..MouseCard::default()
            };
        };
        let profile = profile_entry(details);
        let min = details.dpi_ranges.iter().map(|range| range.min).min().unwrap_or(100);
        let max = details.dpi_ranges.iter().map(|range| range.max).max().unwrap_or(min);
        let step = details
            .dpi_ranges
            .iter()
            .map(|range| range.step)
            .filter(|&step| step > 0)
            .min()
            .unwrap_or(1);
        let places = place(&details.buttons);
        let most = |view: &str| {
            details
                .buttons
                .iter()
                .zip(&places)
                .filter(|(button, place)| {
                    place.is_some() && button.position.as_ref().is_some_and(|position| position.view == view)
                })
                .filter_map(|(_, place)| place.map(|(_, _, rows)| rows))
                .max()
                .unwrap_or(0)
        };
        MouseCard {
            present,
            read: true,
            error: SharedString::default(),
            device: details.device.as_str().into(),
            name: super::gear::model_name(&details.name).into(),
            onboard: details.onboard,
            profile: i32::from(details.profile),
            profile_enabled: profile.is_some_and(|profile| profile.enabled),
            profile_active: profile.is_some_and(|profile| profile.active),
            profile_valid: profile.is_some_and(|profile| profile.valid),
            pending: details.pending,
            can_undo: details.can_undo,
            g_shift: details.g_shift,
            dpi_shift: details.shift_dpi_slot.is_some(),
            dpi_min: i32::from(min),
            dpi_max: i32::from(max),
            dpi_step: i32::from(step),
            dpi_slots: i32::try_from(details.dpi_slots.len()).unwrap_or(0),
            top_rows: most("top"),
            left_rows: most("left"),
            unplaced: i32::try_from(places.iter().filter(|place| place.is_none()).count()).unwrap_or(0),
            changed: changed_buttons(details),
            dpi_in_use: details.dpi_in_use.map_or(0, i32::from),
            rates: details.report_intervals_ms.len() > 1 || details.tuning.is_some(),
            tuned: details.tuning.is_some(),
            ram: ram && self.ram_possible(),
            ram_possible: self.ram_possible(),
        }
    }

    /// What else the profile shown keeps, each part only if this mouse has it.
    pub fn more(&self, ram: bool) -> MouseMore {
        let Some(details) = &self.details else {
            return MouseMore::default();
        };
        let profile = profile_entry(details);
        let sleep = details.sleep.unwrap_or_default();
        MouseMore {
            // Trying without saving is for the DPI and the lighting only.
            enabled: profile.is_some_and(|profile| profile.valid) && !(ram && self.ram_possible()),
            profile: i32::from(details.profile),
            name: profile
                .and_then(|profile| profile.name.as_deref())
                .unwrap_or_default()
                .into(),
            has_name: details.tuning.is_none(),
            has_tuning: details.tuning.is_some(),
            has_snapping: details.angle_snapping.is_some(),
            snapping: details.angle_snapping.unwrap_or_default(),
            has_sleep: details.sleep.is_some(),
            save_power: i32::from(sleep.save_power_s),
            switch_off: i32::from(sleep.switch_off_s),
        }
    }

    /// The settings only some mice have.
    pub fn tuning(&self) -> crate::MouseTuning {
        let Some(tuning) = self.details.as_ref().and_then(|details| details.tuning.as_ref()) else {
            return crate::MouseTuning::default();
        };
        let list = |values: Vec<SharedString>| slint::ModelRc::new(slint::VecModel::from(values));
        let chosen = tuning
            .lift_offs_tenths
            .iter()
            .position(|one| *one == tuning.lift_off_tenths);
        crate::MouseTuning {
            debounce: i32::from(tuning.debounce_ms),
            debounce_min: i32::from(tuning.min_debounce_ms),
            debounce_max: i32::from(tuning.max_debounce_ms),
            lift_offs: list(tuning.lift_offs_tenths.iter().map(|one| millimetres(*one)).collect()),
            lift_off: chosen.and_then(|index| i32::try_from(index).ok()).unwrap_or(-1),
            ripple: tuning.ripple_control,
            has_motion_sync: tuning.motion_sync.is_some(),
            motion_sync: tuning.motion_sync.unwrap_or_default(),
            // Filled by the window, which keeps the rows a slider is held in.
            delays: slint::ModelRc::default(),
            delay_max: i32::from(tuning.max_delay_s),
        }
    }

    pub fn delays(&self) -> Vec<MouseDelay> {
        let tuning = self.details.as_ref().and_then(|details| details.tuning.as_ref());
        tuning
            .map(|tuning| tuning.delays.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|delay| MouseDelay {
                delay: delay.delay.as_str().into(),
                seconds: i32::from(delay.seconds),
            })
            .collect()
    }

    /// The functions this mouse can give a button.
    pub fn functions(&self) -> Vec<MouseAction> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        let function = |name: &str| MouseAction {
            kind: "special".into(),
            name: name.into(),
            ..MouseAction::default()
        };
        match &details.tuning {
            Some(tuning) => tuning.functions.iter().map(|name| function(name)).collect(),
            None => FUNCTIONS.into_iter().map(function).collect(),
        }
    }

    pub fn profile_chips(&self) -> Vec<ProfileChip> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        details
            .profiles
            .iter()
            .map(|profile| ProfileChip {
                number: i32::from(profile.number),
                enabled: profile.enabled,
                active: profile.active,
                valid: profile.valid,
                shown: profile.number == details.profile,
            })
            .collect()
    }

    /// The slots in use (they come first). In RAM only, the one in use shows the live DPI.
    pub fn slots(&self, ram: bool) -> Vec<DpiSlot> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        details
            .dpi_slots
            .iter()
            .map_while(|dpi| *dpi)
            .enumerate()
            .map(|(slot, dpi)| {
                let in_use = details.dpi_slot_in_use.map(usize::from) == Some(slot);
                let dpi = match details.dpi_in_use {
                    Some(live) if ram && in_use => live,
                    _ => dpi,
                };
                let colour = details.tuning.as_ref().and_then(|tuning| tuning.dpi_colours.get(slot));
                DpiSlot {
                    has_colour: colour.is_some(),
                    colour: colour.map_or_else(Color::default, |colour| colour_of(colour)),
                    slot: i32::try_from(slot).unwrap_or(0),
                    dpi: i32::from(dpi),
                    is_default: usize::from(details.default_dpi_slot) == slot,
                    is_shift: details.shift_dpi_slot.map(usize::from) == Some(slot),
                    in_use,
                }
            })
            .collect()
    }

    /// From the slowest to the fastest.
    pub fn rates(&self) -> Vec<RateChoice> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        if let Some(tuning) = &details.tuning {
            return tuning
                .report_rates_hz
                .iter()
                .map(|&hertz| RateChoice {
                    interval: 0,
                    hertz: i32::from(hertz),
                    chosen: hertz == tuning.report_rate_hz,
                })
                .collect();
        }
        let mut intervals = details.report_intervals_ms.clone();
        intervals.sort_unstable_by(|a, b| b.cmp(a));
        intervals
            .into_iter()
            .filter(|&interval| interval > 0)
            .map(|interval| RateChoice {
                interval: i32::from(interval),
                hertz: 1000 / i32::from(interval),
                chosen: interval == details.report_interval_ms,
            })
            .collect()
    }

    /// In RAM only, a zone shows what was tried on it.
    pub fn zones(&self, ram: bool) -> Vec<LightingZone> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        details
            .zones
            .iter()
            .map(|zone| {
                let tried = self
                    .ram_lighting
                    .iter()
                    .find(|(tried, _)| ram && *tried == zone.zone)
                    .map(|(_, effect)| effect);
                let effect = tried.unwrap_or(&zone.effect);
                let (kind, colour, period, brightness) = match effect {
                    LightingEffect::Off => ("off", DEFAULT_COLOUR, DEFAULT_BREATHING_MS, DEFAULT_BRIGHTNESS),
                    LightingEffect::Fixed { color } => {
                        ("fixed", color.as_str(), DEFAULT_BREATHING_MS, DEFAULT_BRIGHTNESS)
                    }
                    LightingEffect::Breathing {
                        color,
                        period_ms,
                        brightness,
                    } => ("breathing", color.as_str(), *period_ms, *brightness),
                    LightingEffect::Cycle { period_ms, brightness } => {
                        ("cycle", DEFAULT_COLOUR, *period_ms, *brightness)
                    }
                    LightingEffect::Unknown => ("unknown", DEFAULT_COLOUR, DEFAULT_BREATHING_MS, DEFAULT_BRIGHTNESS),
                };
                let can = |kind: &str| zone.effects.iter().any(|known| known == kind);
                let top = zone.position.as_ref().filter(|position| position.view == "top");
                LightingZone {
                    zone: zone.zone.as_str().into(),
                    name: zone.name.as_str().into(),
                    fr: zone.fr.as_deref().unwrap_or_default().into(),
                    effect: kind.into(),
                    colour: colour_of(colour),
                    period: i32::from(period),
                    brightness: i32::from(brightness),
                    can_off: can("off"),
                    can_fixed: can("fixed"),
                    can_breathing: can("breathing"),
                    can_cycle: can("cycle"),
                    placed: top.is_some(),
                    x: top.map_or(0.0, |position| position.x),
                    y: top.map_or(0.0, |position| position.y),
                }
            })
            .collect()
    }

    /// The buttons on the layer shown, each with its place on the drawings (see [`place`]).
    pub fn buttons(&self, g_shift: bool, names: &KeyNames) -> Vec<MouseButtonRow> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        placed_buttons(details, &details.buttons, g_shift && details.g_shift, names)
    }

    /// The buttons that click for Windows, each with which one it is (1: left, 2: right,
    /// 3: wheel, 4: back, 5: forward) in `control`; places as if there were no other.
    pub fn clicks(&self, names: &KeyNames) -> Vec<MouseButtonRow> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        let role = |button: &MouseButton| match button.action {
            ButtonAction::Mouse { buttons } if buttons.is_power_of_two() && buttons <= 16 => {
                Some(buttons.trailing_zeros() as i32 + 1)
            }
            _ => None,
        };
        let mut taken = Vec::new();
        let mut kept = details.buttons.clone();
        kept.retain(|button| {
            let new = role(button).filter(|role| button.position.is_some() && !taken.contains(role));
            taken.extend(new);
            new.is_some()
        });
        let mut rows = placed_buttons(details, &kept, false, names);
        rows.iter_mut().zip(taken).for_each(|(row, role)| row.control = role);
        rows
    }
}

/// `buttons` of this mouse, each with its place among them around the drawings.
fn placed_buttons(
    details: &MouseDetails,
    buttons: &[MouseButton],
    g_shift: bool,
    names: &KeyNames,
) -> Vec<MouseButtonRow> {
    let places = place(buttons);
    let tilts = details.buttons.iter().any(|button| button.button.starts_with("tilt-"));
    buttons
        .iter()
        .zip(places)
        .map(|(button, place)| {
            let (action, factory) = if g_shift {
                (button.g_shift_action.as_ref(), button.factory_g_shift.as_ref())
            } else {
                (Some(&button.action), button.factory.as_ref())
            };
            let factory = factory.filter(|factory| usable(factory));
            let position = button.position.as_ref().filter(|_| place.is_some());
            let (side, row, rows) = place.unwrap_or_default();
            let (shape, added) = position
                .map(|at| shapes::mouse_button(&details.device, &at.view, &button.button, at.x, at.y, tilts))
                .unwrap_or_default();
            MouseButtonRow {
                button: button.button.as_str().into(),
                name: button.name.as_str().into(),
                fr: button.fr.as_deref().unwrap_or_default().into(),
                view: position.map_or("", |position| position.view.as_str()).into(),
                x: position.map_or(0.0, |position| position.x),
                y: position.map_or(0.0, |position| position.y),
                shape: shape.into(),
                added,
                side,
                row,
                rows,
                action: action_view(action, names),
                has_factory: factory.is_some(),
                factory: action_view(factory, names),
                ..MouseButtonRow::default()
            }
        })
        .collect()
}

/// The profile shown, in the list of profiles.
fn profile_entry(details: &MouseDetails) -> Option<&rigsapp_ipc::OnboardProfile> {
    details
        .profiles
        .iter()
        .find(|profile| profile.number == details.profile)
}

/// Whether `edit` changes a profile (written a second later), rather than what the mouse uses
/// now.
fn changes_a_profile(edit: &MouseEdit) -> bool {
    !matches!(
        edit,
        MouseEdit::SelectDpiSlot { .. } | MouseEdit::ProfileEnabled { .. } | MouseEdit::ActivateProfile
    )
}

/// What `edit` makes of the profile shown, as the service will (it checks the change; this
/// only shows it). `ram`: the DPI and the lighting the mouse uses now, the profile untouched.
pub fn apply(details: &mut MouseDetails, edit: &MouseEdit, ram: bool) {
    let in_use = |details: &MouseDetails| {
        details
            .profiles
            .iter()
            .any(|profile| profile.number == details.profile && profile.active)
    };
    match edit {
        MouseEdit::Dpi { dpi, .. } if ram => details.dpi_in_use = Some(*dpi),
        MouseEdit::Dpi { slot, dpi } => {
            let slot = usize::from(*slot);
            let used = details.dpi_slots.iter().take_while(|dpi| dpi.is_some()).count();
            if slot <= used
                && let Some(value) = details.dpi_slots.get_mut(slot)
            {
                *value = Some(*dpi);
                if details.dpi_slot_in_use.map(usize::from) == Some(slot) {
                    details.dpi_in_use = Some(*dpi);
                }
                if let Some(tuning) = &mut details.tuning
                    && slot == tuning.dpi_colours.len()
                {
                    tuning.dpi_colours.push(DEFAULT_COLOUR.to_owned());
                }
            }
        }
        MouseEdit::DpiSlots { values } => {
            if values.is_empty() || values.len() > details.dpi_slots.len() {
                return;
            }
            let count = details.dpi_slots.len();
            details.dpi_slots = (0..count).map(|slot| values.get(slot).copied()).collect();
            let last = u8::try_from(values.len() - 1).unwrap_or(0);
            details.default_dpi_slot = details.default_dpi_slot.min(last);
            details.shift_dpi_slot = details.shift_dpi_slot.map(|slot| slot.min(last));
            if let Some(slot) = details.dpi_slot_in_use {
                let slot = slot.min(last);
                details.dpi_slot_in_use = Some(slot);
                details.dpi_in_use = values.get(usize::from(slot)).copied();
            }
        }
        MouseEdit::RemoveDpiSlot { slot } => {
            let used = details.dpi_slots.iter().take_while(|dpi| dpi.is_some()).count();
            let removed = usize::from(*slot);
            if used < 2 || removed >= used {
                return;
            }
            details.dpi_slots.remove(removed);
            details.dpi_slots.push(None);
            if let Some(tuning) = &mut details.tuning
                && removed < tuning.dpi_colours.len()
            {
                tuning.dpi_colours.remove(removed);
            }
            // The default and shift slots keep their DPI: they move down with it.
            let last = u8::try_from(used - 2).unwrap_or(0);
            let follow = |was: u8| (if was > *slot { was - 1 } else { was }).min(last);
            let default = follow(details.default_dpi_slot);
            details.default_dpi_slot = default;
            details.shift_dpi_slot = details.shift_dpi_slot.map(follow);
            // So does the slot in use; removed itself, the next one takes its place, or the
            // default one after the last.
            if let Some(in_use) = details.dpi_slot_in_use {
                let moved = if in_use > *slot { in_use - 1 } else { in_use };
                let now = if moved <= last { moved } else { default };
                details.dpi_slot_in_use = Some(now);
                details.dpi_in_use = details.dpi_slots.get(usize::from(now)).copied().flatten();
            }
        }
        MouseEdit::DefaultDpiSlot { slot } => details.default_dpi_slot = *slot,
        MouseEdit::ShiftDpiSlot { slot } => {
            if details.shift_dpi_slot.is_some() {
                details.shift_dpi_slot = Some(*slot);
            }
        }
        MouseEdit::SelectDpiSlot { slot } => {
            if in_use(details)
                && let Some(Some(dpi)) = details.dpi_slots.get(usize::from(*slot))
            {
                details.dpi_in_use = Some(*dpi);
                details.dpi_slot_in_use = Some(*slot);
            }
        }
        MouseEdit::ReportRate { interval_ms } => details.report_interval_ms = *interval_ms,
        MouseEdit::Lighting { .. } if ram => {}
        MouseEdit::Lighting { zone, effect } => {
            if let Some(known) = details.zones.iter_mut().find(|known| known.zone == *zone) {
                known.effect = effect.clone();
            }
        }
        MouseEdit::Button {
            button,
            g_shift,
            action,
        } => {
            if let Some(known) = details.buttons.iter_mut().find(|known| known.button == *button) {
                set_action(known, *g_shift, action.clone());
            }
        }
        MouseEdit::ButtonFactory { button, g_shift } => {
            if let Some(known) = details.buttons.iter_mut().find(|known| known.button == *button) {
                let factory = if *g_shift {
                    known.factory_g_shift.clone()
                } else {
                    known.factory.clone()
                };
                if let Some(factory) = factory.filter(usable) {
                    set_action(known, *g_shift, factory);
                }
            }
        }
        MouseEdit::ProfileEnabled { enabled } => {
            let shown = details.profile;
            if let Some(profile) = details.profiles.iter_mut().find(|profile| profile.number == shown) {
                profile.enabled = *enabled;
            }
        }
        MouseEdit::ActivateProfile => {
            let shown = details.profile;
            for profile in &mut details.profiles {
                profile.active = profile.number == shown;
            }
            details.dpi_slot_in_use = Some(details.default_dpi_slot);
            details.dpi_in_use = details
                .dpi_slots
                .get(usize::from(details.default_dpi_slot))
                .copied()
                .flatten();
        }
        MouseEdit::AngleSnapping { on } => {
            if let Some(known) = &mut details.angle_snapping {
                *known = *on;
            }
        }
        MouseEdit::Sleep(sleep) => {
            if let Some(known) = &mut details.sleep {
                *known = *sleep;
            }
        }
        MouseEdit::ProfileName { name } => {
            let shown = details.profile;
            if let Some(profile) = details.profiles.iter_mut().find(|profile| profile.number == shown) {
                profile.name = Some(name.clone()).filter(|name| !name.is_empty());
            }
        }
        MouseEdit::ReportRateHz { .. }
        | MouseEdit::Debounce { .. }
        | MouseEdit::LiftOff { .. }
        | MouseEdit::RippleControl { .. }
        | MouseEdit::MotionSync { .. }
        | MouseEdit::SleepDelay(_)
        | MouseEdit::DpiColour { .. } => {
            if let Some(tuning) = &mut details.tuning {
                tune(tuning, edit);
            }
        }
        MouseEdit::Setting { setting, value } => {
            let known = details.settings.iter_mut().find(|known| known.setting == *setting);
            if let Some(known) = known {
                known.kind.show(&SettingValue::Number(*value));
            }
        }
        MouseEdit::Unknown => {}
    }
}

fn tune(tuning: &mut rigsapp_ipc::MouseTuning, edit: &MouseEdit) {
    match edit {
        MouseEdit::ReportRateHz { hertz } => tuning.report_rate_hz = *hertz,
        MouseEdit::Debounce { ms } => tuning.debounce_ms = *ms,
        MouseEdit::LiftOff { tenths } => tuning.lift_off_tenths = *tenths,
        MouseEdit::RippleControl { on } => tuning.ripple_control = *on,
        MouseEdit::MotionSync { on } => tuning.motion_sync = tuning.motion_sync.map(|_| *on),
        MouseEdit::SleepDelay(set) => {
            if let Some(known) = tuning.delays.iter_mut().find(|known| known.delay == set.delay) {
                known.seconds = set.seconds;
            }
        }
        MouseEdit::DpiColour { slot, color } => {
            if let Some(known) = tuning.dpi_colours.get_mut(usize::from(*slot)) {
                known.clone_from(color);
            }
        }
        _ => {}
    }
}

fn set_action(button: &mut MouseButton, g_shift: bool, action: ButtonAction) {
    if g_shift {
        if button.g_shift_action.is_some() {
            button.g_shift_action = Some(action);
        }
    } else {
        button.action = action;
    }
}

/// A factory action the page can give back (not a macro, not one Rigsapp does not know).
fn usable(action: &ButtonAction) -> bool {
    !matches!(action, ButtonAction::Macro { .. } | ButtonAction::Unknown)
}

/// How many buttons were changed; -1: what the factory gave them is not known.
fn changed_buttons(details: &MouseDetails) -> i32 {
    if details.buttons.iter().all(|button| button.factory.is_none()) {
        return -1;
    }
    let changed = details.buttons.iter().filter(|button| is_changed(button));
    i32::try_from(changed.count()).unwrap_or(0)
}

/// The button no longer does what the factory gave it, on one of its layers.
fn is_changed(button: &MouseButton) -> bool {
    let differs = |action: Option<&ButtonAction>, factory: Option<&ButtonAction>| {
        factory.is_some_and(|factory| usable(factory) && action.is_some_and(|action| action != factory))
    };
    differs(Some(&button.action), button.factory.as_ref())
        || differs(button.g_shift_action.as_ref(), button.factory_g_shift.as_ref())
}

/// A mouse that has its own drawing: its buttons and zones are where this one shows them, not
/// where the device base puts them on the drawing of any mouse.
fn on_its_drawing(details: &mut MouseDetails) {
    let Some(drawing) = drawings::of(&details.device) else {
        return;
    };
    let shown = |id: &str| {
        let (x, y) = drawing.place(id)?;
        let view = "top".to_owned();
        Some(DrawingPosition { view, x, y })
    };
    for button in &mut details.buttons {
        button.position = shown(&button.button).or(button.position.take());
    }
    for zone in &mut details.zones {
        zone.position = shown(&format!("zone-{}", zone.zone));
    }
}

/// Where each button's label goes beside its drawing: `(side, row, rows)`, left (0) or right
/// (1) of the drawing as the button is on the left or right half of it, then from the top down
/// as the buttons are; `None` for a button on no drawing (listed beside them).
pub fn place(buttons: &[MouseButton]) -> Vec<Option<(i32, i32, i32)>> {
    let places: Vec<_> = buttons
        .iter()
        .map(|button| {
            let position = button.position.as_ref();
            position
                .filter(|position| position.view == "top" || position.view == "left")
                .map(|position| {
                    (
                        position.view.as_str(),
                        i32::from(position.x >= 0.5),
                        position.y,
                        position.x,
                    )
                })
        })
        .collect();
    beside(&places)
}

/// As [`place`], from each button's drawing, side, `y` and `x`.
pub fn beside(places: &[Option<(&str, i32, f32, f32)>]) -> Vec<Option<(i32, i32, i32)>> {
    places
        .iter()
        .map(|place| {
            let (view, side, y, x) = (*place)?;
            let mut row = 0;
            let mut rows = 0;
            for other in places.iter().flatten() {
                if other.0 == view && other.1 == side {
                    rows += 1;
                    if (other.2, other.3) < (y, x) {
                        row += 1;
                    }
                }
            }
            Some((side, row, rows))
        })
        .collect()
}

/// A button's action as the page shows it; `None`: not known.
pub fn action_view(action: Option<&ButtonAction>, names: &KeyNames) -> MouseAction {
    let (kind, code, modifiers, name, text) = match action {
        Some(ButtonAction::Mouse { buttons }) => ("mouse", i32::from(*buttons), 0, "", String::new()),
        Some(ButtonAction::Key { usage, modifiers }) => (
            "key",
            i32::from(*usage),
            i32::from(*modifiers),
            "",
            names.text(*usage, *modifiers),
        ),
        Some(ButtonAction::Media { usage }) => ("media", i32::from(*usage), 0, "", String::new()),
        Some(ButtonAction::Special { name }) => ("special", 0, 0, name.as_str(), String::new()),
        Some(ButtonAction::Macro { name }) => ("macro", 0, 0, name.as_deref().unwrap_or_default(), String::new()),
        Some(ButtonAction::Pc { name }) => ("pc", 0, 0, name.as_str(), String::new()),
        Some(ButtonAction::Disabled) => ("disabled", 0, 0, "", String::new()),
        Some(ButtonAction::Unknown) | None => ("unknown", 0, 0, "", String::new()),
    };
    MouseAction {
        kind: kind.into(),
        code,
        modifiers,
        name: name.into(),
        text: text.into(),
    }
}

/// The action the page asks for: `kind` and its value as [`MouseAction`] holds them.
pub fn action_of(kind: &str, code: i32, modifiers: i32, name: &str) -> Option<ButtonAction> {
    Some(match kind {
        "mouse" => ButtonAction::Mouse {
            buttons: u16::try_from(code).ok()?,
        },
        "key" => {
            let usage = u8::try_from(code).ok()?;
            // A modifier key holds its own bit too, as when it is pressed alone in the frame
            // (the mouse sends it in the modifier byte).
            let own = crate::keys::modifier_bit(usage).unwrap_or(0);
            ButtonAction::Key {
                usage,
                modifiers: u8::try_from(modifiers).ok()? | own,
            }
        }
        "media" => ButtonAction::Media {
            usage: u16::try_from(code).ok()?,
        },
        "special" => ButtonAction::Special { name: name.to_owned() },
        "macro" | "pc" if name.is_empty() => return None,
        "macro" => ButtonAction::Macro {
            name: Some(name.to_owned()),
        },
        "pc" => ButtonAction::Pc { name: name.to_owned() },
        "disabled" => ButtonAction::Disabled,
        _ => return None,
    })
}

/// The effect the page asks for a zone.
pub fn effect_of(kind: &str, colour: Color, period: i32, brightness: i32) -> Option<LightingEffect> {
    let color = hex_of(colour);
    let period_ms = || u16::try_from(period).ok().filter(|&period| period > 0);
    let brightness = u8::try_from(brightness.clamp(1, 100)).ok()?;
    Some(match kind {
        "off" => LightingEffect::Off,
        "fixed" => LightingEffect::Fixed { color },
        "breathing" => LightingEffect::Breathing {
            color,
            period_ms: period_ms()?,
            brightness,
        },
        "cycle" => LightingEffect::Cycle {
            period_ms: period_ms()?,
            brightness,
        },
        _ => return None,
    })
}

/// "RRGGBB" as a colour; white when it is not one.
pub fn colour_of(hex: &str) -> Color {
    let channel = |index: usize| {
        hex.get(index..index + 2)
            .and_then(|digits| u8::from_str_radix(digits, 16).ok())
    };
    match (hex.len(), channel(0), channel(2), channel(4)) {
        (6, Some(red), Some(green), Some(blue)) => Color::from_rgb_u8(red, green, blue),
        _ => Color::from_rgb_u8(255, 255, 255),
    }
}

/// A colour as "RRGGBB".
pub fn hex_of(colour: Color) -> String {
    format!("{:02X}{:02X}{:02X}", colour.red(), colour.green(), colour.blue())
}

/// What the user typed as a colour ("#ff8800", "FF8800"), if it is one.
pub fn parse_hex(text: &str) -> Option<String> {
    let digits = text.trim().trim_start_matches('#');
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit())).then(|| digits.to_ascii_uppercase())
}

/// The list of every key, as the page shows it. A key is grouped by where it is, except that
/// the letters are the keys named by a letter on the user's layout, in alphabetical order (on
/// AZERTY, "M" is where QWERTY has ";", and "," where it has "M").
pub fn key_choices(names: &KeyNames) -> Vec<crate::KeyChoice> {
    let mut keys: Vec<crate::KeyChoice> = names
        .all()
        .map(|(usage, group, name)| {
            let mut letters = name.chars();
            let letter = letters.next().is_some_and(char::is_alphabetic) && letters.next().is_none();
            let group = match group {
                "letters" | "symbols" if letter => "letters",
                "letters" => "symbols",
                other => other,
            };
            crate::KeyChoice {
                usage: i32::from(usage),
                name: SharedString::from(name),
                group: group.into(),
            }
        })
        .collect();
    // Stable: only the letters move, among themselves (the others share the same key).
    keys.sort_by_key(|key| {
        if key.group == "letters" {
            key.name.to_lowercase()
        } else {
            String::new()
        }
    });
    keys
}

/// The same, group by group, in the order of [`crate::keys::GROUPS`].
pub fn key_groups(keys: &[crate::KeyChoice]) -> Vec<(&'static str, Vec<crate::KeyChoice>)> {
    crate::keys::GROUPS
        .iter()
        .map(|group| {
            let keys = keys.iter().filter(|key| key.group == *group).cloned().collect();
            (*group, keys)
        })
        .collect()
}

/// Tenths of a millimetre: "0.7", "1".
fn millimetres(tenths: u8) -> SharedString {
    slint::format!("{}", f32::from(tenths) / 10.0)
}

#[cfg(test)]
mod tests {
    use rigsapp_ipc::{DpiRange, DrawingPosition, MouseZone, OnboardProfile};

    use super::*;

    fn position(view: &str, x: f32, y: f32) -> Option<DrawingPosition> {
        Some(DrawingPosition {
            view: view.into(),
            x,
            y,
        })
    }

    fn button(id: &str, position: Option<DrawingPosition>) -> MouseButton {
        MouseButton {
            button: id.into(),
            name: id.to_uppercase(),
            fr: None,
            position,
            action: ButtonAction::Mouse { buttons: 1 },
            g_shift_action: Some(ButtonAction::Disabled),
            factory: Some(ButtonAction::Mouse { buttons: 1 }),
            factory_g_shift: Some(ButtonAction::Macro { name: None }),
        }
    }

    pub fn g502() -> MouseDetails {
        MouseDetails {
            device: "g502".into(),
            name: "Logitech G502 HERO".into(),
            onboard: true,
            profiles: (1..=5)
                .map(|number| OnboardProfile {
                    number,
                    enabled: number == 2,
                    active: number == 2,
                    name: None,
                    valid: true,
                })
                .collect(),
            profile: 2,
            dpi_ranges: vec![DpiRange {
                min: 100,
                max: 25600,
                step: 50,
            }],
            dpi_slots: vec![Some(400), Some(800), Some(1600), Some(3200), None],
            default_dpi_slot: 2,
            shift_dpi_slot: Some(0),
            dpi_slot_in_use: Some(2),
            dpi_in_use: Some(1600),
            report_interval_ms: 1,
            tuning: None,
            settings: Vec::new(),
            untested: false,
            report_intervals_ms: vec![1, 2, 4, 8],
            g_shift: true,
            macros: true,
            angle_snapping: None,
            sleep: None,
            zones: vec![MouseZone {
                zone: "logo".into(),
                name: "Logo".into(),
                fr: Some("Logo".into()),
                position: position("top", 0.5, 0.72),
                effect: LightingEffect::Fixed { color: "00B4FF".into() },
                effects: vec!["off".into(), "fixed".into(), "breathing".into(), "cycle".into()],
            }],
            buttons: vec![
                button("left", position("top", 0.32, 0.16)),
                button("g8", position("top", 0.16, 0.20)),
                button("right", position("top", 0.70, 0.16)),
                button("g4", position("left", 0.52, 0.36)),
                button("g5", position("left", 0.36, 0.34)),
                button("hidden", None),
            ],
            pending: false,
            can_undo: false,
            not_written: None,
        }
    }

    #[test]
    fn shows_the_profile_and_its_dpi() {
        let mut view = MouseView::default();
        assert!(!view.card(true, false).read);
        let mut mouse = g502();
        // A mouse without a drawing of its own: the base says where its buttons are.
        mouse.device = "generic".into();
        view.set(mouse);
        let card = view.card(true, false);
        assert!(card.read && card.profile_active && card.ram_possible && !card.ram);
        assert_eq!((card.top_rows, card.left_rows, card.unplaced), (2, 1, 1));
        assert_eq!(
            (card.dpi_min, card.dpi_max, card.dpi_step, card.dpi_slots),
            (100, 25600, 50, 5)
        );
        let slots = view.slots(false);
        assert_eq!(slots.len(), 4, "the unused slot is not listed");
        assert!(slots[2].is_default && slots[2].in_use && slots[0].is_shift);
        let rates: Vec<i32> = view.rates().iter().map(|rate| rate.hertz).collect();
        assert_eq!(rates, [125, 250, 500, 1000]);
        assert!(view.rates()[3].chosen);
        let chips = view.profile_chips();
        assert!(chips[1].shown && chips[1].active && !chips[0].enabled);
    }

    #[test]
    fn places_the_labels_beside_their_drawing() {
        let places = place(&g502().buttons);
        // Top view: g8 and left on the left half (g8 lower), right alone on the right.
        assert_eq!(places[0], Some((0, 0, 2)), "left");
        assert_eq!(places[1], Some((0, 1, 2)), "g8");
        assert_eq!(places[2], Some((1, 0, 1)), "right");
        // Left view: g5 (left half), g4 (right half).
        assert_eq!(places[3], Some((1, 0, 1)), "g4");
        assert_eq!(places[4], Some((0, 0, 1)), "g5");
        assert_eq!(places[5], None, "no position: listed apart");
        let rows = MouseView {
            details: Some(g502()),
            ..MouseView::default()
        }
        .buttons(false, &KeyNames::english());
        assert_eq!(rows[5].view, "");
        assert!(rows[0].has_factory);
    }

    #[test]
    fn the_g_shift_layer_hides_unusable_factory_actions() {
        let view = MouseView {
            details: Some(g502()),
            ..MouseView::default()
        };
        let rows = view.buttons(true, &KeyNames::english());
        assert_eq!(rows[0].action.kind, "disabled");
        assert!(!rows[0].has_factory, "a factory macro cannot be given back");
    }

    #[test]
    fn shows_changes_ahead() {
        let mut view = MouseView::default();
        assert!(!view.show_ahead(&MouseEdit::ReportRate { interval_ms: 2 }, false));
        view.set(g502());
        assert!(view.show_ahead(&MouseEdit::Dpi { slot: 2, dpi: 1800 }, false));
        let details = view.details().unwrap();
        assert_eq!(details.dpi_slots[2], Some(1800));
        assert_eq!(details.dpi_in_use, Some(1800), "the slot in use follows");
        assert!(details.pending && details.can_undo);
        // A slot added after the last one used; not one further.
        assert!(view.show_ahead(&MouseEdit::Dpi { slot: 4, dpi: 6400 }, false));
        assert!(
            !view.show_ahead(&MouseEdit::Dpi { slot: 4, dpi: 6400 }, false),
            "same value"
        );
        let mut short = g502();
        short.dpi_slots = vec![Some(800), None, None, None, None];
        view.set(short);
        assert!(!view.show_ahead(&MouseEdit::Dpi { slot: 3, dpi: 6400 }, false));
        // Fewer slots: the default and shift ones follow.
        view.set(g502());
        view.show_ahead(&MouseEdit::DpiSlots { values: vec![400, 800] }, false);
        let details = view.details().unwrap();
        assert_eq!(details.dpi_slots, [Some(400), Some(800), None, None, None]);
        assert_eq!((details.default_dpi_slot, details.dpi_slot_in_use), (1, Some(1)));
        // One slot removed: the default, shift and in-use slots keep their DPI.
        view.set(g502());
        view.show_ahead(&MouseEdit::RemoveDpiSlot { slot: 1 }, false);
        let details = view.details().unwrap();
        assert_eq!(details.dpi_slots, [Some(400), Some(1600), Some(3200), None, None]);
        assert_eq!(
            (details.default_dpi_slot, details.shift_dpi_slot),
            (1, Some(0)),
            "1600 DPI and 400 DPI still"
        );
        assert_eq!((details.dpi_slot_in_use, details.dpi_in_use), (Some(1), Some(1600)));
        // The one in use removed: the next one takes its place.
        view.show_ahead(&MouseEdit::RemoveDpiSlot { slot: 1 }, false);
        let details = view.details().unwrap();
        assert_eq!((details.dpi_slot_in_use, details.dpi_in_use), (Some(1), Some(3200)));
        // RAM only waits for the write.
        assert!(!view.ram_possible());
        // A button, a factory action, the lighting.
        view.show_ahead(
            &MouseEdit::Button {
                button: "g4".into(),
                g_shift: false,
                action: ButtonAction::Key {
                    usage: 0x06,
                    modifiers: 1,
                },
            },
            false,
        );
        assert_eq!(view.buttons(false, &KeyNames::english())[3].action.text, "Ctrl+C");
        view.show_ahead(
            &MouseEdit::ButtonFactory {
                button: "g4".into(),
                g_shift: false,
            },
            false,
        );
        assert_eq!(view.buttons(false, &KeyNames::english())[3].action.kind, "mouse");
        view.show_ahead(
            &MouseEdit::Lighting {
                zone: "logo".into(),
                effect: LightingEffect::Off,
            },
            false,
        );
        assert_eq!(view.zones(false)[0].effect, "off");
    }

    #[test]
    fn tries_in_ram_without_touching_the_profile() {
        let mut view = MouseView::default();
        view.set(g502());
        assert!(view.show_ahead(&MouseEdit::Dpi { slot: 2, dpi: 900 }, true));
        assert_eq!(view.details().unwrap().dpi_slots[2], Some(1600), "the profile stays");
        assert!(!view.details().unwrap().pending);
        assert_eq!(view.slots(true)[2].dpi, 900, "the slot in use shows the live DPI");
        assert_eq!(view.slots(false)[2].dpi, 1600);
        let red = LightingEffect::Fixed { color: "FF0000".into() };
        assert!(view.show_ahead(
            &MouseEdit::Lighting {
                zone: "logo".into(),
                effect: red,
            },
            true
        ));
        assert_eq!(view.zones(true)[0].colour, colour_of("FF0000"));
        assert_eq!(view.zones(false)[0].colour, colour_of("00B4FF"));
        let back = view.leave_ram();
        assert_eq!(
            back,
            [("logo".to_owned(), LightingEffect::Fixed { color: "00B4FF".into() })]
        );
        assert_eq!(view.zones(true)[0].colour, colour_of("00B4FF"), "forgotten");
        // Not the profile in use: nothing to try.
        let mut other = g502();
        other.profile = 3;
        view.set(other);
        assert!(!view.ram_possible());
    }

    #[test]
    fn reads_what_the_page_asks() {
        assert_eq!(
            action_of("key", 0x14, 3, ""),
            Some(ButtonAction::Key {
                usage: 0x14,
                modifiers: 3
            })
        );
        assert_eq!(action_of("mouse", 8, 0, ""), Some(ButtonAction::Mouse { buttons: 8 }));
        assert_eq!(action_of("key", 300, 0, ""), None);
        // Ctrl chosen in the list holds its bit, as when pressed alone in the frame.
        assert_eq!(
            action_of("key", 0xE0, 0, ""),
            Some(ButtonAction::Key {
                usage: 0xE0,
                modifiers: 1
            })
        );
        assert_eq!(action_of("macro", 0, 0, ""), None);
        let colour = colour_of("FF8800");
        assert_eq!(hex_of(colour), "FF8800");
        assert_eq!(colour_of("nope"), colour_of("FFFFFF"));
        assert_eq!(parse_hex(" #ff8800 "), Some("FF8800".into()));
        assert_eq!(parse_hex("ff88"), None);
        assert_eq!(
            effect_of("breathing", colour, 3000, 150),
            Some(LightingEffect::Breathing {
                color: "FF8800".into(),
                period_ms: 3000,
                brightness: 100
            })
        );
        assert_eq!(effect_of("cycle", colour, 0, 50), None);
        let keys = key_choices(&KeyNames::english());
        assert!(keys.iter().any(|key| key.name == "F13"));
        let groups = key_groups(&keys);
        assert_eq!(groups.iter().map(|(_, keys)| keys.len()).sum::<usize>(), keys.len());

        // AZERTY: the letters as the keys name them, in alphabetical order.
        let azerty = KeyNames::with(&[
            (0x04, "Q"),
            (0x14, "A"),
            (0x1A, "Z"),
            (0x1D, "W"),
            (0x10, ","),
            (0x33, "M"),
        ]);
        let keys = key_choices(&azerty);
        let groups = key_groups(&keys);
        let letters: Vec<(i32, &str)> = groups[0].1.iter().map(|key| (key.usage, key.name.as_str())).collect();
        assert_eq!(groups[0].0, "letters");
        assert_eq!(letters.len(), 26);
        assert_eq!(letters[0], (0x14, "A"));
        assert!(letters.contains(&(0x33, "M")));
        assert_eq!(letters[25], (0x1A, "Z"));
        assert!(
            groups
                .iter()
                .any(|(group, keys)| *group == "symbols" && keys.iter().any(|key| key.name == ","))
        );
        assert_eq!(groups[0].1[0].name, "A");
    }
}
