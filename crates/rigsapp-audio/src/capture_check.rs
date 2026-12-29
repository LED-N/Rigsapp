//! Whether a program that records "the sound of every program" also gets what Rigsapp plays
//! into an output: Discord sharing a whole screen with sound, OBS capturing an application's
//! sound. Windows offers it program by program ("process loopback": its audio engine taps the
//! streams of each process, whatever the output). A stream opened in exclusive mode skips the
//! audio engine, and may escape it.
//!
//! `rigsapp-cli audio capture-check` plays a quiet tone into the output, once in each mode, and
//! measures it in such a capture of its own sound (`check_program_capture`, Windows only). This
//! module holds what needs no device: the tone, its measurement, the conversion to a device's
//! own sample format.

use std::time::{Duration, Instant};

/// The tone played: 1 kHz falls exactly on a bin of the measurement at 48 kHz.
pub const TONE_HZ: f64 = 1000.0;
/// -30 dBFS (peak of the sine): quiet, and far above the noise of the capture.
pub const TONE_AMPLITUDE: f32 = 0.031_623;
/// Measured in blocks of 100 ms at 48 kHz.
pub const BLOCK: usize = 4800;
/// The capture runs this long before the tone: what it gets without it.
pub const BEFORE: Duration = Duration::from_millis(600);
/// How long the tone plays.
pub const PLAYING: Duration = Duration::from_millis(1500);
/// Blocks that end this soon after the tone started are left out: they may hold silence still.
pub const SETTLE: Duration = Duration::from_millis(300);
/// A level that low means nothing was captured.
const NOTHING_DBFS: f32 = -70.0;
/// The tone must stand this far above what was there before.
const MARGIN_DB: f32 = 20.0;
const SILENCE_DBFS: f32 = -200.0;

/// How the tone is played into the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayMode {
    /// Through the Windows audio engine, mixed with other programs (as Rigsapp plays today).
    Shared,
    /// Straight to the driver, alone on the device.
    Exclusive,
}

/// What the capture of the program's own sound got.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureCheck {
    /// How the output was opened (mode, format).
    pub format: String,
    /// The tone's level in the capture while it played (median of the blocks), and at the same
    /// frequency before (the loudest block); `None` without any block.
    pub playing_dbfs: Option<f32>,
    pub before_dbfs: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The capture got the tone: a program recording every program would hear it.
    Captured,
    NotCaptured,
    /// The capture delivered nothing while the tone played.
    Unknown,
}

impl CaptureCheck {
    /// From the blocks measured (when each ended, the tone's amplitude) and when the tone played.
    pub fn new(format: String, blocks: &[(Instant, f32)], start: Instant, end: Instant) -> Self {
        let before = blocks
            .iter()
            .filter(|(time, _)| *time < start)
            .map(|(_, amplitude)| *amplitude)
            .reduce(f32::max);
        let mut playing: Vec<f32> = blocks
            .iter()
            .filter(|(time, _)| *time >= start + SETTLE && *time <= end)
            .map(|(_, amplitude)| *amplitude)
            .collect();
        playing.sort_by(f32::total_cmp);
        Self {
            format,
            playing_dbfs: playing.get(playing.len() / 2).copied().map(dbfs),
            before_dbfs: before.map(dbfs),
        }
    }

    pub fn verdict(&self) -> Verdict {
        match self.playing_dbfs {
            None => Verdict::Unknown,
            Some(playing) => {
                let before = self.before_dbfs.unwrap_or(SILENCE_DBFS);
                if playing > NOTHING_DBFS && playing > before + MARGIN_DB {
                    Verdict::Captured
                } else {
                    Verdict::NotCaptured
                }
            }
        }
    }
}

/// Peak level of a sine of `amplitude`.
fn dbfs(amplitude: f32) -> f32 {
    if amplitude > 0.0 {
        (20.0 * amplitude.log10()).max(SILENCE_DBFS)
    } else {
        SILENCE_DBFS
    }
}

/// The 1 kHz sine, faded in over 10 ms (no click).
pub struct Tone {
    phase: f64,
    step: f64,
    fade: u32,
    played: u32,
}

