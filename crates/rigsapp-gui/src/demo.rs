//! `Rigsapp --demo`: made-up devices in place of the service's, to see every look of the home
//! page (wireless devices too) without a service, and without touching any device. The window
//! cannot tell: this thread answers its [`Command`]s as the service would, the headset included
//! (nothing is heard: a take is "recorded" in a few seconds of waiting), and a G502 HERO whose
//! profiles change as the real one's would (nothing is written).

mod battery;
pub mod check;
pub mod decks;
pub mod fans;
mod keyboard;
pub mod lamps;
mod library;
mod logitech;
mod mouse;
pub(crate) mod preset;
mod sounds;

use std::f32::consts::TAU;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::habits::Habits;
use rigsapp_core::light_sync::{Follower, Follows, LitPart, Pattern, Plays, Sync};
use rigsapp_core::log;
use rigsapp_core::mix_rules::MixRules;
use rigsapp_ipc::{
    Battery, Charge, Device, DeviceDetails, EqualizerState, Headset, HeadsetEdit, HeadsetSettings, Levels, Listening,
    Microphone, MicrophoneState, Output, PartOutcome, PartResult, PresetDetails, ReplyBody, RequestBody, SoundOutput,
    State, Status,
};

use rigsapp_ipc::logitech::LogitechDevice;
use rigsapp_ipc::protocol::LightsState;

use crate::service::{Command, Post, Update};

/// As the service: the levels every 40 ms, while asked for.
const LEVELS_PERIOD: Duration = Duration::from_millis(40);
const YETI: &str = "Microphone (Yeti Classic)";
const STREAMLINE: &str = "Microphone (2- USB Audio (StreamLine))";
const HEADSET: &str = "Headset Earphone (HyperX 7.1 Audio)";
const SPEAKERS: &str = "Speakers (ZOWIE XL LCD)";
const DEMO_HEADSET: &str = "HyperX Cloud Alpha Wireless";
/// How long a take "records" for.
const DEMO_TAKE: Duration = Duration::from_secs(3);
const NOT_USED: &str = "Rigsapp handles no microphone: turn it on in Rigsapp's window first";

/// The commands the demo has not answered yet, for the test of the pages to wait as long as it takes.
#[cfg(test)]
pub static UNANSWERED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn start(commands: Receiver<Command>, post: Post) {
    let spawned = thread::Builder::new()
        .name("demo service".into())
        .spawn(move || run(&commands, &post));
    if let Err(error) = spawned {
        log::line(format_args!("Cannot start the demo: {error}"));
    }
}

/// The demo's presets: the microphone's, the user's own, what undoing goes back to.
struct Presets {
    chosen: String,
    /// The user's presets (edited or saved under a new name).
    own: Vec<PresetDetails>,
    revision: u64,
    /// Each preset changed since the microphone page opened, as it was before.
    marks: Vec<PresetDetails>,
}

impl Presets {
    fn current(&self) -> PresetDetails {
        PresetDetails {
            revision: self.revision,
            ..preset::current(&self.own, &self.chosen)
        }
    }

    /// `details` becomes the user's own preset of its name; Rigsapp's again if its settings are
    /// Rigsapp's (the user's version goes).
    fn keep(&mut self, details: &PresetDetails) {
        self.own.retain(|mine| !mine.name.eq_ignore_ascii_case(&details.name));
        if !details.builtin {
            self.own.push(details.clone());
        }
    }

    fn mark_of(&self) -> Option<&PresetDetails> {
        self.marks
            .iter()
            .find(|marked| marked.name.eq_ignore_ascii_case(&self.chosen))
    }

    fn can_undo(&self) -> bool {
        self.mark_of()
            .is_some_and(|marked| marked.effects != preset::current(&self.own, &self.chosen).effects)
    }

    /// The microphone's state says the preset changed.
    fn show(&mut self, state: &mut State) {
        self.revision += 1;
        state.microphone.preset_revision = self.revision;
        state.microphone.can_undo = self.can_undo();
    }
}

