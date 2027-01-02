//! From a camera's picture to the one programs get.
//!
//! Everything but the last step works on a small copy of the picture, about 320 × 180: the
//! person is cut out of it, the outline refined by following the edges of the picture (a guided
//! filter), and the background blurred without the person's own colours, which would make a halo.
//! The last step brings the outline and the background to full size, line by line.

#![allow(unsafe_code)]

use crate::adjust::Person;
use crate::network::Network;
use crate::settings::Effect;

/// How many lines the small copy has, about.
const SMALL_LINES: usize = 180;
/// The outline follows the edges of the picture this far (in points of the small copy)…
const EDGE_REACH: usize = 4;
/// …where they are sharper than this (variance of the brightness, from 0 to 1).
const EDGE_FLOOR: f32 = 0.0008;
/// Below this, a point of the small picture is not the person at all.
const NOBODY: f32 = 0.001;

/// A picture as cameras give them (NV12): a brightness per point, then a colour (U, V) for each
/// square of four.
pub struct Frame<'a> {
    pub width: usize,
    pub height: usize,
    /// Bytes from a line to the next, for both.
    pub stride: usize,
    pub luma: &'a mut [u8],
    pub chroma: &'a mut [u8],
}

impl Frame<'_> {
    /// Its planes hold the whole picture.
    pub(crate) fn whole(&self) -> bool {
        let lines = |count: usize| (count.max(1) - 1) * self.stride + self.width;
        (32..=8192).contains(&self.width)
            && (32..=8192).contains(&self.height)
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
            && self.stride >= self.width
            && self.luma.len() >= lines(self.height)
            && self.chroma.len() >= lines(self.height / 2)
    }
}

/// A picture to put behind, without gaps between its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub luma: Vec<u8>,
    pub chroma: Vec<u8>,
}

impl Picture {
    /// From red, green, blue and unused bytes. Odd sizes lose their last column or line.
    pub fn from_rgba(width: usize, height: usize, rgba: &[u8]) -> Option<Self> {
        if width < 2 || height < 2 || rgba.len() < width.checked_mul(height)?.checked_mul(4)? {
            return None;
        }
        let line = width * 4;
        let (width, height) = (width & !1, height & !1);
        let mut luma = Vec::with_capacity(width * height);
        let mut chroma = Vec::with_capacity(width * height / 2);
        for y in 0..height {
            for x in 0..width {
                let at = y * line + x * 4;
                let [r, g, b] = [rgba[at], rgba[at + 1], rgba[at + 2]].map(f32::from);
                luma.push((16.5 + 0.257 * r + 0.504 * g + 0.098 * b) as u8);
            }
        }
        for y in (0..height).step_by(2) {
            for x in (0..width).step_by(2) {
                let mean = |channel: usize| {
                    let at = y * line + x * 4 + channel;
                    [at, at + 4, at + line, at + line + 4]
                        .iter()
                        .map(|at| f32::from(rgba[*at]))
                        .sum::<f32>()
                        / 4.0
                };
                let (r, g, b) = (mean(0), mean(1), mean(2));
                chroma.push((128.5 - 0.148 * r - 0.291 * g + 0.439 * b) as u8);
                chroma.push((128.5 + 0.439 * r - 0.368 * g - 0.071 * b) as u8);
            }
        }
        Some(Self {
            width,
            height,
            luma,
            chroma,
        })
    }

    /// Fills `width` × `height`: scaled without distortion, what is too wide or too high cut
    /// equally on both sides.
    fn filling(&self, width: usize, height: usize) -> Self {
        let scale = (self.width as f32 / width as f32).min(self.height as f32 / height as f32);
        let left = (self.width as f32 - width as f32 * scale) / 2.0;
        let top = (self.height as f32 - height as f32 * scale) / 2.0;
        let colours = |plane, factor: usize, channels| {
            let divided = factor as f32;
            resample(
                plane,
                (self.width / factor, self.height / factor, channels),
                (left / divided, top / divided, scale),
                (width / factor, height / factor),
            )
        };
        Self {
            width,
            height,
            luma: colours(&self.luma, 1, 1),
            chroma: colours(&self.chroma, 2, 2),
        }
    }
}

