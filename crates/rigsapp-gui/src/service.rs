//! The local channel to the service, on threads of its own: the window's thread never waits
//! for the service.
//!
//! - "service requests" runs the window's [`Command`]s one at a time: connect (starting the
//!   service when it is not running), switch the microphone, read the profiles, edit the
//!   preset, drive the headset, read and change the mouse. What takes seconds (applying a
//!   profile, reading the devices) runs on a short thread of its own, with its own connection,
//!   so that the microphone switch never waits behind it. The mouse is read and changed on
//!   this thread (its changes keep their order): what follows waits a second or so. While a
//!   slider is dragged, only its latest value is sent, and only the latest answer comes back
//!   (see [`superseded`]): the voice and the mouse follow the hand, with no backlog;
//! - "service events" sleeps in the pipe until the service sends something: its state at each
//!   change, the levels of the voice 25 times a second while a level meter is on screen
//!   ([`Command::WatchLevels`]), `stopping` before it quits.
//!
//! What they learn goes to the window as an [`Update`], through `post` (in the program,
//! `slint::invoke_from_event_loop`, which wakes the window's thread).
//!
//! `Arc<dyn Fn(Update) + Send + Sync>` is a shared pointer to a closure that any thread may
//! call (`Send + Sync`), like a `std::shared_ptr<std::function<void(Update)>>` whose target is
//! known to be thread-safe at compile time.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::{Command as Process, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::decks::Edit as DeckEdit;
use rigsapp_core::settings_copies::Copies;
use rigsapp_core::soundboard::Edit as SoundEdit;
use rigsapp_core::{log, process_list};
use rigsapp_ipc::{
    Client, ClientError, DeviceDetails, Disguise, Event, KeyboardDetails, KeyboardEdit, Levels, Listening,
    LogitechEdit, Microphone, MouseDetails, MouseEdit, Output, PartOutcome, PartResult, PresetDetails, PresetEdit,
    PresetInfo, ReplyBody, RequestBody, SetupEdit, State,
};

/// Built next to `Rigsapp.exe`.
const SERVICE_PROGRAM: &str = "rigsapp-service.exe";
/// How long the service may take to open its channel once started, or to end once asked.
const START_TIME: Duration = Duration::from_secs(5);
const STOP_TIME: Duration = Duration::from_secs(5);
/// While the service starts: how often to look for its channel (nothing tells when it opens).
const START_RETRY: Duration = Duration::from_millis(50);
/// Applying a profile, reading the devices or the mouse: the service answers once the devices
/// are done.
const DEVICES_TIME: Duration = Duration::from_secs(30);

/// What the window asks.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Studio(Box<RequestBody>),
    /// Connect, starting the service if it is not running.
    Connect,
    /// Stop the service that runs (whatever its version), start it again, connect.
    Restart,
    /// Stop the service, put a copy of the settings back ([`rigsapp_core::settings_copies`]) and
    /// start it again: [`Update::SettingsRestored`] says how it went.
    RestoreSettings(String),
    /// Whether Rigsapp handles a microphone at all.
    SetMicrophoneUsed(bool),
    SetMicrophoneOn(bool),
    SetBypass(bool),
    /// By its Windows endpoint ID.
    ChooseMicrophone(String),
    StartMicrophone(String),
    ChoosePreset(String),
    ReadMicrophones,
    ReadPresets,
    /// The microphone's preset, effect by effect.
    ReadPreset,
    /// A change to the microphone's preset: heard at once (in the headset too), saved by the
    /// service a second later.
    EditPreset(PresetEdit),
    /// The microphone's preset as it is now, saved under a new name, which it then goes through.
    SavePresetAs(String),
    /// Deletes the user's preset (their own version of one of Rigsapp's: Rigsapp's is back).
    DeletePreset(String),
    /// "Undo my changes" goes back to the preset as it is now (the microphone page opens).
    MarkPreset,
    /// The preset back to how it was when the microphone page opened.
    UndoPresetChanges,
    /// A level meter is on screen (`true`) or no longer (`false`): the service measures the
    /// levels only while one is.
    WatchLevels(bool),

    Listen(Listening),
    /// Records a take (`true`), or stops sooner (`false`).
    RecordTake(bool),
    /// The take is freed (the microphone page closed); the headset stops if it played it.
    ForgetTake,
    SetHeadsetBypass(bool),
    /// The microphone muted in Windows, for every program.
    SetMicrophoneMuted(bool),
    /// The user hears their own voice, at this volume.
    SetOwnVoice {
        on: bool,
        volume: u8,
    },
    /// The voice changer: the voice put on, or the user's own back.
    SetDisguise(Option<Disguise>),
    /// The outputs the headset can play to.
    ReadOutputs,
    /// By its Windows endpoint ID.
    ChooseHeadsetOutput(String),
    ApplyProfile(String),
    /// Read what the devices plugged in say now.
    ReadDevices,
    ReadProfiles,

    ReadMouse {
        device: String,
        profile: Option<u8>,
    },
    /// A change of the mouse page, to the profile shown: written by the service a second after
    /// the last one; with `ram`, the DPI or the lighting tried without writing them.
    EditMouse {
        device: String,
        profile: Option<u8>,
        ram: bool,
        edit: MouseEdit,
    },
    /// "Undo my changes" goes back to the mouse's profiles as they are now (its page opens).
    MarkMouse(String),
    /// The profiles back to how they were when the mouse page opened.
    UndoMouseChanges {
        device: String,
        profile: Option<u8>,
    },

    ReadKeyboard(String),
    /// A change of the keyboard page: stored by the service a second after the last one; with
    /// `ram`, only shown by the keyboard, never stored.
    EditKeyboard {
        device: String,
        ram: bool,
        edit: KeyboardEdit,
    },
    /// "Undo my changes" goes back to the keyboard as it is now (its page opens).
    MarkKeyboard(String),
    /// The keyboard back to how it was when its page opened.
    UndoKeyboardChanges(String),
}

