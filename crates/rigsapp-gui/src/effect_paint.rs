//! What a lighting effect looks like, as a small moving picture: silk for a wave, flames for a
//! fire, real keys for what a press does. Every pixel is worked out by itself, from where it is and
//! when: no file, nothing kept. No I/O.

use std::f32::consts::{PI, TAU};

type Rgb = [f32; 3];

/// What is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Off,
    Steady,
    Gradient,
    Breathing,
    Fade,
    Wave,
    Circle,
    Spiral,
    Wheel,
    Comet,
    Stars,
    /// Small squares, each of its own colour for a while.
    Keys,
    Spectrum,
    Mirror,
    Fire,
    Smoke,
    Storm,
    Rain,
    Fireworks,
    Bulbs,
    Scanner,
    Snake,
    Flash,
    /// A pressed key: alone, with its halo, with its row, with a ripple.
    Key,
    Halo,
    Row,
    Ripple,
}

pub struct Paint {
    pub kind: Kind,
    /// Where each colour is, from 0 to 1, in order; at least one.
    pub stops: Vec<(f32, [u8; 3])>,
    /// One round, in seconds.
    pub period: f32,
    /// The way it goes, in degrees.
    pub angle: f32,
    pub reverse: bool,
}

const NIGHT: Rgb = [0.035, 0.038, 0.06];
const WHITE: Rgb = [1.0; 3];

