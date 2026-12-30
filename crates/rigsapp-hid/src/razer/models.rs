//! The Razer devices Rigsapp knows, by product id, with what they cannot be asked.

use super::keys::{self, Layout};
use crate::logitech_hidpp20::{DeviceType, LightKind};

/// How a mouse or a keyboard is told its report rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rates {
    /// 125, 500 and 1000 Hz.
    Legacy,
    /// Up to this many Hz.
    Extended(u16),
}

/// The lights of a model.
#[derive(Debug, PartialEq, Eq)]
pub struct Leds {
    /// The zones the effects are told to, by Razer's number; empty: it has no light.
    pub zones: &'static [u8],
    pub effects: &'static [LightKind],
    pub one_by_one: OneByOne,
}

/// The lights that take a colour each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OneByOne {
    No,
    /// In one row: their numbers, from [`keys`].
    Row(&'static [u8]),
    Keyboard(Matrix),
}

/// Where the lights of a keyboard are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Matrix {
    pub rows: u8,
    pub columns: u8,
    /// How far right of a plain keyboard's the keys are (a column of macro keys before them).
    pub shift: u8,
    /// What is not a key of a plain keyboard: `(number, row, first column, how many)`.
    pub others: &'static [(u8, u8, u8, u8)],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub product_id: u16,
    /// Without the maker's.
    pub name: &'static str,
    pub kind: DeviceType,
    pub transaction: u8,
    /// It talks through a receiver.
    pub is_receiver: bool,
    pub has_battery: bool,
    /// 0: no DPI.
    pub max_dpi: u16,
    /// Its DPI is only one of its steps.
    pub dpi_by_steps: bool,
    pub rates: Rates,
    /// How high it can be lifted can be set.
    pub lift_off: bool,
    /// The two heights can also be set apart.
    pub lift_heights: bool,
    /// The buttons, by Razer's number.
    pub buttons: &'static [u8],
    pub leds: &'static Leds,
    pub layout: Option<Layout>,
    /// How far its analog keys go, in tenths of a millimetre; 0: they are not analog.
    pub travel: u8,
}

const SIMPLE: &[u8] = &[1, 2, 3, 5, 4, 0x60];
const BASILISK: &[u8] = &[1, 2, 3, 0x34, 0x35, 5, 4, 0x0F, 0x6A, 0x60, 0x0E];
const BASILISK_X: &[u8] = &[1, 2, 3, 5, 4, 0x0F, 0x6A, 0x60];
const BASILISK_V4: &[u8] = &[1, 2, 3, 0x34, 0x35, 5, 4, 0x80, 0x39, 0x6A, 0x60, 0x0E];
const NAGA: &[u8] = &[
    1, 2, 3, 0x34, 0x35, 0x0B, 0x0C, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B,
];

const EVERY_ZONE: u8 = 0;
const WHEEL_ZONE: u8 = 1;
const LOGO_ZONE: u8 = 4;
const KEYS_ZONE: u8 = 5;

const WHEEL: u8 = keys::WHEEL_LIGHT;
const LOGO: u8 = keys::LOGO_LIGHT;

use LightKind::{Breathing, Colours, Cycle, Off, Reactive, Starlight, Wave};

const MOUSE_EFFECTS: &[LightKind] = &[Off, Colours, Breathing, Cycle, Wave, Reactive];
const KEYS_EFFECTS: &[LightKind] = &[Off, Colours, Breathing, Cycle, Wave, Reactive, Starlight];

const fn whole(zones: &'static [u8], effects: &'static [LightKind]) -> Leds {
    Leds {
        zones,
        effects,
        one_by_one: OneByOne::No,
    }
}

const fn row(zones: &'static [u8], effects: &'static [LightKind], lights: &'static [u8]) -> Leds {
    Leds {
        zones,
        effects,
        one_by_one: OneByOne::Row(lights),
    }
}

const fn keyed(matrix: Matrix) -> Leds {
    Leds {
        zones: &[KEYS_ZONE],
        effects: KEYS_EFFECTS,
        one_by_one: OneByOne::Keyboard(matrix),
    }
}