/// What the window learns.
// The state is by far the largest: these are few, and each is read at once.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Studio(Box<RequestBody>, Box<ReplyBody>),
    /// Looking for the service; `starting`: it was not running and is being started.
    Connecting {
        starting: bool,
    },
    Connected,
    State(State),
    Levels(Levels),
    Devices(Vec<DeviceDetails>),
    Microphones(Vec<Microphone>),
    Presets {
        presets: Vec<PresetInfo>,
        chosen: Option<String>,
    },
    Preset(PresetDetails),
    /// The preset could not be read, changed, saved or deleted: why.
    PresetFailed(String),
    /// The outputs the headset can play to.
    Outputs(Vec<Output>),
    /// The headset could not play, record or change: why.
    HeadsetFailed(String),
    Profiles {
        names: Vec<String>,
        active: Option<String>,
    },
    ProfileApplied {
        profile: String,
        parts: Vec<PartResult>,
    },
    SettingsRestored(Result<(), String>),
    ProfileFailed {
        profile: String,
        error: String,
    },
    /// A setting of the microphone could not be changed: why.
    MicrophoneFailed(String),
    /// The mouse page: a profile of the mouse, as the service has it (changes not written yet
    /// included).
    Mouse(MouseDetails),
    /// The mouse could not be read (`change` false) or changed: why.
    MouseFailed {
        change: bool,
        error: String,
    },
    /// The keyboard page: the keyboard as the service has it (changes not stored yet included).
    Keyboard(KeyboardDetails),
    /// The keyboard could not be read (`change` false) or changed: why.
    KeyboardFailed {
        change: bool,
        error: String,
    },
    /// The channel closed without the service saying it stops: a crash, or it was killed.
    Lost,
    /// The service said it stops (Quit in its menu, end of the session).
    Stopping,
    /// The service running is from another build: its version.
    Outdated {
        service: String,
    },
    /// The service could not be reached or started: why.
    Unreachable(String),
}

pub type Post = Arc<dyn Fn(Update) + Send + Sync>;

/// Starts the "service requests" thread, which runs `commands` until the window drops its
/// sender, and the "device requests" one, which runs those a device answers: a slow one holds
/// neither the microphone nor the rest of the window.
pub fn start(commands: Receiver<Command>, post: Post) {
    let (devices, of_devices) = mpsc::channel();
    let main = Requests::new(Arc::clone(&post), Some(devices));
    let mut second = Requests::new(post, None);
    second.connected = Arc::clone(&main.connected);
    let both = [
        ("service requests", main, commands),
        ("device requests", second, of_devices),
    ];
    for (name, requests, commands) in both {
        let spawned = thread::Builder::new()
            .name(name.into())
            .spawn(move || requests.run(commands));
        if let Err(error) = spawned {
            log::line(format_args!("Cannot start the thread of the {name}: {error}"));
        }
    }
}

/// How this program introduces itself (the service's log shows it).
pub(crate) fn client_name() -> String {
    format!("Rigsapp {}", env!("CARGO_PKG_VERSION"))
}

struct Requests {
    post: Post,
    client: Option<Client>,
    /// Counts the connections: an events thread speaks only for the latest one (the old one
    /// says `stopping` when the window restarts the service, which must not close it).
    generation: Arc<AtomicU64>,
    /// The connection of the first thread (its `generation`), 0 without one: the second one
    /// follows it, never starting the service nor speaking to one of another version.
    connected: Arc<AtomicU64>,
    /// Of the second thread: the connection it follows.
    joined: u64,
    /// Where the first thread sends what a device answers; `None`: this is the second one.
    devices: Option<Sender<Command>>,
    /// A level meter is on screen: asked again of each new connection.
    levels_watched: bool,
}

impl Requests {
    fn new(post: Post, devices: Option<Sender<Command>>) -> Self {
        Self {
            post,
            client: None,
            generation: Arc::new(AtomicU64::new(0)),
            connected: Arc::new(AtomicU64::new(0)),
            joined: 0,
            devices,
            levels_watched: false,
        }
    }

    fn run(mut self, commands: Receiver<Command>) {
        // The commands not run yet: those waiting in the channel are moved here before each
        // one runs, to see whether a later one makes it pointless.
        let mut queue = VecDeque::new();
        loop {
            let command = match queue.pop_front() {
                Some(command) => command,
                // Ends once the window is gone (its sender dropped).
                None => match commands.recv() {
                    Ok(command) => command,
                    Err(_) => return,
                },
            };
            queue.extend(commands.try_iter());
            match &self.devices {
                Some(devices) if waits_for_a_device(&command) => {
                    let _ = devices.send(command);
                    continue;
                }
                Some(_) => {}
                None => self.join(),
            }
            if superseded(&command, &queue) {
                continue;
            }
            match command {
                Command::Studio(request) if matches!(*request, RequestBody::AddSound { .. }) => self.add_sound(request),
                Command::Studio(request) => {
                    // Answered once the devices' thread has asked the headset or the keyboard.
                    let slow = self.devices.is_none();
                    let reply = match self.client.as_mut().map(|client| {
                        if slow {
                            client.request_waiting((*request).clone(), DEVICES_TIME)
                        } else {
                            client.request((*request).clone())
                        }
                    }) {
                        Some(Ok(reply)) => reply,
                        Some(Err(error)) => {
                            self.forget_if_closed(&error);
                            ReplyBody::Error {
                                message: error.to_string(),
                            }
                        }
                        None => ReplyBody::Error {
                            message: "service offline".to_owned(),
                        },
                    };
                    (self.post)(Update::Studio(request, Box::new(reply)));
                }
                Command::Connect => self.connect(),
                Command::Restart => self.restart(),
                Command::RestoreSettings(copy) => self.restore_settings(&copy),
                Command::SetMicrophoneUsed(used) => self.change_microphone(RequestBody::SetMicrophoneUsed { used }),
                Command::SetMicrophoneOn(on) => self.change_microphone(RequestBody::SetMicrophoneOn { on }),
                Command::SetBypass(on) => self.change_microphone(RequestBody::SetBypass { on }),
                Command::StartMicrophone(microphone_id) => {
                    self.change_microphone(RequestBody::StartMicrophone { microphone_id });
                }
                Command::ChooseMicrophone(microphone_id) => {
                    self.change_microphone(RequestBody::ChooseMicrophone { microphone_id });
                }
                Command::ChoosePreset(name) => self.change_microphone(RequestBody::ChoosePreset { name }),
                Command::ReadMicrophones => self.read_microphones(),
                Command::ReadPresets => self.read_presets(),
                Command::ReadPreset => self.preset_request(RequestBody::Preset, &commands, &mut queue),
                Command::EditPreset(edit) => {
                    self.preset_request(RequestBody::EditPreset { edit }, &commands, &mut queue);
                }
                Command::SavePresetAs(name) => self.change_preset(RequestBody::SavePresetAs { name }),
                Command::DeletePreset(name) => self.change_preset(RequestBody::DeletePreset { name }),
                Command::MarkPreset => self.mark_preset(),
                Command::UndoPresetChanges => self.change_preset(RequestBody::UndoPresetChanges),
                Command::WatchLevels(on) => {
                    self.levels_watched = on;
                    self.watch_levels();
                }
                Command::Listen(to) => self.change_headset(RequestBody::Listen { to }),
                Command::RecordTake(on) => self.change_headset(RequestBody::RecordTake { on }),
                Command::ForgetTake => self.change_headset(RequestBody::ForgetTake),
                Command::SetMicrophoneMuted(on) => self.change_headset(RequestBody::SetMicrophoneMuted { on }),
                Command::SetOwnVoice { on, volume } => self.change_headset(RequestBody::SetOwnVoice { on, volume }),
                Command::SetHeadsetBypass(on) => self.change_headset(RequestBody::SetHeadsetBypass { on }),
                Command::SetDisguise(disguise) => self.change_headset(RequestBody::SetDisguise { disguise }),
                Command::ReadOutputs => self.read_outputs(),
                Command::ChooseHeadsetOutput(output_id) => {
                    self.change_headset(RequestBody::ChooseHeadsetOutput { output_id });
                }
                Command::ReadProfiles => self.read_profiles(),
                Command::ApplyProfile(name) => self.apply_profile(name),
                Command::ReadDevices => self.read_devices(),
                Command::ReadMouse { device, profile } => {
                    self.mouse_request(RequestBody::Mouse { device, profile }, &commands, &mut queue);
                }
                Command::EditMouse {
                    device,
                    profile,
                    ram,
                    edit,
                } => {
                    let request = RequestBody::EditMouse {
                        device,
                        profile,
                        ram,
                        edit,
                    };
                    self.mouse_request(request, &commands, &mut queue);
                }
                Command::MarkMouse(device) => self.mark_mouse(device),
                Command::UndoMouseChanges { device, profile } => {
                    self.mouse_request(RequestBody::UndoMouseChanges { device, profile }, &commands, &mut queue);
                }
                Command::ReadKeyboard(device) => {
                    self.keyboard_request(RequestBody::Keyboard { device }, &commands, &mut queue);
                }
                Command::EditKeyboard { device, ram, edit } => {
                    let request = RequestBody::EditKeyboard { device, ram, edit };
                    self.keyboard_request(request, &commands, &mut queue);
                }
                Command::MarkKeyboard(device) => self.mark_keyboard(device),
                Command::UndoKeyboardChanges(device) => {
                    self.keyboard_request(RequestBody::UndoKeyboardChanges { device }, &commands, &mut queue);
                }
            }
        }
    }

