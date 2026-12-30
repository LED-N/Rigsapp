//! What a technical message means, in everyday words: the service, the devices and Windows
//! explain what went wrong in English, for whoever looks into it. The pages say the plain
//! sentence, and keep the original one click away (`Problem` in `ui/problem.slint`).

use rigsapp_core::language::{is_french, pick};
use slint::ComponentHandle;

use crate::{AppWindow, Plain};

/// Words of a technical message, and what they mean. The first that matches wins.
const KNOWN: [(&[&str], (&str, &str)); 21] = [
    (
        &[
            "asleep",
            "switched off or out of range",
            "is switched off",
            "does not answer: ",
        ],
        (
            "The device isn’t answering. Wake it up by moving it or turning it on, then try again.",
            "L’appareil ne répond pas. Réveille-le en le bougeant ou en l’allumant, puis réessaie.",
        ),
    ),
    (
        &["is busy", "another rigsapp program", "another program is writing"],
        (
            "It’s busy with something else. Try again in a moment.",
            "Il est déjà occupé. Réessaie dans un instant.",
        ),
    ),
    (
        &["service did not answer", "closed the channel", "service is not running"],
        (
            "RigsApp’s service isn’t answering. Try again in a moment.",
            "Le service de RigsApp ne répond pas. Réessaie dans un instant.",
        ),
    ),
    (
        &[
            "restart the service",
            "this service does not know",
            "of the service does not know",
        ],
        (
            "The running service comes from another version of RigsApp. Quit RigsApp and open it again.",
            "Le service en marche vient d’une autre version de RigsApp. Quitte RigsApp, puis rouvre-le.",
        ),
    ),
    (
        &["no reply from the dongle", "the dongle took no request"],
        (
            "Its USB dongle isn’t answering. Unplug it for ten seconds, plug it into another port, turn the headset on, then try again.",
            "Sa clé USB ne répond pas. Débranche-la dix secondes, rebranche-la sur une autre prise, allume le casque, puis réessaie.",
        ),
    ),
    (
        &["no reply", "did not answer", "does not answer", "no answer"],
        (
            "The device isn’t answering. Unplug it, plug it back in, then try again.",
            "L’appareil ne répond pas. Débranche-le, rebranche-le, puis réessaie.",
        ),
    ),
    (
        &["unplugged", "disconnected", "not plugged in", "no longer plugged"],
        ("The device isn’t plugged in anymore.", "L’appareil n’est plus branché."),
    ),
    (
        &[
            "changed this meanwhile",
            "changed since",
            "these changes were made for the first one",
        ],
        (
            "It changed in the meantime. Look at it again, then make your change.",
            "Ça a changé entre-temps. Regarde à nouveau, puis refais ton changement.",
        ),
    ),
    (
        &["only changes the"],
        (
            "This keyboard’s firmware is too old for RigsApp to change it. Update it in Wootility, then try again.",
            "Le micrologiciel de ce clavier est trop ancien pour que RigsApp le règle. Mets-le à jour dans Wootility, puis réessaie.",
        ),
    ),
    (
        &["did not keep", "reads back different", "write mismatch"],
        (
            "The device didn’t keep the change. Try again.",
            "L’appareil n’a pas gardé le changement. Réessaie.",
        ),
    ),
    (
        &["left click"],
        (
            "One button has to stay the left click. Give it to another button first.",
            "Il faut garder un clic gauche. Donne-le d’abord à un autre bouton.",
        ),
    ),
    (
        &["backup folder", "backup could not", "cannot save the backup"],
        (
            "RigsApp couldn’t save a copy of the settings first, so it changed nothing.",
            "RigsApp n’a pas pu garder une copie des réglages avant : rien n’a été changé.",
        ),
    ),
    (
        &[
            "another mouse",
            "another keyboard",
            "backup is of another",
            "backup comes from",
        ],
        (
            "This is for another device, not the one plugged in.",
            "C’est fait pour un autre appareil que celui qui est branché.",
        ),
    ),
    (
        &[
            "not in rigsapp's list",
            "refused to send",
            "may send",
            "nothing is ever written",
        ],
        (
            "RigsApp doesn’t do that on this device, to be safe. Nothing was changed.",
            "Par prudence, RigsApp ne fait pas ça sur cet appareil. Rien n’a été changé.",
        ),
    ),
    (
        &[
            "does not support",
            "cannot be set",
            "has no setting",
            "does not have that",
            "does not take",
            "none of this",
        ],
        ("This device can’t do that.", "Cet appareil ne sait pas faire ça."),
    ),
    (
        &["rejected the request", "refused a setting", "refused the request"],
        (
            "The device refused this change. Try again.",
            "L’appareil a refusé ce changement. Réessaie.",
        ),
    ),
    (
        &["vb-cable is unavailable", "vb-cable is not"],
        (
            "The virtual microphone isn’t ready. Install it from the Microphone page.",
            "Le micro virtuel n’est pas prêt. Installe-le depuis la page Micro.",
        ),
    ),
    (
        &["audio device", "0x8889"],
        (
            "Windows can’t open this audio device. Check that it’s plugged in and that no other app is keeping it to itself.",
            "Windows n’arrive pas à ouvrir cet appareil audio. Vérifie qu’il est branché et qu’aucune autre application ne le garde pour elle.",
        ),
    ),
    (
        &["os error 5)", "access is denied", "accès refusé", "0x80070005"],
        (
            "Windows won’t allow it. Another app may be using it.",
            "Windows ne l’autorise pas. Une autre application s’en sert peut-être.",
        ),
    ),
    (
        &["os error 112)", "no space left"],
        ("Your drive is full.", "Ton disque est plein."),
    ),
    (
        &["hid error", "hid_write", "os error 31)", "os error 1167)"],
        (
            "The device stopped answering for a moment. Try again, or unplug it and plug it back in.",
            "L’appareil a cessé de répondre un instant. Réessaie, ou débranche-le puis rebranche-le.",
        ),
    ),
];

