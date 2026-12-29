//! The user's own presets for a webcam: every setting of the camera and what Rigsapp adjusts,
//! under a name. Kept by camera (`%APPDATA%\Rigsapp\webcam-presets.json`): another model has
//! other settings and other ranges.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use rigsapp_backdrop::{Adjust, Adjustment};
use rigsapp_core::storage;
use serde::{Deserialize, Serialize};

use super::{Reading, Setting, Settings, same};

const FILE: &str = "webcam-presets.json";
const MAX_FILE: u64 = 256 * 1024;
const MAX_NAME: usize = 40;
/// By camera.
pub const MOST: usize = 24;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub settings: Settings,
    /// `Adjustment::id`, and its value; those left out change nothing.
    adjust: BTreeMap<String, i32>,
}

impl Preset {
    /// The camera as it is now.
    pub fn of(readings: &[Reading], adjust: &Adjust) -> Self {
        let setting = |reading: &Reading| Setting {
            value: reading.value,
            auto: reading.auto,
        };
        Self {
            settings: readings.iter().map(|one| (one.control, setting(one))).collect(),
            adjust: adjust.changes().map(|(id, value)| (id.to_owned(), value)).collect(),
        }
    }

    pub fn adjust(&self) -> Adjust {
        let mut adjust = Adjust::default();
        for (id, value) in &self.adjust {
            if let Some(adjustment) = Adjustment::from_id(id) {
                adjust.set(adjustment, *value);
            }
        }
        adjust
    }

    /// Whether the camera is set so.
    pub fn is_now(&self, readings: &[Reading], adjust: &Adjust) -> bool {
        self.adjust() == *adjust
            && readings.iter().all(|reading| {
                let setting = self.settings.get(&reading.control);
                setting.is_none_or(|setting| same(reading, *setting))
            })
    }
}

/// By camera ([`Camera::key`](super::Camera::key)), then by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Presets {
    cameras: BTreeMap<String, BTreeMap<String, Preset>>,
}

impl Presets {
    pub fn path() -> io::Result<PathBuf> {
        Ok(storage::folder()?.join(FILE))
    }

    /// None when there is no file yet.
    pub fn load(path: &Path) -> io::Result<Self> {
        match storage::load(path, MAX_FILE) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            other => other,
        }
    }

    pub fn of(&self, camera: &str) -> impl Iterator<Item = (&str, &Preset)> {
        let presets = self.cameras.get(camera).into_iter().flatten();
        presets.map(|(name, preset)| (name.as_str(), preset))
    }

    /// One of the same name is replaced. Returns the name kept.
    pub fn add(&mut self, camera: &str, name: &str, preset: Preset) -> io::Result<String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let refused = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
            return refused("a name has 1 to 40 characters");
        }
        let presets = self.cameras.entry(camera.to_owned()).or_default();
        if presets.len() >= MOST && !presets.contains_key(&name) {
            return refused("no more than 24 presets for a webcam");
        }
        presets.insert(name.clone(), preset);
        Ok(name)
    }

    pub fn remove(&mut self, camera: &str, name: &str) {
        if let Some(presets) = self.cameras.get_mut(camera) {
            presets.remove(name);
            if presets.is_empty() {
                self.cameras.remove(camera);
            }
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        storage::save(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::super::simulated::Simulated;
    use super::super::{Control, apply, read};
    use super::*;

    #[test]
    fn a_preset_brings_the_camera_back() {
        let mut camera = Simulated::default();
        let mut adjust = Adjust::default();
        let set = |camera: &mut Simulated, control, value| {
            let readings = read(camera).unwrap();
            let setting = Setting { value, auto: false };
            apply(camera, &readings, &Settings::from([(control, setting)]));
        };
        set(&mut camera, Control::Exposure, -7);
        set(&mut camera, Control::Contrast, 90);
        adjust.set(Adjustment::Zoom, 150);
        let preset = Preset::of(&camera.readings, &adjust);
        assert!(preset.is_now(&camera.readings, &adjust));
        assert!(!preset.is_now(&camera.readings, &Adjust::default()));
        set(&mut camera, Control::Contrast, 20);
        assert!(!preset.is_now(&camera.readings, &adjust));
        let readings = read(&mut camera).unwrap();
        apply(&mut camera, &readings, &preset.settings);
        assert!(preset.is_now(&camera.readings, &preset.adjust()));
    }

    #[test]
    fn kept_by_camera_and_by_name() {
        let path = std::env::temp_dir().join(format!("rigsapp-webcam-presets-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut presets = Presets::load(&path).unwrap();
        let mut adjust = Adjust::default();
        adjust.set(Adjustment::Tint, 12);
        let preset = Preset::of(&Simulated::default().readings, &adjust);
        assert_eq!(
            presets.add("one", "  Soirée   jeu ", preset.clone()).unwrap(),
            "Soirée jeu"
        );
        presets.add("one", "Soirée jeu", Preset::default()).unwrap();
        presets.add("one", "Soirée jeu", preset.clone()).unwrap();
        for name in ["", "  ", "a\u{7}", &"x".repeat(41)] {
            assert!(presets.add("one", name, Preset::default()).is_err(), "{name:?}");
        }
        presets.save(&path).unwrap();
        let mut presets = Presets::load(&path).unwrap();
        assert_eq!(presets.of("one").collect::<Vec<_>>(), [("Soirée jeu", &preset)]);
        assert_eq!(presets.of("two").count(), 0);
        for number in 1..MOST {
            presets.add("one", &number.to_string(), Preset::default()).unwrap();
        }
        assert!(presets.add("one", "one more", Preset::default()).is_err());
        presets.remove("one", "Soirée jeu");
        assert_eq!(presets.of("one").count(), MOST - 1);
        std::fs::remove_file(&path).unwrap();
    }
}
