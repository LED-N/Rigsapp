//! Taking the pieces chosen, and putting back what was there.
//!
//! A [`Plan`] says both, for each thing: how it is before, and after. It is kept in a file
//! before the first change: undoing works after the window was closed, and even when taking them
//! stopped half way. Undoing leaves alone what the user changed since.

use std::collections::BTreeSet;

use rigsapp_audio::preset::Preset;
use rigsapp_core::actions::{Action, Library};
use rigsapp_core::gamepad;
use rigsapp_core::keyboard_setup::{Part, Setup, Setups};
use rigsapp_core::macros::Macro;
use serde::{Deserialize, Serialize};

use super::fit::Examined;
use super::{Here, Piece};
use crate::profiles::Profile;

/// Where the settings are: the user's files and the service, or a test's.
pub trait Host {
    fn here(&mut self) -> Result<Here, String>;
    /// Refused when there is one of this name.
    fn add_voice(&mut self, name: &str, preset: &Preset) -> Result<(), String>;
    fn remove_voice(&mut self, name: &str) -> Result<(), String>;
    /// Refused when there is one of this name.
    fn add_profile(&mut self, name: &str, profile: &Profile) -> Result<(), String>;
    fn remove_profile(&mut self, name: &str) -> Result<(), String>;
    fn add_macro(&mut self, one: &Macro) -> Result<(), String>;
    fn remove_macro(&mut self, name: &str) -> Result<(), String>;
    fn add_action(&mut self, name: &str, action: &Action) -> Result<(), String>;
    fn remove_action(&mut self, name: &str) -> Result<(), String>;
    fn set_controllers(&mut self, settings: &gamepad::Settings) -> Result<(), String>;
    fn add_game(&mut self, keyboard: &str, name: &str, program: &str) -> Result<(), String>;
    fn remove_game(&mut self, keyboard: &str, program: &str) -> Result<(), String>;
    /// Every day, or (`program`) in a game.
    fn set_part(&mut self, keyboard: &str, program: Option<&str>, part: Part) -> Result<(), String>;
}

/// The controllers' settings of a game, with its title.
type OfGame = (gamepad::Profile, Option<String>);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
enum Change {
    Voice {
        name: String,
        preset: String,
    },
    Profile {
        name: String,
        profile: Profile,
    },
    Macro {
        #[serde(rename = "macro")]
        one: Macro,
    },
    Action {
        name: String,
        action: Action,
    },
    Controller {
        before: Box<gamepad::Profile>,
        after: Box<gamepad::Profile>,
    },
    ControllerGame {
        game: String,
        before: Option<Box<OfGame>>,
        after: Box<OfGame>,
    },
    Part {
        keyboard: String,
        before: Part,
        after: Part,
    },
    Game {
        keyboard: String,
        name: String,
        program: String,
        /// `None`: this game was not there.
        before: Option<Box<Setup>>,
        after: Box<Setup>,
    },
}

/// Settings taken from a file, and what was there before.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    changes: Vec<Change>,
    /// The profile in use before: one of those taken may be since.
    #[serde(default)]
    pub active: Option<String>,
}

/// What taking the pieces `chosen` of `examined` changes in `here`.
pub fn plan(examined: &[Examined], chosen: &BTreeSet<usize>, here: &Here, active: Option<String>) -> Plan {
    let rank = |change: &Change| match change {
        Change::Voice { .. } | Change::Macro { .. } => 0,
        Change::Action { .. } => 2,
        _ => 1,
    };
    let mut changes: Vec<Change> = chosen
        .iter()
        .filter_map(|&at| examined.get(at))
        .filter(|one| one.can_be_taken())
        .filter_map(|one| change(&one.piece, here))
        .collect();
    changes.sort_by_key(rank);
    Plan { changes, active }
}

fn change(piece: &Piece, here: &Here) -> Option<Change> {
    let setups = |id: &str| {
        here.keyboards
            .iter()
            .find(|keyboard| keyboard.id == id)?
            .setups
            .as_ref()
    };
    Some(match piece.clone() {
        Piece::Voice { name, preset } => Change::Voice { name, preset },
        Piece::Profile { name, profile } => Change::Profile { name, profile },
        Piece::Macro { one } => Change::Macro { one },
        Piece::Action { name, action } => Change::Action { name, action },
        Piece::Controller { profile } => Change::Controller {
            before: Box::new(here.controllers.as_ref()?.profile.clone()),
            after: profile,
        },
        Piece::ControllerGame { game, title, profile } => Change::ControllerGame {
            before: of_game(here.controllers.as_ref()?, &game).map(Box::new),
            after: Box::new((*profile, title)),
            game,
        },
        Piece::Keyboard { keyboard, part, .. } => Change::Part {
            before: same_part(&setups(&keyboard)?.everyday, &part),
            after: part,
            keyboard,
        },
        Piece::KeyboardGame {
            keyboard,
            name,
            program,
            setup,
            ..
        } => Change::Game {
            before: setups(&keyboard)?
                .game(&program)
                .map(|game| Box::new(game.setup.clone())),
            after: setup,
            keyboard,
            name,
            program,
        },
        // The first becomes a profile when it is examined; the other is only read.
        Piece::Lights { .. } | Piece::Mouse { .. } => return None,
    })
}

