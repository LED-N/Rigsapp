//! What was learned of the voice through each microphone, kept in
//! `%LOCALAPPDATA%\Rigsapp\voices.toml`: with it, the first sentence after a start already has the
//! right level and tone (see [`VoiceMemory`]). Six numbers a microphone, none of the voice itself.
//!
//! Apart from `settings.toml`, which holds the user's choices and is watched for changes. Losing
//! this file costs one sentence: what cannot be read is nothing known.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use rigsapp_core::storage;
use serde::Deserialize;

use crate::device::DeviceInfo;
use crate::dsp::VoiceMemory;
use crate::settings::{DeviceEntry, position, quoted, replace_or_add};

/// Speech heard, in seconds, before what was learned from it is worth keeping.
pub(crate) const WORTH_KEEPING_S: f32 = 5.0;
const MAX_FILE: u64 = 256 * 1024;

#[derive(Debug, Default, Deserialize)]
struct Voices {
    #[serde(default, rename = "microphone")]
    microphones: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    name: String,
    id: String,
    level_db: Option<f32>,
    balance_db: Option<[f32; 4]>,
    clean: Option<f32>,
}

impl DeviceEntry for Entry {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// `%LOCALAPPDATA%\Rigsapp\voices.toml`.
pub fn path() -> Option<PathBuf> {
    rigsapp_core::user_folders::var("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Rigsapp").join("voices.toml"))
}

/// What is known of the voice through `microphone`: nothing (`None`) the first time.
pub fn recall(path: &Path, microphone: &DeviceInfo) -> Option<VoiceMemory> {
    let voices = load(path);
    let entry = &voices.microphones[position(&voices.microphones, microphone)?];
    let known = |value: Option<f32>, least: f32, most: f32| value.filter(|value| (least..=most).contains(value));
    Some(VoiceMemory {
        level_db: known(entry.level_db, -100.0, 0.0),
        balance_db: entry
            .balance_db
            .filter(|bands| bands.iter().all(|&band| known(Some(band), -100.0, 0.0).is_some())),
        clean: known(entry.clean, 0.0, 1.0),
        speech_s: 0.0,
    })
}

/// Keeps `memory` for `microphone`, once it comes from enough speech. `false`: not enough.
pub fn remember(path: &Path, microphone: &DeviceInfo, memory: &VoiceMemory) -> std::io::Result<bool> {
    if memory.speech_s < WORTH_KEEPING_S || memory.level_db.is_none() {
        return Ok(false);
    }
    let mut voices = load(path);
    let entry = Entry {
        name: microphone.name.clone(),
        id: microphone.id.clone(),
        level_db: memory.level_db,
        balance_db: memory.balance_db,
        clean: memory.clean,
    };
    replace_or_add(&mut voices.microphones, microphone, entry);
    storage::atomic(path, voices.to_toml().as_bytes())?;
    Ok(true)
}

fn load(path: &Path) -> Voices {
    let parse = |bytes: &[u8]| {
        let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
        toml::from_str(text).map_err(|error| error.to_string())
    };
    let read = storage::load_or_mend(path, MAX_FILE, parse);
    read.ok().and_then(|(voices, _)| voices).unwrap_or_default()
}

impl Voices {
    fn to_toml(&self) -> String {
        let mut text = String::from(
            "# How the voice sounds through each microphone, learned and written by Rigsapp: its level, its\n\
             # tone, whether the microphone is free of noise. Delete it for Rigsapp to learn again.\n",
        );
        for entry in &self.microphones {
            // `write!` into a `String` cannot fail.
            let _ = write!(
                text,
                "\n[[microphone]]\nname = {}\nid = {}\n",
                quoted(&entry.name),
                quoted(&entry.id)
            );
            if let Some(level_db) = entry.level_db {
                let _ = writeln!(text, "level_db = {level_db:.1}");
            }
            if let Some([lows, body, presence, air]) = entry.balance_db {
                let _ = writeln!(text, "balance_db = [{lows:.1}, {body:.1}, {presence:.1}, {air:.1}]");
            }
            if let Some(clean) = entry.clean {
                let _ = writeln!(text, "clean = {clean:.2}");
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::Direction;

    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            Self(std::env::temp_dir().join(format!("rigsapp-voices-{}-{tag}", std::process::id())))
        }
        fn file(&self) -> PathBuf {
            self.0.join("voices.toml")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn microphone(id: &str, name: &str) -> DeviceInfo {
        DeviceInfo::known(Direction::Capture, id, name)
    }

    fn memory(speech_s: f32) -> VoiceMemory {
        VoiceMemory {
            level_db: Some(-49.25),
            balance_db: Some([-7.5, -5.5, -14.0, -20.5]),
            clean: Some(1.0),
            speech_s,
        }
    }

    #[test]
    fn each_microphone_has_its_own_voice() {
        let folder = Folder::new("own");
        let file = folder.file();
        let (usb, yeti) = (microphone("{a}", "USB \"Audio\""), microphone("{b}", "Yeti"));
        assert_eq!(recall(&file, &usb), None);
        assert!(remember(&file, &usb, &memory(30.0)).unwrap());
        assert_eq!(recall(&file, &yeti), None);
        let known = recall(&file, &usb).unwrap();
        assert_eq!(known.balance_db, memory(0.0).balance_db);
        assert!((known.level_db.unwrap() + 49.25).abs() < 0.06);
        // In another USB port: another ID, the same name.
        assert!(recall(&file, &microphone("{c}", "USB \"Audio\"")).is_some());
    }

    #[test]
    fn a_few_words_are_not_worth_keeping_and_a_broken_file_is_nothing_known() {
        let folder = Folder::new("few");
        let file = folder.file();
        let usb = microphone("{a}", "USB");
        assert!(!remember(&file, &usb, &memory(2.0)).unwrap());
        assert!(!file.exists());
        fs::create_dir_all(&folder.0).unwrap();
        fs::write(&file, "microphone = 3").unwrap();
        assert_eq!(recall(&file, &usb), None);
        assert!(remember(&file, &usb, &memory(20.0)).unwrap());
        assert!(recall(&file, &usb).is_some());
        // Changed by hand into nonsense: left out.
        fs::write(
            &file,
            "[[microphone]]\nname = \"USB\"\nid = \"{a}\"\nlevel_db = 900.0\nclean = 0.5\n",
        )
        .unwrap();
        let known = recall(&file, &usb).unwrap();
        assert_eq!((known.level_db, known.clean), (None, Some(0.5)));
    }
}
