//! The current user's registry (`HKEY_CURRENT_USER`) through the Win32 API: the only hive
//! Rigsapp touches, so no administrator rights are needed.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3). Writing is limited
//! to what a caller asks for explicitly (today: the "start with Windows" value, see
//! [`crate::autostart`], and Rigsapp's own old icons, see [`crate::tray_memory`]); the
//! Dynamic Lighting and camera keys are only read.

#![allow(unsafe_code)]

use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_ENUMERATE_SUB_KEYS, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RRF_RT_REG_SZ, RegCloseKey,
    RegDeleteKeyValueW, RegDeleteKeyW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};

use crate::wide;

/// DWORD `value` of `HKEY_CURRENT_USER\<subkey>`, or `None` if it is missing or not a DWORD.
pub(crate) fn read_user_dword(subkey: &str, value: &str) -> Option<u32> {
    let subkey = wide(subkey);
    let value = wide(value);
    let mut data: u32 = 0;
    let mut size = u32::try_from(size_of::<u32>()).ok()?;
    // SAFETY: `subkey` and `value` are NUL-terminated UTF-16 buffers that live until the end
    // of the call; `data` is a u32 and `size` holds its size, so RegGetValueW (restricted to
    // REG_DWORD by the flag) writes at most 4 bytes; the value-type pointer may be null.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&raw mut data).cast(),
            &raw mut size,
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

/// QWORD `value` of `HKEY_CURRENT_USER\<subkey>`, or `None` if it is missing or not a QWORD.
pub(crate) fn read_user_qword(subkey: &str, value: &str) -> Option<u64> {
    let (subkey, value) = (wide(subkey), wide(value));
    let mut data: u64 = 0;
    let mut size = u32::try_from(size_of::<u64>()).ok()?;
    // SAFETY: as in `read_user_dword`, with 8 bytes (REG_QWORD only).
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_QWORD,
            ptr::null_mut(),
            (&raw mut data).cast(),
            &raw mut size,
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

/// The names of the keys right below `HKEY_CURRENT_USER\<subkey>`; none if it is missing.
pub(crate) fn user_subkeys(subkey: &str) -> Vec<String> {
    let subkey = wide(subkey);
    let mut key = ptr::null_mut();
    // SAFETY: a NUL-terminated name that outlives the call and a valid out-pointer.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_ENUMERATE_SUB_KEYS,
            &raw mut key,
        )
    };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut names = Vec::new();
    // A key's name has 255 characters at most, plus the NUL.
    let mut buffer = [0u16; 256];
    for index in 0.. {
        let mut length = buffer.len() as u32;
        // SAFETY: the key opened above; `length` is the buffer's size in characters, and
        // becomes the name's, NUL not counted; the other out-pointers may be null.
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                buffer.as_mut_ptr(),
                &raw mut length,
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        names.push(String::from_utf16_lossy(&buffer[..length as usize]));
    }
    // SAFETY: opened above, closed once.
    unsafe { RegCloseKey(key) };
    names
}

/// String (REG_SZ) `value` of `HKEY_CURRENT_USER\<subkey>`, or `None` if it is missing, of
/// another type or unreadable.
pub(crate) fn read_user_string(subkey: &str, value: &str) -> Option<String> {
    let subkey = wide(subkey);
    let value = wide(value);
    let mut buffer: Vec<u16> = Vec::new();
    // The value may grow between asking its size and reading it: try again, a few times.
    for _ in 0..4 {
        let mut size = u32::try_from(buffer.len() * 2).ok()?;
        let data = if buffer.is_empty() {
            ptr::null_mut()
        } else {
            buffer.as_mut_ptr().cast()
        };
        // SAFETY: `subkey` and `value` are NUL-terminated UTF-16 buffers that live until the
        // end of the call; `data` is either null (size query) or `buffer`, whose byte length
        // is in `size`, so RegGetValueW writes at most `size` bytes; it updates `size` to the
        // bytes needed or written, NUL included.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                data,
                &raw mut size,
            )
        };
        let units = (size as usize).div_ceil(2);
        match status {
            ERROR_SUCCESS if !buffer.is_empty() => {
                buffer.truncate(units);
                while buffer.last() == Some(&0) {
                    buffer.pop();
                }
                return String::from_utf16(&buffer).ok();
            }
            // Size query answered (data was null), or the buffer was too small.
            ERROR_SUCCESS | ERROR_MORE_DATA => buffer = vec![0; units.max(1)],
            _ => return None,
        }
    }
    None
}

