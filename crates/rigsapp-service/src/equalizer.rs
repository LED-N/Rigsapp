//! The equalizer of the headphones: what the user chose, kept in the audio settings, and the
//! detour that plays it (`rigsapp_audio::equalizer`). Without Win32: `tray.rs` passes on its news.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_audio::equalizer::{BANDS, Bands, Equalizer, EqualizerEvent, detours, plays_again_elsewhere};
use rigsapp_audio::settings::{EqualizerChoice, MutedOutput, Settings};
use rigsapp_audio::{DeviceInfo, Volume, list_devices, set_device_muted, set_device_volume};
use rigsapp_ipc::{EqualizerState, SoundOutput};

use crate::app::{Wake, update_settings};
use crate::log;

pub struct Headphones {
    choice: Option<EqualizerChoice>,
    running: Option<Equalizer>,
    /// Counts the starts: nothing from an equalizer since replaced is taken.
    starts: u64,
    sender: Sender<(u64, EqualizerEvent)>,
    events: Receiver<(u64, EqualizerEvent)>,
    wake: Wake,
    /// What it last said; `None`: starting, or off.
    said: Option<EqualizerEvent>,
}

impl Headphones {
    /// Plays again what the user left on.
    pub fn start(wake: Wake) -> Self {
        let settings = Settings::path()
            .and_then(|path| Settings::load(&path).ok())
            .unwrap_or_default();
        let mut this = Self::new(settings.equalizer, wake);
        if this.is_on() {
            let _ = this.play(false);
        }
        if this.running.is_none()
            && let Some(output) = settings.muted_output
        {
            this.unmute(&output);
        }
        this
    }

    /// Killed, the last service left this output muted, and Windows may still play into it.
    /// Playing again, the equalizer sees to it itself (`play`): unmuted now, speakers would be
    /// heard until then.
    fn unmute(&mut self, output: &MutedOutput) {
        let before = volume_of(output);
        let given = match &self.choice {
            // It says so itself once done (`EqualizerEvent::Unmuted`).
            Some(choice) if choice.through_id == output.id => {
                Equalizer::give_back(choice.headphones(), choice.through(), before, self.report())
            }
            _ => set_device_volume(&output.id, before.level)
                .and_then(|()| set_device_muted(&output.id, before.muted))
                .map(|()| remember(None)),
        };
        match given {
            Ok(()) => log::line("Equalizer: giving back the output the last service had left muted."),
            // Unplugged: at the next start.
            Err(error) => log::line(format_args!("Equalizer: an output is still muted: {error}")),
        }
    }

