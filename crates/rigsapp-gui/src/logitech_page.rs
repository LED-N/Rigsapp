//! Logitech, Razer, Corsair, SteelSeries and HyperX devices, the mice of the small makers and the
//! keyboards of Wooting and Keychron: the page of one that is not in the device base (its
//! settings, whatever its model, and what its buttons do), and what the mouse page adds for a
//! mouse of the base (its profiles' newer settings, and what it keeps outside them). The service
//! reads and changes them.
//!
//! Each such device has a page of its own, numbered from [`FIRST_PAGE`] in the order they were
//! first seen. A change shows at once, then goes to the device; the page then shows what the
//! device says. The methods are the controller's (see `keyboard_page.rs`).

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use rigsapp_ipc::{
    ButtonAction, CORSAIR_BUTTONS, CORSAIR_KEYS, ControlJob, DeviceControl, DeviceLight, DeviceLighting, DeviceSetting,
    GAME_KEY_SETS, HYPERSHIFT, KEPT_FN_KEYS, KEPT_KEYS, KEPT_KNOB_LEFT, KeyTravel, LightingEffect, LogitechDetails,
    LogitechDevice, LogitechEdit, MouseEdit, RAZER_BUTTONS, RAZER_HYPERSHIFT, RAZER_KEYS, ReplyBody, RequestBody,
    STEELSERIES_BUTTONS, SettingKind, SettingValue, THUMB_WHEEL, WHEEL_MODE, game_key, game_key_of,
};
use slint::{Color, ComponentHandle, Model, ModelExt, ModelRc, SharedString, VecModel};

use crate::keys::{Capture, Captured, KeyNames};
use crate::view::device_buttons::{ButtonMap, button_map};
use crate::view::keyboard::{Chosen, KeyboardView, choose};
use crate::view::logitech_keys::{board, painted};
use crate::view::mouse::{action_view, colour_of, effect_of, hex_of};
use crate::view::pad_settings;
use crate::{
    Controller, DeviceControlRow, DeviceKeysCard, DeviceLightCard, DeviceSettingRow, KeyCap, KeyCapGroup, LogitechCard,
    LogitechEditor, MouseButtonRow, NoticeKind, OwnPadName, PadTile, gamepad_page, set_if_changed, sync_rows,
};

/// The page of the first such device; the next ones follow.
pub const FIRST_PAGE: i32 = 20;

/// The start of the keys of the controllers that forget their settings when turned off.
pub(crate) const FORGETFUL_PADS: &str = "playstation-";

/// The settings a section shows first, in this order; the others are rarer ones. By their
/// family (the id without its number).
const FIRST: [&str; 45] = [
    "profile",
    "dpi",
    "dpi-active",
    DPI_STEP,
    "report-rate",
    "last-key-wins",
    "key-depth",
    "key-rapid",
    "opposite-left-right",
    "opposite-up-down",
    "wireless-rate",
    "wired-rate",
    "left-click-point",
    "right-click-point",
    "left-rapid-trigger",
    "right-rapid-trigger",
    "left-analog",
    "right-analog",
    "left-click-depth",
    "right-click-depth",
    "left-rapid-depth",
    "right-rapid-depth",
    "left-haptics",
    "right-haptics",
    "pointer-speed",
    "wheel-mode",
    "haptic",
    "backlight",
    "backlight-level",
    LIGHT_EFFECT,
    "brightness",
    "effect-colour",
    "fn-lock",
    "sidetone",
    "sidetone-volume",
    "microphone-muted",
    "microphone-volume",
    "noise-mode",
    "headset-volume",
    "mix",
    "auto-off",
    "light",
    "logo-light",
    "wheel-light",
    "under-light",
];
const EQUALIZER: &str = "equalizer";
/// How far the pointer goes for the speed of the hand, where the user draws it.
const SPEED_CURVE: &str = "speed-curve";
/// Which acceleration it follows, that one or a ready-made one.
const SPEED_KIND: &str = "dynamic-sensitivity";
/// Not shown at once by a device whose lights have their own choices above.
const LIGHT_EFFECT: &str = "light-effect";
/// Shown at once only by the mice with no other DPI: elsewhere, `dpi` is enough.
const DPI_STEP: &str = "dpi-step";
/// It takes the device away from this PC: never sent by "Undo my changes".
const CHANGE_HOST: &str = "change-host";
/// What a colour or a turn is when the effect shown has none.
const DEFAULT_COLOUR: Color = Color::from_rgb_u8(255, 255, 255);
/// A key that does something else, on the drawing.
const CHANGED: Color = Color::from_rgb_u8(0x8F, 0xB0, 0xFF);
const DEFAULT_PERIOD_MS: i32 = 5000;

/// Ctrl, Shift, Alt, Windows, as a key action holds them.
const CTRL: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;
const WINDOWS: u8 = 8;

/// What a shortcut presses: a letter, wherever the user's layout has it, or a key by its place.
enum Press {
    Letter(&'static str, u8),
    Key(u8),
}

/// The ready-made shortcuts; the names are the page's.
const SHORTCUTS: [(&str, u8, Press); 18] = [
    ("copy", CTRL, Press::Letter("C", 0x06)),
    ("paste", CTRL, Press::Letter("V", 0x19)),
    ("cut", CTRL, Press::Letter("X", 0x1B)),
    ("undo", CTRL, Press::Letter("Z", 0x1D)),
    ("redo", CTRL, Press::Letter("Y", 0x1C)),
    ("switch-window", ALT, Press::Key(0x2B)),
    ("task-view", WINDOWS, Press::Key(0x2B)),
    ("show-desktop", WINDOWS, Press::Letter("D", 0x07)),
    ("desktop-left", CTRL | WINDOWS, Press::Key(0x50)),
    ("desktop-right", CTRL | WINDOWS, Press::Key(0x4F)),
    ("capture", SHIFT | WINDOWS, Press::Letter("S", 0x16)),
    ("tab-next", CTRL, Press::Key(0x2B)),
    ("tab-previous", CTRL | SHIFT, Press::Key(0x2B)),
    ("close", ALT, Press::Key(0x3D)),
    ("zoom-in", CTRL, Press::Key(0x57)),
    ("zoom-out", CTRL, Press::Key(0x56)),
    ("enter", 0, Press::Key(0x28)),
    ("escape", 0, Press::Key(0x29)),
];
const MEDIA: [(&str, u16); 7] = [
    ("play", 0xCD),
    ("next", 0xB5),
    ("previous", 0xB6),
    ("mute", 0xE2),
    ("volume-up", 0xE9),
    ("volume-down", 0xEA),
    ("calculator", 0x192),
];
/// Mouse buttons, one bit each.
const CLICKS: [(&str, u16); 5] = [
    ("middle", 4),
    ("back", 8),
    ("forward", 16),
    ("left-click", 1),
    ("right-click", 2),
];
/// What a Razer mouse does by itself, and a Corsair one for the DPI: these names are the service's too.
const OF_THE_MOUSE: [&str; 8] = [
    HYPERSHIFT,
    "dpi-up",
    "dpi-down",
    "dpi-cycle",
    "dpi-shift",
    WHEEL_MODE,
    "wheel-left",
    "wheel-right",
];
/// A Razer mouse's wheel pushed to the left: one that has it also has several wheel modes.
const RAZER_TILT: u16 = RAZER_BUTTONS + 0x34;

/// What a ready-made job does.
fn ready_made(job: &str, names: &KeyNames) -> Option<ButtonAction> {
    let key = SHORTCUTS
        .iter()
        .find(|(id, ..)| *id == job)
        .map(|(_, modifiers, press)| {
            let usage = match *press {
                Press::Key(usage) => usage,
                // On a French keyboard, the key that types Z is where a US one has W.
                Press::Letter(letter, us) => names
                    .all()
                    .find(|(_, group, name)| *group == "letters" && name.eq_ignore_ascii_case(letter))
                    .map_or(us, |(usage, ..)| usage),
            };
            ButtonAction::Key {
                usage,
                modifiers: *modifiers,
            }
        });
    key.or_else(|| {
        let media = MEDIA.iter().find(|(id, _)| *id == job);
        media.map(|&(_, usage)| ButtonAction::Media { usage })
    })
    .or_else(|| {
        let click = CLICKS.iter().find(|(id, _)| *id == job);
        click.map(|&(_, buttons)| ButtonAction::Mouse { buttons })
    })
    .or_else(|| {
        let own = OF_THE_MOUSE.iter().find(|id| **id == job);
        own.map(|&name| ButtonAction::Special { name: name.to_owned() })
    })
}

/// The key a control is on a keyboard whose keys are set one by one.
fn key_of(control: u16) -> Option<u8> {
    let first = match control {
        STEELSERIES_BUTTONS.. => return None,
        // Above, the knob.
        KEPT_KEYS.. if control % 0x100 >= KEPT_KNOB_LEFT.into() => return None,
        KEPT_FN_KEYS.. => KEPT_FN_KEYS,
        KEPT_KEYS.. => KEPT_KEYS,
        CORSAIR_KEYS.. => CORSAIR_KEYS,
        CORSAIR_BUTTONS.. => return None,
        _ => RAZER_KEYS,
    };
    u8::try_from(control.checked_sub(first)?).ok()
}

/// The group a control is shown in, from 1, when they are not all shown at once: M1, M2 and M3,
/// or alone and with Hypershift or Fn.
fn set_of(control: u16) -> Option<u8> {
    match control {
        STEELSERIES_BUTTONS.. => None,
        KEPT_FN_KEYS.. => Some(2),
        KEPT_KEYS.. => Some(1),
        RAZER_KEYS.. => None,
        RAZER_HYPERSHIFT.. => Some(2),
        RAZER_BUTTONS.. => Some(1),
        _ => game_key_of(control).map(|(set, _)| set),
    }
}

/// The ready-made job an action is; empty: another one.
fn name_of(action: &ButtonAction, names: &KeyNames) -> &'static str {
    if *action == ButtonAction::Disabled {
        return "nothing";
    }
    let ids = SHORTCUTS.iter().map(|(id, ..)| *id);
    ids.chain(MEDIA.iter().chain(&CLICKS).map(|(id, _)| *id))
        .chain(OF_THE_MOUSE)
        .find(|id| ready_made(id, names).as_ref() == Some(action))
        .unwrap_or_default()
}

/// Windows' own moves on a touchpad, on a button that follows the mouse.
fn desktops(names: &KeyNames) -> ControlJob {
    let job = |id| ready_made(id, names);
    ControlJob {
        press: job("task-view"),
        up: job("task-view"),
        down: job("show-desktop"),
        left: job("desktop-left"),
        right: job("desktop-right"),
    }
}

/// "equalizer-3": "equalizer" and 3; a setting without a number: 0.
fn family(setting: &str) -> (&str, i32) {
    let split = setting.rsplit_once('-');
    split
        .and_then(|(family, number)| Some((family, number.parse().ok()?)))
        .unwrap_or((setting, 0))
}

