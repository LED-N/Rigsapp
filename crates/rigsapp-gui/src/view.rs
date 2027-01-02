//! What the window shows, worked out from what the service says: no I/O, no window (tested on
//! its own). The texts are in the `.slint` files, where they are translated: here, only values
//! (a kind, a number, a name).

pub mod check;
pub mod desk;
pub mod device_buttons;
pub mod gear;
pub mod keyboard;
pub mod library;
pub mod light;
pub mod logitech_keys;
pub mod mouse;
pub mod onboard;
pub mod pad_settings;
pub mod setup;
pub mod voice;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rigsapp_ipc::{
    Band, Battery, Charge, DeviceDetails, Disguise, EffectDetails, Headset, Listening, LogitechDevice, Microphone,
    MicrophoneState, Output, PartOutcome, PartResult, PresetDetails, PresetEdit, PresetInfo, Setting, State, Status,
};

use crate::headset_page::settable;
use crate::logitech_page::FIRST_PAGE;
use crate::microphones::Told;
use crate::{DeviceCard, HeadsetCard, MeterLevel, MicrophoneCard, NoticeKind, PresetCard, PresetSetting, WirelessCard};

/// Levels below this show as an empty bar.
const QUIETEST_DBFS: f32 = -60.0;
/// A level meter falls back at this speed (a peak meter's), in parts of its scale per second:
/// 40 dB a second.
const FALL_PER_SECOND: f32 = 40.0 / -QUIETEST_DBFS;
/// Its peak mark stays this long, then falls at this speed (20 dB a second).
const PEAK_HOLD: Duration = Duration::from_secs(1);
const PEAK_FALL_PER_SECOND: f32 = 20.0 / -QUIETEST_DBFS;

/// What the home page knows.
#[derive(Debug, Default)]
pub struct Home {
    state: Option<State>,
    selected: HashMap<String, String>,
    /// What each device plugged in says, by its id in the base.
    details: HashMap<String, DeviceDetails>,
    /// The Logitech devices with a page of their own, in the order first seen: each keeps its
    /// page while the window runs.
    logitech: Vec<LogitechDevice>,
    /// The microphones the user named.
    pub told: Told,
}

/// What a new state changed, that the window has to ask about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes {
    /// Devices were plugged in or out: their details are to be read.
    pub devices: bool,
    /// Another profile is active: the list may have changed too.
    pub profile: bool,
    /// The microphone changed (another one, plugged or unplugged, another preset…): the lists
    /// of the microphone page are to be read again.
    pub microphone: bool,
    /// The microphone's preset changed (edited, saved by hand, another one): to be read again.
    pub preset: bool,
    /// The headset plays to another output: the list of outputs says which one is chosen.
    pub headset_output: bool,
    /// The service changed the mouse, or the mouse said something (a profile or DPI button):
    /// the mouse page is to be read again.
    pub mouse: bool,
    /// The service changed the keyboard (colours stored, a profile applied, another keyboard):
    /// the keyboard page is to be read again.
    pub keyboard: bool,
    /// What the keyboard's keys and screen do changed, or the game in front.
    pub setup: bool,
    /// What is on the key decks, or which are plugged in.
    pub decks: bool,
    /// A headset whose settings Rigsapp can change was plugged in or out.
    pub headset_plugged: bool,
    /// Its settings may have changed: the headset page is to be read again.
    pub headset: bool,
    /// The equalizer was turned on or off, or plays in other headphones.
    pub equalizer: bool,
    /// Settings of the Logitech devices may have changed: their page is to be read again.
    pub logitech: bool,
}

impl Home {
    pub fn new(told: Told) -> Self {
        Self {
            told,
            ..Self::default()
        }
    }

    pub fn state(&self) -> Option<&State> {
        self.state.as_ref()
    }

    pub fn set_state(&mut self, state: State) -> Changes {
        let changes = match &self.state {
            None => Changes {
                devices: true,
                profile: true,
                microphone: true,
                preset: true,
                headset_output: true,
                mouse: true,
                keyboard: true,
                setup: true,
                decks: true,
                headset_plugged: true,
                headset: true,
                logitech: true,
                equalizer: true,
            },
            Some(old) => Changes {
                // A replug can swap two units of the same model. A live verification
                // alone must not trigger another read (or a change of audio endpoint).
                devices: old.devices != state.devices
                    || state.inventory.iter().filter(|e| e.configurable()).any(|new| {
                        !old.inventory
                            .iter()
                            .any(|e| e.instance == new.instance && (!e.verified || new.verified))
                    }),
                profile: old.profile != state.profile,
                // An edit of the preset changes only its revision (and what undoing can do),
                // and the headset has its own news (playing, recording…): the lists stay as
                // they are (the page would read them again at each move of a slider otherwise).
                microphone: MicrophoneState {
                    preset_revision: state.microphone.preset_revision,
                    can_undo: state.microphone.can_undo,
                    muted: state.microphone.muted,
                    disguise: state.microphone.disguise.clone(),
                    headset: state.microphone.headset.clone(),
                    ..old.microphone.clone()
                } != state.microphone,
                preset: old.microphone.preset_revision != state.microphone.preset_revision
                    || old.microphone.preset != state.microphone.preset,
                headset_output: headset_output(old) != headset_output(&state),
                mouse: old.mouse_revision != state.mouse_revision,
                keyboard: old.keyboard_revision != state.keyboard_revision,
                setup: old.setup_revision != state.setup_revision,
                decks: old.deck_revision != state.deck_revision || old.decks != state.decks,
                headset_plugged: settable(old) != settable(&state),
                headset: old.headset_revision != state.headset_revision,
                equalizer: (old.equalizer.on, &old.equalizer.headphones)
                    != (state.equalizer.on, &state.equalizer.headphones),
                logitech: old.logitech_revision != state.logitech_revision || old.logitech != state.logitech,
            },
        };
        for device in state.logitech.iter().filter(|device| device.base.is_none()) {
            match self.logitech.iter_mut().find(|known| known.key == device.key) {
                Some(known) => known.clone_from(device),
                None => self.logitech.push(device.clone()),
            }
        }
        if let Some(old) = &self.state {
            for entry in state.inventory.iter().filter(|e| e.configurable()) {
                if !old.inventory.iter().any(|e| e.instance == entry.instance)
                    && let Some(id) = &entry.model
                {
                    self.details.remove(id);
                }
            }
        }
        // Unplugged devices: forget what they said.
        self.details
            .retain(|id, _| state.devices.iter().any(|device| &device.id == id));
        self.state = Some(state);
        changes
    }

    pub fn set_details(&mut self, details: Vec<DeviceDetails>) {
        self.details = details
            .into_iter()
            .map(|details| (details.device.id.clone(), details))
            .collect();
    }

    /// The service is gone: nothing it said holds any more.
    pub fn clear(&mut self) {
        self.state = None;
        self.details.clear();
    }

    pub fn has_controller(&self) -> bool {
        let listed = self.state.iter().flat_map(|state| &state.inventory);
        listed.into_iter().any(rigsapp_core::inventory::Entry::controller) || self.pads().next().is_some()
    }

    /// The Logitech device a page is about, plugged in or not.
    pub fn logitech_device(&self, page: i32) -> Option<&LogitechDevice> {
        let index = usize::try_from(page.checked_sub(FIRST_PAGE)?).ok()?;
        self.logitech.get(index)
    }

    /// What the mouse of the mouse page is among the Logitech devices.
    pub fn logitech_of_mouse(&self) -> Option<&str> {
        let id = &self.mouse()?.id;
        let devices = &self.state.as_ref()?.logitech;
        let known = devices.iter().find(|device| device.base.as_ref() == Some(id));
        known.map(|device| device.key.as_str())
    }

