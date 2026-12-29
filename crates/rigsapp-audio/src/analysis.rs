//! What a recording sounds like, in numbers: levels, loudness, noise floor, spectrum, mains hum.
//!
//! The recording is cut into 50 ms windows. The quietest 10 % of them are taken as the
//! background noise (the pauses), the loudest 30 % as the voice: no need to know where the
//! speech is.

use std::f64::consts::PI;

use crate::dsp::{Biquad, BiquadKind};
use crate::level::{SILENCE_DBFS, to_dbfs};
use crate::loudness::integrated_lufs;
use crate::wav::WavSpec;

/// Length of the analysis windows.
pub const WINDOW_MS: u32 = 50;

/// Center frequencies of the octave bands of the spectrum.
pub const OCTAVE_BANDS: [f32; 10] = [
    31.5, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16_000.0,
];

/// Share of the windows taken as background noise, and as voice.
const NOISE_SHARE: f64 = 0.10;
const VOICE_SHARE: f64 = 0.30;

/// Mains hum frequencies looked for (50 Hz in Europe, 60 Hz in America, and their harmonics).
const HUM_FREQUENCIES: [f32; 8] = [50.0, 100.0, 150.0, 200.0, 60.0, 120.0, 180.0, 240.0];

#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    pub spec: WavSpec,
    pub frames: usize,
    /// Every channel carries the same sound (a mono microphone sent as stereo, like a Yeti):
    /// their difference is at least 30 dB below the signal.
    pub channels_alike: bool,
    pub peak_dbfs: f32,
    pub rms_dbfs: f32,
    /// Samples at full scale or above: the recording clipped there.
    pub clipped_samples: usize,
    pub dc_offset: f32,
    /// Integrated loudness of the mono mix (48 kHz only).
    pub loudness_lufs: Option<f32>,
    /// RMS level of the quietest 10 % of the windows: the background noise.
    pub noise_floor_dbfs: f32,
    /// RMS level of the loudest 30 % of the windows: the voice.
    pub voice_level_dbfs: f32,
    /// Level of each octave band (`OCTAVE_BANDS`) during the noise windows and the voice windows.
    pub noise_spectrum: Vec<f32>,
    pub voice_spectrum: Vec<f32>,
    /// Mains hum found in the quietest second.
    pub hum: Vec<Tone>,
}

/// A steady tone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tone {
    pub frequency: f32,
    /// Amplitude, in dBFS.
    pub level_dbfs: f32,
    /// How far it stands above the frequencies around it, in dB.
    pub prominence_db: f32,
}

/// Mono mix of interleaved samples: the average of the channels.
pub fn mono_mix(samples: &[f32], channels: u16) -> Vec<f32> {
    let channels = usize::from(channels.max(1));
    if channels == 1 {
        return samples.to_vec();
    }
    let scale = 1.0 / channels as f32;
    samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() * scale)
        .collect()
}

