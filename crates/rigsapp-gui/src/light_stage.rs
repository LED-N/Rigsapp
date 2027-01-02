//! The picture of the lights page: the user's devices, lit by their own lights, and the light that
//! runs from the PC to each. It is a single picture: the window then only copies it.
//!
//! What does not move is prepared once per size: the scene without any light, and where each
//! device lights up. A picture is then a few additions a point. No I/O.

use std::f32::consts::TAU;
use std::time::Duration;

use rigsapp_core::light_show::{Canvas, Colour, Effect, Painted, Point, alone};
use rigsapp_core::light_sync::{Look, Pattern};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::rig::{self, Rig};
use crate::scene_art;
use crate::sprites::Unlit;

/// How long between two pictures.
pub const FRAME: Duration = Duration::from_millis(66);

/// How long a light takes to change, and one device after the other to come on.
const EASE: f32 = 0.16;
const APART: f32 = 0.09;
/// The colours of a device: this many across, this many down, and what is between two of them.
const COLUMNS: usize = 24;
const ROWS: usize = 6;
/// What the three colours of a rainbow have at least, in a drawn scene.
const PALE: f32 = 0.34;
/// 1.0 of light.
const ONE: f32 = 256.0;

/// What a device shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub lit: bool,
    pub pattern: Pattern,
    pub colour: Colour,
    pub period_ms: u16,
    /// 0 to 1.
    pub brightness: f32,
    /// Where its left is in a rainbow, and how much of it it shows: all of it for a device, a
    /// part for each of the lamps that share one.
    pub span: (f32, f32),
    /// Instead of the pattern and the colour.
    pub scene: Option<Painted>,
    /// Someone types on it, in a scene.
    pub typed: bool,
    /// A picture of it that does not move.
    pub still: bool,
    /// It plays the scene its own way, with its nearest effect.
    pub alone: bool,
}

impl Shown {
    /// The colour at `across` (0 to 1 of the device), `seconds` after the lights began.
    fn at(&self, across: f32, seconds: f32) -> [f32; 3] {
        let turn = seconds * 1000.0 / f32::from(self.period_ms.max(1));
        let own = self.colour.0.map(|part| f32::from(part) / 255.0);
        match self.pattern {
            Pattern::Fixed => own,
            Pattern::Breathing => own.map(|part| part * (0.5 - 0.5 * (TAU * turn).cos())),
            Pattern::Cycle => wheel(turn),
            Pattern::Wave => wheel(turn - self.span.0 - self.span.1 * across),
        }
        .map(|part| part * self.brightness)
    }

    /// Each of its colours, row by row.
    fn colours(&self, seconds: f32) -> Vec<[f32; 3]> {
        let seconds = if self.still {
            f32::from(self.period_ms) / 2000.0
        } else {
            seconds
        };
        let Some(scene) = &self.scene else {
            let row: Vec<_> = (0..COLUMNS)
                .map(|column| self.at(column as f32 / (COLUMNS - 1) as f32, seconds))
                .collect();
            return row.repeat(ROWS);
        };
        let dim = |colour| Colour::BLACK.toward(colour, self.brightness);
        let time = Duration::from_secs_f32(seconds.max(0.0));
        let period = u32::from(self.period_ms);
        let colours: Vec<Colour> = if self.typed {
            scene_art::keyboard(scene, period, (COLUMNS, ROWS), time, dim)
        } else {
            let size = ((COLUMNS - 1) as f32, (ROWS - 1) as f32);
            let own = self.own_effect(scene).map(|effect| Canvas::new(effect, size));
            let canvas = own.unwrap_or_else(|| scene.canvas(period, dim, size));
            let ms = if self.still {
                canvas.still_ms()
            } else {
                time.as_millis() as u64
            };
            (0..COLUMNS * ROWS)
                .map(|at| {
                    let across = (at % COLUMNS) as f32 / (COLUMNS - 1) as f32;
                    let point = Point {
                        x: (self.span.0 + self.span.1 * across) * (COLUMNS - 1) as f32,
                        y: (at / COLUMNS) as f32,
                    };
                    canvas.at(at, point, ms)
                })
                .collect()
        };
        colours
            .into_iter()
            .map(|colour| colour.0.map(|part| f32::from(part) / 255.0))
            .collect()
    }

