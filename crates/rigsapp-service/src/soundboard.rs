//! The soundboard: the user's own sounds, played into the microphone the others hear and, for
//! the user, into their headset. No Win32 here: `hands.rs` asks Windows for the shortcuts,
//! `tray.rs` passes what is pressed and hands the microphone's part to the app's voice.
//!
//! A sound is read from its file each time it starts (a few milliseconds): none stays in memory.
//! Without a sound playing, nothing runs: the headset's output is only open while one is heard
//! there, and closed a second later.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Instant;
use std::{fs, io};

use rigsapp_audio::DeviceInfo;
use rigsapp_audio::board::{BoardCommand, BoardEvent, BoardPlayer, Play, Sound};
use rigsapp_audio::sound_file::{self, Imported, Refusal};
use rigsapp_core::actions::Trigger;
use rigsapp_core::soundboard::{self, Board, Edit, Kept, Refused};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{ReplyBody, SoundsDetails};

use crate::actions::Hands;
use crate::app::Wake;
use crate::log;

/// Where the user's sounds are; elsewhere in the tests.
pub struct Files {
    pub load: fn() -> io::Result<Board>,
    pub save: fn(&Board) -> io::Result<()>,
    pub folder: PathBuf,
}

impl Files {
    fn of_the_user() -> io::Result<Self> {
        Ok(Self {
            load: Board::load,
            save: Board::save,
            folder: Board::folder()?,
        })
    }
}

/// What plays the sounds for the user.
trait Headset {
    fn send(&self, command: BoardCommand);
}

impl Headset for BoardPlayer {
    fn send(&self, command: BoardCommand) {
        Self::send(self, command);
    }
}

type Told = Box<dyn FnMut(BoardEvent) + Send>;
type Opener = Box<dyn Fn(&DeviceInfo, Told) -> Result<Box<dyn Headset>, String>>;

/// A client of the local channel and its request, answered once the sound is added.
pub type Asker = (ClientId, u32);

/// Who is to hear a sound, when it starts.
pub struct Listeners<F> {
    /// The microphone sends to the others now.
    pub on_air: bool,
    /// Only the user, to try a sound.
    pub only_me: bool,
    /// The user's headset: looked for only when it is needed.
    pub headset: F,
}

struct Playing {
    number: u64,
    id: String,
    in_microphone: bool,
    in_headset: bool,
    started: Instant,
    /// Its file is still being read: nothing plays it yet.
    waiting: bool,
    /// Asked to stop: it is not playing any more for whoever asks.
    stopping: bool,
}

enum News {
    /// From the headset opened as this one.
    Headset(u64, BoardEvent),
    Added {
        asker: Asker,
        file: PathBuf,
        result: Result<Imported, Refusal>,
    },
    /// The file of a sound asked for, read.
    Read { number: u64, result: Result<Sound, String> },
}

/// What the sounds whose file was read since the last call ask for.
#[derive(Default)]
pub struct Started {
    /// For the microphone.
    pub commands: Vec<BoardCommand>,
    /// Why some do not play.
    pub failed: Vec<String>,
}

pub struct Soundboard {
    hands: Arc<dyn Hands>,
    wake: Wake,
    files: Option<Files>,
    open: Opener,
    board: Board,
    /// Why the user's file could not be read: it is not written over.
    broken: Option<String>,
    revision: u64,
    /// The shortcuts Windows tells about.
    listened: Vec<Trigger>,
    playing: Vec<Playing>,
    next: u64,
    headset: Option<Box<dyn Headset>>,
    /// How many times it was opened.
    openings: u64,
    news: Receiver<News>,
    tell: Sender<News>,
    begun: Started,
}

impl Soundboard {
    pub fn start(hands: Arc<dyn Hands>, wake: Wake) -> Self {
        let open: Opener = Box::new(|output, told| {
            BoardPlayer::start(output, told)
                .map(|player| Box::new(player) as Box<dyn Headset>)
                .map_err(|error| error.to_string())
        });
        Self::with(hands, wake, Files::of_the_user(), open)
    }

