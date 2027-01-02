//! What is behind the window's pages: mountains under a sky, drawn at the very size of the window,
//! a plain grey or a flat black; all can do with the user's own picture. Sharp behind the device of the home
//! page, blurred behind the words; all blurred and dark behind the other pages. Nothing is
//! embedded: the same numbers always give the same mountains.

/// Sky, mountains and mist, each from the top of the window to its foot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colours {
    Dawn,
    Day,
    Dusk,
    Night,
    Violet,
    Rose,
    Green,
    Grey,
}

impl Colours {
    pub const ALL: [Self; 8] = [
        Self::Dawn,
        Self::Day,
        Self::Dusk,
        Self::Night,
        Self::Violet,
        Self::Rose,
        Self::Green,
        Self::Grey,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Dawn => "dawn",
            Self::Day => "day",
            Self::Dusk => "dusk",
            Self::Night => "night",
            Self::Violet => "violet",
            Self::Rose => "rose",
            Self::Green => "green",
            Self::Grey => "grey",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|colours| colours.id() == id)
    }
}

/// What the background is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scene {
    Mountains(Colours),
    /// The colour of the device shown, behind its page: a wall lit from its top left.
    Wall(Wall),
    Plain,
    /// One dark colour, everywhere.
    Black,
    /// The user's own picture: red, green and blue for each pixel.
    Picture {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
}

/// A wall and the light on it: red, green and blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wall {
    pub paint: [u8; 3],
    pub light: [u8; 3],
}

/// Which page it is behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behind {
    Home,
    Page,
}

type Rgb = [f32; 3];

/// Where the colours of the sky stand, from its top to the horizon.
const STOPS: [f32; 6] = [0.0, 0.09, 0.20, 0.32, 0.46, 1.0];
/// The six ridges, from far to near: their height in the window, and how rough they are.
const RIDGES: [(f32, f32); 6] = [
    (0.615, 0.050),
    (0.655, 0.060),
    (0.705, 0.065),
    (0.775, 0.060),
    (0.850, 0.045),
    (0.915, 0.030),
];
/// What is laid over the picture where words stand.
const INK: Rgb = [12.0, 10.0, 20.0];
const PAGE_INK: Rgb = [14.0, 13.0, 24.0];
const PLAIN_INK: Rgb = [15.0, 16.0, 17.0];
/// `Theme.ground`.
const BLACK: Rgb = [15.0, 17.0, 18.0];
/// White words over the home page have this contrast at least; smaller ones, in a softer white,
/// need more on the other pages.
const HOME_CONTRAST: f32 = 4.8;
/// Where there are sliders and switches too: their resting parts have a contrast of 3 with it.
const TOOLS_CONTRAST: f32 = 8.0;
/// Under the devices at the foot: the dark ones are told by their edge.
const FOOT_CONTRAST: f32 = 6.5;
const PAGE_CONTRAST: f32 = 9.0;
/// The dark makes colours duller: they are made stronger first.
const VIVID: f32 = 1.3;

struct Palette {
    sky: [Rgb; 6],
    ridges: [Rgb; 6],
    mist: Rgb,
    /// Under the nearer ridges.
    low_mist: Rgb,
    cloud: Rgb,
    sun: f32,
    stars: u32,
}

const fn rgb(code: u32) -> Rgb {
    [
        ((code >> 16) & 0xFF) as f32,
        ((code >> 8) & 0xFF) as f32,
        (code & 0xFF) as f32,
    ]
}

const fn six(codes: [u32; 6]) -> [Rgb; 6] {
    [
        rgb(codes[0]),
        rgb(codes[1]),
        rgb(codes[2]),
        rgb(codes[3]),
        rgb(codes[4]),
        rgb(codes[5]),
    ]
}

