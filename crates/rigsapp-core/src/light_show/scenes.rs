//! Whole looks for a keyboard, ready to use: what moves behind, keys set apart, and what a
//! pressed key does. Their names are the interface's business, and are Rigsapp's own: no film,
//! no game, no brand.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::presets::{RAINBOW, one};
use super::senses::{Felt, feel};
use super::{Colour, Echo, Effect, Layer, MAX_STOPS, Moment, Motion, PERIODS, Point, Preset, Reaction, Show, Stage};

/// Keys set apart: ids of keys or of groups of the device base; those a keyboard does not have
/// are left out.
type Accent = (&'static [&'static str], Preset);

#[derive(Debug, Clone, Copy)]
pub struct Scene {
    pub id: &'static str,
    ground: Preset,
    accents: &'static [Accent],
    press: (Echo, u32, u32),
}

impl Scene {
    /// What moves behind: what a small picture of the scene shows.
    pub fn ground(&self) -> Effect {
        self.ground.effect()
    }

    /// The ground, then what the keys set apart do.
    fn effects(&self) -> impl Iterator<Item = Effect> {
        std::iter::once(self.ground()).chain(self.accents())
    }

    /// What the keys set apart do.
    pub fn accents(&self) -> impl Iterator<Item = Effect> {
        self.accents.iter().map(|(_, look)| look.effect())
    }

    /// Still, it is worth a look: a flash, drops or a beam need to move.
    pub fn is_a_picture(&self) -> bool {
        matches!(
            self.ground().motion,
            Motion::Gradient | Motion::Wave | Motion::Smoke | Motion::Fire | Motion::Bulbs
        )
    }

    pub fn reaction(&self) -> Reaction {
        let (echo, colour, lasts_ms) = self.press;
        Reaction {
            echo,
            colour: Colour::from_number(colour),
            lasts_ms,
        }
    }
}

/// By its name: there is only one of each.
impl PartialEq for Scene {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Scene {}

/// The most colours a scene has.
const COLOURS: usize = MAX_STOPS;

/// A scene as the user wants it: the one they chose, in their colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Written", into = "Written")]
pub struct Painted {
    scene: &'static Scene,
    /// Those of the ground, then those of the keys set apart; black after the last.
    colours: [Colour; COLOURS],
    /// What a pressed key does.
    pub press: Option<Reaction>,
}

/// [`Painted`], as it is kept and sent.
#[derive(Serialize, Deserialize)]
struct Written {
    id: String,
    colours: Vec<Colour>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    press: Option<Reaction>,
}

impl From<Painted> for Written {
    fn from(painted: Painted) -> Self {
        Self {
            id: painted.scene.id.to_owned(),
            colours: painted.colours().to_vec(),
            press: painted.press,
        }
    }
}

impl TryFrom<Written> for Painted {
    type Error = String;

    fn try_from(written: Written) -> Result<Self, String> {
        let known = scene(&written.id).ok_or_else(|| format!("no lighting scene is named \"{}\"", written.id))?;
        let mut painted = Self::new(known);
        if written.colours.len() != painted.colours().len() {
            return Err(format!("this scene has {} colours", painted.colours().len()));
        }
        painted.colours[..written.colours.len()].copy_from_slice(&written.colours);
        painted.press = written.press;
        painted.press.as_ref().map_or(Ok(()), Reaction::check)?;
        Ok(painted)
    }
}

impl Painted {
    pub fn new(scene: &'static Scene) -> Self {
        let mut colours = [Colour::BLACK; COLOURS];
        let own = scene.effects().flat_map(|effect| effect.stops);
        for (colour, stop) in colours.iter_mut().zip(own) {
            *colour = stop.colour;
        }
        Self {
            scene,
            colours,
            press: Some(scene.reaction()),
        }
    }

    pub fn scene(&self) -> &'static Scene {
        self.scene
    }

    pub fn colours(&self) -> &[Colour] {
        &self.colours[..self.scene.effects().map(|effect| effect.stops.len()).sum()]
    }

    /// `place`: in [`Painted::colours`]; there is nothing past the last.
    pub fn set_colour(&mut self, place: usize, colour: Colour) {
        if place < self.colours().len() {
            self.colours[place] = colour;
        }
    }