    fn with(hands: Arc<dyn Hands>, wake: Wake, files: io::Result<Files>, open: Opener) -> Self {
        let loaded = files.and_then(|files| Ok(((files.load)()?, files)));
        let (board, files, broken) = match loaded {
            Ok((board, files)) => (board, Some(files), None),
            Err(error) => {
                log::line(format_args!("The user's sounds could not be read: {error}"));
                (
                    Board::default(),
                    None,
                    Some(format!("your sounds could not be read: {error}")),
                )
            }
        };
        let (tell, news) = mpsc::channel();
        let mut soundboard = Self {
            hands,
            wake,
            files,
            open,
            board,
            broken,
            revision: 0,
            listened: Vec::new(),
            playing: Vec::new(),
            next: 0,
            headset: None,
            openings: 0,
            news,
            tell,
            begun: Started::default(),
        };
        soundboard.follow_shortcuts();
        soundboard
    }

    /// Has Windows tell about the shortcuts there are, and no other.
    fn follow_shortcuts(&mut self) {
        let wanted: Vec<Trigger> = self.board.shortcuts().map(|(shortcut, _)| shortcut).collect();
        self.listened.retain(|shortcut| {
            let keep = wanted.contains(shortcut);
            if !keep {
                self.hands.forget(*shortcut);
            }
            keep
        });
        for shortcut in wanted {
            if let Err(error) = self.listen(shortcut) {
                log::line(format_args!(
                    "Soundboard: the shortcut {:02x}+{:02x} belongs to another program ({error}).",
                    shortcut.modifiers, shortcut.usage
                ));
            }
        }
    }

