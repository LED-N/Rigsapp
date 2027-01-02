//! The page of the decks of keys (Stream Deck and the like, `ui/decks.slint`), driven by the
//! service (`rigsapp-service/src/decks.rs`).
//!
//! A change shows at once, then goes to the service. Until it answered the last one sent, what it
//! says is older than what the user sees ([`DecksView::ahead`]).
//! The methods are the controller's (see `keyboard_page.rs`).

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rigsapp_core::actions::Action;
use rigsapp_core::decks::face::{self, Raster, Writer};
use rigsapp_core::decks::pictures::{self, Film};
use rigsapp_core::decks::{Dial, Edit, Face, Info, Key, Live, Place, Rest, Size, Step, icons};
use rigsapp_core::light_show::Colour;
use rigsapp_core::{language, local_time, screen};
use rigsapp_ipc::{DeckDetails, DeckInfo, ReplyBody, RequestBody};
use slint::{Color, ComponentHandle, Image, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::hardware_page::update_list;
use crate::keys::{Capture, Captured, KeyNames};
use crate::{
    AppWindow, Controller, DeckCard, DeckFace, DeckIcon, DeckInput, DeckPageRow, DeckProfileRow, DeckStepRow, Decks,
    LibraryEditor, gif, log,
};

pub const PAGE: i32 = 12;

/// The side of a key's picture in the window, before its proportions.
const SIDE: u16 = 96;
/// The parts of a key: what a press, a long press and a second press do. Those of a dial: turned
/// left, turned right, pressed, touched on its screen, and turned while it is held.
const HOLD: i32 = 1;
const AGAIN: i32 = 2;
const DOUBLE: i32 = 3;
/// The largest file read as a moving picture.
const MAX_FILE: u64 = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input {
    Key(u8),
    Dial(u8),
}

/// What a picture was drawn from.
#[derive(PartialEq)]
struct Drawn {
    face: Face,
    words: bool,
    size: (u16, u16),
}

/// What the page knows of the decks.
#[derive(Default)]
pub struct DecksView {
    decks: Vec<DeckInfo>,
    deck: String,
    details: Option<DeckDetails>,
    /// The last change sent, not answered yet.
    ahead: Option<RequestBody>,
    /// The profile and the page shown; `None`: what the deck shows.
    profile: Option<usize>,
    page: Option<u16>,
    input: Option<Input>,
    part: i32,
    /// The step being filled in; empty: none.
    form: String,
    /// The step being filled in replaces the one there.
    instead: bool,
    error: String,
    pictures: HashMap<String, Option<Raster>>,
    drawn: Vec<(Drawn, Image)>,
    /// The field with the key's text is only written when another key is chosen.
    texts_of: Option<(String, usize, u16, Input, i32)>,
    icons_shown: bool,
}

fn colour(Colour([red, green, blue]): Colour) -> Color {
    Color::from_rgb_u8(red, green, blue)
}

fn colour_from(colour: Color) -> Colour {
    Colour([colour.red(), colour.green(), colour.blue()])
}

/// "#ff8800", "FF8800".
fn typed_colour(text: &str) -> Option<Colour> {
    let text = text.trim().trim_start_matches('#');
    let value = u32::from_str_radix(text, 16)
        .ok()
        .filter(|_| text.len() == 6 && !text.starts_with('+'))?;
    let [_, red, green, blue] = value.to_be_bytes();
    Some(Colour([red, green, blue]))
}

fn number(value: impl TryInto<i32>) -> i32 {
    value.try_into().unwrap_or(i32::MAX)
}

fn at(index: i32) -> usize {
    usize::try_from(index).unwrap_or(usize::MAX)
}

/// The text is the window's own: only the room it takes is left.
struct NoLetters;

impl Writer for NoLetters {
    fn write(&mut self, _: &str, height: usize, _: usize, _: usize) -> face::Shape {
        face::Shape {
            width: 1,
            height: height * 5 / 4,
            covered: Vec::new(),
        }
    }
}

fn image_of(raster: &Raster) -> Image {
    let (width, height) = (raster.width as u32, raster.height as u32);
    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
        &raster.rgb,
        width,
        height,
    ))
}

/// What is written on the deck.
fn family_of(name: &str) -> String {
    if name.contains("Stream Deck") {
        return "STREAM DECK".to_owned();
    }
    crate::view::gear::model_name(name).to_uppercase()
}

/// What the user knows a file or a site by.
fn short_target(target: &str) -> String {
    if let Some((_, rest)) = target.split_once("://") {
        let host = rest.split('/').next().unwrap_or(rest);
        return host.strip_prefix("www.").unwrap_or(host).to_owned();
    }
    let name = target.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next();
    let name = name.unwrap_or(target);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_owned()
}

const MEDIA: [(&str, u16); 6] = [
    ("play", 0xCD),
    ("next", 0xB5),
    ("previous", 0xB6),
    ("louder", 0xE9),
    ("quieter", 0xEA),
    ("mute", 0xE2),
];

/// The step chosen in one click; `None`: something more is to be said.
fn plain_step(kind: &str) -> Option<Step> {
    if let Some((_, usage)) = MEDIA.iter().find(|(name, _)| *name == kind) {
        return Some(Step::Media { usage: *usage });
    }
    Some(match kind {
        "microphone" => Step::Pc {
            action: Action::ToggleMicrophone,
        },
        "stop-sounds" => Step::Pc {
            action: Action::StopSounds,
        },
        "next-page" => Step::NextPage,
        "previous-page" => Step::PreviousPage,
        "back" => Step::Back,
        "brighter" => Step::Brightness { by: 10 },
        "darker" => Step::Brightness { by: -10 },
        "sleep" => Step::Sleep,
        _ => return None,
    })
}

/// The picture a key takes with its first step, when it has nothing on it yet.
fn face_for(kind: &str, step: &Step) -> Face {
    let icon = match kind {
        "open" => "window",
        "app-profile" | "profile" => "profile",
        "macro" => "bolt",
        "voice" => "microphone",
        "shortcut" => "keyboard",
        "mute" => "muted",
        "sound" | "board-sound" => "music",
        "stop-sounds" => "stop",
        "page" => "file",
        "next-page" => "right",
        "previous-page" => "left",
        "wait" => "timer",
        "app-volume" => match step {
            Step::AppVolume { by: 0, .. } => "muted",
            Step::AppVolume { by: ..0, .. } => "quieter",
            _ => "louder",
        },
        other => other,
    };
    let text = match step {
        Step::Pc {
            action: Action::Open { target, .. },
        } => short_target(target),
        Step::Pc {
            action: Action::PlayMacro { name } | Action::ApplyProfile { name },
        }
        | Step::Profile { name } => name.clone(),
        Step::Sound { path } => short_target(path),
        Step::AppVolume { program, .. } | Step::OpenProgram { program } => short_target(program),
        Step::VolumeTo { program, .. } => program.as_deref().map(short_target).unwrap_or_default(),
        _ => String::new(),
    };
    let icon = match step {
        Step::Pc {
            action: Action::Open { target, .. },
        } if target.contains("://") => "globe",
        _ => icon,
    };
    let ground = match (kind, icon) {
        (_, "globe") => face::TEAL,
        ("open", _) => face::BLUE,
        ("microphone", _) => face::GREEN,
        ("stop-sounds", _) => face::RED,
        ("sound" | "board-sound" | "voice", _) => face::OCHRE,
        ("app-profile" | "profile", _) => face::VIOLET,
        _ => Face::default().ground,
    };
    Face {
        text: text.chars().take(24).collect(),
        icon: icons::exists(icon).then(|| icon.to_owned()),
        ground,
        ..Face::default()
    }
}

/// The user changed nothing of it: another action may dress the key again.
fn as_dressed(face: &Face, step: &Step) -> bool {
    let row = step_row(step, &DeckDetails::default(), &KeyNames::english());
    let kind = match row.kind.as_str() {
        kind if kind.starts_with("app-") && kind != "app-profile" => "app-volume",
        kind => kind,
    };
    let ready = face_for(kind, step);
    // The name and the picture of a sound are in the sounds.
    let sound = kind == "board-sound" && face.ground == ready.ground && face.picture.is_none();
    *face == Face::default() || *face == ready || sound
}

/// What turning a dial does, each way.
const TURNS: [&str; 6] = ["volume", "track", "page", "scroll", "zoom", "brightness"];
const CONTROL: u8 = 1;

