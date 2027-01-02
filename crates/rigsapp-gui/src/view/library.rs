//! What the pages show of the user's actions and macros, and the macro being made: recorded
//! from the keys typed in Rigsapp's own window, then changed step by step. No input or output.

use std::time::Instant;

use rigsapp_core::actions::{Action, Trigger};
use rigsapp_core::macros::{MAX_STEPS, MAX_WAIT, Macro, Play, Step, held, released};
use rigsapp_core::onboard_profile::Strokes;
use rigsapp_ipc::Library;
use slint::SharedString;

use crate::keys::KeyNames;
use crate::{MacroDraft, MacroStep, PcAction, PcMacro};

/// The draft's `play`: one part when pressed, another when released.
const PRESS_AND_RELEASE: i32 = 3;
/// Room left for the keys still held when the macro ends.
const LAST_STEP: usize = MAX_STEPS - 8;

/// The macro being made or changed.
#[derive(Debug, Default)]
struct Draft {
    /// Its name in the library; `None`: a new one.
    known: Option<String>,
    play: Play,
    steps: Vec<Step>,
    release: Vec<Step>,
    in_two_parts: bool,
    on_release: bool,
    chosen: Option<usize>,
    /// Recording, and when the last step was taken.
    recording: Option<Option<Instant>>,
}

impl Draft {
    fn part(&mut self) -> &mut Vec<Step> {
        if self.on_release {
            &mut self.release
        } else {
            &mut self.steps
        }
    }

    fn shown(&self) -> &[Step] {
        if self.on_release { &self.release } else { &self.steps }
    }

    fn is_full(&self) -> bool {
        self.steps.len() + self.release.len() >= LAST_STEP
    }

    /// After the step chosen, or at the end.
    fn add(&mut self, steps: impl IntoIterator<Item = Step>) {
        let end = self.shown().len();
        let mut at = self.chosen.map_or(end, |chosen| (chosen + 1).min(end));
        for step in steps {
            if self.is_full() {
                break;
            }
            self.part().insert(at, step);
            at += 1;
        }
        if self.chosen.is_some() {
            self.chosen = at.checked_sub(1);
        }
    }
}

#[derive(Debug, Default)]
pub struct LibraryView {
    library: Library,
    draft: Option<Draft>,
}

/// Its kind (`PcAction.kind`), and what it opens, writes, plays or applies.
fn kind_of(action: &Action) -> (&'static str, &str) {
    match action {
        Action::Open { target, .. } => ("open", target.as_str()),
        Action::Text { text } => ("text", text.lines().next().unwrap_or_default()),
        Action::PlayMacro { name } => ("macro", name.as_str()),
        Action::ToggleMicrophone => ("microphone", ""),
        Action::ChangeVoice { voice } => ("voice", voice.as_str()),
        // Its ID: the page has its name.
        Action::PlaySound { sound } => ("sound", sound.as_str()),
        Action::StopSounds => ("stop-sounds", ""),
        Action::ApplyProfile { name } => ("profile", name.as_str()),
    }
}

impl LibraryView {
    pub fn receive(&mut self, library: Library) {
        self.library = library;
    }

    pub fn problem(&self) -> SharedString {
        self.library.problem.as_deref().unwrap_or_default().into()
    }

    pub fn actions(&self) -> Vec<PcAction> {
        self.library
            .actions
            .iter()
            .map(|one| {
                let (kind, detail) = kind_of(&one.action);
                PcAction {
                    name: one.name.as_str().into(),
                    kind: kind.into(),
                    detail: detail.into(),
                    taken: self.library.taken.contains(&one.name),
                }
            })
            .collect()
    }

