//! Moves the pitch and the timbre of a voice, apart from each other, while it is spoken: the
//! ground of the voice changer ([`super::Disguise`]).
//!
//! The method is the classic "pitch-synchronous overlap-add" (TD-PSOLA, Moulines and
//! Charpentier, 1990), written from its description. A voice is a pulse of the vocal cords, again and
//! again, each pulse ringing in the throat and the mouth. The voice is cut into grains of two
//! pulses, one around each pulse:
//!
//! - played closer together or further apart, they give another pitch with the same mouth;
//! - each played faster or slower, they give another size of mouth with the same pitch.
//!
//! No Fourier transform: a few grains are read at any time, which costs next to nothing, and
//! the voice comes about 20 ms later. What has no pitch (s, f, ch, breath) goes through
//! grains of a fixed length, at their own pace.
//!
//! `process` neither allocates nor waits.

use std::f32::consts::TAU;

/// The voice comes this much later, in samples at 48 kHz (21 ms): the time to know two pulses
/// of a deep voice.
pub const DELAY: usize = 1008;

/// Most voices heard at once.
pub const MAX_LAYERS: usize = 4;

/// The voice so far: 0.34 s, longer than any grain and its delay.
const RING: usize = 1 << 14;
const MASK: usize = RING - 1;
/// The pitch is looked for in the voice at 8 kHz.
const DECIMATION: usize = 6;
const LOW_RATE: f32 = 8_000.0;
/// Every 5 ms.
const HOP: usize = 40;
/// Pitches looked for: 65 to 500 Hz, in samples at 8 kHz.
const SHORTEST: usize = 16;
const LONGEST: usize = 123;
/// The part of the voice compared with itself: 25 ms.
const WINDOW: usize = 200;
const HISTORY: usize = WINDOW + LONGEST + 1;
/// How alike two pulses must be for a voice to have a pitch: to find one, then to keep it.
const CLEAR: f32 = 0.6;
const STILL_CLEAR: f32 = 0.45;
/// Quieter than this (-66 dBFS), nothing is looked for.
const QUIET: f32 = 0.0005;
/// The grains of what has no pitch: 6 ms apart.
const BREATH: f32 = 288.0;
/// Pulses remembered, and grains read at once by one layer: room for the shortest ones.
const MARKS: usize = 128;
const GRAINS: usize = 24;
const TABLE: usize = 1024;

/// One of the voices heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    /// The pitch: 2 is an octave higher.
    pub pitch: f32,
    /// The timbre: over 1 a smaller mouth (a child), under 1 a larger one (a giant).
    pub timbre: f32,
    pub gain: f32,
}

/// Where the pitch comes from, before the layers move it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Melody {
    /// The user's own.
    Own,
    /// Always this one, in hertz: a machine.
    Flat(f32),
    /// The user's own, on the nearest note of a scale: a singer put right by a computer.
    Tuned,
}

/// What the whole does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shift {
    pub layers: [Layer; MAX_LAYERS],
    pub count: usize,
    pub melody: Melody,
    /// The pitch goes up and down by this many semitones, this many times a second.
    pub wobble: f32,
    pub wobble_hz: f32,
    /// 0 to 1: the pulses come at random moments, down to a whisper.
    pub whisper: f32,
}

/// A pulse of the voice, or a place in a breath.
#[derive(Debug, Clone, Copy, Default)]
struct Mark {
    at: u64,
    /// Samples to the next pulse.
    period: f32,
    voiced: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct Grain {
    /// Where its middle is read.
    middle: f64,
    /// Samples played, and how many until its middle; 0: no grain.
    age: f32,
    half: f32,
    speed: f32,
    gain: f32,
}

#[derive(Clone)]
struct Player {
    grains: [Grain; GRAINS],
    /// When the next grain starts.
    next: f64,
    last_half: f32,
}

pub struct PitchShifter {
    ring: Vec<f32>,
    /// Samples received.
    now: u64,
    /// The voice at 8 kHz: the last samples, and what makes the next one.
    low: [f32; HISTORY],
    sum: [f32; 2],
    gathered: usize,
    since_look: usize,
    /// The pitch as last found, in samples at 48 kHz; 0: none.
    period: f32,
    marks: [Mark; MARKS],
    /// Marks set since the start.
    set: u64,
    players: [Player; MAX_LAYERS],
    window: Vec<f32>,
    random: u32,
}

impl PitchShifter {
    /// For audio at 48 kHz, as everything live is.
    pub fn new() -> Self {
        Self {
            ring: vec![0.0; RING],
            // From here so that nothing read back ever goes below zero.
            now: RING as u64,
            low: [0.0; HISTORY],
            sum: [0.0; 2],
            gathered: 0,
            since_look: 0,
            period: 0.0,
            marks: [Mark {
                at: RING as u64,
                period: BREATH,
                voiced: false,
            }; MARKS],
            set: 1,
            players: std::array::from_fn(|index| Player {
                grains: [Grain::default(); GRAINS],
                next: (RING + DELAY + 97 * index) as f64,
                last_half: BREATH,
            }),
            window: (0..=TABLE)
                .map(|n| 0.5 + 0.5 * (TAU * 0.5 * n as f32 / TABLE as f32).cos())
                .collect(),
            random: 0x9E37_79B9,
        }
    }