fn of_game(settings: &gamepad::Settings, game: &str) -> Option<OfGame> {
    let profile = settings.games.get(game)?.clone();
    Some((profile, settings.titles.get(game).cloned()))
}

/// What `setup` has in the place of `part`.
fn same_part(setup: &Setup, part: &Part) -> Part {
    match part {
        Part::Touch { .. } => Part::Touch {
            touch: setup.touch.clone(),
        },
        Part::Shortcuts { .. } => Part::Shortcuts {
            shortcuts: setup.shortcuts.clone(),
        },
        Part::Screen { .. } => Part::Screen {
            screen: setup.screen.clone(),
        },
        Part::Light { .. } => Part::Light {
            light: setup.light.clone(),
        },
    }
}

fn parts(setup: &Setup) -> [Part; 4] {
    [
        Part::Touch { touch: None },
        Part::Shortcuts { shortcuts: None },
        Part::Screen { screen: None },
        Part::Light { light: None },
    ]
    .map(|part| same_part(setup, &part))
}

/// Changes only the parts that differ.
fn set_setup(host: &mut impl Host, keyboard: &str, program: &str, from: &Setup, to: &Setup) -> Result<(), String> {
    for (from, to) in parts(from).into_iter().zip(parts(to)) {
        if from != to {
            host.set_part(keyboard, Some(program), to)?;
        }
    }
    Ok(())
}

impl Change {
    /// What the user knows it by.
    fn name(&self) -> String {
        match self {
            Self::Voice { name, .. }
            | Self::Profile { name, .. }
            | Self::Action { name, .. }
            | Self::Game { name, .. } => name.clone(),
            Self::Macro { one } => one.name.clone(),
            Self::ControllerGame { game, after, .. } => after.1.clone().unwrap_or_else(|| game.clone()),
            Self::Controller { .. } => String::new(),
            Self::Part { keyboard, .. } => keyboard.clone(),
        }
    }

    fn take(&self, host: &mut impl Host) -> Result<(), String> {
        match self {
            Self::Voice { name, preset } => host.add_voice(name, &Preset::parse(preset)?),
            Self::Profile { name, profile } => host.add_profile(name, profile),
            Self::Macro { one } => host.add_macro(one),
            Self::Action { name, action } => host.add_action(name, action),
            Self::Controller { after, .. } => {
                let mut settings = controllers(host.here()?)?;
                settings.profile = (**after).clone();
                host.set_controllers(&settings)
            }
            Self::ControllerGame { game, after, .. } => {
                let mut settings = controllers(host.here()?)?;
                put_game(&mut settings, game, Some(after));
                host.set_controllers(&settings)
            }
            Self::Part { keyboard, after, .. } => host.set_part(keyboard, None, after.clone()),
            Self::Game {
                keyboard,
                name,
                program,
                before,
                after,
            } => {
                if before.is_none() {
                    host.add_game(keyboard, name, program)?;
                }
                let was = before.as_deref().cloned().unwrap_or_default();
                set_setup(host, keyboard, program, &was, after).inspect_err(|_| {
                    // Not half of it: the error to say is the first one.
                    let _ = if before.is_none() {
                        host.remove_game(keyboard, program)
                    } else {
                        set_setup(host, keyboard, program, after, &was)
                    };
                })
            }
        }
    }

