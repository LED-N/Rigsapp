//! The keyboard page's tabs for a keyboard with magnetic switches and a small screen: how deep
//! its keys act, what they do, what its screen shows, every day or in a game.
//!
//! The methods are the controller's (see `keyboard_page.rs`); what the tabs show and what a
//! change asks of the service is worked out in [`crate::view::setup`].

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use rigsapp_core::keyboard_setup::KeyAction;
use rigsapp_core::{language, local_time, log, screen};
use rigsapp_ipc::{KeyboardDetails, ReplyBody, RequestBody};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::gif;
use crate::keys::{Capture, Captured, KeyNames};
use crate::view::setup::{MOVING_WIDTH, Names, Next, SetupView, Tab, action_of, image_of, keys_action, tenths};
use crate::{
    Controller, KeptKey, KeyShortcut, MouseText, NoticeKind, ScreenFrame, ScreenKind, ScreenPage, SetupChoice,
    SetupEditor, TapPair, sync_rows,
};

/// A GIF file larger than this is not read.
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// The lists the tabs show, shared with the window.
#[derive(Default)]
pub struct SetupLists {
    choices: Rc<VecModel<SetupChoice>>,
    recent: Rc<VecModel<SetupChoice>>,
    pairs: Rc<VecModel<TapPair>>,
    shortcuts: Rc<VecModel<KeyShortcut>>,
    pages: Rc<VecModel<ScreenPage>>,
    kinds: Rc<VecModel<ScreenKind>>,
    frames: Rc<VecModel<ScreenFrame>>,
    stored: Rc<VecModel<SharedString>>,
    kept_keys: Rc<VecModel<KeptKey>>,
}

impl Controller {
    /// The keyboard shown has such keys: its setup is asked for, once.
    fn is_tuned(&self) -> bool {
        self.keyboard.details().is_some_and(|details| details.tuned)
    }

    pub(crate) fn read_setup(&self) {
        if let Some(details) = self.keyboard.details()
            && details.tuned
        {
            self.studio(self.setup.read(&details.device));
        }
    }

    /// The keyboard was read: its setup is too, the first time.
    pub(crate) fn setup_follows(&mut self) {
        // Another keyboard may not have the tab that was open.
        if self
            .keyboard
            .details()
            .is_some_and(|details| !has_tab(details, self.setup.tab))
        {
            self.setup.tab = Tab::Colours;
        }
        if self.is_tuned() && !self.setup.is_read() {
            self.read_setup();
        }
    }

    /// The service says a setup, or the game in front, changed.
    pub(crate) fn setup_changed(&mut self) {
        self.read_setup();
    }

    /// Another keyboard, or none: nothing said of its keys holds.
    pub(crate) fn forget_setup(&mut self) {
        self.setup = SetupView::default();
        self.forget_onboard();
        self.capture = None;
    }

