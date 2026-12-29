//! The soundboard's sounds: mixed into what the microphone sends, and played to the headset so
//! that the user hears them too.
//!
//! [`Mixer`] adds them to a block of audio. The voice's engine has one, after its whole chain:
//! the noise filter would take a sound for noise and erase it, the automatic level would turn
//! the voice down after a loud one, and the voice changer would disguise it.
//! [`BoardPlayer`] has another, on a thread of its own, for the headset.
//!
//! Real-time safety: `Mixer::apply` and `Mixer::mix` neither allocate, free, lock nor wait. A
//! sound that has ended is handed back ([`Mixer::take_ended`]) to be freed on another thread.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::worker::Worker;
use crate::{DeviceInfo, Error, Playback, SAMPLE_RATE, Stopper};

/// How many sounds play at once; one more is refused.
pub const MAX_PLAYING: usize = 8;

/// A sound starts at once (its attack is what one hears), and stops or changes volume without a
/// click.
const START_MS: f32 = 2.0;
const STOP_MS: f32 = 15.0;
/// Sounds on top of the voice, or of one another, could go past what an output takes: turned
/// down at once, then back up in `RELEASE_MS`.
const CEILING: f32 = 0.891; // -1 dBFS
const RELEASE_MS: f32 = 100.0;

/// What the headset keeps queued, as for the live voice.
const OUTPUT_BUFFER: Duration = Duration::from_millis(20);
/// How long a player that is dropped is waited for.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// A sound in memory: mono, at `SAMPLE_RATE`, 16 bits (half the memory of what is mixed, for
/// sounds that can last minutes).
pub struct Sound {
    samples: Vec<i16>,
}

impl Sound {
    /// From mono samples at `SAMPLE_RATE`.
    pub fn new(samples: &[f32]) -> Self {
        Self {
            samples: samples
                .iter()
                .map(|sample| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
                .collect(),
        }
    }

    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(SAMPLE_RATE))
    }
}

/// A sound to start. Its `number` is the caller's: another one each time a sound starts.
pub struct Play {
    pub number: u64,
    pub sound: Arc<Sound>,
    /// 1 = as it is.
    pub gain: f32,
    pub looped: bool,
}

/// A change made on another thread than the audio one.
pub enum BoardCommand {
    Play(Play),
    Stop(u64),
    StopAll,
    SetGain(u64, f32),
}

/// A sound that no longer plays: to its end, stopped, or refused because `MAX_PLAYING` others
/// played. To be dropped off the audio thread.
pub struct Ended {
    pub number: u64,
    _sound: Arc<Sound>,
}

struct Playing {
    play: Play,
    position: usize,
    gain: f32,
    /// What `gain` moves to, by `step` per sample.
    target: f32,
    step: f32,
    stopping: bool,
}

impl Playing {
    fn new(play: Play) -> Self {
        let mut playing = Self {
            position: 0,
            gain: 0.0,
            target: 0.0,
            step: 0.0,
            stopping: false,
            play,
        };
        playing.move_to(playing.play.gain, START_MS);
        playing
    }

    fn move_to(&mut self, target: f32, ms: f32) {
        self.target = target.max(0.0);
        self.step = (self.target - self.gain).abs() / samples_in(ms);
    }

    fn stop(&mut self) {
        self.stopping = true;
        self.move_to(0.0, STOP_MS);
    }

    /// Adds the sound to `out`; `false`: it has ended.
    fn mix(&mut self, out: &mut [f32]) -> bool {
        let samples = &self.play.sound.samples;
        for sample in out {
            if self.position >= samples.len() {
                if !self.play.looped || samples.is_empty() {
                    return false;
                }
                self.position = 0;
            }
            if self.gain < self.target {
                self.gain = (self.gain + self.step).min(self.target);
            } else if self.gain > self.target {
                self.gain = (self.gain - self.step).max(self.target);
            } else if self.stopping {
                return false;
            }
            *sample += f32::from(samples[self.position]) * (1.0 / 32768.0) * self.gain;
            self.position += 1;
        }
        true
    }
}

/// Adds the sounds that play to blocks of mono audio at `SAMPLE_RATE`.
pub struct Mixer {
    playing: [Option<Playing>; MAX_PLAYING],
    ended: Vec<Ended>,
    /// What keeps the sum under the ceiling.
    limit: f32,
    release: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            playing: std::array::from_fn(|_| None),
            ended: Vec::with_capacity(4 * MAX_PLAYING),
            limit: 1.0,
            release: 1.0 - (-1.0 / samples_in(RELEASE_MS)).exp(),
        }
    }
}

impl Mixer {
    pub fn apply(&mut self, command: BoardCommand) {
        match command {
            BoardCommand::Play(play) => match self.playing.iter_mut().find(|slot| slot.is_none()) {
                Some(slot) => *slot = Some(Playing::new(play)),
                None => self.ended.push(Ended {
                    number: play.number,
                    _sound: play.sound,
                }),
            },
            BoardCommand::Stop(number) => {
                if let Some(playing) = self.find(number) {
                    playing.stop();
                }
            }
            BoardCommand::StopAll => self.playing.iter_mut().flatten().for_each(Playing::stop),
            BoardCommand::SetGain(number, gain) => {
                if let Some(playing) = self.find(number).filter(|playing| !playing.stopping) {
                    playing.move_to(gain, STOP_MS);
                }
            }
        }
    }