fn rank(setting: &DeviceSetting) -> Option<usize> {
    let (family, _) = family(&setting.setting);
    FIRST.iter().position(|first| *first == family)
}

/// The picture before a setting's name: the first of these its family holds.
const ICONS: [(&str, &str); 62] = [
    ("backlight-time", "hourglass"),
    ("colour", "palette"),
    ("with-sound", "music-notes"),
    ("with-vibration", "vibrate"),
    ("light-speed", "gauge"),
    ("brightness", "sun"),
    ("backlight", "sun-dim"),
    ("vibration", "vibrate"),
    ("haptic", "vibrate"),
    ("rumble", "vibrate"),
    ("battery", "battery-high"),
    ("eco", "leaf"),
    ("sleep", "moon"),
    ("auto-off", "moon"),
    ("wake", "sun"),
    ("dock", "power"),
    ("microphone-muted", "microphone-slash"),
    ("microphone", "microphone"),
    ("sidetone", "ear"),
    ("noise", "ear"),
    ("equalizer", "faders"),
    ("playback", "speaker-x"),
    ("voice", "megaphone"),
    ("mix", "sliders-horizontal"),
    ("rate", "lightning"),
    ("report", "lightning"),
    ("dpi", "gauge"),
    ("sensitivity", "gauge"),
    ("speed", "gauge"),
    ("force", "gauge"),
    ("strength", "gauge"),
    ("curve", "wave-sine"),
    ("invert", "arrows-left-right"),
    ("swap", "arrows-left-right"),
    ("output", "joystick"),
    ("square", "frame-corners"),
    ("start", "arrows-in-line-vertical"),
    ("end", "arrows-out-cardinal"),
    ("height", "ruler"),
    ("lift", "ruler"),
    ("surface", "ruler"),
    ("disable", "prohibit"),
    ("turbo", "lightning"),
    ("rapid", "lightning"),
    ("quick", "lightning"),
    ("motion", "arrows-out-cardinal"),
    ("rotation", "arrow-counter-clockwise"),
    ("calibration", "check-circle"),
    ("light", "lightbulb"),
    ("screen", "monitor"),
    ("profile", "user-square"),
    ("host", "desktop-tower"),
    ("os", "desktop-tower"),
    ("wheel", "mouse"),
    ("reel", "mouse"),
    ("click", "cursor-click"),
    ("snapping", "ruler"),
    ("button", "game-controller"),
    ("stick", "joystick"),
    ("trigger", "hand-tap"),
    ("dpad", "game-controller"),
    ("key", "keyboard"),
];

fn icon(family: &str) -> &'static str {
    let held = ICONS.iter().find(|(word, _)| family.contains(word));
    held.map_or("sliders-horizontal", |(_, icon)| icon)
}

fn row(from: &str, setting: &DeviceSetting) -> Option<DeviceSettingRow> {
    let (family, number) = family(&setting.setting);
    let mut row = DeviceSettingRow {
        from: from.into(),
        setting: setting.setting.as_str().into(),
        family: family.into(),
        icon: icon(family).into(),
        number,
        detail: i32::try_from(setting.detail).unwrap_or(0),
        ..DeviceSettingRow::default()
    };
    match &setting.kind {
        SettingKind::Switch { on } => {
            row.kind = "switch".into();
            row.on = *on;
        }
        SettingKind::Choice { values, value } => {
            row.kind = "choice".into();
            row.place = values.iter().position(|one| one == value).map_or(-1, |at| at as i32);
            row.values = ModelRc::new(VecModel::from(values.clone()));
            row.value = *value;
        }
        SettingKind::Range { min, max, step, value } => {
            row.kind = "range".into();
            (row.minimum, row.maximum, row.step, row.value) = (*min, *max, *step, *value);
        }
        SettingKind::Light { effects, effect } => {
            row.kind = "light".into();
            row.effects = ModelRc::new(VecModel::from(crate::shared(effects)));
            (row.colour, row.period, row.brightness) = (DEFAULT_COLOUR, DEFAULT_PERIOD_MS, 100);
            row.effect = match effect {
                LightingEffect::Off => "off",
                LightingEffect::Fixed { color } => {
                    row.colour = colour_of(color);
                    "fixed"
                }
                LightingEffect::Breathing {
                    color,
                    period_ms,
                    brightness,
                } => {
                    row.colour = colour_of(color);
                    (row.period, row.brightness) = ((*period_ms).into(), (*brightness).into());
                    "breathing"
                }
                LightingEffect::Cycle { period_ms, brightness } => {
                    (row.period, row.brightness) = ((*period_ms).into(), (*brightness).into());
                    "cycle"
                }
                LightingEffect::Unknown => "unknown",
            }
            .into();
        }
        SettingKind::Unknown => return None,
    }
    Some(row)
}

/// The section of a page a setting goes in, numbered as `Places` of `logitech.slint`; each kind of
/// device has its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// What its buttons, its keys or its touch controls do.
    Buttons,
    /// How the keys of a keyboard answer.
    Response,
    /// The sensor of a mouse.
    Speed,
    Clicks,
    Sound,
    Voice,
    Lights,
    Battery,
    /// Its profile, the computer it works with, its receiver.
    Device,
    /// The next ones are a controller's. (9 is Windows' own section.)
    Sticks = 10,
    Triggers,
    Vibration,
    Motion,
    /// What a headset does of the noise around.
    Noise,
}

const PLACES: usize = 15;

/// The sections of a controller with a left and a right side.
const SIDED: [Place; 3] = [Place::Sticks, Place::Triggers, Place::Vibration];

impl Place {
    fn of(kind: &str, row: &DeviceSettingRow) -> Self {
        let family = row.family.as_str();
        let starts = |list: &[&str]| list.iter().any(|start| family.starts_with(start));
        let lights = [
            "brightness",
            "backlight",
            "light-",
            "lights-",
            "dpi-light",
            "dpi-colour",
            "tail-light",
            "receiver-",
            "dongle-light",
            "dongle-lamp",
            "reactive-light",
            "rainbow-light",
            "side-lights",
            "dpi-button-light",
            // The light of a key.
            "invert-num-lock",
        ];
        let sound = ["headset", "microphone"].contains(&kind);
        match family {
            _ if row.kind == "light" || starts(&lights) => Self::Lights,
            "auto-off" | "auto-sleep" | "auto-sleep-bluetooth" | "quick-sleep" | "low-battery" | "eco" => Self::Battery,
            "profile" | CHANGE_HOST | "usb-high-speed" | "long-range" => Self::Device,
            _ if starts(&["screen"]) => Self::Device,
            _ if sound && starts(&["station-", "stream-"]) => Self::Device,
            "bluetooth-on" | "bluetooth-call" | "bluetooth-mute" | "bluetooth-switch" | "line-out" if sound => {
                Self::Device
            }
            _ if sound && starts(&["tap-"]) => Self::Buttons,
            _ if sound && starts(&["sidetone", "microphone-"]) => Self::Voice,
            _ if kind == "headset" && (starts(&["noise-"]) || family == "transparency") => Self::Noise,
            // Whatever is not known yet is never left out: here, and at the end of each kind.
            _ if sound => Self::Sound,
            _ if kind == "keyboard" => {
                let response = [
                    "last-key",
                    "key-priority",
                    "opposite-",
                    "rapid-trigger",
                    "tachyon",
                    "debounce",
                    "key-debounce",
                    "key-depth",
                    "top-dead-zone",
                    "bottom-dead-zone",
                    "key-rapid",
                    "report-rate",
                    "rapid-steady",
                    "rapid-through",
                ];
                match starts(&response) || family.ends_with("-rate") {
                    true => Self::Response,
                    false => Self::Buttons,
                }
            }
            "left-handed" | "hybrid-switches" | "quick-clicks" | "bunny-hop" | "slam-clicks" | "magnetic-clicks"
            | "smart-reel" | "smart-reel-level" | "release-pause" => Self::Clicks,
            _ if family.ends_with("-click-filter") => Self::Clicks,
            _ if starts(&[
                "left-",
                "right-",
                "wheel-",
                "thumb-wheel",
                "haptic",
                "press-",
                "debounce",
            ]) =>
            {
                Self::Clicks
            }
            _ => Self::Speed,
        }
    }
}

/// So few rarer settings show with the others instead of being folded.
const FEW: usize = 2;

/// The settings of a device by section.
#[derive(Default)]
struct SortedRows {
    /// Those looked for first, in the order of [`FIRST`].
    first: [Vec<DeviceSettingRow>; PLACES],
    /// The rarer ones of the same section.
    rest: [Vec<DeviceSettingRow>; PLACES],
    /// The bands of the headset's own equalizer.
    equalizer: Vec<DeviceSettingRow>,
    /// The points of a mouse's own acceleration.
    speed_curve: Vec<DeviceSettingRow>,
    speed_kind: Vec<DeviceSettingRow>,
    /// What the buttons of a controller do.
    buttons: Vec<DeviceSettingRow>,
}