pub fn analyze(spec: WavSpec, samples: &[f32]) -> Analysis {
    let channels = usize::from(spec.channels.max(1));
    let mono = mono_mix(samples, spec.channels);
    let peak = samples.iter().fold(0.0f32, |peak, &x| peak.max(x.abs()));
    let power = mean_square(&mono);
    let window = (spec.sample_rate * WINDOW_MS / 1000).max(1) as usize;

    // Window powers, then the windows sorted from quietest to loudest.
    let windows: Vec<f64> = mono.chunks(window).map(mean_square).collect();
    let mut order: Vec<usize> = (0..windows.len()).collect();
    order.sort_by(|&a, &b| windows[a].total_cmp(&windows[b]));
    let share = |part: f64| ((windows.len() as f64 * part).ceil() as usize).clamp(1, windows.len().max(1));
    let noise: Vec<usize> = order.iter().copied().take(share(NOISE_SHARE)).collect();
    let voice: Vec<usize> = order.iter().rev().copied().take(share(VOICE_SHARE)).collect();
    let level_of = |powers: &[f64], picked: &[usize]| {
        if picked.is_empty() {
            return SILENCE_DBFS;
        }
        power_db(picked.iter().map(|&index| powers[index]).sum::<f64>() / picked.len() as f64)
    };

    let mut noise_spectrum = Vec::new();
    let mut voice_spectrum = Vec::new();
    for &center in OCTAVE_BANDS.iter().filter(|&&f| f < 0.45 * spec.sample_rate as f32) {
        let mut band = Biquad::new(
            BiquadKind::BandPass,
            spec.sample_rate as f32,
            center,
            std::f32::consts::SQRT_2,
            0.0,
        );
        let band_windows: Vec<f64> = mono
            .chunks(window)
            .map(|chunk| {
                chunk
                    .iter()
                    .map(|&x| f64::from(band.process_sample(x)).powi(2))
                    .sum::<f64>()
                    / chunk.len() as f64
            })
            .collect();
        noise_spectrum.push(level_of(&band_windows, &noise));
        voice_spectrum.push(level_of(&band_windows, &voice));
    }

    let difference = if channels > 1 {
        samples
            .chunks_exact(channels)
            .map(|frame| {
                frame[1..]
                    .iter()
                    .map(|&x| f64::from(x - frame[0]).powi(2))
                    .fold(0.0, f64::max)
            })
            .sum::<f64>()
            / mono.len().max(1) as f64
    } else {
        0.0
    };

    Analysis {
        spec,
        frames: mono.len(),
        channels_alike: channels > 1 && power > 0.0 && power_db(difference) < power_db(power) - 30.0,
        peak_dbfs: to_dbfs(peak),
        rms_dbfs: power_db(power),
        clipped_samples: samples.iter().filter(|x| x.abs() >= 0.999).count(),
        dc_offset: (mono.iter().map(|&x| f64::from(x)).sum::<f64>() / mono.len().max(1) as f64) as f32,
        loudness_lufs: integrated_lufs(&mono, spec.sample_rate),
        noise_floor_dbfs: level_of(&windows, &noise),
        voice_level_dbfs: level_of(&windows, &voice),
        noise_spectrum,
        voice_spectrum,
        hum: find_hum(&mono, &windows, window, spec.sample_rate),
    }
}

/// Looks for mains hum in the quietest second of the recording, where the voice does not hide it.
fn find_hum(mono: &[f32], windows: &[f64], window: usize, sample_rate: u32) -> Vec<Tone> {
    let per_second = (1000 / WINDOW_MS) as usize;
    if windows.len() < per_second {
        return Vec::new();
    }
    let quietest = (0..=windows.len() - per_second)
        .min_by(|&a, &b| {
            let sum = |start: usize| windows[start..start + per_second].iter().sum::<f64>();
            sum(a).total_cmp(&sum(b))
        })
        .unwrap_or(0);
    let start = quietest * window;
    let second = &mono[start..(start + sample_rate as usize).min(mono.len())];
    let amplitude = |frequency: f32| goertzel_amplitude(second, frequency, sample_rate);
    HUM_FREQUENCIES
        .iter()
        .filter_map(|&frequency| {
            let level = to_dbfs(amplitude(frequency));
            // The bins around, a few hertz away (1 Hz resolution over one second).
            let around: Vec<f32> = [-7.0, -4.0, 4.0, 7.0]
                .iter()
                .map(|offset| amplitude(frequency + offset))
                .collect();
            let around_db = to_dbfs((around.iter().map(|a| a * a).sum::<f32>() / around.len() as f32).sqrt());
            let prominence = level - around_db;
            (level > -100.0 && prominence >= 10.0).then_some(Tone {
                frequency,
                level_dbfs: level,
                prominence_db: prominence,
            })
        })
        .collect()
}

