//! What the menu is painted on: smooth shapes, the icons (`icons/*.svg`, of the same family as
//! those of Rigsapp's window), the devices' pictures and the outlines of the letters
//! (`letters.rs`), in memory. No Win32.

use rigsapp_core::device_pictures::Picture;

/// Red, green, blue.
pub type Colour = [u8; 3];

/// Lines a pixel is cut in to smooth an edge; along a line it is exact.
const CUTS: u32 = 5;
/// The same for letters, whose thin lines show every step.
const LETTER_CUTS: u32 = 12;
/// The side of the icons' own drawing.
const ICON_UNITS: f32 = 256.0;

/// A rectangle, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    pub fn right(self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub fn holds(self, x: i32, y: i32) -> bool {
        (self.x..self.right()).contains(&x) && (self.y..self.bottom()).contains(&y)
    }
}

pub type Point = (f32, f32);

/// Rows from the top, four bytes per pixel (blue, green, red, unused), as Windows' bitmaps.
#[derive(Clone)]
pub struct Canvas {
    width: i32,
    height: i32,
    pub bgra: Vec<u8>,
}

impl Canvas {
    pub fn new(width: i32, height: i32, [r, g, b]: Colour) -> Self {
        let count = usize::try_from(width.max(0) * height.max(0)).unwrap_or(0);
        Self {
            width: width.max(0),
            height: height.max(0),
            bgra: [b, g, r, 0xFF].repeat(count),
        }
    }

    fn mix(&mut self, x: i32, y: i32, colour: Colour, opacity: f32) {
        if !(0..self.width).contains(&x) || !(0..self.height).contains(&y) {
            return;
        }
        // In the canvas, checked above.
        let at = (y * self.width + x) as usize * 4;
        for (channel, new) in self.bgra[at..at + 3].iter_mut().zip(colour.iter().rev()) {
            let old = f32::from(*channel);
            // Between two bytes.
            *channel = (old + (f32::from(*new) - old) * opacity.clamp(0.0, 1.0)).round() as u8;
        }
    }

    /// A rectangle with rounded corners.
    pub fn block(&mut self, area: Area, radius: f32, colour: Colour, opacity: f32) {
        let (left, top) = (area.x as f32, area.y as f32);
        let (right, bottom) = (area.right() as f32, area.bottom() as f32);
        self.round(left, top, right, bottom, radius, colour, opacity);
    }

    #[allow(clippy::too_many_arguments)] // Four sides, and how it is painted.
    pub fn round(&mut self, left: f32, top: f32, right: f32, bottom: f32, radius: f32, colour: Colour, opacity: f32) {
        if right <= left || bottom <= top {
            return;
        }
        let radius = radius.min((right - left) / 2.0).min((bottom - top) / 2.0).max(0.0);
        let mut shape = Vec::new();
        let corners = [
            (right - radius, top + radius, -90.0_f32),
            (right - radius, bottom - radius, 0.0),
            (left + radius, bottom - radius, 90.0),
            (left + radius, top + radius, 180.0),
        ];
        for (x, y, from) in corners {
            for step in 0..=8_u8 {
                let angle = (from + f32::from(step) * 11.25).to_radians();
                shape.push((x + radius * angle.cos(), y + radius * angle.sin()));
            }
        }
        self.fill(&[shape], colour, opacity);
    }

    /// The inside of closed shapes, one path: where they turn against one another, a hole.
    fn fill(&mut self, shapes: &[Vec<Point>], colour: Colour, opacity: f32) {
        self.fill_finely(shapes, colour, opacity, CUTS);
    }

    /// The outlines of letters.
    pub fn letters(&mut self, shapes: &[Vec<Point>], colour: Colour, opacity: f32) {
        self.fill_finely(shapes, colour, opacity, LETTER_CUTS);
    }

