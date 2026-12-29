//! What a keyboard with magnetic switches and a small screen does besides its colours, as the
//! keyboard page's other tabs show and change it: how deep its keys act, what they do, what
//! its screen shows, every day or in a game. No window and no service here: the controller
//! (`setup_page.rs`) sends the requests this gives, and passes the answers on.
//!
//! The service takes a part of a setup whole. The page changes it at once, then shows what
//! the service answers, unless the user has changed something else meanwhile.

use std::collections::HashMap;

use rigsapp_core::keyboard_setup::{
    Depth, KeyAction, Layer, MAX_DEPTH, MAX_PAIRS, MAX_TAP_MODE, MAX_TOGETHER, Needs, Pair, Part, PcKey, Setup,
    Shortcuts, Touch, Wheel,
};
use rigsapp_core::light_show::Light;
use rigsapp_core::screen::canvas::from_grey;
use rigsapp_core::screen::{
    self, Canvas, FRAME_MS, Facts, Frame, MAX_FRAMES, MAX_PAGES, MAX_TEXT, Page, Picture, Screen,
};
use rigsapp_ipc::{ReplyBody, RequestBody, SetupDetails, SetupEdit};
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer, SharedString};

use super::keyboard::Chosen;
use super::library::LibraryView;
use crate::gif;
use crate::keys::{KeyNames, modifier_bit};
use crate::{KeptKey, KeyCap, KeyShortcut, MouseAction, ScreenKind, ScreenPage, SetupCard, SetupChoice, TapPair};

/// How much deeper than the first action the second one starts, in tenths of a millimetre.
const SECOND_STEP: u8 = 12;
/// A picture larger than this is made smaller once, when it is opened.
const SOURCE_WIDTH: usize = 512;
/// The same for each picture of an animation.
pub const MOVING_WIDTH: usize = 256;

/// The page's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Colours,
    Depth,
    Shortcuts,
    Screen,
    /// The profiles in the keyboard's own memory (`view/onboard.rs`).
    Memory,
    /// The everyday setup, written in one of its profiles when asked.
    Stored,
    /// What Windows does with it.
    Windows,
}

impl Tab {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Depth,
            2 => Self::Shortcuts,
            3 => Self::Screen,
            4 => Self::Memory,
            5 => Self::Stored,
            6 => Self::Windows,
            _ => Self::Colours,
        }
    }
}

/// What to do after an answer of the service.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Nothing,
    /// The page has nothing right to show: ask again.
    Read,
    /// A change was refused (why): tell the user, and ask again.
    Refused(String),
}

/// The picture a page of the screen was made from, kept while the user settles how it looks.
#[derive(Debug, Clone)]
struct Source {
    /// Several: an animation.
    frames: Vec<gif::Frame>,
    /// `None`: greys made of scattered points.
    threshold: Option<u8>,
    inverted: bool,
}

#[derive(Debug, Default)]
pub struct SetupView {
    details: Option<SetupDetails>,
    /// The game shown; `None`: every day.
    program: Option<String>,
    /// Why it could not be read.
    error: String,
    /// The last change sent, until it is answered: earlier answers would undo it on the page.
    awaited: Option<RequestBody>,
    /// Each setup as it was when the page first showed it, by its game.
    marks: HashMap<String, Setup>,
    pub tab: Tab,
    layer: usize,
    /// The screen's page chosen.
    page: usize,
    source: Option<Source>,
}

const LAYERS: [Layer; 3] = [Layer::Normal, Layer::Fn, Layer::Second];

impl SetupView {
    /// Asks for the setup shown.
    pub fn read(&self, device: &str) -> RequestBody {
        RequestBody::KeyboardSetup {
            device: device.to_owned(),
            program: self.program.clone(),
        }
    }

    pub fn is_read(&self) -> bool {
        self.details.is_some()
    }

    fn key(program: Option<&str>) -> String {
        program.unwrap_or_default().to_lowercase()
    }

    pub fn receive(&mut self, request: &RequestBody, reply: ReplyBody) -> Next {
        let change = matches!(request, RequestBody::EditKeyboardSetup { .. });
        if self.awaited.as_ref() == Some(request) {
            self.awaited = None;
        }
        let error = match reply {
            ReplyBody::KeyboardSetup(details) => {
                if self.awaited.is_none() && Self::key(details.program.as_deref()) == Self::key(self.program.as_deref())
                {
                    self.marks
                        .entry(Self::key(details.program.as_deref()))
                        .or_insert_with(|| details.setup.clone());
                    self.details = Some(*details);
                    self.error.clear();
                    self.settle();
                }
                return Next::Nothing;
            }
            ReplyBody::Error { message } => message,
            other => format!("unexpected reply: {other:?}"),
        };
        if change {
            return Next::Refused(error);
        }
        // Its game was removed elsewhere.
        if self.program.take().is_some() {
            self.details = None;
            return Next::Read;
        }
        self.details = None;
        self.error = error;
        Next::Nothing
    }

    /// Chosen things that no longer exist.
    fn settle(&mut self) {
        let pages = self.screen().pages.len();
        if self.page >= pages {
            self.page = pages.saturating_sub(1);
            self.source = None;
        }
    }

    /// The game whose setup is shown; `None`: every day.
    pub fn program(&self) -> Option<&str> {
        self.program.as_deref()
    }

    /// Another setup is shown: that of a game, or ("") the everyday one.
    pub fn show_program(&mut self, program: &str) {
        self.program = (!program.is_empty()).then(|| program.to_owned());
        self.details = None;
        self.awaited = None;
        self.page = 0;
        self.source = None;
    }

    fn edit(&mut self, edit: SetupEdit) -> Option<RequestBody> {
        let details = self.details.as_ref()?;
        let request = RequestBody::EditKeyboardSetup {
            device: details.device.clone(),
            program: details.program.clone(),
            over: Some(details.version),
            edit,
        };
        self.awaited = Some(request.clone());
        Some(request)
    }

    fn set(&mut self, part: Part) -> Option<RequestBody> {
        let details = self.details.as_mut()?;
        let before = details.setup.clone();
        details.setup.set(part.clone());
        if details.setup == before {
            return None;
        }
        self.settle();
        self.edit(SetupEdit::Set { part })
    }

    pub fn add_game(&mut self, program: &str) -> Option<RequestBody> {
        let program = program.trim();
        if program.is_empty() {
            return None;
        }
        let program = if program.contains('.') {
            program.to_owned()
        } else {
            format!("{program}.exe")
        };
        let request = self.edit(SetupEdit::AddGame {
            name: game_name(&program),
            program: program.clone(),
        });
        self.program = Some(program);
        self.page = 0;
        self.source = None;
        request
    }

    pub fn remove_game(&mut self) -> Option<RequestBody> {
        let program = self.program.clone()?;
        let request = self.edit(SetupEdit::RemoveGame {
            program: program.clone(),
        });
        self.marks.remove(&Self::key(Some(&program)));
        self.program = None;
        self.page = 0;
        self.source = None;
        request
    }

    pub fn connect_game(&mut self) -> Option<RequestBody> {
        let program = self.program.clone()?;
        self.edit(SetupEdit::ConnectGame { program })
    }

    /// The setup shown as it was when the page opened. Several requests: one per part changed.
    pub fn undo(&mut self) -> Vec<RequestBody> {
        let Some(mark) = self.marks.get(&Self::key(self.program.as_deref())).cloned() else {
            return Vec::new();
        };
        self.source = None;
        [
            Part::Touch { touch: mark.touch },
            Part::Shortcuts {
                shortcuts: mark.shortcuts,
            },
            Part::Screen { screen: mark.screen },
            Part::Light { light: mark.light },
        ]
        .into_iter()
        .filter_map(|part| self.set(part))
        .collect()
    }