static DARK: Leds = whole(&[], &[]);
static ESSENTIAL: Leds = whole(&[LOGO_ZONE, WHEEL_ZONE], &[Off, Colours, Breathing]);
static WHEEL_ONLY: Leds = whole(&[WHEEL_ZONE], MOUSE_EFFECTS);
static SIDE: Leds = whole(&[LOGO_ZONE], MOUSE_EFFECTS);
static LOGO_WHEEL_9: Leds = row(
    &[EVERY_ZONE],
    &[Off, Colours, Cycle, Wave],
    &[LOGO, WHEEL, 220, 221, 222, 223, 224, 225, 226, 227, 228],
);
static WHEEL_LOGO_11: Leds = row(
    &[EVERY_ZONE],
    &[Off, Colours, Cycle, Wave],
    &[WHEEL, LOGO, 220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230],
);
static LOGO_WHEEL_11: Leds = row(
    &[EVERY_ZONE],
    &[Off, Colours, Cycle, Wave],
    &[LOGO, WHEEL, 220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230],
);
static WHEEL_11: Leds = row(
    &[EVERY_ZONE],
    &[Off, Colours, Cycle, Wave],
    &[WHEEL, 220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230],
);
static WHEEL_LOGO_5: Leds = row(
    &[EVERY_ZONE],
    &[Off, Colours, Cycle, Wave],
    &[WHEEL, LOGO, 220, 221, 222, 223, 224],
);
static ONE_ZONE: Leds = whole(&[KEYS_ZONE], &[Off, Colours, Breathing, Cycle]);
static ALL_KEYS: Leds = whole(&[KEYS_ZONE], KEYS_EFFECTS);
static TEN: Leds = row(
    &[KEYS_ZONE],
    KEYS_EFFECTS,
    &[220, 221, 222, 223, 224, 225, 226, 227, 228, 229],
);
static EIGHT: Leds = row(&[KEYS_ZONE], KEYS_EFFECTS, &[220, 221, 222, 223, 224, 225, 226, 227]);
static TARTARUS_PRO: Leds = row(
    &[EVERY_ZONE],
    KEYS_EFFECTS,
    &[
        220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230, 231, 232, 233, 234, 235, 236, 237, 238, WHEEL, 239,
    ],
);
static TARTARUS_V2: Leds = Leds {
    zones: &[EVERY_ZONE],
    effects: KEYS_EFFECTS,
    one_by_one: OneByOne::Keyboard(Matrix {
        rows: 4,
        columns: 6,
        shift: 0,
        others: &[
            (220, 0, 0, 1),
            (221, 0, 1, 1),
            (222, 0, 2, 1),
            (223, 0, 3, 1),
            (224, 0, 4, 1),
            (225, 1, 0, 1),
            (226, 1, 1, 1),
            (227, 1, 2, 1),
            (228, 1, 3, 1),
            (229, 1, 4, 1),
            (230, 2, 0, 1),
            (231, 2, 1, 1),
            (232, 2, 2, 1),
            (233, 2, 3, 1),
            (234, 2, 4, 1),
            (235, 3, 0, 1),
            (236, 3, 1, 1),
            (237, 3, 2, 1),
            (238, 3, 3, 1),
            (WHEEL, 3, 4, 1),
            (239, 3, 5, 1),
        ],
    }),
};

