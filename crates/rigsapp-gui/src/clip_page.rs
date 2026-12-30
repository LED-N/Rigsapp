//! A photo, a GIF or a short video on the keys, as the Colours tab drives it: the file chosen, read on a
//! thread of its own, then its few settings. The rest of the tab is in [`crate::light_page`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rigsapp_core::light_show::clip::{self, LONGEST_MS};
use rigsapp_core::light_show::{Clip, Light};
use rigsapp_core::log;
use rigsapp_ipc::KeyboardEdit;
use slint::ComponentHandle;

use crate::keyboard_page::KEYBOARD_PAGE;
use crate::view::light::{Clips, clip_period, clip_speed};
use crate::view::setup::Tab;
use crate::{ClipCard, Controller, LightEditor, clip_file, setup_page, with_controller};

/// Another start is read once the slider rests this long.
const RESTS: Duration = Duration::from_millis(250);

/// The clips read, and the file being read.
#[derive(Default)]
pub struct ClipState {
    pub clips: Clips,
    /// The last one chosen, on any keyboard; `None`: not looked for yet.
    last: Option<Option<String>>,
    reading: Option<Reading>,
    /// Why the last file could not be read.
    problem: Option<String>,
    /// Counts what was asked: an older reading stops.
    asked: Arc<AtomicU64>,
}

/// What a file is read for.
struct Reading {
    /// The game shown then, the keys chosen then.
    program: Option<String>,
    keys: Vec<String>,
    /// Where it starts, and the clip it replaces everywhere it plays: the start was moved.
    moved: Option<(u32, String)>,
}

impl ClipState {
    /// The tab is left: a file still being read is not wanted any more.
    pub fn leave(&mut self) {
        self.asked.fetch_add(1, Ordering::Relaxed);
        *self = Self {
            asked: Arc::clone(&self.asked),
            ..Self::default()
        };
    }

    /// Whether a file is being read, for another part of it too.
    #[cfg(test)]
    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// The clip of this id; read once.
    fn get(&mut self, id: &str) -> Option<&Arc<Clip>> {
        if !self.clips.contains_key(id) {
            let read = clip_file::folder().and_then(|folder| clip::load(&folder, id));
            if let Err(error) = &read {
                log::line(format_args!("Clip {id} was not read ({error})."));
            }
            self.clips.insert(id.to_owned(), read.ok().map(Arc::new));
        }
        self.clips.get(id)?.as_ref()
    }

    /// Reads those `light` plays.
    pub fn read_all(&mut self, light: &Light) {
        let idle = light.show.idle.iter().filter_map(|idle| idle.effect.as_ref());
        for effect in light.show.layers.iter().map(|layer| &layer.effect).chain(idle) {
            if let Some(film) = &effect.film {
                self.get(&film.id);
            }
        }
    }

    fn last(&mut self) -> Option<String> {
        self.last
            .get_or_insert_with(|| clip::latest(&clip_file::folder().ok()?))
            .clone()
    }
}

impl Controller {
    /// What the tab says of the clip: the one of the keys chosen, or the last one there was.
    pub(crate) fn clip_card(&mut self, light: &Light, keys: &[String]) -> ClipCard {
        let effect = self.light.view.film(light, keys).cloned();
        let film = effect.as_ref().and_then(|effect| effect.film.clone());
        let state = &mut self.light.clip;
        let id = film.as_ref().map(|film| film.id.clone()).or_else(|| state.last());
        let clip = id.and_then(|id| state.get(&id)).cloned();
        let still = clip.as_ref().is_some_and(|clip| clip.is_still());
        let about = clip.map(|clip| clip.about.clone());
        let mut card = ClipCard {
            playing: film.is_some(),
            still,
            // A keyboard is lit by a clip that is gone: said once, in its place.
            gone: film.is_some() && about.is_none(),
            reading: state.reading.as_ref().is_some_and(|reading| reading.moved.is_none()),
            problem: state.problem.clone().unwrap_or_default().into(),
            whole: film.as_ref().is_some_and(|film| film.whole),
            vivid: film.as_ref().is_some_and(|film| film.vivid),
            speed: 1.0,
            ..ClipCard::default()
        };
        if let Some(about) = about {
            let moved = state.reading.as_ref().and_then(|reading| reading.moved.as_ref());
            let latest = about.source_ms.saturating_sub(LONGEST_MS);
            card.name = about.name.into();
            card.start = moved.map_or(about.start_ms, |(start_ms, _)| *start_ms) as f32 / 1000.0;
            // Another part can only be taken from the file itself.
            let movable = film.is_some() && latest >= 500 && about.source.exists();
            card.latest_start = if movable { latest as f32 / 1000.0 } else { 0.0 };
            card.cut = latest >= 500;
            if let Some(effect) = &effect {
                card.speed = clip_speed(effect, about.length_ms);
            }
        }
        card
    }

    fn choose_clip(&mut self) {
        crate::decks_page::ask_file(setup_page::choose_clip, |c, path| c.read_clip(path));
    }

    /// Reads the file at `path` for the keys chosen.
    pub(crate) fn read_clip(&mut self, path: PathBuf) {
        let reading = Reading {
            program: self.setup.program_shown().map(str::to_owned),
            keys: self.light_keys(),
            moved: None,
        };
        self.start_reading(path, reading);
    }

