//! Second-order IIR filter ("biquad"), the building block of every equalizer and filter here.
//!
//! Coefficients follow the formulas of Robert Bristow-Johnson's "Audio EQ Cookbook" (a public
//! reference document). The filter runs in transposed direct form II with its state in `f64`:
//! low frequencies at 48 kHz put the poles very close to the unit circle, where `f32` state
//! would add audible noise and drift.

use std::f64::consts::PI;

/// Shape of a biquad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiquadKind {
    /// Keeps what is below the frequency.
    LowPass,
    /// Keeps what is above the frequency.
    HighPass,
    /// Keeps a band around the frequency (0 dB at its center).
    BandPass,
    /// Removes a narrow band around the frequency.
    Notch,
    /// Raises or lowers a band around the frequency (bell).
    Peak,
    /// Raises or lowers everything below the frequency.
    LowShelf,
    /// Raises or lowers everything above the frequency.
    HighShelf,
}

/// State values below this are flushed to zero after each block: after a long silence the
/// state would otherwise decay into subnormal numbers, which the CPU handles very slowly.
const FLUSH_BELOW: f64 = 1e-25;

#[derive(Debug, Clone)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    s1: f64,
    s2: f64,
}

impl Biquad {
    /// `gain_db` only matters for `Peak` and the shelves; `q` sets the width (0.707: the
    /// flattest response for the pass filters and shelves).
    pub fn new(kind: BiquadKind, sample_rate: f32, frequency: f32, q: f32, gain_db: f32) -> Self {
        let w0 = 2.0 * PI * f64::from(frequency) / f64::from(sample_rate);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * f64::from(q));
        // Amplitude for the peak and shelf filters (square root of the linear gain).
        let a = 10f64.powf(f64::from(gain_db) / 40.0);
        let shelf = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match kind {
            BiquadKind::LowPass => (
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            BiquadKind::HighPass => (
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            BiquadKind::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            BiquadKind::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            BiquadKind::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            BiquadKind::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + shelf),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - shelf),
                (a + 1.0) + (a - 1.0) * cos + shelf,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - shelf,
            ),
            BiquadKind::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + shelf),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - shelf),
                (a + 1.0) - (a - 1.0) * cos + shelf,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - shelf,
            ),
        };
        Self::from_coefficients([b0 / a0, b1 / a0, b2 / a0], [a1 / a0, a2 / a0])
    }

    /// A filter from normalized coefficients (`a0` = 1): `b` for the input, `a` for the feedback.
    pub fn from_coefficients(b: [f64; 3], a: [f64; 2]) -> Self {
        Self {
            b0: b[0],
            b1: b[1],
            b2: b[2],
            a1: a[0],
            a2: a[1],
            s1: 0.0,
            s2: 0.0,
        }
    }

    /// Takes the coefficients of `other` and keeps its own state: the filter changes shape
    /// while running, without starting from silence.
    pub fn take_shape(&mut self, other: &Biquad) {
        self.b0 = other.b0;
        self.b1 = other.b1;
        self.b2 = other.b2;
        self.a1 = other.a1;
        self.a2 = other.a2;
    }

    #[inline]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let x = f64::from(input);
        let y = self.b0 * x + self.s1;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y as f32
    }

    pub fn process(&mut self, block: &mut [f32]) {
        for sample in block.iter_mut() {
            *sample = self.process_sample(*sample);
        }
        self.flush();
    }

    /// Flushes tiny state values to zero (see `FLUSH_BELOW`); call it once per block.
    pub fn flush(&mut self) {
        if self.s1.abs() < FLUSH_BELOW {
            self.s1 = 0.0;
        }
        if self.s2.abs() < FLUSH_BELOW {
            self.s2 = 0.0;
        }
    }

    /// Gain of the filter at `frequency`, in dB, computed from its coefficients.
    pub fn magnitude_db(&self, frequency: f32, sample_rate: f32) -> f64 {
        let w = 2.0 * PI * f64::from(frequency) / f64::from(sample_rate);
        // H(e^jw) = (b0 + b1 e^-jw + b2 e^-2jw) / (1 + a1 e^-jw + a2 e^-2jw)
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let num = (self.b0 + self.b1 * c1 + self.b2 * c2, -(self.b1 * s1 + self.b2 * s2));
        let den = (1.0 + self.a1 * c1 + self.a2 * c2, -(self.a1 * s1 + self.a2 * s2));
        let power = (num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1);
        10.0 * power.log10()
    }
}

