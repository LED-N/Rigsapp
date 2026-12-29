//! Rigsapp's profiles: what to set on each device, applied together ([`crate::apply`]).
//!
//! One TOML file per profile in `%APPDATA%\Rigsapp\profiles`, named after the profile, written
//! by Rigsapp (by hand, like the settings: `toml` only reads) or by the user. A device the
//! profile leaves out stays as it is: a profile can set everything ("fps") or a single device
//! ("red-keys").
//!
//! The profile applied last is the active one (`active.txt` in the same folder): the service
//! shows it, and applies again what a device forgets when it is unplugged (a keyboard's
//! colours), at its start and when the device comes back.
//!
//! Switching profiles changes no setting stored in the devices: a mouse switches to one of its
//! own profiles (and keeps it after a replug, as after its profile button), a keyboard shows
//! colours in RAM. Storing a profile in the devices is a separate, explicit choice (`apply`
//! with `store`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rigsapp_audio::preset::{find_preset, user_preset_dir};
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::light_show::Show;
use rigsapp_core::pointer::Pointer;
use rigsapp_hid::corsair_nxp as nxp;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::keys;
use crate::open::{Family, target_spec};

/// Written at the top of each profile file: its format.
const HEADER: &str = "\
# Rigsapp profile: what it sets on each device; a device it leaves out stays as it is.
# Changed by `rigsapp-cli profiles set`, or by hand (a mistake is reported when the profile is used).
#
# programs = [\"cs2.exe\"] applied while one of these programs is in front, then undone (first line)
# [device.<id>]          a device, by its id (`rigsapp-cli list`)
#   onboard = 3          a mouse: the profile of its internal memory to make active (from 1)
#   colours = [[\"all\", \"202020\"], [\"z,q,s,d\", \"FF0000\"]]
#                        a keyboard: <keys> and RRGGBB pairs, applied in order over every key
#                        off (key ids and groups: `rigsapp-cli led keys`)
#   brightness = 3       a keyboard: 0 (off) to 3 (full, when left out)
#   effects = { ... }    a keyboard: what moves over its colours, written by Rigsapp's window
# [microphone]
#   preset = \"broadcast\" the preset of the service's microphone (`rigsapp-cli audio presets`)
# [windows]              Windows' own settings: speed (1-20), acceleration, wheel-lines,
#                        wheel-characters, double-click-ms, swap-buttons, repeat-delay (0-3),
#                        repeat-speed (0-31)
";

/// Longest profile name.
const MAX_NAME_LEN: usize = 40;

const MAX_PROGRAMS: usize = 32;

/// In the profiles' folder: the name of the active profile (not a `.toml`: never listed).
const ACTIVE_FILE: &str = "active.txt";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// The programs it is applied for by itself, while one is in front ("cs2.exe").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<String>,
    /// The `[device.<id>]` tables, by device id. A `BTreeMap` keeps them sorted (a `std::map`).
    #[serde(default, rename = "device", skip_serializing_if = "BTreeMap::is_empty")]
    pub devices: BTreeMap<String, DeviceSettings>,
    /// The `[microphone]` table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<MicrophoneSettings>,
    /// The `[windows]` table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Pointer>,
}

/// What a profile sets on one device; which fields apply depends on its protocol family.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceSettings {
    /// A mouse (HID++): its onboard profile to make active, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onboard: Option<u8>,
    /// A keyboard (Corsair NXP): 0 (off) to 3 (full); full when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
    /// A keyboard: `[keys, colour]` pairs, applied in order over every key off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colours: Vec<(String, String)>,
    /// A keyboard: its lighting effects, over those colours.
    #[serde(default, skip_serializing_if = "Show::is_empty")]
    pub effects: Show,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MicrophoneSettings {
    /// Preset name (built in or the user's), or the path of a preset file.
    pub preset: String,
}