/// Writes the string (REG_SZ) `value` of `HKEY_CURRENT_USER\<subkey>`, creating the key if
/// needed.
pub(crate) fn write_user_string(subkey: &str, value: &str, data: &str) -> io::Result<()> {
    let subkey = wide(subkey);
    let value = wide(value);
    let data = wide(data);
    let size = u32::try_from(data.len() * 2).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `subkey`, `value` and `data` are NUL-terminated UTF-16 buffers that live until
    // the end of the call; `size` is the byte length of `data`, terminating NUL included, as
    // REG_SZ requires.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            size,
        )
    };
    check(status)
}

/// Deletes `value` of `HKEY_CURRENT_USER\<subkey>`; a missing value (or key) is not an error.
pub(crate) fn delete_user_value(subkey: &str, value: &str) -> io::Result<()> {
    let subkey = wide(subkey);
    let value = wide(value);
    // SAFETY: `subkey` and `value` are NUL-terminated UTF-16 buffers that live until the end
    // of the call.
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, subkey.as_ptr(), value.as_ptr()) };
    match status {
        ERROR_FILE_NOT_FOUND => Ok(()),
        status => check(status),
    }
}

/// Deletes the key `HKEY_CURRENT_USER\<subkey>` and its values; refused if it has keys below it.
pub(crate) fn delete_user_key(subkey: &str) -> io::Result<()> {
    let subkey = wide(subkey);
    // SAFETY: `subkey` is a NUL-terminated UTF-16 buffer that lives until the end of the call.
    check(unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, subkey.as_ptr()) })
}

/// Writes the DWORD `value` of `HKEY_CURRENT_USER\<subkey>`, creating the key if needed.
#[cfg(test)]
pub(crate) fn write_user_dword(subkey: &str, value: &str, data: u32) -> io::Result<()> {
    use windows_sys::Win32::System::Registry::REG_DWORD;
    let (subkey, value) = (wide(subkey), wide(value));
    // SAFETY: NUL-terminated names, and 4 bytes of data, that live until the end of the call.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            REG_DWORD,
            (&raw const data).cast(),
            size_of::<u32>() as u32,
        )
    })
}

fn check(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        // Win32 error codes are small positive numbers: the cast keeps them as they are.
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// A throwaway key, `HKCU\Software\Rigsapp-test-<pid>-<tag>`, deleted when dropped (even if the
/// test fails), so that tests never touch the keys Rigsapp really uses.
#[cfg(test)]
pub(crate) struct TestKey(pub String);

#[cfg(test)]
impl TestKey {
    pub(crate) fn new(tag: &str) -> Self {
        Self(format!(r"Software\Rigsapp-test-{}-{tag}", std::process::id()))
    }
}

#[cfg(test)]
impl Drop for TestKey {
    fn drop(&mut self) {
        let subkey = wide(&self.0);
        // SAFETY: `subkey` is a NUL-terminated UTF-16 buffer that lives until the end of the
        // call. The key has no subkeys (tests only write values), as RegDeleteKeyW requires.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, subkey.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_keys_below() {
        let key = TestKey::new("below");
        write_user_string(&key.0, "Name", "x").unwrap();
        let own = key.0.rsplit('\\').next().unwrap();
        assert!(user_subkeys("Software").iter().any(|name| name == own));
        assert!(user_subkeys(&key.0).is_empty());
        assert_eq!(read_user_qword(&key.0, "Name"), None, "a string is not a QWORD");
    }

    #[test]
    fn writes_reads_and_deletes_a_string() {
        let key = TestKey::new("registry");
        assert_eq!(read_user_string(&key.0, "Name"), None, "the key does not exist yet");
        delete_user_value(&key.0, "Name").expect("deleting a missing value is not an error");

        let text = r#""C:\Program Files\Rigsapp\rigsapp-service.exe" — é"#;
        write_user_string(&key.0, "Name", text).unwrap();
        assert_eq!(read_user_string(&key.0, "Name").as_deref(), Some(text));
        assert_eq!(read_user_dword(&key.0, "Name"), None, "a string is not a DWORD");

        write_user_string(&key.0, "Name", "").unwrap();
        assert_eq!(read_user_string(&key.0, "Name").as_deref(), Some(""));
        let long = "x".repeat(3000);
        write_user_string(&key.0, "Name", &long).unwrap();
        assert_eq!(read_user_string(&key.0, "Name"), Some(long));

        delete_user_value(&key.0, "Name").unwrap();
        assert_eq!(read_user_string(&key.0, "Name"), None);
        delete_user_value(&key.0, "Name").unwrap();
    }
}
