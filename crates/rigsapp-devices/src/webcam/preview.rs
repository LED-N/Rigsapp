//! What a webcam films, for the window's preview: pictures read one by one through Media
//! Foundation, on a thread of their own, only while the user asked to see them. They stay in
//! memory, one at a time; nothing is recorded.
//!
//! The smallest picture that fills the preview is asked of the camera, and at most
//! [`PICTURES_PER_SECOND`] go to the window: it is there to judge the settings by, not to film.
//!
//! Windows gives a camera to one program at a time. While another has it, the preview films
//! beside it (Windows 11 24H2 and later), in the format that program chose. A camera that does
//! not start is tried again for [`PATIENCE`]: Windows' camera service may have just stopped, or
//! the other program may be closing.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_BUSY, ERROR_SHARING_VIOLATION};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaSource, IMFMediaType, IMFSample, IMFSourceReader, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    MF_E_HW_MFT_FAILED_START_STREAMING, MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED, MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_CURRENT_TYPE_INDEX, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MFCreateMediaType, MFCreateSourceReaderFromMediaSource,
    MFEnumDeviceSources, MFMediaType_Video, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::{Error, GUID, PWSTR};

use crate::media::{Session, attributes, with_lines};

use super::frame::{Format, Frame, best_format, same_camera, to_rgba};

const PICTURES_PER_SECOND: u32 = 15;

/// How long a camera that does not start is tried again, and how often.
const PATIENCE: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_millis(500);

/// `MF_DEVSOURCE_ATTRIBUTE_FRAMESERVER_SHARE_MODE` (mfidl.h), not yet in the `windows` crate:
/// films beside the program that has the camera, without choosing the format. Ignored by a
/// Windows older than 11 24H2.
const SHARE_MODE: GUID = GUID::from_u128(0x44d1a9bc_2999_4238_ae43_0730ceb2ab1b);

/// The format the camera films in now.
const CURRENT: u32 = MF_SOURCE_READER_CURRENT_TYPE_INDEX.0 as u32;

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// Why there is no picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Another program films with it, or Windows could not start it: its error code.
    Busy(String),
    /// Windows' privacy settings keep the camera from desktop programs.
    Denied,
    /// Unplugged.
    Gone,
    Other(String),
}