impl Paint {
    /// `width` by `height` pixels, `time` seconds after it began.
    pub fn picture(&self, width: usize, height: usize, time: f32) -> Vec<[u8; 3]> {
        let tall = height.max(1) as f32;
        let place = Place {
            wide: width as f32 / tall,
            soft: 1.4 / tall,
            time,
            turn: self.turn(time),
        };
        let scene = self.scene(&place);
        let mut picture = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let (x, y) = ((x as f32 + 0.5) / tall, (y as f32 + 0.5) / tall);
                picture.push(scene(x, y).map(|part| (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
            }
        }
        picture
    }

    /// How many rounds are done.
    fn turn(&self, time: f32) -> f32 {
        let turn = time / self.period.max(0.3);
        if self.reverse { -turn } else { turn }
    }

    /// Its colour at `at`, the last one before the first one again.
    fn around(&self, at: f32) -> Rgb {
        let at = at.rem_euclid(1.0);
        let next = self.stops.iter().position(|stop| stop.0 > at);
        let (from, to) = match next {
            Some(0) | None => (self.stops[self.stops.len() - 1], self.stops[0]),
            Some(next) => (self.stops[next - 1], self.stops[next]),
        };
        let gap = (to.0 - from.0).rem_euclid(1.0);
        let part = if gap == 0.0 {
            0.0
        } else {
            (at - from.0).rem_euclid(1.0) / gap
        };
        mix(rgb(from.1), rgb(to.1), part)
    }

    /// Its colour at `at`, from the first to the last.
    fn along(&self, at: f32) -> Rgb {
        let at = at.clamp(self.stops[0].0, self.stops[self.stops.len() - 1].0);
        for pair in self.stops.windows(2) {
            if at <= pair[1].0 {
                let gap = (pair[1].0 - pair[0].0).max(0.001);
                return mix(rgb(pair[0].1), rgb(pair[1].1), (at - pair[0].0) / gap);
            }
        }
        rgb(self.stops[self.stops.len() - 1].1)
    }

    /// One of its colours, but the first, which is behind, when there are several.
    fn bright(&self, number: usize) -> Rgb {
        let behind = usize::from(self.stops.len() > 1);
        rgb(self.stops[behind + number % (self.stops.len() - behind)].1)
    }

    fn scene<'a>(&'a self, place: &Place) -> Box<dyn Fn(f32, f32) -> Rgb + 'a> {
        let &Place { wide, soft, time, turn } = place;
        let middle = wide / 2.0;
        let first = rgb(self.stops[0].1);
        match self.kind {
            Kind::Off => Box::new(move |x, y| {
                let far = (x - middle).hypot(y - 0.5);
                let ring = 1.0 - step(soft, 0.02 + soft, (far - 0.24).abs());
                let sheen = glow((x - middle + 0.08).hypot(y - 0.4), 0.16) * 0.06;
                add(NIGHT, WHITE, ring * 0.13 + sheen)
            }),
            Kind::Steady => Box::new(move |x, y| {
                // Lit from above, as a wall by a lamp.
                let light = 0.5 + 0.5 * glow((x - middle) / wide * 2.0, 0.9) * (1.0 - 0.45 * y);
                let lamp = glow((x - middle).hypot((y + 0.05) * 1.6), 0.4) * 0.3;
                add(scale(first, light), mix(first, WHITE, 0.6), lamp)
            }),
            Kind::Gradient => Box::new(move |x, y| {
                let (dx, dy) = way(self.angle);
                self.along(0.5 + (x - middle) / wide * dx + (y - 0.5) * (dy + 0.12 * dx))
            }),
            Kind::Breathing => {
                // A round for each colour.
                let colour = rgb(self.stops[(turn.abs() as usize) % self.stops.len()].1);
                let breath = 0.5 - 0.5 * (turn.abs().fract() * TAU).cos();
                let size = 0.17 + 0.12 * breath;
                Box::new(move |x, y| {
                    let far = (x - middle).hypot(y - 0.5);
                    let halo = glow(far, 0.3 + 0.55 * breath) * (0.12 + 0.75 * breath);
                    let ball = 1.0 - step(size - soft, size + soft, far);
                    let sheen = glow((x - middle + 0.07).hypot(y - 0.42), 0.13);
                    let lit = scale(colour, 0.28 + 0.72 * breath);
                    let lit = add(lit, WHITE, sheen * (0.12 + 0.6 * breath));
                    mix(add(NIGHT, colour, halo), lit, ball)
                })
            }
            // Every colour in turn, on the same silk.
            Kind::Fade => Box::new(move |x, y| {
                let colour = self.around(turn + (x / wide - 0.5) * 0.42 + (y - 0.5) * 0.08);
                silk(colour, x, y, time * 0.5)
            }),
            Kind::Wave => {
                let (dx, dy) = way(self.angle);
                let long = if dy.abs() > 0.5 { 1.6 } else { wide.max(1.0) * 1.35 };
                // Plain colours, leaning a little: what the keys show, side by side.
                Box::new(move |x, y| self.around((x * dx + y * dy + 0.22 * y * dx) / long - turn))
            }
            Kind::Keys => Box::new(move |x, y| {
                let place = (x * 7.0).floor() * 7.0 + (y * 7.0).floor() * 31.0;
                let own = time * 1.6 + hash(place, 1.0) * 9.0;
                let colour = self.bright((hash(place, own.floor() + 3.0) * 97.0) as usize);
                scale(colour, 1.0 - own.fract() * 0.75)
            }),
            Kind::Circle => Box::new(move |x, y| {
                let far = (x - middle).hypot(y - 0.5);
                let wave = far * 0.85 - turn;
                let light = 0.6 + 0.4 * (far * 17.0 - turn * TAU * 1.7).sin();
                let colour = scale(self.around(wave), light);
                add(colour, mix(self.around(-turn), WHITE, 0.6), glow(far, 0.13))
            }),
            Kind::Spiral => Box::new(move |x, y| {
                let (x, y) = (x - middle, y - 0.5);
                let far = x.hypot(y).max(0.004);
                let around = y.atan2(x) / TAU;
                let arms = around * 2.0 - far.ln() * 0.75;
                let light = 0.5 + 0.5 * ((arms - turn * 2.0) * TAU).sin();
                let colour = scale(
                    self.around(around - far.ln() * 0.35 - turn),
                    0.12 + 0.95 * light * light,
                );
                add(colour, WHITE, glow(far, 0.1) * 0.85)
            }),
            Kind::Wheel => Box::new(move |x, y| {
                let (x, y) = (x - middle, y - 0.5);
                let far = x.hypot(y);
                let around = y.atan2(x) / TAU;
                let light = 0.78 + 0.22 * ((around - turn) * TAU * 3.0).cos();
                let colour = scale(
                    self.around(around - turn),
                    light * step(0.0, 0.3, far).mul_add(0.7, 0.3),
                );
                add(colour, WHITE, glow(far, 0.12) * 0.9)
            }),
            Kind::Comet => {
                let (from, to) = (-0.35, wide + 1.1);
                let head = from + (to - from) * turn.rem_euclid(1.0);
                let colour = self.brightest();
                Box::new(move |x, y| {
                    let line = 0.36 + 0.3 * (x / wide);
                    let behind = head - x;
                    let near = (y - line).abs();
                    let mut out = sky(x, y, time);
                    if behind > 0.0 {
                        let left = (1.0 - behind / 1.5).max(0.0) * step(0.0, 0.22, behind);
                        out = add(out, colour, glow(near, 0.03 + 0.13 * left) * left * left * 0.9);
                        out = add(out, WHITE, glow(near, 0.028 * left + 0.004) * left);
                    }
                    let far = behind.hypot(y - line);
                    out = add(out, colour, glow(far, 0.26) * 0.8);
                    add(out, WHITE, glow(far, 0.075) * 1.2)
                })
            }
            Kind::Stars => {
                let stars: Vec<_> = (0..(wide * 9.0) as usize + 6)
                    .map(|star| {
                        let own = turn.abs() * 0.6 + hash(star as f32, 3.0);
                        let round = own.floor();
                        let seed = star as f32 + round * 37.0;
                        let light = (own.fract() * PI).sin().powi(2);
                        let size = 0.05 + 0.11 * hash(seed, 9.0);
                        let colour = self.bright((hash(seed, 5.0) * 97.0) as usize);
                        (
                            hash(seed, 1.0) * wide,
                            0.08 + 0.84 * hash(seed, 2.0),
                            size,
                            light,
                            colour,
                        )
                    })
                    .collect();
                let behind = mix(NIGHT, first, 0.35);
                Box::new(move |x, y| {
                    let mut out = scale(behind, 1.1 - 0.5 * y);
                    for &(sx, sy, size, light, colour) in &stars {
                        let (dx, dy) = ((x - sx).abs(), (y - sy).abs());
                        if dx > size * 3.0 || dy > size * 3.0 {
                            continue;
                        }
                        // Four thin rays around a round heart.
                        let rays = glow(dx, size * 0.1) * glow(dy, size) + glow(dy, size * 0.1) * glow(dx, size);
                        let heart = glow(dx.hypot(dy), size * 0.32);
                        out = add(out, colour, (glow(dx.hypot(dy), size) * 0.55 + rays) * light);
                        out = add(out, WHITE, (heart + rays * 0.35) * light);
                    }
                    out
                })
            }
            Kind::Spectrum => {
                let count = ((wide * 5.0) as usize).max(5);
                let step_x = wide / count as f32;
                let bars: Vec<f32> = (0..count)
                    .map(|bar| {
                        let at = bar as f32;
                        let beat = 0.5 + 0.5 * (time * 5.2).sin().max(0.0);
                        let wave = 0.5 + 0.28 * (time * 3.1 + at * 0.9).sin() + 0.22 * (time * 4.7 - at * 1.7).sin();
                        let bass = 1.0 - 0.45 * at / count as f32;
                        (0.1 + 0.72 * wave * bass * (0.62 + 0.38 * beat)).clamp(0.07, 0.84)
                    })
                    .collect();
                Box::new(move |x, y| {
                    let bar = ((x / step_x) as usize).min(count - 1);
                    let across = (x - (bar as f32 + 0.5) * step_x).abs();
                    let up = 0.92 - y;
                    let high = bars[bar];
                    let half = step_x * 0.32;
                    let colour = self.along((up / 0.84).clamp(0.0, 1.0));
                    let out = add(NIGHT, self.along(0.0), 0.12 * y);
                    // Rounded at both ends.
                    let over = (up - high + half).max(half - up).max(0.0);
                    let inside = 1.0 - step(half - soft, half + soft, across.hypot(over));
                    let halo = glow(across.hypot(over), step_x * 0.75) * 0.35;
                    let light = 0.75 + 0.35 * glow(across, half * 0.5);
                    mix(add(out, colour, halo), scale(colour, light), inside)
                })
            }
            Kind::Mirror => Box::new(move |x, y| {
                let (half_x, half_y) = (0.58_f32.min(wide * 0.4), 0.3);
                let (x, y) = (x - middle, y - 0.46);
                let out = rounded(x, y, half_x, half_y, 0.04);
                // The light around it is that of the nearest edge.
                let edge = show(
                    x.clamp(-half_x, half_x) / half_x,
                    y.clamp(-half_y, half_y) / half_y,
                    time,
                );
                let wall = add(NIGHT, edge, (-out.max(0.0) * 5.5).exp() * 0.85);
                let foot = 1.0 - step(0.0, soft, rounded(x, y - 0.4, 0.16, 0.018, 0.018));
                let wall = mix(
                    wall,
                    [0.02; 3],
                    foot.max(1.0 - step(0.0, soft, rounded(x, y - 0.35, 0.03, 0.05, 0.0))),
                );
                let frame = mix(wall, [0.015; 3], 1.0 - step(0.022, 0.022 + soft, out));
                mix(frame, show(x / half_x, y / half_y, time), 1.0 - step(-soft, 0.0, out))
            }),
            Kind::Fire => {
                let burn = time * 1.25;
                Box::new(move |x, y| {
                    let up = 1.0 - y;
                    let sway = 0.13 * (up * 5.0 - burn * 3.0 + x * 1.5).sin() * up;
                    let big = cloud((x + sway) * 2.6, y * 1.7 + burn * 1.5);
                    let small = noise((x + sway) * 9.0, y * 5.0 + burn * 4.2);
                    let heat = 1.22 - up * 1.45 + (big - 0.5) * 1.5 + (small - 0.5) * 0.28;
                    let heat = heat.clamp(0.0, 1.0);
                    let mut out = self.along(heat * heat * (3.0 - 2.0 * heat));
                    // Sparks.
                    let (cx, rise) = ((x * 5.0).floor(), burn * 0.55);
                    let own = hash(cx, 4.0);
                    let sy = 1.0 - (rise + own).fract() * 1.1;
                    let sx = (cx + 0.5 + 0.3 * (burn * 3.0 + own * 9.0).sin()) / 5.0;
                    let spark = glow((x - sx).hypot(y - sy), 0.022) * step(0.1, 0.5, sy);
                    out = add(out, self.along(1.0), spark);
                    out
                })
            }
            Kind::Smoke => {
                let drift = time * 0.16;
                Box::new(move |x, y| {
                    let bend = cloud(x * 1.3 + drift, y * 1.5 - drift * 0.7);
                    let thick = cloud(x * 1.5 + bend * 1.9 - drift, y * 1.9 + bend * 1.5 + drift * 1.3);
                    let at = step(0.22, 0.8, thick);
                    scale(self.along(at), 0.78 + 0.5 * (bend - 0.3))
                })
            }
            Kind::Storm => {
                // It strikes twice, then the dark; a still picture is taken while it does.
                let round = (time / 1.9).floor();
                let since = time - round * 1.9;
                let flash = (-since * 3.2)
                    .exp()
                    .max(0.85 * (-(since - 0.24).max(0.0) * 4.5).exp() * step(0.2, 0.25, since));
                let strike = wide * (0.28 + 0.44 * hash(round, 7.0));
                let last = self.along(1.0);
                let bolt = move |y: f32| {
                    let kink = |size: f32, seed: f32| {
                        let at = y * size;
                        let part = at.fract();
                        let (one, two) = (
                            hash(at.floor() + round * 13.0, seed),
                            hash(at.floor() + 1.0 + round * 13.0, seed),
                        );
                        one + (two - one) * part - 0.5
                    };
                    strike + kink(4.5, 1.0) * 0.42 + kink(11.0, 2.0) * 0.12 - y * 0.12
                };
                Box::new(move |x, y| {
                    let thick = cloud(x * 1.5 + time * 0.1, y * 2.6);
                    let near = glow(x - strike, 0.9);
                    let dark = self.along(0.75 * step(0.2, 0.9, thick) * (1.0 - 0.55 * y));
                    let mut out = add(dark, last, flash * near * (0.12 + 0.38 * thick) * (1.0 - 0.4 * y));
                    let side = (x - bolt(y)).abs();
                    out = add(out, last, glow(side, 0.12) * flash * 0.7);
                    out = add(
                        out,
                        WHITE,
                        (1.0 - step(0.012, 0.012 + soft * 1.5, side * 0.8)) * flash.sqrt(),
                    );
                    // A branch of it.
                    if y > 0.42 {
                        let side = (x - bolt(0.42) - (y - 0.42) * 0.9 - (bolt(y) - bolt(0.42)) * 0.5).abs();
                        out = add(
                            out,
                            last,
                            (glow(side, 0.05) * 0.6 + glow(side, 0.012)) * flash * (1.0 - (y - 0.42) * 1.9).max(0.0),
                        );
                    }
                    let drop = streak(x + y * 0.22, y, time * 2.6, 13.0);
                    add(out, mix(last, WHITE, 0.4), drop * 0.2)
                })
            }
            Kind::Rain => {
                let fall = time * 1.15;
                let behind = if self.stops.len() > 1 {
                    mix(NIGHT, first, 0.7)
                } else {
                    NIGHT
                };
                Box::new(move |x, y| {
                    let mut out = scale(behind, 1.35 - 0.6 * y);
                    for (layer, (many, light)) in [(15.0, 0.35), (8.0, 1.0)].into_iter().enumerate() {
                        let cell = (x * many).floor();
                        let own = hash(cell, layer as f32 + 3.0);
                        let colour = self.bright((own * 91.0) as usize);
                        let speed = 0.75 + 0.5 * hash(cell, 8.0);
                        let head = (fall * speed + own).fract() * 1.55;
                        let across = (x * many - cell - 0.5).abs() / many;
                        let behind = head - y;
                        let floor = 0.9;
                        if behind > 0.0 && y < floor {
                            let left = (1.0 - behind / 0.5).max(0.0);
                            out = add(out, colour, glow(across, 0.011 + 0.012 * left) * left * light);
                            out = add(out, WHITE, glow(across.hypot(behind * 0.45), 0.02) * light * 0.9);
                        }
                        // Where it falls, rings on the water.
                        let since = head - floor;
                        if since > 0.0 && layer == 1 {
                            let (dx, dy) = (x - (cell + 0.5) / many, (y - floor - 0.02) * 3.2);
                            let ring = (dx.hypot(dy) - since * 0.28).abs();
                            out = add(out, colour, glow(ring, 0.022) * (1.0 - since / 0.55).max(0.0) * 0.8);
                        }
                    }
                    out
                })
            }
            Kind::Fireworks => {
                let bursts: Vec<_> = (0..3)
                    .map(|burst| {
                        let own = turn.abs() * 0.7 + burst as f32 * 0.36;
                        let seed = own.floor() * 3.0 + burst as f32;
                        let centre = wide * ((burst as f32 + 0.25 + 0.5 * hash(seed, 1.0)) / 3.0);
                        let colour = self.bright(seed as usize);
                        (
                            own.fract(),
                            centre,
                            0.3 + 0.22 * hash(seed, 2.0),
                            colour,
                            hash(seed, 3.0),
                        )
                    })
                    .collect();
                Box::new(move |x, y| {
                    let mut out = scale(sky(x, y, time), 0.8);
                    for &(age, cx, cy, colour, spin) in &bursts {
                        let light = (1.0 - age).powf(1.2);
                        let reach = 0.5 * (1.0 - (1.0 - age).powi(3));
                        let (dx, dy) = (x - cx, y - cy - age * age * 0.12);
                        let far = dx.hypot(dy);
                        if far > 0.75 {
                            continue;
                        }
                        out = add(out, colour, glow(far, 0.35) * light * 0.28);
                        for (many, share) in [(16.0, 1.0), (10.0, 0.58)] {
                            let ray = (dy.atan2(dx) / TAU + spin) * many;
                            let off = (ray - ray.round()).abs() / many * TAU * far;
                            let end = reach * share;
                            let tail = if far < end { (far / end).powi(2) } else { 0.0 };
                            let tip = off.hypot(far - end);
                            out = add(out, colour, (glow(off, 0.013) * tail + glow(tip, 0.045) * 0.8) * light);
                            out = add(out, WHITE, glow(tip, 0.018) * light);
                        }
                    }
                    out
                })
            }
            Kind::Bulbs => {
                let count = ((wide * 1.9) as usize).max(3);
                let cord = move |x: f32| 0.13 + 0.25 * (1.0 - (2.0 * x / wide - 1.0).powi(2));
                let bulbs: Vec<_> = (0..count)
                    .map(|bulb| {
                        let x = wide * (bulb as f32 + 0.5) / count as f32;
                        let light = 0.5 + 0.5 * ((turn * 0.5 + bulb as f32 * 0.38) * TAU).sin();
                        let colour = rgb(self.stops[bulb % self.stops.len()].1);
                        (x, cord(x), 0.3 + 0.7 * step(0.1, 0.7, light), colour)
                    })
                    .collect();
                Box::new(move |x, y| {
                    let mut out = NIGHT;
                    for &(bx, by, light, colour) in &bulbs {
                        out = add(out, colour, glow((x - bx).hypot(y - by - 0.24), 0.36) * light * 0.75);
                    }
                    out = mix([0.01; 3], out, step(0.008, 0.008 + soft, (y - cord(x)).abs() * 0.9));
                    for &(bx, by, light, colour) in &bulbs {
                        let (dx, dy) = (x - bx, y - by);
                        out = mix(
                            [0.01; 3],
                            out,
                            step(0.0, soft, rounded(dx, dy - 0.05, 0.04, 0.055, 0.01)),
                        );
                        // Narrow at its cap, round below.
                        let half = 0.115 * (1.0 - 0.52 * step(0.14, 0.0, dy - 0.09));
                        let inside = 1.0
                            - step(
                                1.0 - soft * 8.0,
                                1.0 + soft * 2.0,
                                (dx / half).hypot((dy - 0.24) / 0.16),
                            );
                        let heart = glow(dx.hypot((dy - 0.25) * 0.75), 0.065);
                        let glass = add(scale(colour, 0.4 + 0.6 * light), WHITE, heart * light * 0.9);
                        out = mix(out, glass, inside);
                    }
                    out
                })
            }
            Kind::Scanner => {
                let swing = 0.5 - 0.5 * (turn * TAU).cos();
                let goes = (turn * TAU).sin();
                let at = wide * (0.12 + 0.76 * swing);
                let colour = self.brightest();
                let base = mix(NIGHT, first, 0.6);
                Box::new(move |x, y| {
                    let bar = rounded(x - middle, y - 0.5, wide * 0.42, 0.075, 0.075);
                    let behind = (at - x) * goes.signum();
                    let tail = if behind > 0.0 {
                        (-behind * 2.6).exp() * goes.abs()
                    } else {
                        0.0
                    };
                    let far = x - at;
                    let mut out = add(base, colour, glow(far.hypot((y - 0.5) * 1.3), 0.5) * 0.65);
                    let lit = add(scale(colour, 0.16 + 0.75 * tail), colour, glow(far, 0.2));
                    let lit = add(lit, WHITE, glow(far, 0.09) * 0.95);
                    out = mix(out, lit, 1.0 - step(-soft, soft, bar));
                    add(out, colour, glow(far, 0.7) * glow(y - 0.5, 0.02) * 0.6)
                })
            }
            Kind::Snake => {
                let rows = 3.0;
                let long = wide * rows;
                let head = (time * 1.5).rem_euclid(long + 1.6);
                Box::new(move |x, y| {
                    let mut out = NIGHT;
                    for row in 0..rows as i32 {
                        let along = row as f32 * wide + if row % 2 == 0 { x } else { wide - x };
                        let off = y - (row as f32 + 0.5) / rows;
                        let groove = 1.0 - step(0.05, 0.05 + soft, off.abs());
                        out = add(out, WHITE, groove * 0.05);
                        let behind = head - along;
                        let tail = (1.0 - behind / 1.6).clamp(0.0, 1.0) * step(0.0, 0.06, behind);
                        out = add(out, first, glow(off, 0.13) * tail * 0.6);
                        out = mix(out, first, groove * tail);
                        let far = behind.hypot(off);
                        out = add(add(out, first, glow(far, 0.2)), WHITE, glow(far, 0.075));
                    }
                    out
                })
            }
            Kind::Flash => {
                let light = if time.fract() < 0.5 { 1.0 } else { 0.1 };
                Box::new(move |x, y| {
                    let (dx, dy) = (x - middle, y - 0.5);
                    let far = dx.hypot(dy);
                    let ray = (dy.atan2(dx) / TAU * 14.0).rem_euclid(1.0) - 0.5;
                    let rays = step(0.27, 0.13, ray.abs()) * step(0.17, 0.24, far) * step(1.0, 0.25, far);
                    let out = add(NIGHT, first, (glow(far, 0.55) * 0.6 + rays * 0.65) * light);
                    let ball = step(0.16 + soft, 0.16 - soft, far);
                    mix(out, mix(scale(first, 0.25), mix(first, WHITE, 0.75), light), ball)
                })
            }
            Kind::Key | Kind::Halo | Kind::Row | Kind::Ripple => self.keys(place),
        }
    }

    /// The one that stands out.
    fn brightest(&self) -> Rgb {
        let light = |colour: &Rgb| colour.iter().sum::<f32>();
        self.stops
            .iter()
            .map(|stop| rgb(stop.1))
            .max_by(|one, other| light(one).total_cmp(&light(other)))
            .unwrap_or(WHITE)
    }

    /// A few keys as they are, one of them pressed.
    fn keys<'a>(&'a self, &Place { wide, soft, time, .. }: &Place) -> Box<dyn Fn(f32, f32) -> Rgb + 'a> {
        let colour = rgb(self.stops[0].1);
        let age = time.rem_euclid(1.5);
        let down = step(0.0, 0.05, age) * step(0.42, 0.28, age);
        let fading = (1.0 - (age - 0.3).max(0.0) / 0.9).clamp(0.0, 1.0);
        let (kind, side) = (self.kind, if self.kind == Kind::Key { 0.66 } else { 0.42 });
        let middle = wide / 2.0;
        // How lit a place is, in keys from the pressed one.
        let light_at = move |x: f32, y: f32, pressed: bool| match kind {
            _ if pressed && kind != Kind::Ripple => fading,
            Kind::Key => glow(rounded(x, y, 0.4, 0.4, 0.1).max(0.0), 0.3) * fading,
            Kind::Halo => glow(x.hypot(y), 1.15) * fading,
            Kind::Row => glow(x.abs() - age * 5.0, 0.9) * glow(y, 0.6),
            _ => glow(x.hypot(y) - age * 3.4, 0.62) * (1.0 - age / 1.5).max(0.0).sqrt(),
        };
        Box::new(move |x, y| {
            let (px, py) = ((x - middle) / side, (y - 0.5) / side);
            // Each row a little further, as on a keyboard; the pressed one is in the middle.
            let row = py.round();
            let column = (px - row * 0.28).round();
            let (cx, cy) = (column + row * 0.28, row);
            let pressed = row == 0.0 && column == 0.0;
            let light = light_at(cx, cy, pressed);
            let sunk = if pressed { down * 0.05 } else { 0.0 };
            let (dx, dy) = (px - cx, py - cy - sunk);
            let shell = rounded(dx, dy, 0.43 - sunk * 0.4, 0.43 - sunk * 0.4, 0.09);
            let top = rounded(dx, dy + 0.045, 0.33 - sunk * 0.4, 0.32 - sunk * 0.4, 0.08);
            let soft = soft / side;
            // Its light comes out from under it.
            let under = add([0.02, 0.021, 0.03], colour, light_at(px, py, false) * 0.9);
            let own = if kind == Kind::Key && !pressed { 0.0 } else { light };
            let body = add([0.085, 0.09, 0.115], colour, own * 0.42);
            let face = scale([0.16, 0.17, 0.205], 1.12 - 0.5 * (dy + 0.4));
            let face = add(
                add(face, colour, own * 0.85),
                WHITE,
                own * 0.3 * glow(dx.hypot(dy + 0.045), 0.3),
            );
            let out = mix(under, body, step(soft, -soft, shell));
            mix(out, face, step(soft, -soft, top))
        })
    }
}