    pub fn process(&mut self, block: &mut [f32], shift: &Shift) {
        for sample in block {
            self.take(*sample);
            let mut out = 0.0;
            for index in 0..shift.count.min(MAX_LAYERS) {
                self.start_grains(index, shift);
                out += self.read_grains(index) * shift.layers[index].gain;
            }
            *sample = out;
            self.now += 1;
        }
    }

    /// The pitch found last, in hertz.
    #[cfg(test)]
    fn pitch_hz(&self) -> Option<f32> {
        (self.period > 0.0).then_some(48_000.0 / self.period)
    }

    fn take(&mut self, sample: f32) {
        self.ring[self.now as usize & MASK] = sample;
        // Two averages in a row: enough of a low-pass for a pitch, which is under 500 Hz.
        self.sum[0] += sample;
        self.gathered += 1;
        if self.gathered == DECIMATION {
            self.gathered = 0;
            let mean = self.sum[0] / DECIMATION as f32;
            let value = 0.5 * (mean + self.sum[1]);
            self.sum = [0.0, mean];
            self.low.copy_within(1.., 0);
            self.low[HISTORY - 1] = value;
            self.since_look += 1;
            if self.since_look == HOP {
                self.since_look = 0;
                self.look_for_pitch();
            }
            self.set_marks();
        }
    }

    /// How alike the voice and itself `lag` samples earlier are: 1 the same, 0 nothing alike.
    fn likeness(&self, lag: usize) -> f32 {
        let recent = &self.low[HISTORY - WINDOW..];
        let earlier = &self.low[HISTORY - WINDOW - lag..HISTORY - lag];
        let (mut product, mut energy) = (0.0f32, 1e-9f32);
        for (a, b) in recent.iter().zip(earlier) {
            product += a * b;
            energy += a * a + b * b;
        }
        2.0 * product / energy
    }