fn turn(kind: &str) -> Option<[Step; 2]> {
    let media = |usage| Step::Media { usage };
    let keys = |usage, modifiers| Step::Shortcut { usage, modifiers };
    Some(match kind {
        "volume" => [media(0xEA), media(0xE9)],
        "track" => [media(0xB6), media(0xB5)],
        "page" => [Step::PreviousPage, Step::NextPage],
        // The arrows, then − and + of the number pad: the same on every keyboard.
        "scroll" => [keys(0x52, 0), keys(0x51, 0)],
        "zoom" => [keys(0x56, CONTROL), keys(0x57, CONTROL)],
        "brightness" => [Step::Brightness { by: -10 }, Step::Brightness { by: 10 }],
        _ => return None,
    })
}

fn turn_of_app(program: &str) -> [Step; 2] {
    [-5, 5].map(|by| Step::AppVolume {
        program: program.to_owned(),
        by,
    })
}

/// One of `TURNS`, "app", "other", or empty: nothing.
fn turned(left: &[Step], right: &[Step]) -> &'static str {
    match (left, right) {
        ([], []) => "",
        ([Step::AppVolume { program, by: ..0 }], [Step::AppVolume { program: same, by: 1.. }]) if program == same => {
            "app"
        }
        ([left], [right]) => {
            let same = |kind: &&&str| turn(kind).is_some_and(|steps| steps == [left.clone(), right.clone()]);
            TURNS.iter().find(same).copied().unwrap_or("other")
        }
        _ => "other",
    }
}

/// How many times more a dial does while it is held.
const FASTER: usize = 3;

fn faster(steps: &[Step]) -> Vec<Step> {
    (0..FASTER).flat_map(|_| steps.to_vec()).collect()
}

/// 0 mutes what the dial sets, 1 plays or pauses, 2 does nothing, 3 something else.
fn pressed(steps: &[Step]) -> i32 {
    match steps {
        [] => 2,
        [Step::Media { usage: 0xE2 } | Step::AppVolume { by: 0, .. }] => 0,
        [Step::Media { usage: 0xCD }] => 1,
        [Step::VolumeTo { percent: HALF, .. }] => 4,
        [Step::OpenProgram { .. }] => 5,
        _ => 3,
    }
}

/// "Back to half", in percent.
const HALF: u8 = 50;

/// The program a dial turns up and down, if it is one program's volume.
fn program_of(dial: &Dial) -> Option<String> {
    match dial.right.as_slice() {
        [Step::AppVolume { program, .. }] => Some(program.clone()),
        _ => None,
    }
}

fn mute_of(dial: &Dial) -> Step {
    match dial.right.as_slice() {
        [Step::AppVolume { program, .. }] => Step::AppVolume {
            program: program.clone(),
            by: 0,
        },
        _ => Step::Media { usage: 0xE2 },
    }
}

/// Gives a dial what turning it does; what goes with it follows.
fn set_turn(dial: &mut Dial, [left, right]: [Step; 2]) {
    let quick = !dial.right.is_empty() && dial.held_right == faster(&dial.right);
    let bare = dial.face == Face::default() || dial.right.first().is_some_and(|step| as_dressed(&dial.face, step));
    (dial.left, dial.right) = (vec![left], vec![right]);
    if quick {
        (dial.held_left, dial.held_right) = (faster(&dial.left), faster(&dial.right));
    }
    let (mute, program) = (mute_of(dial), program_of(dial));
    for steps in [&mut dial.press, &mut dial.tap] {
        match (pressed(steps), &program) {
            (0, _) => *steps = vec![mute.clone()],
            (4, program) => {
                *steps = vec![Step::VolumeTo {
                    program: program.clone(),
                    percent: HALF,
                }];
            }
            (5, Some(program)) => {
                *steps = vec![Step::OpenProgram {
                    program: program.clone(),
                }];
            }
            (5, None) => steps.clear(),
            _ => {}
        }
    }
    if bare {
        let kind = step_row(&dial.right[0], &DeckDetails::default(), &KeyNames::english()).kind;
        let kind = if kind == "app-louder" {
            "app-volume"
        } else {
            kind.as_str()
        };
        dial.face = face_for(kind, &dial.right[0]);
    }
}

/// The program a file chosen or a name typed stands for, as Windows names it.
fn volume_program(typed: &str) -> String {
    let name = typed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if name.is_empty() || name.contains('.') {
        name
    } else {
        name + ".exe"
    }
}

/// What the page writes of a step: its kind, then what it is about.
fn step_row(step: &Step, details: &DeckDetails, names: &KeyNames) -> DeckStepRow {
    let (kind, detail, count) = match step {
        Step::Pc { action } => match action {
            Action::Open { target, .. } => ("open", short_target(target), 0),
            Action::Text { text } => ("text", text.replace('\n', " "), 0),
            Action::PlayMacro { name } => ("macro", name.clone(), 0),
            Action::ToggleMicrophone => ("microphone", String::new(), 0),
            Action::ChangeVoice { voice } => ("voice", voice.clone(), 0),
            Action::ApplyProfile { name } => ("app-profile", name.clone(), 0),
            // Its ID: the page has its name.
            Action::PlaySound { sound } => ("board-sound", sound.clone(), 0),
            Action::StopSounds => ("stop-sounds", String::new(), 0),
        },
        Step::Shortcut { usage, modifiers } => ("shortcut", names.text(*usage, *modifiers), 0),
        Step::Media { usage } => {
            let known = MEDIA.iter().find(|(_, known)| known == usage);
            (known.map_or("media", |(name, _)| *name), String::new(), 0)
        }
        Step::Sound { path } => ("sound", short_target(path), 0),
        Step::Timer { minutes } => ("timer", String::new(), number(*minutes)),
        Step::OpenPage { page } => {
            let pages = details.profiles.get(details.profile).map(|profile| &profile.pages);
            let known = pages.and_then(|pages| {
                let one = pages.iter().find(|known| known.id == *page)?;
                Some((one.name.clone(), number_of(pages, *page)))
            });
            let (name, place) = known.unwrap_or_default();
            ("page", name, place)
        }
        Step::NextPage => ("next-page", String::new(), 0),
        Step::PreviousPage => ("previous-page", String::new(), 0),
        Step::Back => ("back", String::new(), 0),
        Step::Profile { name } => ("profile", name.clone(), 0),
        Step::Brightness { by } => (if *by > 0 { "brighter" } else { "darker" }, String::new(), 0),
        Step::Sleep => ("sleep", String::new(), 0),
        Step::AppVolume { program, by } => {
            let kind = match by {
                0 => "app-mute",
                ..0 => "app-quieter",
                _ => "app-louder",
            };
            (kind, short_target(program), by.unsigned_abs().into())
        }
        Step::VolumeTo { program, percent } => {
            let program = program.as_deref().map(short_target).unwrap_or_default();
            ("volume-to", program, (*percent).into())
        }
        Step::OpenProgram { program } => ("open", short_target(program), 0),
        Step::Wait { ms } => ("wait", String::new(), number(*ms)),
    };
    DeckStepRow {
        kind: kind.into(),
        detail: detail.as_str().into(),
        count,
    }
}

/// The place of a page among those beside it, from 1.
/// Another once the picture or the words of a key are chosen anew; the same while the time it shows
/// passes.
fn sign_of(face: &Face) -> SharedString {
    let mut hasher = DefaultHasher::new();
    format!("{face:?}").hash(&mut hasher);
    hasher.finish().to_string().into()
}

fn number_of(pages: &[rigsapp_ipc::DeckPage], id: u16) -> i32 {
    let parent = pages.iter().find(|page| page.id == id).and_then(|page| page.parent);
    let mut beside = pages.iter().filter(|page| page.parent == parent);
    beside
        .position(|page| page.id == id)
        .map_or(0, |place| number(place + 1))
}

fn steps_of(details: &DeckDetails, input: Input, part: i32) -> &[Step] {
    let page = &details.page;
    let steps = match input {
        Input::Key(key) => page.keys.get(&key).and_then(|key| match part {
            HOLD => Some(&key.hold),
            AGAIN => key.again.as_ref().map(|again| &again.press),
            DOUBLE => Some(&key.double),
            _ => Some(&key.press),
        }),
        Input::Dial(dial) => page.dials.get(&dial).map(|dial| match part {
            0 => &dial.left,
            1 => &dial.right,
            2 => &dial.press,
            3 => &dial.tap,
            4 => &dial.held_left,
            _ => &dial.held_right,
        }),
    };
    steps.map_or(&[], Vec::as_slice)
}

fn steps_mut(key: &mut Key, part: i32) -> &mut Vec<Step> {
    match part {
        HOLD => &mut key.hold,
        AGAIN => &mut key.again.get_or_insert_default().press,
        DOUBLE => &mut key.double,
        _ => &mut key.press,
    }
}

