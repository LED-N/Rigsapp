use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use rigsapp_audio::clip::{self, Clip, ClipPlayer, MAX_CLIP, PlayerEvent};
use rigsapp_audio::dsp::DisguiseSettings;
use rigsapp_audio::preset::Preset;
use rigsapp_audio::voice::{PresetChoice, Voice, VoiceConfig, VoiceEvent};
use rigsapp_audio::{DeviceInfo, Direction, Error, default_device, list_devices, rerouted};
use rigsapp_ipc::protocol::{self, Listening};

use crate::app::{Wake, waiting_text};
use crate::log;
use crate::words::pick;

/// A take shorter than this is not worth playing (a click on "record", then "stop").
const SHORTEST_TAKE: Duration = Duration::from_millis(300);

/// What runs for the headset, tagged with the start it belongs to.
enum HeadsetEvent {
    Recorded { start: u64, take: Result<Clip, Error> },
    Live { start: u64, event: VoiceEvent },
    Player { start: u64, event: PlayerEvent },
}

/// What plays in the headset now.
enum Player {
    Silent,
    Live {
        voice: Voice,
        start: u64,
        playing: bool,
    },
    Take {
        player: ClipPlayer,
        start: u64,
        playing: bool,
    },
}

/// A take being recorded, on a thread of its own. Dropped: it stops (its take is never read).
struct Recording {
    stop: Arc<AtomicBool>,
    start: u64,
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub struct Headset {
    listening: Listening,
    bypass: bool,
    /// The voice put on, heard here as the others hear it.
    disguise: Option<DisguiseSettings>,
    /// Chosen, or the Windows default one when the headset first played.
    output: Option<DeviceInfo>,
    take: Option<Arc<Clip>>,
    recording: Option<Recording>,
    player: Player,
    problem: Option<String>,
    /// Counts the starts (headset, recording).
    starts: u64,
    sender: Sender<HeadsetEvent>,
    events: Receiver<HeadsetEvent>,
    wake: Wake,
}

impl Headset {
    pub fn new(wake: Wake) -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            listening: Listening::Off,
            bypass: false,
            disguise: None,
            output: None,
            take: None,
            recording: None,
            player: Player::Silent,
            problem: None,
            starts: 0,
            sender,
            events,
            wake,
        }
    }

    /// What the headset plays from now on: `preset` is the microphone's, as it is now. The
    /// take is refused before one is recorded, and while one is; the microphone live stops a
    /// recording (what it recorded so far is kept).
    pub fn listen(&mut self, to: Listening, microphone: &DeviceInfo, preset: &Preset) -> Result<(), String> {
        match to {
            Listening::Unknown => return Err("unknown source: this service does not know it".to_owned()),
            Listening::Take if self.recording.is_some() => return Err("a take is being recorded".to_owned()),
            Listening::Take if self.take.is_none() => return Err("no take recorded".to_owned()),
            Listening::Live => {
                if let Some(recording) = &self.recording {
                    recording.stop.store(true, Ordering::Relaxed);
                }
            }
            Listening::Off | Listening::Take => {}
        }
        if to == self.listening {
            return Ok(());
        }
        self.listening = to;
        self.problem = None;
        self.update(microphone, preset, false);
        Ok(())
    }

    /// Nothing plays any more (the take is kept).
    pub fn silence(&mut self) {
        self.listening = Listening::Off;
        self.player = Player::Silent;
        self.problem = None;
    }

    /// Whether the headset holds anything of the user's: it plays, records, or keeps a take.
    pub fn in_use(&self) -> bool {
        self.listening != Listening::Off || self.take.is_some() || self.recording.is_some()
    }

    /// The take is freed (a take being recorded is dropped); the headset stops if it played
    /// it. Whether there was one.
    pub fn forget_take(&mut self) -> bool {
        let recording = self.recording.take().is_some();
        let take = self.take.take().is_some();
        if take {
            log::line("Headset: the take is freed.");
        }
        if self.listening == Listening::Take {
            self.listening = Listening::Off;
            self.player = Player::Silent;
        }
        recording || take
    }

    /// Silent, and the take freed.
    pub fn stop(&mut self) {
        self.forget_take();
        self.silence();
    }

    pub fn set_bypass(&mut self, on: bool) {
        self.bypass = on;
        match &mut self.player {
            Player::Silent => {}
            Player::Live { voice, .. } => voice.set_bypass(on),
            Player::Take { player, .. } => player.set_bypass(on),
        }
    }

    /// The voice put on, or taken off; `preset`: the microphone's, as it is now.
    pub fn set_disguise(&mut self, disguise: Option<DisguiseSettings>, preset: Option<&Preset>) {
        self.disguise = disguise;
        match &mut self.player {
            Player::Silent => {}
            Player::Live { voice, .. } => voice.set_disguise(self.disguise.clone()),
            Player::Take { player, .. } => {
                if let Some(preset) = preset {
                    take_plays(player, &worn(preset, self.disguise.as_ref()));
                }
            }
        }
    }

    /// The microphone plays live (or is about to).
    pub fn live(&self) -> bool {
        self.listening == Listening::Live
    }

    /// The headset will play to `output` (chosen in an earlier run).
    pub fn remember_output(&mut self, output: DeviceInfo) {
        self.output = Some(output);
    }

    pub fn output(&self) -> Option<&DeviceInfo> {
        self.output.as_ref()
    }

    /// The headset plays to `output` from now on.
    pub fn set_output(&mut self, output: DeviceInfo, microphone: &DeviceInfo, preset: &Preset) {
        log::line(format_args!("Headset output: {}.", output.name));
        self.output = Some(output);
        self.update(microphone, preset, true);
    }

    /// The service's microphone changed: the live headset follows it, with its preset.
    pub fn set_microphone(&mut self, microphone: &DeviceInfo) {
        if let Player::Live { voice, .. } = &self.player {
            voice.set_microphone(microphone.clone());
        }
    }

    /// An edit of the microphone's preset, as the voice that goes out gets it: only what
    /// changed is touched, without a click.
    pub fn apply_preset(&mut self, preset: &Preset) {
        match &mut self.player {
            Player::Silent => {}
            Player::Live { voice, .. } => voice.apply_preset(preset.clone()),
            Player::Take { player, .. } => take_plays(player, &worn(preset, self.disguise.as_ref())),
        }
    }

    /// The microphone's preset changed otherwise (another one chosen, a file saved or
    /// deleted…): the live headset looks it up again, like the voice that goes out; the take
    /// gets `preset`, the microphone's as it is now.
    pub fn preset_changed(&mut self, preset: Option<&Preset>) {
        match &mut self.player {
            Player::Silent => {}
            Player::Live { voice, .. } => voice.preset_changed(),
            Player::Take { player, .. } => {
                if let Some(preset) = preset {
                    take_plays(player, &worn(preset, self.disguise.as_ref()));
                }
            }
        }
    }

    /// On: records a take of `microphone` (`MAX_CLIP` at most); the headset stops meanwhile,
    /// and the take before is freed. Off: stops sooner (what was recorded is kept).
    pub fn set_recording(&mut self, on: bool, microphone: &DeviceInfo) -> Result<(), String> {
        if !on {
            if let Some(recording) = &self.recording {
                recording.stop.store(true, Ordering::Relaxed);
            }
            return Ok(());
        }
        if self.recording.is_some() {
            return Ok(());
        }
        self.starts += 1;
        let start = self.starts;
        let stop = Arc::new(AtomicBool::new(false));
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        let stop_thread = Arc::clone(&stop);
        let device = microphone.clone();
        thread::Builder::new()
            .name("headset take".to_owned())
            .spawn(move || {
                let take = clip::record(&device, MAX_CLIP, &stop_thread);
                if sender.send(HeadsetEvent::Recorded { start, take }).is_ok() {
                    wake();
                }
            })
            .map_err(|error| format!("cannot record ({error})"))?;
        log::line(format_args!("Headset: recording a take of {}.", microphone.name));
        self.begin_recording(Recording { stop, start });
        Ok(())
    }

    /// A recording started: nothing plays meanwhile, and the take before goes.
    fn begin_recording(&mut self, recording: Recording) {
        self.recording = Some(recording);
        if self.take.take().is_some() {
            log::line("Headset: the take before is freed.");
        }
        self.listening = Listening::Off;
        self.player = Player::Silent;
        self.problem = None;
    }

    /// Reads what the headset and the recording reported. Whether something changed.
    pub fn handle_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            changed |= self.handle(event);
        }
        changed
    }

    fn handle(&mut self, event: HeadsetEvent) -> bool {
        match event {
            HeadsetEvent::Recorded { start, take } => {
                if self.recording.as_ref().is_none_or(|recording| recording.start != start) {
                    return false;
                }
                self.recording = None;
                match take {
                    Ok(take) if take.duration() >= SHORTEST_TAKE => {
                        log::line(format_args!(
                            "Headset: take of {:.1} s recorded (loudest: {:.0} dBFS), in memory only.",
                            take.duration().as_secs_f64(),
                            take.peak_dbfs()
                        ));
                        self.take = Some(Arc::new(take));
                    }
                    Ok(_) => self.problem = Some(pick("the take is too short", "l’extrait est trop court").to_owned()),
                    Err(error) => {
                        log::line(format_args!("Headset: the take could not be recorded: {error}"));
                        self.problem = Some(format!(
                            "{} ({error})",
                            pick("the take could not be recorded", "l’extrait n’a pas pu être enregistré")
                        ));
                    }
                }
                true
            }
            HeadsetEvent::Live { start, event } => {
                let Player::Live {
                    start: current,
                    playing,
                    ..
                } = &mut self.player
                else {
                    return false;
                };
                if *current != start {
                    return false;
                }
                match event {
                    VoiceEvent::Started { output_name, .. } => {
                        log::line(format_args!("Headset: the microphone plays live to {output_name}."));
                        *playing = true;
                        self.problem = None;
                    }
                    VoiceEvent::Waiting(waiting) => {
                        *playing = false;
                        self.problem = Some(waiting_text(&waiting));
                    }
                    VoiceEvent::Reopening(_) | VoiceEvent::Off => *playing = false,
                    _ => return false,
                }
                true
            }
            HeadsetEvent::Player { start, event } => {
                let Player::Take {
                    start: current,
                    playing,
                    ..
                } = &mut self.player
                else {
                    return false;
                };
                if *current != start {
                    return false;
                }
                match event {
                    PlayerEvent::Playing { output } => {
                        log::line(format_args!("Headset: the take plays to {output}."));
                        *playing = true;
                        self.problem = None;
                    }
                    PlayerEvent::Failed(error) => {
                        log::line(format_args!("Headset: the take stopped: {error}"));
                        // Silent until the user asks again (no retry loop).
                        self.player = Player::Silent;
                        self.listening = Listening::Off;
                        self.problem = Some(format!(
                            "{} ({error})",
                            pick("the headset stopped", "le casque s’est arrêté")
                        ));
                    }
                }
                true
            }
        }
    }

    /// What the headset does, for the local channel.
    pub fn state(&self) -> protocol::Headset {
        protocol::Headset {
            listening: self.listening,
            bypass: self.bypass,
            output: self.output.as_ref().map(|output| output.name.clone()),
            take_ms: self
                .take
                .as_ref()
                .map(|take| u32::try_from(take.duration().as_millis()).unwrap_or(u32::MAX)),
            recording: self.recording.is_some(),
            playing: match &self.player {
                Player::Silent => false,
                Player::Live { playing, .. } | Player::Take { playing, .. } => *playing,
            },
            problem: self.problem.clone(),
            // Apart: `app.rs` has it.
            own_voice: protocol::OwnVoice::default(),
        }
    }

    /// Makes the headset play what `listening` says; `again`: start it again even if it plays
    /// that already (another output).
    fn update(&mut self, microphone: &DeviceInfo, preset: &Preset, again: bool) {
        let now = match self.player {
            Player::Silent => Listening::Off,
            Player::Live { .. } => Listening::Live,
            Player::Take { .. } => Listening::Take,
        };
        if self.listening == now && !(again && now != Listening::Off) {
            return;
        }
        // Stopped first: never two at once on the headset.
        self.player = Player::Silent;
        if self.listening == Listening::Off {
            return;
        }
        let output = match self.output.clone().map_or_else(default_output, Ok) {
            Ok(output) => output,
            Err(error) => {
                self.listening = Listening::Off;
                self.problem = Some(error);
                return;
            }
        };
        self.output = Some(output.clone());
        self.starts += 1;
        let start = self.starts;
        let started = match self.listening {
            Listening::Live => self.start_live(start, &output, microphone, preset),
            Listening::Take => self.start_take(start, &output, preset),
            Listening::Off | Listening::Unknown => return,
        };
        match started {
            Ok(player) => self.player = player,
            Err(error) => {
                log::line(format_args!("Headset: cannot play: {error}"));
                self.listening = Listening::Off;
                self.problem = Some(error);
            }
        }
    }

    fn start_live(
        &self,
        start: u64,
        output: &DeviceInfo,
        microphone: &DeviceInfo,
        preset: &Preset,
    ) -> Result<Player, String> {
        let config = VoiceConfig {
            microphone: microphone.clone(),
            output: output.clone(),
            // The microphone's preset, found as the voice that goes out finds it (and looked
            // up again with it); its edits follow at once.
            preset: PresetChoice::ForMicrophone,
            disguise: self.disguise.clone(),
            watch_players: false,
            exclusive_output: false,
            low_delay: false,
            on: true,
            levels_wanted: None,
        };
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        let (voice, _setup) = Voice::start(config, move |event| {
            if matches!(
                event,
                VoiceEvent::Meter(_) | VoiceEvent::Levels(_) | VoiceEvent::AutoGain { .. }
            ) {
                return;
            }
            if sender.send(HeadsetEvent::Live { start, event }).is_ok() {
                wake();
            }
        })
        .map_err(|error| error.to_string())?;
        // Changes not saved yet included.
        voice.apply_preset(preset.clone());
        if self.bypass {
            voice.set_bypass(true);
        }
        Ok(Player::Live {
            voice,
            start,
            playing: false,
        })
    }

    fn start_take(&self, start: u64, output: &DeviceInfo, preset: &Preset) -> Result<Player, String> {
        let take = self.take.clone().ok_or("no take recorded")?;
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        let player = ClipPlayer::start(
            take,
            output,
            &worn(preset, self.disguise.as_ref()),
            self.bypass,
            move |event| {
                if sender.send(HeadsetEvent::Player { start, event }).is_ok() {
                    wake();
                }
            },
        )
        .map_err(|error| error.to_string())?;
        Ok(Player::Take {
            player,
            start,
            playing: false,
        })
    }
}

