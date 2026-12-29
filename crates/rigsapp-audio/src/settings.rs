//! The user's audio choices, kept in `%APPDATA%\Rigsapp\audio\settings.toml`: the preset each
//! microphone goes through, what Rigsapp learned about each output (the extra buffer one that
//! takes audio irregularly needs, so that it starts with it the next time), and the service's
//! voice (which microphone, on or off).
//!
//! Rigsapp writes the file itself (by hand, like the backup files: the `toml` crate only reads
//! here) and reads it back with serde. A device is recognized by its Windows endpoint ID, or by
//! its name when the ID changed (the same device plugged into another USB port).

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use rigsapp_core::storage;
use serde::Deserialize;

use crate::Error;
use crate::device::{DeviceInfo, Direction};
use crate::equalizer::BANDS;

/// Everything `settings.toml` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The `[[microphone]]` tables.
    #[serde(default, rename = "microphone")]
    pub microphones: Vec<MicrophoneChoice>,
    /// The `[[output]]` tables.
    #[serde(default, rename = "output")]
    pub outputs: Vec<OutputMemory>,
    /// The `[voice]` table: absent while the service handles no microphone (until the user
    /// turns it on in Rigsapp's window).
    #[serde(default)]
    pub voice: Option<VoiceChoice>,
    /// The `[own_voice]` table: absent until the user first hears themselves.
    #[serde(default)]
    pub own_voice: Option<OwnVoiceChoice>,
    /// The `[equalizer]` table: absent until the user first turns it on.
    #[serde(default)]
    pub equalizer: Option<EqualizerChoice>,
    /// The `[muted_output]` table: only while the equalizer plays, for the next start to give it
    /// back if this one is killed.
    #[serde(default)]
    pub muted_output: Option<MutedOutput>,
}

/// An output the equalizer muted, as it was before.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutedOutput {
    pub id: String,
    pub level: u8,
    pub muted: bool,
}

/// The equalizer of the headphones, and the output the sound goes through on its way.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EqualizerChoice {
    pub on: bool,
    pub headphones_name: String,
    pub headphones_id: String,
    pub through_name: String,
    pub through_id: String,
    /// The gain of each band, in dB.
    pub bands: [i8; BANDS],
}

impl EqualizerChoice {
    /// Plugged in or not: enough to find them again.
    pub fn headphones(&self) -> DeviceInfo {
        DeviceInfo::known(Direction::Render, &self.headphones_id, &self.headphones_name)
    }

    pub fn through(&self) -> DeviceInfo {
        DeviceInfo::known(Direction::Render, &self.through_id, &self.through_name)
    }
}

/// The volume of the user's own voice in their headphones, in % of the slider.
pub const MIN_OWN_VOICE_VOLUME: u8 = 5;
pub const MAX_OWN_VOICE_VOLUME: u8 = 100;
pub const DEFAULT_OWN_VOICE_VOLUME: u8 = 50;

/// Whether the user hears their own voice, how loud, and where: never another output than the
/// one it was turned on for (on loudspeakers, the microphone would hear itself).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnVoiceChoice {
    pub on: bool,
    pub volume: u8,
    /// Name Windows showed when it was turned on.
    pub output_name: String,
    /// Its Windows endpoint ID.
    pub output_id: String,
}

impl OwnVoiceChoice {
    /// The headphones, plugged in or not: enough to find them again.
    pub fn output(&self) -> DeviceInfo {
        DeviceInfo::known(Direction::Render, &self.output_id, &self.output_name)
    }
}

/// What the service's voice runs: the microphone it waits for when unplugged (never another
/// one), and whether it is on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceChoice {
    pub on: bool,
    /// Name Windows showed when the microphone was chosen.
    pub microphone_name: String,
    /// Its Windows endpoint ID.
    pub microphone_id: String,
}

impl VoiceChoice {
    /// The chosen microphone, plugged in or not: enough to find it again.
    pub fn microphone(&self) -> DeviceInfo {
        DeviceInfo::known(Direction::Capture, &self.microphone_id, &self.microphone_name)
    }
}

/// The preset chosen for one microphone.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MicrophoneChoice {
    /// Name Windows showed when the choice was made.
    pub name: String,
    /// Windows endpoint ID.
    pub id: String,
    /// Preset name, or the path of a preset file.
    pub preset: String,
}

