//! What the menu and the notifications say, in the language the user chose. Rigsapp's errors are
//! written once, in English, for the log: `reason` says those a user may meet in their language.

/// `english`, or `french` for whoever uses Rigsapp in French.
#[cfg(not(test))]
pub use rigsapp_core::language::pick;

/// Tests read the English texts, whatever this PC speaks; a trial of the menu may ask for French.
#[cfg(test)]
pub fn pick<T>(english: T, french: T) -> T {
    if std::env::var_os("RIGSAPP_FRENCH").is_some() {
        french
    } else {
        english
    }
}

/// Why something was not done, for a notification: `error`, in the user's language.
pub fn reason(error: &str) -> String {
    pick(error.to_owned(), in_french(error))
}

/// What a user may meet, `{}` standing for what changes, and its French: `{0}` is the first `{}`.
/// The first that fits is used.
const REASONS: &[(&str, &str)] = &[
    // Another program is in the way.
    (
        "{} is running: quit it before a permanent change{}",
        "{0} est ouvert\u{A0}: quitte-le d’abord, sinon il remettrait ses propres réglages.",
    ),
    (
        "{} ({} is running: quit it)",
        "{1} est ouvert\u{A0}: quitte-le, puis réessaie.",
    ),
    (
        "the mouse is not in onboard mode{}",
        "Un autre logiciel pilote la souris\u{A0}: quitte-le, puis réessaie.",
    ),
    (
        "Windows refuses keys from a program for the window in front",
        "Windows interdit à Rigsapp d’écrire dans la fenêtre au premier plan.",
    ),
    (
        "another program has the output open{}",
        "Un autre programme l’utilise déjà.",
    ),
    (
        "exclusive mode is turned off for this output{}",
        "Le mode exclusif est désactivé pour cette sortie, dans les réglages de son de Windows.",
    ),
    (
        "the output takes none of the formats tried in exclusive mode",
        "Cette sortie n’accepte aucun format en mode exclusif.",
    ),
    // The device.
    ("no reply from the {}", NO_ANSWER),
    ("the {} did not answer{}", NO_ANSWER),
    ("device disconnected{}", "L’appareil a été débranché."),
    (
        "{}the headset is switched off or out of range",
        "Le casque est éteint ou trop loin.",
    ),
    (
        "profile {} of the mouse is disabled{}",
        "Le profil {0} de la souris est désactivé\u{A0}: active-le depuis la page Souris.",
    ),
    (
        "there is no profile {} (profiles 1 to {})",
        "La souris n’a pas de profil {0}.",
    ),
    (
        "the mouse did not switch to profile {}",
        "La souris n’est pas passée au profil {0}.",
    ),
    ("no profile \"{}\"{}", "Le profil {0} n’existe plus."),
    // The microphone and the sounds.
    (
        "Rigsapp handles no microphone{}",
        "Aucun micro n’est réglé dans Rigsapp\u{A0}: active-le depuis la page Micro.",
    ),
    ("the microphone is not plugged in", "Le micro n’est pas branché."),
    (
        "the selected microphone is not available",
        "Le micro choisi n’est pas branché.",
    ),
    ("{} is unplugged", "{0} est débranché."),
    (
        "the Windows default microphone is VB-CABLE's output{}",
        "Le micro par défaut de Windows est CABLE Output\u{A0}: choisis ton vrai micro dans le menu.",
    ),
    (
        "the audio device was unplugged, disabled or given another format",
        "L’appareil audio a été débranché, désactivé, ou son format a changé.",
    ),
    (
        "nobody would hear it{}",
        "Personne ne l’entendrait\u{A0}: le micro est éteint dans Rigsapp.",
    ),
    (
        "this sound is no longer in the soundboard",
        "Ce son n’est plus dans la soundboard.",
    ),
    ("{} plays nothing", "{0} ne joue aucun son."),
    // Files and programs.
    ("{} is not a file", "{0} n’est pas un fichier."),
    ("{} did not open: {}", "{0} ne s’est pas ouvert ({1})."),
    ("{} does not play: {}", "{0} ne se lit pas ({1})."),
    ("{} cannot be read ({}){}", "{0} est illisible ({1})."),
    ("not saved: {}", "L’enregistrement a échoué ({0})."),
    ("the taskbar was not found", "La barre des tâches est introuvable."),
];

const NO_ANSWER: &str = "L’appareil ne répond pas. S’il est en veille, réveille-le, puis réessaie.";

fn in_french(error: &str) -> String {
    for (english, french) in REASONS {
        if let Some(parts) = parts_of(error, english) {
            return parts.iter().enumerate().fold((*french).to_owned(), |text, (n, part)| {
                text.replace(&format!("{{{n}}}"), part)
            });
        }
    }
    format!("Détail technique\u{A0}: {error}")
}

/// What stands in `error` for each `{}` of `template`, if it fits.
fn parts_of<'a>(error: &'a str, template: &str) -> Option<Vec<&'a str>> {
    let mut fixed = template.split("{}");
    let mut rest = error.strip_prefix(fixed.next()?)?;
    let mut parts = Vec::new();
    let mut fixed = fixed.peekable();
    while let Some(next) = fixed.next() {
        // The last one goes to the end.
        let at = if fixed.peek().is_none() {
            rest.strip_suffix(next)?.len()
        } else {
            rest.find(next)?
        };
        parts.push(&rest[..at]);
        rest = &rest[at + next.len()..];
    }
    rest.is_empty().then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn a_reason_is_said_in_french() {
        for (error, french) in [
            (
                "Logitech G HUB is running: quit it before a permanent change (it may write its own settings back)",
                "Logitech G HUB est ouvert\u{A0}: quitte-le d’abord, sinon il remettrait ses propres réglages.",
            ),
            (
                "invalid argument (Logitech G HUB is running: quit it)",
                "Logitech G HUB est ouvert\u{A0}: quitte-le, puis réessaie.",
            ),
            ("no reply from the keyboard (request 0E)", NO_ANSWER),
            ("Yeti Classic is unplugged", "Yeti Classic est débranché."),
            (
                "C:\\a.exe did not open: introuvable",
                "C:\\a.exe ne s’est pas ouvert (introuvable).",
            ),
            ("CRC 12 34", "Détail technique\u{A0}: CRC 12 34"),
        ] {
            assert_eq!(in_french(error), french);
        }
    }

    /// An error reworded would silently come in English again.
    #[test]
    fn every_reason_is_one_rigsapp_gives() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut code = String::new();
        for name in ["service", "devices", "hid", "audio"] {
            read(&crates.join(format!("rigsapp-{name}/src")), &mut code);
        }
        let given = code.replace("\\\"", "\"");
        for (english, _) in REASONS {
            for part in english.split("{}").filter(|part| part.len() > 3) {
                assert!(given.contains(part), "no error says {part:?} any more");
            }
        }
    }

    fn read(folder: &Path, code: &mut String) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read(&path, code);
            } else if path.extension().is_some_and(|known| known == "rs") && !path.ends_with("words.rs") {
                code.push_str(&fs::read_to_string(&path).unwrap());
            }
        }
    }
}