fn dial_steps_mut(dial: &mut Dial, part: i32) -> &mut Vec<Step> {
    match part {
        0 => &mut dial.left,
        1 => &mut dial.right,
        2 => &mut dial.press,
        3 => &mut dial.tap,
        4 => &mut dial.held_left,
        _ => &mut dial.held_right,
    }
}

impl DecksView {
    fn info(&self) -> Option<&DeckInfo> {
        self.decks.iter().find(|deck| deck.deck == self.deck)
    }

    /// The decks plugged in changed.
    fn set_decks(&mut self, decks: &[DeckInfo]) {
        self.decks = decks.to_vec();
        if self.info().is_none() {
            // Unplugged while its page is open: another one shows, or it stays as it was.
            if let Some(first) = self.decks.first() {
                self.choose_deck(first.deck.clone());
            }
        }
    }

    fn choose_deck(&mut self, deck: String) {
        self.deck = deck;
        self.details = None;
        self.ahead = None;
        (self.profile, self.page, self.input, self.part) = (None, None, None, 0);
        self.form.clear();
        self.error.clear();
    }

    fn read(&self) -> Option<RequestBody> {
        (!self.deck.is_empty()).then(|| RequestBody::Deck {
            deck: self.deck.clone(),
            profile: self.profile,
            page: self.page,
        })
    }

    fn edit(&mut self, edit: Edit) -> Option<RequestBody> {
        let request = RequestBody::EditDeck {
            deck: self.deck.clone(),
            profile: self.profile,
            page: self.page,
            edit: Box::new(edit),
        };
        self.error.clear();
        self.ahead = Some(request.clone());
        Some(request)
    }

    /// The service answered `request`.
    fn receive(&mut self, request: &RequestBody, reply: ReplyBody) {
        if self.ahead.as_ref().is_some_and(|ahead| ahead != request) {
            if let ReplyBody::Error { message } = reply {
                self.error = message;
            }
            return;
        }
        self.ahead = None;
        match reply {
            ReplyBody::Deck(details) if details.deck == self.deck => {
                // Its page, or its profile, is gone: what is shown is another one.
                let there = self.profile.is_none_or(|profile| profile == details.profile)
                    && self.page.is_none_or(|page| page == details.page.id);
                if !there {
                    (self.input, self.part) = (None, 0);
                }
                (self.profile, self.page) = (Some(details.profile), Some(details.page.id));
                self.details = Some(*details);
            }
            ReplyBody::Error { message } => self.error = message,
            _ => {}
        }
    }

    /// Changes the key chosen, at once in the window.
    fn change_key(&mut self, change: impl FnOnce(&mut Key)) -> Option<RequestBody> {
        let Some(Input::Key(index)) = self.input else {
            return None;
        };
        let page = &mut self.details.as_mut()?.page;
        let before = page.keys.get(&index).cloned().unwrap_or_default();
        let mut key = before.clone();
        change(&mut key);
        if key == before {
            return None;
        }
        let set = (key != Key::default()).then(|| Box::new(key));
        match &set {
            Some(key) => page.keys.insert(index, (**key).clone()),
            None => page.keys.remove(&index),
        };
        let (profile, page) = (self.profile?, self.page?);
        self.edit(Edit::Key {
            profile,
            page,
            key: index,
            set,
        })
    }

    fn change_dial(&mut self, change: impl FnOnce(&mut Dial)) -> Option<RequestBody> {
        let Some(Input::Dial(index)) = self.input else {
            return None;
        };
        let page = &mut self.details.as_mut()?.page;
        let before = page.dials.get(&index).cloned().unwrap_or_default();
        let mut dial = before.clone();
        change(&mut dial);
        if dial == before {
            return None;
        }
        let set = (dial != Dial::default()).then(|| Box::new(dial));
        match &set {
            Some(dial) => page.dials.insert(index, (**dial).clone()),
            None => page.dials.remove(&index),
        };
        let (profile, page) = (self.profile?, self.page?);
        self.edit(Edit::Dial {
            profile,
            page,
            dial: index,
            set,
        })
    }

    fn change_steps(&mut self, change: impl FnOnce(&mut Vec<Step>)) -> Option<RequestBody> {
        let part = self.part;
        match self.input? {
            Input::Key(_) => self.change_key(|key| change(steps_mut(key, part))),
            Input::Dial(_) => self.change_dial(|dial| change(dial_steps_mut(dial, part))),
        }
    }

    /// Of the key, of its second press, or beside the dial.
    fn change_face(&mut self, change: impl FnOnce(&mut Face)) -> Option<RequestBody> {
        let again = self.part == AGAIN;
        match self.input? {
            Input::Key(_) if again => self.change_key(|key| change(&mut key.again.get_or_insert_default().face)),
            Input::Key(_) => self.change_key(|key| change(&mut key.face)),
            Input::Dial(_) => self.change_dial(|dial| change(&mut dial.face)),
        }
    }

    /// `kind`: what was asked for, which says what to draw on a key with nothing on it.
    fn add_step(&mut self, kind: &str, step: Step) -> Option<RequestBody> {
        let ready = face_for(kind, &step);
        self.add_step_with(step, ready)
    }

    /// `ready`: the picture of a key that has none yet.
    fn add_step_with(&mut self, step: Step, ready: Face) -> Option<RequestBody> {
        self.form.clear();
        let part = self.part;
        let instead = std::mem::take(&mut self.instead);
        // What it did, and nothing else.
        let gone = |steps: &mut Vec<Step>| {
            if instead { steps.drain(..).next() } else { None }
        };
        match self.input? {
            Input::Key(_) => self.change_key(|key| {
                let gone = gone(steps_mut(key, part));
                steps_mut(key, part).push(step);
                let face = if part == AGAIN {
                    &mut key.again.get_or_insert_default().face
                } else {
                    &mut key.face
                };
                if part != HOLD
                    && part != DOUBLE
                    && (*face == Face::default() || gone.is_some_and(|gone| as_dressed(face, &gone)))
                {
                    *face = ready;
                }
            }),
            Input::Dial(_) => self.change_dial(|dial| {
                let gone = gone(dial_steps_mut(dial, part));
                dial_steps_mut(dial, part).push(step);
                if dial.face == Face::default() || gone.is_some_and(|gone| as_dressed(&dial.face, &gone)) {
                    dial.face = ready;
                }
            }),
        }
    }

    /// It does nothing any more, and loses the picture that said what it did.
    fn clear_steps(&mut self) -> Option<RequestBody> {
        self.form.clear();
        let part = self.part;
        match self.input? {
            Input::Key(_) => self.change_key(|key| {
                let gone = std::mem::take(steps_mut(key, part));
                let bare = gone.first().is_some_and(|step| as_dressed(&key.face, step));
                if part == 0 && bare {
                    key.face = Face::default();
                }
            }),
            Input::Dial(_) => self.change_dial(|dial| dial_steps_mut(dial, part).clear()),
        }
    }

    fn select(&mut self, input: Option<Input>) {
        if input != self.input {
            // A dial is mostly turned to the right: up.
            self.part = i32::from(matches!(input, Some(Input::Dial(_))));
            self.input = input;
        }
        self.instead = false;
        self.form.clear();
    }

    /// The first keys of each page, in small, as they are on the deck.
    fn page_marks(&mut self, rows: &mut [DeckPageRow]) {
        let (Some(info), Some(details)) = (self.info(), &self.details) else {
            return;
        };
        let (keys, all) = (info.shape.keys, info.shape.columns.max(1));
        let Some(pages) = details.profiles.get(details.profile).map(|known| known.pages.clone()) else {
            return;
        };
        let columns = all.min(5);
        for (row, page) in rows.iter_mut().zip(pages) {
            let lines = (0..keys.div_ceil(all).min(2)).flat_map(|line| (0..columns).map(move |at| line * all + at));
            let marks: Vec<Image> = lines
                .filter(|key| *key < keys)
                .map(|key| {
                    let face = page.faces.iter().find(|(known, _)| *known == key);
                    let face = face.map_or_else(Face::default, |(_, face)| face.clone());
                    self.image(&face, "", (40, 40))
                })
                .collect();
            row.marks = ModelRc::new(VecModel::from(marks));
            row.mark_columns = columns.into();
            row.used = number(page.faces.len());
        }
    }

    fn show_page(&mut self, page: u16) -> Option<RequestBody> {
        self.input = None;
        self.form.clear();
        self.page = Some(page);
        let profile = self.profile?;
        // The deck follows: what is set is what is seen there.
        self.edit(Edit::Show { profile, page })
    }