impl Profile {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        toml::from_str(text).map_err(|error| error.to_string().trim_end().to_owned())
    }

    /// Sets nothing at all.
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty() && self.microphone.is_none() && self.windows.is_none_or(|windows| windows.is_empty())
    }

    /// It is applied by itself while `program` is in front.
    pub fn is_for(&self, program: &str) -> bool {
        self.programs.iter().any(|wanted| wanted.eq_ignore_ascii_case(program))
    }

    /// Checks every setting against the device database and the presets: what `apply` would
    /// refuse is refused here already, when the profile is changed or read.
    pub fn check(&self, db: &DeviceDb) -> Result<(), String> {
        for (id, settings) in &self.devices {
            let spec = target_spec(db, id).ok_or_else(|| {
                let known: Vec<&str> = db.devices().iter().map(|spec| spec.id.as_str()).collect();
                format!("[device.{id}]: unknown device (known: {})", known.join(", "))
            })?;
            if let Some((base, _)) = spec.id.rsplit_once("--unit-")
                && self.devices.contains_key(base)
            {
                return Err(format!("choose a model or individual units for {base}"));
            }
            check_device(&spec, settings).map_err(|error| format!("[device.{id}]: {error}"))?;
        }
        if let Some(microphone) = &self.microphone {
            find_preset(&microphone.preset, user_preset_dir().as_deref())
                .map_err(|error| format!("[microphone]: {error}"))?;
        }
        if let Some(windows) = &self.windows {
            windows.check().map_err(|error| format!("[windows]: {error}"))?;
        }
        if self.programs.len() > MAX_PROGRAMS {
            return Err(format!("programs: {MAX_PROGRAMS} at most"));
        }
        self.programs
            .iter()
            .try_for_each(|program| check_program(program))
            .map_err(|error| format!("programs: {error}"))
    }

    /// Only what a replug undoes (see [`Family::forgets_on_replug`]): the keyboards' colours.
    /// Devices the database does not know are left out.
    pub fn lost_on_replug(&self, db: &DeviceDb) -> Self {
        Self {
            devices: self
                .devices
                .iter()
                .filter(|(id, _)| target_spec(db, id).is_some_and(|spec| Family::of(spec.protocol).forgets_on_replug()))
                .map(|(id, settings)| (id.clone(), settings.clone()))
                .collect(),
            ..Self::default()
        }
    }

    /// The file's text: the header, then each table.
    pub fn to_toml(&self) -> String {
        let mut text = HEADER.to_owned();
        if !self.programs.is_empty() {
            let programs: Vec<String> = self.programs.iter().map(|program| quote(program)).collect();
            text.push_str(&format!("\nprograms = [{}]\n", programs.join(", ")));
        }
        for (id, settings) in &self.devices {
            text.push_str(&format!("\n[device.{}]\n", key(id)));
            if let Some(onboard) = settings.onboard {
                text.push_str(&format!("onboard = {onboard}\n"));
            }
            if let Some(brightness) = settings.brightness {
                text.push_str(&format!("brightness = {brightness}\n"));
            }
            if !settings.colours.is_empty() {
                text.push_str(&colours_toml(&settings.colours));
            }
            text.push_str(&effects_toml(&settings.effects));
        }
        if let Some(microphone) = &self.microphone {
            text.push_str(&format!("\n[microphone]\npreset = {}\n", quote(&microphone.preset)));
        }
        if let Some(windows) = self.windows.as_ref().filter(|windows| !windows.is_empty()) {
            text.push_str(&windows_toml(windows));
        }
        text
    }
}

fn check_device(spec: &DeviceSpec, settings: &DeviceSettings) -> Result<(), String> {
    match Family::of(spec.protocol) {
        Family::Hidpp | Family::Rongyuan => {
            if settings.brightness.is_some() || !settings.colours.is_empty() || !settings.effects.is_empty() {
                return Err(format!("the {} takes `onboard` only", spec.name));
            }
            match settings.onboard {
                Some(0) => Err("onboard profiles are numbered from 1".to_owned()),
                Some(_) => Ok(()),
                None => Err(format!(
                    "`onboard = <n>` is missing (the {}'s profile to use)",
                    spec.name
                )),
            }
        }
        Family::CorsairNxp | Family::CorsairLive | Family::Apex | Family::Streak => {
            if settings.onboard.is_some() {
                return Err(format!(
                    "the {} takes `colours` and `brightness`, not `onboard`",
                    spec.name
                ));
            }
            if let Some(brightness) = settings.brightness.filter(|&level| level > nxp::MAX_BRIGHTNESS) {
                return Err(format!("brightness {brightness}: 0 to {}", nxp::MAX_BRIGHTNESS));
            }
            check_effects(spec, &settings.effects)?;
            keys::parse_pairs(spec, &settings.colours).map(|_| ())
        }
    }
}