/// What Rigsapp learned about one output.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputMemory {
    /// Name Windows showed when it was learned.
    pub name: String,
    /// Windows endpoint ID.
    pub id: String,
    /// It takes audio irregularly: the live engine keeps this much more in its buffer.
    pub extra_buffer_ms: u32,
}

/// An entry of the file about one device (an interface, in C++ terms: both kinds of entry
/// implement it, and the lookups below are written once for both).
pub(crate) trait DeviceEntry {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
}

impl DeviceEntry for MicrophoneChoice {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
}

impl DeviceEntry for OutputMemory {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// Where the entry for `device` is: by its ID, else by its name.
pub(crate) fn position<T: DeviceEntry>(entries: &[T], device: &DeviceInfo) -> Option<usize> {
    entries
        .iter()
        .position(|entry| entry.id() == device.id)
        .or_else(|| entries.iter().position(|entry| entry.name() == device.name))
}

/// Puts `entry` in place of the one for `device`, or adds it.
pub(crate) fn replace_or_add<T: DeviceEntry>(entries: &mut Vec<T>, device: &DeviceInfo, entry: T) {
    match position(entries, device) {
        Some(index) => entries[index] = entry,
        None => entries.push(entry),
    }
}

impl Settings {
    /// `%APPDATA%\Rigsapp\audio\settings.toml`.
    pub fn path() -> Option<PathBuf> {
        rigsapp_core::user_folders::var("APPDATA")
            .map(|dir| PathBuf::from(dir).join("Rigsapp").join("audio").join("settings.toml"))
    }

    /// Reads the settings; a missing file means nothing chosen yet.
    pub fn load(path: &Path) -> Result<Self, Error> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|message| Error::Settings(format!("{}: {message}", path.display()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(Error::Io(error)),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        toml::from_str(text).map_err(|error| error.to_string().trim_end().to_owned())
    }

    /// Writes the settings: into a temporary file first, then renamed over the old one, so a
    /// crash never leaves half a file.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        Ok(storage::atomic(path, self.to_toml().as_bytes())?)
    }

    pub fn to_toml(&self) -> String {
        let mut text = String::from(
            "# Rigsapp audio settings, written by Rigsapp: `rigsapp-cli audio use <preset>` chooses the\n\
             # preset of a microphone (`rigsapp-cli audio use` shows them). An [[output]] takes audio\n\
             # irregularly: delete its table for Rigsapp to measure it again. [voice]: the service's\n\
             # microphone (chosen in Rigsapp; none while Rigsapp handles no microphone).\n\
             # [own_voice]: the user's own voice in their headphones. [equalizer]: that of the headphones.\n",
        );
        if let Some(voice) = &self.voice {
            // `write!` into a `String` cannot fail.
            let _ = write!(
                text,
                "\n[voice]\non = {}\nmicrophone_name = {}\nmicrophone_id = {}\n",
                voice.on,
                quoted(&voice.microphone_name),
                quoted(&voice.microphone_id)
            );
        }
        if let Some(own) = &self.own_voice {
            let _ = write!(
                text,
                "\n[own_voice]\non = {}\nvolume = {}\noutput_name = {}\noutput_id = {}\n",
                own.on,
                own.volume,
                quoted(&own.output_name),
                quoted(&own.output_id)
            );
        }
        if let Some(output) = &self.muted_output {
            let _ = write!(
                text,
                "\n[muted_output]\nid = {}\nlevel = {}\nmuted = {}\n",
                quoted(&output.id),
                output.level,
                output.muted
            );
        }
        if let Some(equalizer) = &self.equalizer {
            let _ = write!(
                text,
                "\n[equalizer]\non = {}\nheadphones_name = {}\nheadphones_id = {}\nthrough_name = {}\n\
                 through_id = {}\nbands = {:?}\n",
                equalizer.on,
                quoted(&equalizer.headphones_name),
                quoted(&equalizer.headphones_id),
                quoted(&equalizer.through_name),
                quoted(&equalizer.through_id),
                equalizer.bands
            );
        }
        for choice in &self.microphones {
            let _ = write!(
                text,
                "\n[[microphone]]\nname = {}\nid = {}\npreset = {}\n",
                quoted(&choice.name),
                quoted(&choice.id),
                quoted(&choice.preset)
            );
        }
        for output in &self.outputs {
            let _ = write!(
                text,
                "\n[[output]]\nname = {}\nid = {}\nextra_buffer_ms = {}\n",
                quoted(&output.name),
                quoted(&output.id),
                output.extra_buffer_ms
            );
        }
        text
    }

