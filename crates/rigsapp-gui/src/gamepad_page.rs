//! What the controllers page edits: a draft shown at once, saved by itself a moment after the last
//! change. Settings imported from another program, or changed elsewhere meanwhile, wait for the
//! user's word instead. Live samples never overwrite an edit in progress.
use crate::{AppWindow, PadEditor, PadLive, PadSide, with_controller};
use rigsapp_core::gamepad::{
    Binding, Family, GameChoice, MAX_GAMES, Output, Priority, Profile, Settings, State, Status, Stick, game_key,
};
use rigsapp_core::language::pick;
use rigsapp_ipc::{ReplyBody, RequestBody};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::time::Duration;

pub const PAGE: i32 = 6;
/// After the last change: the draft is saved.
const SETTLED: Duration = Duration::from_millis(600);
/// The keys most games use: Ctrl, Shift, Alt, Space, Enter, Esc, Tab, then letters and figures.
const COMMON: [u8; 15] = [
    162, 160, 164, 32, 13, 27, 9, b'A', b'E', b'R', b'F', b'C', b'G', b'1', b'2',
];
const FAMILIES: [Family; 6] = [
    Family::Steam,
    Family::Sony,
    Family::Windows,
    Family::All,
    Family::Generic,
    Family::Classic,
];

/// Sound and music: mute, volume, next, previous, play.
const MEDIA: [u8; 6] = [179, 176, 177, 173, 175, 174];

/// What a button does, for the tiles of the page: one of the controller's, a key, one of the
/// mouse, something of the PC, nothing.
fn kind(binding: Binding) -> i32 {
    match binding.0 {
        14 => 4,
        12 | 13 => 2,
        19 => 3,
        0..=21 => 0,
        code if code >> 16 == 2 => 2,
        code if code >> 24 == 0 && MEDIA.contains(&(code as u8)) => 3,
        _ => 1,
    }
}

mod shortcut;

fn model<T: 'static + Clone>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items.into_iter().collect::<Vec<_>>()))
}

fn keys() -> Vec<(u8, String)> {
    let mut keys: Vec<_> = (b'A'..=b'Z')
        .chain(b'0'..=b'9')
        .map(|c| (c, char::from(c).to_string()))
        .collect();
    keys.extend((1..=24).map(|i| (111 + i, format!("F{i}"))));
    keys.extend((0..=9).map(|i| (96 + i, format!("Num {i}"))));
    keys.extend(
        [
            (32, pick("Space", "Espace")),
            (13, pick("Enter", "Entrée")),
            (9, "Tab"),
            (27, pick("Esc", "Échap")),
            (8, pick("Backspace", "Retour arrière")),
            (46, pick("Del", "Suppr")),
            (45, pick("Ins", "Inser")),
            (33, pick("Page Up", "Page préc.")),
            (34, pick("Page Down", "Page suiv.")),
            (36, pick("Home", "Début")),
            (35, pick("End", "Fin")),
            (37, "←"),
            (38, "↑"),
            (39, "→"),
            (40, "↓"),
            (160, pick("Shift", "Maj")),
            (161, pick("Right Shift", "Maj droite")),
            (162, "Ctrl"),
            (163, pick("Right Ctrl", "Ctrl droite")),
            (164, "Alt"),
            (165, "Alt Gr"),
            (20, pick("Caps Lock", "Verr. Maj")),
            (144, pick("Num Lock", "Verr. Num")),
            (145, pick("Scroll Lock", "Arrêt défil")),
            (44, pick("Print Screen", "Impr. écran")),
            (93, "Menu"),
            (106, "Num ×"),
            (107, "Num +"),
            (109, "Num −"),
            (110, "Num ."),
            (111, "Num /"),
            (173, pick("Mute", "Muet")),
            (174, "Volume −"),
            (175, "Volume +"),
            (176, pick("Next track", "Piste suivante")),
            (177, pick("Previous track", "Piste précédente")),
            (179, pick("Play / Pause", "Lecture / Pause")),
        ]
        .map(|(v, s)| (v, s.to_owned())),
    );
    #[cfg(windows)]
    for vk in [186, 187, 188, 189, 190, 191, 192, 219, 220, 221, 222, 223, 226] {
        if let Some(name) = crate::key_names::name_for_vk(vk) {
            keys.push((vk, name))
        }
    }
    keys
}
/// The keys a button may press, in the language of the window.
pub fn name_keys(window: &AppWindow) {
    let editor = window.global::<PadEditor>();
    let keys = keys();
    editor.set_common(model(
        COMMON
            .iter()
            .filter_map(|vk| keys.iter().position(|(key, _)| key == vk))
            .map(|index| index as i32),
    ));
    editor.set_media(model(
        MEDIA
            .iter()
            .filter_map(|vk| keys.iter().position(|(key, _)| key == vk))
            .map(|index| index as i32),
    ));
    editor.set_keys(model(keys.into_iter().map(|(_, name)| SharedString::from(name))));
}

