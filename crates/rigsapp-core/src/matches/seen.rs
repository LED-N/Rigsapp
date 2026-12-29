//! A match that its game tells to nobody, read where the player reads it: on the screen, where the game
//! draws the health. What each game draws and where: one file a game, below. No I/O here: the program that
//! uses this gives the pictures, only the part asked for.

use std::time::Duration;

use super::{Drawn, FLASH, Game, Painting, Part, Role, bar, fading, health, share};
use crate::light_show::Colour;

mod apex;
mod fortnite;
mod hud;
mod minecraft;
mod overwatch;
mod warzone;

#[cfg(test)]
mod tests;

/// A part of the game's window, in its points, from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// What the window shows in an [`Area`]: blue, green, red and nothing, row after row.
#[derive(Debug, Clone, Copy)]
pub struct Picture<'a> {
    pub width: u32,
    pub points: &'a [[u8; 4]],
}

impl Picture<'_> {
    /// Red, green, blue. Outside: `None`.
    fn at(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
        if x >= self.width {
            return None;
        }
        let [blue, green, red, _] = *self.points.get((y * self.width + x) as usize)?;
        Some([red, green, blue])
    }
}

/// What is read at once; each as a share of 100. `None`: the game does not show it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub health: u8,
    /// Shield, or armour plates.
    pub shield: Option<u8>,
    pub food: Option<u8>,
    pub experience: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub game: Game,
    pub time: u32,
    pub seen: Seen,
    hurt_at: Option<u32>,
}

/// Shorter than the others: being hit happens again and again.
const HURT: u32 = FLASH / 3;

/// Less than this lost is how a bar is measured, not a hit.
const LEAST: u8 = 3;

impl Match {
    pub fn follow(game: Game, before: Option<&Self>, seen: Seen, now: u32) -> Self {
        let less = |now: u8, before: u8| now.saturating_add(LEAST) <= before;
        let hurt = before.is_some_and(|Self { seen: before, .. }| {
            less(seen.health, before.health)
                || before
                    .shield
                    .zip(seen.shield)
                    .is_some_and(|(before, now)| less(now, before))
        });
        Self {
            game,
            time: now,
            seen,
            hurt_at: if hurt {
                Some(now)
            } else {
                before.and_then(|before| before.hurt_at)
            },
        }
    }

    /// A made-up match, 30 seconds long.
    pub fn sample(game: Game, at: Duration) -> Self {
        let t = (at.as_millis() % 30_000) as u32;
        // Hit three times, then better and better.
        let (health, shield, hurt_at) = match t {
            0..4_000 => (100, 100, None),
            4_000..8_000 => (75, 50, Some(4_000)),
            8_000..12_000 => (45, 0, Some(8_000)),
            12_000..15_000 => (20, 0, Some(12_000)),
            _ => {
                let better = (t - 15_000) / 120;
                (
                    (20 + better).min(100) as u8,
                    better.saturating_sub(25).min(100) as u8,
                    None,
                )
            }
        };
        Self {
            game,
            time: t,
            seen: Seen {
                health,
                shield: game.has(Part::Shield).then_some(shield),
                food: game.has(Part::Food).then_some((95 - t / 600) as u8),
                experience: game.has(Part::Experience).then_some((30 + t / 750) as u8),
            },
            hurt_at,
        }
    }
}

impl Drawn for Match {
    fn time(&self) -> u32 {
        self.time
    }

    fn pulses(&self, on: &Painting) -> bool {
        on.shows(Part::Health) && self.seen.health < 25
    }

    fn flash(&self, on: &Painting) -> Option<(Colour, f32)> {
        Some((Part::Bomb.colour(), fading(self.hurt_at, on.now, HURT)?))
    }

    fn key(&self, on: &Painting, Role { part, place }: Role) -> Option<Colour> {
        let filled = |value: Option<u8>| {
            let colour = on.look.colour(part);
            Some(bar(colour, share(value?.into(), 100), place, part.keys().len()))
        };
        match part {
            Part::Health => Some(health(on, share(self.seen.health.into(), 100), place)),
            Part::Shield => filled(self.seen.shield),
            Part::Food => filled(self.seen.food),
            Part::Experience => filled(self.seen.experience),
            _ => None,
        }
    }
}

/// How one game is read.
trait Read: std::fmt::Debug + Send {
    fn area(&self, width: u32, height: u32) -> Option<Area>;
    fn read(&mut self, picture: &Picture, width: u32, height: u32) -> Option<Seen>;
}

/// Reads a game's pictures, remembering where it draws what.
#[derive(Debug)]
pub struct Reader {
    game: Game,
    how: Box<dyn Read>,
}

impl Reader {
    /// `None`: the game tells its matches by itself.
    pub fn new(game: Game) -> Option<Self> {
        let how: Box<dyn Read> = match game {
            Game::Minecraft => Box::<minecraft::Reader>::default(),
            Game::Fortnite => Box::<fortnite::Reader>::default(),
            Game::Apex => Box::new(apex::Reader),
            Game::Overwatch => Box::<overwatch::Reader>::default(),
            Game::Warzone => Box::<warzone::Reader>::default(),
            Game::League | Game::CounterStrike | Game::Dota | Game::RocketLeague => return None,
        };
        Some(Self { game, how })
    }

    pub fn game(&self) -> Game {
        self.game
    }

    /// The part of a window of this size to look at. `None`: too small to play in.
    pub fn area(&self, width: u32, height: u32) -> Option<Area> {
        self.how.area(width, height)
    }

    /// What the picture of [`Reader::area`] shows. `None`: no match, or something is over it.
    pub fn read(&mut self, picture: &Picture, width: u32, height: u32) -> Option<Seen> {
        self.how.read(picture, width, height)
    }
}
