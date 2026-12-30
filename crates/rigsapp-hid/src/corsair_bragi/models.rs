//! What each model has: a device tells neither its name, nor its buttons, nor its lights.

use super::Dialect;
use super::keys::{Layout, Style};
use super::lights::{self, Leds};
use crate::logitech_hidpp20::DeviceType;

/// What a button of a mouse is, the same number on every model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
    Left = 1,
    Right,
    Middle,
    Back,
    Forward,
    /// The next DPI step.
    Dpi,
    DpiUp,
    DpiDown,
    /// A lower DPI while it is held.
    Sniper,
    Profile,
    ProfileUp,
    ProfileDown,
    Option,
    WheelLeft,
    WheelRight,
    RightBack,
    RightForward,
    Elgato,
    Side1,
    Side2,
    Side3,
    Side4,
    Side5,
    Side6,
    Side7,
    Side8,
    Side9,
    Side10,
    Side11,
    Side12,
    /// A bit no button has.
    Nothing,
}

use Role::{
    Back, Dpi, DpiDown, DpiUp, Elgato, Forward, Left, Middle, Nothing, Option as Extra, Profile, ProfileDown,
    ProfileUp, Right, RightBack, RightForward, Side1, Side2, Side3, Side4, Side5, Side6, Side7, Side8, Side9, Side10,
    Side11, Side12, Sniper, WheelLeft, WheelRight,
};

/// What a model has beyond what every one of its kind has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Battery,
    LiftOff,
    /// Lower still.
    LiftOffUltraLow,
    AngleSnapping,
    /// Clicks told sooner.
    QuickClicks,
    /// Surface, motion sync and ripple control.
    NewSensor,
    /// Each axis has its own DPI.
    TwoDpi,
    /// The last of two keys pressed wins.
    Tap,
    /// Analog keys.
    Depth,
    NoiseCancelling,
    /// The middle button is numbered before the right one.
    MiddleFirst,
    /// Clicks told sooner, in four speeds.
    ClickSpeeds,
    /// The lift-off height is told twice.
    LiftOffTwice,
}
use Feature::{
    AngleSnapping, Battery, ClickSpeeds, Depth, LiftOff, LiftOffTwice, LiftOffUltraLow, MiddleFirst, NewSensor,
    NoiseCancelling, QuickClicks, Tap, TwoDpi,
};

pub struct Model {
    pub name: &'static str,
    /// Its own numbers, by its cable or as its receiver names it.
    pub product_ids: &'static [u16],
    pub kind: DeviceType,
    pub dialect: Dialect,
    pub features: &'static [Feature],
    pub leds: Leds,
    pub parts: Parts,
}

pub enum Parts {
    Mouse {
        /// In the order of their bits.
        buttons: &'static [Role],
        dpi: (u16, u16),
        /// Hz.
        max_rate: u16,
    },
    Keyboard {
        layout: Layout,
        style: Style,
        max_rate: u16,
    },
    Headset,
    /// A pad or a stand: nothing but lights.
    Lights,
}

impl Model {
    pub fn has(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }

    pub fn is_keyboard(&self) -> bool {
        matches!(self.parts, Parts::Keyboard { .. })
    }
}

/// What is plugged in for devices without a cable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receiver {
    pub product_ids: &'static [u16],
    /// For its own requests, and for its devices'.
    pub dialects: (Dialect, Dialect),
    /// Its list of devices is the short one.
    pub short: bool,
}

pub const RECEIVERS: &[Receiver] = &[
    Receiver {
        product_ids: &[7132, 7039, 7078, 11008, 7013, 7041, 7014],
        dialects: (Dialect::Older, Dialect::Older),
        short: false,
    },
    Receiver {
        product_ids: &[11015],
        dialects: (Dialect::Older, Dialect::Older),
        short: true,
    },
    Receiver {
        product_ids: &[11035, 11074],
        dialects: (Dialect::NewerReceiver, Dialect::Newer),
        short: false,
    },
    Receiver {
        product_ids: &[
            2660, 2667, 2628, 2626, 2675, 2622, 2624, 2703, 2711, 10767, 10764, 10778, 10757, 10760, 10770, 10754,
            10755,
        ],
        dialects: (Dialect::Headset, Dialect::Headset),
        short: false,
    },
];

pub fn receiver(product_id: u16) -> Option<&'static Receiver> {
    RECEIVERS
        .iter()
        .find(|receiver| receiver.product_ids.contains(&product_id))
}

pub fn model(product_id: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.product_ids.contains(&product_id))
}

