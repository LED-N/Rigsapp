//! The connected lamps of the room: what they are, what they show, and the lights that Rigsapp
//! moves on them. No input or output (see `rigsapp-devices/src/lamps`).
//!
//! A lamp keeps a white or a colour by itself, Rigsapp closed or not. A light that moves
//! ([`Glow::Moves`]) is drawn by Rigsapp, and the lamp gets the one it had before it back.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::light_show::{Colour, Painted, Point};
use crate::light_sync::{Look, PERIODS, Pattern};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Brand {
    Hue,
    Nanoleaf,
    Govee,
    Elgato,
}

impl Brand {
    /// What the user must do on it before it lets Rigsapp in, if anything.
    pub fn has_button(self) -> bool {
        !matches!(self, Self::Govee | Self::Elgato)
    }
}

/// How a lamp is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shape {
    #[default]
    Bulb,
    Ceiling,
    Spot,
    Table,
    Floor,
    Bar,
    Strip,
    Panels,
}

/// What a lit lamp shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Glow {
    White {
        kelvin: u16,
    },
    /// As bright as a colour goes: [`LampLight::brightness`] dims it.
    Colour(Colour),
    /// Drawn by Rigsapp. The colour is only for [`Pattern::Breathing`].
    Moves {
        pattern: Pattern,
        colour: Colour,
        period_ms: u16,
    },
    /// Drawn by Rigsapp too: the scene every device shows together.
    Painted {
        scene: Painted,
        period_ms: u16,
    },
    /// One of the lamp's own effects ([`Lamp::effects`]), which it plays alone.
    Own(String),
}