    /// The choice made for `microphone`: by its ID, else by its name.
    pub fn choice_for(&self, microphone: &DeviceInfo) -> Option<&MicrophoneChoice> {
        position(&self.microphones, microphone).map(|index| &self.microphones[index])
    }

    /// Chooses `preset` for `microphone`, replacing an earlier choice for it.
    pub fn choose(&mut self, microphone: &DeviceInfo, preset: &str) {
        let choice = MicrophoneChoice {
            name: microphone.name.clone(),
            id: microphone.id.clone(),
            preset: preset.to_owned(),
        };
        replace_or_add(&mut self.microphones, microphone, choice);
    }

    /// Forgets every choice of the preset `name` (deleted): those microphones go through the
    /// default preset again. `true` if there was one.
    pub fn forget_preset(&mut self, name: &str) -> bool {
        let before = self.microphones.len();
        self.microphones
            .retain(|choice| choice.preset.to_lowercase() != name.to_lowercase());
        self.microphones.len() != before
    }

    /// What was learned about `output`: by its ID, else by its name.
    pub fn output_memory(&self, output: &DeviceInfo) -> Option<&OutputMemory> {
        position(&self.outputs, output).map(|index| &self.outputs[index])
    }

    /// Makes `microphone` the service's, keeping on/off (on for a first choice).
    pub fn choose_voice_microphone(&mut self, microphone: &DeviceInfo) {
        let on = self.voice.as_ref().is_none_or(|voice| voice.on);
        self.voice = Some(VoiceChoice {
            on,
            microphone_name: microphone.name.clone(),
            microphone_id: microphone.id.clone(),
        });
    }

    /// The service no longer handles a microphone: `[voice]` goes (each microphone's preset
    /// stays).
    pub fn forget_voice(&mut self) {
        self.voice = None;
    }

    /// Turns the service's voice on or off; nothing to do before a microphone is chosen.
    pub fn set_voice_on(&mut self, on: bool) {
        if let Some(voice) = &mut self.voice {
            voice.on = on;
        }
    }

    /// Remembers that `output` needs `extra_buffer_ms` more in the buffer.
    pub fn remember_output(&mut self, output: &DeviceInfo, extra_buffer_ms: u32) {
        let memory = OutputMemory {
            name: output.name.clone(),
            id: output.id.clone(),
            extra_buffer_ms,
        };
        replace_or_add(&mut self.outputs, output, memory);
    }
}

/// A TOML basic string: quotes, backslashes and control characters escaped (the same as the
/// backup files of `rigsapp-hid`).
/// `text` as a TOML string, quoted and escaped.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::Direction;

