//! What a shooter draws in the bottom left corner of its window. Places and sizes are given as in a window of
//! 1280 by 720 points: these games make everything larger with the window.

use super::{Area, Picture};

const WIDE: f32 = 1280.0;
const HIGH: f32 = 720.0;

/// How many points of the window make one of these. `None`: too small to play in.
fn scale(width: u32, height: u32) -> Option<f32> {
    let scale = (width as f32 / WIDE).min(height as f32 / HIGH);
    (scale >= 0.8).then_some(scale)
}

/// The corner, `wide` by `high`.
pub(super) fn corner(width: u32, height: u32, wide: f32, high: f32) -> Option<Area> {
    let scale = scale(width, height)?;
    let high = ((high * scale) as u32).min(height);
    Some(Area {
        x: 0,
        y: height - high,
        width: ((wide * scale) as u32).min(width),
        height: high,
    })
}

/// The picture of a [`corner`].
#[derive(Clone, Copy)]
pub(super) struct Hud<'a> {
    picture: &'a Picture<'a>,
    pub scale: f32,
}

impl<'a> Hud<'a> {
    pub fn new(picture: &'a Picture<'a>, width: u32, height: u32) -> Option<Self> {
        Some(Self {
            picture,
            scale: scale(width, height)?,
        })
    }

    pub fn width(&self) -> i32 {
        self.picture.width as i32
    }

    pub fn height(&self) -> i32 {
        (self.picture.points.len() as u32 / self.picture.width.max(1)) as i32
    }

    /// A length in points of the window.
    pub fn points(&self, length: f32) -> i32 {
        (length * self.scale).round() as i32
    }

    /// A point of the picture itself.
    pub fn point(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        self.picture.at(x, y)
    }

    /// `x` from the left and `above` the bottom, as in a window of 1280 by 720.
    pub fn at(&self, x: f32, above: f32) -> Option<[u8; 3]> {
        let middle = |place: f32| (place * self.scale).floor() as i32;
        self.picture
            .at(middle(x + 0.5), self.height() - 1 - middle(above + 0.5))
    }
}

pub(super) fn least(point: [u8; 3]) -> u8 {
    point.into_iter().min().unwrap_or(0)
}

pub(super) fn most(point: [u8; 3]) -> u8 {
    point.into_iter().max().unwrap_or(0)
}

/// How bright, 0 to 255.
pub(super) fn light([red, green, blue]: [u8; 3]) -> i32 {
    (i32::from(red) * 3 + i32::from(green) * 6 + i32::from(blue)) / 10
}

/// How different two colours are: that of their most different part.
pub(super) fn apart(one: [u8; 3], other: [u8; 3]) -> u8 {
    let parts = one.into_iter().zip(other);
    parts.map(|(one, other)| one.abs_diff(other)).max().unwrap_or(0)
}

/// A part of a whole, out of 100.
pub(super) fn out_of(part: f32, whole: f32) -> u8 {
    (part * 100.0 / whole).round().clamp(0.0, 100.0) as u8
}
