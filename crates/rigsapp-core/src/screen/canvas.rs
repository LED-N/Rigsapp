//! A picture of 128 × 40 points, on or off, as the screen of an Apex keyboard takes it.

use super::font::{self, ABOVE, ROWS};

pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 40;
/// Its bytes: 5 bands of 128 columns, each byte 8 points of a column, the top one in bit 0.
pub const LEN: usize = WIDTH * HEIGHT / 8;

/// From the top of one line of text to the next, at size 1.
pub const LINE: i32 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canvas([u8; LEN]);

impl Default for Canvas {
    fn default() -> Self {
        Self([0; LEN])
    }
}

impl Canvas {
    pub fn from_bytes(bytes: [u8; LEN]) -> Self {
        Self(bytes)
    }

    pub fn bytes(&self) -> &[u8; LEN] {
        &self.0
    }

    pub fn get(&self, x: usize, y: usize) -> bool {
        x < WIDTH && y < HEIGHT && self.0[y / 8 * WIDTH + x] >> (y % 8) & 1 == 1
    }

    /// Points outside the screen are left out.
    pub fn set(&mut self, x: i32, y: i32, on: bool) {
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        if x < WIDTH && y < HEIGHT {
            let bit = 1 << (y % 8);
            let byte = &mut self.0[y / 8 * WIDTH + x];
            *byte = if on { *byte | bit } else { *byte & !bit };
        }
    }

    pub fn fill(&mut self, x: i32, y: i32, width: i32, height: i32) {
        for row in y..y + height {
            for column in x..x + width {
                self.set(column, row, true);
            }
        }
    }

    /// A frame filled up to `share` (0 to 1).
    pub fn gauge(&mut self, x: i32, y: i32, width: i32, height: i32, share: f32) {
        self.fill(x, y, width, 1);
        self.fill(x, y + height - 1, width, 1);
        self.fill(x, y, 1, height);
        self.fill(x + width - 1, y, 1, height);
        let inside = (width - 4) as f32 * share.clamp(0.0, 1.0);
        self.fill(x + 2, y + 2, inside.round() as i32, height - 4);
    }

    /// Draws `text`, the top of its capitals at `y`; `size` from 1 to 4 times the font's.
    pub fn text(&mut self, x: i32, y: i32, text: &str, size: usize) {
        let mut x = x;
        for c in text.chars() {
            let glyph = font::glyph(c);
            let picture = grown(&glyph, size);
            for (row, points) in picture.iter().enumerate() {
                for (column, &on) in points.iter().enumerate() {
                    if on {
                        self.set(x + column as i32, y + (row as i32) - (ABOVE * size) as i32, true);
                    }
                }
            }
            x += ((glyph.width + 1) * size) as i32;
        }
    }

    /// The same, in the middle of the screen's width.
    pub fn centred(&mut self, y: i32, text: &str, size: usize) {
        self.text((WIDTH as i32 - width(text, size)) / 2, y, text, size);
    }
}

/// How wide `text` is drawn.
pub fn width(text: &str, size: usize) -> i32 {
    let points: usize = text.chars().map(|c| font::glyph(c).width + 1).sum();
    (points.saturating_sub(1) * size) as i32
}

/// `text` cut to `room` points, with "…" when something is left out.
pub fn shortened(text: &str, size: usize, room: i32) -> String {
    if width(text, size) <= room {
        return text.to_owned();
    }
    let mut kept: Vec<char> = text.chars().collect();
    while let Some(_dropped) = kept.pop() {
        let short = kept.iter().collect::<String>().trim_end().to_owned() + "…";
        if width(&short, size) <= room {
            return short;
        }
    }
    String::new()
}

/// `text` in at most `lines` lines of `room` points, cut between words when possible.
pub fn wrapped(text: &str, size: usize, room: i32, lines: usize) -> Vec<String> {
    let mut wrapped: Vec<String> = Vec::new();
    let mut words = text.split_whitespace().peekable();
    while words.peek().is_some() && wrapped.len() < lines {
        let last = wrapped.len() + 1 == lines;
        let mut line = String::new();
        while let Some(word) = words.peek() {
            let longer = if line.is_empty() {
                (*word).to_owned()
            } else {
                format!("{line} {word}")
            };
            if !last && !line.is_empty() && width(&longer, size) > room {
                break;
            }
            line = longer;
            words.next();
        }
        wrapped.push(shortened(&line, size, room));
    }
    wrapped
}

/// A glyph `size` times larger, its steps softened (the Scale2x and Scale3x rules).
fn grown(glyph: &font::Glyph, size: usize) -> Vec<Vec<bool>> {
    let picture: Vec<Vec<bool>> = (0..ROWS)
        .map(|row| {
            (0..glyph.width)
                .map(|column| glyph.rows[row] >> (glyph.width - 1 - column) & 1 == 1)
                .collect()
        })
        .collect();
    match size {
        2 => scaled(&picture, 2),
        3 => scaled(&picture, 3),
        4 => scaled(&scaled(&picture, 2), 2),
        _ => picture,
    }
}

