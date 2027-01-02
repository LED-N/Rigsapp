//! What the user chose for the light every device shows together, kept from one start to the
//! next. The devices themselves are lit by [`crate::keyboard`], [`crate::logitech`] and
//! [`crate::mouse`].

use std::io;
use std::path::PathBuf;

use rigsapp_core::light_sync::{OwnLight, OwnLights, Sync};
use rigsapp_core::storage;

use crate::log;

const FILE: &str = "light-sync.json";
const MAX_FILE: u64 = 64 * 1024;

pub struct LightSync {
    sync: Sync,
    /// `None`: the file could not be read, and is not written over.
    file: Option<PathBuf>,
}

impl LightSync {
    pub fn load() -> Self {
        match storage::folder() {
            Ok(folder) => Self::at(folder.join(FILE)),
            Err(error) => {
                log::line(format_args!("Shared light not kept: {error}."));
                Self {
                    sync: Sync::default(),
                    file: None,
                }
            }
        }
    }

    fn at(file: PathBuf) -> Self {
        let read = storage::load::<Sync>(&file, MAX_FILE).and_then(|sync| {
            sync.look.check().map_err(io::Error::other)?;
            Ok(sync)
        });
        let (sync, file) = match read {
            Ok(sync) => (sync, Some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Sync::default(), Some(file)),
            Err(error) => {
                log::line(format_args!("Shared light not read, off: {error}."));
                (Sync::default(), None)
            }
        };
        Self { sync, file }
    }

    pub fn get(&self) -> &Sync {
        &self.sync
    }

    /// `false`: nothing changed.
    pub fn set(&mut self, sync: Sync) -> Result<bool, String> {
        sync.look.check()?;
        if sync == self.sync {
            return Ok(false);
        }
        if let Some(file) = &self.file {
            storage::save(file, &sync).map_err(|error| format!("the shared light could not be saved: {error}"))?;
        }
        self.sync = sync;
        Ok(true)
    }

    /// Until the next start, or until the user chooses: every device shows the same light, or
    /// each its own.
    pub fn set_for_now(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.sync.on, on) != on
    }

    /// The user lights this device by itself: it no longer follows. `false`: it did not.
    pub fn leave_out(&mut self, device: &str) -> bool {
        if self.sync.look_of(device).is_none() {
            return false;
        }
        let mut sync = self.sync.clone();
        sync.left_out.insert(device.to_owned());
        self.set(sync).unwrap_or_else(|error| {
            log::line(format_args!("{device} still follows the others: {error}."));
            false
        })
    }
}

/// What the user chose for each light of the PC itself, kept likewise. Shown by
/// [`crate::cooling`].
pub struct CaseLights {
    own: OwnLights,
    file: Option<PathBuf>,
}

const CASE_FILE: &str = "case-lights.json";
/// Of one PC. A device that left keeps its light for when it comes back.
const MAX_PARTS: usize = 64;

impl CaseLights {
    pub fn load() -> Self {
        let Ok(folder) = storage::folder() else {
            return Self {
                own: OwnLights::new(),
                file: None,
            };
        };
        Self::at(folder.join(CASE_FILE))
    }

    fn at(file: PathBuf) -> Self {
        let read = storage::load::<OwnLights>(&file, MAX_FILE).and_then(|own| {
            check(&own).map_err(io::Error::other)?;
            Ok(own)
        });
        let (own, file) = match read {
            Ok(own) => (own, Some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (OwnLights::new(), Some(file)),
            Err(error) => {
                log::line(format_args!("Lights of the PC not read, as they came: {error}."));
                (OwnLights::new(), None)
            }
        };
        Self { own, file }
    }

    pub fn get(&self) -> &OwnLights {
        &self.own
    }

    /// Those that changed.
    pub fn set(&mut self, own: OwnLights) -> Result<Vec<String>, String> {
        check(&own)?;
        let mut changed: Vec<String> = (own.keys().chain(self.own.keys()))
            .filter(|part| own.get(*part) != self.own.get(*part))
            .cloned()
            .collect();
        changed.sort();
        changed.dedup();
        if !changed.is_empty() {
            if let Some(file) = &self.file {
                storage::save(file, &own).map_err(|error| format!("the lights could not be saved: {error}"))?;
            }
            self.own = own;
            for part in &changed {
                match self.own.get(part) {
                    Some(light) => log::line(format_args!("Lights of the PC: \"{part}\" set to {light:?}.")),
                    None => log::line(format_args!("Lights of the PC: \"{part}\" has its own light back.")),
                }
            }
        }
        Ok(changed)
    }
}

fn check(own: &OwnLights) -> Result<(), String> {
    if own.len() > MAX_PARTS {
        return Err("too many lights".to_owned());
    }
    own.values().try_for_each(|light| match light {
        OwnLight::Dark => Ok(()),
        OwnLight::Look(look) => look.check(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_is_kept_and_a_broken_file_is_left_alone() {
        let folder = std::env::temp_dir().join(format!("rigsapp-light-sync-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(FILE);

        let mut light = LightSync::at(file.clone());
        assert!(!light.get().on && !light.leave_out("k70"), "off: nothing to leave");
        let mut sync = Sync {
            on: true,
            ..Sync::default()
        };
        assert_eq!(light.set(sync.clone()), Ok(true));
        assert_eq!(light.set(sync.clone()), Ok(false));
        assert!(light.leave_out("k70") && !light.leave_out("k70"));
        assert!(LightSync::at(file.clone()).get().look_of("k70").is_none());
        assert!(LightSync::at(file.clone()).get().look_of("g502").is_some());
        sync.look.period_ms = 10;
        assert!(light.set(sync).is_err());

        std::fs::write(&file, "{").unwrap();
        let mut broken = LightSync::at(file.clone());
        assert!(!broken.get().on);
        broken.set(light.get().clone()).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_light_of_each_part_is_kept() {
        let folder = std::env::temp_dir().join(format!("rigsapp-case-lights-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(CASE_FILE);
        let mut lights = CaseLights::at(file.clone());
        let mut own = OwnLights::from([("board".to_owned(), OwnLight::Dark)]);
        assert_eq!(lights.set(own.clone()).unwrap(), ["board"]);
        assert!(lights.set(own.clone()).unwrap().is_empty());
        own.insert("hub".to_owned(), OwnLight::Look(Default::default()));
        assert_eq!(lights.set(own.clone()).unwrap(), ["hub"]);
        assert_eq!(*CaseLights::at(file).get(), own);
        assert_eq!(lights.set(OwnLights::new()).unwrap(), ["board", "hub"], "as they came");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
