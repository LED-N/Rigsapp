//! What the service does, apart from Windows' tray: the voice and its settings, turned into
//! what the tray shows (icon, tooltip, menu, notifications). No Win32 here: `tray.rs` calls it
//! from its window procedure and shows the result.
//!
//! The voice runs on its own threads (`rigsapp_audio::voice`); its events come back through a
//! channel, and `wake` asks the tray's thread to read them ([`App::handle_events`]). The menu
//! and the local channel (`ipc.rs`) change it through the same methods.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use rigsapp_audio::board::BoardCommand;
use rigsapp_audio::calibration;
use rigsapp_audio::dsp::DisguiseSettings;
use rigsapp_audio::preset::{
    DEFAULT_PRESET, Origin, Preset, create_preset, delete_preset, find_preset, is_builtin_name, list_presets,
    user_preset_dir,
};
use rigsapp_audio::settings::{
    DEFAULT_OWN_VOICE_VOLUME, MAX_OWN_VOICE_VOLUME, MIN_OWN_VOICE_VOLUME, OwnVoiceChoice, Settings,
};
use rigsapp_audio::voice::{Glitch, PresetChoice, Voice, VoiceConfig, VoiceEvent, Waiting, Watched};
use rigsapp_audio::{
    DeviceInfo, Direction, OutputMode, SAMPLE_RATE, default_device, find_again, list_devices, virtual_cable_input,
};
use rigsapp_ipc::protocol::{self, Listening, MicrophoneState, PresetDetails, PresetEdit, PresetInfo, Status};

use crate::headset::{self, Headset};
use crate::icon::Look;
use crate::log;
use crate::mute::Mute;
use crate::own_voice::{self, OwnVoice};
use crate::presets::Editor;
use crate::words::{self, pick};

/// Wakes the tray's thread: the voice has something to say.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A notification for the user (a Windows toast).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub text: String,
    /// The device it is about, shown in place of the warning sign.
    pub device: Option<NoticeDevice>,
}

/// A device as a notification shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeDevice {
    pub name: String,
    /// Its kind, as a character of `taskbar::glyph`.
    pub kind: char,
}

impl Notice {
    pub fn new(title: &str, text: impl Into<String>) -> Self {
        Self {
            title: title.to_owned(),
            text: text.into(),
            device: None,
        }
    }

    pub fn about(self, device: NoticeDevice) -> Self {
        Self {
            device: Some(device),
            ..self
        }
    }

    /// Something was not done: `error` says why.
    pub fn failed(title: &str, error: &str) -> Self {
        Self::new(title, words::reason(error))
    }
}

/// What the tray shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub look: Look,
    pub tooltip: String,
}

/// Why a microphone command is refused while Rigsapp handles no microphone.
const NOT_USED: &str = "Rigsapp handles no microphone: turn it on in Rigsapp's window first";

