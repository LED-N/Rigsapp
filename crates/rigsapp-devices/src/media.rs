//! What reading pictures through Media Foundation takes, for the webcam's preview and for the
//! video files played on a keyboard.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::slice;

use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFSample, MF_VERSION, MFCreateAttributes, MFSTARTUP_LITE, MFShutdown, MFStartup,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{Error, Interface};

/// COM and Media Foundation, for this thread, until dropped.
pub struct Session(());

impl Session {
    /// On a thread of the caller's own.
    pub fn start() -> Result<Self, Error> {
        // SAFETY: a new thread, where nothing else set COM up; undone in `drop`, or here when
        // Media Foundation does not start (Windows "N" without the media pack).
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(error);
            }
        }
        Ok(Self(()))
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

pub fn attributes(count: u32) -> Result<IMFAttributes, Error> {
    let mut attributes = None;
    // SAFETY: a valid out-pointer.
    unsafe { MFCreateAttributes(&raw mut attributes, count) }?;
    attributes.ok_or_else(Error::empty)
}

/// The lines of a picture: `line(y)` from the top, four bytes per pixel (blue, green, red, unused).
pub type Lines<'a> = &'a (dyn Fn(usize) -> &'a [u8] + 'a);

/// What `read` makes of a 32-bit RGB picture. `stride`: bytes from a line to the next (negative:
/// from the bottom up), for a buffer that does not say it. `None`: a picture that is not whole.
pub fn with_lines<T>(
    sample: &IMFSample,
    (width, height): (u32, u32),
    stride: i32,
    read: impl for<'a> FnOnce(Lines<'a>) -> T,
) -> Result<Option<T>, Error> {
    // SAFETY: a live sample.
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
    let line = width as usize * 4;
    let lines = height as usize;
    if line == 0 || lines == 0 {
        return Ok(None);
    }
    if let Ok(plane) = buffer.cast::<IMF2DBuffer>() {
        let mut first = std::ptr::null_mut();
        let mut pitch = 0;
        // SAFETY: valid out-pointers; unlocked below.
        unsafe { plane.Lock2D(&raw mut first, &raw mut pitch) }?;
        let whole = !first.is_null() && pitch.unsigned_abs() as usize >= line;
        let made = whole.then(|| {
            read(&|y| {
                assert!(y < lines, "line {y} of {lines}");
                // SAFETY: while locked, line `y` of the picture starts `y` pitches after the
                // first one (before it when the pitch is negative) and has 4 bytes per pixel;
                // `y` is a line of the picture, checked above. `read` cannot keep the line.
                unsafe { slice::from_raw_parts(first.offset(y as isize * pitch as isize), line) }
            })
        });
        // SAFETY: locked above, and no line is used any more.
        unsafe { plane.Unlock2D() }?;
        return Ok(made);
    }
    let mut first = std::ptr::null_mut();
    let mut length = 0;
    // SAFETY: valid out-pointers; unlocked below.
    unsafe { buffer.Lock(&raw mut first, None, Some(&raw mut length)) }?;
    let step = stride.unsigned_abs() as usize;
    let whole = !first.is_null() && step >= line && length as usize >= step * (lines - 1) + line;
    let made = whole.then(|| {
        // SAFETY: while locked, the buffer holds `length` bytes at `first`.
        let bytes = unsafe { slice::from_raw_parts(first, length as usize) };
        read(&|y| {
            let y = if stride < 0 { lines - 1 - y } else { y };
            &bytes[y * step..y * step + line]
        })
    });
    // SAFETY: locked above, and its bytes are not used any more.
    unsafe { buffer.Unlock() }?;
    Ok(made)
}
