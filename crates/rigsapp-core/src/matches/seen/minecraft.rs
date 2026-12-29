//! Minecraft: ten hearts, ten pieces of food and the experience bar, above the player's nine objects. All of it is
//! drawn on a grid of large points ("GUI scale"), at the same places whatever the window's size: a few points
//! of each are enough.
//!
//! A heart is 9 by 9 of them, with a black outline that turns white for a moment when the player is hurt. An
//! empty one is dark grey inside; whatever fills it (health, poison, frost…) has a colour. Food is the same.

use super::{Area, Picture, Read, Seen};

/// The hearts and the food together, from the first heart to the last piece of food.
const WIDTH: i32 = 182;
/// From the top of the hearts to the bottom of the window, when nothing moves them.
const ABOVE_BOTTOM: i32 = 39;
/// Mods and other editions put them higher: they are looked for this far.
const SEARCHED: i32 = 80;
/// Each heart moves up or down a little when little health is left, or when it comes back.
const JUMPS: [i32; 4] = [0, -1, 1, -2];
const HEARTS: i32 = 10;
/// From a heart to the next.
const STEP: i32 = 8;

/// Where the hearts are: how many points of the window make one of the game, and how far above the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    scale: i32,
    above: i32,
}

#[derive(Debug, Default)]
pub(super) struct Reader {
    /// Where they were last seen, in a window of this size.
    known: Option<(Place, (u32, u32))>,
}

/// The largest scale the game accepts for a window: that of its "Auto" setting.
fn largest(width: u32, height: u32) -> i32 {
    (width / 320).min(height / 240).max(1) as i32
}

/// A picture of the bottom of the window, read by the game's own points.
struct Grid<'a> {
    picture: &'a Picture<'a>,
    scale: i32,
    /// Of the first heart, in the picture.
    left: i32,
    top: i32,
}

impl Grid<'_> {
    fn at(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        let middle = self.scale / 2;
        self.picture
            .at(self.left + x * self.scale + middle, self.top + y * self.scale + middle)
    }

    /// The outline is black, or white when the player was just hurt.
    fn is_outline(&self, x: i32, y: i32) -> bool {
        self.at(x, y)
            .is_some_and(|point| point.iter().all(|value| *value < 0x10) || point.iter().all(|value| *value > 0xF0))
    }

    /// That of the food, dark green while the player is poisoned by what they ate.
    fn is_food_outline(&self, x: i32, y: i32) -> bool {
        self.is_outline(x, y)
            || self
                .at(x, y)
                .is_some_and(|[red, green, blue]| red < 0x20 && (0x30..0x50).contains(&green) && blue < 0x18)
    }

    /// Filled with something; `None`: this is neither filled nor empty.
    fn is_filled(&self, x: i32, y: i32) -> Option<bool> {
        let point = self.at(x, y)?;
        let (least, most) = (*point.iter().min()?, *point.iter().max()?);
        match () {
            () if most - least > 0x14 => Some(true),
            () if (0x20..=0x30).contains(&most) => Some(false),
            () => None,
        }
    }

    /// Halves of a heart, 0 to 2, wherever it has jumped.
    fn heart(&self, index: i32) -> Option<u8> {
        let x = index * STEP;
        let jump = JUMPS.into_iter().find(|jump| {
            self.is_outline(x, 3 + jump) && self.is_outline(x + 8, 3 + jump) && self.is_outline(x + 4, 8 + jump)
        })?;
        let left = self.is_filled(x + 1, 2 + jump)?;
        let right = self.is_filled(x + 7, 2 + jump)?;
        // Anything but black: only a heart has something in the middle.
        self.is_filled(x + 4, 4 + jump)?;
        Some(u8::from(left) + u8::from(right))
    }

    fn food(&self, index: i32) -> Option<u8> {
        let x = WIDTH - 9 - index * STEP;
        let jump = JUMPS.into_iter().find(|jump| {
            self.is_food_outline(x, 2 + jump)
                && self.is_food_outline(x + 5, 2 + jump)
                && self.is_food_outline(x + 3, 6 + jump)
        })?;
        let some = self.is_filled(x + 4, 4 + jump)?;
        let whole = self.is_filled(x + 1, 2 + jump)?;
        Some(u8::from(some) + u8::from(some && whole))
    }

    /// In the middle of the bar: green where it is filled, elsewhere a dark grey that is hardly so.
    fn experience(&self) -> Option<u8> {
        let line: Vec<bool> = (1..WIDTH - 1)
            .map(|x| {
                let [red, green, blue] = self.at(x, 12)?;
                let greener = |than: u8| green > than.saturating_add(0x18);
                let filled = green > red && green > blue && (greener(red) || greener(blue));
                let empty = green < 0x40 && red < 0x40 && blue < 0x40;
                (empty || filled).then_some(filled)
            })
            .collect::<Option<_>>()?;
        let filled = line.iter().take_while(|filled| **filled).count();
        // Green in several places: this is something else.
        let one = line[filled..].iter().all(|filled| !filled);
        one.then(|| (filled * 100 / line.len()) as u8)
    }

    fn read(&self) -> Option<Seen> {
        let halves = |of: &dyn Fn(i32) -> Option<u8>| (0..HEARTS).map(of).sum::<Option<u8>>();
        Some(Seen {
            // Twenty halves.
            health: halves(&|index| self.heart(index))? * 5,
            shield: None,
            food: halves(&|index| self.food(index)).map(|halves| halves * 5),
            experience: self.experience(),
        })
    }
}