    fn fill_finely(&mut self, shapes: &[Vec<Point>], colour: Colour, opacity: f32, cuts: u32) {
        let points = || shapes.iter().flatten();
        let low = points().map(|p| p.1).fold(f32::INFINITY, f32::min);
        let high = points().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
        let left = points().map(|p| p.0).fold(f32::INFINITY, f32::min);
        let right = points().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
        if low >= high {
            return;
        }
        let first = (low.floor() as i32).max(0);
        let last = (high.ceil() as i32).min(self.height);
        // Only the columns they may cover.
        let start = (left.floor() as i32).clamp(0, self.width);
        let end = (right.ceil() as i32).clamp(start, self.width);
        let mut covered = vec![0.0_f32; (end - start) as usize];
        let mut crossings: Vec<(f32, i32)> = Vec::new();
        for y in first..last {
            covered.fill(0.0);
            for cut in 0..cuts {
                let at = y as f32 + (cut as f32 + 0.5) / cuts as f32;
                crossings.clear();
                for shape in shapes {
                    let next = shape.iter().cycle().skip(1);
                    for (&(x1, y1), &(x2, y2)) in shape.iter().zip(next) {
                        if (y1 <= at) != (y2 <= at) {
                            let x = x1 + (at - y1) / (y2 - y1) * (x2 - x1);
                            crossings.push((x - start as f32, if y1 < y2 { 1 } else { -1 }));
                        }
                    }
                }
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut turns = 0;
                for pair in crossings.windows(2) {
                    turns += pair[0].1;
                    if turns != 0 {
                        cover(&mut covered, pair[0].0, pair[1].0, cuts);
                    }
                }
            }
            for (x, &part) in (start..).zip(&covered) {
                if part > 0.0 {
                    self.mix(x, y, colour, opacity * part);
                }
            }
        }
    }

    /// A line `thick` pixels wide through these points, which go from left to right.
    pub fn line(&mut self, points: &[Point], thick: f32, colour: Colour) {
        // Measured up and down, a slope is as thick as the rest.
        let edge = |side: f32| {
            points.iter().enumerate().map(move |(at, &(x, y))| {
                let (before, after) = (points[at.saturating_sub(1)], points[(at + 1).min(points.len() - 1)]);
                let slope = (after.1 - before.1) / (after.0 - before.0).max(0.001);
                (x, y + side * thick / 2.0 * (1.0 + slope * slope).sqrt())
            })
        };
        let shape: Vec<Point> = edge(-1.0).chain(edge(1.0).rev()).collect();
        self.fill_finely(&[shape], colour, 1.0, LETTER_CUTS);
    }

    /// A rounded rectangle whose colours go from left to right.
    pub fn strip(&mut self, area: Area, radius: f32, colours: &[Colour]) {
        let Some((&first, &last)) = colours.first().zip(colours.last()) else {
            return;
        };
        let mut shape = Self::new(area.width, area.height, [0; 3]);
        let whole = Area { x: 0, y: 0, ..area };
        shape.block(whole, radius, [0xFF; 3], 1.0);
        for x in 0..area.width {
            let along = (x as f32 + 0.5) / area.width as f32 * (colours.len() - 1) as f32;
            let at = along as usize;
            let (from, to) = (
                colours.get(at).copied().unwrap_or(first),
                colours.get(at + 1).copied().unwrap_or(last),
            );
            let colour = between(from, to, along - at as f32);
            for y in 0..area.height {
                let seen = shape.bgra[((y * area.width + x) * 4) as usize];
                self.mix(area.x + x, area.y + y, colour, f32::from(seen) / 255.0);
            }
        }
    }

    /// All of it below `top` back towards `colour`: `seen` of it is left.
    pub fn fade(&mut self, top: i32, colour: Colour, seen: f32) {
        for y in top.max(0)..self.height {
            for x in 0..self.width {
                self.mix(x, y, colour, 1.0 - seen);
            }
        }
    }

    /// An icon, `side` pixels wide and high: its line in `colour`, its inside in a hint of it.
    pub fn icon(&mut self, svg: &str, x: i32, y: i32, side: i32, colour: Colour, opacity: f32) {
        let scale = side as f32 / ICON_UNITS;
        for path in svg.split("<path ").skip(1) {
            let Some(steps) = attribute(path, "d") else { continue };
            let own = attribute(path, "opacity")
                .and_then(|text| text.parse().ok())
                .unwrap_or(1.0_f32);
            let mut shapes = outline(steps);
            for point in shapes.iter_mut().flatten() {
                *point = (x as f32 + point.0 * scale, y as f32 + point.1 * scale);
            }
            self.fill(&shapes, colour, opacity * own);
        }
    }