fn run(commands: &Receiver<Command>, post: &Post) {
    let started = Instant::now();
    let mut state = initial_state();
    let mut pads = rigsapp_core::gamepad::Settings {
        enabled: true,
        ..Default::default()
    };
    let mut profiles = vec!["Gaming".to_owned(), word("Travail", "Work").to_owned()];
    if !whole() {
        profiles.extend(["Stream".to_owned(), word("Nuit", "Night").to_owned()]);
    }
    let mut presets = Presets {
        chosen: "voice-clean".to_owned(),
        own: Vec::new(),
        revision: 0,
        marks: Vec::new(),
    };
    let mut levels_watched = false;
    let mut mice = ["g502x", "g502", "x3pro", "superstrike2"].map(|id| (id, mouse::DemoMouse::new(id)));
    let mut keyboards = ["k70", "apex", "ministreak", "apexpromini"].map(|id| (id, keyboard::DemoKeyboard::new(id)));
    let mut headset = demo_headset();
    let mut library = library::DemoLibrary::new();
    let mut sounds = sounds::DemoSounds::new();
    let mut fans = fans::DemoFans::new();
    let mut room = lamps::Lamps::default();
    let mut decks = decks::DemoDecks::new();
    state.decks = decks.decks();
    let mut logitech = logitech::DemoLogitech::new();
    state.logitech = logitech.devices();
    state.lights = lights(&state.lights.sync, &state.logitech);
    // When the take being recorded ends.
    let mut recording_ends: Option<Instant> = None;
    #[cfg(test)]
    let mut answering = 0;
    loop {
        // Back here, the last command is answered.
        #[cfg(test)]
        UNANSWERED.fetch_sub(std::mem::take(&mut answering), std::sync::atomic::Ordering::SeqCst);
        // Asleep but for the commands, unless levels are to be sent or a take ends.
        let mut wait = if levels_watched && state.microphone.on {
            LEVELS_PERIOD
        } else {
            Duration::from_secs(3600)
        };
        if let Some(ends) = recording_ends {
            wait = wait.min(ends.saturating_duration_since(Instant::now()));
        }
        let command = match commands.recv_timeout(wait) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => {
                if recording_ends.is_some_and(|ends| ends <= Instant::now()) {
                    recording_ends = None;
                    if let Some(headset) = state.microphone.headset.as_deref_mut() {
                        take_recorded(headset);
                    }
                    post(Update::State(state.clone()));
                }
                if levels_watched && state.microphone.on {
                    post(Update::Levels(levels(started.elapsed(), state.microphone.bypass)));
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        #[cfg(test)]
        {
            answering = 1;
        }
        match command {
            Command::Studio(request) if matches!(*request, RequestBody::SetHabits { .. }) => {
                if let RequestBody::SetHabits { habits } = *request {
                    state.habits = habits;
                    post(Update::State(state.clone()));
                }
            }
            Command::Studio(request) if matches!(*request, RequestBody::SetMixRules { .. }) => {
                if let RequestBody::SetMixRules { rules } = *request {
                    state.mix_rules = rules;
                    post(Update::State(state.clone()));
                }
            }
            Command::Studio(request) if matches!(*request, RequestBody::SetEqualizer { .. }) => {
                if let RequestBody::SetEqualizer {
                    on,
                    headphones,
                    through,
                    bands,
                } = &*request
                {
                    state.equalizer = EqualizerState {
                        on: *on,
                        playing: *on,
                        alone: true,
                        bands: bands.clone(),
                        ..equalizer(headphones, through)
                    };
                }
                post(Update::State(state.clone()));
                post(Update::Studio(
                    request,
                    Box::new(ReplyBody::Done { warnings: Vec::new() }),
                ));
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::KeyboardSetup { .. } | RequestBody::EditKeyboardSetup { .. }
                ) =>
            {
                let device = match &*request {
                    RequestBody::KeyboardSetup { device, .. } | RequestBody::EditKeyboardSetup { device, .. } => device,
                    _ => "apex",
                };
                let reply = keyboard_of(&mut keyboards, device).setup(&request, library.library());
                post(Update::Studio(request, Box::new(reply)));
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::Onboard { .. }
                        | RequestBody::StoreOnboard { .. }
                        | RequestBody::RestoreOnboard { .. }
                        | RequestBody::ChooseOnboard { .. }
                ) =>
            {
                let reply = keyboard_of(&mut keyboards, "ministreak").onboard(&request);
                post(Update::Studio(request, Box::new(reply)));
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::Library | RequestBody::Macro { .. } | RequestBody::EditLibrary { .. }
                ) =>
            {
                let reply = library.answer(&request);
                post(Update::Studio(request, Box::new(reply)));
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::Sounds
                        | RequestBody::AddSound { .. }
                        | RequestBody::EditSound { .. }
                        | RequestBody::PlaySound { .. }
                        | RequestBody::StopSounds
                ) =>
            {
                let before = (state.sounds_revision, state.sounds_playing.clone());
                let reply = sounds.answer(&request, &mut state);
                post(Update::Studio(request, Box::new(reply)));
                if before != (state.sounds_revision, state.sounds_playing.clone()) {
                    post(Update::State(state.clone()));
                }
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::Logitech { .. } | RequestBody::EditLogitech { .. }
                ) =>
            {
                let reply = logitech.answer(&request);
                post(Update::Studio(request, Box::new(reply)));
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::Cooling
                        | RequestBody::SetCooling { .. }
                        | RequestBody::MarkCooling
                        | RequestBody::UndoCoolingChanges
                ) =>
            {
                let reply = fans.answer(&request);
                post(Update::Studio(request, Box::new(reply)));
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::Lamps
                        | RequestBody::SetLamps { .. }
                        | RequestBody::FollowLamps { .. }
                        | RequestBody::SearchLamps { .. }
                        | RequestBody::LinkLamps { .. }
                        | RequestBody::StopLinkingLamps
                        | RequestBody::UnlinkLamps { .. }
                        | RequestBody::PlayLampScene { .. }
                ) =>
            {
                let reply = room.answer(&request);
                let shares = matches!(*request, RequestBody::FollowLamps { on: true, .. });
                if shares && !state.lights.sync.on {
                    let mut sync = state.lights.sync.clone();
                    sync.on = true;
                    state.lights = LightsState {
                        own: state.lights.own.clone(),
                        ..lights(&sync, &state.logitech)
                    };
                }
                post(Update::Studio(request, Box::new(reply)));
                if state.lamps != room.state() {
                    state.lamps = room.state();
                    post(Update::State(state.clone()));
                }
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::SetLightSync { .. } | RequestBody::SetOwnLights { .. }
                ) =>
            {
                let own = match &*request {
                    RequestBody::SetOwnLights { lights } => lights.clone(),
                    _ => state.lights.own.clone(),
                };
                let mut sync = match &*request {
                    RequestBody::SetLightSync { sync } => sync.clone(),
                    _ => state.lights.sync.clone(),
                };
                let changed = |part: &String| own.get(part) != state.lights.own.get(part);
                let parts = own.keys().chain(state.lights.own.keys());
                sync.left_out.extend(parts.filter(|part| changed(part)).cloned());
                state.lights = LightsState {
                    own,
                    ..lights(&sync, &state.logitech)
                };
                post(Update::Studio(
                    request,
                    Box::new(ReplyBody::Done { warnings: Vec::new() }),
                ));
                post(Update::State(state.clone()));
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::Deck { .. }
                        | RequestBody::EditDeck { .. }
                        | RequestBody::MarkDecks
                        | RequestBody::UndoDeckChanges { .. }
                ) =>
            {
                let reply = decks.answer(&request);
                post(Update::Studio(request, Box::new(reply)));
            }
            Command::Studio(request) if matches!(*request, RequestBody::BatteryHistory { .. }) => {
                if let RequestBody::BatteryHistory { name } = &*request {
                    let reply = ReplyBody::BatteryHistory(battery::history(name));
                    post(Update::Studio(request, Box::new(reply)));
                }
            }
            Command::Studio(request)
                if matches!(
                    *request,
                    RequestBody::HeadsetSettings | RequestBody::EditHeadsetSettings { .. }
                ) =>
            {
                if let RequestBody::EditHeadsetSettings { edit } = *request {
                    match edit {
                        HeadsetEdit::Sidetone { on } => headset.sidetone = Some(on),
                        HeadsetEdit::AutoOff { minutes } => headset.auto_off = Some(minutes),
                        HeadsetEdit::VoicePrompts { on } => headset.voice_prompts = Some(on),
                        HeadsetEdit::MicrophoneMuted { muted } => headset.microphone_muted = Some(muted),
                        HeadsetEdit::Unknown => {}
                    }
                }
                let reply = ReplyBody::HeadsetSettings(headset.clone());
                post(Update::Studio(request, Box::new(reply)));
            }
            Command::Studio(request) => {
                use rigsapp_core::gamepad::{State as PadState, Status as PadStatus};
                if let RequestBody::SetGamepads { settings, .. } = &*request {
                    pads = (**settings).clone();
                }
                let status = if pads.enabled && pads.family == rigsapp_core::gamepad::Family::Generic {
                    use rigsapp_core::gamepad::generic::{Device, Reading};
                    let key = "d".repeat(32);
                    let selected = pads.generic.device == key;
                    let output = selected && pads.generic.output;
                    PadStatus {
                        state: if output { PadState::Active } else { PadState::Learning },
                        count: u16::from(output),
                        generic: Some(Box::new(Reading {
                            devices: vec![Device {
                                key: key.clone(),
                                name: "USB Gamepad".into(),
                                buttons: 14,
                                axes: 6,
                                hats: 1,
                            }],
                            selected: if selected { key } else { String::new() },
                            pressed: vec![3],
                            axes: vec![50, 38, 51, 50, 0, 10],
                            hats: vec![2],
                        })),
                        ..Default::default()
                    }
                } else if pads.enabled {
                    use rigsapp_core::gamepad::{Family, Meter};
                    let mut sample = PadStatus {
                        state: PadState::Active,
                        count: 1,
                        ..PadStatus::default()
                    };
                    sample.push_meter(Meter {
                        family: if pads.family == Family::All {
                            Family::Steam
                        } else {
                            pads.family
                        },
                        battery: (pads.family != Family::Classic).then_some(79),
                        levels: [12, -42, 0, 0, 40, 82],
                        buttons: 1,
                    });
                    if pads.family == Family::All {
                        sample.push_meter(Meter {
                            family: Family::Sony,
                            battery: Some(56),
                            levels: [0, 0, -55, 18, 0, 45],
                            buttons: 2,
                        });
                        sample.push_meter(Meter {
                            family: Family::Windows,
                            battery: None,
                            levels: [17, 22, 0, 0, 100, 0],
                            buttons: 4,
                        });
                        sample.count = 3;
                    }
                    sample
                } else {
                    PadStatus::default()
                };
                let reply = match &*request {
                    RequestBody::GamepadStatus => ReplyBody::GamepadStatus { status },
                    RequestBody::Gamepads | RequestBody::SetGamepads { .. } => ReplyBody::Gamepads {
                        settings: Box::new(pads.clone()),
                        status,
                    },
                    _ => ReplyBody::Error { message: "Demo".into() },
                };
                post(Update::Studio(request, Box::new(reply)));
            }
            // The demo asks nobody for this.
            Command::RestoreSettings(_) => {}
            Command::Connect | Command::Restart => {
                post(Update::Connected);
                post(Update::State(state.clone()));
                post(Update::Profiles {
                    names: profiles.clone(),
                    active: state.profile.clone(),
                });
                post(Update::Devices(details()));
            }
            Command::SetMicrophoneUsed(used) => {
                // No microphone, no headset either.
                recording_ends = None;
                state.microphone = if used {
                    microphone(YETI, &presets.chosen)
                } else {
                    unused()
                };
                post(Update::State(state.clone()));
            }
            Command::SetMicrophoneOn(on) => {
                if state.microphone.status == Status::Unused {
                    post(Update::MicrophoneFailed(NOT_USED.into()));
                    continue;
                }
                state.microphone.on = on;
                state.microphone.status = if on {
                    running(state.microphone.chosen.as_deref().unwrap_or(YETI))
                } else {
                    Status::Off
                };
                post(Update::State(state.clone()));
            }
            Command::SetBypass(on) => {
                state.microphone.bypass = on;
                post(Update::State(state.clone()));
            }
            Command::StartMicrophone(id) => {
                if state.microphone.status == Status::Unused {
                    let name = if id == "{streamline}" { STREAMLINE } else { YETI };
                    state.microphone = microphone(name, &presets.chosen);
                    post(Update::State(state.clone()));
                }
            }
            Command::ChooseMicrophone(id) => {
                let name = if id == "{streamline}" { STREAMLINE } else { YETI };
                let on = state.microphone.on;
                let headset = state.microphone.headset.take();
                state.microphone = microphone(name, &presets.chosen);
                state.microphone.headset = headset;
                state.microphone.preset_revision = presets.revision;
                state.microphone.can_undo = presets.can_undo();
                if !on {
                    state.microphone.on = false;
                    state.microphone.status = Status::Off;
                }
                post(Update::State(state.clone()));
            }
            Command::ChoosePreset(name) => {
                presets.chosen = name;
                state.microphone.preset = Some(presets.chosen.clone());
                presets.show(&mut state);
                post(Update::State(state.clone()));
            }
            Command::ReadPreset
            | Command::EditPreset(_)
            | Command::SavePresetAs(_)
            | Command::DeletePreset(_)
            | Command::MarkPreset
            | Command::UndoPresetChanges
                if state.microphone.status == Status::Unused =>
            {
                post(Update::PresetFailed(NOT_USED.into()));
            }
            Command::ReadPreset => post(Update::Preset(presets.current())),
            Command::EditPreset(edit) => {
                let mut details = presets.current();
                let before = details.clone();
                match preset::edit(&mut details, &edit) {
                    Err(error) => post(Update::PresetFailed(error)),
                    Ok(changed) => {
                        if changed {
                            if presets.mark_of().is_none() {
                                presets.marks.push(before);
                            }
                            preset::mark(&mut details);
                            presets.keep(&details);
                            presets.show(&mut state);
                        }
                        details.revision = presets.revision;
                        post(Update::Preset(details));
                        if changed {
                            post(Update::State(state.clone()));
                        }
                    }
                }
            }
            Command::MarkPreset => {
                presets.marks.clear();
                state.microphone.can_undo = false;
                post(Update::State(state.clone()));
            }
            Command::UndoPresetChanges => {
                if let Some(marked) = presets.mark_of().cloned() {
                    let mut details = marked;
                    preset::mark(&mut details);
                    presets.keep(&details);
                    presets.show(&mut state);
                    post(Update::State(state.clone()));
                }
            }
            Command::SavePresetAs(name) => {
                let taken = preset::list(&presets.own)
                    .iter()
                    .any(|known| known.name.eq_ignore_ascii_case(&name));
                if name.is_empty() || taken {
                    post(Update::PresetFailed(format!("a preset named {name} already exists")));
                    continue;
                }
                let details = PresetDetails {
                    name: name.clone(),
                    builtin: false,
                    replaces_builtin: false,
                    ..presets.current()
                };
                presets.own.push(details);
                presets.chosen = name;
                state.microphone.preset = Some(presets.chosen.clone());
                presets.show(&mut state);
                post(Update::State(state.clone()));
            }
            Command::DeletePreset(name) => {
                presets.own.retain(|mine| !mine.name.eq_ignore_ascii_case(&name));
                presets.marks.retain(|marked| !marked.name.eq_ignore_ascii_case(&name));
                if !preset::is_builtin(&name) && presets.chosen.eq_ignore_ascii_case(&name) {
                    presets.chosen = "voice-clean".to_owned();
                    state.microphone.preset = Some(presets.chosen.clone());
                }
                presets.show(&mut state);
                post(Update::State(state.clone()));
            }
            Command::Listen(to) => change_headset(&mut state, post, |headset| {
                match to {
                    Listening::Take if headset.recording => return Err("a take is being recorded".into()),
                    Listening::Take if headset.take_ms.is_none() => return Err("no take recorded".into()),
                    Listening::Unknown => return Err("unknown listening: this service does not know it".into()),
                    _ => {}
                }
                if to == Listening::Live && headset.recording {
                    headset.recording = false;
                    recording_ends = None;
                }
                headset.listening = to;
                if to != Listening::Off {
                    headset.output.get_or_insert_with(|| HEADSET.into());
                }
                Ok(())
            }),
            Command::RecordTake(on) => change_headset(&mut state, post, |headset| {
                if on && !headset.recording {
                    // A new take: the old one goes first, the headset stops.
                    headset.take_ms = None;
                    headset.listening = Listening::Off;
                    headset.recording = true;
                    recording_ends = Some(Instant::now() + DEMO_TAKE);
                } else if !on && headset.recording {
                    recording_ends = None;
                    take_recorded(headset);
                }
                Ok(())
            }),
            Command::ForgetTake => {
                recording_ends = None;
                if let Some(headset) = state.microphone.headset.as_deref_mut() {
                    headset.take_ms = None;
                    headset.recording = false;
                    if headset.listening == Listening::Take {
                        headset.listening = Listening::Off;
                    }
                    headset.playing = playing(headset);
                    post(Update::State(state.clone()));
                }
            }
            Command::SetMicrophoneMuted(on) => {
                state.microphone.muted = on;
                post(Update::State(state.clone()));
            }
            Command::SetDisguise(disguise) => {
                if disguise.is_some() {
                    state.microphone.bypass = false;
                }
                state.microphone.disguise = disguise;
                post(Update::State(state.clone()));
            }
            Command::SetOwnVoice { on, volume } => change_headset(&mut state, post, |headset| {
                headset.output.get_or_insert_with(|| HEADSET.into());
                headset.own_voice.on = on;
                headset.own_voice.volume = volume;
                headset.own_voice.playing = on;
                Ok(())
            }),
            Command::SetHeadsetBypass(on) => change_headset(&mut state, post, |headset| {
                headset.bypass = on;
                Ok(())
            }),
            Command::ReadOutputs => {
                let chosen = state
                    .microphone
                    .headset
                    .as_ref()
                    .and_then(|headset| headset.output.clone())
                    .unwrap_or_else(|| HEADSET.into());
                post(Update::Outputs(outputs(&chosen)));
            }
            Command::ChooseHeadsetOutput(id) => {
                let Some(output) = outputs("").into_iter().find(|output| output.id == id) else {
                    post(Update::HeadsetFailed(format!(
                        "no output for the headset has the ID {id}"
                    )));
                    continue;
                };
                change_headset(&mut state, post, |headset| {
                    headset.output = Some(output.name);
                    Ok(())
                });
            }
            Command::ReadMicrophones => post(Update::Microphones(microphones(&state))),
            Command::ReadPresets => post(Update::Presets {
                presets: preset::list(&presets.own),
                chosen: state.microphone.chosen.as_ref().map(|_| presets.chosen.clone()),
            }),
            Command::WatchLevels(on) => levels_watched = on,
            Command::ApplyProfile(name) => {
                // A device takes a moment.
                thread::sleep(Duration::from_millis(600));
                state.profile = Some(name.clone());
                post(Update::ProfileApplied {
                    profile: name,
                    parts: vec![
                        PartResult {
                            part: "G502 HERO".into(),
                            outcome: PartOutcome::Applied {
                                lines: vec!["onboard profile 2".into()],
                            },
                        },
                        PartResult {
                            part: "K70 LUX RGB".into(),
                            outcome: PartOutcome::Applied {
                                lines: vec!["colours shown".into()],
                            },
                        },
                    ],
                });
                post(Update::State(state.clone()));
            }
            Command::ReadDevices => post(Update::Devices(details())),
            Command::ReadProfiles => post(Update::Profiles {
                names: profiles.clone(),
                active: state.profile.clone(),
            }),
            Command::ReadMouse { device, profile } => {
                post(mouse_update(false, mouse_of(&mut mice, &device).details(profile)))
            }
            Command::EditMouse {
                device,
                profile,
                ram,
                edit,
            } => {
                post(mouse_update(
                    true,
                    mouse_of(&mut mice, &device).edit(profile, ram, &edit),
                ));
            }
            Command::MarkMouse(device) => mouse_of(&mut mice, &device).mark(),
            Command::UndoMouseChanges { device, profile } => {
                post(mouse_update(true, mouse_of(&mut mice, &device).undo(profile)))
            }
            Command::ReadKeyboard(device) => post(Update::Keyboard(keyboard_of(&mut keyboards, &device).details())),
            Command::EditKeyboard { device, ram, edit } => {
                post(match keyboard_of(&mut keyboards, &device).edit(ram, &edit) {
                    Ok(details) => Update::Keyboard(details),
                    Err(error) => Update::KeyboardFailed { change: true, error },
                })
            }
            Command::MarkKeyboard(device) => keyboard_of(&mut keyboards, &device).mark(),
            Command::UndoKeyboardChanges(device) => post(Update::Keyboard(keyboard_of(&mut keyboards, &device).undo())),
        }
    }
}

fn mouse_update(change: bool, result: Result<rigsapp_ipc::MouseDetails, String>) -> Update {
    match result {
        Ok(details) => Update::Mouse(details),
        Err(error) => Update::MouseFailed { change, error },
    }
}

/// Changes the headset, then says what it now plays; refused without a microphone, or by
/// `change`.
fn change_headset(state: &mut State, post: &Post, change: impl FnOnce(&mut Headset) -> Result<(), String>) {
    let Some(headset) = state.microphone.headset.as_deref_mut() else {
        post(Update::HeadsetFailed(NOT_USED.into()));
        return;
    };
    match change(headset) {
        Ok(()) => {
            headset.playing = playing(headset);
            post(Update::State(state.clone()));
        }
        Err(error) => post(Update::HeadsetFailed(error)),
    }
}

/// Whether the headset plays: live, or the take once recorded.
fn playing(headset: &Headset) -> bool {
    match headset.listening {
        Listening::Live => true,
        Listening::Take => !headset.recording && headset.take_ms.is_some(),
        Listening::Off | Listening::Unknown => false,
    }
}

/// The take is recorded: ready to play, the headset silent until asked.
fn take_recorded(headset: &mut Headset) {
    headset.recording = false;
    headset.take_ms = Some(u32::try_from(DEMO_TAKE.as_millis()).unwrap_or(u32::MAX));
    headset.problem = None;
    headset.playing = playing(headset);
}

/// The outputs the headset can play to, `chosen` checked.
fn outputs(chosen: &str) -> Vec<Output> {
    [("{headset}", HEADSET), ("{speakers}", SPEAKERS)]
        .into_iter()
        .map(|(id, name)| Output {
            id: id.into(),
            name: name.into(),
            chosen: name == chosen,
        })
        .collect()
}

fn running(input: &str) -> Status {
    Status::Running {
        input: input.into(),
        output: "CABLE Input (VB-Audio Virtual Cable)".into(),
    }
}

fn microphone(name: &str, preset: &str) -> MicrophoneState {
    MicrophoneState {
        on: true,
        bypass: false,
        chosen: Some(name.into()),
        preset: Some(preset.into()),
        preset_revision: 0,
        status: running(name),
        can_undo: false,
        muted: false,
        disguise: None,
        headset: Some(Box::default()),
    }
}

fn unused() -> MicrophoneState {
    MicrophoneState {
        on: false,
        bypass: false,
        chosen: None,
        preset: None,
        preset_revision: 0,
        status: Status::Unused,
        can_undo: false,
        muted: false,
        disguise: None,
        headset: None,
    }
}

fn microphones(state: &State) -> Vec<Microphone> {
    [("{yeti}", YETI), ("{streamline}", STREAMLINE)]
        .into_iter()
        .map(|(id, name)| Microphone {
            id: id.into(),
            name: name.into(),
            chosen: state.microphone.chosen.as_deref() == Some(name),
            plugged: true,
        })
        .collect()
}

/// Words that come and go: a syllable every 200 ms, louder every 7 s, then a pause, with
/// a peak into the red now and then. Unprocessed, the microphone is quieter and noisier.
fn levels(elapsed: Duration, bypass: bool) -> Levels {
    let seconds = elapsed.as_secs_f32();
    let phrase = (seconds / 7.0).fract();
    if phrase > 0.8 {
        return Levels {
            input_dbfs: -62.0,
            output_dbfs: if bypass { -62.0 } else { -200.0 },
        };
    }
    let syllable = ((seconds * 5.0).fract() * TAU).sin().abs();
    let swell = (phrase * TAU).sin() * 9.0;
    let output = -24.0 + 16.0 * syllable + swell;
    let input = output - 7.0;
    Levels {
        input_dbfs: input,
        output_dbfs: if bypass { input } else { output.min(-0.5) },
    }
}

fn initial_state() -> State {
    let battery = |name: &str, kind: &str, connected, percent, charging| Battery {
        name: name.into(),
        kind: Some(kind.into()),
        via: "USB Receiver, slot 1".into(),
        twin: false,
        connected,
        percent: Some(percent),
        estimated: false,
        coarse: None,
        charging,
    };
    State {
        microphone: microphone(YETI, "voice-clean"),
        autostart: false,
        taskbar_battery: false,
        profile: Some("Gaming".into()),
        game_profile: None,
        batteries: vec![
            battery("G502 X LIGHTSPEED", "mouse", true, 87, Charge::Discharging),
            battery(
                DEMO_HEADSET,
                "headset",
                true,
                64,
                // Charging, for the page that says so; not on the usual PC of the pictures.
                if whole() { Charge::Charging } else { Charge::Discharging },
            ),
            battery("G305", "mouse", true, 12, Charge::Discharging),
            battery("Basilisk V3 Pro", "mouse", true, 12, Charge::Discharging),
            battery("MX Master 4", "mouse", true, 70, Charge::Discharging),
            battery("G733 Gaming Headset", "headset", true, 48, Charge::Discharging),
        ],
        devices: vec![
            g502x(),
            apex(),
            g502(),
            k70(),
            ministreak(),
            apex_mini(),
            x3pro(),
            superstrike(),
        ],
        inventory: {
            use rigsapp_core::inventory::{Access, Entry, Feature, Support};
            [
                (
                    "Steam Controller · Puck",
                    "gamepad",
                    Support::Controller,
                    Feature::Touchpads,
                    Access::Temporary,
                ),
                (
                    "Corsair H100i Platinum",
                    "cooler",
                    Support::Detected,
                    Feature::Temperature,
                    Access::Read,
                ),
                (
                    "G502 HERO",
                    "mouse",
                    Support::Configurable,
                    Feature::LampArray,
                    Access::Detected,
                ),
                (
                    "K70 LUX RGB",
                    "keyboard",
                    Support::Configurable,
                    Feature::Lighting,
                    Access::Temporary,
                ),
                ("Yeti", "input", Support::Audio, Feature::AudioInput, Access::Read),
                (
                    DEMO_HEADSET,
                    "headset",
                    Support::Battery,
                    Feature::HeadsetSettings,
                    Access::Stored,
                ),
                (
                    DEMO_HEADSET,
                    "output",
                    Support::Audio,
                    Feature::AudioOutput,
                    Access::Read,
                ),
                (
                    "CABLE Input (VB-Audio Virtual Cable)",
                    "output",
                    Support::Audio,
                    Feature::AudioOutput,
                    Access::Read,
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (name, kind, support, feature, access))| Entry {
                instance: format!("demo-{i}"),
                name: name.into(),
                kind: kind.into(),
                model: None,
                usb_id: (support != Support::Audio).then(|| "USB".to_owned()),
                collections: 1,
                support,
                verified: false,
                capabilities: vec![(feature, access)],
            })
            .collect()
        },
        mouse_revision: 0,
        keyboard_revision: 0,
        headset_revision: 0,
        setup_revision: 0,
        logitech: Vec::new(),
        logitech_revision: 0,
        cooling: true,
        decks: Vec::new(),
        deck_revision: 0,
        sounds_revision: 0,
        sounds_playing: Vec::new(),
        lamps: lamps::Lamps::default().state(),
        lights: lights(&Sync::default(), &[]),
        equalizer: EqualizerState::default(),
        // As in the pictures of the new design.
        mix_rules: MixRules {
            talk_first: true,
            even: false,
        },
        habits: Habits {
            lamps_off: true,
            ..Habits::default()
        },
    }
}

/// The equalizer in one of the outputs `headset_sound.rs` invents, through another.
fn equalizer(headphones: &str, through: &str) -> EqualizerState {
    let output = |id: &str, name: &str| {
        Some(SoundOutput {
            id: id.to_owned(),
            name: name.to_owned(),
        })
    };
    EqualizerState {
        headphones: output(headphones, "Speakers (HyperX Cloud Alpha Wireless)"),
        through: output(through, SPEAKERS),
        ..EqualizerState::default()
    }
}

/// A name the made-up user gave, in the language of the window; the tests know the French ones.
pub fn word(french: &'static str, english: &'static str) -> &'static str {
    if whole() {
        french
    } else {
        rigsapp_core::language::pick(english, french)
    }
}

/// Also what few PCs have: not on the pictures of the new design.
pub fn whole() -> bool {
    cfg!(test) && std::env::var("RIGSAPP_PAGE").as_deref() != Ok("new")
}

/// The made-up devices with lights, as the service would say that they follow.
fn lights(sync: &Sync, others: &[LogitechDevice]) -> LightsState {
    let scene = sync.look.scene.is_some();
    let rainbow = sync.look.pattern == Pattern::Wave;
    // As the real ones: no rainbow on some, only a steady colour on a controller's bar.
    let turning = if scene {
        Follows::Nearly(Pattern::Breathing)
    } else if rainbow {
        Follows::Nearly(Pattern::Cycle)
    } else {
        Follows::Exactly
    };
    let steady = if scene || sync.look.pattern.moves() {
        Follows::Nearly(Pattern::Fixed)
    } else {
        Follows::Exactly
    };
    let part = |id: &str, name: &str, kind: &str, shows: &[Pattern], needs| LitPart {
        id: id.to_owned(),
        name: name.to_owned(),
        kind: kind.to_owned(),
        shows: shows.to_vec(),
        needs,
        problem: None,
        keeps_last: false,
    };
    let all = Pattern::ALL;
    let parts = vec![
        part(
            "demo-board",
            "MSI Z370 GAMING PRO CARBON",
            "motherboard",
            &all[..3],
            None,
        ),
        part("demo-kraken", "NZXT Kraken X63", "cooler", &all, None),
    ];
    let everything = cfg!(test) && std::env::var("RIGSAPP_LIT").is_ok_and(|lit| lit == "all");
    let mut devices = Vec::new();
    let mut add = |id: &str, name: &str, kind: &str, follows, plays| {
        let kept = everything && kind == "cooler" && follows != Follows::NeedsFans;
        devices.push(Follower {
            id: id.to_owned(),
            name: name.to_owned(),
            kind: Some(kind.to_owned()),
            follows,
            plays,
            keeps_last: kept,
        });
    };
    add(
        "apex",
        "SteelSeries Apex Pro TKL Gen 3",
        "keyboard",
        Follows::Exactly,
        Plays::Drawn,
    );
    add(
        "demo-board",
        "MSI Z370 GAMING PRO CARBON",
        "motherboard",
        Follows::Exactly,
        Plays::Ground,
    );
    for (name, follows, plays) in [
        ("G733", turning, Plays::Breathes),
        ("SCIMITAR", Follows::Exactly, Plays::Ground),
        ("Basilisk", turning, Plays::Breathes),
        ("QuadCast", Follows::Exactly, Plays::Ground),
        ("DualSense", steady, Plays::Colour),
    ] {
        if let Some(device) = (others.iter()).find(|device| everything && device.name.contains(name)) {
            add(
                &device.key,
                &device.name,
                device.kind.as_deref().unwrap_or_default(),
                follows,
                plays,
            );
        }
    }
    add(
        "demo-kraken",
        "NZXT Kraken X63",
        "cooler",
        Follows::Exactly,
        Plays::Ground,
    );
    if everything {
        add(
            "demo-hub",
            "Corsair iCUE LINK",
            "cooler",
            Follows::NeedsFans,
            Plays::Ground,
        );
        add(
            "demo-kept",
            "Glorious Model O Wireless",
            "mouse",
            Follows::Not,
            Plays::Colour,
        );
    }
    LightsState {
        sync: sync.clone(),
        devices,
        parts,
        ..LightsState::default()
    }
}

/// The mouse a command is about.
fn mouse_of<'a>(mice: &'a mut [(&str, mouse::DemoMouse)], device: &str) -> &'a mut mouse::DemoMouse {
    let index = mice.iter().position(|(id, _)| *id == device).unwrap_or(0);
    &mut mice[index].1
}

