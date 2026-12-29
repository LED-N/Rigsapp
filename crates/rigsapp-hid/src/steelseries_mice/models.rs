//! What each SteelSeries mouse has, and how it is told. The factory values are what is shown until
//! the user chooses: these mice do not say how they are set.

use super::lights::{Breath, Header};
use super::lights::{Paint, Rainbow, Strip};
use crate::color::Rgb;
use crate::logitech_hidpp20::LightKind;
use crate::logitech_hidpp20::options::DeviceOption;
use crate::razer::keys::{FIRST_PLAIN_LIGHT, LOGO_LIGHT, WHEEL_LIGHT};

/// How this PC reaches a mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// A mouse that only has a cable.
    Wired,
    /// The cable of a wireless mouse.
    Cable,
    /// The receiver of a wireless mouse, that takes the same commands with a bit more.
    Receiver,
    /// The receiver of a mouse that has no cable, or a station: the commands as they are.
    Plain,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    pub products: &'static [(u16, Link)],
    pub dpi: Dpi,
    pub rate: Rate,
    pub buttons: Option<Buttons>,
    pub lights: Option<Leds>,
    pub brightness: Brightness,
    pub sleep: Sleep,
    /// Its only light has effects but no colour.
    pub plain_effect: Option<&'static [u8]>,
    pub battery: Battery,
}

/// Falls asleep after a time that can be chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sleep {
    None,
    Milliseconds,
    /// Seconds, after this command; never is not one of its choices.
    Seconds(&'static [u8]),
}

