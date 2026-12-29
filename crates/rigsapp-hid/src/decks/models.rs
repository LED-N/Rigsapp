//! What each deck has: keys, pictures, dials, lights, and how it talks.

use super::picture::Turn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Elgato,
    /// The first Stream Deck: its rows are numbered from the right.
    ElgatoFirst,
    ElgatoMini,
    Mirabox(Mirabox),
    Ulanzi,
    /// On a serial port, not HID.
    Loupedeck,
}

/// How a deck of the Mirabox makers numbers what it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mirabox {
    Akp153,
    Akp815,
    Akp03,
    M18,
    /// The first 293.
    M293,
    M293S,
    M293V3,
    M3,
    N1,
    N3,
    N4,
    N4Pro,
    Mini,
    Xl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coding {
    Jpeg,
    Bmp,
    Png,
    Rgb565,
}

/// A picture as the deck takes it; its size is before it is turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub width: u16,
    pub height: u16,
    pub coding: Coding,
    pub turn: Turn,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    /// What it is called in the settings file: never changes.
    pub id: &'static str,
    pub name: &'static str,
    /// Vendor and product numbers.
    pub usb: &'static [(u16, u16)],
    pub family: Family,
    pub columns: u8,
    /// Keys with a picture, numbered by row from the top left. The plain buttons are numbered
    /// after them.
    pub keys: u8,
    pub key: Option<Shape>,
    /// Keys that are only looked at: small screens beside the others, never pressed.
    pub silent: &'static [u8],
    /// The size of the silent ones, when it is not that of the others.
    pub silent_size: Option<(u16, u16)>,
    pub buttons: u8,
    pub dials: u8,
    /// The part of the screen next to each of the first `dial_screens` dials.
    pub dial_screen: Option<Shape>,
    pub dial_screens: u8,
    /// A screen of its own under or beside the keys.
    pub info: Option<Shape>,
    /// Whether it says when a key is let go (else: no long press).
    pub releases: bool,
    /// Whether each plain button, or each dial, has a colour.
    pub button_lights: bool,
    pub dial_lights: bool,
    /// Lights around the device, all given the same colour.
    pub glow: u8,
    /// Whether its screen says when it is touched (a finger dragged along it changes the page).
    pub touch: bool,
}

impl Model {
    pub fn find(id: &str) -> Option<&'static Self> {
        MODELS.iter().find(|model| model.id == id)
    }

    pub fn of_usb(ids: (u16, u16)) -> Option<&'static Self> {
        MODELS.iter().find(|model| model.usb.contains(&ids))
    }

    /// Keys and plain buttons.
    pub fn inputs(&self) -> u8 {
        self.keys + self.buttons
    }

    pub fn has_screen(&self) -> bool {
        self.key.is_some() || self.info.is_some()
    }

    /// Only some of what this model number stands for has the buttons and dials.
    pub fn may_lack_dials(&self) -> bool {
        self.family == Family::Ulanzi
    }
}

const ELGATO: u16 = 0x0FD9;

const NONE: Model = Model {
    id: "",
    name: "",
    usb: &[],
    family: Family::Elgato,
    columns: 0,
    keys: 0,
    key: None,
    silent: &[],
    silent_size: None,
    buttons: 0,
    dials: 0,
    dial_screen: None,
    dial_screens: 0,
    info: None,
    releases: true,
    button_lights: false,
    dial_lights: false,
    glow: 0,
    touch: false,
};

const fn shape(width: u16, height: u16, coding: Coding, turn: Turn) -> Option<Shape> {
    Some(Shape {
        width,
        height,
        coding,
        turn,
    })
}

