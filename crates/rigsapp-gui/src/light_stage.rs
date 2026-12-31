//! The picture of the lights page: the user's devices in the dark, lit by their own lights. What
//! they throw on the desk and on each other is computed, in a single picture: the window then
//! only copies it.
//!
//! What does not move is prepared once per size: the scene in the dark, how much light each of
//! its points gives back, where each device lights up, and how far each of its lights reaches.
//! A picture is then a few additions a point. No I/O.

use std::f32::consts::TAU;
use std::time::Duration;

use rigsapp_core::light_show::{Canvas, Colour, Effect, Painted, Point, alone};
use rigsapp_core::light_sync::{Look, Pattern};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::scene_art;
use crate::sprites::Unlit;

/// How long between two pictures.
pub const FRAME: Duration = Duration::from_millis(66);

/// What the wall and the desk give back of the light, a little more red than blue.
const WALL: [f32; 3] = [40.0, 39.0, 42.0];
const DESK: [f32; 3] = [60.0, 58.0, 61.0];
/// A device in the dark, in parts of its drawing.
const DARK: f32 = 0.82;
/// The light at the brightest place around a device.
const PEAK: f32 = 0.95;
/// Light spreads smoothly: it is computed once per square of this many points of the window.
const CELL: f32 = 8.0;
/// Between two lights of a device.
const LAMP: f32 = 56.0;
/// How long a light takes to change, and one device after the other to come on.
const EASE: f32 = 0.16;
const APART: f32 = 0.09;
/// The colours of a device: this many across, this many down, and what is between two of them.
const COLUMNS: usize = 24;
const ROWS: usize = 6;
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
    pub stands: bool,
}

struct Lit {
    left: usize,
    top: usize,
    width: usize,
    /// Row by row, 0 to 255: how much each point of it lights up, its glow included.
    mask: Vec<u8>,
    /// How bright it is now, 0 to 1, and for how long it still waits.
    level: f32,
    wait: f32,
    /// [`COLUMNS`] by [`ROWS`].
    colours: Vec<[f32; 3]>,
}

/// One light: its device, its place on it, and what it gives to each cell.
struct Lamp {
    device: usize,
    /// In the colours of the device.
    colour: usize,
    reach: Vec<f32>,
}

pub struct Painter {
    width: usize,
    /// The side of a cell, in pixels, and how many there are.
    cell: usize,
    cells: (usize, usize),
    dark: Vec<u8>,
    gives_back: Vec<u8>,
    /// How much each point hides of what is behind the scene, 0 to 255.
    cover: Vec<u8>,
    /// The picture being painted, without what is behind it.
    canvas: Vec<u8>,
    devices: Vec<Lit>,
    lamps: Vec<Lamp>,
    /// Two, in turn: the window still holds the last one.
    pictures: [SharedPixelBuffer<Rgba8Pixel>; 2],
    painted: bool,
}

