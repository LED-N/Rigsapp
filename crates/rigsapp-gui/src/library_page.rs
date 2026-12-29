//! The user's actions and macros, as the keyboard page and the mouse page make and change them
//! (`ui/actions.slint`). Kept by the service; only the macro being made is the window's.
//!
//! The methods are the controller's (see `keyboard_page.rs`); what is shown is worked out in
//! [`crate::view::library`].

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use rigsapp_core::actions::Action;
use rigsapp_core::log;
use rigsapp_ipc::{LibraryEdit, ReplyBody, RequestBody};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::view::library::LibraryView;
use crate::{Controller, LibraryEditor, MacroStep, PcAction, PcMacro, sync_rows};

/// What closes once every change it takes is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Action,
    Macro,
}

#[derive(Default)]
pub struct LibraryState {
    pub view: LibraryView,
    /// Sent one after the other: a name refused stops the rest.
    waiting: VecDeque<LibraryEdit>,
    saving: Option<Form>,
    /// The action in the form, by the name it has in the library; `None`: a new one.
    edited: Option<String>,
    refused: String,
    actions: Rc<VecModel<PcAction>>,
    macros: Rc<VecModel<PcMacro>>,
    steps: Rc<VecModel<MacroStep>>,
    profiles: Rc<VecModel<SharedString>>,
}

impl Controller {
    /// A page that shows them opens, or the service is back.
    pub(crate) fn read_library(&self) {
        self.studio(RequestBody::Library);
    }

    /// The page is left: nothing half made is kept.
    pub(crate) fn close_library(&mut self) {
        self.library.view.close_macro();
        self.library.waiting.clear();
        self.library.saving = None;
        self.library.refused.clear();
        if let Some(window) = self.window.upgrade() {
            let editor = window.global::<LibraryEditor>();
            editor.set_open(false);
            editor.set_form_open(false);
        }
        self.show_library();
    }