    pub(crate) fn setup_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        match self.setup.receive(request, reply) {
            Next::Nothing => {}
            Next::Read => self.read_setup(),
            Next::Refused(error) => {
                if let Some(window) = self.window.upgrade() {
                    self.show_notice(&window, NoticeKind::KeyboardFailed, "", vec![error]);
                }
                self.read_setup();
            }
        }
        self.show_keyboard();
    }

    /// A change of the user: sent, and shown as it will be.
    pub(crate) fn change_setup<I>(&mut self, change: impl FnOnce(&mut SetupView, &crate::view::keyboard::Chosen) -> I)
    where
        I: IntoIterator<Item = RequestBody>,
    {
        for request in change(&mut self.setup, &self.keyboard_chosen) {
            self.studio(request);
        }
        self.show_keyboard();
    }

    pub(crate) fn show_setup_tab(&mut self, tab: i32) {
        self.leave_keyboard_ram();
        self.capture = None;
        let tab = Tab::from_index(tab);
        if tab != self.setup.tab {
            self.setup.tab = tab;
            self.background_again();
        }
        if matches!(self.setup.tab, Tab::Shortcuts | Tab::Memory) && !self.key_lists_shown {
            self.key_names = KeyNames::of_layout();
            self.show_key_lists();
        }
        self.onboard_tab_shown();
        self.show_keyboard();
    }

    fn show_setup_of(&mut self, program: &str) {
        self.capture = None;
        self.setup.show_program(program);
        self.read_setup();
        self.show_keyboard();
    }

    fn set_keys_action(&mut self, action: Option<&KeyAction>) {
        self.capture = None;
        self.change_setup(|setup, chosen| setup.set_action(chosen, action));
    }

    /// What the PC does goes on a key as the shortcut that stands for it.
    fn key_action(&self, kind: &str, code: i32, modifiers: i32, name: &str) -> Option<KeyAction> {
        if kind != "pc" {
            return action_of(kind, code, modifiers, name);
        }
        let usages = self.library.view.trigger(name)?.keys();
        Some(KeyAction::Keys { usages })
    }

    fn capture_for_keys(&mut self, on: bool) {
        self.capture = (on && !self.keyboard_chosen.is_empty()).then(Capture::default);
        self.show_keyboard();
    }

    /// The wait for a key gave one, or ended.
    pub(crate) fn key_for_keys(&mut self, captured: Captured) {
        match captured {
            Captured::Key { usage, modifiers } if self.setup.tab == Tab::Memory => {
                self.key_for_onboard(usage, modifiers);
            }
            Captured::Key { usage, modifiers } => self.set_keys_action(Some(&keys_action(usage, modifiers))),
            Captured::Cancelled => self.capture_for_keys(false),
        }
    }

    /// The file the user chose for the page of the screen shown, and what moves in it.
    fn picture_chosen(&mut self, path: &std::path::Path, moving: Option<Vec<gif::Frame>>) {
        if let Some(frames) = moving {
            self.change_setup(|setup, _| setup.set_animation(frames));
            return;
        }
        let pixels = slint::Image::load_from_path(path)
            .ok()
            .and_then(|picture| picture.to_rgba8());
        match pixels {
            Some(pixels) => self.change_setup(|setup, _| setup.set_picture(&pixels)),
            None => {
                log::line(format_args!("Keyboard page: {} is not a picture.", path.display()));
                if let Some(window) = self.window.upgrade() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let error = format!("{name} could not be read as a PNG, JPEG or GIF picture");
                    self.show_notice(&window, NoticeKind::KeyboardFailed, "", vec![error]);
                }
            }
        }
    }

    /// What the page calls the keys, by their ids.
    pub(crate) fn key_titles(&self, french: bool) -> HashMap<String, String> {
        let keys = self.keyboard.details().into_iter().flat_map(|details| &details.keys);
        keys.map(|key| {
            let name = key.fr.as_ref().filter(|_| french).unwrap_or(&key.name);
            (key.key.clone(), name.clone())
        })
        .collect()
    }

    /// The tabs, and the keys as the one shown marks them.
    pub(crate) fn show_setup(&mut self, caps: &mut [crate::KeyCap]) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let french = window.global::<MouseText>().get_french();
        let keys = self.key_titles(french);
        let names = Names {
            keys: &keys,
            usages: &self.key_names,
            library: &self.library.view,
            french,
        };
        if self.setup.tab != Tab::Colours {
            self.setup.mark_keys(caps, &names);
        }
        let lists = &self.setup_lists;
        sync_rows(&lists.choices, self.setup.choices());
        sync_rows(&lists.recent, self.setup.recent());
        sync_rows(&lists.pairs, self.setup.pairs(&names));
        sync_rows(&lists.shortcuts, self.setup.shortcut_rows(&names));
        sync_rows(&lists.stored, self.setup.stored());
        sync_rows(&lists.kept_keys, self.setup.kept_keys(&names));
        if self.setup.tab == Tab::Screen {
            // What plays or happens now is the service's to know: an example stands for it.
            let mut facts = screen::Facts {
                now: local_time::now().0,
                ..screen::sample(language::is_french())
            };
            if let Some(game) = self.sample_on_screen() {
                facts.game = Some(game);
            }
            sync_rows(&lists.pages, self.setup.pages(&facts));
            sync_rows(&lists.kinds, self.setup.kinds(&facts));
            let frames = self.setup.animation();
            if frames != self.animation {
                let rows = frames.iter().map(|frame| ScreenFrame {
                    picture: image_of(&frame.picture.0),
                    ms: frame.ms.into(),
                });
                lists.frames.set_vec(rows.collect::<Vec<_>>());
                self.animation = frames;
            }
        }
        let mut card = self.setup.card(self.is_tuned(), &self.keyboard_chosen, &names);
        card.capturing = self.capture.is_some();
        let editor = window.global::<SetupEditor>();
        editor.set_tab(self.setup.tab as i32);
        editor.set_setup(card);
    }
}