    pub fn select_device(&mut self, id: &str) {
        if let Some(device) = self.state.as_ref().and_then(|s| s.devices.iter().find(|d| d.id == id)) {
            self.selected.insert(device.kind.clone(), device.id.clone());
        }
    }

    fn selected_device(&self, kind: &str) -> Option<&rigsapp_ipc::Device> {
        let devices = &self.state.as_ref()?.devices;
        if let Some(selected) = self.selected.get(kind) {
            return devices.iter().find(|d| d.kind == kind && &d.id == selected);
        }
        devices.iter().find(|d| d.kind == kind)
    }

    /// The mouse selected from the home cards.
    pub fn mouse(&self) -> Option<&rigsapp_ipc::Device> {
        self.selected_device("mouse")
    }

    /// The first keyboard of the device base plugged in: the one the keyboard page shows.
    pub fn keyboard(&self) -> Option<&rigsapp_ipc::Device> {
        self.selected_device("keyboard")
    }

    /// The name Windows gives the microphone Rigsapp handles.
    pub fn microphone_name(&self) -> Option<&str> {
        self.state.as_ref()?.microphone.chosen.as_deref()
    }

    pub fn active_profile(&self) -> Option<&str> {
        self.state.as_ref()?.profile.as_deref()
    }

    /// The profile a game put in place of the active one, while it is in front.
    pub fn game_profile(&self) -> Option<&str> {
        self.state.as_ref()?.game_profile.as_deref()
    }

    pub fn device_cards(&self) -> Vec<DeviceCard> {
        let Some(state) = &self.state else {
            return Vec::new();
        };
        state
            .devices
            .iter()
            .map(|device| {
                let details = self.details.get(&device.id);
                DeviceCard {
                    id: device.id.as_str().into(),
                    kind: device.kind.as_str().into(),
                    name: device.name.as_str().into(),
                    details_read: details.is_some(),
                    profile: details.and_then(|d| d.onboard_profile).map_or(0, i32::from),
                    dpi: details
                        .and_then(|d| d.dpi)
                        .and_then(|dpi| i32::try_from(dpi).ok())
                        .unwrap_or(0),
                    firmware: details.and_then(|d| d.firmware.as_deref()).unwrap_or_default().into(),
                    error: details.and_then(|d| d.error.as_deref()).unwrap_or_default().into(),
                }
            })
            .collect()
    }

    pub fn inventory(&self) -> &[rigsapp_core::inventory::Entry] {
        self.state.as_ref().map_or(&[], |s| s.inventory.as_slice())
    }

    pub fn inventory_changed(&self, next: &State) -> bool {
        self.state.as_ref().is_none_or(|old| old.inventory != next.inventory)
    }

    pub fn inventory_rows(&self, text: crate::InventoryText<'_>) -> Vec<crate::InventoryRow> {
        use rigsapp_core::inventory::{Access, Feature, Support};
        let Some(state) = &self.state else { return Vec::new() };
        state
            .inventory
            .iter()
            .map(|entry| {
                let features = entry
                    .capabilities
                    .iter()
                    .map(|(feature, access)| {
                        let key = match feature {
                            Feature::Dpi => "DPI",
                            Feature::ReportRate => "rate",
                            Feature::Buttons => "buttons",
                            Feature::Lighting => "lighting",
                            Feature::Brightness => "brightness",
                            Feature::Profiles => "profiles",
                            Feature::Battery => "battery",
                            Feature::HeadsetSettings => "headset",
                            Feature::AudioInput => "input",
                            Feature::AudioOutput => "output",
                            Feature::LampArray => "LampArray",
                            Feature::Temperature => "°C",
                            Feature::FanSpeed => "Fan RPM",
                            Feature::PumpSpeed => "Pump RPM",
                            Feature::VirtualPad => "virtual",
                            Feature::KeyboardMouse => "keyboard-mouse",
                            Feature::Triggers => "analog-triggers",
                            Feature::Sticks => "Sticks",
                            Feature::Rumble => "rumble",
                            Feature::Touchpads => "pads",
                            Feature::Motion => "motion",
                            Feature::Paddles => "paddles",
                            Feature::ManualMapping => "manual",
                        };
                        let mode = match access {
                            Access::Read => "read",
                            Access::Detected => "detected",
                            Access::Temporary => "ram",
                            Access::Stored => "stored",
                            Access::TemporaryAndStored => "both",
                        };
                        format!(
                            "{} ({})",
                            text.invoke_feature(key.into()),
                            text.invoke_access(mode.into())
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("  ·  ");
                let status = match entry.support {
                    Support::Controller => "controller",
                    Support::Configurable => "controls",
                    Support::Detected if entry.access(Feature::Temperature) == Some(Access::Read) => "sensor",
                    Support::Detected => "detected",
                    Support::Ambiguous => "ambiguous",
                    Support::Unavailable => "missing",
                    Support::Audio => "audio",
                    Support::Battery => "battery",
                };
                let identity = entry
                    .usb_id
                    .as_ref()
                    .map(|usb| {
                        let suffix = entry.instance.rsplit('-').next().unwrap_or_default();
                        let kind = text.invoke_device_kind(entry.kind.as_str().into());
                        let count = text.invoke_collection_count(entry.collections as i32);
                        format!("{kind}  ·  {count}  ·  {usb}  ·  #{suffix:.6}")
                    })
                    .unwrap_or_default();
                crate::InventoryRow {
                    page: match entry.kind.as_str() {
                        "input" => 1,
                        "output" => 7,
                        "gamepad" if entry.controller() => 6,
                        "cooler" => crate::fans_page::PAGE,
                        "webcam" => crate::webcam_page::PAGE,
                        _ if entry.access(Feature::LampArray).is_some() => 8,
                        _ => 0,
                    },
                    kind: entry.kind.as_str().into(),
                    name: entry.name.as_str().into(),
                    status: status.into(),
                    identity: identity.into(),
                    features: features.into(),
                    verified: entry.verified,
                }
            })
            .collect()
    }

    pub fn wireless_cards(&self) -> Vec<WirelessCard> {
        self.state
            .as_ref()
            .map(|state| state.batteries.iter().map(wireless_card).collect())
            .unwrap_or_default()
    }

    /// The wireless headset whose settings Rigsapp can change: its name.
    pub fn settable_headset(&self) -> Option<&str> {
        settable(self.state.as_ref()?)
    }

    pub fn battery_of(&self, name: &str) -> Option<&Battery> {
        self.state
            .as_ref()?
            .batteries
            .iter()
            .find(|battery| battery.name == name)
    }

    /// The microphone as the service has it, with the switches the user just moved (`wanted`),
    /// until the service's next state says how it went.
    pub fn microphone_card(&self, wanted: Wanted) -> MicrophoneCard {
        let Some(state) = &self.state else {
            return MicrophoneCard::default();
        };
        let mut card = microphone_card(&state.microphone);
        if let Some(windows) = &state.microphone.chosen {
            card.name = self.told.named(windows).name.into();
        }
        if let Some(on) = wanted.on {
            card.on = on;
        }
        if let Some(bypass) = wanted.bypass {
            card.bypass = bypass;
        }
        if let Some(muted) = wanted.muted {
            card.muted = muted;
        }
        card
    }

    /// Rigsapp handles a microphone: it has a preset.
    pub fn microphone_used(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|state| state.microphone.status != Status::Unused)
    }

    /// The revision of the microphone's preset, as the service last said.
    pub fn preset_revision(&self) -> Option<u64> {
        Some(self.state.as_ref()?.microphone.preset_revision)
    }

    /// The service's microphone runs: levels come.
    pub fn microphone_runs(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|state| matches!(state.microphone.status, Status::Running { .. }))
    }

    /// The voice put on, as the service has it; none: the user's own.
    pub fn disguise(&self) -> Option<&Disguise> {
        self.state.as_ref()?.microphone.disguise.as_ref()
    }

    /// The revision of the user's sounds, and those playing.
    pub fn sounds(&self) -> Option<(u64, &[String])> {
        let state = self.state.as_ref()?;
        Some((state.sounds_revision, &state.sounds_playing))
    }

    /// What the headset plays, while Rigsapp handles a microphone.
    pub fn headset(&self) -> Option<&Headset> {
        self.state.as_ref()?.microphone.headset.as_deref()
    }

    /// The headset as the service has it, with the buttons the user just pressed (`wanted`).
    /// `default_output`: the output the list marks as chosen, shown until the headset has
    /// played (Windows' default one).
    pub fn headset_card(&self, wanted: Wanted, default_output: Option<&str>) -> HeadsetCard {
        let Some(headset) = self.headset() else {
            return HeadsetCard {
                listening: "off".into(),
                take_seconds: -1.0,
                ..HeadsetCard::default()
            };
        };
        let listening = wanted.listening.unwrap_or(headset.listening);
        HeadsetCard {
            listening: match listening {
                Listening::Live => "live",
                Listening::Take => "take",
                Listening::Off | Listening::Unknown => "off",
            }
            .into(),
            bypass: wanted.headset_bypass.unwrap_or(headset.bypass),
            output: headset
                .output
                .as_deref()
                .or(default_output)
                .map(short_device_name)
                .unwrap_or_default()
                .into(),
            take_seconds: headset.take_ms.map_or(-1.0, |ms| ms as f32 / 1000.0),
            recording: headset.recording,
            playing: headset.playing,
            problem: headset.problem.as_deref().unwrap_or_default().into(),
            own_voice: wanted.own_voice.map_or(headset.own_voice.on, |(on, _)| on),
            own_volume: i32::from(wanted.own_voice.map_or(headset.own_voice.volume, |(_, volume)| volume)),
            own_problem: headset.own_voice.problem.as_deref().unwrap_or_default().into(),
        }
    }
}

/// The output the headset plays to; `None` without a microphone.
fn headset_output(state: &State) -> Option<Option<String>> {
    state.microphone.headset.as_ref().map(|headset| headset.output.clone())
}

/// The switches the user just moved: shown at once, until the service's next state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Wanted {
    pub on: Option<bool>,
    pub bypass: Option<bool>,
    pub listening: Option<Listening>,
    pub headset_bypass: Option<bool>,
    pub muted: Option<bool>,
    /// On or off, and the volume.
    pub own_voice: Option<(bool, u8)>,
}

