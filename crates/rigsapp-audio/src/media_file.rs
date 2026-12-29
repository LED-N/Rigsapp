//! The sound of a file in any format Windows can decode (MP3, M4A, WMA, FLAC, the sound of an
//! MP4 video…), through Media Foundation: no decoder of ours, and none to ship.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use windows::Win32::Media::MediaFoundation::{
    IMFSample, IMFSourceReader, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MF_VERSION, MFAudioFormat_Float, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Audio, MFSTARTUP_LITE, MFShutdown, MFStartup,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::PCWSTR;

use crate::Error;
use crate::sound_file::to_mono;

const STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

/// COM and Media Foundation, for this thread, until dropped.
struct Session;

impl Session {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: undone in `drop`, on the same thread, or here when Media Foundation does not
        // start (Windows "N" without the media pack).
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(error);
            }
        }
        Ok(Self)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: undoes `start`, on the same thread; what used them was dropped before.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// The sample rate of `file` and its first sound track, mixed down to mono: `most` at most, the
/// rest is not read. On a thread that does nothing else with COM.
pub fn decode(file: &Path, most: Duration) -> Result<(u32, Vec<f32>), Error> {
    decode_all(file, most).map_err(|error| Error::Os {
        call: "Media Foundation",
        code: error.code().0,
        message: error.message(),
    })
}

fn decode_all(file: &Path, most: Duration) -> windows::core::Result<(u32, Vec<f32>)> {
    let _session = Session::start()?;
    let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a path ended by a zero, which outlives the call; the interfaces are released before
    // `_session` (declared first, dropped last).
    let (reader, rate, channels) = unsafe {
        let reader = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(STREAM, true)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        reader.SetCurrentMediaType(STREAM, None, &wanted)?;
        let given = reader.GetCurrentMediaType(STREAM)?;
        let rate = given.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        (reader, rate, given.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?)
    };
    let most = (most.as_secs_f64() * f64::from(rate)) as usize;
    let mut mono = Vec::new();
    while mono.len() < most {
        let (samples, more) = next(&reader)?;
        mono.extend(to_mono(&samples, channels as usize));
        if !more {
            break;
        }
    }
    Ok((rate, mono))
}

/// The next samples, interleaved, and whether others follow.
fn next(reader: &IMFSourceReader) -> windows::core::Result<(Vec<f32>, bool)> {
    let mut flags = 0;
    let mut sample: Option<IMFSample> = None;
    // SAFETY: a live reader without a callback: the call waits for the samples, and only writes
    // to these two variables.
    unsafe { reader.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))? };
    let more = flags as i32 & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) == 0;
    // Without a sample: a gap in the file, or its end.
    let Some(sample) = sample else {
        return Ok((Vec::new(), more));
    };
    // SAFETY: the buffer stays locked while its `length` bytes are copied; bytes have no
    // alignment to respect.
    let samples = unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let samples = std::slice::from_raw_parts(data, length as usize)
            .chunks_exact(4)
            .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            .collect();
        buffer.Unlock()?;
        samples
    };
    Ok((samples, more))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_decodes_a_file() {
        // A WAV file: the only format that needs no encoder to be made here.
        let path = std::env::temp_dir().join(format!("rigsapp-media-{}.wav", std::process::id()));
        let spec = crate::wav::WavSpec {
            sample_rate: 44_100,
            channels: 2,
            format: crate::wav::SampleFormat::Int16,
        };
        let mut writer = crate::wav::WavWriter::create(&path, spec).unwrap();
        writer.write(&[0.25; 88_200]).unwrap();
        writer.finish().unwrap();
        let (rate, samples) = decode(&path, Duration::from_secs(10)).unwrap();
        assert_eq!((rate, samples.len()), (44_100, 44_100));
        assert!(samples.iter().all(|sample| (sample - 0.25).abs() < 0.001));
        assert!(decode(&path, Duration::from_millis(100)).unwrap().1.len() < 44_100);
        std::fs::remove_file(&path).unwrap();
        assert!(decode(&path, Duration::from_secs(1)).is_err());
    }
}
