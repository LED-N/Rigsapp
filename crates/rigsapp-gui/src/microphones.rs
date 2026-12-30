//! Which microphone it is. Many tell Windows no more than "USB PnP Audio Device" (some FIFINE
//! T669 among them): their name finds no drawing, and the user may say which one they have. What
//! they said is kept by the name Windows gives, whatever the port.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rigsapp_core::{log, storage};
use slint::{Global, ModelRc, SharedString, VecModel};

use crate::drawings::{self, Model};
use crate::sound_cards::{self, Place};
use crate::view::short_device_name;
use crate::{AppWindow, MicrophoneModels, MicrophoneRow, with_controller};

const KIND: &str = "microphone";
/// What is kept for a microphone plugged into a sound card, in place of a model.
const SOUND_CARD: &str = "sound-card";
const FILE: &str = "microphones.json";
const MAX_FILE: u64 = 64 * 1024;

/// The model of each microphone the user named, by the name Windows gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told(BTreeMap<String, String>);

/// A microphone as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    /// The id of its drawing, empty without one.
    pub model: &'static str,
    /// The user said which one it is.
    pub told: bool,
}

/// "Microphone (2- USB PnP Audio Device)": "usb pnp audio device". Windows numbers a device
/// plugged into another port.
fn key(windows: &str) -> String {
    let short = short_device_name(windows);
    let bare = short
        .split_once("- ")
        .filter(|(number, _)| !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()))
        .map_or(short, |(_, rest)| rest);
    bare.to_lowercase()
}

/// The microphones that can be named, in the order of their titles.
fn models() -> Vec<&'static Model> {
    let mut models: Vec<_> = drawings::all()
        .iter()
        .filter(|model| model.kind == KIND && !model.names.is_empty())
        .collect();
    models.sort_by_key(|model| model.title.to_lowercase());
    models
}

impl Told {
    pub fn load() -> Self {
        file().map_or_else(Self::default, |path| Self(storage::load_mended(&path, MAX_FILE)))
    }

    /// `windows`: the name Windows gives it, whole.
    pub fn named(&self, windows: &str) -> Named {
        let short = short_device_name(windows);
        if let Some(model) = drawings::named(KIND, short) {
            return Named {
                name: short.to_owned(),
                model: model.id,
                told: false,
            };
        }
        // Another version may have known other drawings.
        let told = self.0.get(&key(windows)).and_then(|id| drawings::of(id));
        match told.filter(|model| model.kind == KIND) {
            Some(model) => Named {
                name: model.title.to_owned(),
                model: model.id,
                told: true,
            },
            None => Named {
                name: short.to_owned(),
                model: "",
                told: self.is_card(windows),
            },
        }
    }

    fn is_card(&self, windows: &str) -> bool {
        self.0.get(&key(windows)).is_some_and(|told| told == SOUND_CARD)
    }

    /// The sound card this input or output belongs to: by its name, or as the user said of the
    /// microphone of the same name.
    pub fn card(&self, windows: &str) -> Option<Place> {
        sound_cards::place(windows).or_else(|| self.is_card(windows).then_some(Place::Unsure))
    }

    /// The user says which one it is, by the id of its model; `None`: none of those known.
    fn tell(&mut self, windows: &str, model: Option<&str>) {
        match model {
            Some(model) => self.0.insert(key(windows), model.to_owned()),
            None => self.0.remove(&key(windows)),
        };
    }
}

fn file() -> Option<PathBuf> {
    storage::folder().ok().map(|folder| folder.join(FILE))
}

/// The microphones the pages list, in the same order.
pub fn show(window: &AppWindow, told: &Told, windows: &[String]) {
    let row = |windows: &String| {
        let named = told.named(windows);
        MicrophoneRow {
            windows: windows.into(),
            model: named.model.into(),
            told: named.told,
            card: sound_cards::shown(told.card(windows)),
        }
    };
    MicrophoneModels::get(window).set_rows(ModelRc::new(VecModel::from_iter(windows.iter().map(row))));
}

pub fn connect(window: &AppWindow) {
    let global = MicrophoneModels::get(window);
    let titles = models().into_iter().map(|model| SharedString::from(model.title));
    global.set_titles(ModelRc::new(VecModel::from_iter(titles)));
    let demo = window.get_demo();
    global.on_tell(move |windows, place| {
        let model = match usize::try_from(place) {
            Ok(at) => models().get(at).map(|model| model.id),
            Err(_) => (place == -2).then_some(SOUND_CARD),
        };
        with_controller(|controller| {
            controller.home.told.tell(&windows, model);
            if !demo
                && let Some(path) = file()
                && let Err(error) = storage::save(&path, &controller.home.told.0)
            {
                log::line(format_args!("Which microphone it is could not be kept: {error}"));
            }
            controller.microphones_named();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_microphone_that_names_itself_is_known() {
        let told = Told::default();
        let model = |name| told.named(name).model;
        assert_eq!(model("Microphone (FIFINE T669 Microphone)"), "t669");
        assert_eq!(model("Microphone (2- fifine K669B)"), "k669b");
        assert_eq!(model("Microphone (Yeti Classic)"), "yeti");
        assert_eq!(model("Microphone (USB PnP Audio Device)"), "");
        // Several models say only this.
        assert_eq!(model("Microphone (fifine Microphone)"), "");
    }

    #[test]
    fn the_user_says_which_one_it_is_once_for_every_port() {
        let mut told = Told::default();
        let models = models();
        let t669 = models.iter().find(|model| model.id == "t669").map(|model| model.id);
        told.tell("Microphone (USB PnP Audio Device)", t669);
        let named = told.named("Microphone (3- USB PnP Audio Device)");
        assert_eq!(
            (named.name.as_str(), named.model, named.told),
            ("FIFINE T669", "t669", true)
        );
        // What a device says of itself comes first.
        assert!(!told.named("Microphone (Yeti Classic)").told);
        told.tell("Microphone (3- USB PnP Audio Device)", None);
        assert_eq!(told, Told::default());
        assert_eq!(
            told.named("Microphone (USB PnP Audio Device)").name,
            "USB PnP Audio Device"
        );
    }

    #[test]
    fn a_microphone_plugged_into_a_card_without_a_name_is_said_so() {
        let mut told = Told::default();
        let name = "Microphone (USB PnP Audio Device)";
        assert_eq!(told.card(name), None);
        told.tell(name, Some(SOUND_CARD));
        assert_eq!(told.card(name), Some(Place::Unsure));
        // Its output too.
        assert_eq!(told.card("Speakers (2- USB PnP Audio Device)"), Some(Place::Unsure));
        let named = told.named(name);
        assert_eq!(
            (named.name.as_str(), named.model, named.told),
            ("USB PnP Audio Device", "", true)
        );
        told.tell(name, None);
        assert_eq!(told, Told::default());
        // One that names itself needs nothing said.
        assert_eq!(told.card("Mic 1/2 (EVO4)"), Some(Place::App("EVO")));
        assert!(!told.named("Mic 1/2 (EVO4)").told);
    }

    #[test]
    fn every_microphone_to_choose_from_has_a_title() {
        let models = models();
        assert!(models.len() > 20);
        assert!(models.iter().all(|model| !model.title.is_empty()));
    }
}
