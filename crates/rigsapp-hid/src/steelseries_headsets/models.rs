//! What each Arctis headset can set, by which command, and where it says how it is set.
//!
//! Places are counted from the command that an answer repeats, which is place 0.

use super::equalizer::{BLUETOOTH_TONES, Equalizer, Gain, MICROPHONE_TONES, Tone, Wire};

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    pub products: &'static [u16],
    /// In front of every report; 0: they have none.
    pub(super) report_id: u8,
    /// Commands are feature reports, which nothing answers.
    pub(super) by_feature: bool,
    /// Between two commands.
    pub(super) pause_ms: u64,
    pub(super) state: State,
    /// The questions about its settings, but for [`STATE`] that all wireless headsets answer.
    pub(super) asks: &'static [Ask],
    pub(super) settings: &'static [Setting],
    pub(super) equalizer: Option<Equalizer>,
    pub(super) channel: Channel,
}

/// Which of its collections takes the commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Channel {
    /// The usual one: FFC0, 1.
    Usual,
    /// The one of the vendor's pages on this interface: which page is not documented.
    Interface(i32),
}

impl Model {
    pub fn has_battery(&self) -> bool {
        self.state != State::Wired
    }
}

/// The question about the battery and the connection, and the name of its answer on the models that
/// ask it otherwise ([`State::questions`]).
pub(super) const STATE: u8 = 0xB0;
/// Which curve of the equalizer a station plays.
pub(super) const SLOT: u8 = 0x2E;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ask {
    pub command: u8,
    /// The answer is too long for an input report: it waits in a feature report.
    pub by_feature: bool,
}

/// How the answer to [`STATE`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    /// Always there, and without a battery.
    Wired,
    /// A dongle: the connection first, then the battery, up to `full`, and whether it charges after.
    Dongle { battery: usize, full: u8 },
    /// A station: the battery, up to `full`, and one bit for what the headset does.
    Station { full: u8 },
    /// The same, that tells the connection apart.
    Omni,
    /// Two earbuds.
    Buds,
    /// The Arctis 1 Wireless and its like: whether it is away (1), then the battery in percent.
    First,
    /// The Arctis 7: the battery alone, in percent.
    Seven,
    /// The Arctis 9: an answer that does not repeat the question; connected (1), and a voltage.
    Nine,
    /// The Arctis Pro Wireless: two such questions, the connection and the battery of 4 levels.
    Pro,
}

