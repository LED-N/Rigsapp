//! FFI module: Windows' Raw Input. The keyboards are never opened: Windows posts what they
//! type to our window, beside what every program gets.

#![allow(unsafe_code)]

use std::io;
use std::mem::size_of;
use std::ptr;

use rigsapp_hid::listing::usb_ids;
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIDI_DEVICENAME, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
};

use super::{Prefix, RawKey};

/// The generic desktop's keyboard, in HID terms.
const PAGE: u16 = 0x01;
const KEYBOARD: u16 = 0x06;
/// Of `RAWKEYBOARD::Flags`.
const RELEASED: u16 = 1;
const AFTER_E0: u16 = 2;
const AFTER_E1: u16 = 4;

/// Has Windows post the keys to `window` (WM_INPUT), whichever program is in front, or no
/// longer.
pub fn watch(window: HWND, on: bool) -> io::Result<()> {
    let keyboards = RAWINPUTDEVICE {
        usUsagePage: PAGE,
        usUsage: KEYBOARD,
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        // Windows wants none to stop.
        hwndTarget: if on { window } else { ptr::null_mut() },
    };
    // SAFETY: one structure of the size given, which outlives the call; `window` is this
    // thread's own.
    let done = unsafe { RegisterRawInputDevices(&raw const keyboards, 1, size_of::<RAWINPUTDEVICE>() as u32) };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The key a WM_INPUT is about, and whether it went down.
pub fn read(lparam: LPARAM) -> Option<(RawKey, bool)> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: `input` has `size` bytes, enough for a keyboard's report; a handle that is not
    // one, or a longer report, is an error (`u32::MAX`), and nothing is then written.
    let read = unsafe {
        GetRawInputData(
            lparam as HRAWINPUT,
            RID_INPUT,
            (&raw mut input).cast(),
            &raw mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || input.header.dwType != RIM_TYPEKEYBOARD {
        return None;
    }
    // SAFETY: the header says that the union holds a keyboard's part; every bit pattern is
    // valid for it.
    let key = unsafe { input.data.keyboard };
    let prefix = match key.Flags {
        flags if flags & AFTER_E0 != 0 => Prefix::E0,
        flags if flags & AFTER_E1 != 0 => Prefix::E1,
        _ => Prefix::None,
    };
    let raw = RawKey {
        keyboard: input.header.hDevice as usize,
        scan: key.MakeCode,
        prefix,
    };
    Some((raw, key.Flags & RELEASED == 0))
}

/// The USB IDs of the keyboard Windows calls `keyboard`; `None` for one made up by a program,
/// or that is not on USB.
pub fn keyboard_ids(keyboard: usize) -> Option<(u16, u16)> {
    let mut path = [0u16; 512];
    let mut length = path.len() as u32;
    // SAFETY: `path` has room for `length` characters; an unknown device is an error.
    let written = unsafe {
        GetRawInputDeviceInfoW(
            keyboard as HANDLE,
            RIDI_DEVICENAME,
            path.as_mut_ptr().cast(),
            &raw mut length,
        )
    };
    let path = path.get(..written as usize)?;
    let end = path.iter().position(|&unit| unit == 0).unwrap_or(path.len());
    usb_ids(&String::from_utf16_lossy(&path[..end]))
}