const fn palette(colours: Colours) -> Palette {
    let (sky, ridges, mist, low_mist, cloud, sun, stars) = match colours {
        Colours::Dawn => (
            [0x344C78, 0x6274A0, 0xB2A6BE, 0xE8C4C8, 0xFADACE, 0xFFEEE2],
            [0xDEC6D0, 0xB8ACC2, 0x8488A8, 0x4A5878, 0x243048, 0x0F1523],
            0xF6D8D0,
            0x9C9EB8,
            0xFFE2DC,
            18.0,
            0,
        ),
        Colours::Day => (
            [0x184A88, 0x3A78B4, 0x78B0D6, 0xAAD0E6, 0xCEE4EE, 0xE8F2F4],
            [0xB0CEDE, 0x88AEC2, 0x5C8A92, 0x2E5C56, 0x163630, 0x0B1C1B],
            0xCEE4EC,
            0x82ACB0,
            0xF4FAFC,
            8.0,
            0,
        ),
        Colours::Dusk => (
            [0x2E2E60, 0x5C4884, 0xCE7A8C, 0xFAAA86, 0xFFD0A2, 0xFFE8C4],
            [0xF0B09C, 0xCE8890, 0x96607E, 0x4E385E, 0x241D39, 0x100F1E],
            0xECA08C,
            0x785078,
            0xFFAA96,
            26.0,
            0,
        ),
        Colours::Night => (
            [0x0C112A, 0x1A2650, 0x3A5086, 0x5E7AB0, 0x82A0CC, 0xA0BADC],
            [0x627AA8, 0x445886, 0x2A3A62, 0x182240, 0x0C1124, 0x060914],
            0x829EC8,
            0x384A76,
            0x96B0D6,
            6.0,
            260,
        ),
        Colours::Violet => (
            [0x22184A, 0x3E2E78, 0x7A58B0, 0xB088D8, 0xD0B0EC, 0xE8D4F6],
            [0xAA8AD2, 0x8668B4, 0x60488E, 0x3E2E68, 0x221A40, 0x0F0C20],
            0xCCB0E8,
            0x685096,
            0xDEC8F4,
            8.0,
            0,
        ),
        Colours::Rose => (
            [0x3C1E42, 0x703660, 0xCE6C8C, 0xF2A0AE, 0xFCC8CC, 0xFFE4E0],
            [0xEEA8B4, 0xCE7C94, 0x985274, 0x5C3454, 0x301C36, 0x140D1C],
            0xFAC4C8,
            0x965876,
            0xFFD6D6,
            14.0,
            0,
        ),
        Colours::Green => (
            [0x0A2C30, 0x165454, 0x4C9484, 0x84C0A4, 0xB2DCBE, 0xD6EED4],
            [0x86BAA2, 0x609684, 0x3C6E62, 0x224A42, 0x122C2A, 0x091718],
            0xAAD6BC,
            0x548876,
            0xD6F0DC,
            8.0,
            0,
        ),
        Colours::Grey => (
            [0x262A32, 0x424852, 0x7A828E, 0xA8AEB8, 0xC8CCD2, 0xE2E4E8],
            [0x9EA4AE, 0x7C828C, 0x585E68, 0x383D46, 0x1F2229, 0x0E0F13],
            0xC4C8CE,
            0x6E747E,
            0xE6E8EC,
            0.0,
            0,
        ),
    };
    Palette {
        sky: six(sky),
        ridges: six(ridges),
        mist: rgb(mist),
        low_mist: rgb(low_mist),
        cloud: rgb(cloud),
        sun,
        stars,
    }
}

impl Palette {
    /// Without the palest part of the sky: once darkened, it would only be grey.
    fn deeper(mut self) -> Self {
        let [_, _, from, to, _, _] = self.sky;
        self.sky[3] = mix(from, to, 0.25);
        self.sky[4] = mix(from, to, 0.55);
        self.sky[5] = to;
        self
    }
}

/// Always the same numbers after the same start (xorshift).
struct Chance(u32);

impl Chance {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    fn within(&mut self, least: f32, most: f32) -> f32 {
        least + (most - least) * (self.next() >> 8) as f32 / 16_777_216.0
    }
}

/// From 0 to 1, slowly at both ends.
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// The outline of a mountain: large shapes, and smaller ones on them.
fn outline(chance: &mut Chance, points: usize, octaves: u32, base: usize, keep: f32) -> Vec<f32> {
    let mut line = vec![0.0; points];
    let mut size = 1.0;
    for octave in 0..octaves {
        let count = (base << octave) + 2;
        let heights: Vec<f32> = (0..count).map(|_| chance.within(-1.0, 1.0)).collect();
        for (x, y) in line.iter_mut().enumerate() {
            let at = x as f32 / points.max(2) as f32 * (count - 1) as f32;
            let left = (at as usize).min(count - 2);
            *y += size * (heights[left] + (heights[left + 1] - heights[left]) * (at - left as f32));
        }
        size *= keep;
    }
    line
}

/// Red, green and blue as numbers, for a picture still being made.
struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<Rgb>,
}