    fn find(&mut self, number: u64) -> Option<&mut Playing> {
        self.playing
            .iter_mut()
            .flatten()
            .find(|playing| playing.play.number == number)
    }

    pub fn is_silent(&self) -> bool {
        self.playing.iter().all(Option::is_none)
    }

    /// Adds the sounds to `out`. Without any, `out` is left exactly as it is.
    pub fn mix(&mut self, out: &mut [f32]) {
        if self.is_silent() && self.limit == 1.0 {
            return;
        }
        for slot in &mut self.playing {
            if slot.as_mut().is_some_and(|playing| !playing.mix(out)) {
                self.ended.extend(slot.take().map(ended));
            }
        }
        for sample in out {
            let allowed = CEILING / sample.abs().max(CEILING);
            self.limit += (1.0 - self.limit) * self.release;
            self.limit = self.limit.min(allowed);
            *sample *= self.limit;
        }
        if self.limit > 0.9999 {
            self.limit = 1.0;
        }
    }

    pub fn take_ended(&mut self) -> Option<Ended> {
        self.ended.pop()
    }

    /// Takes back what could not be handed over: asked for again later.
    pub fn keep_ended(&mut self, ended: Ended) {
        self.ended.push(ended);
    }

    /// Stops everything at once, while nothing is heard.
    pub fn clear(&mut self) {
        for slot in &mut self.playing {
            self.ended.extend(slot.take().map(ended));
        }
        self.limit = 1.0;
    }
}

fn ended(playing: Playing) -> Ended {
    Ended {
        number: playing.play.number,
        _sound: playing.play.sound,
    }
}

fn samples_in(ms: f32) -> f32 {
    ms * 0.001 * SAMPLE_RATE as f32
}

/// What a [`BoardPlayer`] tells its owner, from its own thread.
#[derive(Debug)]
pub enum BoardEvent {
    /// The sound with this number no longer plays.
    Ended(u64),
    /// Nothing has played for a second: the player can be dropped, which closes the output.
    Idle,
    /// The output could not be opened, or failed (unplugged: `Error::DeviceLost`). The player
    /// is silent from then on; drop it.
    Failed(Error),
}

/// Plays sounds to an output, in shared mode, on a thread of its own. Stopped when dropped
/// (waited for a second at most).
pub struct BoardPlayer {
    commands: Sender<BoardCommand>,
    stop: Arc<Mutex<Stop>>,
    thread: Option<Worker<()>>,
}

/// A stop asked for before the output is open stops the thread as soon as it opens it.
#[derive(Default)]
struct Stop {
    asked: bool,
    stopper: Option<Stopper>,
}

impl BoardPlayer {
    /// The output opens on the player's thread, which reports to `on_event`: it must return
    /// quickly and not wait, as it is called between two blocks of audio.
    pub fn start(output: &DeviceInfo, on_event: impl FnMut(BoardEvent) + Send + 'static) -> Result<Self, Error> {
        let channels: u16 = if output.mix_format.is_some_and(|format| format.channels == 1) {
            1
        } else {
            2
        };
        let (commands, receiver) = mpsc::channel();
        let stop = Arc::new(Mutex::new(Stop::default()));
        let (id, stopping) = (output.id.clone(), Arc::clone(&stop));
        let thread = Worker::spawn("soundboard", move || {
            let mut on_event = on_event;
            if let Err(error) = play(&id, channels, &receiver, &stopping, &mut on_event)
                && !stopping.lock().unwrap_or_else(PoisonError::into_inner).asked
            {
                on_event(BoardEvent::Failed(error));
            }
        })?;
        Ok(Self {
            commands,
            stop,
            thread: Some(thread),
        })
    }

    pub fn send(&self, command: BoardCommand) {
        let _ = self.commands.send(command);
    }
}

impl Drop for BoardPlayer {
    fn drop(&mut self) {
        {
            let mut stop = self.stop.lock().unwrap_or_else(PoisonError::into_inner);
            stop.asked = true;
            if let Some(stopper) = &stop.stopper {
                stopper.stop();
            }
        }
        if let Some(thread) = self.thread.take() {
            // Normally a few milliseconds; a device that hangs must not freeze the caller.
            let _ = thread.wait(STOP_WAIT);
        }
    }
}

