//! Look-ahead limiter: the last stage, which guarantees that no sample goes above the ceiling,
//! without the distortion of clipping.
//!
//! The audio is delayed by the look-ahead time, so the gain can come down smoothly *before* a
//! peak arrives. For each sample, the gain that peak needs is `ceiling / |sample|`; the limiter
//! takes the smallest needed gain over the next `L` samples (sliding minimum), lets the gain rise
//! back slowly (release), then averages it over `L` samples. Every value averaged at the moment a
//! peak plays already includes that peak's gain, so the average is never above it: the ceiling
//! holds, and the gain moves in a smooth ramp.

use serde::Deserialize;

use super::{Effect, samples_in, smoothing};
use crate::level::from_dbfs;
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// `type = "limiter"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimiterSettings {
    pub enabled: bool,
    /// Highest sample level that comes out, in dBFS.
    pub ceiling_db: f32,
    /// How far ahead the limiter looks: longer is smoother, but delays the voice.
    pub lookahead_ms: f32,
    /// How fast the gain comes back after a peak.
    pub release_ms: f32,
}

impl Default for LimiterSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            ceiling_db: -1.0,
            lookahead_ms: 5.0,
            release_ms: 60.0,
        }
    }
}

impl LimiterSettings {
    /// Length of the look-ahead window, in samples (at least one): the delay is one less.
    pub fn lookahead_samples(&self, sample_rate: f32) -> usize {
        samples_in(self.lookahead_ms, sample_rate, 1)
    }

    pub fn validate(&self) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), 48_000.0)
    }
}

settings_fields!(LimiterSettings {
    ceiling_db: Dbfs, -30.0, 0.0, 0.1, main;
    lookahead_ms: Ms, 0.1, 20.0, 0.1, log;
    release_ms: Ms, 1.0, 2000.0, 1.0, log;
});

pub struct Limiter {
    ceiling: f32,
    /// Look-ahead in samples (`L`).
    length: usize,
    release: f32,
    /// Audio delayed by `L - 1` samples.
    delay: Vec<f32>,
    /// Sliding minimum of the needed gains: a monotonic queue in a ring of `L` slots, holding
    /// (sample number, gain) with gains increasing from front to back.
    queue: Vec<(u64, f32)>,
    queue_front: usize,
    queue_len: usize,
    /// Gain after the release, for the last `L` samples, and their sum.
    released: Vec<f32>,
    released_sum: f64,
    last_released: f32,
    position: usize,
    count: u64,
}

impl Limiter {
    pub fn new(settings: &LimiterSettings, sample_rate: f32) -> Self {
        let length = settings.lookahead_samples(sample_rate);
        Self {
            ceiling: from_dbfs(settings.ceiling_db),
            length,
            release: smoothing(settings.release_ms, sample_rate),
            delay: vec![0.0; length],
            queue: vec![(0, 1.0); length],
            queue_front: 0,
            queue_len: 0,
            released: vec![1.0; length],
            released_sum: length as f64,
            last_released: 1.0,
            position: 0,
            count: 0,
        }
    }

    /// Adds the gain sample `count` needs and returns the smallest one of the last `L`.
    fn sliding_minimum(&mut self, gain: f32) -> f32 {
        let slots = self.length;
        // Drop the front once it left the window.
        if self.queue_len > 0 && self.queue[self.queue_front].0 + slots as u64 <= self.count {
            self.queue_front = (self.queue_front + 1) % slots;
            self.queue_len -= 1;
        }
        // Drop from the back every gain that is not smaller than the new one: it can never be
        // the minimum again.
        while self.queue_len > 0 {
            let back = (self.queue_front + self.queue_len - 1) % slots;
            if self.queue[back].1 < gain {
                break;
            }
            self.queue_len -= 1;
        }
        let back = (self.queue_front + self.queue_len) % slots;
        self.queue[back] = (self.count, gain);
        self.queue_len += 1;
        self.queue[self.queue_front].1
    }
}