    /// The setup shown goes in profile `profile` (1 to 5) of the keyboard's own memory, named
    /// after its game.
    pub fn store(&mut self, profile: i32, name: &str) -> Option<RequestBody> {
        let profile = u8::try_from(profile).ok()?;
        let name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
        self.edit(SetupEdit::Store { profile, name })
    }

    /// One of the keyboard's own profiles becomes the setup shown.
    pub fn import_stored(&mut self, profile: i32) -> Option<RequestBody> {
        let profile = u8::try_from(profile).ok()?;
        self.edit(SetupEdit::ImportStored { profile })
    }

    /// That profile back as it was before Rigsapp first wrote in the keyboard.
    pub fn restore_stored(&mut self, profile: i32) -> Option<RequestBody> {
        let profile = u8::try_from(profile).ok()?;
        self.edit(SetupEdit::RestoreStored { profile })
    }

    /// The names of the profiles in the keyboard's own memory.
    pub fn stored(&self) -> Vec<SharedString> {
        let details = self.details.iter();
        details
            .flat_map(|details| &details.stored.names)
            .map(SharedString::from)
            .collect()
    }

    /// The keys that have the PC do something: what becomes of them once the setup shown is in
    /// the keyboard's own memory. Those it plays by itself first.
    pub fn kept_keys(&self, names: &Names) -> Vec<KeptKey> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        let mut keys: Vec<&PcKey> = details.stored.pc_keys.iter().collect();
        keys.sort_by_key(|one| one.needs.is_some());
        let row = |one: &PcKey| KeptKey {
            name: names.key(&one.key).into(),
            action: one.name.as_str().into(),
            needs: match one.needs {
                None => "",
                Some(Needs::Pc) => "pc",
                Some(Needs::Layer) => "layer",
                Some(Needs::Release) => "release",
                Some(Needs::Mouse) => "mouse",
                Some(Needs::Media) => "media",
                Some(Needs::Room) => "room",
                Some(Needs::Unknown) => "unknown",
            }
            .into(),
        };
        keys.into_iter().map(row).collect()
    }

    /// The part of the tab shown is no longer set here: the everyday one applies in a game,
    /// what the keyboard does by itself every day.
    pub fn unset(&mut self) -> Option<RequestBody> {
        self.source = None;
        match self.tab {
            Tab::Colours => self.set(Part::Light { light: None }),
            Tab::Depth => self.set(Part::Touch { touch: None }),
            Tab::Shortcuts => self.set(Part::Shortcuts { shortcuts: None }),
            Tab::Screen => self.set(Part::Screen { screen: None }),
            Tab::Memory | Tab::Stored | Tab::Windows => None,
        }
    }

    // What applies now: what is set here, or what is under it.

    fn touch(&self) -> Touch {
        self.details
            .as_ref()
            .and_then(|details| details.setup.touch.clone().or_else(|| details.under.touch.clone()))
            .unwrap_or_default()
    }

    fn shortcuts(&self) -> Shortcuts {
        self.details
            .as_ref()
            .and_then(|details| {
                details
                    .setup
                    .shortcuts
                    .clone()
                    .or_else(|| details.under.shortcuts.clone())
            })
            .unwrap_or_default()
    }

    fn screen(&self) -> Screen {
        self.details
            .as_ref()
            .and_then(|details| details.setup.screen.clone().or_else(|| details.under.screen.clone()))
            .unwrap_or_default()
    }

    /// The game shown; `None`: every day.
    pub fn program_shown(&self) -> Option<&str> {
        self.program.as_deref()
    }

    /// A game is shown, not every day.
    pub fn in_game(&self) -> bool {
        self.program.is_some()
    }

    /// The lighting of the game shown, if it has its own.
    pub fn light(&self) -> Option<&Light> {
        self.details.as_ref()?.setup.light.as_ref()
    }

    pub fn set_light(&mut self, light: Light) -> Option<RequestBody> {
        self.in_game().then(|| self.set(Part::Light { light: Some(light) }))?
    }

    /// The keys chosen that have a depth; none chosen: every one that has.
    fn deep(&self, chosen: &Chosen) -> Vec<String> {
        self.details
            .iter()
            .flat_map(|details| &details.depth_keys)
            .filter(|key| chosen.is_empty() || chosen.contains(*key))
            .cloned()
            .collect()
    }

    // Depths.

    fn change_depth(&mut self, keys: &[String], change: impl Fn(&mut Depth)) -> Option<RequestBody> {
        let all = self.details.as_ref()?.depth_keys.clone();
        if keys.is_empty() {
            return None;
        }
        let mut touch = self.touch();
        touch.change(&all, keys, change);
        self.set(Part::Touch { touch: Some(touch) })
    }

    pub fn set_press(&mut self, chosen: &Chosen, tenths: u8) -> Option<RequestBody> {
        self.change_depth(&self.deep(chosen), |depth| {
            depth.press = tenths;
        })
    }

    /// How the keys feel, at once: where they act, and Rapid Trigger (`None`: off).
    pub fn set_feel(&mut self, chosen: &Chosen, press: u8, rapid: Option<u8>) -> Option<RequestBody> {
        self.change_depth(&self.deep(chosen), |depth| (depth.press, depth.rapid) = (press, rapid))
    }

    /// `None`: Rapid Trigger off.
    pub fn set_rapid(&mut self, chosen: &Chosen, tenths: Option<u8>) -> Option<RequestBody> {
        self.change_depth(&self.deep(chosen), |depth| depth.rapid = tenths)
    }

    /// Where the second action happens; 0: at the usual depth under the first; `None`: none.
    pub fn set_second(&mut self, chosen: &Chosen, tenths: Option<u8>) -> Option<RequestBody> {
        self.change_depth(&self.deep(chosen), |depth| {
            depth.second = tenths.map(|tenths| match tenths {
                0 => depth.press.saturating_add(SECOND_STEP).min(MAX_DEPTH),
                tenths => tenths,
            });
        })
    }

    fn change_pairs(&mut self, change: impl FnOnce(&mut Touch)) -> Option<RequestBody> {
        self.details.as_ref()?;
        let mut touch = self.touch();
        change(&mut touch);
        self.set(Part::Touch { touch: Some(touch) })
    }

    pub fn set_tap(&mut self, on: bool) -> Option<RequestBody> {
        self.change_pairs(|touch| touch.tap = on)
    }

    /// The two keys chosen that a new pair could be made of.
    fn new_pair(&self, chosen: &Chosen) -> Option<(String, String)> {
        let keys = self.deep(chosen);
        let [first, second] = &keys[..] else { return None };
        let pairs = self.touch().pairs;
        let known = pairs
            .iter()
            .any(|pair| [&pair.first, &pair.second].iter().all(|key| keys.contains(key)));
        (chosen.len() == 2 && !known && pairs.len() < MAX_PAIRS).then(|| (first.clone(), second.clone()))
    }

    pub fn add_pair(&mut self, chosen: &Chosen) -> Option<RequestBody> {
        let (first, second) = self.new_pair(chosen)?;
        self.change_pairs(|touch| {
            touch.tap = true;
            touch.pairs.push(Pair {
                first,
                second,
                mode: 0,
                both: false,
            });
        })
    }

    pub fn remove_pair(&mut self, index: usize) -> Option<RequestBody> {
        self.change_pairs(|touch| {
            if index < touch.pairs.len() {
                touch.pairs.remove(index);
            }
            touch.tap &= !touch.pairs.is_empty();
        })
    }

    pub fn change_pair(&mut self, index: usize, change: impl FnOnce(&mut Pair)) -> Option<RequestBody> {
        self.change_pairs(|touch| {
            if let Some(pair) = touch.pairs.get_mut(index) {
                change(pair);
                pair.mode = pair.mode.min(MAX_TAP_MODE);
            }
        })
    }

    // What the keys do.

    pub fn show_layer(&mut self, layer: i32) {
        self.layer = usize::try_from(layer).unwrap_or(0).min(LAYERS.len() - 1);
    }

    /// The keys that no longer do their own work, by their id.
    pub fn given(&self) -> Vec<String> {
        let shortcuts = self.shortcuts();
        let changed = shortcuts.layer(Layer::Normal).keys().cloned();
        changed.chain(shortcuts.fn_key.clone()).collect()
    }

    fn layer(&self) -> Layer {
        LAYERS[self.layer]
    }

    /// The keys chosen that can have an action on the layer shown.
    fn actionable(&self, chosen: &Chosen) -> Vec<String> {
        if self.layer() == Layer::Second {
            return if chosen.is_empty() {
                Vec::new()
            } else {
                self.deep(chosen)
            };
        }
        self.details
            .iter()
            .flat_map(|details| &details.keys)
            .filter(|key| chosen.contains(*key))
            .cloned()
            .collect()
    }

    /// The shortcuts a change starts from. Every day, the keyboard's own Fn key is not taken
    /// for one the user chose.
    fn own_shortcuts(&self) -> Option<Shortcuts> {
        let details = self.details.as_ref()?;
        let under = details.program.as_ref().and_then(|_| details.under.shortcuts.clone());
        Some(details.setup.shortcuts.clone().or(under).unwrap_or_default())
    }

    /// `None`: each key does what it always did. A second action gives its key a second depth
    /// if it has none: two requests then.
    pub fn set_action(&mut self, chosen: &Chosen, action: Option<&KeyAction>) -> Vec<RequestBody> {
        let keys = self.actionable(chosen);
        self.set_action_of(&keys, action)
    }

    pub fn set_action_of(&mut self, keys: &[String], action: Option<&KeyAction>) -> Vec<RequestBody> {
        let layer = self.layer();
        let Some(mut shortcuts) = self.own_shortcuts() else {
            return Vec::new();
        };
        let actions = shortcuts.layer_mut(layer);
        for key in keys {
            match action {
                Some(action) => actions.insert(key.clone(), action.clone()),
                None => actions.remove(key),
            };
        }
        let mut requests: Vec<RequestBody> = self
            .set(Part::Shortcuts {
                shortcuts: Some(shortcuts),
            })
            .into_iter()
            .collect();
        if layer == Layer::Second && action.is_some() {
            requests.extend(self.change_depth(keys, |depth| {
                let usual = depth.press.saturating_add(SECOND_STEP).min(MAX_DEPTH);
                depth.second.get_or_insert(usual);
            }));
        }
        requests
    }

    /// The key chosen opens the Fn layer.
    pub fn set_fn_key(&mut self, chosen: &Chosen) -> Option<RequestBody> {
        let key = self.fn_candidate(chosen)?;
        let mut shortcuts = self.own_shortcuts()?;
        shortcuts.fn_key = Some(key);
        self.set(Part::Shortcuts {
            shortcuts: Some(shortcuts),
        })
    }

    /// The key that opens the Fn layer: the keyboard's own while nobody chose another.
    fn fn_key(&self) -> Option<String> {
        self.shortcuts()
            .fn_key
            .or_else(|| self.details.as_ref()?.under.shortcuts.as_ref()?.fn_key.clone())
    }

    fn fn_candidate(&self, chosen: &Chosen) -> Option<String> {
        let keys = self.actionable(chosen);
        let [key] = &keys[..] else { return None };
        (chosen.len() == 1 && self.fn_key().as_ref() != Some(key)).then(|| key.clone())
    }

    // The screen.

    fn change_screen(&mut self, change: impl FnOnce(&mut Screen)) -> Option<RequestBody> {
        self.details.as_ref()?;
        let mut screen = self.screen();
        change(&mut screen);
        self.set(Part::Screen { screen: Some(screen) })
    }

    pub fn set_stay(&mut self, seconds: u16) -> Option<RequestBody> {
        self.change_screen(|screen| screen.stay = seconds.clamp(*screen::STAY.start(), *screen::STAY.end()))
    }

    pub fn show_page(&mut self, index: usize) {
        if index != self.page {
            self.page = index;
            self.source = None;
            self.settle();
        }
    }

    pub fn add_page(&mut self, kind: &str) -> Option<RequestBody> {
        let page = match kind {
            "clock" => Page::Clock {
                seconds: false,
                date: true,
            },
            "text" => Page::Text { text: String::new() },
            "picture" => Page::Picture {
                picture: Picture(Box::default()),
            },
            "system" => Page::System,
            "music" => Page::Music,
            "batteries" => Page::Batteries,
            "game" => Page::Game,
            _ => return None,
        };
        let pages = self.screen().pages.len();
        if pages >= MAX_PAGES {
            return None;
        }
        let request = self.change_screen(|screen| screen.pages.push(page));
        self.show_page(pages);
        request
    }

    pub fn shows_games(&self) -> bool {
        self.screen().pages.contains(&Page::Game)
    }

    /// The page of the matches, added if there is none.
    pub fn show_games(&mut self) -> Option<RequestBody> {
        match self.screen().pages.iter().position(|page| *page == Page::Game) {
            Some(index) => {
                self.show_page(index);
                None
            }
            None => self.add_page("game"),
        }
    }

    /// What the screen can show, and its first page of each kind (-1: none).
    pub fn kinds(&self) -> Vec<ScreenKind> {
        let pages = self.screen().pages;
        KINDS
            .iter()
            .map(|&kind| ScreenKind {
                kind: kind.into(),
                page: pages
                    .iter()
                    .position(|page| kind_of(page) == kind)
                    .and_then(|index| i32::try_from(index).ok())
                    .unwrap_or(-1),
            })
            .collect()
    }

    /// The screen shows this too, or no longer (every page of that kind goes).
    pub fn set_kind(&mut self, kind: &str, on: bool) -> Option<RequestBody> {
        if on {
            return self.add_page(kind);
        }
        self.source = None;
        self.change_screen(|screen| screen.pages.retain(|page| kind_of(page) != kind))
    }

    pub fn remove_page(&mut self) -> Option<RequestBody> {
        let page = self.page;
        self.source = None;
        self.change_screen(|screen| {
            if page < screen.pages.len() {
                screen.pages.remove(page);
            }
        })
    }

    /// The page chosen goes one place earlier or later.
    pub fn move_page(&mut self, later: bool) -> Option<RequestBody> {
        let from = self.page;
        let to = if later { from + 1 } else { from.checked_sub(1)? };
        if to >= self.screen().pages.len() {
            return None;
        }
        let request = self.change_screen(|screen| screen.pages.swap(from, to));
        // The picture it was made from goes with it.
        self.page = to;
        request
    }

    fn change_page(&mut self, change: impl FnOnce(&mut Page)) -> Option<RequestBody> {
        let page = self.page;
        self.change_screen(|screen| {
            if let Some(page) = screen.pages.get_mut(page) {
                change(page);
            }
        })
    }

    pub fn set_text(&mut self, words: &str) -> Option<RequestBody> {
        self.change_page(|page| {
            if let Page::Text { text } = page {
                *text = words.chars().take(MAX_TEXT).collect();
            }
        })
    }

    pub fn set_clock(&mut self, with_seconds: bool, with_date: bool) -> Option<RequestBody> {
        self.change_page(|page| {
            if let Page::Clock { seconds, date } = page {
                (*seconds, *date) = (with_seconds, with_date);
            }
        })
    }

    /// A picture opened for the page chosen.
    pub fn set_picture(&mut self, pixels: &SharedPixelBuffer<Rgba8Pixel>) -> Option<RequestBody> {
        self.source = Some(grey_of(pixels));
        self.draw_source()
    }

    /// How the picture opened becomes points; `None`: greys made of scattered points.
    pub fn set_threshold(&mut self, threshold: Option<u8>) -> Option<RequestBody> {
        self.source.as_mut()?.threshold = threshold;
        self.draw_source()
    }

    /// An animation opened for the page chosen. As many of its pictures as the screen's
    /// animations may still have are kept, spread over its whole length.
    pub fn set_animation(&mut self, frames: Vec<gif::Frame>) -> Option<RequestBody> {
        let page = self.page;
        let others = self
            .screen()
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, other)| match other {
                Page::Animation { frames } if index != page => frames.len(),
                _ => 0,
            });
        let room = MAX_FRAMES.saturating_sub(others.sum());
        self.source = Some(Source {
            frames: thinned(frames, room.max(1)),
            threshold: None,
            inverted: false,
        });
        self.draw_source()
    }

    fn draw_source(&mut self) -> Option<RequestBody> {
        let source = self.source.as_ref()?;
        let mut frames: Vec<Frame> = source
            .frames
            .iter()
            .map(|frame| Frame {
                picture: Picture(Box::new(from_grey(
                    &frame.grey,
                    frame.width,
                    frame.height,
                    source.threshold,
                    source.inverted,
                ))),
                ms: u16::try_from(frame.ms)
                    .unwrap_or(u16::MAX)
                    .clamp(*FRAME_MS.start(), *FRAME_MS.end()),
            })
            .collect();
        self.change_page(|page| {
            if let Page::Picture { .. } | Page::Animation { .. } = page {
                *page = if frames.len() > 1 {
                    Page::Animation { frames }
                } else {
                    let picture = frames.pop().map(|frame| frame.picture);
                    Page::Picture {
                        picture: picture.unwrap_or_else(|| Picture(Box::default())),
                    }
                };
            }
        })
    }

    /// Changes the picture, or each one of an animation.
    fn change_picture(&mut self, change: impl Fn(&mut Canvas)) -> Option<RequestBody> {
        self.change_page(|page| match page {
            Page::Picture { picture } => change(&mut picture.0),
            Page::Animation { frames } => frames.iter_mut().for_each(|frame| change(&mut frame.picture.0)),
            _ => {}
        })
    }

    pub fn invert(&mut self) -> Option<RequestBody> {
        if let Some(source) = &mut self.source {
            source.inverted = !source.inverted;
            return self.draw_source();
        }
        self.change_picture(|picture| *picture = Canvas::from_bytes(picture.bytes().map(|byte| !byte)))
    }

    pub fn erase(&mut self) -> Option<RequestBody> {
        self.source = None;
        self.change_page(|page| {
            if let Page::Picture { .. } | Page::Animation { .. } = page {
                *page = Page::Picture {
                    picture: Picture(Box::default()),
                };
            }
        })
    }

    /// A stroke of the pointer on the picture, in points of the screen.
    pub fn paint(&mut self, from: (i32, i32), to: (i32, i32), on: bool) -> Option<RequestBody> {
        // The picture opened no longer is what the page shows.
        self.source = None;
        let steps = (to.0 - from.0).abs().max((to.1 - from.1).abs()).min(512);
        self.change_picture(|picture| {
            for step in 0..=steps {
                let along = |start: i32, end: i32| start + (end - start) * step / steps.max(1);
                picture.set(along(from.0, to.0), along(from.1, to.1), on);
            }
        })
    }

    // What the page shows.

    pub fn card(&self, tuned: bool, chosen: &Chosen, names: &Names) -> SetupCard {
        let mut card = SetupCard {
            tuned,
            error: self.error.as_str().into(),
            program: self.program.as_deref().unwrap_or_default().into(),
            layer: i32::try_from(self.layer).unwrap_or(0),
            page: -1,
            live: -1,
            ..SetupCard::default()
        };
        let Some(details) = &self.details else {
            return card;
        };
        card.read = true;
        card.problem = details.problem.as_deref().unwrap_or_default().into();
        card.game = details
            .program
            .as_ref()
            .and_then(|program| {
                details
                    .games
                    .iter()
                    .find(|game| game.program.eq_ignore_ascii_case(program))
            })
            .map(|game| game.name.as_str())
            .unwrap_or_default()
            .into();
        card.part_set = match self.tab {
            Tab::Colours => details.setup.light.is_some(),
            Tab::Depth => details.setup.touch.is_some(),
            Tab::Shortcuts => details.setup.shortcuts.is_some(),
            Tab::Screen => details.setup.screen.is_some(),
            Tab::Memory | Tab::Stored | Tab::Windows => false,
        };
        card.can_undo = self
            .marks
            .get(&Self::key(details.program.as_deref()))
            .is_some_and(|mark| *mark != details.setup);
        card.live = details.live.map_or(-1, i32::from);

        let stored = &details.stored;
        card.restorable = stored.restorable;
        card.writing = stored.writing.map_or(0, i32::from);
        if let Some(last) = &stored.last {
            card.last_profile = last.profile.into();
            card.last_error = last.error.as_deref().unwrap_or_default().into();
            card.last_write = match (&last.error, last.restored) {
                (Some(_), _) => "failed",
                (None, true) => "restored",
                (None, false) => "stored",
            }
            .into();
        }
        let still = |page: &Page| matches!(page, Page::Text { .. } | Page::Picture { .. });
        card.live_pages = !self.screen().pages.iter().all(still);

        let touch = self.touch();
        let deep = self.deep(chosen);
        let depths: Vec<Depth> = deep.iter().map(|key| touch.depth(key)).collect();
        let depth = depths.first().copied().unwrap_or(touch.every);
        card.deep = i32::try_from(deep.len()).unwrap_or(i32::MAX);
        card.mixed = depths.iter().any(|other| *other != depth);
        card.press = millimetres(depth.press);
        card.rapid = depth.rapid.map_or(0.0, millimetres);
        card.second = depth.second.map_or(0.0, millimetres);
        card.tap = touch.tap;
        card.every = millimetres(touch.every.press);
        card.differs = !touch.keys.is_empty();
        card.new_pair = self
            .new_pair(chosen)
            .map(|(first, second)| format!("{} + {}", names.key(&first), names.key(&second)))
            .unwrap_or_default()
            .into();

        let shortcuts = self.shortcuts();
        let changes: usize = LAYERS.iter().map(|&layer| shortcuts.layer(layer).len()).sum();
        card.changes = i32::try_from(changes).unwrap_or(i32::MAX);
        let actionable = self.actionable(chosen);
        card.actionable = i32::try_from(actionable.len()).unwrap_or(i32::MAX);
        card.key_name = match &actionable[..] {
            [key] => names.key(key).into(),
            _ => SharedString::default(),
        };
        let actions = shortcuts.layer(self.layer());
        let first = actionable.first().and_then(|key| actions.get(key));
        card.action = if actionable.iter().all(|key| actions.get(key) == first) {
            action_row(first, names)
        } else {
            action("several", 0, 0, "", "")
        };
        card.fn_key = self.fn_key().map(|key| names.key(&key)).unwrap_or_default().into();
        card.fn_possible = self.layer() == Layer::Normal && self.fn_candidate(chosen).is_some();

        let screen = self.screen();
        card.stay = i32::from(screen.stay);
        if screen.pages.get(self.page).is_some() {
            card.page = i32::try_from(self.page).unwrap_or(-1);
        }
        card.full = screen.pages.len() >= MAX_PAGES;
        card.shows = i32::try_from(screen.pages.len()).unwrap_or(i32::MAX);
        let mut kinds = screen.pages.iter().map(kind_of);
        let first = kinds.next().unwrap_or_default();
        card.first_page = first.into();
        card.second_page = kinds.find(|kind| *kind != first).unwrap_or_default().into();
        card.adjustable = self.source.is_some();
        card.threshold = self
            .source
            .as_ref()
            .and_then(|source| source.threshold)
            .map_or(-1, i32::from);
        card
    }

    /// The setups: every day (its name is the page's business), then each game.
    pub fn choices(&self) -> Vec<SetupChoice> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        let in_use = |program: &str| {
            details
                .in_use
                .as_deref()
                .unwrap_or_default()
                .eq_ignore_ascii_case(program)
        };
        std::iter::once(SetupChoice {
            program: SharedString::default(),
            name: SharedString::default(),
            in_use: in_use(""),
        })
        .chain(details.games.iter().map(|game| SetupChoice {
            program: game.program.as_str().into(),
            name: game.name.as_str().into(),
            in_use: in_use(&game.program),
        }))
        .collect()
    }

    /// The programs in front lately, to choose a game among.
    pub fn recent(&self) -> Vec<SetupChoice> {
        self.details
            .iter()
            .flat_map(|details| &details.recent)
            .map(|program| SetupChoice {
                program: program.as_str().into(),
                name: game_name(program).into(),
                in_use: false,
            })
            .collect()
    }

    pub fn pairs(&self, names: &Names) -> Vec<TapPair> {
        self.touch()
            .pairs
            .iter()
            .map(|pair| TapPair {
                first: names.key(&pair.first).into(),
                second: names.key(&pair.second).into(),
                mode: i32::from(pair.mode),
                both: pair.both,
            })
            .collect()
    }

    /// What the layer shown changes, key by key.
    pub fn shortcut_rows(&self, names: &Names) -> Vec<KeyShortcut> {
        self.shortcuts()
            .layer(self.layer())
            .iter()
            .map(|(key, action)| KeyShortcut {
                key: key.as_str().into(),
                name: names.key(key).into(),
                action: action_row(Some(action), names),
            })
            .collect()
    }

    pub fn pages(&self, facts: &Facts) -> Vec<ScreenPage> {
        self.screen()
            .pages
            .iter()
            .map(|page| {
                let mut row = ScreenPage {
                    kind: kind_of(page).into(),
                    picture: image_of(&page.draw(facts)),
                    ..ScreenPage::default()
                };
                match page {
                    Page::Clock { seconds, date } => (row.seconds, row.date) = (*seconds, *date),
                    Page::Text { text } => row.text = text.as_str().into(),
                    Page::Animation { .. } => row.moving = true,
                    _ => {}
                }
                row
            })
            .collect()
    }

    /// The pictures of the page chosen when it is an animation, with how long each stays.
    pub fn animation(&self) -> Vec<Frame> {
        match self.screen().pages.into_iter().nth(self.page) {
            Some(Page::Animation { frames }) => frames,
            _ => Vec::new(),
        }
    }

    /// The keys as the tab shows them: how deep each acts, or which ones do something else.
    pub fn mark_keys(&self, caps: &mut [KeyCap], names: &Names) {
        let Some(details) = &self.details else { return };
        let touch = self.touch();
        let shortcuts = self.shortcuts();
        let actions = shortcuts.layer(self.layer());
        for cap in caps {
            let key = cap.key.as_str();
            (cap.lit, cap.dark_text) = (false, false);
            if self.tab == Tab::Depth {
                if !details.depth_keys.iter().any(|deep| deep == key) {
                    continue;
                }
                let depth = touch.depth(key);
                cap.hue = depth_hue(millimetres(depth.press));
                // All alike: the page says it once.
                if !touch.keys.is_empty() {
                    cap.note = depth_note(depth, names.french).into();
                }
            } else if self.tab == Tab::Shortcuts {
                if let Some(action) = actions.get(key) {
                    cap.note = action_note(action, names);
                    cap.hue = action_hue(action, names);
                }
                if shortcuts.fn_key.as_deref() == Some(key) && self.layer() != Layer::Second {
                    cap.note = "Fn".into();
                    cap.hue = KIND_DEVICE;
                }
            }
        }
    }
}