const MEDIA: [(u8, u8, u8, u8); 4] = [(158, 0, 19, 1), (155, 0, 20, 1), (157, 0, 21, 1), (156, 0, 22, 1)];
static BLACKWIDOW_V4: Leds = keyed(Matrix {
    rows: 8,
    columns: 23,
    shift: 1,
    others: &[
        MEDIA[0],
        MEDIA[1],
        MEDIA[2],
        MEDIA[3],
        (keys::MACRO_LIGHTS + 5, 0, 1, 1),
        (keys::MACRO_LIGHTS + 4, 1, 1, 1),
        (keys::MACRO_LIGHTS + 3, 2, 1, 1),
        (keys::MACRO_LIGHTS + 2, 3, 1, 1),
        (keys::MACRO_LIGHTS + 1, 4, 1, 1),
        (keys::MACRO_LIGHTS, 5, 1, 1),
        (keys::LEFT_BAR, 6, 0, 9),
        (keys::RIGHT_BAR, 6, 9, 9),
    ],
});
static BLACKWIDOW_V4_PRO: Leds = keyed(Matrix {
    rows: 8,
    columns: 23,
    shift: 1,
    others: &[
        MEDIA[0],
        MEDIA[1],
        MEDIA[2],
        MEDIA[3],
        (keys::DIAL_LIGHT, 0, 1, 1),
        (keys::MACRO_LIGHTS + 4, 1, 1, 1),
        (keys::MACRO_LIGHTS + 3, 2, 1, 1),
        (keys::MACRO_LIGHTS + 2, 3, 1, 1),
        (keys::MACRO_LIGHTS + 1, 4, 1, 1),
        (keys::MACRO_LIGHTS, 5, 1, 1),
        (keys::LEFT_BAR, 6, 0, 9),
        (keys::RIGHT_BAR, 6, 9, 9),
        (keys::WRIST_REST, 7, 0, 20),
    ],
});
static BLACKWIDOW_V4_X: Leds = keyed(Matrix {
    rows: 6,
    columns: 22,
    shift: 0,
    others: &[
        (keys::MACRO_LIGHTS + 5, 0, 0, 1),
        (keys::MACRO_LIGHTS + 4, 1, 0, 1),
        (keys::MACRO_LIGHTS + 3, 2, 0, 1),
        (keys::MACRO_LIGHTS + 2, 3, 0, 1),
        (keys::MACRO_LIGHTS + 1, 4, 0, 1),
        (keys::MACRO_LIGHTS, 5, 0, 1),
    ],
});
static HUNTSMAN: Leds = keyed(Matrix {
    rows: 6,
    columns: 22,
    shift: 0,
    others: &[(keys::DIAL_LIGHT, 0, 20, 1)],
});
static HUNTSMAN_TKL: Leds = keyed(Matrix {
    rows: 6,
    columns: 19,
    shift: 0,
    others: &[(155, 0, 16, 1), (keys::DIAL_LIGHT, 0, 18, 1)],
});

/// How a mouse reaches the PC.
#[derive(Clone, Copy)]
enum By {
    /// It has nothing but its cable.
    Cable,
    /// A wireless mouse on its cable.
    ItsCable,
    Receiver,
}

const fn mouse(
    product_id: u16,
    name: &'static str,
    by: By,
    max_dpi: u16,
    rates: Rates,
    buttons: &'static [u8],
    leds: &'static Leds,
) -> Model {
    Model {
        product_id,
        name,
        kind: DeviceType::Mouse,
        transaction: 0x1F,
        is_receiver: matches!(by, By::Receiver),
        has_battery: !matches!(by, By::Cable),
        max_dpi,
        dpi_by_steps: false,
        rates,
        lift_off: false,
        lift_heights: false,
        buttons,
        leds,
        layout: None,
        travel: 0,
    }
}

const fn keyboard(product_id: u16, name: &'static str, layout: Layout, leds: &'static Leds) -> Model {
    Model {
        kind: DeviceType::Keyboard,
        layout: Some(layout),
        ..mouse(product_id, name, By::Cable, 0, Rates::Legacy, &[], leds)
    }
}

const fn huntsman(
    product_id: u16,
    name: &'static str,
    layout: Layout,
    leds: &'static Leds,
    rates: Rates,
    travel: u8,
) -> Model {
    Model {
        rates,
        travel,
        ..keyboard(product_id, name, layout, leds)
    }
}

const fn keypad(product_id: u16, name: &'static str, leds: &'static Leds) -> Model {
    Model {
        layout: None,
        ..keyboard(product_id, name, Layout::Full, leds)
    }
}

const fn lifted(model: Model, heights: bool) -> Model {
    Model {
        lift_off: true,
        lift_heights: heights,
        ..model
    }
}

const fn by_steps(model: Model) -> Model {
    Model {
        dpi_by_steps: true,
        ..model
    }
}

const fn older(model: Model) -> Model {
    Model {
        transaction: 0x3F,
        ..model
    }
}

use By::{Cable, ItsCable, Receiver};
use Rates::{Extended, Legacy};