    /// What a keyboard that plays the scene by itself shows.
    fn own_effect(&self, scene: &Painted) -> Option<Effect> {
        if !self.alone {
            return None;
        }
        let look = Look {
            pattern: self.pattern,
            colour: self.colour,
            period_ms: self.period_ms,
            brightness: (self.brightness * 100.0).round() as u8,
            scene: Some(*scene),
        };
        alone::drawn(&look.alone()?, self.period_ms.into())
    }

    fn moves(&self) -> bool {
        if self.still {
            return false;
        }
        match &self.scene {
            Some(scene) => (self.typed && scene.press.is_some()) || scene.scene().ground().moves(),
            None => self.pattern != Pattern::Fixed,
        }
    }
}

/// The wheel of colours, at a part of its turn.
fn wheel(turn: f32) -> [f32; 3] {
    let turn = turn.rem_euclid(1.0) * 6.0;
    [0.0, 2.0, 4.0].map(|middle| {
        let far = (turn - middle).abs();
        (2.0 - far.min(6.0 - far)).clamp(0.0, 1.0)
    })
}

/// A device to paint: its left and top in pixels.
pub struct Device {
    pub left: usize,
    pub top: usize,
    pub drawing: Unlit,
    /// Where it lights up, each time its fans turned a little more; empty: it has none.
    pub turns: Vec<SharedPixelBuffer<Rgba8Pixel>>,
}

/// A cable, along which the light of a device runs.
pub struct Cable {
    pub device: usize,
    /// Straight across, then straight down, in pixels.
    pub path: Vec<(f32, f32)>,
    pub thick: f32,
}

struct Lit {
    left: usize,
    top: usize,
    width: usize,
    /// Row by row, 0 to 255: how much each point of it lights up, its glow included.
    mask: Vec<u8>,
    /// See [`Device::turns`].
    turns: Vec<Vec<u8>>,
    turn: usize,
    /// How bright it is now, 0 to 1, and for how long it still waits.
    level: f32,
    wait: f32,
    /// [`COLUMNS`] by [`ROWS`].
    colours: Vec<[f32; 3]>,
}

pub struct Painter {
    width: usize,
    dark: Vec<u8>,
    /// How much each point hides of what is behind the scene, 0 to 255.
    cover: Vec<u8>,
    /// The picture being painted, without what is behind it.
    canvas: Vec<u8>,
    devices: Vec<Lit>,
    /// Two, in turn: the window still holds the last one.
    pictures: [SharedPixelBuffer<Rgba8Pixel>; 2],
    painted: bool,
    cables: Vec<Cable>,
}

impl Painter {
    /// A drawn scene: what it stands on never lights up, and no light is thrown around.
    pub fn new(rig: Rig) -> Self {
        let (width, height) = rig.size;
        let (mut dark, mut cover) = (vec![0; width * height * 3], vec![0; width * height]);
        let mut put = |left: usize, top: usize, picture: &SharedPixelBuffer<Rgba8Pixel>| {
            for (down, row) in picture.as_slice().chunks_exact(picture.width() as usize).enumerate() {
                for (across, pixel) in row.iter().enumerate() {
                    let (x, y) = (left + across, top + down);
                    if pixel.a == 0 || x >= width || y >= height {
                        continue;
                    }
                    let through = 255 - u32::from(pixel.a);
                    let at = y * width + x;
                    let over =
                        |under: u8, own: u8| ((u32::from(under) * through) / 255 + u32::from(own)).min(255) as u8;
                    cover[at] = over(cover[at], pixel.a);
                    for (part, own) in [pixel.r, pixel.g, pixel.b].into_iter().enumerate() {
                        dark[at * 3 + part] = over(dark[at * 3 + part], own);
                    }
                }
            }
        };
        if let Some((left, top, picture)) = &rig.ground {
            put(*left, *top, picture);
        }
        let alpha = |picture: &SharedPixelBuffer<Rgba8Pixel>| picture.as_slice().iter().map(|pixel| pixel.a).collect();
        let mut devices = Vec::new();
        for device in &rig.devices {
            put(device.left, device.top, &device.drawing.picture);
            devices.push(Lit {
                left: device.left,
                top: device.top,
                width: device.drawing.lights.width() as usize,
                mask: alpha(&device.drawing.lights),
                turns: device.turns.iter().map(alpha).collect(),
                turn: 0,
                level: 0.0,
                wait: 0.0,
                colours: vec![[0.0; 3]; COLUMNS * ROWS],
            });
        }
        let blank = || SharedPixelBuffer::new(width as u32, height as u32);
        Self {
            width,
            dark,
            cover,
            canvas: vec![0; width * height * 3],
            devices,
            pictures: [blank(), blank()],
            painted: false,
            cables: rig.cables,
        }
    }