/// What the page calls the keys.
pub struct Names<'a> {
    /// By their id in the device base.
    pub keys: &'a HashMap<String, String>,
    /// By their HID usage, on the user's layout: what a key sends.
    pub usages: &'a KeyNames,
    /// What the shortcuts of the user's actions stand for.
    pub library: &'a LibraryView,
    pub french: bool,
}

impl Names<'_> {
    pub fn key(&self, id: &str) -> String {
        self.keys.get(id).cloned().unwrap_or_else(|| id.to_owned())
    }
}

/// What the screen can show, in the page's order.
const KINDS: [&str; 7] = ["clock", "music", "batteries", "system", "game", "text", "picture"];

fn kind_of(page: &Page) -> &'static str {
    match page {
        Page::Clock { .. } => "clock",
        Page::Text { .. } => "text",
        Page::Picture { .. } | Page::Animation { .. } => "picture",
        Page::System => "system",
        Page::Music => "music",
        Page::Batteries => "batteries",
        Page::Game => "game",
    }
}

/// What a changed key does, in a few characters for its keycap; "•" when they are not enough.
fn action_note(action: &KeyAction, names: &Names) -> SharedString {
    let pick = |english: &'static str, french: &'static str| if names.french { french } else { english };
    let known = match action {
        KeyAction::Nothing => pick("None", "Rien"),
        KeyAction::Media { usage: 205 } => "Pause",
        KeyAction::Media { usage: 181 } => pick("Next", "Suivant"),
        KeyAction::Media { usage: 182 } => pick("Back", "Précéd."),
        KeyAction::Media { usage: 183 } => "Stop",
        KeyAction::Media { usage: 226 } => pick("Mute", "Muet"),
        KeyAction::Media { usage: 233 } => "Vol +",
        KeyAction::Media { usage: 234 } => "Vol −",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let text = action_row(Some(action), names).text;
    if text.is_empty() || text.chars().count() > 7 {
        "•".into()
    } else {
        text
    }
}

fn millimetres(tenths: u8) -> f32 {
    f32::from(tenths) / 10.0
}

pub fn tenths(millimetres: f32) -> u8 {
    (millimetres * 10.0).round().clamp(0.0, f32::from(MAX_DEPTH)) as u8
}

// The colours of `Theme` (theme.slint) for the kinds of action, the same on the drawings.
const KIND_CLICK: Color = Color::from_rgb_u8(0x5E, 0xB1, 0xFF);
const KIND_KEY: Color = Color::from_rgb_u8(0x63, 0xD1, 0x8F);
const KIND_MEDIA: Color = Color::from_rgb_u8(0xFF, 0x7E, 0xB6);
const KIND_DEVICE: Color = Color::from_rgb_u8(0xFF, 0x9F, 0x4D);
const KIND_WEB: Color = Color::from_rgb_u8(0x45, 0xD3, 0xE0);
const KIND_PC: Color = Color::from_rgb_u8(0xFF, 0xD2, 0x57);
const KIND_NONE: Color = Color::from_rgb_u8(0x75, 0x78, 0x7B);
const WARM: Color = Color::from_rgb_u8(0xF6, 0x6D, 0x67);

/// The colour of what a key does, as `MouseText.action-hue` gives it.
fn action_hue(action: &KeyAction, names: &Names) -> Color {
    let row = action_row(Some(action), names);
    match row.kind.as_str() {
        "mouse" => KIND_CLICK,
        "key" => KIND_KEY,
        "media" if row.code == 387 || row.code < 300 => KIND_MEDIA,
        "media" => KIND_WEB,
        "special" => KIND_DEVICE,
        "pc" => KIND_PC,
        _ => KIND_NONE,
    }
}

/// A key that answers barely touched is warm, one pushed all the way blue, as
/// `SetupEditor.depth-hue` gives it.
pub fn depth_hue(millimetres: f32) -> Color {
    match millimetres {
        depth if depth < 0.3 => WARM,
        depth if depth < 0.8 => KIND_DEVICE,
        depth if depth < 1.5 => KIND_PC,
        depth if depth < 2.5 => KIND_KEY,
        _ => KIND_CLICK,
    }
}

/// "1.8", then "R" with Rapid Trigger and "2" with a second action.
fn depth_note(depth: Depth, french: bool) -> String {
    let point = if french { ',' } else { '.' };
    let mut note = format!("{}{point}{}", depth.press / 10, depth.press % 10);
    if depth.rapid.is_some() {
        note.push_str(" R");
    }
    if depth.second.is_some() {
        note.push_str(" 2");
    }
    note
}

pub fn action(kind: &str, code: i32, modifiers: i32, name: &str, text: &str) -> MouseAction {
    MouseAction {
        kind: kind.into(),
        code,
        modifiers,
        name: name.into(),
        text: text.into(),
    }
}

/// As the mouse page writes an action; `None`: the key's own.
fn action_row(of: Option<&KeyAction>, names: &Names) -> MouseAction {
    if let Some(KeyAction::Keys { usages }) = of
        && let Some(name) = names.library.action_of_keys(usages)
    {
        return action("pc", 0, 0, name, name);
    }
    let names = names.usages;
    match of {
        None => action("own", 0, 0, "", ""),
        Some(KeyAction::Nothing) => action("disabled", 0, 0, "", ""),
        Some(KeyAction::Keys { usages }) => {
            let bits = usages.iter().filter_map(|usage| modifier_bit(*usage));
            let modifiers = bits.fold(0, |all, bit| all | bit);
            let mut others = usages.iter().filter(|usage| modifier_bit(**usage).is_none());
            // Modifiers alone: the last one is the key.
            let key = others.next().or(usages.last()).copied().unwrap_or(0);
            let mut text = names.text(key, modifiers);
            for other in others {
                text.push('+');
                text.push_str(&names.name(*other));
            }
            action("key", i32::from(key), i32::from(modifiers), "", &text)
        }
        Some(KeyAction::Media { usage }) => action("media", i32::from(*usage), 0, "", ""),
        Some(KeyAction::Click { button }) => action("mouse", 1 << (button.saturating_sub(1)).min(30), 0, "", ""),
        Some(KeyAction::Scroll { to }) => action(
            "special",
            0,
            0,
            match to {
                Wheel::Up => "wheel-up",
                Wheel::Down => "wheel-down",
                Wheel::Left => "wheel-left",
                Wheel::Right => "wheel-right",
            },
            "",
        ),
    }
}

/// A key with the modifiers held (HID bits), as a keyboard key sends them.
pub fn keys_action(usage: u8, modifiers: u8) -> KeyAction {
    let own = modifier_bit(usage).unwrap_or(0);
    let mut usages: Vec<u8> = (0..8u8)
        .filter(|bit| (modifiers & !own) & (1 << bit) != 0)
        .map(|bit| 0xE0 + bit)
        .take(MAX_TOGETHER - 1)
        .collect();
    usages.push(usage);
    KeyAction::Keys { usages }
}

/// What the page asks for, by its kind, as [`MouseAction`] names it.
pub fn action_of(kind: &str, code: i32, modifiers: i32, name: &str) -> Option<KeyAction> {
    Some(match (kind, name) {
        ("disabled", _) => KeyAction::Nothing,
        ("key", _) => keys_action(u8::try_from(code).ok()?, u8::try_from(modifiers).ok()?),
        ("media", _) => KeyAction::Media {
            usage: u16::try_from(code).ok()?,
        },
        ("mouse", _) if code > 0 => KeyAction::Click {
            button: u8::try_from(code.trailing_zeros() + 1).ok()?,
        },
        ("special", "wheel-up") => KeyAction::Scroll { to: Wheel::Up },
        ("special", "wheel-down") => KeyAction::Scroll { to: Wheel::Down },
        ("special", "wheel-left") => KeyAction::Scroll { to: Wheel::Left },
        ("special", "wheel-right") => KeyAction::Scroll { to: Wheel::Right },
        _ => return None,
    })
}

/// What a game is called, from its program: the names of the well-known ones, or the
/// program's without what the engines add to it.
pub fn game_name(program: &str) -> String {
    const KNOWN: [(&str, &str); 14] = [
        ("cs2.exe", "Counter-Strike 2"),
        ("dota2.exe", "Dota 2"),
        ("VALORANT-Win64-Shipping.exe", "VALORANT"),
        ("FortniteClient-Win64-Shipping.exe", "Fortnite"),
        ("r5apex.exe", "Apex Legends"),
        ("r5apex_dx12.exe", "Apex Legends"),
        ("League of Legends.exe", "League of Legends"),
        ("RocketLeague.exe", "Rocket League"),
        ("Overwatch.exe", "Overwatch 2"),
        ("GTA5.exe", "GTA V"),
        ("GTA5_Enhanced.exe", "GTA V"),
        ("RainbowSix.exe", "Rainbow Six Siege"),
        ("Minecraft.Windows.exe", "Minecraft"),
        ("javaw.exe", "Minecraft (Java)"),
    ];
    if let Some((_, name)) = KNOWN.iter().find(|(known, _)| known.eq_ignore_ascii_case(program)) {
        return (*name).to_owned();
    }
    let stem = program
        .len()
        .checked_sub(4)
        .filter(|&end| program.is_char_boundary(end) && program[end..].eq_ignore_ascii_case(".exe"))
        .map_or(program, |end| &program[..end]);
    stem.trim_end_matches("-Shipping").trim_end_matches("-Win64").to_owned()
}

/// A picture in greys, on black where it is see-through, made smaller if it is large.
fn grey_of(pixels: &SharedPixelBuffer<Rgba8Pixel>) -> Source {
    let (width, height) = (pixels.width() as usize, pixels.height() as usize);
    let step = width.div_ceil(SOURCE_WIDTH).max(1);
    let points = pixels.as_slice();
    let (columns, rows) = (width / step, height.div_ceil(step));
    let mut grey = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            let (mut sum, mut count) = (0u32, 0u32);
            for y in row * step..((row + 1) * step).min(height) {
                for point in &points[y * width + column * step..y * width + (column + 1) * step] {
                    let light = 299 * u32::from(point.r) + 587 * u32::from(point.g) + 114 * u32::from(point.b);
                    sum += light / 1000 * u32::from(point.a) / 255;
                    count += 1;
                }
            }
            grey.push(u8::try_from(sum / count.max(1)).unwrap_or(u8::MAX));
        }
    }
    Source {
        frames: vec![gif::Frame {
            grey,
            width: columns,
            height: rows,
            ms: 0,
        }],
        threshold: None,
        inverted: false,
    }
}

