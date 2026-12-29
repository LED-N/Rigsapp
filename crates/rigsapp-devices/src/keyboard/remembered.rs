//! What Rigsapp remembers for a keyboard because the keyboard cannot: a Corsair NXP keyboard
//! stores one colour per key and nothing else, and shows them again after a replug at a
//! brightness of its own; a SteelSeries Apex or a Fnatic STREAK goes back to its own lighting.
//!
//! - When the active profile sets this keyboard, the profile is what the keyboard shows (the
//!   service applies it again after a replug): the colours and brightness chosen on the
//!   keyboard page go to that profile, or the next replug would bring the old ones back.
//! - Otherwise the keyboard shows its stored colours, and Rigsapp only remembers the
//!   brightness, in `%APPDATA%\Rigsapp\devices.toml`; for a keyboard that stores no colours,
//!   it remembers them there too:
//!
//! ```toml
//! [k70]
//! brightness = 2
//!
//! [apex]
//! brightness = 3
//! colours = [["all", "202020"], ["z,q,s,d", "FF0000"]]
//! ```
//!
//! That file is written by hand (temporary file, then renamed), like the profiles.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rigsapp_core::device_db::{DeviceDb, DeviceKind, DeviceSpec};
use rigsapp_core::light_show::Show;
use rigsapp_core::storage;
use rigsapp_hid::corsair_nxp as nxp;
use rigsapp_hid::key_colours::KeyColours;
use rigsapp_hid::listing::HidList;
use serde::Deserialize;

use crate::apply::{Outcome, PartReport};
use crate::keyboard::{AnyKeyboard, Board, stage};
use crate::open::{self, Family};
use crate::profiles::{self, Profile};
use crate::{Error, keys};

/// Written at the top of the file: its format.
const HEADER: &str = "\
# Rigsapp: what it remembers for a device that the device cannot keep itself.
# Written by Rigsapp when a setting is changed; a mistake is reported when it is read.
#
# [<id>]               a device, by its id (`rigsapp-cli list`)
#   brightness = 2     a keyboard: 0 (off) to 3 (full), shown again after a replug
#   colours = [[\"all\", \"202020\"], [\"z,q,s,d\", \"FF0000\"]]
#                      a keyboard that cannot store colours: shown again too, as in a profile
#   effects = { ... }  the same for its lighting effects, written by Rigsapp's window
";

/// What the file says of one device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[serde(default)]
    brightness: Option<u8>,
    /// Only for a keyboard that stores no colours. An empty list: every key off.
    #[serde(default)]
    colours: Option<Vec<(String, String)>>,
    #[serde(default)]
    effects: Show,
}

/// What a keyboard should show, as far as Rigsapp remembers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    /// The active profile, when it sets this keyboard: its name.
    pub profile: Option<String>,
    /// That profile's colours, over every key off, or those remembered for a keyboard that
    /// stores none. `None`: the keyboard's own (stored) lighting.
    pub colours: Option<KeyColours>,
    /// 0 (off) to 3; `None`: Rigsapp never set it.
    pub brightness: Option<u8>,
    /// What moves over the colours, for a keyboard that can show it.
    pub show: Show,
}

/// Where Rigsapp remembers: the profiles' folder and the devices' file. The programs use
/// [`Remembered::for_user`], the tests their own folder.
#[derive(Debug, Clone)]
pub struct Remembered {
    profiles: PathBuf,
    file: PathBuf,
}

impl Remembered {
    pub fn new(profiles: PathBuf, file: PathBuf) -> Self {
        Self { profiles, file }
    }

    /// The user's: `%APPDATA%\Rigsapp\profiles` and `%APPDATA%\Rigsapp\devices.toml`.
    pub fn for_user() -> Result<Self, Error> {
        let profiles = profiles::folder()?;
        let file = profiles.with_file_name("devices.toml");
        Ok(Self { profiles, file })
    }