impl Glow {
    pub fn moves(&self) -> bool {
        matches!(self, Self::Moves { .. } | Self::Painted { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LampLight {
    pub on: bool,
    /// In percent, from 1.
    pub brightness: u8,
    pub glow: Glow,
}

impl LampLight {
    /// The light of all the devices, on a lamp.
    pub fn of_look(look: &Look) -> Self {
        if let Some(scene) = look.scene {
            return Self {
                on: true,
                brightness: look.brightness,
                glow: Glow::Painted {
                    scene,
                    period_ms: look.period_ms,
                },
            };
        }
        let (colour, share) = full(look.colour);
        let brightness = f32::from(look.brightness) * if look.pattern.has_colour() { share } else { 1.0 };
        Self {
            on: true,
            brightness: (brightness.round() as u8).clamp(1, 100),
            glow: match look.pattern {
                Pattern::Fixed => Glow::Colour(colour),
                pattern => Glow::Moves {
                    pattern,
                    colour,
                    period_ms: look.period_ms,
                },
            },
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if !(1..=100).contains(&self.brightness) {
            return Err("the brightness goes from 1 to 100".to_owned());
        }
        match &self.glow {
            Glow::White { kelvin } if !KELVINS.contains(kelvin) => Err("no such white".to_owned()),
            Glow::Moves { period_ms, .. } | Glow::Painted { period_ms, .. } if !PERIODS.contains(period_ms) => {
                Err(format!("one round takes {} to {} ms", PERIODS.start(), PERIODS.end()))
            }
            Glow::Moves {
                pattern: Pattern::Fixed,
                ..
            } => Err("a steady colour does not move".to_owned()),
            _ => Ok(()),
        }
    }
}

/// Every white a lamp may have.
pub const KELVINS: std::ops::RangeInclusive<u16> = 1000..=10_000;

/// A lamp as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lamp {
    /// Its brand's own, after the [`Linked::id`] it is reached through and a slash.
    pub id: String,
    pub name: String,
    /// The room the user put it in, in its maker's app.
    #[serde(default)]
    pub room: Option<String>,
    #[serde(default)]
    pub shape: Shape,
    pub light: LampLight,
    /// It answers.
    pub reachable: bool,
    /// It shows colours, not only whites.
    pub colours: bool,
    /// The whites it has, if it has several.
    #[serde(default)]
    pub kelvins: Option<(u16, u16)>,
    /// How many colours it shows side by side: 1 for most.
    pub points: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<String>,
}

impl Lamp {
    /// What it can show of `light`, the nearest.
    pub fn nearest(&self, light: &LampLight) -> LampLight {
        let mut light = light.clone();
        light.glow = match light.glow {
            Glow::White { kelvin } => match self.kelvins {
                Some((least, most)) => Glow::White {
                    kelvin: kelvin.clamp(least, most.max(least)),
                },
                // The white of a coloured lamp without whites of its own.
                None if self.colours => Glow::Colour(white(kelvin)),
                None => Glow::White { kelvin },
            },
            // The colours of a white lamp: only their brightness.
            Glow::Moves {
                pattern: Pattern::Cycle | Pattern::Wave,
                ..
            }
            | Glow::Painted { .. }
            | Glow::Colour(_)
                if !self.colours =>
            {
                Glow::White {
                    kelvin: self
                        .kelvins
                        .map_or(2700, |(least, most)| 2700.clamp(least, most.max(least))),
                }
            }
            glow => glow,
        };
        light
    }
}

/// A light the user made of several lamps in their maker's app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub room: Option<String>,
    /// It is on now.
    #[serde(default)]
    pub on: bool,
}

/// What Rigsapp may talk to: a bridge, or a lamp that is alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Linked {
    pub id: String,
    pub brand: Brand,
    pub name: String,
    #[serde(default)]
    pub problem: Option<Problem>,
    /// Linked by a Rigsapp that did not ask for all it needs to stream: linked once more, its
    /// lights move smoothly.
    #[serde(default)]
    pub smoother_again: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Problem {
    /// It does not answer: unplugged, or the PC is on another network.
    Silent,
    /// It no longer lets Rigsapp in: to link again.
    Refused,
    /// Something else answers at its address: nothing is said to it.
    Stranger,
}

/// Something the network answered, not linked yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub id: String,
    pub brand: Brand,
    pub name: String,
    pub host: String,
}

/// Waiting for the user to press the button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Linking {
    pub id: String,
    pub brand: Brand,
    pub seconds_left: u8,
}

/// How long the user has to press it.
pub const LINK_SECONDS: u8 = 60;

/// What the user chose for the lamps, as Rigsapp keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// They show the light of all the devices, when there is one.
    #[serde(default)]
    pub follow: bool,
    /// Those that do not.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub left_out: BTreeSet<String>,
    /// The lights that move, which no lamp keeps.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moving: BTreeMap<String, LampLight>,
}

impl Choice {
    /// What Rigsapp draws on a lamp now; `None`: it is on its own.
    pub fn drawn(&self, lamp: &str, shared: Option<&Look>) -> Option<LampLight> {
        shared
            .filter(|_| self.follow && !self.left_out.contains(lamp))
            .map(LampLight::of_look)
            .or_else(|| self.moving.get(lamp).cloned())
    }
}

/// What a lamp of `points` colours shows of a light at one moment: its colours, each as bright as
/// it goes, and the brightness of all in percent. `place`: where the lamp is among those that
/// play the same, and the room it takes (0 to 1).
pub fn moment(light: &LampLight, points: u8, place: (f32, f32), ms: u64) -> (Vec<Colour>, f32) {
    let brightness = f32::from(light.brightness);
    let points = usize::from(points.max(1));
    if let Glow::Painted { scene, period_ms } = &light.glow {
        return painted(scene, *period_ms, points, place, ms, brightness);
    }
    let Glow::Moves {
        pattern,
        colour,
        period_ms,
    } = &light.glow
    else {
        return (vec![steady(&light.glow); points], brightness);
    };
    let period = u64::from(*period_ms).max(1);
    let turn = (ms % period) as f32 / period as f32;
    match pattern {
        Pattern::Fixed => (vec![*colour; points], brightness),
        Pattern::Breathing => {
            let up = 0.5 - 0.5 * (turn * std::f32::consts::TAU).cos();
            (vec![*colour; points], brightness * up)
        }
        Pattern::Cycle => (vec![wheel(turn); points], brightness),
        Pattern::Wave => {
            let (start, room) = place;
            let at = |point: usize| start + room * (point as f32 + 0.5) / points as f32;
            ((0..points).map(|point| wheel(turn - at(point))).collect(), brightness)
        }
    }
}

