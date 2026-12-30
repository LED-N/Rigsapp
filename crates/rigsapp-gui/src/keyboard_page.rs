use rigsapp_core::log;
use rigsapp_ipc::{KeyboardDetails, KeyboardEdit};
use slint::ComponentHandle;

use crate::keys::Caps;
use crate::service::Command;
use crate::view::keyboard::choose;
use crate::{Controller, KeyboardEditor, NoticeKind, sync_rows};

pub const KEYBOARD_PAGE: i32 = 3;

impl Controller {
    /// The keyboard of the device base that is plugged in (the page shows the first one).
    pub(crate) fn keyboard_id(&self) -> Option<String> {
        self.home.keyboard().map(|device| device.id.clone())
    }

    /// The page opens: the keyboard read, and "undo my changes" goes back to it as it is now.
    pub(crate) fn open_keyboard_page(&mut self) {
        self.keyboard.clear();
        self.forget_setup();
        self.reset_light();
        self.keyboard_ram = false;
        self.keyboard_chosen.clear();
        if let Some(device) = self.keyboard_id() {
            self.send(Command::ReadKeyboard(device.clone()));
            self.send(Command::MarkKeyboard(device));
        }
        self.show_keyboard();
    }

    /// The page is left: RAM only is never kept, the keyboard shows what it keeps again.
    pub(crate) fn leave_keyboard_page(&mut self) {
        self.leave_keyboard_ram();
        self.keyboard_chosen.clear();
        // The home page draws the everyday colours.
        self.forget_setup();
        self.reset_light();
        self.show_keyboard();
    }

    /// The service is gone: nothing it said of the keyboard holds.
    pub(crate) fn forget_keyboard(&mut self) {
        self.keyboard.clear();
        self.forget_setup();
        self.reset_light();
        self.keyboard_ram = false;
        self.keyboard_chosen.clear();
        self.show_keyboard();
    }

    /// The service's state changed while the page shows: a keyboard plugged in or out, or the
    /// keyboard changed (colours stored, a profile applied).
    pub(crate) fn follow_the_keyboard(&mut self, plugged: bool, changed: bool) {
        let device = self.keyboard_id();
        let shown = self.keyboard.details().map(|details| details.device.clone());
        if plugged && device != shown {
            self.keyboard.clear();
            self.forget_setup();
            self.keyboard_ram = false;
            self.keyboard_chosen.clear();
            if let Some(device) = device {
                self.send(Command::ReadKeyboard(device.clone()));
                self.send(Command::MarkKeyboard(device));
            }
            self.show_keyboard();
        } else if changed && let Some(device) = device {
            self.send(Command::ReadKeyboard(device));
        }
    }

    /// The keyboard as the service has it.
    pub(crate) fn keyboard_read(&mut self, mut details: KeyboardDetails) {
        // A read for a keyboard since unplugged.
        if self.keyboard_id().as_deref() != Some(details.device.as_str()) {
            return;
        }
        // Colours tried by a window since closed: the keyboard shows what it keeps again.
        if details.trial && !self.keyboard_ram {
            log::line("Keyboard page: colours were left on trial, the keyboard shows what it keeps again.");
            self.send(Command::EditKeyboard {
                device: details.device.clone(),
                ram: true,
                edit: KeyboardEdit::EndTrial,
            });
        }
        if let Some(caps) = Caps::now() {
            caps.put_on(&mut details.keys);
        }
        if self.keyboard.has_failed() {
            // It could not be marked either: "Undo my changes" starts from here.
            self.send(Command::MarkKeyboard(details.device.clone()));
        }
        self.keyboard.set(details);
        self.setup_follows();
        self.show_keyboard();
    }

