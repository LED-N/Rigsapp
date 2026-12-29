//! The time on the user's clock, and the language of their Windows.
//!
//! FFI module: this is one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::time::SystemTime;

use crate::screen::Now;

/// Now, and the milliseconds since that second began.
#[cfg(windows)]
pub fn now() -> (Now, u16) {
    let mut time = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: `time` is a SYSTEMTIME for Windows to fill; the call cannot fail.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&raw mut time) };
    (read(time), time.wMilliseconds)
}

/// What the user's clock said at `time`, summer or winter.
#[cfg(windows)]
pub fn at(time: SystemTime) -> Option<Now> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    /// Windows counts from 1601.
    const BEFORE_UNIX: u64 = 11_644_473_600;
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    // By 100 ns.
    let ticks = seconds.checked_add(BEFORE_UNIX)?.checked_mul(10_000_000)?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: Windows reads and fills these structures during the calls only; a null time zone
    // stands for the user's.
    let known = unsafe {
        FileTimeToSystemTime(&raw const file, &raw mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &raw const utc, &raw mut local) != 0
    };
    known.then(|| read(local))
}

#[cfg(windows)]
fn read(time: windows_sys::Win32::Foundation::SYSTEMTIME) -> Now {
    Now {
        hour: time.wHour as u8,
        minute: time.wMinute as u8,
        second: time.wSecond as u8,
        weekday: time.wDayOfWeek as u8,
        day: time.wDay as u8,
        month: time.wMonth as u8,
    }
}

/// Elsewhere than on Windows, not known.
#[cfg(not(windows))]
pub fn at(_time: SystemTime) -> Option<Now> {
    None
}

/// Elsewhere than on Windows (the tests): always the same moment.
#[cfg(not(windows))]
pub fn now() -> (Now, u16) {
    (crate::screen::sample(false).now, 0)
}

/// The user's Windows is in French. What Rigsapp speaks is `language::is_french`.
#[cfg(windows)]
pub fn windows_speaks_french() -> bool {
    const LANG_FRENCH: u16 = 0x0C;
    // SAFETY: no parameters or borrowed data. The low ten bits are the primary language.
    let language = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    language & 0x03FF == LANG_FRENCH
}

#[cfg(not(windows))]
pub fn windows_speaks_french() -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_told_on_the_users_clock() {
        let told = at(SystemTime::now()).unwrap();
        let (now, _) = now();
        // A minute may end between the two.
        let minutes = |now: Now| i32::from(now.hour) * 60 + i32::from(now.minute);
        let apart = (minutes(now) - minutes(told)).rem_euclid(24 * 60);
        assert!(apart <= 1, "{told:?} {now:?}");
    }
}
