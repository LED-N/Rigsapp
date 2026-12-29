//! The sounds of the soundboard on disk: any audio file the user picks, turned once into what
//! the soundboard plays (mono, 48 kHz, 16-bit WAV), without the silence around it and at the
//! loudness of the voice. The user's file is only read; playing needs no decoder.
//!
//! WAV files are read here; the rest (MP3, M4A, WMA, FLAC, the sound of a video…) by Windows
//! (`media_file.rs`).

use std::fmt;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rigsapp_core::storage;

use crate::board::Sound;
use crate::loudness::integrated_lufs;
use crate::wav::{self, SampleFormat, WavSpec, WavWriter};
use crate::{Error, SAMPLE_RATE};

/// The longest sound: 17 MB in memory while it plays.
pub const MAX_LENGTH: Duration = Duration::from_secs(180);

/// About where the presets bring the voice (-32 to -26 LUFS): a sound is neither lost under it
/// nor startles the others.
const LOUDNESS_LUFS: f32 = -28.0;
const MAX_BOOST_DB: f32 = 20.0;
const PEAK: f32 = 0.891; // -1 dBFS

/// Silence kept around a sound, and its fades.
const BEFORE_MS: usize = 5;
const AFTER_MS: usize = 60;
const FADE_IN_MS: usize = 1;
const FADE_OUT_MS: usize = 10;

/// Resampling: a Kaiser-windowed sinc, `HALF_WIDTH` zero crossings on each side.
const HALF_WIDTH: f64 = 24.0;
const KAISER_BETA: f64 = 9.0;

/// Why a file did not become a sound.
#[derive(Debug)]
pub enum Refusal {
    /// Longer than [`MAX_LENGTH`].
    TooLong,
    /// Nothing is heard in it.
    Silent,
    /// Not an audio file that Windows can read, or a damaged one.
    Unreadable(Error),
    /// The sound could not be written.
    NotKept(Error),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "it is longer than {} minutes", MAX_LENGTH.as_secs() / 60),
            Self::Silent => f.write_str("nothing is heard in it"),
            Self::Unreadable(error) => write!(f, "it cannot be read ({error})"),
            Self::NotKept(error) => write!(f, "the sound could not be kept ({error})"),
        }
    }
}

/// A sound kept by [`import`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// What names its file: made from what is heard, so the same sound added twice, or on another
    /// PC, has the same one.
    pub id: String,
    pub length: Duration,
}

/// Turns `file` into a sound of `folder`. Takes a second or so for a long file.
pub fn import(file: &Path, folder: &Path) -> Result<Imported, Refusal> {
    let (rate, samples) = decode(file)?;
    let samples = prepared(&resampled(&samples, rate)).ok_or(Refusal::Silent)?;
    let sound = Imported {
        id: name_of(&samples),
        length: Duration::from_secs_f64(samples.len() as f64 / f64::from(SAMPLE_RATE)),
    };
    let path = path_of(folder, &sound.id).ok_or(Refusal::Silent)?;
    if !path.is_file() {
        write(&path, &samples).map_err(Refusal::NotKept)?;
    }
    Ok(sound)
}

/// The file of the sound `id`; `None`: this is not the name of a sound.
pub fn path_of(folder: &Path, id: &str) -> Option<PathBuf> {
    let valid = id.len() == 16
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    valid.then(|| folder.join(format!("{id}.wav")))
}

/// Reads a sound kept by [`import`].
pub fn read(folder: &Path, id: &str) -> Result<Sound, Error> {
    let path = path_of(folder, id).ok_or_else(|| Error::Format(format!("{id} names no sound")))?;
    let (spec, samples) = wav::read_file(&path)?;
    if spec.sample_rate != SAMPLE_RATE || spec.channels != 1 {
        return Err(Error::Format(format!("{} is not a sound of RigsApp", path.display())));
    }
    Ok(Sound::new(&samples))
}

fn write(path: &Path, samples: &[f32]) -> Result<(), Error> {
    let spec = WavSpec {
        sample_rate: SAMPLE_RATE,
        channels: 1,
        format: SampleFormat::Int16,
    };
    let mut writer = WavWriter::new(Cursor::new(Vec::new()), spec)?;
    writer.write(samples)?;
    storage::atomic(path, &writer.finish()?.into_inner())?;
    Ok(())
}

/// The file's sound, mixed down to mono, at its own rate.
fn decode(file: &Path) -> Result<(u32, Vec<f32>), Refusal> {
    let is_wav = file
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"));
    let known = is_wav.then(|| wav::read_mono(file, MAX_LENGTH, to_mono).ok()).flatten();
    let (rate, samples) = match known {
        Some(None) => return Err(Refusal::TooLong),
        Some(Some(read)) => read,
        // A little more than the longest sound tells that it is too long.
        None => media_file::decode(file, MAX_LENGTH + Duration::from_secs(1)).map_err(Refusal::Unreadable)?,
    };
    if !(4_000..=384_000).contains(&rate) {
        let error = Error::Format(format!("a sample rate of {rate} Hz is not supported"));
        return Err(Refusal::Unreadable(error));
    }
    if samples.len() as u64 > MAX_LENGTH.as_secs() * u64::from(rate) {
        return Err(Refusal::TooLong);
    }
    Ok((rate, samples))
}

