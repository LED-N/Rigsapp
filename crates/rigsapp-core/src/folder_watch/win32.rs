//! Folder change notifications through the Win32 API (FindFirstChangeNotification).
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Foundation::{FALSE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
    FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};

/// A change notification handle, closed on drop.
pub(super) struct ChangeNotification(HANDLE);

// SAFETY: a change notification handle may be waited on and closed from any thread; this type
// owns it alone (not Clone), so moving it to another thread moves the only user.
unsafe impl Send for ChangeNotification {}

impl ChangeNotification {
    pub(super) fn new(folder: &Path) -> io::Result<Self> {
        let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the call; the handle
        // returned is ours (closed on drop) or INVALID_HANDLE_VALUE, checked right below.
        let handle = unsafe {
            FindFirstChangeNotificationW(
                path.as_ptr(),
                FALSE,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// Waits for a change, at most `timeout` (`None`: forever). `true` when something changed.
    pub(super) fn wait(&mut self, timeout: Option<Duration>) -> io::Result<bool> {
        let milliseconds = timeout.map_or(INFINITE, |timeout| {
            timeout.as_millis().min(u128::from(INFINITE - 1)) as u32
        });
        // SAFETY: valid notification handle, owned by `self`.
        let result = unsafe { WaitForSingleObject(self.0, milliseconds) };
        if result == WAIT_TIMEOUT {
            return Ok(false);
        }
        if result != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: valid notification handle; re-arms it for the next change.
        if unsafe { FindNextChangeNotification(self.0) } == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(true)
    }
}

impl Drop for ChangeNotification {
    fn drop(&mut self) {
        // SAFETY: the handle came from FindFirstChangeNotificationW and is closed exactly once.
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}