impl Painter {
    /// `edge`: the far side of the desk, 0 without a wall behind. `scale`: pixels in a point of
    /// the window.
    pub fn new(width: usize, height: usize, edge: usize, scale: f32, devices: Vec<Device>) -> Self {
        let cell = ((CELL * scale).round() as usize).max(4);
        let cells = (width / cell + 2, height / cell + 2);
        let (mut dark, mut gives_back, mut cover) = room(width, height, edge, scale);
        for device in devices.iter().filter(|device| device.stands) {
            stand(&mut gives_back, &mut cover, (width, height), device);
        }
        let mut lit = Vec::new();
        let mut lamps = Vec::new();
        for (index, device) in devices.iter().enumerate() {
            draw((&mut dark, &mut gives_back, &mut cover), width, device);
            let (across, down) = (
                device.drawing.lights.width() as usize,
                device.drawing.lights.height() as usize,
            );
            let mask: Vec<u8> = device.drawing.lights.as_slice().iter().map(|pixel| pixel.a).collect();
            lamps.extend(lamps_of(index, device, &mask, across, cells, cell, scale));
            let mut place = Lit {
                left: device.left,
                top: device.top,
                width: across,
                mask,
                level: 0.0,
                wait: 0.0,
                colours: vec![[0.0; 3]; COLUMNS * ROWS],
            };
            place.glow((3.0 * scale).round() as usize, (width, height), down);
            lit.push(place);
        }
        let blank = || SharedPixelBuffer::new(width as u32, height as u32);
        Self {
            width,
            cell,
            cells,
            dark,
            gives_back,
            cover,
            canvas: vec![0; width * height * 3],
            devices: lit,
            lamps,
            pictures: [blank(), blank()],
            painted: false,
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
                for (colour, target) in device.colours.iter_mut().zip(shown.colours(seconds)) {
                    for (part, target) in colour.iter_mut().zip(target) {
                        changed |= approach(part, target, ease);
                    }
                }
            }
        }
        if !changed {
            return None;
        }
        self.paint();
        self.painted = true;
        Some(Image::from_rgba8_premultiplied(self.pictures[0].clone()))
    }

    fn paint(&mut self) {
        let light = self.light();
        let (width, cell) = (self.width, self.cell);
        let row_of_cells = self.cells.0;
        let pixels = self.canvas.as_mut_slice();
        let mut lit = vec![0_u32; width * 3];
        for (y, out) in pixels.chunks_exact_mut(width * 3).enumerate() {
            // Between the cells above and below, then between those at the left and right.
            let (row, below) = (y / cell, (y % cell) as f32 / cell as f32);
            let at = |column: usize| -> [f32; 3] {
                let (above, under) = (
                    light[row * row_of_cells + column],
                    light[(row + 1) * row_of_cells + column],
                );
                std::array::from_fn(|part| above[part] + (under[part] - above[part]) * below)
            };
            let mut from = at(0);
            for (column, points) in lit.chunks_mut(cell * 3).enumerate() {
                let to = at(column + 1);
                let step: [f32; 3] = std::array::from_fn(|part| (to[part] - from[part]) / cell as f32);
                for (across, point) in points.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    for part in 0..3 {
                        point[part] = (from[part] + step[part] * across as f32) as u32;
                    }
                }
                from = to;
            }
            let line = y * width * 3..(y + 1) * width * 3;
            // Dark gradients show steps: what is lost by rounding is spread over the points.
            let spread = &SPREAD[y % 4];
            let points = out.iter_mut().zip(&self.dark[line.clone()]);
            let points = points.zip(&self.gives_back[line]).zip(&lit);
            for (at, (((out, dark), gives_back), light)) in points.enumerate() {
                let sum = u32::from(*dark) * 256 + u32::from(*gives_back) * *light + spread[at / 3 % 4];
                *out = (sum >> 8).min(255) as u8;
            }
        }
        for device in self.devices.iter().filter(|device| device.level > 0.0) {
            let colours: Vec<[u32; 3]> = (device.colours.iter())
                .map(|colour| colour.map(|part| (part * device.level * ONE) as u32))
                .collect();
            let tall = device.mask.len() / device.width;
            // Where a point is between two colours, in parts of 256.
            let between = |at: usize, points: usize, count: usize| {
                let place = at * (count - 1) * 256 / points.max(2).saturating_sub(1);
                ((place / 256).min(count - 2), (place % 256) as u32)
            };
            let across: Vec<(usize, u32)> = (0..device.width).map(|x| between(x, device.width, COLUMNS)).collect();
            let blend = |from: [u32; 3], to: [u32; 3], share: u32| -> [u32; 3] {
                std::array::from_fn(|part| (from[part] * (256 - share) + to[part] * share) >> 8)
            };
            for (down, mask) in device.mask.chunks_exact(device.width).enumerate() {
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
    }

    /// The light that falls on each cell, all lamps together.
    fn light(&self) -> Vec<[f32; 3]> {
        let mut light = vec![[0.0; 3]; self.cells.0 * self.cells.1];
        for lamp in &self.lamps {
            let device = &self.devices[lamp.device];
            if device.level == 0.0 {
                continue;
            }
            let colour = device.colours[lamp.colour].map(|part| part * device.level * ONE);
            for (cell, reach) in light.iter_mut().zip(&lamp.reach) {
                for (part, colour) in cell.iter_mut().zip(colour) {
                    *part += colour * reach;
                }
            }
        }
        light
    }
}

const SPREAD: [[u32; 4]; 4] = [
    [8, 136, 40, 168],
    [200, 72, 232, 104],
    [56, 184, 24, 152],
    [248, 120, 216, 88],
];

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

