//! The demo's mice: a G502 X LIGHTSPEED and a G502 HERO made up from Rigsapp's device base (its buttons, their names
//! and places on the drawings), changed as the service would change the real one, with the same
//! rules as the page shows its changes ahead ([`crate::view::mouse::apply`]). Nothing is
//! written anywhere; "pending" never shows (the demo has nothing to wait for).

use rigsapp_core::device_db::{DeviceDb, Position, View};
use rigsapp_ipc::{
    ButtonAction, DeviceSetting, DpiRange, DrawingPosition, LightingEffect, MouseButton, MouseDetails, MouseEdit,
    MouseSleep, MouseTuning, MouseZone, OnboardProfile, SettingKind, SleepDelay,
};

use crate::view::mouse::apply;

/// The made-up mouse: each of its five profiles in detail, and what "undo" goes back to.
pub struct DemoMouse {
    profiles: Vec<MouseDetails>,
    mark: Option<Vec<MouseDetails>>,
}

/// The settings of a mouse whose clicks measure how far they are pressed.
fn analog(details: MouseDetails) -> MouseDetails {
    let range = |setting: &str, detail, min, max, value| DeviceSetting {
        setting: setting.to_owned(),
        detail,
        kind: SettingKind::Range {
            min,
            max,
            step: 1,
            value,
        },
    };
    let choice = |setting: &str, values: &[i32], value| DeviceSetting {
        setting: setting.to_owned(),
        detail: 0,
        kind: SettingKind::Choice {
            values: values.to_vec(),
            value,
        },
    };
    MouseDetails {
        settings: vec![
            range("left-click-point", 0, 1, 10, 4),
            range("left-rapid-trigger", 0, 0, 5, 2),
            range("left-haptics", 0, 0, 5, 3),
            range("right-click-point", 0, 1, 10, 4),
            range("right-rapid-trigger", 0, 0, 5, 0),
            range("right-haptics", 0, 0, 5, 3),
            choice("wireless-rate", &[125, 250, 500, 1000, 2000, 4000, 8000], 2000),
            choice("wired-rate", &[125, 250, 500, 1000], 1000),
            choice("lift-off", &[1, 2, 3], 2),
            range("dpi-vertical-1", 800, 100, 44_000, 800),
            range("bunny-hop", 0, 0, 1000, 0),
        ],
        report_intervals_ms: Vec::new(),
        untested: true,
        ..details
    }
}

impl DemoMouse {
    /// The mouse `id` of the device base.
    pub fn new(id: &str) -> Self {
        let made_up = |number| {
            let details = profile(id, number);
            match id {
                "x3pro" => tuned(details),
                "superstrike2" => analog(details),
                _ => details,
            }
        };
        let profiles = (1..=5).map(made_up).collect();
        Self { profiles, mark: None }
    }

    /// Profile `number`; `None`: the one in use.
    pub fn details(&self, number: Option<u8>) -> Result<MouseDetails, String> {
        let number = number.unwrap_or_else(|| self.active());
        let mut details = self
            .profiles
            .get(usize::from(number).wrapping_sub(1))
            .cloned()
            .ok_or_else(|| format!("there is no profile {number}"))?;
        details.can_undo = self.mark.as_ref().is_some_and(|mark| *mark != self.profiles);
        Ok(details)
    }

    pub fn mark(&mut self) {
        self.mark = Some(self.profiles.clone());
    }

    /// The profiles' settings back to the mark; which profiles are enabled and in use stays
    /// (as with the service: those are not changes to a profile).
    pub fn undo(&mut self, number: Option<u8>) -> Result<MouseDetails, String> {
        if let Some(mark) = &self.mark {
            for (details, marked) in self.profiles.iter_mut().zip(mark) {
                details.dpi_slots.clone_from(&marked.dpi_slots);
                details.default_dpi_slot = marked.default_dpi_slot;
                details.shift_dpi_slot = marked.shift_dpi_slot;
                details.report_interval_ms = marked.report_interval_ms;
                details.angle_snapping = marked.angle_snapping;
                details.sleep = marked.sleep;
                details.tuning.clone_from(&marked.tuning);
                details.zones.clone_from(&marked.zones);
                details.buttons.clone_from(&marked.buttons);
                if let Some(slot) = details.dpi_slot_in_use {
                    details.dpi_in_use = details.dpi_slots.get(usize::from(slot)).copied().flatten();
                }
            }
        }
        self.details(number)
    }