    /// A picture as large as `area` lets it, in its middle.
    pub fn picture(&mut self, picture: &Picture, area: Area, opacity: f32) {
        let (wide, high) = (picture.width as f32, picture.height as f32);
        let scale = (area.width as f32 / wide).min(area.height as f32 / high);
        let (width, height) = ((wide * scale).round() as i32, (high * scale).round() as i32);
        let left = area.x + (area.width - width) / 2;
        let top = area.y + (area.height - height) / 2;
        for y in 0..height {
            let rows = (y as f32 * high / height as f32, (y + 1) as f32 * high / height as f32);
            for x in 0..width {
                let columns = (x as f32 * wide / width as f32, (x + 1) as f32 * wide / width as f32);
                self.mix_premultiplied(left + x, top + y, average(picture, columns, rows), opacity);
            }
        }
    }

    fn mix_premultiplied(&mut self, x: i32, y: i32, [r, g, b, a]: [f32; 4], opacity: f32) {
        if !(0..self.width).contains(&x) || !(0..self.height).contains(&y) {
            return;
        }
        // In the canvas, checked above.
        let at = (y * self.width + x) as usize * 4;
        for (channel, new) in self.bgra[at..at + 3].iter_mut().zip([b, g, r]) {
            let left = f32::from(*channel) * (1.0 - a / 255.0 * opacity);
            // Not above 255: the picture is premultiplied, but its file may lie.
            *channel = (left + new * opacity).round() as u8;
        }
    }
}

/// `part` of the way from `from` to `to`.
pub fn between(from: Colour, to: Colour, part: f32) -> Colour {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part).round() as u8;
    [mix(from[0], to[0]), mix(from[1], to[1]), mix(from[2], to[2])]
}

/// Adds the part of each pixel between `from` and `to`, for one cut.
fn cover(covered: &mut [f32], from: f32, to: f32, cuts: u32) {
    let from = from.max(0.0);
    let to = to.min(covered.len() as f32);
    if to <= from {
        return;
    }
    let first = from as usize;
    let last = (to.ceil() as usize).min(covered.len());
    for (at, part) in covered[first..last].iter_mut().enumerate() {
        let pixel = (first + at) as f32;
        *part += (to.min(pixel + 1.0) - from.max(pixel)) / cuts as f32;
    }
}

/// The mean of a part of a picture.
fn average(picture: &Picture, columns: (f32, f32), rows: (f32, f32)) -> [f32; 4] {
    let mut sum = [0.0; 4];
    let mut weight = 0.0;
    let within = |(from, to): (f32, f32), side: u32| from as u32..(to.ceil() as u32).min(side);
    let part = |(from, to): (f32, f32), at: u32| (to.min(at as f32 + 1.0) - from.max(at as f32)).max(0.0);
    for y in within(rows, picture.height) {
        for x in within(columns, picture.width) {
            let share = part(rows, y) * part(columns, x);
            let at = ((y * picture.width + x) * 4) as usize;
            for (total, &channel) in sum.iter_mut().zip(&picture.rgba[at..at + 4]) {
                *total += f32::from(channel) * share;
            }
            weight += share;
        }
    }
    if weight > 0.0 {
        sum.map(|total| total / weight)
    } else {
        sum
    }
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let tag = &tag[..tag.find('>')?];
    let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
}