/// `to` points, each the mean of the `scale` × `scale` points it covers, from the corner given.
fn resample(
    plane: &[u8],
    (width, height, channels): (usize, usize, usize),
    (left, top, scale): (f32, f32, f32),
    (to_width, to_height): (usize, usize),
) -> Vec<u8> {
    // For each output point: the first source point, and how much each one counts.
    let axis = |count: usize, from: f32, last: usize| -> Vec<(usize, Vec<f32>)> {
        (0..count)
            .map(|at| {
                // As wide as an output point, one source point at least: enlarging then mixes
                // the two nearest.
                let centre = from + (at as f32 + 0.5) * scale;
                let half = scale.max(1.0) / 2.0;
                let (start, end) = (centre - half, centre + half);
                let first = (start.floor().max(0.0) as usize).min(last);
                let mut parts = Vec::new();
                for source in first..=last {
                    let part = end.min(source as f32 + 1.0) - start.max(source as f32);
                    if part <= 0.0 && !parts.is_empty() {
                        break;
                    }
                    parts.push(part.max(0.0));
                }
                let sum: f32 = parts.iter().sum();
                if sum <= 0.0 {
                    return (first, vec![1.0]);
                }
                parts.iter_mut().for_each(|part| *part /= sum);
                (first, parts)
            })
            .collect()
    };
    let columns = axis(to_width, left, width - 1);
    let lines = axis(to_height, top, height - 1);
    let mut result = Vec::with_capacity(to_width * to_height * channels);
    let mut line = vec![0f32; width * channels];
    for (first, parts) in &lines {
        line.fill(0.0);
        for (at, part) in parts.iter().enumerate() {
            let source = &plane[(first + at) * width * channels..][..width * channels];
            for (sum, value) in line.iter_mut().zip(source) {
                *sum += f32::from(*value) * part;
            }
        }
        for (first, parts) in &columns {
            for channel in 0..channels {
                let sum: f32 = parts
                    .iter()
                    .enumerate()
                    .map(|(at, part)| line[(first + at) * channels + channel] * part)
                    .sum();
                result.push((sum + 0.5) as u8);
            }
        }
    }
    result
}

/// A plane of the small copy.
type Plane = Vec<f32>;

/// Where each full-size point falls between the points of the small copy.
struct Axis {
    /// The first of the two around it, and how far it is towards the second.
    near: Vec<u32>,
    far: Vec<f32>,
}

impl Axis {
    fn new(full: usize, step: usize, small: usize) -> Self {
        let place = |at: usize| ((at as f32 + 0.5) / step as f32 - 0.5).clamp(0.0, (small - 1) as f32);
        let near = |at: usize| (place(at) as usize).min(small.saturating_sub(2));
        Self {
            near: (0..full).map(|at| near(at) as u32).collect(),
            far: (0..full).map(|at| place(at) - near(at) as f32).collect(),
        }
    }
}

/// What depends on the size of the pictures.
struct Sizes {
    width: usize,
    height: usize,
    /// A point of the small copy stands for `step` × `step`.
    step: usize,
    small_width: usize,
    small_height: usize,
    columns: Axis,
    lines: Axis,
    /// The same for the colours, half as many.
    chroma_columns: Axis,
    chroma_lines: Axis,
    /// The small copy: brightness, U, V.
    colours: [Plane; 3],
    /// The person, from 0 to 1, smoothed over time, as the network sees it.
    person: Plane,
    /// The outline: brightness × `slope` + `base`.
    slope: Plane,
    base: Plane,
    /// The blurred background: brightness, U, V.
    blurred: [Plane; 3],
    work: [Plane; 5],
    /// Lines at full height, still as short as the small copy.
    line: [Vec<f32>; 4],
    alpha: Vec<u16>,
    behind: Vec<u8>,
    /// The picture behind, at the size of the frame.
    filled: Option<(u64, Picture)>,
}

