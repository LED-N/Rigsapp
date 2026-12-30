//! The first start (`ui/welcome.slint`): the devices plugged in, the background of the window, then
//! a few settings to begin with, each turned on by the user only. Whoever used Rigsapp before never gets it by itself:
//! the settings page shows it again to those who ask.
//!
//! Nothing here is written in a device: the voice, the pointer and the start-up are the PC's, and
//! a keyboard's light is offered only when the keyboard stores no colours (Rigsapp shows them).

use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use rigsapp_core::{log, storage};
use rigsapp_ipc::{KeyboardDetails, KeyboardEdit};
use serde::{Deserialize, Serialize};
use slint::{Global, ModelRc, VecModel};

use crate::service::Command;
use crate::view::gear::each_once;
use crate::view::light::{LightView, everyday};
use crate::{AppWindow, Controller, LightPreset, Welcome, sync_rows, with_controller};

const FILE: &str = "welcome.json";
const MAX_FILE: u64 = 1024;
/// The keyboard lights offered: as different as can be, none that listens or looks.
const LIGHTS: [&str; 3] = ["rainbow", "ice", "dusk"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    /// Skipped or finished.
    done: bool,
}

/// Whether it shows by itself. To ask before anything of this start is written (the window's
/// log is one of the traces of an earlier one).
pub fn is_first_start() -> bool {
    let kept = storage::folder().and_then(|folder| storage::load::<Kept>(&folder.join(FILE), MAX_FILE));
    offered(kept, used_before())
}

/// `used`: Rigsapp ran on this PC before.
fn offered(kept: io::Result<Kept>, used: bool) -> bool {
    match kept {
        // The window was closed before its end: the user did not answer yet.
        Ok(kept) => !kept.done,
        // A file that cannot be read is no reason to bother someone again.
        Err(error) => error.kind() == io::ErrorKind::NotFound && !used,
    }
}

/// The window's log, or a setting made in an earlier version.
fn used_before() -> bool {
    let local = rigsapp_core::user_folders::var("LOCALAPPDATA")
        .map(|folder| PathBuf::from(folder).join("Rigsapp").join("gui.log"));
    let settings = storage::folder().into_iter().flat_map(|folder| {
        ["desk.json", "devices.toml", "profiles", "audio/settings.toml"].map(|file| folder.join(file))
    });
    local.into_iter().chain(settings).any(|path| path.exists())
}

/// Its state, in the controller.
#[derive(Default)]
pub struct WelcomeState {
    open: bool,
    /// The keyboard whose light was chosen here: "as it is" goes back to what it was.
    lit: Option<String>,
    lights: Rc<VecModel<LightPreset>>,
}

impl WelcomeState {
    pub fn is_open(&self) -> bool {
        self.open
    }
}

/// A light can be tried on this keyboard without writing in it.
fn lights_up(details: &KeyboardDetails) -> bool {
    details.effects && !details.stores && details.vendor_app.is_none()
}

fn all_keys(details: &KeyboardDetails) -> Vec<String> {
    details.keys.iter().map(|key| key.key.clone()).collect()
}

fn lights(details: &KeyboardDetails) -> Vec<LightPreset> {
    let presets = LightView::default().presets(&everyday(details), &all_keys(details), details.plays_alone);
    LIGHTS
        .iter()
        .filter_map(|id| presets.iter().find(|preset| preset.preset == *id).cloned())
        .collect()
}

impl Controller {
    fn open_welcome(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        self.welcome.open = true;
        self.welcome.lit = None;
        self.dismiss_notice();
        // It ends there, and the keyboard is read for that page.
        window.set_page(0);
        let shown = Welcome::get(&window);
        shown.set_step(0);
        shown.set_lights(ModelRc::from(self.welcome.lights.clone()));
        self.read_pointer();
        // Before the service answers, its first state asks for them.
        if window.get_connection() == crate::Connection::Connected {
            self.send(Command::ReadMicrophones);
        }
        self.show_welcome();
        shown.set_open(true);
        log::line("First steps shown.");
    }

