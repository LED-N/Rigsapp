//! A part of a video file as a clip for the keys, read by Windows itself (Media Foundation):
//! what it can play, Rigsapp can read, and no decoder ships with the app. The sound is left out.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use rigsapp_core::light_show::Clip;
use rigsapp_core::light_show::clip::{About, LONGEST_MS, Picture, shrunk};
use windows::Win32::Media::MediaFoundation::{
    IMFSample, IMFSourceReader, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_MT_VIDEO_ROTATION, MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Video, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{Error, GUID, PCWSTR};

use crate::media::{Session, attributes, with_lines};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// Media Foundation counts in tenths of a microsecond.
const PER_MS: i64 = 10_000;
/// The least between two pictures kept: a little under what a clip plays.
const EVERY_MS: u32 = 45;

/// The pictures a reader gives now.
struct Shape {
    size: (u32, u32),
    stride: i32,
    /// Quarter turns to the right that set them upright: a phone held upright films on its side.
    turns: u32,
}

/// [`LONGEST_MS`] at most of the video at `path`, from `start_ms`. To be called on a thread of
/// its own: a large file takes seconds. `go_on` is asked at each picture; `false` stops it.
/// `Ok(None)`: stopped.
pub fn read(path: &Path, start_ms: u32, go_on: &mut dyn FnMut() -> bool) -> Result<Option<Clip>, String> {
    read_part(path, start_ms, go_on).map_err(|error| format!("{} ({:#010x})", error.message(), error.code().0))
}

fn read_part(path: &Path, start_ms: u32, go_on: &mut dyn FnMut() -> bool) -> Result<Option<Clip>, Error> {
    let _session = Session::start()?;
    // The second way knows more kinds of pictures (HDR), and is slower.
    let (reader, mut shape) = open(path, &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING)
        .or_else(|_| open(path, &MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING))?;
    let source_ms = duration_ms(&reader).unwrap_or(0);
    // Always something to show, even from the very end.
    let start_ms = start_ms.min(source_ms.saturating_sub(1_000));
    if start_ms > 0 {
        let to = PROPVARIANT::from(i64::from(start_ms) * PER_MS);
        // SAFETY: a live reader and value; the null GUID says that the position is a time.
        unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &to) }?;
    }
    let from = i64::from(start_ms) * PER_MS;
    let upright = |(width, height): (u32, u32), turns: u32| {
        if turns % 2 == 0 {
            (width, height)
        } else {
            (height, width)
        }
    };
    let first_size = upright(shape.size, shape.turns);
    let mut pictures: Vec<Picture> = Vec::new();
    let mut length_ms = 0;
    loop {
        if !go_on() {
            return Ok(None);
        }
        let (mut flags, mut time) = (0u32, 0i64);
        let mut sample: Option<IMFSample> = None;
        // SAFETY: valid out-pointers; without a callback, this waits for the next picture.
        unsafe {
            reader.ReadSample(
                STREAM,
                0,
                None,
                Some(&raw mut flags),
                Some(&raw mut time),
                Some(&raw mut sample),
            )
        }?;
        if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            shape = shape_of(&reader)?;
        }
        if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 {
            break;
        }
        let Some(sample) = sample else { continue };
        // SAFETY: a live sample; some have no length.
        let lasts = unsafe { sample.GetSampleDuration() }.unwrap_or(0).max(0);
        // After a jump, the pictures since the last whole one come first.
        if time + lasts <= from && start_ms > 0 {
            continue;
        }
        let at_ms = u32::try_from((time - from).max(0) / PER_MS).unwrap_or(u32::MAX);
        if at_ms >= LONGEST_MS {
            length_ms = LONGEST_MS;
            break;
        }
        length_ms = u32::try_from((time + lasts - from) / PER_MS)
            .unwrap_or(0)
            .clamp(at_ms + 1, LONGEST_MS);
        if pictures.last().is_some_and(|last| at_ms < last.at_ms + EVERY_MS)
            || upright(shape.size, shape.turns) != first_size
        {
            continue;
        }
        let (width, height) = shape.size;
        let turns = shape.turns;
        let points = with_lines(&sample, shape.size, shape.stride, |line| {
            shrunk(first_size.0, first_size.1, |x, y| {
                let (x, y) = stored(x, y, (width as usize, height as usize), turns);
                let pixel = &line(y)[x * 4..];
                [pixel[2], pixel[1], pixel[0]]
            })
        })?;
        pictures.extend(points.map(|points| Picture { at_ms, points }));
    }
    let about = About {
        source_ms: source_ms.max(start_ms + length_ms),
        start_ms,
        length_ms,
        width: first_size.0,
        height: first_size.1,
        ..About::default()
    };
    Clip::new(about, &pictures).map(Some).ok_or_else(Error::empty)
}

/// Where the point `x`, `y` of the upright picture is in the one stored, `size` as stored.
fn stored(x: usize, y: usize, (width, height): (usize, usize), turns: u32) -> (usize, usize) {
    match turns {
        1 => (y, height - 1 - x),
        2 => (width - 1 - x, height - 1 - y),
        3 => (width - 1 - y, x),
        _ => (x, y),
    }
}

/// A reader of the video only, giving 32-bit RGB pictures. `convert`: how it turns them into that.
fn open(path: &Path, convert: &GUID) -> Result<(IMFSourceReader, Shape), Error> {
    let options = attributes(1)?;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: live objects, keys and values throughout; the path ends with a zero and outlives
    // the call.
    let reader = unsafe {
        options.SetUINT32(convert, 1)?;
        let reader = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), &options)?;
        // Neither the sound nor the subtitles.
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(STREAM, true)?;
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(STREAM, None, &rgb)?;
        reader
    };
    let shape = shape_of(&reader)?;
    Ok((reader, shape))
}

fn shape_of(reader: &IMFSourceReader) -> Result<Shape, Error> {
    let size_of = |packed: u64| ((packed >> 32) as u32, packed as u32);
    // SAFETY: a live reader and keys.
    unsafe {
        let current = reader.GetCurrentMediaType(STREAM)?;
        let native = reader.GetNativeMediaType(STREAM, 0)?;
        let size = size_of(current.GetUINT64(&MF_MT_FRAME_SIZE)?);
        // Stored as an unsigned number, but signed.
        let stride = current
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map_or(size.0 as i32 * 4, |stride| stride as i32);
        let rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
        let (width, height) = size_of(native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0));
        // Windows may have set them upright itself.
        let done = rotation % 180 == 90 && width > height && size.0 < size.1;
        Ok(Shape {
            size,
            stride,
            turns: if done { 0 } else { rotation / 90 % 4 },
        })
    }
}

fn duration_ms(reader: &IMFSourceReader) -> Option<u32> {
    // SAFETY: a live reader and key; the value returned is ours.
    let value =
        unsafe { reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION) }.ok()?;
    let length = u64::try_from(&value).ok()?;
    u32::try_from(length / PER_MS as u64).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_s_picture_is_set_upright() {
        // Stored 3 across, 2 down.
        let size = (3, 2);
        assert_eq!(stored(0, 0, size, 0), (0, 0));
        assert_eq!([stored(0, 0, size, 1), stored(1, 2, size, 1)], [(0, 1), (2, 0)]);
        assert_eq!(stored(0, 0, size, 2), (2, 1));
        assert_eq!([stored(0, 0, size, 3), stored(1, 2, size, 3)], [(2, 0), (0, 1)]);
    }
}
