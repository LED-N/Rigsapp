//! What each ROG and TUF mouse has, from G-Helper's and OpenMouse's tables.

/// The Harpe II's own receiver.
pub(super) const HARPE_II_RECEIVER: u16 = 0x1AD0;

/// How the lift-off distance is written.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum LiftOff {
    None,
    Usual,
    /// Without the calibration's part.
    Short,
}

pub(super) const LOGO: u8 = 0;
pub(super) const WHEEL: u8 = 1;
pub(super) const UNDER: u8 = 2;
/// All of them at once: only written.
pub(super) const EVERY_ZONE: u8 = 3;

pub(super) const STATIC: u8 = 0;
pub(super) const BREATHING: u8 = 1;
pub(super) const CYCLE: u8 = 2;
pub(super) const RAINBOW: u8 = 3;
const REACTIVE: u8 = 4;
pub(super) const COMET: u8 = 5;
pub(super) const BATTERY: u8 = 6;
pub(super) const DARK: u8 = 0xF0;

pub(super) struct Model {
    /// By cable, by its own receiver, and as the Omni receiver names it.
    pub products: &'static [u16],
    pub name: &'static str,
    pub stages: usize,
    /// Smallest, biggest, step.
    pub dpi: (i32, i32, i32),
    pub profiles: u8,
    /// The first report rate among [`RATES`], and the last without a faster receiver.
    pub rates: (usize, usize),
    /// X and Y are read apart; both are written at once.
    pub has_xy: bool,
    pub has_dpi_colours: bool,
    /// The mouse can use fewer steps than it has.
    pub counts_steps: bool,
    pub can_switch_step: bool,
    /// It counts the step in use from 0.
    pub from_zero: bool,
    pub has_debounce: bool,
    pub has_snapping: bool,
    pub lift_off: LiftOff,
    /// The most, and the step; 0: it cannot be turned.
    pub angle: (i32, i32),
    pub has_acceleration: bool,
    pub has_motion_sync: bool,
    pub has_zone_mode: bool,
    pub zones: &'static [u8],
    /// Besides steady, slowly on and off, and all the colours.
    pub modes: &'static [(u8, i32)],
    pub goes_dark: bool,
    pub most_bright: u8,
    /// One answer holds every zone.
    pub zones_together: bool,
    pub has_battery: bool,
    /// The battery is counted in quarters.
    pub in_quarters: bool,
    /// It says whether it lights up once full.
    pub has_charge_light: bool,
    /// Six more buttons on the side.
    pub has_side_buttons: bool,
}

pub(super) const RATES: [i32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];
/// The numbers of `light-effect`, after those of the other makers.
pub(super) const OWN_COLOURS: i32 = 300;
pub(super) const RAINBOW_EFFECT: i32 = 303;
const REACTIVE_EFFECT: i32 = 304;
const COMET_EFFECT: i32 = 305;
const BATTERY_EFFECT: i32 = 306;
/// Those that take a colour.
pub(super) const COLOURED: [i32; 2] = [REACTIVE_EFFECT, COMET_EFFECT];
const REACT: (u8, i32) = (REACTIVE, REACTIVE_EFFECT);
/// The first TUF mice number it otherwise.
const OLD_REACT: (u8, i32) = (3, REACTIVE_EFFECT);
const RAINBOWS: (u8, i32) = (RAINBOW, RAINBOW_EFFECT);
const COMETS: (u8, i32) = (COMET, COMET_EFFECT);
const BATTERIES: (u8, i32) = (BATTERY, BATTERY_EFFECT);