impl Sizes {
    fn new(width: usize, height: usize, seen: usize) -> Self {
        // Even: a point of the small copy covers whole colour squares.
        let step = (height.min(width) / SMALL_LINES).max(2) & !1;
        let (small_width, small_height) = (width.div_ceil(step), height.div_ceil(step));
        let plane = || vec![0.0; small_width * small_height];
        let line = || vec![0.0; small_width];
        Self {
            width,
            height,
            step,
            small_width,
            small_height,
            columns: Axis::new(width, step, small_width),
            lines: Axis::new(height, step, small_height),
            chroma_columns: Axis::new(width / 2, step / 2, small_width),
            chroma_lines: Axis::new(height / 2, step / 2, small_height),
            colours: [plane(), plane(), plane()],
            person: vec![0.0; seen],
            slope: plane(),
            base: plane(),
            blurred: [plane(), plane(), plane()],
            work: [plane(), plane(), plane(), plane(), plane()],
            line: [line(), line(), line(), line()],
            alpha: vec![0; width],
            behind: vec![0; width],
            filled: None,
        }
    }
}

/// Applies an effect to one picture after another. Kept between them: the person moves little.
pub struct Backdrop {
    network: Network,
    sizes: Option<Sizes>,
    sharp: bool,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self::new()
    }
}

impl Backdrop {
    pub fn new() -> Self {
        Self {
            network: Network::load(include_bytes!("../model/person.bin")).expect("embedded, and tested"),
            sizes: None,
            sharp: false,
        }
    }

    /// The outline of the person is cut sharp, or soft.
    pub fn set_sharp(&mut self, sharp: bool) {
        self.sharp = sharp;
    }

    /// `picture`: what [`Effect::Picture`] puts behind, and a number that changes with it.
    /// `false`: the picture was left as it was (no effect, or a size this cannot treat).
    pub fn apply(&mut self, frame: &mut Frame, effect: Effect, picture: Option<(u64, &Picture)>) -> bool {
        let picture = match effect {
            Effect::Off => return false,
            Effect::Blur(_) => None,
            Effect::Picture => match picture {
                Some(picture) => Some(picture),
                None => return false,
            },
        };
        if !frame.whole() {
            return false;
        }
        let sizes = sizes_for(&mut self.sizes, &self.network, frame);
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: this processor has AVX2 and FMA.
            unsafe { shrink_wide(sizes, frame) };
            cut_out(&mut self.network, sizes);
            if self.sharp {
                sharpen(sizes);
            }
            // SAFETY: as above.
            unsafe { compose_wide(sizes, frame, effect, picture) };
            return true;
        }
        shrink(sizes, frame);
        cut_out(&mut self.network, sizes);
        if self.sharp {
            sharpen(sizes);
        }
        compose(sizes, frame, effect, picture);
        true
    }

    /// Where the person is in a picture, which is left as it is.
    pub(crate) fn person(&mut self, frame: &Frame) -> Option<Person> {
        if !frame.whole() {
            return None;
        }
        let sizes = sizes_for(&mut self.sizes, &self.network, frame);
        shrink(sizes, frame);
        cut_out(&mut self.network, sizes);
        Person::find(&sizes.person, self.network.output_shape().width)
    }

    /// Forgets the last pictures: the camera stopped.
    pub fn rest(&mut self) {
        self.sizes = None;
    }
}

