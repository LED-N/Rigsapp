//! The Colours tab of the keyboard page, as the controller drives it: effects chosen and
//! changed for the keys chosen, every day or for the game shown, and the drawing playing them.
//!
//! The drawing is animated only while it can be seen: the keyboard page, on this tab, the
//! window in front (as the level meters). What is worked out without a window is in
//! [`crate::view::light`].

use std::rc::Rc;
use std::time::{Duration, Instant};

use rigsapp_core::light_show::{self, Colour, Light};
use rigsapp_ipc::KeyboardEdit;
use slint::{Color, ComponentHandle, Model, ModelRc, VecModel};

use crate::clip_page::{self, ClipState};
use crate::keyboard_looks::KeysLook;
use crate::keyboard_page::KEYBOARD_PAGE;
use crate::my_looks::MyLooks;
use crate::view::light::{
    FIRST, FRAME, Layer, LightView, Preview, RISE, apply, everyday, milliseconds, paint, rising, soft,
};
use crate::view::setup::Tab;
use crate::{
    Controller, KeptLook, KeyCap, KeyboardCard, LightEditor, LightPreset, LightStop, MatchGame, MatchPart, NoticeKind,
    sync_rows, with_controller,
};

/// The effects, the drawing playing them, and the lists shown.
pub struct LightState {
    pub(crate) view: LightView,
    pub(crate) clip: ClipState,
    preview: Preview,
    pub(crate) began: Instant,
    /// The keys light up when the page opens: since when; before that, they wait to be seen.
    rising: Option<Instant>,
    dark: bool,
    /// The plain rainbow, drawn softer.
    softly: bool,
    /// Runs while the drawing moves and can be seen.
    timer: slint::Timer,
    presets: Rc<VecModel<LightPreset>>,
    stops: Rc<VecModel<LightStop>>,
    /// The lightings the user kept.
    pub(crate) mine: MyLooks<KeysLook>,
    kept: Rc<VecModel<KeptLook>>,
    /// The part of a match chosen, among those of its game.
    pub(crate) match_part: usize,
    pub(crate) match_games: Rc<VecModel<MatchGame>>,
    pub(crate) match_parts: Rc<VecModel<MatchPart>>,
}

impl Default for LightState {
    fn default() -> Self {
        Self {
            view: LightView::default(),
            clip: ClipState::default(),
            preview: Preview::default(),
            began: Instant::now(),
            rising: None,
            dark: true,
            softly: false,
            timer: slint::Timer::default(),
            presets: Rc::default(),
            stops: Rc::default(),
            mine: MyLooks::default(),
            kept: Rc::default(),
            match_part: 0,
            match_games: Rc::default(),
            match_parts: Rc::default(),
        }
    }
}

impl LightState {
    pub fn load(demo: bool) -> Self {
        Self {
            mine: MyLooks::load_from(crate::keyboard_looks::FILE, demo),
            ..Self::default()
        }
    }

    /// The window shows its lists.
    pub fn bind(&self, window: &crate::AppWindow) {
        let editor = window.global::<LightEditor>();
        editor.set_presets(ModelRc::from(self.presets.clone()));
        editor.set_stops(ModelRc::from(self.stops.clone()));
        editor.set_kept(ModelRc::from(self.kept.clone()));
        crate::match_page::bind(
            window,
            ModelRc::from(self.match_games.clone()),
            ModelRc::from(self.match_parts.clone()),
        );
    }
}

impl Controller {
    /// The lighting shown: the game's own, or the everyday one.
    pub(crate) fn light_shown(&self) -> Option<Light> {
        let details = self.keyboard.details()?;
        Some(self.setup.light().cloned().unwrap_or_else(|| everyday(details)))
    }

    /// The keys a change is for: those chosen, in the keyboard's order; every key when none is.
    pub(crate) fn light_keys(&self) -> Vec<String> {
        let Some(details) = self.keyboard.details() else {
            return Vec::new();
        };
        let every = self.keyboard_chosen.is_empty();
        details
            .keys
            .iter()
            .filter(|key| every || self.keyboard_chosen.contains(&key.key))
            .map(|key| key.key.clone())
            .collect()
    }

