//! The effects that draw something seen in the world: smoke, flames, rain, lightning,
//! fireworks, string lights, a scanner. Nothing is remembered from one frame to the next: every
//! one is worked out from the time alone, so that two programs show the same.

use std::f32::consts::PI;

use super::{Colour, Effect, Motion, Stop, chance, shine};

/// How long a drop's tail is, in keys.
const TAIL: f32 = 3.0;
/// How long a flash of lightning lasts, in milliseconds.
const FLASH_MS: f32 = 420.0;
/// The bursts seen at once.
const BURSTS: u32 = 3;

/// An effect at one moment, on a keyboard this large (between the middles of its keys).
pub(super) struct Scenery<'a> {
    pub effect: &'a Effect,
    /// Its rounds since the start.
    pub turns: f64,
    pub width: f32,
    pub height: f32,
}

impl Scenery<'_> {
    /// The colour of a key at `x`, `y` from the middle, in key units.
    pub fn at(&self, x: f32, y: f32) -> Colour {
        let effect = self.effect;
        match effect.motion {
            Motion::Fire => self.fire(x, y),
            Motion::Rain => self.rain(x, y),
            Motion::Storm => self.storm(x, y),
            Motion::Fireworks => self.fireworks(x, y),
            Motion::Scanner => self.scanner(x, y),
            _ => effect.sample(self.cloud(x, y)),
        }
    }

    fn size(&self) -> f32 {
        f32::from(self.effect.size) / 100.0
    }

    /// How thick the smoke is there, 0 to 1.
    fn cloud(&self, x: f32, y: f32) -> f32 {
        // At 100 %, a cloud is about a quarter of the keyboard.
        let cell = (self.width * self.size() / 4.0).max(1.0);
        let (x, y) = (f64::from(x / cell), f64::from(y / cell));
        let coarse = noise(x + self.turns * 0.5, y, self.turns, 1);
        let fine = noise(x * 2.3 - self.turns * 0.4, y * 2.3, self.turns * 1.7, 2);
        // Sums of noise stay near the middle: spread over the whole scale.
        (0.5 + (coarse * 0.7 + fine * 0.3 - 0.5) * 1.9).clamp(0.0, 1.0)
    }

    fn fire(&self, x: f32, y: f32) -> Colour {
        let tall = (self.height + 1.0) * self.size();
        let up = (self.height / 2.0 - y) / tall.max(0.5);
        let rising = f64::from(y / 2.2) + self.turns * f64::from(self.height.max(2.0) / 2.2);
        let lick = noise(f64::from(x / 1.6), rising, self.turns * 0.8, 3);
        let wide = noise(f64::from(x / 4.5), rising * 0.4, self.turns, 4);
        let heat = 1.0 - up * 0.95 + (lick * 0.65 + wide * 0.35 - 0.5) * 1.3;
        self.effect.sample(heat)
    }

    fn rain(&self, x: f32, y: f32) -> Colour {
        let (sin, cos) = (f32::from(self.effect.angle) * PI / 180.0).sin_cos();
        let (down, across) = (x * cos + y * sin, y * cos - x * sin);
        let half = self.width / 2.0 * cos.abs() + self.height / 2.0 * sin.abs();
        let column = across.round() as i32 as u32;
        // Each column at its own pace.
        let turns = self.turns * f64::from(0.75 + 0.5 * chance(column, 7)) + f64::from(chance(column, 8));
        let round = turns as u32;
        let (ground, drops) = split(self.effect);
        if chance(column, round) >= self.size() {
            return ground;
        }
        // From above the first row to where its tail is out.
        let head = -half - 1.0 + turns.fract() as f32 * (2.0 * half + TAIL + 1.0);
        let behind = head - down;
        let light = if behind < 0.0 {
            1.0 + behind
        } else {
            (1.0 - behind / TAIL).powf(1.4)
        };
        ground.toward(pick(drops, round, column), light.max(0.0))
    }

    fn storm(&self, x: f32, y: f32) -> Colour {
        let Some((flash, clouds)) = self.effect.stops.split_last() else {
            return Colour::BLACK;
        };
        let below = if clouds.is_empty() {
            Colour::BLACK
        } else {
            self.effect
                .sample(self.cloud(x, y) * f32::from(clouds[clouds.len() - 1].at) / 100.0)
        };
        let round = self.turns as u32;
        let period = self.effect.period_ms as f32;
        // Once a round, not always at the same time.
        let start = strikes_at(round, period);
        let age = (self.turns.fract() as f32 - start) * period / FLASH_MS;
        if !(0.0..1.0).contains(&age) {
            return below;
        }
        // It strikes, weakens, and strikes again before going out.
        let strength = if age < 0.35 {
            1.0 - age * 1.8
        } else {
            (1.0 - (age - 0.35) / 0.65).powf(1.3)
        };
        let row = (y + 64.0).round() as u32;
        let bolt = (chance(round, 22) - 0.5) * self.width + (chance(round, row) - 0.5) * 2.4;
        let away = (x - bolt).abs();
        let light = if away < 0.8 {
            1.0
        } else {
            0.75 * (1.0 - away / (self.width * 0.6))
        };
        below.toward(flash.colour, light.max(0.0) * strength.max(0.0))
    }

    fn fireworks(&self, x: f32, y: f32) -> Colour {
        let (ground, colours) = split(self.effect);
        let reach = (self.width * self.size() / 4.0).max(1.5);
        let mut most = 0.0;
        let mut colour = ground;
        for slot in 0..BURSTS {
            let turns = self.turns + f64::from(slot) / f64::from(BURSTS);
            let round = (turns as u32).wrapping_mul(BURSTS).wrapping_add(slot);
            let age = turns.fract() as f32;
            let from_x = (chance(round, 31) - 0.5) * self.width;
            let from_y = (chance(round, 32) - 0.5) * self.height;
            // Fast at first, then it hangs and fades.
            let ring = reach * (1.0 - (1.0 - age).powi(3));
            let away = (x - from_x).hypot(y - from_y);
            let light = if away > ring {
                1.0 - (away - ring)
            } else {
                1.0 - (ring - away) / (reach * 0.8)
            };
            let light = light.clamp(0.0, 1.0) * (1.0 - age).powf(1.2);
            if light > most {
                most = light;
                colour = pick(colours, round, 33);
            }
        }
        ground.toward(colour, most)
    }

    fn scanner(&self, x: f32, y: f32) -> Colour {
        let (sin, cos) = (f32::from(self.effect.angle) * PI / 180.0).sin_cos();
        let half = (self.width / 2.0 * cos.abs() + self.height / 2.0 * sin.abs()).max(0.5);
        let place = (0.5 + (x * cos + y * sin) / (2.0 * half)).clamp(0.0, 1.0);
        let turn = self.turns.fract() as f32;
        // The bar crosses each key twice a round, going and coming back: how long ago, last?
        let since = |crossed: f32| (turn - crossed).rem_euclid(1.0);
        let ago = since(place / 2.0).min(since(1.0 - place / 2.0));
        self.effect.sample(1.0 - ago * 2.0 / self.size())
    }
}