    fn start_reading(&mut self, path: PathBuf, reading: Reading) {
        if !self.on_colours() || reading.keys.is_empty() {
            return;
        }
        let state = &mut self.light.clip;
        let number = state.asked.fetch_add(1, Ordering::Relaxed) + 1;
        let start_ms = reading.moved.as_ref().map(|(start_ms, _)| *start_ms);
        state.reading = Some(reading);
        state.problem = None;
        let asked = Arc::clone(&state.asked);
        let started = std::thread::Builder::new().name("clip".to_owned()).spawn(move || {
            let mut wanted = || asked.load(Ordering::Relaxed) == number;
            if start_ms.is_some() {
                std::thread::sleep(RESTS);
            }
            let outcome = if wanted() {
                clip_file::import(&path, start_ms.unwrap_or(0), &mut wanted)
            } else {
                Ok(None)
            };
            // Fails only once the window is closed.
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| c.clip_read(number, &path, outcome));
            });
        });
        if let Err(error) = started {
            self.light.clip.reading = None;
            self.light.clip.problem = Some(error.to_string());
        }
        self.show_keyboard();
    }

    /// A file was read, or could not be.
    fn clip_read(&mut self, number: u64, path: &Path, outcome: Result<Option<(String, Arc<Clip>)>, String>) {
        let state = &mut self.light.clip;
        if state.asked.load(Ordering::Relaxed) != number {
            return;
        }
        let Some(reading) = state.reading.take() else { return };
        let (id, clip) = match outcome {
            Ok(Some(read)) => read,
            Ok(None) => return,
            Err(error) => {
                // Its kind only: its name may be anything.
                let kind = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                log::line(format_args!("Keyboard page: a .{kind} file was not read ({error})."));
                state.problem = Some(error);
                return self.show_keyboard();
            }
        };
        let length_ms = clip.about.length_ms;
        state.clips.insert(id.clone(), Some(clip));
        state.last = Some(Some(id.clone()));
        // Another game was opened meanwhile: the clip is there, one click away.
        if self.setup.program_shown() != reading.program.as_deref() {
            return self.show_keyboard();
        }
        let Some((_, before)) = reading.moved else {
            return self.play_clip(&reading.keys, id, length_ms);
        };
        let Some(light) = self.light_shown() else { return };
        let old_ms = self.light.clip.get(&before).map(|clip| clip.about.length_ms);
        for layer in light.show.layers {
            let mut effect = layer.effect;
            let Some(film) = effect.film.as_mut().filter(|film| film.id == before) else {
                continue;
            };
            film.id.clone_from(&id);
            let speed = old_ms.map_or(1.0, |old_ms| clip_speed(&effect, old_ms));
            effect.period_ms = clip_period(length_ms, speed);
            self.change_light(KeyboardEdit::Effect {
                keys: layer.keys,
                effect: Some(effect),
            });
        }
        self.show_keyboard();
    }

    fn play_clip(&mut self, keys: &[String], id: String, length_ms: u32) {
        let Some(light) = self.light_shown() else { return };
        match self.light.view.play_clip(&light, keys, id, length_ms) {
            Some(edit) => self.change_light(edit),
            None => self.show_keyboard(),
        }
    }

    /// The last clip again, without looking for its file.
    fn play_last_clip(&mut self) {
        let Some(id) = self.light.clip.last() else { return };
        let Some(length_ms) = self.light.clip.get(&id).map(|clip| clip.about.length_ms) else {
            return;
        };
        self.play_clip(&self.light_keys(), id, length_ms);
    }

    fn set_clip_start(&mut self, seconds: f32) {
        let Some(light) = self.light_shown() else { return };
        let keys = self.light_keys();
        let Some(film) = self
            .light
            .view
            .film(&light, &keys)
            .and_then(|effect| effect.film.clone())
        else {
            return;
        };
        let Some(about) = self.light.clip.get(&film.id).map(|clip| clip.about.clone()) else {
            return;
        };
        let start_ms = (seconds.max(0.0) * 1000.0).round() as u32;
        let reading = Reading {
            program: self.setup.program_shown().map(str::to_owned),
            keys,
            moved: Some((start_ms, film.id)),
        };
        self.start_reading(about.source, reading);
    }

    fn set_clip_speed(&mut self, speed: f32) {
        let Some(light) = self.light_shown() else { return };
        let keys = self.light_keys();
        let id = self
            .light
            .view
            .film(&light, &keys)
            .and_then(|effect| effect.film.as_ref());
        let Some(id) = id.map(|film| film.id.clone()) else {
            return;
        };
        let Some(length_ms) = self.light.clip.get(&id).map(|clip| clip.about.length_ms) else {
            return;
        };
        let period_ms = clip_period(length_ms, speed);
        self.change_effect(|view, light, keys| view.change(light, keys, |effect| effect.period_ms = period_ms));
    }

    fn on_colours(&self) -> bool {
        self.levels_view.page == KEYBOARD_PAGE && self.setup.tab == Tab::Colours
    }
}

pub fn connect(window: &crate::AppWindow) {
    let editor = window.global::<LightEditor>();
    editor.on_choose_clip(|| with_controller(Controller::choose_clip));
    editor.on_play_last_clip(|| with_controller(Controller::play_last_clip));
    editor.on_set_clip_start(|seconds| with_controller(|c| c.set_clip_start(seconds)));
    editor.on_set_clip_speed(|speed| with_controller(|c| c.set_clip_speed(speed)));
    editor.on_set_clip_whole(|on| {
        with_controller(|c| c.change_effect(|view, light, keys| view.change_film(light, keys, |film| film.whole = on)));
    });
    editor.on_set_clip_vivid(|on| {
        with_controller(|c| c.change_effect(|view, light, keys| view.change_film(light, keys, |film| film.vivid = on)));
    });
}