/// `preset` with the voice put on over it.
fn worn(preset: &Preset, disguise: Option<&DisguiseSettings>) -> Preset {
    Preset {
        disguise: disguise.cloned(),
        ..preset.clone()
    }
}

fn take_plays(player: &mut ClipPlayer, preset: &Preset) {
    if let Err(error) = player.apply_preset(preset) {
        log::line(format_args!("Headset: the take cannot play this preset: {error}"));
    }
}

/// The output the user hears by default. While the equalizer plays, Windows' own is only on the way.
fn heard(devices: &[DeviceInfo]) -> Result<&DeviceInfo, Error> {
    let default = default_device(devices, Direction::Render)?;
    let headphones = rerouted()
        .filter(|route| route.through == default.id)
        .and_then(|route| devices.iter().find(|device| device.id == route.headphones));
    Ok(headphones.unwrap_or(default))
}

/// The outputs the headset can play to: not the virtual cables, which carry sound to other
/// programs (the headset is for the user's ears). With the ID of the Windows default one.
pub fn outputs() -> Result<(Vec<DeviceInfo>, Option<String>), String> {
    let devices = list_devices().map_err(|error| format!("cannot list the audio devices ({error})"))?;
    let default = heard(&devices).ok().map(|output| output.id.clone());
    let outputs = devices
        .into_iter()
        .filter(|device| device.direction == Direction::Render && !device.is_virtual_cable())
        .collect();
    Ok((outputs, default))
}

