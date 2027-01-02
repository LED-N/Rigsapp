//! The menu's texts, written with the typeface of Rigsapp's window: one file, whose weight
//! varies. What it has no letter for (a device named in Japanese) is left to Windows.

use std::sync::LazyLock;

use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag};

use super::paint::{Canvas, Colour, Point};

static FILE: &[u8] = include_bytes!("../../../rigsapp-gui/fonts/Archivo.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Medium,
    Title,
    Strong,
}

/// One per weight, read once.
static FACES: LazyLock<[Option<Face<'static>>; 3]> = LazyLock::new(|| {
    [500.0, 560.0, 640.0].map(|weight| {
        let mut face = Face::parse(FILE, 0).ok()?;
        face.set_variation(Tag::from_bytes(b"wght"), weight)?;
        Some(face)
    })
});

fn face(weight: Weight) -> Option<&'static Face<'static>> {
    FACES[weight as usize].as_ref()
}

/// Whether it has every letter of `text`.
pub fn knows(text: &str) -> bool {
    face(Weight::Medium).is_some_and(|face| text.chars().all(|letter| face.glyph_index(letter).is_some()))
}

fn glyphs<'a>(face: &'a Face, text: &'a str, size: f32) -> impl Iterator<Item = (GlyphId, f32)> + 'a {
    let scale = size / f32::from(face.units_per_em());
    text.chars().filter_map(move |letter| {
        let glyph = face.glyph_index(letter)?;
        Some((glyph, f32::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * scale))
    })
}

/// How wide `text` is, in pixels.
pub fn width(text: &str, size: f32, weight: Weight) -> f32 {
    face(weight).map_or(0.0, |face| glyphs(face, text, size).map(|(_, wide)| wide).sum())
}

/// `text` as it fits in `room` pixels, cut with "…".
pub fn fitted(text: &str, size: f32, weight: Weight, room: f32) -> String {
    if width(text, size, weight) <= room {
        return text.to_owned();
    }
    let mut kept: String = text.to_owned();
    while kept.pop().is_some() {
        let cut = format!("{}…", kept.trim_end());
        if width(&cut, size, weight) <= room {
            return cut;
        }
    }
    String::new()
}

/// Writes `text` from `left`, in the middle of the height between `top` and `bottom`.
#[allow(clippy::too_many_arguments)] // Where, and how.
pub fn write(
    canvas: &mut Canvas,
    text: &str,
    left: f32,
    (top, bottom): (i32, i32),
    size: f32,
    weight: Weight,
    colour: Colour,
) {
    let Some(face) = face(weight) else { return };
    let scale = size / f32::from(face.units_per_em());
    let (up, down) = (f32::from(face.ascender()) * scale, f32::from(face.descender()) * scale);
    // On a whole pixel: the feet of the letters are sharp.
    let foot = ((top + bottom) as f32 / 2.0 + (up + down) / 2.0).round();
    let mut at = left;
    for (glyph, wide) in glyphs(face, text, size) {
        let mut outline = Outline {
            shapes: Vec::new(),
            at: (at, foot),
            scale,
        };
        face.outline_glyph(glyph, &mut outline);
        canvas.letters(&outline.shapes, colour, 1.0);
        at += wide;
    }
}

struct Outline {
    shapes: Vec<Vec<Point>>,
    at: Point,
    scale: f32,
}

impl Outline {
    fn place(&self, x: f32, y: f32) -> Point {
        (self.at.0 + x * self.scale, self.at.1 - y * self.scale)
    }

    fn add(&mut self, point: Point) {
        if let Some(shape) = self.shapes.last_mut() {
            shape.push(point);
        }
    }

    fn last(&self) -> Point {
        self.shapes
            .last()
            .and_then(|shape| shape.last())
            .copied()
            .unwrap_or_default()
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.shapes.push(vec![self.place(x, y)]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.add(self.place(x, y));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        const PARTS: u8 = 5;
        let (from, by, to) = (self.last(), self.place(x1, y1), self.place(x, y));
        for part in 1..=PARTS {
            let t = f32::from(part) / f32::from(PARTS);
            let u = 1.0 - t;
            let mean = |a: f32, b: f32, c: f32| u * u * a + 2.0 * u * t * b + t * t * c;
            self.add((mean(from.0, by.0, to.0), mean(from.1, by.1, to.1)));
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        // TrueType letters have none.
        self.line_to(x1, y1);
        self.line_to(x2, y2);
        self.line_to(x, y);
    }

    fn close(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_known_measured_and_cut() {
        assert!(knows("Écureuil, 59\u{202F}% — Sous l’eau…"));
        assert!(!knows("マウス"));
        let whole = width("Batteries", 14.0, Weight::Medium);
        assert!((40.0..80.0).contains(&whole), "{whole}");
        assert!(width("Batteries", 14.0, Weight::Strong) > whole);
        let cut = fitted("USB Advanced Audio Device", 14.0, Weight::Medium, 90.0);
        assert!(cut.ends_with('…') && width(&cut, 14.0, Weight::Medium) <= 90.0, "{cut}");
        assert_eq!(fitted("Radio", 14.0, Weight::Medium, 90.0), "Radio");
        assert_eq!(fitted("Radio", 14.0, Weight::Medium, 1.0), "");
    }
}
