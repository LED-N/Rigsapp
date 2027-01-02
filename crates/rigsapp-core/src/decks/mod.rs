//! What the user put on a deck of keys with pictures (Stream Deck and the like): profiles, pages,
//! keys and dials. No input or output but the user's file.
//!
//! A deck keeps nothing by itself: the service shows all this and does what is pressed.
//!
//! One file for all of them, `%APPDATA%\Rigsapp\decks.json`, by deck. A deck that is not in it is
//! left alone.

mod edit;
pub mod face;
pub mod icons;
pub mod pictures;

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::actions::Action;
use crate::light_show::Colour;
use crate::macros::check_name;
use crate::storage;
pub use edit::Edit;
pub use face::{Face, Live, Place, Size};

const FILE: &str = "decks.json";
const MAX_FILE: u64 = 8 * 1024 * 1024;

pub const MAX_PROFILES: usize = 24;
pub const MAX_PAGES: usize = 40;
pub const MAX_STEPS: usize = 16;
pub const MAX_TEXT: usize = 60;
/// A page goes in one message of the service's local channel, with room for the rest.
const MAX_PAGE_BYTES: usize = 44 * 1024;
const MAX_NAME: usize = 40;
const MAX_WAIT: u16 = 60_000;
const MAX_TIMER: u16 = 24 * 60;

/// What a deck has, for what depends on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    /// Keys with a picture, then plain buttons, numbered together.
    pub keys: u8,
    pub buttons: u8,
    pub columns: u8,
    pub dials: u8,
    /// It says when a key is let go: a long press can do something else.
    pub releases: bool,
}

impl Shape {
    pub const fn inputs(self) -> u8 {
        self.keys + self.buttons
    }
}

/// One thing a key does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Step {
    /// What a mouse button can have the PC do.
    Pc {
        action: Action,
    },
    /// A key (HID usage) with its modifiers. Alone on a key, it stays down as long as the key.
    Shortcut {
        usage: u8,
        #[serde(default)]
        modifiers: u8,
    },
    /// A media key (HID consumer usage).
    Media {
        usage: u16,
    },
    /// Plays a sound file; again, stops it.
    Sound {
        path: String,
    },
    /// Counts down on the key; pressed again, stops.
    Timer {
        minutes: u16,
    },
    OpenPage {
        page: u16,
    },
    NextPage,
    PreviousPage,
    /// From a folder, to the page it is on.
    Back,
    /// Another profile of the deck, by name.
    Profile {
        name: String,
    },
    /// The deck's own, in percent more or less.
    Brightness {
        by: i8,
    },
    /// Dark until something is pressed.
    Sleep,
    Wait {
        ms: u16,
    },
    /// The volume of one program alone, in percent more or less; 0: its sound off, or on again.
    /// `program`: as Windows names it (`spotify.exe`); empty: the one in front.
    AppVolume {
        program: String,
        by: i8,
    },
    /// A volume straight to this, in percent: of one program, named as above, or of the PC.
    VolumeTo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program: Option<String>,
        percent: u8,
    },
    /// Opens a program Windows names so, or comes back to it.
    OpenProgram {
        program: String,
    },
}

/// A program named alone, as Windows does.
fn is_a_name(program: &str) -> bool {
    program.chars().count() <= MAX_NAME * 4 && !program.contains(['\\', '/']) && !program.chars().any(char::is_control)
}

impl Step {
    fn check(&self) -> Result<(), String> {
        match self {
            // Whether the macro still exists is seen when it is played.
            Self::Pc { action } => action.check_alone(),
            Self::Shortcut { usage, .. } if *usage < 0x04 || *usage > 0xE7 => {
                Err(format!("0x{usage:02X} is not a key"))
            }
            Self::Media { usage: 0 } => Err("no media key chosen".to_owned()),
            Self::Sound { path }
                if path.trim().is_empty() || path.len() > 400 || path.chars().any(char::is_control) =>
            {
                Err("choose a sound file".to_owned())
            }
            Self::Timer { minutes } if *minutes == 0 || *minutes > MAX_TIMER => {
                Err(format!("a timer lasts 1 to {MAX_TIMER} minutes"))
            }
            Self::Wait { ms } if *ms == 0 || *ms > MAX_WAIT => Err(format!("a pause lasts 1 to {MAX_WAIT} ms")),
            Self::AppVolume { program, by } if !is_a_name(program) || !(-100..=100).contains(by) => {
                Err("choose a program, by its name alone".to_owned())
            }
            Self::OpenProgram { program } if program.trim().is_empty() || !is_a_name(program) => {
                Err("choose a program, by its name alone".to_owned())
            }
            Self::VolumeTo { program, percent }
                if *percent > 100 || program.as_deref().is_some_and(|program| !is_a_name(program)) =>
            {
                Err("a volume goes up to 100".to_owned())
            }
            Self::Brightness { by: 0 } => Err("brighter or darker?".to_owned()),
            _ => Ok(()),
        }
    }
}