/// The shapes of an SVG path, their curves cut in short lines. Only what the icons use: lines,
/// cubic curves and arcs of circles.
fn outline(steps: &str) -> Vec<Vec<Point>> {
    let mut reader = Reader {
        text: steps.as_bytes(),
        at: 0,
    };
    let mut shapes: Vec<Vec<Point>> = Vec::new();
    let mut now = (0.0, 0.0);
    // The second handle of the last curve, for `S`.
    let mut handle = None;
    let mut command = b'M';
    while let Some(next) = reader.command() {
        let repeated = next.is_none();
        if let Some(next) = next {
            command = next;
        } else if command == b'M' {
            command = b'L';
        } else if command == b'm' {
            command = b'l';
        }
        let base = if command.is_ascii_lowercase() { now } else { (0.0, 0.0) };
        let mut last_handle = None;
        let done: Option<()> = (|| {
            match command.to_ascii_uppercase() {
                b'M' => {
                    now = reader.point(base)?;
                    shapes.push(vec![now]);
                }
                b'Z' if !repeated => {
                    now = *shapes.last()?.first()?;
                    // What follows without a move starts there.
                    shapes.push(vec![now]);
                }
                b'L' => {
                    now = reader.point(base)?;
                    shapes.last_mut()?.push(now);
                }
                b'H' => {
                    now.0 = base.0 + reader.number()?;
                    shapes.last_mut()?.push(now);
                }
                b'V' => {
                    now.1 = base.1 + reader.number()?;
                    shapes.last_mut()?.push(now);
                }
                kind @ (b'C' | b'S') => {
                    let first = if kind == b'C' {
                        reader.point(base)?
                    } else {
                        handle.map_or(now, |(x, y): Point| (2.0 * now.0 - x, 2.0 * now.1 - y))
                    };
                    let second = reader.point(base)?;
                    let end = reader.point(base)?;
                    curve(shapes.last_mut()?, now, first, second, end);
                    last_handle = Some(second);
                    now = end;
                }
                b'A' => {
                    let radius = reader.number()?;
                    // A circle: its second radius and its tilt say nothing more.
                    reader.number()?;
                    reader.number()?;
                    let (large, clockwise) = (reader.flag()?, reader.flag()?);
                    let end = reader.point(base)?;
                    arc(shapes.last_mut()?, now, end, radius, large, clockwise);
                    now = end;
                }
                _ => return None,
            }
            Some(())
        })();
        if done.is_none() {
            debug_assert!(false, "a path this cannot read: {steps}");
            break;
        }
        handle = last_handle;
    }
    shapes.retain(|shape| shape.len() > 2);
    shapes
}

fn curve(shape: &mut Vec<Point>, from: Point, first: Point, second: Point, end: Point) {
    const PARTS: u8 = 10;
    for part in 1..=PARTS {
        let t = f32::from(part) / f32::from(PARTS);
        let u = 1.0 - t;
        let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        let mean = |of: fn(Point) -> f32| {
            weights[0] * of(from) + weights[1] * of(first) + weights[2] * of(second) + weights[3] * of(end)
        };
        shape.push((mean(|p| p.0), mean(|p| p.1)));
    }
}