fn action_name(b: Binding) -> String {
    let mut out = String::new();
    for (i, key) in ["Ctrl", "Alt", pick("Shift", "Maj"), "Win"].iter().enumerate() {
        if b.0 & (1 << (24 + i)) != 0 {
            out.push_str(key);
            out.push_str(" + ");
        }
    }
    let code = b.0 as u8;
    out.push_str(
        &keys()
            .into_iter()
            .find(|(k, _)| *k == code)
            .map_or_else(|| format!("VK {code}"), |(_, s)| s),
    );
    out
}

#[derive(Default)]
pub struct Page {
    draft: Settings,
    saved: Settings,
    game: String,
    bindings: Vec<Binding>,
    library: Vec<GameChoice>,
    matches: Vec<usize>,
    loaded: bool,
    revision: u64,
    refreshing: bool,
    last_poll: Option<std::time::Instant>,
    last_status: Status,
    shortcut: Option<shortcut::Listening>,
    generic: rigsapp_core::gamepad::generic::Reading,
    /// The settings as the page found them: what undoing goes back to.
    opened: Option<Settings>,
    settling: slint::Timer,
    /// Runs while the page can be seen.
    looking: slint::Timer,
    /// Nothing is saved until `save`: the page's tests say when.
    #[cfg(test)]
    pub(crate) by_hand: bool,
}

impl Page {
    fn current(&self) -> &Profile {
        self.draft.games.get(&self.game).unwrap_or(&self.draft.profile)
    }
    fn current_mut(&mut self) -> &mut Profile {
        self.draft.games.get_mut(&self.game).unwrap_or(&mut self.draft.profile)
    }

    fn profiles(&mut self) -> impl Iterator<Item = &mut Profile> {
        std::iter::once(&mut self.draft.profile).chain(self.draft.games.values_mut())
    }

    /// Not while the page asks the user which of two versions to keep.
    pub(crate) fn can_change(&self, window: &AppWindow) -> bool {
        let e = window.global::<PadEditor>();
        self.loaded && !e.get_imported() && !e.get_concurrent()
    }

    pub(crate) fn enabled(&self) -> bool {
        self.draft.enabled
    }

    /// How much every profile ignores around the middle of this stick at least, in %.
    pub(crate) fn ignored(&self, side: usize) -> Option<i32> {
        let profiles = std::iter::once(&self.draft.profile).chain(self.draft.games.values());
        let zones = profiles.map(|profile| match profile.sticks[side] {
            Stick { mode: 0, .. } => 8,
            stick => i32::from(stick.inner),
        });
        self.loaded.then(|| zones.min()).flatten()
    }

    /// Ignores at least this much around the middle of each stick, in every profile: the same
    /// controller plays them all.
    pub(crate) fn ignore(&mut self, zones: [Option<i32>; 2]) {
        for profile in self.profiles() {
            for (stick, zone) in profile.sticks.iter_mut().zip(zones) {
                let Some(zone) = zone.and_then(|zone| u8::try_from(zone.clamp(0, 95)).ok()) else {
                    continue;
                };
                let stick = own_zones(stick);
                stick.inner = stick.inner.max(zone);
                stick.outer = stick.outer.max(stick.inner + 5);
            }
        }
    }

    /// The sticks of every profile, and how to put them back.
    pub(crate) fn sticks(&mut self) -> Vec<[Stick; 2]> {
        self.profiles().map(|profile| profile.sticks).collect()
    }

    pub(crate) fn put_sticks(&mut self, sticks: &[[Stick; 2]]) {
        for (profile, sticks) in self.profiles().zip(sticks) {
            profile.sticks = *sticks;
        }
    }

    /// The page was opened: undoing goes back to what it shows first.
    pub fn open(&mut self) {
        self.opened = None;
    }

    /// The draft is saved once nothing has changed for a moment.
    fn settle(&self, e: &PadEditor<'_>) {
        #[cfg(test)]
        if self.by_hand {
            return;
        }
        if self.saved == self.draft || e.get_imported() || e.get_concurrent() {
            self.settling.stop();
            return;
        }
        self.settling.start(slint::TimerMode::SingleShot, SETTLED, || {
            with_controller(|c| c.save_pads());
        });
    }