    /// The keyboard could not be read (`change` false) or changed.
    pub(crate) fn keyboard_failed(&mut self, change: bool, error: String) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        // Read for the home page only: the drawing does without its colours.
        if !change && self.levels_view.page == 0 {
            log::line(format_args!("Home page: the keyboard could not be read: {error}"));
            return;
        }
        if !change && self.keyboard.failed(&error) {
            // The page itself says it, with a button to try again.
            self.show_keyboard();
            return;
        }
        let kind = if change {
            // The page shows what was asked: back to what is.
            if let Some(device) = self.keyboard_id() {
                self.send(Command::ReadKeyboard(device));
            }
            NoticeKind::KeyboardFailed
        } else {
            NoticeKind::KeyboardUnread
        };
        self.show_notice(&window, kind, "", vec![error]);
    }

    /// Everything the page shows of the keyboard.
    pub(crate) fn show_keyboard(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        // Keys chosen on a keyboard that is no longer the one shown.
        if let Some(details) = self.keyboard.details() {
            self.keyboard_chosen
                .retain(|id| details.keys.iter().any(|key| &key.key == id));
        }
        let mut card = self
            .keyboard
            .card(self.home.keyboard().is_some(), self.keyboard_ram, &self.keyboard_chosen);
        let french = window.global::<crate::MouseText>().get_french();
        card.chosen_names = self.keyboard.chosen_names(&self.keyboard_chosen, french).into();
        let mut caps = self.keyboard.keys(&self.keyboard_chosen);
        self.show_setup(&mut caps);
        self.show_onboard(&mut caps);
        self.show_light(&mut card, &mut caps);
        sync_rows(&self.keyboard_keys, caps);
        sync_rows(&self.keyboard_groups, self.keyboard.groups(&self.keyboard_chosen));
        window.global::<KeyboardEditor>().set_keyboard(card);
        self.show_welcome();
    }

    /// A click on the drawing, in key units: the key there is chosen (alone, or with the
    /// others when `adding`); beside every key, none is.
    fn click_keyboard(&mut self, x: f32, y: f32, adding: bool) {
        if self.light_takes_click(x, y) || self.onboard_takes_click(x, y) {
            return;
        }
        let keys = self.keyboard.key_at(x, y).into_iter().collect();
        choose(&mut self.keyboard_chosen, keys, adding);
        self.show_keyboard();
    }

    /// A rectangle dragged on the drawing: the keys it touches.
    fn select_keyboard_area(&mut self, corners: (f32, f32, f32, f32), adding: bool) {
        let (x0, y0, x1, y1) = corners;
        if self.light_takes_click(x1, y1) || self.onboard_takes_click(x1, y1) {
            return;
        }
        let keys = self.keyboard.keys_in(x0, y0, x1, y1);
        choose(&mut self.keyboard_chosen, keys, adding);
        self.show_keyboard();
    }

    /// These keys join the chosen ones; all chosen already, they leave.
    fn toggle_keys(&mut self, keys: Vec<String>) {
        choose(&mut self.keyboard_chosen, keys, true);
        self.show_keyboard();
    }

    fn toggle_key_group(&mut self, group: &str) {
        let keys = self.keyboard.group_keys(group);
        self.toggle_keys(keys);
    }

    fn choose_no_key(&mut self) {
        self.keyboard_chosen.clear();
        self.show_keyboard();
    }

    fn set_keyboard_brightness(&mut self, level: i32) {
        if let Ok(level) = u8::try_from(level) {
            self.change_light(KeyboardEdit::Brightness { level });
        }
    }

    /// A change of the user: shown at once, then sent (stored by the service a second after
    /// the last one; with RAM only, just shown by the keyboard).
    pub(crate) fn edit_keyboard(&mut self, edit: KeyboardEdit) {
        let Some(device) = self.keyboard_id() else {
            return;
        };
        let ram = self.keyboard_ram;
        let changed = self.keyboard.show_ahead(&edit, ram);
        // The colour the keys already have: nothing to send. The brightness always goes: the
        // keyboard's own key may have changed it since.
        if !changed && !matches!(edit, KeyboardEdit::Brightness { .. }) {
            return;
        }
        self.show_keyboard();
        self.send(Command::EditKeyboard { device, ram, edit });
    }

    fn set_keyboard_ram(&mut self, on: bool) {
        if on && !self.keyboard_ram && self.keyboard.details().is_some() {
            self.keyboard_ram = true;
            log::line("Keyboard page: RAM only.");
        } else if !on {
            self.leave_keyboard_ram();
        }
        self.show_keyboard();
    }

    /// The keyboard's own lighting instead of Rigsapp's colours, which are forgotten.
    fn give_keyboard_lighting_back(&mut self) {
        self.leave_keyboard_ram();
        self.edit_keyboard(KeyboardEdit::OwnLighting);
    }

    /// Out of RAM only: the keyboard shows what it keeps again (the service's answer shows it
    /// on the page).
    pub(crate) fn leave_keyboard_ram(&mut self) {
        if !self.keyboard_ram {
            return;
        }
        self.keyboard_ram = false;
        let tried = self.keyboard.details().is_some_and(|details| details.trial);
        if tried && let Some(device) = self.keyboard_id() {
            log::line("Keyboard page: RAM only left, the keyboard shows what it keeps again.");
            self.send(Command::EditKeyboard {
                device,
                ram: true,
                edit: KeyboardEdit::EndTrial,
            });
        } else {
            log::line("Keyboard page: RAM only left.");
        }
    }

    /// The keyboard back to how it was when the page opened; what was tried is dropped too.
    fn undo_keyboard(&mut self) {
        self.keyboard_ram = false;
        if let Some(device) = self.keyboard_id() {
            self.send(Command::UndoKeyboardChanges(device));
        }
        self.show_keyboard();
    }
}

/// The keyboard page asks for everything through the `KeyboardEditor` global.
pub fn connect_keyboard_editor(window: &crate::AppWindow) {
    use crate::with_controller;

    let editor = window.global::<KeyboardEditor>();
    editor.on_retry(|| with_controller(|controller| controller.open_keyboard_page()));
    editor.on_click_at(|x, y, adding| with_controller(|controller| controller.click_keyboard(x, y, adding)));
    editor.on_select_area(|x0, y0, x1, y1, adding| {
        with_controller(|controller| controller.select_keyboard_area((x0, y0, x1, y1), adding));
    });
    editor.on_toggle_key(|key| with_controller(|controller| controller.toggle_keys(vec![key.to_string()])));
    editor.on_toggle_group(|group| with_controller(|controller| controller.toggle_key_group(&group)));
    editor.on_choose_none(|| with_controller(Controller::choose_no_key));
    editor.on_set_brightness(|level| with_controller(|controller| controller.set_keyboard_brightness(level)));
    editor.on_set_ram(|on| with_controller(|controller| controller.set_keyboard_ram(on)));
    editor.on_own_lighting(|| with_controller(Controller::give_keyboard_lighting_back));
    editor.on_undo(|| with_controller(Controller::undo_keyboard));
    editor.on_open_backups(crate::open_backups_folder);
}
