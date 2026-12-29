//! What a keyboard with magnetic switches (the Apex Pro) keeps in its own memory: a setup of
//! the user written in one of its five profiles, so that it works without Rigsapp, and the
//! profiles as they were before Rigsapp first wrote.
//!
//! Every write goes through [`Safeguards`]: refused while the vendor's software runs, one
//! Rigsapp program at a time, after a new backup of the five profiles. The rest is the
//! keyboard's ([`ApexDevice::write_profile`]): read back, and undone when it did not take.

use std::path::PathBuf;

use rigsapp_core::actions::Library;
use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::keyboard_setup::Setup;
use rigsapp_core::screen::{Canvas, Facts, Page};
use rigsapp_hid::Transport;
use rigsapp_hid::steelseries_apex::{ApexDevice, PROFILES};

use crate::safeguards::Safeguards;
use crate::tuned::{KeyTable, Own};
use crate::{Error, backups, kept_macros};

/// The names of the five profiles.
pub fn names<T: Transport>(apex: &mut ApexDevice<T>) -> Result<Vec<String>, Error> {
    (0..PROFILES)
        .map(|profile| Ok(apex.read_profile_name(profile)?))
        .collect()
}

/// The keyboard whose memory is written.
pub struct Keyboard<'a, T: Transport> {
    pub apex: &'a mut ApexDevice<T>,
    pub spec: &'a DeviceSpec,
    /// Its USB serial number, as Windows knows it.
    pub unit: Option<&'a str>,
}

/// What to write in a profile.
#[derive(Debug, Clone)]
pub struct Content {
    pub setup: Setup,
    /// The profile's name.
    pub name: String,
    /// The user's macros: those the keyboard can play by itself go with the keys that play them
    /// ([`kept_macros`]).
    pub library: Library,
}

/// Writes `content` in profile `profile` (0 to 4): what the keys do now, `own` for
/// what the setup leaves out, and the first picture or text of its screen. The screen's other
/// pages need Rigsapp. Returns the backup taken before; `None`: the profile already was so.
///
/// The macros of the keys the setup leaves alone, and what nobody documents, stay as this
/// profile has them.
pub fn store<T: Transport>(
    keyboard: &mut Keyboard<T>,
    table: &KeyTable,
    own: &Own,
    content: &Content,
    profile: u8,
    guards: &Safeguards,
) -> Result<Option<PathBuf>, Error> {
    let Content { setup, name, library } = content;
    guards.refuse_if_vendor_app_runs(keyboard.spec.vendor_id)?;
    let _alone = guards.lock()?;
    let before = keyboard.apex.read_profile(profile)?;
    let mut image = before.clone();
    table.fill(&mut image, own, setup);
    image.set_macros(&kept_macros::of(table, setup, library).1)?;
    image.set_name(name);
    if let Some(canvas) = still(setup) {
        image.set_screen(table.board(), canvas.bytes());
    }
    if image == before {
        return Ok(None);
    }
    let (path, backup) = backups::take_apex_backup(keyboard.apex, keyboard.spec, keyboard.unit, guards.backup_dir())?;
    keyboard.apex.write_profile(profile, &image, &backup)?;
    Ok(Some(path))
}

/// Puts profile `profile` (0 to 4) back as it was before Rigsapp first wrote in this keyboard.
/// Returns the backup taken before; `None`: it already was so.
pub fn restore<T: Transport>(
    keyboard: &mut Keyboard<T>,
    profile: u8,
    guards: &Safeguards,
) -> Result<Option<PathBuf>, Error> {
    guards.refuse_if_vendor_app_runs(keyboard.spec.vendor_id)?;
    let _alone = guards.lock()?;
    let original = original(keyboard.spec, keyboard.unit, guards)
        .ok_or("no backup of this keyboard from before Rigsapp wrote in it")?;
    let original = rigsapp_hid::steelseries_apex::MemoryBackup::from_text(&std::fs::read_to_string(original)?)?;
    if original.memory.bytes(profile) == keyboard.apex.read_memory()?.bytes(profile) {
        return Ok(None);
    }
    let (path, _) = backups::take_apex_backup(keyboard.apex, keyboard.spec, keyboard.unit, guards.backup_dir())?;
    keyboard.apex.restore_profile(profile, &original)?;
    Ok(Some(path))
}