/// How many columns and rows of a scene the lamps of a room share: as a keyboard.
const CANVAS: (f32, f32) = (22.0, 6.0);
/// A scene goes this much slower in a room than on keys: a whole wall that flickers tires the eyes.
const SLOWER: u32 = 3;

/// Each lamp is a slice of the scene, all its height at once.
fn painted(
    scene: &Painted,
    period_ms: u16,
    points: usize,
    (start, room): (f32, f32),
    ms: u64,
    brightness: f32,
) -> (Vec<Colour>, f32) {
    let canvas = scene.canvas(u32::from(period_ms) * SLOWER, |colour| colour, CANVAS);
    let colours: Vec<[f32; 3]> = (0..points)
        .map(|point| {
            let (from, wide) = (start + room * point as f32 / points as f32, room / points as f32);
            let mut sum = [0.0; 3];
            for spot in 0..SPOTS {
                let (column, row) = (spot % 3, spot / 3);
                let at = Point {
                    x: (from + wide * (column as f32 + 0.5) / 3.0) * CANVAS.0,
                    y: (row as f32 + 0.5) * CANVAS.1 / 3.0,
                };
                let light = (start * 1000.0) as usize * 64 + point * SPOTS + spot;
                for (sum, part) in sum.iter_mut().zip(canvas.at(light, at, ms).0) {
                    *sum += f32::from(part) / SPOTS as f32;
                }
            }
            sum
        })
        .collect();
    // The brightness belongs to the whole lamp, its colours are as bright as they go.
    let most = colours.iter().flatten().copied().fold(0.0, f32::max);
    if most < 1.0 {
        return (vec![Colour([255; 3]); points], 0.0);
    }
    let colours = colours
        .iter()
        .map(|parts| Colour(parts.map(|part| (part / most * 255.0).round() as u8)))
        .collect();
    (colours, brightness * most / 255.0)
}

/// Of a scene, mixed in one light of a lamp.
const SPOTS: usize = 9;

fn steady(glow: &Glow) -> Colour {
    match glow {
        Glow::White { kelvin } => white(*kelvin),
        Glow::Colour(colour) | Glow::Moves { colour, .. } => *colour,
        Glow::Painted { scene, .. } => scene.main(),
        Glow::Own(_) => white(2700),
    }
}

