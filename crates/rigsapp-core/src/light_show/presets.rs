//! The effects ready to use, and what each kind of effect starts from.

use super::{Colour, Effect, Film, Motion, PERIODS, Stop};

/// An effect ready to use. Its name is the interface's business.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    motion: Motion,
    stops: &'static [(u8, u32)],
    period_ms: u32,
    angle: u16,
    size: u16,
    reverse: bool,
}

impl Preset {
    pub fn effect(&self) -> Effect {
        effect(
            self.motion,
            self.stops,
            self.period_ms,
            self.angle,
            self.size,
            self.reverse,
        )
    }
}

pub(super) fn effect(
    motion: Motion,
    stops: &[(u8, u32)],
    period_ms: u32,
    angle: u16,
    size: u16,
    reverse: bool,
) -> Effect {
    Effect {
        motion,
        stops: stops
            .iter()
            .map(|&(at, colour)| Stop {
                at,
                colour: Colour::from_number(colour),
            })
            .collect(),
        period_ms,
        angle,
        size,
        reverse,
        film: None,
    }
}

/// A clip that lasts `length_ms`, at its own speed.
pub fn clip(film: Film, length_ms: u32) -> Effect {
    Effect {
        film: Some(film),
        ..effect(
            Motion::Clip,
            &[(0, 0x000000)],
            length_ms.clamp(*PERIODS.start(), *PERIODS.end()),
            0,
            100,
            false,
        )
    }
}

/// Every hue once; the end meets the start.
pub(super) const RAINBOW: &[(u8, u32)] = &[
    (0, 0xFF0000),
    (17, 0xFFC800),
    (33, 0x00FF00),
    (50, 0x00FFFF),
    (67, 0x0000FF),
    (83, 0xFF00FF),
];

pub(super) const fn one(
    id: &'static str,
    motion: Motion,
    stops: &'static [(u8, u32)],
    period_ms: u32,
    angle: u16,
    size: u16,
) -> Preset {
    Preset {
        id,
        motion,
        stops,
        period_ms,
        angle,
        size,
        reverse: false,
    }
}

pub const PRESETS: &[Preset] = &[
    one("rainbow", Motion::Wave, RAINBOW, 6_000, 0, 100),
    one("tide", Motion::Wave, &[(0, 0x0A1C90), (50, 0x1AF2FF)], 3_500, 0, 70),
    one(
        "embers",
        Motion::Wave,
        &[(0, 0x4D0A03), (28, 0xFF8514), (52, 0x7A1A04), (78, 0xE06A10)],
        5_000,
        0,
        90,
    ),
    one("aurora", Motion::Wave, &[(0, 0x05F28C), (50, 0x7333FF)], 9_000, 0, 130),
    one(
        "rainbow-split",
        Motion::Wave,
        &[
            (0, 0x000000),
            (34, 0x000000),
            (36, 0xFF0000),
            (43, 0xFFC800),
            (50, 0x00FF00),
            (57, 0x00A0FF),
            (64, 0xB000FF),
            (66, 0x000000),
        ],
        5_000,
        0,
        130,
    ),
    one("prism", Motion::Circle, RAINBOW, 5_000, 0, 60),
    Preset {
        id: "drain",
        motion: Motion::Spiral,
        stops: RAINBOW,
        period_ms: 3_000,
        angle: 0,
        size: 120,
        reverse: true,
    },
    one(
        "disco",
        Motion::Stars,
        &[
            (0, 0x000000),
            (14, 0xFF0000),
            (29, 0xFFC800),
            (43, 0x00FF00),
            (57, 0x00FFFF),
            (71, 0x2040FF),
            (86, 0xFF00FF),
            (100, 0xFFFFFF),
        ],
        900,
        0,
        100,
    ),
    one(
        "highway",
        Motion::Wave,
        &[(0, 0x000000), (35, 0x000000), (50, 0x00FF6A), (65, 0x000000)],
        1_800,
        0,
        60,
    ),
    one("haze", Motion::Wave, &[(0, 0xFF00E0), (50, 0x4A0070)], 8_000, 0, 160),
    one(
        "radioactive",
        Motion::Circle,
        &[(0, 0x5AFF00), (50, 0x0C2600)],
        2_800,
        0,
        70,
    ),
    one("alarm", Motion::Breathing, &[(0, 0xFF1400)], 1_100, 0, 100),
    one(
        "ice",
        Motion::Wave,
        &[(0, 0xFFFFFF), (35, 0x40D0FF), (70, 0x0030FF)],
        7_000,
        45,
        150,
    ),
    one(
        "sun",
        Motion::Circle,
        &[(0, 0xFFF0A0), (30, 0xFFB000), (65, 0xFF3000)],
        6_000,
        0,
        120,
    ),
    one(
        "dusk",
        Motion::Gradient,
        &[(0, 0x7A00FF), (50, 0xFF0070), (100, 0xFF8A00)],
        4_000,
        0,
        100,
    ),
    one(
        "spectrum",
        Motion::Spectrum,
        &[(0, 0x00FF50), (50, 0xFFD000), (100, 0xFF1040)],
        4_000,
        270,
        100,
    ),
    one("mirror", Motion::Mirror, &[(0, 0x000000)], 4_000, 0, 100),
    one("orange", Motion::Gradient, &[(0, 0xFF4C02)], 4_000, 0, 100),
];

