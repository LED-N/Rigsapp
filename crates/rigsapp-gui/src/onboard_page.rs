//! The keyboard page's tab for the profiles in the keyboard's own memory: read when the tab
//! shows, changed here, written when the user asks.
//!
//! The methods are the controller's (see `keyboard_page.rs`); what the tab shows is worked out
//! in [`crate::view::onboard`].

use std::rc::Rc;

use rigsapp_core::light_show::Colour;
use rigsapp_core::log;
use rigsapp_core::macros::Macro;
use rigsapp_core::onboard_profile::{OnboardAction, Strokes};
use rigsapp_ipc::{ReplyBody, RequestBody};
use slint::{Color, ComponentHandle, ModelRc, VecModel};

use crate::keys::Capture;
use crate::view::keyboard::Chosen;
use crate::view::onboard::OnboardView;
use crate::view::setup::{Names, Tab};
use crate::{Controller, KeyCap, KeyShortcut, LightStop, MouseText, NoticeKind, OnboardEditor, sync_rows};

#[derive(Default)]
pub struct OnboardState {
    pub view: OnboardView,
    stops: Rc<VecModel<LightStop>>,
    rows: Rc<VecModel<KeyShortcut>>,
}

impl Controller {
    /// How many profiles of its own the keyboard shown has, that Rigsapp can change.
    fn onboard_profiles(&self) -> u8 {
        self.keyboard.details().map_or(0, |details| details.onboard)
    }

    /// The tab shows: the profile in use is read, or the one shown again.
    pub(crate) fn onboard_tab_shown(&mut self) {
        if self.setup.tab != Tab::Memory || self.onboard_profiles() == 0 {
            return;
        }
        let request = if self.onboard.view.wants_a_read() {
            let device = self.keyboard.details().map(|details| details.device.clone());
            device.map(|device| self.onboard.view.read(&device, None))
        } else {
            self.onboard.view.refresh()
        };
        if let Some(request) = request {
            self.studio(request);
        }
    }

    /// Another keyboard, or the page is left: nothing of its profiles holds.
    pub(crate) fn forget_onboard(&mut self) {
        self.onboard.view = OnboardView::default();
    }

    pub(crate) fn onboard_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        let shown = self.keyboard.details().map(|details| details.device.as_str());
        let asked = match request {
            RequestBody::Onboard { device, .. }
            | RequestBody::StoreOnboard { device, .. }
            | RequestBody::RestoreOnboard { device, .. }
            | RequestBody::ChooseOnboard { device, .. } => device,
            _ => return,
        };
        if let ReplyBody::Error { message } = &reply {
            log::line(format_args!("Keyboard page, the keyboard's own profiles: {message}"));
        }
        if shown == Some(asked) {
            self.onboard.view.receive(request, reply);
            self.show_keyboard();
        }
    }

    fn change_onboard(&mut self, change: impl FnOnce(&mut OnboardView, &Chosen)) {
        change(&mut self.onboard.view, &self.keyboard_chosen);
        self.show_keyboard();
    }

    fn ask_onboard(&mut self, ask: impl FnOnce(&mut OnboardView, &Chosen) -> Option<RequestBody>) {
        self.capture = None;
        if let Some(request) = ask(&mut self.onboard.view, &self.keyboard_chosen) {
            self.studio(request);
        }
        self.show_keyboard();
    }

    fn set_onboard_colour(&mut self, colour: Colour) {
        let every: Vec<String> = self
            .keyboard
            .details()
            .into_iter()
            .flat_map(|details| &details.keys)
            .map(|key| key.key.clone())
            .collect();
        self.change_onboard(|view, chosen| view.set_colour(colour, chosen, &every));
    }

    fn type_onboard_colour(&mut self, text: &str) {
        match text.trim().parse::<Colour>() {
            Ok(colour) => self.set_onboard_colour(colour),
            Err(error) => self.refuse_onboard(error),
        }
    }

    fn refuse_onboard(&self, error: String) {
        if let Some(window) = self.window.upgrade() {
            self.show_notice(&window, NoticeKind::KeyboardFailed, "", vec![error]);
        }
    }

    fn capture_for_onboard(&mut self, on: bool) {
        self.capture = (on && !self.keyboard_chosen.is_empty()).then(Capture::default);
        self.change_onboard(|view, chosen| view.pick(false, chosen));
    }

    /// The wait for a key gave one.
    pub(crate) fn key_for_onboard(&mut self, usage: u8, modifiers: u8) {
        self.capture = None;
        self.change_onboard(|view, chosen| {
            let action = view.typed(usage, modifiers);
            view.give(chosen, Some(&action));
        });
    }

    /// `true`: the click named the key that the chosen ones do.
    pub(crate) fn onboard_takes_click(&mut self, x: f32, y: f32) -> bool {
        if self.setup.tab != Tab::Memory || !self.onboard.view.is_picking() {
            return false;
        }
        let key = self.keyboard.key_at(x, y);
        self.change_onboard(|view, chosen| view.picked(key, chosen));
        true
    }

    /// What the PC does: the keyboard sends the shortcut that stands for it.
    fn give_onboard_action(&mut self, name: &str) {
        let Some(trigger) = self.library.view.trigger(name) else {
            return;
        };
        let action = OnboardAction::Macro {
            strokes: Strokes::of_trigger(trigger),
        };
        self.capture = None;
        self.change_onboard(|view, chosen| view.give(chosen, Some(&action)));
    }

    pub(crate) fn macro_for_onboard(&mut self, one: &Macro) {
        if let Err(error) = self.onboard.view.macro_read(one) {
            self.refuse_onboard(error);
        }
    }

    /// The tab, and the keys as it marks them.
    pub(crate) fn show_onboard(&self, caps: &mut [KeyCap]) {
        let Some(window) = self.window.upgrade() else { return };
        let french = window.global::<MouseText>().get_french();
        let keys = self.key_titles(french);
        let names = Names {
            keys: &keys,
            usages: &self.key_names,
            library: &self.library.view,
            french,
        };
        let view = &self.onboard.view;
        if self.setup.tab == Tab::Memory {
            let width = self.keyboard.details().and_then(|details| details.width);
            view.mark_keys(caps, width.unwrap_or(1.0), &names);
        }
        sync_rows(&self.onboard.stops, view.stops());
        sync_rows(&self.onboard.rows, view.rows(&names));
        let mut card = view.card(self.onboard_profiles(), &self.keyboard_chosen, &names);
        card.capturing = self.capture.is_some();
        let editor = window.global::<OnboardEditor>();
        editor.set_strip(view.strip());
        editor.set_card(card);
    }
}