/// At most `room` of these pictures, spread over the animation, in the same time: each one kept
/// stays for those left out after it.
fn thinned(frames: Vec<gif::Frame>, room: usize) -> Vec<gif::Frame> {
    // The keyboard is not asked for more pictures a second than it is known to take, either.
    let whole: u32 = frames.iter().map(|frame| frame.ms).sum();
    let most = room.min((whole / u32::from(*FRAME_MS.start())).max(1) as usize);
    if frames.len() <= most {
        return frames;
    }
    let each = f64::from(whole) / most as f64;
    let mut kept: Vec<gif::Frame> = Vec::new();
    let mut time = 0;
    for frame in frames {
        let ms = frame.ms;
        let early = f64::from(time) + 0.5 < each * kept.len() as f64;
        match kept.last_mut() {
            Some(last) if early => last.ms += ms,
            _ => kept.push(frame),
        }
        time += ms;
    }
    kept
}

/// The screen as the window shows it: its points lit in a cold white.
pub fn image_of(canvas: &Canvas) -> Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(screen::WIDTH as u32, screen::HEIGHT as u32);
    for (index, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        *pixel = if canvas.get(index % screen::WIDTH, index / screen::WIDTH) {
            Rgba8Pixel::new(0xE6, 0xF1, 0xFF, 0xFF)
        } else {
            Rgba8Pixel::new(0x07, 0x08, 0x0C, 0xFF)
        };
    }
    Image::from_rgba8(pixels)
}