pub fn preset(id: &str) -> Option<Effect> {
    PRESETS.iter().find(|preset| preset.id == id).map(Preset::effect)
}

/// What `motion` starts from when the user chooses it; `stops`: the colours of what was there,
/// kept.
pub fn usual(motion: Motion, stops: Option<&[Stop]>) -> Effect {
    let (colours, period_ms, size): (&[(u8, u32)], _, _) = match motion {
        Motion::Gradient => (&[(0, 0x7A00FF), (100, 0x00D2FF)], 4_000, 100),
        Motion::Breathing => (&[(0, 0xB082F7)], 4_000, 100),
        Motion::Fade => (RAINBOW, 12_000, 100),
        Motion::Wave => (RAINBOW, 6_000, 100),
        Motion::Circle => (RAINBOW, 5_000, 60),
        Motion::Spiral => (RAINBOW, 4_000, 120),
        Motion::Spectrum => (&[(0, 0x00FF50), (50, 0xFFD000), (100, 0xFF1040)], 4_000, 100),
        Motion::Mirror | Motion::Clip => (&[(0, 0x000000)], 4_000, 100),
        Motion::Stars => (&[(0, 0x000000), (50, 0xFFFFFF), (100, 0x40A0FF)], 2_000, 30),
        Motion::Smoke => (&[(0, 0x000A28), (50, 0x7A00FF), (100, 0x00D2FF)], 6_000, 120),
        Motion::Fire => (
            &[(0, 0x0A0000), (45, 0xC81E00), (75, 0xFF8200), (100, 0xFFE070)],
            1_300,
            100,
        ),
        Motion::Rain => (&[(0, 0x000A1E), (50, 0x00B4FF), (100, 0xB4E6FF)], 1_800, 70),
        Motion::Storm => (&[(0, 0x00040F), (90, 0x1E3C78), (100, 0xE6F0FF)], 3_000, 120),
        Motion::Fireworks => (
            &[(0, 0x000000), (33, 0xFF2828), (66, 0xFFC814), (100, 0x3C8CFF)],
            2_100,
            100,
        ),
        Motion::Bulbs => (
            &[(0, 0xFF1414), (33, 0x14FF3C), (66, 0x1E50FF), (100, 0xFFB400)],
            2_400,
            100,
        ),
        Motion::Scanner => (&[(0, 0x0C0000), (100, 0xFF1E0A)], 2_600, 50),
    };
    let angle = match motion {
        Motion::Spectrum => 270,
        Motion::Rain => 90,
        _ => 0,
    };
    let mut effect = effect(motion, colours, period_ms, angle, size, false);
    if let Some(stops) = stops
        && !stops.is_empty()
        && motion.has_colours()
    {
        effect.stops = stops.to_vec();
    }
    effect
}
