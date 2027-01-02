//! The soundboard of the microphone page (`ui/soundboard.slint`): the user's sounds are the
//! service's, which also plays them; a change is shown here before it answers.
//!
//! The methods are the controller's (see `keyboard_page.rs`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rigsapp_audio::sound_file;
use rigsapp_core::actions::Trigger;
use rigsapp_core::soundboard::{Board, Edit, ICONS, Kept, Refused};
use rigsapp_ipc::{ReplyBody, RequestBody, SoundsDetails};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};

use crate::decks_page::{ask_file, icon_picture};
use crate::keys::{Capture, Captured, KeyNames};
use crate::{
    AppWindow, Controller, MICROPHONE_PAGE, SoundIcon, SoundRow, SoundsEditor, has_buttons, sync_rows, voice_art,
    with_controller,
};

/// The side of an icon in a tile, then among those to choose (`soundboard.slint`), before the
/// display's scale. The renderer does not smooth a picture it resizes: each is drawn at its size.
const TILE_ICON: f32 = 18.0;
const CHOICE_ICON: f32 = 22.0;

/// Whose shortcut the next key is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// The chosen sound's.
    Sound,
    /// "Stop everything".
    Stop,
}

#[derive(Default)]
pub struct SoundsState {
    rows: Rc<VecModel<SoundRow>>,
    details: Option<SoundsDetails>,
    playing: Vec<String>,
    /// When each of them started.
    started: HashMap<String, Instant>,
    /// The icons drawn so far, and the scale of the display they were drawn for.
    icons: HashMap<String, Image>,
    scale: f32,
    /// What each sound looks like, read from its file once.
    shapes: RefCell<HashMap<String, SharedString>>,
    demo: bool,
    /// As the service last said: another one, and the board is read again.
    revision: Option<u64>,
    /// The sound whose settings show, by its ID; empty: none.
    chosen: String,
    /// The last change sent, until its answer: what the service says meanwhile is late on what
    /// the user sees.
    sent: Option<Edit>,
    /// Files being made into sounds.
    adding: i32,
    wait: Option<Wait>,
    /// Why the last thing asked was not done, and what it was about.
    refused: Option<(Refused, String)>,
    /// In the service's words.
    error: String,
}

impl SoundsState {
    pub fn new(demo: bool) -> Self {
        Self {
            demo,
            ..Self::default()
        }
    }

    fn board(&self) -> Option<&Board> {
        self.details.as_ref().map(|details| &details.board)
    }

    fn sound(&self, id: &str) -> Option<&Kept> {
        self.board()?.sound(id)
    }

    /// The name of a sound; empty: it is gone.
    pub fn name(&self, id: &str) -> &str {
        self.sound(id).map(|sound| sound.name.as_str()).unwrap_or_default()
    }

    /// Its icon, for the key of a deck.
    pub fn icon(&self, id: &str) -> &str {
        self.sound(id).map_or("music", Kept::icon)
    }

    /// The sounds playing now; one that just started did so now.
    fn plays(&mut self, playing: &[String]) {
        self.started.retain(|id, _| playing.contains(id));
        for id in playing {
            self.started.entry(id.clone()).or_insert_with(Instant::now);
        }
        self.playing = playing.to_vec();
    }

    /// How much of it was heard, from 0 to 1.
    fn progress(&self, sound: &Kept) -> f32 {
        let Some(started) = self.started.get(&sound.id) else {
            return 0.0;
        };
        let part = started.elapsed().as_secs_f32() * 1000.0 / sound.length_ms.max(1) as f32;
        if sound.looped { part.fract() } else { part.min(1.0) }
    }

    /// Those to choose among, when the display changed since the last time.
    fn draw_icons(&mut self, scale: f32) -> Option<Vec<SoundIcon>> {
        let side = |points: f32| (points * scale).round().max(1.0) as usize;
        let another = self.scale != scale;
        if another {
            self.scale = scale;
            self.icons.clear();
        }
        for sound in self.details.iter().flat_map(|details| &details.board.sounds) {
            if !self.icons.contains_key(sound.icon()) {
                let picture = icon_picture(sound.icon(), side(TILE_ICON));
                self.icons.insert(sound.icon().to_owned(), picture);
            }
        }
        another.then(|| {
            ICONS
                .iter()
                .map(|name| SoundIcon {
                    name: (*name).into(),
                    picture: icon_picture(name, side(CHOICE_ICON)),
                })
                .collect()
        })
    }