impl Effect for Limiter {
    fn process(&mut self, block: &mut [f32]) {
        let length = self.length;
        for sample in block.iter_mut() {
            let input = *sample;
            let magnitude = input.abs();
            let needed = if magnitude > self.ceiling {
                self.ceiling / magnitude
            } else {
                1.0
            };
            let minimum = self.sliding_minimum(needed);
            // Release: down at once, back up slowly; never above the minimum, so still safe.
            let released = if minimum < self.last_released {
                minimum
            } else {
                minimum + (self.last_released - minimum) * self.release
            };
            self.last_released = released;
            self.released_sum += f64::from(released) - f64::from(self.released[self.position]);
            self.released[self.position] = released;
            // Written first, then the next slot read: it holds the sample from L - 1 samples ago
            // (the one just written when L is 1).
            self.delay[self.position] = input;
            let delayed = self.delay[(self.position + 1) % length];
            self.position = (self.position + 1) % length;
            self.count += 1;
            if self.position == 0 {
                // Recompute the running sum now and then, so rounding errors cannot pile up.
                self.released_sum = self.released.iter().map(|&gain| f64::from(gain)).sum();
            }
            let gain = (self.released_sum / length as f64) as f32;
            // The average is mathematically below every needed gain; the clamp only absorbs
            // the last rounding error.
            *sample = (delayed * gain).clamp(-self.ceiling, self.ceiling);
        }
    }

    fn latency(&self) -> usize {
        self.length - 1
    }

    /// A new ceiling and release; the look-ahead stays (another one changes the delay: the
    /// limiter is then built again, `EffectSettings::retunes`).
    fn retune(&mut self, settings: &EffectSettings, sample_rate: f32) {
        if let EffectSettings::Limiter(settings) = settings {
            self.ceiling = from_dbfs(settings.ceiling_db);
            self.release = smoothing(settings.release_ms, sample_rate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, peak, sine};

    fn limiter() -> Limiter {
        Limiter::new(&LimiterSettings::default(), RATE)
    }

    #[test]
    fn never_goes_above_the_ceiling() {
        let mut limiter = limiter();
        // Noise peaking at +12 dBFS with sudden bursts.
        let mut signal = noise(4.0, 1.0, 7);
        for (index, sample) in signal.iter_mut().enumerate() {
            if (index / 4800) % 2 == 0 {
                *sample *= 0.01;
            }
        }
        limiter.process(&mut signal);
        assert!(peak(&signal) <= from_dbfs(-1.0) + 1e-7, "{}", peak(&signal));
    }

    #[test]
    fn quiet_audio_only_gets_delayed() {
        let mut limiter = limiter();
        let input = sine(440.0, 0.5, 0.2);
        let mut output = input.clone();
        limiter.process(&mut output);
        let delay = limiter.latency();
        assert_eq!(delay, 239);
        assert!(output[..delay].iter().all(|&x| x == 0.0));
        assert_eq!(&output[delay..], &input[..input.len() - delay]);
    }

    #[test]
    fn the_gain_ramps_down_before_a_peak_and_holds_it_at_the_ceiling() {
        let mut limiter = limiter();
        let mut signal = vec![0.1f32; 14_400];
        signal[2400] = 2.0;
        limiter.process(&mut signal);
        let delay = limiter.latency();
        let ceiling = from_dbfs(-1.0);
        // The peak comes out exactly at the ceiling.
        assert!((signal[2400 + delay] - ceiling).abs() < 1e-6);
        // The gain went down gradually over the look-ahead before it, without steps.
        let before = &signal[2400 + delay - 240..2400 + delay];
        assert!(before.windows(2).all(|pair| pair[1] <= pair[0] + 1e-9));
        assert!(before[0] > 0.099 && before[239] < 0.06);
        // And recovers afterwards.
        assert!((signal[14_399] - 0.1).abs() < 0.002);
    }

    #[test]
    fn any_block_size_gives_the_same_result() {
        let input = noise(3.0, 0.5, 3);
        let mut whole = input.clone();
        limiter().process(&mut whole);
        let mut pieces = input.clone();
        let mut limiter = limiter();
        let mut start = 0;
        for size in [1, 7, 480, 1000, 13].iter().cycle() {
            if start >= pieces.len() {
                break;
            }
            let end = (start + size).min(pieces.len());
            limiter.process(&mut pieces[start..end]);
            start = end;
        }
        assert_eq!(whole, pieces);
    }
}
