//! WAV files: reference recordings of the microphone and offline processing.
//!
//! Written by hand rather than with a crate: Rigsapp only needs uncompressed audio, which is a
//! short header followed by the samples. Layout written:
//!
//! ```text
//! RIFF <size> WAVE
//!   fmt  <16|18>  format tag (1 PCM, 3 float), channels, sample rate, bytes per second,
//!                 bytes per frame, bits per sample [, extra size 0 for float]
//!   fact 4        number of frames (float only: the specification asks for it)
//!   data <size>   interleaved little-endian samples (+ 1 padding byte if the size is odd)
//! ```
//!
//! Reading also accepts WAVE_FORMAT_EXTENSIBLE files and skips unknown chunks (LIST…). A whole
//! file is read in memory: fine for recordings of a few minutes (11 MB per minute in 48 kHz
//! stereo float).

use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use crate::Error;

const FORMAT_PCM: u16 = 1;
const FORMAT_IEEE_FLOAT: u16 = 3;
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Bytes 2-15 of the KSDATAFORMAT_SUBTYPE_* GUIDs of WAVE_FORMAT_EXTENSIBLE, as stored in a file;
/// bytes 0-1 carry the plain format tag.
const EXTENSIBLE_GUID_TAIL: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

/// RIFF sizes are 32-bit: a WAV file cannot hold more (about 3 h 6 min in 48 kHz stereo float).
const MAX_DATA_BYTES: u64 = u32::MAX as u64 - 128;

/// How each sample is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    Int16,
    Int24,
    Int32,
    /// What Windows hands over: no conversion, no clipping above 0 dBFS.
    Float32,
}

impl SampleFormat {
    pub fn bits(self) -> u16 {
        match self {
            Self::Int16 => 16,
            Self::Int24 => 24,
            Self::Int32 | Self::Float32 => 32,
        }
    }

    fn bytes(self) -> u16 {
        self.bits() / 8
    }

    fn tag(self) -> u16 {
        match self {
            Self::Float32 => FORMAT_IEEE_FLOAT,
            _ => FORMAT_PCM,
        }
    }
}

impl fmt::Display for SampleFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Float32 => f.write_str("32-bit float"),
            other => write!(f, "{}-bit", other.bits()),
        }
    }
}

/// Shape of the audio in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavSpec {
    pub sample_rate: u32,
    pub channels: u16,
    pub format: SampleFormat,
}

impl WavSpec {
    /// Bytes per frame (one sample of every channel).
    fn block_align(&self) -> u16 {
        self.channels * self.format.bytes()
    }

    fn validate(&self) -> Result<(), Error> {
        if self.channels == 0 || self.channels > 64 {
            return Err(Error::Format(format!("{} channels is not supported", self.channels)));
        }
        if self.sample_rate == 0 || self.sample_rate > 768_000 {
            return Err(Error::Format(format!(
                "a sample rate of {} Hz is not supported",
                self.sample_rate
            )));
        }
        Ok(())
    }
}

/// Writes a WAV file as samples arrive. Call [`WavWriter::finish`] at the end; meanwhile,
/// [`WavWriter::update_header`] keeps the file readable if the program is stopped abruptly.
///
/// Generic over its output (`W: Write + Seek`, like a C++ template constrained to streams that
/// can write and seek): a file in the program, a `Vec<u8>` in the tests.
pub struct WavWriter<W: Write + Seek> {
    out: W,
    spec: WavSpec,
    /// Position of "RIFF" in `out`.
    start: u64,
    data_bytes: u64,
    /// Conversion buffer, reused from one write to the next.
    encoded: Vec<u8>,
}