    /// The colour that stands out: what a device shows that has only one.
    pub fn main(&self) -> Colour {
        let vivid = |Colour(parts): &Colour| {
            let most = u16::from(parts.iter().copied().max().unwrap_or(0));
            2 * most - u16::from(parts.iter().copied().min().unwrap_or(0))
        };
        // The first of those that stand out as much.
        self.colours()
            .iter()
            .rev()
            .copied()
            .max_by_key(vivid)
            .unwrap_or_default()
    }

    /// The ground, then what the keys set apart do, one round of the ground in `period_ms`.
    fn effects(&self, period_ms: u32, dim: impl Fn(Colour) -> Colour) -> Vec<Effect> {
        let mut colours = self.colours.iter();
        let pace = f64::from(period_ms) / f64::from(self.scene.ground().period_ms);
        let mut effects: Vec<Effect> = self.scene.effects().collect();
        for effect in &mut effects {
            for (stop, colour) in effect.stops.iter_mut().zip(&mut colours) {
                stop.colour = dim(*colour);
            }
            effect.period_ms = ((f64::from(effect.period_ms) * pace) as u32).clamp(*PERIODS.start(), *PERIODS.end());
        }
        effects
    }

    /// On a keyboard with these keys, each with its group in the device base.
    pub fn show<'a>(
        &self,
        keys: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
        period_ms: u32,
        dim: impl Fn(Colour) -> Colour,
    ) -> Show {
        let mut layers: Vec<Layer> = (self.effects(period_ms, dim).into_iter())
            .map(|effect| Layer {
                keys: Vec::new(),
                effect,
            })
            .collect();
        for (key, group) in keys {
            let apart = self
                .scene
                .accents
                .iter()
                .position(|(names, _)| names.contains(&key) || group.is_some_and(|group| names.contains(&group)));
            layers[apart.map_or(0, |apart| apart + 1)].keys.push(key.to_owned());
        }
        layers.retain(|layer| !layer.keys.is_empty());
        Show {
            layers,
            // As bright as it goes: it has to be seen.
            reaction: self.press,
            idle: None,
        }
    }

    /// Its ground alone, for lights that are not keys, `width` by `height` in all.
    pub fn canvas(&self, period_ms: u32, dim: impl Fn(Colour) -> Colour, (width, height): (f32, f32)) -> Canvas {
        Canvas::new(self.effects(period_ms, dim).swap_remove(0), (width, height))
    }
}

/// See [`Painted::canvas`].
pub struct Canvas {
    effect: Effect,
    /// Asked once for all its lights.
    felt: OnceCell<Felt>,
    stage: Stage,
}

impl Canvas {
    pub fn new(effect: Effect, (width, height): (f32, f32)) -> Self {
        Self {
            effect,
            felt: OnceCell::new(),
            stage: Stage {
                show: Show::default(),
                points: Vec::new(),
                still: Vec::new(),
                layer: Vec::new(),
                role: Vec::new(),
                middle: Point {
                    x: width / 2.0,
                    y: height / 2.0,
                },
                width: width.max(1.0),
                height,
                clips: BTreeMap::new(),
            },
        }
    }

    /// The light numbered `light`, at `point`, `ms` after the lights began.
    pub fn at(&self, light: usize, point: Point, ms: u64) -> Colour {
        let felt = self.felt.get_or_init(|| feel(self.effect.motion, ms));
        let moment = Moment {
            time: Duration::from_millis(ms),
            sound: felt.sound,
            mirrored: felt.mirrored.as_ref().map(|colours| colours.as_slice()),
            ..Moment::default()
        };
        self.stage.effect_on(&self.effect, light, point, &moment)
    }

    pub fn moves(&self) -> bool {
        self.effect.moves()
    }

    /// See [`Effect::still_ms`].
    pub fn still_ms(&self) -> u64 {
        self.effect.still_ms()
    }
}

pub fn scene(id: &str) -> Option<&'static Scene> {
    SCENES.iter().chain(SIMPLE).find(|scene| scene.id == id)
}

const fn look(motion: Motion, stops: &'static [(u8, u32)], period_ms: u32, angle: u16, size: u16) -> Preset {
    one("", motion, stops, period_ms, angle, size)
}

