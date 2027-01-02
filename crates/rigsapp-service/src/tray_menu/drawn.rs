//! How each thing of the menu looks, and how it moves. The colours are those of the window
//! (`crates/rigsapp-gui/ui/theme.slint` and `look.slint`).

use super::letters::{self, Weight};
use super::paint::{Area, Canvas, Colour, between};
use super::{Device, EDGE, Group, HEAD, Item, Mark, Session, Shown, TILE_EDGE, Tile, Voice, hue, icon, scaled};

pub const GROUND: Colour = [0x1D, 0x1B, 0x1F];
/// Around the menu.
pub const BORDER: Colour = [0x38, 0x36, 0x3A];
const WHITE: Colour = [0xFF, 0xFF, 0xFF];
const BLACK: Colour = [0, 0, 0];
const TEXT: Colour = [0xF6, 0xF2, 0xEC];
/// What is chosen elsewhere, details.
const SOFT: Colour = [0xBC, 0xB5, 0xAC];
/// Choices that are not taken.
const CHOICE: Colour = [0xD5, 0xD0, 0xD8];
const ICON: Colour = [0xB9, 0xB2, 0xBE];
/// On a tile that is on.
const DARK: Colour = [0x17, 0x15, 0x1A];
/// Rigsapp's own, of its logo and its switches.
const OWN: Colour = [0x8C, 0x9E, 0xFF];
const HANDLE: Colour = [0xF7, 0xF2, 0xEE];

/// How much white lies over the ground: under the pointer, what is chosen, a band, a line.
const HOVER: f32 = 0.07;
const CHOSEN: f32 = 0.10;
const BAND: f32 = 0.07;
const LINE: f32 = 0.09;
const TRACK: f32 = 0.30;

/// Corners, at 100 %.
const RADIUS: i32 = 7;
const DEVICE_RADIUS: i32 = 9;
/// From the side of a line to what it holds, and where its text starts.
const AROUND: i32 = 9;
const TEXT_AT: i32 = 37;
/// How faint something that cannot be chosen is, or a device asleep.
const FAINT: f32 = 0.5;

/// The sizes of the texts, at 100 %.
const BODY: f32 = 13.5;
const VALUE: f32 = 13.0;
const SMALL: f32 = 12.0;
const HEADING: f32 = 14.5;
const PAGE: f32 = 15.3;

/// Where the movements are, all over: what shows while nothing moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    /// Since the menu opened, in milliseconds: its gauges fill.
    pub age: f32,
    /// How far the page just opened (or the menu come back) is in: 0 to 1.
    pub turned: f32,
    /// It comes from the right; otherwise from the left.
    pub forward: bool,
    /// The tile that was on, and how far its colour is on its way to the one that is.
    pub slid: Option<(usize, f32)>,
}

impl Moment {
    pub const REST: Self = Self {
        age: f32::INFINITY,
        turned: 1.0,
        forward: true,
        slid: None,
    };
}

/// Fast, then slower: `part` of the time gone by.
pub fn eased(part: f32) -> f32 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// A text left to Windows (its letters are not in the window's typeface), in the middle of the
/// height of its area; cut with "…" when it is too long.
pub struct Text {
    pub text: String,
    pub area: Area,
    pub align: Align,
    pub colour: Colour,
}

pub struct Page {
    pub canvas: Canvas,
    pub texts: Vec<Text>,
    /// Where the line of the voice goes ([`voice`]).
    pub voice: Option<(Area, Voice)>,
    dpi: i32,
    moment: Moment,
}