    /// The second thread's own connection, as long as the first one has one.
    fn join(&mut self) {
        let connected = self.connected.load(Ordering::SeqCst);
        if connected == 0 || connected != self.joined {
            self.client = None;
        }
        if connected != 0 && self.client.is_none() {
            self.joined = connected;
            match Client::connect(&client_name()) {
                Ok(client) => self.client = Some(client),
                Err(error) => log::line(format_args!("Cannot reach the service for the devices: {error}")),
            }
        }
    }

    fn connect(&mut self) {
        self.client = None;
        self.connected.store(0, Ordering::SeqCst);
        // From now on, the events of an older connection are not news.
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        (self.post)(Update::Connecting { starting: false });
        let (requests, events) = match open(&self.post) {
            Ok(clients) => clients,
            Err(ClientError::Version { service, protocol }) => {
                log::line(format_args!(
                    "The service running is version {service}, protocol {protocol} (this window speaks {}): it \
                     needs a restart.",
                    rigsapp_ipc::PROTOCOL
                ));
                (self.post)(Update::Outdated { service });
                return;
            }
            Err(error) => {
                log::line(format_args!("Cannot reach the service: {error}"));
                (self.post)(Update::Unreachable(error.to_string()));
                return;
            }
        };
        log::line(format_args!(
            "Connected to the service {} (process {}).",
            requests.service_version(),
            requests
                .service_process_id()
                .map_or_else(|| "?".to_owned(), |id| id.to_string())
        ));
        let post = Arc::clone(&self.post);
        let current = Arc::clone(&self.generation);
        let spawned = thread::Builder::new()
            .name("service events".into())
            .spawn(move || listen(events, generation, &current, &post));
        if let Err(error) = spawned {
            log::line(format_args!("Cannot start the thread of the service's events: {error}"));
        }
        self.client = Some(requests);
        self.connected.store(generation, Ordering::SeqCst);
        (self.post)(Update::Connected);
        if self.levels_watched {
            self.watch_levels();
        }
        self.read_profiles();
        self.read_devices();
    }

    /// Stops the service that runs, if any (another version, or one that no longer answers
    /// well), then starts it again.
    fn restart(&mut self) {
        self.stop_service();
        self.connect();
    }

    fn restore_settings(&mut self, copy: &str) {
        let restored = if self.stop_service() {
            Copies::of_the_user()
                .and_then(|copies| copies.restore(copy, env!("CARGO_PKG_VERSION")))
                .map_err(|error| error.to_string())
        } else {
            // It would write its own settings over them.
            Err("the service did not stop".to_owned())
        };
        self.connect();
        (self.post)(Update::SettingsRestored(restored));
    }

    /// Stops the service that runs, whatever its version; returns whether none is left.
    fn stop_service(&mut self) -> bool {
        self.client = None;
        self.connected.store(0, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        (self.post)(Update::Connecting { starting: true });
        if let Ok(mut old) = Client::connect_any_version(&client_name()) {
            log::line(format_args!(
                "Stopping the service {} to restart it.",
                old.service_version()
            ));
            let process = old.service_process_id();
            // Closed: it stopped before its reply came through.
            let _ = old.request(RequestBody::Quit);
            drop(old);
            if let Some(id) = process
                && !process_list::wait_for_exit(id, STOP_TIME).unwrap_or(false)
            {
                log::line(format_args!(
                    "The service (process {id}) still runs after being asked to stop."
                ));
                return false;
            }
        }
        // One that does not answer is still at work.
        !process_list::running_processes()
            .unwrap_or_default()
            .iter()
            .any(|process| process.name.eq_ignore_ascii_case(SERVICE_PROGRAM))
    }

    /// A setting of the microphone: the new state follows as an event.
    fn change_microphone(&mut self, request: RequestBody) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let what = format!("{request:?}");
        match client.request(request) {
            Ok(ReplyBody::Done { warnings }) => {
                for warning in warnings {
                    log::line(format_args!("{what}: {warning}"));
                }
            }
            Ok(ReplyBody::Error { message }) => (self.post)(Update::MicrophoneFailed(message)),
            Ok(other) => (self.post)(Update::MicrophoneFailed(format!("unexpected reply: {other:?}"))),
            Err(error) => {
                self.forget_if_closed(&error);
                (self.post)(Update::MicrophoneFailed(error.to_string()));
            }
        }
    }

    /// Reads or edits the preset: the service answers with the preset as it is now, shown
    /// unless another read or edit waits (its answer will be newer).
    fn preset_request(&mut self, request: RequestBody, commands: &Receiver<Command>, queue: &mut VecDeque<Command>) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let edit = matches!(request, RequestBody::EditPreset { .. });
        let update = match client.request(request) {
            Ok(ReplyBody::Preset(details)) => {
                queue.extend(commands.try_iter());
                if queue.iter().any(answers_with_the_preset) {
                    return;
                }
                Update::Preset(details)
            }
            Ok(ReplyBody::Error { message }) => {
                log::line(format_args!(
                    "The preset could not be {}: {message}",
                    if edit { "changed" } else { "read" }
                ));
                Update::PresetFailed(message)
            }
            Ok(other) => Update::PresetFailed(format!("unexpected reply: {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                Update::PresetFailed(error.to_string())
            }
        };
        (self.post)(update);
    }