fn sorted<'a>(
    kind: &str,
    own_lights: bool,
    settings: impl Iterator<Item = (&'a str, &'a DeviceSetting)>,
) -> SortedRows {
    let mut sorted = SortedRows::default();
    let mut settings: Vec<_> = settings.collect();
    if kind == "gamepad" {
        // The same choice twice: this one says how to use it.
        if settings.iter().any(|(_, setting)| setting.setting == "profile-fn") {
            settings.retain(|(_, setting)| setting.setting != "profile");
        }
        for mut row in settings.into_iter().filter_map(|(from, setting)| row(from, setting)) {
            let (place, rare) = pad_settings::sort(&mut row);
            if row.family == "button" {
                sorted.buttons.push(row);
            } else if rare {
                sorted.rest[place as usize].push(row);
            } else {
                sorted.first[place as usize].push(row);
            }
        }
        return sorted;
    }
    let has_dpi = settings.iter().any(|(_, setting)| setting.setting == "dpi");
    let mut ranked = Vec::new();
    for (from, setting) in settings {
        let Some(row) = row(from, setting) else { continue };
        match rank(setting)
            .filter(|_| !has_dpi || row.family != DPI_STEP)
            .filter(|_| !own_lights || row.family != LIGHT_EFFECT)
        {
            Some(rank) => ranked.push((rank, row)),
            None if row.family == EQUALIZER => sorted.equalizer.push(row),
            None if row.family == SPEED_CURVE => sorted.speed_curve.push(row),
            None if row.family == SPEED_KIND => sorted.speed_kind.push(row),
            None => sorted.rest[Place::of(kind, &row) as usize].push(row),
        }
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    for (_, row) in ranked {
        sorted.first[Place::of(kind, &row) as usize].push(row);
    }
    for (first, rest) in sorted.first.iter_mut().zip(&mut sorted.rest) {
        // The usual effects already show above: all those of the maker wait in a tile.
        let effects = rest
            .iter()
            .position(|row| own_lights && row.family == LIGHT_EFFECT)
            .map(|at| rest.remove(at));
        if first.is_empty() || rest.len() <= FEW {
            first.append(rest);
        }
        rest.extend(effects);
    }
    sorted
}

/// Shows the rows, each keeping the lists it had when they hold the same: what the window drew
/// from them stays.
fn show_rows(model: &VecModel<DeviceSettingRow>, mut rows: Vec<DeviceSettingRow>) {
    for (index, row) in rows.iter_mut().enumerate() {
        if let Some(old) = model.row_data(index) {
            if old.values.iter().eq(row.values.iter()) {
                row.values = old.values;
            }
            if old.effects.iter().eq(row.effects.iter()) {
                row.effects = old.effects;
            }
        }
    }
    sync_rows(model, rows);
}

/// What the window knows of one device.
#[derive(Debug, Default)]
struct LogitechView {
    /// Its key in the requests; empty: none.
    key: String,
    details: Option<LogitechDetails>,
    /// As it was when the page opened: what "Undo my changes" sets again.
    opened: Option<LogitechDetails>,
    error: String,
    /// The last change sent, until it is answered: an older answer would undo it on the page.
    /// (Of a slider being dragged, only the last value goes.)
    pending: Option<LogitechEdit>,
}

impl LogitechView {
    fn of(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            ..Self::default()
        }
    }

    /// The service answered `request`, about this device. `Some`: a change was refused (why).
    fn receive(&mut self, request: &RequestBody, reply: ReplyBody) -> Option<String> {
        let change = match request {
            RequestBody::EditLogitech { edit, .. } => {
                if self.pending.as_ref() == Some(edit) {
                    self.pending = None;
                }
                true
            }
            _ => false,
        };
        let error = match reply {
            ReplyBody::Logitech(details) => {
                // Written after it was answered: told once.
                let mut refused = None;
                if self.pending.is_none() && details.device.key == self.key {
                    let known = self.details.as_ref().and_then(|before| before.not_written.as_ref());
                    refused = details.not_written.clone().filter(|error| known != Some(error));
                    self.opened.get_or_insert_with(|| details.clone());
                    self.details = Some(details);
                    self.error.clear();
                }
                return refused;
            }
            ReplyBody::Error { message } => message,
            other => format!("unexpected reply: {other:?}"),
        };
        if change {
            return Some(error);
        }
        if self.pending.is_none() {
            self.error = error;
        }
        None
    }

    /// The user's change, shown before the device takes it. `false`: nothing to change.
    fn show_ahead(&mut self, edit: &LogitechEdit) -> bool {
        self.details.as_mut().is_some_and(|details| details.show_ahead(edit))
    }

    /// What sets the device as it was when the page opened.
    fn undo(&self) -> Vec<LogitechEdit> {
        let (Some(opened), Some(now)) = (&self.opened, &self.details) else {
            return Vec::new();
        };
        let settings = opened.settings.iter().filter_map(|before| {
            let now = now.settings.iter().find(|now| now.setting == before.setting)?;
            let value = before.kind.value()?;
            (before.setting != CHANGE_HOST && now.kind.value().as_ref() != Some(&value)).then(|| {
                LogitechEdit::Setting {
                    setting: before.setting.clone(),
                    value,
                }
            })
        });
        let controls = opened.controls.iter().filter_map(|before| {
            let now = now.controls.iter().find(|now| now.control == before.control)?;
            (now.job != before.job).then(|| LogitechEdit::Control {
                control: before.control,
                job: before.job.clone(),
            })
        });
        let light = |details: &LogitechDetails| details.lighting.as_ref().map(|lighting| lighting.light.clone());
        // One Rigsapp does not know cannot be asked for.
        let lighting = light(opened)
            .filter(|before| *before != Some(DeviceLight::Unknown) && light(now).is_some_and(|now| now != *before));
        let lighting = lighting.map(|light| LogitechEdit::Lighting { light });
        let depths = |details: &LogitechDetails| details.depth.as_ref().map(|depth| depth.keys.clone());
        let deep = depths(now).unwrap_or_default();
        let before = depths(opened).unwrap_or_default().into_iter();
        let keys: Vec<KeyTravel> = before.filter(|one| !deep.contains(one)).collect();
        let depth = (!keys.is_empty()).then_some(LogitechEdit::Depth { keys });
        settings.chain(controls).chain(lighting).chain(depth).collect()
    }

    fn settings(&self) -> impl Iterator<Item = &DeviceSetting> {
        self.details.iter().flat_map(|details| &details.settings)
    }

    fn lighting(&self) -> Option<&DeviceLighting> {
        self.details.as_ref()?.lighting.as_ref()
    }

    fn controls(&self) -> impl Iterator<Item = &DeviceControl> {
        self.details.iter().flat_map(|details| &details.controls)
    }

    fn depths(&self) -> &[KeyTravel] {
        let depth = self.details.as_ref().and_then(|details| details.depth.as_ref());
        depth.map_or(&[], |depth| &depth.keys)
    }

    fn travel(&self) -> i32 {
        let depth = self.details.as_ref().and_then(|details| details.depth.as_ref());
        depth.map_or(0, |depth| depth.travel.into())
    }

    /// The depth every key answers at, in tenths of mm; 0: not the same for all.
    fn common_depth(&self) -> i32 {
        let mut depths = self.depths().iter().map(|one| one.press);
        let first = depths.next().unwrap_or(0);
        if depths.all(|other| other == first) {
            first.into()
        } else {
            0
        }
    }

    /// One of the keys G1, G2… does something: the keyboard then leaves them all to Rigsapp.
    fn game_keys_taken(&self) -> bool {
        self.controls()
            .any(|known| known.job.is_some() && game_key_of(known.control).is_some())
    }

    /// The control a key of its drawing is, in the set shown.
    fn control_of(&self, key: u8, set: u8) -> Option<u16> {
        self.controls()
            .map(|known| known.control)
            .find(|control| key_of(*control) == Some(key) && set_of(*control).is_none_or(|own| own == set))
    }

    fn job(&self, control: u16) -> Option<ControlJob> {
        let details = self.details.as_ref()?;
        let known = details.controls.iter().find(|known| known.control == control)?;
        known.job.clone()
    }
}

/// A light of this kind, with what the page holds of it; `None`: the device's own, or a kind this
/// program does not know.
fn light_of(kind: &str, colour: Color, period: i32, brightness: i32, direction: &str) -> Option<DeviceLight> {
    let color = hex_of(colour);
    let period_ms = u16::try_from(period).ok()?;
    let brightness = u8::try_from(brightness.clamp(1, 100)).ok()?;
    Some(match kind {
        "off" => DeviceLight::Off,
        "fixed" => DeviceLight::Fixed {
            color,
            keys: std::collections::BTreeMap::new(),
        },
        "breathing" => DeviceLight::Breathing {
            color,
            period_ms,
            brightness,
        },
        "cycle" => DeviceLight::Cycle { period_ms, brightness },
        "wave" => DeviceLight::Wave {
            period_ms,
            brightness,
            direction: direction.to_owned(),
        },
        "ripple" => DeviceLight::Ripple { color },
        "reactive" => DeviceLight::Reactive { color },
        "starlight" => DeviceLight::Starlight { color },
        _ => return None,
    })
}

/// What the page shows of the lights, but for the keys chosen.
fn light_card(lighting: &DeviceLighting) -> DeviceLightCard {
    let mut card = DeviceLightCard {
        present: true,
        effect: lighting.light.as_ref().map_or("own", DeviceLight::kind).into(),
        effects: ModelRc::new(VecModel::from(crate::shared(&lighting.effects))),
        colour: DEFAULT_COLOUR,
        period: DEFAULT_PERIOD_MS,
        brightness: 100,
        direction: "right".into(),
        paced: lighting.paced,
        ..DeviceLightCard::default()
    };
    match &lighting.light {
        Some(
            DeviceLight::Fixed { color, .. }
            | DeviceLight::Ripple { color }
            | DeviceLight::Reactive { color }
            | DeviceLight::Starlight { color },
        ) => card.colour = colour_of(color),
        Some(DeviceLight::Breathing {
            color,
            period_ms,
            brightness,
        }) => {
            card.colour = colour_of(color);
            (card.period, card.brightness) = ((*period_ms).into(), (*brightness).into());
        }
        Some(DeviceLight::Cycle { period_ms, brightness }) => {
            (card.period, card.brightness) = ((*period_ms).into(), (*brightness).into());
        }
        Some(DeviceLight::Wave {
            period_ms,
            brightness,
            direction,
        }) => {
            (card.period, card.brightness) = ((*period_ms).into(), (*brightness).into());
            card.direction = direction.as_str().into();
        }
        Some(DeviceLight::Off | DeviceLight::Unknown) | None => {}
    }
    card
}

/// The colours an effect gives the keys drawn, `ms` after it began. Those of a colour stay.
fn light_keys(keys: &mut [KeyCap], card: &DeviceLightCard, ms: u64) {
    if card.effect == "fixed" {
        return;
    }
    let turn = if card.paced { card.period.max(1000) as u64 } else { 0 };
    let (across, down) = (card.width.max(1.0), card.height.max(1.0));
    let (columns, rows) = (across.ceil() as usize * 2, down.ceil() as usize * 2);
    let Some(picture) =
        crate::effect_art::on_keys(&card.effect, card.colour, &card.direction, (columns, rows), ms, turn)
    else {
        return;
    };
    let bright = if card.paced {
        card.brightness as f32 / 100.0
    } else {
        1.0
    };
    for cap in keys {
        let at = |place: f32, of: f32, count: usize| ((place / of * count as f32) as usize).min(count - 1);
        let column = at(cap.x + cap.w / 2.0, across, columns);
        let row = at(cap.y + cap.h / 2.0, down, rows);
        let [red, green, blue] = picture[row * columns + column].map(|part| (f32::from(part) * bright) as u8);
        (cap.colour, cap.lit) = (Color::from_rgb_u8(red, green, blue), true);
    }
}

/// How high the curve through `gains` is at `along` (0 to 1), each gain in the middle of its column.
fn height_at(gains: &[f32], along: f32) -> Option<f32> {
    let last = gains.len().checked_sub(1)?;
    let place = (along * gains.len() as f32 - 0.5).clamp(0.0, last as f32);
    let (from, part) = (place as usize, place.fract());
    let soft = part * part * (3.0 - 2.0 * part);
    let (a, b) = (gains.get(from)?, gains.get((from + 1).min(last))?);
    Some(a + (b - a) * soft)
}

/// What the rows are at, 0 to 1 of their own travel; the view follows them.
fn gains_of(rows: &ModelRc<DeviceSettingRow>) -> Vec<f32> {
    rows.model_tracker().track_row_count_changes();
    let rows = (0..rows.row_count()).filter_map(|at| rows.row_data_tracked(at));
    rows.map(|row| (row.value - row.minimum) as f32 / (row.maximum - row.minimum).max(1) as f32)
        .collect()
}