/// The part of the menu that shows in a window of this size.
pub fn page(session: &Session, dpi: i32, (width, height): (i32, i32), scrolled: i32, moment: Moment) -> Page {
    let mut page = Page {
        canvas: Canvas::new(width, height, GROUND),
        texts: Vec::new(),
        voice: None,
        dpi,
        moment,
    };
    let (cells, _) = session.cells(dpi);
    let under_head = scaled(EDGE + HEAD, dpi) - scrolled;
    let away = (1.0 - moment.turned) * 32.0 * dpi as f32 / 96.0;
    let away = (if moment.forward { away } else { -away }).round() as i32;
    let mut devices = 0;
    for (at, cell) in cells.iter().enumerate() {
        let head = matches!(cell.shown, Shown::Head { .. });
        let area = Area {
            x: cell.area.x + if head { 0 } else { away },
            y: cell.area.y - scrolled,
            ..cell.area
        };
        if matches!(cell.shown, Shown::Device { .. }) {
            devices += 1;
        }
        if area.bottom() <= 0 || area.y >= height {
            continue;
        }
        let aimed = session.aimed() == Some(at);
        match cell.shown {
            Shown::Line => page.line(area),
            Shown::Head { text, detail, .. } => page.head(text, detail, area, aimed),
            Shown::Device { device, low } => page.device(device, low, area, aimed, devices - 1),
            Shown::Voice(voice) => page.voice = Some((area, voice)),
            Shown::Band => page.band(session, area),
            Shown::Tile(tile) => page.tile(tile, area, aimed),
            Shown::Back(title) => page.back(title, area, aimed),
            Shown::Item { item, inside } => page.item(item, inside, area, aimed),
            Shown::Group { group, .. } => page.group(group, area, aimed),
        }
    }
    if moment.turned < 1.0 {
        page.canvas.fade(under_head, GROUND, moment.turned);
    }
    page
}

/// The line of the voice, over the ground: `loud`, from 0 (flat) to 1, and a time in seconds
/// that makes it move. Raw, it is rough.
pub fn voice(canvas: &mut Canvas, area: Area, voice: Voice, dpi: i32, loud: f32, seconds: f32) {
    let scale = dpi as f32 / 96.0;
    // The room left around it is more above than below.
    let (top, tall) = (area.y as f32 + 11.0 * scale, 32.0 * scale);
    let colour = match voice {
        Voice::Clean => hue::GREEN,
        Voice::Raw => hue::CREAM,
        Voice::Muted => hue::RED,
        Voice::Off => [0x6B, 0x66, 0x70],
    };
    let raw = voice == Voice::Raw;
    let count = (area.width as f32 / scale / 1.5) as i32;
    let points: Vec<(f32, f32)> = (0..=count)
        .map(|at| {
            let part = at as f32 / count.max(1) as f32;
            // As long as the drawing it comes from.
            let x = part * 704.0;
            let swell = (std::f32::consts::PI * part).sin()
                * (0.5 + 0.5 * (seconds * 1.9 + x * 0.006).sin())
                * (0.72 + 0.28 * (seconds * 5.3 - x * 0.011).sin());
            let rough = if raw {
                0.45 * (x * 0.61 + seconds * 23.0).sin() + 0.3 * (x * 1.13 - seconds * 31.0).sin()
            } else {
                0.0
            };
            let wave = swell * (x * 0.055 - seconds * 7.0).sin() * if raw { 0.7 } else { 1.0 } + rough * 0.4;
            (
                area.x as f32 + part * area.width as f32,
                top + tall / 2.0 + tall * 0.42 * loud * wave,
            )
        })
        .collect();
    canvas.line(&points, 1.8 * scale, colour);
}

/// The colour of a battery, by what is left: red, orange, yellow, green. That of the window.
fn battery(level: u8) -> Colour {
    const HUES: [(f32, f32); 6] = [
        (0.0, 4.0),
        (15.0, 10.0),
        (35.0, 38.0),
        (60.0, 68.0),
        (85.0, 138.0),
        (100.0, 145.0),
    ];
    let level = f32::from(level.min(100));
    let hue = HUES.windows(2).find(|pair| level <= pair[1].0).map_or(145.0, |pair| {
        pair[0].1 + (pair[1].1 - pair[0].1) * (level - pair[0].0) / (pair[1].0 - pair[0].0)
    });
    let (saturation, light) = (0.68_f32, 0.66_f32);
    let reach = saturation * light.min(1.0 - light);
    let channel = |from: f32| {
        let k = (from + hue / 30.0) % 12.0;
        let part = light - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (part * 255.0).round() as u8
    };
    [channel(0.0), channel(8.0), channel(4.0)]
}

impl Page {
    fn px(&self, size: i32) -> i32 {
        scaled(size, self.dpi)
    }

