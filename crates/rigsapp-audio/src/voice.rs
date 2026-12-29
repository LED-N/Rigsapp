//! Live voice: a microphone through a preset into an output, for as long as it is wanted,
//! across unplugs and preset edits. Used by `rigsapp-cli audio monitor|run` and by the service;
//! each one shows what happens ([`VoiceEvent`]) its own way.
//!
//! Threads: the controller thread decides and builds chains (a preset reload never allocates
//! on the audio thread); the audio thread runs the Windows streams and the engine; watcher
//! threads sleep in the system until a device comes or goes, a preset or the settings are
//! saved, or a program opens a stream on the output. They all talk through channels
//! (`std::sync::mpsc`, like a thread-safe queue in C++): the controller blocks on its queue,
//! so nothing polls.
//!
//! Devices that go away: the voice stays on the microphone and the output it was given, and
//! waits for them to come back (the same ID, or the same name in another USB port). It never
//! takes another device instead: after an unplug, Windows picks another default by itself,
//! which may be a capture card (its sound would go to Discord) or speakers (an echo). The
//! audio thread hands the engine back when it stops; the controller keeps it while waiting
//! (or while the voice is off), then hands it to the next audio thread, so the chain, the
//! bypass and the counts carry on.
//!
//! A microphone that hangs: it is there, its stream opens, but it sends nothing (seen with a
//! Yeti after a replug; Windows then also takes tens of seconds to open or close its stream).
//! The voice counts as started at the microphone's first packet, not when the streams open;
//! silent, it is said at once, and waited for like an absent one: what cures it is a replug.
//!
//! Turning the voice off closes the streams (the microphone is released) but keeps the
//! controller, the engine and the watchers: turning it on again only reopens the streams.

use std::collections::HashSet;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::folder_watch::FolderWatch;
use rigsapp_core::process_list;

use crate::board::BoardCommand;
use crate::chain::Chain;
use crate::dsp::{DisguiseSettings, VoiceMemory};
use crate::live::{BUFFER_TARGET_MS, Engine, EngineCommand, LOW_DELAY_TARGET_MS, Levels, Meter, Retired};
use crate::preset::{DEFAULT_PRESET, Origin, Preset, PresetSource, find_preset, user_preset_dir};
use crate::settings::Settings;
use crate::voices;
use crate::worker::Worker;
use crate::{
    AudioSession, DeviceInfo, DeviceWatch, Duplex, DuplexHandler, Error, OutputMode, RecorderWatch, SAMPLE_RATE,
    SessionWatch, Stopper, Woken, find_again, list_devices, virtual_cable_input, virtual_cable_output,
};

/// Audio the output keeps queued: its share of the delay, and the margin against a late
/// audio thread.
const OUTPUT_BUFFER: Duration = Duration::from_millis(20);

/// Nobody has recorded the virtual cable for this long: the effects rest.
const REST_AFTER: Duration = Duration::from_secs(5);

/// A watched folder must stay quiet this long after a change before the preset is reloaded
/// (editors save in several steps).
const SAVE_SETTLE: Duration = Duration::from_millis(300);

/// Plugging in a USB device brings a burst of notifications: the devices are looked at again
/// once they have been quiet this long.
const DEVICES_SETTLE: Duration = Duration::from_millis(300);

/// How long [`Voice::stop`] waits for the streams to close: normally a few milliseconds, but a
/// device that hangs keeps its thread inside Windows, and the caller must not freeze with it.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// Which preset the voice goes through.
#[derive(Debug, Clone, PartialEq)]
pub enum PresetChoice {
    /// A preset name or file given for this run (`--preset`).
    Fixed(String),
    /// The one chosen for the microphone in `settings.toml` (`rigsapp-cli audio use`), else the
    /// default: looked up again when the settings or the microphone change.
    ForMicrophone,
    /// This one, from no file: only [`Voice::apply_preset`] changes it.
    Given(Preset),
}

/// What to run.
#[derive(Debug, Clone)]
pub struct VoiceConfig {
    pub microphone: DeviceInfo,
    pub output: DeviceInfo,
    pub preset: PresetChoice,
    /// The voice put on over the preset, whichever it is ([`Voice::set_disguise`]).
    pub disguise: Option<DisguiseSettings>,
    /// Report the other programs with a stream on the output (whatever they play there is
    /// mixed with the voice): for VB-CABLE, which carries the voice to other programs.
    pub watch_players: bool,
    /// Open the output alone, in exclusive mode (for VB-CABLE): a program recording every
    /// program's sound (Discord sharing a whole screen) then does not send the voice a second
    /// time. Shared mode if Windows refuses (another program has the output open…):
    /// [`VoiceEvent::Started`] says so.
    pub exclusive_output: bool,
    /// As little delay as the devices allow, with less margin against a late audio thread: for
    /// the user hearing themselves.
    pub low_delay: bool,
    /// Open the streams at once; otherwise the voice starts off.
    pub on: bool,
    /// While it holds `true`, the levels go out every `LEVELS_MS` ([`VoiceEvent::Levels`]):
    /// set while a level meter is on screen. `None`: never measured.
    pub levels_wanted: Option<Arc<AtomicBool>>,
}

/// What was set up, for the caller to describe.
#[derive(Debug, Clone)]
pub struct VoiceSetup {
    pub preset_source: PresetSource,
    pub preset: Preset,
    /// The preset is the one chosen for the microphone (`rigsapp-cli audio use`).
    pub chosen_for_microphone: bool,
    pub chain_latency_ms: f64,
    pub buffer_target_ms: f64,
    /// The output is known to take audio irregularly: the buffer starts larger.
    pub irregular_output: bool,
    /// Saving a preset in this folder reloads it.
    pub preset_folder: Option<PathBuf>,
    pub input_channels: u16,
    pub output_channels: u16,
}

/// The automatic level's gain is told again once it has moved this much (dB): a rise while
/// nobody speaks is how a microphone ends up picking up the whole room.
const AUTO_GAIN_STEP_DB: f32 = 3.0;