/// The name of a program, as Windows lists it: not a path.
pub fn check_program(program: &str) -> Result<(), String> {
    let wrong = |c: char| c.is_control() || "\\/:\"<>|?*".contains(c);
    if program.is_empty() || program.trim() != program || program.len() > 128 || program.contains(wrong) {
        return Err(format!("\"{program}\" is not the name of a program (\"cs2.exe\")"));
    }
    Ok(())
}

fn windows_toml(windows: &Pointer) -> String {
    let lines = [
        ("speed", windows.speed.map(|value| value.to_string())),
        ("acceleration", windows.acceleration.map(|value| value.to_string())),
        ("wheel-lines", windows.wheel_lines.map(|value| value.to_string())),
        (
            "wheel-characters",
            windows.wheel_characters.map(|value| value.to_string()),
        ),
        (
            "double-click-ms",
            windows.double_click_ms.map(|value| value.to_string()),
        ),
        ("swap-buttons", windows.swap_buttons.map(|value| value.to_string())),
        ("repeat-delay", windows.repeat_delay.map(|value| value.to_string())),
        ("repeat-speed", windows.repeat_speed.map(|value| value.to_string())),
    ];
    let mut text = "\n[windows]\n".to_owned();
    for (key, value) in lines {
        if let Some(value) = value {
            text.push_str(&format!("{key} = {value}\n"));
        }
    }
    text
}

/// Whether keyboard `spec` can play these effects.
pub(crate) fn check_effects(spec: &DeviceSpec, effects: &Show) -> Result<(), String> {
    if !effects.is_empty() && Family::of(spec.protocol).pictures_per_second().is_none() {
        return Err(format!("the {} only takes still colours, no `effects`", spec.name));
    }
    effects.check(|key| spec.keys.iter().any(|known| known.id == key))
}

/// The `effects` entry of a keyboard, on one line (`toml` writes a value alone that way);
/// nothing when it has none.
pub(crate) fn effects_toml(effects: &Show) -> String {
    if effects.is_empty() {
        return String::new();
    }
    match toml::Value::try_from(effects) {
        Ok(value) => format!("effects = {value}\n"),
        // Only numbers, words and lists of them: nothing TOML cannot write.
        Err(_) => String::new(),
    }
}

/// A table key as TOML reads it: bare when it can be (device ids are one word).
fn key(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        text.to_owned()
    } else {
        quote(text)
    }
}

/// The `colours` entry of a keyboard, one pair a line.
pub(crate) fn colours_toml(pairs: &[(String, String)]) -> String {
    let mut text = "colours = [\n".to_owned();
    for (keys, colour) in pairs {
        text.push_str(&format!("    [{}, {}],\n", quote(keys), quote(colour)));
    }
    text.push_str("]\n");
    text
}

/// A TOML basic string: quotes, backslashes and control characters escaped.
fn quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            c if c.is_control() => quoted.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// `%APPDATA%\Rigsapp\profiles` (the roaming folder, as the presets).
pub fn folder() -> Result<PathBuf, Error> {
    let base = rigsapp_core::user_folders::var("APPDATA").ok_or("%APPDATA% is not set: no place for the profiles")?;
    Ok(PathBuf::from(base).join("Rigsapp").join("profiles"))
}

/// A profile name is also its file name: letters, digits, spaces, `-` and `_`, up to 40
/// characters, not one of the names Windows reserves for devices.
pub fn check_name(name: &str) -> Result<(), String> {
    const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];
    let lowered = name.to_lowercase();
    let reserved = RESERVED.contains(&lowered.as_str())
        || ["com", "lpt"].iter().any(|prefix| {
            lowered
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.len() == 1 && rest.chars().all(|c| c.is_ascii_digit()))
        });
    let allowed = name
        .chars()
        .all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '_');
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN || !allowed || name.trim() != name || reserved {
        return Err(format!(
            "invalid profile name \"{name}\": up to {MAX_NAME_LEN} letters, digits, spaces, - and _"
        ));
    }
    Ok(())
}

/// A profile file found in the folder, read or not.
pub struct Listed {
    pub name: String,
    pub path: PathBuf,
    pub profile: Result<Profile, String>,
}

/// Every profile of the folder, sorted by name; none when the folder does not exist yet.
pub fn list() -> Result<Vec<Listed>, Error> {
    list_in(&folder()?)
}

