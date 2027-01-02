//! What a key looks like, and its picture.

use serde::{Deserialize, Serialize};

use super::{MAX_TEXT, icons, pictures};
use crate::light_show::Colour;
use crate::screen::Facts;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    Top,
    Middle,
    #[default]
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

/// Something the PC knows, written instead of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Live {
    Clock,
    Date,
    /// How busy it is, in percent.
    Processor,
    Graphics,
    GraphicsHeat,
    Memory,
    /// The title that plays.
    Track,
}

impl Live {
    pub const ALL: [Self; 7] = [
        Self::Clock,
        Self::Date,
        Self::Processor,
        Self::Graphics,
        Self::GraphicsHeat,
        Self::Memory,
        Self::Track,
    ];

    /// Measured, so looked at every few seconds.
    pub fn is_measured(self) -> bool {
        matches!(
            self,
            Self::Processor | Self::Graphics | Self::GraphicsHeat | Self::Memory
        )
    }

    pub fn words(self, facts: &Facts) -> String {
        const MONTHS: [&str; 12] = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ];
        const MOIS: [&str; 12] = [
            "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc.",
        ];
        let now = facts.now;
        let percent = |value: Option<u8>| match value {
            Some(value) if facts.french => format!("{value}\u{202F}%"),
            Some(value) => format!("{value}%"),
            None => "–".to_owned(),
        };
        match self {
            Self::Clock => format!("{:02}:{:02}", now.hour, now.minute),
            Self::Date => {
                let month = usize::from(now.month.clamp(1, 12)) - 1;
                format!("{} {}", now.day, if facts.french { MOIS[month] } else { MONTHS[month] })
            }
            Self::Processor => percent(facts.processor),
            Self::Graphics => percent(facts.graphics),
            Self::Memory => percent(facts.memory),
            Self::GraphicsHeat => facts
                .graphics_heat
                .map_or_else(|| "–".to_owned(), |heat| format!("{heat}°")),
            Self::Track => facts
                .track
                .as_ref()
                .map(|track| track.title.clone())
                .unwrap_or_default(),
        }
    }
}

const INK: Colour = Colour([0xF2, 0xF2, 0xF4]);
const GROUND: Colour = Colour([0x1C, 0x1C, 0x20]);

/// The grounds a key gets with its first action, dark enough for white letters.
pub const RED: Colour = Colour([0xC3, 0x28, 0x3A]);
pub const OCHRE: Colour = Colour([0xC0, 0x7A, 0x12]);
pub const GREEN: Colour = Colour([0x1E, 0x8F, 0x5C]);
pub const TEAL: Colour = Colour([0x1F, 0x7F, 0xA8]);
pub const BLUE: Colour = Colour([0x4B, 0x57, 0xD1]);
pub const VIOLET: Colour = Colour([0x7A, 0x3F, 0xD0]);

fn ink() -> Colour {
    INK
}

fn ground() -> Colour {
    GROUND
}

fn is_ink(colour: &Colour) -> bool {
    *colour == INK
}