impl Canvas {
    /// The colour at a place given in parts of the canvas, between its pixels.
    fn at(&self, x: f32, y: f32) -> Rgb {
        let x = (x * self.width as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let y = (y * self.height as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (left, top) = (x as usize, y as usize);
        let (right, bottom) = ((left + 1).min(self.width - 1), (top + 1).min(self.height - 1));
        let row = |y: usize| {
            mix(
                self.pixels[y * self.width + left],
                self.pixels[y * self.width + right],
                x - left as f32,
            )
        };
        mix(row(top), row(bottom), y - top as f32)
    }

    /// A copy of `width` pixels, each the average of what it covers.
    fn smaller(&self, width: usize, height: usize) -> Self {
        let edge = |at: usize, of: usize, all: usize| at * all / of;
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            let rows =
                edge(y, height, self.height)..edge(y + 1, height, self.height).max(edge(y, height, self.height) + 1);
            for x in 0..width {
                let (from, to) = (edge(x, width, self.width), edge(x + 1, width, self.width));
                let to = to.max(from + 1);
                let mut sum = [0.0; 3];
                for row in rows.clone() {
                    for pixel in &self.pixels[row * self.width + from..row * self.width + to] {
                        for (sum, channel) in sum.iter_mut().zip(pixel) {
                            *sum += channel;
                        }
                    }
                }
                let count = (rows.len() * (to - from)) as f32;
                pixels.push(sum.map(|sum| sum / count));
            }
        }
        Self { width, height, pixels }
    }

    /// Three averages in a row along both directions: close to a Gaussian blur of this deviation.
    fn blurred(mut self, deviation: f32) -> Self {
        let radius = (((4.0 * deviation * deviation + 1.0).sqrt() - 1.0) / 2.0).round() as usize;
        if radius == 0 {
            return self;
        }
        let mut line = vec![[0.0; 3]; self.width.max(self.height)];
        for _ in 0..3 {
            for y in 0..self.height {
                average(&mut self.pixels, y * self.width, 1, self.width, radius, &mut line);
            }
            for x in 0..self.width {
                average(&mut self.pixels, x, self.width, self.height, radius, &mut line);
            }
        }
        self
    }
}

/// Each pixel of a line becomes the average of those around it; past its ends, the last one goes on.
fn average(pixels: &mut [Rgb], start: usize, step: usize, count: usize, radius: usize, line: &mut [Rgb]) {
    for (at, kept) in line[..count].iter_mut().enumerate() {
        *kept = pixels[start + at * step];
    }
    let (first, last) = (line[0], line[count - 1]);
    let value = |at: isize| match usize::try_from(at) {
        Err(_) => first,
        Ok(at) if at >= count => last,
        Ok(at) => line[at],
    };
    let radius = radius.cast_signed();
    let mut sum = [0.0; 3];
    for at in -radius..=radius {
        let value = value(at);
        for channel in 0..3 {
            sum[channel] += value[channel];
        }
    }
    let share = 1.0 / (2 * radius + 1) as f32;
    for at in 0..count {
        pixels[start + at * step] = sum.map(|sum| sum * share);
        let (enters, leaves) = (value(at.cast_signed() + radius + 1), value(at.cast_signed() - radius));
        for channel in 0..3 {
            sum[channel] += enters[channel] - leaves[channel];
        }
    }
}

fn mountains(palette: &Palette, width: usize, height: usize) -> Canvas {
    let (wide, high) = (width as f32, height as f32);
    // Every length below was chosen on a picture 1200 pixels high.
    let unit = high / 1200.0;
    // The sky darkens to the left, where the words stand.
    let across: Vec<f32> = (0..width)
        .map(|x| 0.24 + 0.76 * ((x as f32 / wide - 0.04) / 0.50).clamp(0.0, 1.0).powf(1.3))
        .collect();
    let steps = 2048;
    let sky: Vec<Rgb> = (0..=steps)
        .map(|step| {
            let at = step as f32 / steps as f32;
            let next = STOPS.iter().position(|stop| *stop >= at).unwrap_or(5).max(1);
            let part = (at - STOPS[next - 1]) / (STOPS[next] - STOPS[next - 1]);
            mix(palette.sky[next - 1], palette.sky[next], part)
        })
        .collect();
    let (sun_x, sun_y, reach) = (0.80 * wide, 0.56 * high, 420.0 * unit);
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        let down = y as f32 / high;
        // The sun is behind the ridges: no need to look at it below them.
        let lit = palette.sun > 0.0 && down < 0.72;
        for (x, ramp) in across.iter().enumerate() {
            let mut pixel = sky[(down * ramp * steps as f32) as usize];
            if lit {
                let far = (x as f32 - sun_x).hypot(y as f32 - sun_y) / reach;
                if far < 3.0 {
                    let light = (-far.powf(1.3)).exp() * palette.sun;
                    pixel = [pixel[0] + light, pixel[1] + 0.75 * light, pixel[2] + 0.4 * light];
                }
            }
            pixels.push(pixel);
        }
    }
    let mut canvas = Canvas { width, height, pixels };
    stars(&mut canvas, palette.stars);
    clouds(&mut canvas, palette.cloud, unit);
    ridges(&mut canvas, palette, unit);
    canvas
}