pub const MODELS: &[Model] = &[
    Model {
        id: "stream-deck-2017",
        name: "Elgato Stream Deck (2017)",
        usb: &[(ELGATO, 0x0060)],
        family: Family::ElgatoFirst,
        columns: 5,
        keys: 15,
        key: shape(72, 72, Coding::Bmp, Turn::Half),
        ..NONE
    },
    Model {
        id: "stream-deck-2019",
        name: "Elgato Stream Deck (2019)",
        usb: &[(ELGATO, 0x006D)],
        columns: 5,
        keys: 15,
        key: shape(72, 72, Coding::Jpeg, Turn::Half),
        ..NONE
    },
    Model {
        id: "stream-deck-mk2",
        name: "Elgato Stream Deck MK.2",
        usb: &[(ELGATO, 0x0080), (ELGATO, 0x00A5), (ELGATO, 0x00B9)],
        columns: 5,
        keys: 15,
        key: shape(72, 72, Coding::Jpeg, Turn::Half),
        ..NONE
    },
    Model {
        id: "stream-deck-mini",
        name: "Elgato Stream Deck Mini",
        usb: &[(ELGATO, 0x0063), (ELGATO, 0x0090), (ELGATO, 0x00B3), (ELGATO, 0x00B8)],
        family: Family::ElgatoMini,
        columns: 3,
        keys: 6,
        key: shape(80, 80, Coding::Bmp, Turn::Transposed),
        ..NONE
    },
    Model {
        id: "stream-deck-xl",
        name: "Elgato Stream Deck XL",
        usb: &[(ELGATO, 0x006C), (ELGATO, 0x008F), (ELGATO, 0x00BA)],
        columns: 8,
        keys: 32,
        key: shape(96, 96, Coding::Jpeg, Turn::Half),
        ..NONE
    },
    Model {
        id: "stream-deck-neo",
        name: "Elgato Stream Deck Neo",
        usb: &[(ELGATO, 0x009A)],
        columns: 4,
        keys: 8,
        key: shape(96, 96, Coding::Jpeg, Turn::Half),
        buttons: 2,
        button_lights: true,
        info: shape(248, 58, Coding::Jpeg, Turn::Half),
        ..NONE
    },
    Model {
        id: "stream-deck-plus",
        name: "Elgato Stream Deck +",
        usb: &[(ELGATO, 0x0084)],
        columns: 4,
        keys: 8,
        key: shape(120, 120, Coding::Jpeg, Turn::None),
        dials: 4,
        dial_screen: shape(200, 100, Coding::Jpeg, Turn::None),
        dial_screens: 4,
        touch: true,
        ..NONE
    },
    Model {
        id: "stream-deck-plus-xl",
        name: "Elgato Stream Deck + XL",
        usb: &[(ELGATO, 0x00C6)],
        columns: 9,
        keys: 36,
        key: shape(112, 112, Coding::Jpeg, Turn::Left),
        dials: 6,
        dial_screen: shape(200, 100, Coding::Jpeg, Turn::Left),
        dial_screens: 6,
        touch: true,
        ..NONE
    },
    Model {
        id: "stream-deck-studio",
        name: "Elgato Stream Deck Studio",
        usb: &[(ELGATO, 0x00AA)],
        columns: 16,
        keys: 32,
        key: shape(80, 120, Coding::Jpeg, Turn::None),
        dials: 2,
        dial_lights: true,
        ..NONE
    },
    Model {
        id: "stream-deck-pedal",
        name: "Elgato Stream Deck Pedal",
        usb: &[(ELGATO, 0x0086)],
        buttons: 3,
        ..NONE
    },
    Model {
        id: "akp153",
        name: "Ajazz AKP153",
        usb: &[(0x5548, 0x6674), (0x0300, 0x1010), (0x0300, 0x1020), (0x0300, 0x3010)],
        family: Family::Mirabox(Mirabox::Akp153),
        columns: 6,
        keys: 18,
        key: shape(85, 85, Coding::Jpeg, Turn::Left),
        releases: false,
        ..NONE
    },
    Model {
        id: "akp815",
        name: "Ajazz AKP815",
        usb: &[(0x5548, 0x6672)],
        family: Family::Mirabox(Mirabox::Akp815),
        columns: 3,
        keys: 15,
        key: shape(100, 100, Coding::Jpeg, Turn::Half),
        releases: false,
        ..NONE
    },
    Model {
        id: "akp03",
        name: "Ajazz AKP03",
        usb: &[(0x0300, 0x1001), (0x0300, 0x3002), (0x0300, 0x1003)],
        family: Family::Mirabox(Mirabox::Akp03),
        columns: 3,
        keys: 6,
        key: shape(60, 60, Coding::Jpeg, Turn::None),
        buttons: 3,
        dials: 3,
        releases: false,
        ..NONE
    },
    Model {
        id: "akp03r-2",
        name: "Ajazz AKP03R",
        usb: &[(0x0300, 0x3003)],
        family: Family::Mirabox(Mirabox::Akp03),
        columns: 3,
        keys: 6,
        key: shape(64, 64, Coding::Jpeg, Turn::Right),
        buttons: 3,
        dials: 3,
        releases: false,
        ..NONE
    },
    Model {
        id: "stream-dock-m18",
        name: "Mirabox Stream Dock M18",
        usb: &[(0x6603, 0x1009), (0x6603, 0x1012), (0x5548, 0x1000)],
        family: Family::Mirabox(Mirabox::M18),
        columns: 5,
        keys: 15,
        key: shape(64, 64, Coding::Jpeg, Turn::None),
        buttons: 3,
        glow: 24,
        ..NONE
    },
    Model {
        id: "stream-dock-293s",
        name: "Mirabox Stream Dock 293S",
        usb: &[(0x6603, 0x1014)],
        family: Family::Mirabox(Mirabox::M293S),
        columns: 6,
        keys: 18,
        key: shape(96, 96, Coding::Jpeg, Turn::Left),
        silent: &[5, 11, 17],
        ..NONE
    },
    Model {
        id: "stream-dock-293s-first",
        name: "Mirabox Stream Dock 293S (first)",
        usb: &[(0x5548, 0x6670)],
        family: Family::Mirabox(Mirabox::Akp153),
        columns: 6,
        keys: 18,
        key: shape(85, 85, Coding::Jpeg, Turn::Left),
        silent: &[5, 11, 17],
        silent_size: Some((80, 80)),
        releases: false,
        ..NONE
    },
    Model {
        id: "stream-dock-293",
        name: "Mirabox Stream Dock 293",
        usb: &[(0x5500, 0x1001)],
        family: Family::Mirabox(Mirabox::M293),
        columns: 5,
        keys: 15,
        key: shape(100, 100, Coding::Jpeg, Turn::Half),
        releases: false,
        ..NONE
    },
    Model {
        id: "stream-dock-293-v3",
        name: "Mirabox Stream Dock 293 V3",
        usb: &[(0x6603, 0x1005), (0x6603, 0x1006), (0x6603, 0x1010)],
        family: Family::Mirabox(Mirabox::M293V3),
        columns: 5,
        keys: 15,
        key: shape(112, 112, Coding::Jpeg, Turn::Half),
        ..NONE
    },
    Model {
        id: "stream-dock-m3",
        name: "Mirabox Stream Dock M3",
        usb: &[(0x5548, 0x1020), (0x5548, 0x1032)],
        family: Family::Mirabox(Mirabox::M3),
        columns: 5,
        keys: 15,
        key: shape(96, 96, Coding::Jpeg, Turn::Left),
        dials: 3,
        ..NONE
    },
    Model {
        id: "stream-dock-n1",
        name: "Mirabox Stream Dock N1",
        usb: &[(0x6603, 0x1000), (0x6603, 0x1011)],
        family: Family::Mirabox(Mirabox::N1),
        columns: 3,
        keys: 18,
        key: shape(96, 96, Coding::Jpeg, Turn::None),
        silent: &[0, 1, 2],
        silent_size: Some((80, 80)),
        buttons: 2,
        dials: 1,
        ..NONE
    },
    Model {
        id: "stream-dock-n3",
        name: "Mirabox Stream Dock N3",
        usb: &[(0x6603, 0x1002), (0x6603, 0x1003), (0x1500, 0x3001), (0xEEEF, 0x2929)],
        family: Family::Mirabox(Mirabox::N3),
        columns: 3,
        keys: 6,
        key: shape(64, 64, Coding::Jpeg, Turn::Right),
        buttons: 3,
        dials: 3,
        ..NONE
    },
    Model {
        id: "stream-dock-n3-first",
        name: "Mirabox Stream Dock N3 (first)",
        usb: &[(0x6602, 0x1000), (0x6602, 0x1002), (0x6602, 0x1003), (0x6602, 0x2929)],
        family: Family::Mirabox(Mirabox::N3),
        columns: 3,
        keys: 6,
        key: shape(60, 60, Coding::Jpeg, Turn::None),
        buttons: 3,
        dials: 3,
        // Some of them only say "pressed".
        releases: false,
        ..NONE
    },
    Model {
        id: "stream-dock-n4",
        name: "Mirabox Stream Dock N4",
        usb: &[(0x6602, 0x1001), (0x6603, 0x1007)],
        family: Family::Mirabox(Mirabox::N4),
        columns: 5,
        keys: 10,
        key: shape(112, 112, Coding::Jpeg, Turn::Half),
        dials: 4,
        dial_screen: shape(176, 112, Coding::Jpeg, Turn::Half),
        dial_screens: 4,
        touch: true,
        ..NONE
    },
    Model {
        id: "stream-dock-mini",
        name: "Mirabox Stream Dock Mini",
        usb: &[(0x5548, 0x1036), (0x5548, 0x1037)],
        family: Family::Mirabox(Mirabox::Mini),
        columns: 3,
        keys: 6,
        key: shape(64, 64, Coding::Jpeg, Turn::Left),
        dials: 2,
        ..NONE
    },
    Model {
        id: "stream-dock-xl",
        name: "Mirabox Stream Dock XL",
        usb: &[(0x5548, 0x1028), (0x5548, 0x1031)],
        family: Family::Mirabox(Mirabox::Xl),
        columns: 8,
        keys: 32,
        key: shape(80, 80, Coding::Jpeg, Turn::Half),
        dials: 2,
        glow: 6,
        ..NONE
    },
    Model {
        id: "stream-dock-n4-pro",
        name: "Mirabox Stream Dock N4 Pro",
        usb: &[(0x5548, 0x1008), (0x5548, 0x1021), (0x5548, 0x1023)],
        family: Family::Mirabox(Mirabox::N4Pro),
        columns: 5,
        keys: 10,
        key: shape(112, 112, Coding::Jpeg, Turn::Half),
        dials: 4,
        dial_screen: shape(176, 112, Coding::Jpeg, Turn::Half),
        dial_screens: 4,
        glow: 4,
        touch: true,
        ..NONE
    },
    Model {
        id: "ulanzi-d200",
        name: "Ulanzi D200",
        usb: &[(0x2207, 0x0019)],
        family: Family::Ulanzi,
        columns: 5,
        keys: 13,
        key: shape(196, 196, Coding::Png, Turn::None),
        buttons: 2,
        dials: 3,
        info: shape(458, 196, Coding::Png, Turn::None),
        ..NONE
    },
    Model {
        id: "loupedeck-live",
        name: "Loupedeck Live",
        usb: &[(0x2EC2, 0x0004)],
        ..LIVE
    },
    Model {
        id: "loupedeck-ct",
        name: "Loupedeck CT",
        usb: &[(0x2EC2, 0x0003), (0x2EC2, 0x0007)],
        buttons: 20,
        dials: 7,
        ..LIVE
    },
    Model {
        id: "loupedeck-live-s",
        name: "Loupedeck Live S",
        usb: &[(0x2EC2, 0x0006)],
        family: Family::Loupedeck,
        columns: 5,
        keys: 15,
        key: shape(90, 90, Coding::Rgb565, Turn::None),
        buttons: 4,
        button_lights: true,
        dials: 2,
        ..NONE
    },
    Model {
        id: "razer-stream-controller",
        name: "Razer Stream Controller",
        usb: &[(0x1532, 0x0D06)],
        ..LIVE
    },
    Model {
        id: "razer-stream-controller-x",
        name: "Razer Stream Controller X",
        usb: &[(0x1532, 0x0D09)],
        family: Family::Loupedeck,
        columns: 5,
        keys: 15,
        key: shape(96, 96, Coding::Rgb565, Turn::None),
        ..NONE
    },
];

