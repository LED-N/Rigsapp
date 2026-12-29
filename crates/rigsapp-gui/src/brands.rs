//! The maker of a device and its logo, in one colour. A maker without a logo here has none
//! shown: never a guess, never a logo drawn from memory.
//!
//! Outlines: Simple Icons (CC0) when it has the logo, otherwise traced by a program from the icon
//! of the maker's own site. The logos stay their owners' trademarks; they only say whose device
//! it is.

/// A logo: its outline, from (0, 0), and its size.
#[derive(Debug, PartialEq)]
pub struct Logo {
    pub width: f32,
    pub height: f32,
    pub path: &'static str,
}

/// What a device's name says of its maker, first match first: words of the name, in lower case,
/// punctuation as spaces. Most devices leave their maker out of their name, hence the models.
const NAMES: &[(&Logo, &[&str])] = &[
    (
        &LOGITECH_G,
        &[
            "logitech g",
            "logi g",
            "g pro",
            // Blue belongs to Logitech G, whose logo its own site shows.
            "blue yeti",
            "yeti",
            "snowball",
            "blue microphones",
            "pro x superlight",
            "pro x wireless",
            "pro x 2",
            "pro x2",
            "superstrike",
            "lightspeed",
        ],
    ),
    (
        &LOGITECH,
        &[
            "logitech",
            "logi",
            "brio",
            "mx master",
            "mx anywhere",
            "mx keys",
            "mx vertical",
            "mx ergo",
            "mx creative",
            "mx mechanical",
            "streamcam",
        ],
    ),
    (
        &HYPERX,
        &[
            "hyperx",
            "cloud alpha",
            "cloud ii",
            "cloud iii",
            "cloud stinger",
            "quadcast",
            "solocast",
            "pulsefire",
        ],
    ),
    (&STEELSERIES, &["steelseries", "apex pro", "arctis", "aerox"]),
    (&CORSAIR, &["corsair", "k70", "k100", "h100i"]),
    (
        &RAZER,
        &[
            "razer",
            "deathadder",
            "blackwidow",
            "basilisk",
            "huntsman",
            "blackshark",
        ],
    ),
    (&STEAM, &["steam", "steam controller"]),
    (&XBOX, &["xbox"]),
    (&PLAYSTATION, &["playstation", "dualsense", "dualshock"]),
    (&NINTENDO, &["nintendo", "joy con", "switch pro"]),
    (&ELGATO, &["elgato"]),
    (&SONY, &["sony", "wh 1000xm3", "wh 1000xm4", "wh 1000xm5", "wh 1000xm6"]),
    (&NZXT, &["nzxt"]),
    (&REDRAGON, &["redragon"]),
    (&ROG, &["rog"]),
    (&ASUS, &["asus"]),
    (&MSI, &["msi"]),
    (&JBL, &["jbl"]),
    (&BOSE, &["bose"]),
    (&AUDIO_TECHNICA, &["audio technica", "at2020", "at2020usb"]),
    (&SENNHEISER, &["sennheiser"]),
    (&HP, &["hp"]),
    (&SAMSUNG, &["samsung", "galaxy buds"]),
    (&COOLER_MASTER, &["cooler master"]),
    (&MICROSOFT, &["microsoft"]),
    (&APPLE, &["apple", "airpods"]),
    (&ATTACK_SHARK, &["attack shark", "attackshark"]),
    (&FNATIC, &["fnatic", "ministreak", "streak65", "streak80"]),
    (&KEYCHRON, &["keychron"]),
    (&LEMOKEY, &["lemokey"]),
    (&GRAVASTAR, &["gravastar", "mercury v60", "mercury k1"]),
    (&XTRFY, &["xtrfy"]),
    (&CHERRY, &["cherry"]),
    (&ZOWIE, &["zowie"]),
    (&LAMZU, &["lamzu"]),
    (&PULSAR, &["pulsar", "xlite"]),
    (&VAXEE, &["vaxee"]),
    (&WLMOUSE, &["wlmouse", "beast x"]),
    (&ENDGAME_GEAR, &["endgame gear", "endgamegear"]),
    (&NINJUTSO, &["ninjutso"]),
    (&HITSCAN, &["hitscan"]),
    (&WAIZOWL, &["waizowl"]),
    (&TEEVOLUTION, &["teevolution"]),
    (&SPRIME, &["sprime"]),
    (&PWNAGE, &["pwnage"]),
    (&VXE, &["vxe"]),
    (&ATK, &["atk"]),
    (&VGN, &["vgn"]),
    (&MCHOSE, &["mchose"]),
    (&DARMOSHARK, &["darmoshark"]),
    (&SCYROX, &["scyrox"]),
    (&DELUX, &["delux"]),
    (&RAPOO, &["rapoo"]),
    (&MACHENIKE, &["machenike"]),
    (&DAREU, &["dareu"]),
    (&DREAM_MACHINES, &["dream machines", "dreammachines"]),
    (&RAMPAGE, &["rampage"]),
    (&FALLEN, &["fallen"]),
    (&DARK_PROJECT, &["dark project", "darkproject"]),
    (&KENSINGTON, &["kensington"]),
    (&ELECOM, &["elecom"]),
    (&PLOOPY, &["ploopy"]),
    (&EWEADN, &["eweadn"]),
    (&ZAOPIN, &["zaopin"]),
    (&WINGS_ARENA, &["wings arena"]),
    (&VALKYRIE, &["valkyrie"]),
    (&TECKNET, &["tecknet"]),
    (&WOOTING, &["wooting"]),
    (&AULA, &["aula"]),
    (&WOMIER, &["womier"]),
    (&MONSGEEK, &["monsgeek"]),
    (&AKKO, &["akko"]),
    (&DUCKY, &["ducky"]),
    (&DRUNKDEER, &["drunkdeer"]),
    (&MELGEEK, &["melgeek"]),
    (&IQUNIX, &["iqunix"]),
    (&MELETRIX, &["meletrix"]),
    (&NUPHY, &["nuphy"]),
    (&GAMAKAY, &["gamakay"]),
    (&ROYAL_KLUDGE, &["royal kludge", "royalkludge"]),
    (&AJAZZ, &["ajazz"]),
    (&LOFREE, &["lofree"]),
    (&YUNZII, &["yunzii"]),
    (&LEOBOG, &["leobog"]),
    (&SKYLOONG, &["skyloong"]),
    (&LEOPOLD, &["leopold"]),
    (&REALFORCE, &["realforce"]),
    (&HHKB, &["hhkb"]),
    (&ZSA, &["zsa", "moonlander", "ergodox"]),
    (&KINESIS, &["kinesis"]),
    (&DAS_KEYBOARD, &["das keyboard", "daskeyboard"]),
    (&MOUNTAIN, &["mountain"]),
    (&MONTECH, &["montech"]),
    (&SATECHI, &["satechi"]),
    (&SPIRIT_OF_GAMER, &["spirit of gamer"]),
    (&MARS_GAMING, &["mars gaming", "marsgaming"]),
    (&FOX_SPIRIT, &["fox spirit"]),
    (&LEXIP, &["lexip"]),
    (&TRUST, &["trust"]),
    (&SPEEDLINK, &["speedlink"]),
    (&KROM, &["krom"]),
    (&NEWSKILL, &["newskill"]),
    (&OZONE, &["ozone"]),
    (&SHARKOON, &["sharkoon"]),
    (&HATOR, &["hator"]),
    (&BE_QUIET, &["be quiet", "bequiet"]),
    (&KFA2, &["kfa2"]),
    (&AORUS, &["aorus"]),
    (&ABKONCORE, &["abkoncore"]),
    (&MILLENIUM, &["millenium"]),
    (&DESIGNED_BY_GG, &["designed by gg"]),
    (&TURTLE_BEACH, &["turtle beach", "roccat", "victrix", "pdp"]),
    (&AUDEZE, &["audeze"]),
    (&BEYERDYNAMIC, &["beyerdynamic"]),
    (&EPOS, &["epos", "gsp 370"]),
    (&ACEZONE, &["acezone"]),
    (&FRACTAL, &["fractal"]),
    (&CREATIVE, &["creative", "sound blaster"]),
    (&EKSA, &["eksa"]),
    (&EDIFIER, &["edifier"]),
    (&ONIKUMA, &["onikuma"]),
    (&GTHEOS, &["gtheos"]),
    (&NUBWO, &["nubwo"]),
    (&BEATS, &["beats"]),
    (&SOUNDCORE, &["soundcore"]),
    (&JABRA, &["jabra"]),
    (&POLY, &["poly", "plantronics"]),
    (&GAMESIR, &["gamesir"]),
    (&EIGHT_BITDO, &["8bitdo"]),
    (&FLYDIGI, &["flydigi"]),
    (&POWERA, &["powera"]),
    (&NACON, &["nacon"]),
    (&SCUF, &["scuf"]),
    (&EASYSMX, &["easysmx"]),
    (&CRKD, &["crkd"]),
    (&GULIKIT, &["gulikit"]),
    (&BIGBIG_WON, &["bigbig won", "bigbigwon"]),
    (&MOBAPAD, &["mobapad"]),
    (&THRUSTMASTER, &["thrustmaster"]),
    (&FANATEC, &["fanatec"]),
    (&SIMAGIC, &["simagic"]),
    (&CAMMUS, &["cammus"]),
    (&PXN, &["pxn"]),
    (&VKB, &["vkb", "vkbsim"]),
    (&WINWING, &["winwing", "winctrl"]),
    (&VIRPIL, &["virpil"]),
    (&HONEYCOMB, &["honeycomb"]),
    (&FIFINE, &["fifine"]),
    (&SHURE, &["shure"]),
    (&RODE, &["rode", "røde"]),
    (&SAMSON, &["samson"]),
    (&MAONO, &["maono"]),
    (&DJI, &["dji"]),
    (&HOLLYLAND, &["hollyland"]),
    (&EMEET, &["emeet"]),
    (&NEXIGO, &["nexigo"]),
    (&ANKER, &["anker", "powerconf"]),
    (&OBSBOT, &["obsbot"]),
    (&INSTA360, &["insta360"]),
    (&LOUPEDECK, &["loupedeck"]),
    (&VSDINSIDE, &["vsdinside"]),
    (&MIRABOX, &["mirabox"]),
    (&ULANZI, &["ulanzi"]),
    (&BEACN, &["beacn"]),
    (&TC_HELICON, &["tc helicon", "tchelicon"]),
    (&YAMAHA, &["yamaha"]),
    (&FOCUSRITE, &["focusrite"]),
    (&ACER, &["acer"]),
    (&ALIENWARE, &["alienware"]),
    (&DELL, &["dell"]),
    (&LENOVO, &["lenovo"]),
    (&LG, &["lg"]),
];