    pub(crate) fn library_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        let edited = matches!(request, RequestBody::EditLibrary { .. });
        match reply {
            ReplyBody::Library(library) => {
                self.library.view.receive(library);
                if edited {
                    self.library.refused.clear();
                    self.next_edit();
                    // A macro changed: the keyboard may no longer be able to play it by itself.
                    self.read_setup();
                }
            }
            ReplyBody::Macro(one) if self.onboard.view.awaits_macro(&one.name) => self.macro_for_onboard(&one),
            ReplyBody::Macro(one) => {
                if let Some(window) = self.window.upgrade() {
                    window
                        .global::<LibraryEditor>()
                        .set_macro_name(one.name.as_str().into());
                }
                self.library.view.open_macro(Some(one));
            }
            ReplyBody::Error { message } => {
                self.library.waiting.clear();
                self.library.saving = None;
                self.library.refused = message;
            }
            other => log::line(format_args!("Actions: unexpected reply {other:?}")),
        }
        self.show_library();
        // The keys and the buttons show their actions by name.
        self.show_keyboard();
        self.show_mouse();
    }

    fn next_edit(&mut self) {
        if let Some(edit) = self.library.waiting.pop_front() {
            self.studio(RequestBody::EditLibrary { edit });
            return;
        }
        match self.library.saving.take() {
            Some(Form::Action) => {
                if let Some(window) = self.window.upgrade() {
                    window.global::<LibraryEditor>().set_form_open(false);
                }
            }
            Some(Form::Macro) => self.library.view.close_macro(),
            None => {}
        }
    }

    fn edit_library(&mut self, edits: impl IntoIterator<Item = LibraryEdit>, form: Option<Form>) {
        self.library.waiting = edits.into_iter().collect();
        self.library.saving = form;
        self.next_edit();
    }

    fn open_action(&mut self, name: Option<&str>) {
        let Some(window) = self.window.upgrade() else { return };
        let editor = window.global::<LibraryEditor>();
        self.library.refused.clear();
        self.library.edited = name.map(str::to_owned);
        editor.set_form_known(name.is_some());
        editor.set_form_name(name.unwrap_or_default().into());
        for clear in [
            LibraryEditor::set_form_target,
            LibraryEditor::set_form_arguments,
            LibraryEditor::set_form_text,
            LibraryEditor::set_form_macro,
            LibraryEditor::set_form_profile,
            LibraryEditor::set_form_voice,
            LibraryEditor::set_form_sound,
        ] {
            clear(&editor, SharedString::default());
        }
        let kind = match name.and_then(|name| self.library.view.action(name)) {
            Some(Action::Open { target, arguments }) => {
                editor.set_form_target(target.as_str().into());
                editor.set_form_arguments(arguments.as_str().into());
                0
            }
            Some(Action::Text { text }) => {
                editor.set_form_text(text.as_str().into());
                1
            }
            Some(Action::PlayMacro { name }) => {
                editor.set_form_macro(name.as_str().into());
                2
            }
            Some(Action::ToggleMicrophone) => 3,
            Some(Action::ApplyProfile { name }) => {
                editor.set_form_profile(name.as_str().into());
                4
            }
            Some(Action::ChangeVoice { voice }) => {
                editor.set_form_voice(voice.as_str().into());
                5
            }
            Some(Action::PlaySound { sound }) => {
                editor.set_form_sound(sound.as_str().into());
                6
            }
            Some(Action::StopSounds) => 7,
            None => 0,
        };
        editor.set_form_kind(kind);
        editor.set_form_open(true);
        self.show_library();
    }

    fn save_action(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        let editor = window.global::<LibraryEditor>();
        let action = match editor.get_form_kind() {
            0 => Action::Open {
                // As Explorer copies a path.
                target: editor.get_form_target().trim().trim_matches('"').to_owned(),
                arguments: editor.get_form_arguments().trim().to_owned(),
            },
            1 => Action::Text {
                text: editor.get_form_text().replace("\r\n", "\n"),
            },
            2 => Action::PlayMacro {
                name: editor.get_form_macro().into(),
            },
            3 => Action::ToggleMicrophone,
            5 => Action::ChangeVoice {
                voice: editor.get_form_voice().into(),
            },
            6 => Action::PlaySound {
                sound: editor.get_form_sound().into(),
            },
            7 => Action::StopSounds,
            _ => Action::ApplyProfile {
                name: editor.get_form_profile().into(),
            },
        };
        let name = editor.get_form_name().trim().to_owned();
        let known = self.library.edited.clone();
        if known.as_ref() != Some(&name) && self.library.view.action(&name).is_some() {
            self.library.refused = format!("there is already an action \"{name}\"");
            self.show_library();
            return;
        }
        let rename = known.filter(|known| *known != name).map(|known| {
            // A second try after a refusal starts from the new name.
            self.library.edited = Some(name.clone());
            LibraryEdit::RenameAction {
                name: known,
                new: name.clone(),
            }
        });
        let set = LibraryEdit::SetAction { name, action };
        self.edit_library(rename.into_iter().chain([set]), Some(Form::Action));
    }

    fn save_macro(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        let name = window.global::<LibraryEditor>().get_macro_name();
        let Some((one, known)) = self.library.view.finished(&name) else {
            return;
        };
        let taken = self.library.view.macros().iter().any(|other| other.name == one.name);
        if known.as_ref() != Some(&one.name) && taken {
            self.library.refused = format!("there is already a macro \"{}\"", one.name);
            self.show_library();
            return;
        }
        // Refused here rather than after a rename.
        if let Err(error) = one.check() {
            self.library.refused = error;
            self.show_library();
            return;
        }
        let rename = known
            .filter(|known| *known != one.name)
            .map(|known| LibraryEdit::RenameMacro {
                name: known,
                new: one.name.clone(),
            });
        let set = LibraryEdit::SetMacro { one };
        self.edit_library(rename.into_iter().chain([set]), Some(Form::Macro));
    }

    fn new_macro(&mut self) {
        if let Some(window) = self.window.upgrade() {
            window.global::<LibraryEditor>().set_macro_name(SharedString::default());
        }
        self.library.refused.clear();
        self.change_macro(|view| view.open_macro(None));
    }

    /// The macro being made, changed and shown.
    pub(crate) fn change_macro(&mut self, change: impl FnOnce(&mut LibraryView)) {
        change(&mut self.library.view);
        self.show_library();
    }

    /// `true`: the key went to the macro being recorded.
    pub(crate) fn key_for_macro(&mut self, usage: Option<u8>, pressed: bool, repeat: bool) -> bool {
        if !self.library.view.is_recording() {
            return false;
        }
        if let Some(usage) = usage.filter(|_| !repeat) {
            self.change_macro(|view| view.key(usage, pressed, Instant::now()));
        }
        true
    }

    pub(crate) fn show_library(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        let state = &self.library;
        let mut actions = state.view.actions();
        for one in actions.iter_mut().filter(|one| one.kind == "sound") {
            one.detail = self.sounds.name(&one.detail).into();
        }
        sync_rows(&state.actions, actions);
        sync_rows(&state.macros, state.view.macros());
        sync_rows(&state.steps, state.view.steps(&self.key_names));
        let profiles = self.profile_names.iter().map(|name| name.as_str().into());
        sync_rows(&state.profiles, profiles.collect());
        let editor = window.global::<LibraryEditor>();
        editor.set_draft(state.view.draft());
        editor.set_problem(state.view.problem());
        editor.set_refused(state.refused.as_str().into());
    }

    fn target_chosen(&self, path: &std::path::Path) {
        if let Some(window) = self.window.upgrade() {
            let editor = window.global::<LibraryEditor>();
            editor.set_form_target(path.to_string_lossy().as_ref().into());
            if editor.get_form_name().is_empty()
                && let Some(name) = path.file_stem()
            {
                editor.set_form_name(name.to_string_lossy().as_ref().into());
            }
        }
    }
}