/// The tray menu's changing part.
#[derive(Debug, Clone)]
pub struct Menu {
    /// Rigsapp handles a microphone: otherwise the menu has no microphone lines.
    pub used: bool,
    pub on: bool,
    pub bypass: bool,
    pub muted: bool,
    /// The voice put on (voice changer).
    pub disguise: Option<String>,
    pub microphones: Vec<MicrophoneItem>,
    /// The microphones cannot be listed: why.
    pub list_error: Option<String>,
    /// The presets to choose from (none while no microphone is used), and the microphone's.
    pub presets: Vec<String>,
    pub chosen_preset: Option<String>,
    /// The presets cannot be listed: why.
    pub presets_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneItem {
    pub device: DeviceInfo,
    /// The service's microphone.
    pub chosen: bool,
    /// The chosen microphone is listed even when unplugged (then it cannot be chosen).
    pub plugged: bool,
}

impl MicrophoneItem {
    pub fn to_protocol(&self) -> protocol::Microphone {
        protocol::Microphone {
            id: self.device.id.clone(),
            name: self.device.name.clone(),
            chosen: self.chosen,
            plugged: self.plugged,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    /// Rigsapp handles no microphone (`[voice]` absent): none is opened, nothing is checked.
    Unused,
    Off,
    /// The streams are opening.
    Starting,
    Running {
        input: String,
        output: String,
    },
    /// Something keeps the voice from running.
    Problem(String),
}

pub struct App {
    wake: Wake,
    sender: Sender<VoiceEvent>,
    events: Receiver<VoiceEvent>,
    voice: Option<Voice>,
    /// The microphone chosen (`[voice]` in `settings.toml`); none while Rigsapp handles no
    /// microphone.
    microphone: Option<DeviceInfo>,
    on: bool,
    bypass: bool,
    state: State,
    /// When the voice was asked to start: how long opening the streams takes is logged.
    opening_since: Option<Instant>,
    /// The preset the voice goes through.
    preset: Option<String>,
    /// A client of the local channel wants the levels: the voice then sends them (once a
    /// second), otherwise they are dropped on its thread and this one is not woken.
    meters_wanted: Arc<AtomicBool>,
    /// The last levels, not handed out yet.
    meter: Option<protocol::Meter>,
    /// A client shows a level meter: the voice measures the levels and sends them 25 times a
    /// second; otherwise it does not even measure them.
    levels_wanted: Arc<AtomicBool>,
    /// The last quick levels, not handed out yet.
    levels: Option<protocol::Levels>,
    /// The microphone's preset, as edited from Rigsapp's window.
    editor: Editor,
    /// Why `CABLE Input` was last opened shared rather than exclusive, as notified: the same
    /// reason is not notified again at each reopening.
    shared_output: Option<String>,

    headset: Headset,
    /// The microphone muted in Windows, for every program.
    mute: Mute,
    /// The user hears themselves (on, volume): the choice, and what plays it.
    hear_myself: bool,
    own_volume: u8,
    own_voice: OwnVoice,
    /// The voice changer: the voice put on, wherever the microphone plays. Never remembered: the
    /// service always starts with the user's own.
    disguise: Option<DisguiseSettings>,
    /// The microphone's preset changed since the mark ([`App::mark_preset`]): known again at
    /// each change of it, rather than read at each state sent.
    can_undo: bool,
    /// The sounds of the soundboard the microphone no longer plays, not handed out yet.
    ended_sounds: Vec<u64>,
}

impl App {
    /// Reads the settings and starts the voice if it is on. Without `[voice]` (the first run),
    /// Rigsapp handles no microphone until the user turns it on ([`App::set_used`]).
    pub fn start(wake: Wake, meters_wanted: Arc<AtomicBool>, levels_wanted: Arc<AtomicBool>) -> (Self, Vec<Notice>) {
        if let Some(folder) = user_preset_dir() {
            for name in calibration::renew(&folder) {
                log::line(format_args!(
                    "Preset {name}: made by an older calibration, brought up to date."
                ));
            }
        }
        let (sender, events) = mpsc::channel();
        let mut app = Self {
            wake: Arc::clone(&wake),
            sender,
            events,
            voice: None,
            microphone: None,
            on: false,
            bypass: false,
            state: State::Unused,
            opening_since: None,
            preset: None,
            meters_wanted,
            meter: None,
            levels_wanted,
            levels: None,
            editor: Editor::new(user_preset_dir()),
            shared_output: None,
            headset: Headset::new(Arc::clone(&wake)),
            mute: Mute::new(Arc::clone(&wake)),
            hear_myself: false,
            own_volume: DEFAULT_OWN_VOICE_VOLUME,
            own_voice: OwnVoice::new(Arc::clone(&wake)),
            disguise: None,
            can_undo: false,
            ended_sounds: Vec::new(),
        };
        let mut notices = Vec::new();
        let settings = match load_settings() {
            Ok(settings) => settings,
            Err(error) => {
                // Not overwritten: a broken file is the user's to fix.
                log::line(format_args!("Settings not readable: {error}"));
                app.state = State::Problem(format!(
                    "{} ({error})",
                    pick("settings not readable", "réglages illisibles")
                ));
                notices.push(Notice::failed(
                    pick("RigsApp settings not readable", "Réglages de RigsApp illisibles"),
                    &error,
                ));
                return (app, notices);
            }
        };
        let Some(voice) = &settings.voice else {
            log::line("No microphone used: Rigsapp opens none until it is turned on in its window.");
            return (app, notices);
        };
        app.microphone = Some(voice.microphone());
        app.on = voice.on;
        if let Some(own) = &settings.own_voice {
            app.hear_myself = own.on;
            app.own_volume = own.volume.clamp(MIN_OWN_VOICE_VOLUME, MAX_OWN_VOICE_VOLUME);
            app.headset.remember_output(own.output());
        }
        app.follow_mute();
        app.follow_own_voice();
        if app.on {
            notices.extend(app.start_voice());
        } else {
            log::line("Microphone off (as left).");
            app.state = State::Off;
        }
        (app, notices)
    }

    /// Whether Rigsapp handles a microphone.
    pub fn is_used(&self) -> bool {
        self.microphone.is_some()
    }

    /// First use from the GUI. Resolve against a fresh snapshot after confirmation.
    /// The caller can never switch an already active input with a stale setup form.
    pub fn start_selected(&mut self, id: &str) -> Result<Vec<Notice>, String> {
        if self.is_used() {
            return Err("a microphone is already configured".into());
        }
        let devices = list_devices().map_err(|error| error.to_string())?;
        let mic = selected_input(&devices, id)?.clone();
        if virtual_cable_input(&devices).is_none() {
            return Err("VB-CABLE is unavailable".into());
        }
        self.enable(mic)
    }

    fn enable(&mut self, microphone: DeviceInfo) -> Result<Vec<Notice>, String> {
        log::line(format_args!("Microphone used: {}.", microphone.name));
        let mut notices = Vec::new();
        if let Err(error) = update_settings(|settings| {
            settings.forget_voice();
            settings.choose_voice_microphone(&microphone);
        }) {
            notices.push(settings_not_saved(&error));
        }
        self.microphone = Some(microphone);
        self.on = true;
        self.follow_mute();
        self.follow_own_voice();
        notices.extend(self.start_voice());
        Ok(notices)
    }

    /// Used: the Windows default microphone (never VB-CABLE's output), on. No longer used: the
    /// streams close and the microphone chosen is forgotten (`[voice]` goes from the settings;
    /// each microphone's preset stays).
    pub fn set_used(&mut self, used: bool) -> Result<Vec<Notice>, String> {
        if used == self.is_used() {
            return Ok(Vec::new());
        }
        let mut notices = Vec::new();
        if used {
            return self.enable(first_microphone()?);
        } else {
            self.shutdown();
            self.mute.forget();
            self.disguise = None;
            self.headset.set_disguise(None, None);
            log::line("Microphone no longer used: Rigsapp opens none until it is turned on again.");
            if let Err(error) = update_settings(Settings::forget_voice) {
                notices.push(settings_not_saved(&error));
            }
            self.microphone = None;
            self.on = false;
            self.bypass = false;
            self.preset = None;
            self.meter = None;
            self.levels = None;
            self.opening_since = None;
            self.state = State::Unused;
            self.can_undo = false;
        }
        Ok(notices)
    }

    /// Creates the voice, on: the streams open (or wait for the devices).
    fn start_voice(&mut self) -> Option<Notice> {
        let Some(microphone) = self.microphone.clone() else {
            self.state = State::Problem(pick("no microphone chosen", "aucun micro choisi").to_owned());
            return None;
        };
        let output = match list_devices() {
            Ok(devices) => virtual_cable_input(&devices).cloned(),
            Err(error) => {
                self.state = State::Problem(format!(
                    "{} ({error})",
                    pick(
                        "cannot list the audio devices",
                        "impossible de lister les appareils audio"
                    )
                ));
                return None;
            }
        };
        let Some(output) = output else {
            log::line("VB-CABLE is not installed: the microphone cannot start.");
            self.state = State::Problem(pick("VB-CABLE is not installed", "VB-CABLE n’est pas installé").to_owned());
            return Some(Notice::new(
                pick("VB-CABLE is not installed", "VB-CABLE n’est pas installé"),
                pick(
                    "RigsApp sends your voice to other programs through it: install it from the Microphone page.",
                    "RigsApp s’en sert pour envoyer ta voix aux autres programmes\u{A0}: installe-le depuis la page Micro.",
                ),
            ));
        };
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        let meters_wanted = Arc::clone(&self.meters_wanted);
        let config = VoiceConfig {
            microphone,
            output,
            preset: PresetChoice::ForMicrophone,
            disguise: self.disguise.clone(),
            watch_players: true,
            // Alone on CABLE Input: Discord sharing a whole screen with its sound records every
            // program's shared streams, and would send the voice a second time, late.
            exclusive_output: true,
            low_delay: false,
            on: true,
            levels_wanted: Some(Arc::clone(&self.levels_wanted)),
        };
        // Meters (every second) only while a client wants them: otherwise the tray sleeps. The
        // quick levels only come while one wants them.
        let started = Voice::start(config, move |event| {
            if matches!(event, VoiceEvent::Meter(_)) && !meters_wanted.load(Ordering::Relaxed) {
                return;
            }
            if sender.send(event).is_ok() {
                wake();
            }
        });
        match started {
            Ok((voice, setup)) => {
                log::line(format_args!(
                    "Preset: {} ({}).",
                    setup.preset_source.name, setup.preset_source.origin
                ));
                if self.bypass {
                    voice.set_bypass(true);
                }
                self.preset = Some(setup.preset_source.name.clone());
                self.voice = Some(voice);
                self.state = State::Starting;
                self.opening_since = Some(Instant::now());
                None
            }
            Err(error) => {
                log::line(format_args!("The microphone cannot start: {error}"));
                self.state = State::Problem(format!(
                    "{} ({error})",
                    pick("the microphone cannot start", "le micro ne démarre pas")
                ));
                Some(Notice::failed(
                    pick("The microphone cannot start", "Le micro ne démarre pas"),
                    &error.to_string(),
                ))
            }
        }
    }

    /// Reads what the voice reported since the last call. `true` with the notices when more
    /// than the quick levels came: the state may have changed.
    pub fn handle_events(&mut self) -> (Vec<Notice>, bool) {
        let mut notices = Vec::new();
        let mut more_than_levels = false;
        while let Ok(event) = self.events.try_recv() {
            more_than_levels |= !matches!(event, VoiceEvent::Levels(_));
            notices.extend(self.handle(event));
        }
        if self.headset.handle_events() {
            more_than_levels = true;
            // The live headset may have stopped by itself.
            self.follow_own_voice();
        }
        more_than_levels |= self.own_voice.handle_events();
        more_than_levels |= self.mute.handle_events();
        (notices, more_than_levels)
    }

    /// Logs how the output was opened; a notification the first time it has to be shared, for
    /// a reason (or with programs) not notified yet.
    fn output_opened(&mut self, output: &str, mode: &OutputMode, holders: &[String]) -> Option<Notice> {
        match mode {
            OutputMode::Shared => None,
            OutputMode::Exclusive { format } => {
                log::line(format_args!(
                    "{output} opened in exclusive mode ({format}): a whole-screen share does not send the voice again."
                ));
                self.shared_output = None;
                None
            }
            OutputMode::SharedInstead { reason, .. } => {
                let why = if holders.is_empty() {
                    reason.clone()
                } else {
                    format!("{reason}: {}", holders.join(", "))
                };
                log::line(format_args!(
                    "{output} opened shared ({why}): a whole-screen share with sound also sends the voice, late. Exclusive mode is tried again at the next opening."
                ));
                if self.shared_output.as_deref() == Some(why.as_str()) {
                    return None;
                }
                self.shared_output = Some(why);
                let text = if holders.is_empty() {
                    pick(
                        format!("{output} could not be had alone ({reason})."),
                        format!(
                            "RigsApp n’a pas pu garder {output} pour lui seul. {}",
                            words::reason(reason)
                        ),
                    )
                } else {
                    let holders = holders.join(", ");
                    pick(
                        format!("{output} is also open in {holders}: close it, or keep it off CABLE Input."),
                        format!(
                            "{output} est aussi ouvert dans {holders}\u{A0}: ferme-le, ou fais-le jouer ailleurs que dans CABLE Input."
                        ),
                    )
                };
                Some(Notice::new(
                    pick(
                        "Your voice may be heard twice",
                        "Ta voix risque d’être entendue en double",
                    ),
                    format!(
                        "{text} {}",
                        pick(
                            "Sharing a whole screen with sound in a call sends your voice a second time.",
                            "Partager tout l’écran avec le son pendant un appel envoie ta voix une seconde fois.",
                        )
                    ),
                ))
            }
        }
    }

    fn handle(&mut self, event: VoiceEvent) -> Option<Notice> {
        match event {
            VoiceEvent::Started {
                input_name,
                output_name,
                back_after,
                output_mode,
                output_holders,
                ..
            } => {
                let notice = self.output_opened(&output_name, &output_mode, &output_holders);
                let opened_in = self.opening_since.take().map(|since| since.elapsed());
                match (back_after, opened_in) {
                    (Some(after), _) => log::line(format_args!(
                        "Audio back after {:.1} s: {input_name} → {output_name}.",
                        after.as_secs_f64()
                    )),
                    (None, Some(opened_in)) => log::line(format_args!(
                        "Microphone on in {} ms: {input_name} → {output_name}.",
                        opened_in.as_millis()
                    )),
                    (None, None) => log::line(format_args!("Microphone on: {input_name} → {output_name}.")),
                }
                self.state = State::Running {
                    input: input_name,
                    output: output_name,
                };
                if back_after.is_some() {
                    // Unplugged meanwhile: Windows' notifications ended with the device.
                    self.follow_mute();
                }
                return notice;
            }
            VoiceEvent::Off => {
                log::line("Microphone off.");
                self.state = State::Off;
            }
            VoiceEvent::Meter(meter) => {
                self.meter = Some(protocol::Meter {
                    input_dbfs: protocol::Meter::level(meter.input_peak_dbfs),
                    output_dbfs: protocol::Meter::level(meter.output_peak_dbfs),
                    buffer_ms: meter.buffer_ms,
                    load: meter.load,
                });
            }
            VoiceEvent::Levels(levels) => {
                self.levels = Some(protocol::Levels {
                    input_dbfs: protocol::Meter::level(levels.input_peak_dbfs),
                    output_dbfs: protocol::Meter::level(levels.output_peak_dbfs),
                });
            }
            VoiceEvent::AutoGain {
                gain_db,
                was_db,
                input_peak_dbfs,
            } => {
                let was = was_db.map_or_else(String::new, |was| format!(" (was {was:+.1} dB)"));
                log::line(format_args!(
                    "Automatic level: gain {gain_db:+.1} dB{was}; microphone peak {input_peak_dbfs:.0} dBFS \
                     in the last second."
                ));
            }
            VoiceEvent::Glitch { kind, new, total } => log::line(format_args!(
                "Glitch: {} ({new}, {total} since the microphone started).",
                match kind {
                    Glitch::OutputShort => "the output ran short",
                    Glitch::OutputStalled => "audio dropped, the output had stopped taking it",
                    Glitch::MicrophoneGap => "Windows flagged a gap in the microphone's audio (before Rigsapp)",
                }
            )),
            VoiceEvent::BufferRaised {
                target_ms,
                later_ms,
                remembered,
            } => log::line(format_args!(
                "The output takes audio irregularly: buffer raised to {target_ms:.0} ms (the voice {later_ms:.0} ms later){}.",
                match remembered {
                    Ok(()) => ", remembered".to_owned(),
                    Err(error) => format!(", not remembered: {error}"),
                }
            )),
            VoiceEvent::Reopening(reason) => log::line(format_args!("The audio stopped ({reason}): reopening.")),
            VoiceEvent::Waiting(waiting) => {
                self.opening_since = None;
                let problem = waiting_text(&waiting);
                log::line(format_args!("Microphone waiting: {problem}."));
                self.state = State::Problem(problem);
                // Nothing on the user's side tells them that nobody hears them.
                if let Waiting::Silent(name) = waiting {
                    return Some(Notice::new(
                        pick("Your microphone sends no sound", "Ton micro n’envoie aucun son"),
                        pick(
                            format!("{name} hangs: unplug it, then plug it in again. RigsApp goes on by itself."),
                            format!(
                                "{name} est bloqué\u{A0}: débranche-le, puis rebranche-le. RigsApp reprend tout seul."
                            ),
                        ),
                    ));
                }
            }
            VoiceEvent::PresetReloaded { name, origin, effects } => {
                log::line(format_args!("Preset reloaded: {name} ({origin}), {effects} effects."));
                self.preset = Some(name);
                self.editor.changed();
                // Another preset chosen elsewhere (`rigsapp-cli audio use`), or its file saved.
                self.preset_changed();
            }
            VoiceEvent::PresetNotReloaded { error, .. } => {
                log::line(format_args!(
                    "Preset not reloaded, the previous one keeps playing: {error}"
                ));
                return Some(Notice::failed(
                    pick("Preset not reloaded", "Préréglage non rechargé"),
                    &error,
                ));
            }
            VoiceEvent::Player { session, name } => {
                let output = match &self.state {
                    State::Running { output, .. } => output.clone(),
                    _ => "CABLE Input".to_owned(),
                };
                if session.playing {
                    log::line(format_args!(
                        "{output} also gets sound from {name}, mixed with the voice."
                    ));
                    return Some(Notice::new(
                        pick("Sound mixed with your voice", "Un son se mélange à ta voix"),
                        pick(
                            format!(
                                "{output} also gets sound from {name}: whoever records it (a call, a stream…) hears both."
                            ),
                            format!(
                                "{output} reçoit aussi le son de {name}\u{A0}: dans un appel ou un stream, on entend les deux."
                            ),
                        ),
                    ));
                }
                log::line(format_args!(
                    "{output} is also open in {name} (silent for now): what it plays there would be mixed with the voice."
                ));
            }
            VoiceEvent::SoundEnded(number) => self.ended_sounds.push(number),
            VoiceEvent::Recorded(true) => log::line("A program records the voice: the effects run."),
            VoiceEvent::Recorded(false) => log::line("No program records the voice: the effects rest."),
            VoiceEvent::Unwatched(what, reason) => log::line(format_args!(
                "{} will not be noticed ({reason}).",
                match what {
                    Watched::Devices => "Devices coming back",
                    Watched::Presets => "Saved presets",
                    Watched::Settings => "Presets chosen with `rigsapp-cli audio use`",
                    Watched::Players => "Other programs playing into the output",
                    Watched::Recorders => "Programs recording the voice (the effects always run)",
                }
            )),
        }
        None
    }

    /// The menu's "Microphone on".
    pub fn toggle_on(&mut self) -> Vec<Notice> {
        match self.set_on(!self.on) {
            Ok(notices) => notices,
            Err(error) => vec![Notice::failed(pick("No microphone", "Aucun micro"), &error)],
        }
    }

    /// Microphone on or off: off closes the streams (the microphone is released).
    pub fn set_on(&mut self, on: bool) -> Result<Vec<Notice>, String> {
        if !self.is_used() {
            return Err(NOT_USED.to_owned());
        }
        // Already so; but "on" without a voice (VB-CABLE was missing…) tries again.
        if on == self.on && (!on || self.voice.is_some()) {
            return Ok(Vec::new());
        }
        let mut notices = Vec::new();
        self.on = on;
        self.follow_own_voice();
        if let Err(error) = update_settings(|settings| settings.set_voice_on(on)) {
            notices.push(settings_not_saved(&error));
        }
        match (&self.voice, on) {
            (Some(voice), _) => {
                voice.set_on(on);
                self.state = if on { State::Starting } else { State::Off };
                self.opening_since = on.then(Instant::now);
            }
            (None, true) => notices.extend(self.start_voice()),
            (None, false) => {
                log::line("Microphone off.");
                self.state = State::Off;
            }
        }
        Ok(notices)
    }

    /// Audio devices came or went. A voice that could not start for want of VB-CABLE starts
    /// once it is there (installed from the window, for instance). A running voice watches its
    /// own devices. `None`: nothing changed.
    pub fn audio_devices_changed(&mut self) -> Option<Vec<Notice>> {
        if !self.lacks_voice() || !list_devices().is_ok_and(|devices| virtual_cable_input(&devices).is_some()) {
            return None;
        }
        log::line("VB-CABLE is there: starting the microphone.");
        Some(self.start_voice().into_iter().collect())
    }

    fn lacks_voice(&self) -> bool {
        self.is_used() && self.on && self.voice.is_none()
    }

    pub fn toggle_bypass(&mut self) {
        self.set_bypass(!self.bypass);
    }

    pub fn set_bypass(&mut self, on: bool) {
        if on == self.bypass {
            return;
        }
        self.bypass = on;
        if let Some(voice) = &self.voice {
            voice.set_bypass(on);
        }
        log::line(if self.bypass {
            "Bypass on: the microphone untouched."
        } else {
            "Bypass off: the processed voice."
        });
    }

    /// From now on, the voice comes from `microphone` (with its own preset).
    pub fn choose_microphone(&mut self, microphone: DeviceInfo) -> Vec<Notice> {
        let mut notices = Vec::new();
        log::line(format_args!("Microphone chosen: {}.", microphone.name));
        if let Err(error) = update_settings(|settings| settings.choose_voice_microphone(&microphone)) {
            notices.push(settings_not_saved(&error));
        }
        self.microphone = Some(microphone.clone());
        // Its own preset, in the headset too.
        self.headset.set_microphone(&microphone);
        self.mute.move_to(&microphone);
        self.follow_own_voice();
        self.editor.changed();
        self.preset_changed();
        match &self.voice {
            Some(voice) => {
                voice.set_microphone(microphone);
                if self.on {
                    self.state = State::Starting;
                    self.opening_since = Some(Instant::now());
                }
            }
            None if self.on => notices.extend(self.start_voice()),
            None => {}
        }
        notices
    }

    /// The microphone whose Windows endpoint ID is `id`, if plugged in.
    pub fn choose_microphone_by_id(&mut self, id: &str) -> Result<Vec<Notice>, String> {
        if !self.is_used() {
            return Err(NOT_USED.to_owned());
        }
        let item = self
            .microphones()?
            .into_iter()
            .find(|item| item.device.id == id)
            .ok_or_else(|| format!("no microphone has the ID {id}"))?;
        if !item.plugged {
            return Err(format!("{} is unplugged", item.device.name));
        }
        if item.chosen {
            return Ok(Vec::new());
        }
        Ok(self.choose_microphone(item.device))
    }

    /// The microphones to choose from, as they are now.
    pub fn microphones(&self) -> Result<Vec<MicrophoneItem>, String> {
        let devices = list_devices().map_err(|error| format!("cannot list the audio devices ({error})"))?;
        Ok(microphone_items(&devices, self.microphone.as_ref()))
    }

    /// The menu's microphones and switches, as they are now.
    pub fn menu(&self) -> Menu {
        let (microphones, list_error) = match self.microphones() {
            Ok(microphones) if self.is_used() => (microphones, None),
            Ok(_) => (Vec::new(), None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let (presets, chosen_preset, presets_error) = match self.presets() {
            Ok((presets, chosen)) if self.is_used() => {
                (presets.into_iter().map(|preset| preset.name).collect(), chosen, None)
            }
            Ok(_) => (Vec::new(), None, None),
            Err(error) => (Vec::new(), None, Some(error)),
        };
        Menu {
            used: self.is_used(),
            on: self.on,
            bypass: self.bypass,
            muted: self.mute.muted(),
            disguise: self.disguise.as_ref().map(|worn| worn.voice.clone()),
            microphones,
            list_error,
            presets,
            chosen_preset,
            presets_error,
        }
    }

    /// The microphone's part of the state the local channel sends.
    pub fn microphone_state(&self) -> MicrophoneState {
        MicrophoneState {
            on: self.on,
            bypass: self.bypass,
            chosen: self.microphone.as_ref().map(|microphone| microphone.name.clone()),
            preset: self.preset.clone(),
            preset_revision: self.editor.revision(),
            status: match &self.state {
                State::Unused => Status::Unused,
                State::Off => Status::Off,
                State::Starting => Status::Starting,
                State::Running { input, output } => Status::Running {
                    input: input.clone(),
                    output: output.clone(),
                },
                State::Problem(problem) => Status::Problem {
                    problem: problem.clone(),
                },
            },
            can_undo: self.can_undo,
            muted: self.mute.muted(),
            disguise: self.disguise.as_ref().map(|worn| protocol::Disguise {
                voice: worn.voice.clone(),
                pitch: worn.pitch,
                timbre: worn.timbre,
                strength: worn.strength,
            }),
            headset: self.is_used().then(|| {
                Box::new(protocol::Headset {
                    own_voice: self.own_voice.state(self.hear_myself, self.own_volume),
                    ..self.headset.state()
                })
            }),
        }
    }

    /// The levels received since the last call (only while a client wants them).
    pub fn take_meter(&mut self) -> Option<protocol::Meter> {
        self.meter.take()
    }

    /// The quick levels received since the last call (only while a client shows them).
    pub fn take_levels(&mut self) -> Option<protocol::Levels> {
        self.levels.take()
    }

    /// The presets to choose from (Rigsapp's, then the user's), and the one kept for the
    /// service's microphone (the default one when none was chosen; none without a microphone).
    pub fn presets(&self) -> Result<(Vec<PresetInfo>, Option<String>), String> {
        let sources = list_presets(user_preset_dir().as_deref()).map_err(|error| error.to_string())?;
        let presets = sources
            .iter()
            .map(|source| PresetInfo {
                name: source.name.clone(),
                // A broken file is still listed: choosing it says what is wrong.
                description: source
                    .text()
                    .ok()
                    .and_then(|text| Preset::parse(&text).ok())
                    .map(|preset| preset.description)
                    .unwrap_or_default(),
                builtin: source.is_builtin(),
            })
            .collect();
        let chosen = match &self.microphone {
            Some(microphone) => {
                let settings = load_settings()?;
                Some(
                    settings
                        .choice_for(microphone)
                        .map_or_else(|| DEFAULT_PRESET.to_owned(), |choice| choice.preset.clone()),
                )
            }
            None => None,
        };
        Ok((presets, chosen))
    }

    /// Keeps the preset `name` for the service's microphone (as `rigsapp-cli audio use`): the
    /// voice moves to it with a crossfade. A preset that does not load is refused.
    pub fn choose_preset(&mut self, name: &str) -> Result<Vec<Notice>, String> {
        let Some(microphone) = self.microphone.clone() else {
            return Err(NOT_USED.to_owned());
        };
        // The changes to the one playing first: the voice then trusts the files.
        let notices: Vec<Notice> = self.save_preset().into_iter().collect();
        let source = find_preset(name, user_preset_dir().as_deref()).map_err(|error| error.to_string())?;
        source.load(SAMPLE_RATE as f32).map_err(|error| error.to_string())?;
        let stored = match &source.origin {
            Origin::File(path) => path.display().to_string(),
            Origin::BuiltIn(_) | Origin::User(_) => source.name.clone(),
        };
        let current = load_settings()?
            .choice_for(&microphone)
            .map(|choice| choice.preset.clone());
        if current.as_deref() == Some(stored.as_str()) {
            return Ok(notices);
        }
        update_settings(|settings| settings.choose(&microphone, &stored))?;
        log::line(format_args!("Preset chosen for {}: {stored}.", microphone.name));
        self.editor.changed();
        match &self.voice {
            // At once, rather than when the settings' watcher notices the file; only the
            // effects that differ change, without a click.
            Some(voice) => voice.preset_changed(),
            None => self.preset = Some(source.name),
        }
        self.preset_changed();
        Ok(notices)
    }

    /// What the service's microphone goes through: the preset kept for it, or the default one.
    fn preset_query(&self) -> Result<String, String> {
        let microphone = self.microphone.as_ref().ok_or(NOT_USED)?;
        Ok(load_settings()?
            .choice_for(microphone)
            .map_or_else(|| DEFAULT_PRESET.to_owned(), |choice| choice.preset.clone()))
    }

    /// The preset of the service's microphone, effect by effect, unsaved changes included.
    pub fn preset_details(&mut self) -> Result<PresetDetails, String> {
        let query = self.preset_query()?;
        self.editor.details(&query)
    }

    /// Changes the preset of the service's microphone: heard at once, saved by
    /// [`App::save_preset`] (the tray calls it a second after the last change). The preset as
    /// it is now, and whether it changed.
    pub fn edit_preset(&mut self, edit: &PresetEdit) -> Result<(PresetDetails, bool), String> {
        let query = self.preset_query()?;
        let changed = self.editor.edit(&query, edit)?;
        let edited = changed.is_some();
        if let Some(preset) = changed {
            self.play_edit(preset);
        }
        Ok((self.editor.details(&query)?, edited))
    }

    /// An edit of the microphone's preset, heard at once wherever it plays: the voice that
    /// goes out, and the headset.
    fn play_edit(&mut self, preset: Preset) {
        self.headset.apply_preset(&preset);
        if let Some(voice) = &self.voice {
            voice.apply_preset(preset);
        }
        self.follow_changed_voice();
        self.update_can_undo();
    }

    /// The microphone's preset changed other than by an edit (another one chosen, a file
    /// saved or deleted…): the headset moves to it, and whether undoing changes something is
    /// known again. The voice that goes out is told by the caller (or noticed it itself).
    fn preset_changed(&mut self) {
        let current = self.current_preset().ok();
        self.headset.preset_changed(current.as_ref());
        self.follow_changed_voice();
        self.update_can_undo();
    }

    fn update_can_undo(&mut self) {
        let query = self.preset_query();
        self.can_undo = query.is_ok_and(|query| self.editor.can_undo(&query));
    }

    /// The microphone's preset as it is now, changes not saved yet included.
    fn current_preset(&mut self) -> Result<Preset, String> {
        let query = self.preset_query()?;
        Ok(self.editor.current(&query)?.clone())
    }

    /// "Undo my changes" goes back, from now on, to each preset as it is before its next
    /// change (the microphone page opens).
    pub fn mark_preset(&mut self) -> Result<(), String> {
        if !self.is_used() {
            return Err(NOT_USED.to_owned());
        }
        self.editor.mark();
        self.can_undo = false;
        Ok(())
    }

    /// The microphone's preset back to how it was before its first change since the mark:
    /// heard at once, saved at once.
    pub fn undo_preset_changes(&mut self) -> Result<Vec<Notice>, String> {
        let query = self.preset_query()?;
        let Some(preset) = self.editor.undo(&query)? else {
            return Ok(Vec::new());
        };
        log::line(format_args!("Changes to preset {query} undone."));
        self.play_edit(preset);
        let notices = self.save_preset().into_iter().collect();
        self.update_can_undo();
        Ok(notices)
    }

    /// Saves the changes made to the preset, if any (a second after the last one, before
    /// another preset is chosen, and at the end).
    pub fn save_preset(&mut self) -> Option<Notice> {
        match self.editor.save() {
            Ok(Some(saved)) => {
                log::line(saved.line);
                // Rigsapp's own again, exactly (the voice skips the file of a preset being
                // edited until it has the edit).
                if saved.original {
                    if let Some(voice) = &self.voice {
                        voice.preset_changed();
                    }
                    self.preset_changed();
                }
                None
            }
            Ok(None) => None,
            Err(error) => {
                log::line(format_args!("Preset not saved: {error}"));
                Some(Notice::failed(
                    pick("Preset not saved", "Préréglage non enregistré"),
                    &error,
                ))
            }
        }
    }

    /// Saves the preset of the service's microphone, as it is now, as a new preset `name`, and
    /// chooses it: the user's own, to switch to in a click.
    pub fn save_preset_as(&mut self, name: &str) -> Result<Vec<Notice>, String> {
        let query = self.preset_query()?;
        let preset = self.editor.current(&query)?.clone();
        let dir = user_preset_dir().ok_or("%APPDATA% is not set: the preset cannot be saved")?;
        let path = create_preset(name, &preset, &dir).map_err(|error| error.to_string())?;
        log::line(format_args!("Preset {name} created: {}.", path.display()));
        self.choose_preset(name)
    }

    /// Deletes the user's preset `name`. Their own version of one of Rigsapp's: Rigsapp's is
    /// back. Otherwise the microphones that went through it go through the default one.
    pub fn delete_preset(&mut self, name: &str) -> Result<Vec<Notice>, String> {
        let dir = user_preset_dir().ok_or("%APPDATA% is not set: no preset of yours")?;
        // Its changes are dropped; another preset's are saved, as the voice then trusts the
        // files.
        let dropped = self.editor.forget(name);
        let mut notices: Vec<Notice> = self.save_preset().into_iter().collect();
        let only_unsaved =
            dropped && find_preset(name, Some(&dir)).is_ok_and(|source| matches!(source.origin, Origin::BuiltIn(_)));
        let deleted = if only_unsaved {
            // Changes to one of Rigsapp's presets, not saved yet: there is no file, and
            // dropping them was all there was to do.
            log::line(format_args!("Unsaved changes to preset {name} dropped."));
            Ok(())
        } else {
            delete_preset(name, &dir).map_err(|error| error.to_string())
        };
        if deleted.is_ok() && !only_unsaved {
            log::line(format_args!("Preset {name} deleted."));
            let chosen_somewhere = load_settings().is_ok_and(|mut settings| settings.forget_preset(name));
            if !is_builtin_name(name) && chosen_somewhere {
                if let Err(error) = update_settings(|settings| {
                    settings.forget_preset(name);
                }) {
                    notices.push(settings_not_saved(&error));
                }
            }
        }
        // Even when the file stays: the changes the voice was given may be gone.
        if let Some(voice) = &self.voice {
            voice.preset_changed();
        }
        self.preset_changed();
        deleted.map(|()| notices)
    }

    pub fn listen(&mut self, to: Listening) -> Result<(), String> {
        let microphone = self.microphone.clone().ok_or(NOT_USED)?;
        if to == Listening::Off {
            self.headset.silence();
            self.follow_own_voice();
            return Ok(());
        }
        let preset = self.current_preset()?;
        if to == Listening::Live {
            // Not heard twice; back when the live headset stops.
            self.own_voice.stop();
        }
        let listened = self.headset.listen(to, &microphone, &preset);
        self.follow_own_voice();
        listened
    }

    /// The others hear what the microphone sends: a sound given to it is played.
    pub fn on_air(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }

    /// Plays, stops or moves a sound in what the microphone sends.
    pub fn sound(&self, command: BoardCommand) {
        if let Some(voice) = &self.voice {
            voice.sound(command);
        }
    }

    pub fn take_ended_sounds(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.ended_sounds)
    }

    /// Where the user hears: the headset they chose, or Windows' own output.
    pub fn headset_output(&self) -> Result<DeviceInfo, String> {
        self.headset.output().cloned().map_or_else(headset::default_output, Ok)
    }

    pub fn is_muted(&self) -> bool {
        self.mute.muted()
    }

    /// The menu's "Mute the microphone".
    pub fn toggle_muted(&mut self) -> Vec<Notice> {
        match self.set_muted(!self.mute.muted()) {
            Ok(()) => Vec::new(),
            Err(error) => vec![Notice::failed(
                pick(
                    "The microphone’s mute did not change",
                    "Le micro n’a pas pu être coupé ou rallumé",
                ),
                &error,
            )],
        }
    }

    /// Muted: silent for every program, as Windows' own switch does. The streams stay open:
    /// heard again at once.
    pub fn set_muted(&mut self, muted: bool) -> Result<(), String> {
        if !self.is_used() {
            return Err(NOT_USED.to_owned());
        }
        if self.mute.set(muted).is_ok() {
            return Ok(());
        }
        // Unplugged when it was last looked for, or back since: found again.
        self.follow_mute();
        self.mute.set(muted)
    }

    /// The user hears their own voice in their headphones, or no longer; remembered.
    pub fn set_own_voice(&mut self, on: bool, volume: u8) -> Result<Vec<Notice>, String> {
        if !self.is_used() {
            return Err(NOT_USED.to_owned());
        }
        let output = self.headset_output()?;
        self.hear_myself = on;
        self.own_volume = volume.clamp(MIN_OWN_VOICE_VOLUME, MAX_OWN_VOICE_VOLUME);
        // Kept from now on, whatever Windows' default output becomes.
        self.headset.remember_output(output);
        self.follow_own_voice();
        Ok(self.save_own_voice().into_iter().collect())
    }

    fn save_own_voice(&self) -> Option<Notice> {
        let output = self.headset.output()?;
        let choice = OwnVoiceChoice {
            on: self.hear_myself,
            volume: self.own_volume,
            output_name: output.name.clone(),
            output_id: output.id.clone(),
        };
        update_settings(|settings| settings.own_voice = Some(choice))
            .err()
            .map(|error| settings_not_saved(&error))
    }

    /// The user's own voice plays while they want it, the microphone is on, and the microphone
    /// page does not already play it live.
    fn follow_own_voice(&mut self) {
        let wanted = self.hear_myself && self.on && !self.headset.live();
        let preset = match self.disguise.clone().filter(|_| wanted) {
            // Without its preset, still better heard than not.
            Some(disguise) => own_voice::changed(
                self.current_preset().unwrap_or_else(|_| own_voice::untouched(50)),
                disguise,
                self.own_volume,
            ),
            None => own_voice::untouched(self.own_volume),
        };
        match (&self.microphone, self.headset.output(), wanted) {
            (Some(microphone), Some(output), true) => self.own_voice.play(microphone, output, preset),
            _ => self.own_voice.stop(),
        }
    }

    /// The microphone's preset changed: heard by the user too, under the voice they put on.
    fn follow_changed_voice(&mut self) {
        if self.disguise.is_some() {
            self.follow_own_voice();
        }
    }

    /// The voice changer: puts a voice on, moves the one worn, or gives the user's own back
    /// (`None`), wherever the microphone plays.
    pub fn set_disguise(&mut self, disguise: Option<DisguiseSettings>) -> Result<(), String> {
        if !self.is_used() {
            return Err(NOT_USED.to_owned());
        }
        if let Some(disguise) = &disguise {
            disguise.validate()?;
        }
        if disguise == self.disguise {
            return Ok(());
        }
        let voice_of = |worn: &Option<DisguiseSettings>| worn.as_ref().map(|worn| worn.voice.clone());
        if voice_of(&disguise) != voice_of(&self.disguise) {
            match &disguise {
                Some(disguise) => log::line(format_args!("Voice changer: {}.", disguise.voice)),
                None => log::line("Voice changer: off, the user's own voice."),
            }
        }
        if disguise.is_some() {
            // Untouched, the microphone would not change either.
            self.set_bypass(false);
        }
        self.disguise.clone_from(&disguise);
        if let Some(voice) = &self.voice {
            voice.set_disguise(disguise.clone());
        }
        let preset = self.current_preset().ok();
        self.headset.set_disguise(disguise, preset.as_ref());
        self.follow_own_voice();
        Ok(())
    }

    /// From the menu, or a button of the mouse or of the keyboard: `voice` as made; if it is the
    /// one worn, the user's own again.
    pub fn toggle_disguise(&mut self, voice: &str) -> Vec<Notice> {
        let worn = self.disguise.as_ref().is_some_and(|worn| worn.voice == voice);
        match self.set_disguise((!worn).then(|| DisguiseSettings::new(voice))) {
            Ok(()) => Vec::new(),
            Err(error) => vec![Notice::failed(
                pick("The voice did not change", "La voix n’a pas changé"),
                &error,
            )],
        }
    }

    /// Follows the microphone's mute, if it is plugged in (in another USB port, under its new
    /// ID); otherwise once it is back.
    fn follow_mute(&mut self) {
        let Some(microphone) = &self.microphone else {
            return;
        };
        if let Ok(devices) = list_devices()
            && let Some(found) = find_again(&devices, microphone)
        {
            self.mute.follow(found);
        }
    }

    /// On: records a take of the microphone, kept in memory only; off: stops sooner.
    pub fn record_take(&mut self, on: bool) -> Result<(), String> {
        let microphone = self.microphone.clone().ok_or(NOT_USED)?;
        self.headset.set_recording(on, &microphone)
    }

    /// The take is freed (the user is done with it). Whether there was one.
    pub fn forget_take(&mut self) -> bool {
        self.headset.forget_take()
    }

    /// The program the headset played for has no connection left (its window closed): the
    /// headset stops and the take is freed. Whether it held anything.
    pub fn headset_user_left(&mut self) -> bool {
        if !self.headset.in_use() {
            return false;
        }
        log::line("Headset: the window that used it is gone; it stops, and the take is freed.");
        self.headset.stop();
        self.follow_own_voice();
        true
    }

    pub fn set_headset_bypass(&mut self, on: bool) -> Result<(), String> {
        if !self.is_used() {
            return Err(NOT_USED.to_owned());
        }
        self.headset.set_bypass(on);
        Ok(())
    }

    /// The outputs the headset can play to, its own checked (before a choice: the Windows
    /// default one).
    pub fn outputs(&self) -> Result<Vec<protocol::Output>, String> {
        let (outputs, default) = headset::outputs()?;
        let chosen = self.headset.output().map(|output| output.id.clone()).or(default);
        Ok(outputs
            .into_iter()
            .map(|output| protocol::Output {
                chosen: chosen.as_deref() == Some(output.id.as_str()),
                id: output.id,
                name: output.name,
            })
            .collect())
    }

    pub fn choose_headset_output(&mut self, id: &str) -> Result<(), String> {
        let microphone = self.microphone.clone().ok_or(NOT_USED)?;
        let (outputs, _) = headset::outputs()?;
        let output = outputs
            .into_iter()
            .find(|output| output.id == id)
            .ok_or_else(|| format!("no output for the headset has the ID {id}"))?;
        let preset = self.current_preset()?;
        self.headset.set_output(output, &microphone, &preset);
        if self.hear_myself {
            self.follow_own_voice();
            // Not saved: logged, and the choice holds until the service stops.
            let _ = self.save_own_voice();
        }
        Ok(())
    }

    pub fn view(&self) -> View {
        let mut tooltip = match &self.state {
            State::Unused => "RigsApp".to_owned(),
            State::Off => pick("RigsApp: microphone off", "RigsApp\u{A0}: micro éteint").to_owned(),
            State::Starting => {
                let name = match &self.microphone {
                    Some(microphone) => &microphone.name,
                    None => pick("the microphone", "le micro"),
                };
                pick(
                    format!("RigsApp: starting {name}"),
                    format!("RigsApp\u{A0}: démarrage de {name}"),
                )
            }
            State::Running { input, output } => format!("RigsApp{} {input} → {output}", pick(":", "\u{A0}:")),
            State::Problem(problem) => format!("RigsApp{} {problem}", pick(":", "\u{A0}:")),
        };
        if self.bypass && self.on {
            tooltip.push_str(pick(" (bypass)", " (voix brute)"));
        }
        if self.mute.muted() && self.on {
            tooltip.push_str(pick(" (muted)", " (coupé)"));
        }
        if let Some(worn) = self.disguise.as_ref().filter(|_| self.on) {
            tooltip.push_str(&format!(
                " ({}{})",
                pick("voice changed: ", "voix modifiée\u{A0}: "),
                worn.voice
            ));
        }
        View {
            look: Look {
                problem: matches!(self.state, State::Problem(_)),
            },
            tooltip,
        }
    }

    /// Saves the preset's changes, stops the voice and the headset (the take is freed), and
    /// logs how it went.
    pub fn shutdown(&mut self) {
        self.headset.stop();
        self.own_voice.stop();
        // Nothing to show at the end: the log has it.
        let _ = self.save_preset();
        let Some(voice) = self.voice.take() else {
            return;
        };
        let summary = voice.stop();
        let mut line = format!("Microphone stopped after {}", duration_text(summary.elapsed));
        if summary.interruptions > 0 {
            line.push_str(&format!(
                ", interrupted {} time(s) ({} without audio)",
                summary.interruptions,
                duration_text(summary.away)
            ));
        }
        if let Some(meter) = summary.meter {
            line.push_str(&format!(
                "; glitches: {} output ran short, {} audio dropped, {} flagged by Windows in the microphone",
                meter.underruns, meter.overruns, meter.discontinuities
            ));
        }
        if let Err(error) = summary.result {
            line.push_str(&format!("; error: {error}"));
        }
        log::line(format_args!("{line}."));
    }
}

fn selected_input<'a>(devices: &'a [DeviceInfo], id: &str) -> Result<&'a DeviceInfo, String> {
    devices
        .iter()
        .find(|d| !id.is_empty() && d.id == id && d.direction == Direction::Capture && !is_cable_end(d))
        .ok_or_else(|| "the selected microphone is not available".to_owned())
}

/// The Windows default microphone, for a first run; never the end of VB-CABLE (Rigsapp's
/// own output: the voice would feed back into itself).
fn first_microphone() -> Result<DeviceInfo, String> {
    let devices = list_devices().map_err(|error| format!("cannot list the audio devices ({error})"))?;
    let microphone = default_device(&devices, Direction::Capture).map_err(|error| error.to_string())?;
    if is_cable_end(microphone) {
        return Err("the Windows default microphone is VB-CABLE's output: choose one in the menu".to_owned());
    }
    Ok(microphone.clone())
}

/// "CABLE Output": where Rigsapp's voice comes out of VB-CABLE.
fn is_cable_end(device: &DeviceInfo) -> bool {
    device.name.starts_with("CABLE Output")
}

/// The microphones to choose from (not VB-CABLE's output), the chosen one checked; listed
/// even when unplugged.
fn microphone_items(devices: &[DeviceInfo], chosen: Option<&DeviceInfo>) -> Vec<MicrophoneItem> {
    let chosen_here = chosen.and_then(|chosen| find_again(devices, chosen));
    let mut items: Vec<MicrophoneItem> = devices
        .iter()
        .filter(|device| device.direction == Direction::Capture && !is_cable_end(device))
        .map(|device| MicrophoneItem {
            device: device.clone(),
            chosen: chosen_here.is_some_and(|chosen| chosen.id == device.id),
            plugged: true,
        })
        .collect();
    if let (Some(chosen), None) = (chosen, chosen_here) {
        items.push(MicrophoneItem {
            device: chosen.clone(),
            chosen: true,
            plugged: false,
        });
    }
    items
}

pub(crate) fn waiting_text(waiting: &Waiting) -> String {
    match waiting {
        Waiting::Gone(names) => pick(
            format!("waiting for {} (unplugged or disabled)", names.join(" and ")),
            format!("en attente de {} (débranché ou désactivé)", names.join(" et ")),
        ),
        Waiting::CannotList(error) => format!(
            "{} ({error})",
            pick(
                "cannot list the audio devices",
                "impossible de lister les appareils audio"
            )
        ),
        Waiting::NotStarted(reason) => format!(
            "{} ({reason})",
            pick("the microphone did not start", "le micro n’a pas démarré")
        ),
        Waiting::Silent(name) => pick(
            format!("{name} sends no sound: unplug it, then plug it in again"),
            format!("{name} n’envoie aucun son\u{A0}: débranche-le, puis rebranche-le"),
        ),
    }
}

fn duration_text(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} min", seconds / 3600, seconds / 60 % 60),
    }
}