impl Reader {
    fn grid<'a>(picture: &'a Picture<'a>, place: Place, (width, height): (u32, u32), area: Area) -> Grid<'a> {
        let Place { scale, above } = place;
        // The game counts a point begun as a whole one.
        let of = |length: u32| length.div_ceil(scale as u32) as i32;
        Grid {
            picture,
            scale,
            left: (of(width) / 2 - WIDTH / 2) * scale - area.x as i32,
            top: (of(height) - above) * scale - area.y as i32,
        }
    }
}

impl Read for Reader {
    fn area(&self, width: u32, height: u32) -> Option<Area> {
        if width < 320 || height < 240 {
            return None;
        }
        // Once found, a little more than the hearts and the bar below.
        let (scale, above, tall) = match self.known {
            Some((place, size)) if size == (width, height) => (place.scale, place.above + 3, 18),
            _ => (largest(width, height), SEARCHED, SEARCHED),
        };
        let wide = ((WIDTH + 4) * scale) as u32;
        let from_bottom = (above * scale) as u32;
        let y = height.saturating_sub(from_bottom);
        Some(Area {
            x: (width.saturating_sub(wide)) / 2,
            y,
            width: wide.min(width),
            height: ((tall + 1) * scale) as u32,
        })
        .map(|area| Area {
            height: area.height.min(height - area.y),
            ..area
        })
    }

    fn read(&mut self, picture: &Picture, width: u32, height: u32) -> Option<Seen> {
        let size = (width, height);
        let area = self.area(width, height)?;
        let look = |place| Self::grid(picture, place, size, area).read();
        if let Some((place, _)) = self.known.filter(|(_, known)| *known == size) {
            let seen = look(place);
            if seen.is_none() {
                // Behind a menu, or elsewhere now: the next picture is of everything again.
                self.known = None;
            }
            return seen;
        }
        for scale in (1..=largest(width, height)).rev() {
            // Where they usually are, then from the bottom up.
            for above in std::iter::once(ABOVE_BOTTOM).chain(10..SEARCHED - 2) {
                let place = Place { scale, above };
                if let Some(seen) = look(place) {
                    self.known = Some((place, size));
                    return Some(seen);
                }
            }
        }
        None
    }
}