/// The mean of the channels. A damaged file may hold values that are no numbers.
pub(crate) fn to_mono(samples: &[f32], channels: usize) -> Vec<f32> {
    samples
        .chunks_exact(channels.max(1))
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .map(|sample| if sample.is_finite() { sample } else { 0.0 })
        .collect()
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// `samples` brought from `rate` to `SAMPLE_RATE`.
fn resampled(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == SAMPLE_RATE || samples.is_empty() {
        return samples.to_vec();
    }
    // Every `up` output samples, the positions between the input samples come back.
    let divisor = gcd(rate, SAMPLE_RATE);
    let (up, down) = ((SAMPLE_RATE / divisor) as usize, (rate / divisor) as usize);
    // Going down in rate, what the new one cannot hold is filtered out.
    let cutoff = (f64::from(SAMPLE_RATE) / f64::from(rate)).min(1.0) * 0.95;
    let half = (HALF_WIDTH / cutoff).ceil() as usize;
    let taps = 2 * half;
    // The usual rates have at most 640 positions; an odd one gets the nearest of 1024.
    let phases = up.min(1024);
    let mut filters = Vec::with_capacity(phases * taps);
    for phase in 0..phases {
        let start = filters.len();
        let offset = phase as f64 / phases as f64;
        for tap in 0..taps {
            let x = tap as f64 - (half - 1) as f64 - offset;
            filters.push((sinc(x * cutoff) * kaiser(x / half as f64)) as f32);
        }
        // The same level at each position.
        let sum: f32 = filters[start..].iter().sum();
        filters[start..].iter_mut().for_each(|value| *value /= sum);
    }
    let count = samples.len() * up / down;
    (0..count)
        .map(|index| {
            let position = index * down;
            let (whole, phase) = (position / up, (position % up) * phases / up);
            let filter = &filters[phase * taps..][..taps];
            let first = (whole + 1).saturating_sub(half);
            let skipped = first + half - 1 - whole;
            let available = &samples[first.min(samples.len())..];
            filter[skipped..].iter().zip(available).map(|(a, b)| a * b).sum()
        })
        .collect()
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        return 1.0;
    }
    let angle = std::f64::consts::PI * x;
    angle.sin() / angle
}

/// The window at `x` from its middle (0) to its ends (-1 and 1).
fn kaiser(x: f64) -> f64 {
    let bessel = |x: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x / (2.0 * f64::from(k))).powi(2);
            sum += term;
        }
        sum
    };
    bessel(KAISER_BETA * (1.0 - x * x).max(0.0).sqrt()) / bessel(KAISER_BETA)
}

/// Without the silence around it, faded at both ends, at the wanted loudness. `None`: silence.
fn prepared(samples: &[f32]) -> Option<Vec<f32>> {
    let peak = samples.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    if peak < 0.001 {
        return None;
    }
    // Heard: within 48 dB of its loudest moment.
    let heard = |sample: &f32| sample.abs() > peak * 0.004;
    let first = samples.iter().position(heard)?;
    let last = samples.iter().rposition(heard)?;
    let ms = SAMPLE_RATE as usize / 1000;
    let end = (last + 1 + AFTER_MS * ms).min(samples.len());
    let mut kept = samples[first.saturating_sub(BEFORE_MS * ms)..end].to_vec();

    // The measure needs 400 ms: a shorter sound is measured said several times over.
    let shortest = SAMPLE_RATE as usize / 2;
    let loudness = if kept.len() < shortest {
        let repeated: Vec<f32> = kept.iter().copied().cycle().take(shortest).collect();
        integrated_lufs(&repeated, SAMPLE_RATE)
    } else {
        integrated_lufs(&kept, SAMPLE_RATE)
    };
    let boost = (LOUDNESS_LUFS - loudness.unwrap_or(LOUDNESS_LUFS)).min(MAX_BOOST_DB);
    let gain = 10.0_f32.powf(boost / 20.0).min(PEAK / peak);
    let count = kept.len();
    for (index, sample) in kept.iter_mut().enumerate() {
        let start = index as f32 / (FADE_IN_MS * ms) as f32;
        let stop = (count - 1 - index) as f32 / (FADE_OUT_MS * ms) as f32;
        *sample *= gain * start.min(stop).min(1.0);
    }
    Some(kept)
}

