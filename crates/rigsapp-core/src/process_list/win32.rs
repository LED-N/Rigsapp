//! Process snapshot through the Win32 ToolHelp API, and waiting for a process to end.
//!
//! FFI module: this is one of the few places allowed to use `unsafe` (principle 3).
//! It takes one snapshot per call; nothing polls (a wait sleeps in the system).

#![allow(unsafe_code)]

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::Duration;

use super::{Process, Usage};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
};

/// Every running process.
pub fn running_processes() -> io::Result<Vec<Process>> {
    // SAFETY: plain Win32 call with valid flags; it returns either a handle we now own or
    // INVALID_HANDLE_VALUE, which is checked right below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = OwnedHandle(snapshot);

    // SAFETY: PROCESSENTRY32W is a plain C struct (integers and a u16 array), for which
    // all-zero bytes are a valid value.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

    let mut processes = Vec::new();
    // SAFETY: `snapshot` is a valid process snapshot and `entry` is a writable
    // PROCESSENTRY32W whose `dwSize` is set, as the API requires.
    let mut has_entry = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
    while has_entry {
        let len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        processes.push(Process {
            id: entry.th32ProcessID,
            parent_id: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..len]),
        });
        // SAFETY: same invariants as for Process32FirstW above.
        has_entry = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
    }
    Ok(processes)
}

/// Waits at most `timeout` for process `id` to end; `true` once it has (or no longer exists).
pub fn wait_for_exit(id: u32, timeout: Duration) -> io::Result<bool> {
    // SAFETY: plain Win32 call; it returns a handle we now own, or null (checked below).
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, id) };
    if process.is_null() {
        let error = io::Error::last_os_error();
        // No process has this ID (any more).
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(true);
        }
        return Err(error);
    }
    let process = OwnedHandle(process);
    // Below 49 days, in milliseconds; longer waits are cut there.
    let milliseconds = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: a valid process handle opened with SYNCHRONIZE, which waiting requires.
    match unsafe { WaitForSingleObject(process.0, milliseconds) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The file the running process `id` comes from. Asks Windows only that: its memory is never
/// opened. `None`: it ended, or Windows refuses to say.
pub fn program_file(id: u32) -> Option<PathBuf> {
    // SAFETY: plain Win32 call; it returns a handle we now own, or null (checked below).
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return None;
    }
    let process = OwnedHandle(process);
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: a valid process handle; `path` is writable for the `length` units given, and Windows
    // writes back how many it filled.
    let named =
        unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, path.as_mut_ptr(), &raw mut length) };
    let path = path
        .get(..length as usize)
        .filter(|path| named != 0 && !path.is_empty())?;
    Some(OsString::from_wide(path).into())
}

/// What the process `id` uses. `None`: it ended, or is not the user's.
pub fn usage(id: u32) -> Option<Usage> {
    // SAFETY: plain Win32 call; it returns a handle we now own, or null (checked below).
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return None;
    }
    let process = OwnedHandle(process);
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    memory.cb = size;
    // SAFETY: a valid process handle; Windows writes at most `size` bytes of the structure, whose
    // longer form is allowed here.
    let read = unsafe { K32GetProcessMemoryInfo(process.0, (&raw mut memory).cast(), size) } != 0;
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: a valid process handle and four times to write.
    let timed = unsafe { GetProcessTimes(process.0, created, exited, kernel, user) } != 0;
    // In tenths of a microsecond.
    let busy = |time: &FILETIME| (u64::from(time.dwHighDateTime) << 32) + u64::from(time.dwLowDateTime);
    (read && timed).then(|| Usage {
        memory: memory.PrivateUsage as u64,
        busy: Duration::from_micros((busy(&times[2]) + busy(&times[3])) / 10),
    })
}

/// Closes the wrapped handle when dropped (RAII, like a `unique_ptr` with a custom deleter).
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateToolhelp32Snapshot or OpenProcess, is valid, and
        // is closed exactly once since `OwnedHandle` is neither Copy nor Clone.
        unsafe { CloseHandle(self.0) };
    }
}
