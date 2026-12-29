mod network;

use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use serde::Deserialize;

use self::network::{AHEAD, BANDS, LINES, Network, ORDER};
use super::whine::WhineFilter;
use super::{Effect, GLIDE_MS, glide, smoothing};
use crate::level::dry_share;
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// Samples between two frames (10 ms at 48 kHz), and in one.
const HOP: usize = 480;
const WINDOW: usize = 2 * HOP;
/// Lines of its spectrum, 50 Hz apart.
const ALL_LINES: usize = HOP + 1;

/// Total delay: the frame being collected, its overlap with the next, and those waited for.
pub const LATENCY: usize = (2 + AHEAD) * HOP;

/// How fast the levels the network compares each frame to are followed (one second).
const FOLLOW: f32 = 0.01;

const VOICE_DB: f32 = 4.0;

/// Under this, there is no voice at all; for this many frames in a row (half a second), only the
/// part of the network that looks for one runs.
const NO_VOICE_DB: f32 = -10.0;
const NO_VOICE_AFTER: u32 = 50;

/// Frames quieter than this (mean square: -100 dBFS), this many in a row, and nothing runs.
const RESTING_POWER: f32 = 1e-10;
const RESTING_AFTER: u32 = 50;

/// `type = "isolate"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IsolateSettings {
    pub enabled: bool,
    /// Most the noise is lowered, in dB: some of the original signal is mixed back so that the
    /// noise never drops more than this (100: as much as the network can).
    pub max_reduction_db: f32,
}

impl Default for IsolateSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_reduction_db: 100.0,
        }
    }
}

impl IsolateSettings {
    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        if sample_rate != 48_000.0 {
            return Err(format!("only works at 48000 Hz (got {sample_rate} Hz)"));
        }
        check_specs(Self::SPECS, |key| self.get(key), sample_rate)
    }
}

settings_fields!(IsolateSettings {
    max_reduction_db: Db, 0.0, 100.0, 1.0, main;
});

/// From sound to spectrum, through the network, and back.
struct Filter {
    network: Network,
    forward: Arc<dyn RealToComplex<f32>>,
    backward: Arc<dyn ComplexToReal<f32>>,
    window: Vec<f32>,
    /// Lines in each band.
    widths: [usize; BANDS],
    /// The level each band is compared to, in dB, and each of the lowest lines.
    band_level_db: [f32; BANDS],
    line_level: [f32; LINES],
    /// The last frame heard, and the half of the last one given out still to be added.
    before: Vec<f32>,
    tail: Vec<f32>,
    /// The last spectra; `newest` is the latest.
    past: [Vec<Complex32>; ORDER],
    newest: usize,
    /// Work.
    samples: Vec<f32>,
    spectrum: Vec<Complex32>,
    scratch: Vec<Complex32>,
    no_voice_frames: u32,
}