/// Four steps, five profiles, no light.
const PLAIN: Model = Model {
    products: &[],
    name: "",
    stages: 4,
    dpi: (100, 12_000, 50),
    profiles: 5,
    rates: (0, 3),
    has_xy: false,
    has_dpi_colours: false,
    counts_steps: false,
    can_switch_step: true,
    from_zero: false,
    has_debounce: false,
    has_snapping: true,
    lift_off: LiftOff::None,
    angle: (0, 1),
    has_acceleration: false,
    has_motion_sync: false,
    has_zone_mode: false,
    zones: &[],
    modes: &[],
    goes_dark: false,
    most_bright: 100,
    zones_together: false,
    has_battery: false,
    in_quarters: false,
    has_charge_light: false,
    has_side_buttons: false,
};
/// The wireless mice since the AimPoint sensor.
const AIMPOINT: Model = Model {
    dpi: (100, 36_000, 50),
    has_xy: true,
    has_dpi_colours: true,
    has_debounce: true,
    lift_off: LiftOff::Usual,
    angle: (20, 1),
    has_battery: true,
    ..PLAIN
};
const HARPE: Model = Model {
    products: &[0x1A92, 0x1A94],
    name: "ROG Harpe Ace Aim Lab Edition",
    dpi: (50, 36_000, 50),
    angle: (30, 1),
    has_acceleration: true,
    zones: &[WHEEL],
    modes: &[REACT, BATTERIES],
    goes_dark: true,
    ..AIMPOINT
};
const HARPE_MINI: Model = Model {
    products: &[0x1B63, 0x1B65],
    name: "ROG Harpe Ace Mini",
    dpi: (100, 42_000, 50),
    counts_steps: true,
    has_debounce: false,
    angle: (20, 5),
    has_acceleration: false,
    has_charge_light: true,
    ..HARPE
};
const HARPE_II: Model = Model {
    products: &[0x1C69],
    name: "ROG Harpe II Ace",
    rates: (0, 6),
    angle: (20, 1),
    has_motion_sync: true,
    has_charge_light: false,
    ..HARPE_MINI
};
const HARPE_II_WIRELESS: Model = Model {
    products: &[HARPE_II_RECEIVER],
    has_zone_mode: true,
    ..HARPE_II
};
const HARPE_II_EXTREME: Model = Model {
    products: &[],
    name: "ROG Harpe II Extreme Edition 20",
    dpi: (100, 65_000, 1),
    ..HARPE_II_WIRELESS
};
const KERIS_II: Model = Model {
    products: &[0x1B16, 0x1B18, 0x1B1A],
    name: "ROG Keris II Ace",
    counts_steps: false,
    has_charge_light: false,
    zones: &[LOGO],
    ..HARPE_MINI
};
const KERIS_II_ORIGIN: Model = Model {
    products: &[0x1C0C, 0x1C0E],
    name: "ROG Keris II Origin",
    counts_steps: true,
    zones: &[LOGO, WHEEL, UNDER],
    ..KERIS_II
};
const GLADIUS_AIMPOINT: Model = Model {
    products: &[0x1A70, 0x1A72],
    name: "ROG Gladius III Wireless AimPoint",
    zones: &[LOGO, WHEEL, UNDER],
    modes: &[RAINBOWS, REACT, COMETS, BATTERIES],
    ..AIMPOINT
};
const GLADIUS_III: Model = Model {
    products: &[0x197B, 0x1C8D],
    name: "ROG Gladius III",
    dpi: (100, 26_000, 50),
    has_debounce: true,
    lift_off: LiftOff::Usual,
    zones: &[LOGO, WHEEL, UNDER],
    modes: &[RAINBOWS, REACT, COMETS],
    ..PLAIN
};
/// Before 2021: brightness from 0 to 4, and three profiles.
const EARLIER: Model = Model {
    dpi: (100, 16_000, 100),
    profiles: 3,
    has_debounce: true,
    lift_off: LiftOff::Usual,
    zones: &[LOGO, WHEEL],
    modes: &[REACT],
    most_bright: 4,
    ..PLAIN
};
const GLADIUS_II: Model = Model {
    products: &[0x1845],
    name: "ROG Gladius II",
    stages: 2,
    dpi: (100, 12_000, 100),
    zones: &[LOGO, WHEEL, UNDER],
    modes: &[RAINBOWS, REACT, COMETS],
    zones_together: true,
    ..EARLIER
};
const KERIS: Model = Model {
    products: &[0x195C],
    name: "ROG Keris",
    can_switch_step: false,
    lift_off: LiftOff::Short,
    modes: &[REACT, BATTERIES],
    goes_dark: true,
    ..EARLIER
};
const KERIS_WIRELESS: Model = Model {
    products: &[0x195E, 0x1960],
    name: "ROG Keris Wireless",
    has_battery: true,
    in_quarters: true,
    ..KERIS
};
const CHAKRAM: Model = Model {
    products: &[0x18E3, 0x18E5],
    name: "ROG Chakram",
    can_switch_step: false,
    zones: &[LOGO, WHEEL, UNDER],
    modes: &[RAINBOWS, REACT, COMETS, BATTERIES],
    zones_together: true,
    has_battery: true,
    in_quarters: true,
    ..EARLIER
};
const IMPACT_II: Model = Model {
    products: &[0x18E1, 0x1956, 0x19D2],
    name: "ROG Strix Impact II",
    dpi: (100, 6200, 100),
    lift_off: LiftOff::None,
    zones: &[LOGO, WHEEL, UNDER],
    zones_together: true,
    ..EARLIER
};
const IMPACT: Model = Model {
    products: &[0x1847],
    name: "ROG Strix Impact",
    has_snapping: false,
    stages: 2,
    dpi: (100, 5000, 50),
    profiles: 1,
    zones: &[LOGO],
    ..IMPACT_II
};
const M3: Model = Model {
    products: &[0x1910],
    name: "TUF Gaming M3",
    dpi: (100, 7000, 100),
    profiles: 1,
    lift_off: LiftOff::None,
    zones: &[LOGO],
    modes: &[OLD_REACT],
    ..EARLIER
};
const M4_WIRELESS: Model = Model {
    products: &[0x19F4, 0x1A8D],
    name: "TUF Gaming M4 Wireless",
    dpi: (100, 12_000, 100),
    profiles: 3,
    has_debounce: true,
    has_battery: true,
    ..PLAIN
};
const MINI: Model = Model {
    products: &[0x1AF3, 0x1AF5],
    name: "TUF Gaming Mini",
    dpi: (100, 12_000, 50),
    has_xy: true,
    ..M4_WIRELESS
};

