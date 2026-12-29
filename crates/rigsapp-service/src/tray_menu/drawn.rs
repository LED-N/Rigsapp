//! How each thing of the menu looks: painted here but for its texts, which are listed for
//! Windows to write. The colours are those of `Theme` (`crates/rigsapp-gui/ui/theme.slint`).

use super::paint::{Area, Canvas, Colour};
use super::{Cell, Device, Group, Item, Mark, Session, Shown, Tile, hue, icon, scaled};
use crate::icon as app_icon;

const GROUND: Colour = [0x0F, 0x11, 0x12];
pub const PANEL: Colour = [0x18, 0x1A, 0x1B];
const RAISED: Colour = [0x21, 0x23, 0x25];
const HOVER: Colour = [0x2B, 0x2D, 0x2F];
pub const LINES: Colour = [0x33, 0x36, 0x38];
const TRACK: Colour = [0x3B, 0x3E, 0x41];
const BORDER: Colour = [0x75, 0x78, 0x7B];
const TEXT: Colour = [0xEF, 0xF0, 0xF2];
const SOFT: Colour = [0xBB, 0xBE, 0xC1];
const LABEL: Colour = [0x99, 0x9C, 0x9F];

/// Corners, at 100 %.
const RADIUS: i32 = 4;
/// From the side of a line to what it holds, and where its text starts.
const AROUND: i32 = 10;
const TEXT_AT: i32 = 40;
const DEVICE_TEXT_AT: i32 = 70;
/// How faint something that cannot be chosen is.
const FAINT: f32 = 0.45;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    Body,
    Strong,
    Small,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

/// A text to write, in the middle of the height of its area; cut with "…" when it is too long.
pub struct Text {
    pub text: String,
    pub area: Area,
    pub font: Font,
    pub align: Align,
    pub colour: Colour,
}

pub struct Page {
    canvas: Canvas,
    texts: Vec<Text>,
    dpi: i32,
}

/// The part of the menu that shows in a window of this size.
pub fn page(session: &Session, dpi: i32, (width, height): (i32, i32), scrolled: i32) -> (Canvas, Vec<Text>) {
    let mut page = Page {
        canvas: Canvas::new(width, height, PANEL),
        texts: Vec::new(),
        dpi,
    };
    for (at, cell) in session.cells(dpi).0.iter().enumerate() {
        let area = Area {
            y: cell.area.y - scrolled,
            ..cell.area
        };
        if area.bottom() > 0 && area.y < height {
            page.cell(&Cell { area, ..*cell }, session.aimed() == Some(at));
        }
    }
    (page.canvas, page.texts)
}

/// `part` of `colour` over `under`.
fn over(under: Colour, colour: Colour, part: f32) -> Colour {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part).round() as u8;
    [
        mix(under[0], colour[0]),
        mix(under[1], colour[1]),
        mix(under[2], colour[2]),
    ]
}

impl Page {
    fn px(&self, size: i32) -> i32 {
        scaled(size, self.dpi)
    }

    fn block(&mut self, area: Area, colour: Colour) {
        let radius = self.px(RADIUS) as f32;
        self.canvas.block(area, radius, colour, 1.0);
    }

