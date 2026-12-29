//! The menu of the tray icon, in Rigsapp's look: what it holds, where each thing
//! goes and how one moves in it, without Win32. `drawn.rs` says how each thing looks, `paint.rs`
//! paints, `win32.rs` shows the window and waits for the choice.
//!
//! A group (the microphones, the voices, the profiles…) opens in place, under its name, one at
//! a time: no second window to reach with the pointer. A switch leaves the menu open: one sees
//! it change ([`Menu::show`]).

mod drawn;
pub mod notice_picture;
mod paint;
#[cfg(windows)]
mod win32;
pub mod words;

use rigsapp_core::device_pictures::Picture;

use paint::{Area, Colour};
#[cfg(windows)]
pub use win32::Menu;

/// The colours of the kinds of things, those of the window's pages.
pub mod hue {
    use super::Colour;

    pub const BLUE: Colour = [0x5E, 0xB1, 0xFF];
    pub const GREEN: Colour = [0x63, 0xD1, 0x8F];
    pub const PINK: Colour = [0xFF, 0x7E, 0xB6];
    pub const ORANGE: Colour = [0xFF, 0x9F, 0x4D];
    pub const CYAN: Colour = [0x45, 0xD3, 0xE0];
    pub const VIOLET: Colour = [0xB0, 0x82, 0xF7];
    pub const YELLOW: Colour = [0xF7, 0xCE, 0x3E];
    pub const RED: Colour = [0xF6, 0x6D, 0x67];
    pub const GREY: Colour = [0x99, 0x9C, 0x9F];
}

/// The icons, all of one family (Phosphor, `icons/LICENSE`).
pub mod icon {
    pub const MOUSE: &str = include_str!("../icons/mouse.svg");
    pub const KEYBOARD: &str = include_str!("../icons/keyboard.svg");
    pub const HEADSET: &str = include_str!("../icons/headset.svg");
    pub const CONTROLLER: &str = include_str!("../icons/game-controller.svg");
    pub const BLUETOOTH: &str = include_str!("../icons/bluetooth.svg");
    pub const BATTERY: &str = include_str!("../icons/battery.svg");
    pub const LIGHTNING: &str = include_str!("../icons/lightning.svg");
    pub const MICROPHONE: &str = include_str!("../icons/microphone.svg");
    pub const MUTED: &str = include_str!("../icons/microphone-slash.svg");
    pub const WAVES: &str = include_str!("../icons/waveform.svg");
    pub const SLIDERS: &str = include_str!("../icons/sliders-horizontal.svg");
    pub const MASK: &str = include_str!("../icons/mask-happy.svg");
    pub const PROFILE: &str = include_str!("../icons/user-square.svg");
    pub const GEAR: &str = include_str!("../icons/gear.svg");
    pub const POWER: &str = include_str!("../icons/power.svg");
    pub const FOLDER: &str = include_str!("../icons/folder.svg");
    pub const CLOSED: &str = include_str!("../icons/caret-down.svg");
    pub const OPENED: &str = include_str!("../icons/caret-up.svg");
    pub const CHECK: &str = include_str!("../icons/check.svg");
}

/// What a menu is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Line,
    /// Rigsapp's own line, first: a click opens its window.
    Head {
        id: usize,
        text: String,
        detail: String,
    },
    Device(Device),
    /// Side by side with the tiles before and after it.
    Tile(Tile),
    Item(Item),
    Group(Group),
}

/// A wireless device and its battery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: usize,
    pub name: String,
    /// The drawing of this very model, when Rigsapp's window left it; otherwise its icon.
    pub picture: Option<Picture>,
    pub icon: &'static str,
    /// What is left, out of 100: the length of its gauge. `None`: not known.
    pub level: Option<u8>,
    /// The same as written: "59 %", or a word.
    pub written: String,
    /// "En veille"; empty when there is nothing to say.
    pub state: String,
    pub hue: Colour,
    pub charging: bool,
    pub asleep: bool,
}

/// Something on or off, shown by its picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub id: usize,
    pub icon: &'static str,
    /// Its colour while it is on.
    pub hue: Colour,
    pub text: String,
    /// Under it, smaller.
    pub detail: String,
    /// The whole of it, for screen readers.
    pub said: String,
    pub on: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// One of several: a check when it is the one.
    Check(bool),
    Switch(bool),
    /// An action, with its icon.
    Icon(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// What [`Menu::choice`] returns when it is chosen.
    pub id: usize,
    pub text: String,
    pub mark: Mark,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub icon: &'static str,
    pub hue: Colour,
    pub title: String,
    /// Said beside the title while the group is closed: what is chosen in it.
    pub chosen: String,
    /// Its items side by side, when they are many and short.
    pub columns: i32,
    /// Shares its line with the one after it.
    pub half: bool,
    /// Lines and items.
    pub entries: Vec<Entry>,
}