    fn show_profile(&mut self, profile: usize) -> Option<RequestBody> {
        let first = self.details.as_ref()?.profiles.get(profile)?.pages.first()?.id;
        self.profile = Some(profile);
        self.show_page(first)
    }

    fn picture(&mut self, name: &str) -> Option<&Raster> {
        let known = self.pictures.entry(name.to_owned()).or_insert_with(|| {
            let film = pictures_folder().and_then(|folder| pictures::load(&folder, name));
            film.ok()?.frames.into_iter().next().map(|(picture, _)| picture)
        });
        known.as_ref()
    }

    /// The face without its text, which the window writes itself.
    fn image(&mut self, face: &Face, words: &str, size: (u16, u16)) -> Image {
        let wanted = Drawn {
            face: face.clone(),
            words: !words.trim().is_empty(),
            size,
        };
        if let Some((_, image)) = self.drawn.iter().find(|(drawn, _)| *drawn == wanted) {
            return image.clone();
        }
        let picture = face.picture.as_deref().and_then(|name| self.picture(name)).cloned();
        let size = (size.0.into(), size.1.into());
        let words = if words.trim().is_empty() { "" } else { "text" };
        let image = image_of(&face::draw(face, words, size, picture.as_ref(), &mut NoLetters));
        // A page has 32 keys at most.
        if self.drawn.len() >= 128 {
            self.drawn.drain(..64);
        }
        self.drawn.push((wanted, image.clone()));
        image
    }

    fn face(&mut self, face: &Face, size: (u16, u16), facts: &screen::Facts) -> DeckFace {
        let words = face.words(facts);
        let icon = face.icon.is_some() || face.picture.is_some();
        let longest = if icon {
            words.as_str()
        } else {
            words
                .split_whitespace()
                .max_by_key(|word| word.chars().count())
                .unwrap_or_default()
        };
        DeckFace {
            longest: longest.into(),
            picture: self.image(face, &words, size),
            text: words.as_str().into(),
            place: match face.place {
                Place::Top => 0,
                Place::Bottom if icon => 2,
                Place::Middle | Place::Bottom => 1,
            },
            letters: face::letters(face.size, 100) as f32 / 100.0,
            ink: colour(face.ink),
            ground: colour(face.ground),
            over: face.picture.is_some() || (icon && face.place == Place::Middle),
            alone: !icon,
        }
    }

    fn inputs(&mut self, info: &DeckInfo, facts: &screen::Facts) -> (Vec<DeckInput>, Vec<DeckInput>) {
        let Some(page) = self.details.as_ref().map(|details| details.page.clone()) else {
            return Default::default();
        };
        let fitted = |size: Option<(u16, u16)>| {
            let (width, height) = size.unwrap_or((SIDE, SIDE));
            (
                SIDE,
                (u32::from(SIDE) * u32::from(height) / u32::from(width.max(1))) as u16,
            )
        };
        let keys = (0..info.shape.inputs())
            .map(|index| {
                let key = page.keys.get(&index);
                let face = key.map_or_else(Face::default, |key| key.face.clone());
                DeckInput {
                    face: self.face(&face, fitted(info.key), facts),
                    used: key.is_some(),
                    chosen: self.input == Some(Input::Key(index)),
                    sign: sign_of(&face),
                }
            })
            .collect();
        let dials = (0..info.shape.dials)
            .map(|index| {
                let dial = page.dials.get(&index);
                let face = dial.map_or_else(Face::default, |dial| dial.face.clone());
                DeckInput {
                    face: self.face(&face, fitted(info.dial_screen), facts),
                    used: dial.is_some(),
                    chosen: self.input == Some(Input::Dial(index)),
                    sign: sign_of(&face),
                }
            })
            .collect();
        (keys, dials)
    }

    fn page_rows(&self) -> Vec<DeckPageRow> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        let Some(profile) = details.profiles.get(details.profile) else {
            return Vec::new();
        };
        let shown = details.shown.filter(|shown| shown.profile == details.profile);
        let depth = |page: &rigsapp_ipc::DeckPage| {
            let above = |id: Option<u16>| profile.pages.iter().find(|page| Some(page.id) == id);
            // Never deeper than there are pages.
            let parents = std::iter::successors(above(page.parent), |page| above(page.parent));
            parents.take(profile.pages.len()).count()
        };
        let row = |page: &rigsapp_ipc::DeckPage| DeckPageRow {
            id: page.id.into(),
            name: page.name.as_str().into(),
            number: number_of(&profile.pages, page.id),
            depth: number(depth(page)),
            parent: page.parent.map_or(-1, i32::from),
            chosen: page.id == details.page.id,
            on_deck: shown.is_some_and(|shown| shown.page == page.id),
            ..DeckPageRow::default()
        };
        profile.pages.iter().map(row).collect()
    }

    fn profile_rows(&self) -> Vec<DeckProfileRow> {
        let details = self.details.iter();
        details
            .flat_map(|details| {
                details
                    .profiles
                    .iter()
                    .enumerate()
                    .map(|(index, profile)| DeckProfileRow {
                        name: profile.name.as_str().into(),
                        programs: ModelRc::new(VecModel::from(
                            profile.programs.iter().map(SharedString::from).collect::<Vec<_>>(),
                        )),
                        games: profile
                            .programs
                            .iter()
                            .map(|program| crate::view::setup::game_name(program))
                            .collect::<Vec<_>>()
                            .join(", ")
                            .into(),
                        pages: number(profile.pages.len()),
                        chosen: index == details.profile,
                        on_deck: details.shown.is_some_and(|shown| shown.profile == index),
                    })
            })
            .collect()
    }

    /// The face the panel sets.
    fn chosen_face(&self) -> Option<Face> {
        let page = &self.details.as_ref()?.page;
        Some(match self.input? {
            Input::Key(key) => {
                let key = page.keys.get(&key).cloned().unwrap_or_default();
                if self.part == AGAIN {
                    key.again.unwrap_or_default().face
                } else {
                    key.face
                }
            }
            Input::Dial(dial) => page.dials.get(&dial).cloned().unwrap_or_default().face,
        })
    }

    fn card(&self, capturing: bool) -> DeckCard {
        let Some(info) = self.info() else {
            return DeckCard::default();
        };
        let Some(details) = &self.details else {
            return DeckCard {
                name: info.name.as_str().into(),
                short: crate::view::gear::model_name(&info.name).into(),
                ..DeckCard::default()
            };
        };
        let ratio = |size: Option<(u16, u16)>| size.map_or(1.0, |(width, height)| f32::from(height) / f32::from(width));
        let face = self.chosen_face();
        let chosen = face.is_some();
        let face = face.unwrap_or_default();
        let has_screen = match self.input {
            Some(Input::Key(key)) => info.key.is_some() && key < info.shape.keys,
            Some(Input::Dial(dial)) => dial < info.dial_screens && info.dial_screen.is_some(),
            None => false,
        };
        let has_light = match self.input {
            Some(Input::Key(key)) => key >= info.shape.keys && info.button_lights,
            Some(Input::Dial(dial)) => dial >= info.dial_screens && info.dial_lights,
            None => false,
        };
        let page = &details.page;
        let dial = match self.input {
            Some(Input::Dial(dial)) => page.dials.get(&dial).cloned().unwrap_or_default(),
            _ => Dial::default(),
        };
        let turn = turned(&dial.left, &dial.right);
        let used = |part| {
            self.input
                .is_some_and(|input| !steps_of(details, input, part).is_empty())
        };
        DeckCard {
            name: info.name.as_str().into(),
            short: crate::view::gear::model_name(&info.name).into(),
            turn: turn.into(),
            turn_app: match dial.right.as_slice() {
                [Step::AppVolume { program, .. }] => short_target(program).into(),
                _ => SharedString::default(),
            },
            press: pressed(&dial.press),
            tap: pressed(&dial.tap),
            held: if dial.held_left.is_empty() && dial.held_right.is_empty() {
                1
            } else if dial.held_left == faster(&dial.left) && dial.held_right == faster(&dial.right) {
                0
            } else {
                2
            },
            read: true,
            driven: details.driven,
            works: details.works,
            problem: details.problem.as_deref().unwrap_or_default().into(),
            vendor_app: details.vendor_app.as_deref().unwrap_or_default().into(),
            columns: info.shape.columns.max(1).into(),
            keys: info.shape.keys.into(),
            buttons: info.shape.buttons.into(),
            dials: info.shape.dials.into(),
            key_ratio: ratio(info.key),
            dial_ratio: ratio(info.dial_screen),
            has_screens: info.key.is_some(),
            dial_screens: if info.dial_screen.is_some() {
                info.dial_screens.into()
            } else {
                0
            },
            button_lights: info.button_lights,
            dial_lights: info.dial_lights,
            touch: info.touch,
            releases: info.shape.releases,
            may_lack_dials: info.may_lack_dials,
            brightness: details.brightness.into(),
            rest_after: details.rest_after.map_or(0, i32::from),
            rest_clock: details.rest == Rest::Clock,
            asleep: details.asleep,
            has_glow: info.glow,
            glow: details.glow.map(colour).unwrap_or_default(),
            glowing: details.glow.is_some(),
            has_info: info.info.is_some(),
            info: match &details.info {
                Info::Clock => 0,
                Info::Page => 1,
                Info::Text { .. } => 2,
                Info::Nothing => 3,
            },
            info_text: match &details.info {
                Info::Text { text } => text.as_str().into(),
                _ => SharedString::default(),
            },
            profile: number(details.profile),
            page: page.id.into(),
            family: family_of(&info.name).into(),
            in_folder: page.parent.map_or(-1, i32::from),
            on_dial: matches!(self.input, Some(Input::Dial(_))),
            chosen: match self.input {
                Some(Input::Key(key)) => key.into(),
                Some(Input::Dial(dial)) => dial.into(),
                None => -1,
            },
            part: self.part,
            random: match self.input {
                Some(Input::Key(key)) => page.keys.get(&key).is_some_and(|key| key.random),
                _ => false,
            },
            parts_used: ModelRc::from([0, 1, 2, 3, 4, 5].map(used)),
            silent: matches!(self.input, Some(Input::Key(key)) if info.silent.contains(&key)),
            has_face: chosen && has_screen,
            has_light: chosen && has_light,
            place: match face.place {
                Place::Top => 0,
                Place::Middle => 1,
                Place::Bottom => 2,
            },
            size: match face.size {
                Size::Small => 0,
                Size::Medium => 1,
                Size::Large => 2,
            },
            live: face
                .live
                .and_then(|live| Live::ALL.iter().position(|known| *known == live))
                .map_or(0, |index| number(index + 1)),
            ink: colour(face.ink),
            ground: colour(face.ground),
            icon: face.icon.as_deref().unwrap_or_default().into(),
            has_picture: face.picture.is_some(),
            form: self.form.as_str().into(),
            capturing,
            error: self.error.as_str().into(),
            can_undo: details.can_undo || self.ahead.is_some(),
        }
    }
}