/// Bulbs on a string: neighbours differ, and one group in three is bright at a time.
pub(super) fn bulbs(effect: &Effect, x: f32, y: f32, turns: f64) -> Colour {
    let bulb = ((x + 64.0).round() as usize) + 2 * ((y + 64.0).round() as usize);
    let colour = effect.stops[bulb % effect.stops.len()].colour;
    let light = shine(turns + (bulb % 3) as f64 / 3.0);
    Colour::BLACK.toward(colour, 0.22 + 0.78 * light)
}

/// The background, and the colours of what crosses it: the background's own when it is alone.
fn split(effect: &Effect) -> (Colour, &[Stop]) {
    match effect.stops.as_slice() {
        [only] => (Colour::BLACK, std::slice::from_ref(only)),
        [ground, others @ ..] => (ground.colour, others),
        [] => (Colour::BLACK, &[]),
    }
}

fn pick(colours: &[Stop], round: u32, salt: u32) -> Colour {
    let one = chance(round, salt ^ 0x5A5A) * colours.len() as f32;
    colours
        .get((one as usize).min(colours.len().saturating_sub(1)))
        .map_or(Colour::BLACK, |stop| stop.colour)
}

/// A number from 0 to 1 that changes smoothly with each of the three.
fn noise(x: f64, y: f64, z: f64, salt: u32) -> f32 {
    let cell = |value: f64| (value.floor() as i64 as u32, smooth(value.rem_euclid(1.0) as f32));
    let ((x, right), (y, down), (z, later)) = (cell(x), cell(y), cell(z));
    let corner = |dx: u32, dy: u32, dz: u32| {
        let row = y.wrapping_add(dy).wrapping_mul(0x01F1_23BB) ^ z.wrapping_add(dz).wrapping_mul(0x05D5_8B35);
        chance(x.wrapping_add(dx), row ^ salt)
    };
    let mix = |from: f32, to: f32, share: f32| from + (to - from) * share;
    let plane = |dz| {
        mix(
            mix(corner(0, 0, dz), corner(1, 0, dz), right),
            mix(corner(0, 1, dz), corner(1, 1, dz), right),
            down,
        )
    };
    mix(plane(0), plane(1), later)
}

fn smooth(share: f32) -> f32 {
    share * share * (3.0 - 2.0 * share)
}
/// When the lightning of round `round` strikes, as a part of that round.
fn strikes_at(round: u32, period_ms: f32) -> f32 {
    chance(round, 21) * (1.0 - FLASH_MS / period_ms).max(0.0)
}

/// When the first lightning of a storm shows best, in milliseconds.
pub(super) fn first_strike_ms(period_ms: u32) -> u64 {
    let period = period_ms as f32;
    (strikes_at(0, period) * period + FLASH_MS / 50.0) as u64
}