/// The wall and the desk: nothing shows of them in the dark, the page's picture is there. What they give
/// back of the light fades at the picture's sides.
fn room(width: usize, height: usize, edge: usize, scale: f32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut gives_back = Vec::with_capacity(width * height * 3);
    let soft = |far: f32, over: f32| {
        let part = (far / (over * scale)).clamp(0.0, 1.0);
        part * part * (3.0 - 2.0 * part)
    };
    for y in 0..height {
        let down = soft(y as f32, 40.0) * soft((height - 1 - y) as f32, 40.0);
        let ground = if y < edge { WALL } else { DESK };
        for x in 0..width {
            let shown = down * soft(x as f32, 90.0) * soft((width - 1 - x) as f32, 90.0);
            gives_back.extend(ground.map(|part| (part * shown) as u8));
        }
    }
    (vec![0; width * height * 3], gives_back, vec![0; width * height])
}

/// The shadow at the foot of what stands.
fn stand(gives_back: &mut [u8], cover: &mut [u8], (width, height): (usize, usize), device: &Device) {
    let (across, tall) = (
        device.drawing.picture.width() as usize,
        device.drawing.picture.height() as usize,
    );
    let foot = device.top + tall;
    let reach = (across / 9).max(4);
    let middle = device.left as f32 + across as f32 / 2.0;
    for y in foot.saturating_sub(reach)..(foot + reach).min(height) {
        for x in device.left..(device.left + across).min(width) {
            let far = ((x as f32 - middle) / (across as f32 / 2.0)).hypot((y as f32 - foot as f32) / reach as f32);
            let left = 1.0 - 0.65 * (1.0 - far.min(1.0).powi(2));
            let at = (y * width + x) * 3;
            for part in &mut gives_back[at..at + 3] {
                *part = (f32::from(*part) * left) as u8;
            }
            let hides = &mut cover[y * width + x];
            *hides = (255.0 - (255.0 - f32::from(*hides)) * left) as u8;
        }
    }
}

fn draw((dark, gives_back, cover): (&mut [u8], &mut [u8], &mut [u8]), width: usize, device: &Device) {
    let picture = &device.drawing.picture;
    for (down, row) in picture.as_slice().chunks_exact(picture.width() as usize).enumerate() {
        let first = (device.top + down) * width + device.left;
        let start = first * 3;
        for (at, pixel) in row.iter().enumerate() {
            let through = 1.0 - f32::from(pixel.a) / 255.0;
            let hides = &mut cover[first + at];
            *hides = (f32::from(*hides) * through + f32::from(pixel.a)).min(255.0) as u8;
            for (part, own) in [pixel.r, pixel.g, pixel.b].into_iter().enumerate() {
                let to = start + at * 3 + part;
                dark[to] = (f32::from(dark[to]) * through + f32::from(own) * DARK) as u8;
                gives_back[to] = (f32::from(gives_back[to]) * through + f32::from(own)) as u8;
            }
        }
    }
}

/// The lights of a device, as a few lamps, together as bright whatever their number.
fn lamps_of(
    index: usize,
    device: &Device,
    mask: &[u8],
    width: usize,
    cells: (usize, usize),
    cell: usize,
    scale: f32,
) -> Vec<Lamp> {
    let height = mask.len() / width.max(1);
    let count = |side: usize| ((side as f32 / (LAMP * scale)).round() as usize).max(1);
    let (across, down) = (count(width), count(height));
    let mut found = Vec::new();
    for block in 0..across * down {
        let (column, row) = (block % across, block / across);
        let (left, right) = (column * width / across, (column + 1) * width / across);
        let (mut sum, mut x, mut y) = (0.0, 0.0, 0.0);
        for (at, line) in mask
            .chunks_exact(width)
            .enumerate()
            .take((row + 1) * height / down)
            .skip(row * height / down)
        {
            for (place, lit) in (left..).zip(&line[left..right]) {
                let lit = f32::from(*lit);
                sum += lit;
                x += lit * place as f32;
                y += lit * at as f32;
            }
        }
        if sum > 0.0 {
            found.push((x / sum, y / sum, sum));
        }
    }
    let most = found.iter().map(|lamp| lamp.2).fold(0.0, f32::max);
    // The larger the device, the farther it lights.
    let radius = (30.0 * scale) + 0.16 * (width.min(height) as f32);
    let mut lamps: Vec<Lamp> = (found.into_iter())
        .filter(|lamp| lamp.2 > most * 0.04)
        .map(|(x, y, sum)| {
            let colour = (y as usize * ROWS / height.max(1)).min(ROWS - 1) * COLUMNS
                + (x as usize * COLUMNS / width.max(1)).min(COLUMNS - 1);
            let (x, y) = (x + device.left as f32, y + device.top as f32);
            let reach = (0..cells.0 * cells.1)
                .map(|at| {
                    let (column, row) = (at % cells.0, at / cells.0);
                    let far =
                        (((column * cell) as f32 - x).powi(2) + ((row * cell) as f32 - y).powi(2)) / radius.powi(2);
                    sum / most * (1.0 + far).powf(-1.6)
                })
                .collect();
            Lamp {
                device: index,
                colour,
                reach,
            }
        })
        .collect();
    let brightest = (0..cells.0 * cells.1)
        .map(|at| lamps.iter().map(|lamp| lamp.reach[at]).sum::<f32>())
        .fold(f32::MIN_POSITIVE, f32::max);
    for reach in lamps.iter_mut().flat_map(|lamp| &mut lamp.reach) {
        *reach *= PEAK / brightest;
    }
    lamps
}