/// From `from` to `end` along a circle of this radius: `large`, the longer way.
fn arc(shape: &mut Vec<Point>, from: Point, end: Point, radius: f32, large: bool, clockwise: bool) {
    let (dx, dy) = (end.0 - from.0, end.1 - from.1);
    let apart = dx.hypot(dy);
    if apart == 0.0 {
        return;
    }
    // Too small a circle grows until it reaches both.
    let radius = radius.max(apart / 2.0);
    let away = (radius * radius - apart * apart / 4.0).max(0.0).sqrt();
    let side = if large == clockwise { -1.0 } else { 1.0 };
    let centre = (
        (from.0 + end.0) / 2.0 - side * away * dy / apart,
        (from.1 + end.1) / 2.0 + side * away * dx / apart,
    );
    let turn = std::f32::consts::TAU;
    let start = (from.1 - centre.1).atan2(from.0 - centre.0);
    let mut sweep = (end.1 - centre.1).atan2(end.0 - centre.0) - start;
    if clockwise && sweep < 0.0 {
        sweep += turn;
    } else if !clockwise && sweep > 0.0 {
        sweep -= turn;
    }
    let parts = ((sweep.abs() / 0.2).ceil() as u16).max(2);
    for part in 1..parts {
        let angle = start + sweep * f32::from(part) / f32::from(parts);
        shape.push((centre.0 + radius * angle.cos(), centre.1 + radius * angle.sin()));
    }
    shape.push(end);
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn skip(&mut self) {
        while self.text.get(self.at).is_some_and(|c| matches!(c, b' ' | b',' | b'\n')) {
            self.at += 1;
        }
    }

    /// The next letter; `Some(None)`: numbers for the same one again; `None`: the end.
    fn command(&mut self) -> Option<Option<u8>> {
        self.skip();
        let next = *self.text.get(self.at)?;
        if next.is_ascii_alphabetic() {
            self.at += 1;
            Some(Some(next))
        } else {
            Some(None)
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.at;
        let mut dotted = false;
        while let Some(&c) = self.text.get(self.at) {
            match c {
                b'-' if self.at == start => {}
                b'.' if !dotted => dotted = true,
                b'0'..=b'9' => {}
                _ => break,
            }
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at]).ok()?.parse().ok()
    }

    /// One figure, sometimes stuck to the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let flag = *self.text.get(self.at)?;
        self.at += 1;
        matches!(flag, b'0' | b'1').then_some(flag == b'1')
    }

    fn point(&mut self, base: Point) -> Option<Point> {
        Some((base.0 + self.number()?, base.1 + self.number()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: Colour = [0, 0, 0];
    const WHITE: Colour = [255, 255, 255];

    fn ink(canvas: &Canvas) -> f32 {
        canvas
            .bgra
            .chunks_exact(4)
            .map(|pixel| f32::from(pixel[0]) / 255.0)
            .sum()
    }

    #[test]
    fn a_block_covers_what_it_should() {
        let mut canvas = Canvas::new(20, 10, BLACK);
        let area = Area {
            x: 2,
            y: 1,
            width: 10,
            height: 6,
        };
        canvas.block(area, 0.0, WHITE, 1.0);
        assert!((ink(&canvas) - 60.0).abs() < 0.1, "{}", ink(&canvas));
        assert_eq!(canvas.bgra[(20 + 2) * 4..][..3], [255, 255, 255]);
        assert_eq!(canvas.bgra[(20 + 1) * 4..][..3], [0, 0, 0]);
        // Its colour, blue first; half of it.
        let mut canvas = Canvas::new(4, 4, BLACK);
        canvas.block(
            Area {
                x: -5,
                y: -5,
                width: 20,
                height: 20,
            },
            0.0,
            [200, 100, 50],
            0.5,
        );
        assert_eq!(canvas.bgra[..3], [25, 50, 100]);
    }

    #[test]
    fn a_circle_has_the_surface_of_one() {
        let mut canvas = Canvas::new(40, 40, BLACK);
        canvas.block(
            Area {
                x: 5,
                y: 5,
                width: 30,
                height: 30,
            },
            15.0,
            WHITE,
            1.0,
        );
        assert!((ink(&canvas) - 706.9).abs() < 8.0, "{}", ink(&canvas));
        // The same by a path, and its hole.
        let ring =
            r#"<path d="M128,32a96,96,0,1,0,96,96A96,96,0,0,0,128,32Zm0,144a48,48,0,1,1,48-48A48,48,0,0,1,128,176Z"/>"#;
        let mut canvas = Canvas::new(64, 64, BLACK);
        canvas.icon(ring, 0, 0, 64, WHITE, 1.0);
        let expected = std::f32::consts::PI * (24.0 * 24.0 - 12.0 * 12.0);
        assert!(
            (ink(&canvas) - expected).abs() < 15.0,
            "{} for {expected}",
            ink(&canvas)
        );
    }

    #[test]
    fn a_picture_keeps_its_shape_and_its_transparency() {
        let picture = Picture {
            width: 4,
            height: 2,
            rgba: [[255, 255, 255, 255], [0, 0, 0, 0]].repeat(4).concat(),
        };
        let mut canvas = Canvas::new(10, 10, [100, 100, 100]);
        canvas.picture(
            &picture,
            Area {
                x: 1,
                y: 1,
                width: 8,
                height: 8,
            },
            1.0,
        );
        let at = |x: usize, y: usize| canvas.bgra[(y * 10 + x) * 4];
        assert_eq!((at(1, 3), at(3, 3)), (255, 100));
        assert_eq!((at(1, 2), at(1, 7)), (100, 100), "above and below");
    }
}