/// A Butterworth low-pass or high-pass filter of an even `order` (2, 4, 6, 8: 12 to 48 dB per
/// octave) as a series of biquads, -3 dB at `frequency`.
pub fn butterworth(kind: BiquadKind, sample_rate: f32, frequency: f32, order: usize) -> Vec<Biquad> {
    debug_assert!(matches!(kind, BiquadKind::LowPass | BiquadKind::HighPass));
    debug_assert!(order >= 2 && order % 2 == 0);
    (0..order / 2)
        .map(|k| Biquad::new(kind, sample_rate, frequency, butterworth_q(order, k), 0.0))
        .collect()
}

/// Quality factor of the biquad `k` (from 0 to `order / 2 - 1`) of a Butterworth filter: its
/// poles sit evenly on a half circle, and each pair of conjugate poles is one biquad, of
/// quality factor 1 / (2 sin(angle)).
pub fn butterworth_q(order: usize, k: usize) -> f32 {
    let angle = PI * (2 * k + 1) as f64 / (2 * order) as f64;
    (1.0 / (2.0 * angle.sin())) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, rms_db, sine};

    /// Gain measured by filtering a sine (after the filter settled), in dB.
    fn measured_gain(filters: &mut [Biquad], frequency: f32) -> f32 {
        let mut signal = sine(frequency, 0.5, 1.0);
        for filter in filters.iter_mut() {
            filter.process(&mut signal);
        }
        let settled = &signal[signal.len() / 2..];
        rms_db(settled) - rms_db(&sine(frequency, 0.5, 0.5))
    }

    fn close(actual: f64, expected: f64, tolerance: f64) {
        assert!((actual - expected).abs() <= tolerance, "{actual} vs {expected}");
    }

    #[test]
    fn peak_and_shelves_reach_their_gain() {
        let peak = Biquad::new(BiquadKind::Peak, RATE, 1000.0, 1.0, 6.0);
        close(peak.magnitude_db(1000.0, RATE), 6.0, 0.01);
        close(peak.magnitude_db(50.0, RATE), 0.0, 0.1);
        let low = Biquad::new(BiquadKind::LowShelf, RATE, 200.0, 0.707, -4.0);
        close(low.magnitude_db(20.0, RATE), -4.0, 0.05);
        close(low.magnitude_db(200.0, RATE), -2.0, 0.05);
        close(low.magnitude_db(5000.0, RATE), 0.0, 0.05);
        let high = Biquad::new(BiquadKind::HighShelf, RATE, 8000.0, 0.707, 3.0);
        close(high.magnitude_db(20_000.0, RATE), 3.0, 0.2);
        close(high.magnitude_db(100.0, RATE), 0.0, 0.05);
        let notch = Biquad::new(BiquadKind::Notch, RATE, 50.0, 10.0, 0.0);
        assert!(notch.magnitude_db(50.0, RATE) < -60.0);
        close(notch.magnitude_db(500.0, RATE), 0.0, 0.05);
    }

    #[test]
    fn the_signal_follows_the_computed_response() {
        for (kind, frequency, q, gain) in [
            (BiquadKind::Peak, 3000.0, 1.5, 5.0),
            (BiquadKind::HighPass, 100.0, 0.707, 0.0),
            (BiquadKind::LowShelf, 300.0, 0.707, -6.0),
        ] {
            for probe in [60.0, 300.0, 3000.0, 9000.0] {
                let mut filter = [Biquad::new(kind, RATE, frequency, q, gain)];
                let expected = filter[0].magnitude_db(probe, RATE);
                close(f64::from(measured_gain(&mut filter, probe)), expected, 0.05);
            }
        }
    }

    #[test]
    fn butterworth_filters_have_the_expected_slope() {
        let mut high = butterworth(BiquadKind::HighPass, RATE, 80.0, 4);
        let response = |filters: &[Biquad], frequency| filters.iter().map(|f| f.magnitude_db(frequency, RATE)).sum();
        close(response(&high, 80.0), -3.01, 0.05);
        // One octave below the cutoff, an order-4 Butterworth filter is down 10 log10(1 + 2^8) dB.
        close(response(&high, 40.0), -24.1, 0.1);
        close(response(&high, 1000.0), 0.0, 0.01);
        close(f64::from(measured_gain(&mut high, 40.0)), -24.1, 0.15);
        let low = butterworth(BiquadKind::LowPass, RATE, 10_000.0, 2);
        close(response(&low, 10_000.0), -3.01, 0.05);
        close(response(&low, 100.0), 0.0, 0.01);
    }

    #[test]
    fn silence_flushes_the_state() {
        let mut filter = Biquad::new(BiquadKind::HighPass, RATE, 20.0, 0.707, 0.0);
        let mut block = sine(100.0, 1.0, 0.1);
        filter.process(&mut block);
        for _ in 0..2000 {
            filter.process(&mut [0.0; 480]);
        }
        assert_eq!((filter.s1, filter.s2), (0.0, 0.0));
    }
}
