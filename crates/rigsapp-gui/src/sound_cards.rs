//! Sound cards (audio interfaces), told from the name Windows gives their inputs and outputs.
//! Rigsapp sets what Windows offers for any device, the volume and the mute. The gain, the 48 V
//! and the direct monitoring are the card's own: the pages say where they are set instead.
//! No card is opened, no maker's driver is spoken to.

use crate::SoundCard;

/// Where what Windows does not offer is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// On the card, or in this maker's app.
    App(&'static str),
    /// Only on the card: it comes with no app for that.
    Card,
    /// On the card, or in an app this version knows nothing of.
    Unsure,
    /// A card for listening and games, with effects of its own: no gain, no 48 V.
    Effects(&'static str),
}

/// How a name starts one of its words, in lower case. The first that fits.
const CARDS: &[(&str, Place)] = &[
    ("evo4", Place::App("EVO")),
    ("evo 4", Place::App("EVO")),
    ("evo8", Place::App("EVO")),
    ("evo 8", Place::App("EVO")),
    ("evo16", Place::App("EVO")),
    ("evo 16", Place::App("EVO")),
    ("audient", Place::App("Audient")),
    ("focusrite", Place::App("Focusrite")),
    ("scarlett", Place::App("Focusrite")),
    ("clarett", Place::App("Focusrite")),
    ("minifuse", Place::App("Arturia")),
    ("audiofuse", Place::App("Arturia")),
    ("goxlr", Place::App("GoXLR")),
    ("wave xlr", Place::App("Elgato")),
    ("rodecaster", Place::App("RØDE")),
    ("rødecaster", Place::App("RØDE")),
    ("babyface", Place::App("RME")),
    ("fireface", Place::App("RME")),
    ("motu m", Place::Card),
    ("motu", Place::App("MOTU")),
    // Makers of whose cards not all have an app: not said which.
    ("volt 1", Place::Unsure),
    ("volt 2", Place::Unsure),
    ("volt 4", Place::Unsure),
    ("apollo", Place::Unsure),
    ("umc", Place::Unsure),
    ("u-phoria", Place::Unsure),
    ("behringer usb", Place::Unsure),
    ("ssl 2", Place::Unsure),
    ("ssl 12", Place::Unsure),
    ("steinberg", Place::Unsure),
    ("yamaha ag", Place::Unsure),
    ("audiobox", Place::Unsure),
    ("studio 24c", Place::Unsure),
    ("studio 26c", Place::Unsure),
    ("studio 68c", Place::Unsure),
    ("m-track", Place::Unsure),
    ("komplete audio", Place::Unsure),
    ("rubix", Place::Unsure),
    ("quad-capture", Place::Unsure),
    ("duo-capture", Place::Unsure),
    ("apogee duet", Place::Unsure),
    ("apogee boom", Place::Unsure),
    ("audio interface", Place::Unsure),
    ("sound blaster", Place::Effects("Creative")),
];

/// Programs, and what every PC has: never cards one plugs a microphone into, however their
/// channels are named.
const NOT_CARDS: &[&str] = &[
    "virtual",
    "voicemeeter",
    "vb-audio",
    "wave link",
    "sonar",
    "steam",
    "realtek",
    "nvidia",
    "hdmi",
];

/// `windows`: the whole name of an input or output, "Main Output 1/2 (EVO4)". `None`: not known
/// to be a card.
pub fn place(windows: &str) -> Option<Place> {
    let name = windows.to_lowercase();
    if NOT_CARDS.iter().any(|word| name.contains(word)) {
        return None;
    }
    let known = CARDS.iter().find(|(word, _)| starts_a_word(&name, word));
    known
        .map(|(_, place)| *place)
        .or_else(|| numbers_its_channels(&name).then_some(Place::Unsure))
}

fn starts_a_word(name: &str, word: &str) -> bool {
    name.match_indices(word)
        .any(|(at, _)| !name[..at].chars().next_back().is_some_and(char::is_alphanumeric))
}

/// "Input 1/2", "Analogue 3 + 4", "OUT 1-2": cards name their channels by pairs, headsets and
/// microphones do not.
fn numbers_its_channels(name: &str) -> bool {
    let bare: String = name.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = bare.as_bytes();
    bytes.windows(3).enumerate().any(|(at, pair)| {
        let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
        let alone = !(at > 0 && digit(at - 1)) && !digit(at + 3);
        alone
            && matches!(
                pair,
                [b'1', b'/' | b'-' | b'+', b'2']
                    | [b'3', b'/' | b'-' | b'+', b'4']
                    | [b'5', b'/' | b'-' | b'+', b'6']
                    | [b'7', b'/' | b'-' | b'+', b'8']
            )
    })
}

/// As the pages take it.
pub fn shown(place: Option<Place>) -> SoundCard {
    let (place, maker) = match place {
        None => ("", ""),
        Some(Place::App(maker)) => ("app", maker),
        Some(Place::Card) => ("card", ""),
        Some(Place::Unsure) => ("unsure", ""),
        Some(Place::Effects(maker)) => ("effects", maker),
    };
    SoundCard {
        place: place.into(),
        maker: maker.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_card_says_where_its_gain_is_set() {
        assert_eq!(place("Main Output 1/2 (EVO4)"), Some(Place::App("EVO")));
        assert_eq!(place("Mic | Line 1/2 (2- Audient EVO4)"), Some(Place::App("EVO")));
        assert_eq!(
            place("Analogue 1 + 2 (Focusrite USB Audio)"),
            Some(Place::App("Focusrite"))
        );
        assert_eq!(place("In 1-2 (MOTU M Series)"), Some(Place::Card));
        assert_eq!(place("Speakers (Sound Blaster X4)"), Some(Place::Effects("Creative")));
    }

    #[test]
    fn an_unknown_card_is_told_by_its_channels() {
        assert_eq!(place("OUT 1-2 (Some Maker XY)"), Some(Place::Unsure));
        assert_eq!(place("Line (3/4) (Some Maker XY)"), Some(Place::Unsure));
        assert_eq!(place("Microphone (USB Audio Interface)"), Some(Place::Unsure));
    }

    #[test]
    fn microphones_headsets_and_programs_are_not_cards() {
        for name in [
            "Microphone (Yeti Stereo Microphone)",
            "Microphone (2- USB PnP Audio Device)",
            "Speakers (HyperX Cloud Alpha Wireless)",
            "Headset (WH-1000XM4)",
            "Headphones (Arctis Nova 5X)",
            "Microphone (Revolution Pro)",
            "CABLE Output (VB-Audio Virtual Cable)",
            "VoiceMeeter Out 1-2 (VB-Audio VoiceMeeter VAIO)",
            "Line In (Realtek(R) Audio)",
            "Speakers 11-22 (Something)",
            "",
        ] {
            assert_eq!(place(name), None, "{name}");
        }
    }

    /// The drawn microphones and headsets are not cards.
    #[test]
    fn no_drawn_device_is_taken_for_a_card() {
        for model in crate::drawings::all() {
            if ["microphone", "headset"].contains(&model.kind) {
                assert_eq!(place(&format!("Microphone ({})", model.title)), None, "{}", model.title);
            }
        }
    }
}
