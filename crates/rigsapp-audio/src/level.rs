//! Signal levels in dBFS (decibels relative to full scale: 0 dBFS is the loudest sample a
//! float stream can carry without clipping, ±1.0).

/// Level reported for digital silence.
pub const SILENCE_DBFS: f32 = -120.0;

/// Converts a linear amplitude to dBFS (`SILENCE_DBFS` for 0).
pub fn to_dbfs(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        SILENCE_DBFS
    } else {
        (20.0 * amplitude.log10()).max(SILENCE_DBFS)
    }
}

/// Converts dBFS to a linear amplitude.
pub fn from_dbfs(dbfs: f32) -> f32 {
    10f32.powf(dbfs / 20.0)
}

/// Share of the original signal to mix back so that an effect never lowers it by more than
/// `most_db` (100: nothing is mixed back).
pub fn dry_share(most_db: f32) -> f32 {
    if most_db >= 100.0 { 0.0 } else { from_dbfs(-most_db) }
}

/// Peak and RMS (average power) of the samples added so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LevelMeter {
    peak: f32,
    sum_of_squares: f64,
    count: u64,
}

impl LevelMeter {
    pub fn add(&mut self, samples: &[f32]) {
        for &sample in samples {
            self.peak = self.peak.max(sample.abs());
            self.sum_of_squares += f64::from(sample) * f64::from(sample);
        }
        self.count += samples.len() as u64;
    }

    /// Number of samples added (all channels).
    pub fn count(&self) -> u64 {
        self.count
    }

    pub fn peak_dbfs(&self) -> f32 {
        to_dbfs(self.peak)
    }

    pub fn rms_dbfs(&self) -> f32 {
        if self.count == 0 {
            return SILENCE_DBFS;
        }
        // The mean power fits an f32 once divided: the precision lost is far below 0.01 dB.
        let mean_square = (self.sum_of_squares / self.count as f64) as f32;
        to_dbfs(mean_square.sqrt())
    }
}

/// Lowest RMS level over windows of `window` samples (interleaved, so a multiple of the
/// channel count): the noise floor, provided the recording has a moment of silence.
pub fn quietest_window_dbfs(samples: &[f32], window: usize) -> Option<f32> {
    if window == 0 {
        return None;
    }
    samples
        .chunks_exact(window)
        .map(|chunk| {
            let mut meter = LevelMeter::default();
            meter.add(chunk);
            meter.rms_dbfs()
        })
        .reduce(f32::min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn converts_between_linear_and_dbfs() {
        assert!(close(to_dbfs(1.0), 0.0));
        assert!(close(to_dbfs(0.5), -6.02));
        assert!(close(to_dbfs(0.1), -20.0));
        assert_eq!(to_dbfs(0.0), SILENCE_DBFS);
        assert_eq!(to_dbfs(1e-9), SILENCE_DBFS);
        assert!(close(from_dbfs(-6.0206), 0.5));
        assert!(close(from_dbfs(to_dbfs(0.25)), 0.25));
    }

    #[test]
    fn measures_peak_and_rms() {
        // A full-scale sine has an RMS of 1/√2, i.e. -3.01 dBFS.
        let sine: Vec<f32> = (0..48_000)
            .map(|n| (2.0 * std::f32::consts::PI * 1000.0 * n as f32 / 48_000.0).sin())
            .collect();
        let mut meter = LevelMeter::default();
        meter.add(&sine[..24_000]);
        meter.add(&sine[24_000..]);
        assert_eq!(meter.count(), 48_000);
        assert!(close(meter.peak_dbfs(), 0.0), "{}", meter.peak_dbfs());
        assert!(close(meter.rms_dbfs(), -3.01), "{}", meter.rms_dbfs());
        assert_eq!(LevelMeter::default().rms_dbfs(), SILENCE_DBFS);
        assert_eq!(LevelMeter::default().peak_dbfs(), SILENCE_DBFS);
    }

    #[test]
    fn finds_the_noise_floor() {
        let mut samples = vec![0.5f32; 1000];
        samples.extend(std::iter::repeat_n(0.001f32, 1000));
        samples.extend(std::iter::repeat_n(-0.25f32, 1000));
        assert!(close(quietest_window_dbfs(&samples, 500).unwrap(), -60.0));
        assert_eq!(quietest_window_dbfs(&samples[..10], 500), None);
        assert_eq!(quietest_window_dbfs(&samples, 0), None);
    }
}