    fn block(&mut self, area: Area, radius: i32, colour: Colour, opacity: f32) {
        let radius = self.px(radius) as f32;
        self.canvas.block(area, radius, colour, opacity);
    }

    fn write(&mut self, text: &str, area: Area, (size, weight): (f32, Weight), align: Align, colour: Colour) {
        if text.is_empty() || area.width <= 0 {
            return;
        }
        if !letters::knows(text) {
            self.texts.push(Text {
                text: text.to_owned(),
                area,
                align,
                colour,
            });
            return;
        }
        let size = size * self.dpi as f32 / 96.0;
        let room = area.width as f32;
        let text = letters::fitted(text, size, weight, room);
        let spare = room - letters::width(&text, size, weight);
        let left = area.x as f32
            + match align {
                Align::Left => 0.0,
                Align::Right => spare,
            };
        letters::write(
            &mut self.canvas,
            &text,
            left,
            (area.y, area.bottom()),
            size,
            weight,
            colour,
        );
    }

    /// How wide a text is, at 100 %.
    fn wide(text: &str, (size, weight): (f32, Weight)) -> i32 {
        letters::width(text, size, weight).ceil() as i32
    }

    /// An icon in the middle of the height of `area`, `at` from its left.
    fn icon(&mut self, svg: &str, area: Area, at: i32, side: i32, colour: Colour, opacity: f32) {
        let side = self.px(side);
        let (x, y) = (area.x + self.px(at), area.y + (area.height - side) / 2);
        self.canvas.icon(svg, x, y, side, colour, opacity);
    }

    /// `area` less `left` and `right`, at 100 %.
    fn within(&self, area: Area, left: i32, right: i32) -> Area {
        let (left, right) = (self.px(left), self.px(right));
        Area {
            x: area.x + left,
            width: area.width - left - right,
            ..area
        }
    }

    /// The width of `area`, at 100 %.
    fn units(&self, area: Area) -> i32 {
        area.width * 96 / self.dpi.max(1)
    }

    fn line(&mut self, area: Area) {
        let thick = self.px(1).max(1);
        let line = Area {
            y: area.y + (area.height - thick) / 2,
            height: thick,
            ..self.within(area, 4, 4)
        };
        self.canvas.block(line, 0.0, WHITE, LINE);
    }

    fn head(&mut self, text: &str, detail: &str, area: Area, aimed: bool) {
        if aimed {
            self.block(area, RADIUS, WHITE, HOVER);
        }
        self.logo(area);
        let font = (HEADING, Weight::Strong);
        self.write(text, self.within(area, 41, 70), font, Align::Left, TEXT);
        let detail_at = self.within(area, 200, AROUND);
        self.write(detail, detail_at, (SMALL, Weight::Medium), Align::Right, SOFT);
    }

    /// Two sliders, as on the window (`AppLogo`).
    fn logo(&mut self, area: Area) {
        let side = 23.0 * self.dpi as f32 / 96.0;
        let unit = side / 24.0;
        let (x, y) = (
            area.x as f32 + self.px(AROUND) as f32,
            area.y as f32 + (area.height as f32 - side) / 2.0,
        );
        for (down, handle) in [(6.0, 14.0), (16.0, 6.0)] {
            let mut block = |from: f32, to: f32, top: f32, bottom: f32, radius: f32, colour, seen| {
                self.canvas.round(
                    x + from * unit,
                    y + top * unit,
                    x + to * unit,
                    y + bottom * unit,
                    radius * unit,
                    colour,
                    seen,
                );
            };
            block(2.0, 22.0, down, down + 2.0, 0.0, OWN, 0.45);
            block(2.0, handle, down, down + 2.0, 0.0, OWN, 1.0);
            block(handle, handle + 4.0, down - 4.0, down + 6.0, 1.0, HANDLE, 1.0);
        }
    }