fn has_tab(details: &KeyboardDetails, tab: Tab) -> bool {
    match tab {
        Tab::Colours | Tab::Windows => true,
        Tab::Depth => details.can.depth,
        Tab::Shortcuts => details.can.actions,
        Tab::Screen => details.can.screen,
        Tab::Memory => details.onboard > 0,
        Tab::Stored => details.can.memory,
    }
}

/// The tabs ask for everything through the `SetupEditor` global.
pub fn connect(window: &crate::AppWindow, lists: &SetupLists) {
    use crate::with_controller;

    let editor = window.global::<SetupEditor>();
    editor.set_choices(ModelRc::from(lists.choices.clone()));
    editor.set_recent(ModelRc::from(lists.recent.clone()));
    editor.set_pairs(ModelRc::from(lists.pairs.clone()));
    editor.set_shortcuts(ModelRc::from(lists.shortcuts.clone()));
    editor.set_pages(ModelRc::from(lists.pages.clone()));
    editor.set_kinds(ModelRc::from(lists.kinds.clone()));
    editor.set_frames(ModelRc::from(lists.frames.clone()));
    editor.set_stored(ModelRc::from(lists.stored.clone()));
    editor.set_kept_keys(ModelRc::from(lists.kept_keys.clone()));

    editor.on_show_tab(|tab| with_controller(|c| c.show_setup_tab(tab)));
    editor.on_show_setup_of(|program| with_controller(|c| c.show_setup_of(&program)));
    editor.on_add_game(|program| with_controller(|c| c.change_setup(|setup, _| setup.add_game(&program))));
    editor.on_remove_game(|| with_controller(|c| c.change_setup(|setup, _| setup.remove_game())));
    editor.on_connect_game(|| with_controller(|c| c.change_setup(|setup, _| setup.connect_game())));
    editor.on_undo(|| with_controller(|c| c.change_setup(|setup, _| setup.undo())));
    editor.on_store(|profile, name| with_controller(|c| c.change_setup(|setup, _| setup.store(profile, &name))));
    editor.on_import_stored(|profile| with_controller(|c| c.change_setup(|setup, _| setup.import_stored(profile))));
    editor.on_restore_stored(|profile| with_controller(|c| c.change_setup(|setup, _| setup.restore_stored(profile))));
    editor.on_unset(|| with_controller(|c| c.change_setup(|setup, _| setup.unset())));

    editor.on_set_press(|depth| {
        with_controller(|c| c.change_setup(|setup, chosen| setup.set_press(chosen, tenths(depth))))
    });
    editor.on_set_feel(|press, rapid| {
        let rapid = Some(tenths(rapid)).filter(|&depth| depth > 0);
        with_controller(|c| c.change_setup(|setup, chosen| setup.set_feel(chosen, tenths(press), rapid)));
    });
    editor.on_set_rapid(|depth| {
        let depth = Some(tenths(depth)).filter(|&depth| depth > 0);
        with_controller(|c| c.change_setup(|setup, chosen| setup.set_rapid(chosen, depth)));
    });
    editor.on_set_second(|on, depth| {
        let depth = on.then(|| tenths(depth));
        with_controller(|c| c.change_setup(|setup, chosen| setup.set_second(chosen, depth)));
    });
    editor.on_set_tap(|on| with_controller(|c| c.change_setup(|setup, _| setup.set_tap(on))));
    editor.on_add_pair(|| with_controller(|c| c.change_setup(|setup, chosen| setup.add_pair(chosen))));
    editor.on_remove_pair(|pair| with_controller(|c| c.change_setup(|setup, _| setup.remove_pair(at(pair)))));
    editor.on_set_pair_mode(|pair, mode| {
        let mode = u8::try_from(mode).unwrap_or(0);
        with_controller(|c| c.change_setup(|setup, _| setup.change_pair(at(pair), |pair| pair.mode = mode)));
    });
    editor.on_set_pair_both(|pair, both| {
        with_controller(|c| c.change_setup(|setup, _| setup.change_pair(at(pair), |pair| pair.both = both)));
    });

    editor.on_show_layer(|layer| {
        with_controller(|c| {
            c.capture = None;
            c.setup.show_layer(layer);
            c.show_keyboard();
        });
    });
    editor.on_set_action(|kind, code, modifiers, name| {
        with_controller(|c| match c.key_action(&kind, code, modifiers, &name) {
            Some(action) => c.set_keys_action(Some(&action)),
            None => log::line(format_args!("Keyboard page: no action \"{kind}\" ({code}, {name}).")),
        });
    });
    editor.on_own_action(|| with_controller(|c| c.set_keys_action(None)));
    editor.on_clear_key(|key| {
        with_controller(|c| c.change_setup(|setup, _| setup.set_action_of(&[key.to_string()], None)));
    });
    editor.on_capture(|on| with_controller(|c| c.capture_for_keys(on)));
    editor.on_set_fn_key(|| with_controller(|c| c.change_setup(SetupView::set_fn_key)));

    editor.on_add_page(|kind| with_controller(|c| c.change_setup(|setup, _| setup.add_page(&kind))));
    editor.on_set_kind(|kind, on| with_controller(|c| c.change_setup(|setup, _| setup.set_kind(&kind, on))));
    editor.on_show_page(|page| {
        with_controller(|c| {
            c.setup.show_page(at(page));
            c.show_keyboard();
        });
    });
    editor.on_remove_page(|| with_controller(|c| c.change_setup(|setup, _| setup.remove_page())));
    editor.on_move_page(|later| with_controller(|c| c.change_setup(|setup, _| setup.move_page(later))));
    editor.on_set_stay(|seconds| {
        let seconds = seconds.round() as u16;
        with_controller(|c| c.change_setup(|setup, _| setup.set_stay(seconds)));
    });
    editor.on_set_text(|text| with_controller(|c| c.change_setup(|setup, _| setup.set_text(&text))));
    editor.on_set_clock(|seconds, date| {
        with_controller(|c| c.change_setup(|setup, _| setup.set_clock(seconds, date)));
    });
    editor.on_open_picture(open_picture);
    editor.on_set_threshold(|threshold| {
        let threshold = u8::try_from(threshold.round() as i32).ok();
        with_controller(|c| c.change_setup(|setup, _| setup.set_threshold(threshold)));
    });
    editor.on_invert(|| with_controller(|c| c.change_setup(|setup, _| setup.invert())));
    editor.on_erase(|| with_controller(|c| c.change_setup(|setup, _| setup.erase())));
    editor.on_paint(|x0, y0, x1, y1, on| {
        let point = |x: f32, y: f32| (x.floor() as i32, y.floor() as i32);
        with_controller(|c| c.change_setup(|setup, _| setup.paint(point(x0, y0), point(x1, y1), on)));
    });
}