    fn leave_welcome(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        self.welcome.open = false;
        // Its level meter is gone with it.
        self.meter_on_screen(0, "welcome", false);
        Welcome::get(&window).set_open(false);
        if !window.get_demo() {
            keep(true);
        }
        log::line("First steps left.");
    }

    /// What the choices depend on, and the keyboard's light, as they are now; nothing to do while it is closed.
    pub(crate) fn show_welcome(&self) {
        let Some(window) = self.window.upgrade().filter(|_| self.welcome.open) else {
            return;
        };
        let shown = Welcome::get(&window);
        let gear = each_once(self.home.gear(&crate::Overview::get(&window).get_webcam()));
        shown.set_mouse(gear.iter().any(|device| device.kind == "mouse"));
        shown.set_battery(gear.iter().any(|device| device.wireless && device.percent >= 0));

        let keyboard = self.home.keyboard().map(|device| device.id.as_str());
        let details = self
            .keyboard
            .details()
            .filter(|details| keyboard == Some(details.device.as_str()) && lights_up(details));
        shown.set_keyboard(details.map(|details| details.name.as_str()).unwrap_or_default().into());
        shown.set_lit(details.is_some_and(|details| self.welcome.lit.as_ref() == Some(&details.device)));
        sync_rows(&self.welcome.lights, details.map(lights).unwrap_or_default());
    }

    fn light_from_welcome(&mut self, preset: &str) {
        let Some(details) = self.keyboard.details().filter(|details| lights_up(details)) else {
            return;
        };
        let (device, keys) = (details.device.clone(), all_keys(details));
        self.dismiss_notice();
        if preset.is_empty() {
            if self.welcome.lit.take().is_some() {
                self.send(Command::UndoKeyboardChanges(device));
            }
        } else if let Some(effect) = rigsapp_core::light_show::preset(preset) {
            if self.welcome.lit.as_ref() != Some(&device) {
                self.send(Command::MarkKeyboard(device.clone()));
                self.welcome.lit = Some(device);
            }
            self.edit_keyboard(KeyboardEdit::Effect {
                keys,
                effect: Some(effect),
            });
        }
        self.show_welcome();
    }
}

fn keep(done: bool) {
    let written = storage::folder().and_then(|folder| storage::save(&folder.join(FILE), &Kept { done }));
    if let Err(error) = written {
        log::line(format_args!("{FILE} not written: {error}"));
    }
}

/// `first`: it shows at once.
pub fn connect(window: &AppWindow, first: bool) {
    let shown = Welcome::get(window);
    shown.on_start(|| with_controller(Controller::open_welcome));
    shown.on_leave(|| with_controller(Controller::leave_welcome));
    shown.on_point(|what| {
        with_controller(|controller| {
            if let Some(window) = controller.window.upgrade() {
                controller.desk.show_about(&window, &what);
            }
        });
    });
    shown.on_light(|preset| with_controller(|controller| controller.light_from_welcome(&preset)));
    if first {
        if !window.get_demo() {
            // The traces of this very start must not pass for an earlier one.
            keep(false);
        }
        with_controller(Controller::open_welcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_user_gets_it_and_until_they_answer() {
        let missing = || Err(io::Error::from(io::ErrorKind::NotFound));
        assert!(offered(missing(), false), "the very first start");
        assert!(!offered(missing(), true), "an update for someone who has Rigsapp");
        assert!(offered(Ok(Kept { done: false }), true), "closed before the end");
        assert!(!offered(Ok(Kept { done: true }), true));
        assert!(!offered(Err(io::Error::from(io::ErrorKind::InvalidData)), false));
    }

    #[test]
    fn every_light_offered_exists_and_neither_listens_nor_looks() {
        use rigsapp_core::light_show::{Motion, preset};
        for id in LIGHTS {
            let motion = preset(id).expect(id).motion;
            assert!(!matches!(motion, Motion::Spectrum | Motion::Mirror), "{id}");
        }
    }
}