    /// What an equalizer started now calls with its news.
    fn report(&self) -> impl FnMut(EqualizerEvent) + Send + 'static {
        let (start, sender, wake) = (self.starts, self.sender.clone(), Arc::clone(&self.wake));
        move |event| {
            if sender.send((start, event)).is_ok() {
                wake();
            }
        }
    }

    fn new(choice: Option<EqualizerChoice>, wake: Wake) -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            choice,
            running: None,
            starts: 0,
            sender,
            events,
            wake,
            said: None,
        }
    }

    fn is_on(&self) -> bool {
        self.choice.as_ref().is_some_and(|choice| choice.on)
    }

    fn play(&mut self, by_user: bool) -> Result<(), String> {
        // Stopped first: two would take each other's sound.
        self.running = None;
        self.handle_events();
        self.said = None;
        self.starts += 1;
        let Some(choice) = &self.choice else { return Ok(()) };
        // Killed, or the output unplugged: still muted.
        let left = Settings::path()
            .and_then(|path| Settings::load(&path).ok())
            .and_then(|settings| settings.muted_output)
            .filter(|output| output.id == choice.through_id)
            .map(|output| volume_of(&output));
        // Chosen in an older version, which offered these.
        if plays_again_elsewhere(&choice.through_name) {
            let error = "the sound cannot go through this output: it would be heard twice".to_owned();
            log::line(format_args!("Equalizer: not through {}: {error}", choice.through_name));
            if let Some(before) = left {
                let _ = Equalizer::give_back(choice.headphones(), choice.through(), before, self.report());
            }
            self.said = Some(EqualizerEvent::Failed(error.clone()));
            return Err(error);
        }
        let started = Equalizer::start(
            choice.headphones(),
            choice.through(),
            Bands(choice.bands).clamped(),
            by_user,
            left,
            self.report(),
        );
        match started {
            Ok(running) => {
                log::line(format_args!(
                    "Equalizer: on for {}, through {}.",
                    choice.headphones_name, choice.through_name
                ));
                self.running = Some(running);
                Ok(())
            }
            Err(error) => {
                log::line(format_args!("Equalizer: cannot start: {error}"));
                self.said = Some(EqualizerEvent::Failed(error.to_string()));
                Err(error.to_string())
            }
        }
    }

    /// `headphones` and `through`: endpoint IDs, as they were when empty.
    pub fn set(&mut self, on: bool, headphones: &str, through: &str, bands: &[i8]) -> Result<(), String> {
        let devices = list_devices().unwrap_or_default();
        self.choose(&devices, on, headphones, through, bands)
    }

    fn choose(
        &mut self,
        devices: &[DeviceInfo],
        on: bool,
        headphones: &str,
        through: &str,
        bands: &[i8],
    ) -> Result<(), String> {
        let bands: [i8; BANDS] = bands
            .try_into()
            .map_err(|_| format!("the equalizer has {BANDS} bands"))?;
        let bands = Bands(bands).clamped().0;
        let before = self.choice.clone();
        let find = |id: &str, kept: Option<DeviceInfo>| {
            match devices.iter().find(|device| device.id == id) {
                Some(device) => Ok(device.clone()),
                // Unplugged now, or not said.
                None => kept
                    .filter(|kept| id.is_empty() || kept.id == id)
                    .ok_or_else(|| "this output is not plugged in".to_owned()),
            }
        };
        let headphones = find(headphones, before.as_ref().map(EqualizerChoice::headphones))?;
        let through = find(through, before.as_ref().map(EqualizerChoice::through))?;
        let there = devices.iter().any(|device| device.id == through.id);
        if on && there && !detours(devices, &headphones.id).iter().any(|way| way.id == through.id) {
            return Err("the sound cannot go through this output".to_owned());
        }
        let choice = EqualizerChoice {
            on,
            headphones_name: headphones.name,
            headphones_id: headphones.id,
            through_name: through.name,
            through_id: through.id,
            bands,
        };
        if before.as_ref() != Some(&choice) {
            self.save(&choice);
        }
        let same_way = before.as_ref().is_some_and(|before| {
            before.headphones_id == choice.headphones_id && before.through_id == choice.through_id
        });
        self.choice = Some(choice);
        if !on {
            if self.running.take().is_some() {
                log::line("Equalizer: off.");
            }
            self.said = None;
            return Ok(());
        }
        match &self.running {
            Some(running) if same_way => {
                running.set_bands(Bands(bands));
                Ok(())
            }
            _ => self.play(true),
        }
    }

    /// The bands heard now, every one at 0 when it is off; `None`: never set up.
    pub fn bands(&self) -> Option<[i8; BANDS]> {
        let choice = self.choice.as_ref()?;
        Some(if choice.on { choice.bands } else { [0; BANDS] })
    }

    /// The bands a profile wants, without what the user chose being forgotten: every one at 0
    /// turns it off. It needs to have been set up once.
    pub fn set_for_now(&mut self, bands: [i8; BANDS]) -> Result<(), String> {
        let chosen = Settings::path()
            .and_then(|path| Settings::load(&path).ok())
            .and_then(|settings| settings.equalizer);
        self.choose_for_now(bands, chosen)
    }

    /// The bands of a profile the user chose, kept as if set in the window.
    pub fn keep_bands(&mut self, bands: [i8; BANDS]) -> Result<(), String> {
        if bands != [0; BANDS] {
            return self.set(true, "", "", &bands);
        }
        // Off, the user's own bands stay for when it is on again.
        let bands = (self.choice.as_ref()).map(|choice| choice.bands);
        bands.map_or(Ok(()), |bands| self.set(false, "", "", &bands))
    }

    fn choose_for_now(&mut self, bands: [i8; BANDS], chosen: Option<EqualizerChoice>) -> Result<(), String> {
        let choice = (self.choice.as_mut()).ok_or_else(|| "the equalizer was never set up".to_owned())?;
        if bands == [0; BANDS] {
            choice.on = false;
            // Shown again when the user turns it back on.
            if let Some(chosen) = chosen {
                choice.bands = chosen.bands;
            }
            self.running = None;
            self.said = None;
            return Ok(());
        }
        choice.bands = Bands(bands).clamped().0;
        choice.on = true;
        match &self.running {
            Some(running) => {
                running.set_bands(Bands(choice.bands));
                Ok(())
            }
            None => self.play(false),
        }
    }

    fn save(&self, choice: &EqualizerChoice) {
        // Not saved, it still plays until the service stops.
        if let Err(error) = update_settings(|settings| settings.equalizer = Some(choice.clone())) {
            log::line(format_args!("Equalizer: not remembered: {error}"));
        }
    }

    /// Reads what the equalizer said. Whether something shown changed.
    pub fn handle_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok((start, event)) = self.events.try_recv() {
            // Those of an equalizer since stopped count too: it gives the output back as it stops.
            match event {
                EqualizerEvent::Muted(id, before) => {
                    remember(Some(MutedOutput {
                        id,
                        level: before.level,
                        muted: before.muted,
                    }));
                    continue;
                }
                EqualizerEvent::Unmuted => {
                    remember(None);
                    continue;
                }
                _ => {}
            }
            if start == self.starts && self.is_on() {
                self.heard(event);
                changed = true;
            }
        }
        changed
    }

    fn heard(&mut self, event: EqualizerEvent) {
        if self.said.as_ref() == Some(&event) {
            return;
        }
        match &event {
            EqualizerEvent::Playing { alone: true } => log::line("Equalizer: playing, the other output muted."),
            EqualizerEvent::Playing { alone: false } => {
                log::line("Equalizer: playing. Muted, the other output could not be listened to: it plays too.");
            }
            // Taken before.
            EqualizerEvent::Muted(..) | EqualizerEvent::Unmuted => return,
            EqualizerEvent::Waiting(name) => log::line(format_args!("Equalizer: waiting for {name}.")),
            EqualizerEvent::Failed(error) => log::line(format_args!("Equalizer: cannot play: {error}")),
            EqualizerEvent::Left => {
                log::line("Equalizer: off, another output was chosen in Windows.");
                self.running = None;
                if let Some(mut choice) = self.choice.clone() {
                    choice.on = false;
                    self.save(&choice);
                    self.choice = Some(choice);
                }
            }
        }
        self.said = Some(event);
    }

    pub fn state(&self) -> EqualizerState {
        let Some(choice) = &self.choice else {
            return EqualizerState::default();
        };
        let mut state = EqualizerState {
            on: choice.on,
            bands: choice.bands.to_vec(),
            headphones: Some(SoundOutput {
                id: choice.headphones_id.clone(),
                name: choice.headphones_name.clone(),
            }),
            through: Some(SoundOutput {
                id: choice.through_id.clone(),
                name: choice.through_name.clone(),
            }),
            ..EqualizerState::default()
        };
        match &self.said {
            Some(EqualizerEvent::Playing { alone }) => {
                state.playing = choice.on;
                state.alone = *alone;
            }
            Some(EqualizerEvent::Waiting(name)) => state.waiting = Some(name.clone()),
            Some(EqualizerEvent::Left) => state.left = true,
            Some(EqualizerEvent::Failed(error)) => state.problem = Some(error.clone()),
            Some(EqualizerEvent::Muted(..) | EqualizerEvent::Unmuted) | None => {}
        }
        state
    }
}