fn stars(canvas: &mut Canvas, count: u32) {
    let mut chance = Chance(77);
    for _ in 0..count {
        let x = (chance.within(0.0, 1.0) * canvas.width as f32) as usize;
        let y = (chance.within(0.0, 1.0).powf(1.6) * 0.3 * canvas.height as f32) as usize;
        let light = chance.within(40.0, 150.0);
        if let Some(pixel) = canvas.pixels.get_mut(y * canvas.width + x) {
            *pixel = pixel.map(|channel| channel + light);
        }
    }
}

/// Thin bands, hardly there.
fn clouds(canvas: &mut Canvas, colour: Rgb, unit: f32) {
    let mut chance = Chance(1201);
    let (width, height) = (canvas.width, canvas.height);
    for _ in 0..7 {
        let middle = chance.within(0.12, 0.47) * height as f32;
        let centre = chance.within(0.0, 1.0) * width as f32;
        let long = chance.within(160.0, 520.0) * unit;
        let thick = chance.within(3.0, 7.0) * unit;
        let wave = outline(&mut chance, width, 6, 5, 0.5);
        let reach = 28.0 * unit + 4.0 * thick;
        let rows = (middle - reach).max(0.0) as usize..((middle + reach) as usize).min(height);
        for (x, wave) in wave.iter().enumerate() {
            let there = (-((x as f32 - centre) / long).powi(2)).exp();
            if there < 0.01 {
                continue;
            }
            for y in rows.clone() {
                let far = (y as f32 - middle - wave * 7.0 * unit) / (thick * (0.4 + there));
                if far.abs() < 2.6 {
                    let pixel = &mut canvas.pixels[y * width + x];
                    *pixel = mix(*pixel, colour, (-far * far).exp() * there * 0.30);
                }
            }
        }
    }
}

fn ridges(canvas: &mut Canvas, palette: &Palette, unit: f32) {
    let (width, height) = (canvas.width, canvas.height);
    let high = height as f32;
    let mut chance = Chance(90_210);
    let outlines: Vec<Vec<f32>> = RIDGES
        .iter()
        .enumerate()
        .map(|(number, (base, rough))| {
            let mut line = outline(&mut chance, width, 8, 4 + number, 0.52);
            for y in &mut line {
                *y = (base + *y * rough) * high;
            }
            // Firs on the two nearest.
            if number >= 4 {
                firs(&mut line, &mut chance, number == 4, unit);
            }
            line
        })
        .collect();
    let fade = 0.16 * high;
    for (number, line) in outlines.iter().enumerate() {
        let colour = palette.ridges[number];
        let mist = if number < 3 { palette.mist } else { palette.low_mist };
        let haze = if number < 4 { 0.38 } else { 0.0 };
        let top = line.iter().copied().fold(high, f32::min).max(0.0) as usize;
        for y in top..height {
            let row = &mut canvas.pixels[y * width..(y + 1) * width];
            for (x, pixel) in row.iter_mut().enumerate() {
                let below = y as f32 - line[x] + 0.5;
                // The next ridge hides what is under it.
                let hidden = outlines.get(number + 1).is_some_and(|next| y as f32 > next[x] + 1.0);
                if below <= 0.0 || hidden {
                    continue;
                }
                let own = mix(colour, mist, haze * ((below - 0.5) / fade).clamp(0.0, 1.0));
                *pixel = mix(*pixel, own, below.min(1.0));
            }
        }
    }
}

fn firs(line: &mut [f32], chance: &mut Chance, far: bool, unit: f32) {
    let ground = line.to_vec();
    let points = line.len();
    let (count, size) = if far { (0.13, 1.0) } else { (0.096, 1.7) };
    // As many for the same width, whatever the window.
    let count = (points as f32 / unit * count) as usize;
    for _ in 0..count {
        let x = (chance.within(0.0, 1.0) * points as f32) as usize;
        let tall = chance.within(14.0, 40.0) * size * unit;
        let half = tall * 0.24;
        let from = x.saturating_sub(half as usize + 1);
        let to = (x + half as usize + 2).min(points);
        let Some(&foot) = ground.get(x) else { continue };
        for (at, y) in line.iter_mut().enumerate().take(to).skip(from) {
            let far = (at as f32 - x as f32).abs() / half.max(0.5);
            if far < 1.0 {
                *y = y.min(foot - tall * (1.0 - far) + 3.0 * unit);
            }
        }
    }
}