/// What a second press does, on a key that goes back and forth.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Again {
    pub face: Face,
    pub press: Vec<Step>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    #[serde(default)]
    pub face: Face,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub press: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hold: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<Again>,
    /// What two presses in a row do. A single one then waits a moment before it does its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub double: Vec<Step>,
    /// A press does one of its steps, drawn at random, instead of all of them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub random: bool,
}

impl Key {
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        let again = self.again.iter().flat_map(|again| &again.press);
        self.press.iter().chain(&self.hold).chain(again).chain(&self.double)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dial {
    /// Shown beside it, where there is a screen.
    #[serde(default)]
    pub face: Face,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub right: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub press: Vec<Step>,
    /// A finger on its part of the screen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tap: Vec<Step>,
    /// Turned while it is held down.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_left: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_right: Vec<Step>,
}

impl Dial {
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        [
            &self.left,
            &self.right,
            &self.press,
            &self.tap,
            &self.held_left,
            &self.held_right,
        ]
        .into_iter()
        .flatten()
    }
}

/// What the separate screen of a deck shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "show", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Info {
    #[default]
    Clock,
    /// The page's name.
    Page,
    Text {
        text: String,
    },
    Nothing,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub id: u16,
    /// Empty: known by its place.
    #[serde(default)]
    pub name: String,
    /// The page whose folder this is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u16>,
    #[serde(default)]
    pub keys: BTreeMap<u8, Key>,
    #[serde(default)]
    pub dials: BTreeMap<u8, Dial>,
}

impl Page {
    fn check(&self) -> Result<(), String> {
        if self.name.chars().count() > MAX_NAME || self.name.chars().any(char::is_control) {
            return Err(format!("a name has {MAX_NAME} characters at most"));
        }
        for key in self.keys.values() {
            key.face.check()?;
            if let Some(again) = &key.again {
                again.face.check()?;
            }
            let again = key.again.as_ref().map_or(0, |again| again.press.len());
            if [key.press.len(), key.hold.len(), again, key.double.len()]
                .iter()
                .any(|&steps| steps > MAX_STEPS)
            {
                return Err(format!("a key does {MAX_STEPS} things at most"));
            }
            key.steps().try_for_each(Step::check)?;
        }
        for dial in self.dials.values() {
            dial.face.check()?;
            let parts = [&dial.left, &dial.right, &dial.press, &dial.tap];
            let held = [&dial.held_left, &dial.held_right];
            if parts.into_iter().chain(held).any(|steps| steps.len() > MAX_STEPS) {
                return Err(format!("a dial does {MAX_STEPS} things at most"));
            }
            dial.steps().try_for_each(Step::check)?;
        }
        if self.parent.is_some() && !self.keys.values().flat_map(Key::steps).any(|step| *step == Step::Back) {
            return Err("a folder needs a key to leave it".to_owned());
        }
        if serde_json::to_vec(self).map_or(usize::MAX, |bytes| bytes.len()) > MAX_PAGE_BYTES {
            return Err("this page holds too much: put some of it on another one".to_owned());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Empty for the first one, the everyday profile.
    #[serde(default)]
    pub name: String,
    /// Shown while one of these programs is in front (`game.exe`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<String>,
    pub pages: Vec<Page>,
}

impl Profile {
    pub fn page(&self, id: u16) -> Option<&Page> {
        self.pages.iter().find(|page| page.id == id)
    }

    /// The page `by` places further, among those of the same folder; around from the last to the
    /// first.
    pub fn beside(&self, id: u16, by: isize) -> Option<u16> {
        let parent = self.page(id)?.parent;
        let sisters: Vec<u16> = self.sisters(parent).map(|page| page.id).collect();
        let at = sisters.iter().position(|&sister| sister == id)?;
        let next = (at as isize + by).rem_euclid(sisters.len() as isize);
        sisters.get(next as usize).copied()
    }

    /// The pages of a folder (`None`: those in no folder), in order.
    pub fn sisters(&self, parent: Option<u16>) -> impl Iterator<Item = &Page> {
        self.pages.iter().filter(move |page| page.parent == parent)
    }

    fn check(&self) -> Result<(), String> {
        if self.pages.len() > MAX_PAGES {
            return Err(format!("a profile has {MAX_PAGES} pages at most, folders included"));
        }
        if self.sisters(None).next().is_none() {
            return Err("a profile has at least one page".to_owned());
        }
        for (index, page) in self.pages.iter().enumerate() {
            page.check()?;
            if self.pages[..index].iter().any(|other| other.id == page.id) {
                return Err("two pages have the same number".to_owned());
            }
            // Up from page to page, without going round.
            let mut above = page.parent;
            for _ in 0..=self.pages.len() {
                let Some(parent) = above else { break };
                above = self.page(parent).ok_or("a folder that is on no page")?.parent;
            }
            if above.is_some() {
                return Err("a folder that holds itself".to_owned());
            }
        }
        if self.programs.len() > 16 {
            return Err("a profile has 16 programs at most".to_owned());
        }
        self.programs.iter().try_for_each(|program| {
            (!program.is_empty() && program.len() <= 100 && !program.contains(['\\', '/']))
                .then_some(())
                .ok_or_else(|| format!("\"{program}\" is not the name of a program"))
        })
    }
}

/// What the deck shows when nobody has used the PC for a while.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rest {
    #[default]
    Dark,
    /// The time, over the whole deck.
    Clock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// In percent.
    pub brightness: u8,
    /// After how many minutes it rests; `None`: never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_after: Option<u16>,
    #[serde(default)]
    pub rest: Rest,
    /// The lights around it, on those that have some; `None`: left as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<Colour>,
    #[serde(default)]
    pub info: Info,
    /// The first is the everyday one.
    pub profiles: Vec<Profile>,
}

impl Layout {
    /// One page with nothing on it.
    pub fn empty() -> Self {
        Self {
            brightness: 70,
            rest_after: Some(15),
            rest: Rest::Dark,
            glow: None,
            info: Info::Clock,
            profiles: vec![Profile {
                pages: vec![Page::default()],
                ..Profile::default()
            }],
        }
    }