    fn device(&mut self, device: &Device, low: bool, area: Area, aimed: bool, place: u8) {
        let wall = if aimed {
            between(device.wall, WHITE, 0.12)
        } else {
            device.wall
        };
        self.block(area, DEVICE_RADIUS, wall, 1.0);
        let seen = if device.asleep { FAINT } else { 1.0 };
        // The drawing, a little larger under the pointer.
        let (wide, tall, top) = if low { (84, 48, 9) } else { (108, 95, 12) };
        let grown = if aimed { 2 } else { 0 };
        let (wide, tall) = (self.px(wide + 2 * grown), self.px(tall + 2 * grown));
        let drawing = Area {
            x: area.x + (area.width - wide) / 2,
            y: area.y + self.px(top - grown),
            width: wide,
            height: tall,
        };
        if let Some(picture) = &device.picture {
            self.canvas.picture(picture, drawing, seen);
        } else {
            let side = self.px(if low { 34 } else { 54 });
            let (x, y) = (
                area.x + (area.width - side) / 2,
                drawing.y + (drawing.height - side) / 2,
            );
            self.canvas.icon(device.icon, x, y, side, CHOICE, seen);
        }

        // The name and the level on one line, the gauge under them.
        let line = Area {
            y: area.bottom() - self.px(40),
            height: self.px(20),
            ..self.within(area, 11, 11)
        };
        let colour = match device.level {
            _ if device.asleep => SOFT,
            Some(level) => battery(level),
            None => SOFT,
        };
        let strong = (HEADING - 0.5, Weight::Strong);
        let level = Self::wide(&device.written, strong);
        self.write(&device.written, line, strong, Align::Right, colour);
        let mut taken = level + 6;
        if device.charging {
            let at = self.units(line) - level - 17;
            self.icon(icon::LIGHTNING, line, at, 15, colour, 1.0);
            taken += 17;
        }
        let name = self.within(line, 0, taken);
        let shade = if device.asleep { CHOICE } else { TEXT };
        self.write(&device.name, name, (HEADING - 0.5, Weight::Title), Align::Left, shade);
        if !device.state.is_empty() {
            let corner = Area {
                y: area.y + self.px(6),
                height: self.px(16),
                ..line
            };
            self.write(&device.state, corner, (SMALL, Weight::Medium), Align::Left, SOFT);
        }

        let tall = self.px(4);
        let gauge = Area {
            y: area.bottom() - self.px(15),
            height: tall,
            ..line
        };
        let round = tall as f32 / 2.0;
        self.canvas.block(gauge, round, BLACK, TRACK);
        if let Some(level) = device.level.filter(|&level| level > 0) {
            // One after the other, as the menu opens.
            let filled = eased((self.moment.age - 120.0 - 90.0 * f32::from(place)) / 700.0);
            let length = gauge.width as f32 * f32::from(level.min(100)) / 100.0 * filled;
            let full = Area {
                // Never less than its round ends.
                width: (length.round() as i32).max(tall),
                ..gauge
            };
            self.canvas
                .block(full, round, colour, if device.asleep { 0.6 } else { 1.0 });
        }
    }

    /// Behind the tiles, with the colour of the one that is on.
    fn band(&mut self, session: &Session, area: Area) {
        self.block(area, DEVICE_RADIUS, WHITE, BAND);
        let tiles: Vec<&Tile> = session
            .entries
            .iter()
            .filter_map(|entry| match entry {
                super::Entry::Tile(tile) => Some(tile),
                _ => None,
            })
            .collect();
        let Some(on) = session.tile_on() else { return };
        let (from, part) = self.moment.slid.unwrap_or((on, 1.0));
        let inner = self.within(area, TILE_EDGE, TILE_EDGE);
        let count = tiles.len() as f32;
        let at = from as f32 + (on as f32 - from as f32) * part;
        let left = inner.x as f32 + inner.width as f32 * at / count;
        let edge = self.px(TILE_EDGE) as f32;
        let colour = between(
            tiles.get(from).map_or(tiles[on].hue, |tile| tile.hue),
            tiles[on].hue,
            part,
        );
        let radius = self.px(RADIUS) as f32;
        self.canvas.round(
            left,
            area.y as f32 + edge,
            left + inner.width as f32 / count,
            area.bottom() as f32 - edge,
            radius,
            colour,
            1.0,
        );
    }