/// Words that only an English sentence has: a message without them is already for the user.
const ENGLISH: [&str; 12] = [
    "the",
    "is",
    "not",
    "cannot",
    "no",
    "of",
    "this",
    "failed",
    "invalid",
    "unexpected",
    "was",
    "has",
];

pub fn connect(window: &AppWindow) {
    let plainly = window.global::<Plain>();
    plainly.on_say(|message| plain(&message).into());
    plainly.on_detail(|message| {
        if is_french() {
            detail_in_french(&message).into()
        } else {
            message
        }
    });
}

/// What the technical messages call the devices.
const DEVICES: [(&str, &str); 5] = [
    ("the mouse", "La souris"),
    ("the keyboard", "Le clavier"),
    ("the headset", "Le casque"),
    ("the dongle", "La clé USB"),
    ("the device", "L’appareil"),
];

/// The usual silences are translated; anything else is said to be in English, for whoever helps.
fn detail_in_french(message: &str) -> String {
    let device = DEVICES
        .iter()
        .find_map(|(english, french)| Some((message.strip_prefix(english)?, *french)));
    if let Some((told, device)) = device {
        if let Some(request) = told.strip_prefix(" did not answer request ") {
            let (request, heard) = request.split_once(" (it said ").unwrap_or((request, ""));
            let heard = match heard.strip_suffix(')') {
                Some(heard) => format!(" Reçu\u{A0}: {heard}."),
                None => String::new(),
            };
            return format!("{device} n’a pas répondu à la demande {request}.{heard}");
        }
        if told.starts_with(" does not answer: asleep") {
            return format!("{device} ne répond pas\u{A0}: en veille, à l’arrêt ou trop loin.");
        }
    }
    format!("Message technique, en anglais, à donner à qui t’aide\u{A0}: {message}")
}

