/// Width of each notch at half power.
const WIDTH_HZ: f32 = 16.0;
const WHINE_HZ: f32 = 1000.0;
/// Under this, what the filter still holds is dropped (subnormal numbers are slow).
const NOTHING: f32 = 1e-15;

pub(super) struct WhineFilter {
    /// The last period: what repeats in it, averaged over the periods before.
    period: Vec<f32>,
    position: usize,
    /// How much of a period stays in the average at the next one.
    memory: f32,
}

impl WhineFilter {
    pub(super) fn new(sample_rate: f32) -> Self {
        Self {
            period: vec![0.0; (sample_rate / WHINE_HZ).round() as usize],
            position: 0,
            memory: (-std::f32::consts::PI * WIDTH_HZ / WHINE_HZ).exp(),
        }
    }

    pub(super) fn process(&mut self, sample: f32) -> f32 {
        let repeated = &mut self.period[self.position];
        let rest = sample - *repeated;
        *repeated += (1.0 - self.memory) * rest;
        if repeated.abs() < NOTHING {
            *repeated = 0.0;
        }
        self.position = (self.position + 1) % self.period.len();
        // Between the notches, exactly the level that came in.
        rest * (1.0 + self.memory) * 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, rms_db};

    fn left_of(frequency: f32) -> f32 {
        let input: Vec<f32> = (0..96_000)
            .map(|index| {
                (std::f64::consts::TAU * f64::from(frequency) * f64::from(index) / f64::from(RATE)).sin() as f32
            })
            .collect();
        let mut filter = WhineFilter::new(RATE);
        let output: Vec<f32> = input.iter().map(|&sample| filter.process(sample)).collect();
        rms_db(&output[48_000..]) - rms_db(&input[48_000..])
    }

    #[test]
    fn takes_out_the_whine_and_its_multiples_and_nothing_else() {
        // As far from the nominal pitch as clocks are.
        for frequency in [999.9, 1000.1, 3000.2, 8000.4] {
            assert!(left_of(frequency) < -18.0, "{frequency}: {}", left_of(frequency));
        }
        for frequency in [100.0, 220.0, 440.0, 950.0, 1040.0, 2500.0, 7950.0] {
            assert!(left_of(frequency).abs() < 0.2, "{frequency}: {}", left_of(frequency));
        }
    }
}