    /// A change of the lighting shown.
    pub(crate) fn change_light(&mut self, edit: KeyboardEdit) {
        if self.setup.in_game() {
            if let Some(mut light) = self.light_shown() {
                apply(&mut light, &edit);
                self.change_setup(|setup, _| setup.set_light(light));
            }
        } else {
            self.edit_keyboard(edit);
        }
    }

    pub(crate) fn change_effect(
        &mut self,
        change: impl FnOnce(&mut LightView, &Light, &[String]) -> Option<KeyboardEdit>,
    ) {
        let Some(light) = self.light_shown() else { return };
        let keys = self.light_keys();
        match change(&mut self.light.view, &light, &keys) {
            Some(edit) => self.change_light(edit),
            None => self.show_keyboard(),
        }
    }

    fn show_light_layer(&mut self, layer: i32) {
        self.light.view.layer = Layer::from_index(layer);
        self.light.view.select_stop(0);
        // An invented match is seen from its start.
        self.light.began = Instant::now();
        self.show_keyboard();
    }

    /// Back on the tab, the keys can be chosen.
    pub(crate) fn background_again(&mut self) {
        self.light.view.layer = Layer::Background;
        self.light.view.select_stop(0);
    }

    /// One still colour, whatever the keys showed.
    fn set_still_colour(&mut self, colour: Color) {
        self.change_effect(|view, light, keys| view.set_motion(light, keys, "still"));
        self.set_light_colour(colour);
    }

    fn set_light_colour(&mut self, colour: Color) {
        let colour = Colour([colour.red(), colour.green(), colour.blue()]);
        self.change_effect(|view, light, keys| view.set_colour(light, keys, colour));
    }

    fn set_light_colour_text(&mut self, text: &str) {
        match text.trim().parse::<Colour>() {
            Ok(colour) => self.change_effect(|view, light, keys| view.set_colour(light, keys, colour)),
            Err(error) => {
                if let Some(window) = self.window.upgrade() {
                    self.show_notice(&window, NoticeKind::KeyboardFailed, "", vec![error]);
                }
            }
        }
    }

    /// The tab is left, or another keyboard is shown.
    pub(crate) fn reset_light(&mut self) {
        self.light.view = LightView::default();
        self.light.clip.leave();
        self.light.preview.clear();
        (self.light.rising, self.light.dark) = (None, true);
        self.light.timer.stop();
    }

    /// The keys are chosen on the drawing; on the other layers a click only shows a press.
    pub(crate) fn light_takes_click(&mut self, x: f32, y: f32) -> bool {
        let on_tab = self.setup.tab == Tab::Colours;
        if !on_tab || self.light.view.layer == Layer::Background {
            return false;
        }
        if let (Some(details), Some(id)) = (self.keyboard.details(), self.keyboard.key_at(x, y))
            && let Some(index) = details.keys.iter().position(|key| key.key == id)
        {
            if self.light.view.layer == Layer::Match {
                self.match_takes_click(&id);
            } else {
                self.light.preview.press(index, self.light.began.elapsed());
            }
        }
        true
    }