fn is_ground(colour: &Colour) -> bool {
    *colour == GROUND
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Face {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    #[serde(default)]
    pub place: Place,
    #[serde(default)]
    pub size: Size,
    /// The colour of the text and of the icon.
    #[serde(default = "ink", skip_serializing_if = "is_ink")]
    pub ink: Colour,
    /// Behind them; the colour of a plain button too.
    #[serde(default = "ground", skip_serializing_if = "is_ground")]
    pub ground: Colour,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// One of the user's pictures ([`pictures`]), instead of the icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

impl Default for Face {
    fn default() -> Self {
        Self {
            text: String::new(),
            live: None,
            place: Place::default(),
            size: Size::default(),
            ink: INK,
            ground: GROUND,
            icon: None,
            picture: None,
        }
    }
}

impl Face {
    pub fn icon(name: &str) -> Self {
        Self {
            icon: Some(name.to_owned()),
            ..Self::default()
        }
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self.text.chars().count() > MAX_TEXT {
            return Err(format!("a text has {MAX_TEXT} characters at most"));
        }
        if self.text.chars().any(|c| c.is_control() && c != '\n') {
            return Err("this text holds signs that cannot be drawn".to_owned());
        }
        if let Some(icon) = self.icon.as_deref().filter(|icon| !icons::exists(icon)) {
            return Err(format!("there is no icon \"{icon}\""));
        }
        if self.picture.as_deref().is_some_and(|name| !pictures::is_name(name)) {
            return Err("this is not a picture of Rigsapp".to_owned());
        }
        Ok(())
    }

    /// What is written on it.
    pub fn words(&self, facts: &Facts) -> String {
        match self.live {
            Some(live) => live.words(facts),
            None => self.text.clone(),
        }
    }
}

/// Points, three bytes each, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raster {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Raster {
    pub fn plain(width: usize, height: usize, colour: Colour) -> Self {
        Self {
            width,
            height,
            rgb: colour.0.repeat(width * height),
        }
    }

    fn blend(&mut self, x: isize, y: isize, colour: Colour, share: u8) {
        let inside = |value: isize, end: usize| usize::try_from(value).ok().filter(|&value| value < end);
        let (Some(x), Some(y)) = (inside(x, self.width), inside(y, self.height)) else {
            return;
        };
        let point = &mut self.rgb[(y * self.width + x) * 3..][..3];
        for (out, new) in point.iter_mut().zip(colour.0) {
            let (old, new, share) = (u32::from(*out), u32::from(new), u32::from(share));
            *out = ((old * (255 - share) + new * share + 127) / 255) as u8;
        }
    }

    /// A shape in one colour, its top left corner at `x`, `y`.
    pub fn stamp(&mut self, shape: &Shape, x: isize, y: isize, colour: Colour) {
        for (at, &share) in shape.covered.iter().enumerate().filter(|(_, share)| **share > 0) {
            let (dx, dy) = ((at % shape.width) as isize, (at / shape.width) as isize);
            self.blend(x + dx, y + dy, colour, share);
        }
    }

    /// Filled with the middle of `picture`, whatever its proportions.
    pub fn cover(&mut self, picture: &Self) {
        let scale = (self.width as f32 / picture.width as f32).max(self.height as f32 / picture.height as f32);
        let left = (picture.width as f32 - self.width as f32 / scale) / 2.0;
        let top = (picture.height as f32 - self.height as f32 / scale) / 2.0;
        // Each point is the mean of what it stands for: one point, or several when it shrinks.
        let span = |start: f32, end: usize| {
            let first = (start.max(0.0) as usize).min(end - 1);
            let last = ((start + 1.0 / scale).ceil() as usize).clamp(first + 1, end);
            first..last
        };
        for y in 0..self.height {
            let rows = span(top + y as f32 / scale, picture.height);
            for x in 0..self.width {
                let columns = span(left + x as f32 / scale, picture.width);
                let mut sums = [0u32; 3];
                for row in rows.clone() {
                    let from = (row * picture.width + columns.start) * 3;
                    for point in picture.rgb[from..][..columns.len() * 3].chunks_exact(3) {
                        for (sum, &value) in sums.iter_mut().zip(point) {
                            *sum += u32::from(value);
                        }
                    }
                }
                let count = (rows.len() * columns.len()) as u32;
                let out = &mut self.rgb[(y * self.width + x) * 3..][..3];
                for (out, sum) in out.iter_mut().zip(sums) {
                    *out = (sum / count) as u8;
                }
            }
        }
    }
}

/// How much of each point is covered (0 to 255), row by row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shape {
    pub width: usize,
    pub height: usize,
    pub covered: Vec<u8>,
}

/// Writes in small: Windows' fonts in the service.
pub trait Writer {
    /// `text` in letters of `height` points, centred on lines of at most `width` points.
    fn write(&mut self, text: &str, height: usize, width: usize, lines: usize) -> Shape;
}

/// The size of the letters, for a key whose smaller side is `side`.
pub fn letters(size: Size, side: usize) -> usize {
    let share = match size {
        Size::Small => 17,
        Size::Medium => 22,
        Size::Large => 34,
    };
    (side * share / 100).max(8)
}

/// The picture of a key: its background, then the user's picture or the icon, then what is
/// written.
pub fn draw(
    face: &Face,
    words: &str,
    (width, height): (usize, usize),
    picture: Option<&Raster>,
    writer: &mut dyn Writer,
) -> Raster {
    let mut raster = Raster::plain(width, height, face.ground);
    let side = width.min(height);
    let margin = side / 14;
    let words = words.trim();
    let text = if words.is_empty() {
        Shape::default()
    } else {
        let alone = picture.is_none() && face.icon.is_none();
        writer.write(
            words,
            letters(face.size, side),
            width - 2 * margin,
            if alone { 3 } else { 1 },
        )
    };
    if let Some(picture) = picture {
        raster.cover(picture);
    } else if let Some(icon) = &face.icon {
        // The text beside it takes its room from the icon.
        let beside = if face.place == Place::Middle || text.height == 0 {
            0
        } else {
            text.height + margin / 2
        };
        let room = height.saturating_sub(beside + 2 * margin);
        let icon_side = room.min(width - 2 * margin).min(side * 62 / 100);
        let covered = icons::draw(icon, icon_side);
        if !covered.is_empty() {
            let shape = Shape {
                width: icon_side,
                height: icon_side,
                covered,
            };
            let above = if face.place == Place::Top { beside } else { 0 };
            let y = margin + above + (room - icon_side) / 2;
            raster.stamp(&shape, ((width - icon_side) / 2) as isize, y as isize, face.ink);
        }
    }
    if text.height > 0 {
        let x = (width as isize - text.width as isize) / 2;
        let y = match face.place {
            Place::Top => margin as isize,
            Place::Middle => (height as isize - text.height as isize) / 2,
            Place::Bottom if picture.is_none() && face.icon.is_none() => (height as isize - text.height as isize) / 2,
            Place::Bottom => height as isize - text.height as isize - margin as isize,
        };
        if picture.is_some() || face.place == Place::Middle && face.icon.is_some() {
            // Readable on any picture.
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (1, 1), (0, 2)] {
                raster.stamp(&text, x + dx, y + dy, Colour::BLACK);
            }
        }
        raster.stamp(&text, x, y, face.ink);
    }
    raster
}
