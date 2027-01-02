//! The menu of the tray icon, in Rigsapp's look: what it holds, where each thing
//! goes and how one moves in it, without Win32. `drawn.rs` says how each thing looks, `paint.rs`
//! paints, `win32.rs` shows the window and waits for the choice.
//!
//! A group (the microphones, the voices, the profiles…) opens in the place of the rest, under
//! Rigsapp's own line: no second window to reach with the pointer. Choosing in it comes back to
//! the whole menu, which stays open: one sees it change ([`Menu::show`]).

mod drawn;
mod letters;
pub mod notice_picture;
mod paint;
#[cfg(windows)]
mod win32;
pub mod words;

use rigsapp_core::device_pictures::Picture;

use paint::Area;
pub use paint::Colour;
#[cfg(windows)]
pub use win32::{Menu, READ_AGAIN, changed, heard};

/// The colours of what is on, and of what each kind of device stands on: those of the window.
pub mod hue {
    use super::Colour;

    pub const GREEN: Colour = [0x62, 0xE0, 0x92];
    pub const RED: Colour = [0xFF, 0x83, 0x78];
    pub const CREAM: Colour = [0xF3, 0xEF, 0xEA];

    pub const MOUSE: Colour = [0x0D, 0x39, 0x4B];
    pub const KEYBOARD: Colour = [0x1C, 0x28, 0x4E];
    pub const HEADSET: Colour = [0x4A, 0x1C, 0x20];
    pub const CONTROLLER: Colour = [0x33, 0x23, 0x5A];
    pub const OTHER: Colour = [0x2E, 0x2C, 0x35];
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
    pub const WAVES: &str = include_str!("../icons/waves.svg");
    pub const SLIDERS: &str = include_str!("../icons/sliders-horizontal.svg");
    pub const MASK: &str = include_str!("../icons/mask-happy.svg");
    pub const PROFILE: &str = include_str!("../icons/user-square.svg");
    pub const GEAR: &str = include_str!("../icons/gear.svg");
    pub const POWER: &str = include_str!("../icons/power.svg");
    pub const FOLDER: &str = include_str!("../icons/folder.svg");
    pub const INTO: &str = include_str!("../icons/caret-right.svg");
    pub const BACK: &str = include_str!("../icons/caret-left.svg");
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
    /// Side by side with the devices before and after it.
    Device(Device),
    /// The line of the user's voice.
    Voice(Voice),
    /// Side by side with the tiles before and after it, one of them on at most.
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
    /// What it stands on.
    pub wall: Colour,
    /// What is left, out of 100: the length of its gauge. `None`: not known.
    pub level: Option<u8>,
    /// The same as written: "59 %", or a word.
    pub written: String,
    /// "En veille"; empty when there is nothing to say.
    pub state: String,
    pub charging: bool,
    pub asleep: bool,
}

/// What the line of the voice says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    Off,
    Clean,
    Raw,
    /// Flat.
    Muted,
}

/// What the microphone does, one of several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub id: usize,
    pub icon: &'static str,
    /// Its colour while it is on.
    pub hue: Colour,
    pub text: String,
    /// The whole of it, for screen readers.
    pub said: String,
    pub on: bool,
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
    /// Under it, smaller.
    pub detail: String,
    /// The colours it puts on the devices, from left to right.
    pub lights: Vec<Colour>,
    pub mark: Mark,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub icon: &'static str,
    pub title: String,
    /// Said beside the title: what is chosen in it.
    pub chosen: String,
    /// The colours of what is chosen, when it has some.
    pub lights: Vec<Colour>,
    /// Its items side by side, when they are many and short.
    pub columns: i32,
    /// Shares its line with the one after it.
    pub half: bool,
    /// Lines and items.
    pub entries: Vec<Entry>,
}

impl Group {
    /// A group whose line says which of its items is checked.
    pub fn choices(icon: &'static str, title: &str, entries: Vec<Entry>) -> Self {
        let mut group = Self {
            icon,
            title: title.to_owned(),
            chosen: String::new(),
            lights: Vec::new(),
            columns: 1,
            half: false,
            entries,
        };
        group.say();
        group
    }

    /// Takes the name and the colours of the item that is checked.
    fn say(&mut self) {
        let chosen = self.entries.iter().find_map(|entry| match entry {
            Entry::Item(item) if item.mark == Mark::Check(true) => Some((item.text.clone(), item.lights.clone())),
            _ => None,
        });
        if let Some(chosen) = chosen {
            (self.chosen, self.lights) = chosen;
        }
    }
}