/// The backup from before Rigsapp first wrote in this keyboard.
pub fn original(spec: &DeviceSpec, unit: Option<&str>, guards: &Safeguards) -> Option<PathBuf> {
    backups::original(guards.backup_dir(), &spec.name, unit)
}

/// What the screen can show without Rigsapp: the first text or picture (the first one of an
/// animation).
fn still(setup: &Setup) -> Option<Canvas> {
    let facts = Facts::default();
    let pages = &setup.screen.as_ref()?.pages;
    let page = pages.iter().find(|page| {
        matches!(page, Page::Text { .. } | Page::Picture { .. } | Page::Animation { .. }) && !page.is_empty(&facts)
    })?;
    Some(page.draw(&facts))
}

#[cfg(test)]
mod tests {
    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_core::keyboard_setup::{KeyAction, Part, Shortcuts, Touch};
    use rigsapp_core::screen::Screen;
    use rigsapp_hid::fake::SimulatedApex;

    use super::*;
    use crate::test_support::{TempDir, lock_name, safeguards};

    fn setup() -> Setup {
        let mut shortcuts = Shortcuts::default();
        shortcuts.normal.insert("capslock".to_owned(), KeyAction::Nothing);
        Setup {
            touch: Some(Touch {
                tap: true,
                ..Touch::default()
            }),
            shortcuts: Some(shortcuts),
            screen: Some(Screen {
                pages: vec![Page::System, Page::Text { text: "Hi".to_owned() }],
                stay: 5,
            }),
            light: None,
        }
    }

    fn content(name: &str) -> Content {
        Content {
            setup: setup(),
            name: name.to_owned(),
            library: Library::default(),
        }
    }

    #[test]
    fn the_keyboard_gets_the_macros_it_can_play() {
        use crate::kept_macros::tests::{setup_with, typing};

        let db = DeviceDb::builtin().unwrap();
        let spec = db.find_id("apex").unwrap();
        let table = KeyTable::of(spec).unwrap();
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let before = apex.read_memory().unwrap();
        let own = Own::read(&mut apex).unwrap();
        let folder = TempDir::new("stored-macros");
        let guards = safeguards(&folder.0, "stored-macros");
        let mut keyboard = Keyboard {
            apex: &mut apex,
            spec,
            unit: None,
        };
        let mut write = |made: &[&str]| {
            let made: Vec<_> = made.iter().map(|&key| (key, typing(key))).collect();
            let (setup, library) = setup_with(&made);
            let content = Content {
                setup,
                library,
                name: "Macros".to_owned(),
            };
            let backup = store(&mut keyboard, &table, &own, &content, 4, &guards).unwrap();
            let keys = keyboard.apex.read_macro_keys(4).unwrap();
            let image = keyboard.apex.read_profile(4).unwrap();
            assert!(image.macros().unwrap().into_keys().eq(keys.clone()));
            (backup.is_some(), keys)
        };
        let number = |key: &str| table.numbers(key)[0];
        let mut both = vec![number("f5"), number("f6")];
        both.sort_unstable();
        assert_eq!(write(&["f5", "f6"]), (true, both.clone()));
        assert_eq!(write(&["f5", "f6"]), (false, both), "already so");
        assert_eq!(write(&["f6"]), (true, vec![number("f6")]));
        assert_eq!(write(&[]), (true, vec![]));
        restore(&mut keyboard, 4, &guards).unwrap();
        assert_eq!(keyboard.apex.read_memory().unwrap(), before);
    }