    fn write(&mut self, text: &str, area: Area, font: Font, align: Align, colour: Colour) {
        if !text.is_empty() && area.width > 0 {
            self.texts.push(Text {
                text: text.to_owned(),
                area,
                font,
                align,
                colour,
            });
        }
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

    fn cell(&mut self, cell: &Cell, aimed: bool) {
        let area = cell.area;
        match cell.shown {
            Shown::Line => {
                let thick = self.px(1).max(1);
                let line = Area {
                    y: area.y + (area.height - thick) / 2,
                    height: thick,
                    ..area
                };
                self.canvas.block(line, 0.0, LINES, 1.0);
                return;
            }
            Shown::Panel => return self.block(area, GROUND),
            Shown::Tile(tile) => return self.tile(tile, area, aimed),
            _ => {}
        }
        if aimed {
            self.block(area, HOVER);
        }
        match cell.shown {
            Shown::Head { text, detail, .. } => self.head(text, detail, area),
            Shown::Device(device) => self.device(device, area),
            Shown::Item { item, inside } => self.item(item, inside, area, aimed),
            Shown::Group { group, open, .. } => self.group(group, open, area),
            Shown::Line | Shown::Panel | Shown::Tile(_) => {}
        }
    }

    fn head(&mut self, text: &str, detail: &str, area: Area) {
        let side = self.px(26);
        let logo = app_icon::rigsapp(side.unsigned_abs(), app_icon::Look { problem: false });
        let (x, y) = (area.x + self.px(7), area.y + (area.height - side) / 2);
        self.canvas.straight(&logo.rgba, side, x, y);
        self.write(text, self.within(area, TEXT_AT, 60), Font::Strong, Align::Left, TEXT);
        self.write(detail, self.within(area, 200, AROUND), Font::Small, Align::Right, LABEL);
    }

    fn device(&mut self, device: &Device, area: Area) {
        let seen = if device.asleep { FAINT } else { 1.0 };
        let side = self.px(54);
        let place = Area {
            x: area.x + self.px(6),
            y: area.y + (area.height - side) / 2,
            width: side,
            height: side,
        };
        let hue = if device.asleep { hue::GREY } else { device.hue };
        if let Some(picture) = &device.picture {
            // Dark as they are, the devices stand out on a glow, in the colour of their battery.
            self.canvas.glow(place, hue, 0.2 * seen);
            self.canvas.picture(picture, place, seen);
        } else {
            self.icon(device.icon, area, 17, 32, SOFT, seen);
        }

        // The name and the level on one line, the gauge under them.
        let line = Area {
            y: area.y + self.px(12),
            height: self.px(20),
            ..area
        };
        let state = if device.state.is_empty() { 0 } else { 72 };
        let level = if device.charging { 62 } else { 46 };
        let name = self.within(line, DEVICE_TEXT_AT, AROUND + level + state);
        self.write(
            &device.name,
            name,
            Font::Body,
            Align::Left,
            if device.asleep { LABEL } else { TEXT },
        );
        self.write(
            &device.state,
            self.within(line, 150, AROUND + 46),
            Font::Small,
            Align::Right,
            LABEL,
        );
        if device.charging {
            self.icon(
                icon::LIGHTNING,
                line,
                area_units(area, self.dpi) - AROUND - 58,
                15,
                hue,
                1.0,
            );
        }
        self.write(
            &device.written,
            self.within(line, 180, AROUND),
            Font::Strong,
            Align::Right,
            hue,
        );

        let gauge = self.within(area, DEVICE_TEXT_AT, AROUND);
        let tall = self.px(4);
        let gauge = Area {
            y: area.y + self.px(38),
            height: tall,
            ..gauge
        };
        let round = tall as f32 / 2.0;
        self.canvas.block(gauge, round, TRACK, 1.0);
        if let Some(level) = device.level.filter(|&level| level > 0) {
            let full = Area {
                // Never less than its round ends.
                width: (gauge.width * i32::from(level.min(100)) / 100).max(tall),
                ..gauge
            };
            self.canvas
                .block(full, round, hue, if device.asleep { 0.6 } else { 1.0 });
        }
    }

    fn tile(&mut self, tile: &Tile, area: Area, aimed: bool) {
        let ground = if aimed { HOVER } else { RAISED };
        let seen = if tile.enabled { 1.0 } else { FAINT };
        if tile.on {
            // Its foot first: the tile covers all of it but that.
            self.block(area, over(PANEL, tile.hue, seen));
            let foot = self.px(3);
            let above = Area {
                height: area.height - foot,
                ..area
            };
            let tinted = over(ground, tile.hue, 0.12 * seen);
            self.block(above, tinted);
            // Square where it meets its foot.
            let low = Area {
                y: above.bottom() - self.px(RADIUS),
                height: self.px(RADIUS),
                ..above
            };
            self.canvas.block(low, 0.0, tinted, 1.0);
        } else {
            self.block(area, ground);
        }
        let side = self.px(24);
        self.canvas.icon(
            tile.icon,
            area.x + (area.width - side) / 2,
            area.y + self.px(9),
            side,
            if tile.on { tile.hue } else { LABEL },
            seen,
        );
        let line = |top: i32| Area {
            y: area.y + scaled(top, self.dpi),
            height: scaled(16, self.dpi),
            ..area
        };
        let (first, second) = (line(36), line(52));
        let colour = |colour: Colour| over(ground, colour, seen);
        let (font, text) = if tile.on {
            (Font::Strong, TEXT)
        } else {
            (Font::Body, SOFT)
        };
        self.write(&tile.text, first, font, Align::Centre, colour(text));
        self.write(&tile.detail, second, Font::Small, Align::Centre, colour(LABEL));
    }

    fn item(&mut self, item: &Item, inside: bool, area: Area, aimed: bool) {
        let chosen = item.mark == Mark::Check(true);
        let colour = match item.enabled {
            false => over(if inside { GROUND } else { PANEL }, LABEL, 0.8),
            true if chosen || aimed || !inside => TEXT,
            true => SOFT,
        };
        let (left, right) = match item.mark {
            Mark::Check(true) => (AROUND, 30),
            Mark::Check(false) => (AROUND, AROUND),
            Mark::Switch(_) => (AROUND, 50),
            Mark::Icon(_) if inside => (34, AROUND),
            Mark::Icon(_) => (TEXT_AT, AROUND),
        };
        let font = if chosen { Font::Strong } else { Font::Body };
        self.write(&item.text, self.within(area, left, right), font, Align::Left, colour);
        let from_right = |size: i32| area_units(area, self.dpi) - AROUND - size;
        match item.mark {
            Mark::Check(true) => self.icon(icon::CHECK, area, from_right(12), 12, hue::VIOLET, 1.0),
            Mark::Check(false) => {}
            Mark::Switch(on) => self.switch(on, area),
            Mark::Icon(svg) if inside => self.icon(svg, area, 9, 16, SOFT, 1.0),
            Mark::Icon(svg) => self.icon(svg, area, 11, 18, SOFT, 1.0),
        }
    }

    /// Like those of the window: violet when on, an outline when off.
    fn switch(&mut self, on: bool, area: Area) {
        let (width, height) = (self.px(30), self.px(16));
        let track = Area {
            x: area.right() - self.px(AROUND) - width,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        };
        let round = height as f32 / 2.0;
        let edge = self.px(1).max(1);
        let inner = |by: i32| Area {
            x: track.x + by,
            y: track.y + by,
            width: track.width - 2 * by,
            height: track.height - 2 * by,
        };
        self.canvas
            .block(track, round, if on { hue::VIOLET } else { BORDER }, 1.0);
        if !on {
            self.canvas.block(inner(edge), round - edge as f32, GROUND, 1.0);
        }
        let margin = self.px(3);
        let knob = inner(margin);
        let knob = Area {
            x: if on { knob.right() - knob.height } else { knob.x },
            width: knob.height,
            ..knob
        };
        self.canvas
            .block(knob, knob.height as f32 / 2.0, if on { GROUND } else { SOFT }, 1.0);
    }

    fn group(&mut self, group: &Group, open: bool, area: Area) {
        self.icon(group.icon, area, 11, 18, group.hue, 1.0);
        let after = AROUND + 12;
        self.write(
            &group.title,
            self.within(area, TEXT_AT, after),
            if open { Font::Strong } else { Font::Body },
            Align::Left,
            TEXT,
        );
        let arrow = if open { icon::OPENED } else { icon::CLOSED };
        let from_right = area_units(area, self.dpi) - after;
        self.icon(arrow, area, from_right, 11, LABEL, 1.0);
        if !open {
            // About the title's width: what is chosen never runs into it.
            let title = i32::try_from(group.title.chars().count()).unwrap_or(0) * 7 + 14;
            let chosen = self.within(area, TEXT_AT + title, after + 8);
            self.write(&group.chosen, chosen, Font::Body, Align::Right, LABEL);
        }
    }
}

/// The width of `area` at 100 %.
fn area_units(area: Area, dpi: i32) -> i32 {
    area.width * 96 / dpi.max(1)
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
            icon::CLOSED,
            icon::OPENED,
            icon::CHECK,
        ] {
            let mut canvas = Canvas::new(24, 24, [0, 0, 0]);
            canvas.icon(svg, 0, 0, 24, [255, 255, 255], 1.0);
            let lit = canvas.bgra.chunks_exact(4).filter(|pixel| pixel[0] > 128).count();
            assert!((10..400).contains(&lit), "{lit} pixels of {svg}");
        }
    }

    #[test]
    fn only_what_shows_is_written() {
        let items = (0..50).map(|id| {
            Entry::Item(Item {
                id,
                text: format!("item {id}"),
                mark: Mark::Check(false),
                enabled: true,
            })
        });
        let session = Session::new(items.collect());
        let (canvas, texts) = page(&session, 96, (336, 200), 340);
        assert_eq!(canvas.bgra.len(), 336 * 200 * 4);
        assert!(texts.iter().any(|text| text.text == "item 10"));
        assert!(!texts.iter().any(|text| text.text == "item 0" || text.text == "item 30"));
    }
}