/// FNV-1a of what the file will hold.
fn name_of(samples: &[f32]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for sample in samples {
        for byte in ((sample * 32767.0).round() as i16).to_le_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

#[cfg(windows)]
use crate::media_file;

#[cfg(not(windows))]
mod media_file {
    use super::{Duration, Error, Path};

    pub fn decode(_: &Path, _: Duration) -> Result<(u32, Vec<f32>), Error> {
        Err(Error::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn sine(rate: u32, frequency: f32, amplitude: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|n| amplitude * (std::f32::consts::TAU * frequency * n as f32 / rate as f32).sin())
            .collect()
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("rigsapp-sounds-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn stereo_file(folder: &Path, name: &str, rate: u32, samples: &[f32]) -> PathBuf {
        let path = folder.join(name);
        let spec = WavSpec {
            sample_rate: rate,
            channels: 2,
            format: SampleFormat::Int16,
        };
        let mut writer = WavWriter::create(&path, spec).unwrap();
        let both: Vec<f32> = samples.iter().flat_map(|&sample| [sample, sample]).collect();
        writer.write(&both).unwrap();
        writer.finish().unwrap();
        path
    }

    #[test]
    fn any_rate_becomes_48_khz_without_changing_the_tone() {
        for rate in [8_000, 11_025, 22_050, 32_000, 44_100, 44_056, 96_000, 192_000] {
            let out = resampled(&sine(rate, 997.0, 0.5, 0.5), rate);
            assert!(out.len().abs_diff(24_000) <= 6, "{rate}: {}", out.len());
            let wanted = sine(SAMPLE_RATE, 997.0, 0.5, 0.5);
            let error = out[2000..22_000]
                .iter()
                .zip(&wanted[2000..])
                .fold(0.0_f32, |error, (a, b)| error.max((a - b).abs()));
            assert!(error < 0.002, "{rate}: {error}");
        }
        // What 48 kHz cannot hold does not come back as another tone.
        let out = resampled(&sine(96_000, 30_000.0, 0.5, 0.2), 96_000);
        assert!(out[1000..8000].iter().all(|sample| sample.abs() < 0.001));
    }

    #[test]
    fn a_file_becomes_a_sound_without_its_silence_at_the_loudness_of_the_voice() {
        let folder = folder("import");
        let mut samples = vec![0.0; 44_100];
        samples.extend(sine(44_100, 997.0, 0.02, 1.0));
        samples.extend(vec![0.0; 44_100]);
        let file = stereo_file(&folder, "quiet.WAV", 44_100, &samples);
        let sound = import(&file, &folder).unwrap();
        assert!(sound.length.as_secs_f64() > 1.0 && sound.length.as_secs_f64() < 1.1);
        let (spec, kept) = wav::read_file(&path_of(&folder, &sound.id).unwrap()).unwrap();
        assert_eq!((spec.channels, spec.sample_rate), (1, SAMPLE_RATE));
        let loudness = integrated_lufs(&kept, SAMPLE_RATE).unwrap();
        assert!((loudness - LOUDNESS_LUFS).abs() < 0.5, "{loudness}");
        assert_eq!(read(&folder, &sound.id).unwrap().duration(), sound.length);
        // The same one again, under another name.
        let again = stereo_file(&folder, "copy.wav", 44_100, &samples);
        assert_eq!(import(&again, &folder).unwrap(), sound);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_that_lasts_too_long_is_not_read_whole() {
        let folder = folder("long");
        let file = stereo_file(&folder, "long.wav", 8_000, &vec![0.1; 8_000 * 181]);
        assert!(matches!(import(&file, &folder), Err(Refusal::TooLong)));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_short_loud_sound_is_brought_down() {
        let kept = prepared(&sine(SAMPLE_RATE, 997.0, 1.0, 0.1)).unwrap();
        let peak = kept.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!((0.04..0.08).contains(&peak), "{peak}");
        // A click in silence is not brought up past what an output takes.
        let mut click = vec![0.0001; 48_000];
        click[24_000] = 0.9;
        let peak = prepared(&click).unwrap().iter().fold(0.0_f32, |a, b| a.max(b.abs()));
        assert!(peak <= PEAK + 1e-4, "{peak}");
    }

    #[test]
    fn says_why_a_file_is_refused() {
        let folder = folder("refused");
        let silent = stereo_file(&folder, "silent.wav", 48_000, &[0.0; 4800]);
        assert!(matches!(import(&silent, &folder), Err(Refusal::Silent)));
        let long = stereo_file(&folder, "long.wav", 8_000, &vec![0.1; 8_000 * 181]);
        assert!(matches!(import(&long, &folder), Err(Refusal::TooLong)));
        let text = folder.join("text.wav");
        fs::write(&text, "hello").unwrap();
        assert!(matches!(import(&text, &folder), Err(Refusal::Unreadable(_))));
        assert!(path_of(&folder, "../../secret").is_none());
        assert!(path_of(&folder, "0123456789ABCDEF").is_none());
        fs::remove_dir_all(folder).unwrap();
    }
}