pub fn connect(window: &crate::AppWindow, state: &LibraryState) {
    use crate::with_controller;

    let editor = window.global::<LibraryEditor>();
    editor.set_actions(ModelRc::from(state.actions.clone()));
    editor.set_macros(ModelRc::from(state.macros.clone()));
    editor.set_steps(ModelRc::from(state.steps.clone()));
    editor.set_profiles(ModelRc::from(state.profiles.clone()));

    editor.on_new_action(|| with_controller(|c| c.open_action(None)));
    editor.on_edit_action(|name| with_controller(|c| c.open_action(Some(&name))));
    editor.on_save_action(|| with_controller(Controller::save_action));
    editor.on_remove_action(|name| {
        let name = name.to_string();
        with_controller(|c| c.edit_library([LibraryEdit::RemoveAction { name }], None));
    });
    editor.on_choose_target(choose_target);
    editor.on_new_macro(|| with_controller(Controller::new_macro));
    editor.on_edit_macro(|name| {
        let name = name.to_string();
        with_controller(|c| c.studio(RequestBody::Macro { name }));
    });
    editor.on_save_macro(|| with_controller(Controller::save_macro));
    editor.on_close_macro(|| with_controller(|c| c.change_macro(LibraryView::close_macro)));
    editor.on_remove_macro(|name| {
        let name = name.to_string();
        with_controller(|c| c.edit_library([LibraryEdit::RemoveMacro { name }], None));
    });
    editor.on_set_play(|play| with_controller(|c| c.change_macro(|view| view.set_play(play))));
    editor.on_set_part(|release| with_controller(|c| c.change_macro(|view| view.show_part(release))));
    editor.on_record(|on| with_controller(|c| c.change_macro(|view| view.record(on))));
    editor.on_add_step(|kind, code| with_controller(|c| c.change_macro(|view| view.add_step(&kind, code))));
    editor.on_choose_step(|step| with_controller(|c| c.change_macro(|view| view.choose_step(step))));
    editor.on_set_wait(|ms| with_controller(|c| c.change_macro(|view| view.set_wait(ms))));
    editor.on_set_every_wait(|ms| with_controller(|c| c.change_macro(|view| view.set_every_wait(ms))));
    editor.on_move_step(|later| with_controller(|c| c.change_macro(|view| view.move_step(later))));
    editor.on_remove_step(|| with_controller(|c| c.change_macro(LibraryView::remove_step)));
    editor.on_clear_steps(|| with_controller(|c| c.change_macro(LibraryView::clear_steps)));
}

/// Asks for a program or a file, one dialog at a time.
fn choose_target() {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let asked = std::thread::Builder::new().name("program".to_owned()).spawn(|| {
        let path = crate::setup_page::choose_any_file();
        ASKING.store(false, Ordering::Relaxed);
        if let Some(path) = path {
            // Fails only once the window is closed.
            let _ = slint::invoke_from_event_loop(move || crate::with_controller(|c| c.target_chosen(&path)));
        }
    });
    if let Err(error) = asked {
        ASKING.store(false, Ordering::Relaxed);
        log::line(format_args!("Actions: no dialog for a program ({error})."));
    }
}