impl Lit {
    /// Adds a glow of about `reach` pixels around what lights up, within the picture.
    fn glow(&mut self, reach: usize, (width, height): (usize, usize), down: usize) {
        let room = 3 * reach;
        let (left, top) = (self.left.saturating_sub(room), self.top.saturating_sub(room));
        let right = (self.left + self.width + room).min(width);
        let bottom = (self.top + down + room).min(height);
        let (across, tall) = (right - left, bottom - top);
        let mut sharp = vec![0_u8; across * tall];
        for (row, line) in self.mask.chunks_exact(self.width).enumerate() {
            let start = (row + self.top - top) * across + self.left - left;
            sharp[start..start + self.width].copy_from_slice(line);
        }
        // Three passes of an average are close to a round spot.
        let mut soft: Vec<f32> = sharp.iter().map(|lit| f32::from(*lit)).collect();
        for _ in 0..3 {
            soft = averaged(&soft, across, reach);
        }
        self.mask = (sharp.iter().zip(&soft))
            .map(|(sharp, soft)| (f32::from(*sharp) + soft * 0.75).min(255.0) as u8)
            .collect();
        (self.left, self.top, self.width) = (left, top, across);
    }
}

/// Each point becomes the average of those `reach` away, along the rows then the columns.
fn averaged(from: &[f32], width: usize, reach: usize) -> Vec<f32> {
    let height = from.len() / width.max(1);
    let share = 1.0 / (2 * reach + 1) as f32;
    let mut rows = vec![0.0; from.len()];
    for (out, line) in rows.chunks_exact_mut(width).zip(from.chunks_exact(width)) {
        let mut sum: f32 = line.iter().take(reach).sum();
        for x in 0..width {
            sum += line.get(x + reach).copied().unwrap_or(0.0);
            out[x] = sum * share;
            sum -= if x >= reach { line[x - reach] } else { 0.0 };
        }
    }
    let mut both = vec![0.0; from.len()];
    let mut sums = vec![0.0; width];
    let row = |y: usize| &rows[y * width..(y + 1) * width];
    for y in 0..reach.min(height) {
        sums.iter_mut().zip(row(y)).for_each(|(sum, part)| *sum += part);
    }
    for y in 0..height {
        if y + reach < height {
            sums.iter_mut().zip(row(y + reach)).for_each(|(sum, part)| *sum += part);
        }
        for (out, sum) in both[y * width..].iter_mut().zip(&sums) {
            *out = sum * share;
        }
        if y >= reach {
            sums.iter_mut().zip(row(y - reach)).for_each(|(sum, part)| *sum -= part);
        }
    }
    both
}

#[cfg(test)]
mod tests {
    use slint::Rgba8Pixel;

    use super::*;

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

    /// Two grey squares with a light in their middle.
    fn painter() -> Painter {
        let device = |left| {
            let mut drawing = Unlit {
                picture: SharedPixelBuffer::new(60, 60),
                lights: SharedPixelBuffer::new(60, 60),
            };
            drawing.picture.make_mut_slice().fill(Rgba8Pixel::new(60, 60, 60, 255));
            for (at, pixel) in drawing.lights.make_mut_slice().iter_mut().enumerate() {
                pixel.a = if (20..40).contains(&(at % 60)) && (20..40).contains(&(at / 60)) {
                    255
                } else {
                    0
                };
            }
            Device {
                left,
                top: 60,
                drawing,
                stands: true,
            }
        };
        Painter::new(500, 200, 100, 1.0, vec![device(100), device(340)])
    }

