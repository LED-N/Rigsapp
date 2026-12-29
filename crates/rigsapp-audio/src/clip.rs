use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::chain::{Chain, learn};
use crate::level::to_dbfs;
use crate::live::{Engine, EngineCommand, Retired};
use crate::preset::Preset;
use crate::worker::Worker;
use crate::{Capture, DeviceInfo, Error, Playback, SAMPLE_RATE, Stopper};

/// The longest take.
pub const MAX_CLIP: Duration = Duration::from_secs(10);
/// Faded in and out at both ends: no click where the loop starts again.
const FADE_MS: f64 = 10.0;
/// Silence between two plays of the take, so that its start is heard as a start.
const GAP_MS: f64 = 400.0;
/// What the output keeps queued, as for the live voice.
const OUTPUT_BUFFER: Duration = Duration::from_millis(20);
/// How long a player that is dropped is waited for.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// A take: mono, at `SAMPLE_RATE`, `MAX_CLIP` at most.
pub struct Clip {
    samples: Vec<f32>,
}

impl Clip {
    /// A take from mono samples at `SAMPLE_RATE` (cut at `MAX_CLIP`), faded in and out.
    pub fn new(mut samples: Vec<f32>) -> Self {
        samples.truncate(frames_in(MAX_CLIP));
        let fade = frames_in_ms(FADE_MS).min(samples.len() / 2);
        let last = samples.len().saturating_sub(1);
        for index in 0..fade {
            let gain = index as f32 / fade as f32;
            samples[index] *= gain;
            samples[last - index] *= gain;
        }
        Self { samples }
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(SAMPLE_RATE))
    }

    /// The loudest sample: a take where nothing was heard (a muted microphone) is far below
    /// a voice.
    pub fn peak_dbfs(&self) -> f32 {
        to_dbfs(self.samples.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs())))
    }
}