/// A wall, lighter to the right: no more than that.
fn plain(width: usize, height: usize) -> Canvas {
    const TONES: [Rgb; 3] = [[24.0, 25.0, 27.0], [88.0, 91.0, 95.0], [164.0, 167.0, 171.0]];
    let mut pixels = Vec::with_capacity(width * height);
    let across: Vec<f32> = (0..width)
        .map(|x| smooth((x as f32 / width as f32 - 0.08) / 0.80))
        .collect();
    for y in 0..height {
        let down = 1.0 - 0.55 * smooth((y as f32 / height as f32 - 0.10) / 0.95);
        for x in &across {
            let light = x * down * 2.0;
            pixels.push(if light < 1.0 {
                mix(TONES[0], TONES[1], light)
            } else {
                mix(TONES[1], TONES[2], light - 1.0)
            });
        }
    }
    Canvas { width, height, pixels }
}

/// The middle of a picture, over the whole window.
fn covering(own: (u32, u32, &[u8]), width: usize, height: usize) -> Option<Canvas> {
    let (wide, high) = (own.0 as usize, own.1 as usize);
    if wide == 0 || high == 0 || own.2.len() != wide * high * 3 {
        return None;
    }
    let source = Canvas {
        width: wide,
        height: high,
        pixels: own
            .2
            .chunks_exact(3)
            .map(|pixel| [f32::from(pixel[0]), f32::from(pixel[1]), f32::from(pixel[2])])
            .collect(),
    };
    let scale = (width as f32 / wide as f32).max(height as f32 / high as f32);
    let (seen_wide, seen_high) = (
        width as f32 / (wide as f32 * scale),
        height as f32 / (high as f32 * scale),
    );
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        let down = 0.5 + ((y as f32 + 0.5) / height as f32 - 0.5) * seen_high;
        for x in 0..width {
            pixels.push(source.at(0.5 + ((x as f32 + 0.5) / width as f32 - 0.5) * seen_wide, down));
        }
    }
    Some(Canvas { width, height, pixels })
}

fn drawn(scene: &Scene, behind: Behind, width: usize, height: usize) -> Canvas {
    match scene {
        Scene::Mountains(colours) if behind == Behind::Page => mountains(&palette(*colours).deeper(), width, height),
        Scene::Mountains(colours) => mountains(&palette(*colours), width, height),
        Scene::Wall(of) => Canvas {
            width,
            height,
            pixels: vec![of.paint.map(f32::from); width * height],
        },
        Scene::Plain => plain(width, height),
        Scene::Black => Canvas {
            width,
            height,
            pixels: vec![BLACK; width * height],
        },
        Scene::Picture {
            width: wide,
            height: high,
            pixels,
        } => covering((*wide, *high, pixels), width, height).unwrap_or_else(|| plain(width, height)),
    }
}