/// The logo of the maker of the device of this name, when both are known.
pub fn of(device: &str) -> Option<&'static Logo> {
    let words: Vec<String> = device
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect();
    // "G502 X", "Logitech G305": the gaming devices of Logitech, a G and its number.
    let numbered = |word: &String| {
        word.strip_prefix('g')
            .is_some_and(|number| number.len() == 3 && number.bytes().all(|c| c.is_ascii_digit()))
    };
    let first = words.iter().find(|word| *word != "logitech" && *word != "logi");
    if first.is_some_and(numbered) {
        return Some(&LOGITECH_G);
    }
    let name = format!(" {} ", words.join(" "));
    NAMES
        .iter()
        .find(|(_, known)| known.iter().any(|words| name.contains(&format!(" {words} "))))
        .map(|(logo, _)| *logo)
}

mod outlines;
use outlines::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_tells_its_maker_with_or_without_it() {
        for (name, logo) in [
            ("G502 X LIGHTSPEED", &LOGITECH_G),
            ("Logitech G502 HERO", &LOGITECH_G),
            ("G305", &LOGITECH_G),
            ("Logitech G PRO X", &LOGITECH_G),
            ("Brio 300", &LOGITECH),
            ("Logitech StreamCam", &LOGITECH),
            ("Cloud Alpha Wireless", &HYPERX),
            ("HyperX Cloud II", &HYPERX),
            ("Apex Pro TKL Gen 3", &STEELSERIES),
            ("K70 LUX RGB", &CORSAIR),
            ("Razer BlackWidow V3 Mini HyperSpeed", &RAZER),
            ("Steam Controller · Puck", &STEAM),
            ("Xbox Wireless Controller", &XBOX),
            ("DualSense Wireless Controller", &PLAYSTATION),
            ("ASUS AURA", &ASUS),
            ("Yeti Classic", &LOGITECH_G),
            ("MX Creative Console", &LOGITECH),
            ("Attack Shark X3 Pro", &ATTACK_SHARK),
            ("Fnatic miniSTREAK", &FNATIC),
            ("Keychron G6 HE 8K", &KEYCHRON),
            ("GravaStar Mercury V60 Pro", &GRAVASTAR),
            ("Wooting 60HE", &WOOTING),
            ("CHERRY XTRFY M8", &XTRFY),
            ("RØDE NT-USB Mini", &RODE),
        ] {
            assert_eq!(of(name).map(|found| found.path), Some(logo.path), "{name}");
        }
    }

    #[test]
    fn an_unknown_maker_has_no_logo() {
        for name in [
            "",
            "USB Advanced Audio Device",
            "Glorious Model O",
            "Bluetooth Keyboard",
            "Wireless Controller",
            "Steamy",
        ] {
            assert_eq!(of(name).map(|found| found.path), None, "{name}");
        }
    }

    #[test]
    fn every_logo_fills_its_size() {
        for (logo, _) in NAMES {
            assert!(logo.width > 0.0 && logo.width <= 24.01 && logo.height > 0.0 && logo.height <= 24.01);
            assert!(logo.path.starts_with(['M', 'm']));
        }
    }
}
