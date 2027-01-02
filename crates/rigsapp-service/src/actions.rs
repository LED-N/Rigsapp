//! The user's actions: a mouse button or a key of a keyboard sends a key no keyboard has (F13
//! to F24), and the service does what the user chose. Windows itself tells the service about
//! those keys and no other (`RegisterHotKey`): nothing listens to the keyboard. No Win32 here:
//! `hands.rs` has the hotkeys and presses the keys, `tray.rs` passes the presses.
//!
//! A keyboard that plays its own macros has no such key: it sends a shortcut that stands for it
//! ([`shortcut_of`]), asked of Windows too, but only while such a keyboard is plugged in.
//!
//! A macro plays on a thread of its own, which exists only while it plays.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rigsapp_core::actions::{Action, Library, Trigger};
use rigsapp_core::macros::{Macro, Play, Step, held, released};
use rigsapp_core::onboard_profile::shortcut_of;
use rigsapp_ipc::protocol::{self, LibraryEdit, MacroInfo, ReplyBody};

use crate::app::{Notice, Wake};
use crate::log;
use crate::strokes::{self, Stroke};
use crate::words::pick;

/// While a macro waits for its button to be let go, the button is looked at this often.
const LOOK: Duration = Duration::from_millis(10);

/// What Windows does for the actions.
pub trait Hands: Send + Sync {
    /// Has Windows tell when `trigger` is pressed. From the window's thread only, as `forget`.
    fn listen(&self, trigger: Trigger) -> Result<(), String>;
    fn forget(&self, trigger: Trigger);
    /// Its key is down now.
    fn is_held(&self, trigger: Trigger) -> bool;
    /// Lets go of Ctrl, Shift and Alt, which a trigger may hold: what follows is not a shortcut.
    fn free_modifiers(&self);
    fn send(&self, strokes: &[Stroke]) -> Result<(), String>;
    /// Opens a program, a file or a site; may take seconds.
    fn open(&self, target: &str, arguments: &str) -> Result<(), String>;
    /// Plays a sound file until its end, or until `stop`.
    fn play_sound(&self, _path: &str, _stop: &AtomicBool) -> Result<(), String> {
        Err("no sound here".to_owned())
    }
    /// Turns one program up or down, in percent (0: its sound off, or on again). Empty: the one in
    /// front.
    fn app_volume(&self, _program: &str, _by: i8) -> Result<(), String> {
        Err("no mixer here".to_owned())
    }
    /// A volume straight to this, in percent: of one program, as above, or of what Windows plays on.
    fn volume_to(&self, _program: Option<&str>, _percent: u8) -> Result<(), String> {
        Err("no mixer here".to_owned())
    }
    /// Where a program runs from, for Windows to open it; its name alone while it does not run.
    fn file_of(&self, program: &str) -> String {
        program.to_owned()
    }
    /// Windows' own notification sound.
    fn ring(&self) {}
}

/// Whether what asked for an action is still held down, for one that is no key of the keyboard:
/// whoever sees it let go says so.
#[derive(Debug, Clone, Default)]
pub struct Grip(Arc<AtomicBool>);

impl Grip {
    pub fn held() -> Self {
        Self(Arc::new(AtomicBool::new(true)))
    }

    pub fn let_go(&self) {
        self.0.store(false, Ordering::Relaxed);
    }