    fn tile(&mut self, tile: &Tile, area: Area, aimed: bool) {
        let colour = match tile.on {
            true => DARK,
            false if aimed => TEXT,
            false => CHOICE,
        };
        // The icon and the text together in the middle.
        let font = (VALUE, Weight::Strong);
        let text = Self::wide(&tile.text, font);
        let at = (self.units(area) - text - 24) / 2;
        self.icon(tile.icon, area, at, 18, colour, 1.0);
        self.write(&tile.text, self.within(area, at + 24, 0), font, Align::Left, colour);
    }

    fn back(&mut self, title: &str, area: Area, aimed: bool) {
        if aimed {
            self.block(area, RADIUS, WHITE, HOVER);
        }
        self.icon(icon::BACK, area, AROUND, 14, CHOICE, 1.0);
        let font = (PAGE, Weight::Strong);
        self.write(title, self.within(area, 33, AROUND), font, Align::Left, TEXT);
    }

    fn item(&mut self, item: &Item, inside: bool, area: Area, aimed: bool) {
        let chosen = item.mark == Mark::Check(true);
        if chosen || aimed {
            self.block(area, RADIUS, WHITE, if chosen { CHOSEN } else { HOVER });
        }
        let colour = match item.enabled {
            false => between(GROUND, SOFT, 0.75),
            true if chosen || aimed => TEXT,
            true => CHOICE,
        };
        let lit = !item.lights.is_empty();
        let left = match item.mark {
            Mark::Icon(_) if inside => 35,
            // As far from its icon as the text of "Options".
            Mark::Icon(_) => TEXT_AT,
            _ if lit => AROUND + 97,
            _ => AROUND,
        };
        let right = match item.mark {
            Mark::Check(true) => 32,
            Mark::Switch(_) => 52,
            _ => AROUND,
        };
        if lit {
            let (wide, tall) = (self.px(86), self.px(29));
            let strip = Area {
                x: area.x + self.px(AROUND),
                y: area.y + (area.height - tall) / 2,
                width: wide,
                height: tall,
            };
            let round = self.px(5) as f32;
            self.canvas.strip(strip, round, &item.lights);
        }
        let font = (BODY, if chosen { Weight::Strong } else { Weight::Medium });
        let mut line = self.within(area, left, right);
        if !item.detail.is_empty() {
            let half = self.px(17);
            let middle = area.y + area.height / 2;
            let under = Area {
                y: middle + self.px(1),
                height: half,
                ..line
            };
            self.write(&item.detail, under, (SMALL, Weight::Medium), Align::Left, SOFT);
            line = Area {
                y: middle - half,
                height: half,
                ..line
            };
        }
        self.write(&item.text, line, font, Align::Left, colour);
        match item.mark {
            Mark::Check(true) => {
                let at = self.units(area) - AROUND - 14;
                self.icon(icon::CHECK, area, at, 14, TEXT, 1.0);
            }
            Mark::Check(false) => {}
            Mark::Switch(on) => self.switch(on, area),
            Mark::Icon(svg) => self.icon(svg, area, AROUND, 18, ICON, 1.0),
        }
    }

    /// Like those of the window.
    fn switch(&mut self, on: bool, area: Area) {
        let (width, height) = (self.px(34), self.px(20));
        let track = Area {
            x: area.right() - self.px(AROUND) - width,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        };
        let round = height as f32 / 2.0;
        if on {
            self.canvas.block(track, round, OWN, 1.0);
        } else {
            self.canvas.block(track, round, WHITE, 0.2);
        }
        let margin = self.px(3);
        let side = height - 2 * margin;
        let knob = Area {
            x: if on {
                track.right() - margin - side
            } else {
                track.x + margin
            },
            y: track.y + margin,
            width: side,
            height: side,
        };
        self.canvas.block(knob, side as f32 / 2.0, WHITE, 1.0);
    }

