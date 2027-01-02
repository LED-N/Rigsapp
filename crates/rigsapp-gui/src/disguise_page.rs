//! The voice changer of the microphone page (`ui/disguise.slint`): the voice worn is the
//! service's; what the user just clicked is shown at once, until its next state.
//!
//! The methods are the controller's (see `keyboard_page.rs`).

use std::rc::Rc;

use rigsapp_audio::dsp::DISGUISES;
use rigsapp_ipc::Disguise;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::service::Command;
use crate::{AppWindow, Controller, DisguiseEditor, with_controller};

/// The voices the page shows at a glance, before "More voices".
const USUAL: [&str; 11] = [
    "squirrel",
    "helium",
    "low",
    "robot",
    "tuned",
    "crowd",
    "radio",
    "phone",
    "megaphone",
    "underwater",
    "cathedral",
];

fn first_the_usual_ones() -> Vec<SharedString> {
    let others = DISGUISES.into_iter().filter(|voice| !USUAL.contains(voice));
    USUAL.into_iter().chain(others).map(Into::into).collect()
}

pub fn connect(window: &AppWindow) {
    let editor = window.global::<DisguiseEditor>();
    let voices: Vec<SharedString> = first_the_usual_ones();
    editor.set_voices(ModelRc::from(Rc::new(VecModel::from(voices))));
    editor.on_wear(|voice| with_controller(|controller| controller.wear(&voice)));
    editor.on_adjust(|pitch, timbre, strength| {
        with_controller(|controller| controller.adjust_disguise(pitch, timbre, strength));
    });
}

impl Controller {
    /// `voice` as made; empty: the user's own.
    fn wear(&mut self, voice: &str) {
        self.set_disguise((!voice.is_empty()).then(|| Disguise {
            voice: voice.to_owned(),
            pitch: 0,
            timbre: 0,
            strength: 100,
        }));
    }

    fn adjust_disguise(&mut self, pitch: i32, timbre: i32, strength: i32) {
        let Some(worn) = self.disguise() else { return };
        let adjusted = Disguise {
            pitch: pitch.clamp(-12, 12) as i8,
            timbre: timbre.clamp(-12, 12) as i8,
            strength: strength.clamp(20, 150) as u8,
            ..worn.clone()
        };
        if adjusted != *worn {
            self.set_disguise(Some(adjusted));
        }
    }

    fn set_disguise(&mut self, disguise: Option<Disguise>) {
        self.disguise_wanted = Some(disguise.clone());
        if let Some(window) = self.window.upgrade() {
            self.show_disguise(&window);
        }
        self.send(Command::SetDisguise(disguise));
    }

    fn disguise(&self) -> Option<&Disguise> {
        match &self.disguise_wanted {
            Some(wanted) => wanted.as_ref(),
            None => self.home.disguise(),
        }
    }

    pub(crate) fn show_disguise(&self, window: &AppWindow) {
        let editor = window.global::<DisguiseEditor>();
        let worn = self.disguise();
        editor.set_worn(worn.map(|worn| worn.voice.as_str().into()).unwrap_or_default());
        editor.set_pitch(worn.map_or(0, |worn| worn.pitch.into()));
        editor.set_timbre(worn.map_or(0, |worn| worn.timbre.into()));
        editor.set_strength(worn.map_or(100, |worn| worn.strength.into()));
    }
}