    /// A few keys that suit anyone, to start from.
    pub fn ready(shape: Shape) -> Self {
        let media = |icon: &str, usage| Key {
            face: Face::icon(icon),
            press: vec![Step::Media { usage }],
            ..Key::default()
        };
        let keys = [
            media("play", 0xCD),
            media("previous", 0xB6),
            media("next", 0xB5),
            media("quieter", 0xEA),
            media("louder", 0xE9),
            media("muted", 0xE2),
            Key {
                face: Face {
                    ground: face::GREEN,
                    ..Face::icon("microphone")
                },
                press: vec![Step::Pc {
                    action: Action::ToggleMicrophone,
                }],
                ..Key::default()
            },
            Key {
                face: Face {
                    live: Some(Live::Clock),
                    place: Place::Middle,
                    size: Size::Large,
                    ..Face::default()
                },
                ..Key::default()
            },
        ];
        let mut layout = Self::empty();
        let page = &mut layout.profiles[0].pages[0];
        page.keys = (0..shape.inputs()).zip(keys).collect();
        if shape.dials > 0 {
            let volume = Dial {
                face: Face::icon("louder"),
                left: vec![Step::Media { usage: 0xEA }],
                right: vec![Step::Media { usage: 0xE9 }],
                press: vec![Step::Media { usage: 0xE2 }],
                ..Dial::default()
            };
            page.dials.insert(0, volume);
        }
        layout
    }

    pub fn check(&self) -> Result<(), String> {
        if !(1..=100).contains(&self.brightness) {
            return Err("the brightness goes from 1 to 100 %".to_owned());
        }
        if self.rest_after.is_some_and(|minutes| !(1..=240).contains(&minutes)) {
            return Err("it rests after 1 to 240 minutes".to_owned());
        }
        if let Info::Text { text } = &self.info
            && text.chars().count() > MAX_TEXT
        {
            return Err(format!("a text has {MAX_TEXT} characters at most"));
        }
        if self.profiles.is_empty() || self.profiles.len() > MAX_PROFILES {
            return Err(format!("a deck has 1 to {MAX_PROFILES} profiles"));
        }
        for (index, profile) in self.profiles.iter().enumerate() {
            profile.check()?;
            if index > 0 {
                check_name(&profile.name)?;
            }
            let before = &self.profiles[..index];
            if before.iter().any(|other| other.name == profile.name) {
                return Err(format!("two profiles are called \"{}\"", profile.name));
            }
            let taken = |program: &String| before.iter().any(|other| other.has_program(program));
            if let Some(program) = profile.programs.iter().find(|program| taken(program)) {
                return Err(format!("{program} already has a profile"));
            }
        }
        Ok(())
    }

    /// The profile of the program in front; `None`: it has none.
    pub fn profile_of(&self, program: &str) -> Option<usize> {
        self.profiles.iter().position(|profile| profile.has_program(program))
    }

    /// The names of the pictures it uses.
    pub fn pictures(&self) -> impl Iterator<Item = &str> {
        let pages = self.profiles.iter().flat_map(|profile| &profile.pages);
        pages.flat_map(|page| {
            let keys = page.keys.values();
            let faces = keys.flat_map(|key| [Some(&key.face), key.again.as_ref().map(|again| &again.face)]);
            let dials = page.dials.values().map(|dial| Some(&dial.face));
            faces.chain(dials).flatten().filter_map(|face| face.picture.as_deref())
        })
    }
}

impl Profile {
    fn has_program(&self, program: &str) -> bool {
        self.programs.iter().any(|known| known.eq_ignore_ascii_case(program))
    }
}

/// Every deck the user set, by name (its model, and its serial number when it has one).
pub type Layouts = BTreeMap<String, Layout>;

pub fn path() -> io::Result<PathBuf> {
    Ok(storage::folder()?.join(FILE))
}

/// Empty when there is no file yet.
pub fn load(path: &std::path::Path) -> io::Result<Layouts> {
    let layouts = match storage::load::<Layouts>(path, MAX_FILE) {
        Ok(layouts) => layouts,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Layouts::new()),
        Err(error) => return Err(error),
    };
    layouts.values().try_for_each(Layout::check).map_err(io::Error::other)?;
    Ok(layouts)
}

#[cfg(test)]
mod tests;