/// `x` goes from 0 to `wide`, `y` from 0 to 1, down.
struct Place {
    wide: f32,
    /// About a pixel: how soft an edge is.
    soft: f32,
    time: f32,
    turn: f32,
}

fn rgb(colour: [u8; 3]) -> Rgb {
    colour.map(|part| f32::from(part) / 255.0)
}

fn mix(from: Rgb, to: Rgb, part: f32) -> Rgb {
    std::array::from_fn(|at| from[at] + (to[at] - from[at]) * part)
}

fn scale(colour: Rgb, by: f32) -> Rgb {
    colour.map(|part| part * by)
}

/// Light over what is there: it never burns out into another hue.
fn add(under: Rgb, light: Rgb, much: f32) -> Rgb {
    let much = much.max(0.0);
    std::array::from_fn(|at| 1.0 - (1.0 - under[at]) * (1.0 - (light[at] * much).min(1.0)))
}

/// 1 on it, nearly nothing at twice `size`.
fn glow(far: f32, size: f32) -> f32 {
    let far = far / size;
    if far.abs() > 3.0 { 0.0 } else { (-far * far).exp() }
}

/// From 0 at `from` to 1 at `to`, smoothly, either way.
fn step(from: f32, to: f32, at: f32) -> f32 {
    let part = ((at - from) / (to - from)).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

fn way(degrees: f32) -> (f32, f32) {
    let (down, across) = degrees.to_radians().sin_cos();
    (across, down)
}

/// How far out of a rounded rectangle around 0; below 0 inside.
fn rounded(x: f32, y: f32, half_x: f32, half_y: f32, radius: f32) -> f32 {
    let (x, y) = (x.abs() - half_x + radius, y.abs() - half_y + radius);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

fn hash(x: f32, y: f32) -> f32 {
    let mixed = (x as i32).wrapping_mul(374_761_393) ^ (y as i32).wrapping_mul(668_265_263);
    let mixed = (mixed ^ (mixed >> 13)).wrapping_mul(1_274_126_177);
    ((mixed ^ (mixed >> 16)) & 0xFFFF) as f32 / 65_535.0
}

/// Smooth chance, 0 to 1.
fn noise(x: f32, y: f32) -> f32 {
    let (left, top) = (x.floor(), y.floor());
    let (across, down) = (step(0.0, 1.0, x - left), step(0.0, 1.0, y - top));
    let row = |y: f32| {
        let (one, two) = (hash(left, y), hash(left + 1.0, y));
        one + (two - one) * across
    };
    let (one, two) = (row(top), row(top + 1.0));
    one + (two - one) * down
}

/// Chance with details in it, 0 to 1.
fn cloud(x: f32, y: f32) -> f32 {
    noise(x, y) * 0.54 + noise(x * 2.1 + 7.3, y * 2.1 + 3.1) * 0.29 + noise(x * 4.3 + 1.7, y * 4.3 + 9.2) * 0.17
}

/// Cloth in this colour, its folds moving.
fn silk(colour: Rgb, x: f32, y: f32, time: f32) -> Rgb {
    let bend = y * 7.5 + (x * 2.1 + time).sin() * 1.5 + x * 1.4 + (x * 4.7 - time * 1.3 + y * 3.0).sin() * 0.45;
    let fold = 0.5 + 0.5 * bend.sin();
    let lit = scale(colour, 0.55 + 0.5 * fold);
    // No sheen where there is no light.
    let bright = colour.into_iter().fold(0.0, f32::max);
    add(lit, WHITE, fold.powi(9) * 0.42 * bright)
}

fn sky(x: f32, y: f32, time: f32) -> Rgb {
    let (across, down) = ((x * 9.0).floor(), (y * 9.0).floor());
    let seed = across + down * 57.0;
    let (sx, sy) = ((across + hash(seed, 1.0)) / 9.0, (down + hash(seed, 2.0)) / 9.0);
    let blink = 0.55 + 0.45 * (time * 2.0 + hash(seed, 4.0) * TAU).sin();
    let light = if hash(seed, 3.0) < 0.35 { blink * 0.7 } else { 0.0 };
    add(
        scale(NIGHT, 1.5 - y * 0.6),
        WHITE,
        glow((x - sx).hypot(y - sy), 0.016) * light,
    )
}

/// A drop falling, thin and long.
fn streak(x: f32, y: f32, fall: f32, many: f32) -> f32 {
    let cell = (x * many).floor();
    let head = (fall * (0.8 + 0.4 * hash(cell, 8.0)) + hash(cell, 5.0)).fract() * 1.4;
    let behind = head - y;
    if (0.0..0.22).contains(&behind) {
        glow((x * many - cell - 0.5) / many, 0.008) * (1.0 - behind / 0.22)
    } else {
        0.0
    }
}

/// What the screen of `Mirror` shows: an evening by the sea. From -1 to 1 both ways.
fn show(x: f32, y: f32, time: f32) -> Rgb {
    let (day, sun) = (0.5 + 0.5 * (time * 0.7).sin(), (0.55 * (time * 0.45).sin(), -0.02));
    let high = mix([0.24, 0.05, 0.6], [0.05, 0.3, 0.85], day);
    let low = mix([1.0, 0.32, 0.4], [1.0, 0.66, 0.25], day);
    let far = ((x - sun.0) * 1.7).hypot(y - sun.1);
    if y < 0.25 {
        let out = add(
            mix(high, low, step(-1.0, 0.3, y)),
            [1.0, 0.8, 0.5],
            glow(far, 0.6) * 0.5,
        );
        mix(out, [1.0, 0.95, 0.8], step(0.27, 0.23, far))
    } else {
        let wave = 0.5 + 0.5 * (y * 34.0 + (x * 7.0 + time * 2.0).sin() * 1.2).sin();
        let shine = glow(x - sun.0, 0.28 + 0.2 * y) * wave;
        add(
            mix(scale(low, 0.55), scale(high, 0.45), step(0.25, 1.0, y)),
            [1.0, 0.85, 0.6],
            shine * 0.8,
        )
    }
}