impl WavWriter<BufWriter<File>> {
    /// Creates `path`, which must not exist yet: a recording never overwrites a file.
    pub fn create_new(path: &Path, spec: WavSpec) -> Result<Self, Error> {
        spec.validate()?;
        let file = File::create_new(path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => {
                Error::Format(format!("{} already exists: choose another name", path.display()))
            }
            _ => Error::Io(error),
        })?;
        Self::new(BufWriter::new(file), spec)
    }

    /// Creates `path`, replacing the file if it exists: only for files Rigsapp derives from
    /// another one, never for recordings.
    pub fn create(path: &Path, spec: WavSpec) -> Result<Self, Error> {
        spec.validate()?;
        Self::new(BufWriter::new(File::create(path)?), spec)
    }
}

impl<W: Write + Seek> WavWriter<W> {
    pub fn new(mut out: W, spec: WavSpec) -> Result<Self, Error> {
        spec.validate()?;
        let start = out.stream_position()?;
        let mut writer = Self {
            out,
            spec,
            start,
            data_bytes: 0,
            encoded: Vec::new(),
        };
        let header = writer.header();
        writer.out.write_all(&header)?;
        Ok(writer)
    }

    pub fn spec(&self) -> WavSpec {
        self.spec
    }

    /// Frames written so far.
    pub fn frames(&self) -> u64 {
        self.data_bytes / u64::from(self.spec.block_align())
    }

    /// Appends interleaved samples (±1.0 is full scale; integer formats clip beyond).
    pub fn write(&mut self, samples: &[f32]) -> Result<(), Error> {
        self.encoded.clear();
        encode(self.spec.format, samples, &mut self.encoded);
        let len = self.encoded.len() as u64;
        if self.data_bytes + len > MAX_DATA_BYTES {
            return Err(Error::Format(
                "the WAV file reached its 4 GB limit: recording stopped".to_owned(),
            ));
        }
        self.out.write_all(&self.encoded)?;
        self.data_bytes += len;
        Ok(())
    }

    /// Writes the current sizes in the header, so the file is complete up to here.
    pub fn update_header(&mut self) -> Result<(), Error> {
        let end = self.out.stream_position()?;
        self.out.seek(SeekFrom::Start(self.start))?;
        let header = self.header();
        self.out.write_all(&header)?;
        self.out.seek(SeekFrom::Start(end))?;
        self.out.flush()?;
        Ok(())
    }

    /// Pads the data to an even size, writes the final header and returns the output.
    pub fn finish(mut self) -> Result<W, Error> {
        if self.data_bytes % 2 == 1 {
            self.out.write_all(&[0])?;
        }
        self.update_header()?;
        Ok(self.out)
    }

    fn header(&self) -> Vec<u8> {
        let float = self.spec.format == SampleFormat::Float32;
        let fmt_len: u32 = if float { 18 } else { 16 };
        let header_len = 12 + 8 + fmt_len + if float { 12 } else { 0 } + 8;
        // Both sizes stay below 4 GB: `write` refuses to go beyond MAX_DATA_BYTES.
        let data_len = self.data_bytes as u32;
        let riff_len = header_len - 8 + data_len + data_len % 2;
        let block_align = self.spec.block_align();

        let mut header = Vec::with_capacity(header_len as usize);
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&riff_len.to_le_bytes());
        header.extend_from_slice(b"WAVE");
        header.extend_from_slice(b"fmt ");
        header.extend_from_slice(&fmt_len.to_le_bytes());
        header.extend_from_slice(&self.spec.format.tag().to_le_bytes());
        header.extend_from_slice(&self.spec.channels.to_le_bytes());
        header.extend_from_slice(&self.spec.sample_rate.to_le_bytes());
        header.extend_from_slice(&(self.spec.sample_rate * u32::from(block_align)).to_le_bytes());
        header.extend_from_slice(&block_align.to_le_bytes());
        header.extend_from_slice(&self.spec.format.bits().to_le_bytes());
        if float {
            header.extend_from_slice(&0u16.to_le_bytes());
            header.extend_from_slice(b"fact");
            header.extend_from_slice(&4u32.to_le_bytes());
            header.extend_from_slice(&(self.frames() as u32).to_le_bytes());
        }
        header.extend_from_slice(b"data");
        header.extend_from_slice(&data_len.to_le_bytes());
        header
    }
}