/// The curve through the bands of a headset's own equalizer, in a view of `across` by `down`: each in the
/// middle of its column.
fn bands_curve(gains: &[f32], across: f32, down: f32, filled: bool) -> String {
    use std::fmt::Write;

    const STEPS: u8 = 96;
    let mut path = String::new();
    for step in 0..=STEPS {
        let along = f32::from(step) / f32::from(STEPS);
        let Some(height) = height_at(gains, along) else {
            return path;
        };
        let y = down * (1.0 - height).clamp(0.02, 0.98);
        let letter = if step == 0 { 'M' } else { 'L' };
        let _ = write!(path, "{letter}{:.1} {y:.1}", along * across);
    }
    if filled {
        let middle = down / 2.0;
        let _ = write!(path, "L{across:.1} {middle:.1}L0 {middle:.1}Z");
    }
    path
}

/// The part of a job each way stands for.
fn part<'a>(job: &'a mut ControlJob, way: &str) -> &'a mut Option<ButtonAction> {
    match way {
        "up" => &mut job.up,
        "down" => &mut job.down,
        "left" => &mut job.left,
        "right" => &mut job.right,
        _ => &mut job.press,
    }
}

/// What one part of a job is: its ready-made name, or its action.
fn told(job: Option<&ControlJob>, way: &str, names: &KeyNames) -> (&'static str, crate::MouseAction) {
    let action = job.and_then(|job| part(&mut job.clone(), way).clone());
    match (&action, job) {
        // Its own work, unless it does something else when moved: it is then the program's.
        (None, None) => ("own", crate::MouseAction::default()),
        (None, Some(_)) => ("nothing", crate::MouseAction::default()),
        (Some(action), _) => (name_of(action, names), action_view(Some(action), names)),
    }
}

const NO_JOB: ControlJob = ControlJob {
    press: None,
    up: None,
    down: None,
    left: None,
    right: None,
};

/// The pages of the Logitech devices, kept by the controller.
#[derive(Default)]
pub struct LogitechPages {
    /// The page's device.
    page: LogitechView,
    /// What the mouse page's mouse keeps outside its profiles.
    mouse: LogitechView,
    /// The failed write last told, by device: opening its page again is no news.
    told: HashMap<String, String>,
    /// The button chosen, and which of its moves.
    control: Option<u16>,
    way: String,
    /// Which of M1, M2 and M3 the page shows the keys G1, G2… of.
    set: u8,
    /// The keyboard drawn with its colours, and the keys chosen on it.
    board: KeyboardView,
    chosen: Chosen,
    /// How far its effect has gone on the drawing, in ms.
    light_time: u64,
    /// The colours shown before an effect: they come back with "Colours".
    colours: Option<DeviceLight>,
    /// The keyboard drawn to set its keys one by one, and those chosen on it.
    key_board: KeyboardView,
    key_board_chosen: Chosen,
    board_keys: Rc<VecModel<KeyCap>>,
    board_groups: Rc<VecModel<KeyCapGroup>>,
    keys: Rc<VecModel<KeyCap>>,
    groups: Rc<VecModel<KeyCapGroup>>,
    /// One list for each [`Place`], and those of the rarer settings.
    sections: [Rc<VecModel<DeviceSettingRow>>; PLACES],
    rest: [Rc<VecModel<DeviceSettingRow>>; PLACES],
    equalizer: Rc<VecModel<DeviceSettingRow>>,
    speed_curve: Rc<VecModel<DeviceSettingRow>>,
    speed_kind: Rc<VecModel<DeviceSettingRow>>,
    /// The controllers with settings of their own, and what the buttons of the one shown do.
    pads: Rc<VecModel<OwnPadName>>,
    pad_tiles: Rc<VecModel<PadTile>>,
    pad_at: Rc<VecModel<i32>>,
    pad_loose: Rc<VecModel<i32>>,
    pad_sides: [Rc<VecModel<DeviceSettingRow>>; SIDED.len() * 2],
    pad_zones: Rc<VecModel<i32>>,
    pad_values: Rc<VecModel<DeviceSettingRow>>,
    pad_uneven: Rc<VecModel<bool>>,
    pad_buttons: Rc<VecModel<DeviceSettingRow>>,
    /// The controller chosen, by its key; none: the first one.
    pad: Option<String>,
    /// The name of the controller chosen among all those plugged in; none: the first one.
    tile: Option<String>,
    /// The controllers page shows what Rigsapp does for the games instead.
    through_rigsapp: bool,
    /// The sections each controller has had since it was read, one bit for each [`Place`].
    pad_sections: RefCell<HashMap<String, i32>>,
    controls: Rc<VecModel<DeviceControlRow>>,
    /// What the buttons of a mouse that keeps them itself can do.
    jobs: Rc<VecModel<SharedString>>,
    buttons: Rc<VecModel<MouseButtonRow>>,
    /// Their outlines on the drawing from above and on the side one.
    shapes: [Rc<VecModel<SharedString>>; 2],
    /// One list for each [`Place`]; the mouse page shows five of them.
    mouse_settings: [Rc<VecModel<DeviceSettingRow>>; PLACES],
}

impl LogitechPages {
    pub fn bind(&self, window: &crate::AppWindow) {
        let editor = window.global::<LogitechEditor>();
        let lists = |lists: &[Rc<VecModel<DeviceSettingRow>>]| {
            let lists: Vec<_> = lists.iter().map(|list| ModelRc::from(list.clone())).collect();
            ModelRc::new(VecModel::from(lists))
        };
        editor.set_sections(lists(&self.sections));
        editor.set_rest(lists(&self.rest));
        editor.set_own_jobs(ModelRc::from(self.jobs.clone()));
        editor.set_equalizer(ModelRc::from(self.equalizer.clone()));
        editor.set_speed_curve(ModelRc::from(self.speed_curve.clone()));
        editor.set_speed_kind(ModelRc::from(self.speed_kind.clone()));
        editor.set_pads(ModelRc::from(self.pads.clone()));
        editor.set_pad_buttons(ModelRc::from(self.pad_buttons.clone()));
        editor.set_pad_tiles(ModelRc::from(self.pad_tiles.clone()));
        editor.set_pad_at(ModelRc::from(self.pad_at.clone()));
        editor.set_pad_loose(ModelRc::from(self.pad_loose.clone()));
        editor.set_pad_sides(lists(&self.pad_sides));
        editor.set_pad_zones(ModelRc::from(self.pad_zones.clone()));
        editor.set_pad_values(ModelRc::from(self.pad_values.clone()));
        editor.set_pad_uneven(ModelRc::from(self.pad_uneven.clone()));
        editor.set_controls(ModelRc::from(self.controls.clone()));
        editor.set_buttons(ModelRc::from(self.buttons.clone()));
        editor.set_top_shapes(ModelRc::from(self.shapes[0].clone()));
        editor.set_left_shapes(ModelRc::from(self.shapes[1].clone()));
        editor.set_keys(ModelRc::from(self.keys.clone()));
        editor.set_groups(ModelRc::from(self.groups.clone()));
        editor.set_board_keys(ModelRc::from(self.board_keys.clone()));
        editor.set_board_groups(ModelRc::from(self.board_groups.clone()));
        let list = |section: Place| ModelRc::from(self.mouse_settings[section as usize].clone());
        editor.set_mouse_speed(list(Place::Speed));
        editor.set_mouse_clicks(list(Place::Clicks));
        editor.set_mouse_lights(list(Place::Lights));
        editor.set_mouse_battery(list(Place::Battery));
        editor.set_mouse_memory(list(Place::Device));
    }

    /// The view a row or an answer belongs to.
    fn view(&mut self, key: &str) -> Option<&mut LogitechView> {
        [&mut self.page, &mut self.mouse]
            .into_iter()
            .find(|view| !view.key.is_empty() && view.key == key)
    }

    /// `Some`: a change to this device was refused (why), and the user does not know yet.
    fn receive(&mut self, key: &str, request: &RequestBody, reply: ReplyBody) -> Option<String> {
        let view = self.view(key)?;
        let refused = view.receive(request, reply);
        let not_written = view.details.as_ref().and_then(|details| details.not_written.clone());
        let before = match not_written {
            Some(error) => self.told.insert(key.to_owned(), error),
            None => self.told.remove(key),
        };
        refused.filter(|error| matches!(request, RequestBody::EditLogitech { .. }) || before.as_ref() != Some(error))
    }

    pub fn mouse_can_undo(&self) -> bool {
        !self.mouse.undo().is_empty()
    }
}

/// Under a key's label: its depth, R with Rapid Trigger, a dot when it does something else.
fn key_note(depth: Option<&KeyTravel>, changed: bool, french: bool) -> String {
    let mut note = depth.map_or_else(String::new, |one| {
        let point = if french { ',' } else { '.' };
        let rapid = if one.rapid > 0 { " R" } else { "" };
        format!("{}{point}{}{rapid}", one.press / 10, one.press % 10)
    });
    if changed {
        note.push('•');
    }
    note
}

impl LogitechPages {
    /// The keys of the page's keyboard that can be set one by one; `None`: there are none.
    fn settable_keys(&self) -> Option<DeviceLighting> {
        let depths = self.page.depths().iter().map(|one| one.key);
        let controls = self.page.controls().map(|known| known.control);
        let keys: BTreeSet<u8> = controls.filter_map(key_of).chain(depths).collect();
        (!keys.is_empty()).then(|| DeviceLighting {
            effects: Vec::new(),
            paced: false,
            keys: keys.into_iter().collect(),
            country: self.page.lighting().and_then(|lighting| lighting.country),
            light: None,
        })
    }

    /// The depths of the keys chosen, or of all when none is.
    fn chosen_depths(&self) -> impl Iterator<Item = &KeyTravel> {
        let chosen = &self.key_board_chosen;
        self.page
            .depths()
            .iter()
            .filter(|one| chosen.is_empty() || chosen.contains(&one.key.to_string()))
    }
}

impl Controller {
    /// The device a page is about; on the controllers page, the controller chosen.
    pub(crate) fn logitech_shown(&self, page: i32) -> Option<&LogitechDevice> {
        if page != gamepad_page::PAGE {
            return self.home.logitech_device(page);
        }
        if self.logitech.through_rigsapp {
            return None;
        }
        let tiles = self.home.pad_tiles();
        let tile = tiles.get(self.pad_tile(&tiles))?;
        let places = [tile.own, tile.forgets].map(|place| usize::try_from(place).ok());
        let pads = || (places.iter().flatten()).filter_map(|place| self.home.pads().nth(*place));
        pads()
            .find(|device| Some(&device.key) == self.logitech.pad.as_ref())
            .or_else(|| pads().next())
    }

    fn pad_tile(&self, tiles: &[PadTile]) -> usize {
        let chosen = |tile: &PadTile| Some(tile.gear.device.as_str()) == self.logitech.tile.as_deref();
        tiles.iter().position(chosen).unwrap_or(0)
    }

    fn choose_pad(&mut self, index: i32) {
        self.logitech.through_rigsapp = index < 0;
        if let Ok(place) = usize::try_from(index) {
            self.logitech.pad = self.home.pads().nth(place).map(|device| device.key.clone());
            let tiles = self.home.pad_tiles();
            let tile = tiles.iter().find(|tile| [tile.own, tile.forgets].contains(&index));
            self.logitech.tile = tile.map(|tile| tile.gear.device.to_string());
        }
        self.open_logitech_page(gamepad_page::PAGE);
    }