    fn receive(&mut self, details: SoundsDetails) {
        // Those that were playing before the page opened.
        for (id, played) in &details.played_ms {
            if let Some(started) = Instant::now().checked_sub(Duration::from_millis(*played)) {
                self.started.insert(id.clone(), started);
            }
        }
        if self.sent.is_none() {
            self.details = Some(details);
        }
        if self.sound(&self.chosen).is_none() {
            self.chosen.clear();
        }
    }

    fn shape(&self, id: &str) -> SharedString {
        if let Some(shape) = self.shapes.borrow().get(id) {
            return shape.clone();
        }
        let shape = if self.demo {
            let place = self
                .board()
                .and_then(|board| board.sounds.iter().position(|sound| sound.id == id));
            Some(voice_art::made_up_sound(place.unwrap_or(0)))
        } else {
            Board::folder()
                .ok()
                .and_then(|folder| sound_file::path_of(&folder, id))
                .and_then(|file| voice_art::sound_line(&file))
        };
        let shape = SharedString::from(shape.unwrap_or_default());
        self.shapes.borrow_mut().insert(id.to_owned(), shape.clone());
        shape
    }

    fn row(&self, sound: &Kept, names: &KeyNames) -> SoundRow {
        let taken = self
            .details
            .as_ref()
            .is_some_and(|details| details.taken.contains(&sound.id));
        SoundRow {
            id: sound.id.as_str().into(),
            name: sound.name.as_str().into(),
            icon: sound.icon().into(),
            picture: self.icons.get(sound.icon()).cloned().unwrap_or_default(),
            place: rigsapp_core::soundboard::ICONS
                .iter()
                .position(|name| *name == sound.icon())
                .map_or(0, |place| i32::try_from(place).unwrap_or(0)),
            length: length(sound.length_ms).into(),
            shortcut: shortcut_text(sound.shortcut, names).into(),
            taken,
            volume: sound.volume.into(),
            looped: sound.looped,
            playing: self.playing.contains(&sound.id),
            progress: self.progress(sound),
            shape: self.shape(&sound.id),
        }
    }
}

/// "0:04".
fn length(ms: u32) -> String {
    let seconds = ms.div_ceil(1000).max(1);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn shortcut_text(shortcut: Option<Trigger>, names: &KeyNames) -> String {
    shortcut
        .map(|keys| names.text(keys.usage, keys.modifiers))
        .unwrap_or_default()
}

/// How the page knows a refusal.
fn refusal_name(refused: Refused) -> &'static str {
    match refused {
        Refused::NeedsCtrlOrAlt => "needs-ctrl-or-alt",
        Refused::UsedByPrograms => "used-by-programs",
        Refused::AltGr => "alt-gr",
        Refused::NotAShortcut => "not-a-shortcut",
        Refused::TakenByASound => "taken-by-a-sound",
        Refused::TakenByAProgram => "taken-by-a-program",
        Refused::Full => "full",
        Refused::TooLong => "too-long",
        Refused::Silent => "silent",
        Refused::Unreadable => "unreadable",
        Refused::Other => "other",
    }
}