/// Reads a whole WAV file: its shape and its interleaved samples (±1.0 is full scale).
pub fn read_file(path: &Path) -> Result<(WavSpec, Vec<f32>), Error> {
    read(open(path)?)
}

fn open(path: &Path) -> Result<BufReader<File>, Error> {
    let file = File::open(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Error::Format(format!("{} does not exist", path.display())),
        _ => Error::Io(error),
    })?;
    Ok(BufReader::new(file))
}

/// Reads a WAV file a piece at a time, mixed down to mono by `mix` (interleaved samples, number of
/// channels): its rate and its samples. `None`: it lasts more than `longest`, and was not read
/// further.
pub fn read_mono(
    path: &Path,
    longest: Duration,
    mix: impl Fn(&[f32], usize) -> Vec<f32>,
) -> Result<Option<(u32, Vec<f32>)>, Error> {
    const PIECE_FRAMES: usize = 32 * 1024;
    let mut input = open(path)?;
    let (spec, size) = data_of(&mut input)?;
    let most = longest.as_secs() * u64::from(spec.sample_rate);
    let block = usize::from(spec.block_align());
    let mut data = input.take(u64::from(size));
    let (mut mono, mut bytes) = (Vec::new(), Vec::new());
    loop {
        bytes.clear();
        (&mut data)
            .take((PIECE_FRAMES * block) as u64)
            .read_to_end(&mut bytes)?;
        let whole = bytes.len() - bytes.len() % block;
        if whole == 0 {
            return Ok(Some((spec.sample_rate, mono)));
        }
        mono.extend(mix(&decode(spec.format, &bytes[..whole]), usize::from(spec.channels)));
        if mono.len() as u64 > most {
            return Ok(None);
        }
    }
}

/// Reads a WAV stream. A data chunk cut short (a recording stopped abruptly) is read up to its
/// last whole frame.
pub fn read<R: Read>(mut input: R) -> Result<(WavSpec, Vec<f32>), Error> {
    let (spec, size) = data_of(&mut input)?;
    let mut bytes = Vec::new();
    input.take(u64::from(size)).read_to_end(&mut bytes)?;
    let whole = bytes.len() - bytes.len() % usize::from(spec.block_align());
    Ok((spec, decode(spec.format, &bytes[..whole])))
}

/// Goes to the samples of a WAV stream: its shape, and how many bytes of them it announces.
fn data_of<R: Read>(mut input: &mut R) -> Result<(WavSpec, u32), Error> {
    let mut riff = [0u8; 12];
    read_exact_or(input, &mut riff, "not a WAV file: too short")?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err(Error::Format("not a WAV file (no RIFF/WAVE header)".to_owned()));
    }
    let mut spec = None;
    loop {
        let mut chunk = [0u8; 8];
        match input.read_exact(&mut chunk) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(Error::Io(error)),
        }
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let padded = u64::from(size) + u64::from(size % 2);
        match &chunk[0..4] {
            b"fmt " => {
                if !(16..=1024).contains(&size) {
                    return Err(Error::Format(format!("invalid WAV format chunk ({size} bytes)")));
                }
                let mut bytes = vec![0u8; padded as usize];
                read_exact_or(input, &mut bytes, "WAV file cut short in its format chunk")?;
                spec = Some(parse_format(&bytes[..size as usize])?);
            }
            b"data" => {
                let spec = spec.ok_or_else(|| Error::Format("WAV data comes before its format".to_owned()))?;
                return Ok((spec, size));
            }
            _ => {
                io::copy(&mut (&mut input).take(padded), &mut io::sink())?;
            }
        }
    }
    Err(Error::Format("no audio data in the WAV file".to_owned()))
}