const fn mouse(
    name: &'static str,
    product_ids: &'static [u16],
    buttons: &'static [Role],
    dpi: (u16, u16),
    max_rate: u16,
    leds: Leds,
    features: &'static [Feature],
) -> Model {
    Model {
        name,
        product_ids,
        kind: DeviceType::Mouse,
        dialect: Dialect::Older,
        features,
        leds,
        parts: Parts::Mouse { buttons, dpi, max_rate },
    }
}

/// Of before Bragi.
const fn early(mut model: Model) -> Model {
    model.dialect = match model.parts {
        Parts::Headset => Dialect::EarlyHeadset,
        _ => Dialect::Early,
    };
    model
}

const fn lit(name: &'static str, product_ids: &'static [u16], leds: Leds) -> Model {
    Model {
        name,
        product_ids,
        kind: DeviceType::Other(0xFF),
        dialect: Dialect::Older,
        features: &[],
        leds,
        parts: Parts::Lights,
    }
}

const fn newer(mut model: Model) -> Model {
    model.dialect = Dialect::Newer;
    model
}

const fn vanguard(mut model: Model) -> Model {
    model.dialect = Dialect::NewerKeyboard;
    model
}

const fn keyboard(
    name: &'static str,
    product_ids: &'static [u16],
    layout: Layout,
    style: Style,
    max_rate: u16,
    leds: Leds,
    features: &'static [Feature],
) -> Model {
    Model {
        name,
        product_ids,
        kind: DeviceType::Keyboard,
        dialect: Dialect::Older,
        features,
        leds,
        parts: Parts::Keyboard {
            layout,
            style,
            max_rate,
        },
    }
}

const fn headset(name: &'static str, product_ids: &'static [u16], leds: Leds, features: &'static [Feature]) -> Model {
    Model {
        name,
        product_ids,
        kind: DeviceType::Headset,
        dialect: Dialect::Headset,
        features,
        leds,
        parts: Parts::Headset,
    }
}

const FIVE: &[Role] = &[Left, Right, Middle, Forward, Back];
const SIX: &[Role] = &[Left, Right, Middle, Forward, Back, Dpi];
const SIX_BACK_FIRST: &[Role] = &[Left, Right, Middle, Back, Forward, Dpi];
const HARPOON: &[Role] = &[Left, Right, Middle, Dpi, Back, Forward];
const M65: &[Role] = &[Left, Right, Middle, Back, Forward, DpiUp, DpiDown, Sniper];
const DARK_CORE: &[Role] = &[Left, Right, Middle, Forward, Back, DpiUp, DpiDown, Profile];
#[rustfmt::skip]
const IRONCLAW: &[Role] = &[Left, Right, Middle, Forward, Back, DpiUp, DpiDown, ProfileUp, ProfileDown, Extra];
#[rustfmt::skip]
const SCIMITAR: &[Role] = &[
    Left, Right, Middle, Dpi, Profile, Side1, Side2, Side3, Side4, Side5, Side6, Side7, Side8, Side9, Side10, Side11, Side12,
];

// Those of before Bragi: the bits they are told with.
const GLAIVE: &[Role] = &[Left, Right, Middle, Back, Forward, Dpi];
const GLAIVE_PRO: &[Role] = &[Left, Right, Middle, Back, Forward, DpiUp, DpiDown];
#[rustfmt::skip]
const EARLY_IRONCLAW: &[Role] = &[Left, Right, Middle, Back, Forward, Dpi, Nothing, Nothing, Profile];
#[rustfmt::skip]
const NIGHTSWORD: &[Role] = &[
    Left, Right, Middle, Back, Forward, DpiUp, DpiDown, Sniper, ProfileUp, ProfileDown,
];
#[rustfmt::skip]
const EARLY_SCIMITAR: &[Role] = &[
    Left, Right, Middle, Nothing, Nothing, Profile, Dpi, Nothing,
    Side1, Side2, Side3, Side4, Side5, Side6, Side7, Side8, Side9, Side10, Side11, Side12,
];
const SCIMITAR_FEATURES: &[Feature] = &[LiftOff, AngleSnapping];

const M75_FEATURES: &[Feature] = &[LiftOff, AngleSnapping, QuickClicks, TwoDpi];
const M75_RADIO: &[Feature] = &[Battery, LiftOff, AngleSnapping, QuickClicks, TwoDpi];