    /// Another controller, shown the same way when it has settings of its own.
    fn choose_pad_tile(&mut self, index: i32) {
        let tiles = self.home.pad_tiles();
        if let Some(tile) = usize::try_from(index).ok().and_then(|index| tiles.get(index)) {
            self.logitech.tile = Some(tile.gear.device.to_string());
            self.open_logitech_page(gamepad_page::PAGE);
        }
    }

    /// What the page of a controller's own settings shows besides its lists.
    fn show_pad_settings(&self, editor: &LogitechEditor<'_>, settings: &mut SortedRows) {
        let pages = &self.logitech;
        let summary = pad_settings::summary(&settings.first);
        sync_rows(&pages.pad_values, summary.values);
        set_if_changed(&pages.pad_uneven, summary.uneven);
        set_if_changed(
            &pages.pad_zones,
            pad_settings::zones(&settings.first[Place::Sticks as usize]),
        );
        for (lists, place) in pages.pad_sides.chunks(2).zip(SIDED) {
            let sides = pad_settings::take_sides(&mut settings.first[place as usize]);
            for (list, rows) in lists.iter().zip(sides) {
                show_rows(list, rows);
            }
        }
        let (at, loose) = pad_settings::places(&settings.buttons, self.pad_shows_under());
        set_if_changed(&pages.pad_at, at);
        set_if_changed(&pages.pad_loose, loose);
        let count = settings.buttons.len();
        if usize::try_from(editor.get_pad_button()).is_ok_and(|chosen| chosen < count) {
            return;
        }
        // One that does something else says best what the page is for.
        let changed = settings.buttons.iter().position(|row| row.value != 0);
        let first = changed.or((count > 0).then_some(0));
        editor.set_pad_button(first.and_then(|row| i32::try_from(row).ok()).unwrap_or(-1));
    }

    /// The drawing of the controller chosen shows the buttons that are under it.
    fn pad_shows_under(&self) -> bool {
        let tiles = self.home.pad_tiles();
        let tile = tiles.get(self.pad_tile(&tiles));
        tile.is_some_and(|tile| crate::pad_places::shows_under(&tile.gear.model))
    }

    /// The controllers that have settings of their own, on the page of all of them.
    fn show_pads(&self, editor: &LogitechEditor<'_>) {
        let names = self.home.pads().map(|device| {
            let twice = self.home.pads().filter(|other| other.name == device.name).count() > 1;
            OwnPadName {
                name: device.name.as_str().into(),
                part: match device.key.starts_with(FORGETFUL_PADS) {
                    _ if !twice => "",
                    true => "lights",
                    false => "profiles",
                }
                .into(),
            }
        });
        set_if_changed(&self.logitech.pads, names.collect());
        let shown = self.logitech_shown(gamepad_page::PAGE).map(|device| &device.key);
        let place = self.home.pads().position(|device| Some(&device.key) == shown);
        editor.set_pad(place.and_then(|place| i32::try_from(place).ok()).unwrap_or(-1));
        let tiles = self.home.pad_tiles();
        editor.set_pad_tile(i32::try_from(self.pad_tile(&tiles)).unwrap_or(0));
        sync_rows(&self.logitech.pad_tiles, tiles);
    }

    /// The sections that the settings of the controller chosen fill, whichever of them shows.
    /// Before they are read, those such a controller usually has.
    fn show_pad_sections(&self, editor: &LogitechEditor<'_>) {
        let tiles = self.home.pad_tiles();
        let tile = tiles.get(self.pad_tile(&tiles));
        let usual = |places: &[Place]| places.iter().fold(0, |all, place| all | 1 << *place as usize);
        let sections = |place: Option<i32>, usual: i32| {
            let device = place
                .and_then(|place| usize::try_from(place).ok())
                .and_then(|place| self.home.pads().nth(place));
            device.map_or(0, |device| {
                self.logitech
                    .pad_sections
                    .borrow()
                    .get(&device.key)
                    .copied()
                    .unwrap_or(usual)
            })
        };
        editor.set_pad_own(sections(
            tile.map(|tile| tile.own),
            usual(&[Place::Buttons, Place::Sticks, Place::Triggers]),
        ));
        editor.set_pad_forgets(sections(
            tile.map(|tile| tile.forgets),
            usual(&[Place::Lights, Place::Triggers, Place::Vibration]),
        ));
    }

    /// The device of a page of these, as the user knows it.
    pub(crate) fn device_of_page(&self) -> Option<String> {
        let device = self.logitech_shown(self.levels_view.page)?;
        Some(format!("{} {}", device.maker, device.name))
    }

    /// The controller chosen on its page.
    pub(crate) fn pad_shown(&self) -> Option<String> {
        let tiles = self.home.pad_tiles();
        let tile = tiles.get(self.pad_tile(&tiles))?;
        Some(tile.gear.device.to_string())
    }

    /// What Rigsapp does with controllers for the games.
    pub(crate) fn pad_through_rigsapp(&mut self) {
        self.choose_pad(-1);
    }

    pub(crate) fn settings_of_page(&self) -> impl Iterator<Item = &DeviceSetting> {
        self.logitech.page.settings()
    }

    /// The settings the controller shown keeps itself; `None`: what is shown is what Rigsapp
    /// gives to games, or this one is not read yet.
    pub(crate) fn own_pad_settings(&self) -> Option<impl Iterator<Item = &DeviceSetting>> {
        let device = self.logitech_shown(gamepad_page::PAGE)?;
        (device.key == self.logitech.page.key).then(|| self.logitech.page.settings())
    }

    pub(crate) fn set_own_pad(&mut self, setting: &str, value: i32) {
        self.set_device_setting("page", setting, SettingValue::Number(value));
    }

    /// The keys the keyboard of the page says it has; `None`: it does not say.
    pub(crate) fn keys_of_page(&self) -> Option<DeviceLighting> {
        let lights = self.logitech.page.lighting().filter(|lighting| {
            let letters = lighting.keys.iter().filter(|key| (1..=26).contains(*key));
            letters.count() == 26
        });
        lights.cloned().or_else(|| {
            let keys = self.logitech.settable_keys()?;
            (1..=26).all(|key| keys.keys.contains(&key)).then_some(keys)
        })
    }

    /// Whether this key does something else than its own work.
    pub(crate) fn key_has_job(&self, key: u8) -> bool {
        let page = &self.logitech.page;
        page.control_of(key, self.logitech.set)
            .is_some_and(|control| page.job(control).is_some())
    }

    /// A page of these opens.
    pub(crate) fn open_logitech_page(&mut self, page: i32) {
        let device = self.logitech_shown(page);
        let key = device.map(|device| device.key.clone()).unwrap_or_default();
        self.logitech.page = LogitechView::of(&key);
        if let Some(window) = self.window.upgrade() {
            window.global::<LogitechEditor>().set_pad_button(-1);
        }
        self.logitech.control = None;
        self.logitech.way.clear();
        self.logitech.set = 1;
        self.logitech.chosen.clear();
        self.logitech.key_board_chosen.clear();
        self.logitech.colours = None;
        self.read_logitech();
        self.show_logitech();
    }

    /// The mouse page opens, or shows another mouse.
    pub(crate) fn open_mouse_options(&mut self) {
        let key = self.home.logitech_of_mouse().unwrap_or_default().to_owned();
        self.logitech.mouse = LogitechView::of(&key);
        self.read_logitech();
        self.show_logitech();
    }

    pub(crate) fn forget_logitech(&mut self) {
        self.logitech.page = LogitechView::default();
        self.logitech.mouse = LogitechView::default();
        self.show_logitech();
    }

    /// The service's state changed while such a page, or the mouse page, shows. `changed`:
    /// settings may have.
    pub(crate) fn follow_logitech(&mut self, changed: bool) {
        let mouse = self.home.logitech_of_mouse().unwrap_or_default().to_owned();
        if self.levels_view.page == crate::MOUSE_PAGE && mouse != self.logitech.mouse.key {
            self.open_mouse_options();
        } else if self.levels_view.page == gamepad_page::PAGE
            && self
                .logitech_shown(gamepad_page::PAGE)
                .map_or("", |device| device.key.as_str())
                != self.logitech.page.key
        {
            self.open_logitech_page(gamepad_page::PAGE);
        } else if changed {
            self.read_logitech();
        }
        self.show_logitech();
    }

    fn read_logitech(&self) {
        let view = if self.levels_view.page == crate::MOUSE_PAGE {
            &self.logitech.mouse
        } else {
            &self.logitech.page
        };
        if !view.key.is_empty() {
            self.studio(RequestBody::Logitech { key: view.key.clone() });
        }
    }