#[cfg(test)]
mod tests {
    use rigsapp_ipc::{StoreResult, StoredSetups};

    use super::*;

    fn details(program: Option<&str>) -> SetupDetails {
        let keys = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>();
        SetupDetails {
            device: "apex".to_owned(),
            name: "Apex Pro".to_owned(),
            program: program.map(str::to_owned),
            setup: Setup::default(),
            under: Setup {
                light: None,
                touch: Some(Touch {
                    every: Depth {
                        press: 15,
                        ..Depth::default()
                    },
                    ..Touch::default()
                }),
                shortcuts: Some(Shortcuts {
                    fn_key: Some("fn".to_owned()),
                    ..Shortcuts::default()
                }),
                screen: None,
            },
            depth_keys: keys(&["q", "d", "z", "s"]),
            keys: keys(&["q", "d", "z", "s", "f1", "fn"]),
            games: Vec::new(),
            in_use: None,
            live: None,
            recent: keys(&["cs2.exe", "Foo-Win64-Shipping.exe"]),
            problem: None,
            stored: StoredSetups::default(),
            version: 0,
        }
    }

    fn view() -> SetupView {
        let mut view = SetupView::default();
        answer(&mut view, &SetupView::default().read("apex"), details(None));
        view
    }

    fn answer(view: &mut SetupView, request: &RequestBody, details: SetupDetails) {
        let reply = ReplyBody::KeyboardSetup(Box::new(details));
        assert_eq!(view.receive(request, reply), Next::Nothing);
    }