    /// The tab, with the keys as they show now; the drawing plays if it can be seen.
    pub(crate) fn show_light(&mut self, card: &mut KeyboardCard, caps: &mut [KeyCap]) {
        let Some(window) = self.window.upgrade() else { return };
        let editor = window.global::<LightEditor>();
        let Some(light) = self.light_shown() else {
            self.light.timer.stop();
            return;
        };
        let every: Vec<String> = self
            .keyboard
            .details()
            .map(|details| details.keys.iter().map(|key| key.key.clone()).collect())
            .unwrap_or_default();
        let (whole_preset, whole_motion) = LightView::summary(&light, &every);
        if !self.on_light() {
            // The page still says what the keyboard shows.
            let mut card = editor.get_light();
            (card.whole_preset, card.whole_motion) = (whole_preset, whole_motion);
            editor.set_light(card);
            self.light.timer.stop();
            return;
        }
        let keys = self.light_keys();
        let effects = self.keyboard.details().is_some_and(|details| details.effects);
        let alone = self.keyboard.details().is_some_and(|details| details.plays_alone);
        let still = keys
            .first()
            .and_then(|key| light.keys.get(key))
            .map_or(Color::from_rgb_u8(0, 0, 0), |Colour([red, green, blue])| {
                Color::from_rgb_u8(*red, *green, *blue)
            });
        let mut shown = self.light.view.card(&light, &keys, still);
        (shown.whole_preset, shown.whole_motion) = (whole_preset, whole_motion);
        shown.in_game = self.setup.in_game();
        shown.own = self.setup.light().is_some();
        if shown.own {
            card.brightness = light.brightness.into();
            card.own_lighting = false;
        }
        let presets = self.light.view.presets(&light, &keys, alone);
        shown.beyond = presets.iter().skip(FIRST.len()).any(|preset| preset.chosen);
        shown.at = presets
            .iter()
            .position(|preset| preset.chosen)
            .map_or(-1, |at| at as i32);
        editor.set_light(shown);
        if effects {
            self.light.clip.read_all(&light);
            let clip = self.clip_card(&light, &keys);
            editor.set_clip(clip);
        }
        self.show_matches(&window);
        sync_rows(&self.light.presets, presets);
        let kept = self.kept_looks(&light, effects);
        let on = kept.iter().find(|one| one.chosen);
        editor.set_kept_on(on.map_or(-1, |one| one.id));
        editor.set_kept_name(on.map(|one| one.name.clone()).unwrap_or_default());
        sync_rows(&self.light.kept, kept);
        sync_rows(&self.light.stops, self.light.view.stops(&light, &keys));

        if !effects {
            self.light.preview.clear();
            self.light.timer.stop();
            return;
        }
        if let Some(details) = self.keyboard.details() {
            self.light
                .preview
                .follow(details, &light, &self.light.clip.clips, self.game_chosen());
        }
        if self.light.dark && self.light_seen() {
            (self.light.rising, self.light.dark) = (Some(Instant::now()), false);
        }
        let layer = self.light.view.layer;
        let frame = self.light.preview.frame(layer, self.light_time());
        let since = self.light_since();
        let wide = card.width.max(1.0);
        self.light.softly = editor.get_light().whole_preset == "rainbow" && layer == Layer::Background;
        for (cap, colour) in caps.iter_mut().zip(frame) {
            let colour = if self.light.softly { soft(colour) } else { colour };
            let along = cap.x / wide;
            paint(cap, since.map_or(colour, |since| rising(colour, along, since)));
            cap.chosen &= layer == Layer::Background;
        }
        self.play_light();
    }

    /// The moment shown: the clock while the drawing plays; still, one where every effect is lit.
    fn light_time(&self) -> Duration {
        if self.light_seen() {
            return self.light.began.elapsed();
        }
        if self.light.view.layer == Layer::Match {
            return crate::view::light::MATCH_STILL;
        }
        let period = self
            .light_shown()
            .and_then(|light| light.show.layers.first().map(|layer| layer.effect.period_ms));
        Duration::from_millis(u64::from(period.unwrap_or(0)) / 2)
    }

    fn light_seen(&self) -> bool {
        let view = &self.levels_view;
        view.page == KEYBOARD_PAGE && view.focused && !view.minimized && self.on_light()
    }

    /// Another profile is on: the light goes over the keys once more.
    pub(crate) fn light_again(&mut self) {
        if self.light_seen()
            && self
                .window
                .upgrade()
                .is_some_and(|window| window.global::<crate::Motion>().get_awake())
        {
            self.light.rising = Some(Instant::now());
            self.play_light();
        }
    }

    /// The section shown has the keyboard as it is lit.
    fn on_light(&self) -> bool {
        matches!(self.setup.tab, Tab::Colours | Tab::Stored)
    }

    /// Starts or stops the drawing: something moves, and it can be seen.
    pub(crate) fn play_light(&self) {
        let plays =
            self.light_seen() && (self.light.rising.is_some() || self.light.preview.moves(self.light.view.layer));
        if !plays {
            self.light.timer.stop();
        } else if !self.light.timer.running() {
            self.light.timer.start(slint::TimerMode::Repeated, FRAME, || {
                with_controller(Controller::next_light_frame);
            });
        }
    }