    /// What an action does, in a word (`PcAction.kind`).
    pub fn kind(&self, name: &str) -> &'static str {
        self.action(name).map_or("", |action| kind_of(action).0)
    }

    pub fn action(&self, name: &str) -> Option<&Action> {
        let known = self.library.actions.iter().find(|one| one.name == name);
        known.map(|one| &one.action)
    }

    /// The key that stands for an action.
    pub fn trigger(&self, name: &str) -> Option<Trigger> {
        let known = self.library.actions.iter().find(|one| one.name == name);
        known.map(|one| one.trigger)
    }

    /// The action these keys, sent together, stand for.
    pub fn action_of_keys(&self, keys: &[u8]) -> Option<&str> {
        let trigger = Trigger::of_keys(keys)?;
        let known = self.library.actions.iter().find(|one| one.trigger == trigger);
        known.map(|one| one.name.as_str())
    }

    /// The action a keyboard asks for with these strokes, when it cannot send its key.
    pub fn action_of_strokes(&self, strokes: &Strokes) -> Option<&str> {
        let mut known = self.library.actions.iter();
        known
            .find(|one| Strokes::of_trigger(one.trigger) == *strokes)
            .map(|one| one.name.as_str())
    }

    pub fn macros(&self) -> Vec<PcMacro> {
        let macros = self.library.macros.iter();
        macros
            .map(|one| PcMacro {
                name: one.name.as_str().into(),
                play: play_index(one.play),
                steps: i32::try_from(one.steps).unwrap_or(i32::MAX),
                seconds: (one.duration_ms as f32 / 100.0).round() / 10.0,
            })
            .collect()
    }

    /// A macro to make (`None`), or one of the user's to change.
    pub fn open_macro(&mut self, known: Option<Macro>) {
        self.draft = Some(known.map_or_else(Draft::default, |one| Draft {
            known: Some(one.name),
            play: one.play,
            in_two_parts: !one.release.is_empty(),
            steps: one.steps,
            release: one.release,
            ..Draft::default()
        }));
    }

    pub fn close_macro(&mut self) {
        self.draft = None;
    }

    /// The macro as the user made it, and the name it had. Keys still held are released.
    pub fn finished(&self, name: &str) -> Option<(Macro, Option<String>)> {
        let draft = self.draft.as_ref()?;
        let one = Macro {
            name: name.trim().to_owned(),
            play: draft.play,
            steps: draft.steps.clone(),
            release: if draft.in_two_parts {
                draft.release.clone()
            } else {
                Vec::new()
            },
        };
        Some((one.closed(), draft.known.clone()))
    }

    pub fn draft(&self) -> MacroDraft {
        let Some(draft) = &self.draft else {
            return MacroDraft {
                chosen: -1,
                ..MacroDraft::default()
            };
        };
        MacroDraft {
            open: true,
            known: draft.known.is_some(),
            play: if draft.in_two_parts {
                PRESS_AND_RELEASE
            } else {
                play_index(draft.play)
            },
            on_release: draft.on_release,
            recording: draft.recording.is_some(),
            chosen: draft.chosen.and_then(|chosen| i32::try_from(chosen).ok()).unwrap_or(-1),
            seconds: 0.0,
            full: draft.is_full(),
        }
    }

    pub fn steps(&self, names: &KeyNames) -> Vec<MacroStep> {
        let steps = self.draft.iter().flat_map(|draft| draft.shown());
        steps
            .map(|step| {
                let (kind, text, code, down) = match *step {
                    Step::Key { usage, down } => ("key", names.name(usage), i32::from(usage), down),
                    Step::Button { button, down } => ("button", String::new(), i32::from(button), down),
                    Step::Media { usage, down } => ("media", String::new(), i32::from(usage), down),
                    Step::Wheel { by } => ("wheel", String::new(), i32::from(by), true),
                    Step::Wait { ms } => ("wait", String::new(), i32::from(ms), true),
                };
                MacroStep {
                    kind: kind.into(),
                    text: text.into(),
                    code,
                    down,
                }
            })
            .collect()
    }

    pub fn set_play(&mut self, play: i32) {
        let Some(draft) = &mut self.draft else { return };
        draft.in_two_parts = play == PRESS_AND_RELEASE;
        draft.play = match play {
            1 => Play::WhileHeld,
            2 => Play::UntilPressedAgain,
            _ => Play::Once,
        };
        if !draft.in_two_parts {
            draft.on_release = false;
        }
        draft.chosen = None;
        draft.recording = None;
    }

    pub fn show_part(&mut self, on_release: bool) {
        if let Some(draft) = &mut self.draft {
            draft.on_release = on_release && draft.in_two_parts;
            draft.chosen = None;
            draft.recording = None;
        }
    }

    pub fn record(&mut self, on: bool) {
        let Some(draft) = &mut self.draft else { return };
        if on {
            draft.recording = Some(None);
        } else if draft.recording.take().is_some() {
            // What is held now would stay so: the key that comes up later is not heard.
            let whole: Vec<Step> = draft.shown().to_vec();
            let end: Vec<Step> = held(&whole).into_iter().rev().map(released).collect();
            draft.part().extend(end);
        }
        draft.chosen = None;
    }

    pub fn is_recording(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| draft.recording.is_some())
    }

    /// A key in the window went down or came up while recording.
    pub fn key(&mut self, usage: u8, down: bool, now: Instant) {
        let Some(draft) = &mut self.draft else { return };
        let Some(last) = draft.recording else { return };
        let step = Step::Key { usage, down };
        let since = last.map(|last| now.duration_since(last).as_millis());
        // Up without having gone down here (held since before): nothing to keep.
        if !down && !held(draft.shown()).contains(&Step::Key { usage, down: true }) {
            return;
        }
        if draft.is_full() {
            self.record(false);
            return;
        }
        draft.recording = Some(Some(now));
        let pause = since.map(|ms| u16::try_from(ms).unwrap_or(MAX_WAIT).min(MAX_WAIT));
        if let Some(ms) = pause.filter(|&ms| ms > 0) {
            draft.part().push(Step::Wait { ms });
        }
        draft.part().push(step);
    }

    pub fn add_step(&mut self, kind: &str, code: i32) {
        let Some(draft) = &mut self.draft else { return };
        match kind {
            "button" => {
                if let Ok(button) = u8::try_from(code) {
                    let press = Step::Button { button, down: true };
                    // Held a little, as a hand does: some programs miss a shorter click.
                    draft.add([press, Step::Wait { ms: 30 }, released(press)]);
                }
            }
            "wheel" => draft.add([Step::Wheel {
                by: if code > 0 { 1 } else { -1 },
            }]),
            "wait" => draft.add([Step::Wait { ms: wait(code) }]),
            _ => {}
        }
    }

    pub fn choose_step(&mut self, step: i32) {
        if let Some(draft) = &mut self.draft {
            let step = usize::try_from(step).ok().filter(|&step| step < draft.shown().len());
            draft.chosen = step.filter(|_| draft.chosen != step);
        }
    }

    pub fn set_wait(&mut self, ms: i32) {
        let Some(draft) = &mut self.draft else { return };
        if let Some(chosen) = draft.chosen
            && let Some(Step::Wait { ms: known }) = draft.part().get_mut(chosen)
        {
            *known = wait(ms);
        }
    }

    pub fn set_every_wait(&mut self, ms: i32) {
        let Some(draft) = &mut self.draft else { return };
        for step in draft.part() {
            if let Step::Wait { ms: known } = step {
                *known = wait(ms);
            }
        }
    }

    pub fn move_step(&mut self, later: bool) {
        let Some(draft) = &mut self.draft else { return };
        let Some(chosen) = draft.chosen else { return };
        let to = if later { chosen + 1 } else { chosen.wrapping_sub(1) };
        if to < draft.shown().len() {
            draft.part().swap(chosen, to);
            draft.chosen = Some(to);
        }
    }

    pub fn remove_step(&mut self) {
        let Some(draft) = &mut self.draft else { return };
        if let Some(chosen) = draft.chosen.take()
            && chosen < draft.shown().len()
        {
            draft.part().remove(chosen);
        }
    }

    pub fn clear_steps(&mut self) {
        if let Some(draft) = &mut self.draft {
            draft.part().clear();
            draft.chosen = None;
        }
    }
}

