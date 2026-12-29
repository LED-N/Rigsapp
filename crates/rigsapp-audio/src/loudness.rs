//! Perceived loudness in LUFS, as defined by ITU-R BS.1770-4 (the measure behind the loudness
//! targets of streaming services and broadcasters).
//!
//! The signal is "K-weighted" (a high shelf that mimics the head, then a high-pass), its power
//! measured over 400 ms blocks every 100 ms, and the quiet blocks left out: those under
//! -70 LUFS, then those 10 LU below the loudness of the rest. Pauses therefore do not lower the
//! result. Rigsapp measures the mono mix it processes, as one channel.

use crate::dsp::Biquad;

/// Loudness of `samples` (mono, 48 kHz), or `None` when the sample rate differs, the audio is
/// shorter than one 400 ms block, or it is all silence.
pub fn integrated_lufs(samples: &[f32], sample_rate: u32) -> Option<f32> {
    if sample_rate != 48_000 {
        return None;
    }
    // K-weighting coefficients for 48 kHz, as published in BS.1770-4.
    let mut shelf = Biquad::from_coefficients(
        [1.535_124_859_586_97, -2.691_696_189_406_38, 1.198_392_810_852_85],
        [-1.690_659_293_182_41, 0.732_480_774_215_85],
    );
    let mut high_pass = Biquad::from_coefficients([1.0, -2.0, 1.0], [-1.990_047_454_833_98, 0.990_072_250_366_21]);
    // Power of each 100 ms step; a block is 4 consecutive steps.
    let step = 4_800;
    let steps: Vec<f64> = samples
        .chunks_exact(step)
        .map(|chunk| {
            chunk
                .iter()
                .map(|&x| f64::from(high_pass.process_sample(shelf.process_sample(x))).powi(2))
                .sum::<f64>()
        })
        .collect();
    let blocks: Vec<f64> = steps
        .windows(4)
        .map(|w| w.iter().sum::<f64>() / (4 * step) as f64)
        .collect();
    let loudness = |power: f64| -0.691 + 10.0 * power.log10();
    let mean_over = |threshold: f64| {
        let kept: Vec<f64> = blocks
            .iter()
            .copied()
            .filter(|&p| p > 0.0 && loudness(p) > threshold)
            .collect();
        (!kept.is_empty()).then(|| kept.iter().sum::<f64>() / kept.len() as f64)
    };
    let absolute = mean_over(-70.0)?;
    let relative = mean_over(loudness(absolute) - 10.0)?;
    Some(loudness(relative) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::sine;

    #[test]
    fn a_full_scale_997_hz_sine_is_minus_3_lufs() {
        // The reference of the standard: a 0 dBFS 997 Hz sine in one channel reads -3.01 LUFS.
        let loudness = integrated_lufs(&sine(997.0, 1.0, 5.0), 48_000).unwrap();
        assert!((loudness - -3.01).abs() < 0.05, "{loudness}");
        let loudness = integrated_lufs(&sine(997.0, 0.1, 5.0), 48_000).unwrap();
        assert!((loudness - -23.01).abs() < 0.05, "{loudness}");
    }

    #[test]
    fn pauses_do_not_lower_the_result() {
        let mut speech_like = sine(997.0, 0.1, 3.0);
        speech_like.extend(vec![0.0; 48_000 * 3]);
        speech_like.extend(sine(997.0, 0.1, 3.0));
        let loudness = integrated_lufs(&speech_like, 48_000).unwrap();
        // Only the blocks straddling the edges of the pause count a little silence.
        assert!((loudness - -23.01).abs() < 0.3, "{loudness}");
    }

    #[test]
    fn needs_48_khz_and_some_sound() {
        assert!(integrated_lufs(&sine(997.0, 0.1, 5.0), 44_100).is_none());
        assert!(integrated_lufs(&[0.0; 96_000], 48_000).is_none());
        assert!(integrated_lufs(&sine(997.0, 0.1, 0.3), 48_000).is_none());
    }
}