    fn chosen(keys: &[&str]) -> Chosen {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    fn card(view: &SetupView, chosen: &Chosen) -> SetupCard {
        view.card(
            true,
            chosen,
            &Names {
                keys: &HashMap::new(),
                usages: &KeyNames::english(),
                library: &LibraryView::default(),
                french: true,
            },
        )
    }

    #[test]
    fn a_change_starts_from_what_applies_and_undo_takes_it_back() {
        let mut view = view();
        let keys = chosen(&["q", "d", "f1"]);
        let shown = card(&view, &keys);
        assert_eq!((shown.deep, shown.press, shown.can_undo), (2, 1.5, false));
        assert!(view.set_rapid(&keys, Some(2)).is_some());
        let shown = card(&view, &keys);
        assert_eq!((shown.press, shown.rapid, shown.can_undo), (1.5, 0.2, true));
        assert!(card(&view, &chosen(&["q", "z"])).mixed);
        assert!(view.set_rapid(&keys, Some(2)).is_none(), "already so");

        // The user tried a layer, a page…: all of it goes back.
        assert_eq!(view.set_action(&keys, Some(&KeyAction::Nothing)).len(), 1);
        assert_eq!(view.undo().len(), 2);
        assert!(!card(&view, &keys).can_undo);
        assert!(view.undo().is_empty());
    }

    #[test]
    fn an_older_answer_does_not_undo_the_latest_change() {
        let mut view = view();
        let keys = chosen(&["q"]);
        let first = view.set_press(&keys, 10).unwrap();
        let mut answered = details(None);
        answered.setup = view.details.as_ref().unwrap().setup.clone();
        let second = view.set_press(&keys, 4).unwrap();
        answer(&mut view, &first, answered.clone());
        assert_eq!(card(&view, &keys).press, 0.4);
        // About a game left since: not shown either.
        answer(&mut view, &second, details(Some("cs2.exe")));
        assert_eq!(card(&view, &keys).press, 0.4);
        let refused = view.set_press(&keys, 5).unwrap();
        let error = ReplyBody::Error {
            message: "no".to_owned(),
        };
        assert_eq!(view.receive(&refused, error), Next::Refused("no".to_owned()));
        answer(&mut view, &SetupView::default().read("apex"), answered);
        assert_eq!(card(&view, &keys).press, 1.0);
    }

    #[test]
    fn a_second_action_comes_with_its_depth() {
        let mut view = view();
        view.show_layer(2);
        let keys = chosen(&["z", "f1"]);
        assert_eq!(card(&view, &keys).actionable, 1, "F1 has no depth");
        let run = keys_action(0xE1, 0b10);
        assert_eq!(run, KeyAction::Keys { usages: vec![0xE1] });
        assert_eq!(view.set_action(&keys, Some(&run)).len(), 2);
        assert_eq!(view.touch().depth("z").second, Some(27));
        assert_eq!(view.touch().depth("q").second, None);
        assert_eq!(card(&view, &keys).action.kind, "key");
        view.show_layer(0);
        assert_eq!(card(&view, &keys).action.kind, "own");
        // The keyboard's own Fn key is not taken for the user's.
        assert_eq!(view.own_shortcuts().unwrap().fn_key, None);
        assert_eq!(card(&view, &keys).fn_key, "fn");
    }

    #[test]
    fn no_key_chosen_is_the_whole_keyboard() {
        let mut view = view();
        let none = chosen(&[]);
        assert!(card(&view, &none).deep > 2);
        view.set_feel(&none, 4, Some(2)).unwrap();
        let shown = card(&view, &none);
        assert_eq!((shown.press, shown.rapid, shown.mixed), (0.4, 0.2, false));
        assert_eq!(card(&view, &chosen(&["z"])).press, 0.4);
        // What a key does is asked key by key.
        view.show_layer(2);
        assert_eq!(card(&view, &none).actionable, 0);
        assert!(view.new_pair(&none).is_none());
    }

    #[test]
    fn the_screen_shows_what_is_switched_on() {
        let mut view = view();
        let page = |view: &SetupView, kind: &str| view.kinds().iter().find(|row| row.kind == kind).unwrap().page;
        assert!(view.kinds().iter().all(|row| row.page == -1));
        for kind in ["text", "clock", "text"] {
            view.set_kind(kind, true).unwrap();
        }
        assert_eq!((page(&view, "text"), page(&view, "clock")), (0, 1));
        view.set_kind("text", false).unwrap();
        assert_eq!((page(&view, "text"), page(&view, "clock")), (-1, 0));
        assert_eq!(card(&view, &chosen(&[])).page, 0);
    }

    #[test]
    fn pairs_two_keys_once() {
        let mut view = view();
        assert!(view.add_pair(&chosen(&["q"])).is_none());
        assert!(view.add_pair(&chosen(&["q", "f1"])).is_none());
        let both = chosen(&["d", "q"]);
        assert_eq!(card(&view, &both).new_pair, "q + d");
        view.add_pair(&both).unwrap();
        assert!(card(&view, &both).tap && view.add_pair(&both).is_none());
        view.change_pair(0, |pair| pair.mode = 9).unwrap();
        assert_eq!(view.touch().pairs[0].mode, MAX_TAP_MODE);
        view.remove_pair(0).unwrap();
        assert!(!view.touch().tap);
    }

    #[test]
    fn the_pages_of_the_screen_are_added_moved_and_drawn() {
        let mut view = view();
        view.add_page("clock").unwrap();
        view.add_page("picture").unwrap();
        assert_eq!(card(&view, &Chosen::new()).page, 1);
        view.paint((0, 0), (10, 5), true).unwrap();
        let picture = |view: &SetupView, index: usize| match &view.screen().pages[index] {
            Page::Picture { picture } => Canvas::clone(&picture.0),
            other => panic!("{other:?}"),
        };
        assert!(picture(&view, 1).get(0, 0) && picture(&view, 1).get(10, 5));
        view.move_page(false).unwrap();
        assert_eq!(card(&view, &Chosen::new()).page, 0);
        assert!(view.move_page(false).is_none());
        view.invert().unwrap();
        assert!(!picture(&view, 0).get(0, 0) && picture(&view, 0).get(0, 39));
        assert!(!card(&view, &Chosen::new()).adjustable);

        // A picture opened keeps its settings until it is drawn on.
        let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(1280, 400);
        pixels.make_mut_slice().fill(Rgba8Pixel::new(90, 90, 90, 255));
        view.set_picture(&pixels).unwrap();
        view.set_threshold(Some(50)).unwrap();
        assert!(picture(&view, 0).get(64, 20) && card(&view, &Chosen::new()).adjustable);
        view.set_threshold(Some(120)).unwrap();
        assert!(!picture(&view, 0).get(64, 20));
        assert!(view.erase().is_none(), "already dark");
        assert!(!card(&view, &Chosen::new()).adjustable);
        view.remove_page().unwrap();
        view.remove_page().unwrap();
        assert_eq!(card(&view, &Chosen::new()).page, -1);
        for _ in 0..MAX_PAGES {
            view.add_page("system").unwrap();
        }
        assert!(view.add_page("system").is_none() && card(&view, &Chosen::new()).full);
    }

    #[test]
    fn an_animation_keeps_its_length_in_fewer_pictures() {
        let frames = |count: usize, ms: u32| {
            let frame = |index: usize| gif::Frame {
                grey: vec![if index.is_multiple_of(2) { 255 } else { 0 }; 128 * 40],
                width: 128,
                height: 40,
                ms,
            };
            (0..count).map(frame).collect::<Vec<_>>()
        };
        let whole = |view: &SetupView| view.animation().iter().map(|frame| u32::from(frame.ms)).sum::<u32>();
        let mut view = view();
        view.add_page("picture").unwrap();
        view.set_animation(frames(60, 40)).unwrap();
        assert_eq!((view.animation().len(), whole(&view)), (MAX_FRAMES, 60 * 40));
        assert!(view.pages(&Facts::default())[0].moving && card(&view, &Chosen::new()).adjustable);
        // Too fast for the screen: fewer pictures, none shorter than it takes.
        view.set_animation(frames(10, 25)).unwrap();
        assert_eq!((view.animation().len(), whole(&view)), (5, 250));

        view.set_animation(frames(20, 100)).unwrap();
        let lit = |view: &SetupView| view.animation()[0].picture.0.get(5, 5);
        assert!(lit(&view));
        view.invert().unwrap();
        assert!(!lit(&view));
        // A second one has what is left; there is always room for a picture that stays.
        view.add_page("picture").unwrap();
        view.set_animation(frames(20, 100)).unwrap();
        assert_eq!((view.animation().len(), whole(&view)), (MAX_FRAMES - 20, 2000));
        view.add_page("picture").unwrap();
        view.set_animation(frames(20, 100)).unwrap();
        assert!(view.animation().is_empty() && view.screen().check().is_ok());
        view.move_page(false).unwrap();
        view.show_page(1);
        view.erase().unwrap();
        assert!(matches!(view.screen().pages[1], Page::Picture { .. }));
    }

    #[test]
    fn games_have_a_name_and_their_own_setup() {
        let mut view = view();
        let recent: Vec<String> = view.recent().iter().map(|choice| choice.name.to_string()).collect();
        assert_eq!(recent, ["Counter-Strike 2", "Foo"]);
        let request = view.add_game(" cs2 ").unwrap();
        assert!(matches!(&request, RequestBody::EditKeyboardSetup {
            edit: SetupEdit::AddGame { name, program }, ..
        } if name == "Counter-Strike 2" && program == "cs2.exe"));
        answer(&mut view, &request, details(Some("cs2.exe")));
        assert_eq!(card(&view, &Chosen::new()).program, "cs2.exe");
        // Removed elsewhere: back to every day.
        let read = view.read("apex");
        let error = ReplyBody::Error {
            message: "no setup".to_owned(),
        };
        assert_eq!(view.receive(&read, error), Next::Read);
        assert!(matches!(
            view.read("apex"),
            RequestBody::KeyboardSetup { program: None, .. }
        ));
    }

    #[test]
    fn the_keyboard_s_memory_is_written_when_asked() {
        let mut view = SetupView::default();
        assert_eq!(view.store(5, ""), None, "nothing is read yet");
        let mut details = details(None);
        details.stored.names = (1..=5).map(|number| format!("Config {number}")).collect();
        let read = view.read("apex");
        view.receive(&read, ReplyBody::KeyboardSetup(Box::new(details.clone())));
        let request = view.store(5, " ").unwrap();
        assert!(matches!(
            &request,
            RequestBody::EditKeyboardSetup {
                edit: SetupEdit::Store { profile: 5, name: None },
                program: None,
                ..
            }
        ));
        details.stored.last = Some(StoreResult {
            profile: 5,
            restored: false,
            error: Some("why".to_owned()),
        });
        view.receive(&request, ReplyBody::KeyboardSetup(Box::new(details)));
        let keys = HashMap::new();
        let names = Names {
            keys: &keys,
            usages: &KeyNames::english(),
            library: &LibraryView::default(),
            french: false,
        };
        let card = view.card(true, &Chosen::default(), &names);
        assert_eq!((card.last_write.as_str(), card.last_profile), ("failed", 5));
        assert_eq!(view.stored().len(), 5);
    }
}