impl Tone {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            phase: 0.0,
            step: std::f64::consts::TAU * TONE_HZ / f64::from(sample_rate),
            fade: sample_rate / 100,
            played: 0,
        }
    }

    pub fn next_sample(&mut self) -> f32 {
        let gain = (self.played as f32 / self.fade as f32).min(1.0);
        self.played = self.played.saturating_add(1);
        let sample = self.phase.sin() as f32 * TONE_AMPLITUDE * gain;
        self.phase = (self.phase + self.step) % std::f64::consts::TAU;
        sample
    }
}

/// The amplitude of the 1 kHz sine in `block` (mono, at `sample_rate`): one bin of a Fourier
/// transform, computed alone (Goertzel's algorithm).
pub fn tone_amplitude(block: &[f32], sample_rate: u32) -> f32 {
    if block.is_empty() {
        return 0.0;
    }
    let coefficient = 2.0 * (std::f64::consts::TAU * TONE_HZ / f64::from(sample_rate)).cos();
    let (mut previous, mut before_previous) = (0.0f64, 0.0f64);
    for &sample in block {
        let current = f64::from(sample) + coefficient * previous - before_previous;
        before_previous = previous;
        previous = current;
    }
    let power = previous * previous + before_previous * before_previous - coefficient * previous * before_previous;
    (2.0 * power.max(0.0).sqrt() / block.len() as f64) as f32
}

/// Gathers captured audio into blocks and measures the tone in each.
pub struct ToneMeter {
    channels: usize,
    block: Vec<f32>,
    blocks: Vec<(Instant, f32)>,
}

impl ToneMeter {
    pub fn new(channels: usize) -> Self {
        Self {
            channels: channels.max(1),
            block: Vec::with_capacity(BLOCK),
            blocks: Vec::new(),
        }
    }

    /// Interleaved samples at 48 kHz, captured at `now`.
    pub fn push(&mut self, samples: &[f32], now: Instant) {
        for frame in samples.chunks_exact(self.channels) {
            self.block.push(frame.iter().sum::<f32>() / self.channels as f32);
            if self.block.len() == BLOCK {
                self.blocks.push((now, tone_amplitude(&self.block, crate::SAMPLE_RATE)));
                self.block.clear();
            }
        }
    }

    pub fn into_blocks(self) -> Vec<(Instant, f32)> {
        self.blocks
    }
}

/// How a device stores a sample, in exclusive mode (no conversion by Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleLayout {
    pub float: bool,
    /// Bits each sample takes (8 × its bytes).
    pub container_bits: u16,
    /// Bits that carry the sample, the highest ones of the container.
    pub valid_bits: u16,
}

impl SampleLayout {
    /// Those tried in exclusive mode, best first.
    pub const CANDIDATES: [Self; 5] = [
        Self::new(true, 32, 32),
        Self::new(false, 32, 32),
        Self::new(false, 32, 24),
        Self::new(false, 24, 24),
        Self::new(false, 16, 16),
    ];

    pub const fn new(float: bool, container_bits: u16, valid_bits: u16) -> Self {
        Self {
            float,
            container_bits,
            valid_bits,
        }
    }

    pub fn bytes(self) -> usize {
        usize::from(self.container_bits / 8)
    }

    /// Writes `value` (-1 to 1) into `out` (`bytes()` long), little-endian.
    pub fn write(self, value: f32, out: &mut [u8]) {
        if self.float {
            out.copy_from_slice(&value.to_le_bytes());
            return;
        }
        let full = (1i64 << (self.valid_bits - 1)) as f64;
        let integer = (f64::from(value) * full).round().clamp(-full, full - 1.0) as i64;
        let left_justified = integer << (self.container_bits - self.valid_bits);
        out.copy_from_slice(&left_justified.to_le_bytes()[..self.bytes()]);
    }

