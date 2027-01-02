//! The user's own presets for a webcam: every setting of the camera and what Rigsapp adjusts,
//! under a name. Kept by camera (`%APPDATA%\Rigsapp\webcam-presets.json`): another model has
//! other settings and other ranges.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use rigsapp_backdrop::{Adjust, Adjustment};
use rigsapp_core::storage;
use serde::{Deserialize, Serialize};

use super::background::{Choice, Kind};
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
    /// What is behind the person; none in those kept before Rigsapp 0.1.4: it stays as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    background: Option<Choice>,
}

impl Preset {
    /// The camera as it is now.
    pub fn of(readings: &[Reading], adjust: &Adjust, background: &Choice) -> Self {
        let setting = |reading: &Reading| Setting {
            value: reading.value,
            auto: reading.auto,
        };
        Self {
            settings: readings.iter().map(|one| (one.control, setting(one))).collect(),
            adjust: adjust.changes().map(|(id, value)| (id.to_owned(), value)).collect(),
            background: Some(background.clone()),
        }
    }

    /// `now` with the background of this preset; `None`: it has none. The user's picture is the
    /// last one they chose, whatever it was then.
    pub fn background(&self, now: &Choice) -> Option<Choice> {
        let kept = self.background.as_ref()?;
        let mut background = now.clone();
        background.kind = kept.kind;
        match kept.kind {
            Kind::Blur => background.strength = kept.strength.clamp(1, 100),
            Kind::Wall => background.wall.clone_from(&kept.wall),
            Kind::Off | Kind::Own => {}
        }
        Some(background)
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
    pub fn is_now(&self, readings: &[Reading], adjust: &Adjust, background: &Choice) -> bool {
        self.adjust() == *adjust
            && self.background(background).is_none_or(|kept| kept == *background)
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
        let preset = Preset::of(&camera.readings, &adjust, &Choice::default());
        assert!(preset.is_now(&camera.readings, &adjust, &Choice::default()));
        assert!(!preset.is_now(&camera.readings, &Adjust::default(), &Choice::default()));
        set(&mut camera, Control::Contrast, 20);
        assert!(!preset.is_now(&camera.readings, &adjust, &Choice::default()));
        let readings = read(&mut camera).unwrap();
        apply(&mut camera, &readings, &preset.settings);
        assert!(preset.is_now(&camera.readings, &preset.adjust(), &Choice::default()));
    }

    #[test]
    fn kept_by_camera_and_by_name() {
        let path = std::env::temp_dir().join(format!("rigsapp-webcam-presets-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut presets = Presets::load(&path).unwrap();
        let mut adjust = Adjust::default();
        adjust.set(Adjustment::Tint, 12);
        let preset = Preset::of(&Simulated::default().readings, &adjust, &Choice::default());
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

    #[test]
    fn a_preset_keeps_its_background() {
        let (readings, adjust) = (Simulated::default().readings, Adjust::default());
        let choice = |kind, strength, wall: &str| Choice {
            kind,
            strength,
            wall: wall.to_owned(),
            own: "me.png".to_owned(),
        };
        let blurred = Preset::of(&readings, &adjust, &choice(Kind::Blur, 80, "charcoal"));
        let now = choice(Kind::Wall, 30, "sand");
        assert!(!blurred.is_now(&readings, &adjust, &now));
        let given = blurred.background(&now).unwrap();
        assert_eq!(given, choice(Kind::Blur, 80, "sand"));
        assert!(blurred.is_now(&readings, &adjust, &given));
        // Kept by an older version: whatever is behind stays.
        let old: Preset = serde_json::from_str(r#"{"settings":{},"adjust":{}}"#).unwrap();
        assert_eq!(old.background(&now), None);
        assert!(old.is_now(&readings, &adjust, &now));
    }
}
