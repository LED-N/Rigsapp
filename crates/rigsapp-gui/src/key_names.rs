//! FFI: the name Windows gives a key on the user's keyboard layout (`GetKeyNameTextW`): "Q" for
//! the key a US keyboard calls "A" on a French AZERTY one, "Échap" for Escape on a French
//! Windows. Only reads Windows' tables: no keyboard hook, nothing typed is seen.

#![allow(unsafe_code)]

use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyNameTextW;

/// A key's name, from its scan code as winit gives it (set 1, `0xE0xx` for the extended keys);
/// `None` when Windows has none.
pub fn key_name(scancode: u32) -> Option<String> {
    // The message's layout: the scan code in bits 16-23, "extended" in bit 24. Bit 25 stays 0:
    // left and right keys keep their own names ("Ctrl" and "Right Ctrl").
    let extended = scancode & 0xFF00 == 0xE000;
    let lparam = ((scancode & 0xFF) << 16) | if extended { 1 << 24 } else { 0 };
    let lparam = i32::try_from(lparam).ok()?;
    let mut buffer = [0u16; 64];
    let size = i32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` is valid for `size` UTF-16 units, which is the size given; Windows writes
    // at most that many (the terminating zero included) and returns how many it wrote.
    let written = unsafe { GetKeyNameTextW(lparam, buffer.as_mut_ptr(), size) };
    let written = usize::try_from(written).ok().filter(|&written| written > 0)?;
    let name = String::from_utf16_lossy(&buffer[..written.min(buffer.len())]);
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Match the virtual key consumed by the controller engine. The caller passes
/// one focused winit key event. Never queries live keyboard state.
pub fn virtual_key(scancode: u32) -> Option<u8> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK_EX, MapVirtualKeyW};
    // SAFETY: integer-only layout translation. Zero denotes no mapping.
    let vk = unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK_EX) };
    u8::try_from(vk).ok().filter(|v| (8..=254).contains(v))
}

pub fn name_for_vk(vk: u8) -> Option<String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC_EX, MapVirtualKeyW};
    // SAFETY: pure lookup in the calling thread's layout, with no pointers.
    let scan = unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC_EX) };
    (scan != 0).then(|| key_name(scan)).flatten()
}