    pub fn is_held(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The same press.
impl PartialEq for Grip {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Grip {}

/// What asked for an action, and may still hold it.
#[derive(Debug, Clone)]
pub enum Source {
    Key(Trigger),
    Grip(Grip),
}

/// What the tray does itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    ToggleMicrophone,
    ChangeVoice(String),
    ApplyProfile(String),
    /// A sound of the soundboard, by its ID.
    PlaySound(String),
    StopSounds,
}

/// Where the user's file is read and written; elsewhere in the tests.
pub struct File {
    pub load: fn() -> std::io::Result<Library>,
    pub save: fn(&Library) -> std::io::Result<()>,
}

const USER_FILE: File = File {
    load: Library::load,
    save: Library::save,
};

struct Playing {
    name: String,
    stop: Sender<()>,
    thread: JoinHandle<()>,
}

pub struct Actions {
    hands: Arc<dyn Hands>,
    wake: Wake,
    file: File,
    library: Library,
    /// Why the user's file could not be read: it is not written over.
    broken: Option<String>,
    /// The triggers Windows tells about.
    listened: Vec<Trigger>,
    /// A keyboard plugged in sends the shortcuts that stand for them.
    shortcuts: bool,
    /// The triggers whose shortcut Windows tells about too.
    shortcuts_listened: Vec<Trigger>,
    playing: Vec<Playing>,
    problems: Receiver<Notice>,
    tell: Sender<Notice>,
}

impl Actions {
    pub fn start(hands: Arc<dyn Hands>, wake: Wake) -> Self {
        Self::with(hands, wake, USER_FILE)
    }

    fn with(hands: Arc<dyn Hands>, wake: Wake, file: File) -> Self {
        let (library, broken) = match (file.load)() {
            Ok(library) => (library, None),
            Err(error) => {
                log::line(format_args!("The user's actions could not be read: {error}"));
                (
                    Library::default(),
                    Some(format!("your actions could not be read: {error}")),
                )
            }
        };
        let (tell, problems) = mpsc::channel();
        let mut actions = Self {
            hands,
            wake,
            file,
            library,
            broken,
            listened: Vec::new(),
            shortcuts: false,
            shortcuts_listened: Vec::new(),
            playing: Vec::new(),
            problems,
            tell,
        };
        actions.follow();
        actions
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    /// Has Windows tell about the keys of the actions there are, and no other.
    fn follow(&mut self) {
        let wanted: Vec<Trigger> = self.library.actions.iter().map(|action| action.trigger).collect();
        self.listened.retain(|trigger| {
            let keep = wanted.contains(trigger);
            if !keep {
                self.hands.forget(*trigger);
            }
            keep
        });
        for action in &self.library.actions {
            if self.listened.contains(&action.trigger) {
                continue;
            }
            match self.hands.listen(action.trigger) {
                Ok(()) => self.listened.push(action.trigger),
                Err(error) => log::line(format_args!(
                    "Action \"{}\": its key (F{}) belongs to another program ({error}).",
                    action.name,
                    action.trigger.virtual_key() - 0x7C + 13
                )),
            }
        }
        self.shortcuts_listened.retain(|trigger| {
            let keep = self.shortcuts && wanted.contains(trigger);
            if !keep {
                self.hands.forget(shortcut_of(*trigger));
            }
            keep
        });
        for trigger in wanted.into_iter().filter(|_| self.shortcuts) {
            if self.shortcuts_listened.contains(&trigger) {
                continue;
            }
            match self.hands.listen(shortcut_of(trigger)) {
                Ok(()) => self.shortcuts_listened.push(trigger),
                Err(error) => log::line(format_args!(
                    "A keyboard's shortcut for an action belongs to another program ({error})."
                )),
            }
        }
    }

    /// Whether a keyboard that sends the shortcuts is plugged in.
    pub fn set_shortcuts(&mut self, plugged: bool) {
        if self.shortcuts != plugged {
            self.shortcuts = plugged;
            self.follow();
        }
    }

    pub fn details(&self) -> ReplyBody {
        let taken = self
            .library
            .actions
            .iter()
            .filter(|action| !self.listened.contains(&action.trigger));
        ReplyBody::Library(protocol::Library {
            taken: taken.map(|action| action.name.clone()).collect(),
            actions: self.library.actions.clone(),
            macros: self
                .library
                .macros
                .iter()
                .map(|one| MacroInfo {
                    name: one.name.clone(),
                    play: one.play,
                    steps: one.steps.len() + one.release.len(),
                    duration_ms: one.duration_ms(),
                })
                .collect(),
            problem: self.broken.clone(),
        })
    }

    pub fn one_macro(&self, name: &str) -> ReplyBody {
        match self.library.macro_named(name) {
            Some(one) => ReplyBody::Macro(one.clone()),
            None => error(format!("there is no macro \"{name}\"")),
        }
    }

    /// `true`: the library changed.
    pub fn edit(&mut self, edit: LibraryEdit) -> (ReplyBody, bool) {
        if let Some(broken) = &self.broken {
            return (error(broken.clone()), false);
        }
        let mut library = self.library.clone();
        let changed = match edit {
            LibraryEdit::SetAction { name, action } => library.set_action(&name, action).map(drop),
            LibraryEdit::RenameAction { name, new } => library.rename_action(&name, &new),
            LibraryEdit::RemoveAction { name } => library.remove_action(&name),
            LibraryEdit::SetMacro { one } => library.set_macro(one),
            LibraryEdit::RenameMacro { name, new } => library.rename_macro(&name, &new),
            LibraryEdit::RemoveMacro { name } => library.remove_macro(&name),
            LibraryEdit::Unknown => Err("this service does not know this change".to_owned()),
        };
        let saved = changed.and_then(|()| {
            if library == self.library {
                return Ok(false);
            }
            (self.file.save)(&library)
                .map(|()| true)
                .map_err(|error| format!("not saved: {error}"))
        });
        match saved {
            Ok(changed) => {
                self.library = library;
                // An action that lost its key to another program may have it back by now.
                self.follow();
                (self.details(), changed)
            }
            Err(message) => (error(message), false),
        }
    }

    /// The key of an action was pressed.
    pub fn pressed(&mut self, trigger: Trigger) -> Option<Asked> {
        let shortcuts = &mut self.shortcuts_listened.iter().copied();
        let stands_for = shortcuts.find(|&known| shortcut_of(known) == trigger);
        let assigned = self.library.action_of(stands_for.unwrap_or(trigger))?.clone();
        self.run(&assigned.name, assigned.action, Source::Key(trigger))
    }

    /// Does `action` (`name`: what the user knows it by), asked for by `source`.
    pub fn run(&mut self, name: &str, action: Action, source: Source) -> Option<Asked> {
        match action {
            Action::Open { target, arguments } => self.on_thread(name, move |hands| {
                hands
                    .open(&target, &arguments)
                    .map_err(|error| format!("{target} did not open: {error}"))
            }),
            Action::Text { text } => self.on_thread(name, move |hands| {
                hands.free_modifiers();
                hands.send(&strokes::text(&text))
            }),
            Action::PlayMacro { name } => self.play(&name, source),
            Action::ToggleMicrophone => return Some(Asked::ToggleMicrophone),
            Action::ChangeVoice { voice } => return Some(Asked::ChangeVoice(voice)),
            Action::ApplyProfile { name } => return Some(Asked::ApplyProfile(name)),
            Action::PlaySound { sound } => return Some(Asked::PlaySound(sound)),
            Action::StopSounds => return Some(Asked::StopSounds),
        }
        None
    }

    fn on_thread(&self, name: &str, work: impl FnOnce(&dyn Hands) -> Result<(), String> + Send + 'static) {
        let (hands, tell, wake) = (Arc::clone(&self.hands), self.tell.clone(), self.wake.clone());
        let title = pick(format!("{name}: not done"), format!("{name}\u{A0}: pas fait"));
        let started = thread::Builder::new().name("action".to_owned()).spawn(move || {
            if let Err(error) = work(&*hands) {
                log::line(format_args!("{title}: {error}"));
                let _ = tell.send(Notice::failed(&title, &error));
                wake();
            }
        });
        if let Err(error) = started {
            log::line(format_args!("{name}: no thread for it ({error})."));
        }
    }

    fn play(&mut self, name: &str, source: Source) {
        self.playing.retain(|playing| !playing.thread.is_finished());
        if let Some(playing) = self.playing.iter().find(|playing| playing.name == name) {
            // Pressed again while it plays: one that repeats stops, one played once goes on.
            let repeats = self.library.macro_named(name).is_none_or(|one| one.play != Play::Once);
            if repeats {
                let _ = playing.stop.send(());
            }
            return;
        }
        let Some(mut one) = self.library.macro_named(name).cloned() else {
            return;
        };
        // Never a key that starts an action: a macro could start itself again and again.
        let starts = |step: &Step| {
            matches!(*step, Step::Key { usage, .. }
                if self.listened.iter().any(|trigger| trigger.usage == usage))
        };
        one.steps.retain(|step| !starts(step));
        one.release.retain(|step| !starts(step));
        let hands = Arc::clone(&self.hands);
        let (stop, stopped) = mpsc::channel();
        let started = thread::Builder::new()
            .name("macro".to_owned())
            .spawn(move || Player::new(&*hands, source, &stopped).play(&one));
        match started {
            Ok(thread) => self.playing.push(Playing {
                name: name.to_owned(),
                stop,
                thread,
            }),
            Err(error) => log::line(format_args!("Macro \"{name}\": no thread for it ({error}).")),
        }
    }

    /// What the user should know since the last call.
    pub fn take_problems(&mut self) -> Vec<Notice> {
        self.problems.try_iter().collect()
    }

    /// Stops the macros, whose keys are let go, and the keys.
    pub fn stop(&mut self) {
        for playing in self.playing.drain(..) {
            drop(playing.stop);
            let _ = playing.thread.join();
        }
        for trigger in self.listened.drain(..) {
            self.hands.forget(trigger);
        }
        for trigger in self.shortcuts_listened.drain(..) {
            self.hands.forget(shortcut_of(trigger));
        }
    }
}

fn error(message: String) -> ReplyBody {
    ReplyBody::Error { message }
}

/// Plays one macro, on its thread.
struct Player<'a> {
    hands: &'a dyn Hands,
    source: Source,
    /// A message, or its sender gone: stop.
    stop: &'a Receiver<()>,
    /// What is pressed now.
    down: Vec<Step>,
}

impl<'a> Player<'a> {
    fn new(hands: &'a dyn Hands, source: Source, stop: &'a Receiver<()>) -> Self {
        Self {
            hands,
            source,
            stop,
            down: Vec::new(),
        }
    }

    fn play(mut self, one: &Macro) {
        self.hands.free_modifiers();
        match one.play {
            Play::Once => {
                if self.steps(&one.steps) && !one.release.is_empty() && self.wait_for_release() {
                    self.steps(&one.release);
                }
            }
            Play::WhileHeld => while self.steps(&one.steps) && self.is_held() {},
            Play::UntilPressedAgain => while self.steps(&one.steps) {},
        }
        // Stopped halfway, or refused by Windows: no key stays down.
        for step in self.down.iter().rev() {
            if let Some(stroke) = strokes::of(released(*step)) {
                let _ = self.hands.send(&[stroke]);
            }
        }
    }

    /// `false`: stopped.
    fn steps(&mut self, steps: &[Step]) -> bool {
        for step in steps {
            let went_on = match *step {
                Step::Wait { ms } => self.wait(Duration::from_millis(ms.into())),
                step => self.press(step),
            };
            if !went_on {
                return false;
            }
        }
        // A macro without a pause must be stoppable too.
        self.wait(Duration::ZERO)
    }

    fn press(&mut self, step: Step) -> bool {
        let Some(stroke) = strokes::of(step) else { return true };
        self.down.push(step);
        self.down = held(&self.down);
        match self.hands.send(&[stroke]) {
            Ok(()) => true,
            Err(error) => {
                log::line(format_args!("A macro stopped: {error}"));
                false
            }
        }
    }

    fn wait(&self, how_long: Duration) -> bool {
        matches!(self.stop.recv_timeout(how_long), Err(RecvTimeoutError::Timeout))
    }

    fn is_held(&self) -> bool {
        match &self.source {
            Source::Key(trigger) => self.hands.is_held(*trigger),
            Source::Grip(grip) => grip.is_held(),
        }
    }

    fn wait_for_release(&self) -> bool {
        while self.is_held() {
            if !self.wait(LOOK) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use super::*;

    #[derive(Default)]
    struct FakeHands {
        listened: Mutex<Vec<Trigger>>,
        taken: Mutex<Vec<Trigger>>,
        held: AtomicBool,
        sent: Mutex<Vec<Stroke>>,
        opened: Mutex<Vec<String>>,
    }

    impl Hands for FakeHands {
        fn listen(&self, trigger: Trigger) -> Result<(), String> {
            if self.taken.lock().unwrap().contains(&trigger) {
                return Err("taken".to_owned());
            }
            self.listened.lock().unwrap().push(trigger);
            Ok(())
        }

        fn forget(&self, trigger: Trigger) {
            self.listened.lock().unwrap().retain(|listened| *listened != trigger);
        }

        fn is_held(&self, _: Trigger) -> bool {
            self.held.load(Ordering::Relaxed)
        }

        fn free_modifiers(&self) {}

        fn send(&self, strokes: &[Stroke]) -> Result<(), String> {
            self.sent.lock().unwrap().extend(strokes);
            Ok(())
        }

        fn open(&self, target: &str, _: &str) -> Result<(), String> {
            self.opened.lock().unwrap().push(target.to_owned());
            if target.contains("nope") {
                return Err("not found".to_owned());
            }
            Ok(())
        }
    }

    const NO_FILE: File = File {
        load: || Ok(Library::default()),
        save: |_| Ok(()),
    };

    fn actions() -> (Actions, Arc<FakeHands>) {
        let hands = Arc::new(FakeHands::default());
        let actions = Actions::with(Arc::clone(&hands) as Arc<dyn Hands>, Arc::new(|| {}), NO_FILE);
        (actions, hands)
    }

    fn wait(until: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !until() {
            assert!(Instant::now() < end, "too long");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn library(reply: ReplyBody) -> protocol::Library {
        match reply {
            ReplyBody::Library(library) => library,
            other => panic!("{other:?}"),
        }
    }

    fn give(actions: &mut Actions, name: &str, action: Action) -> Trigger {
        let edit = LibraryEdit::SetAction {
            name: name.to_owned(),
            action,
        };
        let (reply, changed) = actions.edit(edit);
        assert!(changed);
        let library = library(reply);
        library.actions.iter().find(|known| known.name == name).unwrap().trigger
    }

    fn open(target: &str) -> Action {
        Action::Open {
            target: target.to_owned(),
            arguments: String::new(),
        }
    }

    /// Ctrl held for 5 ms.
    fn hold(name: &str, play: Play) -> LibraryEdit {
        let key = |down| Step::Key { usage: 0xE0, down };
        LibraryEdit::SetMacro {
            one: Macro {
                name: name.to_owned(),
                play,
                steps: vec![key(true), Step::Wait { ms: 10 }, key(false), Step::Wait { ms: 1 }],
                release: Vec::new(),
            },
        }
    }

    fn plays(name: &str) -> Action {
        Action::PlayMacro { name: name.to_owned() }
    }

    #[test]
    fn a_voice_put_on_is_asked_of_the_tray() {
        let (mut actions, _hands) = actions();
        let voice = "robot".to_owned();
        let robot = give(&mut actions, "Robot", Action::ChangeVoice { voice: voice.clone() });
        assert_eq!(actions.pressed(robot), Some(Asked::ChangeVoice(voice)));
    }

    #[test]
    fn only_the_keys_of_the_actions_there_are_are_listened_to() {
        let (mut actions, hands) = actions();
        assert!(hands.listened.lock().unwrap().is_empty());
        let site = give(&mut actions, "Site", open("https://example.com"));
        assert_eq!(*hands.listened.lock().unwrap(), [site]);
        assert_eq!(actions.pressed(site), None);
        wait(|| hands.opened.lock().unwrap().len() == 1);

        let wrong = give(&mut actions, "Wrong", open("nope.exe"));
        actions.pressed(wrong);
        let end = Instant::now() + Duration::from_secs(5);
        let problems = loop {
            let problems = actions.take_problems();
            if !problems.is_empty() || Instant::now() > end {
                break problems;
            }
        };
        assert!(problems[0].text.contains("nope.exe"));

        let mute = give(&mut actions, "Mute", Action::ToggleMicrophone);
        assert_eq!(actions.pressed(mute), Some(Asked::ToggleMicrophone));
        let remove = LibraryEdit::RemoveAction {
            name: "Site".to_owned(),
        };
        assert!(actions.edit(remove).1);
        assert_eq!(actions.pressed(site), None);
        assert_eq!(*hands.listened.lock().unwrap(), [wrong, mute]);

        // The next key belongs to another program: said, and tried again later.
        hands.taken.lock().unwrap().push(site);
        assert_eq!(give(&mut actions, "Other", open("a")), site);
        assert_eq!(library(actions.details()).taken, ["Other"]);
        hands.taken.lock().unwrap().clear();
        give(&mut actions, "Last", open("b"));
        assert!(library(actions.details()).taken.is_empty());
        actions.stop();
        assert!(hands.listened.lock().unwrap().is_empty());
    }

    #[test]
    fn a_keyboard_s_shortcut_starts_the_action_while_it_is_plugged_in() {
        let (mut actions, hands) = actions();
        let mute = give(&mut actions, "Mute", Action::ToggleMicrophone);
        let shortcut = shortcut_of(mute);
        assert_eq!(actions.pressed(shortcut), None);
        actions.set_shortcuts(true);
        assert_eq!(*hands.listened.lock().unwrap(), [mute, shortcut]);
        assert_eq!(actions.pressed(shortcut), Some(Asked::ToggleMicrophone));
        actions.set_shortcuts(false);
        assert_eq!(*hands.listened.lock().unwrap(), [mute]);
        actions.set_shortcuts(true);
        actions.stop();
        assert!(hands.listened.lock().unwrap().is_empty());
    }

    #[test]
    fn a_text_is_written() {
        let (mut actions, hands) = actions();
        let text = give(
            &mut actions,
            "Text",
            Action::Text {
                text: "gg\n".to_owned(),
            },
        );
        actions.pressed(text);
        wait(|| hands.sent.lock().unwrap().len() == 6);
        assert_eq!(*hands.sent.lock().unwrap(), strokes::text("gg\n"));
    }

    #[test]
    fn a_macro_plays_as_long_as_it_should() {
        let (mut actions, hands) = actions();
        let count = || hands.sent.lock().unwrap().len();
        for (name, play) in [
            ("Once", Play::Once),
            ("Held", Play::WhileHeld),
            ("Loop", Play::UntilPressedAgain),
        ] {
            assert!(actions.edit(hold(name, play)).1);
        }
        let once = give(&mut actions, "a", plays("Once"));
        let held = give(&mut actions, "b", plays("Held"));
        let looped = give(&mut actions, "c", plays("Loop"));
        let quiet = |actions: &Actions| wait(|| actions.playing.iter().all(|one| one.thread.is_finished()));

        hands.held.store(true, Ordering::Relaxed);
        actions.pressed(once);
        // A second press while it plays changes nothing.
        actions.pressed(once);
        quiet(&actions);
        assert_eq!(count(), 2);

        actions.pressed(held);
        wait(|| count() > 6);
        hands.held.store(false, Ordering::Relaxed);
        quiet(&actions);
        let before = count();
        assert_eq!(before % 2, 0, "what it began is finished");

        actions.pressed(looped);
        wait(|| count() > before + 4);
        actions.pressed(looped);
        quiet(&actions);
        assert!(matches!(
            hands.sent.lock().unwrap().last(),
            Some(Stroke::Key { down: false, .. })
        ));

        // The service stops while one plays: nothing stays pressed.
        actions.pressed(looped);
        let before = count();
        wait(|| count() > before);
        actions.stop();
        assert!(matches!(
            hands.sent.lock().unwrap().last(),
            Some(Stroke::Key { down: false, .. })
        ));
    }

    #[test]
    fn keys_held_with_the_button_are_let_go_with_it() {
        let (mut actions, hands) = actions();
        let key = |down| Step::Key { usage: 0x1A, down };
        let run = Macro {
            name: "Run".to_owned(),
            play: Play::Once,
            steps: vec![key(true)],
            release: vec![key(false)],
        };
        actions.edit(LibraryEdit::SetMacro { one: run });
        let run = give(&mut actions, "run", plays("Run"));
        hands.held.store(true, Ordering::Relaxed);
        actions.pressed(run);
        wait(|| hands.sent.lock().unwrap().len() == 1);
        thread::sleep(LOOK * 3);
        assert_eq!(hands.sent.lock().unwrap().len(), 1, "as long as the button is held");
        hands.held.store(false, Ordering::Relaxed);
        wait(|| hands.sent.lock().unwrap().len() == 2);
        actions.stop();
    }

    #[test]
    fn a_macro_never_presses_the_key_of_an_action() {
        let (mut actions, hands) = actions();
        let first = give(&mut actions, "first", Action::ToggleMicrophone);
        let one = Macro {
            name: "Itself".to_owned(),
            play: Play::Once,
            steps: vec![
                Step::Key {
                    usage: first.usage,
                    down: true,
                },
                Step::Key {
                    usage: first.usage,
                    down: false,
                },
                Step::Wheel { by: 1 },
            ],
            release: Vec::new(),
        };
        actions.edit(LibraryEdit::SetMacro { one });
        let itself = give(&mut actions, "itself", plays("Itself"));
        actions.pressed(itself);
        wait(|| !hands.sent.lock().unwrap().is_empty());
        assert_eq!(*hands.sent.lock().unwrap(), [Stroke::Wheel { by: 1 }]);
    }

    #[test]
    fn a_file_not_read_is_not_written_over() {
        let file = File {
            load: || Err(io::Error::other("wrong")),
            save: |_| panic!("written over"),
        };
        let mut actions = Actions::with(Arc::new(FakeHands::default()), Arc::new(|| {}), file);
        assert!(library(actions.details()).problem.is_some());
        let (reply, changed) = actions.edit(hold("x", Play::Once));
        assert!(matches!(reply, ReplyBody::Error { .. }) && !changed);
        assert!(matches!(actions.one_macro("x"), ReplyBody::Error { .. }));
    }
}