/// The Razer Stream Controller is a Loupedeck Live under another name; the CT has more of
/// everything.
const LIVE: Model = Model {
    family: Family::Loupedeck,
    columns: 4,
    keys: 12,
    key: shape(90, 90, Coding::Rgb565, Turn::None),
    buttons: 8,
    button_lights: true,
    dials: 6,
    dial_screen: shape(60, 90, Coding::Rgb565, Turn::None),
    dial_screens: 6,
    touch: true,
    ..NONE
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_is_told_from_the_others() {
        for (index, model) in MODELS.iter().enumerate() {
            for other in &MODELS[..index] {
                assert_ne!(model.id, other.id);
                assert_ne!(model.name, other.name);
                assert!(model.usb.iter().all(|ids| !other.usb.contains(ids)), "{}", model.name);
            }
        }
    }

    #[test]
    fn what_a_model_has_goes_together() {
        for model in MODELS {
            assert_eq!(model.keys > 0, model.key.is_some(), "{}", model.name);
            assert_eq!(model.dial_screens > 0, model.dial_screen.is_some(), "{}", model.name);
            assert!(model.dial_screens <= model.dials, "{}", model.name);
            assert!(model.inputs() <= 64, "{}", model.name);
            assert!(model.silent.iter().all(|&key| key < model.keys), "{}", model.name);
        }
    }
}