fn read_exact_or<R: Read>(input: &mut R, buffer: &mut [u8], short: &str) -> Result<(), Error> {
    input.read_exact(buffer).map_err(|error| match error.kind() {
        io::ErrorKind::UnexpectedEof => Error::Format(short.to_owned()),
        _ => Error::Io(error),
    })
}

fn parse_format(bytes: &[u8]) -> Result<WavSpec, Error> {
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let mut tag = u16_at(0);
    let channels = u16_at(2);
    let sample_rate = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let block_align = u16_at(12);
    let bits = u16_at(14);
    if tag == FORMAT_EXTENSIBLE {
        if bytes.len() < 40 {
            return Err(Error::Format("invalid WAVE_FORMAT_EXTENSIBLE chunk".to_owned()));
        }
        if bytes[26..40] != EXTENSIBLE_GUID_TAIL {
            return Err(Error::Format("unsupported WAV sub-format".to_owned()));
        }
        tag = u16_at(24);
    }
    let format = match (tag, bits) {
        (FORMAT_PCM, 16) => SampleFormat::Int16,
        (FORMAT_PCM, 24) => SampleFormat::Int24,
        (FORMAT_PCM, 32) => SampleFormat::Int32,
        (FORMAT_IEEE_FLOAT, 32) => SampleFormat::Float32,
        _ => {
            return Err(Error::Format(format!(
                "unsupported WAV encoding (format {tag}, {bits} bits): use 16-, 24- or 32-bit PCM, \
                 or 32-bit float"
            )));
        }
    };
    let spec = WavSpec {
        sample_rate,
        channels,
        format,
    };
    spec.validate()?;
    if block_align != spec.block_align() {
        return Err(Error::Format(format!(
            "inconsistent WAV header: {block_align} bytes per frame for {channels} channels of {format}"
        )));
    }
    Ok(spec)
}

/// Clamps to full scale for integer formats; NaN becomes silence.
fn clamp(sample: f32) -> f32 {
    if sample.is_nan() { 0.0 } else { sample.clamp(-1.0, 1.0) }
}

fn encode(format: SampleFormat, samples: &[f32], out: &mut Vec<u8>) {
    out.reserve(samples.len() * usize::from(format.bytes()));
    for &sample in samples {
        match format {
            SampleFormat::Int16 => {
                let value = (clamp(sample) * 32_767.0).round() as i16;
                out.extend_from_slice(&value.to_le_bytes());
            }
            SampleFormat::Int24 => {
                let value = (clamp(sample) * 8_388_607.0).round() as i32;
                out.extend_from_slice(&value.to_le_bytes()[..3]);
            }
            SampleFormat::Int32 => {
                let value = (f64::from(clamp(sample)) * 2_147_483_647.0).round() as i32;
                out.extend_from_slice(&value.to_le_bytes());
            }
            SampleFormat::Float32 => out.extend_from_slice(&sample.to_le_bytes()),
        }
    }
}

