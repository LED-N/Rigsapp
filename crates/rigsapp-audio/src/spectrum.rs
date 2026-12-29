//! How loud each pitch of a sound is, low to high: what a keyboard's lighting shows of the
//! sound the PC plays. No device here: samples in, sixteen levels out.
//!
//! The levels follow the music, not the volume: they are measured against the loudest pitch of
//! the last seconds. Nothing of the sound is kept but the last 43 ms.

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use crate::SAMPLE_RATE;

pub const BANDS: usize = 16;

/// Samples measured at once: 43 ms, 23 Hz between two lines.
const WINDOW: usize = 2048;
/// From the lowest pitch to the highest.
const LOWEST_HZ: f32 = 40.0;
const HIGHEST_HZ: f32 = 14_000.0;
/// This much under the loudest pitch: nothing.
const RANGE_DB: f32 = 32.0;
/// The loudest pitch counts as this at least: a hiss does not fill the keyboard.
const FLOOR_DB: f32 = -62.0;
/// How fast the loudest pitch is forgotten.
const FORGET_DB_PER_S: f32 = 4.0;
/// How fast a level falls, in shares of the whole height a second; it rises at once.
const FALL_PER_S: f32 = 2.8;
/// Music is weaker towards the high pitches: they are raised by this much each octave.
const TILT_DB_PER_OCTAVE: f32 = 3.0;

pub struct Spectrum {
    /// The last samples, in a ring; `next` is the oldest.
    ring: Vec<f32>,
    next: usize,
    /// The shape that fades the ends of the window (Hann), worked out once.
    shape: Vec<f32>,
    /// Of each band: its first line and the one after its last.
    bands: [(usize, usize); BANDS],
    loudest_db: f32,
    levels: [f32; BANDS],
}

impl Default for Spectrum {
    fn default() -> Self {
        let line = |hz: f32| hz * WINDOW as f32 / SAMPLE_RATE as f32;
        let edge = |band: usize| LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ).powf(band as f32 / BANDS as f32);
        // At least one line each; the lowest bands are narrower than that.
        let mut start = line(LOWEST_HZ).round() as usize;
        let bands = std::array::from_fn(|band| {
            let end = (line(edge(band + 1)).round() as usize).max(start + 1);
            (std::mem::replace(&mut start, end), end)
        });
        Self {
            ring: vec![0.0; WINDOW],
            next: 0,
            shape: (0..WINDOW)
                .map(|i| 0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos())
                .collect(),
            bands,
            loudest_db: FLOOR_DB,
            levels: [0.0; BANDS],
        }
    }
}

impl Spectrum {
    /// More of the sound: one channel at 48 kHz.
    pub fn push(&mut self, samples: &[f32]) {
        // Only the end of a long packet matters.
        for &sample in &samples[samples.len().saturating_sub(WINDOW)..] {
            self.ring[self.next] = sample;
            self.next = (self.next + 1) % WINDOW;
        }
    }

    /// The level of each pitch now, 0 to 1; `since`: the time since the last call.
    pub fn levels(&mut self, since: Duration) -> [f32; BANDS] {
        let since = since.as_secs_f32().min(1.0);
        let mut real: Vec<f32> = (0..WINDOW)
            .map(|i| self.ring[(self.next + i) % WINDOW] * self.shape[i])
            .collect();
        let mut imaginary = vec![0.0; WINDOW];
        transform(&mut real, &mut imaginary);
        let decibels: [f32; BANDS] = std::array::from_fn(|band| {
            let (start, end) = self.bands[band];
            let power: f32 = (start..end)
                .map(|line| real[line].powi(2) + imaginary[line].powi(2))
                .sum();
            // A full sine gives a quarter of the window in one line, once shaped.
            let scale = (WINDOW as f32 / 4.0).powi(2);
            let octave = band as f32 / BANDS as f32 * (HIGHEST_HZ / LOWEST_HZ).log2();
            10.0 * (power / scale + 1e-12).log10() + TILT_DB_PER_OCTAVE * (octave - 4.0)
        });
        let loudest = decibels.iter().copied().fold(FLOOR_DB, f32::max);
        self.loudest_db = loudest.max(self.loudest_db - FORGET_DB_PER_S * since);
        for (level, db) in self.levels.iter_mut().zip(decibels) {
            let now = (1.0 + (db - self.loudest_db) / RANGE_DB).clamp(0.0, 1.0);
            // Below the floor, the hiss of a quiet output: nothing.
            let now = if db < FLOOR_DB { 0.0 } else { now };
            *level = now.max(*level - FALL_PER_S * since);
        }
        self.levels
    }