impl Drop for Headphones {
    fn drop(&mut self) {
        self.running = None;
        self.handle_events();
    }
}

fn remember(output: Option<MutedOutput>) {
    if let Err(error) = update_settings(|settings| settings.muted_output = output) {
        log::line(format_args!("Equalizer: the muted output is not remembered: {error}"));
    }
}

fn volume_of(output: &MutedOutput) -> Volume {
    Volume {
        level: output.level,
        muted: output.muted,
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_audio::Direction;

    use super::*;

    fn output(id: &str, name: &str) -> DeviceInfo {
        DeviceInfo::known(Direction::Render, id, name)
    }

    fn choice(on: bool) -> EqualizerChoice {
        EqualizerChoice {
            on,
            headphones_name: "Speakers (Headset)".to_owned(),
            headphones_id: "h".to_owned(),
            through_name: "Screen (HDMI)".to_owned(),
            through_id: "s".to_owned(),
            bands: [0; BANDS],
        }
    }

    #[test]
    fn it_says_what_it_does_and_forgets_an_old_one() {
        let mut headphones = Headphones::new(Some(choice(true)), Arc::new(|| {}));
        headphones.starts = 2;
        let say = |headphones: &mut Headphones, start, event| {
            headphones.sender.send((start, event)).unwrap();
            headphones.handle_events()
        };
        assert!(!say(&mut headphones, 1, EqualizerEvent::Failed("old".to_owned())));
        assert!(say(&mut headphones, 2, EqualizerEvent::Playing { alone: true }));
        assert!(headphones.state().playing && headphones.state().alone);
        assert!(say(&mut headphones, 2, EqualizerEvent::Waiting("Headset".to_owned())));
        let state = headphones.state();
        assert_eq!((state.playing, state.waiting.as_deref()), (false, Some("Headset")));
        // The user chose another output in Windows: off, and it says so.
        assert!(say(&mut headphones, 2, EqualizerEvent::Left));
        let state = headphones.state();
        assert_eq!((state.on, state.left), (false, true));
    }

    #[test]
    fn a_wrong_choice_changes_nothing() {
        let devices = [output("h", "Speakers (Headset)"), output("s", "Screen (HDMI)")];
        let mut headphones = Headphones::new(None, Arc::new(|| {}));
        assert!(headphones.choose(&devices, true, "h", "s", &[0; 3]).is_err());
        assert!(headphones.choose(&devices, true, "h", "gone", &[0; BANDS]).is_err());
        assert!(headphones.choose(&devices, true, "h", "h", &[0; BANDS]).is_err());
        assert_eq!(headphones.state(), EqualizerState::default());
        // Unplugged, the ones chosen before are kept.
        let mut headphones = Headphones::new(Some(choice(false)), Arc::new(|| {}));
        headphones.choose(&[], false, "", "", &[3; BANDS]).unwrap();
        assert_eq!(headphones.state().bands, [3; BANDS]);
        assert_eq!(headphones.state().headphones.unwrap().id, "h");
    }

    #[test]
    fn an_output_that_plays_in_the_headphones_itself_is_refused_even_when_kept() {
        let kept = EqualizerChoice {
            through_name: "Speakers (NVIDIA Broadcast)".to_owned(),
            ..choice(true)
        };
        let mut headphones = Headphones::new(Some(kept), Arc::new(|| {}));
        assert!(headphones.play(false).is_err());
        assert!(headphones.running.is_none());
        assert!(
            headphones
                .state()
                .problem
                .is_some_and(|problem| problem.contains("heard twice"))
        );
    }
}
