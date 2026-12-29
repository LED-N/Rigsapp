//! What Windows says of the wallpaper (`IDesktopWallpaper`), and its picture, read by Windows'
//! own decoders (WIC): whatever Windows shows, without a decoder shipped with the app.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3). Only reads: nothing
//! here changes the wallpaper.

#![allow(unsafe_code)]

use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Foundation::{E_FAIL, GENERIC_READ};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapFrameDecode, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    DESKTOP_WALLPAPER_POSITION, DWPOS_CENTER, DWPOS_FIT, DWPOS_SPAN, DWPOS_STRETCH, DWPOS_TILE, DesktopWallpaper,
    IDesktopWallpaper,
};
use windows::core::{Error, PCWSTR, PWSTR, Result, w};

use super::{Area, Copy, Fit, Picture, Seen, compose, on_its_side, place, plain, upright};

/// COM, for this thread, until dropped.
struct Com(());

impl Com {
    fn start() -> Result<Self> {
        // SAFETY: undone in `drop`, on the same thread: neither type here can change thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self(()))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: undoes `start`; what used COM was dropped before (the order of the fields).
        unsafe { CoUninitialize() };
    }
}

/// A file, and what tells that it was replaced.
type Version = (PathBuf, Option<(SystemTime, u64)>);

/// All that the copy depends on.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    /// The user's own file, then the copy Windows keeps of it. None: a plain colour.
    files: Vec<Version>,
    ground: [u8; 3],
    fit: Fit,
    screen: Area,
    desktop: Area,
    size: (u32, u32),
}

pub struct Wallpaper {
    pictures: IWICImagingFactory,
    last: Option<Shown>,
    // After what uses it.
    _com: Com,
}

impl Wallpaper {
    pub fn open() -> std::result::Result<Self, String> {
        let open = || -> Result<Self> {
            let com = Com::start()?;
            // SAFETY: COM is set up on this thread, for as long as what is made here.
            let pictures = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?;
            Ok(Self {
                pictures,
                last: None,
                _com: com,
            })
        };
        open().map_err(|error| told(&error))
    }

    /// The wallpaper of the main screen now, `size` pixels large.
    pub fn look(&mut self, size: (u32, u32)) -> Seen {
        let shown = match shown(size) {
            Ok(shown) => shown,
            Err(error) => {
                self.last = None;
                return Seen::Unknown(told(&error));
            }
        };
        if self.last.as_ref() == Some(&shown) {
            return Seen::Same;
        }
        let seen = self.copy(&shown);
        self.last = Some(shown);
        seen.map_or_else(|error| Seen::Unknown(told(&error)), Seen::New)
    }

    /// The picture of this file, filling `size` pixels: what goes past them is left out. The
    /// name's extension does not matter.
    pub fn picture(&self, file: &Path, size: (u32, u32)) -> std::result::Result<Copy, String> {
        let whole = [0.0, 0.0, f64::from(size.0), f64::from(size.1)];
        let shown = Shown {
            files: Vec::new(),
            ground: [0; 3],
            fit: Fit::Fill,
            screen: whole,
            desktop: whole,
            size,
        };
        self.copy_of(file, &shown).map_err(|error| told(&error))
    }