/// The microphones to choose from, as the microphone page shows them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MicrophoneList {
    /// Their Windows endpoint IDs, in the order shown.
    pub ids: Vec<String>,
    /// Their short names, or their models' for those the user named.
    pub names: Vec<String>,
    /// The names Windows gives them.
    pub windows: Vec<String>,
    /// The chosen one's position, -1 when none.
    pub chosen: i32,
    /// The chosen one is unplugged.
    pub unplugged: bool,
}

impl MicrophoneList {
    pub fn new(microphones: &[Microphone], told: &Told) -> Self {
        let chosen = microphones.iter().position(|microphone| microphone.chosen);
        Self {
            ids: microphones.iter().map(|microphone| microphone.id.clone()).collect(),
            names: microphones
                .iter()
                .map(|microphone| told.named(&microphone.name).name)
                .collect(),
            windows: microphones.iter().map(|microphone| microphone.name.clone()).collect(),
            chosen: chosen.and_then(|index| i32::try_from(index).ok()).unwrap_or(-1),
            unplugged: chosen.is_some_and(|index| !microphones[index].plugged),
        }
    }

    /// The one to point at when none is chosen: the one the user pointed at (`pointed`, its ID),
    /// else the only one there, or the only one known to be a microphone of its own.
    pub fn suggested(&self, pointed: Option<&str>, told: &Told) -> i32 {
        let place = |index: usize| i32::try_from(index).unwrap_or(-1);
        if self.chosen >= 0 {
            return self.chosen;
        }
        if let Some(index) = pointed.and_then(|id| self.ids.iter().position(|known| known == id)) {
            return place(index);
        }
        let mut known = (0..self.ids.len()).filter(|index| !told.named(&self.windows[*index]).model.is_empty());
        match (self.ids.len(), known.next(), known.next()) {
            (1, _, _) => 0,
            (_, Some(index), None) => place(index),
            _ => -1,
        }
    }
}

/// The outputs the headset can play to, as the microphone page shows them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OutputList {
    /// Their Windows endpoint IDs, in the order shown.
    pub ids: Vec<String>,
    /// Their full names: one device may have several outputs ("Speakers", "Headphones").
    pub names: Vec<String>,
    /// The headset's output (or Windows' default one), -1 when none.
    pub chosen: i32,
}

impl OutputList {
    pub fn new(outputs: &[Output]) -> Self {
        Self {
            ids: outputs.iter().map(|output| output.id.clone()).collect(),
            names: outputs.iter().map(|output| output.name.clone()).collect(),
            chosen: outputs
                .iter()
                .position(|output| output.chosen)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(-1),
        }
    }
}

