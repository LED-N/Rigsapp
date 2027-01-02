//! Made-up actions and macros for `--demo`: changed as the service does, in memory only.

use super::word;
use rigsapp_core::actions::{Action, Library};
use rigsapp_core::macros::{Macro, Step};
use rigsapp_ipc::{LibraryEdit, MacroInfo, ReplyBody, RequestBody};

pub struct DemoLibrary(Library);

impl DemoLibrary {
    pub fn library(&self) -> &Library {
        &self.0
    }

    pub fn new() -> Self {
        let mut library = Library::default();
        let key = |usage, down| Step::Key { usage, down };
        let hello = Macro {
            name: "Emote".to_owned(),
            steps: vec![
                key(0x05, true),
                Step::Wait { ms: 40 },
                key(0x05, false),
                Step::Wait { ms: 250 },
                key(0x1E, true),
                Step::Wait { ms: 40 },
                key(0x1E, false),
            ],
            ..Macro::default()
        };
        let made = library
            .set_macro(hello)
            .and_then(|()| {
                let target = "C:\\Program Files\\Discord\\Discord.exe".to_owned();
                let arguments = String::new();
                library.set_action("Discord", Action::Open { target, arguments })
            })
            .and_then(|_| {
                let target = "C:\\Program Files\\Spotify\\Spotify.exe".to_owned();
                let arguments = String::new();
                library.set_action("Spotify", Action::Open { target, arguments })
            })
            .and_then(|_| {
                let text = word("Bien joué !", "Well played!").to_owned();
                library.set_action("GG", Action::Text { text })
            });
        debug_assert!(made.is_ok(), "{made:?}");
        Self(library)
    }

    pub fn answer(&mut self, request: &RequestBody) -> ReplyBody {
        match request {
            RequestBody::Macro { name } => match self.0.macro_named(name) {
                Some(one) => return ReplyBody::Macro(one.clone()),
                None => return error(format!("there is no macro \"{name}\"")),
            },
            RequestBody::EditLibrary { edit } => {
                if let Err(message) = self.edit(edit.clone()) {
                    return error(message);
                }
            }
            _ => {}
        }
        ReplyBody::Library(rigsapp_ipc::Library {
            actions: self.0.actions.clone(),
            macros: self
                .0
                .macros
                .iter()
                .map(|one| MacroInfo {
                    name: one.name.clone(),
                    play: one.play,
                    steps: one.steps.len() + one.release.len(),
                    duration_ms: one.duration_ms(),
                })
                .collect(),
            ..rigsapp_ipc::Library::default()
        })
    }

    fn edit(&mut self, edit: LibraryEdit) -> Result<(), String> {
        let library = &mut self.0;
        match edit {
            LibraryEdit::SetAction { name, action } => library.set_action(&name, action).map(drop),
            LibraryEdit::RenameAction { name, new } => library.rename_action(&name, &new),
            LibraryEdit::RemoveAction { name } => library.remove_action(&name),
            LibraryEdit::SetMacro { one } => library.set_macro(one),
            LibraryEdit::RenameMacro { name, new } => library.rename_macro(&name, &new),
            LibraryEdit::RemoveMacro { name } => library.remove_macro(&name),
            LibraryEdit::Unknown => Err("not in the demo".to_owned()),
        }
    }
}

fn error(message: String) -> ReplyBody {
    ReplyBody::Error { message }
}