    pub fn describe(self) -> String {
        match (self.float, self.container_bits == self.valid_bits) {
            (true, _) => format!("{}-bit float", self.container_bits),
            (false, true) => format!("{}-bit PCM", self.valid_bits),
            (false, false) => format!("{}-bit PCM in {} bits", self.valid_bits, self.container_bits),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_the_tone_and_not_its_neighbours() {
        let mut tone = Tone::new(48_000);
        // Past the fade-in.
        for _ in 0..480 {
            tone.next_sample();
        }
        let block: Vec<f32> = (0..BLOCK).map(|_| tone.next_sample()).collect();
        let level = dbfs(tone_amplitude(&block, 48_000));
        assert!((level + 30.0).abs() < 0.1, "{level}");
        // 1.2 kHz, as loud: almost nothing on the 1 kHz bin.
        let other: Vec<f32> = (0..BLOCK)
            .map(|n| (std::f64::consts::TAU * 1200.0 * n as f64 / 48_000.0).sin() as f32 * TONE_AMPLITUDE)
            .collect();
        assert!(dbfs(tone_amplitude(&other, 48_000)) < -100.0);
        assert_eq!(dbfs(tone_amplitude(&[0.0; BLOCK], 48_000)), SILENCE_DBFS);
    }

    #[test]
    fn tells_a_captured_tone_from_noise() {
        let start = Instant::now();
        let end = start + PLAYING;
        let at = |ms: u64| start + Duration::from_millis(ms);
        let before = start - Duration::from_millis(200);
        let blocks = [
            (before, 0.0001),
            (at(100), 0.01), // the tone starting: left out
            (at(400), TONE_AMPLITUDE),
            (at(500), TONE_AMPLITUDE),
            (at(600), TONE_AMPLITUDE * 0.9),
            (end + Duration::from_millis(100), 0.0), // after: left out
        ];
        let check = CaptureCheck::new("test".to_owned(), &blocks, start, end);
        assert_eq!(check.verdict(), Verdict::Captured);
        assert!((check.playing_dbfs.unwrap() + 30.0).abs() < 0.1);
        assert!((check.before_dbfs.unwrap() + 80.0).abs() < 0.1);

        let silent = [(before, 0.0), (at(400), 0.0), (at(500), 0.0)];
        let check = CaptureCheck::new("test".to_owned(), &silent, start, end);
        assert_eq!(check.verdict(), Verdict::NotCaptured);
        // Music playing in another program: as loud before as during.
        let music = [(before, 0.01), (at(400), 0.012)];
        assert_eq!(
            CaptureCheck::new("test".to_owned(), &music, start, end).verdict(),
            Verdict::NotCaptured
        );
        assert_eq!(
            CaptureCheck::new("test".to_owned(), &[(before, 0.0)], start, end).verdict(),
            Verdict::Unknown
        );
    }

    #[test]
    fn the_meter_mixes_channels_into_blocks() {
        let mut meter = ToneMeter::new(2);
        let mut tone = Tone::new(48_000);
        let now = Instant::now();
        let samples: Vec<f32> = (0..BLOCK * 2 + 10)
            .flat_map(|_| {
                let sample = tone.next_sample();
                [sample, sample]
            })
            .collect();
        meter.push(&samples, now);
        let blocks = meter.into_blocks();
        assert_eq!(blocks.len(), 2);
        assert!((dbfs(blocks[1].1) + 30.0).abs() < 0.1);
    }

    #[test]
    fn writes_samples_in_the_devices_format() {
        let mut out = [0u8; 4];
        SampleLayout::new(true, 32, 32).write(0.5, &mut out);
        assert_eq!(f32::from_le_bytes(out), 0.5);
        SampleLayout::new(false, 32, 24).write(0.5, &mut out);
        assert_eq!(i32::from_le_bytes(out), 0x40_0000 << 8);
        SampleLayout::new(false, 32, 32).write(-1.0, &mut out);
        assert_eq!(i32::from_le_bytes(out), i32::MIN);
        SampleLayout::new(false, 32, 32).write(1.0, &mut out);
        assert_eq!(i32::from_le_bytes(out), i32::MAX);
        let mut packed = [0u8; 3];
        SampleLayout::new(false, 24, 24).write(-0.5, &mut packed);
        assert_eq!(packed, [0x00, 0x00, 0xC0]);
        let mut short = [0u8; 2];
        SampleLayout::new(false, 16, 16).write(0.25, &mut short);
        assert_eq!(i16::from_le_bytes(short), 0x2000);
        assert_eq!(SampleLayout::new(false, 32, 24).describe(), "24-bit PCM in 32 bits");
    }
}