/// The position of the preset `chosen` (the microphone's), -1 when none, or for a preset file
/// chosen by its path.
pub fn preset_index(presets: &[PresetInfo], chosen: Option<&str>) -> i32 {
    chosen
        .and_then(|chosen| {
            presets
                .iter()
                .position(|preset| preset.name.eq_ignore_ascii_case(chosen))
        })
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

/// The microphone's preset, as the microphone page shows it: as the service last said, with the
/// user's changes shown before the service confirms them ([`PresetView::show_ahead`]).
#[derive(Debug, Default)]
pub struct PresetView {
    details: Option<PresetDetails>,
}

impl PresetView {
    pub fn set(&mut self, details: PresetDetails) {
        self.details = Some(details);
    }

    pub fn clear(&mut self) {
        self.details = None;
    }

    pub fn details(&self) -> Option<&PresetDetails> {
        self.details.as_ref()
    }

    pub fn revision(&self) -> Option<u64> {
        self.details.as_ref().map(|details| details.revision)
    }

    /// Shows `edit` at once, as the service will have it: a value (on its slider's step and
    /// within its range) or a switch. `false` for a change only the service can work out (a
    /// reset, a band added, removed or of another shape): its answer shows it.
    pub fn show_ahead(&mut self, edit: &PresetEdit) -> bool {
        let Some(details) = self.details.as_mut() else {
            return false;
        };
        match edit {
            PresetEdit::EffectOn { effect, on } => match details.effects.get_mut(*effect) {
                Some(effect) => {
                    effect.on = *on;
                    true
                }
                None => false,
            },
            PresetEdit::Setting { effect, key, value } => details
                .effects
                .get_mut(*effect)
                .and_then(|effect| effect.settings.iter_mut().find(|setting| &setting.key == key))
                .map(|setting| setting.value = on_step(setting, *value))
                .is_some(),
            PresetEdit::BandOn { effect, band, on } => details
                .effects
                .get_mut(*effect)
                .and_then(|effect| effect.bands.get_mut(*band))
                .map(|band| band.on = *on)
                .is_some(),
            PresetEdit::BandSetting {
                effect,
                band,
                key,
                value,
            } => details
                .effects
                .get_mut(*effect)
                .and_then(|effect| effect.bands.get_mut(*band))
                .and_then(|band| band.settings.iter_mut().find(|setting| &setting.key == key))
                .map(|setting| setting.value = on_step(setting, *value))
                .is_some(),
            PresetEdit::ResetEffect { .. }
            | PresetEdit::BandKind { .. }
            | PresetEdit::AddBand { .. }
            | PresetEdit::RemoveBand { .. }
            | PresetEdit::RestoreOriginal
            | PresetEdit::Unknown => false,
        }
    }
}

/// What the page builds a preset's cards from: its effects, in order. The same ones: the cards
/// stay and are updated in place, bands included (a slider being dragged keeps its hold, the
/// page does not scroll). Others (another preset): they are built again.
pub fn preset_shape(details: &PresetDetails) -> Vec<String> {
    details.effects.iter().map(|effect| effect.kind.clone()).collect()
}

pub fn preset_card(details: Option<&PresetDetails>) -> PresetCard {
    details.map_or_else(PresetCard::default, |details| PresetCard {
        read: true,
        name: details.name.as_str().into(),
        builtin: details.builtin,
        replaces_builtin: details.replaces_builtin,
    })
}

pub fn setting_row(setting: &Setting) -> PresetSetting {
    PresetSetting {
        key: setting.key.as_str().into(),
        value: setting.value,
        default_value: setting.default,
        minimum: setting.min,
        maximum: setting.max,
        step: setting.step,
        unit: setting.unit.as_str().into(),
        log: setting.log,
    }
}

/// The rows of `settings`: the main ones (always shown), then the others ("More settings").
pub fn setting_rows(settings: &[Setting]) -> (Vec<PresetSetting>, Vec<PresetSetting>) {
    let (main, more): (Vec<&Setting>, Vec<&Setting>) = settings.iter().partition(|setting| setting.main);
    (
        main.into_iter().map(setting_row).collect(),
        more.into_iter().map(setting_row).collect(),
    )
}

/// The frequency of `band`, which names it on its main slider.
pub fn band_frequency(band: &Band) -> f32 {
    band.settings
        .iter()
        .find(|setting| setting.key == "frequency_hz")
        .map_or(0.0, |setting| setting.value)
}

/// How many settings "More settings" opens: an equalizer's are those of its bands.
pub fn more_count(effect: &EffectDetails) -> i32 {
    let count = effect.settings.iter().filter(|setting| !setting.main).count()
        + effect
            .bands
            .iter()
            .map(|band| band.settings.iter().filter(|setting| !setting.main).count())
            .sum::<usize>();
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// Whether resetting `effect` would change nothing: each setting at its default, as the
/// service keeps them (on their steps). An equalizer's reset flattens its bands: each gain at
/// its default, wherever the bands are.
pub fn at_default(effect: &EffectDetails) -> bool {
    let at = |setting: &Setting| on_step(setting, setting.value) == on_step(setting, setting.default);
    effect.settings.iter().all(at)
        && effect
            .bands
            .iter()
            .flat_map(|band| &band.settings)
            .filter(|setting| setting.key == "gain_db")
            .all(at)
}

/// `value` as the service keeps it: on the step of `setting`, within its range.
fn on_step(setting: &Setting, value: f32) -> f32 {
    let value = if setting.step > 0.0 {
        (value / setting.step).round() * setting.step
    } else {
        value
    };
    value.clamp(setting.min, setting.max)
}

/// Whether the user can see a level meter: the levels cost the service some work 25 times a
/// second, asked for only then. Not when the window is minimized or in the background (another
/// window has the focus), when the microphone does not run, when the page shown has no meter,
/// or when its meters are scrolled out of sight. (Locked or disconnected sessions and a display
/// off are the service's to see: it stops measuring then, whoever watches.)
#[derive(Debug, Default)]
pub struct LevelsView {
    pub focused: bool,
    pub minimized: bool,
    /// The page shown.
    pub page: i32,
    /// What each meter last said, by page and name: in the part of the page shown or not. A
    /// meter gone with its page keeps its last word; only those of the page shown count.
    meters: HashMap<(i32, String), bool>,
}

impl LevelsView {
    pub fn meter_on_screen(&mut self, page: i32, name: &str, on_screen: bool) {
        self.meters.insert((page, name.to_owned()), on_screen);
    }

    /// Why no meter is seen, for the log; `None` when one is: the levels are worth asking for.
    pub fn why_hidden(&self, microphone_runs: bool) -> Option<&'static str> {
        if self.minimized {
            return Some("window minimized");
        }
        if !self.focused {
            return Some("window in the background");
        }
        if !microphone_runs {
            return Some("microphone not running");
        }
        let mut on_page = self
            .meters
            .iter()
            .filter(|((page, _), _)| *page == self.page)
            .map(|(_, &on_screen)| on_screen)
            .peekable();
        if on_page.peek().is_none() {
            return Some("no meter on this page");
        }
        if !on_page.any(|on_screen| on_screen) {
            return Some("meters scrolled out of sight");
        }
        None
    }
}

/// How a level meter moves: up at once, back down smoothly ([`FALL_PER_SECOND`]), as peak
/// meters do; its peak mark stays a second, then falls too. Worked out at each reading (25 a
/// second), so that nothing redraws between two of them.
#[derive(Debug, Clone, Copy, Default)]
pub struct Ballistics {
    level: f32,
    peak: f32,
    peak_since: Option<Instant>,
    last: Option<Instant>,
}

impl Ballistics {
    /// A new reading, `dbfs`, at `now`: what the meter shows.
    pub fn read(&mut self, dbfs: f32, now: Instant) -> MeterLevel {
        let reading = level(dbfs);
        let elapsed = self
            .last
            .map_or(0.0, |last| now.saturating_duration_since(last).as_secs_f32());
        self.last = Some(now);
        self.level = reading.max(self.level - FALL_PER_SECOND * elapsed);
        let held = self
            .peak_since
            .is_some_and(|since| now.saturating_duration_since(since) <= PEAK_HOLD);
        if reading >= self.peak || self.peak_since.is_none() {
            self.peak = reading;
            self.peak_since = Some(now);
        } else if !held {
            self.peak = (self.peak - PEAK_FALL_PER_SECOND * elapsed).max(self.level);
        }
        self.shown()
    }

    pub fn shown(&self) -> MeterLevel {
        MeterLevel {
            level: self.level,
            peak: self.peak,
        }
    }

    /// No more readings (the microphone stopped, the meter left the screen): an empty meter.
    pub fn reset(&mut self) -> MeterLevel {
        *self = Self::default();
        self.shown()
    }
}

fn wireless_card(battery: &Battery) -> WirelessCard {
    WirelessCard {
        transport: match battery.via.as_str() {
            "Bluetooth" | "USB" | "2.4 GHz" => battery.via.as_str().into(),
            _ => Default::default(),
        },
        name: battery.name.as_str().into(),
        kind: battery.kind.as_deref().unwrap_or_default().into(),
        connected: battery.connected,
        percent: battery.percent.map_or(-1, i32::from),
        coarse: battery.coarse.as_deref().unwrap_or_default().into(),
        charge: charge_name(battery.charging).into(),
    }
}

fn charge_name(charge: Charge) -> &'static str {
    match charge {
        Charge::Discharging => "discharging",
        Charge::Charging => "charging",
        Charge::ChargingSlowly => "charging-slowly",
        Charge::Full => "full",
        Charge::Error => "error",
        Charge::Unknown => "unknown",
    }
}

fn microphone_card(microphone: &MicrophoneState) -> MicrophoneCard {
    let (status, problem) = match &microphone.status {
        Status::Unused => ("unused", ""),
        Status::Off => ("off", ""),
        Status::Starting => ("starting", ""),
        Status::Running { .. } => ("running", ""),
        Status::Problem { problem } => ("problem", problem.as_str()),
        Status::Unknown => ("off", ""),
    };
    MicrophoneCard {
        present: microphone.chosen.is_some(),
        name: microphone
            .chosen
            .as_deref()
            .map(short_device_name)
            .unwrap_or_default()
            .into(),
        on: microphone.on,
        bypass: microphone.bypass,
        preset: microphone.preset.as_deref().unwrap_or_default().into(),
        voice: microphone.preset.as_deref().map(voice::named).unwrap_or_default(),
        status: status.into(),
        problem: problem.into(),
        can_undo: microphone.can_undo,
        muted: microphone.muted,
    }
}