/// The keyboard a command is about.
fn keyboard_of<'a>(
    keyboards: &'a mut [(&str, keyboard::DemoKeyboard)],
    device: &str,
) -> &'a mut keyboard::DemoKeyboard {
    let index = keyboards.iter().position(|(id, _)| *id == device).unwrap_or(0);
    &mut keyboards[index].1
}

fn demo_headset() -> HeadsetSettings {
    HeadsetSettings {
        name: DEMO_HEADSET.into(),
        on: true,
        sidetone: Some(true),
        sidetone_volume: Some(5),
        auto_off: Some(20),
        voice_prompts: Some(true),
        microphone_muted: Some(false),
        microphone_plugged: Some(false),
    }
}

fn g502x() -> Device {
    Device {
        id: "g502x".into(),
        name: "G502 X LIGHTSPEED".into(),
        kind: "mouse".into(),
    }
}

fn g502() -> Device {
    Device {
        id: "g502".into(),
        name: "G502 HERO".into(),
        kind: "mouse".into(),
    }
}

fn x3pro() -> Device {
    Device {
        id: "x3pro".into(),
        name: "Attack Shark X3 Pro".into(),
        kind: "mouse".into(),
    }
}

fn superstrike() -> Device {
    Device {
        id: "superstrike2".into(),
        name: "Logitech PRO X2 SUPERSTRIKE".into(),
        kind: "mouse".into(),
    }
}