fn play_index(play: Play) -> i32 {
    match play {
        Play::Once => 0,
        Play::WhileHeld => 1,
        Play::UntilPressedAgain => 2,
    }
}

fn wait(ms: i32) -> u16 {
    u16::try_from(ms.max(1)).unwrap_or(MAX_WAIT).min(MAX_WAIT)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rigsapp_core::actions::Assigned;

    use super::*;

    const CTRL: u8 = 0xE0;
    const C: u8 = 0x06;

    #[test]
    fn records_what_is_typed_with_its_pauses() {
        let mut view = LibraryView::default();
        view.open_macro(None);
        view.record(true);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        view.key(C, false, at(0));
        view.key(CTRL, true, at(0));
        view.key(C, true, at(40));
        view.key(C, false, at(90));
        assert!(view.is_recording());
        view.record(false);
        view.key(C, true, at(200));
        let (one, known) = view.finished(" Copy ").unwrap();
        assert_eq!((one.name.as_str(), known, one.check()), ("Copy", None, Ok(())));
        let key = |usage, down| Step::Key { usage, down };
        assert_eq!(
            one.steps,
            [
                key(CTRL, true),
                Step::Wait { ms: 40 },
                key(C, true),
                Step::Wait { ms: 50 },
                key(C, false),
                key(CTRL, false),
            ],
            "Ctrl, still held, is released"
        );
    }

    #[test]
    fn changes_the_steps_one_by_one() {
        let mut view = LibraryView::default();
        view.open_macro(None);
        view.add_step("button", 1);
        view.add_step("wheel", -4);
        let kinds = |view: &LibraryView| {
            let steps = view.steps(&KeyNames::english());
            steps.iter().map(|step| step.kind.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(kinds(&view), ["button", "wait", "button", "wheel"]);
        view.choose_step(1);
        view.set_wait(120);
        assert_eq!(view.steps(&KeyNames::english())[1].code, 120);
        view.move_step(false);
        assert_eq!((kinds(&view)[0].as_str(), view.draft().chosen), ("wait", 0));
        view.remove_step();
        assert_eq!((kinds(&view).len(), view.draft().chosen), (3, -1));
        view.choose_step(0);
        view.add_step("wait", 0);
        assert_eq!(kinds(&view), ["button", "wait", "button", "wheel"]);
        view.set_every_wait(1_000_000);
        assert_eq!(view.steps(&KeyNames::english())[1].code, i32::from(MAX_WAIT));

        view.set_play(PRESS_AND_RELEASE);
        view.show_part(true);
        assert!(kinds(&view).is_empty());
        view.add_step("button", 2);
        assert_eq!(view.finished("Two").unwrap().0.release.len(), 3);
        view.set_play(1);
        let (one, _) = view.finished("Two").unwrap();
        assert_eq!((one.play, one.release.len(), one.check()), (Play::WhileHeld, 0, Ok(())));
    }

    #[test]
    fn never_grows_past_what_a_macro_holds() {
        let mut view = LibraryView::default();
        view.open_macro(None);
        for _ in 0..200 {
            view.add_step("button", 1);
        }
        assert!(view.draft().full);
        assert_eq!(view.finished("Long").unwrap().0.check(), Ok(()));
    }

    #[test]
    fn an_action_is_known_by_its_key() {
        let mut library = rigsapp_core::actions::Library::default();
        let trigger = library.set_action("Mute", Action::ToggleMicrophone).unwrap();
        let mut view = LibraryView::default();
        let actions: Vec<Assigned> = library.actions;
        view.receive(Library {
            actions,
            taken: vec!["Mute".to_owned()],
            ..Library::default()
        });
        assert_eq!(view.trigger("Mute"), Some(trigger));
        assert_eq!(view.action_of_keys(&trigger.keys()), Some("Mute"));
        assert_eq!(view.action_of_keys(&[C]), None);
        let row = &view.actions()[0];
        assert_eq!((row.kind.as_str(), row.taken), ("microphone", true));
    }
}