    fn device(id: &str, name: &str, direction: Direction) -> DeviceInfo {
        DeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            direction,
            default_console: false,
            default_communications: false,
            mix_format: None,
        }
    }

    fn microphone(id: &str, name: &str) -> DeviceInfo {
        device(id, name, Direction::Capture)
    }

    fn output(id: &str, name: &str) -> DeviceInfo {
        device(id, name, Direction::Render)
    }

    #[test]
    fn written_settings_read_back_the_same() {
        let mut settings = Settings::default();
        settings.choose(
            &microphone("{0.0.1.00000000}.{a}", "Microphone (Yeti Classic)"),
            "ma-voix",
        );
        settings.choose(&microphone("{b}", "Mic \"2\" \\ tab\t"), r"C:\Presets\my voice.toml");
        settings.remember_output(&output("{c}", "CABLE Input (VB-Audio Virtual Cable)"), 10);
        settings.choose_voice_microphone(&microphone("{0.0.1.00000000}.{a}", "Microphone (Yeti Classic)"));
        settings.own_voice = Some(OwnVoiceChoice {
            on: true,
            volume: DEFAULT_OWN_VOICE_VOLUME,
            output_name: "Headset Earphone (HyperX 7.1 Audio)".to_owned(),
            output_id: "{d}".to_owned(),
        });
        settings.equalizer = Some(EqualizerChoice {
            on: true,
            headphones_name: "Speakers (HyperX Cloud Alpha Wireless)".to_owned(),
            headphones_id: "{d}".to_owned(),
            through_name: "ZOWIE XL LCD (NVIDIA High Definition Audio)".to_owned(),
            through_id: "{e}".to_owned(),
            bands: [6, 4, 2, 0, 0, -3, 0, 1, 2, 12],
        });
        settings.muted_output = Some(MutedOutput {
            id: "{e}".to_owned(),
            level: 73,
            muted: false,
        });
        let text = settings.to_toml();
        assert_eq!(Settings::parse(&text).unwrap(), settings);
        assert!(text.contains("preset = \"ma-voix\""), "{text}");
        assert!(
            text.contains("[[output]]\nname = \"CABLE Input (VB-Audio Virtual Cable)\""),
            "{text}"
        );
        assert!(text.contains("extra_buffer_ms = 10\n"), "{text}");
        assert!(
            text.contains("[voice]\non = true\nmicrophone_name = \"Microphone (Yeti Classic)\""),
            "{text}"
        );
    }

    #[test]
    fn the_voice_keeps_its_state_when_the_microphone_changes() {
        let mut settings = Settings::default();
        settings.set_voice_on(false);
        assert_eq!(
            settings.voice, None,
            "nothing to turn off before a microphone is chosen"
        );
        let yeti = microphone("{a}", "Microphone (Yeti Classic)");
        settings.choose_voice_microphone(&yeti);
        assert!(settings.voice.as_ref().unwrap().on, "a first choice is on");
        settings.set_voice_on(false);
        settings.choose_voice_microphone(&microphone("{b}", "Headset Microphone"));
        let voice = settings.voice.clone().unwrap();
        assert!(!voice.on, "still off");
        assert_eq!(voice.microphone().name, "Headset Microphone");
        assert_eq!(voice.microphone().direction, Direction::Capture);
        assert_eq!(Settings::parse(&settings.to_toml()).unwrap(), settings);
    }

    #[test]
    fn remembers_each_output_found_by_id_then_by_name() {
        let mut settings = Settings::default();
        let cable = output("{c}", "CABLE Input (VB-Audio Virtual Cable)");
        settings.remember_output(&cable, 10);
        settings.remember_output(&cable, 20);
        assert_eq!(settings.outputs.len(), 1);
        let extra = |id: &str, name: &str| settings.output_memory(&output(id, name)).map(|o| o.extra_buffer_ms);
        assert_eq!(extra("{c}", "renamed"), Some(20));
        // Another USB port: a new ID, the same name.
        assert_eq!(extra("{z}", "CABLE Input (VB-Audio Virtual Cable)"), Some(20));
        assert_eq!(extra("{d}", "Headset Earphone"), None);
        // Microphones and outputs are apart.
        assert!(settings.choice_for(&cable).is_none());
    }

    #[test]
    fn finds_a_microphone_by_id_then_by_name() {
        let mut settings = Settings::default();
        settings.choose(&microphone("{a}", "Microphone (Yeti Classic)"), "ma-voix");
        settings.choose(&microphone("{b}", "Headset Microphone"), "broadcast");
        let preset = |id: &str, name: &str| settings.choice_for(&microphone(id, name)).map(|c| c.preset.as_str());
        assert_eq!(preset("{a}", "renamed"), Some("ma-voix"));
        // Another USB port: a new ID, the same name.
        assert_eq!(preset("{c}", "Microphone (Yeti Classic)"), Some("ma-voix"));
        assert_eq!(preset("{d}", "Other"), None);
    }

    #[test]
    fn a_new_choice_replaces_the_old_one() {
        let mut settings = Settings::default();
        settings.choose(&microphone("{a}", "Yeti"), "ma-voix");
        settings.choose(&microphone("{a}", "Yeti"), "broadcast");
        // Same name, new port: the entry is updated, not doubled.
        settings.choose(&microphone("{z}", "Yeti"), "raw");
        assert_eq!(settings.microphones.len(), 1);
        assert_eq!(settings.microphones[0].preset, "raw");
        assert_eq!(settings.microphones[0].id, "{z}");
    }

    #[test]
    fn a_missing_file_means_nothing_chosen_and_saving_creates_it() {
        let folder = std::env::temp_dir().join(format!("rigsapp-settings-{}", std::process::id()));
        let path = folder.join("audio").join("settings.toml");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        let mut settings = Settings::default();
        settings.choose(&microphone("{a}", "Yeti"), "ma-voix");
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        fs::write(&path, "[[microphone]]\nname = \"x\"\n").unwrap();
        assert!(Settings::load(&path).unwrap_err().to_string().contains("missing field"));
        fs::remove_dir_all(&folder).unwrap();
    }
}