/// The Windows default output, unless it is a virtual cable.
pub fn default_output() -> Result<DeviceInfo, String> {
    let devices = list_devices().map_err(|error| format!("cannot list the audio devices ({error})"))?;
    let output = heard(&devices).map_err(|error| error.to_string())?;
    if output.is_virtual_cable() {
        return Err(format!(
            "the Windows default output is {}: choose your headphones",
            output.name
        ));
    }
    Ok(output.clone())
}

#[cfg(test)]
mod tests {
    use rigsapp_audio::preset::find_preset;

    use super::*;

    /// No audio device is opened in these tests: nothing listens.
    fn headset() -> Headset {
        Headset::new(Arc::new(|| {}))
    }

    fn microphone() -> DeviceInfo {
        DeviceInfo {
            id: "{test}".to_owned(),
            name: "Microphone (test)".to_owned(),
            direction: Direction::Capture,
            default_console: true,
            default_communications: true,
            mix_format: None,
        }
    }

    fn voice_clean() -> Preset {
        find_preset("voice-clean", None).unwrap().load(48_000.0).unwrap()
    }

    /// A take of `seconds` of quiet noise, as `clip::record` would hand it.
    fn take(seconds: f64) -> Clip {
        let frames = (seconds * 48_000.0) as usize;
        Clip::new(
            (0..frames)
                .map(|frame| if frame % 2 == 0 { 0.01 } else { -0.01 })
                .collect(),
        )
    }