pub(super) static MODELS: &[Model] = &[
    HARPE,
    Model {
        products: &[0x1B67, 0x1B68, 0x1B69],
        name: "ROG Harpe Ace Extreme",
        dpi: (50, 42_000, 50),
        ..HARPE
    },
    HARPE_MINI,
    Model {
        products: &[0x1C8F],
        name: "ROG Harpe Mini Core",
        dpi: (100, 12_000, 50),
        has_xy: false,
        has_battery: false,
        has_charge_light: false,
        modes: &[RAINBOWS, REACT, COMETS],
        ..HARPE_MINI
    },
    HARPE_II,
    HARPE_II_WIRELESS,
    KERIS_II,
    KERIS_II_ORIGIN,
    Model {
        products: &[0x1D4C, 0x1D4E],
        name: "ROG Keris II Origin KJP",
        ..KERIS_II_ORIGIN
    },
    Model {
        products: &[0x1A66, 0x1A68, 0x1A6A],
        name: "ROG Keris Wireless AimPoint",
        zones: &[LOGO],
        modes: &[REACT, BATTERIES],
        ..AIMPOINT
    },
    GLADIUS_AIMPOINT,
    Model {
        products: &[0x1B0A, 0x1B0C],
        name: "ROG Gladius III Wireless AimPoint EVA-02",
        zones: &[LOGO],
        modes: &[REACT, COMETS, BATTERIES],
        ..GLADIUS_AIMPOINT
    },
    Model {
        products: &[0x197D, 0x197F],
        name: "ROG Gladius III Wireless",
        modes: &[RAINBOWS, REACT, COMETS, BATTERIES],
        has_battery: true,
        ..GLADIUS_III
    },
    GLADIUS_III,
    GLADIUS_II,
    Model {
        products: &[0x1877, 0x18B1],
        name: "ROG Gladius II Origin",
        profiles: 1,
        ..GLADIUS_II
    },
    Model {
        products: &[0x18CD],
        name: "ROG Gladius II Origin PNK LTD",
        zones: &[WHEEL, UNDER],
        ..GLADIUS_II
    },
    Model {
        products: &[0x18DD],
        name: "ROG Gladius II Core",
        zones: &[LOGO, WHEEL],
        ..IMPACT_II
    },
    Model {
        products: &[0x1977, 0x1979],
        name: "ROG Spatha X",
        dpi: (100, 19_000, 50),
        rates: (1, 3),
        has_dpi_colours: true,
        lift_off: LiftOff::Usual,
        zones: &[LOGO, WHEEL, UNDER],
        modes: &[RAINBOWS, REACT, COMETS, BATTERIES],
        has_battery: true,
        has_side_buttons: true,
        ..PLAIN
    },
    CHAKRAM,
    Model {
        products: &[0x1958],
        name: "ROG Chakram Core",
        has_debounce: false,
        lift_off: LiftOff::Short,
        zones: &[LOGO, WHEEL],
        modes: &[REACT],
        has_battery: false,
        in_quarters: false,
        ..CHAKRAM
    },
    Model {
        products: &[0x1A1A],
        name: "ROG Chakram X",
        rates: (1, 3),
        zones: &[LOGO, WHEEL, UNDER],
        modes: &[RAINBOWS, REACT, COMETS, BATTERIES],
        ..AIMPOINT
    },
    Model {
        products: &[0x1A18],
        name: "ROG Chakram X",
        rates: (1, 6),
        zones: &[LOGO, WHEEL, UNDER],
        modes: &[RAINBOWS, REACT, COMETS, BATTERIES],
        ..AIMPOINT
    },
    KERIS,
    KERIS_WIRELESS,
    Model {
        products: &[0x1A57, 0x1A59],
        name: "ROG Keris Wireless EVA Edition",
        ..KERIS_WIRELESS
    },
    Model {
        products: &[0x1906, 0x1908],
        name: "ROG Pugio II",
        ..CHAKRAM
    },
    Model {
        products: &[0x1846],
        name: "ROG Pugio",
        dpi: (50, 7200, 50),
        has_debounce: false,
        ..GLADIUS_II
    },
    IMPACT,
    Model {
        products: &[0x185B],
        name: "ROG Strix Evolve",
        stages: 2,
        dpi: (100, 7200, 100),
        profiles: 2,
        zones: &[LOGO],
        ..EARLIER
    },
    Model {
        products: &[0x18B4],
        name: "ROG Strix Carry",
        stages: 2,
        dpi: (50, 7200, 50),
        can_switch_step: false,
        lift_off: LiftOff::None,
        zones: &[],
        modes: &[],
        has_battery: true,
        ..EARLIER
    },
    IMPACT_II,
    Model {
        products: &[0x1947, 0x1949],
        name: "ROG Strix Impact II Wireless",
        zones_together: true,
        ..KERIS_WIRELESS
    },
    Model {
        products: &[0x1A88],
        name: "ROG Strix Impact III",
        profiles: 3,
        zones: &[LOGO, WHEEL],
        modes: &[REACT],
        goes_dark: true,
        ..PLAIN
    },
    Model {
        products: &[0x1AD7],
        name: "ROG Strix Impact III Wireless",
        dpi: (100, 36_000, 50),
        counts_steps: false,
        has_charge_light: false,
        ..HARPE_MINI
    },
    M3,
    Model {
        products: &[0x1A9B],
        name: "TUF Gaming M3 Gen II",
        dpi: (100, 8000, 50),
        has_dpi_colours: true,
        from_zero: true,
        most_bright: 100,
        ..M3
    },
    Model {
        products: &[0x1A03],
        name: "TUF Gaming M4 Air",
        dpi: (100, 16_000, 100),
        profiles: 3,
        lift_off: LiftOff::Usual,
        ..PLAIN
    },
    Model {
        products: &[0x1898],
        name: "TUF Gaming M5",
        stages: 2,
        dpi: (100, 6200, 100),
        profiles: 3,
        ..M3
    },
    M4_WIRELESS,
    MINI,
    Model {
        products: &[0x1C56, 0x1C57],
        name: "TUF Gaming Mini Hatsune Miku Edition",
        zones: &[LOGO],
        modes: &[RAINBOWS, REACT, COMETS, BATTERIES],
        ..MINI
    },
];

static EXTREME: Model = HARPE_II_EXTREME;

/// The mouse of this number, on its cable or as a receiver names it. The Harpe II's receiver says
/// which one it came with in its own name.
pub(super) fn model(product: u16, usb_name: Option<&str>) -> Option<&'static Model> {
    let is_extreme = usb_name.is_some_and(|name| name.to_uppercase().contains("EXTREME"));
    if product == HARPE_II_RECEIVER && is_extreme {
        return Some(&EXTREME);
    }
    MODELS.iter().find(|model| model.products.contains(&product))
}