    /// The same devices, drawn at another size: their lights stay as they were.
    pub fn go_on_from(&mut self, before: &Self) {
        for (device, before) in self.devices.iter_mut().zip(&before.devices) {
            (device.level, device.wait) = (before.level, before.wait);
            device.colours.clone_from(&before.colours);
        }
    }

    /// The next picture: `since` the last one, `seconds` after the lights began. `None`:
    /// nothing changed, and nothing will until something else is shown.
    pub fn next(&mut self, shown: &[Shown], seconds: f32, since: f32) -> Option<Image> {
        let ease = 1.0 - (-since / EASE).exp();
        let mut changed = !self.painted;
        // They come on from left to right, once all were off.
        if self.painted
            && self
                .devices
                .iter()
                .all(|device| device.level == 0.0 && device.wait == 0.0)
        {
            let mut order: Vec<usize> = (0..self.devices.len()).collect();
            order.sort_by_key(|&at| self.devices[at].left);
            for (rank, at) in order.into_iter().enumerate() {
                self.devices[at].wait = rank as f32 * APART;
            }
        }
        for (device, shown) in self.devices.iter_mut().zip(shown) {
            if shown.lit && device.wait > 0.0 {
                device.wait = (device.wait - since).max(0.0);
                changed = true;
                continue;
            }
            device.wait = 0.0;
            let target = if shown.lit { 1.0 } else { 0.0 };
            // A device that was off starts in the right colour.
            let ease = if device.level == 0.0 { 1.0 } else { ease };
            changed |= approach(&mut device.level, target, 1.0 - (-since / EASE).exp());
            if device.level > 0.0 {
                // An effect goes on, even at the moment where its colour hardly changes.
                changed |= shown.moves();
                // A flash would be over before it showed.
                let ease = if shown.scene.is_some() { ease.max(0.7) } else { ease };
                let pale = shown.scene.is_none() && matches!(shown.pattern, Pattern::Wave | Pattern::Cycle);
                for (colour, mut target) in device.colours.iter_mut().zip(shown.colours(seconds)) {
                    if pale {
                        target = target.map(|part| PALE * shown.brightness + (0.97 - PALE) * part);
                    }
                    for (part, target) in colour.iter_mut().zip(target) {
                        changed |= approach(part, target, ease);
                    }
                }
            }
        }
        // Its fans turn, lit or not.
        for device in self.devices.iter_mut().filter(|device| !device.turns.is_empty()) {
            let turn = rig::turn(seconds, device.turns.len() + 1);
            changed |= turn != device.turn;
            device.turn = turn;
        }
        changed |= self.cables.iter().any(|cable| self.devices[cable.device].level > 0.0);
        if !changed {
            return None;
        }
        self.paint(seconds);
        self.painted = true;
        Some(Image::from_rgba8_premultiplied(self.pictures[0].clone()))
    }

