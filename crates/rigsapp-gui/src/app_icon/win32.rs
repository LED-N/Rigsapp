//! FFI: the icon in a program's file, which is never run.

#![allow(unsafe_code)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::MAX_PATH;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits,
    HBITMAP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW};

type Pixels = Vec<[u8; 4]>;

/// The first icon of a file, `side` pixels wide: its pixels and its mask, as Windows stores them,
/// from the top.
pub fn icon(file: &Path, side: usize) -> Option<(Pixels, Pixels)> {
    let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // Windows reads no longer path here.
    if path.len() > MAX_PATH as usize {
        return None;
    }
    let size = i32::try_from(side).ok()?;
    let mut icon: HICON = null_mut();
    // SAFETY: `path` ends with a zero; room for the one icon asked, no identifier wanted.
    unsafe { PrivateExtractIconsW(path.as_ptr(), 0, size, size, &raw mut icon, null_mut(), 1, 0) };
    if icon.is_null() {
        return None;
    }
    let mut parts = ICONINFO::default();
    // SAFETY: `icon` is ours; `parts` receives two bitmaps, deleted below.
    let known = unsafe { GetIconInfo(icon, &raw mut parts) } != 0;
    let read = known.then(|| Some((pixels(parts.hbmColor, side)?, pixels(parts.hbmMask, side)?)));
    // SAFETY: the icon and its bitmaps (null when there is none: ignored) are ours, in no device
    // context, and not used after.
    unsafe {
        DeleteObject(parts.hbmColor);
        DeleteObject(parts.hbmMask);
        DestroyIcon(icon);
    }
    read.flatten()
}

fn pixels(bitmap: HBITMAP, side: usize) -> Option<Pixels> {
    if bitmap.is_null() {
        return None;
    }
    let size = i32::try_from(side).ok()?;
    let mut pixels = vec![[0u8; 4]; side * side];
    let mut asked = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            // Negative: from the top.
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: a context of our own, deleted below.
    let context = unsafe { CreateCompatibleDC(null_mut()) };
    if context.is_null() {
        return None;
    }
    // SAFETY: `bitmap` is in no context; `pixels` holds the `side` lines of `side` pixels of
    // 4 bytes that `asked` describes; at 32 bits, no colour table is written after the header.
    let lines = unsafe {
        GetDIBits(
            context,
            bitmap,
            0,
            size as u32,
            pixels.as_mut_ptr().cast(),
            &raw mut asked,
            DIB_RGB_COLORS,
        )
    };
    // SAFETY: created above, deleted once.
    unsafe { DeleteDC(context) };
    (lines == size).then_some(pixels)
}