/// The preview, running until dropped.
pub struct Preview {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Preview {
    /// Films with the camera at `path` (`Camera::path`). `show` gets each picture, or the
    /// problem that ended the preview, on the preview's thread.
    pub fn start(path: &str, mut show: impl FnMut(Result<Frame, Problem>) + Send + 'static) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let path = path.to_owned();
        let worker = thread::Builder::new()
            .name("webcam preview".to_owned())
            .spawn(move || {
                let outcome = film_patiently(&path, &stopping, &mut |frame| show(Ok(frame)));
                if let Err(problem) = outcome
                    && !stopping.load(Ordering::Relaxed)
                {
                    show(Err(problem));
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Preview {
    /// Waits until the camera is released (its light goes off), 2 s at most: one that hangs
    /// would keep the thread, which then ends by itself.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let until = Instant::now() + Duration::from_secs(2);
        let Some(worker) = self.worker.take() else { return };
        while !worker.is_finished() {
            if Instant::now() >= until {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = worker.join();
    }
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        let code = error.code();
        if code == E_ACCESSDENIED {
            Self::Denied
        } else if code == MF_E_HW_MFT_FAILED_START_STREAMING
            || code == MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED
            || code == ERROR_BUSY.to_hresult()
            || code == ERROR_SHARING_VIOLATION.to_hresult()
        {
            Self::Busy(format!("{:#010x}", code.0))
        } else if code == MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED {
            Self::Gone
        } else {
            Self::Other(format!("{} ({:#010x})", error.message(), code.0))
        }
    }
}

/// Shuts the camera down when dropped: releasing it is not enough to turn its light off.
struct Source(IMFMediaSource);

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: a live source, not used afterwards.
        let _ = unsafe { self.0.Shutdown() };
    }
}

/// Films, trying again for a while as long as no picture came.
fn film_patiently(path: &str, stop: &AtomicBool, show: &mut dyn FnMut(Frame)) -> Result<(), Problem> {
    let until = Instant::now() + PATIENCE;
    let mut shown = false;
    let mut film = |shared| {
        let outcome = film(path, shared, stop, &mut |frame| {
            shown = true;
            show(frame);
        });
        (outcome, shown)
    };
    loop {
        let (mut outcome, mut shown) = film(false);
        if matches!(outcome, Err(Problem::Busy(_))) && !shown && !stop.load(Ordering::Relaxed) {
            let beside;
            (beside, shown) = film(true);
            // Of two failures, the first says more: older versions of Windows cannot share.
            if shown || beside.is_ok() {
                outcome = beside;
            }
        }
        let again = !shown && matches!(outcome, Err(Problem::Busy(_) | Problem::Other(_)));
        if !again || Instant::now() >= until {
            return outcome;
        }
        let next = Instant::now() + PAUSE;
        while Instant::now() < next {
            if stop.load(Ordering::Relaxed) {
                return outcome;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// `shared`: beside the program that has the camera.
fn film(path: &str, shared: bool, stop: &AtomicBool, show: &mut dyn FnMut(Frame)) -> Result<(), Problem> {
    // Dropped in the reverse order: the reader, the source, then the session.
    let _session = Session::start()?;
    let source = Source(find(path, shared)?.ok_or(Problem::Gone)?);
    let (reader, width, height, stride) = open(&source.0, shared)?;
    let interval = Duration::from_secs(1) / PICTURES_PER_SECOND;
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let mut flags = 0u32;
        let mut sample: Option<IMFSample> = None;
        // SAFETY: valid out-pointers; without a callback, this waits for the next picture.
        unsafe { reader.ReadSample(STREAM, 0, None, Some(&raw mut flags), None, Some(&raw mut sample)) }?;
        if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 {
            return Err(Problem::Gone);
        }
        let now = Instant::now();
        // Half a camera picture early is on time: 30 a second become 15, not 10.
        let Some(sample) = sample.filter(|_| now + Duration::from_millis(16) >= next) else {
            continue;
        };
        next = now + interval;
        if let Some(frame) = with_lines(&sample, (width, height), stride, |line| to_rgba(width, height, line))? {
            show(frame);
        }
    }
    Ok(())
}

/// The camera at `path`: Media Foundation gives the same path, under another interface class.
fn find(path: &str, shared: bool) -> Result<Option<IMFMediaSource>, Error> {
    let wanted = attributes(1)?;
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: live keys and out-pointers. The array comes from the COM allocator and holds
    // `count` references, which are taken out (and so released) before it is freed.
    let cameras: Vec<IMFActivate> = unsafe {
        wanted.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        MFEnumDeviceSources(&wanted, &raw mut list, &raw mut count)?;
        if list.is_null() {
            return Ok(None);
        }
        let cameras = slice::from_raw_parts_mut(list, count as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(list.cast_const().cast()));
        cameras
    };
    for camera in cameras {
        let mut link = PWSTR::null();
        let mut length = 0;
        // SAFETY: valid out-pointers; the text comes from the COM allocator, is copied, then freed.
        let link = unsafe {
            camera.GetAllocatedString(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                &raw mut link,
                &raw mut length,
            )?;
            let text = String::from_utf16_lossy(slice::from_raw_parts(link.0, length as usize));
            CoTaskMemFree(Some(link.0.cast_const().cast()));
            text
        };
        if same_camera(&link, path) {
            // SAFETY: a live object and key; asked for the interface it is made for.
            return unsafe {
                if shared {
                    camera.SetUINT32(&SHARE_MODE, 1)?;
                }
                camera.ActivateObject()
            }
            .map(Some);
        }
    }
    Ok(None)
}

/// A reader giving 32-bit RGB pictures: their width, height, and bytes from a line to the next
/// (negative: from the bottom up). `shared`: in the format the camera films in already.
fn open(source: &IMFMediaSource, shared: bool) -> Result<(IMFSourceReader, u32, u32, i32), Error> {
    let options = attributes(1)?;
    // SAFETY: live objects, keys and values throughout; each call only reads what it is given.
    unsafe {
        options.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromMediaSource(source, &options)?;
        let mut formats: Vec<(Format, IMFMediaType)> = Vec::new();
        // The list ends with an error (MF_E_NO_MORE_TYPES).
        while let Ok(kind) = reader.GetNativeMediaType(STREAM, formats.len() as u32) {
            let size = kind.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or_default();
            let rate = kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or_default();
            let format = Format {
                width: (size >> 32) as u32,
                height: size as u32,
                per_second: ((rate >> 32) as u32).checked_div(rate as u32).unwrap_or_default(),
            };
            formats.push((format, kind));
        }
        if shared {
            let current = reader.GetNativeMediaType(STREAM, CURRENT)?;
            formats = vec![(Format::default(), current)];
        }
        let choices: Vec<Format> = formats.iter().map(|(format, _)| *format).collect();
        if let Some(best) = if shared { Some(0) } else { best_format(&choices) } {
            reader.SetCurrentMediaType(STREAM, None, &formats[best].1)?;
        }
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(STREAM, None, &rgb)?;
        let current = reader.GetCurrentMediaType(STREAM)?;
        let size = current.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (width, height) = ((size >> 32) as u32, size as u32);
        // Stored as an unsigned number, but signed.
        let stride = current
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map_or(width as i32 * 4, |stride| stride as i32);
        Ok((reader, width, height, stride))
    }
}