    /// Recording as `set_recording` starts it, without the microphone: its take arrives as the
    /// recording thread would send it.
    fn record(headset: &mut Headset, take: Result<Clip, Error>) {
        headset.starts += 1;
        let start = headset.starts;
        headset.begin_recording(Recording {
            stop: Arc::new(AtomicBool::new(false)),
            start,
        });
        headset.sender.send(HeadsetEvent::Recorded { start, take }).unwrap();
    }

    #[test]
    fn the_headset_starts_silent_and_needs_a_take_to_play_one() {
        let mut headset = headset();
        let state = headset.state();
        assert_eq!(state.listening, Listening::Off);
        assert!(!state.playing && !state.recording && !headset.in_use());
        assert_eq!((state.take_ms, state.output), (None, None));
        let (microphone, preset) = (microphone(), voice_clean());
        assert_eq!(
            headset.listen(Listening::Take, &microphone, &preset),
            Err("no take recorded".to_owned())
        );
        assert!(headset.listen(Listening::Unknown, &microphone, &preset).is_err());
        // Off while off: nothing to do (no device opened).
        assert_eq!(headset.listen(Listening::Off, &microphone, &preset), Ok(()));
        headset.silence();
        assert_eq!(headset.state().listening, Listening::Off);
    }

    #[test]
    fn a_take_is_kept_until_forgotten_or_replaced() {
        let mut headset = headset();
        // The take of a recording since replaced is not taken.
        record(&mut headset, Ok(take(2.0)));
        headset.recording.as_mut().unwrap().start += 1;
        assert!(!headset.handle_events(), "late: ignored");
        assert!(headset.state().recording && headset.state().take_ms.is_none());
        let (microphone, preset) = (microphone(), voice_clean());
        assert_eq!(
            headset.listen(Listening::Take, &microphone, &preset),
            Err("a take is being recorded".to_owned())
        );
        headset.recording = None;

        // Too short to be played.
        record(&mut headset, Ok(take(0.1)));
        assert!(headset.handle_events());
        let state = headset.state();
        assert_eq!(state.problem.as_deref(), Some("the take is too short"));
        assert!(!state.recording && state.take_ms.is_none());

        // Recorded: kept, silent until played; the headset holds it.
        record(&mut headset, Ok(take(2.0)));
        assert!(headset.handle_events());
        let state = headset.state();
        assert_eq!(
            (state.take_ms, state.problem, state.listening),
            (Some(2000), None, Listening::Off)
        );
        assert!(headset.in_use());

        // Another recording frees it at once.
        record(&mut headset, Ok(take(1.0)));
        assert!(headset.take.is_none(), "the take before is gone");
        assert!(headset.handle_events());
        assert_eq!(headset.state().take_ms, Some(1000));

        // Done with it: freed.
        assert!(headset.forget_take());
        assert!(headset.take.is_none() && !headset.in_use());
        assert!(!headset.forget_take(), "nothing left");
    }

    #[test]
    fn a_failed_take_says_why() {
        let mut headset = headset();
        record(
            &mut headset,
            Err(Error::NoData("the microphone sent nothing".to_owned())),
        );
        assert!(headset.handle_events());
        let problem = headset.state().problem.unwrap();
        assert!(problem.starts_with("the take could not be recorded"), "{problem}");
    }
}