/// The DPI steps: a command with all of them, unless its layout says otherwise.
#[derive(Debug, PartialEq, Eq)]
pub struct Dpi {
    pub command: &'static [u8],
    /// The number of the first step.
    pub first: u8,
    pub layout: DpiLayout,
    pub sensor: Sensor,
    pub factory: &'static [i32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DpiLayout {
    /// A byte each.
    Bytes,
    /// Two bytes each, the low one first.
    Words,
    /// Sideways then up and down, for each.
    Pairs,
    /// All of them sideways, then all of them up and down, five places each.
    Columns,
    /// Always five: both ways, two bytes each, then this many bytes about lifting the mouse.
    Full(usize),
    /// Two steps, that its button goes through: the number of the step, its value, then this. A
    /// command each, and nothing says which one is in use.
    Apart(&'static [u8]),
    /// Two bytes each, and a bit for each step instead of how many there are.
    Flags,
}

/// How a sensor writes a DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensor {
    TrueMoveCore,
    TrueMoveAir,
    /// By 50.
    Fifties,
    /// By hundreds up to 7200, a table as the TrueMove Core.
    OldCore,
    /// As many times `step`, with `less` taken off.
    Times {
        most: i32,
        step: i32,
        less: u8,
    },
    /// Only these: `(DPI, code)`.
    Only(&'static [(i32, u8)]),
    /// As it is: `(least, most)`.
    Raw(i32, i32),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rate {
    One {
        command: &'static [u8],
        /// `(Hz, code)`.
        codes: &'static [(i32, u8)],
    },
    /// Without the cable, then with it, in one command.
    Two {
        command: &'static [u8],
        radio: &'static [(i32, u8)],
        cable: &'static [(i32, u8)],
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Buttons {
    pub command: &'static [u8],
    /// How many bytes a button takes.
    pub field: usize,
    /// What comes before a key and a media key.
    pub key: u8,
    pub media: u8,
    pub by_feature: bool,
    /// In the order of the command.
    pub slots: &'static [Slot],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    /// The number of its role ([`super::buttons`]); 0: the wheel, that stays as it is.
    pub role: u8,
    pub factory: u8,
    /// The key it types on a new mouse, after `factory`; 0: none.
    pub types: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Leds {
    pub kinds: &'static [LightKind],
    pub paint: Paint,
    pub strips: &'static [Strip],
    pub rainbow: Option<Rainbow>,
    /// Lights up at each click.
    pub reactive: bool,
    pub breath: Option<Breath>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brightness {
    None,
    Percent,
    /// Five levels.
    Levels,
    /// Four levels, with a command for each of its two lights, or for its only one.
    Four(&'static [&'static [u8]]),
    /// Two bytes, up to 256.
    Wide,
    /// Fifteen levels, together with the time before the lights get weaker.
    AndDim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Battery {
    None,
    /// Steps of 5 %, and a bit that says that it charges.
    Steps,
    /// A state, then a percentage.
    StateAndPercent,
    /// A percentage, then whether it charges: the older Rival 3 Wireless.
    Percent,
}

const RATES_FROM_1: &[(i32, u8)] = &[(125, 4), (250, 3), (500, 2), (1000, 1)];
const RATES_FROM_0: &[(i32, u8)] = &[(125, 3), (250, 2), (500, 1), (1000, 0)];

const fn slot(role: u8, factory: u8) -> Slot {
    Slot {
        role,
        factory,
        types: 0,
    }
}

const fn typing(role: u8, prefix: u8, usage: u8) -> Slot {
    Slot {
        role,
        factory: prefix,
        types: usage,
    }
}

const DPI_BUTTON: u8 = super::buttons::DPI;
const OFF: u8 = super::buttons::NOTHING;
const SIX: [Slot; 6] = [
    slot(1, 1),
    slot(2, 2),
    slot(3, 3),
    slot(4, 4),
    slot(5, 5),
    slot(6, DPI_BUTTON),
];
const WHEEL: [Slot; 2] = [slot(0, super::buttons::WHEEL_UP), slot(0, super::buttons::WHEEL_DOWN)];
const EIGHT: &[Slot] = &[SIX[0], SIX[1], SIX[2], SIX[3], SIX[4], SIX[5], WHEEL[0], WHEEL[1]];
const AEROX_5: &[Slot] = &[
    SIX[0],
    SIX[1],
    SIX[2],
    SIX[3],
    SIX[4],
    SIX[5],
    slot(19, OFF),
    slot(20, OFF),
    slot(21, OFF),
    WHEEL[0],
    WHEEL[1],
];
const RIVAL_5: &[Slot] = &[
    SIX[0],
    SIX[1],
    SIX[2],
    SIX[3],
    SIX[4],
    slot(19, OFF),
    slot(20, OFF),
    slot(21, OFF),
    slot(6, DPI_BUTTON),
    WHEEL[0],
    WHEEL[1],
];

const fn buttons(command: &'static [u8], slots: &'static [Slot]) -> Option<Buttons> {
    Some(Buttons {
        command,
        field: 5,
        key: 0x51,
        media: 0x61,
        by_feature: false,
        slots,
    })
}

const RED: Rgb = Rgb::new(0xFF, 0, 0);
const LIME: Rgb = Rgb::new(0, 0xFF, 0);
const BLUE: Rgb = Rgb::new(0, 0, 0xFF);
const PURPLE: Rgb = Rgb::new(0x80, 0, 0x80);
const ORANGE: Rgb = Rgb::new(0xFF, 0x52, 0);
const AMBER: Rgb = Rgb::new(0xFF, 0x18, 0);

const fn strip(light: u8, factory: Rgb) -> Strip {
    Strip { light, factory }
}

const fn plain(number: u8, factory: Rgb) -> Strip {
    strip(FIRST_PLAIN_LIGHT + number, factory)
}

/// Top, middle and bottom.
const THREE: &[Strip] = &[plain(0, RED), plain(1, LIME), plain(2, BLUE)];
/// No light of its own to choose: there is one.
const ONE: &[Strip] = &[strip(0, RED)];
const ONE_ORANGE: &[Strip] = &[strip(0, ORANGE)];
const TEN: &[Strip] = &[
    strip(WHEEL_LIGHT, AMBER),
    plain(0, AMBER),
    plain(1, AMBER),
    plain(2, AMBER),
    plain(3, AMBER),
    plain(4, AMBER),
    plain(5, AMBER),
    plain(6, AMBER),
    plain(7, AMBER),
    strip(LOGO_LIGHT, AMBER),
];

const ALL_KINDS: &[LightKind] = &[
    LightKind::Off,
    LightKind::Colours,
    LightKind::Cycle,
    LightKind::Reactive,
];
const NO_CLICKS: &[LightKind] = &[LightKind::Off, LightKind::Colours, LightKind::Cycle];
const PLAIN_KINDS: &[LightKind] = &[LightKind::Off, LightKind::Colours];

const MASKED: Option<Leds> = Some(Leds {
    kinds: ALL_KINDS,
    paint: Paint::Together {
        command: 0x21,
        mask_bytes: 1,
    },
    strips: THREE,
    rainbow: Some(Rainbow::Command(&[0x22, 0x07])),
    reactive: true,
    breath: None,
});
const NUMBERED: Option<Leds> = Some(Leds {
    kinds: ALL_KINDS,
    paint: Paint::OneByOne {
        command: &[0x21, 0x01],
        first: 0,
        suffix: &[],
    },
    strips: THREE,
    rainbow: Some(Rainbow::Command(&[0x22, 0xFF])),
    reactive: true,
    breath: None,
});
const PRIME_LIGHT: Option<Leds> = Some(Leds {
    kinds: PLAIN_KINDS,
    paint: Paint::OneByOne {
        command: &[0x62],
        first: 1,
        suffix: &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF],
    },
    strips: ONE_ORANGE,
    rainbow: None,
    reactive: false,
    breath: None,
});

const LOW_STEPS: &[i32] = &[800, 1600];
const FIVE_STEPS: &[i32] = &[400, 800, 1200, 2400, 3200];

const fn dpi(command: &'static [u8], first: u8, sensor: Sensor, factory: &'static [i32]) -> Dpi {
    Dpi {
        command,
        first,
        layout: match sensor {
            Sensor::Fifties => DpiLayout::Words,
            _ => DpiLayout::Bytes,
        },
        sensor,
        factory,
    }
}

const fn rate(command: &'static [u8], codes: &'static [(i32, u8)]) -> Rate {
    Rate::One { command, codes }
}

/// A recent mouse with a cable.
const fn wired(name: &'static str, products: &'static [(u16, Link)], dpi: Dpi, slots: &'static [Slot]) -> Model {
    Model {
        name,
        products,
        dpi,
        rate: rate(&[0x2B], RATES_FROM_1),
        buttons: buttons(&[0x2A], slots),
        lights: MASKED,
        brightness: Brightness::Percent,
        sleep: Sleep::None,
        plain_effect: None,
        battery: Battery::None,
    }
}

/// Its wireless sister.
const fn wireless(name: &'static str, products: &'static [(u16, Link)], buttons: Option<Buttons>) -> Model {
    Model {
        name,
        products,
        dpi: dpi(&[0x2D], 0, Sensor::TrueMoveAir, FIVE_STEPS),
        rate: rate(&[0x2B], RATES_FROM_0),
        buttons,
        lights: NUMBERED,
        brightness: Brightness::AndDim,
        sleep: Sleep::Milliseconds,
        plain_effect: None,
        battery: Battery::Steps,
    }
}

const fn rival_3_wireless(name: &'static str, products: &'static [(u16, Link)], dpi: Dpi) -> Model {
    Model {
        name,
        products,
        dpi,
        rate: rate(&[0x17], RATES_FROM_0),
        buttons: buttons(&[0x19], &SIX),
        lights: None,
        brightness: Brightness::None,
        sleep: Sleep::None,
        plain_effect: None,
        battery: Battery::Percent,
    }
}

const fn prime(name: &'static str, products: &'static [(u16, Link)]) -> Model {
    Model {
        name,
        products,
        dpi: dpi(&[0x61], 0, Sensor::Fifties, FIVE_STEPS),
        rate: rate(&[0x5D], RATES_FROM_1),
        buttons: buttons(&[0x5B], &SIX),
        lights: PRIME_LIGHT,
        brightness: Brightness::Wide,
        sleep: Sleep::None,
        plain_effect: None,
        battery: Battery::None,
    }
}

const fn prime_wireless(name: &'static str, products: &'static [(u16, Link)]) -> Model {
    Model {
        lights: Some(Leds {
            kinds: PLAIN_KINDS,
            paint: Paint::OneByOne {
                command: &[0x21, 0x01],
                first: 0,
                suffix: &[],
            },
            strips: ONE,
            rainbow: None,
            reactive: false,
            breath: None,
        }),
        ..wireless(name, products, buttons(&[0x2A], EIGHT))
    }
}

/// The mice before those: two steps apart, and nothing that is told in another way since.
const fn older(name: &'static str, products: &'static [(u16, Link)], dpi: Dpi, buttons: Option<Buttons>) -> Model {
    Model {
        name,
        products,
        dpi,
        rate: rate(&[0x04, 0x00], RATES_FROM_1),
        buttons,
        lights: None,
        brightness: Brightness::None,
        sleep: Sleep::None,
        plain_effect: None,
        battery: Battery::None,
    }
}

const fn apart(command: &'static [u8], suffix: &'static [u8], sensor: Sensor, factory: &'static [i32]) -> Dpi {
    Dpi {
        command,
        first: 1,
        layout: DpiLayout::Apart(suffix),
        sensor,
        factory,
    }
}

const fn hundreds() -> Sensor {
    Sensor::Times {
        most: 12_000,
        step: 100,
        less: 1,
    }
}

const RIVAL_100: Sensor = Sensor::Only(&[
    (250, 8),
    (500, 7),
    (1000, 6),
    (1250, 5),
    (1500, 4),
    (1750, 3),
    (2000, 2),
    (4000, 1),
]);
const KINZU: Sensor = Sensor::Only(&[(400, 4), (800, 3), (1600, 2), (3200, 1)]);
const KANA: Sensor = Sensor::Only(&[
    (400, 8),
    (800, 7),
    (1200, 6),
    (1600, 5),
    (2000, 4),
    (2400, 3),
    (3200, 2),
    (4000, 1),
]);

const PAGE_UP: u8 = 0x4B;
const PAGE_DOWN: u8 = 0x4E;
/// Those of both sides.
const SENSEI: &[Slot] = &[
    SIX[0],
    SIX[1],
    SIX[2],
    SIX[3],
    SIX[4],
    typing(16, 0x51, PAGE_DOWN),
    typing(17, 0x51, PAGE_UP),
    SIX[5],
];
const SENSEI_RAW: &[Slot] = &[
    SIX[0],
    SIX[1],
    SIX[2],
    SIX[3],
    SIX[4],
    typing(17, 0x10, PAGE_UP),
    typing(16, 0x10, PAGE_DOWN),
    SIX[5],
];
const SEVEN: &[Slot] = &[SIX[0], SIX[1], SIX[2], SIX[3], SIX[4], slot(19, OFF), SIX[5]];
const RIVAL_500: &[Slot] = &[
    SIX[0],
    SIX[1],
    SIX[2],
    SIX[3],
    SIX[4],
    slot(19, 6),
    slot(20, 7),
    slot(22, OFF),
    SIX[5],
    slot(23, OFF),
    slot(24, OFF),
    slot(14, 0x33),
    slot(15, 0x34),
    slot(25, OFF),
    slot(21, 8),
];

const fn feature_buttons(slots: &'static [Slot]) -> Option<Buttons> {
    Some(Buttons {
        command: &[0x31, 0x00],
        field: 5,
        key: 0x51,
        media: 0x61,
        by_feature: true,
        slots,
    })
}

/// One light, of any colour, that is still or breathes.
const BODY_LIGHT: Option<Leds> = Some(Leds {
    kinds: STILL_OR_BREATHES,
    paint: Paint::Whole(&[0x05, 0x00]),
    strips: &[strip(0, AMBER)],
    rainbow: None,
    reactive: false,
    breath: Some(Breath {
        command: &[0x07],
        first: 0,
    }),
});

const STILL_OR_BREATHES: &[LightKind] = &[LightKind::Off, LightKind::Colours, LightKind::Breathing];
const GRADIENT_KINDS: &[LightKind] = &[
    LightKind::Off,
    LightKind::Colours,
    LightKind::Breathing,
    LightKind::Cycle,
];

const fn gradient(command: &'static [u8], header: Header, strips: &'static [Strip]) -> Option<Leds> {
    Some(Leds {
        kinds: GRADIENT_KINDS,
        paint: Paint::Gradient { command, header },
        strips,
        rainbow: None,
        reactive: false,
        breath: None,
    })
}

const LOGO_THEN_WHEEL: &[Strip] = &[strip(LOGO_LIGHT, RED), strip(WHEEL_LIGHT, RED)];

const fn sensei(name: &'static str, products: &'static [(u16, Link)], dpi: Dpi, slots: &'static [Slot]) -> Model {
    Model {
        rate: rate(&[0x54, 0x00], RATES_FROM_1),
        lights: gradient(&[0x5B, 0x00], Header::Short, LOGO_THEN_WHEEL),
        ..older(name, products, dpi, buttons(&[0x31, 0x00], slots))
    }
}

pub const MODELS: &[Model] = &[
    Model {
        name: "Rival 3",
        products: &[(0x1824, Link::Wired), (0x184C, Link::Wired)],
        dpi: dpi(&[0x0B, 0x00], 1, Sensor::TrueMoveCore, LOW_STEPS),
        rate: rate(&[0x04, 0x00], RATES_FROM_1),
        buttons: Some(Buttons {
            command: &[0x07, 0x00],
            field: 2,
            key: 0x33,
            media: 0x34,
            by_feature: false,
            slots: EIGHT,
        }),
        lights: Some(Leds {
            kinds: NO_CLICKS,
            paint: Paint::OneByOne {
                command: &[0x05, 0x00],
                first: 1,
                // Its brightness, in percent.
                suffix: &[0x64],
            },
            strips: &[plain(0, RED), plain(1, LIME), plain(2, BLUE), strip(LOGO_LIGHT, PURPLE)],
            rainbow: Some(Rainbow::Effect {
                command: &[0x06, 0x00],
                rainbow: 0,
                steady: 4,
            }),
            reactive: false,
            breath: None,
        }),
        brightness: Brightness::None,
        sleep: Sleep::None,
        plain_effect: None,
        battery: Battery::None,
    },
    wired(
        "Rival 3 Gen 2",
        &[(0x1870, Link::Wired)],
        Dpi {
            layout: DpiLayout::Pairs,
            ..dpi(&[0x34], 0, Sensor::TrueMoveCore, LOW_STEPS)
        },
        EIGHT,
    ),
    rival_3_wireless(
        "Rival 3 Wireless",
        &[(0x1830, Link::Plain)],
        Dpi {
            layout: DpiLayout::Words,
            ..dpi(&[0x20], 1, Sensor::TrueMoveAir, FIVE_STEPS)
        },
    ),
    rival_3_wireless(
        "Rival 3 Wireless Gen 2",
        &[(0x1872, Link::Plain)],
        Dpi {
            layout: DpiLayout::Columns,
            ..dpi(&[0x2C], 1, Sensor::TrueMoveAir, LOW_STEPS)
        },
    ),
    Model {
        lights: Some(Leds {
            kinds: ALL_KINDS,
            paint: Paint::Together {
                command: 0x21,
                mask_bytes: 2,
            },
            strips: TEN,
            rainbow: Some(Rainbow::Command(&[0x22, 0xFF, 0x03])),
            reactive: true,
            breath: None,
        }),
        brightness: Brightness::Levels,
        ..wired(
            "Rival 5",
            &[(0x183C, Link::Wired), (0x183E, Link::Wired)],
            dpi(&[0x2D], 0, Sensor::TrueMoveAir, FIVE_STEPS),
            RIVAL_5,
        )
    },
    wired(
        "Aerox 3",
        &[(0x1836, Link::Wired)],
        dpi(&[0x2D], 1, Sensor::TrueMoveCore, LOW_STEPS),
        EIGHT,
    ),
    wireless(
        "Aerox 3 Wireless",
        &[
            (0x183A, Link::Cable),
            (0x1838, Link::Receiver),
            (0x187A, Link::Cable),
            (0x1878, Link::Receiver),
        ],
        buttons(&[0x2A], EIGHT),
    ),
    Model {
        dpi: Dpi {
            layout: DpiLayout::Full(1),
            ..dpi(&[0x2D], 0, Sensor::Raw(100, 26_000), FIVE_STEPS)
        },
        rate: Rate::Two {
            command: &[0x2B],
            radio: &[(125, 5), (250, 4), (500, 3), (1000, 2), (2000, 1), (4000, 0)],
            cable: &[(125, 5), (250, 4), (500, 3), (1000, 2)],
        },
        lights: Some(Leds {
            kinds: NO_CLICKS,
            paint: Paint::OneByOne {
                command: &[0x21, 0x01],
                first: 0,
                suffix: &[],
            },
            strips: THREE,
            rainbow: Some(Rainbow::Command(&[0x22, 0xFF])),
            reactive: false,
            breath: None,
        }),
        brightness: Brightness::None,
        sleep: Sleep::None,
        plain_effect: None,
        battery: Battery::StateAndPercent,
        ..wireless(
            "Aerox 3 Wireless Gen 2",
            &[(0x1892, Link::Cable), (0x1890, Link::Receiver)],
            buttons(&[0x2A], EIGHT),
        )
    },
    wired(
        "Aerox 5",
        &[(0x1850, Link::Wired)],
        dpi(&[0x2D], 0, Sensor::TrueMoveAir, FIVE_STEPS),
        AEROX_5,
    ),
    wireless(
        "Aerox 5 Wireless",
        &[
            (0x1854, Link::Cable),
            (0x1852, Link::Receiver),
            (0x185E, Link::Cable),
            (0x185C, Link::Receiver),
            (0x1862, Link::Cable),
            (0x1860, Link::Receiver),
        ],
        buttons(&[0x2A], AEROX_5),
    ),
    // Nothing public says how its buttons are told.
    wireless(
        "Aerox 9 Wireless",
        &[
            (0x185A, Link::Cable),
            (0x1858, Link::Receiver),
            (0x1876, Link::Cable),
            (0x1874, Link::Receiver),
        ],
        None,
    ),
    prime(
        "Prime",
        &[(0x182E, Link::Wired), (0x182A, Link::Wired), (0x1856, Link::Wired)],
    ),
    prime("Prime+", &[(0x182C, Link::Wired)]),
    Model {
        lights: Some(Leds {
            kinds: PLAIN_KINDS,
            paint: Paint::OneByOne {
                command: &[0x21],
                first: 0,
                suffix: &[],
            },
            strips: ONE,
            rainbow: None,
            reactive: false,
            breath: None,
        }),
        brightness: Brightness::None,
        ..wired(
            "Prime Mini",
            &[(0x184D, Link::Wired)],
            dpi(&[0x2D], 0, Sensor::Fifties, FIVE_STEPS),
            EIGHT,
        )
    },
    prime_wireless("Prime Wireless", &[(0x1842, Link::Cable), (0x1840, Link::Receiver)]),
    prime_wireless(
        "Prime Mini Wireless",
        &[(0x184A, Link::Cable), (0x1848, Link::Receiver)],
    ),
    // One of the four, that the station does not tell in a known way.
    Model {
        name: "Rival Pro / Sensei Pro",
        products: &[(0x1880, Link::Plain), (0x1882, Link::Plain)],
        dpi: Dpi {
            layout: DpiLayout::Full(2),
            ..dpi(&[0x34], 0, Sensor::Raw(50, 42_000), &[400, 800, 1600, 2400, 3200])
        },
        // The first of its five levels.
        rate: rate(
            &[0x2C, 0x00],
            &[(125, 6), (250, 5), (500, 4), (1000, 3), (2000, 2), (4000, 1), (8000, 0)],
        ),
        buttons: buttons(&[0x2A], EIGHT),
        lights: None,
        brightness: Brightness::None,
        sleep: Sleep::Milliseconds,
        plain_effect: None,
        battery: Battery::None,
    },
    Model {
        lights: BODY_LIGHT,
        ..older(
            "Rival 100",
            &[
                (0x1702, Link::Wired),
                (0x170A, Link::Wired),
                (0x170B, Link::Wired),
                (0x170C, Link::Wired),
                (0x1814, Link::Wired),
            ],
            apart(&[0x03], &[], RIVAL_100, &[1000, 2000]),
            None,
        )
    },
    older(
        "Rival 95",
        &[
            (0x1706, Link::Wired),
            (0x1707, Link::Wired),
            (0x1704, Link::Wired),
            (0x1708, Link::Wired),
        ],
        apart(&[0x03], &[], RIVAL_100, &[1000, 2000]),
        None,
    ),
    Model {
        lights: BODY_LIGHT,
        ..older(
            "Rival 110",
            &[(0x1729, Link::Wired), (0x1816, Link::Wired)],
            apart(&[0x03], &[], Sensor::OldCore, LOW_STEPS),
            None,
        )
    },
    Model {
        lights: BODY_LIGHT,
        ..older(
            "Rival 300S",
            &[(0x1810, Link::Wired)],
            apart(&[0x03], &[], Sensor::OldCore, LOW_STEPS),
            None,
        )
    },
    Model {
        lights: Some(Leds {
            kinds: STILL_OR_BREATHES,
            paint: Paint::OneByOne {
                command: &[0x08],
                first: 1,
                suffix: &[],
            },
            strips: &[strip(LOGO_LIGHT, AMBER), strip(WHEEL_LIGHT, AMBER)],
            rainbow: None,
            reactive: false,
            breath: Some(Breath {
                command: &[0x07],
                first: 1,
            }),
        }),
        ..older(
            "Rival 300",
            &[
                (0x1384, Link::Wired),
                (0x1392, Link::Wired),
                (0x1710, Link::Wired),
                (0x1712, Link::Wired),
                (0x171C, Link::Wired),
                (0x1394, Link::Wired),
                (0x171A, Link::Wired),
                (0x1716, Link::Wired),
                (0x1714, Link::Wired),
                (0x1718, Link::Wired),
            ],
            apart(
                &[0x03],
                &[],
                Sensor::Times {
                    most: 6500,
                    step: 50,
                    less: 0,
                },
                LOW_STEPS,
            ),
            buttons(&[0x31, 0x00], &SIX),
        )
    },
    sensei(
        "Rival 310",
        &[(0x1720, Link::Wired), (0x171E, Link::Wired), (0x1736, Link::Wired)],
        apart(&[0x53, 0x00], &[0x00, 0x42], hundreds(), LOW_STEPS),
        &SIX,
    ),
    sensei(
        "Sensei 310",
        &[(0x1722, Link::Wired)],
        apart(&[0x53, 0x00], &[0x00, 0x42], hundreds(), LOW_STEPS),
        SENSEI,
    ),
    sensei(
        "Sensei TEN",
        &[(0x1832, Link::Wired), (0x1834, Link::Wired)],
        Dpi {
            layout: DpiLayout::Flags,
            ..dpi(&[0x55, 0x00], 1, Sensor::Fifties, FIVE_STEPS)
        },
        SENSEI,
    ),
    Model {
        lights: gradient(&[0x05, 0x00], Header::Stages, LOGO_THEN_WHEEL),
        ..older(
            "Rival 500",
            &[(0x170E, Link::Wired)],
            apart(&[0x03, 0x00], &[0x00, 0x42], hundreds(), LOW_STEPS),
            feature_buttons(RIVAL_500),
        )
    },
    Model {
        lights: gradient(
            &[0x05, 0x00],
            Header::Long,
            &[
                strip(WHEEL_LIGHT, RED),
                strip(LOGO_LIGHT, RED),
                plain(0, RED),
                plain(1, RED),
                plain(2, RED),
                plain(3, RED),
                plain(4, RED),
                plain(5, RED),
            ],
        ),
        ..older(
            "Rival 600",
            &[(0x1724, Link::Wired), (0x172E, Link::Wired)],
            apart(&[0x03, 0x00], &[0x00, 0x42], hundreds(), LOW_STEPS),
            feature_buttons(SEVEN),
        )
    },
    // How its lights are told is not documented.
    Model {
        rate: rate(&[0x17], RATES_FROM_1),
        sleep: Sleep::Seconds(&[0x2B, 0x01, 0x01, 0x00, 0x00, 0x00]),
        battery: Battery::Percent,
        ..older(
            "Rival 650 Wireless",
            &[(0x172B, Link::Cable), (0x1726, Link::Plain)],
            apart(&[0x15], &[], hundreds(), LOW_STEPS),
            buttons(&[0x19], SEVEN),
        )
    },
    Model {
        lights: gradient(&[0x05, 0x00], Header::Stages, LOGO_THEN_WHEEL),
        ..older(
            "Rival 700 / 710",
            &[(0x1700, Link::Wired), (0x1730, Link::Wired)],
            apart(&[0x03, 0x00], &[0x00, 0x42], hundreds(), LOW_STEPS),
            None,
        )
    },
    Model {
        brightness: Brightness::Four(&[&[0x05, 0x01]]),
        plain_effect: Some(&[0x07, 0x01]),
        ..older(
            "Sensei RAW",
            &[
                (0x1369, Link::Wired),
                (0x1362, Link::Wired),
                (0x136D, Link::Wired),
                (0x136F, Link::Wired),
                (0x1380, Link::Wired),
                (0x1390, Link::Wired),
            ],
            apart(
                &[0x03],
                &[],
                Sensor::Times {
                    most: 5670,
                    step: 90,
                    less: 0,
                },
                &[1620, 3240],
            ),
            Some(Buttons {
                command: &[0x31, 0x00],
                field: 3,
                key: 0x10,
                media: 0x11,
                by_feature: false,
                slots: SENSEI_RAW,
            }),
        )
    },
    Model {
        // One for each speed.
        brightness: Brightness::Four(&[&[0x05, 0x01], &[0x05, 0x02]]),
        ..older(
            "Kana v2",
            &[(0x137A, Link::Wired)],
            apart(&[0x03], &[], KANA, LOW_STEPS),
            None,
        )
    },
    older(
        "Kinzu v2",
        &[(0x1366, Link::Wired), (0x1378, Link::Wired)],
        apart(&[0x03], &[], KINZU, LOW_STEPS),
        None,
    ),
];

pub fn model(product_id: u16) -> Option<(&'static Model, Link)> {
    MODELS.iter().find_map(|model| {
        let (_, link) = model.products.iter().find(|(id, _)| *id == product_id)?;
        Some((model, *link))
    })
}

const CORE_CODES: [u8; 84] = [
    0x04, 0x06, 0x08, 0x0B, 0x0D, 0x0F, 0x12, 0x14, 0x16, 0x19, 0x1B, 0x1D, 0x20, 0x22, 0x24, 0x27, 0x29, 0x2B, 0x2E,
    0x30, 0x32, 0x34, 0x37, 0x39, 0x3B, 0x3E, 0x40, 0x42, 0x45, 0x47, 0x49, 0x4C, 0x4E, 0x50, 0x53, 0x55, 0x57, 0x5A,
    0x5C, 0x5E, 0x61, 0x63, 0x65, 0x68, 0x6A, 0x6C, 0x6F, 0x71, 0x73, 0x76, 0x78, 0x7A, 0x7D, 0x7F, 0x81, 0x84, 0x86,
    0x88, 0x8B, 0x8D, 0x8F, 0x92, 0x94, 0x96, 0x99, 0x9B, 0x9D, 0xA0, 0xA2, 0xA4, 0xA7, 0xA9, 0xAB, 0xAD, 0xB0, 0xB2,
    0xB4, 0xB7, 0xB9, 0xBC, 0xBE, 0xC0, 0xC3, 0xC5,
];
/// What a TrueMove Air sensor never says: the other bytes are its DPI, in order.
const AIR_GAPS: [u8; 35] = [
    0x01, 0x08, 0x0F, 0x15, 0x1C, 0x22, 0x24, 0x2B, 0x31, 0x37, 0x3D, 0x43, 0x49, 0x4F, 0x55, 0x5B, 0x61, 0x67, 0x6D,
    0x73, 0x79, 0x7F, 0x85, 0x8B, 0x91, 0x97, 0x9D, 0xA3, 0xA9, 0xAF, 0xBE, 0xC1, 0xC8, 0xCE, 0xD4,
];

impl Sensor {
    /// `(least, most, step)`.
    pub fn range(self) -> (i32, i32, i32) {
        match self {
            Self::TrueMoveCore => (200, 8500, 100),
            Self::TrueMoveAir => (100, 18_000, 100),
            Self::Fifties => (50, 18_000, 50),
            Self::OldCore => (200, 7200, 100),
            Self::Times { most, step, .. } => (step, most, step),
            Self::Only(codes) => (codes[0].0, codes[codes.len() - 1].0, 1),
            Self::Raw(least, most) => (least, most, 50),
        }
    }

    /// The setting of a step.
    pub fn option(self, id: String, dpi: i32) -> DeviceOption {
        match self {
            Self::Only(codes) => DeviceOption::choice(id, codes.iter().map(|(dpi, _)| *dpi).collect::<Vec<_>>(), dpi),
            _ => DeviceOption::range(id, self.range(), dpi),
        }
    }

    pub fn code(self, dpi: i32) -> Option<u16> {
        let (least, most, step) = self.range();
        if !(least..=most).contains(&dpi) || dpi % step != 0 {
            return None;
        }
        let place = usize::try_from((dpi - least) / step).ok()?;
        match self {
            Self::TrueMoveCore | Self::OldCore => CORE_CODES.get(place).map(|&code| code.into()),
            Self::TrueMoveAir => (0..=0xFFu8)
                .filter(|code| !AIR_GAPS.contains(code))
                .nth(place)
                .map(u16::from),
            Self::Fifties => u16::try_from(dpi / 50).ok(),
            Self::Raw(..) => u16::try_from(dpi).ok(),
            Self::Times { step, less, .. } => u16::try_from(dpi / step - i32::from(less)).ok(),
            Self::Only(codes) => {
                let known = codes.iter().find(|(known, _)| *known == dpi);
                known.map(|(_, code)| (*code).into())
            }
        }
    }
}