fn list_in(folder: &Path) -> Result<Vec<Listed>, Error> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut listed = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let is_toml = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("toml"));
        let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if !is_toml || check_name(name).is_err() {
            continue;
        }
        let profile = fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| Profile::parse(&text));
        listed.push(Listed {
            name: name.to_owned(),
            path,
            profile,
        });
    }
    listed.sort_by_key(|profile| profile.name.to_lowercase());
    Ok(listed)
}

/// The profile applied by itself while `program` is in front: the first by name.
pub fn for_program(program: &str) -> Result<Option<String>, Error> {
    Ok(list()?
        .into_iter()
        .find(|listed| listed.profile.as_ref().is_ok_and(|profile| profile.is_for(program)))
        .map(|listed| listed.name))
}

/// Some profile is applied by itself for a program: the one in front matters.
pub fn any_for_a_program() -> bool {
    list().is_ok_and(|listed| {
        listed.iter().any(|listed| {
            listed
                .profile
                .as_ref()
                .is_ok_and(|profile| !profile.programs.is_empty())
        })
    })
}

/// The profile named `name` (the case does not matter, as for Windows file names).
pub fn load(name: &str) -> Result<Listed, Error> {
    load_in(&folder()?, name)
}

pub(crate) fn load_in(folder: &Path, name: &str) -> Result<Listed, Error> {
    list_in(folder)?
        .into_iter()
        .find(|listed| listed.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| Error::Message(format!("no profile \"{name}\" (`rigsapp-cli profiles` lists them)")))
}

/// Save a new profile without replacing an existing configuration. It may set nothing yet: the
/// window creates it by its name, then asks what it changes.
pub fn create(name: &str, profile: &Profile) -> Result<PathBuf, Error> {
    check_name(name)?;
    profile.check(&DeviceDb::builtin()?)?;
    let path = folder()?.join(format!("{name}.toml"));
    rigsapp_core::storage::atomic_new(&path, profile.to_toml().as_bytes())?;
    Ok(path)
}

/// Writes profile `name`, replacing the file of the same name whatever its case: into a
/// temporary file first, then renamed over the old one, so a crash never leaves half a file.
pub fn save(name: &str, profile: &Profile) -> Result<PathBuf, Error> {
    save_in(&folder()?, name, profile)
}

pub(crate) fn save_in(folder: &Path, name: &str, profile: &Profile) -> Result<PathBuf, Error> {
    check_name(name)?;
    fs::create_dir_all(folder)?;
    let path = match load_in(folder, name) {
        Ok(existing) => existing.path,
        Err(_) => folder.join(format!("{name}.toml")),
    };
    rigsapp_core::storage::atomic(&path, profile.to_toml().as_bytes())?;
    Ok(path)
}

/// Deletes profile `name`'s file (and, if it was the active one, no profile is active any
/// more); returns its path.
pub fn delete(name: &str) -> Result<PathBuf, Error> {
    delete_in(&folder()?, name)
}

fn delete_in(folder: &Path, name: &str) -> Result<PathBuf, Error> {
    let listed = load_in(folder, name)?;
    fs::remove_file(&listed.path)?;
    if active_in(folder)?.is_some_and(|active| active.eq_ignore_ascii_case(&listed.name)) {
        set_active_in(folder, None)?;
    }
    Ok(listed.path)
}

/// Gives profile `name` another name; it stays the active one if it was. Refused when another
/// profile has that name already.
pub fn rename(name: &str, new: &str) -> Result<PathBuf, Error> {
    rename_in(&folder()?, name, new)
}

fn rename_in(folder: &Path, name: &str, new: &str) -> Result<PathBuf, Error> {
    check_name(new)?;
    let listed = load_in(folder, name)?;
    // Windows ignores the case: "jeu" may become "Jeu".
    if !listed.name.eq_ignore_ascii_case(new) && load_in(folder, new).is_ok() {
        return Err(Error::Message(format!("there is already a profile \"{new}\"")));
    }
    let path = folder.join(format!("{new}.toml"));
    fs::rename(&listed.path, &path)?;
    if active_in(folder)?.is_some_and(|active| active.eq_ignore_ascii_case(&listed.name)) {
        set_active_in(folder, Some(new))?;
    }
    Ok(path)
}

/// The name of the profile applied last, if any (its file may have gone since).
pub fn active() -> Result<Option<String>, Error> {
    active_in(&folder()?)
}