    fn look_for_pitch(&mut self) {
        let recent = &self.low[HISTORY - WINDOW..];
        let power = recent.iter().map(|x| x * x).sum::<f32>() / WINDOW as f32;
        if power < QUIET * QUIET {
            self.period = 0.0;
            return;
        }
        let mut alike = [0.0f32; LONGEST + 1];
        let mut best = 0.0f32;
        for (lag, alike) in alike.iter_mut().enumerate().skip(SHORTEST - 1) {
            *alike = self.likeness(lag);
        }
        for lag in SHORTEST..LONGEST {
            if alike[lag] >= alike[lag - 1] && alike[lag] >= alike[lag + 1] {
                best = best.max(alike[lag]);
            }
        }
        let needed = if self.period > 0.0 { STILL_CLEAR } else { CLEAR };
        if best < needed {
            self.period = 0.0;
            return;
        }
        // The first peak nearly as high as the highest: the ones after it are its multiples.
        let found = (SHORTEST..LONGEST)
            .find(|&lag| alike[lag] >= alike[lag - 1] && alike[lag] >= alike[lag + 1] && alike[lag] >= 0.88 * best);
        let Some(lag) = found else {
            self.period = 0.0;
            return;
        };
        // The top of the curve through the peak and its neighbours.
        let (before, peak, after) = (alike[lag - 1], alike[lag], alike[lag + 1]);
        let bend = before - 2.0 * peak + after;
        let offset = if bend < 0.0 {
            (0.5 * (before - after) / bend).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        self.period = (lag as f32 + offset) * (48_000.0 / LOW_RATE);
    }

    fn sample(&self, at: u64) -> f32 {
        self.ring[at as usize & MASK]
    }

    fn last_mark(&self) -> Mark {
        self.marks[(self.set - 1) as usize % MARKS]
    }

    fn set_mark(&mut self, mark: Mark) {
        self.marks[self.set as usize % MARKS] = mark;
        self.set += 1;
    }

    /// Sets the pulses there is enough voice to place.
    fn set_marks(&mut self) {
        loop {
            let last = self.last_mark();
            if self.period == 0.0 {
                let at = last.at + BREATH as u64;
                if at + BREATH as u64 > self.now {
                    return;
                }
                self.set_mark(Mark {
                    at,
                    period: BREATH,
                    voiced: false,
                });
                continue;
            }
            let period = self.period;
            let half = (0.5 * period) as u64;
            if last.at + (1.7 * period) as u64 + 8 > self.now {
                return;
            }
            let at = if last.voiced {
                self.next_pulse(last.at, period, half)
            } else {
                // The first pulse of a word: where the voice is loudest.
                let from = last.at + half;
                let mut loudest = from;
                for at in from..from + period as u64 {
                    if self.sample(at).abs() > self.sample(loudest).abs() {
                        loudest = at;
                    }
                }
                loudest
            };
            self.set_mark(Mark {
                at,
                period,
                voiced: true,
            });
        }
    }

    /// The pulse after the one at `last`: about a period later, where the voice is most like
    /// it was around that one.
    fn next_pulse(&self, last: u64, period: f32, half: u64) -> u64 {
        let alike = |at: u64, step: usize| {
            let (mut product, mut energy) = (0.0f32, 1e-9f32);
            for offset in (0..2 * half).step_by(step) {
                let a = self.sample(last + offset - half);
                let b = self.sample(at + offset - half);
                product += a * b;
                energy += b * b;
            }
            product / energy.sqrt()
        };
        let best = |from: u64, to: u64, every: usize, step: usize| {
            let mut best = (f32::MIN, from);
            for at in (from..=to).step_by(every) {
                let likeness = alike(at, step);
                if likeness > best.0 {
                    best = (likeness, at);
                }
            }
            best.1
        };
        let rough = best(last + (0.85 * period) as u64, last + (1.15 * period) as u64, 4, 4);
        best(rough - 3, rough + 3, 1, 2)
    }

    /// The mark nearest to `wanted`.
    fn mark_near(&self, wanted: f64) -> Mark {
        let mut nearest = self.last_mark();
        for back in 2..=MARKS as u64 {
            if back > self.set {
                break;
            }
            let mark = self.marks[(self.set - back) as usize % MARKS];
            if (mark.at as f64 - wanted).abs() >= (nearest.at as f64 - wanted).abs() {
                break;
            }
            nearest = mark;
        }
        nearest
    }

    /// A number from -1 to 1.
    fn chance(&mut self) -> f32 {
        // Xorshift (Marsaglia, 2003).
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    fn start_grains(&mut self, index: usize, shift: &Shift) {
        let layer = shift.layers[index];
        while self.players[index].next <= self.now as f64 {
            let start = self.players[index].next;
            let wanted = start + f64::from(self.players[index].last_half) - DELAY as f64;
            let mark = self.mark_near(wanted);
            let half = mark.period / layer.timbre;
            let (apart, gain, middle);
            if mark.voiced {
                let mut ratio = layer.pitch;
                if shift.wobble > 0.0 {
                    // From the clock; each layer has its own moment.
                    let turns = (start / 48_000.0 * f64::from(shift.wobble_hz) + 0.29 * index as f64).fract();
                    ratio *= (shift.wobble / 12.0 * (TAU * turns as f32).sin()).exp2();
                }
                let pulse = match shift.melody {
                    Melody::Own => mark.period,
                    Melody::Flat(hz) => 48_000.0 / hz,
                    Melody::Tuned => tuned(mark.period),
                };
                let random = if shift.whisper > 0.0 {
                    1.0 + 0.9 * shift.whisper * self.chance()
                } else {
                    1.0
                };
                // Never so close that more grains than there is room for would sound at once.
                let closest = (2.2 * half / GRAINS as f32).max(24.0);
                apart = (pulse / ratio * random).max(closest);
                // The same loudness, however many pulses and however long each one.
                gain = (apart / mark.period * layer.timbre).sqrt();
                middle = mark.at as f64;
            } else {
                apart = BREATH;
                gain = layer.timbre.sqrt();
                // As close to the moment wanted as there is voice to read.
                let latest = self.now as f64 + f64::from(mark.period) * (f64::from(2.0 / layer.timbre) - 1.0) - 4.0;
                middle = wanted.min(latest).min(self.now as f64);
            }
            let flip = if shift.whisper > 0.0 && mark.voiced && self.chance() < shift.whisper - 0.5 {
                -1.0
            } else {
                1.0
            };
            let player = &mut self.players[index];
            player.last_half = half;
            player.next = start + f64::from(apart);
            let grain = Grain {
                middle,
                age: (self.now as f64 - start) as f32,
                half,
                speed: layer.timbre,
                gain: gain * flip,
            };
            if let Some(free) = player.grains.iter_mut().find(|grain| grain.half == 0.0) {
                *free = grain;
            }
        }
    }

    fn read_grains(&mut self, index: usize) -> f32 {
        let mut out = 0.0;
        let (ring, window) = (&self.ring, &self.window);
        for grain in &mut self.players[index].grains {
            if grain.half == 0.0 {
                continue;
            }
            let from_middle = grain.age - grain.half;
            if from_middle >= grain.half {
                grain.half = 0.0;
                continue;
            }
            let place = from_middle.abs() / grain.half * TABLE as f32;
            let shape = window[place as usize];
            let read = grain.middle + f64::from(from_middle * grain.speed);
            let whole = read as u64;
            let part = (read - whole as f64) as f32;
            let at = |offset: u64| ring[(whole + offset) as usize & MASK];
            let (a, b, c, d) = (ring[(whole - 1) as usize & MASK], at(0), at(1), at(2));
            // A cubic through the four samples around (Catmull-Rom).
            let value =
                b + 0.5 * part * (c - a + part * (2.0 * a - 5.0 * b + 4.0 * c - d + part * (3.0 * (b - c) + d - a)));
            out += value * shape * grain.gain;
            grain.age += 1.0;
        }
        out
    }
}

/// The period of the nearest note of the A minor pentatonic scale: few notes, which all go
/// together, and jumps large enough to be heard.
fn tuned(period: f32) -> f32 {
    const NOTES: [f32; 6] = [0.0, 3.0, 5.0, 7.0, 10.0, 12.0];
    let semitones = 12.0 * (48_000.0 / period / 110.0).log2();
    let octave = (semitones / 12.0).floor();
    let within = semitones - 12.0 * octave;
    let note = NOTES
        .iter()
        .copied()
        .min_by(|a, b| (a - within).abs().total_cmp(&(b - within).abs()))
        .unwrap_or(within);
    48_000.0 / (110.0 * ((12.0 * octave + note) / 12.0).exp2())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, rms_db};

    /// A vowel: pulses at `hz`, ringing at `formant` and higher.
    fn vowel(hz: f32, formant: f32, seconds: f32) -> Vec<f32> {
        let (mut phase, mut since) = (0.0f32, 0.0f32);
        (0..(seconds * RATE) as usize)
            .map(|_| {
                phase += hz / RATE;
                since += 1.0 / RATE;
                if phase >= 1.0 {
                    phase -= 1.0;
                    since = phase / hz;
                }
                let ring = |frequency: f32, fall: f32| (-since * fall).exp() * (TAU * frequency * since).sin();
                0.2 * ring(formant, 500.0) + 0.06 * ring(2.6 * formant, 700.0)
            })
            .collect()
    }

    fn shift(pitch: f32, timbre: f32) -> Shift {
        Shift {
            layers: [Layer {
                pitch,
                timbre,
                gain: 1.0,
            }; MAX_LAYERS],
            count: 1,
            melody: Melody::Own,
            wobble: 0.0,
            wobble_hz: 0.0,
            whisper: 0.0,
        }
    }

    fn shifted(audio: &[f32], shift: &Shift, block: usize) -> Vec<f32> {
        let mut shifter = PitchShifter::new();
        let mut out = audio.to_vec();
        for part in out.chunks_mut(block) {
            shifter.process(part, shift);
        }
        out
    }

    /// The pitch heard at the end of `audio`, as the shifter itself finds it.
    fn heard_hz(audio: &[f32]) -> f32 {
        let mut shifter = PitchShifter::new();
        shifter.process(&mut audio.to_vec(), &shift(1.0, 1.0));
        shifter.pitch_hz().unwrap_or_default()
    }

    /// How much of `hz` there is in `audio` (Goertzel).
    fn part_at(audio: &[f32], hz: f32) -> f32 {
        let turn = 2.0 * (TAU * hz / RATE).cos();
        let (mut one, mut two) = (0.0f32, 0.0f32);
        for &sample in audio {
            (one, two) = (sample + turn * one - two, one);
        }
        (one * one + two * two - turn * one * two).max(0.0).sqrt()
    }

    #[test]
    fn the_pitch_of_a_voice_is_found() {
        for hz in [75.0, 110.0, 180.0, 260.0, 400.0] {
            let found = heard_hz(&vowel(hz, 700.0, 0.5));
            assert!((found / hz - 1.0).abs() < 0.03, "{hz} Hz: {found}");
        }
        assert_eq!(heard_hz(&noise(0.1, 0.5, 3)), 0.0, "a breath has none");
        assert_eq!(heard_hz(&vec![0.0; 24_000]), 0.0);
    }

    #[test]
    fn the_pitch_moves_as_asked_at_the_same_loudness() {
        for hz in [100.0, 210.0] {
            let voice = vowel(hz, 700.0, 1.0);
            for semitones in [-9.0f32, -4.0, 5.0, 11.0] {
                let pitch = (semitones / 12.0).exp2();
                let out = shifted(&voice, &shift(pitch, 1.0), 480);
                let found = heard_hz(&out);
                if hz * pitch < 480.0 && hz * pitch > 70.0 {
                    assert!(
                        (found / (hz * pitch) - 1.0).abs() < 0.03,
                        "{hz} Hz, {semitones} semitones: {found}"
                    );
                }
                let louder = rms_db(&out[24_000..]) - rms_db(&voice[24_000..]);
                assert!(louder.abs() < 4.0, "{hz} Hz, {semitones} semitones: {louder} dB");
            }
        }
    }

    #[test]
    fn the_timbre_moves_without_the_pitch() {
        // The mouth rings at 700 Hz, a harmonic of 100 Hz; smaller, at 1000 Hz.
        let voice = vowel(100.0, 700.0, 1.0);
        let out = shifted(&voice, &shift(1.0, 10.0 / 7.0), 480);
        let found = heard_hz(&out);
        assert!((found - 100.0).abs() < 3.0, "{found}");
        let balance = |audio: &[f32]| part_at(&audio[24_000..], 1000.0) / part_at(&audio[24_000..], 700.0);
        assert!(balance(&voice) < 0.7, "{}", balance(&voice));
        assert!(balance(&out) > 1.3, "{}", balance(&out));
    }

    #[test]
    fn a_machine_keeps_one_pitch_and_a_tuned_voice_sings_notes() {
        let voice = vowel(150.0, 700.0, 1.0);
        let flat = shifted(
            &voice,
            &Shift {
                melody: Melody::Flat(110.0),
                ..shift(1.0, 1.0)
            },
            480,
        );
        assert!((heard_hz(&flat) - 110.0).abs() < 3.0, "{}", heard_hz(&flat));
        let sung = shifted(
            &voice,
            &Shift {
                melody: Melody::Tuned,
                ..shift(1.0, 1.0)
            },
            480,
        );
        // D, the nearest of the scale.
        assert!((heard_hz(&sung) - 146.8).abs() < 1.5, "{}", heard_hz(&sung));
    }

    #[test]
    fn the_blocks_change_nothing_and_silence_stays_silent() {
        let mut voice = vowel(130.0, 600.0, 0.6);
        voice.extend(noise(0.05, 0.3, 5));
        let settings = shift(1.4, 1.2);
        let reference = shifted(&voice, &settings, 480);
        for block in [1, 37, 1024] {
            assert!(shifted(&voice, &settings, block) == reference, "blocks of {block}");
        }
        assert!(
            shifted(&vec![0.0; 48_000], &settings, 480)
                .iter()
                .all(|&sample| sample == 0.0)
        );
    }
}