    /// Saves the preset under another name, or deletes one: the new state follows as an event.
    fn change_preset(&mut self, request: RequestBody) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let what = format!("{request:?}");
        match client.request(request) {
            Ok(ReplyBody::Done { warnings }) => {
                log::line(format_args!("{what}: done."));
                for warning in warnings {
                    log::line(format_args!("{what}: {warning}"));
                }
            }
            Ok(ReplyBody::Error { message }) => {
                log::line(format_args!("{what}: {message}"));
                (self.post)(Update::PresetFailed(message));
            }
            Ok(other) => (self.post)(Update::PresetFailed(format!("unexpected reply: {other:?}"))),
            Err(error) => {
                self.forget_if_closed(&error);
                (self.post)(Update::PresetFailed(error.to_string()));
            }
        }
    }

    /// "Undo my changes" starts from here: nothing to show if it fails (the button stays off).
    fn mark_preset(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::MarkPreset) {
            Ok(ReplyBody::Done { .. }) => {}
            Ok(ReplyBody::Error { message }) => log::line(format_args!("Cannot mark the preset: {message}")),
            Ok(other) => log::line(format_args!("Mark the preset: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot mark the preset: {error}"));
            }
        }
    }

    /// Reads or changes the mouse: the service answers with the profile shown as it is now
    /// (reading it, or a change in RAM, waits for the devices thread: up to a second or two),
    /// shown unless another read or change of the mouse waits (its answer will be newer).
    fn mouse_request(&mut self, request: RequestBody, commands: &Receiver<Command>, queue: &mut VecDeque<Command>) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let change = !matches!(request, RequestBody::Mouse { .. });
        let what = format!("{request:?}");
        let error = match client.request_waiting(request, DEVICES_TIME) {
            Ok(ReplyBody::Mouse(details)) => {
                queue.extend(commands.try_iter());
                if !queue.iter().any(|later| answers_with_the_profile(later, &details)) {
                    (self.post)(Update::Mouse(details));
                }
                return;
            }
            Ok(ReplyBody::Error { message }) => message,
            Ok(other) => format!("unexpected reply: {other:?}"),
            Err(error) => {
                self.forget_if_closed(&error);
                error.to_string()
            }
        };
        log::line(format_args!("{what}: {error}"));
        (self.post)(Update::MouseFailed { change, error });
    }

    /// "Undo my changes" starts from here: nothing to show if it fails (the button stays off).
    fn mark_mouse(&mut self, device: String) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::MarkMouse { device }) {
            Ok(ReplyBody::Done { .. }) => {}
            Ok(ReplyBody::Error { message }) => log::line(format_args!("Cannot mark the mouse: {message}")),
            Ok(other) => log::line(format_args!("Mark the mouse: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot mark the mouse: {error}"));
            }
        }
    }

    /// A change to the headset: the new state follows as an event.
    fn change_headset(&mut self, request: RequestBody) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let what = format!("{request:?}");
        let error = match client.request(request) {
            Ok(ReplyBody::Done { warnings }) => {
                for warning in warnings {
                    log::line(format_args!("{what}: {warning}"));
                }
                return;
            }
            Ok(ReplyBody::Error { message }) => message,
            Ok(other) => format!("unexpected reply: {other:?}"),
            Err(error) => {
                self.forget_if_closed(&error);
                error.to_string()
            }
        };
        log::line(format_args!("{what}: {error}"));
        (self.post)(Update::HeadsetFailed(error));
    }

    fn read_outputs(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::Outputs) {
            Ok(ReplyBody::Outputs { outputs }) => (self.post)(Update::Outputs(outputs)),
            Ok(ReplyBody::Error { message }) => log::line(format_args!("Cannot read the outputs: {message}")),
            Ok(other) => log::line(format_args!("Outputs: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot read the outputs: {error}"));
            }
        }
    }

    fn read_microphones(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::Microphones) {
            Ok(ReplyBody::Microphones { microphones }) => (self.post)(Update::Microphones(microphones)),
            Ok(other) => log::line(format_args!("Microphones: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot read the microphones: {error}"));
            }
        }
    }

    fn read_presets(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::Presets) {
            Ok(ReplyBody::Presets { presets, chosen }) => (self.post)(Update::Presets { presets, chosen }),
            Ok(other) => log::line(format_args!("Presets: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot read the presets: {error}"));
            }
        }
    }

    /// The levels go to the events connection: the service sends them to every subscribed
    /// connection of this program.
    fn watch_levels(&mut self) {
        let on = self.levels_watched;
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::WatchLevels { on }) {
            Ok(ReplyBody::Done { .. }) => {}
            Ok(other) => log::line(format_args!("Levels: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot ask for the levels: {error}"));
            }
        }
    }

    fn read_profiles(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::Profiles) {
            Ok(ReplyBody::Profiles { names, active }) => (self.post)(Update::Profiles { names, active }),
            Ok(other) => log::line(format_args!("Profiles: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot read the profiles: {error}"));
            }
        }
    }

    /// A long file takes seconds: on a connection of its own.
    fn add_sound(&self, request: Box<RequestBody>) {
        let post = Arc::clone(&self.post);
        aside("add sound", move || {
            let reply = slow_request((*request).clone()).unwrap_or_else(|error| ReplyBody::Error {
                message: error.to_string(),
            });
            post(Update::Studio(request, Box::new(reply)));
        });
    }

    /// On a connection of its own: the service answers once the devices are done (seconds).
    fn apply_profile(&self, name: String) {
        if self.client.is_none() {
            return;
        }
        let post = Arc::clone(&self.post);
        aside("apply profile", move || {
            let request = RequestBody::ApplyProfile {
                name: name.clone(),
                store: false,
            };
            let update = match slow_request(request) {
                Ok(ReplyBody::ProfileApplied { profile, parts }) => {
                    for part in &parts {
                        log::line(format_args!(
                            "Profile {profile}, {}: {}",
                            part.part,
                            outcome_text(&part.outcome)
                        ));
                    }
                    Update::ProfileApplied { profile, parts }
                }
                Ok(ReplyBody::Error { message }) => Update::ProfileFailed {
                    profile: name,
                    error: message,
                },
                Ok(other) => Update::ProfileFailed {
                    profile: name,
                    error: format!("unexpected reply: {other:?}"),
                },
                Err(error) => Update::ProfileFailed {
                    profile: name,
                    error: error.to_string(),
                },
            };
            if let Update::ProfileFailed { profile, error } = &update {
                log::line(format_args!("Profile {profile} not applied: {error}"));
            }
            post(update);
        });
    }

    /// On a connection of its own: the service opens each device (a second or two).
    fn read_devices(&self) {
        if self.client.is_none() {
            return;
        }
        let post = Arc::clone(&self.post);
        aside("read devices", move || match slow_request(RequestBody::Devices) {
            Ok(ReplyBody::Devices { devices }) => post(Update::Devices(devices)),
            Ok(other) => log::line(format_args!("Devices: unexpected reply {other:?}")),
            Err(error) => log::line(format_args!("Cannot read the devices: {error}")),
        });
    }

    /// Reads or changes the keyboard: the service answers with the keyboard as it is now
    /// (reading it waits for the devices thread), shown unless another read or change of this
    /// keyboard waits (its answer will be newer).
    fn keyboard_request(&mut self, request: RequestBody, commands: &Receiver<Command>, queue: &mut VecDeque<Command>) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let change = !matches!(request, RequestBody::Keyboard { .. });
        let what = match &request {
            // Not the list of a hundred keys in the log.
            RequestBody::EditKeyboard {
                edit: KeyboardEdit::Colour { keys, color },
                ..
            } => format!("Colour {color} for {} keys", keys.len()),
            other => format!("{other:?}"),
        };
        let error = match client.request_waiting(request, DEVICES_TIME) {
            Ok(ReplyBody::Keyboard(details)) => {
                queue.extend(commands.try_iter());
                if !queue
                    .iter()
                    .any(|later| answers_with_the_keyboard(later, &details.device))
                {
                    (self.post)(Update::Keyboard(details));
                }
                return;
            }
            Ok(ReplyBody::Error { message }) => message,
            Ok(other) => format!("unexpected reply: {other:?}"),
            Err(error) => {
                self.forget_if_closed(&error);
                error.to_string()
            }
        };
        log::line(format_args!("{what}: {error}"));
        (self.post)(Update::KeyboardFailed { change, error });
    }

    /// "Undo my changes" starts from here: nothing to show if it fails (the button stays off).
    fn mark_keyboard(&mut self, device: String) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.request(RequestBody::MarkKeyboard { device }) {
            Ok(ReplyBody::Done { .. }) => {}
            Ok(ReplyBody::Error { message }) => log::line(format_args!("Cannot mark the keyboard: {message}")),
            Ok(other) => log::line(format_args!("Mark the keyboard: unexpected reply {other:?}")),
            Err(error) => {
                self.forget_if_closed(&error);
                log::line(format_args!("Cannot mark the keyboard: {error}"));
            }
        }
    }

    /// The service closed the channel: the events thread reports it; requests wait for the
    /// next connection.
    fn forget_if_closed(&mut self, error: &ClientError) {
        if matches!(error, ClientError::Closed) {
            self.client = None;
            if self.devices.is_some() {
                self.connected.store(0, Ordering::SeqCst);
            }
        }
    }
}