impl Group {
    /// A group whose closed line says which of its items is checked.
    pub fn choices(icon: &'static str, hue: Colour, title: &str, entries: Vec<Entry>) -> Self {
        let chosen = entries.iter().find_map(|entry| match entry {
            Entry::Item(item) if item.mark == Mark::Check(true) => Some(item.text.clone()),
            _ => None,
        });
        Self {
            icon,
            hue,
            title: title.to_owned(),
            chosen: chosen.unwrap_or_default(),
            columns: 1,
            half: false,
            entries,
        }
    }
}

/// Sizes at 100 %, in pixels.
const WIDTH: i32 = 336;
/// Between the window's edge and what it holds.
const EDGE: i32 = 8;
const HEAD: i32 = 44;
const DEVICE: i32 = 60;
const TILE: i32 = 74;
const BETWEEN_TILES: i32 = 6;
const ROW: i32 = 34;
const INSIDE_ROW: i32 = 30;
/// Around the items of an open group.
const PANEL_EDGE: i32 = 4;
const LINE: i32 = 13;

/// One thing of the menu as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown<'a> {
    Line,
    /// Behind the items of the open group.
    Panel,
    Head {
        id: usize,
        text: &'a str,
        detail: &'a str,
    },
    Device(&'a Device),
    Tile(&'a Tile),
    /// `inside`: in an open group.
    Item {
        item: &'a Item,
        inside: bool,
    },
    /// The group at this place among the entries.
    Group {
        place: usize,
        group: &'a Group,
        open: bool,
    },
}

impl Shown<'_> {
    /// Whether the pointer and the arrows stop on it.
    fn stops(&self) -> bool {
        match self {
            Shown::Line | Shown::Panel => false,
            Shown::Head { .. } | Shown::Device(_) | Shown::Group { .. } => true,
            Shown::Tile(tile) => tile.enabled,
            Shown::Item { item, .. } => item.enabled,
        }
    }

    /// For screen readers.
    fn said(&self) -> String {
        match self {
            Shown::Line | Shown::Panel => String::new(),
            Shown::Head { text, .. } => (*text).to_owned(),
            Shown::Device(device) => format!("{} {} {}", device.name, device.written, device.state),
            Shown::Tile(tile) if tile.on => format!("{} ✓", tile.said),
            Shown::Tile(tile) => tile.said.clone(),
            Shown::Item { item, .. } => match item.mark {
                Mark::Check(true) | Mark::Switch(true) => format!("{} ✓", item.text),
                _ => item.text.clone(),
            },
            Shown::Group { group, .. } => format!("{} {}", group.title, group.chosen),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Cell<'a> {
    shown: Shown<'a>,
    /// In pixels, from the menu's corner, before any scrolling.
    area: Area,
}

/// What choosing something does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Nothing,
    Choose(usize),
    /// A group opened or closed.
    Redraw,
}

/// `size` at 100 %, on a screen with this many dots per inch.
fn scaled(size: i32, dpi: i32) -> i32 {
    (size * dpi + 48).div_euclid(96)
}

/// The menu while it is open.
struct Session {
    entries: Vec<Entry>,
    /// The group open, by its place among the entries.
    open: Option<usize>,
    /// What is under the pointer, or reached with the arrows: its place among the cells.
    aimed: Option<usize>,
}

impl Session {
    fn new(entries: Vec<Entry>) -> Self {
        Self {
            entries: without_useless_lines(entries),
            open: None,
            aimed: None,
        }
    }

    /// The same menu, once something in it changed.
    fn show(&mut self, entries: Vec<Entry>) {
        self.entries = without_useless_lines(entries);
        let still = |place: &usize| matches!(self.entries.get(*place), Some(Entry::Group(_)));
        self.open = self.open.filter(still);
        self.aimed = self.aimed.filter(|&at| {
            let (cells, _) = self.cells(96);
            cells.get(at).is_some_and(|cell| cell.shown.stops())
        });
    }

    /// What it shows and where, then its size.
    fn cells(&self, dpi: i32) -> (Vec<Cell<'_>>, (i32, i32)) {
        let mut layout = Layout {
            cells: Vec::new(),
            top: EDGE,
            dpi,
        };
        let mut place = 0;
        while let Some(entry) = self.entries.get(place) {
            // Those that share a line.
            let beside = 1 + match entry {
                Entry::Tile(_) => {
                    let after = self.entries[place + 1..].iter();
                    after.take_while(|entry| matches!(entry, Entry::Tile(_))).count()
                }
                Entry::Group(group) if group.half => 1,
                _ => 0,
            };
            let end = (place + beside).min(self.entries.len());
            let shown: Vec<Shown> = (place..end).filter_map(|place| self.shown(place)).collect();
            let height = match entry {
                Entry::Line => LINE,
                Entry::Head { .. } => HEAD,
                Entry::Device(_) => DEVICE,
                Entry::Tile(_) => TILE,
                Entry::Item(_) | Entry::Group(_) => ROW,
            };
            let gap = if matches!(entry, Entry::Tile(_)) {
                BETWEEN_TILES
            } else {
                0
            };
            layout.line(&shown, shown.len(), EDGE, height, gap);
            if gap > 0 {
                layout.top += BETWEEN_TILES;
            }
            if let Some(Entry::Group(group)) = self
                .open
                .filter(|open| (place..end).contains(open))
                .and_then(|open| self.entries.get(open))
            {
                layout.panel(group);
            }
            place = end;
        }
        let size = (scaled(WIDTH, dpi), scaled(layout.top + EDGE, dpi));
        (layout.cells, size)
    }

    fn shown(&self, place: usize) -> Option<Shown<'_>> {
        Some(match self.entries.get(place)? {
            Entry::Line => Shown::Line,
            Entry::Head { id, text, detail } => Shown::Head { id: *id, text, detail },
            Entry::Device(device) => Shown::Device(device),
            Entry::Tile(tile) => Shown::Tile(tile),
            Entry::Item(item) => Shown::Item { item, inside: false },
            Entry::Group(group) => Shown::Group {
                place,
                group,
                open: self.open == Some(place),
            },
        })
    }

    fn aimed(&self) -> Option<usize> {
        self.aimed
    }

    /// The pointer is over this cell, or over none. True: the menu must be drawn again.
    fn aim(&mut self, cell: Option<usize>) -> bool {
        let (cells, _) = self.cells(96);
        let cell = cell.filter(|&at| cells.get(at).is_some_and(|cell| cell.shown.stops()));
        std::mem::replace(&mut self.aimed, cell) != cell
    }

    /// The next line with something to choose (or the one before), around the ends; where
    /// several share it, the nearest one.
    fn step(&mut self, forward: bool) {
        let (cells, _) = self.cells(96);
        let from = self.aimed.and_then(|at| cells.get(at)).map(|cell| cell.area);
        let middle = from.map_or(0, |area| 2 * area.x + area.width);
        let nearest = |beyond: bool| {
            cells
                .iter()
                .enumerate()
                .filter(|(_, cell)| cell.shown.stops())
                .filter(|(_, cell)| match from {
                    Some(from) if beyond && forward => cell.area.y >= from.bottom(),
                    Some(from) if beyond => cell.area.bottom() <= from.y,
                    _ => true,
                })
                .min_by_key(|(_, cell)| {
                    let down = if forward { cell.area.y } else { -cell.area.bottom() };
                    (down, (2 * cell.area.x + cell.area.width - middle).abs())
                })
                .map(|(at, _)| at)
        };
        self.aimed = nearest(true).or_else(|| nearest(false));
    }

    /// The right and left arrows: what is beside, or else the group opens or closes, from
    /// inside too.
    fn arrow(&mut self, right: bool) {
        let (cells, _) = self.cells(96);
        let Some(from) = self.aimed.and_then(|at| cells.get(at)) else {
            return;
        };
        let beside = cells
            .iter()
            .enumerate()
            .filter(|(_, cell)| cell.shown.stops() && cell.area.y == from.area.y)
            .filter(|(_, cell)| {
                if right {
                    cell.area.x > from.area.x
                } else {
                    cell.area.x < from.area.x
                }
            })
            .min_by_key(|(_, cell)| (cell.area.x - from.area.x).abs())
            .map(|(at, _)| at);
        let place = match from.shown {
            Shown::Group { place, open, .. } if open != right => Some(place),
            Shown::Item { inside: true, .. } if !right => self.open,
            _ => None,
        };
        if beside.is_some() {
            self.aimed = beside;
        } else if let Some(place) = place {
            self.unfold(place, right);
        }
    }

    /// A click, or Enter, on what is aimed at.
    fn act(&mut self) -> Act {
        let (cells, _) = self.cells(96);
        let Some(cell) = self
            .aimed
            .and_then(|at| cells.get(at))
            .filter(|cell| cell.shown.stops())
        else {
            return Act::Nothing;
        };
        match cell.shown {
            Shown::Head { id, .. } => Act::Choose(id),
            Shown::Device(device) => Act::Choose(device.id),
            Shown::Tile(tile) => Act::Choose(tile.id),
            Shown::Item { item, .. } => Act::Choose(item.id),
            Shown::Group { place, open, .. } => {
                self.unfold(place, !open);
                Act::Redraw
            }
            Shown::Line | Shown::Panel => Act::Nothing,
        }
    }

    /// Opens or closes a group; what is aimed at is then its own line.
    fn unfold(&mut self, group: usize, open: bool) {
        self.open = open.then_some(group);
        self.aimed = self
            .cells(96)
            .0
            .iter()
            .position(|cell| matches!(cell.shown, Shown::Group { place, .. } if place == group));
    }
}