fn k70() -> Device {
    Device {
        id: "k70".into(),
        name: "K70 LUX RGB".into(),
        kind: "keyboard".into(),
    }
}

fn apex() -> Device {
    Device {
        id: "apex".into(),
        name: "Apex Pro TKL Gen 3".into(),
        kind: "keyboard".into(),
    }
}

fn ministreak() -> Device {
    Device {
        id: "ministreak".into(),
        name: "Fnatic miniSTREAK".into(),
        kind: "keyboard".into(),
    }
}

/// Another Apex: no screen, nor depths that Rigsapp can set.
fn apex_mini() -> Device {
    Device {
        id: "apexpromini".into(),
        name: "Apex Pro Mini".into(),
        kind: "keyboard".into(),
    }
}

fn details() -> Vec<DeviceDetails> {
    vec![
        DeviceDetails {
            device: g502x(),
            onboard_profile: Some(2),
            dpi: Some(1600),
            firmware: Some("30.00".into()),
            error: None,
        },
        DeviceDetails {
            device: g502(),
            onboard_profile: Some(2),
            dpi: Some(1600),
            firmware: Some("27.03".into()),
            error: None,
        },
        DeviceDetails {
            device: k70(),
            onboard_profile: None,
            dpi: None,
            firmware: Some("3.08".into()),
            error: None,
        },
        DeviceDetails {
            device: apex(),
            onboard_profile: None,
            dpi: None,
            firmware: Some("1.19.7".into()),
            error: None,
        },
        DeviceDetails {
            device: ministreak(),
            onboard_profile: None,
            dpi: None,
            firmware: Some("1.0.5".into()),
            error: None,
        },
        DeviceDetails {
            device: apex_mini(),
            onboard_profile: None,
            dpi: None,
            firmware: Some("1.0.0".into()),
            error: None,
        },
    ]
}