/// Whether the service answers `command` only once a device has: up to several seconds. What
/// must keep its order with those is among them.
fn waits_for_a_device(command: &Command) -> bool {
    match command {
        Command::Studio(request) => matches!(
            **request,
            RequestBody::HeadsetSettings
                | RequestBody::EditHeadsetSettings { .. }
                | RequestBody::Logitech { .. }
                | RequestBody::EditLogitech { .. }
                | RequestBody::Onboard { .. }
                | RequestBody::StoreOnboard { .. }
                | RequestBody::RestoreOnboard { .. }
                | RequestBody::ChooseOnboard { .. }
                | RequestBody::Lamps
                | RequestBody::SetLamps { .. }
                | RequestBody::FollowLamps { .. }
                | RequestBody::SearchLamps { .. }
                | RequestBody::LinkLamps { .. }
                | RequestBody::StopLinkingLamps
                | RequestBody::UnlinkLamps { .. }
                | RequestBody::PlayLampScene { .. }
                | RequestBody::Cooling
                | RequestBody::SetCooling { .. }
                | RequestBody::MarkCooling
                | RequestBody::UndoCoolingChanges
        ),
        Command::ReadMouse { .. }
        | Command::EditMouse { .. }
        | Command::MarkMouse(_)
        | Command::UndoMouseChanges { .. }
        | Command::ReadKeyboard(_)
        | Command::EditKeyboard { .. }
        | Command::MarkKeyboard(_)
        | Command::UndoKeyboardChanges(_) => true,
        _ => false,
    }
}