    /// What keyboard `spec` should show. A profile that cannot be read sets nothing.
    pub fn look(&self, spec: &DeviceSpec) -> Result<Look, Error> {
        if let Some((name, profile)) = self.active_profile()?
            && let Some(settings) = settings_of(&profile, spec)
        {
            let changes = keys::parse_pairs(spec, &settings.colours)?;
            return Ok(Look {
                profile: Some(name),
                // A profile says every colour: the keys it does not name are off.
                colours: Some(keys::with_changes(&KeyColours::default(), &changes)),
                brightness: Some(settings.brightness.unwrap_or(nxp::MAX_BRIGHTNESS)),
                show: playable(spec, settings.effects.clone()),
            });
        }
        let entry = self.entries()?.remove(&spec.id).unwrap_or_default();
        let colours = match entry.colours {
            Some(pairs) if !Family::of(spec.protocol).stores_colours() => Some(keys::with_changes(
                &KeyColours::default(),
                &keys::parse_pairs(spec, &pairs)?,
            )),
            _ => None,
        };
        Ok(Look {
            profile: None,
            colours,
            brightness: entry.brightness,
            show: playable(spec, entry.effects),
        })
    }

    /// Remembers what keyboard `spec` shows now: in the active profile when it sets this
    /// keyboard (returns its name), otherwise the brightness (`None` forgets it), and the
    /// colours when the keyboard stores none, in the devices' file. A file that already says so
    /// is left alone.
    pub fn remember(
        &self,
        spec: &DeviceSpec,
        colours: &KeyColours,
        brightness: Option<u8>,
        show: &Show,
    ) -> Result<Option<String>, Error> {
        if let Some((name, mut profile)) = self.active_profile()?
            && let Some(id) = profile
                .devices
                .keys()
                .find(|id| id.eq_ignore_ascii_case(&spec.id))
                .cloned()
        {
            let before = profile.clone();
            let settings = profile.devices.entry(id).or_default();
            let theirs = keys::with_changes(&KeyColours::default(), &keys::parse_pairs(spec, &settings.colours)?);
            // The user's own way of writing the same colours is kept.
            if !keys::same_on_keys(spec, &theirs, colours) {
                settings.colours = keys::pairs_for(spec, colours);
            }
            if let Some(level) = brightness
                && level != settings.brightness.unwrap_or(nxp::MAX_BRIGHTNESS)
            {
                settings.brightness = Some(level);
            }
            settings.effects = show.clone();
            if profile != before {
                profiles::save_in(&self.profiles, &name, &profile)?;
            }
            return Ok(Some(name));
        }
        let mut entries = self.entries()?;
        let before = entries.clone();
        let entry = Entry {
            brightness,
            colours: (!Family::of(spec.protocol).stores_colours()).then(|| keys::pairs_for(spec, colours)),
            effects: show.clone(),
        };
        if entry == Entry::default() {
            entries.remove(&spec.id);
        } else {
            entries.insert(spec.id.clone(), entry);
        }
        if entries != before {
            self.save(&entries)?;
        }
        Ok(None)
    }

    /// The keyboard goes back to its own lighting: nothing is remembered for it any more.
    /// Refused while the active profile sets it.
    pub fn forget(&self, spec: &DeviceSpec) -> Result<(), Error> {
        if let Some((name, profile)) = self.active_profile()?
            && settings_of(&profile, spec).is_some()
        {
            return Err(format!("profile \"{name}\" sets the colours of the {}", spec.name).into());
        }
        let mut entries = self.entries()?;
        if entries.remove(&spec.id).is_some() {
            self.save(&entries)?;
        }
        Ok(())
    }

    /// The active profile, read; `None`: none, or its file is gone or cannot be read.
    fn active_profile(&self) -> Result<Option<(String, Profile)>, Error> {
        let Some(name) = profiles::active_in(&self.profiles)? else {
            return Ok(None);
        };
        let Ok(listed) = profiles::load_in(&self.profiles, &name) else {
            return Ok(None);
        };
        Ok(listed.profile.ok().map(|profile| (listed.name, profile)))
    }

    fn entries(&self) -> Result<BTreeMap<String, Entry>, Error> {
        let text = match fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(error) => return Err(error.into()),
        };
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
        toml::from_str(text).map_err(|error| {
            Error::Message(format!(
                "{} cannot be read ({}): fix the file or delete it",
                self.file.display(),
                error.to_string().trim_end()
            ))
        })
    }

    fn save(&self, entries: &BTreeMap<String, Entry>) -> Result<(), Error> {
        let mut text = HEADER.to_owned();
        for (id, entry) in entries {
            // Ids of the device base are one word: a bare TOML key.
            text.push_str(&format!("\n[{id}]\n"));
            if let Some(brightness) = entry.brightness {
                text.push_str(&format!("brightness = {brightness}\n"));
            }
            if let Some(colours) = &entry.colours {
                text.push_str(&profiles::colours_toml(colours));
            }
            text.push_str(&profiles::effects_toml(&entry.effects));
        }
        Ok(storage::atomic(&self.file, text.as_bytes())?)
    }

    /// The file of the devices (for a message).
    pub fn file(&self) -> &Path {
        &self.file
    }
}

