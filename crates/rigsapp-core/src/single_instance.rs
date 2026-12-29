//! Named mutexes of the user session:
//!
//! - one instance per session (the service, the interface): [`acquire`], owned for the whole
//!   life of the process;
//! - a lock the programs take in turn ([`wait`]): Rigsapp's programs never write to a device's
//!   memory at the same time.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::io;
use std::iter;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// Held while this process is the only one of its kind; released when dropped (or when the
/// process ends).
pub struct InstanceLock(HANDLE);

/// The lock named `name`, or `None` if another process of this session holds it. `name` starts
/// with `Local\`: one per session, so two users signed in on the same PC each have their own.
pub fn acquire(name: &str) -> io::Result<Option<InstanceLock>> {
    let name: Vec<u16> = name.encode_utf16().chain(iter::once(0)).collect();
    // SAFETY: `name` is a NUL-terminated UTF-16 buffer that lives until the end of the call;
    // null security attributes mean the default ones. GetLastError is read right after, on
    // the same thread, before any other API call.
    let (handle, error) = unsafe {
        let handle = CreateMutexW(ptr::null(), 0, name.as_ptr());
        (handle, GetLastError())
    };
    if handle.is_null() {
        // Win32 error codes are small positive numbers: the cast keeps them as they are.
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let lock = InstanceLock(handle);
    // The mutex existed: another process created it and still holds a handle to it.
    Ok((error != ERROR_ALREADY_EXISTS).then_some(lock))
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateMutexW and is closed only here, once.
        unsafe { CloseHandle(self.0) };
    }
}

/// A lock held by one thread of one program of the session at a time; released when dropped.
///
/// A Windows mutex belongs to the thread that took it: `HANDLE` is a raw pointer, so this type
/// is neither `Send` nor `Sync`, and the compiler refuses to move it to another thread (where
/// releasing it would fail).
///
/// The handle is one of [`OPENED`], never closed.
pub struct SharedLock(HANDLE);

/// The shared locks this program has used, by name, kept open until it ends: some are taken
/// dozens of times a second, and opening one costs far more than taking it. A handful of names.
static OPENED: Mutex<Vec<(String, OwnedHandle)>> = Mutex::new(Vec::new());

/// The mutex of that name, opened (or created) the first time.
fn opened(name: &str) -> io::Result<HANDLE> {
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, handle)) = opened.iter().find(|(known, _)| known == name) {
        return Ok(handle.as_raw_handle());
    }
    let wide: Vec<u16> = name.encode_utf16().chain(iter::once(0)).collect();
    // SAFETY: as in `acquire`: a NUL-terminated name, default security, GetLastError read
    // right after on the same thread.
    let (handle, error) = unsafe {
        let handle = CreateMutexW(ptr::null(), 0, wide.as_ptr());
        (handle, GetLastError())
    };
    if handle.is_null() {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    // SAFETY: the handle was just opened and nothing else owns it.
    opened.push((name.to_owned(), unsafe { OwnedHandle::from_raw_handle(handle) }));
    Ok(handle)
}

/// Waits at most `timeout` for the lock named `name` (`Local\…`); `None` if another holder kept
/// it all that time. The same thread may take it again while holding it (each hold is released
/// on its own drop).
///
/// A holder that ended without releasing it (a crash) leaves it free: it is taken all the same.
pub fn wait(name: &str, timeout: Duration) -> io::Result<Option<SharedLock>> {
    let handle = opened(name)?;
    // Below INFINITE (u32::MAX): a long timeout still ends.
    let milliseconds = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `handle` is an open mutex, never closed; GetLastError is read right after.
    let (result, error) = unsafe {
        let result = WaitForSingleObject(handle, milliseconds);
        (result, GetLastError())
    };
    match result {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(SharedLock(handle))),
        WAIT_TIMEOUT => Ok(None),
        _ => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

impl Drop for SharedLock {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex (taken by `wait`, and the type cannot leave the
        // thread), once for each lock given.
        unsafe { ReleaseMutex(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        // Not a real name: the service and the interface may be running on this PC.
        let name = format!(r"Local\Rigsapp.Test-{}", std::process::id());
        let first = acquire(&name).unwrap().expect("nobody holds a fresh name");
        assert!(acquire(&name).unwrap().is_none(), "a second holder is refused");
        drop(first);
        assert!(acquire(&name).unwrap().is_some(), "free again once released");
    }

    #[test]
    fn a_shared_lock_is_taken_in_turn() {
        let name = format!(r"Local\Rigsapp.Test-{}-shared", std::process::id());
        let held = wait(&name, Duration::ZERO).unwrap().expect("a fresh lock is free");
        assert!(
            wait(&name, Duration::ZERO).unwrap().is_some(),
            "the same thread takes it again"
        );
        let other = name.clone();
        let refused = std::thread::spawn(move || wait(&other, Duration::from_millis(30)).unwrap().is_none());
        assert!(refused.join().unwrap(), "another thread waits, then gives up");
        drop(held);
        let other = name.clone();
        let taken = std::thread::spawn(move || wait(&other, Duration::from_millis(500)).unwrap().is_some());
        assert!(taken.join().unwrap(), "free once released");
    }
}