    fn paint(&mut self, seconds: f32) {
        self.canvas.copy_from_slice(&self.dark);
        let width = self.width;
        let pixels = self.canvas.as_mut_slice();
        for device in self.devices.iter().filter(|device| device.level > 0.0) {
            let colours: Vec<[u32; 3]> = (device.colours.iter())
                .map(|colour| colour.map(|part| (part * device.level * ONE) as u32))
                .collect();
            let mask = match device.turn {
                0 => &device.mask,
                turn => &device.turns[turn - 1],
            };
            let tall = mask.len() / device.width;
            // Where a point is between two colours, in parts of 256.
            let between = |at: usize, points: usize, count: usize| {
                let place = at * (count - 1) * 256 / points.max(2).saturating_sub(1);
                ((place / 256).min(count - 2), (place % 256) as u32)
            };
            let across: Vec<(usize, u32)> = (0..device.width).map(|x| between(x, device.width, COLUMNS)).collect();
            let blend = |from: [u32; 3], to: [u32; 3], share: u32| -> [u32; 3] {
                std::array::from_fn(|part| (from[part] * (256 - share) + to[part] * share) >> 8)
            };
            for (down, mask) in mask.chunks_exact(device.width).enumerate() {
                let (row, below) = between(down, tall, ROWS);
                let line: [[u32; 3]; COLUMNS] = std::array::from_fn(|column| {
                    let at = row * COLUMNS + column;
                    blend(colours[at], colours[at + COLUMNS], below)
                });
                let start = ((device.top + down) * width + device.left) * 3;
                let out = &mut pixels[start..start + device.width * 3];
                for ((out, mask), &(column, right)) in out.as_chunks_mut::<3>().0.iter_mut().zip(mask).zip(&across) {
                    if *mask == 0 {
                        continue;
                    }
                    let colour = blend(line[column], line[column + 1], right);
                    for (out, part) in out.iter_mut().zip(colour) {
                        *out = (u32::from(*out) + ((u32::from(*mask) * part) >> 8)).min(255) as u8;
                    }
                }
            }
        }
        self.pictures.swap(0, 1);
        let picture = self.pictures[0].make_mut_slice();
        for ((out, own), cover) in picture.iter_mut().zip(self.canvas.as_chunks::<3>().0).zip(&self.cover) {
            let [r, g, b] = *own;
            // Light hides what is behind it as much as it shines.
            let a = (*cover).max(r).max(g).max(b);
            *out = Rgba8Pixel { r, g, b, a };
        }
        for cable in &self.cables {
            let device = &self.devices[cable.device];
            let colour = device.colours[ROWS / 2 * COLUMNS + COLUMNS / 2];
            cable.paint(picture, width, seconds, device.level, colour);
        }
    }
}

impl Cable {
    /// A grey line, and along it the light that leaves the PC, `seconds` after the lights began.
    fn paint(&self, picture: &mut [Rgba8Pixel], width: usize, seconds: f32, level: f32, colour: [f32; 3]) {
        let half = self.thick / 2.0;
        let mut spot = |(x, y): (f32, f32), colour: [f32; 3], share: f32| {
            let share = share.clamp(0.0, 1.0);
            for row in (y - half).round().max(0.0) as usize..(y + half).round().max(0.0) as usize {
                for column in (x - half).round().max(0.0) as usize..((x + half).round().max(0.0) as usize).min(width) {
                    let Some(pixel) = picture.get_mut(row * width + column) else {
                        continue;
                    };
                    let over = |under: u8, own: f32| (f32::from(under) * (1.0 - share) + own * share * 255.0) as u8;
                    *pixel = Rgba8Pixel {
                        r: over(pixel.r, colour[0]),
                        g: over(pixel.g, colour[1]),
                        b: over(pixel.b, colour[2]),
                        a: over(pixel.a, 1.0),
                    };
                }
            }
        };
        let step = self.thick.max(1.0);
        let mut gone = 0.0;
        for (at, two) in self.path.windows(2).enumerate() {
            let (from, to) = (two[0], two[1]);
            let long = (to.0 - from.0).abs() + (to.1 - from.1).abs();
            let count = (long / step).round().max(1.0) as usize;
            // The corner belongs to the line before.
            for place in usize::from(at > 0)..=count {
                let part = place as f32 / count as f32;
                let here = (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part);
                // One light every 18 steps, its tail behind it.
                let behind = (seconds * 1.1 - (gone + long * part) / (step * 18.0)).rem_euclid(1.0);
                let shine = (1.0 - behind).powi(2) * level;
                let grey = 0.07 + 0.11 * level;
                let share = grey.max(shine);
                let lit = colour.map(|own| {
                    let own = 0.25 + own * 0.75;
                    (1.0 - shine / share) + own * shine / share
                });
                spot(here, lit, share);
            }
            gone += long;
        }
    }
}