pub fn connect(window: &AppWindow, state: &SoundsState) {
    let editor = window.global::<SoundsEditor>();
    editor.set_sounds(ModelRc::from(state.rows.clone()));
    editor.on_tick(|| with_controller(|controller| controller.sounds_advance()));
    editor.on_add(|| {
        ask_file(crate::setup_page::choose_sound, |controller, path| {
            controller.add_sound(&path);
        });
    });
    editor.on_play(|id, on, only_me| {
        with_controller(|controller| {
            controller.sounds.error.clear();
            controller.studio(RequestBody::PlaySound {
                sound: id.into(),
                on,
                only_me,
            });
        });
    });
    editor.on_stop_all(|| with_controller(|controller| controller.studio(RequestBody::StopSounds)));
    editor.on_choose(|id| with_controller(|controller| controller.choose_sound(&id)));
    editor.on_rename(|id, name| {
        // Being typed: nothing yet.
        if !name.trim().is_empty() {
            let (sound, name) = (id.into(), name.into());
            with_controller(|controller| controller.edit_sounds(Edit::Rename { sound, name }));
        }
    });
    editor.on_set_icon(|id, icon| {
        let (sound, icon) = (id.into(), icon.into());
        with_controller(|controller| controller.edit_sounds(Edit::Icon { sound, icon }));
    });
    editor.on_set_volume(|id, percent| {
        let edit = Edit::Volume {
            sound: id.into(),
            percent: u8::try_from(percent).unwrap_or(100),
        };
        with_controller(|controller| controller.edit_sounds(edit));
    });
    editor.on_set_loop(|id, on| {
        with_controller(|controller| controller.edit_sounds(Edit::Loop { sound: id.into(), on }));
    });
    editor.on_move(|id, to| with_controller(|controller| controller.move_sound(&id, to)));
    editor.on_remove(|id| {
        with_controller(|controller| controller.edit_sounds(Edit::Remove { sound: id.into() }));
    });
    editor.on_capture(|whose| {
        let wait = match whose {
            1 => Some(Wait::Sound),
            2 => Some(Wait::Stop),
            _ => None,
        };
        with_controller(|controller| controller.wait_for_sound_key(wait));
    });
    editor.on_forget_shortcut(|stop| {
        with_controller(|controller| {
            let wait = if stop { Wait::Stop } else { Wait::Sound };
            controller.set_sound_shortcut(wait, None);
        });
    });
    editor.on_set_hear(|on| with_controller(|controller| controller.edit_sounds(Edit::Hear { on })));
    editor.on_set_hear_volume(|percent| {
        let percent = u8::try_from(percent).unwrap_or(50);
        with_controller(|controller| controller.edit_sounds(Edit::HearVolume { percent }));
    });
    editor.on_set_all_volume(|percent| {
        let percent = u8::try_from(percent).unwrap_or(50);
        with_controller(|controller| controller.edit_sounds(Edit::AllVolume { percent }));
    });
}

impl Controller {
    pub(crate) fn open_sounds(&mut self) {
        self.read_key_names();
        self.sounds.refused = None;
        self.sounds.error.clear();
        self.studio(RequestBody::Sounds);
        self.show_sounds();
    }

    pub(crate) fn leave_sounds(&mut self) {
        self.sounds.chosen.clear();
        self.wait_for_sound_key(None);
    }

    /// The service is gone.
    pub(crate) fn forget_sounds(&mut self) {
        let rows = self.sounds.rows.clone();
        self.sounds = SoundsState {
            rows,
            ..SoundsState::default()
        };
        self.show_sounds();
    }

    /// The service's state changed.
    pub(crate) fn follow_sounds(&mut self) {
        let Some((revision, playing)) = self.home.sounds() else {
            return;
        };
        let changed = self.sounds.revision != Some(revision);
        if !changed && self.sounds.playing == playing {
            return;
        }
        let playing = playing.to_vec();
        self.sounds.plays(&playing);
        self.sounds.revision = Some(revision);
        let page = self.levels_view.page;
        if changed && (page == MICROPHONE_PAGE || has_buttons(page)) {
            self.studio(RequestBody::Sounds);
        }
        self.show_sounds();
    }