    pub fn receive(&mut self, window: &AppWindow, request: RequestBody, reply: ReplyBody) -> bool {
        let e = window.global::<PadEditor>();
        let mut refresh = false;
        match &reply {
            ReplyBody::GamepadStatus { status } | ReplyBody::Gamepads { status, .. } => {
                self.generic = status.generic.as_deref().cloned().unwrap_or_default();
            }
            _ => {}
        }
        match reply {
            ReplyBody::GamepadStatus { status } => {
                if self.loaded && self.revision != status.revision && !self.refreshing && !e.get_pending() {
                    refresh = true;
                    self.refreshing = true;
                }
                self.last_status = status;
                live(&e, &self.last_status);
            }
            ReplyBody::Gamepads { settings, status } => {
                self.refreshing = false;
                let own = matches!(&request, RequestBody::SetGamepads { .. });
                if self.revision != status.revision && !own {
                    self.stop_listening(window);
                }
                let dirty = self.loaded && self.saved != self.draft;
                if !dirty || matches!(&request, RequestBody::SetGamepads { settings: s, .. } if **s == self.draft) {
                    self.draft = (*settings).clone();
                    e.set_concurrent(false);
                } else if !own && self.saved != *settings {
                    e.set_concurrent(true);
                }
                self.revision = status.revision;
                if own {
                    e.set_imported(false);
                }
                self.saved = *settings;
                self.loaded = true;
                if self.opened.is_none() {
                    self.opened = Some(self.saved.clone());
                }
                e.set_ready(true);
                e.set_pending(false);
                e.set_error("".into());
                self.last_status = status;
                live(&e, &self.last_status);
                self.show(&e);
                // Changed again while the last change was being saved.
                self.settle(&e);
            }
            _ => {
                e.set_pending(false);
                self.refreshing = false;
                e.set_error("service".into());
            }
        }
        self.show_generic(window);
        refresh
    }

    fn show_generic(&self, w: &AppWindow) {
        let e = w.global::<crate::GenericPad>();
        let layout = &self.draft.generic;
        let r = &self.generic;
        let names = r.devices.iter().map(|d| SharedString::from(d.name.as_str()));
        if e.get_devices().iter().ne(names.clone()) {
            e.set_devices(model(names))
        }
        let selected = r.devices.iter().position(|d| d.key == layout.device);
        let id = selected.map_or(-1, |i| i as i32);
        let online = id >= 0 && r.selected == layout.device;
        if e.get_selected() != id || !online {
            e.set_last(0)
        }
        e.set_output(layout.output);
        e.set_selected(id);
        e.set_online(online);
        if !online {
            return;
        }
        let Some(device) = selected.and_then(|i| r.devices.get(i)) else {
            return;
        };
        let labels = |n: u8| model(std::iter::once(e.get_none()).chain((1..=n).map(|i| format!("#{i}").into())));
        if e.get_button_list().row_count() != 1 + device.buttons as usize {
            e.set_button_list(labels(device.buttons))
        }
        if e.get_axis_list().row_count() != 1 + device.axes as usize {
            e.set_axis_list(labels(device.axes))
        }
        if e.get_hat_list().row_count() != 1 + device.hats as usize {
            e.set_hat_list(labels(device.hats))
        }
        if let Some(first) = r.pressed.first() {
            e.set_last(i32::from(*first))
        }
        let buttons = layout.buttons.into_iter().chain(layout.triggers).map(i32::from);
        if e.get_buttons().iter().ne(buttons.clone()) {
            e.set_buttons(model(buttons))
        }
        let axes = layout.axes.map(i32::from);
        if e.get_axes().iter().ne(axes) {
            e.set_axes(model(axes))
        }
        e.set_hat(layout.hat.into());
        e.set_pressed(
            r.pressed
                .iter()
                .map(|n| format!("#{n}"))
                .collect::<Vec<_>>()
                .join("   ")
                .into(),
        );
        e.set_values(model(r.axes.iter().copied().map(i32::from)));
        e.set_switches(model(r.hats.iter().copied().map(i32::from)));
    }

    fn edit_generic(&mut self, field: &str, idx: usize, v: i32) -> bool {
        use rigsapp_core::gamepad::generic::Layout;
        let current = &mut self.draft.generic;
        match field {
            "device" => {
                let Some(next) = self.generic.devices.get(v as usize) else {
                    return false;
                };
                if current.device != next.key {
                    *current = Layout {
                        device: next.key.clone(),
                        ..Layout::default()
                    }
                }
            }
            "output" => current.output = v != 0,
            "axis" if idx < 6 => current.axes[idx] = v.clamp(-32, 32) as i8,
            "hat" => current.hat = v.clamp(0, 8) as u8,
            "button" if idx < 15 => current.buttons[idx] = v.clamp(0, 128) as u8,
            "button" if idx < 17 => current.triggers[idx - 15] = v.clamp(0, 128) as u8,
            _ => return false,
        }
        true
    }