fn number(value: i32) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// The tab asks for everything through the `OnboardEditor` global.
pub fn connect(window: &crate::AppWindow, state: &OnboardState) {
    use crate::with_controller;

    let editor = window.global::<OnboardEditor>();
    editor.set_stops(ModelRc::from(state.stops.clone()));
    editor.set_changed_keys(ModelRc::from(state.rows.clone()));

    editor.on_show_profile(|profile| {
        let profile = u8::try_from(profile).unwrap_or(0);
        with_controller(|c| c.ask_onboard(|view, _| view.show_profile(profile)));
    });
    editor.on_store(|| with_controller(|c| c.ask_onboard(|view, _| view.store())));
    editor.on_restore(|| with_controller(|c| c.ask_onboard(|view, _| view.restore())));
    editor.on_choose(|| with_controller(|c| c.ask_onboard(|view, _| view.choose())));
    editor.on_undo(|| with_controller(|c| c.change_onboard(|view, _| view.undo())));
    editor.on_show_part(|part| {
        with_controller(|c| {
            c.capture = None;
            c.change_onboard(|view, _| view.show_part(part));
        });
    });

    editor.on_set_effect(|effect| with_controller(|c| c.change_onboard(|view, _| view.set_effect(&effect))));
    editor.on_set_style(|style| with_controller(|c| c.change_onboard(|view, _| view.set_style(&style))));
    editor.on_set_speed(|speed| with_controller(|c| c.change_onboard(|view, _| view.set_speed(speed))));
    editor.on_set_direction(|to| with_controller(|c| c.change_onboard(|view, _| view.set_direction(&to))));
    editor.on_set_on_release(|on| with_controller(|c| c.change_onboard(|view, _| view.set_on_release(on))));
    editor.on_select_stop(|stop| with_controller(|c| c.change_onboard(|view, _| view.select_stop(number(stop)))));
    editor.on_move_stop(|stop, at| with_controller(|c| c.change_onboard(|view, _| view.move_stop(number(stop), at))));
    editor.on_add_stop(|at| with_controller(|c| c.change_onboard(|view, _| view.add_stop(at))));
    editor.on_remove_stop(|| with_controller(|c| c.change_onboard(|view, _| view.remove_stop())));
    editor.on_set_colour(|colour: Color| {
        let colour = Colour([colour.red(), colour.green(), colour.blue()]);
        with_controller(|c| c.set_onboard_colour(colour));
    });
    editor.on_set_colour_text(|text| with_controller(|c| c.type_onboard_colour(&text)));

    editor.on_show_layer(|with_fn| {
        with_controller(|c| {
            c.capture = None;
            c.change_onboard(|view, _| view.show_layer(with_fn));
        });
    });
    editor.on_capture(|on| with_controller(|c| c.capture_for_onboard(on)));
    editor.on_pick(|on| {
        with_controller(|c| {
            c.capture = None;
            c.change_onboard(|view, chosen| view.pick(on, chosen));
        });
    });
    editor.on_own_action(|| with_controller(|c| c.change_onboard(|view, chosen| view.give(chosen, None))));
    editor.on_clear_key(|key| {
        with_controller(|c| c.change_onboard(|view, _| view.set_action(&[key.to_string()], None)));
    });
    editor.on_give_action(|name| with_controller(|c| c.give_onboard_action(&name)));
    editor.on_give_macro(|name| with_controller(|c| c.ask_onboard(|view, chosen| view.ask_macro(&name, chosen))));

    editor.on_set_off(|off| with_controller(|c| c.change_onboard(|view, chosen| view.set_off(chosen, off))));
    editor.on_set_random(|on| with_controller(|c| c.change_onboard(|view, _| view.set_random(on))));
    editor.on_set_brightness(|level| with_controller(|c| c.change_onboard(|view, _| view.set_brightness(level))));
}