/// The wheel of colours, from red (0) through green and back (1).
fn wheel(at: f32) -> Colour {
    let at = at.rem_euclid(1.0) * 6.0;
    let channel = |shift: f32| {
        let away = ((at + shift).rem_euclid(6.0) - 3.0).abs();
        ((away - 1.0).clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Colour([channel(0.0), channel(4.0), channel(2.0)])
}

/// A colour as bright as it goes, and the share of that it was. Black: white, at nothing.
pub fn full(colour: Colour) -> (Colour, f32) {
    let most = colour.0.into_iter().max().unwrap_or(0);
    if most == 0 {
        return (Colour([255; 3]), 0.0);
    }
    let share = f32::from(most) / 255.0;
    (
        Colour(colour.0.map(|channel| (f32::from(channel) / share).round() as u8)),
        share,
    )
}

/// How a white looks on a screen.
pub fn white(kelvin: u16) -> Colour {
    const SEEN: [(u16, [u8; 3]); 6] = [
        (1500, [255, 138, 45]),
        (2000, [255, 160, 77]),
        (2700, [255, 190, 122]),
        (4000, [255, 222, 184]),
        (5000, [255, 240, 224]),
        (6500, [250, 250, 255]),
    ];
    let after = SEEN.iter().position(|&(at, _)| at >= kelvin);
    match after {
        Some(0) => Colour(SEEN[0].1),
        None => Colour(SEEN[SEEN.len() - 1].1),
        Some(after) => {
            let ((from, one), (to, other)) = (SEEN[after - 1], SEEN[after]);
            Colour(one).toward(Colour(other), f32::from(kelvin - from) / f32::from(to - from))
        }
    }
}

/// A colour of the screen (sRGB) as the point of the CIE 1931 diagram lamps are given.
pub fn to_xy(Colour(channels): Colour) -> (f32, f32) {
    let [red, green, blue] = channels.map(|channel| {
        let value = f32::from(channel) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let x = 0.4124 * red + 0.3576 * green + 0.1805 * blue;
    let y = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    let z = 0.0193 * red + 0.1192 * green + 0.9505 * blue;
    let sum = x + y + z;
    if sum <= 0.0 {
        return (0.3127, 0.3290);
    }
    (x / sum, y / sum)
}

/// The other way, as bright as a screen shows it.
pub fn from_xy(x: f32, y: f32) -> Colour {
    if !(x.is_finite() && y.is_finite()) || y <= 0.0 {
        return Colour([255; 3]);
    }
    let (over_x, over_z) = (x / y, (1.0 - x - y) / y);
    let linear = [
        3.2406 * over_x - 1.5372 - 0.4986 * over_z,
        -0.9689 * over_x + 1.8758 + 0.0415 * over_z,
        0.0557 * over_x - 0.2040 + 1.0570 * over_z,
    ]
    .map(|channel| channel.max(0.0));
    let most = linear.into_iter().fold(f32::EPSILON, f32::max);
    Colour(linear.map(|channel| {
        let value = channel / most;
        let value = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u8
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(colours: bool, kelvins: Option<(u16, u16)>) -> Lamp {
        Lamp {
            id: "bridge/1".to_owned(),
            name: "Bedside".to_owned(),
            room: None,
            shape: Shape::Table,
            light: light(Glow::White { kelvin: 2700 }),
            reachable: true,
            colours,
            kelvins,
            points: 1,
            effects: Vec::new(),
        }
    }

    fn light(glow: Glow) -> LampLight {
        LampLight {
            on: true,
            brightness: 80,
            glow,
        }
    }

    fn moves(pattern: Pattern) -> LampLight {
        light(Glow::Moves {
            pattern,
            colour: Colour([255, 0, 0]),
            period_ms: 4000,
        })
    }

    #[test]
    fn colours_survive_the_diagram() {
        for colour in [
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 128, 0],
            [115, 83, 240],
            [255; 3],
        ] {
            let (wanted, _) = full(Colour(colour));
            let (x, y) = to_xy(wanted);
            let back = from_xy(x, y);
            for (one, other) in wanted.0.into_iter().zip(back.0) {
                assert!(one.abs_diff(other) <= 3, "{wanted} became {back}");
            }
        }
        // The red of the sRGB standard.
        let (x, y) = to_xy(Colour([255, 0, 0]));
        assert!((x - 0.64).abs() < 0.001 && (y - 0.33).abs() < 0.001);
        assert_eq!(from_xy(0.3, 0.0), Colour([255; 3]));
    }

    #[test]
    fn the_rainbow_goes_from_one_lamp_to_the_next() {
        let wave = moves(Pattern::Wave);
        let (first, brightness) = moment(&wave, 1, (0.0, 0.5), 0);
        let (second, _) = moment(&wave, 1, (0.5, 0.5), 0);
        assert_eq!((first.len(), brightness), (1, 80.0));
        assert_ne!(first, second);
        // Half a round later, each has the other's.
        assert_eq!(moment(&wave, 1, (0.0, 0.5), 2000).0, second);
        let (strip, _) = moment(&wave, 5, (0.0, 1.0), 0);
        assert_eq!(strip.iter().map(Colour::to_string).collect::<BTreeSet<_>>().len(), 5);
        assert_eq!(
            moment(&moves(Pattern::Cycle), 2, (0.3, 0.2), 0).0,
            [Colour([255, 0, 0]); 2]
        );
        assert!(moment(&moves(Pattern::Breathing), 1, (0.0, 1.0), 0).1 < 0.01);
        assert!(moment(&moves(Pattern::Breathing), 1, (0.0, 1.0), 2000).1 > 79.9);
    }

    #[test]
    fn a_lamp_shows_the_nearest_it_can() {
        let dim = lamp(false, None);
        let warm = lamp(false, Some((2200, 6500)));
        let colour = lamp(true, None);
        let red = light(Glow::Colour(Colour([255, 0, 0])));
        assert_eq!(warm.nearest(&red).glow, Glow::White { kelvin: 2700 });
        assert_eq!(dim.nearest(&moves(Pattern::Breathing)), moves(Pattern::Breathing));
        assert_eq!(dim.nearest(&moves(Pattern::Wave)).glow, Glow::White { kelvin: 2700 });
        assert_eq!(
            warm.nearest(&light(Glow::White { kelvin: 9000 })).glow,
            Glow::White { kelvin: 6500 }
        );
        assert_eq!(colour.nearest(&red), red);
        assert!(matches!(
            colour.nearest(&light(Glow::White { kelvin: 2700 })).glow,
            Glow::Colour(_)
        ));
    }

    #[test]
    fn a_scene_is_shared_between_the_lamps() {
        let scene = Painted::new(&crate::light_show::SCENES[3]);
        let fire = light(Glow::Painted { scene, period_ms: 3000 });
        fire.check().unwrap();
        assert!(fire.glow.moves());
        assert_eq!(lamp(true, None).nearest(&fire), fire);
        assert!(
            !lamp(false, None).nearest(&fire).glow.moves(),
            "no colour to paint it with"
        );
        let at = |start: f32, ms| moment(&fire, 3, (start, 0.5), ms);
        let (colours, brightness) = at(0.0, 5_000);
        assert_eq!(colours.len(), 3);
        assert!((0.0..=80.0).contains(&brightness));
        assert_ne!(at(0.0, 5_000), at(0.5, 5_000), "each its own part");
        assert_ne!(at(0.0, 5_000), at(0.0, 9_000), "it moves");
        // Flames, never blue.
        assert!(colours.iter().all(|Colour([red, _, blue])| red >= blue));
        let look = Look::of_scene(scene.scene(), 100);
        let choice = Choice {
            follow: true,
            ..Choice::default()
        };
        assert!(matches!(
            choice.drawn("a", Some(&look)),
            Some(LampLight {
                glow: Glow::Painted { .. },
                ..
            })
        ));
    }

    #[test]
    fn a_lamp_follows_the_devices_unless_left_out() {
        let look = Look {
            colour: Colour([0, 0, 128]),
            pattern: Pattern::Fixed,
            ..Look::default()
        };
        let mut choice = Choice::default();
        choice.moving.insert("a".to_owned(), moves(Pattern::Cycle));
        assert_eq!(choice.drawn("a", Some(&look)), Some(moves(Pattern::Cycle)));
        assert_eq!(choice.drawn("b", Some(&look)), None);
        choice.follow = true;
        let shared = choice.drawn("b", Some(&look)).unwrap();
        assert_eq!(
            (shared.brightness, shared.glow),
            (50, Glow::Colour(Colour([0, 0, 255])))
        );
        assert_eq!(choice.drawn("b", None), None, "the devices have no common light");
        choice.left_out.insert("a".to_owned());
        assert_eq!(choice.drawn("a", Some(&look)), Some(moves(Pattern::Cycle)));
    }

    #[test]
    fn what_no_lamp_takes_is_refused() {
        moves(Pattern::Wave).check().unwrap();
        assert!(moves(Pattern::Fixed).check().is_err());
        assert!(light(Glow::White { kelvin: 100 }).check().is_err());
        let dark = LampLight {
            brightness: 0,
            ..moves(Pattern::Wave)
        };
        assert!(dark.check().is_err());
    }
}
