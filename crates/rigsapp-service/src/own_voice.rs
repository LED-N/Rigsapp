//! "Hear my own voice": the microphone, untouched, softly in the headphones for as long as the
//! user wants it, whatever the microphone (a headset's own sidetone only covers the microphone
//! plugged into it). The delay is what makes it pleasant or not: no effect runs on it (the
//! noise suppressor alone would add 20 ms) unless the user put on another voice, and its stream keeps as little audio queued as the
//! devices allow (`VoiceConfig::low_delay`).
//!
//! Without Win32: `app.rs` says when it plays (the microphone on, and not already heard live
//! from the microphone page).

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_audio::DeviceInfo;
use rigsapp_audio::dsp::{DisguiseSettings, GainSettings};
use rigsapp_audio::preset::{EffectSettings, Preset};
use rigsapp_audio::settings::{MAX_OWN_VOICE_VOLUME, MIN_OWN_VOICE_VOLUME};
use rigsapp_audio::voice::{Glitch, PresetChoice, Voice, VoiceConfig, VoiceEvent};
use rigsapp_ipc::protocol;

use crate::app::{Wake, waiting_text};
use crate::log;

/// Gain at full volume: a microphone's voice, untouched, is quiet.
const LOUDEST_DB: f32 = 12.0;
const QUIETEST_DB: f32 = -40.0;

struct Playing {
    voice: Voice,
    start: u64,
    microphone: DeviceInfo,
    output: DeviceInfo,
    preset: Preset,
    /// The streams run.
    heard: bool,
}

pub struct OwnVoice {
    playing: Option<Playing>,
    problem: Option<String>,
    /// Counts the starts: nothing from a voice since replaced is taken.
    starts: u64,
    sender: Sender<(u64, VoiceEvent)>,
    events: Receiver<(u64, VoiceEvent)>,
    wake: Wake,
}

impl OwnVoice {
    pub fn new(wake: Wake) -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            playing: None,
            problem: None,
            starts: 0,
            sender,
            events,
            wake,
        }
    }

    pub fn stop(&mut self) {
        self.problem = None;
        if self.playing.take().is_some() {
            log::line("Own voice: stopped.");
        }
    }

    /// Plays `microphone` to `output` through `preset` ([`untouched`] or [`changed`]) from now
    /// on; what already plays only changes where it differs.
    pub fn play(&mut self, microphone: &DeviceInfo, output: &DeviceInfo, preset: Preset) {
        if let Some(playing) = &mut self.playing
            && playing.output.id == output.id
        {
            if playing.microphone.id != microphone.id {
                playing.voice.set_microphone(microphone.clone());
                playing.microphone = microphone.clone();
                playing.heard = false;
            }
            if playing.preset != preset {
                playing.voice.set_disguise(preset.disguise.clone());
                playing.voice.apply_preset(preset.clone());
                playing.preset = preset;
            }
            return;
        }
        // Stopped first: never two at once in the headphones.
        self.playing = None;
        self.problem = None;
        self.starts += 1;
        let start = self.starts;
        let config = VoiceConfig {
            microphone: microphone.clone(),
            output: output.clone(),
            preset: PresetChoice::Given(preset.clone()),
            disguise: preset.disguise.clone(),
            watch_players: false,
            exclusive_output: false,
            low_delay: true,
            on: true,
            levels_wanted: None,
        };
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        let started = Voice::start(config, move |event| {
            // Nothing wakes the tray while all goes well.
            if matches!(
                event,
                VoiceEvent::Meter(_) | VoiceEvent::Levels(_) | VoiceEvent::AutoGain { .. }
            ) {
                return;
            }
            if sender.send((start, event)).is_ok() {
                wake();
            }
        });
        match started {
            Ok((voice, _setup)) => {
                self.playing = Some(Playing {
                    voice,
                    start,
                    microphone: microphone.clone(),
                    output: output.clone(),
                    preset,
                    heard: false,
                });
            }
            Err(error) => self.fail(error.to_string()),
        }
    }

    /// Cannot play: why.
    pub fn fail(&mut self, problem: String) {
        log::line(format_args!("Own voice: cannot play: {problem}"));
        self.playing = None;
        self.problem = Some(problem);
    }

    /// Reads what the voice reported. Whether something shown changed.
    pub fn handle_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok((start, event)) = self.events.try_recv() {
            changed |= self.handle(start, event);
        }
        changed
    }

    fn handle(&mut self, start: u64, event: VoiceEvent) -> bool {
        let Some(playing) = self.playing.as_mut().filter(|playing| playing.start == start) else {
            return false;
        };
        match event {
            VoiceEvent::Started {
                input_name,
                output_name,
                ..
            } => {
                log::line(format_args!("Own voice: {input_name} → {output_name}."));
                playing.heard = true;
                self.problem = None;
            }
            VoiceEvent::Waiting(waiting) => {
                playing.heard = false;
                let problem = waiting_text(&waiting);
                log::line(format_args!("Own voice: {problem}."));
                self.problem = Some(problem);
            }
            VoiceEvent::Reopening(_) | VoiceEvent::Off => playing.heard = false,
            VoiceEvent::Glitch {
                kind: Glitch::OutputShort,
                new,
                total,
            } => {
                log::line(format_args!("Own voice: the output ran short ({new}, {total} in all)."));
                return false;
            }
            _ => return false,
        }
        true
    }

    /// For the local channel. `on` and `volume`: the user's choice, whether it plays or not.
    pub fn state(&self, on: bool, volume: u8) -> protocol::OwnVoice {
        protocol::OwnVoice {
            on,
            volume,
            playing: self.playing.as_ref().is_some_and(|playing| playing.heard),
            problem: self.problem.clone(),
        }
    }
}