/// How bright a colour is to the eye, 0 to 1 (WCAG).
fn brightness(colour: Rgb) -> f32 {
    let linear = |channel: f32| {
        let channel = channel.clamp(0.0, 255.0) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(colour[0]) + 0.7152 * linear(colour[1]) + 0.0722 * linear(colour[2])
}

/// The contrast of white with nearly the brightest of these colours.
fn contrast(mut colours: Vec<f32>) -> f32 {
    if colours.is_empty() {
        return 21.0;
    }
    let at = colours.len() * 97 / 100;
    let (_, bright, _) = colours.select_nth_unstable_by(at, f32::total_cmp);
    1.05 / (*bright + 0.05)
}

/// Where the words of the home page are, and how the dark laid under them ends. Lengths of the
/// window, before the display's scale.
struct Words {
    /// Left, top, right, bottom.
    area: [f32; 4],
    /// What white has on it, at least.
    contrast: f32,
    veil: Box<dyn Fn(f32, f32) -> f32>,
}

fn words_of_home(width: f32, height: f32) -> [Words; 5] {
    // The words keep their size: in a narrow window they take more of it.
    let turn = (width * 0.254).min(300.0);
    let left = move |x: f32, _: f32| 1.0 - smooth((x - turn) / (width * 0.407).min(560.0));
    let top = |_: f32, y: f32| 1.0 - smooth((y - 10.0) / 190.0);
    let clock = move |x: f32, y: f32| smooth((x - (width - 700.0)) / 320.0) * (1.0 - smooth((y - 85.0) / 260.0));
    let foot = move |_: f32, y: f32| smooth((y - (height - 280.0)) / 215.0);
    // The microphone, the volumes when there is room for them, the music.
    let sounds = height - if width < 900.0 { 156.0 } else { 222.0 };
    let corner = move |x: f32, y: f32| smooth((y - sounds + 90.0) / 100.0) * smooth((x - (width - 450.0)) / 150.0);
    [
        Words {
            area: [32.0, 64.0, (width * 0.42).min(420.0), height - 130.0],
            contrast: TOOLS_CONTRAST,
            veil: Box::new(left),
        },
        Words {
            area: [48.0, 8.0, width - 20.0, 40.0],
            contrast: HOME_CONTRAST,
            veil: Box::new(top),
        },
        Words {
            area: [width - 420.0, 56.0, width - 40.0, 124.0],
            contrast: HOME_CONTRAST,
            veil: Box::new(clock),
        },
        Words {
            area: [40.0, height - 100.0, width - 330.0, height - 8.0],
            contrast: FOOT_CONTRAST,
            veil: Box::new(foot),
        },
        Words {
            area: [width - 290.0, sounds, width - 48.0, height - 24.0],
            contrast: TOOLS_CONTRAST,
            veil: Box::new(corner),
        },
    ]
}

/// The background of a window of `width` × `height` pixels, on a display of this scale: red,
/// green and blue for each pixel.
pub fn paint(scene: &Scene, behind: Behind, width: u32, height: u32, scale: f32) -> Vec<u8> {
    let (width, height) = (width.max(8) as usize, height.max(8) as usize);
    if *scene == Scene::Black {
        // The very same everywhere: no grain.
        return BLACK.map(|channel| channel as u8).repeat(width * height);
    }
    if let Scene::Wall(of) = scene {
        return wall(*of, width, height, scale);
    }
    match behind {
        Behind::Home => home(scene, width, height, scale),
        Behind::Page => page(scene, width, height, scale),
    }
}

/// What a page fades into where it goes on out of sight: `lines` lines of the picture behind the
/// pages from `top` on, each pixel with its opacity, whole at one end and none at the other.
pub fn fading(page: &[u8], width: u32, top: u32, lines: u32, whole_at_top: bool) -> Vec<u8> {
    let row = width as usize * 3;
    let mut out = Vec::with_capacity(lines as usize * width as usize * 4);
    for (number, line) in page
        .chunks_exact(row)
        .skip(top as usize)
        .take(lines as usize)
        .enumerate()
    {
        let down = (number as f32 + 0.5) / lines as f32;
        let there = smooth(if whole_at_top { 1.0 - down } else { down });
        let opacity = (there * 255.0).round() as u8;
        for pixel in line.chunks_exact(3) {
            out.extend([pixel[0], pixel[1], pixel[2], opacity]);
        }
    }
    out
}

/// A small sharp picture of a background, to choose it.
pub fn sample(scene: &Scene, width: u32, height: u32) -> Vec<u8> {
    let (width, height) = (width.max(8) as usize, height.max(8) as usize);
    // Drawn larger: the firs would be lost.
    let canvas = drawn(scene, Behind::Home, width * 3, height * 3).smaller(width, height);
    canvas
        .pixels
        .iter()
        .flat_map(|pixel| pixel.map(|channel| channel.clamp(0.0, 255.0) as u8))
        .collect()
}

/// A little noise: without it, the sky would show steps.
struct Grain(Chance);

impl Grain {
    fn put(&mut self, pixel: Rgb, into: &mut Vec<u8>) {
        let noise = self.0.next();
        // The sum of two: small ones are the most frequent.
        let noise = ((noise & 0xFF) + ((noise >> 8) & 0xFF)) as f32 / 255.0 * 3.0 - 3.0;
        into.extend(pixel.map(|channel| (channel + noise + 0.5).clamp(0.0, 255.0) as u8));
    }
}

fn home(scene: &Scene, width: usize, height: usize, scale: f32) -> Vec<u8> {
    let (wide, high) = (width as f32 / scale, height as f32 / scale);
    let sharp = drawn(scene, Behind::Home, width, height);
    let quarter = || sharp.smaller(width.div_ceil(4), height.div_ceil(4));
    let soft = quarter().blurred(5.0 * scale / 4.0);
    let softer = quarter().blurred(16.0 * scale / 4.0);
    let turn = (wide * 0.28).min(330.0);
    let blur = |x: f32, y: f32| {
        let left = smooth((x - turn) / turn);
        let clock = smooth((x - (wide - 700.0)) / 320.0) * (1.0 - smooth((y - 85.0) / 260.0));
        1.0 - left * (1.0 - clock) * (1.0 - smooth((y - (high - 240.0)) / 150.0))
    };
    let seen = |x: f32, y: f32| {
        let (u, v) = (x / wide, y / high);
        let much = blur(x, y) * 2.0;
        if much <= 0.0 {
            sharp.pixels
                [((v * height as f32) as usize).min(height - 1) * width + ((u * width as f32) as usize).min(width - 1)]
        } else if much < 1.0 {
            mix(
                sharp.pixels[((v * height as f32) as usize).min(height - 1) * width
                    + ((u * width as f32) as usize).min(width - 1)],
                soft.at(u, v),
                much,
            )
        } else {
            mix(soft.at(u, v), softer.at(u, v), much - 1.0)
        }
    };
    // Each place with words gets just as much dark as they need.
    let words = words_of_home(wide, high);
    let mut strengths = [0.0_f32; 5];
    let dark = |strengths: &[f32; 5], x: f32, y: f32| {
        1.0 - words
            .iter()
            .zip(strengths)
            .filter(|(_, strength)| **strength > 0.0)
            .map(|(words, strength)| 1.0 - strength * (words.veil)(x, y))
            .product::<f32>()
    };
    for (number, place) in words.iter().enumerate() {
        let [left, top, right, bottom] = place.area;
        let mut places = Vec::new();
        for row in 0..14 {
            for column in 0..40 {
                let x = left + (right - left) * (column as f32 + 0.5) / 40.0;
                let y = top + (bottom - top) * (row as f32 + 0.5) / 14.0;
                if x > 0.0 && y > 0.0 && x < wide && y < high {
                    places.push((x, y, seen(x, y)));
                }
            }
        }
        while strengths[number] < 0.96 {
            let bright = places
                .iter()
                .map(|(x, y, colour)| brightness(mix(*colour, INK, dark(&strengths, *x, *y))))
                .collect();
            if contrast(bright) >= place.contrast {
                break;
            }
            strengths[number] += 0.03;
        }
    }
    let mut grain = Grain(Chance(4242));
    let mut out = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let y = (y as f32 + 0.5) / scale;
        for x in 0..width {
            let x = (x as f32 + 0.5) / scale;
            grain.put(mix(seen(x, y), INK, dark(&strengths, x, y)), &mut out);
        }
    }
    out
}