/// Effects this keyboard can play; a file changed by hand may name others.
fn playable(spec: &DeviceSpec, show: Show) -> Show {
    match profiles::check_effects(spec, &show) {
        Ok(()) => show,
        Err(_) => Show::default(),
    }
}

/// What `profile` sets on device `spec`, if anything.
fn settings_of<'a>(profile: &'a Profile, spec: &DeviceSpec) -> Option<&'a profiles::DeviceSettings> {
    profile
        .devices
        .iter()
        .find(|(id, _)| id.eq_ignore_ascii_case(&spec.id))
        .map(|(_, settings)| settings)
}

/// Shows again, on the keyboards plugged in that no active profile sets, what Rigsapp remembers
/// for them and a replug undid: the brightness, with the keyboard's stored colours or, for one
/// that stores none, the colours remembered. In RAM. On the devices `only` names (their ids; `None`: every device); the first
/// keyboard of each model. A keyboard with nothing remembered is left alone: it shows its own
/// lighting by itself.
pub fn restore_look(only: Option<&[String]>) -> Result<Vec<PartReport>, Error> {
    let remembered = Remembered::for_user()?;
    let db = DeviceDb::builtin()?;
    let mut reports = Vec::new();
    for spec in db.devices() {
        let wanted = only.is_none_or(|ids| ids.iter().any(|id| id.eq_ignore_ascii_case(&spec.id)));
        if !wanted || spec.kind != DeviceKind::Keyboard {
            continue;
        }
        let look = remembered.look(spec)?;
        if look.profile.is_some() || (look.brightness.is_none() && look.colours.is_none()) {
            continue;
        }
        // This keyboard only: the others are left alone.
        let list = HidList::of([open::wanted(spec)])?;
        let Some((spec, endpoint)) = open::plugged_devices(&list, &db).into_iter().next() else {
            continue;
        };
        let part = spec.name.clone();
        let shown = open::open(&list, spec, endpoint)
            .and_then(AnyKeyboard::from_opened)
            .and_then(|mut keyboard| show_look(keyboard.board.as_mut(), &keyboard.spec, look));
        reports.push(PartReport {
            part,
            outcome: match shown {
                Ok(lines) => Outcome::Applied(lines),
                Err(error) => Outcome::Failed(error.to_string()),
            },
        });
    }
    Ok(reports)
}