/// The voice as the others hear it, `preset` and the voice put on over it, at its volume: its
/// delay is longer, but the voices are made for a clean and level microphone. Without the voice
/// isolation, whose 40 ms more would be heard as an echo of one's own words, for a keyboard that the
/// user hears anyway.
pub fn changed(mut preset: Preset, disguise: DisguiseSettings, volume: u8) -> Preset {
    preset
        .effects
        .retain(|effect| !matches!(effect, EffectSettings::Isolate(_)));
    preset.effects.extend(untouched(volume).effects);
    preset.disguise = Some(disguise);
    preset
}

/// The microphone untouched, but for its volume.
pub fn untouched(volume: u8) -> Preset {
    Preset {
        description: String::new(),
        effects: vec![EffectSettings::Gain(GainSettings {
            enabled: true,
            gain_db: gain_db(volume),
        })],
        disguise: None,
    }
}

/// Half of the slider: the microphone as it is. The ear hears ratios: a square law spreads
/// them evenly enough along the slider.
fn gain_db(volume: u8) -> f32 {
    let volume = volume.clamp(MIN_OWN_VOICE_VOLUME, MAX_OWN_VOICE_VOLUME);
    (40.0 * (f32::from(volume) / f32::from(MAX_OWN_VOICE_VOLUME)).log10() + LOUDEST_DB).max(QUIETEST_DB)
}

#[cfg(test)]
mod tests {
    use rigsapp_audio::voice::Waiting;

    use super::*;

    #[test]
    fn the_volume_goes_from_barely_heard_to_louder_than_the_microphone() {
        assert_eq!(gain_db(100), LOUDEST_DB);
        assert!(gain_db(50).abs() < 0.1, "{}", gain_db(50));
        assert_eq!(gain_db(0), gain_db(MIN_OWN_VOICE_VOLUME));
        for volume in 0..=100 {
            assert!(gain_db(volume) >= QUIETEST_DB);
            assert!(volume == 0 || gain_db(volume) >= gain_db(volume - 1));
            untouched(volume).validate(48_000.0).unwrap();
        }
    }

    #[test]
    fn a_changed_voice_is_not_later_for_the_voice_isolation() {
        let preset = rigsapp_audio::preset::find_preset("voice-clean", None)
            .unwrap()
            .load(48_000.0)
            .unwrap();
        let kinds = |preset: &Preset| preset.effects.iter().map(EffectSettings::kind).collect::<Vec<_>>();
        assert!(kinds(&preset).contains(&"isolate"));
        let disguise = DisguiseSettings::new("robot");
        let changed = changed(preset.clone(), disguise, 50);
        let mut wanted = kinds(&preset);
        wanted.retain(|kind| *kind != "isolate");
        wanted.push("gain");
        assert_eq!(kinds(&changed), wanted);
    }

    #[test]
    fn news_of_a_voice_since_stopped_is_ignored() {
        let mut own = OwnVoice::new(Arc::new(|| {}));
        own.sender
            .send((1, VoiceEvent::Waiting(Waiting::Gone(vec!["Yeti".to_owned()]))))
            .unwrap();
        assert!(!own.handle_events());
        assert_eq!(
            own.state(true, 40),
            protocol::OwnVoice {
                on: true,
                volume: 40,
                playing: false,
                problem: None,
            }
        );
        own.fail("no headphones".to_owned());
        assert_eq!(own.state(true, 40).problem.as_deref(), Some("no headphones"));
        own.stop();
        assert_eq!(own.state(false, 40).problem, None);
    }
}