    fn show(&mut self, e: &PadEditor<'_>) {
        if !self.draft.games.contains_key(&self.game) {
            self.game.clear();
        }
        e.set_dirty(self.saved != self.draft);
        e.set_can_undo(self.opened.as_ref().is_some_and(|opened| *opened != self.draft));
        if self.saved == self.draft {
            e.set_concurrent(false);
        }
        e.set_enabled(self.draft.enabled);
        e.set_games_only(self.draft.games_only);
        e.set_priority(match self.draft.priority {
            Priority::Steam => 0,
            Priority::Rigsapp => 1,
            Priority::SteamGame => 2,
        });
        e.set_family(family_index(self.draft.family));
        let names = std::iter::once(e.get_default_name()).chain(
            self.draft
                .games
                .keys()
                .map(|name| SharedString::from(self.draft.title(name))),
        );
        let profile = self
            .draft
            .games
            .keys()
            .position(|name| name == &self.game)
            .map_or(0, |v| v + 1);
        let names: Vec<_> = names.collect();
        if e.get_profiles().iter().ne(names.iter().cloned()) {
            e.set_profiles(model(names));
        }
        e.set_profile(profile as i32);
        let all = || std::iter::once(&self.draft.profile).chain(self.draft.games.values());
        let seen = all().map(|profile| match profile.output {
            Output::Xbox => 0,
            Output::DualShock => 1,
            Output::Desktop => 2,
        });
        if e.get_profile_sees().iter().ne(seen.clone()) {
            e.set_profile_sees(model(seen));
        }
        let changed = all().map(|profile| {
            if profile.follow_default {
                return -1;
            }
            let usual = Profile::default();
            let buttons = profile
                .buttons
                .iter()
                .zip(&usual.buttons)
                .filter(|(one, other)| one != other);
            let back = profile.back.iter().filter(|binding| **binding != Binding::OFF);
            i32::try_from(buttons.count() + back.count()).unwrap_or(0)
        });
        if e.get_profile_changes().iter().ne(changed.clone()) {
            e.set_profile_changes(model(changed));
        }
        let p = self.current().clone();
        e.set_follow(p.follow_default);
        let desktop = p.output == Output::Desktop;
        e.set_output(match p.output {
            Output::Xbox => 0,
            Output::DualShock => 1,
            Output::Desktop => 2,
        });
        e.set_pointer_speed(p.desktop.speed.into());
        e.set_rumble(i32::from(p.rumble));
        let mut actions: Vec<_> = e.get_basic().iter().collect();
        let mut bindings: Vec<_> = (0..=21)
            .map(Binding)
            .chain((0..3).map(|v| Binding((2 << 16) | v)))
            .collect();
        let mut labels = actions.clone();
        if desktop {
            let original = actions.clone();
            for (i, binding) in bindings.iter().enumerate() {
                let b = binding.desktop();
                if b != *binding {
                    let display = if b.0 <= 21 {
                        original[b.0 as usize].to_string()
                    } else {
                        action_name(b)
                    };
                    let name = original[i].split_whitespace().next().unwrap_or_default();
                    actions[i] = format!("{name}  →  {display}").into();
                    labels[i] = display.into();
                }
            }
        }
        let mut index = |b: Binding| {
            if let Some(i) = bindings.iter().position(|v| *v == b) {
                return i as i32;
            }
            bindings.push(b);
            let name = SharedString::from(action_name(b));
            actions.push(name.clone());
            labels.push(name);
            (bindings.len() - 1) as i32
        };
        let buttons = p.buttons.map(&mut index);
        let back = p.back.map(&mut index);
        e.set_sony_click(index(p.sony.click));
        e.set_sony_mic(index(p.sony.mic));
        e.set_sony_touch(p.sony.touch.into());
        e.set_sony_speed(p.sony.speed.into());
        e.set_sony_motion(p.sony.motion);
        e.set_sony_vibration(p.sony.vibration);
        let sides = [0, 1].map(|i| {
            let pad = p.pads[i];
            let stick = p.sticks[i];
            let t = p.triggers[i];
            PadSide {
                desktop_mode: p.desktop.modes[i].into(),
                desktop_key: index(p.desktop.actions[8 + i]),
                desktop_dirs: model(p.desktop.actions[4 * i..4 * i + 4].iter().copied().map(&mut index)),
                mode: pad.mode.into(),
                speed: pad.speed.into(),
                inverted: pad.invert,
                four: pad.four_way,
                click: index(pad.click),
                touch: index(pad.touch),
                directions: model(pad.directions.map(&mut index)),
                dual: t.dual,
                press: t.press.into(),
                release: t.release.into(),
                haptic: t.haptic.into(),
                full: index(t.full),
                shape: stick.mode.into(),
                inner: stick.inner.into(),
                outer: stick.outer.into(),
            }
        });
        let kinds = bindings
            .iter()
            .map(|binding| kind(if desktop { binding.desktop() } else { *binding }));
        if e.get_kinds().iter().ne(kinds.clone()) {
            e.set_kinds(model(kinds));
        }
        if self.bindings != bindings || e.get_actions().iter().ne(actions.iter().cloned()) {
            self.bindings = bindings;
            e.set_actions(model(actions));
            e.set_labels(model(labels));
        }
        if e.get_buttons().iter().ne(buttons) {
            e.set_buttons(model(buttons));
        }
        if e.get_back().iter().ne(back) {
            e.set_back(model(back));
        }
        e.set_sides(model(sides));
    }