pub(crate) fn active_in(folder: &Path) -> Result<Option<String>, Error> {
    match fs::read_to_string(folder.join(ACTIVE_FILE)) {
        Ok(text) => {
            let name = text.trim_start_matches('\u{FEFF}').trim();
            Ok((!name.is_empty()).then(|| name.to_owned()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Remembers `name` as the active profile (`None`: none), replacing the file atomically.
pub fn set_active(name: Option<&str>) -> Result<(), Error> {
    set_active_in(&folder()?, name)
}

pub(crate) fn set_active_in(folder: &Path, name: Option<&str>) -> Result<(), Error> {
    let path = folder.join(ACTIVE_FILE);
    match name {
        Some(name) => {
            check_name(name)?;
            rigsapp_core::storage::atomic(&path, format!("{name}\n").as_bytes())?;
        }
        None => match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fps() -> Profile {
        let mut profile = Profile::default();
        profile.devices.insert(
            "g502".to_owned(),
            DeviceSettings {
                onboard: Some(3),
                ..DeviceSettings::default()
            },
        );
        profile.devices.insert(
            "k70".to_owned(),
            DeviceSettings {
                brightness: Some(2),
                colours: vec![
                    ("all".to_owned(), "202020".to_owned()),
                    ("z,q,s,d".to_owned(), "FF0000".to_owned()),
                ],
                ..DeviceSettings::default()
            },
        );
        profile.microphone = Some(MicrophoneSettings {
            preset: "voice-clean".to_owned(),
        });
        profile
    }

    #[test]
    fn individual_units_are_valid_in_profiles_but_do_not_mix_with_model_targets() {
        let mut p = fps();
        let db = DeviceDb::builtin().unwrap();
        let keyboard = p.devices.remove("k70").unwrap();
        let id = "k70--unit-0123456789abcdef";
        p.devices.insert(id.into(), keyboard.clone());
        assert_eq!(p.check(&db), Ok(()));
        assert_eq!(p.lost_on_replug(&db).devices.get(id), Some(&keyboard));
        p.devices.insert("k70".into(), keyboard);
        assert!(p.check(&db).is_err());
    }

    #[test]
    fn a_profile_reads_back_as_written() {
        let profile = fps();
        let text = profile.to_toml();
        assert!(text.contains("[device.g502]\nonboard = 3\n"), "{text}");
        assert!(text.contains("    [\"z,q,s,d\", \"FF0000\"],\n"), "{text}");
        assert_eq!(Profile::parse(&text), Ok(profile));
        assert!(
            Profile::parse(HEADER).unwrap().is_empty(),
            "the header alone sets nothing"
        );
        // Odd characters survive.
        let odd = Profile {
            microphone: Some(MicrophoneSettings {
                preset: r#"C:\presets\"my" voice.toml"#.to_owned(),
            }),
            ..Profile::default()
        };
        assert_eq!(Profile::parse(&odd.to_toml()), Ok(odd));
    }

    #[test]
    fn a_profile_can_follow_a_game() {
        let db = DeviceDb::builtin().unwrap();
        let mut profile = fps();
        profile.programs = vec!["cs2.exe".to_owned(), "FortniteClient-Win64-Shipping.exe".to_owned()];
        profile.windows = Some(Pointer {
            speed: Some(10),
            acceleration: Some(false),
            ..Pointer::default()
        });
        assert_eq!(Profile::parse(&profile.to_toml()), Ok(profile.clone()));
        assert_eq!(profile.check(&db), Ok(()));
        assert!(profile.is_for("CS2.exe") && !profile.is_for("notepad.exe"));
        assert_eq!(profile.lost_on_replug(&db).windows, None);
        for bad in ["", "C:\\cs2.exe", " cs2.exe"] {
            profile.programs = vec![bad.to_owned()];
            assert!(profile.check(&db).is_err(), "{bad}");
        }
    }

    #[test]
    fn mistakes_are_named() {
        let db = DeviceDb::builtin().unwrap();
        assert_eq!(fps().check(&db), Ok(()));

        let error = |text: &str| Profile::parse(text).and_then(|profile| profile.check(&db)).unwrap_err();
        assert!(error("[device.g503]\nonboard = 1").contains("unknown device"));
        assert!(error("[device.g502]\nonboard = 0").contains("from 1"));
        assert!(error("[device.g502]\nbrightness = 1").contains("onboard"));
        assert!(error("[device.k70]\nonboard = 1").contains("not `onboard`"));
        assert!(error("[device.k70]\nbrightness = 4").contains("0 to 3"));
        assert!(error("[device.k70]\ncolours = [[\"nope\", \"FF0000\"]]").contains("nope"));
        assert!(error("[device.k70]\ncolours = [[\"all\", \"red\"]]").contains("red"));
        assert!(error("[microphone]\npreset = \"no-such-preset\"").contains("[microphone]"));
        // A typo is an error, not a field ignored.
        assert!(error("[device.g502]\nonbaord = 1").contains("onbaord"));
        assert!(error("[mouse]\nonboard = 1").contains("mouse"));
    }

    #[test]
    fn names_are_file_names() {
        for good in ["fps", "Work 2", "red-keys", "café_soir"] {
            assert_eq!(check_name(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            " fps",
            "fps ",
            "a/b",
            "a\\b",
            "x:y",
            "a.b",
            "con",
            "COM1",
            "lpt9",
            &"x".repeat(41),
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        assert_eq!(check_name("com10"), Ok(()));
    }

    #[test]
    fn files_are_found_whatever_the_case() {
        let folder = std::env::temp_dir().join(format!("rigsapp-profiles-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        assert!(list_in(&folder).unwrap().is_empty(), "no folder yet: no profile");

        let path = save_in(&folder, "FPS", &fps()).unwrap();
        assert_eq!(path, folder.join("FPS.toml"));
        // Same name in another case: the same file, renamed nothing.
        let mut changed = fps();
        changed.microphone = None;
        assert_eq!(save_in(&folder, "fps", &changed).unwrap(), path);
        let listed = load_in(&folder, "fPs").unwrap();
        assert_eq!(listed.name, "FPS");
        assert_eq!(listed.profile, Ok(changed));

        fs::write(folder.join("broken.toml"), "[device.g502\n").unwrap();
        fs::write(folder.join("notes.txt"), "not a profile").unwrap();
        let names: Vec<(String, bool)> = list_in(&folder)
            .unwrap()
            .into_iter()
            .map(|listed| (listed.name, listed.profile.is_ok()))
            .collect();
        assert_eq!(names, [("broken".to_owned(), false), ("FPS".to_owned(), true)]);
        assert!(load_in(&folder, "nothing").is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_active_profile_is_remembered_and_forgotten_with_its_file() {
        let folder = std::env::temp_dir().join(format!("rigsapp-active-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        assert_eq!(active_in(&folder).unwrap(), None, "nothing yet");
        set_active_in(&folder, None).unwrap();

        save_in(&folder, "FPS", &fps()).unwrap();
        save_in(&folder, "work", &Profile::default()).unwrap();
        set_active_in(&folder, Some("FPS")).unwrap();
        assert_eq!(active_in(&folder).unwrap().as_deref(), Some("FPS"));
        assert_eq!(list_in(&folder).unwrap().len(), 2, "active.txt is not a profile");
        assert!(set_active_in(&folder, Some("a/b")).is_err());

        // It stays active under another name, even one that differs by its case only.
        assert!(rename_in(&folder, "FPS", "Work").is_err(), "the name is taken");
        assert!(rename_in(&folder, "FPS", "a/b").is_err());
        for name in ["Fps", "game", "FPS"] {
            let active = active_in(&folder).unwrap().unwrap();
            rename_in(&folder, &active, name).unwrap();
            assert_eq!(active_in(&folder).unwrap().as_deref(), Some(name));
            assert_eq!(load_in(&folder, name).unwrap().profile, Ok(fps()));
            assert_eq!(list_in(&folder).unwrap().len(), 2);
        }

        // Deleting another profile keeps it; deleting it (whatever the case) forgets it.
        delete_in(&folder, "work").unwrap();
        assert_eq!(active_in(&folder).unwrap().as_deref(), Some("FPS"));
        delete_in(&folder, "fps").unwrap();
        assert_eq!(active_in(&folder).unwrap(), None);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_replug_undoes_the_keyboard_only() {
        let db = DeviceDb::builtin().unwrap();
        let lost = fps().lost_on_replug(&db);
        assert_eq!(lost.devices.keys().collect::<Vec<_>>(), ["k70"]);
        assert_eq!(lost.devices["k70"], fps().devices["k70"]);
        assert_eq!(lost.microphone, None, "the preset stays in the settings");
        assert!(Profile::default().lost_on_replug(&db).is_empty());
    }
}