/// Whether `command` is pointless because of a later one in `queue`: a read of the preset
/// followed by another read or an edit (whose answers are the preset, newer), a value of a
/// slider followed at once by another value of the same slider (it was dragged further); the
/// same for the mouse (a DPI slider, a colour being chosen) and the keyboard (the colour of
/// the same keys, the brightness).
fn superseded(command: &Command, queue: &VecDeque<Command>) -> bool {
    match command {
        Command::Studio(request)
            if matches!(
                **request,
                RequestBody::GamepadStatus
                    | RequestBody::HeadsetSettings
                    | RequestBody::BatteryHistory { .. }
                    | RequestBody::Cooling
                    | RequestBody::Lamps
                    | RequestBody::Deck { .. }
            ) =>
        {
            queue.iter().any(|next| next == command)
        }
        Command::Studio(request)
            if matches!(
                **request,
                RequestBody::KeyboardSetup { .. } | RequestBody::Onboard { .. } | RequestBody::Logitech { .. }
            ) =>
        {
            queue.iter().any(|next| next == command)
        }
        // Whole each time: the last one, unless it was turned on or off in between.
        Command::Studio(request) if matches!(**request, RequestBody::SetEqualizer { .. }) => {
            let on = |command: &Command| match command {
                Command::Studio(request) => match **request {
                    RequestBody::SetEqualizer { on, .. } => Some(on),
                    _ => None,
                },
                _ => None,
            };
            queue.iter().find_map(on) == on(command)
        }
        // The choice is whole each time: the last one for this fan.
        Command::Studio(request) if matches!(**request, RequestBody::SetCooling { .. }) => {
            let fan = |command: &Command| match command {
                Command::Studio(request) => match &**request {
                    RequestBody::SetCooling { unit, channel, .. } => Some((unit.clone(), channel.clone())),
                    _ => None,
                },
                _ => None,
            };
            queue.iter().any(|next| fan(next) == fan(command))
        }
        // A key is sent whole, and so is a brightness: only the last one counts.
        Command::Studio(request) if matches!(**request, RequestBody::EditDeck { .. }) => {
            let place = |command: &Command| {
                let Command::Studio(request) = command else { return None };
                let RequestBody::EditDeck { deck, edit, .. } = &**request else {
                    return None;
                };
                let place = match **edit {
                    DeckEdit::Key { profile, page, key, .. } => (0, profile, page, key),
                    DeckEdit::Dial {
                        profile, page, dial, ..
                    } => (1, profile, page, dial),
                    DeckEdit::Brightness { .. } => (2, 0, 0, 0),
                    DeckEdit::Glow { .. } => (3, 0, 0, 0),
                    _ => return None,
                };
                Some((deck.clone(), place))
            };
            place(command).is_some() && queue.front().and_then(place) == place(command)
        }
        // A slider being dragged: only where the hand is now.
        Command::Studio(request) if matches!(**request, RequestBody::EditLogitech { .. }) => {
            let place = |command: &Command| {
                let Command::Studio(request) = command else { return None };
                match &**request {
                    RequestBody::EditLogitech {
                        key,
                        edit: LogitechEdit::Setting { setting, .. },
                    } => Some((key.clone(), Some(setting.clone()))),
                    RequestBody::EditLogitech {
                        key,
                        edit: LogitechEdit::Lighting { .. },
                    } => Some((key.clone(), None)),
                    // The same keys, further along the slider.
                    RequestBody::EditLogitech {
                        key,
                        edit: LogitechEdit::Depth { keys },
                    } => {
                        let keys: Vec<u8> = keys.iter().map(|one| one.key).collect();
                        Some((key.clone(), Some(format!("depth of {keys:?}"))))
                    }
                    _ => None,
                }
            };
            place(command).is_some() && queue.front().and_then(place) == place(command)
        }
        // A part of a keyboard's setup is sent whole: only the last one counts.
        Command::Studio(request) if matches!(**request, RequestBody::EditKeyboardSetup { .. }) => {
            let part = |command: &Command| {
                let Command::Studio(request) = command else { return None };
                let RequestBody::EditKeyboardSetup {
                    device,
                    program,
                    edit: SetupEdit::Set { part },
                    ..
                } = &**request
                else {
                    return None;
                };
                Some((device.clone(), program.clone(), std::mem::discriminant(part)))
            };
            part(command).is_some() && queue.front().and_then(part) == part(command)
        }
        Command::Studio(request) if matches!(**request, RequestBody::EditSound { .. }) => {
            // Whose volume or name.
            let place = |command: &Command| {
                let Command::Studio(request) = command else { return None };
                match &**request {
                    RequestBody::EditSound {
                        edit: SoundEdit::Volume { sound, .. },
                    } => Some((0, sound.clone())),
                    RequestBody::EditSound {
                        edit: SoundEdit::Rename { sound, .. },
                    } => Some((1, sound.clone())),
                    RequestBody::EditSound {
                        edit: SoundEdit::HearVolume { .. },
                    } => Some((2, String::new())),
                    RequestBody::EditSound {
                        edit: SoundEdit::AllVolume { .. },
                    } => Some((3, String::new())),
                    _ => None,
                }
            };
            place(command).is_some() && queue.front().and_then(place) == place(command)
        }
        // The volume being dragged: only where the hand is now.
        Command::SetOwnVoice { .. } => matches!(queue.front(), Some(Command::SetOwnVoice { .. })),
        Command::SetDisguise(_) => matches!(queue.front(), Some(Command::SetDisguise(_))),
        Command::ReadKeyboard(device) => queue.iter().any(|later| answers_with_the_keyboard(later, device)),
        Command::EditKeyboard { device, ram, edit } => {
            let Some(Command::EditKeyboard {
                device: next_device,
                ram: next_ram,
                edit: next,
            }) = queue.front()
            else {
                return false;
            };
            let same_place = match (edit, next) {
                (KeyboardEdit::Colour { keys, .. }, KeyboardEdit::Colour { keys: next_keys, .. }) => keys == next_keys,
                (KeyboardEdit::Brightness { .. }, KeyboardEdit::Brightness { .. })
                | (KeyboardEdit::Reaction { .. }, KeyboardEdit::Reaction { .. })
                | (KeyboardEdit::Idle { .. }, KeyboardEdit::Idle { .. }) => true,
                (KeyboardEdit::Match { game: a, .. }, KeyboardEdit::Match { game: b, .. }) => a == b,
                (KeyboardEdit::Effect { keys, .. }, KeyboardEdit::Effect { keys: next_keys, .. }) => keys == next_keys,
                _ => false,
            };
            same_place && device == next_device && ram == next_ram
        }
        Command::ReadMouse { device, profile } => queue.iter().any(|later| match later {
            Command::ReadMouse {
                device: later_device,
                profile: later_profile,
            }
            | Command::EditMouse {
                device: later_device,
                profile: later_profile,
                ..
            }
            | Command::UndoMouseChanges {
                device: later_device,
                profile: later_profile,
            } => later_device == device && later_profile == profile,
            _ => false,
        }),
        Command::EditMouse {
            device,
            profile,
            ram,
            edit,
        } => {
            let Some(Command::EditMouse {
                device: next_device,
                profile: next_profile,
                ram: next_ram,
                edit: next,
            }) = queue.front()
            else {
                return false;
            };
            let same_place = match (edit, next) {
                (MouseEdit::Dpi { slot, .. }, MouseEdit::Dpi { slot: next_slot, .. }) => slot == next_slot,
                (MouseEdit::Lighting { zone, .. }, MouseEdit::Lighting { zone: next_zone, .. }) => zone == next_zone,
                (MouseEdit::Setting { setting, .. }, MouseEdit::Setting { setting: next, .. }) => setting == next,
                (MouseEdit::DpiColour { slot, .. }, MouseEdit::DpiColour { slot: next_slot, .. }) => slot == next_slot,
                (MouseEdit::SleepDelay(delay), MouseEdit::SleepDelay(next)) => delay.delay == next.delay,
                (MouseEdit::Debounce { .. }, MouseEdit::Debounce { .. }) => true,
                _ => false,
            };
            same_place && device == next_device && profile == next_profile && ram == next_ram
        }
        Command::ReadPreset => queue.iter().any(answers_with_the_preset),
        Command::EditPreset(edit) => {
            // A later value of the same setting, past those of others: one slider of the
            // microphone page moves several settings. Never past any other change.
            queue
                .iter()
                .map_while(|next| match next {
                    Command::EditPreset(next @ (PresetEdit::Setting { .. } | PresetEdit::BandSetting { .. })) => {
                        Some(next)
                    }
                    _ => None,
                })
                .any(|next| same_setting(edit, next))
        }
        _ => false,
    }
}