/// Makes the keyboard show `look`; says what was done.
fn show_look(board: &mut dyn Board, spec: &DeviceSpec, look: Look) -> Result<Vec<String>, Error> {
    let brightness = look.brightness.unwrap_or(nxp::MAX_BRIGHTNESS);
    let (colours, which) = match look.colours {
        // An effect is then played by the service, from this picture on.
        Some(colours) => (stage::first_picture(spec, &colours, &look.show), "remembered"),
        None => match board.state()?.stored {
            Some(stored) => (stored.colours, "stored"),
            None => return Ok(Vec::new()),
        },
    };
    board.show(&colours, brightness)?;
    Ok(vec![format!(
        "brightness {brightness} of {} shown again, with the {which} colours",
        nxp::MAX_BRIGHTNESS
    )])
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::color::Rgb;
    use rigsapp_hid::fake::SimulatedApex;
    use rigsapp_hid::steelseries_apex::ApexDevice;

    use super::*;
    use crate::profiles::DeviceSettings;
    use crate::test_support::TempDir;

    fn k70() -> DeviceSpec {
        DeviceDb::builtin().unwrap().find_id("k70").unwrap().clone()
    }

    fn remembered(dir: &TempDir) -> Remembered {
        Remembered::new(dir.0.join("profiles"), dir.0.join("devices.toml"))
    }

    fn picture(spec: &DeviceSpec, words: &[&str]) -> KeyColours {
        keys::with_changes(&KeyColours::default(), &keys::parse_changes(spec, words).unwrap())
    }

    #[test]
    fn without_a_profile_only_the_brightness_is_remembered() {
        let dir = TempDir::new("remembered-file");
        let spec = k70();
        let here = remembered(&dir);
        assert_eq!(here.look(&spec).unwrap(), Look::default(), "nothing yet");

        let red = KeyColours::uniform(Rgb::new(0xFF, 0, 0));
        assert_eq!(here.remember(&spec, &red, Some(2), &Show::default()).unwrap(), None);
        assert_eq!(
            here.look(&spec).unwrap(),
            Look {
                profile: None,
                colours: None,
                brightness: Some(2),
                ..Look::default()
            }
        );
        let text = fs::read_to_string(here.file()).unwrap();
        assert!(text.ends_with("\n[k70]\nbrightness = 2\n"), "{text}");

        // Saying the same again writes nothing; forgetting removes the entry.
        let written = fs::metadata(here.file()).unwrap().modified().unwrap();
        here.remember(&spec, &red, Some(2), &Show::default()).unwrap();
        assert_eq!(fs::metadata(here.file()).unwrap().modified().unwrap(), written);
        here.remember(&spec, &red, None, &Show::default()).unwrap();
        assert_eq!(here.look(&spec).unwrap(), Look::default());

        // A file someone broke is reported, not overwritten.
        fs::write(here.file(), "[k70]\nbrightnes = 2\n").unwrap();
        assert!(here.look(&spec).is_err());
        assert!(here.remember(&spec, &red, Some(1), &Show::default()).is_err());
        assert_eq!(fs::read_to_string(here.file()).unwrap(), "[k70]\nbrightnes = 2\n");
    }

    #[test]
    fn the_active_profile_that_sets_the_keyboard_takes_the_changes() {
        let dir = TempDir::new("remembered-profile");
        let spec = k70();
        let here = remembered(&dir);
        let folder = dir.0.join("profiles");

        let mut profile = Profile::default();
        profile.devices.insert(
            "k70".to_owned(),
            DeviceSettings {
                colours: vec![
                    ("all".to_owned(), "202020".to_owned()),
                    ("z,q,s,d".to_owned(), "ff0000".to_owned()),
                ],
                ..DeviceSettings::default()
            },
        );
        profiles::save_in(&folder, "Jeu", &profile).unwrap();
        // Not the active one: it sets nothing here.
        assert_eq!(here.look(&spec).unwrap(), Look::default());

        profiles::set_active_in(&folder, Some("jeu")).unwrap();
        let theirs = picture(&spec, &["all", "202020", "z,q,s,d", "ff0000"]);
        assert_eq!(
            here.look(&spec).unwrap(),
            Look {
                profile: Some("Jeu".to_owned()),
                colours: Some(theirs.clone()),
                brightness: Some(nxp::MAX_BRIGHTNESS),
                ..Look::default()
            }
        );

        // The same colours and the brightness it already means: the file is left as written.
        assert_eq!(
            here.remember(&spec, &theirs, Some(nxp::MAX_BRIGHTNESS), &Show::default())
                .unwrap()
                .as_deref(),
            Some("Jeu")
        );
        assert_eq!(profiles::load_in(&folder, "jeu").unwrap().profile, Ok(profile));

        // Other colours and another brightness: written to the profile, not to the file.
        let mine = picture(&spec, &["all", "202020", "z,q,s,d", "00ff00", "esc", "0000ff"]);
        here.remember(&spec, &mine, Some(1), &Show::default()).unwrap();
        let look = here.look(&spec).unwrap();
        assert_eq!(look.brightness, Some(1));
        assert!(keys::same_on_keys(&spec, look.colours.as_ref().unwrap(), &mine));
        assert!(!here.file().exists());
        let saved = profiles::load_in(&folder, "jeu").unwrap().profile.unwrap();
        assert_eq!(saved.devices["k70"].colours[0], ("all".to_owned(), "202020".to_owned()));

        // A profile that leaves the keyboard out: the file again.
        profiles::save_in(&folder, "souris", &Profile::default()).unwrap();
        profiles::set_active_in(&folder, Some("souris")).unwrap();
        assert_eq!(here.remember(&spec, &mine, Some(2), &Show::default()).unwrap(), None);
        assert_eq!(here.look(&spec).unwrap().brightness, Some(2));
        // An active profile whose file is gone or broken sets nothing.
        fs::write(folder.join("souris.toml"), "[device.k70\n").unwrap();
        assert_eq!(here.look(&spec).unwrap().profile, None);
    }

    #[test]
    fn a_keyboard_that_stores_nothing_has_its_colours_remembered() {
        let dir = TempDir::new("remembered-apex");
        let spec = DeviceDb::builtin().unwrap().find_id("apex").unwrap().clone();
        let here = remembered(&dir);
        assert_eq!(here.look(&spec).unwrap(), Look::default(), "its own lighting");

        let picture = picture(&spec, &["all", "202020", "z,q,s,d", "ff0000"]);
        assert_eq!(here.remember(&spec, &picture, None, &Show::default()).unwrap(), None);
        // Beside another keyboard's brightness.
        here.remember(&k70(), &KeyColours::default(), Some(2), &Show::default())
            .unwrap();
        let look = here.look(&spec).unwrap();
        assert_eq!((look.colours.as_ref(), look.brightness), (Some(&picture), None));

        // Shown again after a replug.
        let mut board = ApexDevice::new(SimulatedApex::tkl_gen3());
        assert_eq!(show_look(&mut board, &spec, look).unwrap().len(), 1);
        assert_eq!(board.transport().keys[&0x1A], Rgb::new(0xFF, 0, 0));
        assert_eq!(board.transport().keys[&0x29], Rgb::new(0x20, 0x20, 0x20));

        // Every key off is remembered too, and is not "nothing".
        here.remember(&spec, &KeyColours::default(), Some(3), &Show::default())
            .unwrap();
        assert_eq!(here.look(&spec).unwrap().colours, Some(KeyColours::default()));
        here.forget(&spec).unwrap();
        assert_eq!(here.look(&spec).unwrap(), Look::default());
        assert_eq!(here.look(&k70()).unwrap().brightness, Some(2));

        // A profile that sets it decides: its lighting cannot be given back meanwhile.
        let folder = dir.0.join("profiles");
        let mut profile = Profile::default();
        profile.devices.insert("apex".to_owned(), DeviceSettings::default());
        profiles::save_in(&folder, "jeu", &profile).unwrap();
        profiles::set_active_in(&folder, Some("jeu")).unwrap();
        assert!(here.forget(&spec).unwrap_err().to_string().contains("jeu"));
    }

    #[test]
    fn effects_are_remembered_and_only_where_they_can_be_played() {
        use rigsapp_core::light_show::{Colour, Echo, Reaction, preset};

        let dir = TempDir::new("remembered-effects");
        let spec = DeviceDb::builtin().unwrap().find_id("apex").unwrap().clone();
        let here = remembered(&dir);
        let mut show = Show {
            reaction: Some(Reaction {
                echo: Echo::Ripple,
                colour: Colour([0xFF, 0x4C, 2]),
                lasts_ms: 800,
            }),
            ..Show::default()
        };
        show.set_effect(&["z".to_owned(), "space".to_owned()], preset("ice"));
        let colours = picture(&spec, &["all", "202020"]);
        here.remember(&spec, &colours, Some(3), &show).unwrap();
        assert_eq!(
            here.look(&spec).unwrap().show,
            show,
            "{}",
            fs::read_to_string(here.file()).unwrap()
        );

        // The same in a profile, beside its other settings.
        let folder = dir.0.join("profiles");
        let mut profile = Profile::default();
        profile.devices.insert("apex".to_owned(), DeviceSettings::default());
        profiles::save_in(&folder, "jeu", &profile).unwrap();
        profiles::set_active_in(&folder, Some("jeu")).unwrap();
        assert!(here.look(&spec).unwrap().show.is_empty());
        here.remember(&spec, &colours, Some(2), &show).unwrap();
        let look = here.look(&spec).unwrap();
        assert_eq!((look.brightness, look.show), (Some(2), show.clone()));
        let saved = profiles::load_in(&folder, "jeu").unwrap().profile.unwrap();
        saved.check(&DeviceDb::builtin().unwrap()).unwrap();

        // A keyboard that only stores still colours.
        let mut wrong = Profile::default();
        let settings = DeviceSettings {
            effects: show,
            ..DeviceSettings::default()
        };
        wrong.devices.insert("k70".to_owned(), settings);
        assert!(wrong.check(&DeviceDb::builtin().unwrap()).is_err());
    }
}