/// The demo keeps nothing: its pictures go where Windows clears them.
static DEMO: AtomicBool = AtomicBool::new(false);

/// `--demo`: nothing goes in the user's own folder.
pub(crate) fn is_demo() -> bool {
    DEMO.load(Ordering::Relaxed)
}

/// As with `--demo`, whatever the window of the test says.
#[cfg(test)]
pub(crate) fn set_demo() {
    DEMO.store(true, Ordering::Relaxed);
}

fn pictures_folder() -> std::io::Result<PathBuf> {
    if is_demo() {
        return Ok(std::env::temp_dir().join("Rigsapp-demo-decks"));
    }
    pictures::folder()
}

/// A picture file made ready for the decks: small and square, every image of it if it moves.
fn film_of(path: &Path) -> Option<Film> {
    let small = |rgb: Vec<u8>, width: usize, height: usize| {
        let mut picture = Raster::plain(pictures::SIDE, pictures::SIDE, Colour::BLACK);
        picture.cover(&Raster { width, height, rgb });
        picture
    };
    let moving = std::fs::metadata(path)
        .ok()
        .filter(|file| file.len() <= MAX_FILE)
        .and_then(|_| std::fs::read(path).ok())
        .and_then(|file| gif::read_colours(&file, pictures::SIDE))
        .filter(|frames| frames.len() > 1);
    if let Some(frames) = moving {
        let length: u64 = frames.iter().map(|frame| u64::from(frame.ms)).sum();
        // Fewer images, of the same length in all.
        let count = frames.len().min(pictures::MAX_FRAMES);
        let count = count
            .min(usize::try_from(length / u64::from(pictures::MIN_MS)).unwrap_or(1))
            .max(1);
        let ms = u16::try_from(length / count as u64)
            .unwrap_or(u16::MAX)
            .max(pictures::MIN_MS);
        let kept = (0..count).filter_map(|index| frames.get(index * frames.len() / count));
        let frames = kept.map(|frame| (small(frame.grey.clone(), frame.width, frame.height), ms));
        return Some(Film {
            frames: frames.collect(),
        });
    }
    let pixels = Image::load_from_path(path).ok()?.to_rgba8()?;
    let (width, height) = (pixels.width() as usize, pixels.height() as usize);
    // What is transparent is black.
    let rgb = pixels
        .as_slice()
        .iter()
        .flat_map(|point| [point.r, point.g, point.b].map(|part| (u16::from(part) * u16::from(point.a) / 255) as u8));
    Some(Film {
        frames: vec![(small(rgb.collect(), width, height), 0)],
    })
}

/// Asks for a file on a thread of its own, one dialog at a time, then calls `done` in the window's.
pub(crate) fn ask_file<T: Send + 'static>(
    ask: impl FnOnce() -> Option<T> + Send + 'static,
    done: impl FnOnce(&mut Controller, T) + Send + 'static,
) {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let asked = std::thread::Builder::new().name("file".to_owned()).spawn(move || {
        let answer = ask();
        ASKING.store(false, Ordering::Relaxed);
        if let Some(answer) = answer {
            // Fails only once the window is closed.
            let _ = slint::invoke_from_event_loop(move || crate::with_controller(|c| done(c, answer)));
        }
    });
    if let Err(error) = asked {
        ASKING.store(false, Ordering::Relaxed);
        log::line(format_args!("Decks page: no dialog for a file ({error})."));
    }
}

impl Controller {
    /// The page opens: "Undo my changes" goes back to what is there now.
    pub(crate) fn open_decks_page(&mut self) {
        self.read_key_names();
        let deck = std::mem::take(&mut self.decks.deck);
        self.decks.choose_deck(deck);
        self.studio(RequestBody::MarkDecks);
        self.read_deck();
        self.show_decks();
    }

    pub(crate) fn leave_decks_page(&mut self) {
        self.capture = None;
        // Pictures read again when the page opens: they may weigh a few megabytes.
        self.decks.pictures.clear();
        self.decks.drawn.clear();
    }

    fn read_deck(&self) {
        if let Some(request) = self.decks.read() {
            self.studio(request);
        }
    }

    /// The service's state changed; `changed`: something of the decks did.
    pub(crate) fn follow_decks(&mut self, decks: &[DeckInfo], changed: bool) {
        if !changed && self.decks.decks == decks {
            return;
        }
        self.decks.set_decks(decks);
        if self.levels_view.page == PAGE {
            if self.decks.ahead.is_none() {
                self.read_deck();
            }
            self.show_decks();
        }
    }