    /// `false`: left alone, the user changed it since or it is gone.
    fn undo(&self, host: &mut impl Host) -> Result<bool, String> {
        let here = host.here()?;
        let same = str::eq_ignore_ascii_case;
        match self {
            Self::Voice { name, preset } => {
                let taken = Preset::parse(preset)?;
                let known = here.voices.iter().find(|voice| voice.own && same(&voice.name, name));
                if !known.is_some_and(|voice| voice.preset.as_ref() == Some(&taken)) {
                    return Ok(false);
                }
                // A profile kept, or made since, still speaks with it.
                let used = here
                    .profiles
                    .iter()
                    .filter_map(|(_, profile)| profile.as_ref())
                    .any(|profile| {
                        let voice = profile.microphone.as_ref();
                        voice.is_some_and(|voice| same(&voice.preset, name))
                    });
                if used {
                    return Ok(false);
                }
                host.remove_voice(name)?;
            }
            Self::Profile { name, profile } => {
                let known = here.profiles.iter().find(|(known, _)| same(known, name));
                if known.and_then(|(_, known)| known.as_ref()) != Some(profile) {
                    return Ok(false);
                }
                host.remove_profile(name)?;
            }
            Self::Macro { one } => {
                let plays = |action: &Action| matches!(action, Action::PlayMacro { name } if *name == one.name);
                let used = here.library.actions.iter().any(|assigned| plays(&assigned.action));
                if used || here.library.macro_named(&one.name) != Some(one) {
                    return Ok(false);
                }
                host.remove_macro(&one.name)?;
            }
            Self::Action { name, action } => {
                if !holds(&here.library, name, action) {
                    return Ok(false);
                }
                host.remove_action(name)?;
            }
            Self::Controller { before, after } => {
                let mut settings = controllers(here)?;
                if settings.profile != **after {
                    return Ok(false);
                }
                settings.profile = (**before).clone();
                host.set_controllers(&settings)?;
            }
            Self::ControllerGame { game, before, after } => {
                let mut settings = controllers(here)?;
                if settings.games.get(game) != Some(&after.0) {
                    return Ok(false);
                }
                put_game(&mut settings, game, before.as_deref());
                host.set_controllers(&settings)?;
            }
            Self::Part {
                keyboard,
                before,
                after,
            } => {
                let setups = setups(here, keyboard)?;
                if same_part(&setups.everyday, after) != *after {
                    return Ok(false);
                }
                host.set_part(keyboard, None, before.clone())?;
            }
            Self::Game {
                keyboard,
                program,
                before,
                after,
                ..
            } => {
                let setups = setups(here, keyboard)?;
                if setups.game(program).is_none_or(|game| game.setup != **after) {
                    return Ok(false);
                }
                match before {
                    None => host.remove_game(keyboard, program)?,
                    Some(before) => set_setup(host, keyboard, program, after, before)?,
                }
            }
        }
        Ok(true)
    }
}

fn controllers(here: Here) -> Result<gamepad::Settings, String> {
    here.controllers
        .ok_or_else(|| "the controllers' settings cannot be read".to_owned())
}

fn setups(here: Here, keyboard: &str) -> Result<Setups, String> {
    here.keyboards
        .into_iter()
        .find(|known| known.id == keyboard)
        .and_then(|known| known.setups)
        .ok_or_else(|| "this keyboard is not plugged in".to_owned())
}

fn holds(library: &Library, name: &str, action: &Action) -> bool {
    let mut actions = library.actions.iter();
    actions.any(|known| known.name == name && known.action == *action)
}

fn put_game(settings: &mut gamepad::Settings, game: &str, to: Option<&OfGame>) {
    settings.titles.remove(game);
    match to {
        None => {
            settings.games.remove(game);
        }
        Some((profile, title)) => {
            settings.games.insert(game.to_owned(), profile.clone());
            if let Some(title) = title {
                settings.titles.insert(game.to_owned(), title.clone());
            }
        }
    }
}

/// What could not be done: what the user knows it by, and why.
pub type Failed = Vec<(String, String)>;

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.changes.len()
    }

    /// Whether it brought profile `name`.
    pub fn brought(&self, name: &str) -> bool {
        self.changes
            .iter()
            .any(|change| matches!(change, Change::Profile { name: known, .. } if known.eq_ignore_ascii_case(name)))
    }

    /// Makes every change; one that fails does not stop the others, and is in the plan no more.
    pub fn take(&mut self, host: &mut impl Host) -> Failed {
        let mut failed = Vec::new();
        self.changes.retain(|change| match change.take(host) {
            Ok(()) => true,
            Err(error) => {
                failed.push((change.name(), error));
                false
            }
        });
        failed
    }

    /// Puts back what was there, the last change first. Returns what is left alone since the user
    /// changed it, and what could not be undone. Only the latter is still in the plan.
    pub fn undo(&mut self, host: &mut impl Host) -> (Vec<String>, Failed) {
        let (mut left, mut failed) = (Vec::new(), Vec::new());
        let mut again = Vec::new();
        for change in std::mem::take(&mut self.changes).into_iter().rev() {
            match change.undo(host) {
                Ok(true) => {}
                Ok(false) => left.push(change.name()),
                Err(error) => {
                    failed.push((change.name(), error));
                    again.push(change);
                }
            }
        }
        again.reverse();
        self.changes = again;
        (left, failed)
    }
}