    fn at(image: &Image, x: usize, y: usize) -> [u8; 3] {
        let pixels = image.to_rgba8_premultiplied().unwrap();
        let pixel = pixels.as_slice()[y * 500 + x];
        [pixel.r, pixel.g, pixel.b]
    }

    #[test]
    fn each_device_lights_what_is_around_it_and_rests_once_still() {
        let mut painter = painter();
        let off = Shown { lit: false, ..RED };
        let dark = painter.next(&[off, off], 0.0, 0.0).unwrap();
        assert!(
            painter.next(&[off, off], 0.1, 0.1).is_none(),
            "nothing moves in the dark"
        );
        assert_eq!(at(&dark, 130, 90)[0], at(&dark, 370, 90)[0]);
        let shown = dark.to_rgba8_premultiplied().unwrap();
        let cover = |x: usize, y: usize| shown.as_slice()[y * 500 + x].a;
        assert_eq!(
            (cover(130, 90), cover(0, 0)),
            (255, 0),
            "the page shows around the devices"
        );
        assert_eq!(cover(250, 60), 0);

        let mut last = None;
        for step in 0..80 {
            match painter.next(&[RED, off], step as f32 * 0.066, 0.066) {
                Some(image) => last = Some(image),
                None => {
                    assert!(step > 5);
                    break;
                }
            }
        }
        let lit = last.unwrap();
        assert!(
            painter.next(&[RED, off], 9.0, 0.066).is_none(),
            "a steady colour is painted once"
        );
        assert!(at(&lit, 130, 90)[0] > 200, "its light");
        assert!(at(&lit, 170, 130)[0] > at(&dark, 170, 130)[0] + 5, "the desk beside it");
        assert!(at(&lit, 170, 130)[2] <= at(&dark, 170, 130)[2] + 1, "in its colour");
        assert!(at(&lit, 370, 90)[0] < 80, "the other one stays dark");

        let mut frame = |seconds| {
            painter.next(
                &[
                    Shown {
                        pattern: Pattern::Cycle,
                        ..RED
                    },
                    off,
                ],
                seconds,
                1.0,
            )
        };
        // The first moment of the cycle is red too: it must go on all the same.
        let (one, other) = (frame(0.0).unwrap(), frame(0.5).unwrap());
        assert_ne!(at(&one, 130, 90), at(&other, 130, 90));
    }

    #[test]
    fn a_new_size_keeps_the_lights_on() {
        let mut before = painter();
        let off = Shown { lit: false, ..RED };
        before.next(&[RED, off], 0.0, 60.0);
        let mut after = painter();
        after.go_on_from(&before);
        let image = after.next(&[RED, off], 0.0, 0.0).unwrap();
        assert!(at(&image, 130, 90)[0] > 200, "lit at once");
        assert!(at(&image, 370, 90)[0] < 80, "still dark");
    }

    #[test]
    fn the_wheel_starts_at_red() {
        assert_eq!(wheel(0.0), [1.0, 0.0, 0.0]);
        assert_eq!(wheel(0.5), [0.0, 1.0, 1.0]);
        assert_eq!(wheel(-1.0 / 6.0), wheel(5.0 / 6.0));
    }

    /// `cargo test --release -p rigsapp-gui stage_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn stage_cost() {
        for (width, height, scale) in [(900, 400, 1.0), (1800, 800, 2.0)] {
            let devices = (0..6).map(|at| {
                let side = (120.0 * scale) as u32;
                let mut drawing = Unlit {
                    picture: SharedPixelBuffer::new(side, side),
                    lights: SharedPixelBuffer::new(side, side),
                };
                drawing.lights.make_mut_slice().fill(Rgba8Pixel::new(0, 0, 0, 255));
                Device {
                    left: (20 + at * 140) * scale as usize,
                    top: 100,
                    drawing,
                    stands: true,
                }
            });
            let mut painter = Painter::new(width, height, 200, scale, devices.collect());
            let shown = [Shown {
                pattern: Pattern::Wave,
                ..RED
            }; 6];
            let began = std::time::Instant::now();
            for step in 0..200 {
                assert!(painter.next(&shown, step as f32 * 0.066, 0.066).is_some());
            }
            println!("{width} x {height}: {:?} a picture", began.elapsed() / 200);
        }
    }
}