/// Whether both changes give a value to the same setting.
fn same_setting(edit: &PresetEdit, next: &PresetEdit) -> bool {
    match (edit, next) {
        (
            PresetEdit::Setting { effect, key, .. },
            PresetEdit::Setting {
                effect: next_effect,
                key: next_key,
                ..
            },
        ) => effect == next_effect && key == next_key,
        (
            PresetEdit::BandSetting { effect, band, key, .. },
            PresetEdit::BandSetting {
                effect: next_effect,
                band: next_band,
                key: next_key,
                ..
            },
        ) => effect == next_effect && band == next_band && key == next_key,
        _ => false,
    }
}

fn answers_with_the_preset(command: &Command) -> bool {
    matches!(command, Command::ReadPreset | Command::EditPreset(_))
}

/// Whether the answer to `command` will show the keyboard `shown` again, newer.
fn answers_with_the_keyboard(command: &Command, shown: &str) -> bool {
    match command {
        Command::ReadKeyboard(device) | Command::EditKeyboard { device, .. } | Command::UndoKeyboardChanges(device) => {
            device == shown
        }
        _ => false,
    }
}

/// Whether the answer to `command` will show the profile of `shown` again, newer: an answer
/// about another profile does not replace this one (a profile's chip clicked while a change
/// to the profile shown before still waits would never show).
fn answers_with_the_profile(command: &Command, shown: &MouseDetails) -> bool {
    let (Command::ReadMouse { device, profile }
    | Command::EditMouse { device, profile, .. }
    | Command::UndoMouseChanges { device, profile }) = command
    else {
        return false;
    };
    let in_use = shown
        .profiles
        .iter()
        .any(|profile| profile.number == shown.profile && profile.active);
    *device == shown.device
        && match profile {
            Some(number) => *number == shown.profile,
            // The profile in use.
            None => in_use,
        }
}

/// Runs `work` on a short thread of its own.
fn aside(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = thread::Builder::new().name(name.into()).spawn(work) {
        log::line(format_args!("Cannot start the thread \"{name}\": {error}"));
    }
}

/// What became of a part of a profile, for the log.
fn outcome_text(outcome: &PartOutcome) -> String {
    match outcome {
        PartOutcome::Applied { lines } if lines.is_empty() => "applied".to_owned(),
        PartOutcome::Applied { lines } => format!("applied: {}", lines.join("; ")),
        PartOutcome::Skipped { reason } => format!("skipped: {reason}"),
        PartOutcome::Failed { error } => format!("failed: {error}"),
        PartOutcome::Unknown => "an outcome this window does not know".to_owned(),
    }
}

/// One request on a connection of its own, for what takes seconds.
fn slow_request(body: RequestBody) -> Result<ReplyBody, ClientError> {
    Client::connect(&client_name())?.request_waiting(body, DEVICES_TIME)
}

/// Two connections to the service, starting it if it does not run: one for the requests, one
/// subscribed to its events.
fn open(post: &Post) -> Result<(Client, Client), ClientError> {
    let requests = match Client::connect(&client_name()) {
        Ok(client) => client,
        Err(ClientError::NotRunning) => start_service(post)?,
        Err(error) => return Err(error),
    };
    let mut events = Client::connect(&client_name())?;
    // No meters (once a second): the levels come when a meter is on screen.
    match events.request(RequestBody::Subscribe { meters: false })? {
        ReplyBody::Done { .. } => {}
        ReplyBody::Error { message } => return Err(ClientError::Refused(message)),
        other => return Err(ClientError::Protocol(format!("unexpected reply: {other:?}"))),
    }
    Ok((requests, events))
}

/// Starts `rigsapp-service.exe` from this program's folder, unless a service process already
/// runs (still opening its channel), then waits for its channel.
fn start_service(post: &Post) -> Result<Client, ClientError> {
    let mut child = None;
    if !service_process_runs() {
        let program = service_program().map_err(ClientError::Io)?;
        if !program.is_file() {
            return Err(ClientError::Refused(format!(
                "{} not found: it is installed next to Rigsapp.exe",
                program.display()
            )));
        }
        post(Update::Connecting { starting: true });
        log::line(format_args!(
            "The service is not running: starting {}.",
            program.display()
        ));
        // Its own process: it keeps running once the window closes.
        let spawned = Process::new(&program)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| ClientError::Refused(format!("cannot start {}: {error}", program.display())))?;
        child = Some(spawned);
    }
    let deadline = Instant::now() + START_TIME;
    loop {
        match Client::connect(&client_name()) {
            Err(ClientError::NotRunning) => {}
            result => return result,
        }
        if let Some(child) = child.as_mut()
            && let Ok(Some(exit)) = child.try_wait()
        {
            return Err(ClientError::Refused(format!(
                "the service stopped at once ({exit}): its log, %LOCALAPPDATA%\\Rigsapp\\service.log, says why"
            )));
        }
        if Instant::now() >= deadline {
            return Err(ClientError::Refused(format!(
                "the service runs but did not open its local channel in {} s: it may be an older version \
                 without one (quit it from its tray icon)",
                START_TIME.as_secs()
            )));
        }
        thread::sleep(START_RETRY);
    }
}

fn service_program() -> std::io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name(SERVICE_PROGRAM))
}

fn service_process_runs() -> bool {
    process_list::running_processes().is_ok_and(|processes| {
        processes
            .iter()
            .any(|process| process.name.eq_ignore_ascii_case(SERVICE_PROGRAM))
    })
}