/// Every model, as sold in the shops of the study, and the bodies that share their insides.
pub static MODELS: &[Model] = &[
    older(mouse(
        0x006E,
        "DeathAdder Essential",
        Cable,
        6400,
        Legacy,
        SIMPLE,
        &ESSENTIAL,
    )),
    older(mouse(
        0x0071,
        "DeathAdder Essential",
        Cable,
        6400,
        Legacy,
        SIMPLE,
        &ESSENTIAL,
    )),
    older(mouse(
        0x0098,
        "DeathAdder Essential",
        Cable,
        6400,
        Legacy,
        SIMPLE,
        &ESSENTIAL,
    )),
    mouse(0x00B2, "DeathAdder V3", Cable, 30000, Extended(8000), SIMPLE, &DARK),
    mouse(0x00B6, "DeathAdder V3 Pro", ItsCable, 30000, Legacy, SIMPLE, &DARK),
    mouse(
        0x00B7,
        "DeathAdder V3 Pro",
        Receiver,
        30000,
        Extended(1000),
        SIMPLE,
        &DARK,
    ),
    mouse(0x00C2, "DeathAdder V3 Pro", ItsCable, 30000, Legacy, SIMPLE, &DARK),
    mouse(
        0x00C3,
        "DeathAdder V3 Pro",
        Receiver,
        30000,
        Extended(1000),
        SIMPLE,
        &DARK,
    ),
    mouse(
        0x00BE,
        "DeathAdder V4 Pro",
        ItsCable,
        45000,
        Extended(8000),
        SIMPLE,
        &DARK,
    ),
    mouse(
        0x00BF,
        "DeathAdder V4 Pro",
        Receiver,
        45000,
        Extended(8000),
        SIMPLE,
        &DARK,
    ),
    // The same, in carbon fiber.
    mouse(
        0x00EF,
        "DeathAdder V4 Pro",
        ItsCable,
        45000,
        Extended(8000),
        SIMPLE,
        &DARK,
    ),
    mouse(
        0x00F0,
        "DeathAdder V4 Pro",
        Receiver,
        45000,
        Extended(8000),
        SIMPLE,
        &DARK,
    ),
    lifted(
        mouse(0x00C0, "Viper V3 Pro", ItsCable, 35000, Extended(1000), SIMPLE, &DARK),
        true,
    ),
    lifted(
        mouse(0x00C1, "Viper V3 Pro", Receiver, 35000, Extended(8000), SIMPLE, &DARK),
        true,
    ),
    lifted(
        mouse(0x00A5, "Viper V2 Pro", ItsCable, 30000, Legacy, SIMPLE, &DARK),
        true,
    ),
    lifted(
        mouse(0x00A6, "Viper V2 Pro", Receiver, 30000, Extended(1000), SIMPLE, &DARK),
        true,
    ),
    lifted(
        mouse(
            0x00B8,
            "Viper V3 HyperSpeed",
            Receiver,
            30000,
            Extended(1000),
            SIMPLE,
            &DARK,
        ),
        false,
    ),
    by_steps(mouse(
        0x00E5,
        "Viper V4 Pro",
        ItsCable,
        50000,
        Extended(8000),
        SIMPLE,
        &DARK,
    )),
    by_steps(mouse(
        0x00E6,
        "Viper V4 Pro",
        Receiver,
        50000,
        Extended(8000),
        SIMPLE,
        &DARK,
    )),
    mouse(0x0094, "Orochi V2", Receiver, 18000, Legacy, SIMPLE, &DARK),
    mouse(0x0099, "Basilisk V3", Cable, 26000, Legacy, BASILISK, &LOGO_WHEEL_9),
    mouse(0x00CB, "Basilisk V3 35K", Cable, 35000, Legacy, BASILISK, &LOGO_WHEEL_9),
    mouse(
        0x00AA,
        "Basilisk V3 Pro",
        ItsCable,
        30000,
        Legacy,
        BASILISK,
        &WHEEL_LOGO_11,
    ),
    mouse(
        0x00AB,
        "Basilisk V3 Pro",
        Receiver,
        30000,
        Legacy,
        BASILISK,
        &WHEEL_LOGO_11,
    ),
    mouse(
        0x00CC,
        "Basilisk V3 Pro 35K",
        ItsCable,
        35000,
        Legacy,
        BASILISK,
        &LOGO_WHEEL_11,
    ),
    mouse(
        0x00CD,
        "Basilisk V3 Pro 35K",
        Receiver,
        35000,
        Legacy,
        BASILISK,
        &LOGO_WHEEL_11,
    ),
    // The same in "Phantom Green", whose logo is not lit.
    mouse(
        0x00D6,
        "Basilisk V3 Pro 35K",
        ItsCable,
        35000,
        Legacy,
        BASILISK,
        &WHEEL_11,
    ),
    mouse(
        0x00D7,
        "Basilisk V3 Pro 35K",
        Receiver,
        35000,
        Legacy,
        BASILISK,
        &WHEEL_11,
    ),
    mouse(
        0x00B9,
        "Basilisk V3 X HyperSpeed",
        Receiver,
        18000,
        Legacy,
        BASILISK_X,
        &WHEEL_ONLY,
    ),
    by_steps(lifted(
        mouse(
            0x00E2,
            "Basilisk V4 Pro",
            ItsCable,
            50000,
            Extended(8000),
            BASILISK_V4,
            &WHEEL_LOGO_5,
        ),
        true,
    )),
    by_steps(lifted(
        mouse(
            0x00E3,
            "Basilisk V4 Pro",
            Receiver,
            50000,
            Extended(8000),
            BASILISK_V4,
            &WHEEL_LOGO_5,
        ),
        true,
    )),
    mouse(0x00A7, "Naga V2 Pro", ItsCable, 30000, Legacy, NAGA, &SIDE),
    mouse(0x00A8, "Naga V2 Pro", Receiver, 30000, Legacy, NAGA, &SIDE),
    mouse(0x00B4, "Naga V2 HyperSpeed", Receiver, 30000, Legacy, NAGA, &DARK),
    mouse(0x00E7, "Naga V3 Pro", ItsCable, 50000, Extended(8000), NAGA, &SIDE),
    mouse(0x00E8, "Naga V3 Pro", Receiver, 50000, Extended(8000), NAGA, &SIDE),
    huntsman(0x02A6, "Huntsman V3 Pro", Layout::Full, &HUNTSMAN, Legacy, 40),
    huntsman(
        0x02CF,
        "Huntsman V3 Pro 8KHz",
        Layout::Full,
        &HUNTSMAN,
        Extended(8000),
        40,
    ),
    huntsman(
        0x02A7,
        "Huntsman V3 Pro TKL",
        Layout::Tenkeyless,
        &HUNTSMAN_TKL,
        Legacy,
        40,
    ),
    huntsman(
        0x02D0,
        "Huntsman V3 Pro TKL 8KHz",
        Layout::Tenkeyless,
        &HUNTSMAN_TKL,
        Extended(8000),
        40,
    ),
    huntsman(0x02B0, "Huntsman V3 Pro Mini", Layout::Mini, &ALL_KEYS, Legacy, 40),
    huntsman(
        0x02E5,
        "Huntsman V3 TKL 8KHz",
        Layout::Tenkeyless,
        &ALL_KEYS,
        Extended(8000),
        40,
    ),
    huntsman(
        0x02E6,
        "Huntsman V3 Pro Low-profile TKL 8KHz",
        Layout::Tenkeyless,
        &ALL_KEYS,
        Extended(8000),
        28,
    ),
    keyboard(0x0287, "BlackWidow V4", Layout::Full, &BLACKWIDOW_V4),
    keyboard(0x028D, "BlackWidow V4 Pro", Layout::Full, &BLACKWIDOW_V4_PRO),
    keyboard(0x0293, "BlackWidow V4 X", Layout::Full, &BLACKWIDOW_V4_X),
    keyboard(0x02A5, "BlackWidow V4 75%", Layout::Compact, &ALL_KEYS),
    keyboard(0x028F, "Ornata V3", Layout::Full, &TEN),
    keyboard(0x02A1, "Ornata V3", Layout::Full, &TEN),
    keyboard(0x02A3, "Ornata V3 TKL", Layout::Tenkeyless, &EIGHT),
    keyboard(0x0294, "Ornata V3 X", Layout::Full, &ONE_ZONE),
    keyboard(0x02A2, "Ornata V3 X", Layout::Full, &ONE_ZONE),
    keypad(0x022B, "Tartarus V2", &TARTARUS_V2),
    keypad(0x0244, "Tartarus Pro", &TARTARUS_PRO),
];

pub fn model(product_id: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.product_id == product_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_product_is_there_once_and_its_lights_fit() {
        for (at, model) in MODELS.iter().enumerate() {
            assert!(
                MODELS[..at].iter().all(|other| other.product_id != model.product_id),
                "{:04X} twice",
                model.product_id
            );
            if let OneByOne::Keyboard(matrix) = model.leds.one_by_one {
                for &(number, row, first, count) in matrix.others {
                    assert!(
                        row < matrix.rows && first + count <= matrix.columns,
                        "{}: light {number}",
                        model.name
                    );
                }
            }
        }
    }
}