    pub(crate) fn logitech_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        let (RequestBody::Logitech { key } | RequestBody::EditLogitech { key, .. }) = request else {
            return;
        };
        let refused = self.logitech.receive(key, request, reply);
        if let Some(error) = refused {
            if let Some(window) = self.window.upgrade() {
                self.show_notice(&window, NoticeKind::DeviceFailed, "", vec![error]);
            }
            // The page shows what was asked: back to what is.
            self.read_logitech();
        }
        self.show_logitech();
    }

    fn edit_logitech(&mut self, key: &str, edit: LogitechEdit) {
        if let Some(view) = self.logitech.view(key)
            && view.show_ahead(&edit)
        {
            view.pending = Some(edit.clone());
            let key = key.to_owned();
            self.studio(RequestBody::EditLogitech { key, edit });
        }
        // Also when nothing changes: a switch the user moved goes back.
        self.show_logitech();
    }

    /// A row of the page, or of the mouse page, is given a value.
    fn set_device_setting(&mut self, from: &str, setting: &str, value: SettingValue) {
        let setting = setting.to_owned();
        let key = match from {
            "profile" => {
                if let SettingValue::Number(value) = value {
                    self.edit_mouse(MouseEdit::Setting { setting, value });
                }
                return;
            }
            "options" => self.logitech.mouse.key.clone(),
            _ => self.logitech.page.key.clone(),
        };
        self.edit_logitech(&key, LogitechEdit::Setting { setting, value });
    }

    fn type_device_colour(&mut self, from: &str, setting: &str, text: &str) {
        let Some(color) = self.typed_colour(text) else {
            return;
        };
        let view = if from == "options" {
            &self.logitech.mouse
        } else {
            &self.logitech.page
        };
        let shown = view.settings().find(|known| known.setting == setting);
        let Some(SettingKind::Light { effect, .. }) = shown.map(|known| &known.kind) else {
            return;
        };
        let effect = match effect.clone() {
            LightingEffect::Breathing {
                period_ms, brightness, ..
            } => LightingEffect::Breathing {
                color,
                period_ms,
                brightness,
            },
            _ => LightingEffect::Fixed { color },
        };
        self.set_device_setting(from, setting, SettingValue::Light(effect));
    }

    fn choose_control(&mut self, control: i32) {
        self.capture = None;
        self.logitech.control = u16::try_from(control).ok();
        self.logitech.way = if self.logitech.control == Some(THUMB_WHEEL) {
            "right"
        } else {
            "press"
        }
        .to_owned();
        self.show_logitech();
    }

    /// The keys G1, G2… as M1, M2 or M3 sets them; the one chosen stays chosen.
    fn choose_key_set(&mut self, set: i32) {
        self.capture = None;
        self.logitech.set = u8::try_from(set).map_or(1, |set| set.clamp(1, GAME_KEY_SETS));
        let key = self.logitech.control.and_then(game_key_of);
        if let Some((_, key)) = key {
            self.logitech.control = Some(game_key(self.logitech.set, key));
        }
        // The same key or button on the other layer.
        if let Some(control) = self
            .logitech
            .control
            .filter(|control| (KEPT_KEYS..STEELSERIES_BUTTONS).contains(control))
        {
            let layer = if set == 1 { KEPT_KEYS } else { KEPT_FN_KEYS };
            self.logitech.control = Some(layer + control % 0x100);
        }
        if let Some(control) = self
            .logitech
            .control
            .filter(|control| (RAZER_BUTTONS..RAZER_KEYS).contains(control))
        {
            let layer = if set == 1 { RAZER_BUTTONS } else { RAZER_HYPERSHIFT };
            self.logitech.control = Some(layer + control % 0x1000);
        }
        self.show_logitech();
    }

    fn set_device_light(&mut self, light: Option<DeviceLight>) {
        let before = self
            .logitech
            .page
            .lighting()
            .and_then(|lighting| lighting.light.clone());
        if let Some(colours @ DeviceLight::Fixed { .. }) = before {
            self.logitech.colours = Some(colours);
        }
        let key = self.logitech.page.key.clone();
        self.edit_logitech(&key, LogitechEdit::Lighting { light });
    }

    fn choose_light(&mut self, light: Option<DeviceLight>) {
        let fixed = matches!(light, Some(DeviceLight::Fixed { .. }));
        let shown = self
            .logitech
            .page
            .lighting()
            .and_then(|lighting| lighting.light.as_ref());
        if fixed && matches!(shown, Some(DeviceLight::Fixed { .. })) {
            return;
        }
        let light = self.logitech.colours.clone().filter(|_| fixed).or(light);
        self.set_device_light(light);
    }

    /// A colour for the keys chosen, or for everything.
    fn colour_keys(&mut self, color: &str) {
        let Some(lighting) = self.logitech.page.lighting() else {
            return;
        };
        let chosen = &self.logitech.chosen;
        let every_key = self
            .logitech
            .board
            .group_keys("")
            .iter()
            .all(|key| chosen.contains(key));
        let keys: Vec<u8> = chosen.iter().filter_map(|key| key.parse().ok()).collect();
        let light = painted(lighting, &keys, every_key, color);
        self.set_device_light(Some(light));
    }

    fn choose_keys(&mut self, keys: Vec<String>, adding: bool) {
        choose(&mut self.logitech.chosen, keys, adding);
        self.show_logitech();
    }

    fn choose_board_keys(&mut self, keys: Vec<String>, adding: bool) {
        self.capture = None;
        choose(&mut self.logitech.key_board_chosen, keys, adding);
        // What a key does is chosen for one at a time.
        let mut chosen = self.logitech.key_board_chosen.iter();
        let one = chosen.next().filter(|_| chosen.next().is_none());
        let one = one.and_then(|key| key.parse::<u8>().ok());
        self.logitech.control = one.and_then(|key| self.logitech.page.control_of(key, self.logitech.set));
        "press".clone_into(&mut self.logitech.way);
        self.show_logitech();
    }

    fn set_key_depth(&mut self, press: i32, rapid: i32) {
        let (Ok(press), Ok(rapid)) = (u8::try_from(press), u8::try_from(rapid)) else {
            return;
        };
        let keys: Vec<KeyTravel> = self
            .logitech
            .chosen_depths()
            .map(|one| KeyTravel { press, rapid, ..*one })
            .collect();
        if !keys.is_empty() {
            let key = self.logitech.page.key.clone();
            self.edit_logitech(&key, LogitechEdit::Depth { keys });
        }
    }

    fn give_depths_back(&mut self) {
        let key = self.logitech.page.key.clone();
        self.edit_logitech(&key, LogitechEdit::Depth { keys: Vec::new() });
    }

    fn show_key_board(&mut self, window: &crate::AppWindow) {
        let french = window.global::<crate::MouseText>().get_french();
        let pages = &mut self.logitech;
        pages.key_board = board(pages.settable_keys().as_ref(), &self.key_names, french);
        let known = pages.key_board.group_keys("");
        pages.key_board_chosen.retain(|key| known.contains(key));
        let mut card = DeviceKeysCard::default();
        if let Some(details) = pages.key_board.details() {
            card.present = true;
            card.changes = pages.page.controls().any(|known| key_of(known.control).is_some());
            card.width = details.width.unwrap_or_default();
            card.height = details.height.unwrap_or_default();
            let of_keys = pages.key_board.card(true, false, &pages.key_board_chosen);
            (card.chosen, card.all_chosen) = (of_keys.chosen, of_keys.all_chosen);
            let one = details
                .keys
                .iter()
                .find(|key| pages.key_board_chosen.contains(&key.key));
            card.key_name = one
                .map_or("", |key| key.fr.as_deref().filter(|_| french).unwrap_or(&key.name))
                .into();
            let mut chosen = pages.chosen_depths().map(|one| (one.press, one.rapid));
            if let Some((press, rapid)) = chosen.next() {
                card.travel = pages.page.travel();
                (card.press, card.rapid) = (press.into(), rapid.into());
                card.mixed = chosen.any(|other| other != (press, rapid));
            }
        }
        let mapping = window.global::<LogitechEditor>().get_mapping();
        let mut keys = pages.key_board.keys(&pages.key_board_chosen);
        for cap in &mut keys {
            let Ok(key) = cap.key.parse::<u8>() else { continue };
            let depth = pages.page.depths().iter().find(|one| one.key == key);
            let changed = pages
                .page
                .control_of(key, pages.set)
                .is_some_and(|control| pages.page.job(control).is_some());
            if let Some(one) = depth {
                cap.hue = crate::view::setup::depth_hue(f32::from(one.press) / 10.0);
            }
            if mapping {
                (cap.hue, cap.colour) = Default::default();
                if changed {
                    (cap.hue, cap.colour) = (CHANGED, CHANGED);
                }
            } else if depth.is_some() {
                cap.colour = cap.hue;
            }
            cap.note = key_note(depth.filter(|_| !mapping), changed, french).into();
        }
        sync_rows(&pages.board_keys, keys);
        sync_rows(&pages.board_groups, pages.key_board.groups(&pages.key_board_chosen));
        window.global::<LogitechEditor>().set_board(card);
    }

    fn show_device_light(&mut self, window: &crate::AppWindow) {
        let french = window.global::<crate::MouseText>().get_french();
        let pages = &mut self.logitech;
        pages.board = board(pages.page.lighting(), &self.key_names, french);
        let known = pages.board.group_keys("");
        pages.chosen.retain(|key| known.contains(key));
        let mut card = pages.page.lighting().map(light_card).unwrap_or_default();
        if let Some(details) = pages.board.details() {
            card.keys = true;
            card.width = details.width.unwrap_or_default();
            card.height = details.height.unwrap_or_default();
            let of_keys = pages.board.card(true, false, &pages.chosen);
            card.chosen = of_keys.chosen;
            card.all_chosen = of_keys.all_chosen;
            card.mixed = of_keys.mixed && card.effect == "fixed";
            if card.chosen > 0 && card.effect == "fixed" {
                card.colour = of_keys.colour;
            }
        }
        let editor = window.global::<LogitechEditor>();
        // The list of effects is the same while the device is.
        let before = editor.get_light();
        if before.effects.iter().eq(card.effects.iter()) {
            card.effects = before.effects;
        }
        let mut keys = pages.board.keys(&pages.chosen);
        light_keys(&mut keys, &card, pages.light_time);
        sync_rows(&pages.keys, keys);
        sync_rows(&pages.groups, pages.board.groups(&pages.chosen));
        editor.set_light(card);
    }

    /// The first button is there to start with; a keyboard's keys are chosen on its drawing.
    fn start_with_a_button(&mut self) {
        let device = self.logitech_shown(self.levels_view.page);
        let kind = crate::view::gear::kind_of(device.and_then(|device| device.kind.as_deref()));
        let on_keys = kind == "gamepad"
            || self
                .logitech
                .page
                .controls()
                .any(|known| key_of(known.control).is_some());
        let pages = &mut self.logitech;
        if pages.control.is_some() || on_keys {
            return;
        }
        let first = pages.page.controls().next().map(|known| known.control);
        pages.control = first;
        pages.way = if first == Some(THUMB_WHEEL) { "right" } else { "press" }.to_owned();
    }

    /// The effect goes on, on the drawing.
    fn play_device_light(&mut self, ms: i32) {
        let Some(window) = self.window.upgrade() else { return };
        let pages = &mut self.logitech;
        pages.light_time = (pages.light_time + u64::try_from(ms).unwrap_or(0)) % 86_400_000;
        let card = window.global::<LogitechEditor>().get_light();
        let mut keys: Vec<KeyCap> = pages.keys.iter().collect();
        light_keys(&mut keys, &card, pages.light_time);
        sync_rows(&pages.keys, keys);
    }

    fn choose_way(&mut self, way: &str) {
        self.capture = None;
        way.clone_into(&mut self.logitech.way);
        self.show_logitech();
    }

    fn set_control_job(&mut self, job: Option<ControlJob>) {
        self.capture = None;
        if let Some(control) = self.logitech.control {
            let key = self.logitech.page.key.clone();
            self.edit_logitech(&key, LogitechEdit::Control { control, job });
        }
    }

    /// The chosen button does this, the way shown.
    fn give_to_control(&mut self, action: Option<ButtonAction>) {
        let Some(control) = self.logitech.control else { return };
        let mut job = self.logitech.page.job(control).unwrap_or_default();
        *part(&mut job, &self.logitech.way) = action;
        self.set_control_job((!job.is_empty()).then_some(job));
    }

    fn set_ready_made_job(&mut self, name: &str) {
        match name {
            "own" => self.set_control_job(None),
            "nothing" => self.give_to_control(Some(ButtonAction::Disabled)),
            "desktops" => self.set_control_job(Some(desktops(&self.key_names))),
            other => {
                if let Some(action) = ready_made(other, &self.key_names) {
                    self.give_to_control(Some(action));
                }
            }
        }
    }

    fn capture_for_control(&mut self, on: bool) {
        self.capture = (on && self.logitech.control.is_some()).then(Capture::default);
        self.show_logitech();
    }

    pub(crate) fn key_for_control(&mut self, captured: Captured) {
        self.capture = None;
        match captured {
            Captured::Key { usage, modifiers } => self.give_to_control(Some(ButtonAction::Key { usage, modifiers })),
            Captured::Cancelled => self.show_logitech(),
        }
    }

    fn undo_logitech(&mut self) {
        self.capture = None;
        let key = self.logitech.page.key.clone();
        for edit in self.logitech.page.undo() {
            self.edit_logitech(&key, edit);
        }
        self.undo_headset_sound();
    }

    /// `sound`: what the PC does to a headset's sound was changed.
    pub(crate) fn show_logitech_undo(&self, window: &crate::AppWindow, sound: bool) {
        let editor = window.global::<LogitechEditor>();
        let mut card = editor.get_card();
        card.can_undo = sound || !self.logitech.page.undo().is_empty();
        editor.set_card(card);
    }

    pub(crate) fn undo_mouse_options(&mut self) {
        let key = self.logitech.mouse.key.clone();
        for edit in self.logitech.mouse.undo() {
            self.edit_logitech(&key, edit);
        }
    }

    /// Everything these pages show, and what the mouse page adds.
    pub(crate) fn show_logitech(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.start_with_a_button();
        self.show_device_light(&window);
        self.show_key_board(&window);
        let editor = window.global::<LogitechEditor>();
        let pages = &self.logitech;
        self.show_pads(&editor);
        let device = self.logitech_shown(self.levels_view.page);
        let kind = crate::view::gear::kind_of(device.and_then(|device| device.kind.as_deref()));
        let settings = pages.page.settings().map(|setting| ("device", setting));
        let own_lights = pages.page.lighting().is_some();
        let mut settings = sorted(kind, own_lights, settings);
        let mut read = None;
        if kind == "gamepad" {
            let held = |place: &usize| !(settings.first[*place].is_empty() && settings.rest[*place].is_empty());
            let buttons = i32::from(!settings.buttons.is_empty());
            let sections = (0..PLACES).filter(held).fold(buttons, |all, place| all | 1 << place);
            read = (sections != 0).then(|| (pages.page.key.clone(), sections));
            self.show_pad_settings(&editor, &mut settings);
        }
        let lights = &settings.first[Place::Lights as usize];
        editor.set_dims(lights.iter().any(|row| row.family == "brightness"));
        for (list, rows) in pages.sections.iter().zip(settings.first) {
            show_rows(list, rows);
        }
        for (list, rows) in pages.rest.iter().zip(settings.rest) {
            show_rows(list, rows);
        }
        let mut own = pages.page.settings();
        let holds = |setting: &str| setting.starts_with("disable-windows") || setting.starts_with("game-mode");
        editor.set_blocks_windows(pages.page.settings().any(|setting| holds(&setting.setting)));
        editor.set_own_equalizer(own.any(|setting| setting.setting.starts_with(EQUALIZER)));
        show_rows(&pages.equalizer, settings.equalizer);
        show_rows(&pages.speed_curve, settings.speed_curve);
        show_rows(&pages.speed_kind, settings.speed_kind);
        // 0: as on a new controller, whatever the maker.
        let own = settings.buttons.iter().filter(|row| row.value == 0).count();
        let changed_buttons = settings.buttons.len() - own;
        show_rows(&pages.pad_buttons, settings.buttons);

        let taken = pages.page.game_keys_taken();
        // A key G without a job does nothing once another one has one.
        let told_of = |known: &DeviceControl, way: &str| {
            let idle = taken && known.job.is_none() && game_key_of(known.control).is_some();
            told(known.job.as_ref().or(idle.then_some(&NO_JOB)), way, &self.key_names)
        };
        // The keys of a keyboard are chosen on its drawing.
        let shown = pages.page.controls().filter(|known| {
            key_of(known.control).is_none() && set_of(known.control).is_none_or(|set| set == pages.set)
        });
        let shown = shown.map(|known| {
            let wheel = known.control == THUMB_WHEEL;
            let (job, action) = told_of(known, if wheel { "right" } else { "press" });
            DeviceControlRow {
                control: known.control.into(),
                job: job.into(),
                action,
                moves: !wheel && known.job.as_ref().is_some_and(ControlJob::has_gestures),
            }
        });
        let shown: Vec<DeviceControlRow> = shown.collect();
        let map = match device {
            Some(device) if kind == "mouse" => button_map(&format!("{} {}", device.maker, device.name), &shown),
            _ => ButtonMap::default(),
        };
        sync_rows(&pages.controls, shown);
        for (view, model) in ["top", "left"].into_iter().zip(&pages.shapes) {
            // One per button, in the same order; nothing for those of the other drawing.
            let paths = map.rows.iter().map(|row| match row.view == view {
                true => row.shape.clone(),
                false => SharedString::default(),
            });
            set_if_changed(model, paths.collect());
        }
        sync_rows(&pages.buttons, map.rows);
        let chosen = pages.page.controls().find(|known| Some(known.control) == pages.control);
        let (job, action) = chosen.map_or_else(
            || ("own", crate::MouseAction::default()),
            |known| told_of(known, &pages.way),
        );
        let details = pages.page.details.iter();
        let own = details
            .flat_map(|details| &details.actions)
            .map(|action| name_of(action, &self.key_names));
        set_if_changed(&pages.jobs, own.map(SharedString::from).collect());
        let sets = pages.page.controls().filter_map(|known| set_of(known.control));
        editor.set_key(SharedString::from(pages.page.key.as_str()));
        editor.set_card(LogitechCard {
            read: pages.page.details.is_some(),
            maker: device.map_or("", |device| device.maker.as_str()).into(),
            alone: device.is_some_and(|device| ["Razer", "SteelSeries"].contains(&device.maker.as_str())),
            driven: device.is_some_and(|device| device.maker == "Corsair"),
            keeps: pages.page.details.as_ref().is_some_and(|details| details.keeps),
            clicks_only: pages.page.details.as_ref().is_some_and(|details| details.clicks_only),
            single_keys: pages.page.details.as_ref().is_some_and(|details| details.single_keys),
            guessed: pages.page.details.as_ref().is_some_and(|details| details.guessed),
            read_only: pages.page.details.as_ref().is_some_and(|details| details.read_only),
            of_key: chosen.is_some_and(|known| key_of(known.control).is_some()),
            tilts: pages.page.controls().any(|known| known.control == RAZER_TILT),
            station: pages
                .page
                .settings()
                .any(|setting| setting.setting.starts_with("station-")),
            name: crate::view::gear::model_name(device.map_or("", |device| device.name.as_str())).into(),
            kind: kind.into(),
            connected: device.is_some_and(|device| device.connected),
            error: pages.page.error.as_str().into(),
            vendor: pages
                .page
                .details
                .as_ref()
                .and_then(|details| details.vendor_app.as_deref())
                .unwrap_or_default()
                .into(),
            control: chosen.map_or(-1, |known| known.control.into()),
            gestures: chosen.is_some_and(|known| known.gestures && known.control != THUMB_WHEEL),
            key_sets: sets.max().map_or(0, i32::from),
            key_set: pages.set.into(),
            way: pages.way.as_str().into(),
            job: job.into(),
            action,
            capturing: self.capture.is_some(),
            drawing: match device {
                Some(device) if kind != "mouse" => {
                    let model = crate::drawings::named(kind, &format!("{} {}", device.maker, device.name));
                    model.map_or("", |model| model.id).into()
                }
                _ => map.drawing.into(),
            },
            top_rows: map.top_rows,
            left_rows: map.left_rows,
            unplaced: map.unplaced,
            can_undo: !pages.page.undo().is_empty() || self.sound_changed(),
            changed: i32::try_from(changed_buttons + pages.page.controls().filter(|known| known.job.is_some()).count())
                .unwrap_or(i32::MAX),
            depth: pages.page.common_depth(),
        });

        let mouse = self.mouse.details();
        let profile = mouse.iter().flat_map(|details| &details.settings);
        let all = profile
            .map(|setting| ("profile", setting))
            .chain(pages.mouse.settings().map(|setting| ("options", setting)));
        let settings = sorted("mouse", false, all);
        let settings = settings.first.into_iter().zip(settings.rest);
        for (list, (mut first, rest)) in pages.mouse_settings.iter().zip(settings) {
            first.extend(rest);
            show_rows(list, first);
        }
        editor.set_mouse_enabled(!self.mouse_ram && self.mouse.card(true, false).profile_valid);
        editor.set_mouse_untested(mouse.is_some_and(|details| details.untested));
        if let Some((key, sections)) = read {
            self.logitech.pad_sections.borrow_mut().insert(key, sections);
        }
        self.show_pad_sections(&editor);
    }
}