fn at(index: i32) -> usize {
    usize::try_from(index).unwrap_or(usize::MAX)
}

/// Asks for a file, one dialog at a time.
fn open_picture() {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let asked = std::thread::Builder::new().name("picture".to_owned()).spawn(|| {
        let path = choose_picture();
        ASKING.store(false, Ordering::Relaxed);
        if let Some(path) = path {
            let moving = animation_in(&path);
            // Fails only once the window is closed.
            let _ = slint::invoke_from_event_loop(move || crate::with_controller(|c| c.picture_chosen(&path, moving)));
        }
    });
    if let Err(error) = asked {
        ASKING.store(false, Ordering::Relaxed);
        log::line(format_args!("Keyboard page: no dialog for a picture ({error})."));
    }
}

/// The pictures of a GIF file; `None`: it is something else. Read here, away from the window's
/// thread: a long one takes a moment.
fn animation_in(path: &std::path::Path) -> Option<Vec<gif::Frame>> {
    let size = std::fs::metadata(path).ok()?.len();
    (size <= MAX_FILE)
        .then(|| std::fs::read(path).ok())?
        .and_then(|file| gif::read(&file, MOVING_WIDTH))
}

#[cfg(windows)]
pub(crate) use crate::file_dialog::{
    choose_any_file, choose_clip, choose_photo, choose_picture, choose_settings, choose_sound, save_settings,
};

#[cfg(not(windows))]
pub(crate) fn choose_picture() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub(crate) fn choose_photo() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub(crate) fn choose_clip() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub(crate) fn choose_settings() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub(crate) fn save_settings(_name: &str) -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub(crate) fn choose_sound() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub(crate) fn choose_any_file() -> Option<std::path::PathBuf> {
    None
}