/// What happens, as it happens.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEvent {
    /// The streams are open and the microphone sends audio: at the start, and again after each
    /// stop. `back_after`: how long the audio was away, when a device had gone.
    Started {
        input_name: String,
        output_name: String,
        output_buffer_ms: f64,
        back_after: Option<Duration>,
        output_mode: OutputMode,
        /// When exclusive mode was refused as the output is in use: the programs that have it
        /// open (by name).
        output_holders: Vec<String>,
    },
    /// The voice is off: the streams are closed.
    Off,
    /// About every second.
    Meter(Meter),
    /// Every `LEVELS_MS`, while `levels_wanted` holds `true`.
    Levels(Levels),
    /// New glitches since the previous meter.
    Glitch { kind: Glitch, new: u32, total: u32 },
    /// The gain the automatic level (leveler) aims at moved by `AUTO_GAIN_STEP_DB` or more
    /// since the last time it was told (`was_db`; `None`: the first time). With the
    /// microphone's peak over the last second, before processing: what it was hearing.
    AutoGain {
        gain_db: f32,
        was_db: Option<f32>,
        input_peak_dbfs: f32,
    },
    /// The output takes audio irregularly: the buffer was raised, and the voice comes
    /// `later_ms` later. `remembered`: saved for the next time, or why not.
    BufferRaised {
        target_ms: f32,
        later_ms: f32,
        remembered: Result<(), String>,
    },
    /// The audio stopped by itself (why) and both devices are there: reopening.
    Reopening(String),
    /// Waiting before the audio can run again.
    Waiting(Waiting),
    PresetReloaded {
        name: String,
        origin: String,
        effects: usize,
    },
    /// The previous preset keeps playing. `while_building`: the new preset was found but is
    /// broken.
    PresetNotReloaded { error: String, while_building: bool },
    /// A program records the virtual cable the voice goes to, or none does any more: the effects
    /// then rest (only said when it changes; at the start, one is taken to).
    Recorded(bool),
    /// A sound given to [`Voice::sound`] no longer plays: its number.
    SoundEnded(u64),
    /// Another program has a stream open on the output (reported once per program).
    Player { session: AudioSession, name: String },
    /// Something cannot be watched, and why.
    Unwatched(Watched, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glitch {
    /// The output ran short: a click, then a short silence.
    OutputShort,
    /// Audio was dropped: the output had stopped taking it.
    OutputStalled,
    /// Windows flagged a gap in the microphone's audio, before Rigsapp.
    MicrophoneGap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    /// These devices (names) are gone, unplugged or disabled: waiting for them to come back.
    Gone(Vec<String>),
    /// The audio devices cannot be listed (why).
    CannotList(String),
    /// The streams did not open (why): waiting for a device to come or go.
    NotStarted(String),
    /// The microphone (its name) is there but sends nothing: it hangs, until it is unplugged
    /// and plugged in again.
    Silent(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watched {
    /// Devices coming back.
    Devices,
    /// Presets saved.
    Presets,
    /// The settings changed (`rigsapp-cli audio use`).
    Settings,
    /// Other programs opening the output.
    Players,
    /// Programs recording the virtual cable.
    Recorders,
}

/// How the voice went, when it stops.
#[derive(Debug)]
pub struct VoiceSummary {
    pub elapsed: Duration,
    /// Times the audio stopped because a device went away, and for how long in all.
    pub interruptions: u32,
    pub away: Duration,
    pub meter: Option<Meter>,
    /// The audio thread's error, if it ended on one.
    pub result: Result<(), Error>,
}

/// A running voice. Dropping it stops it (as [`Voice::stop`] does).
pub struct Voice {
    control: SyncSender<Internal>,
    thread: Option<Worker<VoiceSummary>>,
}

impl Voice {
    /// Loads the preset and starts the controller. Fails only on the preset or the settings:
    /// devices missing at the start are waited for (reported by `sink`).
    ///
    /// `sink` receives every event, on the controller thread: it must not block (send them
    /// to an unbounded channel, write a log line…). A closure that may move to another thread
    /// (`Send`) and owns what it uses (`'static`): `std::function` in C++, checked by the
    /// compiler.
    pub fn start(
        config: VoiceConfig,
        sink: impl FnMut(VoiceEvent) + Send + 'static,
    ) -> Result<(Self, VoiceSetup), Error> {
        // The user's choices and what was learned about the devices (`settings.toml`).
        let settings = match Settings::path() {
            Some(path) => Settings::load(&path)?,
            None => Settings::default(),
        };
        let user_dir = user_preset_dir();
        let (query, chosen_for_microphone) = preset_query(&config.preset, &settings, &config.microphone);
        let source = find_preset(&query, user_dir.as_deref()).map_err(|error| {
            if chosen_for_microphone {
                Error::Preset(format!(
                    "{error}\nIt is the preset chosen for this microphone: change it with `rigsapp-cli audio use <preset>`"
                ))
            } else {
                error
            }
        })?;
        let preset_text = source.text()?;
        let mut preset = match &config.preset {
            PresetChoice::Given(preset) => preset.clone(),
            PresetChoice::Fixed(_) | PresetChoice::ForMicrophone => source.load(SAMPLE_RATE as f32)?,
        };
        preset.disguise.clone_from(&config.disguise);
        let chain = Chain::new(&preset, SAMPLE_RATE as f32)?;
        let chain_latency = chain.latency();
        let input_channels = config
            .microphone
            .mix_format
            .map_or(2, |format| format.channels)
            .clamp(1, 8);
        let output_channels = if config.output.mix_format.is_some_and(|format| format.channels == 1) {
            1
        } else {
            2
        };
        let mut engine = Box::new(Engine::new(
            chain,
            usize::from(input_channels),
            usize::from(output_channels),
        ));
        if config.low_delay {
            engine.keep_delay_low();
        }
        engine.recall(&known_voice(&config.microphone));
        // An output found to take audio irregularly (in shared mode) starts with the buffer it
        // needs: its first jolt finds enough audio. In exclusive mode, it asks for one period
        // each time: only if Windows refuses it (`run_audio`).
        let remembered = settings
            .output_memory(&config.output)
            .map(|memory| f64::from(memory.extra_buffer_ms));
        if let (Some(extra_ms), false) = (remembered, config.exclusive_output) {
            engine.expect_irregular_output(extra_ms);
        }
        let buffer_target_ms = engine.buffer_target_ms();
        let preset_folder = match &config.preset {
            PresetChoice::Given(_) => None,
            _ => watched_folder(&source, user_dir.as_deref()),
        };

        let (events_sender, events) = mpsc::sync_channel::<Internal>(64);
        let (commands, command_receiver) = mpsc::channel::<EngineCommand>();
        let controller = Controller {
            devices: Devices {
                microphone: config.microphone,
                speaker: config.output,
                input_channels,
                output_channels,
                exclusive_output: config.exclusive_output,
                low_delay: config.low_delay,
            },
            preset: config.preset,
            user_dir,
            preset_text,
            origin: source.origin.to_string(),
            preset_name: source.name.clone(),
            running: preset.clone(),
            disguise: config.disguise,
            edited: false,
            preset_folder: preset_folder.clone(),
            sink: Box::new(sink),
            events: events_sender.clone(),
            commands,
            wanted: if config.on { Wanted::On } else { Wanted::Off },
            asked_to_stop: false,
            switch_to: None,
            opened: None,
            heard: false,
            silent: false,
            changed_while_opening: false,
            waiting: None,
            outages: Outages::default(),
            start: Instant::now(),
            last_meter: None,
            voice: VoiceMemory::default(),
            voice_kept: false,
            auto_gain_told: None,
            buffer_target_ms: buffer_target_ms as f32,
            reported_players: HashSet::new(),
            watch_players: config.watch_players,
            watchers_started: false,
            device_watcher: None,
        };
        let parked = Parked {
            engine,
            commands: command_receiver,
            levels_wanted: config.levels_wanted,
            shared_extra_ms: remembered.filter(|_| config.exclusive_output),
        };
        let thread = Worker::spawn("voice", move || controller.run(&events, parked))?;
        let setup = VoiceSetup {
            preset_source: source,
            preset,
            chosen_for_microphone,
            chain_latency_ms: chain_latency as f64 * 1000.0 / f64::from(SAMPLE_RATE),
            buffer_target_ms,
            irregular_output: remembered.is_some() && !config.exclusive_output,
            preset_folder,
            input_channels,
            output_channels,
        };
        Ok((
            Self {
                control: events_sender,
                thread: Some(thread),
            },
            setup,
        ))
    }

    /// Bypass: the microphone untouched (to compare), or the processed voice again.
    pub fn set_bypass(&self, on: bool) {
        let _ = self.control.send(Internal::Bypass(on));
    }

    /// Reloads the preset, even if its text did not change: its chain is built again.
    pub fn reload(&self) {
        let _ = self.control.send(Internal::Reload);
    }

    /// Looks the preset up again (another one was chosen for the microphone, one was
    /// deleted…) and moves to it, changing only what differs: effects of the same structure
    /// keep what they learned of the voice. Edits made with [`Voice::apply_preset`] must have
    /// been saved first: the files are what counts from now on.
    pub fn preset_changed(&self) {
        let _ = self.control.send(Internal::Lookup);
    }

    /// Plays `preset` from now on, as an edit of the one playing (a setting moved, an effect
    /// switched on or off): only what changed is touched, without a click. The caller saves
    /// it in the preset's file; until then, the file of the same preset is not played again
    /// when it changes (it is behind the edit), and reading it back once saved changes nothing.
    pub fn apply_preset(&self, preset: Preset) {
        let _ = self.control.send(Internal::Apply(preset));
    }

    /// Puts a voice on over the preset, moves the one worn, or takes it off (`None`): it stays
    /// through every change of preset and of microphone.
    pub fn set_disguise(&self, disguise: Option<DisguiseSettings>) {
        let _ = self.control.send(Internal::Disguise(disguise));
    }

    /// A sound of the soundboard, on top of the voice: only while the voice is on
    /// ([`VoiceEvent::Started`]). Each sound started ends with a [`VoiceEvent::SoundEnded`].
    pub fn sound(&self, command: BoardCommand) {
        let _ = self.control.send(Internal::Sound(command));
    }

    /// On opens the streams (waiting for the devices if needed); off closes them.
    pub fn set_on(&self, on: bool) {
        let _ = self.control.send(Internal::SetOn(on));
    }

    /// Moves to another microphone (with its own preset, for [`PresetChoice::ForMicrophone`]).
    pub fn set_microphone(&self, microphone: DeviceInfo) {
        let _ = self.control.send(Internal::SetMicrophone(microphone));
    }

    /// Stops the streams and the controller, and says how it went. A device that hangs may
    /// keep them longer than [`STOP_WAIT`]: they then end by themselves, once Windows is done.
    pub fn stop(mut self) -> VoiceSummary {
        self.stop_now().unwrap_or_else(|| VoiceSummary {
            elapsed: Duration::ZERO,
            interruptions: 0,
            away: Duration::ZERO,
            meter: None,
            result: Err(Error::NoData(format!(
                "the audio had not stopped after {} s (a device that hangs?)",
                STOP_WAIT.as_secs()
            ))),
        })
    }

    fn stop_now(&mut self) -> Option<VoiceSummary> {
        let thread = self.thread.take()?;
        let _ = self.control.send(Internal::Stop);
        thread.wait(STOP_WAIT)
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        let _ = self.stop_now();
    }
}

/// The preset to look for, and whether it is the microphone's choice.
fn preset_query(choice: &PresetChoice, settings: &Settings, microphone: &DeviceInfo) -> (String, bool) {
    match choice {
        PresetChoice::Fixed(query) => (query.clone(), false),
        PresetChoice::Given(_) => ("raw".to_owned(), false),
        PresetChoice::ForMicrophone => match settings.choice_for(microphone) {
            Some(chosen) => (chosen.preset.clone(), true),
            None => (DEFAULT_PRESET.to_owned(), false),
        },
    }
}

/// The folder whose changes reload the preset: the preset file's own folder, or the user's
/// preset folder (where a preset of the same name would replace a built-in one).
fn watched_folder(source: &PresetSource, user_dir: Option<&Path>) -> Option<PathBuf> {
    let folder = match &source.origin {
        Origin::File(path) | Origin::User(path) => path.parent().map(Path::to_path_buf),
        Origin::BuiltIn(_) => user_dir.map(Path::to_path_buf),
    }?;
    folder.is_dir().then_some(folder)
}

/// To the controller, from the caller and every other thread.
enum Internal {
    // From `Voice`.
    Bypass(bool),
    Reload,
    /// [`Voice::preset_changed`].
    Lookup,
    Apply(Preset),
    Disguise(Option<DisguiseSettings>),
    Sound(BoardCommand),
    SetOn(bool),
    SetMicrophone(DeviceInfo),
    Stop,
    // From the audio thread.
    Started(Started),
    /// The microphone's first packet since the streams opened.
    Heard,
    /// The microphone sends nothing any more (or never did): the streams are closing.
    Silent,
    Meter(Meter),
    Levels(Levels),
    /// What the audio thread no longer uses: dropped by the controller.
    Retired(Retired),
    Stopped(Stopped),
    // From the watchers.
    /// What wakes the watcher of the devices, for it to end with the voice.
    Watching(Stopper),
    DevicesChanged,
    /// A preset or the settings were saved.
    FilesChanged,
    /// The programs with a stream open on the output, at the start and each time one more
    /// opens one.
    Players(Vec<AudioSession>),
    /// Whether a program records the cable the voice goes to.
    Recorded(bool),
    Unwatched(Watched, String),
}

struct Started {
    stopper: Stopper,
    opened: Opened,
}

/// What was opened, as [`VoiceEvent::Started`] says it once the microphone is heard.
struct Opened {
    input_name: String,
    output_name: String,
    output_buffer_frames: u32,
    output_mode: OutputMode,
}

/// The audio thread has ended: it hands the engine back, with why it ended.
struct Stopped {
    parked: Parked,
    result: Result<(), Error>,
}

/// The engine and the end of its command queue, while no audio thread runs them. The engine
/// is boxed (on the heap, like a `std::unique_ptr`): moving it from thread to thread then
/// moves a pointer, and the events and states that carry it stay small.
struct Parked {
    engine: Box<Engine>,
    commands: Receiver<EngineCommand>,
    levels_wanted: Option<Arc<AtomicBool>>,
    /// Exclusive mode asked for, and the output remembered to take audio irregularly in shared
    /// mode: the buffer it needs if Windows refuses exclusive mode.
    shared_extra_ms: Option<f64>,
}

/// Where the engine is. Exactly one of the two at any time: the compiler checks every place
/// that changes it.
enum Audio {
    /// On the audio thread; with its stopper once the streams have started.
    Running(Option<Stopper>),
    /// Back on the controller: waiting for the devices, or turned off.
    Parked(Parked),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wanted {
    On,
    Off,
    Quit,
}

/// The microphone and the output given at the start: the only ones ever used (until the
/// caller changes the microphone).
#[derive(Debug, Clone)]
struct Devices {
    microphone: DeviceInfo,
    speaker: DeviceInfo,
    input_channels: u16,
    output_channels: u16,
    exclusive_output: bool,
    low_delay: bool,
}

/// Times the audio stopped because a device went away, and for how long in all.
#[derive(Default)]
struct Outages {
    count: u32,
    total: Duration,
    since: Option<Instant>,
}

impl Outages {
    fn begin(&mut self) {
        self.count += 1;
        self.since = Some(Instant::now());
    }

    /// Ends the outage in progress, if any: how long it lasted.
    fn end(&mut self) -> Option<Duration> {
        let length = self.since.take()?.elapsed();
        self.total += length;
        Some(length)
    }
}

struct Controller {
    devices: Devices,
    preset: PresetChoice,
    user_dir: Option<PathBuf>,
    /// The text, origin and name of the preset file playing: a reload only looks further if
    /// they change.
    preset_text: String,
    origin: String,
    preset_name: String,
    /// The preset playing: what a reload or an edit is compared with.
    running: Preset,
    /// What `running` wears.
    disguise: Option<DisguiseSettings>,
    /// `running` is an edit ([`Voice::apply_preset`]) its file may not have yet: a change of
    /// that file is only taken once it is the edit (saved), unless the edit is forgotten.
    edited: bool,
    preset_folder: Option<PathBuf>,
    sink: Box<dyn FnMut(VoiceEvent) + Send>,
    /// Kept for the audio threads and the watchers to come: the queue never ends while the
    /// controller runs.
    events: SyncSender<Internal>,
    commands: Sender<EngineCommand>,
    wanted: Wanted,
    /// The audio thread was asked to stop (to turn off or to change microphone): its stop is
    /// not an outage.
    asked_to_stop: bool,
    /// The microphone to move to once the audio thread has stopped.
    switch_to: Option<DeviceInfo>,
    /// The streams are open, and the microphone's first packet is awaited to say so.
    opened: Option<Opened>,
    /// The microphone has sent audio since the streams opened.
    heard: bool,
    /// The microphone was reported silent: its streams are closing.
    silent: bool,
    /// A device came or went before the microphone was heard: if it is not, the devices are
    /// looked at again rather than waiting for the next change.
    changed_while_opening: bool,
    /// The last waiting reported, not repeated at every change of devices.
    waiting: Option<Waiting>,
    outages: Outages,
    start: Instant,
    last_meter: Option<Meter>,
    /// What the engine knows of the voice through this microphone, and whether it was kept for
    /// the next start (`voices.toml`).
    voice: VoiceMemory,
    voice_kept: bool,
    /// The automatic level's gain as last told (`VoiceEvent::AutoGain`).
    auto_gain_told: Option<f32>,
    buffer_target_ms: f32,
    /// Programs already reported, by process.
    reported_players: HashSet<(u32, bool)>,
    watch_players: bool,
    watchers_started: bool,
    device_watcher: Option<Stopper>,
}

impl Controller {
    fn run(mut self, events: &Receiver<Internal>, parked: Parked) -> VoiceSummary {
        let mut audio = if self.wanted == Wanted::On {
            self.resume(parked, None)
        } else {
            self.ensure_watchers();
            self.emit(VoiceEvent::Off);
            Audio::Parked(parked)
        };
        // `self.events` keeps the queue open: every way out of this loop is a `return`.
        while let Ok(event) = events.recv() {
            audio = match event {
                Internal::Meter(meter) => {
                    self.on_meter(meter);
                    audio
                }
                Internal::Levels(levels) => {
                    self.emit(VoiceEvent::Levels(levels));
                    audio
                }
                Internal::Retired(garbage) => {
                    if let Retired::Sound(ended) = &garbage {
                        self.emit(VoiceEvent::SoundEnded(ended.number));
                    }
                    drop(garbage);
                    audio
                }
                Internal::Bypass(on) => {
                    let _ = self.commands.send(EngineCommand::Bypass(on));
                    audio
                }
                Internal::Reload => {
                    self.reload(true);
                    audio
                }
                Internal::Apply(preset) => {
                    match self.update_to(preset, false) {
                        Ok(_) => self.edited = true,
                        Err(error) => self.emit(VoiceEvent::PresetNotReloaded {
                            error: error.to_string(),
                            while_building: true,
                        }),
                    }
                    audio
                }
                Internal::Disguise(disguise) => {
                    self.disguise = disguise;
                    // The same preset: whether it is an edit does not change.
                    if let Err(error) = self.update_to(self.running.clone(), false) {
                        self.emit(VoiceEvent::PresetNotReloaded {
                            error: error.to_string(),
                            while_building: true,
                        });
                    }
                    audio
                }
                Internal::Sound(command) => {
                    // Kept for a later start, it would be heard then, out of the blue.
                    if self.heard {
                        let _ = self.commands.send(EngineCommand::Sound(command));
                    } else if let BoardCommand::Play(play) = command {
                        self.emit(VoiceEvent::SoundEnded(play.number));
                    }
                    audio
                }
                Internal::Lookup => {
                    self.edited = false;
                    self.reload(false);
                    audio
                }
                Internal::FilesChanged => {
                    self.reload(false);
                    audio
                }
                Internal::SetOn(on) => self.set_on(on, audio),
                Internal::SetMicrophone(microphone) => self.set_microphone(microphone, audio),
                Internal::Stop => {
                    self.wanted = Wanted::Quit;
                    match &audio {
                        Audio::Running(Some(stopper)) => stopper.stop(),
                        // Stopped as soon as the streams have opened (`on_started`).
                        Audio::Running(None) => {}
                        Audio::Parked(_) => return self.finish(Ok(())),
                    }
                    audio
                }
                Internal::Started(started) => self.on_started(started),
                Internal::Heard => {
                    self.on_heard();
                    audio
                }
                Internal::Silent => {
                    self.on_silent();
                    audio
                }
                Internal::Stopped(Stopped { parked, result }) => {
                    if self.wanted == Wanted::Quit {
                        return self.finish(result);
                    }
                    self.on_stopped(parked, result)
                }
                Internal::Watching(waker) => {
                    self.device_watcher = Some(waker);
                    audio
                }
                Internal::DevicesChanged => self.on_devices_changed(audio),
                Internal::Players(sessions) => {
                    self.report_players(&sessions);
                    audio
                }
                Internal::Recorded(recorded) => {
                    self.emit(VoiceEvent::Recorded(recorded));
                    audio
                }
                Internal::Unwatched(what, reason) => {
                    self.emit(VoiceEvent::Unwatched(what, reason));
                    audio
                }
            };
        }
        self.finish(Err(Error::NoData("the voice controller lost its queue".to_owned())))
    }

    fn emit(&mut self, event: VoiceEvent) {
        (self.sink)(event);
    }

    fn finish(&mut self, result: Result<(), Error>) -> VoiceSummary {
        self.outages.end();
        self.keep_voice();
        // It finds the queue closed, and ends: it would otherwise wait for a device to change, one
        // thread more each time the user listens to themselves.
        if let Some(watcher) = self.device_watcher.take() {
            watcher.stop();
        }
        VoiceSummary {
            elapsed: self.start.elapsed(),
            interruptions: self.outages.count,
            away: self.outages.total,
            meter: self.last_meter,
            result,
        }
    }

    /// Starts an audio thread if both devices are there (a microphone plugged into another
    /// USB port is found by its name, and its new ID kept). Otherwise reports what is waited
    /// for (once) and keeps the engine. `reason`: why the audio stopped, when nobody asked.
    fn resume(&mut self, parked: Parked, reason: Option<&str>) -> Audio {
        let waiting = match list_devices().map(|list| locate(&self.devices, &list)) {
            Ok(Ok((microphone, speaker))) => {
                if let Some(reason) = reason {
                    self.emit(VoiceEvent::Reopening(reason.to_owned()));
                }
                self.devices.microphone = microphone;
                self.devices.speaker = speaker;
                spawn_audio(&self.devices, parked, &self.events);
                return Audio::Running(None);
            }
            Ok(Err(missing)) => Waiting::Gone(missing),
            Err(error) => Waiting::CannotList(error.to_string()),
        };
        self.wait_for(waiting);
        Audio::Parked(parked)
    }

    /// Reports what the audio waits for, once.
    fn wait_for(&mut self, waiting: Waiting) {
        self.ensure_watchers();
        if self.waiting.as_ref() != Some(&waiting) {
            self.waiting = Some(waiting.clone());
            self.emit(VoiceEvent::Waiting(waiting));
        }
    }

    fn on_started(&mut self, started: Started) -> Audio {
        self.ensure_watchers();
        if self.wanted != Wanted::On || self.switch_to.is_some() {
            // Turned off, quitting or changing microphone while the streams were opening.
            self.asked_to_stop = true;
            started.stopper.stop();
            return Audio::Running(Some(started.stopper));
        }
        self.asked_to_stop = false;
        self.opened = Some(started.opened);
        Audio::Running(Some(started.stopper))
    }

    /// The microphone sends audio: only now is the voice on. A microphone that hangs opens as
    /// well as another one.
    fn on_heard(&mut self) {
        let Some(opened) = self.opened.take() else {
            // Asked to stop in the meantime.
            return;
        };
        self.heard = true;
        self.waiting = None;
        self.changed_while_opening = false;
        let back_after = self.outages.end();
        let output_holders = match &opened.output_mode {
            OutputMode::SharedInstead { in_use: true, .. } => self.output_holders(),
            _ => Vec::new(),
        };
        self.emit(VoiceEvent::Started {
            input_name: opened.input_name,
            output_name: opened.output_name,
            output_buffer_ms: f64::from(opened.output_buffer_frames) * 1000.0 / f64::from(SAMPLE_RATE),
            back_after,
            output_mode: opened.output_mode,
            output_holders,
        });
    }

    /// Said at once: closing the stream of a microphone that hangs can take long.
    fn on_silent(&mut self) {
        if self.wanted != Wanted::On || self.asked_to_stop {
            return;
        }
        self.silent = true;
        self.wait_for(Waiting::Silent(self.devices.microphone.name.clone()));
    }

    /// The other programs with a stream open on the output, by name.
    fn output_holders(&self) -> Vec<String> {
        let Ok(sessions) = SessionWatch::new(&self.devices.speaker.id).and_then(|watch| watch.sessions()) else {
            return Vec::new();
        };
        let processes = process_list::running_processes().unwrap_or_default();
        let mut names: Vec<String> = sessions
            .iter()
            .filter(|session| session.process_id != std::process::id())
            .map(|session| {
                if session.system_sounds {
                    "the Windows system sounds".to_owned()
                } else {
                    processes
                        .iter()
                        .find(|process| process.id == session.process_id)
                        .map_or_else(
                            || format!("process {}", session.process_id),
                            |process| process.name.clone(),
                        )
                }
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }

    fn on_stopped(&mut self, mut parked: Parked, result: Result<(), Error>) -> Audio {
        let asked = mem::take(&mut self.asked_to_stop);
        let heard = mem::take(&mut self.heard);
        let silent = mem::take(&mut self.silent);
        let changed = mem::take(&mut self.changed_while_opening);
        self.opened = None;
        self.end_sounds(&mut parked);
        if let Some(microphone) = self.switch_to.take() {
            self.use_microphone(microphone, &mut parked);
        }
        if self.wanted == Wanted::Off {
            self.keep_voice();
            self.waiting = None;
            self.emit(VoiceEvent::Off);
            return Audio::Parked(parked);
        }
        if asked {
            return self.resume(parked, None);
        }
        if heard {
            self.outages.begin();
        }
        let reason = result.err().map(|error| error.to_string());
        // Streams that carried audio are reopened at once: a device given a new format in
        // Windows ends its stream, and is still there. After a failed opening, or a microphone
        // that sent nothing, the next change of devices is waited for, rather than retrying in
        // a loop.
        if heard || changed {
            return self.resume(parked, reason.as_deref());
        }
        self.wait_for(if silent {
            Waiting::Silent(self.devices.microphone.name.clone())
        } else {
            Waiting::NotStarted(reason.unwrap_or_else(|| "stopped".to_owned()))
        });
        Audio::Parked(parked)
    }

    /// The streams are closed: the sounds of the soundboard stop there, those still in the queue
    /// included.
    fn end_sounds(&mut self, parked: &mut Parked) {
        while let Ok(command) = parked.commands.try_recv() {
            drop(parked.engine.apply(command));
        }
        parked.engine.clear_sounds();
        while let Some(ended) = parked.engine.take_ended_sound() {
            self.emit(VoiceEvent::SoundEnded(ended.number));
        }
    }

    fn on_devices_changed(&mut self, audio: Audio) -> Audio {
        if !self.heard && matches!(audio, Audio::Running(_)) {
            self.changed_while_opening = true;
        }
        match audio {
            Audio::Running(Some(stopper)) => {
                // A device in use went away: stop now, rather than wait for its stream to
                // notice (up to 2 s without audio).
                if !devices_present(&self.devices) {
                    stopper.stop();
                }
                Audio::Running(Some(stopper))
            }
            Audio::Parked(parked) if self.wanted == Wanted::On => self.resume(parked, None),
            off => off,
        }
    }

    fn set_on(&mut self, on: bool, audio: Audio) -> Audio {
        let wanted = if on { Wanted::On } else { Wanted::Off };
        if self.wanted == wanted || self.wanted == Wanted::Quit {
            return audio;
        }
        self.wanted = wanted;
        match audio {
            Audio::Running(Some(stopper)) => {
                // Off: stop. On again before the stop is done: `on_stopped` reopens.
                if !on {
                    self.asked_to_stop = true;
                    stopper.stop();
                }
                Audio::Running(Some(stopper))
            }
            // Off while opening: stopped once open (`on_started`), or ends by itself.
            Audio::Running(None) => {
                if !on {
                    self.asked_to_stop = true;
                }
                Audio::Running(None)
            }
            Audio::Parked(parked) if on => self.resume(parked, None),
            Audio::Parked(parked) => {
                self.waiting = None;
                self.emit(VoiceEvent::Off);
                Audio::Parked(parked)
            }
        }
    }

    fn set_microphone(&mut self, microphone: DeviceInfo, audio: Audio) -> Audio {
        match audio {
            Audio::Running(stopper) => {
                // Moved to once the audio thread has stopped (`on_stopped`).
                self.switch_to = Some(microphone);
                self.asked_to_stop = true;
                if let Some(stopper) = &stopper {
                    stopper.stop();
                }
                Audio::Running(stopper)
            }
            Audio::Parked(mut parked) => {
                self.use_microphone(microphone, &mut parked);
                if self.wanted == Wanted::On {
                    self.resume(parked, None)
                } else {
                    Audio::Parked(parked)
                }
            }
        }
    }

    /// From now on, the voice comes from `microphone`, through its own preset.
    fn use_microphone(&mut self, microphone: DeviceInfo, parked: &mut Parked) {
        self.keep_voice();
        self.voice = VoiceMemory::default();
        self.voice_kept = false;
        // The level of one microphone is not that of another.
        parked.engine.recall(&known_voice(&microphone));
        self.devices.microphone = microphone;
        self.waiting = None;
        if self.preset == PresetChoice::ForMicrophone {
            self.reload(false);
        }
    }

    /// Keeps what is known of the voice for the next start on this microphone. Nothing to say if
    /// it cannot: that start then learns it again.
    fn keep_voice(&mut self) {
        // A preset given for a run may not be the microphone's own sound; the user's own voice
        // in the headset goes through none.
        if self.preset != PresetChoice::ForMicrophone {
            return;
        }
        if let Some(path) = voices::path() {
            self.voice_kept |= voices::remember(&path, &self.devices.microphone, &self.voice).unwrap_or(false);
        }
    }

    fn on_meter(&mut self, meter: Meter) {
        self.voice = meter.memory;
        // As soon as there is enough of it: what the headset plays starts with it.
        if !self.voice_kept && self.voice.speech_s >= voices::WORTH_KEEPING_S {
            self.keep_voice();
            // Not tried again every second if it cannot be written.
            self.voice_kept = true;
        }
        let counts = |meter: &Meter| [meter.underruns, meter.overruns, meter.discontinuities];
        let before = self.last_meter.as_ref().map_or([0; 3], counts);
        let kinds = [Glitch::OutputShort, Glitch::OutputStalled, Glitch::MicrophoneGap];
        for ((kind, total), before) in kinds.into_iter().zip(counts(&meter)).zip(before) {
            let new = total.saturating_sub(before);
            if new > 0 {
                self.emit(VoiceEvent::Glitch { kind, new, total });
            }
        }
        self.note_buffer_raise(&meter);
        if let Some(gain_db) = meter.auto_gain_db
            && self
                .auto_gain_told
                .is_none_or(|told| (gain_db - told).abs() >= AUTO_GAIN_STEP_DB)
        {
            let was_db = self.auto_gain_told.replace(gain_db);
            self.emit(VoiceEvent::AutoGain {
                gain_db,
                was_db,
                input_peak_dbfs: meter.input_peak_dbfs,
            });
        }
        self.last_meter = Some(meter);
        self.emit(VoiceEvent::Meter(meter));
    }

    /// The engine keeps more audio for an output that takes it irregularly (VB-CABLE): the
    /// voice comes that much later, and it is remembered for the next time.
    fn note_buffer_raise(&mut self, meter: &Meter) {
        if meter.buffer_target_ms <= self.buffer_target_ms + 0.5 {
            return;
        }
        let later_ms = meter.buffer_target_ms - self.buffer_target_ms;
        self.buffer_target_ms = meter.buffer_target_ms;
        // Whole milliseconds, rounded up; to a tenth first, so that 10.000001 stays 10.
        let base = if self.devices.low_delay {
            LOW_DELAY_TARGET_MS
        } else {
            BUFFER_TARGET_MS
        };
        let extra = f64::from(meter.buffer_target_ms) - base;
        let extra_ms = ((extra * 10.0).round() / 10.0).ceil() as u32;
        let remembered = remember_output(&self.devices.speaker, extra_ms).map_err(|error| error.to_string());
        self.emit(VoiceEvent::BufferRaised {
            target_ms: meter.buffer_target_ms,
            later_ms,
            remembered,
        });
    }

    /// Looks the preset up again (the settings may name another one, a file of the same name
    /// may have appeared) and, if its text changed or `force`, moves to it: only the effects
    /// that changed are touched, unless `force` builds the whole chain again. While the audio
    /// waits (or is off), the changes wait in the queue. A broken preset leaves the current one
    /// playing. The file of a preset being edited is skipped until it has the edit (`edited`).
    fn reload(&mut self, force: bool) {
        if force {
            self.edited = false;
        }
        let query = match &self.preset {
            PresetChoice::Given(_) => return,
            PresetChoice::Fixed(query) => query.clone(),
            PresetChoice::ForMicrophone => {
                let settings = match Settings::path() {
                    Some(path) => Settings::load(&path),
                    None => Ok(Settings::default()),
                };
                match settings {
                    Ok(settings) => preset_query(&self.preset, &settings, &self.devices.microphone).0,
                    Err(error) => {
                        self.emit(VoiceEvent::PresetNotReloaded {
                            error: error.to_string(),
                            while_building: false,
                        });
                        return;
                    }
                }
            }
        };
        let found =
            find_preset(&query, self.user_dir.as_deref()).and_then(|source| source.text().map(|text| (source, text)));
        let (source, text) = match found {
            Ok(found) => found,
            Err(error) => {
                self.emit(VoiceEvent::PresetNotReloaded {
                    error: error.to_string(),
                    while_building: false,
                });
                return;
            }
        };
        let origin = source.origin.to_string();
        if !force && text == self.preset_text && origin == self.origin {
            return;
        }
        let same_preset = source.name.eq_ignore_ascii_case(&self.preset_name);
        let loaded = source.load(SAMPLE_RATE as f32);
        if self.edited && same_preset {
            match &loaded {
                // Saved: the file caught up with the edit.
                Ok(preset)
                    if preset.description == self.running.description && preset.effects == self.running.effects =>
                {
                    self.edited = false;
                }
                // Saved before the last changes (or changed by hand meanwhile): the edit is
                // newer, and its own save comes.
                _ => return,
            }
        } else {
            self.edited = false;
        }
        let updated = loaded.and_then(|preset| self.update_to(preset, force));
        match updated {
            Ok(changed) => {
                let renamed = source.name != self.preset_name || origin != self.origin;
                self.preset_text = text;
                self.origin = origin.clone();
                self.preset_name = source.name.clone();
                // The file the service just saved after an edit: nothing new to say.
                if changed || renamed {
                    self.emit(VoiceEvent::PresetReloaded {
                        name: source.name,
                        origin,
                        effects: self.running.effects.iter().filter(|effect| effect.enabled()).count(),
                    });
                }
            }
            Err(error) => self.emit(VoiceEvent::PresetNotReloaded {
                error: error.to_string(),
                while_building: true,
            }),
        }
    }

    /// Moves the audio to `preset`: only the effects that changed are told (set again, switched
    /// on or off, built again), unless their order or their delay changed, or `rebuild`: the
    /// whole chain is then built again, and crossfades. `false` when it is the one playing.
    fn update_to(&mut self, mut preset: Preset, rebuild: bool) -> Result<bool, Error> {
        preset.disguise.clone_from(&self.disguise);
        if !rebuild && preset == self.running {
            return Ok(false);
        }
        let commands = EngineCommand::to_preset(&self.running, &preset, rebuild)?;
        if self.voice.level_db.is_none() {
            // Learned elsewhere since the start: by "Made for you", which has just listened.
            let known = known_voice(&self.devices.microphone);
            let _ = self.commands.send(EngineCommand::Known(known));
        }
        for command in commands {
            let _ = self.commands.send(command);
        }
        self.running = preset;
        Ok(true)
    }

    fn report_players(&mut self, sessions: &[AudioSession]) {
        let new = new_players(sessions, std::process::id(), &mut self.reported_players);
        if new.is_empty() {
            return;
        }
        let processes = process_list::running_processes().unwrap_or_default();
        for session in new {
            let name = if session.system_sounds {
                "the Windows system sounds".to_owned()
            } else {
                processes
                    .iter()
                    .find(|process| process.id == session.process_id)
                    .map_or_else(
                        || format!("process {}", session.process_id),
                        |process| process.name.clone(),
                    )
            };
            self.emit(VoiceEvent::Player { session, name });
        }
    }

    /// Starts the watcher threads, once: when the audio first starts or first waits.
    fn ensure_watchers(&mut self) {
        if mem::replace(&mut self.watchers_started, true) {
            return;
        }
        spawn_device_watcher(self.events.clone());
        if let Some(folder) = self.preset_folder.clone() {
            self.spawn_folder_watcher(&folder, Watched::Presets);
        }
        if self.preset == PresetChoice::ForMicrophone {
            // `audio use` takes effect at once. Watched only if it exists: it is created with
            // the first choice, and nothing can change in it before.
            let folder = Settings::path()
                .and_then(|path| path.parent().map(Path::to_path_buf))
                .filter(|folder| folder.is_dir() && Some(folder.as_path()) != self.preset_folder.as_deref());
            if let Some(folder) = folder {
                self.spawn_folder_watcher(&folder, Watched::Settings);
            }
        }
        if self.watch_players {
            spawn_player_watcher(self.devices.speaker.id.clone(), self.events.clone());
        }
    }

    fn spawn_folder_watcher(&mut self, folder: &Path, what: Watched) {
        let mut watch = match FolderWatch::new(folder) {
            Ok(watch) => watch,
            Err(error) => {
                self.emit(VoiceEvent::Unwatched(what, error.to_string()));
                return;
            }
        };
        let events = self.events.clone();
        spawn_named("audio folder watch", move || {
            while watch.wait_settled(SAVE_SETTLE).is_ok() {
                if events.send(Internal::FilesChanged).is_err() {
                    return;
                }
            }
        });
    }
}

/// Like `thread::spawn`, with a name: Windows shows it in Process Explorer and in debuggers.
fn spawn_named(name: &str, run: impl FnOnce() + Send + 'static) {
    // Only fails when Windows cannot create a thread, where `thread::spawn` panics too.
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(run)
        .expect("Windows can start a thread");
}

/// What was learned of the voice through `microphone`, the last times.
fn known_voice(microphone: &DeviceInfo) -> VoiceMemory {
    voices::path()
        .and_then(|path| voices::recall(&path, microphone))
        .unwrap_or_default()
}

/// Saves the extra buffer `output` needs in `settings.toml`.
fn remember_output(output: &DeviceInfo, extra_ms: u32) -> Result<(), Error> {
    let path = Settings::path().ok_or_else(|| Error::Settings("%APPDATA% is not set".to_owned()))?;
    // Read again: `audio use` or the service may have changed the file since the start.
    let mut settings = Settings::load(&path)?;
    settings.remember_output(output, extra_ms);
    settings.save(&path)
}

/// Starts an audio thread on `devices`. It sends `Started` once the streams are open, and
/// `Stopped` at the end, with the engine.
fn spawn_audio(devices: &Devices, parked: Parked, events: &SyncSender<Internal>) {
    let devices = devices.clone();
    let events = events.clone();
    // The streams are opened on the audio thread itself: COM objects stay on the thread that
    // created them (`Duplex` is not `Send`, so the compiler would refuse otherwise). `move`
    // gives the thread the engine itself (no copy, no lock); it gives it back in `Stopped`.
    // Named after what it carries, for the tools that show what each thread costs.
    let name = if devices.low_delay {
        "own voice audio"
    } else {
        "voice audio"
    };
    spawn_named(name, move || {
        let mut parked = parked;
        let result = run_audio(&devices, &mut parked, &events);
        let _ = events.send(Internal::Stopped(Stopped { parked, result }));
    });
}

/// The audio thread: opens the streams, then runs them until stopped.
fn run_audio(devices: &Devices, parked: &mut Parked, events: &SyncSender<Internal>) -> Result<(), Error> {
    let mut duplex = Duplex::open(
        &devices.microphone.id,
        devices.input_channels,
        &devices.speaker.id,
        devices.output_channels,
        SAMPLE_RATE,
        OUTPUT_BUFFER,
        devices.exclusive_output,
    )?;
    if devices.low_delay {
        duplex.queue_little()?;
    }
    if let (Some(extra_ms), false) = (
        parked.shared_extra_ms,
        matches!(duplex.output_mode(), OutputMode::Exclusive { .. }),
    ) {
        // Shared after all: the buffer this output needs then (raised once, kept after).
        parked.engine.expect_irregular_output(extra_ms);
    }
    parked.engine.restart();
    let started = Started {
        stopper: duplex.stopper(),
        opened: Opened {
            input_name: duplex.input_name().to_owned(),
            output_name: duplex.output_name().to_owned(),
            output_buffer_frames: duplex.output_buffer_frames(),
            output_mode: duplex.output_mode().clone(),
        },
    };
    if events.send(Internal::Started(started)).is_err() {
        return Ok(());
    }
    let recorders =
        virtual_cable_input(std::slice::from_ref(&devices.speaker)).and_then(|_| Recorders::watch(events.clone()));
    // Borrows different fields of `parked` at once: the compiler sees they do not overlap.
    let mut handler = Handler {
        engine: &mut parked.engine,
        commands: &parked.commands,
        levels_wanted: parked.levels_wanted.as_deref(),
        recorders,
        events,
        heard: false,
    };
    duplex.run(&mut handler)
}

/// What the audio thread does with each packet: commands first, then the engine, then the
/// reports, all without blocking (`try_recv`, `try_send`). It borrows what it uses (`'a`: it
/// cannot outlive them) and owns nothing.
struct Handler<'a> {
    engine: &'a mut Engine,
    commands: &'a Receiver<EngineCommand>,
    /// Read at each packet (an atomic load: no lock, no wait).
    levels_wanted: Option<&'a AtomicBool>,
    /// Whether anyone hears the voice; `None`: always taken so.
    recorders: Option<Recorders>,
    events: &'a SyncSender<Internal>,
    /// The controller knows that the microphone sends audio.
    heard: bool,
}

impl DuplexHandler for Handler<'_> {
    fn captured(&mut self, samples: &[f32], now: Duration, discontinuity: bool) {
        if !self.heard {
            // A full queue: said at the next packet.
            self.heard = self.events.try_send(Internal::Heard).is_ok();
        }
        while let Ok(command) = self.commands.try_recv() {
            if let Some(retired) = self.engine.apply(command) {
                let _ = self.events.try_send(Internal::Retired(retired));
            }
        }
        let watched = self.levels_wanted.is_some_and(|wanted| wanted.load(Ordering::Relaxed));
        // The levels on screen are those of the voice as others would hear it.
        let recorded = self.recorders.as_ref().is_none_or(Recorders::any);
        self.engine.set_resting(!recorded && !watched);
        self.engine.captured(samples, now, discontinuity);
        if let Some(retired) = self.engine.take_retired() {
            // A full queue (the controller stuck) drops it here: rare, and harmless.
            let _ = self.events.try_send(Internal::Retired(retired));
        }
        if let Some(ended) = self.engine.take_ended_sound()
            && let Err(TrySendError::Full(Internal::Retired(Retired::Sound(ended)))) =
                self.events.try_send(Internal::Retired(Retired::Sound(ended)))
        {
            // Whoever started it waits for its end: said with a later packet.
            self.engine.keep_ended_sound(ended);
        }
        if let Some(meter) = self.engine.take_meter() {
            let _ = self.events.try_send(Internal::Meter(meter));
        }
        self.engine.watch_levels(watched);
        if let Some(levels) = self.engine.take_levels() {
            // A full queue drops these levels: the next ones come 40 ms later.
            let _ = self.events.try_send(Internal::Levels(levels));
        }
    }

    fn render(&mut self, out: &mut [f32], now: Duration) {
        self.engine.render(out, now);
    }

    fn microphone_silent(&mut self) {
        // The streams are ending: waiting for room in the queue harms nothing any more.
        let _ = self.events.send(Internal::Silent);
    }
}

/// The microphone and the output in `list` (in another USB port, under their new ID), or the
/// names of the ones missing.
fn locate(devices: &Devices, list: &[DeviceInfo]) -> Result<(DeviceInfo, DeviceInfo), Vec<String>> {
    let microphone = find_again(list, &devices.microphone);
    let speaker = find_again(list, &devices.speaker);
    if let (Some(microphone), Some(speaker)) = (microphone, speaker) {
        return Ok((microphone.clone(), speaker.clone()));
    }
    Err([
        (microphone.is_none(), &devices.microphone.name),
        (speaker.is_none(), &devices.speaker.name),
    ]
    .into_iter()
    .filter(|(missing, _)| *missing)
    .map(|(_, name)| name.clone())
    .collect())
}

/// Whether both devices are still there. When they cannot be listed, taken as there: the
/// streams notice a missing device by themselves.
fn devices_present(devices: &Devices) -> bool {
    list_devices().map_or(true, |list| locate(devices, &list).is_ok())
}

fn spawn_device_watcher(events: SyncSender<Internal>) {
    spawn_named("audio device watch", move || {
        // Created on this thread: it holds COM objects, which stay on the thread that created
        // them (`DeviceWatch` is not `Send`).
        let mut watch = match DeviceWatch::new() {
            Ok(watch) => watch,
            Err(error) => {
                let _ = events.send(Internal::Unwatched(Watched::Devices, error.to_string()));
                return;
            }
        };
        if events.send(Internal::Watching(watch.waker())).is_err() {
            return;
        }
        while watch.wait_settled(DEVICES_SETTLE).is_ok() {
            if events.send(Internal::DevicesChanged).is_err() {
                return;
            }
        }
    });
}

/// Whatever another program plays into the output is mixed with the voice, and heard by
/// everyone (a capture card's sound sent there by a setting, a game…). Windows says when a
/// program opens a stream on the output: each one is reported.
fn spawn_player_watcher(output_id: String, events: SyncSender<Internal>) {
    spawn_named("audio program watch", move || {
        // Created on this thread: it holds COM objects (`SessionWatch` is not `Send`).
        let mut watch = match SessionWatch::new(&output_id) {
            Ok(watch) => watch,
            Err(error) => {
                let _ = events.send(Internal::Unwatched(Watched::Players, error.to_string()));
                return;
            }
        };
        loop {
            match watch.sessions() {
                Ok(sessions) => {
                    if events.send(Internal::Players(sessions)).is_err() {
                        return;
                    }
                }
                Err(error) => {
                    let _ = events.send(Internal::Unwatched(Watched::Players, error.to_string()));
                    return;
                }
            }
            if watch.wait().is_err() {
                return;
            }
        }
    });
}

/// Whether any program records the virtual cable the voice goes to, followed by a thread of its
/// own as long as this is held. One is taken to until the contrary is known for sure.
struct Recorders {
    any: Arc<AtomicBool>,
    stopper: Stopper,
}

impl Recorders {
    /// `None`: it cannot be followed.
    fn watch(events: SyncSender<Internal>) -> Option<Self> {
        let recorders = Self {
            any: Arc::new(AtomicBool::new(true)),
            stopper: Stopper::new().ok()?,
        };
        let (any, stopper) = (Arc::clone(&recorders.any), recorders.stopper.clone());
        spawn_named("cable recorder watch", move || {
            let result = follow_recorders(&any, &stopper, &events);
            any.store(true, Ordering::Relaxed);
            if let Err(error) = result {
                let _ = events.send(Internal::Unwatched(Watched::Recorders, error.to_string()));
            }
        });
        Some(recorders)
    }

    fn any(&self) -> bool {
        self.any.load(Ordering::Relaxed)
    }
}

impl Drop for Recorders {
    fn drop(&mut self) {
        self.stopper.stop();
    }
}

/// Keeps `any` up to date until `stopper` stops it, asleep between two changes.
fn follow_recorders(any: &AtomicBool, stopper: &Stopper, events: &SyncSender<Internal>) -> Result<(), Error> {
    let devices = list_devices()?;
    let Some(cable) = virtual_cable_output(&devices) else {
        return Ok(());
    };
    // Created on this thread: it holds COM objects.
    let mut watch = RecorderWatch::new(&cable.id, stopper)?;
    loop {
        let recorded = watch.recording()?;
        let known = any.load(Ordering::Relaxed);
        // A program that only starts its stream again is back at once.
        let limit = (known && !recorded).then_some(REST_AFTER);
        if recorded && !known {
            any.store(true, Ordering::Relaxed);
            if events.send(Internal::Recorded(true)).is_err() {
                return Ok(());
            }
        }
        match watch.wait(limit)? {
            Woken::Changed => {}
            Woken::Stopped => return Ok(()),
            Woken::TimedOut => {
                any.store(false, Ordering::Relaxed);
                if events.send(Internal::Recorded(false)).is_err() {
                    return Ok(());
                }
            }
        }
    }
}

/// The sessions to report: not Rigsapp's own, not reported before (they are marked reported).
/// The system sounds have a session on every output: reported only while they play.
fn new_players(sessions: &[AudioSession], own_process: u32, reported: &mut HashSet<(u32, bool)>) -> Vec<AudioSession> {
    sessions
        .iter()
        .filter(|session| session.process_id != own_process)
        .filter(|session| session.playing || !session.system_sounds)
        .filter(|session| reported.insert((session.process_id, session.system_sounds)))
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Direction;

    fn device(id: &str, name: &str, direction: Direction) -> DeviceInfo {
        DeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            direction,
            default_console: false,
            default_communications: false,
            mix_format: None,
        }
    }

    #[test]
    fn waits_for_the_devices_chosen_at_the_start_and_no_others() {
        let yeti = device("{a}", "Microphone (Yeti Classic)", Direction::Capture);
        let headset = device("{b}", "Headset Earphone (HyperX 7.1 Audio)", Direction::Render);
        let capture_card = device("{c}", "HDMI (StreamLine Mini+ GC311G2)", Direction::Capture);
        let screen = device("{d}", "ZOWIE XL LCD (NVIDIA High Definition Audio)", Direction::Render);
        let devices = Devices {
            microphone: yeti.clone(),
            speaker: headset.clone(),
            input_channels: 2,
            output_channels: 2,
            exclusive_output: false,
            low_delay: false,
        };
        let all = vec![yeti.clone(), headset.clone(), capture_card.clone(), screen.clone()];
        assert_eq!(locate(&devices, &all), Ok((yeti.clone(), headset.clone())));
        // The Yeti unplugged: Windows makes the capture card the default microphone, and it is
        // not taken instead.
        let mut capture_card_default = capture_card.clone();
        capture_card_default.default_console = true;
        let no_yeti = vec![headset.clone(), capture_card_default, screen.clone()];
        assert_eq!(locate(&devices, &no_yeti), Err(vec![yeti.name.clone()]));
        let neither = vec![capture_card.clone(), screen.clone()];
        assert_eq!(
            locate(&devices, &neither),
            Err(vec![yeti.name.clone(), headset.name.clone()])
        );
        // The Yeti back in another USB port: a new ID, found by its name.
        let moved = device("{z}", "Microphone (Yeti Classic)", Direction::Capture);
        let other_port = vec![moved.clone(), headset.clone(), capture_card, screen];
        assert_eq!(locate(&devices, &other_port), Ok((moved, headset)));
    }

    #[test]
    fn tells_the_automatic_level_each_time_it_has_moved_3_db() {
        let (mut controller, reported, _parked) = controller();
        let mut told = |gain: Option<f32>| {
            controller.on_meter(Meter {
                input_peak_dbfs: -40.0,
                output_peak_dbfs: -30.0,
                buffer_ms: 25.0,
                drift_ppm: 0.0,
                underruns: 0,
                overruns: 0,
                discontinuities: 0,
                load: 0.01,
                bypassed: false,
                buffer_target_ms: BUFFER_TARGET_MS as f32,
                auto_gain_db: gain,
                memory: VoiceMemory::default(),
            });
            reported
                .try_iter()
                .filter_map(|event| match event {
                    VoiceEvent::AutoGain {
                        gain_db,
                        was_db,
                        input_peak_dbfs,
                    } => Some((gain_db, was_db, input_peak_dbfs)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(told(None), [], "no automatic level in the chain");
        assert_eq!(told(Some(-5.0)), [(-5.0, None, -40.0)]);
        assert_eq!(told(Some(-3.0)), []);
        assert_eq!(told(Some(-1.5)), [(-1.5, Some(-5.0), -40.0)]);
        assert_eq!(told(Some(-4.0)), []);
    }

    /// A controller on devices that do not exist, with its audio thread said to run; what it
    /// reports, and the engine to hand back when that thread "stops".
    fn controller() -> (Controller, Receiver<VoiceEvent>, Parked) {
        let preset = Preset::parse("").unwrap();
        let engine = Engine::new(Chain::new(&preset, SAMPLE_RATE as f32).unwrap(), 2, 2);
        let (events, _) = mpsc::sync_channel(64);
        let (commands, command_receiver) = mpsc::channel();
        let (reports, reported) = mpsc::channel();
        let controller = Controller {
            devices: Devices {
                microphone: device("{rigsapp-test-mic}", "No Such Microphone", Direction::Capture),
                speaker: device("{rigsapp-test-out}", "No Such Output", Direction::Render),
                input_channels: 2,
                output_channels: 2,
                exclusive_output: false,
                low_delay: false,
            },
            preset: PresetChoice::Fixed("raw".to_owned()),
            user_dir: None,
            preset_text: String::new(),
            origin: String::new(),
            preset_name: "raw".to_owned(),
            running: preset,
            edited: false,
            preset_folder: None,
            sink: Box::new(move |event| reports.send(event).unwrap()),
            events,
            commands,
            wanted: Wanted::On,
            asked_to_stop: false,
            switch_to: None,
            opened: None,
            heard: false,
            silent: false,
            changed_while_opening: false,
            waiting: None,
            outages: Outages::default(),
            start: Instant::now(),
            last_meter: None,
            voice: VoiceMemory::default(),
            voice_kept: false,
            auto_gain_told: None,
            buffer_target_ms: BUFFER_TARGET_MS as f32,
            reported_players: HashSet::new(),
            disguise: None,
            watch_players: false,
            // None is started by the tests.
            watchers_started: true,
            device_watcher: None,
        };
        let parked = Parked {
            engine: Box::new(engine),
            commands: command_receiver,
            levels_wanted: None,
            shared_extra_ms: None,
        };
        (controller, reported, parked)
    }

    fn started() -> Started {
        Started {
            stopper: Stopper::unattached().unwrap(),
            opened: Opened {
                input_name: "No Such Microphone".to_owned(),
                output_name: "No Such Output".to_owned(),
                output_buffer_frames: 960,
                output_mode: OutputMode::Shared,
            },
        }
    }

    fn no_data() -> Result<(), Error> {
        Err(Error::NoData("sent no audio".to_owned()))
    }

    #[test]
    fn the_voice_is_on_once_the_microphone_is_heard() {
        let (mut controller, reported, _parked) = controller();
        controller.on_started(started());
        assert!(reported.try_recv().is_err());
        controller.on_heard();
        assert!(matches!(reported.try_recv(), Ok(VoiceEvent::Started { .. })));
    }

    #[test]
    fn a_sound_ends_with_the_streams_that_carried_it() {
        let (mut controller, events, mut parked) = controller();
        let play = |number| {
            BoardCommand::Play(crate::board::Play {
                number,
                sound: Arc::new(crate::board::Sound::new(&[0.5; 4800])),
                gain: 1.0,
                looped: true,
            })
        };
        parked.engine.apply(EngineCommand::Sound(play(1)));
        controller.commands.send(EngineCommand::Sound(play(2))).unwrap();
        controller.end_sounds(&mut parked);
        let mut ended: Vec<u64> = events
            .try_iter()
            .filter_map(|event| match event {
                VoiceEvent::SoundEnded(number) => Some(number),
                _ => None,
            })
            .collect();
        ended.sort_unstable();
        assert_eq!(ended, [1, 2]);
        assert!(parked.commands.try_recv().is_err());
    }

    #[test]
    fn a_microphone_that_never_sends_is_reported_once_and_not_reopened_in_a_loop() {
        let silent = VoiceEvent::Waiting(Waiting::Silent("No Such Microphone".to_owned()));
        let (mut controller, reported, parked) = controller();
        controller.on_started(started());
        controller.on_silent();
        // Said before its stream is closed, which can take long.
        assert_eq!(reported.try_recv(), Ok(silent.clone()));
        let audio = controller.on_stopped(parked, no_data());
        assert!(matches!(audio, Audio::Parked(_)));
        assert!(reported.try_recv().is_err());
        assert_eq!(controller.outages.count, 0);

        // Turned off, then on again: said again.
        let Audio::Parked(parked) = controller.set_on(false, audio) else {
            panic!("the audio was parked");
        };
        assert_eq!(reported.try_recv(), Ok(VoiceEvent::Off));
        controller.wanted = Wanted::On;
        controller.on_started(started());
        controller.on_silent();
        assert_eq!(reported.try_recv(), Ok(silent));
        controller.on_stopped(parked, no_data());
    }

    #[test]
    fn a_replug_while_the_silent_stream_closes_is_not_missed() {
        let (mut controller, reported, parked) = controller();
        let audio = controller.on_started(started());
        controller.on_silent();
        reported.try_recv().unwrap();
        controller.on_devices_changed(audio);
        // Looked at again at once: here, the devices do not exist.
        controller.on_stopped(parked, no_data());
        let missing = vec!["No Such Microphone".to_owned(), "No Such Output".to_owned()];
        assert_eq!(reported.try_recv(), Ok(VoiceEvent::Waiting(Waiting::Gone(missing))));
    }

    #[test]
    fn a_microphone_going_silent_is_an_outage() {
        let (mut controller, reported, parked) = controller();
        controller.on_started(started());
        controller.on_heard();
        reported.try_recv().unwrap();
        controller.on_silent();
        assert!(matches!(
            reported.try_recv(),
            Ok(VoiceEvent::Waiting(Waiting::Silent(_)))
        ));
        controller.on_stopped(parked, no_data());
        assert_eq!(controller.outages.count, 1);
        // Tried again once: the devices do not exist here, which is said.
        assert!(matches!(reported.try_recv(), Ok(VoiceEvent::Waiting(Waiting::Gone(_)))));
    }

    #[test]
    fn reports_each_other_program_once() {
        let session = |process_id, system_sounds, playing| AudioSession {
            process_id,
            system_sounds,
            playing,
        };
        let mut reported = HashSet::new();
        // Rigsapp itself (process 7) is never reported, the system sounds while silent neither.
        let at_start = [
            session(7, false, true),
            session(42, false, false),
            session(0, true, false),
        ];
        assert_eq!(
            new_players(&at_start, 7, &mut reported),
            vec![session(42, false, false)]
        );
        // A program opens the output: only it is new; the system sounds playing are reported.
        let later = [
            session(7, false, true),
            session(42, false, true),
            session(0, true, true),
            session(99, false, false),
        ];
        assert_eq!(
            new_players(&later, 7, &mut reported),
            vec![session(0, true, true), session(99, false, false)]
        );
        assert_eq!(new_players(&later, 7, &mut reported), vec![]);
    }

    #[test]
    fn the_preset_follows_the_choice_for_the_microphone() {
        let yeti = device("{a}", "Microphone (Yeti Classic)", Direction::Capture);
        let other = device("{b}", "Microphone (Other)", Direction::Capture);
        let mut settings = Settings::default();
        settings.choose(&yeti, "broadcast");
        let fixed = PresetChoice::Fixed("raw".to_owned());
        assert_eq!(preset_query(&fixed, &settings, &yeti), ("raw".to_owned(), false));
        let chosen = PresetChoice::ForMicrophone;
        assert_eq!(preset_query(&chosen, &settings, &yeti), ("broadcast".to_owned(), true));
        assert_eq!(
            preset_query(&chosen, &settings, &other),
            (DEFAULT_PRESET.to_owned(), false)
        );
    }
}