    pub fn edit(&mut self, number: Option<u8>, ram: bool, edit: &MouseEdit) -> Result<MouseDetails, String> {
        let number = number.unwrap_or_else(|| self.active());
        let index = usize::from(number).wrapping_sub(1);
        if index >= self.profiles.len() {
            return Err(format!("there is no profile {number}"));
        }
        match edit {
            MouseEdit::ProfileEnabled { enabled } => {
                if !enabled && (number == self.active() || self.enabled_count() == 1) {
                    return Err("the active profile and the last enabled one cannot be disabled".to_owned());
                }
            }
            MouseEdit::ActivateProfile if !self.profiles[index].profiles[index].enabled => {
                return Err(format!("profile {number} is disabled: enable it first"));
            }
            _ => {}
        }
        apply(&mut self.profiles[index], edit, ram);
        // What concerns every profile (enabled, in use), and the live DPI.
        let shared = self.profiles[index].clone();
        for (other, details) in self.profiles.iter_mut().enumerate() {
            details.profiles.clone_from(&shared.profiles);
            if other != index {
                details.dpi_slot_in_use = None;
                details.dpi_in_use = None;
            }
        }
        self.details(Some(number))
    }

    fn active(&self) -> u8 {
        self.profiles
            .first()
            .and_then(|details| details.profiles.iter().find(|profile| profile.active))
            .map_or(1, |profile| profile.number)
    }

    fn enabled_count(&self) -> usize {
        self.profiles.first().map_or(0, |details| {
            details.profiles.iter().filter(|profile| profile.enabled).count()
        })
    }
}

/// The same as an Attack Shark X3 Pro has it: every setting of its own, one profile at a time.
fn tuned(details: MouseDetails) -> MouseDetails {
    let click = |buttons| Some(ButtonAction::Mouse { buttons });
    let factory = |button: &str| match button {
        "left" => click(1),
        "right" => click(2),
        "middle" => click(4),
        "back" => click(8),
        "forward" => click(16),
        _ => Some(ButtonAction::Special {
            name: "dpi-cycle".into(),
        }),
    };
    let delay = |delay: &str, seconds| SleepDelay {
        delay: delay.into(),
        seconds,
    };
    MouseDetails {
        profiles: details
            .profiles
            .iter()
            .map(|profile| OnboardProfile {
                enabled: true,
                ..profile.clone()
            })
            .collect(),
        dpi_ranges: vec![DpiRange {
            min: 50,
            max: 26_000,
            step: 50,
        }],
        dpi_slots: [800, 1600, 2400, 3200, 5000, 26_000].map(Some).to_vec(),
        shift_dpi_slot: None,
        dpi_in_use: details.dpi_slot_in_use.map(|_| 1600),
        report_intervals_ms: Vec::new(),
        g_shift: false,
        sleep: None,
        tuning: Some(MouseTuning {
            report_rate_hz: 1000,
            report_rates_hz: vec![125, 250, 500, 1000, 2000, 4000, 8000],
            debounce_ms: 4,
            min_debounce_ms: 1,
            max_debounce_ms: 10,
            lift_off_tenths: 10,
            lift_offs_tenths: vec![10, 20],
            ripple_control: false,
            motion_sync: Some(true),
            delays: vec![
                delay("radio", 120),
                delay("radio-deep", 600),
                delay("bluetooth", 120),
                delay("bluetooth-deep", 600),
            ],
            max_delay_s: 3600,
            dpi_colours: ["FF0000", "0000FF", "00FF00", "FFFF00", "00FFFF", "FF00FF"]
                .map(str::to_owned)
                .to_vec(),
            functions: ["dpi-cycle", "dpi-up", "profile-cycle"].map(str::to_owned).to_vec(),
        }),
        zones: Vec::new(),
        buttons: details
            .buttons
            .iter()
            .map(|button| MouseButton {
                action: factory(&button.button).unwrap_or(ButtonAction::Disabled),
                factory: factory(&button.button),
                g_shift_action: None,
                factory_g_shift: None,
                ..button.clone()
            })
            .collect(),
        ..details
    }
}

