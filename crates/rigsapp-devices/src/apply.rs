//! Applying a profile: each device it names, then the microphone.
//!
//! - A mouse switches to one of its onboard profiles, as its profile button does: no profile
//!   is changed, and the mouse keeps the active one after a replug (seen on the G502 HERO).
//! - A keyboard shows the profile's colours (in RAM: a replug brings back its own lighting).
//! - The microphone's preset is chosen in the audio settings, which the service follows.
//!
//! With `store`, the profile also becomes what the devices show without Rigsapp: the
//! keyboard's stored colours are written (after a backup, and never while iCUE runs). A
//! mouse needs nothing more: its onboard profiles live in its memory, and it keeps the
//! active one.
//!
//! One part failing does not stop the others: each gets its report. A device not plugged in
//! is skipped, not failed (a profile may name a friend's device).
//!
//! [`apply_for_program`] applies a profile while a game is in front, without making it the
//! active one, and [`undo`] puts everything back when the game is left.
//!
//! [`apply_named`] also makes the profile the active one; [`restore_active`] applies again what
//! a replug undid (the service calls it at its start and when a device comes back).

use std::collections::BTreeMap;

use rigsapp_audio::preset::{DEFAULT_PRESET, Origin, find_preset, user_preset_dir};
use rigsapp_audio::settings::Settings;
use rigsapp_audio::{Direction, SAMPLE_RATE, default_device, list_devices};
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::light_show::{Colour, Light};
use rigsapp_core::pointer::{self, Keep, Pointer};
use rigsapp_hid::corsair_nxp::{self as nxp, KeyColours};

use crate::keyboard::Board;
use crate::onboard::{self, Switch};
use crate::open::{
    Family, OpenDevice, OpenKeyboard, Opened, list, locate, open, plugged_devices, same_model, target_spec,
};
use crate::paired;
use crate::profiles::{
    self, DeviceSettings, HeadsetSettings, LightsSettings, MicrophoneSettings, Profile, WebcamSettings,
};
use crate::rongyuan::{self, OpenBlockMouse, Target};
use crate::safeguards::Safeguards;
use crate::webcam::background::Store;
use crate::{Error, keyboard, keys, vendor};

/// What happened to one part of a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartReport {
    /// The device's name, or "Microphone".
    pub part: String,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Done: what was done, line by line.
    Applied(Vec<String>),
    /// Left as it is: why (not plugged in).
    Skipped(String),
    /// Not done: why.
    Failed(String),
}

/// A profile applied, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The profile's name, as its file has it.
    pub profile: String,
    pub parts: Vec<PartReport>,
    /// Left to the service.
    pub room: Room,
}

/// What a profile sets that only the service can put in place: it plays the equalizer, and has
/// the devices share their light.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Room {
    pub headset: Option<HeadsetSettings>,
    pub lights: Option<LightsSettings>,
}