/// Those kept from the last picture, or new ones when the size changed.
fn sizes_for<'a>(kept: &'a mut Option<Sizes>, network: &Network, frame: &Frame) -> &'a mut Sizes {
    let seen = network.output_shape();
    let same = |sizes: &Sizes| (sizes.width, sizes.height) == (frame.width, frame.height);
    if !kept.as_ref().is_some_and(same) {
        *kept = None;
    }
    kept.get_or_insert_with(|| Sizes::new(frame.width, frame.height, seen.width * seen.height))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn shrink_wide(sizes: &mut Sizes, frame: &Frame) {
    shrink(sizes, frame);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn compose_wide(sizes: &mut Sizes, frame: &mut Frame, effect: Effect, picture: Option<(u64, &Picture)>) {
    compose(sizes, frame, effect, picture);
}

/// Makes the small copy: each point is the mean of those it stands for.
#[inline(always)]
fn shrink(sizes: &mut Sizes, frame: &Frame) {
    let [luma, u, v] = &mut sizes.colours;
    let half = sizes.step / 2;
    let mut sums = vec![0u32; frame.width];
    for small in 0..sizes.small_height {
        let row = small * sizes.small_width..(small + 1) * sizes.small_width;
        let lines = small * sizes.step..((small + 1) * sizes.step).min(frame.height);
        let count = lines.len();
        sums.fill(0);
        for y in lines {
            let line = &frame.luma[y * frame.stride..][..frame.width];
            for (sum, value) in sums.iter_mut().zip(line) {
                *sum += u32::from(*value);
            }
        }
        for (mean, group) in luma[row.clone()].iter_mut().zip(sums.chunks(sizes.step)) {
            *mean = group.iter().sum::<u32>() as f32 / (group.len() * count) as f32;
        }
        let lines = small * half..((small + 1) * half).min(frame.height / 2);
        let count = lines.len();
        sums.fill(0);
        for y in lines {
            let line = &frame.chroma[y * frame.stride..][..frame.width];
            for (sum, value) in sums.iter_mut().zip(line) {
                *sum += u32::from(*value);
            }
        }
        for ((u, v), group) in u[row.clone()].iter_mut().zip(&mut v[row]).zip(sums.chunks(sizes.step)) {
            let points = (group.len() / 2 * count) as f32;
            *u = group.iter().step_by(2).sum::<u32>() as f32 / points;
            *v = group.iter().skip(1).step_by(2).sum::<u32>() as f32 / points;
        }
    }
}

/// Where the point `at` of `to` falls among `from`: the two around it, and how far it is
/// towards the second.
fn between(at: usize, to: usize, from: usize) -> (usize, usize, f32) {
    let place = ((at as f32 + 0.5) * from as f32 / to as f32 - 0.5).clamp(0.0, (from - 1) as f32);
    let near = place as usize;
    (near, (near + 1).min(from - 1), place - near as f32)
}

/// Finds the person in the small copy, then the outline that follows the picture's edges.
fn cut_out(network: &mut Network, sizes: &mut Sizes) {
    let seen = network.input_shape();
    let (width, height) = (sizes.small_width, sizes.small_height);
    let columns: Vec<_> = (0..seen.width).map(|x| between(x, seen.width, width)).collect();
    let [luma, u, v] = &sizes.colours;
    for (y, line) in network.input().chunks_exact_mut(seen.width * 3).enumerate() {
        let (top, bottom, down) = between(y, seen.height, height);
        for (point, (left, right, along)) in line.chunks_exact_mut(3).zip(&columns) {
            let at = |plane: &[f32]| {
                let row = |y: usize| {
                    let (one, two) = (plane[y * width + left], plane[y * width + right]);
                    one + (two - one) * along
                };
                let (one, two) = (row(top), row(bottom));
                one + (two - one) * down
            };
            let (y, u, v) = ((at(luma) - 16.0) * 1.164, at(u) - 128.0, at(v) - 128.0);
            for (channel, value) in point
                .iter_mut()
                .zip([y + 1.596 * v, y - 0.392 * u - 0.813 * v, y + 2.017 * u])
            {
                *channel = (value / 255.0).clamp(0.0, 1.0);
            }
        }
    }
    for (kept, new) in sizes.person.iter_mut().zip(network.run()) {
        // Steady where nothing moves, quick where something does.
        let change = new - *kept;
        *kept += change * (0.4 + change.abs()).min(1.0);
        // Numbers next to nothing are very slow to compute with: with nobody in front of an even
        // wall, a picture took five times as long.
        if *kept < NOBODY {
            *kept = 0.0;
        }
    }

    // The outline: over each small area, the line that best gives the person from the
    // brightness (He, Sun and Tang, "Guided Image Filtering", 2010).
    let [guide, person, both, square, spare] = &mut sizes.work;
    for (at, (guide, person)) in guide.iter_mut().zip(person.iter_mut()).enumerate() {
        let (top, bottom, down) = between(at / width, height, seen.height);
        let (left, right, along) = between(at % width, width, seen.width);
        let row = |y: usize| {
            let (one, two) = (
                sizes.person[y * seen.width + left],
                sizes.person[y * seen.width + right],
            );
            one + (two - one) * along
        };
        let (one, two) = (row(top), row(bottom));
        *person = one + (two - one) * down;
        *guide = luma[at] / 255.0;
        both[at] = *guide * *person;
        square[at] = *guide * *guide;
    }
    for plane in [&mut *guide, &mut *person, &mut *both, &mut *square] {
        average(plane, spare, width, EDGE_REACH);
    }
    for at in 0..width * height {
        let slope = (both[at] - guide[at] * person[at]) / (square[at] - guide[at] * guide[at] + EDGE_FLOOR);
        // For brightness from 0 to 255.
        sizes.slope[at] = slope / 255.0;
        sizes.base[at] = person[at] - slope * guide[at];
    }
    average(&mut sizes.slope, spare, width, EDGE_REACH);
    average(&mut sizes.base, spare, width, EDGE_REACH);
}

/// From nobody to the person in a quarter of the way.
fn sharpen(sizes: &mut Sizes) {
    const STEEP: f32 = 4.0;
    for (slope, base) in sizes.slope.iter_mut().zip(&mut sizes.base) {
        *slope *= STEEP;
        *base = (*base - 0.5) * STEEP + 0.5;
    }
}

/// Replaces each point by the mean of those within `reach`, along both sides.
fn average(plane: &mut [f32], spare: &mut [f32], width: usize, reach: usize) {
    let height = plane.len() / width;
    let inside = |at: usize, count: usize| (at.saturating_sub(reach), (at + reach + 1).min(count));
    for (line, out) in plane.chunks_exact(width).zip(spare.chunks_exact_mut(width)) {
        let mut sum: f32 = line[..reach.min(width)].iter().sum();
        for (x, out) in out.iter_mut().enumerate() {
            let (start, end) = inside(x, width);
            if x + reach < width {
                sum += line[x + reach];
            }
            *out = sum / (end - start) as f32;
            if x >= reach {
                sum -= line[x - reach];
            }
        }
    }
    let mut sums = vec![0f32; width];
    let add = |sums: &mut [f32], y: usize, sign: f32| {
        for (sum, value) in sums.iter_mut().zip(&spare[y * width..][..width]) {
            *sum += value * sign;
        }
    };
    for y in 0..reach.min(height) {
        add(&mut sums, y, 1.0);
    }
    for (y, line) in plane.chunks_exact_mut(width).enumerate() {
        let (start, end) = inside(y, height);
        if y + reach < height {
            add(&mut sums, y + reach, 1.0);
        }
        let share = 1.0 / (end - start) as f32;
        for (out, sum) in line.iter_mut().zip(&sums) {
            *out = sum * share;
        }
        if y >= reach {
            add(&mut sums, y - reach, -1.0);
        }
    }
}

/// Blurs what is behind the person. Each point counts for how little it belongs to the person:
/// their colours do not run into the background.
fn blur(sizes: &mut Sizes, strength: u8) {
    let [weight, spare, ..] = &mut sizes.work;
    for (at, weight) in weight.iter_mut().enumerate() {
        let person = sizes.slope[at] * sizes.colours[0][at] + sizes.base[at];
        // Never nothing: a face filling the picture still needs something behind it.
        *weight = (1.0 - person * 1.25).clamp(0.002, 1.0);
    }
    for (blurred, colours) in sizes.blurred.iter_mut().zip(&sizes.colours) {
        for ((out, colour), weight) in blurred.iter_mut().zip(colours).zip(weight.iter()) {
            *out = colour * weight;
        }
    }
    // Three means in a row are nearly a Gaussian blur.
    let reach = 1 + usize::from(strength.clamp(1, 100) - 1) * 11 / 99;
    let [luma, u, v] = &mut sizes.blurred;
    for plane in [&mut *luma, &mut *u, &mut *v, &mut *weight] {
        for _ in 0..3 {
            average(plane, spare, sizes.small_width, reach);
        }
    }
    for plane in [luma, u, v] {
        for (value, weight) in plane.iter_mut().zip(weight.iter()) {
            *value = (*value / weight.max(0.000_1)).clamp(0.0, 255.0);
        }
    }
}

/// The line `y` of a small plane, at full height.
#[inline(always)]
fn line_of(plane: &[f32], width: usize, lines: &Axis, y: usize, out: &mut [f32]) {
    let (near, far) = (lines.near[y] as usize, lines.far[y]);
    let one = &plane[near * width..][..width];
    let next = (near + 1).min(plane.len() / width - 1);
    let two = &plane[next * width..][..width];
    for ((out, one), two) in out.iter_mut().zip(one).zip(two) {
        *out = one + (two - one) * far;
    }
}

/// The outline from its two parts and the brightness, as a number of 256ths. Steeper than what
/// the network says: half-transparent points show the wrong background.
#[inline(always)]
fn alpha(slope: f32, base: f32, brightness: u8) -> u16 {
    ((((slope * f32::from(brightness) + base) - 0.58) * 1.8 + 0.5).clamp(0.0, 1.0) * 256.0) as u16
}

#[inline(always)]
fn mix(front: &mut u8, behind: u8, alpha: u16) {
    *front = ((u16::from(*front) * alpha + u16::from(behind) * (256 - alpha)) >> 8) as u8;
}

#[inline(always)]
fn compose(sizes: &mut Sizes, frame: &mut Frame, effect: Effect, picture: Option<(u64, &Picture)>) {
    let (width, height, small) = (sizes.width, sizes.height, sizes.small_width);
    if let Some((number, picture)) = picture {
        if sizes.filled.as_ref().is_none_or(|(of, _)| *of != number) {
            sizes.filled = Some((number, picture.filling(width, height)));
        }
    } else {
        sizes.filled = None;
        if let Effect::Blur(strength) = effect {
            blur(sizes, strength);
        }
    }
    let filled = sizes.filled.as_ref().map(|(_, picture)| picture);
    let [slope, base, one, two] = &mut sizes.line;
    for y in 0..height {
        line_of(&sizes.slope, small, &sizes.lines, y, slope);
        line_of(&sizes.base, small, &sizes.lines, y, base);
        let front = &mut frame.luma[y * frame.stride..][..width];
        let places = sizes.columns.near.iter().zip(&sizes.columns.far);
        for ((out, brightness), (near, far)) in sizes.alpha.iter_mut().zip(front.iter()).zip(places) {
            let near = *near as usize;
            *out = alpha(
                slope[near] + (slope[near + 1] - slope[near]) * far,
                base[near] + (base[near + 1] - base[near]) * far,
                *brightness,
            );
        }
        // The colours use the outline of the first of their two lines.
        if y % 2 == 0 {
            let row = y / 2;
            let colours = &mut frame.chroma[row * frame.stride..][..width];
            let behind = match filled {
                Some(picture) => &picture.chroma[row * width..][..width],
                None => {
                    line_of(&sizes.blurred[1], small, &sizes.chroma_lines, row, one);
                    line_of(&sizes.blurred[2], small, &sizes.chroma_lines, row, two);
                    let places = sizes.chroma_columns.near.iter().zip(&sizes.chroma_columns.far);
                    for (pair, (near, far)) in sizes.behind.chunks_exact_mut(2).zip(places) {
                        let near = *near as usize;
                        pair[0] = (one[near] + (one[near + 1] - one[near]) * far + 0.5) as u8;
                        pair[1] = (two[near] + (two[near + 1] - two[near]) * far + 0.5) as u8;
                    }
                    &sizes.behind
                }
            };
            for ((pair, behind), alpha) in colours
                .chunks_exact_mut(2)
                .zip(behind.chunks_exact(2))
                .zip(sizes.alpha.iter().step_by(2))
            {
                mix(&mut pair[0], behind[0], *alpha);
                mix(&mut pair[1], behind[1], *alpha);
            }
        }
        let behind = match filled {
            Some(picture) => &picture.luma[y * width..][..width],
            None => {
                line_of(&sizes.blurred[0], small, &sizes.lines, y, one);
                let places = sizes.columns.near.iter().zip(&sizes.columns.far);
                for (out, (near, far)) in sizes.behind.iter_mut().zip(places) {
                    let near = *near as usize;
                    *out = (one[near] + (one[near + 1] - one[near]) * far + 0.5) as u8;
                }
                &sizes.behind
            }
        };
        for ((front, behind), alpha) in front.iter_mut().zip(behind).zip(&sizes.alpha) {
            mix(front, *behind, *alpha);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey picture with a darker square: nobody in it.
    fn scene(width: usize, height: usize, stride: usize) -> (Vec<u8>, Vec<u8>) {
        let luma = (0..height * stride)
            .map(|at| {
                let (x, y) = (at % stride, at / stride);
                if x >= width {
                    7
                } else if (x / 16 + y / 16) % 2 == 0 {
                    60
                } else {
                    180
                }
            })
            .collect();
        (luma, vec![128; height / 2 * stride])
    }

    #[test]
    fn blurs_a_picture_without_anyone_and_nothing_beyond_it() {
        let mut backdrop = Backdrop::new();
        for (width, height, stride) in [
            (640, 360, 704),
            (640, 480, 640),
            (320, 180, 320),
            (180, 320, 192),
            (32, 32, 32),
        ] {
            let (mut luma, mut chroma) = scene(width, height, stride);
            let mut frame = Frame {
                width,
                height,
                stride,
                luma: &mut luma,
                chroma: &mut chroma,
            };
            assert!(backdrop.apply(&mut frame, Effect::Blur(100), None));
            assert!(
                luma.iter()
                    .enumerate()
                    .all(|(at, value)| at % stride < width || *value == 7)
            );
            if width == 640 {
                let middle = luma[height / 2 * stride + width / 2];
                assert!((90..150).contains(&middle), "{middle}");
            }
            assert!(chroma.iter().all(|value| value.abs_diff(128) <= 1));
        }
    }

    #[test]
    fn an_empty_picture_leaves_no_tiny_numbers() {
        let mut backdrop = Backdrop::new();
        for _ in 0..20 {
            let (mut luma, mut chroma) = (vec![90; 640 * 360], vec![128; 640 * 180]);
            let mut frame = Frame {
                width: 640,
                height: 360,
                stride: 640,
                luma: &mut luma,
                chroma: &mut chroma,
            };
            assert!(backdrop.apply(&mut frame, Effect::Blur(60), None));
        }
        let person = &backdrop.sizes.as_ref().unwrap().person;
        assert!(person.iter().all(|value| *value == 0.0 || *value >= NOBODY));
    }

    #[test]
    fn leaves_alone_what_it_cannot_treat() {
        let mut backdrop = Backdrop::new();
        let (mut luma, mut chroma) = scene(64, 64, 64);
        let before = luma.clone();
        let picture = Picture::from_rgba(2, 2, &[255; 16]).unwrap();
        for (width, effect, given) in [
            (64, Effect::Off, None),
            (64, Effect::Picture, None),
            (63, Effect::Blur(50), None),
            (128, Effect::Blur(50), None),
            (0, Effect::Picture, Some((1, &picture))),
        ] {
            let mut frame = Frame {
                width,
                height: 64,
                stride: 64,
                luma: &mut luma,
                chroma: &mut chroma,
            };
            assert!(!backdrop.apply(&mut frame, effect, given));
        }
        assert_eq!(luma, before);
    }

    #[test]
    fn a_picture_fills_the_frame_and_follows_changes() {
        let mut backdrop = Backdrop::new();
        let white = Picture::from_rgba(3, 5, &[255; 60]).unwrap();
        let black = Picture::from_rgba(400, 200, &[0; 320_000]).unwrap();
        for (number, picture, expected) in [(1, &white, 235), (2, &black, 16)] {
            let (mut luma, mut chroma) = scene(320, 180, 320);
            let mut frame = Frame {
                width: 320,
                height: 180,
                stride: 320,
                luma: &mut luma,
                chroma: &mut chroma,
            };
            assert!(backdrop.apply(&mut frame, Effect::Picture, Some((number, picture))));
            let near = luma.iter().filter(|value| value.abs_diff(expected) <= 3).count();
            assert!(near * 10 > luma.len() * 9, "{near} of {}", luma.len());
        }
    }

    #[test]
    fn scaling_cuts_the_sides_and_keeps_the_middle() {
        // Three columns: black, white, black; twice as wide as high, wanted square.
        let mut rgba = vec![0; 40 * 20 * 4];
        for (at, pixel) in rgba.chunks_exact_mut(4).enumerate() {
            if (10..30).contains(&(at % 40)) {
                pixel.fill(255);
            }
        }
        let filled = Picture::from_rgba(40, 20, &rgba).unwrap().filling(100, 100);
        assert_eq!((filled.luma.len(), filled.chroma.len()), (10_000, 5000));
        // The outer points mix with what was cut.
        assert!(
            filled
                .luma
                .iter()
                .enumerate()
                .all(|(at, value)| !(3..97).contains(&(at % 100)) || *value == 235)
        );
        assert!(Picture::from_rgba(40, 20, &rgba[1..]).is_none());
        assert!(Picture::from_rgba(1, 20, &rgba).is_none());
    }
}