const fn plain(stops: &'static [(u8, u32)]) -> Preset {
    look(Motion::Gradient, stops, 4_000, 0, 100)
}

const fn whole(id: &'static str, ground: Preset, press: (Echo, u32, u32)) -> Scene {
    Scene {
        id,
        ground,
        accents: &[],
        press,
    }
}

const WHITE: u32 = 0xFFFFFF;
/// The four keys that walk, by their place, and the arrows.
const MOVES: &[&str] = &["z", "q", "s", "d", "arrows"];

pub const SCENES: &[Scene] = &[
    whole(
        "red-night",
        look(
            Motion::Storm,
            &[(0, 0x3A0000), (45, 0x8C0004), (90, 0xD0000A), (100, 0xFF4030)],
            2_600,
            0,
            90,
        ),
        (Echo::Fade, WHITE, 900),
    ),
    whole(
        "rift",
        look(
            Motion::Storm,
            &[(0, 0x030014), (45, 0x0C0A4A), (90, 0x3A0A6E), (100, 0xFF0A14)],
            2_000,
            0,
            110,
        ),
        (Echo::Glow, WHITE, 800),
    ),
    whole(
        "code",
        look(
            Motion::Rain,
            &[(0, 0x000A02), (50, 0x00FF46), (100, 0x00B432)],
            1_700,
            90,
            75,
        ),
        (Echo::Fade, 0xD8FFE2, 700),
    ),
    whole(
        "embers",
        look(
            Motion::Fire,
            &[
                (0, 0x0A0000),
                (30, 0x8A0A00),
                (60, 0xFF4A00),
                (85, 0xFFA000),
                (100, 0xFFE070),
            ],
            1_300,
            0,
            100,
        ),
        (Echo::Glow, 0xFFF0B4, 700),
    ),
    whole(
        "neon",
        look(
            Motion::Wave,
            &[(0, 0xFF0080), (35, 0x7A00FF), (65, 0x00D8FF), (85, 0x5A00E0)],
            7_000,
            20,
            110,
        ),
        (Echo::Line, WHITE, 700),
    ),
    whole(
        "aurora",
        look(
            Motion::Smoke,
            &[
                (0, 0x001018),
                (35, 0x00784A),
                (60, 0x10FF8C),
                (80, 0x00A0B4),
                (100, 0x8A1EFF),
            ],
            6_000,
            0,
            150,
        ),
        (Echo::Ripple, 0xD8FFF0, 1_100),
    ),
    whole(
        "thunder",
        look(
            Motion::Storm,
            &[(0, 0x00040F), (50, 0x0A1E46), (90, 0x1E3C78), (100, 0xE6F0FF)],
            3_200,
            0,
            130,
        ),
        (Echo::Line, 0xA0D2FF, 600),
    ),
    whole(
        "galaxy",
        look(
            Motion::Smoke,
            &[
                (0, 0x02000C),
                (40, 0x1E0A64),
                (65, 0x6E14C8),
                (85, 0xFF46B4),
                (100, 0xFFE6FF),
            ],
            7_000,
            0,
            100,
        ),
        (Echo::Glow, 0xFFFFFF, 1_000),
    ),
    whole(
        "blossom",
        look(
            Motion::Rain,
            &[(0, 0x2E0A20), (40, 0xFF78B4), (70, 0xFFB4D2), (100, 0xFF4696)],
            4_200,
            115,
            80,
        ),
        (Echo::Glow, 0xFFF0F6, 900),
    ),
    whole(
        "deep-sea",
        look(
            Motion::Smoke,
            &[(0, 0x000A28), (45, 0x0032A0), (75, 0x008CD2), (100, 0x28FFE6)],
            5_000,
            0,
            130,
        ),
        (Echo::Ripple, 0xB4FFFF, 1_200),
    ),
    whole(
        "string-lights",
        look(
            Motion::Bulbs,
            &[(0, 0xFF1414), (33, 0x14FF3C), (66, 0x1E50FF), (100, 0xFFB400)],
            2_400,
            0,
            100,
        ),
        (Echo::Glow, WHITE, 700),
    ),
    whole(
        "scan",
        look(
            Motion::Scanner,
            &[(0, 0x0C0000), (55, 0x8C0000), (100, 0xFF1E0A)],
            2_600,
            0,
            50,
        ),
        (Echo::Fade, WHITE, 700),
    ),
    whole(
        "lava",
        look(
            Motion::Smoke,
            &[
                (0, 0x140000),
                (42, 0x6E0500),
                (62, 0xFF2800),
                (82, 0xFF8200),
                (100, 0xFFE650),
            ],
            5_500,
            0,
            70,
        ),
        (Echo::Ripple, 0xFFD25A, 900),
    ),
    whole(
        "frost",
        look(
            Motion::Smoke,
            &[(0, 0x003C96), (40, 0x3CB4FF), (75, 0xB4F0FF), (100, 0xFFFFFF)],
            6_000,
            0,
            120,
        ),
        (Echo::Glow, 0x0050FF, 800),
    ),
    whole(
        "fireworks",
        look(
            Motion::Fireworks,
            &[
                (0, 0x02020C),
                (20, 0xFF2828),
                (40, 0xFFC814),
                (60, 0x28FF64),
                (80, 0x3C8CFF),
                (100, 0xFF50F0),
            ],
            2_100,
            0,
            100,
        ),
        (Echo::Ripple, WHITE, 900),
    ),
    whole(
        "poison",
        look(
            Motion::Smoke,
            &[
                (0, 0x14001E),
                (35, 0x500078),
                (60, 0x288C00),
                (85, 0x78FF00),
                (100, 0xD2FF3C),
            ],
            4_000,
            0,
            85,
        ),
        (Echo::Ripple, 0xB400FF, 900),
    ),
    whole(
        "red-moon",
        look(
            Motion::Storm,
            &[(0, 0x100008), (50, 0x5A0014), (90, 0x960A28), (100, 0xFF5A5A)],
            2_800,
            0,
            110,
        ),
        (Echo::Glow, 0xD28CFF, 900),
    ),
    whole(
        "ghosts",
        look(
            Motion::Smoke,
            &[(0, 0x000206), (55, 0x001428), (78, 0x5AAADC), (100, 0xDCF5FF)],
            4_500,
            0,
            90,
        ),
        (Echo::Glow, 0xDCF5FF, 1_600),
    ),
    whole(
        "autumn",
        look(
            Motion::Rain,
            &[
                (0, 0x140A00),
                (25, 0xFF6400),
                (50, 0xFFB400),
                (75, 0xC81E00),
                (100, 0x78A000),
            ],
            3_600,
            70,
            85,
        ),
        (Echo::Glow, 0xFFE6A0, 900),
    ),
    whole(
        "snow",
        look(
            Motion::Rain,
            &[(0, 0x00102E), (50, 0xFFFFFF), (100, 0x96C8FF)],
            5_000,
            80,
            65,
        ),
        (Echo::Glow, WHITE, 1_200),
    ),
    whole(
        "sunset",
        look(
            Motion::Gradient,
            &[(0, 0x5000C8), (35, 0xDC0A8C), (65, 0xFF3C28), (100, 0xFFAA00)],
            4_000,
            90,
            100,
        ),
        (Echo::Glow, 0xFFFFC8, 800),
    ),
    whole(
        "surf",
        look(
            Motion::Wave,
            &[
                (0, 0x001E78),
                (45, 0x0078DC),
                (62, 0x3CDCF0),
                (72, 0xFFFFFF),
                (80, 0x0050B4),
            ],
            5_000,
            35,
            90,
        ),
        (Echo::Ripple, WHITE, 1_000),
    ),
    whole(
        "blue-flame",
        look(
            Motion::Fire,
            &[
                (0, 0x00000F),
                (35, 0x1400A0),
                (62, 0x0064FF),
                (85, 0x28D2FF),
                (100, 0xE6FFFF),
            ],
            1_300,
            0,
            100,
        ),
        (Echo::Glow, 0xFF50C8, 700),
    ),
    whole(
        "candy",
        look(
            Motion::Smoke,
            &[
                (0, 0xFF5AAA),
                (35, 0xFFA0D2),
                (60, 0x8CDCFF),
                (85, 0x78FFC8),
                (100, 0xFFF08C),
            ],
            6_000,
            0,
            120,
        ),
        (Echo::Glow, WHITE, 700),
    ),
    whole(
        "gold",
        look(
            Motion::Wave,
            &[
                (0, 0x501E00),
                (55, 0xB45A00),
                (72, 0xFFB428),
                (78, 0xFFF5BE),
                (84, 0xFFB428),
            ],
            4_500,
            30,
            140,
        ),
        (Echo::Glow, 0xFFFAE6, 800),
    ),
    whole(
        "heart",
        look(
            Motion::Circle,
            &[(0, 0xFF1464), (45, 0x50001E), (75, 0xC80A46)],
            1_900,
            0,
            90,
        ),
        (Echo::Ripple, 0xFFD2E6, 900),
    ),
    whole(
        "jungle",
        look(
            Motion::Smoke,
            &[(0, 0x001400), (45, 0x006414), (75, 0x32BE14), (100, 0xE6E61E)],
            5_500,
            0,
            90,
        ),
        (Echo::Ripple, 0xFFE664, 900),
    ),
    whole(
        "hazard",
        look(
            Motion::Wave,
            &[(0, 0xFFB400), (48, 0xFFB400), (52, 0x0A0600), (97, 0x0A0600)],
            4_000,
            45,
            28,
        ),
        (Echo::Fade, 0xFF1E00, 700),
    ),
    Scene {
        id: "ready",
        ground: plain(&[(0, 0x1C2A46)]),
        accents: &[
            (MOVES, look(Motion::Breathing, &[(0, 0xFF1E14)], 6_000, 0, 100)),
            (&["numbers"], plain(&[(0, 0x00AAFF)])),
            (&["space", "esc"], plain(&[(0, 0xFF8200)])),
        ],
        press: (Echo::Glow, WHITE, 600),
    },
    Scene {
        id: "arcade",
        ground: plain(&[(0, 0x3C14FF)]),
        accents: &[
            (&["letters"], plain(&[(0, 0x00C8FF)])),
            (&["numbers", "symbols"], plain(&[(0, 0xFF0A8C)])),
            (&["function", "arrows", "numpad"], plain(&[(0, 0xFFC800)])),
            (&["navigation"], plain(&[(0, 0x14FF5A)])),
        ],
        press: (Echo::Line, WHITE, 600),
    },
];