fn play(
    output_id: &str,
    channels: u16,
    commands: &Receiver<BoardCommand>,
    stop: &Mutex<Stop>,
    on_event: &mut impl FnMut(BoardEvent),
) -> Result<(), Error> {
    let mut playback = Playback::open(output_id, channels, SAMPLE_RATE, OUTPUT_BUFFER)?;
    {
        let mut stop = stop.lock().unwrap_or_else(PoisonError::into_inner);
        if stop.asked {
            return Ok(());
        }
        stop.stopper = Some(playback.stopper());
    }
    let channels = usize::from(channels);
    let mut mixer = Mixer::default();
    // Sized once: an output asks for its buffer at most, far less than a second.
    let mut mono: Vec<f32> = Vec::with_capacity(SAMPLE_RATE as usize);
    let mut idle_frames = 0;
    playback.run(|out, _| {
        while let Ok(command) = commands.try_recv() {
            mixer.apply(command);
            idle_frames = 0;
        }
        mono.clear();
        mono.resize((out.len() / channels).min(mono.capacity()), 0.0);
        mixer.mix(&mut mono);
        for (frame, &sample) in out.chunks_exact_mut(channels).zip(&mono) {
            frame.fill(sample);
        }
        while let Some(ended) = mixer.take_ended() {
            on_event(BoardEvent::Ended(ended.number));
        }
        if mixer.is_silent() {
            let before = idle_frames;
            idle_frames += mono.len();
            if before < SAMPLE_RATE as usize && idle_frames >= SAMPLE_RATE as usize {
                on_event(BoardEvent::Idle);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(level: f32, samples: usize) -> Arc<Sound> {
        Arc::new(Sound::new(&vec![level; samples]))
    }

    fn start(number: u64, sound: &Arc<Sound>, looped: bool) -> BoardCommand {
        BoardCommand::Play(Play {
            number,
            sound: Arc::clone(sound),
            gain: 1.0,
            looped,
        })
    }

    fn mixed(mixer: &mut Mixer, input: f32, blocks: usize) -> Vec<f32> {
        let mut heard = Vec::new();
        for _ in 0..blocks {
            let mut block = [input; 480];
            mixer.mix(&mut block);
            heard.extend(block);
        }
        heard
    }

    #[test]
    fn the_voice_is_untouched_while_nothing_plays() {
        let mut mixer = Mixer::default();
        assert!(mixed(&mut mixer, 1.5, 3).iter().all(|&sample| sample == 1.5));
    }

    #[test]
    fn a_sound_is_added_to_the_voice_then_handed_back() {
        let mut mixer = Mixer::default();
        mixer.apply(start(7, &sound(0.25, 1000), false));
        let heard = mixed(&mut mixer, 0.5, 3);
        assert!(heard[0] < 0.51, "it starts without a click");
        assert!((heard[500] - 0.75).abs() < 0.001, "{}", heard[500]);
        assert!((heard[1001] - 0.5).abs() < 0.001, "{}", heard[1001]);
        assert_eq!(mixer.take_ended().map(|ended| ended.number), Some(7));
        assert!(mixer.take_ended().is_none() && mixer.is_silent());
    }

    #[test]
    fn a_looped_sound_plays_until_it_is_stopped_without_a_click() {
        let mut mixer = Mixer::default();
        mixer.apply(start(1, &sound(0.5, 100), true));
        assert!((mixed(&mut mixer, 0.0, 10)[4799] - 0.5).abs() < 0.001);
        mixer.apply(BoardCommand::Stop(2));
        assert!(!mixer.is_silent());
        mixer.apply(BoardCommand::Stop(1));
        let end = mixed(&mut mixer, 0.0, 3);
        assert!(end.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.01));
        assert!(mixer.is_silent());
        assert_eq!(*end.last().unwrap(), 0.0);
    }

    #[test]
    fn sounds_together_never_go_past_the_ceiling() {
        let mut mixer = Mixer::default();
        for number in 0..5 {
            mixer.apply(start(number, &sound(0.8, 4800), false));
        }
        let heard = mixed(&mut mixer, 0.5, 10);
        assert!(heard.iter().all(|sample| sample.abs() <= CEILING + 1e-4));
        // The voice is back to itself afterwards.
        assert!((*mixed(&mut mixer, 0.5, 120).last().unwrap() - 0.5).abs() < 1e-3);
    }

    #[test]
    fn one_sound_too_many_is_refused() {
        let mut mixer = Mixer::default();
        let sound = sound(0.1, 4800);
        for number in 0..=MAX_PLAYING as u64 {
            mixer.apply(start(number, &sound, false));
        }
        assert_eq!(mixer.take_ended().map(|ended| ended.number), Some(MAX_PLAYING as u64));
        mixer.apply(BoardCommand::StopAll);
        mixed(&mut mixer, 0.0, 3);
        assert_eq!(std::iter::from_fn(|| mixer.take_ended()).count(), MAX_PLAYING);
        assert_eq!(Arc::strong_count(&sound), 1);
    }

    #[test]
    fn the_volume_moves_while_it_plays() {
        let mut mixer = Mixer::default();
        mixer.apply(start(1, &sound(0.4, 48_000), false));
        mixed(&mut mixer, 0.0, 2);
        mixer.apply(BoardCommand::SetGain(1, 0.5));
        assert!((*mixed(&mut mixer, 0.0, 3).last().unwrap() - 0.2).abs() < 0.001);
        mixer.clear();
        assert!(mixer.is_silent() && mixer.take_ended().is_some());
    }

    #[test]
    fn an_empty_looped_sound_ends() {
        let mut mixer = Mixer::default();
        mixer.apply(start(1, &sound(0.4, 0), true));
        mixed(&mut mixer, 0.0, 1);
        assert!(mixer.is_silent());
    }
}