/// The pages ask for everything through the `LogitechEditor` global.
pub fn connect(window: &crate::AppWindow) {
    use crate::with_controller;

    let editor = window.global::<LogitechEditor>();
    editor.on_set(|from, setting, value| {
        with_controller(|c| c.set_device_setting(&from, &setting, SettingValue::Number(value)));
    });
    editor.on_set_light(|from, setting, effect, colour, period, brightness| {
        if let Some(effect) = effect_of(&effect, colour, period, brightness) {
            with_controller(|c| c.set_device_setting(&from, &setting, SettingValue::Light(effect)));
        }
    });
    editor.on_type_colour(|from, setting, text| {
        with_controller(|c| c.type_device_colour(&from, &setting, &text));
    });
    editor.on_choose_control(|control| with_controller(|c| c.choose_control(control)));
    editor.on_choose_key_set(|set| with_controller(|c| c.choose_key_set(set)));
    editor.on_show_light(|kind, colour, period, brightness, direction| {
        let light = light_of(&kind, colour, period, brightness, &direction);
        if kind == "own" || light.is_some() {
            with_controller(|c| c.choose_light(light));
        }
    });
    editor.on_flatten(|| {
        with_controller(|c| {
            let rows: Vec<_> = c.logitech.equalizer.iter().filter(|row| row.value != 0).collect();
            for row in rows {
                c.set_device_setting(&row.from, &row.setting, SettingValue::Number(0));
            }
        });
    });
    editor.on_play_light(|ms| with_controller(|c| c.play_device_light(ms)));
    editor.on_curve(|rows, across, down, filled| {
        bands_curve(&gains_of(&rows), across as f32, down as f32, filled).into()
    });
    editor.on_curve_at(|rows, along| (1.0 - height_at(&gains_of(&rows), along).unwrap_or(0.5)).clamp(0.02, 0.98));
    editor.on_colour_keys(|colour| with_controller(|c| c.colour_keys(&hex_of(colour))));
    editor.on_type_key_colour(|text| {
        with_controller(|c| {
            if let Some(colour) = c.typed_colour(&text) {
                c.colour_keys(&colour);
            }
        });
    });
    editor.on_click_at(|x, y, adding| {
        with_controller(|c| {
            let key = c.logitech.board.key_at(x, y);
            c.choose_keys(key.into_iter().collect(), adding);
        });
    });
    editor.on_select_area(|x0, y0, x1, y1, adding| {
        with_controller(|c| c.choose_keys(c.logitech.board.keys_in(x0, y0, x1, y1), adding));
    });
    editor.on_toggle_key(|key| with_controller(|c| c.choose_keys(vec![key.to_string()], true)));
    editor.on_toggle_group(|group| {
        with_controller(|c| c.choose_keys(c.logitech.board.group_keys(&group), true));
    });
    editor.on_board_click_at(|x, y, adding| {
        with_controller(|c| {
            let key = c.logitech.key_board.key_at(x, y);
            c.choose_board_keys(key.into_iter().collect(), adding);
        });
    });
    editor.on_board_select_area(|x0, y0, x1, y1, adding| {
        with_controller(|c| c.choose_board_keys(c.logitech.key_board.keys_in(x0, y0, x1, y1), adding));
    });
    editor.on_board_toggle_key(|key| with_controller(|c| c.choose_board_keys(vec![key.to_string()], true)));
    editor.on_board_toggle_group(|group| {
        with_controller(|c| c.choose_board_keys(c.logitech.key_board.group_keys(&group), true));
    });
    editor.on_set_depth(|press, rapid| with_controller(|c| c.set_key_depth(press, rapid)));
    editor.on_own_depths(|| with_controller(Controller::give_depths_back));
    editor.on_choose_way(|way| with_controller(|c| c.choose_way(&way)));
    editor.on_set_job(|job| with_controller(|c| c.set_ready_made_job(&job)));
    editor.on_set_pc_action(|name| {
        with_controller(|c| c.give_to_control(Some(ButtonAction::Pc { name: name.to_string() })));
    });
    editor.on_capture(|on| with_controller(|c| c.capture_for_control(on)));
    editor.on_choose_pad(|index| with_controller(|c| c.choose_pad(index)));
    editor.on_choose_tile(|index| with_controller(|c| c.choose_pad_tile(index)));
    editor.on_undo(|| with_controller(Controller::undo_logitech));
    editor.on_retry(|| with_controller(|c| c.open_logitech_page(c.levels_view.page)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_ipc::{DeviceControl, DeviceDepth};

    fn details() -> LogitechDetails {
        LogitechDetails {
            device: LogitechDevice {
                key: "k".to_owned(),
                maker: "Logitech".to_owned(),
                name: "MX".to_owned(),
                kind: Some("mouse".to_owned()),
                base: None,
                connected: true,
            },
            settings: vec![
                DeviceSetting {
                    setting: "equalizer-1".to_owned(),
                    detail: 80,
                    kind: SettingKind::Range {
                        min: -12,
                        max: 12,
                        step: 1,
                        value: 0,
                    },
                },
                DeviceSetting {
                    setting: CHANGE_HOST.to_owned(),
                    detail: 0,
                    kind: SettingKind::Choice {
                        values: vec![0, 1],
                        value: 0,
                    },
                },
                DeviceSetting {
                    setting: "fn-lock".to_owned(),
                    detail: 0,
                    kind: SettingKind::Switch { on: false },
                },
            ],
            controls: vec![DeviceControl {
                control: 0xC3,
                gestures: true,
                job: None,
            }],
            lighting: None,
            depth: None,
            keeps: false,
            clicks_only: false,
            single_keys: false,
            guessed: false,
            read_only: false,
            actions: Vec::new(),
            vendor_app: None,
            pending: false,
            not_written: None,
        }
    }

    #[test]
    fn a_failed_write_is_told_once() {
        let mut pages = LogitechPages::default();
        let failed = LogitechDetails {
            not_written: Some("not kept".to_owned()),
            ..details()
        };
        let key = failed.device.key.clone();
        let read = RequestBody::Logitech { key: key.clone() };
        let mut answer = |details: &LogitechDetails, again: bool| {
            if again {
                pages.page = LogitechView::of(&key);
            }
            pages.receive(&key, &read, ReplyBody::Logitech(details.clone()))
        };
        assert_eq!(answer(&details(), true), None);
        assert_eq!(answer(&failed, false).as_deref(), Some("not kept"));
        // The page left, then opened again: nothing was written since.
        assert_eq!(answer(&failed, true), None);
        assert_eq!(answer(&details(), false), None);
        assert_eq!(answer(&failed, false).as_deref(), Some("not kept"));
    }

    fn number(setting: &str, value: i32) -> LogitechEdit {
        LogitechEdit::Setting {
            setting: setting.to_owned(),
            value: SettingValue::Number(value),
        }
    }

    fn read_view() -> LogitechView {
        let mut view = LogitechView::of("k");
        let request = RequestBody::Logitech { key: "k".to_owned() };
        view.receive(&request, ReplyBody::Logitech(details()));
        view
    }

    #[test]
    fn a_dragged_slider_waits_for_the_answer_to_its_last_value() {
        let mut view = read_view();
        let sent = |edit| RequestBody::EditLogitech {
            key: "k".to_owned(),
            edit,
        };
        for value in [3, 5] {
            assert!(view.show_ahead(&number("equalizer-1", value)));
            view.pending = Some(number("equalizer-1", value));
        }
        // The first one read back: the hand is further already.
        view.receive(&sent(number("equalizer-1", 3)), ReplyBody::Logitech(details()));
        assert_eq!(
            view.details.as_ref().unwrap().settings[0].kind.value(),
            Some(SettingValue::Number(5))
        );
        let mut last = details();
        last.settings[0].kind.show(&SettingValue::Number(4));
        view.receive(&sent(number("equalizer-1", 5)), ReplyBody::Logitech(last));
        assert!(view.pending.is_none());
        assert_eq!(view.undo(), [number("equalizer-1", 0)]);
    }

    #[test]
    fn undoing_never_sends_the_device_to_another_computer() {
        let mut view = read_view();
        view.show_ahead(&number(CHANGE_HOST, 1));
        view.show_ahead(&number("fn-lock", 1));
        view.show_ahead(&LogitechEdit::Control {
            control: 0xC3,
            job: Some(desktops(&KeyNames::english())),
        });
        let back = LogitechEdit::Control {
            control: 0xC3,
            job: None,
        };
        assert_eq!(view.undo(), [number("fn-lock", 0), back]);
    }

    #[test]
    fn a_light_shows_ahead_and_is_undone() {
        let mut view = read_view();
        let cycle = LogitechEdit::Lighting {
            light: light_of("cycle", DEFAULT_COLOUR, 3000, 50, ""),
        };
        assert!(!view.show_ahead(&cycle), "it has no such lights");
        let mut lit = details();
        lit.lighting = Some(DeviceLighting {
            effects: vec!["cycle".to_owned()],
            paced: true,
            keys: Vec::new(),
            country: None,
            light: None,
        });
        view = LogitechView::of("k");
        view.receive(&RequestBody::Logitech { key: "k".to_owned() }, ReplyBody::Logitech(lit));
        assert!(view.show_ahead(&cycle) && !view.show_ahead(&cycle));
        let card = light_card(view.lighting().unwrap());
        assert_eq!(
            (card.effect.as_str(), card.period, card.brightness),
            ("cycle", 3000, 50)
        );
        assert_eq!(view.undo(), [LogitechEdit::Lighting { light: None }]);
    }

    #[test]
    fn depths_show_ahead_and_are_undone() {
        let mut deep = details();
        let one = |key, press, rapid| KeyTravel { key, press, rapid };
        deep.depth = Some(DeviceDepth {
            travel: 40,
            keys: vec![one(1, 20, 0), one(2, 20, 0)],
        });
        let mut view = LogitechView::of("k");
        view.receive(
            &RequestBody::Logitech { key: "k".to_owned() },
            ReplyBody::Logitech(deep),
        );
        let edit = LogitechEdit::Depth {
            keys: vec![one(2, 5, 1)],
        };
        assert!(view.show_ahead(&edit) && !view.show_ahead(&edit));
        assert_eq!(view.depths(), [one(1, 20, 0), one(2, 5, 1)]);
        assert_eq!(
            view.undo(),
            [LogitechEdit::Depth {
                keys: vec![one(2, 20, 0)]
            }]
        );
        assert_eq!(key_note(Some(&one(2, 5, 1)), true, true), "0,5 R•");
        assert_eq!(
            (set_of(0x5004), set_of(0x6004), set_of(0x7004)),
            (Some(1), Some(2), None)
        );
        assert_eq!(
            [0xB004, 0xB104, 0xB1F0].map(|control| (key_of(control), set_of(control))),
            [(Some(4), Some(1)), (Some(4), Some(2)), (None, Some(2))]
        );
        assert_eq!((set_of(0x2001), set_of(0xC3)), (Some(2), None));
    }

    #[test]
    fn settings_are_sorted_by_section() {
        let details = details();
        let settings = || details.settings.iter().map(|setting| ("device", setting));
        let of = |kind| sorted(kind, false, settings());
        let ids = |rows: &[DeviceSettingRow]| rows.iter().map(|row| row.family.to_string()).collect::<Vec<_>>();
        let keyboard = of("keyboard");
        assert_eq!(ids(&keyboard.first[Place::Buttons as usize]), ["fn-lock"]);
        // Alone in its section, it is not folded.
        assert_eq!(ids(&keyboard.first[Place::Device as usize]), [CHANGE_HOST]);
        let bands = keyboard.equalizer;
        assert_eq!((ids(&bands), bands[0].number), (vec![EQUALIZER.to_owned()], 1));
        // What a kind of device is not known to have still shows.
        assert_eq!(ids(&of("mouse").first[Place::Speed as usize]), ["fn-lock"]);
        assert_eq!(ids(&of("headset").first[Place::Sound as usize]), ["fn-lock"]);

        let place = |kind, family: &str| {
            let row = DeviceSettingRow {
                family: family.into(),
                ..DeviceSettingRow::default()
            };
            Place::of(kind, &row)
        };
        for family in ["key-depth", "key-rapid", "key-debounce", "report-rate"] {
            assert_eq!(place("keyboard", family), Place::Response, "{family}");
        }
        for family in ["screen", "screen-brightness", "screen-animation"] {
            assert_eq!(place("keyboard", family), Place::Device, "{family}");
        }
        for family in ["rainbow-light", "side-lights", "light-speed"] {
            assert_eq!(place("keyboard", family), Place::Lights, "{family}");
        }
        assert_eq!(place("keyboard", "auto-sleep"), Place::Battery);
        assert_eq!(place("mouse", "debounce"), Place::Clicks);
    }

    #[test]
    fn shortcuts_follow_the_letters_of_the_layout() {
        // AZERTY: the key a US keyboard calls W types Z.
        let azerty = KeyNames::with(&[(0x1A, "Z"), (0x1D, "W"), (0x04, "Q"), (0x14, "A")]);
        let undo = ready_made("undo", &azerty).unwrap();
        assert_eq!(
            undo,
            ButtonAction::Key {
                usage: 0x1A,
                modifiers: CTRL
            }
        );
        assert_eq!(name_of(&undo, &azerty), "undo");
        let ids = SHORTCUTS.iter().map(|(id, ..)| *id);
        for id in ids.chain(MEDIA.iter().chain(&CLICKS).map(|(id, _)| *id)) {
            assert_eq!(name_of(&ready_made(id, &azerty).unwrap(), &azerty), id);
        }
    }
}