    fn add(&mut self, name: &str) -> bool {
        let Some(key) = game_key(name) else { return false };
        self.add_choice(key, None)
    }

    fn add_choice(&mut self, key: String, title: Option<String>) -> bool {
        if self.draft.games.contains_key(&key) || self.draft.games.len() >= MAX_GAMES {
            return false;
        }
        let clone = self.current().clone();
        if let Some(title) = title {
            self.draft.titles.insert(key.clone(), title);
        }
        self.draft.games.insert(key.clone(), clone);
        self.game = key;
        true
    }

    fn filter(&mut self, e: &PadEditor<'_>, query: &str) {
        let query = query.trim().to_lowercase();
        let sources = e.get_sources();
        self.matches = self
            .library
            .iter()
            .enumerate()
            .filter(|(_, c)| c.title.to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .take(100)
            .collect();
        let labels = self.matches.iter().map(|&i| {
            let item = &self.library[i];
            let source = sources.row_data(item.source as usize).unwrap_or_default();
            format!("{}   ·   {source}", item.title).into()
        });
        e.set_choices(model(labels));
        e.set_choice(0);
    }

    fn binding(&mut self, field: &str, index: usize, value: Binding) {
        let p = self.current_mut();
        match field {
            "desktop-key" if index < 10 => p.desktop.actions[index] = value,
            "buttons" if index < 15 => p.buttons[index] = value,
            "back" if index < 5 => p.back[index] = value,
            "sony-click" => p.sony.click = value,
            "sony-mic" => p.sony.mic = value,
            "click" if index < 2 => p.pads[index].click = value,
            "touch" if index < 2 => p.pads[index].touch = value,
            "dir" if index < 8 => p.pads[index / 4].directions[index % 4] = value,
            "full" if index < 2 => p.triggers[index].full = value,
            // What a full press does as well: nothing leaves the trigger as it comes.
            "trigger" if index < 2 => {
                p.triggers[index].full = value;
                p.triggers[index].dual = value != Binding::OFF;
            }
            _ => {}
        }
    }

    /// One button as it comes.
    fn origin(&mut self, field: &str, index: usize) {
        let origin = Profile::default();
        let value = match field {
            "buttons" => origin.buttons.get(index),
            "desktop-key" => origin.desktop.actions.get(index),
            _ => Some(&Binding::OFF),
        };
        if let Some(value) = value {
            self.binding(field, index, *value);
        }
    }

    fn edit(&mut self, field: &str, i: usize, value: i32) {
        let b = value != 0;
        let v = value.clamp(0, 255) as u8;
        let s = i.min(1);
        match field {
            "profile" => {
                self.game = self
                    .draft
                    .games
                    .keys()
                    .nth((value - 1) as usize)
                    .cloned()
                    .unwrap_or_default()
            }
            "remove" => {
                self.draft.games.remove(&self.game);
                self.draft.titles.remove(&self.game);
                self.game.clear();
            }
            "reset" => *self.current_mut() = Profile::default(),
            "family" => self.draft.family = FAMILIES.get(value as usize).copied().unwrap_or_default(),
            "priority" => {
                self.draft.priority = match value {
                    1 => Priority::Rigsapp,
                    2 => Priority::SteamGame,
                    _ => Priority::Steam,
                }
            }
            "follow" if !self.game.is_empty() => {
                if self.current().follow_default && !b {
                    let sticks = self.current().sticks;
                    *self.current_mut() = Profile {
                        sticks,
                        ..self.draft.profile.clone()
                    };
                }
                self.current_mut().follow_default = b;
            }
            "enabled" => self.draft.enabled = b,
            "games" => self.draft.games_only = b,
            "output" => {
                let p = self.current_mut();
                p.output = match value {
                    1 => Output::DualShock,
                    2 => Output::Desktop,
                    _ => Output::Xbox,
                };
                if p.output != Output::DualShock {
                    for pad in &mut p.pads {
                        if pad.mode == 3 {
                            pad.mode = 0;
                        }
                    }
                }
            }
            "desktop-mode" => self.current_mut().desktop.modes[s] = v.min(2),
            "desktop-speed" => self.current_mut().desktop.speed = value.clamp(10, 300) as u16,
            "desktop-layout" => {
                let p = self.current_mut();
                let keys = match v {
                    1 => (*b"WSAD").map(|vk| Binding::key(vk, 0)),
                    2 => (*b"ZSQD").map(|vk| Binding::key(vk, 0)),
                    _ => [8, 9, 10, 11].map(Binding),
                };
                p.desktop.actions[s * 4..s * 4 + 4].copy_from_slice(&keys);
            }
            "rumble" => self.current_mut().rumble = v.min(100),
            "sony-touch" => self.current_mut().sony.touch = v.min(3),
            "sony-speed" => self.current_mut().sony.speed = value.clamp(10, 300) as u16,
            "sony-motion" => self.current_mut().sony.motion = b,
            "sony-vibration" => self.current_mut().sony.vibration = b,
            "mode" => {
                let p = self.current_mut();
                p.pads[s].mode = v.min(5);
                if v == 3 {
                    p.output = Output::DualShock;
                }
            }
            "speed" => self.current_mut().pads[s].speed = value.clamp(10, 400) as u16,
            "invert" => self.current_mut().pads[s].invert = b,
            "four" => self.current_mut().pads[s].four_way = b,
            "dual" => self.current_mut().triggers[s].dual = b,
            "press" => {
                let t = &mut self.current_mut().triggers[s];
                t.press = v.clamp(20, 100);
                t.release = t.release.min(t.press - 3);
            }
            "release" => {
                let t = &mut self.current_mut().triggers[s];
                t.release = v.clamp(5, t.press - 3);
            }
            "haptic" => self.current_mut().triggers[s].haptic = v.min(2),
            "shape" => self.current_mut().sticks[s].mode = v.min(2),
            "inner" => {
                let stick = own_zones(&mut self.current_mut().sticks[s]);
                stick.inner = v.min(stick.outer - 5);
            }
            "outer" => {
                let stick = own_zones(&mut self.current_mut().sticks[s]);
                stick.outer = v.clamp(stick.inner + 5, 100);
            }
            _ => {
                if let Some(action) = self.bindings.get(value as usize).copied() {
                    self.binding(field, i, action)
                }
            }
        }
    }
}
/// Moving one of its limits is enough to leave the usual ones, from where they are.
fn own_zones(stick: &mut Stick) -> &mut Stick {
    if stick.mode == 0 {
        (stick.mode, stick.inner, stick.outer) = (1, 8, 100);
    }
    stick
}

fn family_index(family: Family) -> i32 {
    FAMILIES.iter().position(|v| *v == family).unwrap_or_default() as i32
}

pub fn suggested(usb_id: Option<&str>) -> i32 {
    family_index(match usb_id {
        Some("28DE:1102" | "28DE:1142") => Family::Classic,
        Some(id) if id.starts_with("28DE:") => Family::Steam,
        Some(id) if id.starts_with("054C:") => Family::Sony,
        Some(id) if id.starts_with("045E:") => Family::Windows,
        _ => Family::All,
    })
}

fn live(e: &PadEditor<'_>, status: &Status) {
    // The preview selection is local to this window and never changes routing.
    // Keep an open picker intact while only axis values are changing.
    let names = status.meters.iter().enumerate().map(|(i, m)| {
        let name = match m.family {
            Family::Steam => "Steam Controller 2026",
            Family::Classic => "Steam Controller 2015",
            Family::Sony => "DualSense / DualShock 4",
            Family::Windows => "Xbox / Windows",
            _ => "HID",
        };
        SharedString::from(format!("{}   ·   {name}", i + 1))
    });
    if e.get_meters().iter().ne(names.clone()) {
        e.set_meter(0);
        e.set_meters(model(names));
    }
    let meter = status.meters.get(e.get_meter() as usize);
    let buttons = meter.map_or(status.buttons, |m| m.buttons);
    let state = match status.state {
        State::Off => "off",
        State::Starting => "starting",
        State::Steam => "steam",
        State::Conflict => "conflict",
        State::Locked => "locked",
        State::WaitingGame => "waiting-game",
        State::WaitingDevice => "waiting-device",
        State::Learning => "learning",
        State::NoDriver => "no-driver",
        State::Blocked => "blocked",
        State::Shared => "shared",
        State::Active => "active",
        State::Unknown => "unknown",
        State::WorkerError => "worker-error",
        State::InvalidSettings => "invalid-settings",
    };
    e.set_live(PadLive {
        state: state.into(),
        steam: status.steam,
        other_mapper: status.other_mapper,
        feedback_unavailable: status.feedback_unavailable,
        source: family_index(meter.map_or(Family::All, |m| m.family)),
        battery: meter.map_or(status.battery, |m| m.battery).map_or(-1, i32::from),
        count: status.count.into(),
        game: status.game.as_str().into(),
        levels: model(meter.map_or(status.levels, |m| m.levels).map(i32::from)),
        pressed: model((0..16).map(|i| buttons & (1 << i) != 0)),
    });
}

impl crate::Controller {
    /// Changes what games get, from outside of the page; saved like the page's own changes.
    pub(crate) fn change_pads(&mut self, change: impl FnOnce(&mut Page)) {
        let Some(w) = self.window.upgrade() else { return };
        let e = w.global::<PadEditor>();
        change(&mut self.pads);
        e.set_error("".into());
        self.pads.show(&e);
        self.pads.show_generic(&w);
        self.pads.settle(&e);
    }