fn load_settings() -> Result<Settings, String> {
    match Settings::path() {
        Some(path) => Settings::load(&path).map_err(|error| error.to_string()),
        None => Ok(Settings::default()),
    }
}

/// Reads the settings again (the CLI may have changed them), changes them, saves them.
pub(crate) fn update_settings(change: impl FnOnce(&mut Settings)) -> Result<(), String> {
    let path = Settings::path().ok_or("%APPDATA% is not set: no place for the settings")?;
    let mut settings = Settings::load(&path).map_err(|error| error.to_string())?;
    change(&mut settings);
    settings.save(&path).map_err(|error| error.to_string())
}

fn settings_not_saved(error: &str) -> Notice {
    log::line(format_args!("Settings not saved: {error}"));
    Notice::failed(
        pick("RigsApp settings not saved", "Réglages de RigsApp non enregistrés"),
        error,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_use_only_opens_the_selected_input_and_never_its_cable() {
        let inputs = [
            device("a", "Desktop USB", Direction::Capture),
            device("b", "Desktop USB", Direction::Capture),
            device("loop", "CABLE Output (Mic)", Direction::Capture),
            device("render", "Speaker", Direction::Render),
        ];
        assert_eq!(selected_input(&inputs, "b"), Ok(&inputs[1]));
        for id in ["loop", "render", "unplugged", "Desktop USB", ""] {
            assert!(selected_input(&inputs, id).is_err());
        }
    }

    fn device(id: &str, name: &str, direction: Direction) -> DeviceInfo {
        DeviceInfo::known(direction, id, name)
    }

    #[test]
    fn lists_the_microphones_with_the_chosen_one_checked() {
        let yeti = device("{a}", "Microphone (Yeti Classic)", Direction::Capture);
        let capture_card = device("{b}", "HDMI (StreamLine Mini+ GC311G2)", Direction::Capture);
        let cable_end = device("{c}", "CABLE Output (Mic)", Direction::Capture);
        let headset = device("{d}", "Headset Earphone (HyperX 7.1 Audio)", Direction::Render);
        let devices = vec![yeti.clone(), capture_card.clone(), cable_end, headset];

        let items = microphone_items(&devices, Some(&yeti));
        let labels: Vec<_> = items
            .iter()
            .map(|item| (item.device.name.as_str(), item.chosen))
            .collect();
        assert_eq!(
            labels,
            [
                ("Microphone (Yeti Classic)", true),
                ("HDMI (StreamLine Mini+ GC311G2)", false)
            ],
            "never VB-CABLE's output, nor an output"
        );

        // The Yeti in another USB port: found by its name, under its new ID.
        let moved = device("{z}", "Microphone (Yeti Classic)", Direction::Capture);
        let items = microphone_items(&[moved.clone(), capture_card.clone()], Some(&yeti));
        assert_eq!(items[0].device, moved);
        assert!(items[0].chosen && items[0].plugged);

        // Unplugged: still shown, checked, not choosable.
        let items = microphone_items(&[capture_card], Some(&yeti));
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[1],
            MicrophoneItem {
                device: yeti.clone(),
                chosen: true,
                plugged: false,
            }
        );
        assert_eq!(
            items[1].to_protocol(),
            protocol::Microphone {
                id: "{a}".to_owned(),
                name: "Microphone (Yeti Classic)".to_owned(),
                chosen: true,
                plugged: false,
            }
        );
        assert!(!items[0].chosen);
    }

    #[test]
    fn says_what_the_voice_waits_for() {
        assert_eq!(
            waiting_text(&Waiting::Gone(vec!["Microphone (Yeti Classic)".to_owned()])),
            "waiting for Microphone (Yeti Classic) (unplugged or disabled)"
        );
        assert_eq!(duration_text(Duration::from_secs(42)), "42 s");
        assert_eq!(duration_text(Duration::from_secs(1876)), "31 min 16 s");
        assert_eq!(duration_text(Duration::from_secs(7322)), "2 h 2 min");
    }

    #[test]
    fn the_view_follows_the_state() {
        let (sender, events) = mpsc::channel();
        let mut app = App {
            wake: Arc::new(|| {}),
            sender,
            events,
            voice: None,
            microphone: Some(device("{a}", "Microphone (Yeti Classic)", Direction::Capture)),
            on: true,
            bypass: false,
            state: State::Starting,
            opening_since: None,
            preset: Some("voice-clean".to_owned()),
            meters_wanted: Arc::new(AtomicBool::new(false)),
            meter: None,
            levels_wanted: Arc::new(AtomicBool::new(false)),
            levels: None,
            // No folder: nothing written by the tests.
            editor: Editor::new(None),
            shared_output: None,
            headset: Headset::new(Arc::new(|| {})),
            mute: Mute::new(Arc::new(|| {})),
            hear_myself: false,
            own_volume: DEFAULT_OWN_VOICE_VOLUME,
            own_voice: OwnVoice::new(Arc::new(|| {})),
            disguise: None,
            can_undo: false,
            ended_sounds: Vec::new(),
        };
        // On without a voice (VB-CABLE was missing): started when the cable comes.
        assert!(app.lacks_voice());
        app.on = false;
        assert!(!app.lacks_voice());
        app.on = true;
        let started = VoiceEvent::Started {
            input_name: "Microphone (Yeti Classic)".to_owned(),
            output_name: "CABLE Input (VB-Audio Virtual Cable)".to_owned(),
            output_buffer_ms: 20.0,
            back_after: None,
            output_mode: OutputMode::Exclusive {
                format: "48000 Hz, 2 ch, 32-bit float, period 10.0 ms".to_owned(),
            },
            output_holders: vec![],
        };
        app.sender.send(started).unwrap();
        assert_eq!(app.handle_events(), (vec![], true));
        let view = app.view();
        assert_eq!(
            view.tooltip,
            "RigsApp: Microphone (Yeti Classic) → CABLE Input (VB-Audio Virtual Cable)"
        );
        assert_eq!(view.look, Look { problem: false });
        assert_eq!(
            app.microphone_state(),
            MicrophoneState {
                on: true,
                bypass: false,
                chosen: Some("Microphone (Yeti Classic)".to_owned()),
                preset: Some("voice-clean".to_owned()),
                preset_revision: 0,
                status: Status::Running {
                    input: "Microphone (Yeti Classic)".to_owned(),
                    output: "CABLE Input (VB-Audio Virtual Cable)".to_owned(),
                },
                can_undo: false,
                muted: false,
                disguise: None,
                headset: Some(Box::new(protocol::Headset {
                    listening: Listening::Off,
                    bypass: false,
                    output: None,
                    take_ms: None,
                    recording: false,
                    playing: false,
                    problem: None,
                    own_voice: protocol::OwnVoice::default(),
                })),
            }
        );
        assert!(app.set_disguise(Some(DisguiseSettings::new("nobody"))).is_err());
        app.set_bypass(true);
        assert_eq!(app.toggle_disguise("robot"), vec![]);
        let state = app.microphone_state();
        assert_eq!(state.disguise.map(|worn| worn.voice).as_deref(), Some("robot"));
        assert!(!state.bypass, "a voice put on is heard");
        assert_eq!(app.view().tooltip, format!("{} (voice changed: robot)", view.tooltip));
        assert_eq!(app.toggle_disguise("robot"), vec![]);
        assert_eq!(app.microphone_state().disguise, None);

        app.set_bypass(true);
        assert!(app.microphone_state().bypass);
        assert_eq!(app.view().tooltip, format!("{} (bypass)", view.tooltip));

        let gone = Waiting::Gone(vec!["Microphone (Yeti Classic)".to_owned()]);
        app.sender.send(VoiceEvent::Waiting(gone)).unwrap();
        app.handle_events();
        assert_eq!(app.view().look, Look { problem: true });

        // A microphone that hangs: the user is told, since they do not hear it themselves.
        let silent = Waiting::Silent("Microphone (Yeti Classic)".to_owned());
        app.sender.send(VoiceEvent::Waiting(silent)).unwrap();
        let (notices, _) = app.handle_events();
        assert_eq!(notices.len(), 1);
        assert!(app.view().tooltip.contains("sends no sound: unplug it"));

        let player = VoiceEvent::Player {
            session: rigsapp_audio::AudioSession {
                process_id: 42,
                system_sounds: false,
                playing: true,
            },
            name: "game.exe".to_owned(),
        };
        app.sender.send(player).unwrap();
        let (notices, _) = app.handle_events();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].text.contains("game.exe"), "{notices:?}");

        app.sender.send(VoiceEvent::Off).unwrap();
        app.on = false;
        app.handle_events();
        assert_eq!(
            app.view(),
            View {
                look: Look { problem: false },
                tooltip: "RigsApp: microphone off".to_owned(),
            }
        );

        // Levels come only while a client watches them: kept until handed out.
        let levels = rigsapp_audio::live::Levels {
            input_peak_dbfs: -20.0,
            output_peak_dbfs: f32::NEG_INFINITY,
        };
        app.sender.send(VoiceEvent::Levels(levels)).unwrap();
        assert_eq!(
            app.handle_events(),
            (vec![], false),
            "only levels: the state is the same"
        );
        assert_eq!(
            app.take_levels(),
            Some(protocol::Levels {
                input_dbfs: -20.0,
                output_dbfs: protocol::SILENCE_DBFS,
            })
        );
        assert_eq!(app.take_levels(), None);
    }

    #[test]
    fn a_shared_output_is_notified_once_per_reason() {
        let (sender, events) = mpsc::channel();
        let mut app = App {
            wake: Arc::new(|| {}),
            sender,
            events,
            voice: None,
            microphone: Some(device("{a}", "Microphone (Yeti Classic)", Direction::Capture)),
            on: true,
            bypass: false,
            state: State::Starting,
            opening_since: None,
            preset: Some("voice-clean".to_owned()),
            meters_wanted: Arc::new(AtomicBool::new(false)),
            meter: None,
            levels_wanted: Arc::new(AtomicBool::new(false)),
            levels: None,
            // No folder: nothing written by the tests.
            editor: Editor::new(None),
            shared_output: None,
            headset: Headset::new(Arc::new(|| {})),
            mute: Mute::new(Arc::new(|| {})),
            hear_myself: false,
            own_volume: DEFAULT_OWN_VOICE_VOLUME,
            own_voice: OwnVoice::new(Arc::new(|| {})),
            disguise: None,
            can_undo: false,
            ended_sounds: Vec::new(),
        };
        let started = |mode: OutputMode, holders: &[&str]| VoiceEvent::Started {
            input_name: "Microphone (Yeti Classic)".to_owned(),
            output_name: "CABLE Input (VB-Audio Virtual Cable)".to_owned(),
            output_buffer_ms: 20.0,
            back_after: None,
            output_mode: mode,
            output_holders: holders.iter().map(|name| (*name).to_owned()).collect(),
        };
        let in_use = || OutputMode::SharedInstead {
            reason: "another program has the output open".to_owned(),
            in_use: true,
        };
        let exclusive = || OutputMode::Exclusive {
            format: "48000 Hz".to_owned(),
        };
        let notices = |app: &mut App, event| {
            app.sender.send(event).unwrap();
            app.handle_events().0
        };
        let first = notices(&mut app, started(in_use(), &["veyra_qml_ui.exe"]));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].title, "Your voice may be heard twice");
        assert!(first[0].text.contains("veyra_qml_ui.exe"), "{}", first[0].text);
        // The same reason at the next opening: only logged.
        assert!(notices(&mut app, started(in_use(), &["veyra_qml_ui.exe"])).is_empty());
        // Another program: notified.
        assert_eq!(notices(&mut app, started(in_use(), &["obs64.exe"])).len(), 1);
        // Exclusive again, then shared for the first reason: notified again.
        assert!(notices(&mut app, started(exclusive(), &[])).is_empty());
        assert_eq!(notices(&mut app, started(in_use(), &["veyra_qml_ui.exe"])).len(), 1);
        // Shared because nothing asked for exclusive mode: nothing to say.
        assert!(notices(&mut app, started(OutputMode::Shared, &[])).is_empty());
    }

    #[test]
    fn without_a_microphone_nothing_is_offered() {
        let (sender, events) = mpsc::channel();
        let mut app = App {
            wake: Arc::new(|| {}),
            sender,
            events,
            voice: None,
            microphone: None,
            on: false,
            bypass: false,
            state: State::Unused,
            opening_since: None,
            preset: None,
            meters_wanted: Arc::new(AtomicBool::new(false)),
            meter: None,
            levels_wanted: Arc::new(AtomicBool::new(false)),
            levels: None,
            // No folder: nothing written by the tests.
            editor: Editor::new(None),
            shared_output: None,
            headset: Headset::new(Arc::new(|| {})),
            mute: Mute::new(Arc::new(|| {})),
            hear_myself: false,
            own_volume: DEFAULT_OWN_VOICE_VOLUME,
            own_voice: OwnVoice::new(Arc::new(|| {})),
            disguise: None,
            can_undo: false,
            ended_sounds: Vec::new(),
        };
        assert!(!app.is_used());
        assert_eq!(app.microphone_state().status, Status::Unused);
        assert_eq!(
            app.view(),
            View {
                look: Look { problem: false },
                tooltip: "RigsApp".to_owned(),
            },
            "no problem, no word about a microphone"
        );
        assert!(!app.menu().used);
        assert!(app.menu().microphones.is_empty());
        assert_eq!(app.set_on(true), Err(NOT_USED.to_owned()));
        assert_eq!(app.choose_microphone_by_id("{a}"), Err(NOT_USED.to_owned()));
        assert_eq!(app.choose_preset("raw"), Err(NOT_USED.to_owned()));
        assert_eq!(app.preset_details(), Err(NOT_USED.to_owned()));
        assert_eq!(
            app.edit_preset(&PresetEdit::EffectOn { effect: 0, on: false }),
            Err(NOT_USED.to_owned())
        );
        assert_eq!(app.save_preset_as("mine"), Err(NOT_USED.to_owned()));
        // Already unused: nothing to do (and nothing written).
        assert_eq!(app.set_used(false), Ok(Vec::new()));
        assert_eq!(app.presets().map(|(_, chosen)| chosen), Ok(None));

        // No headset and nothing to undo without a microphone.
        assert!(app.microphone_state().headset.is_none());
        assert_eq!(app.listen(Listening::Live), Err(NOT_USED.to_owned()));
        assert_eq!(app.listen(Listening::Off), Err(NOT_USED.to_owned()));
        assert_eq!(app.set_muted(true), Err(NOT_USED.to_owned()));
        assert_eq!(app.set_own_voice(true, 50), Err(NOT_USED.to_owned()));
        assert_eq!(app.set_disguise(None), Err(NOT_USED.to_owned()));
        assert_eq!(app.record_take(true), Err(NOT_USED.to_owned()));
        assert_eq!(app.set_headset_bypass(true), Err(NOT_USED.to_owned()));
        assert_eq!(app.choose_headset_output("{a}"), Err(NOT_USED.to_owned()));
        assert_eq!(app.mark_preset(), Err(NOT_USED.to_owned()));
        assert_eq!(app.undo_preset_changes(), Err(NOT_USED.to_owned()));
        assert!(!app.forget_take() && !app.headset_user_left());
    }
}