/// Whether it moved.
fn approach(value: &mut f32, target: f32, ease: f32) -> bool {
    if *value == target {
        return false;
    }
    *value += (target - *value) * ease;
    if (*value - target).abs() < 0.004 {
        *value = target;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sprites::Unlit;

    const RED: Shown = Shown {
        lit: true,
        pattern: Pattern::Fixed,
        colour: Colour([255, 0, 0]),
        period_ms: 1000,
        brightness: 1.0,
        span: (0.0, 1.0),
        scene: None,
        typed: false,
        still: false,
        alone: false,
    };
    const OFF: Shown = Shown { lit: false, ..RED };

    /// A grey square that lights up all over.
    fn square(left: usize, turns: usize) -> Device {
        let filled = |pixel| {
            let mut picture = SharedPixelBuffer::new(20, 20);
            picture.make_mut_slice().fill(pixel);
            picture
        };
        Device {
            left,
            top: 10,
            drawing: Unlit {
                picture: filled(Rgba8Pixel::new(40, 40, 40, 255)),
                lights: filled(Rgba8Pixel::new(0, 0, 0, 200)),
            },
            turns: vec![filled(Rgba8Pixel::new(0, 0, 0, 100)); turns],
        }
    }

    fn painter(devices: Vec<Device>, cables: Vec<Cable>) -> Painter {
        Painter::new(Rig {
            size: (100, 40),
            ground: None,
            devices,
            cables,
            places: Vec::new(),
        })
    }

    fn at(image: &Image, x: usize, y: usize) -> [u8; 4] {
        let picture = image.to_rgba8_premultiplied().unwrap();
        let pixel = picture.as_slice()[y * picture.width() as usize + x];
        [pixel.r, pixel.g, pixel.b, pixel.a]
    }

    #[test]
    fn a_device_lights_up_then_rests() {
        let mut painter = painter(vec![square(10, 0), square(60, 0)], Vec::new());
        let first = painter.next(&[OFF, OFF], 0.0, 0.066).unwrap();
        assert_eq!((at(&first, 15, 15), at(&first, 45, 15)), ([40, 40, 40, 255], [0; 4]));
        assert!(painter.next(&[OFF, OFF], 0.1, 0.066).is_none(), "nothing moves");
        let mut last = first;
        let mut pictures = 0;
        while let Some(next) = painter.next(&[RED, OFF], 0.2, 0.066) {
            (last, pictures) = (next, pictures + 1);
            assert!(pictures < 100);
        }
        let lit = at(&last, 15, 15);
        assert!(lit[0] > 220 && lit[1] == 40, "{lit:?}");
        assert_eq!(at(&last, 65, 15), [40, 40, 40, 255], "the other one is left out");
    }

    #[test]
    fn fans_turn_and_light_runs_along_a_cable() {
        let mut fans = painter(vec![square(10, 3)], Vec::new());
        let moved = (0..20).filter(|&at| fans.next(&[OFF], at as f32 * 0.066, 0.066).is_some());
        assert!(moved.count() > 5);

        let cable = Cable {
            device: 0,
            path: vec![(34.0, 20.0), (90.0, 20.0)],
            thick: 4.0,
        };
        let mut painter = painter(vec![square(10, 0)], vec![cable]);
        painter.next(&[RED], 0.0, 60.0);
        painter.next(&[RED], 0.0, 60.0);
        let pictures: Vec<_> = (1..8)
            .map(|at| painter.next(&[RED], at as f32 * 0.1, 60.0).unwrap())
            .collect();
        let seen: Vec<_> = pictures.iter().map(|picture| at(picture, 60, 20)).collect();
        assert!(seen.iter().any(|&pixel| pixel != seen[0]), "{seen:?}");
        assert!(
            seen.iter().all(|pixel| pixel[3] >= pixel[0]),
            "no colour is stronger than its opacity"
        );
        assert_eq!(at(&pictures[0], 60, 30), [0; 4]);
    }

    #[test]
    fn a_new_size_keeps_the_lights_on() {
        let mut before = painter(vec![square(10, 0)], Vec::new());
        while before.next(&[RED], 0.0, 0.5).is_some() {}
        let mut after = painter(vec![square(20, 0)], Vec::new());
        after.go_on_from(&before);
        assert!(at(&after.next(&[RED], 0.0, 0.01).unwrap(), 25, 15)[0] > 220);
    }

    #[test]
    fn the_wheel_starts_at_red() {
        for (turn, colour) in [
            (0.0, [1.0, 0.0, 0.0]),
            (1.0 / 3.0, [0.0, 1.0, 0.0]),
            (-1.0 / 3.0, [0.0, 0.0, 1.0]),
        ] {
            let wheel: [f32; 3] = wheel(turn);
            assert!(
                wheel.iter().zip(colour).all(|(one, other)| (one - other).abs() < 0.001),
                "{turn}: {wheel:?}"
            );
        }
    }
}