    fn listen(&mut self, shortcut: Trigger) -> Result<(), String> {
        if !self.listened.contains(&shortcut) {
            self.hands.listen(shortcut)?;
            self.listened.push(shortcut);
        }
        Ok(())
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The sounds heard now, by the others or by the user.
    pub fn playing(&self) -> Vec<String> {
        let mut playing: Vec<String> = Vec::new();
        for one in self.playing.iter().filter(|one| !one.stopping) {
            if !playing.contains(&one.id) {
                playing.push(one.id.clone());
            }
        }
        playing
    }

    pub fn details(&self) -> ReplyBody {
        self.answer(None, String::new())
    }

    fn answer(&self, refused: Option<Refused>, what: String) -> ReplyBody {
        let taken = |shortcut: Trigger| !self.listened.contains(&shortcut);
        ReplyBody::Sounds(Box::new(SoundsDetails {
            taken: self
                .board
                .sounds
                .iter()
                .filter(|sound| sound.shortcut.is_some_and(taken))
                .map(|sound| sound.id.clone())
                .collect(),
            stop_taken: self.board.stop.is_some_and(taken),
            board: self.board.clone(),
            problem: self.broken.clone(),
            refused,
            what,
            played_ms: self
                .playing
                .iter()
                .filter(|one| !one.stopping)
                .map(|one| {
                    let played = one.started.elapsed().as_millis();
                    (one.id.clone(), u64::try_from(played).unwrap_or(u64::MAX))
                })
                .collect(),
        }))
    }

    fn change(&mut self, board: Board) -> Result<(), String> {
        let files = self
            .files
            .as_ref()
            .ok_or_else(|| self.broken.clone().unwrap_or_default())?;
        (files.save)(&board).map_err(|error| format!("not saved: {error}"))?;
        self.board = board;
        self.revision += 1;
        self.follow_shortcuts();
        Ok(())
    }

    /// Makes a change, at once and in the user's file. With what the microphone must follow.
    pub fn edit(&mut self, edit: Edit) -> (ReplyBody, Vec<BoardCommand>) {
        let mut board = self.board.clone();
        let removed = match &edit {
            Edit::Remove { sound } => Some(sound.clone()),
            _ => None,
        };
        if let Err(refused) = board.edit(edit) {
            return (self.answer(Some(refused), String::new()), Vec::new());
        }
        if board == self.board {
            return (self.details(), Vec::new());
        }
        // Before anything is kept: a shortcut Windows refuses is worth nothing.
        let new = |board: &Board, known: &Board| {
            board
                .shortcuts()
                .map(|(shortcut, _)| shortcut)
                .find(|shortcut| known.pressed(*shortcut).is_none())
        };
        if let Some(shortcut) = new(&board, &self.board)
            && let Err(error) = self.listen(shortcut)
        {
            log::line(format_args!("Soundboard: a shortcut was refused by Windows ({error})."));
            return (self.answer(Some(Refused::TakenByAProgram), String::new()), Vec::new());
        }
        if let Err(message) = self.change(board) {
            self.follow_shortcuts();
            return (ReplyBody::Error { message }, Vec::new());
        }
        let commands = match removed {
            Some(id) => {
                let commands = self.stop(&id);
                self.forget_file(&id);
                commands
            }
            None => self.follow_volumes(),
        };
        (self.details(), commands)
    }

    /// The file made for a sound; the user's own is elsewhere, untouched.
    fn forget_file(&self, id: &str) {
        let path = self
            .files
            .as_ref()
            .and_then(|files| sound_file::path_of(&files.folder, id));
        if let Some(path) = path
            && let Err(error) = fs::remove_file(&path)
        {
            log::line(format_args!("Soundboard: {} stays ({error}).", path.display()));
        }
    }

    fn follow_volumes(&self) -> Vec<BoardCommand> {
        let mut commands = Vec::new();
        for one in self.playing.iter().filter(|one| !one.stopping) {
            let Some(sound) = self.board.sound(&one.id) else {
                continue;
            };
            if one.in_microphone {
                commands.push(BoardCommand::SetGain(one.number, self.gain(sound)));
            }
            if let Some(headset) = self.headset.as_ref().filter(|_| one.in_headset) {
                headset.send(BoardCommand::SetGain(one.number, self.own_gain(sound)));
            }
        }
        commands
    }

    fn own_gain(&self, sound: &Kept) -> f32 {
        self.gain(sound) * f32::from(self.board.hear_volume) / 50.0
    }

    /// What the others get.
    fn gain(&self, sound: &Kept) -> f32 {
        f32::from(sound.volume) / 100.0 * f32::from(self.board.all_volume) / 100.0
    }

    /// Turns `file` into a sound, on a thread of its own: [`Soundboard::take_news`] has the
    /// answer. `Some`: it is refused at once.
    pub fn add(&self, asker: Asker, file: String) -> Option<ReplyBody> {
        let Some(files) = &self.files else {
            return Some(ReplyBody::Error {
                message: self.broken.clone().unwrap_or_default(),
            });
        };
        let file = PathBuf::from(file);
        if self.board.sounds.len() >= soundboard::MAX_SOUNDS {
            return Some(self.answer(Some(Refused::Full), name_of(&file)));
        }
        let (folder, tell, wake) = (files.folder.clone(), self.tell.clone(), Arc::clone(&self.wake));
        let started = thread::Builder::new().name("sound import".to_owned()).spawn(move || {
            let result = sound_file::import(&file, &folder);
            let _ = tell.send(News::Added { asker, file, result });
            wake();
        });
        started.err().map(|error| ReplyBody::Error {
            message: format!("no thread for it: {error}"),
        })
    }

    fn added(&mut self, file: &Path, result: Result<Imported, Refusal>) -> ReplyBody {
        let name = name_of(file);
        let sound = match result {
            Ok(sound) => sound,
            Err(refusal) => {
                log::line(format_args!("Soundboard: \"{name}\" was not added: {refusal}."));
                let refused = match refusal {
                    Refusal::TooLong => Refused::TooLong,
                    Refusal::Silent => Refused::Silent,
                    Refusal::Unreadable(_) => Refused::Unreadable,
                    Refusal::NotKept(error) => {
                        return ReplyBody::Error {
                            message: format!("{name}: {error}"),
                        };
                    }
                };
                return self.answer(Some(refused), name);
            }
        };
        let mut board = self.board.clone();
        let length = u32::try_from(sound.length.as_millis()).unwrap_or(u32::MAX);
        let answer = match board.add(&sound.id, &soundboard::name_from(&name), length) {
            Err(refused) => self.answer(Some(refused), name),
            Ok(()) => match self.change(board) {
                Err(message) => ReplyBody::Error { message },
                Ok(()) => self.details(),
            },
        };
        if self.board.sound(&sound.id).is_none() {
            self.forget_file(&sound.id);
        }
        answer
    }

    /// What a shortcut pressed does; `None`: it is not one of the soundboard.
    pub fn pressed<F>(
        &mut self,
        shortcut: Trigger,
        listeners: Listeners<F>,
    ) -> Option<Result<Vec<BoardCommand>, String>>
    where
        F: FnOnce() -> Result<DeviceInfo, String>,
    {
        match self.board.pressed(shortcut)?.map(|sound| sound.id.clone()) {
            Some(id) => Some(self.toggle(&id, listeners)),
            None => Some(Ok(self.stop_all())),
        }
    }

    /// Plays `id`, or stops it if it plays. With what the microphone must play.
    pub fn toggle<F>(&mut self, id: &str, listeners: Listeners<F>) -> Result<Vec<BoardCommand>, String>
    where
        F: FnOnce() -> Result<DeviceInfo, String>,
    {
        if self.playing.iter().any(|one| one.id == id && !one.stopping) {
            return Ok(self.stop(id));
        }
        self.play(id, listeners)
    }

    /// Plays `id`, from its start if it plays already. Its file, up to three minutes of sound, is
    /// read on a thread of its own: [`Soundboard::take_started`] has the rest.
    pub fn play<F>(&mut self, id: &str, listeners: Listeners<F>) -> Result<Vec<BoardCommand>, String>
    where
        F: FnOnce() -> Result<DeviceInfo, String>,
    {
        let sound = self.board.sound(id).cloned();
        let (Some(sound), Some(files)) = (sound, &self.files) else {
            return Err("this sound is no longer in the soundboard".to_owned());
        };
        let folder = files.folder.clone();
        let in_microphone = listeners.on_air && !listeners.only_me;
        let mut in_headset = listeners.only_me || self.board.hear;
        if !in_microphone && !in_headset {
            return Err("nobody would hear it: the microphone is off in Rigsapp".to_owned());
        }
        if in_headset && let Err(error) = self.open_headset(listeners.headset) {
            if !in_microphone {
                return Err(format!("\"{}\" does not play: {error}", sound.name));
            }
            log::line(format_args!("Soundboard: the user does not hear it ({error})."));
            in_headset = false;
        }
        let commands = self.stop(id);
        self.next += 1;
        let (number, file) = (self.next, id.to_owned());
        let (tell, wake) = (self.tell.clone(), Arc::clone(&self.wake));
        thread::Builder::new()
            .name("sound reading".to_owned())
            .spawn(move || {
                let result = sound_file::read(&folder, &file).map_err(|error| error.to_string());
                let _ = tell.send(News::Read { number, result });
                wake();
            })
            .map_err(|error| format!("\"{}\" does not play: {error}", sound.name))?;
        self.playing.push(Playing {
            number,
            id: id.to_owned(),
            in_microphone,
            in_headset,
            started: Instant::now(),
            waiting: true,
            stopping: false,
        });
        Ok(commands)
    }

    /// The file of a sound asked for is read: it starts, unless it was stopped meanwhile.
    fn begin(&mut self, number: u64, result: Result<Sound, String>) {
        let Some(at) = self.playing.iter().position(|one| one.number == number) else {
            return;
        };
        let Some(sound) = self.board.sound(&self.playing[at].id).cloned() else {
            self.playing.remove(at);
            return;
        };
        let samples = match result {
            Ok(samples) => Arc::new(samples),
            Err(error) => {
                self.playing.remove(at);
                self.begun
                    .failed
                    .push(format!("\"{}\" does not play: {error}", sound.name));
                return;
            }
        };
        let play = |gain: f32| {
            BoardCommand::Play(Play {
                number,
                sound: Arc::clone(&samples),
                gain,
                looped: sound.looped,
            })
        };
        let own_gain = self.own_gain(&sound);
        let one = &mut self.playing[at];
        one.waiting = false;
        one.started = Instant::now();
        if let Some(headset) = self.headset.as_ref().filter(|_| one.in_headset) {
            headset.send(play(own_gain));
        }
        if one.in_microphone {
            self.begun.commands.push(play(self.gain(&sound)));
        }
    }

    /// What the last [`Soundboard::take_news`] started.
    pub fn take_started(&mut self) -> Started {
        std::mem::take(&mut self.begun)
    }

    fn open_headset(&mut self, output: impl FnOnce() -> Result<DeviceInfo, String>) -> Result<&dyn Headset, String> {
        let headset = match self.headset.take() {
            Some(headset) => headset,
            None => {
                self.openings += 1;
                let (opening, tell, wake) = (self.openings, self.tell.clone(), Arc::clone(&self.wake));
                let told = Box::new(move |event| {
                    let _ = tell.send(News::Headset(opening, event));
                    wake();
                });
                (self.open)(&output()?, told)?
            }
        };
        Ok(&**self.headset.insert(headset))
    }

    pub fn stop(&mut self, id: &str) -> Vec<BoardCommand> {
        self.stop_if(|one| one.id == id)
    }

    pub fn stop_all(&mut self) -> Vec<BoardCommand> {
        self.stop_if(|_| true)
    }

    fn stop_if(&mut self, which: impl Fn(&Playing) -> bool) -> Vec<BoardCommand> {
        // Nothing plays these yet, so nothing would say that they ended.
        self.playing.retain(|one| !(one.waiting && which(one)));
        let mut commands = Vec::new();
        for one in self.playing.iter_mut().filter(|one| !one.stopping && which(one)) {
            one.stopping = true;
            if one.in_microphone {
                commands.push(BoardCommand::Stop(one.number));
            }
            if let Some(headset) = self.headset.as_ref().filter(|_| one.in_headset) {
                headset.send(BoardCommand::Stop(one.number));
            }
        }
        commands
    }

    /// The microphone no longer plays these; without them all, when it is off.
    pub fn left_the_microphone(&mut self, ended: &[u64], on_air: bool) {
        for one in &mut self.playing {
            one.in_microphone &= on_air && !ended.contains(&one.number);
        }
        self.tidy();
    }

    fn tidy(&mut self) {
        self.playing.retain(|one| one.in_microphone || one.in_headset);
    }

    /// The headset stopped by itself, or is no longer needed.
    fn close_headset(&mut self) {
        self.headset = None;
        for one in &mut self.playing {
            one.in_headset = false;
        }
        self.tidy();
    }

    /// The user chose another headset, or Windows did: the next sound looks for it.
    pub fn headset_changed(&mut self) {
        self.close_headset();
    }

    /// What happened since the last call: the answers to give.
    pub fn take_news(&mut self) -> Vec<(Asker, ReplyBody)> {
        let news: Vec<News> = self.news.try_iter().collect();
        let mut answers = Vec::new();
        for one in news {
            match one {
                News::Added { asker, file, result } => answers.push((asker, self.added(&file, result))),
                News::Read { number, result } => self.begin(number, result),
                News::Headset(opening, _) if opening != self.openings => {}
                News::Headset(_, BoardEvent::Ended(number)) => {
                    for one in self.playing.iter_mut().filter(|one| one.number == number) {
                        one.in_headset = false;
                    }
                    self.tidy();
                }
                News::Headset(_, BoardEvent::Idle) => {
                    if !self.playing.iter().any(|one| one.in_headset) {
                        self.headset = None;
                    }
                }
                News::Headset(_, BoardEvent::Failed(error)) => {
                    log::line(format_args!("Soundboard: the user no longer hears it ({error})."));
                    self.close_headset();
                }
            }
        }
        answers
    }

    /// Silences the headset and gives the shortcuts back.
    pub fn shutdown(&mut self) {
        self.close_headset();
        for shortcut in self.listened.drain(..) {
            self.hands.forget(shortcut);
        }
    }
}

fn name_of(file: &Path) -> String {
    file.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Mutex;
    use std::time::Duration;

    use rigsapp_audio::wav::{SampleFormat, WavSpec, WavWriter};
    use rigsapp_audio::{Direction, Error};

    use super::*;
    use crate::strokes::Stroke;

    const ASKER: Asker = (ClientId(1), 9);

    #[derive(Default)]
    struct FakeHands {
        listened: Mutex<Vec<Trigger>>,
        taken: Mutex<Vec<Trigger>>,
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
            self.listened.lock().unwrap().retain(|known| *known != trigger);
        }

        fn is_held(&self, _: Trigger) -> bool {
            false
        }

        fn free_modifiers(&self) {}

        fn send(&self, _: &[Stroke]) -> Result<(), String> {
            Ok(())
        }

        fn open(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    /// What the headset was told, as words, and how to speak for it.
    #[derive(Default, Clone)]
    struct FakeHeadset {
        told: Rc<RefCell<Vec<String>>>,
        says: Rc<RefCell<Option<Told>>>,
    }

    impl Headset for FakeHeadset {
        fn send(&self, command: BoardCommand) {
            self.told.borrow_mut().push(word(&command));
        }
    }

    impl FakeHeadset {
        fn say(&self, event: BoardEvent) {
            (self.says.borrow_mut().as_mut().unwrap())(event);
        }

        fn told(&self) -> Vec<String> {
            std::mem::take(&mut self.told.borrow_mut())
        }
    }

    fn word(command: &BoardCommand) -> String {
        match command {
            BoardCommand::Play(play) => format!("play {} at {}", play.number, play.gain),
            BoardCommand::Stop(number) => format!("stop {number}"),
            BoardCommand::StopAll => "stop all".to_owned(),
            BoardCommand::SetGain(number, gain) => format!("{number} at {gain}"),
        }
    }

    fn words(commands: &[BoardCommand]) -> Vec<String> {
        commands.iter().map(word).collect()
    }

    struct Bench {
        soundboard: Soundboard,
        hands: Arc<FakeHands>,
        headset: FakeHeadset,
        folder: PathBuf,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("rigsapp-soundboard-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            let hands = Arc::new(FakeHands::default());
            let headset = FakeHeadset::default();
            let opened = headset.clone();
            let open: Opener = Box::new(move |_, told| {
                *opened.says.borrow_mut() = Some(told);
                opened.told.borrow_mut().push("open".to_owned());
                Ok(Box::new(opened.clone()))
            });
            let files = Files {
                load: || Ok(Board::default()),
                save: |_| Ok(()),
                folder: folder.join("sounds"),
            };
            let shared: Arc<dyn Hands> = hands.clone();
            Self {
                soundboard: Soundboard::with(shared, Arc::new(|| {}), Ok(files), open),
                hands,
                headset,
                folder,
            }
        }

        /// Adds a sound of this level, from a file; its id.
        fn add(&mut self, name: &str, level: f32) -> String {
            let path = self.folder.join(format!("{name}.wav"));
            let spec = WavSpec {
                sample_rate: 48_000,
                channels: 1,
                format: SampleFormat::Int16,
            };
            let mut writer = WavWriter::create(&path, spec).unwrap();
            let tone: Vec<f32> = (0..4800).map(|n| level * (n as f32 * level).sin()).collect();
            writer.write(&tone).unwrap();
            writer.finish().unwrap();
            assert!(
                self.soundboard
                    .add(ASKER, path.to_string_lossy().into_owned())
                    .is_none()
            );
            let answer = self.wait();
            assert!(matches!(&answer, ReplyBody::Sounds(details) if details.refused.is_none()));
            self.soundboard.board.sounds.last().unwrap().id.clone()
        }

        /// The answer to a sound being added.
        fn wait(&mut self) -> ReplyBody {
            for _ in 0..500 {
                if let Some((asker, answer)) = self.soundboard.take_news().pop() {
                    assert_eq!(asker, ASKER);
                    return answer;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("no answer");
        }

        fn toggle(&mut self, id: &str, on_air: bool, only_me: bool) -> Result<Vec<String>, String> {
            let listeners = Listeners {
                on_air,
                only_me,
                headset: || Ok(output()),
            };
            let mut commands = self.soundboard.toggle(id, listeners)?;
            commands.extend(self.started()?);
            Ok(words(&commands))
        }

        /// Waits for the files being read; what the microphone must then play.
        fn started(&mut self) -> Result<Vec<BoardCommand>, String> {
            for _ in 0..500 {
                self.soundboard.take_news();
                if !self.soundboard.playing.iter().any(|one| one.waiting) {
                    let mut started = self.soundboard.take_started();
                    return started.failed.pop().map_or(Ok(started.commands), Err);
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("the file was not read");
        }

        fn edit(&mut self, edit: Edit) -> (Option<Refused>, Vec<String>) {
            let (answer, commands) = self.soundboard.edit(edit);
            let ReplyBody::Sounds(details) = answer else {
                panic!("{answer:?}")
            };
            (details.refused, words(&commands))
        }
    }

    fn output() -> DeviceInfo {
        DeviceInfo {
            id: "{headset}".to_owned(),
            name: "Headset".to_owned(),
            direction: Direction::Render,
            default_console: true,
            default_communications: true,
            mix_format: None,
        }
    }

    fn pad(usage: u8) -> Option<Trigger> {
        Some(Trigger { usage, modifiers: 0 })
    }

    #[test]
    fn a_sound_is_heard_by_the_others_and_by_the_user_until_it_ends_for_both() {
        let mut bench = Bench::new("both");
        let horn = bench.add("Air horn", 0.3);
        assert_eq!(bench.toggle(&horn, true, false).unwrap(), ["play 1 at 1"]);
        assert_eq!(bench.headset.told(), ["open", "play 1 at 1"]);
        assert_eq!(bench.soundboard.playing(), [horn.as_str()]);
        bench.headset.say(BoardEvent::Ended(1));
        bench.soundboard.take_news();
        assert_eq!(bench.soundboard.playing().len(), 1);
        bench.soundboard.left_the_microphone(&[1], true);
        assert!(bench.soundboard.playing().is_empty());
        // Another one soon after: the same output; long after, it is opened again.
        bench.toggle(&horn, true, false).unwrap();
        assert_eq!(bench.headset.told(), ["play 2 at 1"]);
        bench.headset.say(BoardEvent::Ended(2));
        bench.headset.say(BoardEvent::Idle);
        bench.soundboard.take_news();
        bench.soundboard.left_the_microphone(&[2], true);
        bench.toggle(&horn, true, false).unwrap();
        assert_eq!(bench.headset.told(), ["open", "play 3 at 1"]);
    }

    #[test]
    fn pressed_again_it_stops_and_a_third_time_it_plays() {
        let mut bench = Bench::new("again");
        let horn = bench.add("Horn", 0.3);
        let laugh = bench.add("Laugh", 0.2);
        bench.toggle(&horn, true, false).unwrap();
        bench.toggle(&laugh, true, false).unwrap();
        assert_eq!(bench.toggle(&horn, true, false).unwrap(), ["stop 1"]);
        assert_eq!(bench.soundboard.playing(), [laugh.as_str()]);
        assert_eq!(bench.toggle(&horn, true, false).unwrap(), ["play 3 at 1"]);
        assert_eq!(words(&bench.soundboard.stop_all()), ["stop 2", "stop 3"]);
        assert!(bench.soundboard.playing().is_empty());
        assert!(bench.soundboard.stop_all().is_empty());
    }

    #[test]
    fn a_microphone_that_is_off_leaves_the_sound_to_the_user() {
        let mut bench = Bench::new("off");
        let horn = bench.add("Horn", 0.3);
        assert!(bench.toggle(&horn, false, false).unwrap().is_empty());
        assert_eq!(bench.headset.told(), ["open", "play 1 at 1"]);
        bench.toggle(&horn, false, false).unwrap();
        // The user does not want to hear them: nobody would.
        bench.edit(Edit::Hear { on: false });
        assert!(bench.toggle(&horn, false, false).unwrap_err().contains("nobody"));
        // Trying one is for them alone, whatever the microphone does.
        assert!(bench.toggle(&horn, true, true).unwrap().is_empty());
        bench.toggle(&horn, true, true).unwrap();
        assert_eq!(bench.toggle(&horn, true, false).unwrap().len(), 1);
        // Turned off while it plays.
        bench.soundboard.left_the_microphone(&[], false);
        assert!(bench.soundboard.playing().is_empty());
    }

    #[test]
    fn a_headset_unplugged_does_not_stop_the_others_hearing() {
        let mut bench = Bench::new("unplugged");
        let horn = bench.add("Horn", 0.3);
        bench.toggle(&horn, true, false).unwrap();
        bench.headset.say(BoardEvent::Failed(Error::DeviceLost));
        bench.soundboard.take_news();
        assert_eq!(bench.soundboard.playing().len(), 1);
        bench.soundboard.stop_all();
        let listeners = Listeners {
            on_air: true,
            only_me: false,
            headset: || Err("no output".to_owned()),
        };
        assert!(bench.soundboard.play(&horn, listeners).unwrap().is_empty());
        assert_eq!(bench.started().unwrap().len(), 1);
        let alone = Listeners {
            on_air: false,
            only_me: false,
            headset: || Err("no output".to_owned()),
        };
        assert!(bench.soundboard.play(&horn, alone).err().unwrap().contains("no output"));
    }

    #[test]
    fn a_sound_stopped_before_its_file_is_read_never_starts() {
        let mut bench = Bench::new("early");
        let horn = bench.add("Horn", 0.3);
        let listeners = Listeners {
            on_air: true,
            only_me: true,
            headset: || Ok(output()),
        };
        bench.soundboard.play(&horn, listeners).unwrap();
        assert_eq!(bench.soundboard.playing(), [horn.as_str()]);
        assert!(bench.soundboard.stop(&horn).is_empty());
        thread::sleep(Duration::from_millis(100));
        assert!(bench.started().unwrap().is_empty());
        assert!(bench.soundboard.playing().is_empty());
        assert_eq!(bench.headset.told(), ["open"]);
        fs::remove_dir_all(bench.folder.join("sounds")).unwrap();
        assert!(bench.toggle(&horn, true, false).unwrap_err().contains("does not play"));
        assert!(bench.soundboard.playing().is_empty());
    }

    #[test]
    fn volumes_follow_while_it_plays() {
        let mut bench = Bench::new("volume");
        let horn = bench.add("Horn", 0.3);
        bench.toggle(&horn, true, false).unwrap();
        bench.headset.told();
        let volume = Edit::Volume {
            sound: horn.clone(),
            percent: 50,
        };
        assert_eq!(bench.edit(volume), (None, vec!["1 at 0.5".to_owned()]));
        assert_eq!(bench.headset.told(), ["1 at 0.5"]);
        bench.edit(Edit::HearVolume { percent: 100 });
        assert_eq!(bench.headset.told(), ["1 at 1"]);
        let all = Edit::AllVolume { percent: 50 };
        assert_eq!(bench.edit(all), (None, vec!["1 at 0.25".to_owned()]));
        assert_eq!(bench.headset.told(), ["1 at 0.5"]);
    }

    #[test]
    fn a_shortcut_plays_its_sound_and_another_programs_is_refused() {
        let mut bench = Bench::new("shortcut");
        let horn = bench.add("Horn", 0.3);
        let shortcut = |usage| Edit::Shortcut {
            sound: horn.clone(),
            shortcut: pad(usage),
        };
        assert_eq!(bench.edit(shortcut(0x59)).0, None);
        bench.hands.taken.lock().unwrap().extend(pad(0x5A));
        assert_eq!(bench.edit(shortcut(0x5A)).0, Some(Refused::TakenByAProgram));
        assert_eq!(*bench.hands.listened.lock().unwrap(), [pad(0x59).unwrap()]);
        let listeners = || Listeners {
            on_air: true,
            only_me: false,
            headset: || Ok(output()),
        };
        let played = bench.soundboard.pressed(pad(0x59).unwrap(), listeners());
        assert_eq!(words(&played.unwrap().unwrap()), [""; 0]);
        assert_eq!(words(&bench.started().unwrap()), ["play 1 at 1"]);
        assert!(bench.soundboard.pressed(pad(0x5A).unwrap(), listeners()).is_none());
        bench.edit(Edit::StopShortcut { shortcut: pad(0x62) });
        let stopped = bench.soundboard.pressed(pad(0x62).unwrap(), listeners());
        assert_eq!(words(&stopped.unwrap().unwrap()), ["stop 1"]);
        bench.edit(shortcut(0x5B));
        assert_eq!(bench.hands.listened.lock().unwrap().len(), 2);
        bench.soundboard.shutdown();
        assert!(bench.hands.listened.lock().unwrap().is_empty());
    }

    #[test]
    fn a_sound_removed_stops_and_leaves_no_file() {
        let mut bench = Bench::new("remove");
        let horn = bench.add("Horn", 0.3);
        let file = sound_file::path_of(&bench.folder.join("sounds"), &horn).unwrap();
        assert!(file.is_file());
        bench.toggle(&horn, true, false).unwrap();
        assert_eq!(bench.edit(Edit::Remove { sound: horn.clone() }).1, ["stop 1"]);
        assert!(!file.exists() && bench.folder.join("Horn.wav").is_file());
        assert!(bench.toggle(&horn, true, false).is_err());
    }

    #[test]
    fn a_file_that_is_no_sound_says_why() {
        let mut bench = Bench::new("refused");
        let path = bench.folder.join("notes.wav");
        fs::write(&path, "hello").unwrap();
        bench.soundboard.add(ASKER, path.to_string_lossy().into_owned());
        let ReplyBody::Sounds(details) = bench.wait() else {
            panic!()
        };
        assert_eq!(
            (details.refused, details.what.as_str()),
            (Some(Refused::Unreadable), "notes")
        );
        assert!(details.board.sounds.is_empty());
    }

    #[test]
    fn a_broken_file_is_not_written_over() {
        let files = Files {
            load: || Err(io::Error::other("damaged")),
            save: |_| panic!("written over"),
            folder: PathBuf::new(),
        };
        let open: Opener = Box::new(|_, _| Err(String::new()));
        let mut soundboard = Soundboard::with(Arc::new(FakeHands::default()), Arc::new(|| {}), Ok(files), open);
        let (answer, _) = soundboard.edit(Edit::Hear { on: false });
        assert!(matches!(answer, ReplyBody::Error { message } if message.contains("damaged")));
        assert!(soundboard.add(ASKER, "a.wav".to_owned()).is_some());
    }
}