impl Room {
    fn of(profile: &Profile) -> Self {
        Self {
            headset: profile.headset.clone(),
            lights: profile.lights,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl Applied {
    pub fn failed(&self) -> usize {
        self.parts
            .iter()
            .filter(|part| matches!(part.outcome, Outcome::Failed(_)))
            .count()
    }
}

/// Applies the profile named `name` (see [`apply`]) and makes it the active one.
pub fn apply_named(name: &str, store: bool) -> Result<Applied, Error> {
    let listed = profiles::load(name)?;
    let profile = listed.profile.map_err(|error| {
        format!(
            "{} cannot be read ({error}): fix the file or delete it",
            listed.path.display()
        )
    })?;
    let parts = apply(&profile, store)?;
    profiles::set_active(Some(&listed.name))?;
    Ok(Applied {
        profile: listed.name,
        parts,
        room: Room::of(&profile),
    })
}

/// Applies again what the active profile sets and a replug undoes (a keyboard's colours), on
/// the devices `only` names (their ids; `None`: every device). `None` when no profile is
/// active, or it sets nothing of the kind there. Nothing is written to the devices' memory.
pub fn restore_active(only: Option<&[String]>) -> Result<Option<Applied>, Error> {
    let Some(name) = profiles::active()? else {
        return Ok(None);
    };
    let listed = profiles::load(&name)?;
    let profile = listed
        .profile
        .map_err(|error| format!("{} cannot be read ({error})", listed.path.display()))?;
    let mut lost = profile.lost_on_replug(&DeviceDb::builtin()?);
    if let Some(only) = only {
        lost.devices
            .retain(|id, _| only.iter().any(|wanted| same_model(wanted, id)));
    }
    if lost.is_empty() {
        return Ok(None);
    }
    Ok(Some(Applied {
        profile: listed.name,
        parts: apply(&lost, false)?,
        room: Room::default(),
    }))
}

/// What a game's profile changed, as it was before: for [`undo`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Before {
    /// The mice's onboard profile, the microphone's preset, Windows' settings.
    changed: Profile,
    /// The keyboards (their ids): they show the active profile again, or what Rigsapp
    /// remembers for them.
    keyboards: Vec<String>,
    /// For the keyboards that can show effects, by id: nothing is sent to them, the service
    /// shows this over their everyday lighting as long as the profile is in use.
    pub lights: BTreeMap<String, Light>,
}

impl Before {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.keyboards.is_empty() && self.lights.is_empty()
    }
}

/// How a profile is applied.
enum How<'a> {
    /// Until another one is.
    Kept { store: bool },
    /// While a program is in front: what was there before is noted.
    ForNow(&'a mut Before),
}

/// Applies the profile named `name` for the program in front: the active profile stays the
/// active one.
pub fn apply_for_program(name: &str) -> Result<(Applied, Before), Error> {
    let listed = profiles::load(name)?;
    let profile = listed
        .profile
        .map_err(|error| format!("{} cannot be read ({error})", listed.path.display()))?;
    let mut before = Before::default();
    let parts = apply_as(&profile, &mut How::ForNow(&mut before))?;
    let applied = Applied {
        profile: listed.name,
        parts,
        room: Room::of(&profile),
    };
    Ok((applied, before))
}

/// Puts back what a game's profile changed.
pub fn undo(before: &Before) -> Result<Vec<PartReport>, Error> {
    // Noted again and dropped: Windows' settings go back for the session, as they were set.
    let mut parts = apply_as(&before.changed, &mut How::ForNow(&mut Before::default()))?;
    if !before.keyboards.is_empty() {
        if let Some(applied) = restore_active(Some(&before.keyboards))? {
            parts.extend(applied.parts);
        }
        parts.extend(keyboard::restore_look(Some(&before.keyboards))?);
    }
    Ok(parts)
}

/// Applies `profile`; with `store`, also stores it in the devices (see the module).
pub fn apply(profile: &Profile, store: bool) -> Result<Vec<PartReport>, Error> {
    apply_as(profile, &mut How::Kept { store })
}

fn apply_as(profile: &Profile, how: &mut How<'_>) -> Result<Vec<PartReport>, Error> {
    let db = DeviceDb::builtin()?;
    profile.check(&db)?;
    let mut reports = Vec::new();
    if !profile.devices.is_empty() {
        let listed_devices = list(&db)?;
        for (id, settings) in &profile.devices {
            let Some(spec) = target_spec(&db, id) else { continue };
            let part = spec.name.clone();
            if Family::of(spec.protocol) == Family::Rongyuan {
                let outcome = match rongyuan::locate(&db, &spec) {
                    Ok(None) => Outcome::Skipped("not plugged in: left as it is".to_owned()),
                    Ok(Some(place)) => outcome(
                        place
                            .open()
                            .and_then(|mut mouse| apply_block_mouse(&mut mouse, id, settings, how)),
                    ),
                    Err(error) => outcome(Err(error)),
                };
                reports.push(PartReport { part, outcome });
                continue;
            }
            let outcome = match locate(&listed_devices, &spec) {
                Ok(None) => match paired::locate(&db, &spec) {
                    Ok(None) => Outcome::Skipped("not plugged in: left as it is".to_owned()),
                    Ok(Some(paired)) => outcome(
                        paired
                            .open()
                            .and_then(|mut device| apply_mouse(&mut device, id, settings, how)),
                    ),
                    Err(error) => outcome(Err(error)),
                },
                Err(error) => outcome(Err(error)),
                Ok(Some(unit)) => {
                    let endpoint = plugged_devices(&unit, &db)
                        .into_iter()
                        .next()
                        .ok_or_else(|| Error::Message("no compatible interface".into()));
                    outcome(
                        endpoint
                            .and_then(|(_, endpoint)| open(&unit, spec, endpoint))
                            .and_then(|mut opened| apply_device(&mut opened, id, settings, how)),
                    )
                }
            };
            reports.push(PartReport { part, outcome });
        }
    }
    if let Some(microphone) = &profile.microphone {
        reports.push(PartReport {
            part: "Microphone".to_owned(),
            outcome: outcome(apply_microphone(microphone, how)),
        });
    }
    if let Some(windows) = profile.windows.as_ref().filter(|windows| !windows.is_empty()) {
        reports.push(PartReport {
            part: "Windows".to_owned(),
            outcome: outcome(apply_windows(windows, how)),
        });
    }
    if let Some(webcam) = &profile.webcam {
        reports.push(PartReport {
            part: "Webcam".to_owned(),
            outcome: outcome(apply_webcam(webcam, how)),
        });
    }
    Ok(reports)
}

/// What is behind the user: the camera module follows within a second.
fn apply_webcam(wanted: &WebcamSettings, how: &mut How<'_>) -> Result<Vec<String>, Error> {
    let store = Store::new()?;
    let now = store.choice();
    let choice = wanted.over(&now)?;
    if choice == now {
        return Ok(vec![format!("background {}: already this one", wanted.background)]);
    }
    store.choose(&choice)?;
    if let How::ForNow(before) = how {
        before.changed.webcam = Some(WebcamSettings::of(&now));
    }
    Ok(vec![format!("background {}", wanted.background)])
}

/// Pointer, wheel and key repeat: Windows' own settings.
fn apply_windows(wanted: &Pointer, how: &mut How<'_>) -> Result<Vec<String>, Error> {
    let keep = match how {
        How::Kept { .. } => Keep::Always,
        How::ForNow(before) => {
            before.changed.windows = Some(pointer::read()?.only_set_in(wanted));
            Keep::ThisSession
        }
    };
    pointer::write(wanted, keep)?;
    Ok(vec!["pointer, wheel and key repeat set".to_owned()])
}

fn outcome(result: Result<Vec<String>, Error>) -> Outcome {
    match result {
        Ok(lines) => Outcome::Applied(lines),
        Err(error) => Outcome::Failed(error.to_string()),
    }
}

fn apply_device(
    opened: &mut Opened,
    id: &str,
    settings: &DeviceSettings,
    how: &mut How<'_>,
) -> Result<Vec<String>, Error> {
    let store = matches!(how, How::Kept { store: true });
    // The model: a unit is named after it ("k70--unit-…").
    let model = id.split("--unit-").next().unwrap_or(id);
    match (&mut *how, &*opened) {
        (How::ForNow(before), Opened::CorsairLive(_) | Opened::Apex(_) | Opened::Streak(_)) => {
            before
                .lights
                .insert(model.to_owned(), light_of(opened.spec(), settings)?);
            return Ok(vec!["colours and effects shown over the everyday ones".to_owned()]);
        }
        (How::ForNow(before), Opened::CorsairNxp(_)) => before.keyboards.push(model.to_owned()),
        _ => {}
    }
    match opened {
        Opened::Hidpp(device) => apply_mouse(device, id, settings, how),
        Opened::CorsairNxp(keyboard) => apply_keyboard(keyboard, settings, store),
        Opened::CorsairLive(keyboard) => apply_remembered(&mut keyboard.live, &keyboard.spec, settings, store),
        Opened::Apex(keyboard) => apply_remembered(&mut keyboard.apex, &keyboard.spec, settings, store),
        Opened::Streak(keyboard) => apply_remembered(&mut keyboard.streak, &keyboard.spec, settings, store),
        Opened::Rongyuan(mouse) => apply_block_mouse(mouse, id, settings, how),
    }
}

/// What a profile has a keyboard show, whole: the keys it does not name are off.
fn light_of(spec: &DeviceSpec, settings: &DeviceSettings) -> Result<Light, Error> {
    let colours = keys::with_changes(&KeyColours::default(), &keys::parse_pairs(spec, &settings.colours)?);
    Ok(Light {
        brightness: settings.brightness.unwrap_or(nxp::MAX_BRIGHTNESS),
        keys: spec
            .keys
            .iter()
            .filter_map(|key| Some((key.id.clone(), colours.get(key.led)?)))
            .map(|(id, colour)| (id, Colour([colour.red, colour.green, colour.blue])))
            .collect(),
        show: settings.effects.clone(),
    })
}

/// The same for a mouse of the RongYuan platform: one of its own profiles.
fn apply_block_mouse(
    device: &mut OpenBlockMouse,
    id: &str,
    settings: &DeviceSettings,
    how: &mut How<'_>,
) -> Result<Vec<String>, Error> {
    let number = settings.onboard.ok_or("no onboard profile given")?;
    let from = device.mouse.profile()? + 1;
    let mut target = Target {
        mouse: &mut device.mouse,
        spec: &device.spec,
        unit: &device.unit,
    };
    let wanted = number.checked_sub(1).ok_or("the first profile is 1")?;
    if !rongyuan::use_profile(&mut target, &mut Safeguards::for_user()?, wanted)? {
        return Ok(vec![format!("onboard profile {number}: already active")]);
    }
    if let How::ForNow(before) = how {
        let settings = DeviceSettings {
            onboard: Some(from),
            ..DeviceSettings::default()
        };
        before.changed.devices.insert(id.to_owned(), settings);
    }
    Ok(vec![format!("onboard profile {number} active (was {from})")])
}

fn apply_mouse(
    device: &mut OpenDevice,
    id: &str,
    settings: &DeviceSettings,
    how: &mut How<'_>,
) -> Result<Vec<String>, Error> {
    let number = settings.onboard.ok_or("no onboard profile given")?;
    let mut lines = Vec::new();
    let vendor_app = vendor::running_vendor_app(device.spec.vendor_id)?;
    if let Some(app) = vendor_app {
        lines.push(format!(
            "warning: {app} is running and may switch the mouse to its own settings"
        ));
    }
    // G HUB keeps the mouse in host mode, where it refuses to switch: name the cause.
    let switched = onboard::switch_to(&mut device.hidpp, number).map_err(|error| match vendor_app {
        Some(app) => Error::Message(format!("{error} ({app} is running: quit it)")),
        None => error,
    })?;
    if let (How::ForNow(before), Switch::Switched { from: Some(from) }) = (&mut *how, switched) {
        let settings = DeviceSettings {
            onboard: Some(from),
            ..DeviceSettings::default()
        };
        before.changed.devices.insert(id.to_owned(), settings);
    }
    lines.push(match switched {
        Switch::AlreadyActive => format!("onboard profile {number}: already active"),
        Switch::Switched { from: Some(from) } => format!("onboard profile {number} active (was {from})"),
        Switch::Switched { from: None } => format!("onboard profile {number} active"),
    });
    if matches!(how, How::Kept { store: true }) {
        lines.push(format!(
            "the mouse keeps this profile after a replug: nothing more to store (`rigsapp-cli memory show {number}`)"
        ));
    }
    Ok(lines)
}

fn apply_keyboard(opened: &mut OpenKeyboard, settings: &DeviceSettings, store: bool) -> Result<Vec<String>, Error> {
    let changes = keys::parse_pairs(&opened.spec, &settings.colours)?;
    // A profile says every colour: the keys it does not name are off.
    let black = KeyColours::default();
    let colours = keys::with_changes(&black, &changes);
    let brightness = settings.brightness.unwrap_or(nxp::MAX_BRIGHTNESS);
    let mut lines = Vec::new();
    if store {
        // Through the safeguards: refused while iCUE runs, one program at a time, a backup
        // before the write.
        let mut safeguards = Safeguards::for_user()?;
        let unit_id = opened.unit_id().map(str::to_owned);
        let stored = keyboard::store_colours(
            &mut opened.nxp,
            &opened.spec,
            unit_id.as_deref(),
            &mut safeguards,
            Some(&black),
            &changes,
        )?;
        match stored {
            None => lines.push("stored colours: already these".to_owned()),
            Some(stored) => {
                let result = if stored.read_back {
                    "read back identical"
                } else {
                    "already up to date"
                };
                lines.push(format!(
                    "stored in the keyboard: {} LEDs changed, {result}",
                    stored.changed()
                ));
                lines.push(format!("backup: {}", stored.backup.path.display()));
            }
        }
    } else if let Some(app) = vendor::running_vendor_app(opened.spec.vendor_id)? {
        lines.push(format!("warning: {app} is running and may show its own lighting"));
    }
    keyboard::show(&mut opened.nxp, &colours, brightness)?;
    lines.push(if store {
        "colours shown now; the keyboard shows them on its own after a replug".to_owned()
    } else {
        "colours shown, until a replug (which brings back the stored ones)".to_owned()
    });
    Ok(lines)
}

/// The colours of a keyboard that stores none: shown, and shown again by the service.
fn apply_remembered(
    board: &mut dyn Board,
    spec: &DeviceSpec,
    settings: &DeviceSettings,
    store: bool,
) -> Result<Vec<String>, Error> {
    let changes = keys::parse_pairs(spec, &settings.colours)?;
    let colours = keys::with_changes(&KeyColours::default(), &changes);
    // The service plays the effects, from this picture on.
    let colours = keyboard::stage::first_picture(spec, &colours, &settings.effects);
    let mut lines = Vec::new();
    if let Some(app) = vendor::running_vendor_app(spec.vendor_id)? {
        lines.push(format!("warning: {app} is running and may show its own lighting"));
    }
    board.show(&colours, settings.brightness.unwrap_or(nxp::MAX_BRIGHTNESS))?;
    lines.push(match Family::of(spec.protocol).keep_alive() {
        None => "colours shown, until a replug (the service then shows them again)".to_owned(),
        Some(_) => "colours shown, as long as Rigsapp's service runs".to_owned(),
    });
    if store {
        lines.push("nothing stored: a profile's colours never go to this keyboard's memory".to_owned());
    }
    Ok(lines)
}

/// Chooses the preset of the service's microphone (or, before the service ever ran, of the
/// Windows default one) in the audio settings: the service follows them at once.
fn apply_microphone(settings: &MicrophoneSettings, how: &mut How<'_>) -> Result<Vec<String>, Error> {
    let source = find_preset(&settings.preset, user_preset_dir().as_deref())?;
    // Refuses a preset that does not load, rather than the service failing on it.
    source.load(SAMPLE_RATE as f32)?;
    let preset = match &source.origin {
        // A file named directly: kept as a full path, valid from any folder.
        Origin::File(file) => std::path::absolute(file)?.display().to_string(),
        Origin::BuiltIn(_) | Origin::User(_) => source.name.clone(),
    };
    let path = Settings::path().ok_or("%APPDATA% is not set: no place for the audio settings")?;
    let mut audio = Settings::load(&path)?;
    let (microphone, whose) = match &audio.voice {
        Some(voice) => (voice.microphone(), "the service's microphone"),
        None => {
            let devices = list_devices()?;
            (
                default_device(&devices, Direction::Capture)?.clone(),
                "the Windows default microphone",
            )
        }
    };
    if audio.choice_for(&microphone).map(|choice| choice.preset.as_str()) == Some(preset.as_str()) {
        return Ok(vec![format!(
            "preset \"{preset}\": already the one of {} ({whose})",
            microphone.name
        )]);
    }
    if let How::ForNow(before) = how {
        let preset = audio
            .choice_for(&microphone)
            .map_or(DEFAULT_PRESET, |choice| choice.preset.as_str())
            .to_owned();
        before.changed.microphone = Some(MicrophoneSettings { preset });
    }
    audio.choose(&microphone, &preset);
    audio.save(&path)?;
    Ok(vec![format!("preset \"{preset}\" for {} ({whose})", microphone.name)])
}
