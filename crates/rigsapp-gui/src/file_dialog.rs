//! FFI: Windows' own dialog to choose a file. Only asks for a path: the window reads the
//! file itself.

#![allow(unsafe_code)]

use std::path::PathBuf;

use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

/// The picture the user chose; `None`: none. As [`choose`].
pub fn choose_picture() -> Option<PathBuf> {
    choose("PNG, JPEG, GIF\0*.png;*.jpg;*.jpeg;*.gif\0\0", None)
}

/// A photo: what the decoders of Windows usually read. As [`choose`].
pub fn choose_photo() -> Option<PathBuf> {
    choose(
        "JPEG, PNG, WEBP, HEIC, BMP\0*.jpg;*.jpeg;*.jpe;*.jfif;*.png;*.webp;*.heic;*.heif;*.avif;*.bmp;*.tif;*.tiff;*.gif\0*.*\0*.*\0\0",
        None,
    )
}

/// A photo, a GIF or a video: what Windows usually shows. As [`choose`].
pub fn choose_clip() -> Option<PathBuf> {
    choose(
        "JPEG, PNG, HEIC, WEBP, GIF, MP4, MOV, MKV\0*.jpg;*.jpeg;*.jpe;*.jfif;*.png;*.webp;*.bmp;*.heic;*.heif;*.avif;*.tif;*.tiff;*.gif;*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv;*.webm;*.3gp\0*.*\0*.*\0\0",
        None,
    )
}

/// A sound: what Windows can read. As [`choose`].
pub fn choose_sound() -> Option<PathBuf> {
    choose(
        "MP3, WAV, M4A, FLAC, WMA, MP4\0*.mp3;*.wav;*.m4a;*.aac;*.flac;*.wma;*.mp4;*.m4v;*.mov;*.wmv;*.3gp\0*.*\0*.*\0\0",
        None,
    )
}

/// Any file: a program, a shortcut, a document.
pub fn choose_any_file() -> Option<PathBuf> {
    choose("*.*\0*.*\0\0", None)
}

/// A friend's settings. As [`choose`].
pub fn choose_settings() -> Option<PathBuf> {
    choose(SETTINGS, None)
}

/// Where to save settings to give, `name` proposed; Windows asks before one is replaced.
pub fn save_settings(name: &str) -> Option<PathBuf> {
    choose(SETTINGS, Some(name))
}

const SETTINGS: &str = "RigsApp (*.rigsapp)\0*.rigsapp\0\0";

/// The file the user chose; `None`: none. Returns once the dialog is closed: to be called
/// on a thread of its own, the window goes on drawing meanwhile.
/// `filter`: pairs of texts, each ended by a zero, the list by another one.
/// `save`: a file to write, and the name proposed for it.
fn choose(filter: &'static str, save: Option<&str>) -> Option<PathBuf> {
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let extension: Vec<u16> = "rigsapp\0".encode_utf16().collect();
    let mut path: Vec<u16> = save.unwrap_or_default().encode_utf16().take(200).collect();
    path.resize(4096, 0);
    // SAFETY: no borrowed data. The dialog shows Explorer's extensions, which need COM on their
    // thread; undone below if it was done here (a negative result: it was not).
    let com = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    let mut asked = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        // Added to a name typed without one; an existing file is chosen as it is.
        lpstrDefExt: if save.is_some() {
            extension.as_ptr()
        } else {
            std::ptr::null()
        },
        Flags: OFN_EXPLORER
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR
            | if save.is_some() {
                OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    // SAFETY: `asked` has its own size; `filter` (ended by two zeros), `extension` (by one) and
    // `path` (writable, its length given, ended by zeros) outlive the call, which keeps none of
    // them. The other fields are null or 0.
    let chosen = unsafe {
        if save.is_some() {
            GetSaveFileNameW(&raw mut asked)
        } else {
            GetOpenFileNameW(&raw mut asked)
        }
    } != 0;
    if com >= 0 {
        // SAFETY: matches the successful CoInitializeEx above, on the same thread.
        unsafe { CoUninitialize() };
    }
    let end = path.iter().position(|&unit| unit == 0).unwrap_or(path.len());
    (chosen && end > 0).then(|| {
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_wide(&path[..end]))
    })
}