/// Lines at an end, or one after the other, separate nothing: they are left out.
fn without_useless_lines(entries: Vec<Entry>) -> Vec<Entry> {
    let mut kept: Vec<Entry> = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry != Entry::Line || kept.last().is_some_and(|last| *last != Entry::Line) {
            kept.push(entry);
        }
    }
    if kept.last() == Some(&Entry::Line) {
        kept.pop();
    }
    kept
}

struct Layout<'a> {
    cells: Vec<Cell<'a>>,
    /// Where the next line goes, at 100 %.
    top: i32,
    dpi: i32,
}

impl<'a> Layout<'a> {
    /// Each edge is scaled alone: two neighbours never leave a gap, whatever the scale.
    fn place(&mut self, shown: Shown<'a>, left: i32, top: i32, right: i32, bottom: i32) {
        let [left, top, right, bottom] = [left, top, right, bottom].map(|side| scaled(side, self.dpi));
        let area = Area {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        self.cells.push(Cell { shown, area });
    }

    /// One line, cut in as many equal parts as `columns`, `gap` apart.
    fn line(&mut self, shown: &[Shown<'a>], columns: usize, edge: i32, height: i32, gap: i32) {
        let columns = i32::try_from(columns).unwrap_or(1).max(1);
        let width = WIDTH - 2 * edge + gap;
        for (at, shown) in (0..).zip(shown) {
            let left = edge + width * at / columns;
            let right = edge + width * (at + 1) / columns - gap;
            self.place(*shown, left, self.top, right, self.top + height);
        }
        self.top += height;
    }

    /// The items of an open group.
    fn panel(&mut self, group: &'a Group) {
        let behind = self.cells.len();
        let start = self.top;
        self.place(Shown::Panel, 0, 0, 0, 0);
        self.top += PANEL_EDGE;
        for items in group.entries.split(|entry| *entry == Entry::Line) {
            if self.top > start + PANEL_EDGE {
                self.line(&[Shown::Line], 1, EDGE + PANEL_EDGE, PANEL_EDGE * 2 + 1, 0);
            }
            let items: Vec<Shown> = items
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Item(item) => Some(Shown::Item { item, inside: true }),
                    _ => None,
                })
                .collect();
            let columns = usize::try_from(group.columns).unwrap_or(1).max(1);
            for line in items.chunks(columns) {
                self.line(line, columns, EDGE + PANEL_EDGE, INSIDE_ROW, 0);
            }
        }
        self.top += PANEL_EDGE;
        let end = self.top;
        self.place(Shown::Panel, EDGE, start, WIDTH - EDGE, end);
        self.top += PANEL_EDGE;
        // Behind its items, thus before them.
        let panel = self.cells.pop();
        self.cells.splice(behind..=behind, panel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: usize) -> Entry {
        Entry::Item(Item {
            id,
            text: format!("item {id}"),
            mark: Mark::Check(id == 12),
            enabled: id != 1,
        })
    }

    fn tile(id: usize) -> Entry {
        Entry::Tile(Tile {
            id,
            icon: icon::MICROPHONE,
            hue: hue::GREEN,
            text: String::new(),
            detail: String::new(),
            said: format!("tile {id}"),
            on: true,
            enabled: true,
        })
    }

    fn presets(columns: i32) -> Entry {
        let entries = vec![item(11), item(12), Entry::Line, item(13)];
        let mut group = Group::choices(icon::SLIDERS, hue::ORANGE, "Presets", entries);
        group.columns = columns;
        Entry::Group(group)
    }

    /// A greyed item, an item, a group of three, an item.
    fn session() -> Session {
        Session::new(vec![
            Entry::Line,
            item(1),
            Entry::Line,
            Entry::Line,
            item(2),
            presets(1),
            Entry::Line,
            item(3),
            Entry::Line,
        ])
    }

    fn said(session: &Session) -> String {
        let at = session.aimed().expect("something aimed at");
        session.cells(96).0[at].shown.said()
    }

    #[test]
    fn useless_lines_are_left_out() {
        let session = session();
        let (cells, _) = session.cells(96);
        assert_eq!(cells.len(), 6);
        assert_eq!((cells[1].shown, cells[4].shown), (Shown::Line, Shown::Line));
        assert_eq!(cells[3].shown.said(), "Presets item 12");
    }

    #[test]
    fn the_arrows_skip_what_cannot_be_chosen_and_go_around() {
        let mut session = session();
        session.step(true);
        assert_eq!(said(&session), "item 2", "not the greyed one");
        session.step(true);
        session.step(true);
        assert_eq!(said(&session), "item 3");
        session.step(true);
        assert_eq!(said(&session), "item 2");
        session.step(false);
        assert_eq!(said(&session), "item 3");
        assert_eq!(session.act(), Act::Choose(3));
    }

    #[test]
    fn a_group_opens_in_place_and_closes_from_inside() {
        let mut session = session();
        assert!(session.aim(Some(3)));
        assert!(!session.aim(Some(3)));
        assert_eq!(session.act(), Act::Redraw);
        assert_eq!(said(&session), "Presets item 12");
        let (cells, _) = session.cells(96);
        assert_eq!(cells[4].shown, Shown::Panel, "behind its items");
        assert!(
            cells[5..9]
                .iter()
                .all(|cell| cell.area.bottom() <= cells[4].area.bottom())
        );
        session.step(true);
        session.step(true);
        assert_eq!(session.act(), Act::Choose(12));
        session.arrow(false);
        assert_eq!((session.cells(96).0.len(), session.aimed()), (6, Some(3)));
        session.arrow(true);
        assert_eq!(session.act(), Act::Redraw);
        assert_eq!(session.cells(96).0.len(), 6);
    }

    #[test]
    fn the_arrows_move_among_what_shares_a_line() {
        let mut session = Session::new(vec![tile(1), tile(2), tile(3), presets(2)]);
        session.step(true);
        assert_eq!(said(&session), "tile 1 ✓");
        session.arrow(true);
        session.arrow(true);
        assert_eq!(said(&session), "tile 3 ✓");
        session.arrow(true);
        assert_eq!(said(&session), "tile 3 ✓", "nothing beyond");
        session.step(true);
        session.arrow(true);
        session.step(true);
        assert_eq!(said(&session), "item 11");
        session.arrow(true);
        assert_eq!(said(&session), "item 12 ✓");
        session.step(true);
        assert_eq!(said(&session), "item 13");
        session.step(false);
        assert_eq!(said(&session), "item 11");
        session.arrow(false);
        assert_eq!(said(&session), "Presets item 12", "closed");
    }

    #[test]
    fn nothing_overlaps_at_any_scale() {
        let mut half = presets(2);
        if let Entry::Group(group) = &mut half {
            group.half = true;
        }
        let mut session = Session::new(vec![tile(1), tile(2), tile(3), Entry::Line, half, item(3)]);
        session.unfold(4, true);
        for dpi in [96, 120, 144, 168, 192, 288] {
            let (cells, (width, height)) = session.cells(dpi);
            for (at, cell) in cells.iter().enumerate() {
                let area = cell.area;
                assert!(area.x >= 0 && area.right() <= width && area.y >= 0 && area.bottom() <= height);
                assert!(area.width > 0 && area.height > 0);
                for other in &cells[at + 1..] {
                    if cell.shown != Shown::Panel && other.shown != Shown::Panel {
                        let b = other.area;
                        let apart = b.x >= area.right() || b.y >= area.bottom();
                        assert!(apart || b.right() <= area.x, "{cell:?} {other:?} at {dpi}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_change_keeps_the_place_and_the_open_group() {
        let mut session = session();
        session.unfold(3, true);
        session.show(vec![item(4), Entry::Line, item(2), presets(1)]);
        assert_eq!((session.open, session.aimed()), (Some(3), Some(3)));
        session.show(vec![item(4)]);
        assert_eq!((session.open, session.aimed()), (None, None));
    }

    #[test]
    fn nothing_is_chosen_without_an_aim() {
        let mut session = session();
        assert_eq!(session.act(), Act::Nothing);
        session.aim(Some(0));
        assert_eq!((session.aimed(), session.act()), (None, Act::Nothing));
        let mut empty = Session::new(vec![Entry::Line]);
        empty.step(true);
        assert_eq!(empty.aimed(), None);
    }
}
