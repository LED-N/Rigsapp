//! What each wireless HyperX headset can set, and how its dongle is spoken to.

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    /// Vendor and product of its dongle.
    pub products: &'static [(u16, u16)],
    pub(super) dialect: Dialect,
    pub(super) settings: &'static [Setting],
    /// Its battery is already read by [`crate::hyperx`], which also listens to it.
    pub has_own_battery_reader: bool,
}

/// The packets of a family. Places are counted from the byte after the command.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Dialect {
    /// What comes before the command, the report ID first: to ask, to set, and in the answers.
    pub ask: &'static [u8],
    pub set: &'static [u8],
    pub answer: &'static [u8],
    pub by_feature: bool,
    /// The question about the headset itself, and the answer when it is on. `None`: it has none
    /// without a side effect, and a headset that is off does not tell its battery.
    pub link: Option<(u8, u8)>,
    pub battery: Battery,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Battery {
    Percent {
        command: u8,
        at: usize,
        /// The bytes before it are its state: all 0, there is none.
        has_state: bool,
        charge: u8,
    },
    /// Two bytes, the biggest first.
    Millivolts { command: u8 },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Setting {
    pub id: &'static str,
    /// `None`: the headset does not tell it.
    pub ask: Option<u8>,
    pub set: u8,
    pub values: Values,
    /// What a new headset does, as far as is known.
    pub factory: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Values {
    Switch,
    /// One signed byte.
    Range(i8, i8),
    /// Without sound; 0: never.
    Minutes,
    /// The same, sent in seconds on two bytes.
    MinutesAsSeconds,
}

/// The delays offered, in minutes.
pub(super) const MINUTES: [i32; 7] = [0, 5, 10, 15, 20, 30, 60];

pub const MICROPHONE_MUTED: &str = "microphone-muted";
pub const PLAYBACK_MUTED: &str = "playback-muted";

const fn setting(id: &'static str, ask: u8, set: u8, values: Values) -> Setting {
    Setting {
        id,
        ask: Some(ask),
        set,
        values,
        factory: 0,
    }
}

/// Report 66 both ways; bit 7 of a command asks.
const CLOUD_3: Dialect = Dialect {
    ask: &[0x66],
    set: &[0x66],
    answer: &[0x66],
    by_feature: false,
    link: Some((0x82, 1)),
    battery: Battery::Percent {
        command: 0x89,
        at: 2,
        has_state: true,
        charge: 0x8A,
    },
};

const CLOUD_3_S: Dialect = Dialect {
    ask: &[0x0C, 0x02, 0x03, 0x01, 0x00],
    set: &[0x0C, 0x02, 0x03, 0x00, 0x00],
    answer: &[0x0C],
    by_feature: true,
    link: Some((0x02, 2)),
    battery: Battery::Percent {
        command: 0x06,
        at: 0,
        has_state: false,
        charge: 0x48,
    },
};

/// Command 01 tells the connection, but may turn the microphone back on: never sent.
const CLOUD_2: Dialect = Dialect {
    ask: CLOUD_2_HEAD,
    set: CLOUD_2_HEAD,
    answer: &[0x0B, 0x00, 0xBB],
    by_feature: false,
    link: None,
    battery: Battery::Percent {
        command: 0x02,
        at: 3,
        has_state: false,
        charge: 0x03,
    },
};
const CLOUD_2_HEAD: &[u8] = &[0x06, 0, 0x02, 0, 0x9A, 0, 0, 0x68, 0x4A, 0x8E, 0x0A, 0, 0, 0, 0xBB];

/// Command 01 resets what the headset does: never sent either.
const CLOUD_2_DTS: Dialect = Dialect {
    ask: &[0x06, 0xFF, 0xBB],
    set: &[0x06, 0xFF, 0xBB],
    answer: &[0x06, 0xFF, 0xBB],
    by_feature: false,
    link: None,
    battery: Battery::Percent {
        command: 0x02,
        at: 3,
        has_state: false,
        charge: 0x03,
    },
};

const FLIGHT: Dialect = Dialect {
    ask: &[0x21, 0xFF],
    set: &[0x21, 0xFF],
    answer: &[0x21, 0xFF],
    by_feature: false,
    link: None,
    battery: Battery::Millivolts { command: 0x05 },
};

/// The volume of the voice heard in the ears is told, but not in which range: left out.
const CLOUD_3_SETTINGS: &[Setting] = &[
    setting("sidetone", 0x84, 0x01, Values::Switch),
    setting(MICROPHONE_MUTED, 0x86, 0x03, Values::Switch),
    setting(PLAYBACK_MUTED, 0x87, 0x04, Values::Switch),
    setting("auto-off", 0x85, 0x02, Values::Minutes),
];

const CORE_SETTINGS: &[Setting] = &[
    setting("sidetone", 0x84, 0x01, Values::Switch),
    setting("sidetone-volume", 0x88, 0x05, Values::Range(-5, 5)),
    setting(MICROPHONE_MUTED, 0x86, 0x03, Values::Switch),
    setting("microphone-noise", 0x8D, 0x0F, Values::Switch),
    setting(PLAYBACK_MUTED, 0x87, 0x04, Values::Switch),
    setting("auto-off", 0x85, 0x02, Values::Minutes),
];

const CLOUD_3_S_SETTINGS: &[Setting] = &[
    setting("sidetone", 0x16, 0x0D, Values::Switch),
    setting(MICROPHONE_MUTED, 0x04, 0x01, Values::Switch),
    setting("voice-prompts", 0x14, 0x0B, Values::Switch),
    setting("auto-off", 0x4B, 0x4A, Values::MinutesAsSeconds),
];

const CLOUD_2_SETTINGS: &[Setting] = &[
    Setting {
        id: "sidetone",
        ask: None,
        set: 0x19,
        values: Values::Switch,
        factory: 0,
    },
    setting("auto-off", 0x1A, 0x18, Values::Minutes),
];

const CLOUD_2_DTS_SETTINGS: &[Setting] = &[
    setting("sidetone", 0x06, 0x21, Values::Switch),
    setting("sidetone-volume", 0x0B, 0x23, Values::Range(0, 100)),
    setting(MICROPHONE_MUTED, 0x05, 0x20, Values::Switch),
    setting("auto-off", 0x07, 0x22, Values::Minutes),
];

const fn model(
    name: &'static str,
    products: &'static [(u16, u16)],
    dialect: Dialect,
    settings: &'static [Setting],
) -> Model {
    Model {
        name,
        products,
        dialect,
        settings,
        has_own_battery_reader: false,
    }
}

pub static MODELS: [Model; 8] = [
    Model {
        has_own_battery_reader: true,
        ..model(
            "Cloud III Wireless",
            &[(0x03F0, 0x05B7), (0x03F0, 0x0C9D)],
            CLOUD_3,
            CLOUD_3_SETTINGS,
        )
    },
    model(
        "Cloud III S Wireless",
        &[(0x03F0, 0x06BE), (0x03F0, 0x02CC)],
        CLOUD_3_S,
        CLOUD_3_S_SETTINGS,
    ),
    model("Cloud II Core Wireless", &[(0x03F0, 0x0995)], CLOUD_3, CORE_SETTINGS),
    // Which of the two has which number is not certain: they are spoken to alike.
    model("Cloud Stinger 2 Wireless", &[(0x03F0, 0x069F)], CLOUD_3, CORE_SETTINGS),
    model(
        "Cloud II Wireless",
        &[(0x0951, 0x1718), (0x0951, 0x0B92)],
        CLOUD_2,
        CLOUD_2_SETTINGS,
    ),
    model(
        "Cloud II Wireless DTS",
        &[(0x03F0, 0x018B), (0x03F0, 0x0D93), (0x03F0, 0x0696), (0x03F0, 0x1718)],
        CLOUD_2_DTS,
        CLOUD_2_DTS_SETTINGS,
    ),
    model(
        "Cloud Flight S",
        &[(0x0951, 0x16EA), (0x0951, 0x16EB)],
        CLOUD_2,
        CLOUD_2_SETTINGS,
    ),
    model(
        "Cloud Flight",
        &[(0x03F0, 0x0E90), (0x0951, 0x1749), (0x0951, 0x16C4), (0x0951, 0x1723)],
        FLIGHT,
        &[],
    ),
];

pub fn of(vendor_id: u16, product_id: u16) -> Option<&'static Model> {
    MODELS
        .iter()
        .find(|model| model.products.contains(&(vendor_id, product_id)))
}