    pub(crate) fn decks_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        // Refused: what was shown ahead is not there.
        let refused = matches!(reply, ReplyBody::Error { .. }) && !matches!(request, RequestBody::Deck { .. });
        self.decks.receive(request, reply);
        if refused && self.decks.ahead.is_none() {
            self.read_deck();
        }
        if self.levels_view.page == PAGE {
            self.show_decks();
        }
    }

    fn change_deck(&mut self, change: impl FnOnce(&mut DecksView) -> Option<RequestBody>) {
        self.capture = None;
        if let Some(request) = change(&mut self.decks) {
            self.studio(request);
        }
        self.show_decks();
    }

    /// One more thing to do was picked.
    fn pick_step(&mut self, kind: &str) {
        let window = self.window.upgrade();
        self.decks.instead = window.is_some_and(|window| window.global::<Decks>().get_instead());
        if let Some(step) = plain_step(kind) {
            self.change_deck(|view| view.add_step(kind, step));
            return;
        }
        self.decks.form = kind.to_owned();
        self.capture = (kind == "shortcut").then(Capture::default);
        if let Some(window) = self.window.upgrade() {
            let page = window.global::<Decks>();
            page.set_form_text(SharedString::default());
            page.set_form_more(SharedString::default());
            page.set_form_number(if kind == "wait" { 500.0 } else { 5.0 });
        }
        self.show_decks();
    }

    /// The step filled in is added.
    fn add_deck_step(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let page = window.global::<Decks>();
        let (text, more) = (page.get_form_text(), page.get_form_more());
        let text = text.trim();
        let count = page.get_form_number().round().clamp(0.0, 60_000.0) as u16;
        let kind = self.decks.form.clone();
        let name = text.to_owned();
        let step = match kind.as_str() {
            "turn-app" => {
                let program = volume_program(&name);
                self.change_deck(|view| {
                    view.form.clear();
                    view.change_dial(|dial| set_turn(dial, turn_of_app(&program)))
                });
                return;
            }
            "folder" => {
                let name = name.clone();
                self.change_deck(|view| {
                    let Some(Input::Key(key)) = view.input else { return None };
                    view.form.clear();
                    let (profile, page) = (view.profile?, view.page?);
                    view.edit(Edit::AddFolder {
                        profile,
                        page,
                        key,
                        name,
                    })
                });
                return;
            }
            "open" => Step::Pc {
                action: Action::Open {
                    target: name,
                    arguments: more.trim().to_owned(),
                },
            },
            "text" => Step::Pc {
                action: Action::Text { text: name },
            },
            "macro" => Step::Pc {
                action: Action::PlayMacro { name },
            },
            "voice" => Step::Pc {
                action: Action::ChangeVoice { voice: name },
            },
            "app-profile" => Step::Pc {
                action: Action::ApplyProfile { name },
            },
            "board-sound" => {
                let ready = Face {
                    text: self.sounds.name(&name).chars().take(24).collect(),
                    icon: Some(self.sounds.icon(&name).to_owned()),
                    ..Face::default()
                };
                let action = Action::PlaySound { sound: name };
                self.change_deck(|view| view.add_step_with(Step::Pc { action }, ready));
                return;
            }
            "sound" => Step::Sound { path: name },
            "app-volume" => Step::AppVolume {
                program: volume_program(&name),
                by: match more.as_str() {
                    "mute" => 0,
                    "quieter" => -5,
                    _ => 5,
                },
            },
            "timer" => Step::Timer { minutes: count },
            "wait" => Step::Wait { ms: count },
            "page" => match text.parse() {
                Ok(page) => Step::OpenPage { page },
                Err(_) => return,
            },
            "profile" => Step::Profile { name },
            _ => return,
        };
        self.change_deck(|view| view.add_step(&kind, step));
    }

    /// The wait for a key gave one, or ended.
    pub(crate) fn key_for_deck(&mut self, captured: Captured) {
        self.capture = None;
        match captured {
            Captured::Key { usage, modifiers } => {
                self.change_deck(|view| view.add_step("shortcut", Step::Shortcut { usage, modifiers }));
            }
            Captured::Cancelled => {
                self.decks.form.clear();
                self.show_decks();
            }
        }
    }

    fn choose_deck_picture(&mut self) {
        ask_file(
            || {
                let path = crate::setup_page::choose_picture()?;
                let Some(film) = film_of(&path) else {
                    log::line(format_args!("Decks page: {} is not a picture.", path.display()));
                    return Some(Err(path));
                };
                let saved = pictures_folder().and_then(|folder| pictures::save(&folder, &film));
                Some(saved.map_err(|error| {
                    log::line(format_args!("Decks page: the picture was not kept ({error})."));
                    path
                }))
            },
            |controller, picture| match picture {
                Ok(name) => controller.set_deck_picture(name),
                Err(path) => {
                    controller.decks.error = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    controller.show_decks();
                }
            },
        );
    }

    fn set_deck_picture(&mut self, name: String) {
        self.change_deck(|view| {
            view.change_face(|face| {
                face.icon = None;
                face.picture = Some(name);
            })
        });
    }

    fn deck_file_chosen(&mut self, path: &str) {
        if let Some(window) = self.window.upgrade() {
            window.global::<Decks>().set_form_text(path.into());
        }
    }

    fn change_programs(&mut self, change: impl FnOnce(&mut Vec<String>)) {
        self.change_deck(|view| {
            let profile = view.profile?;
            let mut programs = view.details.as_ref()?.profiles.get(profile)?.programs.clone();
            change(&mut programs);
            view.edit(Edit::Programs { profile, programs })
        });
    }

    fn add_deck_program(&mut self, typed: &str) {
        let mut name = typed.trim().to_lowercase();
        if name.is_empty() {
            return;
        }
        if !name.contains('.') {
            name.push_str(".exe");
        }
        self.change_programs(|programs| {
            if !programs.contains(&name) {
                programs.push(name);
            }
        });
    }

    pub(crate) fn show_decks(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let page = window.global::<Decks>();
        let view = &mut self.decks;
        let facts = screen::Facts {
            now: local_time::now().0,
            ..screen::sample(language::is_french())
        };
        if !view.icons_shown {
            view.icons_shown = true;
            let icons: Vec<_> = icons::names()
                .map(|name| DeckIcon {
                    name: name.into(),
                    picture: icon_picture(name, 48),
                })
                .collect();
            page.set_icons(ModelRc::new(VecModel::from(icons)));
        }
        let names: Vec<SharedString> = view.decks.iter().map(|deck| deck.name.as_str().into()).collect();
        update_list(page.get_names(), names, |list| page.set_names(list));
        page.set_deck(
            view.decks
                .iter()
                .position(|deck| deck.deck == view.deck)
                .map_or(-1, number),
        );
        if let Some(info) = view.info().cloned() {
            let (keys, dials) = view.inputs(&info, &facts);
            update_list(page.get_keys(), keys, |list| page.set_keys(list));
            update_list(page.get_dials(), dials, |list| page.set_dials(list));
        }
        let mut rows = view.page_rows();
        view.page_marks(&mut rows);
        let above = rows.iter().find(|row| row.chosen).map(|row| row.parent);
        let strip = rows.iter().filter(|row| Some(row.parent) == above).cloned().collect();
        update_list(page.get_strip(), strip, |list| page.set_strip(list));
        update_list(page.get_pages(), rows, |list| page.set_pages(list));
        page.set_profiles(ModelRc::new(VecModel::from(view.profile_rows())));
        let steps = match (&view.details, view.input) {
            (Some(details), Some(input)) => {
                let steps = steps_of(details, input, view.part).iter();
                let mut rows: Vec<_> = steps.map(|step| step_row(step, details, &self.key_names)).collect();
                for row in rows.iter_mut().filter(|row| row.kind == "board-sound") {
                    row.detail = self.sounds.name(&row.detail).into();
                }
                rows
            }
            _ => Vec::new(),
        };
        update_list(page.get_steps(), steps, |list| page.set_steps(list));
        let texts_of = match (view.input, view.profile, view.page) {
            (Some(input), Some(profile), Some(page)) => {
                let second = i32::from(view.part == AGAIN);
                Some((view.deck.clone(), profile, page, input, second))
            }
            _ => None,
        };
        let text = view.chosen_face().unwrap_or_default().text;
        // A field that was given a text by something else than the user's typing.
        if texts_of != view.texts_of || view.ahead.is_none() && page.get_text() != text.as_str() {
            page.set_text(text.as_str().into());
            view.texts_of = texts_of;
        }
        page.set_card(view.card(self.capture.is_some()));
    }
}

/// White, for the list of icons.
pub(crate) fn icon_picture(name: &str, side: usize) -> Image {
    let covered = icons::draw(name, side);
    let mut pixels = SharedPixelBuffer::<slint::Rgba8Pixel>::new(side as u32, side as u32);
    for (pixel, share) in pixels.make_mut_slice().iter_mut().zip(covered) {
        *pixel = slint::Rgba8Pixel::new(share, share, share, share);
    }
    Image::from_rgba8_premultiplied(pixels)
}