fn plain(message: &str) -> String {
    let lower = message.to_lowercase();
    if let Some(app) = maker_app(message) {
        return if is_french() {
            format!("{app} est ouvert et garde la main. Ferme-le, puis réessaie.")
        } else {
            format!("{app} is open and in control. Close it, then try again.")
        };
    }
    let known = KNOWN
        .iter()
        .find(|(words, _)| words.iter().any(|word| lower.contains(word)));
    if let Some((_, (english, french))) = known {
        return (*pick(english, french)).to_owned();
    }
    let english = lower
        .split(|letter: char| !letter.is_alphabetic())
        .any(|word| ENGLISH.contains(&word));
    if is_french() && english {
        return "Quelque chose n’a pas marché. Réessaie.".to_owned();
    }
    message.to_owned()
}

/// "G HUB is running: quit it…": the maker's program, by its name.
fn maker_app(message: &str) -> Option<&str> {
    let (before, after) = message.split_once(" is running")?;
    let quit = after.is_empty() || after.contains("quit it");
    let name = before.rsplit([':', '(']).next()?.trim();
    (quit && !name.is_empty() && name.len() <= 40 && !name.contains("service")).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_to_close_is_named() {
        let told = "G HUB is running: quit it before a permanent change (it may write its own settings back)";
        assert_eq!(maker_app(told), Some("G HUB"));
        assert_eq!(maker_app("iCUE is running and drives it: quit it first"), Some("iCUE"));
        assert_eq!(maker_app("another service is running"), None);
        assert!(plain(told).contains("G HUB"));
    }

    /// Nothing in capitals: messages are compared in lower case.
    #[test]
    fn every_known_message_can_be_found() {
        for (words, (english, french)) in &KNOWN {
            assert!(words.iter().all(|word| word.to_lowercase() == **word), "{words:?}");
            assert_ne!(english, french);
        }
    }

    #[test]
    fn a_silent_headset_dongle_says_what_to_do() {
        let silent = "the dongle took no request: as an output report (HID error: the device did not answer in time), as a feature report (HID error: a report of 4 bytes, while the collection takes feature reports of 0)";
        assert!(
            ["USB dongle", "clé USB"]
                .iter()
                .any(|word| plain(silent).contains(word))
        );
        let app = format!("sidetone on: HyperX NGENUITY is running: quit it, then try again ({silent})");
        assert_eq!(maker_app(&app), Some("HyperX NGENUITY"));
    }

    #[test]
    fn the_usual_refusals_have_plain_words() {
        for told in [
            "no reply from the device (feature index 0x0C, function 2)",
            "the mouse does not answer: asleep, switched off or out of range (move it)",
            "the headset is switched off or out of range",
            "the keyboard is busy (Rigsapp): try again in a moment",
            "device disconnected: gone",
            "HID error: it stopped",
            "Rigsapp's service is not running",
            "the service did not answer in time",
            "Rigsapp only changes the Wooting 60HE with firmware 2.13 or later: nothing was sent to it",
            "the keyboard did not keep the profile, the old one is back (0x51)",
        ] {
            assert_ne!(plain(told), told);
        }
    }

    #[test]
    fn the_details_are_in_french_too() {
        let said = detail_in_french("the mouse did not answer request 0x82");
        assert_eq!(said, "La souris n’a pas répondu à la demande 0x82.");
        let said = detail_in_french("the mouse did not answer request 0x9F (it said [9F, 00])");
        assert_eq!(
            said,
            "La souris n’a pas répondu à la demande 0x9F. Reçu\u{A0}: [9F, 00]."
        );
        let asleep = "the mouse does not answer: asleep, switched off or out of range (move it)";
        assert!(detail_in_french(asleep).starts_with("La souris ne répond pas"));
        assert!(detail_in_french("bad checksum").starts_with("Message technique, en anglais"));
    }

    #[test]
    fn a_sentence_of_the_users_stays() {
        let own = "Ce nom existe déjà.";
        assert_eq!(plain(own), own);
    }
}