/// Amplitude of the `frequency` component of `samples` (Goertzel algorithm: one bin of a DFT).
fn goertzel_amplitude(samples: &[f32], frequency: f32, sample_rate: u32) -> f32 {
    let coefficient = 2.0 * (2.0 * PI * f64::from(frequency) / f64::from(sample_rate)).cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in samples {
        let s0 = f64::from(x) + coefficient * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = (s1 * s1 + s2 * s2 - coefficient * s1 * s2).max(0.0);
    (2.0 * power.sqrt() / samples.len().max(1) as f64) as f32
}

fn mean_square(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / samples.len() as f64
}

fn power_db(power: f64) -> f32 {
    if power <= 0.0 {
        SILENCE_DBFS
    } else {
        ((10.0 * power.log10()) as f32).max(SILENCE_DBFS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{noise, sine};
    use crate::wav::SampleFormat;

    fn spec(channels: u16) -> WavSpec {
        WavSpec {
            sample_rate: 48_000,
            channels,
            format: SampleFormat::Float32,
        }
    }

    /// 4 s: one second of faint hum and noise, then "speech" (a 300 Hz tone) on top.
    fn recording() -> Vec<f32> {
        let mut audio = noise(0.0005, 4.0, 1);
        for (sample, hum) in audio.iter_mut().zip(sine(50.0, 0.003, 4.0)) {
            *sample += hum;
        }
        for (sample, voice) in audio[48_000..].iter_mut().zip(sine(300.0, 0.2, 3.0)) {
            *sample += voice;
        }
        audio
    }

    #[test]
    fn measures_noise_voice_spectrum_and_hum() {
        let analysis = analyze(spec(1), &recording());
        assert_eq!(analysis.frames, 192_000);
        assert!(!analysis.channels_alike);
        assert!(
            (analysis.peak_dbfs - to_dbfs(0.2035)).abs() < 0.2,
            "{}",
            analysis.peak_dbfs
        );
        // Voice: a 0.2 sine is -17 dBFS RMS. Noise: the hum (-53.5 dBFS RMS) dominates.
        assert!(
            (analysis.voice_level_dbfs - -17.0).abs() < 0.2,
            "{}",
            analysis.voice_level_dbfs
        );
        assert!(
            (analysis.noise_floor_dbfs - -53.0).abs() < 1.0,
            "{}",
            analysis.noise_floor_dbfs
        );
        // The voice sits in the 250 Hz band; the noise windows are dominated by the 63 Hz band.
        let loudest = |spectrum: &[f32]| {
            let index = (0..spectrum.len())
                .max_by(|&a, &b| spectrum[a].total_cmp(&spectrum[b]))
                .unwrap();
            OCTAVE_BANDS[index]
        };
        assert_eq!(loudest(&analysis.voice_spectrum), 250.0);
        assert_eq!(loudest(&analysis.noise_spectrum), 63.0);
        assert_eq!(analysis.hum.len(), 1, "{:?}", analysis.hum);
        assert_eq!(analysis.hum[0].frequency, 50.0);
        assert!((analysis.hum[0].level_dbfs - to_dbfs(0.003)).abs() < 0.5);
        assert!(analysis.loudness_lufs.is_some());
        assert_eq!(analysis.clipped_samples, 0);
    }

    #[test]
    fn notices_a_mono_microphone_sent_as_stereo_and_clipping() {
        let mono = recording();
        let stereo: Vec<f32> = mono.iter().flat_map(|&x| [x, x]).collect();
        let analysis = analyze(spec(2), &stereo);
        assert!(analysis.channels_alike);
        assert_eq!(mono_mix(&stereo, 2), mono);
        let different: Vec<f32> = mono.iter().zip(noise(0.2, 4.0, 2)).flat_map(|(&x, n)| [x, n]).collect();
        assert!(!analyze(spec(2), &different).channels_alike);
        let clipped = analyze(spec(1), &[0.5, 1.0, -1.0, 0.2]);
        assert_eq!(clipped.clipped_samples, 2);
        assert!(clipped.hum.is_empty());
    }
}