/// The "service events" thread: sleeps in the pipe, posts what the service sends, as long as
/// its connection is the latest (`generation`).
fn listen(mut events: Client, generation: u64, current: &AtomicU64, post: &Post) {
    let latest = || current.load(Ordering::SeqCst) == generation;
    loop {
        let update = match events.next_event(None) {
            Ok(Some(Event::State(state))) => Update::State(*state),
            Ok(Some(Event::Levels(levels))) => Update::Levels(levels),
            Ok(Some(Event::Stopping)) => {
                if latest() {
                    log::line("The service says it stops.");
                    post(Update::Stopping);
                }
                return;
            }
            Ok(Some(Event::Meter(_) | Event::Unknown) | None) => continue,
            Err(error) => {
                if latest() {
                    log::line(format_args!("The service's channel closed without a word: {error}"));
                    post(Update::Lost);
                }
                return;
            }
        };
        if !latest() {
            return;
        }
        post(update);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(effect: usize, key: &str, value: f32) -> Command {
        Command::EditPreset(PresetEdit::Setting {
            effect,
            key: key.into(),
            value,
        })
    }

    #[test]
    fn only_the_last_value_of_a_dragged_slider_is_sent() {
        let queue = |commands: &[Command]| commands.iter().cloned().collect::<VecDeque<_>>();
        // Dragged further: the next value replaces it.
        assert!(superseded(
            &setting(1, "threshold_db", -30.0),
            &queue(&[setting(1, "threshold_db", -31.0)])
        ));
        // Another slider, or another effect: both are sent, in order.
        assert!(!superseded(
            &setting(1, "threshold_db", -30.0),
            &queue(&[setting(1, "ratio", 3.0)])
        ));
        assert!(!superseded(
            &setting(1, "threshold_db", -30.0),
            &queue(&[setting(2, "threshold_db", -30.0)])
        ));
        // One slider that moves two settings: each keeps its last value only.
        assert!(superseded(
            &setting(1, "max_reduction_db", 30.0),
            &queue(&[
                setting(1, "gate_reduction_db", 22.0),
                setting(1, "max_reduction_db", 31.0)
            ])
        ));
        // Not replaced across another change: that one must come between them.
        let on = Command::EditPreset(PresetEdit::EffectOn { effect: 1, on: false });
        assert!(!superseded(
            &setting(1, "threshold_db", -30.0),
            &queue(&[on.clone(), setting(1, "threshold_db", -31.0)])
        ));
        let band = |value| {
            Command::EditPreset(PresetEdit::BandSetting {
                effect: 4,
                band: 0,
                key: "gain_db".into(),
                value,
            })
        };
        assert!(superseded(&band(2.0), &queue(&[band(2.5)])));
        assert!(
            !superseded(&on, &queue(std::slice::from_ref(&on))),
            "a switch is never dropped"
        );
        // A read before an edit: the edit's answer is the preset.
        let read = Command::ReadPreset;
        assert!(superseded(&read, &queue(&[Command::ReadPresets, band(1.0)])));
        assert!(!superseded(&read, &queue(&[Command::ReadPresets])));
    }

    #[test]
    fn what_a_device_answers_holds_nothing_else() {
        assert!(waits_for_a_device(&Command::MarkMouse("g502".into())));
        assert!(waits_for_a_device(&Command::Studio(Box::new(
            RequestBody::HeadsetSettings
        ))));
        assert!(!waits_for_a_device(&Command::SetMicrophoneOn(true)));
        assert!(!waits_for_a_device(&Command::Studio(Box::new(RequestBody::Sounds))));
        assert!(!waits_for_a_device(&setting(1, "threshold_db", -30.0)));
    }

    #[test]
    fn only_the_last_dpi_or_colour_of_the_mouse_is_sent() {
        let queue = |commands: &[Command]| commands.iter().cloned().collect::<VecDeque<_>>();
        let dpi = |slot, dpi, ram| Command::EditMouse {
            device: "g502".into(),
            profile: Some(2),
            ram,
            edit: MouseEdit::Dpi { slot, dpi },
        };
        assert!(superseded(&dpi(1, 800, false), &queue(&[dpi(1, 850, false)])));
        assert!(
            !superseded(&dpi(1, 800, false), &queue(&[dpi(2, 850, false)])),
            "another slot"
        );
        assert!(
            !superseded(&dpi(1, 800, false), &queue(&[dpi(1, 850, true)])),
            "in RAM: another change"
        );
        let colour = |color: &str| Command::EditMouse {
            device: "g502".into(),
            profile: Some(2),
            ram: false,
            edit: MouseEdit::Lighting {
                zone: "logo".into(),
                effect: rigsapp_ipc::LightingEffect::Fixed { color: color.into() },
            },
        };
        assert!(superseded(&colour("FF0000"), &queue(&[colour("FF1000")])));
        let rate = Command::EditMouse {
            device: "g502".into(),
            profile: Some(2),
            ram: false,
            edit: MouseEdit::ReportRate { interval_ms: 2 },
        };
        assert!(!superseded(&rate, &queue(std::slice::from_ref(&rate))), "never dropped");
        // A read before a change of the same profile: the change's answer is the profile.
        let read = |profile| Command::ReadMouse {
            device: "g502".into(),
            profile,
        };
        assert!(superseded(&read(Some(2)), &queue(&[dpi(1, 800, false)])));
        assert!(
            !superseded(&read(Some(3)), &queue(&[dpi(1, 800, false)])),
            "another profile"
        );
        assert!(superseded(&read(None), &queue(&[read(None)])));
    }

    #[test]
    fn only_the_last_colour_or_brightness_of_the_keyboard_is_sent() {
        let queue = |commands: &[Command]| commands.iter().cloned().collect::<VecDeque<_>>();
        let colour = |keys: &[&str], color: &str, ram| Command::EditKeyboard {
            device: "k70".into(),
            ram,
            edit: KeyboardEdit::Colour {
                keys: keys.iter().map(|key| (*key).to_owned()).collect(),
                color: color.into(),
            },
        };
        let first = colour(&["z", "q"], "FF0000", false);
        assert!(superseded(&first, &queue(&[colour(&["z", "q"], "FF1000", false)])));
        assert!(
            !superseded(&first, &queue(&[colour(&["z"], "FF1000", false)])),
            "other keys"
        );
        assert!(
            !superseded(&first, &queue(&[colour(&["z", "q"], "FF1000", true)])),
            "in RAM: another change"
        );
        let brightness = |level| Command::EditKeyboard {
            device: "k70".into(),
            ram: false,
            edit: KeyboardEdit::Brightness { level },
        };
        assert!(superseded(&brightness(1), &queue(&[brightness(2)])));
        assert!(
            !superseded(&brightness(1), &queue(&[first.clone(), brightness(2)])),
            "a colour between the two"
        );
        let end = Command::EditKeyboard {
            device: "k70".into(),
            ram: true,
            edit: KeyboardEdit::EndTrial,
        };
        assert!(!superseded(&end, &queue(std::slice::from_ref(&end))), "never dropped");
        // A read before a change or an undo of the same keyboard: their answer is the keyboard.
        let read = Command::ReadKeyboard("k70".into());
        assert!(superseded(&read, &queue(&[Command::ReadDevices, brightness(1)])));
        assert!(superseded(&read, &queue(&[Command::UndoKeyboardChanges("k70".into())])));
        assert!(!superseded(&read, &queue(&[Command::MarkKeyboard("k70".into())])));
        assert!(!superseded(&read, &queue(&[Command::ReadKeyboard("k95".into())])));
    }

    #[test]
    fn outcomes_read_as_sentences_in_the_log() {
        let applied = PartOutcome::Applied {
            lines: vec!["onboard profile 2: already active".into(), "DPI 1600".into()],
        };
        assert_eq!(
            outcome_text(&applied),
            "applied: onboard profile 2: already active; DPI 1600"
        );
        assert_eq!(outcome_text(&PartOutcome::Applied { lines: Vec::new() }), "applied");
        let skipped = PartOutcome::Skipped {
            reason: "not plugged in".into(),
        };
        assert_eq!(outcome_text(&skipped), "skipped: not plugged in");
        let failed = PartOutcome::Failed {
            error: "no answer".into(),
        };
        assert_eq!(outcome_text(&failed), "failed: no answer");
    }
}