/// Windows names an audio device "<endpoint> (<device>)", as in "Microphone (Yeti Classic)" or
/// "Headset Earphone (HyperX 7.1 Audio)": the device's part tells it apart from the others.
pub fn short_device_name(name: &str) -> &str {
    name.split_once(" (")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .map(str::trim)
        .filter(|device| !device.is_empty())
        .unwrap_or(name)
}

/// A level on a meter's scale: 0 (silence, or below -60 dBFS) to 1 (full scale).
pub fn level(dbfs: f32) -> f32 {
    ((dbfs - QUIETEST_DBFS) / -QUIETEST_DBFS).clamp(0.0, 1.0)
}

/// The position of the active profile in the list, -1 when none (or not in the list).
pub fn profile_index(names: &[String], active: Option<&str>) -> i32 {
    active
        .and_then(|active| names.iter().position(|name| name.eq_ignore_ascii_case(active)))
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

/// What to say about a profile just applied: its kind, and a line per part that failed. A part
/// left as it is (a device not plugged in) is no failure: a profile may name a friend's device.
pub fn profile_notice(parts: &[PartResult]) -> (NoticeKind, Vec<String>) {
    let failed: Vec<String> = parts
        .iter()
        .filter_map(|part| match &part.outcome {
            PartOutcome::Failed { error } => Some(format!("{}: {error}", part.part)),
            _ => None,
        })
        .collect();
    let applied = parts
        .iter()
        .any(|part| matches!(part.outcome, PartOutcome::Applied { .. }));
    let kind = match (failed.is_empty(), applied) {
        (true, _) => NoticeKind::ProfileApplied,
        (false, true) => NoticeKind::ProfilePartly,
        (false, false) => NoticeKind::ProfileFailed,
    };
    (kind, failed)
}

#[cfg(test)]
mod tests {
    use rigsapp_ipc::Device;

    use super::*;

    fn device(id: &str, kind: &str) -> Device {
        Device {
            id: id.into(),
            name: id.to_uppercase(),
            kind: kind.into(),
        }
    }

    fn state(devices: Vec<Device>, profile: Option<&str>) -> State {
        State {
            game_profile: None,
            microphone: MicrophoneState {
                on: true,
                bypass: false,
                chosen: Some("Microphone (Yeti Classic)".into()),
                preset: Some("voice-clean".into()),
                preset_revision: 0,
                status: Status::Running {
                    input: "Microphone (Yeti Classic)".into(),
                    output: "CABLE Input (VB-Audio Virtual Cable)".into(),
                },
                can_undo: false,
                muted: false,
                disguise: None,
                headset: Some(Box::new(Headset::default())),
            },
            autostart: false,
            taskbar_battery: false,
            profile: profile.map(Into::into),
            batteries: Vec::new(),
            devices,
            inventory: Vec::new(),
            mouse_revision: 0,
            keyboard_revision: 0,
            headset_revision: 0,
            setup_revision: 0,
            logitech: Vec::new(),
            logitech_revision: 0,
            cooling: false,
            decks: Vec::new(),
            deck_revision: 0,
            sounds_revision: 0,
            sounds_playing: Vec::new(),
            lamps: rigsapp_ipc::LampsState::default(),
            equalizer: rigsapp_ipc::EqualizerState::default(),
            mix_rules: rigsapp_core::mix_rules::MixRules::default(),
            habits: rigsapp_core::habits::Habits::default(),
            lights: rigsapp_ipc::protocol::LightsState::default(),
        }
    }

    fn details(id: &str, kind: &str) -> DeviceDetails {
        DeviceDetails {
            device: device(id, kind),
            onboard_profile: Some(2),
            dpi: Some(1600),
            firmware: None,
            error: None,
        }
    }

    fn setting(key: &str, value: f32, step: f32, min: f32, max: f32) -> Setting {
        Setting {
            key: key.into(),
            value,
            default: value,
            min,
            max,
            step,
            unit: "db".into(),
            log: false,
            main: false,
        }
    }

    fn main_setting(key: &str, value: f32, step: f32, min: f32, max: f32) -> Setting {
        Setting {
            main: true,
            ..setting(key, value, step, min, max)
        }
    }

    fn preset() -> PresetDetails {
        PresetDetails {
            name: "voice-clean".into(),
            description: String::new(),
            builtin: true,
            replaces_builtin: false,
            effects: vec![
                EffectDetails {
                    kind: "compressor".into(),
                    on: true,
                    settings: vec![
                        main_setting("threshold_db", -16.0, 0.5, -80.0, 0.0),
                        main_setting("ratio", 2.0, 0.1, 1.0, 50.0),
                        setting("attack_ms", 10.0, 0.5, 0.1, 200.0),
                    ],
                    bands: Vec::new(),
                },
                EffectDetails {
                    kind: "eq".into(),
                    on: true,
                    settings: Vec::new(),
                    bands: vec![
                        Band {
                            kind: "peak".into(),
                            on: true,
                            settings: vec![
                                setting("frequency_hz", 900.0, 1.0, 20.0, 20_000.0),
                                main_setting("gain_db", 3.0, 0.1, -30.0, 30.0),
                                setting("q", 1.0, 0.01, 0.1, 10.0),
                            ],
                        },
                        Band {
                            kind: "high-shelf".into(),
                            on: false,
                            settings: vec![main_setting("gain_db", 5.0, 0.1, -30.0, 30.0)],
                        },
                    ],
                },
            ],
            revision: 7,
        }
    }

    #[test]
    fn changes_to_the_preset_show_before_the_service_answers() {
        let mut view = PresetView::default();
        assert!(
            !view.show_ahead(&PresetEdit::EffectOn { effect: 0, on: false }),
            "nothing read yet"
        );
        view.set(preset());
        assert_eq!(view.revision(), Some(7));
        assert!(view.show_ahead(&PresetEdit::Setting {
            effect: 0,
            key: "threshold_db".into(),
            value: -20.26,
        }));
        // On the step, as the service keeps it.
        assert_eq!(view.details().unwrap().effects[0].settings[0].value, -20.5);
        assert!(view.show_ahead(&PresetEdit::Setting {
            effect: 0,
            key: "ratio".into(),
            value: 80.0,
        }));
        assert_eq!(
            view.details().unwrap().effects[0].settings[1].value,
            50.0,
            "within its range"
        );
        assert!(view.show_ahead(&PresetEdit::EffectOn { effect: 0, on: false }));
        assert!(!view.details().unwrap().effects[0].on);
        assert!(view.show_ahead(&PresetEdit::BandSetting {
            effect: 1,
            band: 1,
            key: "gain_db".into(),
            value: 4.04,
        }));
        assert!((view.details().unwrap().effects[1].bands[1].settings[0].value - 4.0).abs() < 1e-5);
        assert!(view.show_ahead(&PresetEdit::BandOn {
            effect: 1,
            band: 1,
            on: true,
        }));
        // What only the service works out, or what the preset does not have.
        assert!(!view.show_ahead(&PresetEdit::AddBand { effect: 1 }));
        assert!(!view.show_ahead(&PresetEdit::ResetEffect { effect: 0 }));
        assert!(!view.show_ahead(&PresetEdit::EffectOn { effect: 5, on: true }));
        assert!(!view.show_ahead(&PresetEdit::Setting {
            effect: 0,
            key: "nothing".into(),
            value: 1.0,
        }));
        view.clear();
        assert_eq!(view.revision(), None);
    }

    #[test]
    fn the_preset_controls_are_built_again_only_for_another_shape() {
        let shape = preset_shape(&preset());
        assert_eq!(shape, vec!["compressor".to_owned(), "eq".to_owned()]);
        let mut moved = preset();
        moved.effects[0].settings[0].value = -30.0;
        moved.effects[1].bands[0].on = false;
        moved.effects[1].bands[0].kind = "low-pass".into();
        moved.effects[1].bands.pop();
        assert_eq!(
            preset_shape(&moved),
            shape,
            "values and bands: the same cards, updated in place"
        );
        let mut other = preset();
        other.effects.pop();
        assert_ne!(preset_shape(&other), shape);
    }

    #[test]
    fn main_settings_show_first_and_the_others_on_demand() {
        let mut details = preset();
        let (main, more) = setting_rows(&details.effects[0].settings);
        let keys = |rows: &[PresetSetting]| rows.iter().map(|row| row.key.to_string()).collect::<Vec<_>>();
        assert_eq!(keys(&main), ["threshold_db", "ratio"]);
        assert_eq!(keys(&more), ["attack_ms"]);
        assert_eq!((main[1].minimum, main[1].maximum, main[1].step), (1.0, 50.0, 0.1));
        assert_eq!(more_count(&details.effects[0]), 1);
        assert_eq!(more_count(&details.effects[1]), 2, "a band's frequency and width");
        assert_eq!(band_frequency(&details.effects[1].bands[0]), 900.0);
        assert_eq!(band_frequency(&details.effects[1].bands[1]), 0.0, "none given");

        // At their defaults: nothing to reset.
        assert!(at_default(&details.effects[0]));
        details.effects[0].settings[2].value = 10.2;
        assert!(at_default(&details.effects[0]), "the same once on its step");
        details.effects[0].settings[2].value = 12.0;
        assert!(!at_default(&details.effects[0]));
        // An equalizer: its gains only (its bands stay where they are).
        details.effects[1].bands[0].settings[0].value = 1_000.0;
        assert!(at_default(&details.effects[1]));
        details.effects[1].bands[1].settings[0].value = 0.0;
        assert!(!at_default(&details.effects[1]));

        let card = preset_card(Some(&details));
        assert!(card.read && card.builtin && !card.replaces_builtin);
        assert_eq!(card.name, "voice-clean");
        assert!(!preset_card(None).read);
    }

    #[test]
    fn asks_again_only_for_what_changed() {
        let mut home = Home::default();
        let first = home.set_state(state(vec![device("g502", "mouse")], None));
        assert_eq!(
            first,
            Changes {
                devices: true,
                profile: true,
                microphone: true,
                preset: true,
                headset_output: true,
                mouse: true,
                keyboard: true,
                setup: true,
                decks: true,
                headset_plugged: true,
                headset: true,
                logitech: true,
                equalizer: true,
            }
        );
        let same = home.set_state(state(vec![device("g502", "mouse")], None));
        assert_eq!(same, Changes::default());
        let profile = home.set_state(state(vec![device("g502", "mouse")], Some("jeu")));
        assert_eq!(
            profile,
            Changes {
                profile: true,
                ..Changes::default()
            }
        );
        let plugged = home.set_state(state(
            vec![device("g502", "mouse"), device("k70", "keyboard")],
            Some("jeu"),
        ));
        assert_eq!(
            plugged,
            Changes {
                devices: true,
                ..Changes::default()
            }
        );
        assert_eq!(home.active_profile(), Some("jeu"));
        let mut bypassed = state(vec![device("g502", "mouse"), device("k70", "keyboard")], Some("jeu"));
        bypassed.microphone.bypass = true;
        assert_eq!(
            home.set_state(bypassed.clone()),
            Changes {
                microphone: true,
                ..Changes::default()
            }
        );
        // The preset edited: only the preset is to be read again, not the lists.
        let mut edited = bypassed;
        edited.microphone.preset_revision += 1;
        assert_eq!(
            home.set_state(edited.clone()),
            Changes {
                preset: true,
                ..Changes::default()
            }
        );
        assert_eq!(home.preset_revision(), Some(1));
        // Another preset: both.
        edited.microphone.preset = Some("broadcast".into());
        assert_eq!(
            home.set_state(edited.clone()),
            Changes {
                microphone: true,
                preset: true,
                ..Changes::default()
            }
        );

        // Something to undo, the headset plays, records: nothing to read again.
        let mut playing = edited;
        playing.microphone.can_undo = true;
        let headset = playing.microphone.headset.as_mut().unwrap();
        headset.listening = Listening::Take;
        headset.playing = true;
        headset.recording = true;
        headset.take_ms = Some(4_000);
        assert_eq!(home.set_state(playing.clone()), Changes::default());
        // Another output: the list says which one is chosen.
        playing.microphone.headset.as_mut().unwrap().output = Some("Speakers (Realtek(R) Audio)".into());
        assert_eq!(
            home.set_state(playing.clone()),
            Changes {
                headset_output: true,
                ..Changes::default()
            }
        );
        // No microphone used any more: no headset either.
        playing.microphone.headset = None;
        assert_eq!(
            home.set_state(playing.clone()),
            Changes {
                headset_output: true,
                ..Changes::default()
            }
        );
        // The service changed the mouse: its page reads it again.
        playing.mouse_revision += 1;
        assert_eq!(
            home.set_state(playing.clone()),
            Changes {
                mouse: true,
                ..Changes::default()
            }
        );
        assert_eq!(home.mouse().map(|mouse| mouse.id.as_str()), Some("g502"));
        // The service changed the keyboard: its page reads it again.
        playing.keyboard_revision += 1;
        assert_eq!(
            home.set_state(playing),
            Changes {
                keyboard: true,
                ..Changes::default()
            }
        );
        assert_eq!(home.keyboard().map(|keyboard| keyboard.id.as_str()), Some("k70"));
    }

    #[test]
    fn the_headset_card_follows_the_service_and_the_buttons() {
        let mut home = Home::default();
        let none = home.headset_card(Wanted::default(), None);
        assert_eq!((none.listening.as_str(), none.take_seconds), ("off", -1.0));

        let mut current = state(Vec::new(), None);
        current.microphone.headset = Some(Box::new(Headset {
            listening: Listening::Take,
            take_ms: Some(8_400),
            playing: true,
            problem: Some("the headset stopped".into()),
            ..Headset::default()
        }));
        home.set_state(current);
        let card = home.headset_card(Wanted::default(), Some("Speakers (Realtek(R) Audio)"));
        assert_eq!(card.listening, "take");
        assert!(card.playing && !card.bypass && !card.recording);
        assert!((card.take_seconds - 8.4).abs() < 1e-6);
        assert_eq!(card.output, "Realtek(R) Audio", "Windows' default, until it plays");
        assert_eq!(card.problem, "the headset stopped");
        let wanted = Wanted {
            listening: Some(Listening::Live),
            headset_bypass: Some(true),
            own_voice: Some((true, 30)),
            ..Wanted::default()
        };
        let card = home.headset_card(wanted, None);
        assert_eq!(card.listening, "live", "the buttons move at once");
        assert!(card.bypass);
        assert!(card.own_voice && card.own_volume == 30);

        let mut current = state(Vec::new(), None);
        current.microphone.headset.as_mut().unwrap().output = Some("Headset Earphone (HyperX 7.1 Audio)".into());
        home.set_state(current);
        let card = home.headset_card(Wanted::default(), Some("Speakers (Realtek(R) Audio)"));
        assert_eq!(card.output, "HyperX 7.1 Audio", "the one it played to");
        assert_eq!((card.listening.as_str(), card.take_seconds), ("off", -1.0));
    }

    #[test]
    fn lists_the_outputs_with_the_headsets_one() {
        let output = |id: &str, name: &str, chosen| Output {
            id: id.into(),
            name: name.into(),
            chosen,
        };
        let list = OutputList::new(&[
            output("{a}", "Speakers (Realtek(R) Audio)", false),
            output("{b}", "Headset Earphone (HyperX 7.1 Audio)", true),
        ]);
        assert_eq!(list.ids, ["{a}", "{b}"]);
        assert_eq!(
            list.names,
            ["Speakers (Realtek(R) Audio)", "Headset Earphone (HyperX 7.1 Audio)"]
        );
        assert_eq!(list.chosen, 1);
        assert_eq!(OutputList::new(&[output("{a}", "Speakers", false)]).chosen, -1);
    }

    #[test]
    fn a_replacement_needs_new_details_but_verification_does_not_loop() {
        use rigsapp_core::inventory::{Access, Entry, Feature, Support};
        let mut home = Home::default();
        let mut snapshot = state(vec![device("g502", "mouse")], None);
        snapshot.inventory.push(Entry {
            instance: "first".into(),
            name: "Mouse".into(),
            kind: "mouse".into(),
            model: Some("g502".into()),
            usb_id: Some("046D:C08B".into()),
            collections: 7,
            support: Support::Configurable,
            verified: false,
            capabilities: vec![(Feature::Dpi, Access::TemporaryAndStored)],
        });
        assert!(home.set_state(snapshot.clone()).devices);
        home.set_details(vec![details("g502", "mouse")]);
        snapshot.inventory[0].verified = true;
        assert!(!home.set_state(snapshot.clone()).devices);
        assert!(home.device_cards()[0].details_read);
        snapshot.inventory[0].instance = "second".into();
        snapshot.inventory[0].verified = false;
        assert!(home.set_state(snapshot.clone()).devices);
        assert!(!home.device_cards()[0].details_read);
        assert!(!home.set_state(snapshot).devices);
    }

    #[test]
    fn device_cards_show_what_each_device_said() {
        let mut home = Home::default();
        home.set_state(state(vec![device("g502", "mouse"), device("k70", "keyboard")], None));
        let unread = home.device_cards();
        assert_eq!(unread.len(), 2);
        assert!(!unread[0].details_read);
        assert_eq!(unread[0].kind, "mouse");

        let mut keyboard = details("k70", "keyboard");
        keyboard.onboard_profile = None;
        keyboard.dpi = None;
        keyboard.firmware = Some("3.08".into());
        home.set_details(vec![details("g502", "mouse"), keyboard]);
        let cards = home.device_cards();
        assert!(cards[0].details_read);
        assert_eq!((cards[0].profile, cards[0].dpi), (2, 1600));
        assert_eq!(cards[1].firmware, "3.08");
        assert_eq!((cards[1].profile, cards[1].dpi), (0, 0));

        // The keyboard unplugged: what it said is forgotten, the mouse's kept.
        home.set_state(state(vec![device("g502", "mouse")], None));
        assert_eq!(home.device_cards().len(), 1);
        assert!(home.details.contains_key("g502"));
        assert!(!home.details.contains_key("k70"));

        home.clear();
        assert!(home.device_cards().is_empty());
        assert_eq!(home.microphone_card(Wanted::default()), MicrophoneCard::default());
    }

    #[test]
    fn microphone_card_follows_the_service_and_the_switch() {
        let mut home = Home::default();
        home.set_state(state(Vec::new(), None));
        let card = home.microphone_card(Wanted::default());
        assert!(card.present);
        assert_eq!(card.name, "Yeti Classic");
        assert_eq!(card.status, "running");
        assert_eq!(card.preset, "voice-clean");
        assert!(card.on && !card.can_undo);
        assert!(home.microphone_runs());
        let wanted = Wanted {
            on: Some(false),
            bypass: Some(true),
            ..Wanted::default()
        };
        let moved = home.microphone_card(wanted);
        assert!(!moved.on && moved.bypass, "the switches move at once");

        let mut problem = state(Vec::new(), None);
        problem.microphone.status = Status::Problem {
            problem: "VB-CABLE is not installed".into(),
        };
        problem.microphone.chosen = None;
        home.set_state(problem);
        let card = home.microphone_card(Wanted::default());
        assert!(!card.present);
        assert_eq!(card.status, "problem");
        assert_eq!(card.problem, "VB-CABLE is not installed");
        assert!(!home.microphone_runs());

        let mut unused = state(Vec::new(), None);
        unused.microphone = MicrophoneState {
            on: false,
            bypass: false,
            chosen: None,
            preset: None,
            preset_revision: 0,
            status: Status::Unused,
            can_undo: false,
            muted: false,
            disguise: None,
            headset: None,
        };
        home.set_state(unused);
        assert_eq!(home.microphone_card(Wanted::default()).status, "unused");
    }

    #[test]
    fn lists_the_microphones_with_the_chosen_one() {
        let microphone = |id: &str, name: &str, chosen, plugged| Microphone {
            id: id.into(),
            name: name.into(),
            chosen,
            plugged,
        };
        let list = MicrophoneList::new(
            &[
                microphone("{a}", "Microphone (Yeti Classic)", false, true),
                microphone("{b}", "Microphone (2- USB Audio (StreamLine))", true, false),
            ],
            &Told::default(),
        );
        assert_eq!(list.ids, ["{a}", "{b}"]);
        assert_eq!(list.names, ["Yeti Classic", "2- USB Audio (StreamLine)"]);
        assert_eq!(list.chosen, 1);
        assert!(list.unplugged);
        let none = MicrophoneList::new(&[microphone("{a}", "Yeti", false, true)], &Told::default());
        assert_eq!((none.chosen, none.unplugged), (-1, false));
    }

    #[test]
    fn finds_the_chosen_preset_in_the_list() {
        let preset = |name: &str| PresetInfo {
            name: name.into(),
            description: format!("{name}'s description"),
            builtin: true,
        };
        let presets = [preset("broadcast"), preset("voice-clean")];
        assert_eq!(preset_index(&presets, Some("Voice-Clean")), 1);
        assert_eq!(preset_index(&presets, Some(r"C:oix.toml")), -1);
        assert_eq!(preset_index(&presets, None), -1);
    }

    #[test]
    fn levels_are_wanted_only_while_a_meter_is_seen() {
        let mut view = LevelsView {
            focused: true,
            ..LevelsView::default()
        };
        assert_eq!(view.why_hidden(true), Some("no meter on this page"));
        view.meter_on_screen(0, "home", true);
        assert_eq!(view.why_hidden(true), None);
        assert_eq!(view.why_hidden(false), Some("microphone not running"));

        view.focused = false;
        assert_eq!(view.why_hidden(true), Some("window in the background"));
        view.minimized = true;
        assert_eq!(view.why_hidden(true), Some("window minimized"));
        view.focused = true;
        view.minimized = false;

        // The microphone page: one meter in sight is enough.
        view.page = 1;
        assert_eq!(
            view.why_hidden(true),
            Some("no meter on this page"),
            "the home's meter does not count"
        );
        view.meter_on_screen(1, "input", false);
        view.meter_on_screen(1, "output", true);
        assert_eq!(view.why_hidden(true), None);
        view.meter_on_screen(1, "output", false);
        assert_eq!(view.why_hidden(true), Some("meters scrolled out of sight"));

        // Back home: its meter's last word holds.
        view.page = 0;
        assert_eq!(view.why_hidden(true), None);
        view.page = 4;
        assert_eq!(view.why_hidden(true), Some("no meter on this page"));
    }

    #[test]
    fn meters_rise_at_once_and_fall_back_smoothly() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut meter = Ballistics::default();
        let loud = meter.read(-6.0, at(0));
        assert!((loud.level - 0.9).abs() < 1e-6 && (loud.peak - 0.9).abs() < 1e-6);
        // Silence 40 ms later: down by 40 dB a second (1.6 dB), the peak kept.
        let after = meter.read(-200.0, at(40));
        assert!((after.level - (0.9 - 1.6 / 60.0)).abs() < 1e-5, "{after:?}");
        assert!((after.peak - 0.9).abs() < 1e-6);
        // Half a second of silence (to 520 ms): 20.8 dB lower; the peak is still held.
        let mut shown = after;
        for ms in (80..=520).step_by(40) {
            shown = meter.read(-200.0, at(ms));
        }
        assert!((shown.level - (0.9 - 0.52 * 40.0 / 60.0)).abs() < 1e-4, "{shown:?}");
        assert!((shown.peak - 0.9).abs() < 1e-6);
        // Past the second, the peak falls too, never below the level.
        for ms in (560..=1520).step_by(40) {
            shown = meter.read(-200.0, at(ms));
        }
        assert_eq!(shown.level, 0.0);
        assert!(shown.peak < 0.9 && shown.peak >= shown.level, "{shown:?}");
        // A louder reading takes over at once.
        let louder = meter.read(-3.0, at(1560));
        assert!((louder.level - 0.95).abs() < 1e-6 && (louder.peak - 0.95).abs() < 1e-6);
        assert_eq!(meter.reset(), MeterLevel::default());
    }

    #[test]
    fn wireless_cards_carry_the_battery() {
        let mut with_batteries = state(Vec::new(), None);
        with_batteries.batteries = vec![
            Battery {
                name: "G502 X LIGHTSPEED".into(),
                kind: Some("mouse".into()),
                via: "USB Receiver, slot 1".into(),
                twin: false,
                connected: true,
                percent: Some(87),
                estimated: false,
                coarse: None,
                charging: Charge::Discharging,
            },
            Battery {
                name: "Cloud III Wireless".into(),
                kind: None,
                via: "dongle".into(),
                twin: false,
                connected: false,
                percent: None,
                estimated: false,
                coarse: Some("low".into()),
                charging: Charge::ChargingSlowly,
            },
        ];
        let mut home = Home::default();
        home.set_state(with_batteries);
        let cards = home.wireless_cards();
        assert_eq!(cards.len(), 2);
        assert_eq!((cards[0].kind.as_str(), cards[0].percent), ("mouse", 87));
        assert_eq!(cards[0].charge, "discharging");
        assert_eq!((cards[1].kind.as_str(), cards[1].percent), ("", -1));
        assert_eq!(cards[1].coarse, "low");
        assert_eq!(cards[1].charge, "charging-slowly");
        assert!(!cards[1].connected);
    }

    #[test]
    fn a_mouse_of_the_base_comes_once_with_its_battery() {
        let battery = |percent, twin| Battery {
            name: "G502 LIGHTSPEED".into(),
            kind: Some("mouse".into()),
            via: "USB Receiver, slot 1".into(),
            twin,
            connected: true,
            percent: Some(percent),
            estimated: false,
            coarse: None,
            charging: Charge::Discharging,
        };
        let shown = |batteries| {
            let mut plugged = state(
                vec![Device {
                    id: "g502ls".into(),
                    name: "Logitech G502 LIGHTSPEED".into(),
                    kind: "mouse".into(),
                }],
                None,
            );
            plugged.batteries = batteries;
            let mut home = Home::default();
            home.set_state(plugged);
            let mice = home.gear("").into_iter().filter(|gear| gear.kind == "mouse");
            mice.map(|gear| (gear.page, gear.percent)).collect::<Vec<_>>()
        };
        assert_eq!(shown(vec![battery(79, false)]), [(2, 79)]);
        // Another one of the same model.
        assert_eq!(shown(vec![battery(79, false), battery(40, true)]), [(2, 79), (0, 40)]);
    }

    #[test]
    fn shortens_audio_device_names_to_the_device() {
        assert_eq!(short_device_name("Microphone (Yeti Classic)"), "Yeti Classic");
        assert_eq!(
            short_device_name("Microphone (2- USB Audio (StreamLine))"),
            "2- USB Audio (StreamLine)"
        );
        assert_eq!(
            short_device_name("Headset Earphone (HyperX 7.1 Audio)"),
            "HyperX 7.1 Audio"
        );
        assert_eq!(short_device_name("Yeti"), "Yeti");
        assert_eq!(short_device_name("Odd (name"), "Odd (name");
        assert_eq!(short_device_name("Empty ()"), "Empty ()");
    }

    #[test]
    fn levels_fill_the_bar_from_minus_60_dbfs() {
        assert_eq!(level(-200.0), 0.0);
        assert_eq!(level(-60.0), 0.0);
        assert!((level(-30.0) - 0.5).abs() < 1e-6);
        assert_eq!(level(0.0), 1.0);
        assert_eq!(level(3.0), 1.0);
    }

    #[test]
    fn finds_the_active_profile_in_the_list() {
        let names = vec!["jeu".to_owned(), "normal".to_owned()];
        assert_eq!(profile_index(&names, Some("normal")), 1);
        assert_eq!(profile_index(&names, Some("JEU")), 0, "names ignore case, as files do");
        assert_eq!(profile_index(&names, Some("other")), -1);
        assert_eq!(profile_index(&names, None), -1);
    }

    #[test]
    fn a_profile_fails_only_by_its_failed_parts() {
        let part = |part: &str, outcome| PartResult {
            part: part.into(),
            outcome,
        };
        let applied = part("G502 HERO", PartOutcome::Applied { lines: Vec::new() });
        let skipped = part(
            "G502 X",
            PartOutcome::Skipped {
                reason: "not plugged in".into(),
            },
        );
        let failed = part(
            "K70 LUX RGB",
            PartOutcome::Failed {
                error: "no answer".into(),
            },
        );
        assert_eq!(
            profile_notice(&[applied.clone(), skipped.clone()]),
            (NoticeKind::ProfileApplied, Vec::new())
        );
        assert_eq!(
            profile_notice(&[applied, failed.clone()]),
            (NoticeKind::ProfilePartly, vec!["K70 LUX RGB: no answer".to_owned()])
        );
        assert_eq!(
            profile_notice(&[skipped, failed]),
            (NoticeKind::ProfileFailed, vec!["K70 LUX RGB: no answer".to_owned()])
        );
    }

    #[test]
    fn a_microphone_not_set_up_is_shown_when_it_is_known() {
        let mut home = Home::default();
        let mut state = state(Vec::new(), None);
        state.microphone.status = Status::Unused;
        state.microphone.chosen = None;
        let input = |name: &str| rigsapp_core::inventory::Entry {
            instance: name.into(),
            name: name.into(),
            kind: "input".into(),
            model: None,
            usb_id: None,
            collections: 1,
            support: rigsapp_core::inventory::Support::Audio,
            verified: false,
            capabilities: Vec::new(),
        };
        state.inventory = vec![
            input("CABLE Output (VB-Audio Virtual Cable)"),
            input("Microphone (USB PnP Audio Device)"),
        ];
        home.set_state(state.clone());
        assert!(home.gear("").is_empty());
        state.inventory.push(input("Microphone (FIFINE T669 Microphone)"));
        home.set_state(state);
        let shown = home.gear("");
        assert_eq!(
            (shown.len(), shown[0].kind.as_str(), shown[0].model.as_str()),
            (1, "microphone", "t669")
        );
    }

    #[test]
    fn the_only_microphone_is_pointed_at() {
        let told = Told::default();
        let list = |names: &[&str]| {
            let all: Vec<_> = names
                .iter()
                .map(|name| Microphone {
                    id: (*name).into(),
                    name: (*name).into(),
                    chosen: false,
                    plugged: true,
                })
                .collect();
            MicrophoneList::new(&all, &told)
        };
        let unnamed = "Microphone (USB PnP Audio Device)";
        let camera = "Microphone (USB Live camera)";
        assert_eq!(list(&[]).suggested(None, &told), -1);
        assert_eq!(list(&[unnamed]).suggested(None, &told), 0);
        assert_eq!(list(&[unnamed, camera]).suggested(None, &told), -1);
        assert_eq!(list(&[camera, "Microphone (Yeti Classic)"]).suggested(None, &told), 1);
        // What the user points at stays, wherever it goes.
        assert_eq!(
            list(&["Microphone (Yeti Classic)", camera]).suggested(Some(camera), &told),
            1
        );
    }
}