/// The page asks for everything through the `Decks` global.
pub fn connect(window: &AppWindow) {
    use crate::with_controller;

    fn change(change: impl FnOnce(&mut DecksView) -> Option<RequestBody>) {
        with_controller(|controller| controller.change_deck(change));
    }
    fn face(edit: impl FnOnce(&mut Face)) {
        change(|view| view.change_face(edit));
    }
    fn small(value: i32) -> u8 {
        u8::try_from(value).unwrap_or(u8::MAX)
    }
    fn page_id(value: i32) -> u16 {
        u16::try_from(value).unwrap_or(u16::MAX)
    }

    DEMO.store(window.get_demo(), Ordering::Relaxed);
    let page = window.global::<Decks>();
    page.on_choose_deck(|index| {
        change(|view| {
            let deck = view.decks.get(at(index))?.deck.clone();
            view.choose_deck(deck);
            view.read()
        });
    });
    page.on_start(|ready| change(|view| view.edit(Edit::Start { ready })));
    page.on_leave(|| {
        change(|view| {
            view.input = None;
            view.edit(Edit::Leave)
        });
    });
    page.on_undo(|| {
        change(|view| {
            view.input = None;
            let request = RequestBody::UndoDeckChanges {
                deck: view.deck.clone(),
                profile: view.profile,
                page: view.page,
            };
            view.ahead = Some(request.clone());
            Some(request)
        });
    });

    page.on_select_key(|key| {
        change(|view| {
            view.select(Some(Input::Key(small(key))));
            None
        });
    });
    page.on_select_dial(|dial| {
        change(|view| {
            view.select(Some(Input::Dial(small(dial))));
            None
        });
    });
    page.on_swap(|from, to| {
        change(|view| {
            let (profile, page) = (view.profile?, view.page?);
            let (from, to) = (small(from), small(to));
            let keys = &mut view.details.as_mut()?.page.keys;
            let (one, other) = (keys.remove(&from), keys.remove(&to));
            keys.extend(one.map(|key| (to, key)));
            keys.extend(other.map(|key| (from, key)));
            view.select(Some(Input::Key(to)));
            view.edit(Edit::SwapKeys {
                profile,
                page,
                from,
                to,
            })
        });
    });
    page.on_clear(|| {
        change(|view| {
            view.part = i32::from(matches!(view.input, Some(Input::Dial(_))));
            view.form.clear();
            match view.input? {
                Input::Key(_) => view.change_key(|key| *key = Key::default()),
                Input::Dial(_) => view.change_dial(|dial| *dial = Dial::default()),
            }
        });
    });
    page.on_show_part(|part| {
        change(|view| {
            view.part = part;
            view.form.clear();
            None
        });
    });
    page.on_drop_part(|| {
        change(|view| {
            view.part = 0;
            view.change_key(|key| key.again = None)
        });
    });
    page.on_clear_steps(|| change(DecksView::clear_steps));
    page.on_add_timer(|minutes| {
        with_controller(|controller| {
            let window = controller.window.upgrade();
            controller.decks.instead = window.is_some_and(|window| window.global::<Decks>().get_instead());
            let minutes = u16::try_from(minutes).unwrap_or(1);
            controller.change_deck(|view| view.add_step("timer", Step::Timer { minutes }));
        });
    });
    page.on_set_turn(|kind| {
        if let Some(steps) = turn(&kind) {
            change(|view| {
                view.form.clear();
                view.change_dial(|dial| set_turn(dial, steps))
            });
        } else {
            with_controller(|controller| controller.pick_step("turn-app"));
        }
    });
    // Its parts: pressed, or touched on its screen.
    page.on_set_press(|part, what| {
        change(|view| {
            view.change_dial(|dial| {
                let step = match what {
                    0 => vec![mute_of(dial)],
                    1 => vec![Step::Media { usage: 0xCD }],
                    4 => vec![Step::VolumeTo {
                        program: program_of(dial),
                        percent: HALF,
                    }],
                    5 => program_of(dial)
                        .map(|program| Step::OpenProgram { program })
                        .into_iter()
                        .collect(),
                    _ => Vec::new(),
                };
                *dial_steps_mut(dial, part) = step;
            })
        });
    });
    page.on_set_faster(|on| {
        change(|view| {
            view.change_dial(|dial| {
                let times = |steps: &[Step]| if on { faster(steps) } else { Vec::new() };
                (dial.held_left, dial.held_right) = (times(&dial.left), times(&dial.right));
            })
        });
    });
    page.on_set_random(|on| change(|view| view.change_key(|key| key.random = on)));
    page.on_pick(|kind| with_controller(|controller| controller.pick_step(&kind)));
    page.on_add(|| with_controller(Controller::add_deck_step));
    page.on_close_form(|| {
        change(|view| {
            view.form.clear();
            None
        });
    });
    page.on_choose_file(|| {
        ask_file(crate::setup_page::choose_any_file, |controller, path| {
            controller.deck_file_chosen(&path.to_string_lossy());
        });
    });
    page.on_remove_step(|index| {
        change(|view| {
            view.change_steps(|steps| {
                if at(index) < steps.len() {
                    steps.remove(at(index));
                }
            })
        });
    });
    page.on_step_earlier(|index| {
        change(|view| {
            view.change_steps(|steps| {
                if index > 0 && at(index) < steps.len() {
                    steps.swap(at(index), at(index - 1));
                }
            })
        });
    });

    page.on_set_text(|text| {
        face(|face| {
            face.live = None;
            face.text = text.chars().take(rigsapp_core::decks::MAX_TEXT).collect();
        });
    });
    page.on_set_icon(|name| {
        face(|face| {
            face.picture = None;
            face.icon = (!name.is_empty()).then(|| name.to_string());
        });
    });
    page.on_choose_picture(|| with_controller(Controller::choose_deck_picture));
    page.on_set_place(|place| {
        face(|face| face.place = [Place::Top, Place::Middle, Place::Bottom][at(place).min(2)]);
    });
    page.on_set_size(|size| {
        face(|face| face.size = [Size::Small, Size::Medium, Size::Large][at(size).min(2)]);
    });
    page.on_set_live(|live| {
        face(|face| {
            let live = live.checked_sub(1).and_then(|live| Live::ALL.get(at(live))).copied();
            // Alone on its key, it is written large.
            if live.is_some() && face.text.is_empty() && face.icon.is_none() && face.picture.is_none() {
                face.place = Place::Middle;
                face.size = match live {
                    Some(Live::Date | Live::Track) => Size::Medium,
                    _ => Size::Large,
                };
            }
            face.live = live;
        });
    });
    page.on_set_ink(|ink| face(|face| face.ink = colour_from(ink)));
    page.on_set_ground(|ground| face(|face| face.ground = colour_from(ground)));
    page.on_type_ink(|text| {
        if let Some(ink) = typed_colour(&text) {
            face(|face| face.ink = ink);
        }
    });
    page.on_type_ground(|text| {
        if let Some(ground) = typed_colour(&text) {
            face(|face| face.ground = ground);
        }
    });

    page.on_show_page(|page| change(|view| view.show_page(page_id(page))));
    page.on_add_page(|| {
        change(|view| {
            view.input = None;
            let (profile, name) = (view.profile?, String::new());
            view.edit(Edit::AddPage { profile, name })
        });
    });
    page.on_rename_page(|page, name| {
        change(|view| {
            let (profile, page, name) = (view.profile?, page_id(page), name.trim().to_owned());
            view.edit(Edit::RenamePage { profile, page, name })
        });
    });
    page.on_remove_page(|page| {
        change(|view| {
            let (profile, page) = (view.profile?, page_id(page));
            view.edit(Edit::RemovePage { profile, page })
        });
    });
    page.on_move_page(|page, by| {
        change(|view| {
            let (profile, page) = (view.profile?, page_id(page));
            let by = i8::try_from(by).ok()?;
            view.edit(Edit::MovePage { profile, page, by })
        });
    });

    page.on_show_profile(|profile| change(|view| view.show_profile(at(profile))));
    page.on_add_profile(|name, copy| {
        change(|view| {
            let copy_of = if copy { view.profile } else { None };
            let name = name.trim().to_owned();
            let edit = view.edit(Edit::AddProfile { name, copy_of });
            // The new one shows once it is there.
            view.input = None;
            edit
        });
    });
    page.on_rename_profile(|name| {
        change(|view| {
            let (profile, name) = (view.profile?, name.trim().to_owned());
            view.edit(Edit::RenameProfile { profile, name })
        });
    });
    page.on_remove_profile(|| {
        change(|view| {
            let profile = view.profile?;
            view.input = None;
            let edit = view.edit(Edit::RemoveProfile { profile });
            (view.profile, view.page) = (Some(0), None);
            edit
        });
    });
    page.on_add_program(|typed| {
        if !typed.trim().is_empty() {
            with_controller(|controller| controller.add_deck_program(&typed));
            return;
        }
        ask_file(crate::setup_page::choose_any_file, |controller, path| {
            controller.add_deck_program(&path.file_name().unwrap_or_default().to_string_lossy());
        });
    });
    page.on_remove_program(|program| {
        with_controller(|controller| {
            controller.change_programs(|programs| programs.retain(|known| *known != *program))
        });
    });

    page.on_set_brightness(|percent| {
        change(|view| {
            let percent = small(percent).clamp(1, 100);
            view.details.as_mut()?.brightness = percent;
            view.edit(Edit::Brightness { percent })
        });
    });
    page.on_set_rest_after(|minutes| {
        change(|view| {
            let minutes = u16::try_from(minutes).ok().filter(|&minutes| minutes > 0);
            view.details.as_mut()?.rest_after = minutes;
            view.edit(Edit::RestAfter { minutes })
        });
    });
    page.on_set_asleep(|on| change(|view| view.edit(Edit::Sleep { on })));
    page.on_set_rest_clock(|clock| {
        change(|view| {
            let rest = if clock { Rest::Clock } else { Rest::Dark };
            view.details.as_mut()?.rest = rest;
            view.edit(Edit::RestShows { rest })
        });
    });
    page.on_set_glow(|on, colour| {
        change(|view| {
            let colour = on.then(|| colour_from(colour));
            view.details.as_mut()?.glow = colour;
            view.edit(Edit::Glow { colour })
        });
    });
    page.on_type_glow(|text| {
        change(|view| {
            let colour = Some(typed_colour(&text)?);
            view.details.as_mut()?.glow = colour;
            view.edit(Edit::Glow { colour })
        });
    });
    page.on_set_info(|show, text| {
        change(|view| {
            let info = match show {
                0 => Info::Clock,
                1 => Info::Page,
                2 => Info::Text { text: text.into() },
                _ => Info::Nothing,
            };
            view.details.as_mut()?.info = info.clone();
            view.edit(Edit::Info { info })
        });
    });
    // The macros and the profiles of Rigsapp come from the library, read when the page opens.
    window.global::<LibraryEditor>().set_open(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::decks::DemoDecks;

    /// The page and the demo's decks, each request answered at once.
    struct Bench {
        view: DecksView,
        demo: DemoDecks,
    }

    impl Bench {
        fn new(deck: usize) -> Self {
            let demo = DemoDecks::new();
            let mut view = DecksView::default();
            view.set_decks(&demo.decks());
            view.choose_deck(demo.decks()[deck].deck.clone());
            let mut bench = Self { view, demo };
            bench.does(|view| view.read());
            bench
        }

        fn does(&mut self, change: impl FnOnce(&mut DecksView) -> Option<RequestBody>) {
            if let Some(request) = change(&mut self.view) {
                let reply = self.demo.answer(&request);
                self.view.receive(&request, reply);
            }
            assert_eq!(self.view.error, "");
        }

        fn page(&self) -> &rigsapp_core::decks::Page {
            &self.view.details.as_ref().unwrap().page
        }
    }

    #[test]
    fn a_first_step_dresses_the_key() {
        let mut bench = Bench::new(0);
        bench.does(|view| view.show_page(1));
        bench.view.select(Some(Input::Key(3)));
        let open = Step::Pc {
            action: Action::Open {
                target: r"C:\Jeux\Mon jeu.exe".to_owned(),
                arguments: String::new(),
            },
        };
        bench.does(|view| view.add_step("open", open.clone()));
        let key = &bench.page().keys[&3];
        assert_eq!(
            (key.face.text.as_str(), key.face.icon.as_deref()),
            ("Mon jeu", Some("window"))
        );
        // A second one leaves it as it is; the last one gone, its picture stays.
        bench.does(|view| view.add_step("sleep", Step::Sleep));
        assert_eq!(bench.page().keys[&3].press, [open, Step::Sleep]);
        assert_eq!(bench.page().keys[&3].face.text, "Mon jeu");
        bench.does(|view| view.change_key(|key| *key = Key::default()));
        assert!(!bench.page().keys.contains_key(&3));
    }

    #[test]
    fn another_action_takes_the_place_of_the_only_one() {
        let mut bench = Bench::new(0);
        bench.view.select(Some(Input::Key(6)));
        bench.view.instead = true;
        bench.does(|view| view.add_step("sleep", Step::Sleep));
        let key = &bench.page().keys[&6];
        assert_eq!(
            (key.press.as_slice(), key.face.icon.as_deref()),
            (&[Step::Sleep][..], Some("sleep"))
        );
        // A colour of the user's own stays.
        bench.does(|view| view.change_face(|face| face.ground = Colour([1, 2, 3])));
        bench.view.instead = true;
        bench.does(|view| view.add_step("back", Step::Back));
        let key = &bench.page().keys[&6];
        assert_eq!((key.press.len(), key.face.ground), (1, Colour([1, 2, 3])));
        bench.does(DecksView::clear_steps);
        assert!(bench.page().keys[&6].press.is_empty());
    }

    #[test]
    fn what_goes_with_turning_a_dial_follows_it() {
        for kind in TURNS {
            let [left, right] = turn(kind).unwrap();
            assert_eq!(turned(&[left], &[right]), kind);
        }
        let mut dial = Dial {
            press: vec![Step::Media { usage: 0xE2 }],
            ..Dial::default()
        };
        set_turn(&mut dial, turn("volume").unwrap());
        (dial.held_left, dial.held_right) = (faster(&dial.left), faster(&dial.right));
        set_turn(&mut dial, turn_of_app("spotify.exe"));
        assert_eq!(turned(&dial.left, &dial.right), "app");
        assert_eq!(dial.face.text, "spotify");
        assert_eq!(dial.held_right, faster(&dial.right));
        let mute = Step::AppVolume {
            program: "spotify.exe".to_owned(),
            by: 0,
        };
        assert_eq!((dial.press, pressed(&dial.tap)), (vec![mute], 2));
    }

    #[test]
    fn every_kind_of_step_has_a_picture() {
        for kind in [
            "play",
            "next",
            "previous",
            "louder",
            "quieter",
            "mute",
            "microphone",
            "next-page",
            "previous-page",
            "back",
            "brighter",
            "darker",
            "stop-sounds",
            "sleep",
        ] {
            let step = plain_step(kind).unwrap();
            assert!(face_for(kind, &step).icon.is_some(), "{kind}");
            let row = step_row(&step, &DeckDetails::default(), &KeyNames::english());
            assert_eq!(row.kind, kind);
        }
        for kind in [
            "open",
            "text",
            "macro",
            "voice",
            "board-sound",
            "app-profile",
            "shortcut",
            "sound",
            "timer",
            "page",
            "profile",
            "app-volume",
        ] {
            assert!(plain_step(kind).is_none());
            assert!(face_for(kind, &Step::Sleep).icon.is_some(), "{kind}");
        }
        assert_eq!(short_target("https://www.twitch.tv/directory"), "twitch.tv");
        assert_eq!(volume_program(r"C:\Jeux\Spotify.exe"), "spotify.exe");
        assert_eq!(volume_program("Discord"), "discord.exe");
        assert_eq!(volume_program(" "), "");
        assert_eq!(short_target(r"C:\Program Files\Discord\Discord.exe"), "Discord");
    }

    #[test]
    fn an_answer_to_an_older_change_is_not_shown() {
        let mut bench = Bench::new(0);
        let view = &mut bench.view;
        let first = view.edit(Edit::Brightness { percent: 10 }).unwrap();
        let second = view.edit(Edit::Brightness { percent: 90 }).unwrap();
        view.details.as_mut().unwrap().brightness = 90;
        let old = bench.demo.answer(&first);
        view.receive(&first, old);
        assert_eq!(view.details.as_ref().unwrap().brightness, 90);
        let new = bench.demo.answer(&second);
        view.receive(&second, new);
        assert!(view.ahead.is_none() && view.details.as_ref().unwrap().brightness == 90);
    }

    #[test]
    fn a_page_removed_shows_another() {
        let mut bench = Bench::new(0);
        bench.does(|view| view.show_page(1));
        bench.view.select(Some(Input::Key(1)));
        bench.does(|view| view.edit(Edit::RemovePage { profile: 0, page: 1 }));
        assert_eq!((bench.view.page, bench.view.input), (Some(0), None));
    }

    #[test]
    fn a_picture_is_made_small_and_square() {
        let folder = std::env::temp_dir().join(format!("rigsapp-deck-picture-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("moving.gif");
        std::fs::write(&path, include_bytes!("testdata/moving.gif")).unwrap();
        let film = film_of(&path);
        std::fs::remove_dir_all(&folder).unwrap();
        let film = film.unwrap();
        assert_eq!(film.frames.len(), 3);
        assert!(
            film.frames
                .iter()
                .all(|(picture, ms)| (picture.width, *ms) == (pictures::SIDE, 100))
        );
        assert!(film_of(Path::new("nothing.png")).is_none());
    }

    #[test]
    fn colours_are_typed_as_everywhere() {
        assert_eq!(typed_colour("#FF8800"), Some(Colour([255, 136, 0])));
        assert_eq!(typed_colour("ff880"), None);
        assert_eq!(typed_colour("+f8800"), None);
    }
}