/// Records `microphone` on the calling thread (the stream is opened on it), for `max` (at most
/// `MAX_CLIP`) or until `stop` is set, which is looked at with each packet (every 10 ms or
/// so). Shared mode: the microphone can be in use meanwhile, by Rigsapp's voice too.
pub fn record(microphone: &DeviceInfo, max: Duration, stop: &AtomicBool) -> Result<Clip, Error> {
    let channels = microphone.mix_format.map_or(2, |format| format.channels).clamp(1, 8);
    let mut capture = Capture::open(&microphone.id, SAMPLE_RATE, channels, Duration::from_millis(100))?;
    let channels = usize::from(channels);
    let wanted = frames_in(max.min(MAX_CLIP));
    let mut samples = Vec::with_capacity(wanted);
    capture.run(|packet| {
        // Mixed down to mono, as the engine does with the live microphone.
        let room = wanted - samples.len();
        samples.extend(
            packet
                .chunks_exact(channels)
                .take(room)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32),
        );
        if samples.len() >= wanted || stop.load(Ordering::Relaxed) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    Ok(Clip::new(samples))
}

/// What a player tells its owner, from its own thread: at the start and at the end only,
/// never while it plays.
#[derive(Debug)]
pub enum PlayerEvent {
    /// The output is open and the take is playing.
    Playing { output: String },
    /// The output could not be opened, or failed (unplugged: `Error::DeviceLost`). The player
    /// is silent from then on; drop it.
    Failed(Error),
}

/// Plays a take in a loop through its own engine, on a thread of its own, to an output (in
/// shared mode: other programs go on playing there). Changes to the preset and bypass are
/// heard at once. Stopped when dropped (waited for a second at most).
pub struct ClipPlayer {
    commands: Sender<EngineCommand>,
    /// What the audio thread no longer uses, freed here at the next change.
    retired: Receiver<Retired>,
    stop: Arc<Mutex<Stop>>,
    thread: Option<Worker<()>>,
    /// What the engine plays (or will, once the commands sent are carried out).
    playing: Preset,
}

/// A stop asked for before the output is open stops the thread as soon as it opens it.
#[derive(Default)]
struct Stop {
    asked: bool,
    stopper: Option<Stopper>,
}

impl ClipPlayer {
    /// Starts playing `clip` to `output` through `preset` (bypassed or not). The preset is
    /// checked and built here; the output opens on the player's thread, which reports to
    /// `on_event` (`Playing`, or `Failed`). Returns at once.
    pub fn start(
        clip: Arc<Clip>,
        output: &DeviceInfo,
        preset: &Preset,
        bypass: bool,
        on_event: impl FnMut(PlayerEvent) + Send + 'static,
    ) -> Result<Self, Error> {
        let rate = SAMPLE_RATE as f32;
        preset.validate(rate).map_err(Error::Preset)?;
        let channels: u16 = if output.mix_format.is_some_and(|format| format.channels == 1) {
            1
        } else {
            2
        };
        let mut engine = Box::new(Engine::new(Chain::new(preset, rate)?, 1, usize::from(channels)));
        engine.set_bypass(bypass);
        let (commands, command_receiver) = mpsc::channel();
        let (retired_sender, retired) = mpsc::sync_channel(64);
        let stop = Arc::new(Mutex::new(Stop::default()));
        let player = PlayerThread {
            clip,
            output_id: output.id.clone(),
            channels,
            engine,
            commands: command_receiver,
            retired: retired_sender,
            stop: Arc::clone(&stop),
        };
        let thread = Worker::spawn("clip player", move || player.run(on_event))?;
        Ok(Self {
            commands,
            retired,
            stop,
            thread: Some(thread),
            playing: preset.clone(),
        })
    }

    /// Plays `preset` from now on: only what changed is touched, without a click (a whole new
    /// chain, crossfaded, when its effects differ).
    pub fn apply_preset(&mut self, preset: &Preset) -> Result<(), Error> {
        self.free_retired();
        for command in EngineCommand::to_preset(&self.playing, preset, false)? {
            let _ = self.commands.send(command);
        }
        self.playing = preset.clone();
        Ok(())
    }

    /// Bypass on: the take as it was recorded.
    pub fn set_bypass(&mut self, on: bool) {
        self.free_retired();
        let _ = self.commands.send(EngineCommand::Bypass(on));
    }

    fn free_retired(&self) {
        while let Ok(retired) = self.retired.try_recv() {
            drop(retired);
        }
    }
}

impl Drop for ClipPlayer {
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

/// Everything the player's thread owns.
struct PlayerThread {
    clip: Arc<Clip>,
    output_id: String,
    channels: u16,
    engine: Box<Engine>,
    commands: Receiver<EngineCommand>,
    retired: SyncSender<Retired>,
    stop: Arc<Mutex<Stop>>,
}

impl PlayerThread {
    fn run(mut self, mut on_event: impl FnMut(PlayerEvent)) {
        if let Err(error) = self.play(&mut on_event) {
            if !self.stop.lock().unwrap_or_else(PoisonError::into_inner).asked {
                on_event(PlayerEvent::Failed(error));
            }
        }
    }

    fn play(&mut self, on_event: &mut impl FnMut(PlayerEvent)) -> Result<(), Error> {
        let mut playback = Playback::open(&self.output_id, self.channels, SAMPLE_RATE, OUTPUT_BUFFER)?;
        {
            let mut stop = self.stop.lock().unwrap_or_else(PoisonError::into_inner);
            if stop.asked {
                return Ok(());
            }
            stop.stopper = Some(playback.stopper());
        }
        on_event(PlayerEvent::Playing {
            output: playback.output_name().to_owned(),
        });
        // The take is heard from its first word as it will be once the voice is known: a level
        // rising during the first sentence would say nothing of the preset.
        self.engine.recall(&learn(self.clip.samples())?);
        // On this thread: what the chain allocates on its first use is done before playing.
        self.engine.restart();
        let channels = usize::from(self.channels);
        // Sized once: an output asks for its buffer at most, far less than a second.
        let mut mono: Vec<f32> = Vec::with_capacity(SAMPLE_RATE as usize);
        let mut take = Looper::new(self.clip.samples(), frames_in_ms(GAP_MS));
        let engine = &mut self.engine;
        let (commands, retired) = (&self.commands, &self.retired);
        // Real time from here: no allocation, no lock, no wait (`try_recv`, `try_send`).
        playback.run(|out, now| {
            while let Ok(command) = commands.try_recv() {
                if let Some(old) = engine.apply(command) {
                    let _ = retired.try_send(old);
                }
            }
            // Exactly as much of the take as the output wants: the engine's buffer stays at
            // its target, with no clock difference to make up.
            let frames = (out.len() / channels).min(mono.capacity());
            mono.clear();
            mono.resize(frames, 0.0);
            take.fill(&mut mono);
            engine.captured(&mono, now, false);
            if let Some(old) = engine.take_retired() {
                // A full queue (no change for a long while) drops it here: rare, and harmless.
                let _ = retired.try_send(old);
            }
            // Measured once a second; nobody reads them here.
            let _ = engine.take_meter();
            engine.render(out, now);
        })
    }
}

/// The take, then `gap` samples of silence, again and again.
struct Looper<'a> {
    samples: &'a [f32],
    gap: usize,
    position: usize,
}

impl<'a> Looper<'a> {
    fn new(samples: &'a [f32], gap: usize) -> Self {
        Self {
            samples,
            gap,
            position: 0,
        }
    }

    fn fill(&mut self, out: &mut [f32]) {
        if self.samples.is_empty() {
            out.fill(0.0);
            return;
        }
        let period = self.samples.len() + self.gap;
        for sample in out {
            *sample = self.samples.get(self.position).copied().unwrap_or(0.0);
            self.position = (self.position + 1) % period;
        }
    }
}

fn frames_in(duration: Duration) -> usize {
    (duration.as_secs_f64() * f64::from(SAMPLE_RATE)).round() as usize
}

fn frames_in_ms(ms: f64) -> usize {
    (ms * 0.001 * f64::from(SAMPLE_RATE)).round() as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::EngineCommand;

    fn sine(frames: usize, frequency: f32, amplitude: f32) -> Vec<f32> {
        (0..frames)
            .map(|index| amplitude * (std::f32::consts::TAU * frequency * index as f32 / SAMPLE_RATE as f32).sin())
            .collect()
    }

    #[test]
    fn a_take_is_cut_at_the_longest_and_faded_at_both_ends() {
        let clip = Clip::new(vec![1.0; frames_in(MAX_CLIP) + 1000]);
        assert_eq!(clip.samples().len(), frames_in(MAX_CLIP));
        assert_eq!(clip.duration(), MAX_CLIP);
        let samples = clip.samples();
        assert_eq!(samples[0], 0.0);
        assert_eq!(*samples.last().unwrap(), 0.0);
        let fade = frames_in_ms(FADE_MS);
        assert!(samples[fade / 2] > 0.4 && samples[fade / 2] < 0.6);
        assert_eq!(samples[fade], 1.0);
        assert_eq!(samples[samples.len() / 2], 1.0);
    }

    #[test]
    fn a_tiny_or_empty_take_is_still_a_take() {
        assert!(Clip::new(Vec::new()).samples().is_empty());
        assert_eq!(Clip::new(vec![1.0; 3]).samples().len(), 3);
        assert_eq!(Clip::new(vec![0.0; 100]).peak_dbfs(), crate::level::SILENCE_DBFS);
        assert!((Clip::new(sine(4800, 1000.0, 0.5)).peak_dbfs() - (-6.02)).abs() < 0.1);
    }

    #[test]
    fn the_looper_plays_the_take_then_a_gap() {
        let take = [1.0, 2.0, 3.0];
        let mut looper = Looper::new(&take, 2);
        let mut out = [9.0; 12];
        looper.fill(&mut out[..4]);
        looper.fill(&mut out[4..]);
        assert_eq!(out, [1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 2.0]);
        let mut silent = Looper::new(&[], 2);
        let mut out = [9.0; 4];
        silent.fill(&mut out);
        assert_eq!(out, [0.0; 4]);
    }

    /// The player's loop, without an output: what each fill hands to the engine, then takes
    /// from it, at the pace of a 10 ms output.
    fn play(engine: &mut Engine, take: &mut Looper<'_>, seconds: f64, out: &mut Vec<f32>) {
        let mut mono = vec![0.0; 480];
        let mut block = vec![0.0; 480 * 2];
        let periods = (seconds * 100.0) as usize;
        for period in 0..periods {
            let now = Duration::from_millis(10 * period as u64);
            take.fill(&mut mono);
            engine.captured(&mono, now, false);
            engine.render(&mut block, now);
            out.extend(block.chunks_exact(2).map(|frame| frame[0]));
        }
    }

    /// No effect: what goes in comes out (as Rigsapp's "raw").
    fn untouched() -> Preset {
        Preset {
            description: String::new(),
            effects: Vec::new(),
            disguise: None,
        }
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn the_engine_plays_the_take_in_a_loop_without_running_short() {
        let raw = untouched();
        let mut engine = Engine::new(Chain::new(&raw, SAMPLE_RATE as f32).unwrap(), 1, 2);
        engine.restart();
        let clip = Clip::new(sine(frames_in_ms(500.0), 440.0, 0.5));
        let mut take = Looper::new(clip.samples(), frames_in_ms(GAP_MS));
        let mut out = Vec::new();
        play(&mut engine, &mut take, 3.0, &mut out);
        let meter = engine.take_meter().expect("a second played");
        assert_eq!(meter.underruns, 0);
        assert_eq!(meter.overruns, 0);
        // The take is heard, then the gap, again and again (0.9 s a turn).
        let turn = frames_in_ms(500.0 + GAP_MS);
        let second_turn = &out[turn..2 * turn];
        assert!(peak(second_turn) > 0.45, "peak {}", peak(second_turn));
        let silent = second_turn.iter().filter(|sample| sample.abs() < 1e-4).count();
        assert!(silent > frames_in_ms(GAP_MS) * 8 / 10, "{silent} silent samples");
    }

    #[test]
    fn a_change_of_preset_is_heard_on_the_take() {
        let raw = untouched();
        let mut engine = Engine::new(Chain::new(&raw, SAMPLE_RATE as f32).unwrap(), 1, 2);
        engine.restart();
        let clip = Clip::new(sine(frames_in(Duration::from_secs(1)), 440.0, 0.5));
        let mut take = Looper::new(clip.samples(), 0);
        let mut out = Vec::new();
        play(&mut engine, &mut take, 0.5, &mut out);
        let before = peak(&out[out.len() - 4800..]);

        let mut quieter = raw.clone();
        quieter
            .effects
            .push(crate::preset::EffectSettings::Gain(crate::dsp::GainSettings {
                gain_db: -12.0,
                ..Default::default()
            }));
        for command in EngineCommand::to_preset(&raw, &quieter, false).unwrap() {
            let _ = engine.apply(command);
        }
        out.clear();
        play(&mut engine, &mut take, 0.5, &mut out);
        let after = peak(&out[out.len() - 4800..]);
        let change_db = to_dbfs(after) - to_dbfs(before);
        assert!((change_db + 12.0).abs() < 0.5, "{change_db} dB");
        assert!(engine.take_retired().is_some(), "the old chain comes back to be freed");
    }
}
