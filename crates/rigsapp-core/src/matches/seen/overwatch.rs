//! Overwatch: one bar cut in pieces of 25, which leans upwards. White is health, yellow or orange armour, blue a
//! shield: together, what the player still has. A few points further right when the hero has a badge.

use super::hud::{Hud, corner, least, light, most, out_of};
use super::{Area, Picture, Read, Seen};

const WIDTH: f32 = 163.0;
/// How much it rises from one end to the other.
const RISES: f32 = 10.5;
/// Where it can start, and how far above the bottom.
const LEFTS: [i32; 2] = [112, 130];
const ABOVE: std::ops::RangeInclusive<i32> = 80..=96;

#[derive(Debug, Clone, Copy)]
struct Place {
    left: i32,
    above: i32,
}

#[derive(Debug, Default)]
pub(super) struct Reader {
    /// Where it was last seen, in a window of this size: with little health left, nothing else tells it.
    known: Option<(Place, (u32, u32))>,
}

fn is_lit([red, green, blue]: [u8; 3]) -> bool {
    let point = [red, green, blue];
    let white = least(point) >= 0xB8;
    let armour = red >= 0xD0 && green >= 0x60 && blue < 0x70;
    let shield = blue >= 0xA8 && green >= 0x80 && red < 0xB0;
    white || (most(point) >= 0xC0 && (armour || shield))
}

/// How much of the bar is lit, if there is one here.
fn look(hud: Hud, Place { left, above }: Place, known: bool) -> Option<usize> {
    let at = |x: i32| hud.at((left + x) as f32, above as f32 + x as f32 * RISES / WIDTH);
    let points: Vec<_> = (0..WIDTH as i32).map(at).collect::<Option<_>>()?;
    // The dark lines between two pieces are two points wide at most.
    let mut end = 0;
    for (x, point) in points.iter().enumerate() {
        if is_lit(*point) {
            end = x + 1;
        } else if x > end + 3 {
            break;
        }
    }
    let before = (-6..-3).all(|x| at(x).is_some_and(|point| !is_lit(point)));
    (before && end > 2 && (known || is_cut(&points[..end]))).then_some(end)
}

/// Cut in pieces of the same length, three at least.
fn is_cut(points: &[[u8; 3]]) -> bool {
    let lights: Vec<i32> = points.iter().map(|point| light(*point)).collect();
    let cuts: Vec<f32> = (2..lights.len().saturating_sub(2))
        .filter(|x| {
            let around = lights[x - 2].min(lights[x + 2]);
            lights[*x] + 0x18 < around && lights[*x] <= lights[x - 1] && lights[*x] < lights[x + 1]
        })
        .map(|x| x as f32 + 0.5)
        .collect();
    cuts.len() >= 2
        && (4..=36).any(|pieces| {
            let piece = WIDTH / pieces as f32;
            let expected = ((points.len() as f32 - 1.5) / piece).floor();
            cuts.len() as f32 >= expected * 0.8
                && cuts
                    .iter()
                    .all(|cut| (cut / piece - (cut / piece).round()).abs() * piece <= 1.6)
        })
}

impl Read for Reader {
    fn area(&self, width: u32, height: u32) -> Option<Area> {
        corner(width, height, LEFTS[1] as f32 + WIDTH + 8.0, 125.0)
    }

    fn read(&mut self, picture: &Picture, width: u32, height: u32) -> Option<Seen> {
        let hud = Hud::new(picture, width, height)?;
        let size = (width, height);
        let known = self.known.filter(|(_, known)| *known == size);
        let lit = match known.and_then(|(place, _)| look(hud, place, true)) {
            Some(lit) => lit,
            None => {
                self.known = None;
                let places = LEFTS
                    .into_iter()
                    .flat_map(|left| ABOVE.map(move |above| Place { left, above }));
                let found: Vec<_> = places
                    .filter_map(|place| Some((place, look(hud, place, false)?)))
                    .collect();
                // In the middle of the bar, away from its edges.
                let (place, lit) = *found.get(found.len() / 2)?;
                self.known = Some((place, size));
                lit
            }
        };
        Some(Seen {
            health: out_of(lit as f32, WIDTH - 1.0),
            shield: None,
            food: None,
            experience: None,
        })
    }
}