#[rustfmt::skip]
pub const MODELS: &[Model] = &[
    mouse("M75", &[7152], &[Left, Right, Middle, Back, Forward, RightBack, RightForward, Dpi], (100, 26000), 8000,
        lights::LOGO_AND_BOTTOM, M75_FEATURES),
    mouse("M75 WIRELESS", &[7153, 11016], &[Left, Right, Middle, Forward, Back, RightForward, RightBack, Dpi],
        (100, 26000), 8000, lights::LOGO_AND_BOTTOM, M75_RADIO),
    mouse("M75 AIR", &[7154], FIVE, (100, 26000), 1000, lights::DPI_ONLY, M75_RADIO),
    mouse("M65 RGB ULTRA", &[7070], M65, (100, 26000), 8000, lights::LOGO_WHEEL_DPI,
        &[LiftOff, LiftOffUltraLow, AngleSnapping, QuickClicks, TwoDpi]),
    mouse("M65 RGB ULTRA WIRELESS", &[7093, 7126], M65, (100, 26000), 1000, lights::LOGO_AND_DPI,
        &[Battery, LiftOff, LiftOffUltraLow, AngleSnapping, QuickClicks, TwoDpi]),
    mouse("SCIMITAR ELITE", &[7139], SCIMITAR, (100, 18000), 1000, lights::SCIMITAR, &[AngleSnapping, QuickClicks, TwoDpi]),
    mouse("SCIMITAR ELITE WIRELESS", &[7131], SCIMITAR, (100, 26000), 1000, lights::SCIMITAR_RADIO,
        &[Battery, LiftOff, AngleSnapping, QuickClicks]),
    mouse("SCIMITAR ELITE WIRELESS SE", &[11042], SCIMITAR, (100, 33000), 1000, lights::SCIMITAR_RADIO,
        &[Battery, LiftOff, AngleSnapping, QuickClicks]),
    mouse("IRONCLAW RGB WIRELESS", &[6988], IRONCLAW, (200, 18000), 1000, lights::IRONCLAW, &[Battery, AngleSnapping]),
    mouse("IRONCLAW WIRELESS SE", &[11058], IRONCLAW, (100, 26000), 1000, lights::IRONCLAW,
        &[Battery, LiftOff, AngleSnapping]),
    mouse("DARK CORE RGB PRO", &[7040], DARK_CORE, (100, 18000), 1000, lights::DARK_CORE, &[Battery, AngleSnapping, TwoDpi]),
    mouse("DARK CORE RGB PRO SE", &[7038], DARK_CORE, (100, 18000), 1000, lights::DARK_CORE,
        &[Battery, AngleSnapping, TwoDpi]),
    newer(mouse("SABRE v3 PRO", &[11075], FIVE, (100, 42000), 8000, lights::DPI_ONLY,
        &[Battery, LiftOff, AngleSnapping, NewSensor])),
    newer(mouse("NIGHTSWORD v2", &[11036],
        &[Left, Right, Middle, WheelLeft, WheelRight, Forward, Back, Profile, DpiUp, DpiDown, Elgato],
        (100, 26000), 8000, lights::LOGO_WHEEL_BOTTOM, &[Battery, LiftOff, AngleSnapping, NewSensor])),
    mouse("SABRE RGB PRO", &[7033, 7034], SIX_BACK_FIRST, (100, 18000), 8000, lights::LOGO_WHEEL_DPI, &[AngleSnapping]),
    mouse("SABRE RGB PRO WIRELESS", &[7064], &[Left, Right, Middle, Forward, Back, Dpi, Profile], (100, 26000), 1000,
        lights::LOGO_AND_DPI, &[Battery, LiftOff, AngleSnapping]),
    mouse("KATAR PRO", &[7059], SIX, (200, 12400), 1000, lights::WHEEL_ONLY, &[AngleSnapping]),
    mouse("KATAR PRO XT", &[7084], SIX_BACK_FIRST, (100, 18000), 1000, lights::WHEEL_ONLY, &[AngleSnapping]),
    mouse("KATAR PRO WIRELESS", &[7060], SIX, (200, 10000), 2000, lights::DPI_ONLY, &[Battery, AngleSnapping]),
    mouse("HARPOON RGB WIRELESS", &[7006], HARPOON, (200, 10000), 1000, lights::HARPOON, &[Battery, AngleSnapping]),
    mouse("HARPOON v2 WIRELESS", &[11054], HARPOON, (100, 26000), 1000, lights::LOGO_AND_DPI,
        &[Battery, LiftOff, AngleSnapping]),
    mouse("M55 RGB PRO", &[7024], &[Left, Right, Middle, Back, Forward, RightBack, RightForward, Dpi], (200, 12400), 1000,
        lights::DPI_AND_LOGO, &[AngleSnapping]),
    mouse("M55", &[11011], SIX, (100, 16000), 1000, lights::DPI_ONLY, &[AngleSnapping]),
    mouse("M55 WIRELESS", &[7163], SIX, (100, 16000), 1000, lights::DPI_ONLY, &[Battery, AngleSnapping]),
    mouse("NIGHTSABRE WIRELESS", &[7096],
        &[Left, Right, Middle, WheelLeft, WheelRight, Forward, Back, DpiUp, DpiDown, ProfileUp, ProfileDown],
        (100, 26000), 1000, lights::NONE, &[Battery, LiftOff, AngleSnapping]),
    early(mouse("GLAIVE RGB", &[0x1B34], GLAIVE, (100, 16000), 1000, lights::GLAIVE,
        &[LiftOff, AngleSnapping, QuickClicks, ClickSpeeds])),
    early(mouse("GLAIVE RGB PRO", &[0x1B74], GLAIVE_PRO, (100, 18000), 1000, lights::GLAIVE, &[AngleSnapping])),
    early(mouse("HARPOON RGB PRO", &[0x1B75], GLAIVE, (200, 12000), 1000, lights::HARPOON_PRO, &[MiddleFirst])),
    early(mouse("IRONCLAW RGB", &[0x1B5D], EARLY_IRONCLAW, (200, 18000), 1000, lights::EARLY_IRONCLAW, &[AngleSnapping])),
    early(mouse("M65 PRO RGB", &[0x1B2E], M65, (100, 12000), 1000, lights::M65_PRO, &[LiftOff, LiftOffTwice, AngleSnapping])),
    early(mouse("M65 RGB ELITE", &[0x1B5A], M65, (100, 18000), 1000, lights::M65_ELITE, &[AngleSnapping, QuickClicks])),
    early(mouse("NIGHTSWORD RGB", &[0x1B5C], NIGHTSWORD, (100, 18000), 1000, lights::NIGHTSWORD, &[AngleSnapping])),
    early(mouse("SCIMITAR RGB", &[0x1B1E], EARLY_SCIMITAR, (100, 12000), 1000, lights::EARLY_SCIMITAR, SCIMITAR_FEATURES)),
    early(mouse("SCIMITAR PRO RGB", &[0x1B3E], EARLY_SCIMITAR, (100, 16000), 1000, lights::EARLY_SCIMITAR,
        SCIMITAR_FEATURES)),
    early(mouse("SCIMITAR RGB ELITE", &[0x1B8B], EARLY_SCIMITAR, (100, 18000), 1000, lights::EARLY_SCIMITAR,
        SCIMITAR_FEATURES)),
    // Only their lights are documented.
    early(mouse("M65 RGB", &[0x1B12], &[], (0, 0), 1000, lights::EARLY_PLAIN, &[])),
    early(mouse("HARPOON RGB", &[0x1B3C], &[], (0, 0), 1000, lights::HARPOON_PRO, &[])),
    early(mouse("SABRE RGB", &[0x1B2F, 0x1B32], &[], (0, 0), 1000, lights::EARLY_SABRE, &[])),
    early(lit("MM800 RGB POLARIS", &[0x1B3B], lights::MM800)),
    early(lit("ST100 RGB", &[0x0A34], lights::ST100)),
    lit("MM700 RGB", &[7067, 7113], lights::MM700),

    keyboard("K70 CORE", &[7165, 7167, 11018], Layout::K70_CORE, Style::told(2, 125, &[]), 1000, lights::K70_CORE, &[]),
    keyboard("K70 CORE TKL", &[11009], Layout::CORE_TKL, Style::told(2, 125, &[]), 1000, lights::CORE_TKL, &[]),
    keyboard("K70 CORE TKL WIRELESS", &[11010], Layout::CORE_TKL,
        Style::told(2, 123, &[(40, 40), (58, 65), (69, 69), (76, 76), (108, 108)]), 1000, lights::CORE_TKL_RADIO, &[Battery]),
    keyboard("K70 PRO TKL", &[11028], Layout::K70_PRO_TKL, Style::told(2, 125, &[]), 8000, lights::K70_PRO_TKL, &[Tap, Depth]),
    keyboard("K70 PRO", &[7108, 7110, 7091, 7124], Layout::K70_PRO, Style::told(2, 129, &[]), 8000, lights::K70_PRO, &[]),
    keyboard("K70 MAX", &[7104], Layout::K70_PRO, Style::plain(2, 129), 8000, lights::K70_PRO, &[Tap, Depth]),
    keyboard("K70 RGB TKL", &[7097, 7027], Layout::K70_RGB_TKL, Style::plain(1, 129), 8000, lights::K70_RGB_TKL, &[]),
    keyboard("K70 PRO MINI WIRELESS", &[7094, 7123], Layout::K70_PRO_MINI, Style::plain(2, 129), 8000, lights::K70_PRO_MINI,
        &[Battery]),
    keyboard("K55 CORE", &[7166, 11013], Layout::K55_CORE, Style::plain(2, 125), 1000, lights::K55_CORE, &[]),
    keyboard("K55 CORE TKL", &[11040], Layout::K55_CORE_TKL, Style::plain(2, 125), 1000, lights::K55_CORE_TKL, &[]),
    keyboard("K55 RGB PRO", &[7076], Layout::K55_PRO, Style::plain(1, 137), 1000, lights::K55_PRO, &[]),
    keyboard("K55 RGB PRO XT", &[7073], Layout::K55_PRO, Style::plain(1, 137), 1000, lights::PLANAR, &[]),
    keyboard("K57 RGB WIRELESS", &[7022], Layout::K55_PRO, Style::plain(1, 137), 1000, lights::PLANAR,
        &[Battery]),
    keyboard("K60 RGB PRO", &[7072, 7085, 7053], Layout::K60, Style::plain(1, 123), 1000, lights::PLANAR, &[]),
    keyboard("K65 PRO MINI", &[7127], Layout::K65_PRO_MINI, Style::mini(130), 8000, lights::K65_PRO_MINI, &[]),
    keyboard("K65 RGB MINI", &[7119, 7087, 7107], Layout::K70_PRO_MINI, Style::mini(130), 8000, lights::K65_RGB_MINI, &[]),
    keyboard("K65 PLUS WIRELESS", &[11024, 11025, 11043], Layout::K65_PLUS,
        Style::told(1, 123, &[(18, 19), (47, 48), (55, 56), (58, 61), (64, 69)]), 1000, lights::K65_PLUS, &[Battery]),
    keyboard("K100 RGB", &[7036, 7109, 7037], Layout::K100, Style::plain(2, 137), 8000, lights::K100, &[]),
    keyboard("K100 AIR WIRELESS", &[7083], Layout::K100_AIR, Style::plain(2, 135), 8000, lights::K100_AIR, &[Battery]),
    vanguard(keyboard("VANGUARD 96", &[11021], Layout::VANGUARD_96, Style::told(2, 137, VANGUARD_FN), 8000,
        lights::VANGUARD_96, &[Tap])),
    vanguard(keyboard("VANGUARD PRO 96", &[11022], Layout::VANGUARD_96, Style::told(2, 137, &[]), 8000,
        lights::VANGUARD_96, &[Tap, Depth])),
    vanguard(keyboard("VANGUARD 96 WIRELESS", &[11023], Layout::VANGUARD_96, Style::told(2, 139, VANGUARD_FN), 8000,
        lights::VANGUARD_96, &[Battery, Tap])),
    newer(keyboard("VANGUARD AIR 99 WIRELESS", &[11041], Layout::VANGUARD_99,
        Style::told(2, 141, &[(12, 12), (18, 19), (56, 56), (58, 69), (89, 89), (91, 91), (95, 95), (97, 98)]), 8000,
        lights::VANGUARD_99, &[Battery, Tap])),

    headset("VOID WIRELESS v2", &[10761], lights::VOID_V2, &[Battery, NoiseCancelling]),
    headset("VOID MAX WIRELESS v2", &[10759, 10768], lights::VOID_V2, &[Battery, NoiseCancelling]),
    headset("HS80 MAX WIRELESS", &[2710, 10766, 10763], lights::HS80_MAX, &[Battery]),
    headset("HS80 MAX WIRELESS v2", &[10779], lights::HS80_MAX, &[Battery]),
    headset("HS80 RGB WIRELESS", &[2665, 2673], lights::VIRTUOSO, &[Battery]),
    headset("HS55 WIRELESS", &[2702], lights::NONE, &[Battery]),
    headset("VIRTUOSO RGB WIRELESS", &[2627, 2625], lights::VIRTUOSO, &[Battery]),
    headset("VIRTUOSO RGB WIRELESS SE", &[2621, 2623], lights::VIRTUOSO, &[Battery]),
    headset("VIRTUOSO RGB WIRELESS XT", &[2658], lights::VIRTUOSO, &[Battery]),
    early(headset("VOID ELITE WIRELESS", &[2641, 2645], lights::VOID_ELITE, &[Battery])),
    early(headset("HS80 RGB USB", &[2696], lights::HS80_USB, &[])),
    headset("VIRTUOSO MAX WIRELESS", &[10752, 10753], lights::VIRTUOSO_MAX, &[Battery, NoiseCancelling]),
];

const VANGUARD_FN: &[(u8, u8)] = &[(19, 19), (60, 68), (89, 89), (91, 91), (95, 95), (97, 98)];