/// Profile `number` of a made-up G502: the factory one, different DPI and lighting in each.
fn profile(id: &str, number: u8) -> MouseDetails {
    let spec = DeviceDb::builtin().ok().and_then(|db| db.find_id(id).cloned());
    let position = |position: Option<&Position>| {
        position.map(|position| DrawingPosition {
            view: match position.view {
                View::Top => "top",
                View::Left => "left",
            }
            .to_owned(),
            x: position.x,
            y: position.y,
        })
    };
    let special = |name: &str| ButtonAction::Special { name: name.into() };
    let factory = |button: &str| match button {
        "left" => ButtonAction::Mouse { buttons: 1 },
        "right" => ButtonAction::Mouse { buttons: 2 },
        "middle" => ButtonAction::Mouse { buttons: 4 },
        "g4" => ButtonAction::Mouse { buttons: 8 },
        "g5" => ButtonAction::Mouse { buttons: 16 },
        "g6" => special("dpi-shift"),
        "g7" => special("dpi-down"),
        "g8" => special("dpi-up"),
        "g9" => special("profile-cycle"),
        "tilt-right" => special("wheel-right"),
        _ => special("wheel-left"),
    };
    let buttons = spec
        .as_ref()
        .map(|spec| {
            spec.buttons
                .iter()
                .map(|button| {
                    let mut action = factory(&button.id);
                    // Made-up changes: the back button copies, G7 types a key on profile 2.
                    if number == 2 && button.id == "g4" {
                        action = ButtonAction::Key {
                            usage: 0x06,
                            modifiers: 1,
                        };
                    }
                    MouseButton {
                        button: button.id.clone(),
                        name: button.name.clone(),
                        fr: button.fr.clone(),
                        position: position(button.position.as_ref()),
                        action,
                        g_shift_action: Some(if button.id == "left" {
                            ButtonAction::Mouse { buttons: 1 }
                        } else {
                            ButtonAction::Disabled
                        }),
                        factory: Some(factory(&button.id)),
                        factory_g_shift: Some(ButtonAction::Disabled),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let colours = ["00B4FF", "7353F0", "FF3030", "30FF60", "FFB000"];
    let colour = colours[usize::from(number - 1) % colours.len()].to_owned();
    let zones = spec
        .as_ref()
        .map(|spec| {
            spec.leds
                .iter()
                .map(|led| MouseZone {
                    zone: led.id.clone(),
                    name: led.name.clone(),
                    fr: led.fr.clone(),
                    position: position(led.position.as_ref()),
                    effect: if led.id == "logo" && number == 3 {
                        LightingEffect::Breathing {
                            color: colour.clone(),
                            period_ms: 4000,
                            brightness: 80,
                        }
                    } else if led.id == "logo" && number == 4 {
                        LightingEffect::Cycle {
                            period_ms: 10_000,
                            brightness: 100,
                        }
                    } else {
                        LightingEffect::Fixed { color: colour.clone() }
                    },
                    effects: vec!["off".into(), "fixed".into(), "breathing".into(), "cycle".into()],
                })
                .collect()
        })
        .unwrap_or_default();
    let base = [400, 800, 1600, 3200];
    let active = number == 2;
    MouseDetails {
        device: id.into(),
        name: spec.as_ref().map(|spec| spec.name.clone()).unwrap_or_default(),
        onboard: true,
        profiles: (1..=5)
            .map(|each| OnboardProfile {
                number: each,
                enabled: each <= 3,
                active: each == 2,
                name: None,
                valid: true,
            })
            .collect(),
        profile: number,
        dpi_ranges: vec![DpiRange {
            min: 100,
            max: 25600,
            step: 50,
        }],
        dpi_slots: base
            .iter()
            .map(|dpi| Some(dpi * u16::from(number.min(3))))
            .chain(std::iter::once(None))
            .collect(),
        default_dpi_slot: 1,
        shift_dpi_slot: Some(0),
        dpi_slot_in_use: active.then_some(1),
        dpi_in_use: active.then_some(800 * 2),
        report_interval_ms: 1,
        report_intervals_ms: vec![1, 2, 4, 8],
        g_shift: true,
        macros: true,
        angle_snapping: Some(false),
        sleep: Some(MouseSleep {
            save_power_s: 60,
            switch_off_s: 300,
        }),
        tuning: None,
        settings: Vec::new(),
        untested: false,
        zones,
        buttons,
        pending: false,
        can_undo: false,
        not_written: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_made_up_mouse_answers_as_the_service() {
        let mut mouse = DemoMouse::new("g502");
        let active = mouse.details(None).unwrap();
        assert_eq!(active.profile, 2);
        assert_eq!(active.buttons.len(), 11, "the G502 of the device base");
        assert!(active.buttons.iter().all(|button| button.position.is_some()));
        mouse.mark();
        let changed = mouse.edit(None, false, &MouseEdit::Dpi { slot: 0, dpi: 500 }).unwrap();
        assert_eq!(changed.dpi_slots[0], Some(500));
        assert!(changed.can_undo);
        assert!(
            mouse
                .edit(Some(2), false, &MouseEdit::ProfileEnabled { enabled: false })
                .is_err()
        );
        assert!(mouse.edit(Some(5), false, &MouseEdit::ActivateProfile).is_err());
        let enabled = mouse
            .edit(Some(5), false, &MouseEdit::ProfileEnabled { enabled: true })
            .unwrap();
        assert!(enabled.profiles[4].enabled);
        let used = mouse.edit(Some(5), false, &MouseEdit::ActivateProfile).unwrap();
        assert!(used.profiles[4].active && !used.profiles[1].active);
        assert_eq!(mouse.details(None).unwrap().profile, 5);
        let undone = mouse.undo(Some(2)).unwrap();
        assert_eq!(undone.dpi_slots[0], Some(800));
        assert!(undone.profiles[4].active, "the profile in use stays");
    }
}
