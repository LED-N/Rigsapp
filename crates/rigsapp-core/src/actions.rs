//! What a mouse button or a key can have the PC do: start a program, open a site, write a
//! text, play a macro or a sound of the soundboard, mute the microphone, apply a Rigsapp profile.
//!
//! No device does these by itself, and Rigsapp never listens to the keyboard or the mouse
//! (principle 2). Each action is instead given a key no keyboard has, F13 to F24, alone or with
//! Ctrl+Shift+Alt: the button is set to send that key, and the service asks Windows for it
//! (`RegisterHotKey`), as any program does for its shortcuts. So it works with every device
//! whose buttons or keys Rigsapp can set.
//!
//! One file, `%APPDATA%\Rigsapp\actions.json`: the actions and the macros the user made.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::macros::{Macro, check_name};
use crate::soundboard::is_id;
use crate::storage;

const FILE: &str = "actions.json";
const MAX_FILE: u64 = 4 * 1024 * 1024;

pub const MAX_MACROS: usize = 64;
/// F13 to F24, twice.
pub const MAX_ACTIONS: usize = 24;
/// In bytes: with every action at its longest, the library still fits in one message of the
/// service's local channel.
pub const MAX_TEXT: usize = 800;
const MAX_TARGET: usize = 400;

/// Longest name of a voice.
const MAX_VOICE: usize = 32;
pub const FIRST_KEY: u8 = 0x68;
const LAST_KEY: u8 = 0x73;
/// Ctrl, Shift and Alt, in the HID modifier byte.
const WITH_MODIFIERS: u8 = 0x07;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Action {
    /// A program, a file, a folder or a site, opened as from Windows' Run window.
    Open {
        target: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        arguments: String,
    },
    /// Written where the user is typing.
    Text {
        text: String,
    },
    /// A macro of this library, by name, played by the PC.
    PlayMacro {
        name: String,
    },
    /// The microphone Rigsapp manages, muted or no longer.
    ToggleMicrophone,
    /// The voice changer's `voice` put on; pressed again, the user's own is back.
    ChangeVoice {
        voice: String,
    },
    ApplyProfile {
        name: String,
    },
    /// A sound of the soundboard, by its id; pressed again while it plays, it stops.
    PlaySound {
        sound: String,
    },
    StopSounds,
}

impl Action {
    /// Checked without the macros there are.
    pub(crate) fn check_alone(&self) -> Result<(), String> {
        match self {
            Self::PlayMacro { name } => check_name(name),
            _ => self.check(&[]),
        }
    }

    fn check(&self, macros: &[Macro]) -> Result<(), String> {
        match self {
            Self::Open { target, arguments } => {
                if target.trim().is_empty() {
                    return Err("choose a program, a file or a site".to_owned());
                }
                if target.len() > MAX_TARGET || arguments.len() > MAX_TARGET {
                    return Err("this path is too long".to_owned());
                }
                if target.chars().chain(arguments.chars()).any(char::is_control) {
                    return Err("a path is on one line".to_owned());
                }
                Ok(())
            }
            Self::Text { text } => {
                if text.is_empty() {
                    return Err("there is no text to write".to_owned());
                }
                if text.len() > MAX_TEXT {
                    return Err(format!("this text is too long (about {MAX_TEXT} characters at most)"));
                }
                if text.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
                    return Err("this text holds signs no keyboard types".to_owned());
                }
                Ok(())
            }
            Self::PlayMacro { name } => macros
                .iter()
                .any(|known| known.name == *name)
                .then_some(())
                .ok_or_else(|| format!("there is no macro \"{name}\"")),
            Self::ToggleMicrophone | Self::StopSounds => Ok(()),
            // Whether it is still there, the service knows.
            Self::PlaySound { sound } => is_id(sound).then_some(()).ok_or_else(|| "choose a sound".to_owned()),
            // Which ones there are, the service knows.
            Self::ChangeVoice { voice } => (!voice.is_empty()
                && voice.len() <= MAX_VOICE
                && voice.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-'))
            .then_some(())
            .ok_or_else(|| "choose a voice".to_owned()),
            Self::ApplyProfile { name } => check_name(name),
        }
    }
}

/// The key that stands for an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    /// HID usage: 0x68 (F13) to 0x73 (F24).
    pub usage: u8,
    /// HID modifier byte: none, or Ctrl+Shift+Alt.
    #[serde(default)]
    pub modifiers: u8,
}

impl Trigger {
    /// From F24 down: programs that offer such keys start from F13.
    pub fn all() -> impl Iterator<Item = Self> {
        [0, WITH_MODIFIERS]
            .into_iter()
            .flat_map(|modifiers| (FIRST_KEY..=LAST_KEY).rev().map(move |usage| Self { usage, modifiers }))
    }