/// What the far end of a wall fades into.
const SHADE: Rgb = [21.0, 20.0, 22.0];

fn wall(Wall { paint, light }: Wall, width: usize, height: usize, scale: f32) -> Vec<u8> {
    let paint = paint.map(f32::from);
    let lit = mix(paint, light.map(f32::from), 0.15);
    let dark = mix(SHADE, paint, 0.42);
    let (wide, high) = (width as f32 / scale, height as f32 / scale);
    // Beyond the middle of a window of the usual size, it is half way to the dark.
    let (reach, drop) = (1500.0_f32.max(wide * 1.27), 1060.0_f32.max(high * 1.32));
    let mut grain = Grain(Chance(4244));
    let mut out = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let down = ((y as f32 + 0.5) / scale + 0.06 * high) / drop;
        for x in 0..width {
            let across = ((x as f32 + 0.5) / scale - 0.2 * wide) / reach;
            let far = across.hypot(down).min(1.0) * 2.0;
            let colour = if far < 1.0 {
                mix(lit, paint, far)
            } else {
                mix(paint, dark, far - 1.0)
            };
            grain.put(colour, &mut out);
        }
    }
    out
}

fn page(scene: &Scene, width: usize, height: usize, scale: f32) -> Vec<u8> {
    // Blurred: a quarter of the size is enough.
    let (small_width, small_height) = (width.div_ceil(4), height.div_ceil(4));
    let mut soft = drawn(scene, Behind::Page, small_width, small_height).blurred(24.0 * scale / 4.0);
    let plain = matches!(scene, Scene::Plain);
    if !plain {
        for pixel in &mut soft.pixels {
            let grey = 0.30 * pixel[0] + 0.59 * pixel[1] + 0.11 * pixel[2];
            *pixel = pixel.map(|channel| (grey + (channel - grey) * VIVID).clamp(0.0, 255.0));
        }
    }
    let ink = if plain { PLAIN_INK } else { PAGE_INK };
    let mut dark = if plain { 0.80 } else { 0.62 };
    while dark < 0.95 {
        let bright = soft
            .pixels
            .iter()
            .step_by(37)
            .map(|colour| brightness(mix(*colour, ink, dark)))
            .collect();
        if contrast(bright) >= PAGE_CONTRAST {
            break;
        }
        dark += 0.02;
    }
    let mut grain = Grain(Chance(4243));
    let mut out = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let y = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let colour = soft.at((x as f32 + 0.5) / width as f32, y);
            grain.put(mix(colour, ink, dark), &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colour(pixels: &[u8], width: u32, x: u32, y: u32) -> Rgb {
        let at = ((y * width + x) * 3) as usize;
        [
            f32::from(pixels[at]),
            f32::from(pixels[at + 1]),
            f32::from(pixels[at + 2]),
        ]
    }

    #[test]
    fn words_can_be_read_over_every_background() {
        let white = Scene::Picture {
            width: 2,
            height: 2,
            pixels: vec![255; 12],
        };
        let scenes = Colours::ALL.into_iter().map(Scene::Mountains);
        for scene in scenes.chain([Scene::Plain, Scene::Black, white]) {
            for (width, height) in [(760, 520), (1180, 800), (1920, 1080)] {
                let home = paint(&scene, Behind::Home, width, height, 1.0);
                for place in words_of_home(width as f32, height as f32) {
                    let [left, top, right, bottom] = place.area.map(|at| at.max(0.0) as u32);
                    let bright = (top..bottom.min(height))
                        .step_by(3)
                        .flat_map(|y| (left..right.min(width)).step_by(3).map(move |x| (x, y)))
                        .map(|(x, y)| brightness(colour(&home, width, x, y)))
                        .collect();
                    let contrast = contrast(bright);
                    assert!(
                        contrast > 0.92 * place.contrast,
                        "{scene:?} {width}: {contrast} in {:?}",
                        place.area
                    );
                }
                // `Theme.track`: white, half see-through.
                let tools = |x, y| {
                    let ground = colour(&home, width, x, y);
                    (brightness(mix(ground, [255.0; 3], 0.5)) + 0.05) / (brightness(ground) + 0.05)
                };
                assert!(
                    tools(60, height / 2) > 2.9 && tools(width - 100, height - 60) > 2.9,
                    "{scene:?} {width}"
                );
                let page = paint(&scene, Behind::Page, width, height, 1.0);
                let bright = page
                    .chunks_exact(3)
                    .step_by(11)
                    .map(|pixel| brightness([pixel[0], pixel[1], pixel[2]].map(f32::from)))
                    .collect();
                assert!(contrast(bright) > 8.7, "{scene:?} {width}");
            }
        }
    }

    #[test]
    fn a_page_fades_into_what_is_behind_it() {
        let page: Vec<u8> = (0..60).collect();
        let foot = fading(&page, 2, 6, 4, false);
        assert_eq!(foot.len(), 4 * 2 * 4);
        assert_eq!(foot[..3], page[36..39]);
        assert!(foot[3] < 20 && foot[31] > 235);
        // Never past the end of the picture.
        assert_eq!(fading(&page, 2, 8, 4, true).len(), 2 * 2 * 4);
        assert!(fading(&page, 2, 0, 4, true)[3] > 235);
    }

    #[test]
    fn a_dark_device_stands_out() {
        for colours in Colours::ALL {
            let home = paint(&Scene::Mountains(colours), Behind::Home, 1180, 800, 1.0);
            let mut bright: Vec<f32> = (180..460)
                .step_by(5)
                .flat_map(|y| (560..920).step_by(5).map(move |x| (x, y)))
                .map(|(x, y)| brightness(colour(&home, 1180, x, y)))
                .collect();
            bright.sort_by(f32::total_cmp);
            let contrast = (bright[bright.len() / 2] + 0.05) / (0.0155 + 0.05);
            assert!(contrast > 4.0, "{colours:?}: {contrast}");
        }
    }

    #[test]
    fn any_size_is_filled_and_always_the_same() {
        let scene = Scene::Mountains(Colours::Dusk);
        for (width, height, scale) in [(8, 8, 1.0), (1330, 650, 1.25), (300, 1700, 1.5)] {
            for behind in [Behind::Home, Behind::Page] {
                let picture = paint(&scene, behind, width, height, scale);
                assert_eq!(picture.len(), (width * height * 3) as usize);
                assert_eq!(picture, paint(&scene, behind, width, height, scale));
            }
        }
        assert_eq!(sample(&Scene::Mountains(Colours::Rose), 120, 68).len(), 120 * 68 * 3);
        for colours in Colours::ALL {
            assert_eq!(Colours::from_id(colours.id()), Some(colours));
        }
    }

    /// To look at them: `RIGSAPP_SNAPSHOTS=1 cargo test -p rigsapp-backdrop look -- --nocapture`.
    #[test]
    fn look_at_them() {
        if std::env::var_os("RIGSAPP_SNAPSHOTS").is_none() {
            return;
        }
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/preview");
        std::fs::create_dir_all(&folder).unwrap();
        let scenes = Colours::ALL
            .into_iter()
            .map(|colours| (colours.id(), Scene::Mountains(colours)));
        for (name, scene) in scenes.chain([("plain", Scene::Plain), ("black", Scene::Black)]) {
            for (page, behind) in [("home", Behind::Home), ("page", Behind::Page)] {
                let started = std::time::Instant::now();
                let picture = paint(&scene, behind, 1180, 800, 1.0);
                println!("{name} {page}: {} ms", started.elapsed().as_millis());
                let mut file = b"P6 1180 800 255\n".to_vec();
                file.extend(picture);
                std::fs::write(folder.join(format!("backdrop-{name}-{page}.ppm")), file).unwrap();
            }
        }
    }
}