/// Those without a picture of their own: the plain movements, and what follows the PC.
pub const SIMPLE: &[Scene] = &[
    whole(
        "whirl",
        look(Motion::Spiral, RAINBOW, 4_000, 0, 120),
        (Echo::Glow, WHITE, 700),
    ),
    whole(
        "disco",
        look(
            Motion::Stars,
            &[
                (0, 0x000000),
                (17, 0xFF0000),
                (34, 0xFFC800),
                (51, 0x00FF50),
                (68, 0x0078FF),
                (85, 0xB400FF),
                (100, 0xFF0096),
            ],
            1_000,
            0,
            85,
        ),
        (Echo::Ripple, WHITE, 700),
    ),
    whole(
        "shower",
        look(
            Motion::Rain,
            &[(0, 0x000A1E), (50, 0x00B4FF), (100, 0xB4E6FF)],
            1_800,
            90,
            70,
        ),
        (Echo::Ripple, 0xB4E6FF, 900),
    ),
    whole(
        "stars",
        look(
            Motion::Stars,
            &[(0, 0x000208), (50, 0xFFFFFF), (100, 0x40A0FF)],
            2_400,
            0,
            35,
        ),
        (Echo::Glow, WHITE, 900),
    ),
    whole(
        "pc-sound",
        look(
            Motion::Spectrum,
            &[(0, 0x00FF50), (50, 0xFFD000), (100, 0xFF1040)],
            4_000,
            270,
            100,
        ),
        (Echo::Glow, WHITE, 700),
    ),
    // The colour is for the devices that only have one.
    whole(
        "pc-screen",
        look(Motion::Mirror, &[(0, 0x5AA0FF)], 4_000, 0, 100),
        (Echo::Glow, WHITE, 700),
    ),
];