    /// Sends the draft to the service; one still on its way: this one follows it.
    pub(crate) fn save_pads(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        let e = w.global::<PadEditor>();
        if !self.pads.loaded || e.get_pending() {
            return;
        }
        self.pads.settling.stop();
        if self.pads.draft.validate().is_err() {
            e.set_error("invalid".into());
            return;
        }
        e.set_pending(true);
        self.studio(RequestBody::SetGamepads {
            expected_revision: self.pads.revision,
            settings: Box::new(self.pads.draft.clone()),
        });
    }

    /// The page is left: a change still waiting is saved now.
    pub(crate) fn settle_pads(&mut self) {
        if self.pads.settling.running() {
            self.save_pads();
        }
    }
}

fn change(action: impl FnOnce(&mut Page) -> bool) {
    with_controller(|c| {
        let Some(w) = c.window.upgrade() else { return };
        let e = w.global::<PadEditor>();
        if !c.pads.loaded {
            return;
        }
        if action(&mut c.pads) {
            e.set_error("".into());
            c.pads.show(&e);
            c.pads.show_generic(&w);
            c.pads.settle(&e);
        } else {
            e.set_error("game".into());
        }
    });
}

fn application_list(mode: i32, demo: bool) -> Option<Vec<GameChoice>> {
    if demo {
        return Some(vec![GameChoice {
            key: "steam#12345".into(),
            title: "Midnight Circuit".into(),
            source: 1,
        }]);
    }
    use std::{
        io::Read,
        process::{Command, Stdio},
    };
    let worker = std::env::current_exe().ok()?.with_file_name("rigsapp-pad.exe");
    let source = match mode {
        0 => "running",
        1 => "installed",
        2 => "browse",
        _ => return None,
    };
    let mut command = Command::new(worker);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut child = command
        .args(["--library", source])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    let read = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        out.take(2 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
        serde_json::from_slice::<Vec<GameChoice>>(&bytes).ok()
    });
    let start = std::time::Instant::now();
    loop {
        if let Some(result) = child.try_wait().ok()? {
            if !result.success() {
                return None;
            }
            break;
        }
        // Browse is an interactive Windows file dialog. Do not time out a person.
        if mode != 2 && start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let choices = read.join().ok()??;
    (choices.len() <= 4096
        && choices.iter().all(|c| {
            rigsapp_core::gamepad::scoped_game(&c.key) && rigsapp_core::gamepad::valid_title(&c.title) && c.source <= 7
        }))
    .then_some(choices)
}

pub fn connect(window: &AppWindow) {
    let editor = window.global::<PadEditor>();
    editor.on_select_meter(|index| {
        with_controller(|c| {
            let Some(w) = c.window.upgrade() else { return };
            let e = w.global::<PadEditor>();
            if c.pads.last_status.meters.get(index as usize).is_some() {
                e.set_meter(index);
                live(&e, &c.pads.last_status);
            }
        });
    });
    shortcut::connect(window);
    name_keys(window);
    window
        .global::<crate::GenericPad>()
        .on_edit(|field, i, value| change(|page| page.edit_generic(&field, i as usize, value)));
    editor.on_edit(|field, i, value| {
        change(|page| {
            page.edit(&field, i as usize, value);
            true
        })
    });
    editor.on_game(|name| change(|page| page.add(&name)));
    let weak = window.as_weak();
    editor.on_fetch(move |mode| {
        let Some(window) = weak.upgrade() else { return };
        let e = window.global::<PadEditor>();
        if e.get_fetching() {
            return;
        }
        e.set_fetching(true);
        e.set_error("".into());
        let demo = window.get_demo();
        std::thread::spawn(move || {
            let result = application_list(mode, demo);
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| {
                    let Some(w) = c.window.upgrade() else { return };
                    let e = w.global::<PadEditor>();
                    e.set_fetching(false);
                    e.set_searched(result.is_some());
                    if result.is_none() {
                        e.set_error("scan".into())
                    }
                    c.pads.library = result.unwrap_or_default();
                    c.pads.filter(&e, "");
                })
            });
        });
    });
    editor.on_search(|query| {
        with_controller(|c| {
            if let Some(w) = c.window.upgrade() {
                c.pads.filter(&w.global::<PadEditor>(), &query)
            }
        })
    });
    let weak = window.as_weak();
    editor.on_pick(move || {
        let Some(w) = weak.upgrade() else { return };
        let selected = w.global::<PadEditor>().get_choice() as usize;
        change(|page| {
            let Some(game) = page.matches.get(selected).and_then(|i| page.library.get(*i)).cloned() else {
                return false;
            };
            page.add_choice(game.key, Some(game.title))
        })
    });
    let weak = window.as_weak();
    editor.on_steamless(move || {
        let Some(window) = weak.upgrade() else { return };
        let e = window.global::<PadEditor>();
        if e.get_pending() || e.get_dirty() {
            return;
        }
        let draft = if window.get_demo() {
            Ok(Settings::default())
        } else {
            rigsapp_core::gamepad::steamless::preview()
        };
        match draft {
            Ok(settings) => {
                e.set_imported(true);
                change(|page| {
                    page.draft = settings;
                    page.game.clear();
                    true
                });
            }
            Err(_) => e.set_error("steamless".into()),
        }
    });
    let weak = window.as_weak();
    editor.on_revert(move || {
        if let Some(window) = weak.upgrade() {
            window.global::<PadEditor>().set_imported(false);
            window.global::<PadEditor>().set_concurrent(false);
        }
        change(|page| {
            page.draft = page.saved.clone();
            true
        })
    });
    let weak = window.as_weak();
    editor.on_undo(move || {
        if let Some(window) = weak.upgrade() {
            window.global::<PadEditor>().set_imported(false);
        }
        change(|page| {
            if let Some(opened) = page.opened.clone() {
                page.draft = opened;
            }
            true
        })
    });
    editor.on_origin(|field, index| {
        change(|page| {
            page.origin(&field, index as usize);
            true
        })
    });
    editor.on_shortcut(|field, i, key, mods| {
        change(|page| {
            if let Some((vk, _)) = self::keys().get(key as usize) {
                page.binding(&field, i as usize, Binding::key(*vk, (mods & 15) as u8));
            }
            true
        })
    });
    editor.on_save(|| with_controller(|c| c.save_pads()));
}