impl State {
    /// What is asked, in this order.
    pub fn questions(self) -> &'static [&'static [u8]] {
        match self {
            Self::Wired => &[],
            Self::Dongle { .. } | Self::Station { .. } | Self::Omni | Self::Buds => &[&[STATE]],
            Self::First => &[&[0x12]],
            Self::Seven => &[&[0x18]],
            Self::Nine => &[&[0x20, 0x00]],
            Self::Pro => &[&[0x41, 0xAA], &[0x40, 0xAA]],
        }
    }

    /// Whether an answer starts with its question.
    pub fn repeats(self) -> bool {
        !matches!(self, Self::Nine | Self::Pro)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Setting {
    pub id: &'static str,
    pub command: u8,
    pub values: Values,
    pub form: Form,
    /// The question whose answer has it, and where. `None`: it is not told.
    pub told: Option<(u8, usize)>,
    /// What a new headset does.
    pub factory: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Values {
    Switch {
        off: u8,
        on: u8,
    },
    /// Sent as they are.
    Range(u8, u8),
    /// By steps from 0, each sent as one of these.
    Steps(&'static [u8]),
    /// What is shown, and what is sent.
    Choice(&'static [(i32, u8)]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Plain,
    /// On or off, then a level that is never 0, then these. Told at this place whether it is on.
    Switched {
        on: usize,
        then: &'static [u8],
    },
    /// One of the gestures of [`TAPS`]: all are sent together.
    Tap(usize),
    /// Followed by these.
    Then(&'static [u8]),
    /// After this byte.
    After(u8),
    /// On or off, nothing, then the level. Told at this place whether it is on.
    Apart {
        on: usize,
    },
    /// Minutes, sent as seconds on two bytes after an empty one.
    Seconds,
    /// One of the volumes of the station's output for a stream: all are sent together, the PC's twice.
    Stream(usize),
    /// A ready-made curve, by its rank.
    Tone(&'static [Tone]),
}

/// The gestures of the earbuds, as they are told by the answer to [`STATE`] and sent back: what each
/// does with the dongle, with Bluetooth and during a call.
pub(super) const TAPS: std::ops::Range<usize> = 14..40;

const fn setting(id: &'static str, command: u8, values: Values, told: (u8, usize), factory: i32) -> Setting {
    Setting {
        id,
        command,
        values,
        form: Form::Plain,
        told: Some(told),
        factory,
    }
}

const fn untold(id: &'static str, command: u8, values: Values, factory: i32) -> Setting {
    Setting {
        id,
        command,
        values,
        form: Form::Plain,
        told: None,
        factory,
    }
}

const fn shaped(
    id: &'static str,
    command: u8,
    values: Values,
    form: Form,
    told: Option<(u8, usize)>,
    factory: i32,
) -> Setting {
    Setting {
        id,
        command,
        values,
        form,
        told,
        factory,
    }
}

const fn ask(command: u8) -> Ask {
    Ask {
        command,
        by_feature: false,
    }
}

const SWITCH: Values = Values::Switch { off: 0, on: 1 };
/// Minutes without sound; 0: never.
const MINUTES: Values = Values::Choice(&[
    (0, 0),
    (1, 1),
    (5, 5),
    (10, 10),
    (15, 15),
    (30, 30),
    (45, 45),
    (60, 60),
    (75, 75),
    (90, 90),
]);
/// The same, by their rank.
const RANKED_MINUTES: Values = Values::Choice(&[(0, 0), (1, 1), (5, 2), (10, 3), (15, 4), (30, 5), (60, 6)]);
/// Nothing, the game softer, the game silent.
const CALLS: Values = Values::Choice(&[(0, 0), (1, 1), (2, 2)]);
/// Off, what is around is heard, what is around is cancelled.
const NOISE: Values = Values::Choice(&[(0, 0), (1, 1), (2, 2)]);
/// Media keys and what the earbuds do by themselves, as they number them.
const TAP_JOBS: Values = Values::Choice(&[
    (0, 0),
    (0xCD, 0xCD),
    (0xB5, 0xB5),
    (0xB6, 0xB6),
    (0xE9, 0xE9),
    (0xEA, 0xEA),
    (0x49, 0x49),
    (0xE2, 0xE2),
    (0x51, 0x51),
    (0x53, 0x53),
]);

const AUTO_OFF: &str = "auto-off";
const SIDETONE: &str = "sidetone";
const MICROPHONE: &str = "microphone-volume";
const MICROPHONE_LIGHT: &str = "microphone-light";
const LIMITER: &str = "volume-limiter";
const LONG_RANGE: &str = "long-range";
const BLUETOOTH_ON: &str = "bluetooth-on";
const BLUETOOTH_CALL: &str = "bluetooth-call";
const NOISE_MODE: &str = "noise-mode";
const NOISE_STRENGTH: &str = "noise-strength";
const TRANSPARENCY: &str = "transparency";
const LINE_OUT: &str = "line-out";
const STATION_LIGHT: &str = "station-brightness";
const STATION_OFF: &str = "station-screen-off";
const STATION_SIMPLE: &str = "station-simple";
/// The volumes of a stream, in the order of [`Form::Stream`].
pub(super) const STREAMS: [&str; 3] = ["stream-pc", "stream-aux", "stream-microphone"];

const OLD_LEVEL: Values = Values::Range(0, 0x12);
const PERCENT: Values = Values::Range(0, 100);
/// Tens of minutes.
const TENS: Values = Values::Choice(&[(0, 0), (10, 1), (20, 2), (30, 3), (60, 6), (90, 9)]);
const LONG_MINUTES: Values = Values::Choice(&[(0, 0), (10, 10), (15, 15), (30, 30), (60, 60), (90, 90)]);
const SPEAKERS: Values = Values::Choice(&[(1, 1), (2, 2)]);

/// Ten gains that the headset does not tell.
const fn gains(zero: u8, limit: i32) -> Option<Equalizer> {
    Some(Equalizer {
        limit,
        wire: Wire::Gains { zero },
        told: None,
    })
}

const fn filters(name: u8, gain: Gain, limit: i32) -> Option<Equalizer> {
    Some(Equalizer {
        limit,
        wire: Wire::Filters {
            name,
            link: false,
            last: None,
            gain,
        },
        told: Some((0x20, 1)),
    })
}

/// That of the first stations: the curve that plays, then the user's own.
const STATION_EQUALIZER: Option<Equalizer> = Some(Equalizer {
    limit: 10,
    wire: Wire::Slot {
        zero: 20,
        told: (0x20, 5),
    },
    told: Some((0x20, 6)),
});
const GEN_2_EQUALIZER: Option<Equalizer> = Some(Equalizer {
    limit: 10,
    wire: Wire::Filters {
        name: 0xA7,
        link: true,
        last: Some(0x27),
        gain: Gain::Tenths,
    },
    told: Some((0x32, 2)),
});
const WHOLE_EQUALIZER: Option<Equalizer> = Some(Equalizer {
    limit: 12,
    wire: Wire::Whole,
    told: Some((0x20, 61)),
});

/// Settings that the Nova 7 have in common.
const NOVA_7_SIDETONE: Setting = setting(SIDETONE, 0x39, Values::Range(0, 3), (0x20, 2), 0);
const NOVA_7_MICROPHONE: Setting = setting(MICROPHONE, 0x37, Values::Range(0, 7), (0x20, 1), 7);
const NOVA_7_LIMITER: Setting = setting(LIMITER, 0x3A, SWITCH, (0x20, 3), 0);
const NOVA_7_LIGHT: Setting = setting(MICROPHONE_LIGHT, 0xAE, Values::Range(0, 3), (0xA0, 2), 3);
const DONGLE_AUTO_OFF: Setting = setting(AUTO_OFF, 0xA3, MINUTES, (0xA0, 1), 30);
const NOVA_7_BLUETOOTH_ON: Setting = setting(BLUETOOTH_ON, 0xB2, SWITCH, (STATE, 7), 0);
const NOVA_7_BLUETOOTH_CALL: Setting = setting(BLUETOOTH_CALL, 0xB3, CALLS, (STATE, 8), 0);

const NOVA_7_GEN_2: &[Setting] = &[
    NOVA_7_SIDETONE,
    NOVA_7_MICROPHONE,
    NOVA_7_LIGHT,
    NOVA_7_LIMITER,
    DONGLE_AUTO_OFF,
    NOVA_7_BLUETOOTH_ON,
    NOVA_7_BLUETOOTH_CALL,
];
const NOVA_7_ASKS: &[Ask] = &[ask(0x20), ask(0xA0), ask(0x32)];

const fn nova_7(
    name: &'static str,
    products: &'static [u16],
    full: u8,
    asks: &'static [Ask],
    settings: &'static [Setting],
    equalizer: Option<Equalizer>,
) -> Model {
    Model {
        name,
        products,
        report_id: 0,
        by_feature: false,
        pause_ms: 30,
        state: State::Dongle { battery: 2, full },
        asks,
        settings,
        equalizer,
        channel: Channel::Usual,
    }
}

const NOVA_5_ASKS: &[Ask] = &[ask(0x20), ask(0xA0), ask(0x36)];

const fn nova_5(
    name: &'static str,
    products: &'static [u16],
    settings: &'static [Setting],
    equalizer: Option<Equalizer>,
) -> Model {
    Model {
        name,
        products,
        report_id: 0,
        by_feature: false,
        pause_ms: 30,
        state: State::Dongle { battery: 3, full: 100 },
        asks: NOVA_5_ASKS,
        settings,
        equalizer,
        channel: Channel::Usual,
    }
}

const NOVA_5_SETTINGS: &[Setting] = &[
    setting(SIDETONE, 0x39, Values::Range(0, 10), (0x20, 62), 0),
    setting(MICROPHONE, 0x37, Values::Range(0, 15), (0x20, 61), 15),
    setting(MICROPHONE_LIGHT, 0xAE, Values::Steps(&[0, 1, 4, 10]), (0xA0, 2), 3),
    setting(LIMITER, 0x27, SWITCH, (0x20, 63), 0),
    DONGLE_AUTO_OFF,
    // 1 is the fast mode.
    setting(LONG_RANGE, 0x35, Values::Switch { off: 1, on: 0 }, (0x36, 1), 0),
];

/// Every headset Rigsapp knows.
pub const MODELS: &[Model] = &[
    nova_7(
        "Arctis Nova 7",
        &[0x2202, 0x223A, 0x227A],
        4,
        &[],
        // The first ones do not say how they are set.
        &[
            untold(SIDETONE, 0x39, Values::Range(0, 3), 0),
            untold(MICROPHONE, 0x37, Values::Range(0, 7), 7),
            untold(MICROPHONE_LIGHT, 0xAE, Values::Range(0, 3), 3),
            untold(LIMITER, 0x3A, SWITCH, 0),
            untold(AUTO_OFF, 0xA3, MINUTES, 30),
            untold(BLUETOOTH_ON, 0xB2, SWITCH, 0),
            untold(BLUETOOTH_CALL, 0xB3, CALLS, 0),
        ],
        gains(20, 10),
    ),
    nova_7(
        "Arctis Nova 7X",
        &[0x2206, 0x22A4],
        4,
        &[],
        &[
            untold(SIDETONE, 0x39, Values::Range(0, 3), 0),
            untold(MICROPHONE, 0x37, Values::Range(0, 7), 7),
            untold(MICROPHONE_LIGHT, 0xAE, Values::Range(0, 3), 3),
            untold(LIMITER, 0x3A, SWITCH, 0),
            untold(AUTO_OFF, 0xA3, MINUTES, 30),
            untold(BLUETOOTH_ON, 0xB2, SWITCH, 0),
            untold(BLUETOOTH_CALL, 0xB3, CALLS, 0),
        ],
        gains(20, 10),
    ),
    nova_7(
        "Arctis Nova 7P",
        &[0x220A],
        4,
        &[],
        // Its sidetone does nothing.
        &[
            untold(MICROPHONE, 0x37, Values::Range(0, 7), 7),
            untold(MICROPHONE_LIGHT, 0xAE, Values::Range(0, 3), 3),
            untold(LIMITER, 0x3A, SWITCH, 0),
            untold(AUTO_OFF, 0xA3, MINUTES, 30),
            untold(BLUETOOTH_ON, 0xB2, SWITCH, 0),
            untold(BLUETOOTH_CALL, 0xB3, CALLS, 0),
        ],
        gains(20, 10),
    ),
    nova_7(
        "Arctis Nova 7 Gen 2",
        &[0x22A1, 0x227E, 0x22A9, 0x22AB],
        100,
        NOVA_7_ASKS,
        NOVA_7_GEN_2,
        GEN_2_EQUALIZER,
    ),
    nova_7(
        "Arctis Nova 7X Gen 2",
        &[0x2258, 0x229E, 0x22A5, 0x22AD],
        100,
        NOVA_7_ASKS,
        NOVA_7_GEN_2,
        GEN_2_EQUALIZER,
    ),
    nova_7(
        "Arctis Nova 7P Gen 2",
        &[0x22A7, 0x2298],
        100,
        NOVA_7_ASKS,
        &[
            NOVA_7_MICROPHONE,
            NOVA_7_LIGHT,
            NOVA_7_LIMITER,
            DONGLE_AUTO_OFF,
            NOVA_7_BLUETOOTH_ON,
            NOVA_7_BLUETOOTH_CALL,
        ],
        GEN_2_EQUALIZER,
    ),
    nova_5(
        "Arctis Nova 5",
        &[0x2232],
        NOVA_5_SETTINGS,
        filters(0xA5, Gain::Halves, 10),
    ),
    nova_5(
        "Arctis Nova 5X",
        &[0x2253, 0x2255, 0x2264],
        NOVA_5_SETTINGS,
        filters(0xA5, Gain::Halves, 10),
    ),
    nova_5(
        "Arctis Nova 3 Wireless",
        &[0x2269, 0x226D],
        &[
            setting(SIDETONE, 0x39, Values::Range(0, 10), (0x20, 62), 0),
            setting(MICROPHONE, 0x37, Values::Range(0, 15), (0x20, 61), 15),
            setting(LIMITER, 0x27, SWITCH, (0x20, 63), 0),
            DONGLE_AUTO_OFF,
            // The other way round, and not told.
            untold(LONG_RANGE, 0x35, SWITCH, 0),
        ],
        filters(0xA5, Gain::Tenths, 10),
    ),
    Model {
        name: "Arctis Nova 3",
        products: &[0x12EC],
        report_id: 0x06,
        by_feature: true,
        pause_ms: 10,
        state: State::Wired,
        asks: &[],
        settings: &[
            untold(SIDETONE, 0x39, Values::Range(0, 3), 0),
            untold(MICROPHONE, 0x37, Values::Range(0, 10), 10),
            untold(MICROPHONE_LIGHT, 0xAE, Values::Range(0, 3), 3),
        ],
        equalizer: None,
        channel: Channel::Usual,
    },
    Model {
        name: "Arctis Nova Pro Wireless",
        products: &[0x12E0, 0x12E5, 0x225D],
        report_id: 0x06,
        by_feature: false,
        pause_ms: 50,
        state: State::Station { full: 8 },
        asks: &[ask(0x20), ask(0x80)],
        settings: &[
            setting(NOISE_MODE, 0xBD, NOISE, (STATE, 9), 0),
            setting(TRANSPARENCY, 0xB9, Values::Range(1, 10), (STATE, 7), 5),
            setting(SIDETONE, 0x39, Values::Range(0, 3), (0x20, 17), 0),
            setting(MICROPHONE, 0x37, Values::Range(1, 10), (0x20, 16), 10),
            setting(MICROPHONE_LIGHT, 0xBF, Values::Range(1, 10), (STATE, 10), 10),
            setting("high-gain", 0x27, Values::Switch { off: 1, on: 2 }, (0x20, 3), 1),
            setting(AUTO_OFF, 0xC1, RANKED_MINUTES, (STATE, 11), 30),
            setting(LONG_RANGE, 0xC3, SWITCH, (STATE, 12), 0),
            setting(BLUETOOTH_ON, 0xB2, SWITCH, (STATE, 1), 0),
            setting(BLUETOOTH_CALL, 0xB3, CALLS, (STATE, 2), 0),
            setting(LINE_OUT, 0x43, SPEAKERS, (0x20, 18), 1),
            stream(0, 21),
            stream(1, 23),
            stream(2, 24),
            setting(STATION_LIGHT, 0x85, Values::Range(1, 10), (0x80, 2), 10),
            setting(STATION_SIMPLE, 0x89, SWITCH, (0x80, 4), 0),
        ],
        equalizer: STATION_EQUALIZER,
        channel: Channel::Usual,
    },
    Model {
        name: "Arctis Nova Pro Omni",
        products: &[0x2290],
        report_id: 0x01,
        by_feature: false,
        pause_ms: 50,
        state: State::Omni,
        asks: &[
            Ask {
                command: 0x20,
                by_feature: true,
            },
            ask(0x80),
        ],
        settings: &[
            setting(NOISE_MODE, 0xBD, NOISE, (STATE, 9), 0),
            setting(NOISE_STRENGTH, 0xB8, Values::Range(1, 3), (STATE, 15), 3),
            setting(TRANSPARENCY, 0xB9, Values::Range(1, 10), (STATE, 7), 5),
            Setting {
                id: SIDETONE,
                command: 0x38,
                values: Values::Range(0, 10),
                form: Form::Switched { on: 0xA9, then: &[] },
                told: Some((0x20, 0x92)),
                factory: 0,
            },
            setting(MICROPHONE, 0x37, Values::Range(1, 10), (0x20, 0x91), 10),
            Setting {
                id: "microphone-noise-level",
                command: 0x3C,
                values: Values::Choice(&[(0, 0), (1, 1), (2, 2), (3, 3)]),
                // The microphone on the ear is left as it is.
                form: Form::Switched { on: 0xA4, then: &[1] },
                told: Some((0x20, 0xA5)),
                factory: 0,
            },
            setting(MICROPHONE_LIGHT, 0xBF, Values::Range(1, 10), (STATE, 10), 10),
            setting(LIMITER, 0x27, SWITCH, (0x20, 0x8F), 0),
            setting(AUTO_OFF, 0xC1, RANKED_MINUTES, (STATE, 11), 30),
            setting(BLUETOOTH_ON, 0xB2, SWITCH, (STATE, 1), 0),
            setting(BLUETOOTH_CALL, 0xB3, CALLS, (STATE, 2), 0),
            setting(LINE_OUT, 0x43, SPEAKERS, (0x20, 0x93), 1),
            stream(0, 0x9B),
            stream(1, 0x9D),
            stream(2, 0x9E),
            setting(STATION_LIGHT, 0x85, Values::Range(1, 10), (0x80, 2), 10),
            setting(STATION_OFF, 0x83, RANKED_MINUTES, (0x80, 1), 30),
            setting("station-dims", 0x88, SWITCH, (0x80, 9), 1),
            setting(STATION_SIMPLE, 0x89, SWITCH, (0x80, 4), 0),
            setting(
                "station-shows",
                0x8A,
                Values::Choice(&[(0, 0), (1, 1), (2, 2)]),
                (0x80, 10),
                0,
            ),
            MICROPHONE_TONE,
            BLUETOOTH_TONE,
        ],
        equalizer: WHOLE_EQUALIZER,
        channel: Channel::Usual,
    },
    Model {
        name: "Arctis GameBuds",
        products: &[0x230A, 0x2317],
        report_id: 0,
        by_feature: false,
        pause_ms: 50,
        state: State::Buds,
        asks: &[
            Ask {
                command: 0x20,
                by_feature: true,
            },
            ask(0x24),
            ask(0x22),
        ],
        settings: &[
            setting(NOISE_MODE, 0xBD, NOISE, (STATE, 9), 0),
            setting(NOISE_STRENGTH, 0xB8, Values::Range(1, 3), (STATE, 8), 2),
            setting(TRANSPARENCY, 0xB9, Values::Range(0, 10), (STATE, 7), 6),
            setting(SIDETONE, 0x39, Values::Steps(&[0, 3, 6, 10]), (0x20, 122), 0),
            setting(MICROPHONE, 0x37, Values::Range(0, 10), (0x20, 121), 10),
            setting(LIMITER, 0x27, SWITCH, (0x20, 123), 0),
            setting("wear-pause", 0xC5, SWITCH, (STATE, 12), 1),
            setting(AUTO_OFF, 0xC1, MINUTES, (STATE, 11), 30),
            setting("dongle-volume", 0x25, Values::Range(0, 15), (0x24, 1), 15),
            setting("bluetooth-volume", 0x23, Values::Range(0, 15), (0x22, 1), 15),
            tap("tap-left-1", 23),
            tap("tap-left-2", 26),
            tap("tap-right-1", 14),
            tap("tap-right-2", 17),
        ],
        equalizer: filters(0x19, Gain::Tenths, 10),
        channel: Channel::Usual,
    },
    Model {
        name: "Arctis Nova Elite",
        products: &[0x2244, 0x2246, 0x2270],
        report_id: 0x01,
        by_feature: false,
        pause_ms: 50,
        state: State::Omni,
        asks: &[
            Ask {
                command: 0x20,
                by_feature: true,
            },
            ask(0x80),
        ],
        settings: &[
            setting(NOISE_MODE, 0xBD, NOISE, (STATE, 9), 0),
            setting(NOISE_STRENGTH, 0xB8, Values::Range(1, 3), (STATE, 15), 3),
            setting(TRANSPARENCY, 0xB9, Values::Range(1, 10), (STATE, 7), 8),
            shaped(
                SIDETONE,
                0x38,
                Values::Range(0, 10),
                Form::Switched { on: 0xA9, then: &[] },
                Some((0x20, 0x92)),
                0,
            ),
            shaped(
                "sidetone-ear",
                0x39,
                Values::Range(0, 10),
                Form::Switched { on: 0xAB, then: &[] },
                Some((0x20, 0xAA)),
                0,
            ),
            setting(MICROPHONE, 0x37, Values::Range(1, 10), (0x20, 0x91), 10),
            setting(MICROPHONE_LIGHT, 0xBF, Values::Range(1, 10), (STATE, 10), 10),
            setting("high-gain", 0x27, Values::Switch { off: 1, on: 0 }, (0x20, 0x8F), 1),
            setting(AUTO_OFF, 0xC1, RANKED_MINUTES, (STATE, 11), 30),
            setting(BLUETOOTH_ON, 0xB2, SWITCH, (STATE, 1), 1),
            setting(BLUETOOTH_CALL, 0xB3, CALLS, (STATE, 2), 0),
            setting(LINE_OUT, 0x43, SPEAKERS, (0x20, 0x93), 1),
            stream(0, 0x9B),
            stream(1, 0x9D),
            stream(2, 0x9E),
            setting(STATION_LIGHT, 0x85, Values::Range(1, 10), (0x80, 2), 10),
            setting(STATION_OFF, 0x83, RANKED_MINUTES, (0x80, 1), 30),
            setting("station-dims", 0x88, SWITCH, (0x80, 9), 1),
            setting(STATION_SIMPLE, 0x89, SWITCH, (0x80, 4), 0),
            setting(
                "station-shows",
                0x8A,
                Values::Choice(&[(0, 0), (1, 1), (2, 2)]),
                (0x80, 10),
                0,
            ),
            MICROPHONE_TONE,
            BLUETOOTH_TONE,
        ],
        equalizer: WHOLE_EQUALIZER,
        channel: Channel::Usual,
    },
    Model {
        name: "Arctis Nova Pro",
        products: &[0x12CB, 0x12CD, 0x12FA],
        report_id: 0x06,
        by_feature: false,
        pause_ms: 50,
        state: State::Wired,
        // A question it does not know blocks this one until it is plugged in again: no other.
        asks: &[ask(0x20)],
        settings: &[
            setting(SIDETONE, 0x39, Values::Range(0, 3), (0x20, 17), 0),
            setting(MICROPHONE, 0x37, Values::Range(1, 10), (0x20, 16), 10),
            setting("high-gain", 0x27, Values::Switch { off: 1, on: 2 }, (0x20, 3), 1),
            setting(LINE_OUT, 0x43, SPEAKERS, (0x20, 18), 1),
            stream(0, 21),
            stream(1, 23),
            stream(2, 24),
            untold(STATION_LIGHT, 0x85, Values::Range(1, 10), 10),
            untold(STATION_OFF, 0x83, RANKED_MINUTES, 1),
        ],
        equalizer: STATION_EQUALIZER,
        channel: Channel::Interface(4),
    },
    Model {
        name: "Arctis Nova 4",
        products: &[0x12F2, 0x12F6],
        report_id: 0,
        by_feature: false,
        pause_ms: 30,
        state: State::Dongle { battery: 2, full: 4 },
        asks: &[],
        settings: &[
            untold(SIDETONE, 0x39, Values::Range(0, 3), 0),
            untold(MICROPHONE, 0x37, Values::Range(0, 7), 7),
            shaped(
                MICROPHONE_LIGHT,
                0xAE,
                Values::Range(0, 3),
                Form::Then(&[1, 20]),
                None,
                3,
            ),
            untold(LIMITER, 0x3A, SWITCH, 0),
            untold(AUTO_OFF, 0xA3, MINUTES, 30),
        ],
        equalizer: gains(24, 12),
        channel: Channel::Usual,
    },
    Model {
        name: "Arctis 7+",
        products: &[0x220E, 0x2212, 0x2216, 0x2236],
        report_id: 0,
        by_feature: false,
        pause_ms: 30,
        state: State::Dongle { battery: 2, full: 4 },
        asks: &[],
        settings: &[
            untold(SIDETONE, 0x39, Values::Range(0, 3), 0),
            untold(MICROPHONE, 0x37, Values::Range(0, 7), 7),
            untold(MICROPHONE_LIGHT, 0xAE, Values::Range(0, 3), 3),
            untold(AUTO_OFF, 0xA3, MINUTES, 30),
        ],
        equalizer: gains(24, 12),
        channel: Channel::Usual,
    },
    first("Arctis 1 Wireless", &[0x12B3, 0x12B6]),
    first("Arctis 7X", &[0x12D7]),
    first("Arctis 7P", &[0x12D5]),
    Model {
        name: "Arctis 7",
        products: &[0x1260, 0x12AD],
        report_id: 0x06,
        by_feature: false,
        pause_ms: 20,
        state: State::Seven,
        asks: OLD_ASKS,
        settings: &[
            OLD_SIDETONE,
            OLD_MICROPHONE,
            untold(AUTO_OFF, 0x51, LONG_MINUTES, 30),
            shaped(
                "dongle-lamp",
                0x55,
                Values::Switch { off: 0, on: 2 },
                Form::After(1),
                None,
                1,
            ),
        ],
        equalizer: None,
        channel: Channel::Interface(5),
    },
    Model {
        name: "Arctis 9",
        products: &[0x12C2],
        report_id: 0,
        by_feature: false,
        pause_ms: 30,
        state: State::Nine,
        asks: &[],
        settings: &[
            shaped(
                SIDETONE,
                0x06,
                Values::Steps(&[0xC0, 0xD5, 0xE8, 0xFD]),
                Form::After(0),
                Some((STATE, 8)),
                0,
            ),
            shaped(AUTO_OFF, 0x04, LONG_MINUTES, Form::Seconds, None, 30),
        ],
        equalizer: None,
        channel: Channel::Interface(0),
    },
    Model {
        name: "Arctis Pro Wireless",
        products: &[0x1290],
        report_id: 0,
        by_feature: false,
        pause_ms: 40,
        state: State::Pro,
        asks: &[],
        settings: &[
            pro(SIDETONE, 0x39, Values::Range(0, 9), 0),
            pro(MICROPHONE_LIGHT, 0x3E, Values::Range(0, 10), 10),
            pro(LIMITER, 0x27, SWITCH, 0),
            pro(AUTO_OFF, 0x3C, TENS, 30),
            pro(BLUETOOTH_ON, 0x62, SWITCH, 0),
            pro("bluetooth-mute", 0x63, SWITCH, 0),
            pro(STATION_LIGHT, 0x85, Values::Range(0, 10), 10),
            pro("station-idle", 0x89, Values::Choice(&[(0, 0), (1, 1), (2, 2)]), 0),
            pro(
                "station-idle-after",
                0x60,
                Values::Choice(&[(30, 3), (60, 6), (120, 12), (300, 30), (600, 60)]),
                300,
            ),
        ],
        equalizer: None,
        channel: Channel::Interface(0),
    },
    Model {
        name: "Arctis Pro + GameDAC",
        products: &[0x1280],
        report_id: 0,
        by_feature: false,
        pause_ms: 50,
        state: State::Wired,
        // It answers on another collection, by a report that is not documented well enough.
        asks: &[],
        settings: &[
            untold(SIDETONE, 0x39, Values::Range(0, 3), 0),
            untold("high-gain", 0x27, Values::Switch { off: 1, on: 2 }, 1),
            untold(LINE_OUT, 0x43, SPEAKERS, 1),
            untold(
                STATION_LIGHT,
                0x85,
                Values::Steps(&[24, 48, 72, 96, 120, 144, 168, 192, 216, 240]),
                9,
            ),
        ],
        equalizer: None,
        channel: Channel::Interface(0),
    },
];

const OLD_SIDETONE: Setting = shaped(SIDETONE, 0x35, OLD_LEVEL, Form::Apart { on: 1 }, Some((0x34, 3)), 0);
const OLD_MICROPHONE: Setting = shaped(MICROPHONE, 0x33, PERCENT, Form::After(0), Some((0x32, 2)), 100);

const OLD_ASKS: &[Ask] = &[ask(0x32), ask(0x34)];
const FIRST_SETTINGS: &[Setting] = &[OLD_SIDETONE, OLD_MICROPHONE, untold(AUTO_OFF, 0x53, LONG_MINUTES, 30)];

const fn first(name: &'static str, products: &'static [u16]) -> Model {
    Model {
        name,
        products,
        report_id: 0x06,
        by_feature: false,
        pause_ms: 20,
        state: State::First,
        asks: OLD_ASKS,
        settings: FIRST_SETTINGS,
        equalizer: None,
        channel: Channel::Interface(3),
    }
}

/// A setting of the Arctis Pro Wireless.
const fn pro(id: &'static str, command: u8, values: Values, factory: i32) -> Setting {
    shaped(id, command, values, Form::After(0xAA), None, factory)
}

const MICROPHONE_TONE: Setting = shaped(
    "microphone-tone",
    0x1D,
    Values::Choice(&[(0, 0), (1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6), (7, 7)]),
    Form::Tone(MICROPHONE_TONES),
    Some((0x20, 0x95)),
    0,
);
const BLUETOOTH_TONE: Setting = shaped(
    "bluetooth-tone",
    0x1F,
    Values::Choice(&[(0, 0), (1, 1), (2, 2), (3, 3)]),
    Form::Tone(BLUETOOTH_TONES),
    Some((0x20, 0x96)),
    0,
);

const fn stream(rank: usize, at: usize) -> Setting {
    shaped(STREAMS[rank], 0x47, PERCENT, Form::Stream(rank), Some((0x20, at)), 100)
}

const fn tap(id: &'static str, at: usize) -> Setting {
    Setting {
        id,
        command: 0xC9,
        values: TAP_JOBS,
        form: Form::Tap(at),
        told: Some((STATE, at)),
        factory: 0,
    }
}

pub fn model(product_id: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.products.contains(&product_id))
}

impl Values {
    pub(super) fn sent(self, value: i32) -> Option<u8> {
        match self {
            Self::Switch { off, on } => [off, on].get(usize::try_from(value).ok()?).copied(),
            Self::Range(min, max) => u8::try_from(value).ok().filter(|code| (min..=max).contains(code)),
            Self::Steps(codes) => codes.get(usize::try_from(value).ok()?).copied(),
            Self::Choice(all) => Some(all.iter().find(|(shown, _)| *shown == value)?.1),
        }
    }

    /// What `code` is shown as. `None`: something else than what is documented.
    pub(super) fn shown(self, code: u8) -> Option<i32> {
        let rank = |codes: &[u8]| codes.iter().position(|known| *known == code).map(|at| at as i32);
        match self {
            Self::Switch { off, on } => rank(&[off, on]),
            Self::Range(min, max) => (min..=max).contains(&code).then(|| code.into()),
            Self::Steps(codes) => rank(codes),
            Self::Choice(all) => Some(all.iter().find(|(_, known)| *known == code)?.0),
        }
    }
}