    pub(crate) fn sounds_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        if let RequestBody::EditSound { edit } = request
            && self.sounds.sent.as_ref() == Some(edit)
        {
            self.sounds.sent = None;
        }
        if matches!(request, RequestBody::AddSound { .. }) {
            self.sounds.adding = (self.sounds.adding - 1).max(0);
        }
        match reply {
            ReplyBody::Sounds(details) => {
                if let Some(refused) = details.refused {
                    self.sounds.refused = Some((refused, details.what.clone()));
                }
                let new = details.board.sounds.last().map(|sound| sound.id.clone());
                let known = self.sounds.board().map(|board| board.sounds.len());
                let added = known.is_some_and(|known| known < details.board.sounds.len());
                self.sounds.receive(*details);
                // Its name, its volume and its shortcut are what comes next.
                if let (RequestBody::AddSound { .. }, true, Some(new), 0) = (request, added, new, self.sounds.adding) {
                    self.sounds.chosen = new;
                }
            }
            ReplyBody::Error { message } => {
                self.sounds.error = message;
                if matches!(request, RequestBody::EditSound { .. }) {
                    self.studio(RequestBody::Sounds);
                }
            }
            _ => {}
        }
        self.show_sounds();
        // Their names are in the actions and in what the keys of a deck do.
        self.show_library();
        if self.levels_view.page == crate::decks_page::PAGE {
            self.show_decks();
        }
    }

    pub(crate) fn add_sound(&mut self, file: &Path) {
        self.sounds.refused = None;
        self.sounds.error.clear();
        self.sounds.adding += 1;
        self.studio(RequestBody::AddSound {
            file: file.to_string_lossy().into_owned(),
        });
        self.show_sounds();
    }

    /// A file dropped on the window: a sound, when the soundboard shows.
    pub(crate) fn file_dropped(&mut self, file: &Path) {
        let shown = self.levels_view.page == MICROPHONE_PAGE
            && self.home.microphone_used()
            && self.window.upgrade().is_some_and(|window| {
                window.global::<crate::Sections>().get_open() == window.global::<SoundsEditor>().get_section()
            });
        if shown {
            self.add_sound(file);
        }
    }

    fn edit_sounds(&mut self, edit: Edit) {
        self.sounds.refused = None;
        self.sounds.error.clear();
        let made = match self.sounds.details.as_mut() {
            Some(details) => details.board.edit(edit.clone()),
            None => return,
        };
        match made {
            Ok(()) => {
                if matches!(edit, Edit::Remove { .. }) {
                    self.sounds.chosen.clear();
                    self.wait_for_sound_key(None);
                }
                self.sounds.sent = Some(edit.clone());
                self.studio(RequestBody::EditSound { edit });
            }
            Err(refused) => {
                let what = match edit {
                    Edit::Rename { name, .. } => name,
                    _ => String::new(),
                };
                self.sounds.refused = Some((refused, what));
            }
        }
        self.show_sounds();
    }

    fn choose_sound(&mut self, id: &str) {
        self.sounds.refused = None;
        self.sounds.chosen = id.to_owned();
        self.wait_for_sound_key(None);
    }

    /// To this place in the list, from 0; past either end: nowhere.
    fn move_sound(&mut self, id: &str, to: i32) {
        let Some(board) = self.sounds.board() else { return };
        let (Some(at), Ok(to)) = (
            board.sounds.iter().position(|sound| sound.id == id),
            usize::try_from(to),
        ) else {
            return;
        };
        if to != at && to < board.sounds.len() {
            let sound = id.to_owned();
            self.edit_sounds(Edit::Move { sound, to });
        }
    }

    /// While a sound plays and the page shows: its bar moves on, if someone can see it.
    fn sounds_advance(&mut self) {
        if self.levels_view.minimized || !self.levels_view.focused {
            return;
        }
        let state = &self.sounds;
        for (index, mut row) in state.rows.iter().enumerate() {
            if row.playing
                && let Some(sound) = state.sound(&row.id)
            {
                row.progress = state.progress(sound);
                state.rows.set_row_data(index, row);
            }
        }
    }

    fn wait_for_sound_key(&mut self, wait: Option<Wait>) {
        if wait.is_some() || self.sounds.wait.is_some() {
            self.capture = wait.map(|_| Capture::default());
        }
        if wait.is_some() {
            self.sounds.refused = None;
        }
        self.sounds.wait = wait;
        self.show_sounds();
    }

    /// The keys now go to another window: no longer waiting for one.
    pub(crate) fn stop_waiting_for_sound_key(&mut self) {
        self.wait_for_sound_key(None);
    }

    pub(crate) fn key_for_sound(&mut self, captured: Captured) {
        let wait = self.sounds.wait;
        self.wait_for_sound_key(None);
        if let (Some(wait), Captured::Key { usage, modifiers }) = (wait, captured) {
            self.set_sound_shortcut(wait, Some(Trigger { usage, modifiers }));
        }
    }

    fn set_sound_shortcut(&mut self, wait: Wait, shortcut: Option<Trigger>) {
        let edit = match wait {
            Wait::Sound => Edit::Shortcut {
                sound: self.sounds.chosen.clone(),
                shortcut,
            },
            Wait::Stop => Edit::StopShortcut { shortcut },
        };
        self.edit_sounds(edit);
    }

    pub(crate) fn show_sounds(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        let editor = window.global::<SoundsEditor>();
        if let Some(icons) = self.sounds.draw_icons(window.window().scale_factor()) {
            editor.set_icons(ModelRc::new(VecModel::from(icons)));
        }
        let state = &self.sounds;
        let none = Board::default();
        let board = state.board().unwrap_or(&none);
        let rows: Vec<SoundRow> = board
            .sounds
            .iter()
            .map(|sound| state.row(sound, &self.key_names))
            .collect();
        let chosen = rows.iter().find(|row| row.id == state.chosen).cloned();
        editor.set_playing(state.playing.iter().any(|id| state.sound(id).is_some()));
        sync_rows(&state.rows, rows);
        editor.set_chosen(chosen.unwrap_or_default());
        editor.set_read(state.details.is_some());
        editor.set_hear(board.hear);
        editor.set_hear_volume(board.hear_volume.into());
        editor.set_all_volume(board.all_volume.into());
        editor.set_stop_shortcut(shortcut_text(board.stop, &self.key_names).into());
        let details = state.details.as_ref();
        editor.set_stop_taken(details.is_some_and(|details| details.stop_taken));
        editor.set_problem(
            details
                .and_then(|details| details.problem.as_deref())
                .unwrap_or_default()
                .into(),
        );
        editor.set_waiting(match state.wait {
            None => 0,
            Some(Wait::Sound) => 1,
            Some(Wait::Stop) => 2,
        });
        editor.set_adding(state.adding);
        let (refused, what) = match &state.refused {
            Some((refused, what)) => (refusal_name(*refused), what.as_str()),
            None => ("", ""),
        };
        editor.set_refused(refused.into());
        editor.set_refused_what(what.into());
        editor.set_error(state.error.as_str().into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HORN: &str = "0123456789abcdef";

    fn details(volume: u8) -> SoundsDetails {
        let mut board = Board::default();
        board.add(HORN, "Horn", 1200).unwrap();
        board
            .edit(Edit::Volume {
                sound: HORN.to_owned(),
                percent: volume,
            })
            .unwrap();
        SoundsDetails {
            board,
            taken: vec![HORN.to_owned()],
            stop_taken: false,
            problem: None,
            refused: None,
            what: String::new(),
            played_ms: Vec::new(),
        }
    }

    #[test]
    fn the_bar_of_a_sound_starts_with_it_and_again_with_each_turn() {
        let mut state = SoundsState::default();
        let mut details = details(100);
        // Already playing when the page opens.
        details.played_ms = vec![(HORN.to_owned(), 600)];
        state.receive(details);
        state.plays(&[HORN.to_owned()]);
        let mut sound = state.sound(HORN).unwrap().clone();
        assert!((0.5..0.9).contains(&state.progress(&sound)));
        let long_ago = Instant::now().checked_sub(Duration::from_millis(1_500)).unwrap();
        state.started.insert(HORN.to_owned(), long_ago);
        assert!((state.progress(&sound) - 1.0).abs() < f32::EPSILON);
        sound.looped = true;
        assert!((0.2..0.6).contains(&state.progress(&sound)));
        state.plays(&[]);
        assert!(state.progress(&sound).abs() < f32::EPSILON);
    }

    #[test]
    fn what_the_service_says_before_the_last_change_is_not_shown() {
        let mut state = SoundsState::default();
        state.receive(details(100));
        state.sent = Some(Edit::Hear { on: false });
        state.receive(details(40));
        assert_eq!(state.sound(HORN).unwrap().volume, 100);
        state.sent = None;
        state.receive(details(40));
        assert_eq!(state.sound(HORN).unwrap().volume, 40);
    }

    #[test]
    fn a_sound_is_written_with_its_length_and_its_shortcut() {
        let mut state = SoundsState::default();
        state.receive(details(100));
        state.playing = vec![HORN.to_owned()];
        let mut sound = state.sound(HORN).unwrap().clone();
        sound.shortcut = Some(Trigger {
            usage: 0x06,
            modifiers: 0x04,
        });
        let row = state.row(&sound, &KeyNames::english());
        assert_eq!((row.length.as_str(), row.taken, row.playing), ("0:02", true, true));
        assert!(row.shortcut.ends_with("+C"), "{}", row.shortcut);
        assert_eq!((length(0), length(83_000)), ("0:01".to_owned(), "1:23".to_owned()));
        assert_eq!((state.name(HORN), state.name("gone")), ("Horn", ""));
    }
}