/// Sizes at 100 %, in pixels.
const WIDTH: i32 = 332;
/// Between the window's edge and what it holds.
const EDGE: i32 = 7;
const HEAD: i32 = 40;
/// Up to two devices, and more than that.
const DEVICE: i32 = 155;
const LOW_DEVICE: i32 = 98;
const BETWEEN_DEVICES: i32 = 7;
const VOICE: i32 = 50;
const TILE: i32 = 40;
/// Around the tiles, in their band.
const TILE_EDGE: i32 = 3;
const ROW: i32 = 36;
const LINE: i32 = 13;
/// The lines of an open group: its name, then its items.
const BACK: i32 = 40;
const CHOICE: i32 = 40;
const CHOICE_BESIDE: i32 = 34;
const CHOICE_TALL: i32 = 50;

/// One thing of the menu as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown<'a> {
    Line,
    Head {
        id: usize,
        text: &'a str,
        detail: &'a str,
    },
    /// `low`: with little room.
    Device {
        device: &'a Device,
        low: bool,
    },
    Voice(Voice),
    /// Behind the tiles.
    Band,
    Tile(&'a Tile),
    /// The name of the open group: a click goes back.
    Back(&'a str),
    /// `inside`: in an open group.
    Item {
        item: &'a Item,
        inside: bool,
    },
    /// The group at this place among the entries.
    Group {
        place: usize,
        group: &'a Group,
    },
}

impl Shown<'_> {
    /// Whether the pointer and the arrows stop on it.
    fn stops(&self) -> bool {
        match self {
            Shown::Line | Shown::Band | Shown::Voice(_) => false,
            Shown::Item { item, .. } => item.enabled,
            _ => true,
        }
    }

    /// For screen readers.
    fn said(&self) -> String {
        match self {
            Shown::Line | Shown::Band | Shown::Voice(_) => String::new(),
            Shown::Head { text, .. } | Shown::Back(text) => (*text).to_owned(),
            Shown::Device { device, .. } => format!("{} {} {}", device.name, device.written, device.state),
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
    /// A group opened.
    Into,
    /// A group closed, on a choice in it or not.
    Back(Option<usize>),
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
        if let Some(group) = self.open_group() {
            if let Some(Entry::Head { id, text, detail }) = self.entries.first() {
                layout.line(&[Shown::Head { id: *id, text, detail }], 1, HEAD, 0);
            }
            layout.page(group);
        } else {
            self.whole(&mut layout);
        }
        let size = (scaled(WIDTH, dpi), scaled(layout.top + EDGE, dpi));
        (layout.cells, size)
    }

    fn open_group(&self) -> Option<&Group> {
        match self.entries.get(self.open?)? {
            Entry::Group(group) => Some(group),
            _ => None,
        }
    }

    /// Everything but what the groups hold.
    fn whole<'a>(&'a self, layout: &mut Layout<'a>) {
        let devices = self.entries.iter().filter(|entry| matches!(entry, Entry::Device(_)));
        let low = devices.count() != 2;
        let mut place = 0;
        while let Some(entry) = self.entries.get(place) {
            // How many share the line.
            let same = |kind: fn(&Entry) -> bool| self.entries[place..].iter().take_while(|entry| kind(entry)).count();
            let (count, height, gap) = match entry {
                Entry::Line => (1, LINE, 0),
                Entry::Head { .. } => (1, HEAD, 0),
                Entry::Device(_) => (
                    same(|entry| matches!(entry, Entry::Device(_))).min(2),
                    if low { LOW_DEVICE } else { DEVICE },
                    BETWEEN_DEVICES,
                ),
                Entry::Voice(_) => (1, VOICE, 0),
                Entry::Tile(_) => (same(|entry| matches!(entry, Entry::Tile(_))), TILE, 0),
                Entry::Group(group) if group.half => (2, ROW, 0),
                Entry::Item(_) | Entry::Group(_) => (1, ROW, 0),
            };
            let end = (place + count).min(self.entries.len());
            let shown: Vec<Shown> = (place..end).filter_map(|place| self.shown(place, low)).collect();
            let top = layout.top;
            match entry {
                Entry::Tile(_) => {
                    layout.place(Shown::Band, EDGE, top, WIDTH - EDGE, top + height);
                    layout.top += TILE_EDGE;
                    layout.within(&shown, shown.len(), EDGE + TILE_EDGE, height - 2 * TILE_EDGE, 0);
                    layout.top += TILE_EDGE + 5;
                }
                Entry::Device(_) => {
                    layout.line(&shown, shown.len(), height, gap);
                    if matches!(self.entries.get(end), Some(Entry::Device(_))) {
                        layout.top += gap;
                    }
                }
                _ => layout.line(&shown, shown.len(), height, gap),
            }
            place = end;
        }
    }

    fn shown(&self, place: usize, low: bool) -> Option<Shown<'_>> {
        Some(match self.entries.get(place)? {
            Entry::Line => Shown::Line,
            Entry::Head { id, text, detail } => Shown::Head { id: *id, text, detail },
            Entry::Device(device) => Shown::Device { device, low },
            Entry::Voice(voice) => Shown::Voice(*voice),
            Entry::Tile(tile) => Shown::Tile(tile),
            Entry::Item(item) => Shown::Item { item, inside: false },
            Entry::Group(group) => Shown::Group { place, group },
        })
    }

    /// The tile that is on, by its place among the tiles.
    fn tile_on(&self) -> Option<usize> {
        let mut tiles = self.entries.iter().filter_map(|entry| match entry {
            Entry::Tile(tile) => Some(tile.on),
            _ => None,
        });
        tiles.position(|on| on)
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

    /// The right and left arrows: what is beside, or else the group opens or closes.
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
        if beside.is_some() {
            self.aimed = beside;
        } else if right {
            if let Shown::Group { place, .. } = from.shown {
                self.unfold(place);
            }
        } else if self.open.is_some() {
            self.fold();
        }
    }

    /// A click, or Enter, on what is aimed at. What is chosen shows at once; whoever reads the
    /// choice then says how things really are ([`Menu::show`]).
    fn act(&mut self) -> Act {
        let (cells, _) = self.cells(96);
        let Some(shown) = self
            .aimed
            .and_then(|at| cells.get(at))
            .map(|cell| cell.shown)
            .filter(Shown::stops)
        else {
            return Act::Nothing;
        };
        match shown {
            Shown::Head { id, .. } => Act::Choose(id),
            Shown::Device { device, .. } => Act::Choose(device.id),
            Shown::Tile(tile) => {
                let id = tile.id;
                for entry in &mut self.entries {
                    if let Entry::Tile(tile) = entry {
                        tile.on = tile.id == id;
                    }
                }
                Act::Choose(id)
            }
            Shown::Item { item, inside } => {
                let (id, mark) = (item.id, item.mark);
                if inside && matches!(mark, Mark::Check(_)) {
                    self.check(id);
                    self.fold();
                    return Act::Back(Some(id));
                }
                Act::Choose(id)
            }
            Shown::Group { place, .. } => {
                self.unfold(place);
                Act::Into
            }
            Shown::Back(_) => {
                self.fold();
                Act::Back(None)
            }
            Shown::Line | Shown::Band | Shown::Voice(_) => Act::Nothing,
        }
    }

    /// The one chosen in the open group.
    fn check(&mut self, id: usize) {
        let Some(Entry::Group(group)) = self.open.and_then(|open| self.entries.get_mut(open)) else {
            return;
        };
        for entry in &mut group.entries {
            if let Entry::Item(item) = entry {
                if matches!(item.mark, Mark::Check(_)) {
                    item.mark = Mark::Check(item.id == id);
                }
            }
        }
        group.say();
    }

    /// Opens a group; what is aimed at is then what is chosen in it.
    fn unfold(&mut self, group: usize) {
        self.open = Some(group);
        let (cells, _) = self.cells(96);
        let chosen = |cell: &Cell| matches!(cell.shown, Shown::Item { item, .. } if item.mark == Mark::Check(true));
        let back = |cell: &Cell| matches!(cell.shown, Shown::Back(_));
        let aimed = cells.iter().position(chosen).or_else(|| cells.iter().position(back));
        self.aimed = aimed;
    }

    /// Back to the whole menu, on the line of the group that was open.
    fn fold(&mut self) {
        let Some(group) = self.open.take() else { return };
        let (cells, _) = self.cells(96);
        self.aimed = cells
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
    fn line(&mut self, shown: &[Shown<'a>], columns: usize, height: i32, gap: i32) {
        self.within(shown, columns, EDGE, height, gap);
    }

    /// The same, `edge` from the sides.
    fn within(&mut self, shown: &[Shown<'a>], columns: usize, edge: i32, height: i32, gap: i32) {
        let columns = i32::try_from(columns).unwrap_or(1).max(1);
        let width = WIDTH - 2 * edge + gap;
        for (at, shown) in (0..).zip(shown) {
            let left = edge + width * at / columns;
            let right = edge + width * (at + 1) / columns - gap;
            self.place(*shown, left, self.top, right, self.top + height);
        }
        self.top += height;
    }

    /// An open group: its name, then its items.
    fn page(&mut self, group: &'a Group) {
        self.line(&[Shown::Back(&group.title)], 1, BACK, 0);
        self.top += 2;
        for (at, items) in group.entries.split(|entry| *entry == Entry::Line).enumerate() {
            if at > 0 {
                self.line(&[Shown::Line], 1, LINE, 0);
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
                let tall = line.iter().any(|shown| match shown {
                    Shown::Item { item, .. } => !item.detail.is_empty() || !item.lights.is_empty(),
                    _ => false,
                });
                let height = if tall {
                    CHOICE_TALL
                } else if columns > 1 {
                    CHOICE_BESIDE
                } else {
                    CHOICE
                };
                self.line(line, columns, height, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: usize) -> Entry {
        Entry::Item(Item {
            id,
            text: format!("item {id}"),
            detail: String::new(),
            lights: Vec::new(),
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
            said: format!("tile {id}"),
            on: id == 1,
        })
    }

    fn device(id: usize) -> Entry {
        Entry::Device(Device {
            id,
            name: format!("device {id}"),
            picture: None,
            icon: icon::MOUSE,
            wall: hue::MOUSE,
            level: Some(50),
            written: "50 %".to_owned(),
            state: String::new(),
            charging: false,
            asleep: false,
        })
    }

    fn presets(columns: i32) -> Entry {
        let entries = vec![item(11), item(12), Entry::Line, item(13)];
        let mut group = Group::choices(icon::SLIDERS, "Presets", entries);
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
    fn a_group_takes_the_place_of_the_menu_until_something_is_chosen() {
        let mut session = session();
        assert!(session.aim(Some(3)));
        assert!(!session.aim(Some(3)));
        assert_eq!(session.act(), Act::Into);
        assert_eq!(said(&session), "item 12 ✓", "on the one chosen");
        let (cells, _) = session.cells(96);
        assert_eq!(cells.len(), 5);
        assert_eq!(cells[0].shown, Shown::Back("Presets"));
        session.step(false);
        assert_eq!(session.act(), Act::Back(Some(11)));
        assert_eq!(said(&session), "Presets item 11", "said before it is done");
        assert_eq!(session.cells(96).0.len(), 6);

        session.arrow(true);
        session.step(false);
        assert_eq!(said(&session), "Presets");
        assert_eq!(session.act(), Act::Back(None));
        session.arrow(true);
        session.arrow(false);
        assert_eq!(said(&session), "Presets item 11");
        assert_eq!(session.open, None);
    }

    #[test]
    fn the_arrows_move_among_what_shares_a_line() {
        let mut session = Session::new(vec![tile(1), tile(2), tile(3), presets(2)]);
        session.step(true);
        assert_eq!(said(&session), "tile 1 ✓");
        session.arrow(true);
        session.arrow(true);
        assert_eq!(said(&session), "tile 3");
        session.arrow(true);
        assert_eq!(said(&session), "tile 3", "nothing beyond");
        session.step(true);
        session.arrow(true);
        assert_eq!(said(&session), "item 12 ✓");
        session.arrow(false);
        assert_eq!(said(&session), "item 11");
        session.step(true);
        assert_eq!(said(&session), "item 13");
        session.arrow(false);
        assert_eq!(said(&session), "Presets item 12");
    }

    #[test]
    fn one_tile_is_on_at_most() {
        let mut session = Session::new(vec![tile(1), tile(2), tile(3)]);
        assert_eq!(session.tile_on(), Some(0));
        session.step(true);
        session.arrow(true);
        assert_eq!(session.act(), Act::Choose(2));
        assert_eq!(session.tile_on(), Some(1));
    }

    #[test]
    fn nothing_overlaps_at_any_scale() {
        let mut half = presets(2);
        if let Entry::Group(group) = &mut half {
            group.half = true;
        }
        let voice = Entry::Voice(Voice::Clean);
        let mut sessions = Vec::new();
        for devices in 0..5 {
            let mut entries: Vec<Entry> = (20..20 + devices).map(device).collect();
            entries.extend([voice.clone(), tile(1), tile(2), tile(3), Entry::Line]);
            entries.extend([half.clone(), item(3)]);
            let group = entries.len() - 2;
            sessions.push(Session::new(entries.clone()));
            let mut open = Session::new(entries);
            open.unfold(group);
            sessions.push(open);
        }
        for session in &sessions {
            for dpi in [96, 120, 144, 168, 192, 288] {
                let (cells, (width, height)) = session.cells(dpi);
                for (at, cell) in cells.iter().enumerate() {
                    let area = cell.area;
                    assert!(area.x >= 0 && area.right() <= width && area.y >= 0 && area.bottom() <= height);
                    assert!(area.width > 0 && area.height > 0);
                    for other in &cells[at + 1..] {
                        if cell.shown != Shown::Band && other.shown != Shown::Band {
                            let b = other.area;
                            let apart = b.x >= area.right() || b.y >= area.bottom();
                            assert!(apart || b.right() <= area.x, "{cell:?} {other:?} at {dpi}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_change_keeps_the_place_and_the_open_group() {
        let mut session = session();
        session.unfold(3);
        session.show(vec![item(4), Entry::Line, item(2), presets(1)]);
        assert_eq!((session.open, session.aimed()), (Some(3), Some(2)));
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