impl Filter {
    fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        let forward = planner.plan_fft_forward(WINDOW);
        let backward = planner.plan_fft_inverse(WINDOW);
        let scratch = forward.get_scratch_len().max(backward.get_scratch_len());
        let spectrum = || vec![Complex32::default(); ALL_LINES];
        let ramp = |from: f32, to: f32, at: usize, count: usize| from + (to - from) * at as f32 / (count - 1) as f32;
        Self {
            network: Network::new(),
            forward,
            backward,
            // Vorbis's window: its square and the next one's add up to one.
            window: (0..WINDOW)
                .map(|at| {
                    let sine = (std::f64::consts::FRAC_PI_2 * (at as f64 + 0.5) / HOP as f64).sin();
                    (std::f64::consts::FRAC_PI_2 * sine * sine).sin() as f32
                })
                .collect(),
            widths: band_widths(),
            // What the network was trained to start from.
            band_level_db: std::array::from_fn(|band| ramp(-60.0, -90.0, band, BANDS)),
            line_level: std::array::from_fn(|line| ramp(1e-3, 1e-4, line, LINES)),
            before: vec![0.0; HOP],
            tail: vec![0.0; HOP],
            past: std::array::from_fn(|_| spectrum()),
            newest: 0,
            samples: vec![0.0; WINDOW],
            spectrum: spectrum(),
            scratch: vec![Complex32::default(); scratch],
            no_voice_frames: 0,
        }
    }

    /// Forgets the sound itself, not what was learned of the room: before a rest.
    fn clear(&mut self) {
        self.before.fill(0.0);
        self.tail.fill(0.0);
        for spectrum in &mut self.past {
            spectrum.fill(Complex32::default());
        }
    }

    /// The next 10 ms in, the voice of 30 ms before out; returns how far that voice is above
    /// everything else, in dB. Without allocating.
    fn frame(&mut self, input: &[f32; HOP], output: &mut [f32; HOP]) -> f32 {
        let (first, second) = self.samples.split_at_mut(HOP);
        first.copy_from_slice(&self.before);
        second.copy_from_slice(input);
        self.before.copy_from_slice(input);
        for (sample, window) in self.samples.iter_mut().zip(&self.window) {
            *sample *= window;
        }
        self.newest = (self.newest + 1) % ORDER;
        let now = &mut self.past[self.newest];
        // Only fails for buffers of another size.
        let done = self
            .forward
            .process_with_scratch(&mut self.samples, now, &mut self.scratch);
        debug_assert!(done.is_ok());
        for line in now.iter_mut() {
            *line *= 1.0 / WINDOW as f32;
        }

        let bands = self.bands();
        let lines = self.lines();
        let voice_db = self.network.listen(&bands, &lines);
        self.no_voice_frames = if voice_db < NO_VOICE_DB {
            self.no_voice_frames.saturating_add(1)
        } else {
            0
        };
        if self.no_voice_frames > NO_VOICE_AFTER {
            self.spectrum.fill(Complex32::default());
        } else {
            let answer = self.network.answer();
            self.spectrum
                .copy_from_slice(&self.past[(self.newest + ORDER - AHEAD) % ORDER]);
            let mut rest = &mut self.spectrum[..];
            for (width, gain) in self.widths.iter().zip(&answer.gains) {
                let (band, after) = rest.split_at_mut(*width);
                for line in band {
                    *line *= gain;
                }
                rest = after;
            }
            // The lowest lines are made again from the last frames.
            for (at, (line, taps)) in self.spectrum.iter_mut().zip(&answer.taps).enumerate() {
                *line = Complex32::default();
                for (age, tap) in taps.chunks_exact(2).enumerate() {
                    *line += self.past[(self.newest + 1 + age) % ORDER][at] * Complex32::new(tap[0], tap[1]);
                }
            }
        }
        // The first and last lines of a real sound are real.
        self.spectrum[0].im = 0.0;
        self.spectrum[ALL_LINES - 1].im = 0.0;
        let done = self
            .backward
            .process_with_scratch(&mut self.spectrum, &mut self.samples, &mut self.scratch);
        debug_assert!(done.is_ok());
        for (sample, window) in self.samples.iter_mut().zip(&self.window) {
            *sample *= window;
        }
        let (first, second) = self.samples.split_at(HOP);
        for ((output, sample), tail) in output.iter_mut().zip(first).zip(&self.tail) {
            *output = sample + tail;
        }
        self.tail.copy_from_slice(second);
        voice_db
    }

    /// The level of each band of the newest spectrum, against its usual one.
    fn bands(&mut self) -> [f32; BANDS] {
        let mut rest = &self.past[self.newest][..];
        std::array::from_fn(|band| {
            let (lines, after) = rest.split_at(self.widths[band]);
            rest = after;
            let power = lines.iter().map(Complex32::norm_sqr).sum::<f32>() / lines.len() as f32;
            let db = 10.0 * (power + 1e-10).log10();
            let usual = &mut self.band_level_db[band];
            *usual += (db - *usual) * FOLLOW;
            (db - *usual) / 40.0
        })
    }

    /// The lowest lines of the newest spectrum, against their usual level.
    fn lines(&mut self) -> [[f32; LINES]; 2] {
        let mut parts = [[0.0; LINES]; 2];
        for (at, (line, usual)) in self.past[self.newest].iter().zip(&mut self.line_level).enumerate() {
            *usual += (line.norm() - *usual) * FOLLOW;
            // Never zero: a silence for minutes would bring it there.
            let scale = 1.0 / usual.max(1e-12).sqrt();
            parts[0][at] = line.re * scale;
            parts[1][at] = line.im * scale;
        }
        parts
    }
}

/// Lines in each band: as wide as the ear's own bands (the ERB scale), two lines at least.
fn band_widths() -> [usize; BANDS] {
    const Q: f32 = 9.265;
    const NARROWEST_HZ: f32 = 24.7;
    let highest = Q * (24_000.0 / (NARROWEST_HZ * Q)).ln_1p();
    let line_of = |band: usize| {
        let hz = NARROWEST_HZ * Q * (highest * band as f32 / BANDS as f32 / Q).exp_m1();
        (hz * WINDOW as f32 / 48_000.0).round() as usize
    };
    let mut start = 0;
    std::array::from_fn(|band| {
        let end = if band + 1 == BANDS {
            ALL_LINES
        } else {
            line_of(band + 1).max(start + 2)
        };
        let width = end - start;
        start = end;
        width
    })
}

pub struct Isolate {
    whine: WhineFilter,
    filter: Filter,
    input: [f32; HOP],
    output: [f32; HOP],
    position: usize,
    /// Share of the original signal mixed back, and the share it glides to.
    dry: f32,
    dry_target: f32,
    glide: f32,
    /// The original signal, delayed like the voice.
    dry_delay: Vec<f32>,
    dry_position: usize,
    /// Sum of the squares of the frame coming in, and frames in a row with nothing in them.
    power: f32,
    nothing_frames: u32,
    voice: bool,
    /// Nothing is to be lowered (0 dB asked for): the network does not run.
    idle: bool,
}