    fn group(&mut self, group: &Group, area: Area, aimed: bool) {
        if aimed {
            self.block(area, RADIUS, WHITE, HOVER);
        }
        self.icon(group.icon, area, AROUND, 18, ICON, 1.0);
        let font = (BODY, Weight::Title);
        if group.half {
            let text = self.within(area, TEXT_AT, AROUND);
            self.write(&group.title, text, (BODY, Weight::Medium), Align::Left, CHOICE);
            return;
        }
        self.write(&group.title, self.within(area, TEXT_AT, 20), font, Align::Left, TEXT);
        let arrow_at = self.units(area) - AROUND - 13;
        self.icon(icon::INTO, area, arrow_at, 13, SOFT, 1.0);
        // What is chosen never runs into the title, nor its colours.
        let title = Self::wide(&group.title, font) + 14;
        let strip = if group.lights.is_empty() { 0 } else { 52 };
        let value = self.within(area, TEXT_AT + title + strip, AROUND + 24);
        let small = (VALUE, Weight::Medium);
        self.write(&group.chosen, value, small, Align::Right, SOFT);
        if strip > 0 {
            let text = Self::wide(&group.chosen, small).min(self.units(value));
            let (wide, tall) = (self.px(44), self.px(14));
            let strip = Area {
                x: value.right() - self.px(text + 8) - wide,
                y: area.y + (area.height - tall) / 2,
                width: wide,
                height: tall,
            };
            let round = self.px(4) as f32;
            self.canvas.strip(strip, round, &group.lights);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_menu::Entry;

    /// Every icon is read whole: `outline` stops at what it does not know (and says so in a
    /// debug build).
    #[test]
    fn every_icon_draws_something() {
        for svg in [
            icon::MOUSE,
            icon::KEYBOARD,
            icon::HEADSET,
            icon::CONTROLLER,
            icon::BLUETOOTH,
            icon::BATTERY,
            icon::LIGHTNING,
            icon::MICROPHONE,
            icon::MUTED,
            icon::WAVES,
            icon::SLIDERS,
            icon::MASK,
            icon::PROFILE,
            icon::GEAR,
            icon::POWER,
            icon::FOLDER,
            icon::INTO,
            icon::BACK,
            icon::CHECK,
        ] {
            let mut canvas = Canvas::new(24, 24, [0, 0, 0]);
            canvas.icon(svg, 0, 0, 24, [255, 255, 255], 1.0);
            let lit = canvas.bgra.chunks_exact(4).filter(|pixel| pixel[0] > 128).count();
            assert!((10..400).contains(&lit), "{lit} pixels of {svg}");
        }
    }

    fn item(id: usize, text: String) -> Entry {
        Entry::Item(Item {
            id,
            text,
            detail: String::new(),
            lights: Vec::new(),
            mark: Mark::Check(false),
            enabled: true,
        })
    }

    #[test]
    fn only_what_shows_is_drawn() {
        // Names Windows has to write.
        let items = (0..50).map(|id| item(id, format!("マウス {id}")));
        let session = Session::new(items.collect());
        let drawn = page(&session, 96, (332, 200), 360, Moment::REST);
        assert_eq!(drawn.canvas.bgra.len(), 332 * 200 * 4);
        assert!(drawn.texts.iter().any(|text| text.text == "マウス 10"));
        assert!(
            !drawn
                .texts
                .iter()
                .any(|text| text.text == "マウス 0" || text.text == "マウス 30")
        );
    }

    #[test]
    fn a_page_fades_in_under_the_first_line() {
        let head = Entry::Head {
            id: 1,
            text: "Rigsapp".to_owned(),
            detail: String::new(),
        };
        let session = Session::new(vec![head, item(2, "one".to_owned())]);
        let lit = |turned: f32| {
            let moment = Moment { turned, ..Moment::REST };
            let canvas = page(&session, 96, (332, 100), 0, moment).canvas;
            let (head, rest) = canvas.bgra.split_at(332 * 4 * 47);
            [head, rest].map(|part| part.chunks_exact(4).filter(|pixel| pixel[1] > 0x40).count())
        };
        assert_eq!(lit(0.0)[1], 0);
        assert!(lit(1.0)[1] > 20);
        assert_eq!(lit(0.0)[0], lit(1.0)[0]);
    }

    #[test]
    fn a_battery_goes_from_red_to_green() {
        let (empty, half, full) = (battery(3), battery(50), battery(100));
        assert!(empty[0] > 200 && empty[1] < 140, "{empty:?}");
        assert!(half[0] > 200 && half[1] > 180, "{half:?}");
        assert!(full[1] > 200 && full[0] < 140, "{full:?}");
    }
}