fn scaled(from: &[Vec<bool>], times: usize) -> Vec<Vec<bool>> {
    let at = |x: isize, y: isize| {
        usize::try_from(y)
            .ok()
            .and_then(|y| from.get(y))
            .zip(usize::try_from(x).ok())
            .and_then(|(row, x)| row.get(x))
            .copied()
            .unwrap_or(false)
    };
    let columns = from.first().map_or(0, Vec::len);
    let mut to = vec![vec![false; columns * times]; from.len() * times];
    for y in 0..from.len() {
        for x in 0..columns {
            let (cx, cy) = (x as isize, y as isize);
            let here = at(cx, cy);
            let (up, down, left, right) = (at(cx, cy - 1), at(cx, cy + 1), at(cx - 1, cy), at(cx + 1, cy));
            let corner = |vertical: bool, other_vertical: bool, side: bool, other_side: bool| {
                if vertical == side && vertical != other_side && side != other_vertical {
                    vertical
                } else {
                    here
                }
            };
            let last = times - 1;
            for row in &mut to[y * times..(y + 1) * times] {
                row[x * times..(x + 1) * times].fill(here);
            }
            to[y * times][x * times] = corner(up, down, left, right);
            to[y * times][x * times + last] = corner(up, down, right, left);
            to[y * times + last][x * times] = corner(down, up, left, right);
            to[y * times + last][x * times + last] = corner(down, up, right, left);
        }
    }
    to
}

/// A picture of any size (grey, 0 to 255, row by row) fitted in the screen and centred.
/// `threshold`: brighter points are lit; `None`: greys are made of scattered points.
pub fn from_grey(grey: &[u8], width: usize, height: usize, threshold: Option<u8>, inverted: bool) -> Canvas {
    let mut canvas = Canvas::default();
    if width == 0 || height == 0 || grey.len() < width * height {
        return canvas;
    }
    let scale = (WIDTH as f32 / width as f32).min(HEIGHT as f32 / height as f32);
    let columns = ((width as f32 * scale).round() as usize).clamp(1, WIDTH);
    let rows = ((height as f32 * scale).round() as usize).clamp(1, HEIGHT);
    let mut small = vec![0.0f32; columns * rows];
    for row in 0..rows {
        for column in 0..columns {
            // The mean of the points it stands for.
            let range = |index: usize, count: usize, of: usize| {
                let start = index * of / count;
                start..((index + 1) * of / count).max(start + 1).min(of)
            };
            let (ys, xs) = (range(row, rows, height), range(column, columns, width));
            let count = ys.len() * xs.len();
            let sum: f32 = ys
                .flat_map(|y| grey[y * width + xs.start..y * width + xs.end].iter())
                .map(|&value| f32::from(value))
                .sum();
            let mean = sum / count as f32;
            small[row * columns + column] = if inverted { 255.0 - mean } else { mean };
        }
    }
    let (left, top) = ((WIDTH - columns) / 2, (HEIGHT - rows) / 2);
    for row in 0..rows {
        for column in 0..columns {
            let value = small[row * columns + column];
            let on = value > threshold.map_or(127.5, f32::from);
            canvas.set((left + column) as i32, (top + row) as i32, on);
            if threshold.is_none() {
                // Floyd and Steinberg: the error goes to the points not decided yet.
                let error = value - if on { 255.0 } else { 0.0 };
                for (dx, dy, share) in [(1, 0, 7.0), (-1, 1, 3.0), (0, 1, 5.0), (1, 1, 1.0)] {
                    let x = column as isize + dx;
                    if (0..columns as isize).contains(&x) && row + dy < rows {
                        small[(row + dy) * columns + x as usize] += error * share / 16.0;
                    }
                }
            }
        }
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_go_where_the_keyboard_expects_them() {
        let mut canvas = Canvas::default();
        canvas.set(3, 0, true);
        canvas.set(3, 9, true);
        canvas.set(127, 39, true);
        canvas.set(-1, 5, true);
        canvas.set(128, 5, true);
        assert_eq!(canvas.bytes()[3], 1);
        assert_eq!(canvas.bytes()[128 + 3], 2);
        assert_eq!(canvas.bytes()[LEN - 1], 0x80);
        assert_eq!(canvas.bytes().iter().map(|byte| byte.count_ones()).sum::<u32>(), 3);
        canvas.set(3, 0, false);
        assert!(!canvas.get(3, 0) && canvas.get(3, 9));
    }

    #[test]
    fn text_is_cut_or_wrapped_to_the_room_it_has() {
        assert_eq!(width("12:34", 4), 4 * (4 * 6 + 2));
        let long = "Une très longue chanson qui ne tient pas";
        let short = shortened(long, 1, 80);
        assert!(short.ends_with('…') && width(&short, 1) <= 80, "{short}");
        assert_eq!(shortened("court", 1, 80), "court");
        let lines = wrapped(long, 1, 100, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| width(line, 1) <= 100), "{lines:?}");
        assert!(wrapped("", 1, 100, 2).is_empty());
    }

    #[test]
    fn a_picture_is_fitted_and_centred() {
        // White, twice as wide as high: 80 × 40 in the middle.
        let white = from_grey(&[255; 200], 20, 10, Some(127), false);
        assert!(white.get(24, 0) && white.get(103, 39) && !white.get(23, 0) && !white.get(104, 39));
        // Half grey: about half the points.
        let grey = from_grey(&[128; 128 * 40], 128, 40, None, false);
        let lit = grey.bytes().iter().map(|byte| byte.count_ones()).sum::<u32>();
        assert!((2400..=2700).contains(&lit), "{lit}");
        assert_eq!(from_grey(&[0; 3], 20, 10, None, false), Canvas::default());
    }
}