impl Isolate {
    pub fn new(settings: &IsolateSettings, sample_rate: f32) -> Self {
        let dry = dry_share(settings.max_reduction_db);
        Self {
            whine: WhineFilter::new(sample_rate),
            filter: Filter::new(),
            input: [0.0; HOP],
            output: [0.0; HOP],
            position: 0,
            dry,
            dry_target: dry,
            glide: smoothing(GLIDE_MS, sample_rate),
            dry_delay: vec![0.0; LATENCY],
            dry_position: 0,
            power: 0.0,
            nothing_frames: 0,
            voice: false,
            idle: dry == 1.0,
        }
    }

    /// 10 ms are in: the 10 next ones to give out.
    fn frame(&mut self) {
        let quiet = self.power < RESTING_POWER * HOP as f32;
        self.power = 0.0;
        let idle = self.dry == 1.0 && self.dry_target == 1.0;
        if idle != self.idle {
            self.idle = idle;
            self.filter.clear();
            self.output = [0.0; HOP];
        }
        if idle {
            return;
        }
        self.nothing_frames = if quiet {
            self.nothing_frames.saturating_add(1)
        } else {
            0
        };
        if self.nothing_frames <= RESTING_AFTER {
            self.voice = self.filter.frame(&self.input, &mut self.output) >= VOICE_DB;
        } else if self.nothing_frames == RESTING_AFTER + 1 {
            self.filter.clear();
            self.output = [0.0; HOP];
            self.voice = false;
        }
    }
}

impl Effect for Isolate {
    fn process(&mut self, block: &mut [f32]) {
        for sample in block {
            let input = self.whine.process(*sample);
            let delayed = std::mem::replace(&mut self.dry_delay[self.dry_position], input);
            self.dry_position = (self.dry_position + 1) % LATENCY;
            if self.dry != self.dry_target {
                self.dry = glide(self.dry, self.dry_target, self.glide);
            }
            let voice = self.output[self.position];
            *sample = voice + self.dry * (delayed - voice);
            self.input[self.position] = input;
            self.power += input * input;
            self.position += 1;
            if self.position == HOP {
                self.position = 0;
                self.frame();
            }
        }
    }

    fn latency(&self) -> usize {
        LATENCY
    }

    fn hears_voice(&self) -> Option<bool> {
        (!self.idle).then_some(self.voice)
    }

    fn retune(&mut self, settings: &EffectSettings, _sample_rate: f32) {
        if let EffectSettings::Isolate(settings) = settings {
            self.dry_target = dry_share(settings.max_reduction_db);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, rms_db, speech};

    fn through(isolate: &mut Isolate, input: &[f32], block: usize) -> Vec<f32> {
        let mut audio = input.to_vec();
        for block in audio.chunks_mut(block) {
            isolate.process(block);
        }
        audio
    }

    fn isolate(max_reduction_db: f32) -> Isolate {
        let settings = IsolateSettings {
            max_reduction_db,
            ..IsolateSettings::default()
        };
        settings.validate(RATE).unwrap();
        Isolate::new(&settings, RATE)
    }

    #[test]
    fn keeps_a_voice_and_removes_the_noise() {
        let clean = speech(4.0);
        let mut filter = isolate(100.0);
        let output = through(&mut filter, &clean, 480);
        let half = clean.len() / 2;
        let kept = rms_db(&output[half..]) - rms_db(&clean[half - LATENCY..clean.len() - LATENCY]);
        assert!(kept.abs() < 2.0, "{kept}");
        let hiss = noise(0.01, 3.0, 5);
        let output = through(&mut filter, &hiss, 480);
        let removed = rms_db(&hiss) - rms_db(&output[RATE as usize..]);
        assert!(removed > 25.0, "{removed}");
        assert_eq!(filter.hears_voice(), Some(false));
    }

    #[test]
    fn the_same_whatever_the_block_size() {
        let input = speech(0.5);
        let reference = through(&mut isolate(100.0), &input, 480);
        for block in [1, 37, 1024] {
            assert_eq!(through(&mut isolate(100.0), &input, block), reference, "{block}");
        }
    }

    #[test]
    fn nothing_to_lower_passes_the_sound_as_it_is_and_costs_nothing() {
        let input = speech(0.5);
        let mut filter = isolate(0.0);
        let mut whine = WhineFilter::new(RATE);
        let output = through(&mut filter, &input, 480);
        for (output, input) in output[LATENCY..].iter().zip(&input) {
            assert!((output - whine.process(*input)).abs() < 1e-6);
        }
        assert_eq!(filter.hears_voice(), None, "it does not look for one");
    }

    #[test]
    fn rests_in_silence_and_wakes_for_a_voice() {
        let mut filter = isolate(100.0);
        through(&mut filter, &speech(1.0), 480);
        let output = through(&mut filter, &vec![0.0; 3 * RATE as usize], 480);
        assert!(filter.nothing_frames > RESTING_AFTER);
        assert!(output[2 * RATE as usize..].iter().all(|sample| *sample == 0.0));
        let input = speech(1.0);
        let output = through(&mut filter, &input, 480);
        assert!(rms_db(&output) > rms_db(&input) - 3.0);
        assert!(output.iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn the_bands_cover_every_line() {
        let widths = band_widths();
        assert_eq!(widths.iter().sum::<usize>(), ALL_LINES);
        assert_eq!(widths[..6], [2; 6]);
        assert!(widths.is_sorted());
    }
}