    #[test]
    fn a_setup_is_kept_by_the_keyboard_and_undone() {
        let db = DeviceDb::builtin().unwrap();
        let spec = db.devices().iter().find(|spec| spec.id == "apex").unwrap();
        let table = KeyTable::of(spec).unwrap();
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let before = apex.read_memory().unwrap();
        let own = Own::read(&mut apex).unwrap();
        let folder = TempDir::new("stored");
        let guards = safeguards(&folder.0, "stored");
        let mut keyboard = Keyboard {
            apex: &mut apex,
            spec,
            unit: None,
        };
        assert!(restore(&mut keyboard, 4, &guards).is_err(), "never written: no backup");
        let write = |keyboard: &mut Keyboard<_>| {
            store(keyboard, &table, &own, &content("Counter-Strike 2"), 4, &guards).unwrap()
        };
        let backup = write(&mut keyboard).unwrap();
        assert!(backup.to_string_lossy().ends_with("_original.toml"), "{backup:?}");
        assert_eq!(write(&mut keyboard), None, "already so");
        assert_eq!(names(keyboard.apex).unwrap()[4], "Counter-Strike 2");
        // Plugged in with this profile, it does what the setup says; the screen, its still page.
        let stored = keyboard.apex.read_profile(4).unwrap();
        assert!(stored.tuning(table.board()).tap);
        assert_eq!(&stored.screen(table.board()), still(&setup()).unwrap().bytes());
        assert_eq!(keyboard.apex.transport().erased, 1);
        for other in 0..4 {
            let now = keyboard.apex.read_memory().unwrap();
            assert_eq!(now.bytes(other), before.bytes(other), "profile {other}");
        }

        assert!(restore(&mut keyboard, 4, &guards).unwrap().is_some());
        assert_eq!(keyboard.apex.read_memory().unwrap(), before);
        assert_eq!(restore(&mut keyboard, 4, &guards).unwrap(), None);
        assert_eq!(folder.files().len(), 2);
    }

    #[test]
    fn its_sisters_keep_a_setup_and_macros_too() {
        use crate::kept_macros::tests::{setup_with, typing};

        let db = DeviceDb::builtin().unwrap();
        for product_id in [0x1628, 0x1660, 0x1662] {
            let spec = db.find(0x1038, product_id).unwrap();
            let table = KeyTable::of(spec).unwrap();
            let mut apex = ApexDevice::of(table.board(), SimulatedApex::tkl_gen3()).without_pauses();
            let before = apex.read_memory().unwrap();
            let own = Own::read(&mut apex).unwrap();
            let folder = TempDir::new(&format!("stored-{product_id:04x}"));
            let guards = safeguards(&folder.0, &format!("stored-{product_id:04x}"));
            let mut keyboard = Keyboard {
                apex: &mut apex,
                spec,
                unit: None,
            };
            let (mut setup, library) = setup_with(&[("f5", typing("f5"))]);
            setup.screen = self::setup().screen;
            let content = Content {
                setup,
                library,
                name: "Sister".to_owned(),
            };
            assert!(
                store(&mut keyboard, &table, &own, &content, 4, &guards)
                    .unwrap()
                    .is_some()
            );
            let stored = keyboard.apex.read_profile(4).unwrap();
            assert_eq!(stored.name(), "Sister");
            assert!(stored.macros().unwrap().into_keys().eq([table.numbers("f5")[0]]));
            let read = table.setup_of(&stored, &own);
            assert_eq!(read.touch.is_some(), table.board().has_depths());
            // It takes back what it holds.
            let shortcuts = Part::Shortcuts {
                shortcuts: read.shortcuts,
            };
            assert_eq!(table.refuses(&shortcuts), None, "{product_id:04X}");
            restore(&mut keyboard, 4, &guards).unwrap();
            assert_eq!(keyboard.apex.read_memory().unwrap(), before);
        }
    }

    #[test]
    fn nothing_is_written_while_the_vendor_s_software_runs() {
        let db = DeviceDb::builtin().unwrap();
        let spec = db.devices().iter().find(|spec| spec.id == "apex").unwrap();
        let table = KeyTable::of(spec).unwrap();
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let own = Own::read(&mut apex).unwrap();
        let folder = TempDir::new("stored-vendor");
        let guards = Safeguards::new(
            folder.0.clone(),
            |_| Ok(Some("SteelSeries GG")),
            lock_name("stored-vendor"),
        );
        let mut keyboard = Keyboard {
            apex: &mut apex,
            spec,
            unit: None,
        };
        let refused = store(&mut keyboard, &table, &own, &content("Rigsapp"), 0, &guards);
        assert!(refused.unwrap_err().to_string().contains("SteelSeries GG"));
        assert_eq!(apex.transport().erased, 0);
        assert!(folder.files().is_empty());
    }
}
