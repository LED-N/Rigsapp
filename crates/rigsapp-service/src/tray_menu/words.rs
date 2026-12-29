//! The names the menu gives to microphones and voices: those of Rigsapp's window, not those of
//! Windows' drivers or of the presets' files.

use rigsapp_audio::calibration::NAME_PREFIX;

/// "Microphone (Yeti Classic)" is "Yeti Classic": the line already says what it is.
pub fn microphone(name: &str) -> &str {
    name.split_once(" (")
        .filter(|(kind, _)| ["microphone", "micro", "mic"].contains(&kind.to_lowercase().as_str()))
        .and_then(|(_, model)| model.strip_suffix(')'))
        .filter(|model| !model.trim().is_empty())
        .unwrap_or(name)
}

/// The voice a preset is, as the Microphone page calls it; the user's own keep their names.
pub fn voice(preset: &str, all: &[String], french: bool) -> String {
    let word = |en: &str, fr: &str| if french { fr } else { en }.to_owned();
    if preset.eq_ignore_ascii_case("voice-clean") {
        return word("Natural", "Naturelle");
    }
    if preset.eq_ignore_ascii_case("broadcast") {
        return "Radio".to_owned();
    }
    if preset.eq_ignore_ascii_case("raw") {
        return word("No effect", "Sans effet");
    }
    let Some(at) = made_at(preset) else {
        return preset.to_owned();
    };
    // Made by the calibration; several are numbered, the oldest first.
    let mut made: Vec<u64> = all.iter().filter_map(|name| made_at(name)).collect();
    made.sort_unstable();
    let name = word("Made for you", "Faite pour toi");
    match made.iter().position(|&other| other == at) {
        Some(place) if made.len() > 1 => format!("{name} {}", place + 1),
        _ => name,
    }
}

fn made_at(preset: &str) -> Option<u64> {
    preset.strip_prefix(NAME_PREFIX)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphones_lose_what_the_line_already_says() {
        assert_eq!(
            microphone("Microphone (USB Advanced Audio Device)"),
            "USB Advanced Audio Device"
        );
        assert_eq!(microphone("Micro (HyperX (2))"), "HyperX (2)");
        assert_eq!(microphone("CABLE Output (VB-Audio)"), "CABLE Output (VB-Audio)");
        assert_eq!(microphone("Microphone"), "Microphone");
        assert_eq!(microphone("Microphone ()"), "Microphone ()");
    }

    #[test]
    fn voices_have_the_names_of_the_page() {
        let one = ["Auto-100".to_owned(), "custom-voice".to_owned()];
        assert_eq!(voice("Auto-100", &one, true), "Faite pour toi");
        assert_eq!(voice("voice-clean", &one, true), "Naturelle");
        assert_eq!(voice("raw", &one, false), "No effect");
        assert_eq!(voice("custom-voice", &one, true), "custom-voice");
        assert_eq!(voice("Auto-tune", &one, true), "Auto-tune", "the user's own");
        let two = ["Auto-20".to_owned(), "Auto-9".to_owned()];
        assert_eq!(voice("Auto-20", &two, true), "Faite pour toi 2");
        assert_eq!(voice("Auto-9", &two, false), "Made for you 1");
    }
}