    /// Only the keys whose colour changes are drawn again.
    fn next_light_frame(&mut self) {
        let since = self.light_since();
        let wide = self
            .window
            .upgrade()
            .map_or(1.0, |window| {
                window.global::<crate::KeyboardEditor>().get_keyboard().width
            })
            .max(1.0);
        let frame = self
            .light
            .preview
            .frame(self.light.view.layer, self.light.began.elapsed());
        for (index, colour) in frame.into_iter().enumerate() {
            let Some(mut cap) = self.keyboard_keys.row_data(index) else {
                continue;
            };
            let colour = if self.light.softly { soft(colour) } else { colour };
            let colour = since.map_or(colour, |since| rising(colour, cap.x / wide, since));
            if paint(&mut cap, colour) {
                self.keyboard_keys.set_row_data(index, cap);
            }
        }
        if since.is_some_and(|since| since > RISE) {
            self.light.rising = None;
            self.play_light();
        }
    }

    /// For how long the keys have been lighting up; `None`: they are lit.
    fn light_since(&self) -> Option<Duration> {
        self.light.rising.map(|began| began.elapsed())
    }
}

/// The tab asks for everything through the `LightEditor` global.
pub fn connect(window: &crate::AppWindow) {
    clip_page::connect(window);
    crate::keyboard_looks::connect(window);
    let editor = window.global::<LightEditor>();
    editor.on_show_layer(|layer| with_controller(|c| c.show_light_layer(layer)));
    editor.on_use_preset(|id| {
        with_controller(|c| c.change_effect(|view, light, keys| view.use_preset(light, keys, &id)))
    });
    editor.on_set_still(|colour| with_controller(|c| c.set_still_colour(colour)));
    editor.on_set_motion(|motion| {
        with_controller(|c| c.change_effect(|view, light, keys| view.set_motion(light, keys, &motion)));
    });
    editor.on_set_period(|seconds| {
        let period = milliseconds(seconds, &light_show::PERIODS);
        with_controller(|c| {
            c.change_effect(|view, light, keys| view.change(light, keys, |effect| effect.period_ms = period));
        });
    });
    editor.on_set_angle(|angle| {
        let angle = (angle.round() as u16) % 360;
        with_controller(|c| {
            c.change_effect(|view, light, keys| view.change(light, keys, |effect| effect.angle = angle))
        });
    });
    editor.on_set_size(|size| {
        let size = (size.round() as u16).clamp(*light_show::SIZES.start(), *light_show::SIZES.end());
        with_controller(|c| c.change_effect(|view, light, keys| view.change(light, keys, |effect| effect.size = size)));
    });
    editor.on_set_reverse(|on| {
        with_controller(|c| {
            c.change_effect(|view, light, keys| view.change(light, keys, |effect| effect.reverse = on))
        });
    });
    editor.on_select_stop(|index| {
        with_controller(|c| {
            c.light.view.select_stop(usize::try_from(index).unwrap_or(0));
            c.show_keyboard();
        });
    });
    editor.on_move_stop(|index, at| {
        let index = usize::try_from(index).unwrap_or(0);
        with_controller(|c| c.change_effect(|view, light, keys| view.move_stop(light, keys, index, at)));
    });
    editor.on_add_stop(|at| with_controller(|c| c.change_effect(|view, light, keys| view.add_stop(light, keys, at))));
    editor.on_remove_stop(|| with_controller(|c| c.change_effect(LightView::remove_stop)));
    editor.on_set_colour(|colour| with_controller(|c| c.set_light_colour(colour)));
    editor.on_set_colour_text(|text| with_controller(|c| c.set_light_colour_text(&text)));
    editor.on_set_echo(|echo| {
        with_controller(|c| c.change_effect(|_, light, _| Some(LightView::set_echo(light, &echo))))
    });
    editor.on_set_lasts(|seconds| {
        with_controller(|c| c.change_effect(|_, light, _| LightView::set_lasts(light, seconds)))
    });
    editor.on_set_idle(|kind| {
        with_controller(|c| c.change_effect(|_, light, _| Some(LightView::set_idle(light, &kind))))
    });
    editor.on_set_after(|seconds| {
        with_controller(|c| c.change_effect(|_, light, _| LightView::set_after(light, seconds)))
    });
    editor.on_as_every_day(|| with_controller(|c| c.change_setup(|setup, _| setup.unset())));
}