impl crate::Controller {
    /// Asks how the controllers do while their page can be seen, and only then.
    pub(crate) fn watch_pads(&self) {
        if self.levels_view.page != PAGE || self.levels_view.minimized {
            self.pads.looking.stop();
            return;
        }
        let every = Duration::from_millis(150);
        self.pads.looking.start(slint::TimerMode::Repeated, every, || {
            with_controller(|c| {
                let Some(window) = c.window.upgrade() else { return };
                if window.get_connection() != crate::Connection::Connected {
                    return;
                }
                c.pads.expire(&window);
                if c.pads.saved.enabled || c.pads.last_poll.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
                    c.pads.last_poll = Some(std::time::Instant::now());
                    c.studio(RequestBody::GamepadStatus);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drafts_are_independent_and_thresholds_stay_valid() {
        let mut page = Page::default();
        assert!(page.add("GAME.EXE"));
        assert!(!page.add("game.exe"));
        page.edit("press", 0, 20);
        page.edit("release", 0, 98);
        page.edit("inner", 1, 100);
        page.edit("mode", 1, 3);
        assert_eq!(page.current().output, Output::DualShock);
        assert_eq!(page.current().triggers[0].release, 17);
        page.binding("back", 1, Binding::key(65, 3));
        assert_eq!(action_name(page.current().back[1]), "Ctrl + Alt + A");
        page.edit("output", 0, 0);
        assert_eq!(page.current().pads[1].mode, 0);
        // A trigger given something else to do has it done on a full press; put back, it is plain.
        page.binding("trigger", 1, Binding::key(65, 0));
        assert!(page.current().triggers[1].dual);
        page.origin("trigger", 1);
        page.binding("buttons", 13, Binding::OFF);
        page.origin("buttons", 13);
        assert!(!page.current().triggers[1].dual);
        assert_eq!(page.current().buttons, Profile::default().buttons);
        // Moving a limit is enough to leave the usual ones.
        page.edit("inner", 0, 100);
        page.edit("inner", 1, 12);
        assert_eq!(
            page.current().sticks.map(|stick| (stick.mode, stick.inner)),
            [(1, 95), (1, 12)]
        );
        page.edit("profile", 0, 0);
        assert_eq!(*page.current(), Profile::default());
        page.draft.validate().unwrap();
    }
}