fn decode(format: SampleFormat, bytes: &[u8]) -> Vec<f32> {
    match format {
        SampleFormat::Int16 => bytes
            .chunks_exact(2)
            .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0)
            .collect(),
        // The 3 bytes go to the top of an i32; the arithmetic shift brings the sign down.
        SampleFormat::Int24 => bytes
            .chunks_exact(3)
            .map(|b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0)
            .collect(),
        SampleFormat::Int32 => bytes
            .chunks_exact(4)
            .map(|b| (f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 2_147_483_648.0) as f32)
            .collect(),
        SampleFormat::Float32 => bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn spec(channels: u16, format: SampleFormat) -> WavSpec {
        WavSpec {
            sample_rate: 48_000,
            channels,
            format,
        }
    }

    fn write_all(spec: WavSpec, samples: &[f32]) -> Vec<u8> {
        let mut writer = WavWriter::new(Cursor::new(Vec::new()), spec).unwrap();
        writer.write(samples).unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn writes_a_float_header_with_a_fact_chunk() {
        let bytes = write_all(spec(2, SampleFormat::Float32), &[0.5, -0.5, 0.25, 1.5]);
        assert_eq!(bytes.len(), 58 + 16);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32_at(&bytes, 4), 58 - 8 + 16);
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u32_at(&bytes, 16), 18);
        assert_eq!(&bytes[20..24], &[3, 0, 2, 0]); // float, 2 channels
        assert_eq!(u32_at(&bytes, 24), 48_000);
        assert_eq!(u32_at(&bytes, 28), 48_000 * 8);
        assert_eq!(&bytes[32..38], &[8, 0, 32, 0, 0, 0]); // 8 bytes per frame, 32 bits, cbSize 0
        assert_eq!(&bytes[38..42], b"fact");
        assert_eq!(u32_at(&bytes, 46), 2); // frames
        assert_eq!(&bytes[50..54], b"data");
        assert_eq!(u32_at(&bytes, 54), 16);
        assert_eq!(&bytes[58..62], &0.5f32.to_le_bytes());
    }

    #[test]
    fn writes_a_plain_pcm_header() {
        let bytes = write_all(spec(1, SampleFormat::Int16), &[1.0, -1.0]);
        assert_eq!(bytes.len(), 44 + 4);
        assert_eq!(u32_at(&bytes, 16), 16);
        assert_eq!(&bytes[20..22], &[1, 0]);
        assert_eq!(&bytes[36..40], b"data");
        assert_eq!(&bytes[44..48], &[0xFF, 0x7F, 0x01, 0x80]); // 32767, -32767
    }

    #[test]
    fn round_trips_every_format() {
        let samples = [-1.0, -0.5, 0.0, 0.25, 0.999, 1e-4];
        // Integers are written ×(2^(n-1) - 1) and read ÷2^(n-1) (the usual convention, which keeps
        // -1.0 and +1.0 symmetric): rounding plus that scale differ by up to 2 steps.
        for (format, tolerance) in [
            (SampleFormat::Int16, 2.0 / 32_768.0),
            (SampleFormat::Int24, 2.0 / 8_388_608.0),
            (SampleFormat::Int32, 1e-7),
            (SampleFormat::Float32, 0.0),
        ] {
            let bytes = write_all(spec(2, format), &samples);
            let (read_spec, read_samples) = read(Cursor::new(bytes)).unwrap();
            assert_eq!(read_spec, spec(2, format));
            assert_eq!(read_samples.len(), samples.len());
            for (a, b) in samples.iter().zip(&read_samples) {
                assert!((a - b).abs() <= tolerance, "{format}: {a} became {b}");
            }
        }
    }

    #[test]
    fn clips_integer_formats_but_not_float() {
        let loud = [1.5, -2.0, f32::NAN];
        let (_, int) = read(Cursor::new(write_all(spec(1, SampleFormat::Int16), &loud))).unwrap();
        assert_eq!(int, [32_767.0 / 32_768.0, -32_767.0 / 32_768.0, 0.0]);
        let (_, float) = read(Cursor::new(write_all(spec(1, SampleFormat::Float32), &loud[..2]))).unwrap();
        assert_eq!(float, [1.5, -2.0]);
    }

    #[test]
    fn pads_odd_data_to_an_even_size() {
        let bytes = write_all(spec(1, SampleFormat::Int24), &[0.5]);
        assert_eq!(bytes.len(), 44 + 3 + 1);
        assert_eq!(u32_at(&bytes, 4), 40);
        assert_eq!(u32_at(&bytes, 40), 3);
        assert_eq!(read(Cursor::new(bytes)).unwrap().1.len(), 1);
    }

    #[test]
    fn keeps_the_file_readable_while_recording() {
        let mut writer = WavWriter::new(Cursor::new(Vec::new()), spec(2, SampleFormat::Float32)).unwrap();
        writer.write(&[0.1, 0.2, 0.3, 0.4]).unwrap();
        writer.update_header().unwrap();
        // What a reader sees if the program stops right now.
        let snapshot = writer.out.get_ref().clone();
        assert_eq!(read(Cursor::new(snapshot)).unwrap().1, [0.1, 0.2, 0.3, 0.4]);
        writer.write(&[0.5, 0.6]).unwrap();
        assert_eq!(writer.frames(), 3);
        let bytes = writer.finish().unwrap().into_inner();
        assert_eq!(read(Cursor::new(bytes)).unwrap().1.len(), 6);
    }

    #[test]
    fn refuses_to_go_beyond_the_size_limit() {
        let mut writer = WavWriter::new(Cursor::new(Vec::new()), spec(1, SampleFormat::Float32)).unwrap();
        writer.data_bytes = MAX_DATA_BYTES - 4;
        writer.write(&[0.0]).unwrap();
        assert!(matches!(writer.write(&[0.0]), Err(Error::Format(_))));
    }

    /// A file as another program may write it: a LIST chunk of odd size, then an extensible
    /// 24-bit format, then a data chunk announcing more bytes than there are.
    fn foreign_file() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"LIST");
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 2, 3, 0]);
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&40u32.to_le_bytes());
        bytes.extend_from_slice(&FORMAT_EXTENSIBLE.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&44_100u32.to_le_bytes());
        bytes.extend_from_slice(&(44_100u32 * 3).to_le_bytes());
        bytes.extend_from_slice(&3u16.to_le_bytes());
        bytes.extend_from_slice(&24u16.to_le_bytes());
        bytes.extend_from_slice(&22u16.to_le_bytes());
        bytes.extend_from_slice(&24u16.to_le_bytes()); // valid bits
        bytes.extend_from_slice(&4u32.to_le_bytes()); // channel mask: front centre
        bytes.extend_from_slice(&FORMAT_PCM.to_le_bytes());
        bytes.extend_from_slice(&EXTENSIBLE_GUID_TAIL);
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&100u32.to_le_bytes());
        bytes.extend_from_slice(&[0x00, 0x00, 0x40, 0x00, 0x00, 0xC0, 0x12]); // 0.5, -0.5, cut frame
        bytes
    }

    #[test]
    fn reads_files_from_other_programs() {
        let (spec, samples) = read(Cursor::new(foreign_file())).unwrap();
        assert_eq!(
            spec,
            WavSpec {
                sample_rate: 44_100,
                channels: 1,
                format: SampleFormat::Int24,
            }
        );
        assert_eq!(samples, [0.5, -0.5]);
    }

    #[test]
    fn rejects_what_it_cannot_read() {
        let good = write_all(spec(1, SampleFormat::Int16), &[0.0]);
        let mut rifx = good.clone();
        rifx[3] = b'X';
        let mut eight_bit = good.clone();
        eight_bit[34] = 8;
        eight_bit[32] = 1;
        let mut adpcm = good.clone();
        adpcm[20] = 2;
        let mut bad_align = good.clone();
        bad_align[32] = 4;
        let mut no_data = good.clone();
        no_data.truncate(36);
        let mut unknown_guid = foreign_file();
        unknown_guid[70] = 0x55;
        for (name, bytes) in [
            ("empty", Vec::new()),
            ("RIFX", rifx),
            ("8-bit", eight_bit),
            ("ADPCM", adpcm),
            ("block align", bad_align),
            ("no data", no_data),
            ("sub-format", unknown_guid),
        ] {
            assert!(matches!(read(Cursor::new(bytes)), Err(Error::Format(_))), "{name}");
        }
    }

    #[test]
    fn refuses_impossible_shapes() {
        for spec in [
            spec(0, SampleFormat::Int16),
            WavSpec {
                sample_rate: 0,
                ..spec(1, SampleFormat::Int16)
            },
        ] {
            assert!(WavWriter::new(Cursor::new(Vec::new()), spec).is_err());
        }
    }
}