    fn copy(&self, shown: &Shown) -> Result<Copy> {
        if shown.files.is_empty() {
            return Ok(plain(shown.size, shown.ground));
        }
        let mut last = Error::from(E_FAIL);
        for (file, _) in &shown.files {
            match self.copy_of(file, shown) {
                Ok(copy) => return Ok(copy),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    fn copy_of(&self, file: &Path, shown: &Shown) -> Result<Copy> {
        let name: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
        let (mut width, mut height) = (0, 0);
        // SAFETY: a name that ends with a zero and outlives the call; valid out-pointers.
        let frame = unsafe {
            let decoder = self.pictures.CreateDecoderFromFilename(
                PCWSTR(name.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            frame.GetSize(&raw mut width, &raw mut height)?;
            frame
        };
        let orientation = orientation(&frame);
        let turned = |(width, height)| {
            if on_its_side(orientation) {
                (height, width)
            } else {
                (width, height)
            }
        };
        let size = turned((width, height));
        let placed = place(shown.fit, size, shown.screen, shown.desktop, shown.size).ok_or(Error::from(E_FAIL))?;
        // As it is in its file: turned afterwards, once small.
        let (width, height) = turned((placed.width, placed.height));
        let mut pixels = vec![0; width as usize * height as usize * 4];
        // SAFETY: live objects of this thread; the buffer holds `height` lines of `width` pixels
        // of four bytes, as said to the call; no rectangle means the whole picture.
        unsafe {
            let scaler = self.pictures.CreateBitmapScaler()?;
            scaler.Initialize(&frame, width, height, WICBitmapInterpolationModeFant)?;
            let converter = self.pictures.CreateFormatConverter()?;
            converter.Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        }
        let picture = upright(Picture { width, height, pixels }, orientation);
        Ok(compose(shown.size, shown.ground, Some((&picture, placed))))
    }
}

/// How the camera was held (EXIF, 1 to 8); 1 when the file does not say.
fn orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    let read = |name: PCWSTR| {
        let mut value = PROPVARIANT::default();
        // SAFETY: a live frame, a constant name, and a valid out-pointer that frees itself.
        unsafe {
            frame
                .GetMetadataQueryReader()?
                .GetMetadataByName(name, &raw mut value)?;
        }
        u16::try_from(&value)
    };
    // In a JPEG, then in a TIFF.
    read(w!("/app1/ifd/{ushort=274}"))
        .or_else(|_| read(w!("/ifd/{ushort=274}")))
        .unwrap_or(1)
}

/// What Windows says it shows on the main screen.
fn shown(size: (u32, u32)) -> Result<Shown> {
    // SAFETY: COM is set up on this thread (`Wallpaper::open`); every out-pointer is the
    // binding's own.
    unsafe {
        let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        let mut screens: Vec<(Area, PWSTR)> = Vec::new();
        for at in 0..desktop.GetMonitorDevicePathCount()? {
            let Ok(name) = desktop.GetMonitorDevicePathAt(at) else {
                continue;
            };
            // A screen no longer plugged in is still listed: it has no place.
            match desktop.GetMonitorRECT(PCWSTR(name.0)) {
                Ok(area) if area.right > area.left && area.bottom > area.top => {
                    let [left, top] = [area.left, area.top].map(f64::from);
                    let area = [left, top, f64::from(area.right) - left, f64::from(area.bottom) - top];
                    screens.push((area, name));
                }
                _ => CoTaskMemFree(Some(name.0.cast())),
            }
        }
        // The main screen is the one that holds the origin.
        let main = screens
            .iter()
            .position(|(area, _)| area[0] == 0.0 && area[1] == 0.0)
            .unwrap_or(0);
        let read = || -> Result<(Area, PathBuf)> {
            let (area, name) = screens.get(main).ok_or(Error::from(E_FAIL))?;
            // It changes with each picture of a slideshow.
            let file = desktop.GetWallpaper(PCWSTR(name.0))?;
            let path = PathBuf::from(String::from_utf16_lossy(file.as_wide()));
            CoTaskMemFree(Some(file.0.cast()));
            Ok((*area, path))
        };
        let found = read();
        for (_, name) in &screens {
            CoTaskMemFree(Some(name.0.cast()));
        }
        let (screen, file) = found?;
        let colour = desktop.GetBackgroundColor()?.0.to_le_bytes();
        let edge = |of: fn(&Area) -> f64, best: fn(f64, f64) -> f64| {
            screens
                .iter()
                .map(|(area, _)| of(area))
                .reduce(best)
                .unwrap_or_default()
        };
        let (left, top) = (edge(|area| area[0], f64::min), edge(|area| area[1], f64::min));
        let (right, bottom) = (
            edge(|area| area[0] + area[2], f64::max),
            edge(|area| area[1] + area[3], f64::max),
        );
        Ok(Shown {
            files: files(file),
            ground: [colour[0], colour[1], colour[2]],
            fit: fit(desktop.GetPosition()?),
            screen,
            desktop: [left, top, right - left, bottom - top],
            size,
        })
    }
}

fn fit(position: DESKTOP_WALLPAPER_POSITION) -> Fit {
    match position {
        DWPOS_CENTER => Fit::Centre,
        DWPOS_TILE => Fit::Tile,
        DWPOS_STRETCH => Fit::Stretch,
        DWPOS_FIT => Fit::Whole,
        DWPOS_SPAN => Fit::Span,
        _ => Fit::Fill,
    }
}

/// The user's file, and the copy Windows keeps: the file may be gone, or on a disk that is not
/// there, while Windows still shows it.
fn files(file: PathBuf) -> Vec<Version> {
    if file.as_os_str().is_empty() {
        return Vec::new();
    }
    let kept = std::env::var_os("APPDATA")
        .map(|folder| Path::new(&folder).join(r"Microsoft\Windows\Themes\TranscodedWallpaper"));
    std::iter::once(file)
        .chain(kept)
        .map(|file| {
            let version = fs::metadata(&file)
                .and_then(|known| Ok((known.modified()?, known.len())))
                .ok();
            (file, version)
        })
        .collect()
}

/// Never the name of the file: it goes to the log.
fn told(error: &Error) -> String {
    format!("{} ({:#010x})", error.message(), error.code().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bitmap of 4 × 2 pixels, its left half red, its right half blue.
    fn bitmap() -> Vec<u8> {
        let mut file = b"BM".to_vec();
        file.extend(78u32.to_le_bytes());
        file.extend([0; 4]);
        file.extend(54u32.to_le_bytes());
        file.extend(40u32.to_le_bytes());
        file.extend(4i32.to_le_bytes());
        file.extend(2i32.to_le_bytes());
        file.extend([1, 0, 24, 0]);
        file.extend([0; 24]);
        // Blue, green, red.
        let line = [[0, 0, 200], [0, 0, 200], [200, 0, 0], [200, 0, 0]].concat();
        file.extend(line.repeat(2));
        file
    }

    fn asked(files: Vec<Version>) -> Shown {
        Shown {
            files,
            ground: [0; 3],
            fit: Fit::Fill,
            screen: [0.0, 0.0, 1920.0, 960.0],
            desktop: [0.0, 0.0, 1920.0, 960.0],
            size: (40, 20),
        }
    }

    #[test]
    fn windows_reads_the_picture_and_the_second_file_when_the_first_is_gone() {
        let folder = std::env::temp_dir().join(format!("Rigsapp-wallpaper-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // Without an extension, as the copy Windows keeps.
        let file = folder.join("Kept");
        fs::write(&file, bitmap()).unwrap();
        let wallpaper = Wallpaper::open().unwrap();
        let copy = wallpaper.copy(&asked(vec![(folder.join("gone.jpg"), None), (file.clone(), None)]));
        let nothing = wallpaper.copy(&asked(vec![(folder.join("gone.jpg"), None)]));
        let chosen = wallpaper.picture(&file, (10, 20)).unwrap();
        fs::write(&file, b"not a picture").unwrap();
        assert!(wallpaper.picture(&file, (10, 20)).is_err());
        let broken = wallpaper.copy(&asked(vec![(file, None)]));
        fs::remove_dir_all(&folder).unwrap();
        let copy = copy.unwrap();
        assert_eq!((copy.width, copy.height), (40, 20));
        let (left, right) = (&copy.pixels[..3], &copy.pixels[39 * 3..40 * 3]);
        assert!(left[0] > 80 && left[2] < 10, "{left:?}");
        assert!(right[2] > 80 && right[0] < 10, "{right:?}");
        assert_eq!((chosen.width, chosen.height, chosen.pixels.len()), (10, 20, 600));
        assert!(nothing.is_err() && broken.is_err());
    }

    #[test]
    fn looking_twice_makes_one_copy() {
        let mut wallpaper = Wallpaper::open().unwrap();
        // A computer without a desktop (a test server) may not say.
        if let Seen::New(copy) = wallpaper.look((320, 184)) {
            assert_eq!(copy.pixels.len(), 320 * 184 * 3);
            assert_eq!(wallpaper.look((320, 184)), Seen::Same);
            assert!(matches!(wallpaper.look((480, 276)), Seen::New(_)));
        }
    }
}