    /// Nothing is heard, and the levels have all fallen.
    pub fn is_silent(&self) -> bool {
        self.levels.iter().all(|&level| level <= 0.0)
    }
}

/// The Fourier transform of a power of two of points, in place (Cooley and Tukey, 1965).
fn transform(real: &mut [f32], imaginary: &mut [f32]) {
    let count = real.len();
    debug_assert!(count.is_power_of_two() && imaginary.len() == count);
    // Each point goes to the place whose binary digits are its own, reversed.
    let digits = count.trailing_zeros();
    for from in 0..count {
        let to = from.reverse_bits() >> (usize::BITS - digits);
        if from < to {
            real.swap(from, to);
            imaginary.swap(from, to);
        }
    }
    let mut half = 1;
    while half < count {
        let (step_sin, step_cos) = (-PI / half as f32).sin_cos();
        for start in (0..count).step_by(2 * half) {
            let (mut cos, mut sin) = (1.0f32, 0.0f32);
            for a in start..start + half {
                let b = a + half;
                let turned_real = real[b] * cos - imaginary[b] * sin;
                let turned_imaginary = real[b] * sin + imaginary[b] * cos;
                real[b] = real[a] - turned_real;
                imaginary[b] = imaginary[a] - turned_imaginary;
                real[a] += turned_real;
                imaginary[a] += turned_imaginary;
                (cos, sin) = (cos * step_cos - sin * step_sin, cos * step_sin + sin * step_cos);
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(33);

    fn tone(hz: f32, amplitude: f32) -> Vec<f32> {
        (0..WINDOW * 2)
            .map(|i| amplitude * (TAU * hz * i as f32 / SAMPLE_RATE as f32).sin())
            .collect()
    }

    fn loudest(levels: [f32; BANDS]) -> usize {
        (0..BANDS).max_by(|&a, &b| levels[a].total_cmp(&levels[b])).unwrap()
    }

    #[test]
    fn a_pitch_lights_its_own_band() {
        let mut last = None;
        for hz in [60.0, 200.0, 1_000.0, 4_000.0, 10_000.0] {
            let mut spectrum = Spectrum::default();
            spectrum.push(&tone(hz, 0.5));
            let levels = spectrum.levels(FRAME);
            let band = loudest(levels);
            assert!(last.is_none_or(|last| band > last), "{hz} Hz: band {band}");
            assert!((levels[band] - 1.0).abs() < 0.01, "{levels:?}");
            let far = (band + BANDS / 2) % BANDS;
            assert!(levels[far] < 0.2, "{hz} Hz: {levels:?}");
            last = Some(band);
        }
    }

    #[test]
    fn a_quiet_song_fills_as_much_as_a_loud_one() {
        for amplitude in [0.9, 0.05] {
            let mut spectrum = Spectrum::default();
            spectrum.push(&tone(440.0, amplitude));
            let levels = spectrum.levels(FRAME);
            assert!(levels[loudest(levels)] > 0.99);
        }
    }

    #[test]
    fn silence_falls_to_nothing_and_a_hiss_stays_there() {
        let mut spectrum = Spectrum::default();
        spectrum.push(&tone(440.0, 0.5));
        assert!(spectrum.levels(FRAME).iter().any(|&level| level > 0.9));
        spectrum.push(&vec![0.0; WINDOW]);
        let falling = spectrum.levels(FRAME);
        assert!(falling[loudest(falling)] > 0.8, "not at once");
        for _ in 0..20 {
            spectrum.levels(FRAME);
        }
        assert!(spectrum.is_silent());
        spectrum.push(&tone(440.0, 0.000_05));
        spectrum.levels(FRAME);
        assert!(spectrum.is_silent());
    }
}