    /// Its Windows virtual key: `VK_F13` to `VK_F24` (`VK_F1` on, for the shortcut that stands
    /// for one: [`shortcut_of`](crate::onboard_profile::shortcut_of)).
    pub const fn virtual_key(self) -> u8 {
        if self.usage >= FIRST_KEY {
            self.usage - FIRST_KEY + 0x7C
        } else {
            self.usage.saturating_sub(0x3A) + 0x70
        }
    }

    /// The keys a keyboard's key sends together for it.
    pub fn keys(self) -> Vec<u8> {
        (0..8)
            .filter(|bit| self.modifiers & (1 << bit) != 0)
            .map(|bit| 0xE0 + bit)
            .chain([self.usage])
            .collect()
    }

    /// The trigger that keys pressed together are, if they are one.
    pub fn of_keys(keys: &[u8]) -> Option<Self> {
        Self::all().find(|trigger| {
            let wanted = trigger.keys();
            wanted.len() == keys.len() && wanted.iter().all(|key| keys.contains(key))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assigned {
    pub name: String,
    pub trigger: Trigger,
    pub action: Action,
}

/// The user's actions and macros.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    #[serde(default)]
    pub actions: Vec<Assigned>,
    #[serde(default)]
    pub macros: Vec<Macro>,
}

impl Library {
    pub fn path() -> io::Result<PathBuf> {
        Ok(storage::folder()?.join(FILE))
    }

    /// Empty when there is no file yet.
    pub fn load() -> io::Result<Self> {
        match storage::load::<Self>(&Self::path()?, MAX_FILE) {
            Ok(library) => {
                library.check().map_err(io::Error::other)?;
                Ok(library)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        storage::save(&Self::path()?, self)
    }

    pub fn check(&self) -> Result<(), String> {
        if self.macros.len() > MAX_MACROS {
            return Err(format!("Rigsapp keeps {MAX_MACROS} macros at most"));
        }
        for (index, one) in self.macros.iter().enumerate() {
            one.check()
                .map_err(|error| format!("macro \"{}\": {error}", one.name))?;
            if self.macros[..index].iter().any(|other| other.name == one.name) {
                return Err(format!("two macros are called \"{}\"", one.name));
            }
        }
        for (index, one) in self.actions.iter().enumerate() {
            check_name(&one.name)?;
            one.action
                .check(&self.macros)
                .map_err(|error| format!("action \"{}\": {error}", one.name))?;
            if !Trigger::all().any(|trigger| trigger == one.trigger) {
                return Err(format!("action \"{}\": not a key an action can have", one.name));
            }
            if self.actions[..index]
                .iter()
                .any(|other| other.name == one.name || other.trigger == one.trigger)
            {
                return Err(format!("two actions share the name or the key of \"{}\"", one.name));
            }
        }
        Ok(())
    }

    /// Adds an action, or gives the one of this name something else to do: it keeps its key, so
    /// the buttons already set to it follow.
    pub fn set_action(&mut self, name: &str, action: Action) -> Result<Trigger, String> {
        check_name(name)?;
        action.check(&self.macros)?;
        if let Some(known) = self.actions.iter_mut().find(|known| known.name == name) {
            known.action = action;
            return Ok(known.trigger);
        }
        let trigger = Trigger::all()
            .find(|trigger| self.actions.iter().all(|known| known.trigger != *trigger))
            .ok_or_else(|| format!("Rigsapp keeps {MAX_ACTIONS} actions at most: remove one first"))?;
        self.actions.push(Assigned {
            name: name.to_owned(),
            trigger,
            action,
        });
        Ok(trigger)
    }

    /// Its key, so its buttons, stay the same.
    pub fn rename_action(&mut self, name: &str, new: &str) -> Result<(), String> {
        check_name(new)?;
        if name != new && self.actions.iter().any(|known| known.name == new) {
            return Err(format!("there is already an action \"{new}\""));
        }
        let known = self.actions.iter_mut().find(|known| known.name == name);
        known.ok_or_else(|| format!("there is no action \"{name}\""))?.name = new.to_owned();
        Ok(())
    }

    pub fn remove_action(&mut self, name: &str) -> Result<(), String> {
        let at = self.actions.iter().position(|known| known.name == name);
        self.actions
            .remove(at.ok_or_else(|| format!("there is no action \"{name}\""))?);
        Ok(())
    }

    /// Adds a macro, or replaces the one of the same name.
    pub fn set_macro(&mut self, new: Macro) -> Result<(), String> {
        let new = new.closed();
        new.check()?;
        if let Some(known) = self.macros.iter_mut().find(|known| known.name == new.name) {
            *known = new;
            return Ok(());
        }
        if self.macros.len() == MAX_MACROS {
            return Err(format!("Rigsapp keeps {MAX_MACROS} macros at most: remove one first"));
        }
        self.macros.push(new);
        Ok(())
    }

    /// The actions that play it follow.
    pub fn rename_macro(&mut self, name: &str, new: &str) -> Result<(), String> {
        check_name(new)?;
        if name != new && self.macro_named(new).is_some() {
            return Err(format!("there is already a macro \"{new}\""));
        }
        let known = self.macros.iter_mut().find(|known| known.name == name);
        known.ok_or_else(|| format!("there is no macro \"{name}\""))?.name = new.to_owned();
        for assigned in &mut self.actions {
            if let Action::PlayMacro { name: played } = &mut assigned.action
                && played == name
            {
                *played = new.to_owned();
            }
        }
        Ok(())
    }

    /// Refused while an action plays it.
    pub fn remove_macro(&mut self, name: &str) -> Result<(), String> {
        let user = self
            .actions
            .iter()
            .find(|known| matches!(&known.action, Action::PlayMacro { name: played } if played == name));
        if let Some(user) = user {
            return Err(format!(
                "the action \"{}\" plays this macro: remove it first",
                user.name
            ));
        }
        let at = self.macros.iter().position(|known| known.name == name);
        self.macros
            .remove(at.ok_or_else(|| format!("there is no macro \"{name}\""))?);
        Ok(())
    }

    /// The action whose key is `trigger`.
    pub fn action_of(&self, trigger: Trigger) -> Option<&Assigned> {
        self.actions.iter().find(|known| known.trigger == trigger)
    }

    pub fn macro_named(&self, name: &str) -> Option<&Macro> {
        self.macros.iter().find(|known| known.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::tests::copy;

    fn site() -> Action {
        Action::Open {
            target: "https://example.com".to_owned(),
            arguments: String::new(),
        }
    }

    #[test]
    fn each_action_gets_its_own_key_and_keeps_it() {
        let mut library = Library::default();
        let first = library.set_action("Site", site()).unwrap();
        assert_eq!((first.usage, first.modifiers, first.virtual_key()), (0x73, 0, 0x87));
        let second = library
            .set_action(
                "Hello",
                Action::Text {
                    text: "Bonjour,\n".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(second.usage, 0x72);
        assert_eq!(library.set_action("Site", Action::ToggleMicrophone).unwrap(), first);
        library.remove_action("Site").unwrap();
        assert_eq!(library.set_action("Other", site()).unwrap(), first, "free again");
        assert_eq!(library.check(), Ok(()));
        for index in 2..MAX_ACTIONS {
            library.set_action(&format!("n{index}"), site()).unwrap();
        }
        assert_eq!(library.actions.last().unwrap().trigger.modifiers, 7);
        assert!(library.set_action("one more", site()).is_err());
        assert_eq!(library.check(), Ok(()));
    }

    #[test]
    fn a_trigger_is_known_from_its_keys() {
        for trigger in Trigger::all() {
            assert_eq!(Trigger::of_keys(&trigger.keys()), Some(trigger));
        }
        assert_eq!(Trigger::of_keys(&[0x73, 0xE0, 0xE1, 0xE2]).unwrap().modifiers, 7);
        assert_eq!(Trigger::of_keys(&[0xE0, 0x73]), None);
        assert_eq!(Trigger::of_keys(&[0x04]), None);
    }

    #[test]
    fn a_macro_in_use_stays() {
        let mut library = Library::default();
        let play = Action::PlayMacro {
            name: "Copy".to_owned(),
        };
        assert!(library.set_action("Copy", play.clone()).is_err());
        library.set_macro(copy()).unwrap();
        library.set_action("Copy", play).unwrap();
        assert!(library.remove_macro("Copy").is_err());
        library.rename_macro("Copy", "Copie").unwrap();
        assert_eq!(library.check(), Ok(()), "the action follows");
        library.rename_macro("Copie", "Copy").unwrap();
        library.rename_action("Copy", "Copy it").unwrap();
        library.rename_action("Copy it", "Copy").unwrap();
        assert!(library.rename_action("nothing", "x").is_err());
        library.remove_action("Copy").unwrap();
        library.remove_macro("Copy").unwrap();
        assert_eq!(library, Library::default());
    }

    #[test]
    fn refuses_what_cannot_be_done() {
        let mut library = Library::default();
        for action in [
            Action::Open {
                target: " ".to_owned(),
                arguments: String::new(),
            },
            Action::Open {
                target: "a\nb".to_owned(),
                arguments: String::new(),
            },
            Action::Text { text: String::new() },
            Action::Text {
                text: "\u{1b}".to_owned(),
            },
            Action::Text {
                text: "x".repeat(MAX_TEXT + 1),
            },
        ] {
            assert!(library.set_action("x", action.clone()).is_err(), "{action:?}");
        }
        let text = serde_json::to_string(&site()).unwrap();
        assert_eq!(text, r#"{"do":"open","target":"https://example.com"}"#);
    }
}
