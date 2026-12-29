//! FFI module: what a part of the front window shows, copied by Windows from the screen (GDI) into a small
//! picture in memory, always the same one.

#![allow(unsafe_code)]

use std::io;
use std::mem::size_of;
use std::ptr;

use rigsapp_core::matches::Game;
use rigsapp_core::matches::seen::Area;
use rigsapp_core::process_list;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow, GetWindowThreadProcessId};

use super::Screen;

pub struct Front {
    window: HWND,
    copy: Option<Copy>,
}

impl Front {
    pub fn open(game: Game) -> Option<Self> {
        // SAFETY: no argument.
        let window = unsafe { GetForegroundWindow() };
        let mut process = 0;
        // SAFETY: the window may be null or gone (then no process is given); `process` is a number for
        // Windows to fill.
        unsafe { GetWindowThreadProcessId(window, &raw mut process) };
        let program = process_list::running_processes()
            .ok()?
            .into_iter()
            .find(|found| process != 0 && found.id == process)?;
        game.is_played_by(&program.name).then_some(Self { window, copy: None })
    }
}

impl Screen for Front {
    fn size(&self) -> Option<(u32, u32)> {
        // SAFETY: no argument.
        if unsafe { GetForegroundWindow() } != self.window {
            return None;
        }
        let mut inside = RECT::default();
        // SAFETY: a window that may be gone (then the call fails), and a structure for Windows to fill.
        if unsafe { GetClientRect(self.window, &raw mut inside) } == 0 {
            return None;
        }
        Some((inside.right.try_into().ok()?, inside.bottom.try_into().ok()?))
    }

    fn look(&mut self, area: Area) -> Result<&[[u8; 4]], String> {
        let size = (area.width, area.height);
        if self.copy.as_ref().is_none_or(|copy| copy.size != size) {
            self.copy = None;
            self.copy = Some(Copy::new(size).map_err(|error| error.to_string())?);
        }
        let Some(copy) = &mut self.copy else {
            return Err("no picture".to_owned());
        };
        let mut corner = POINT {
            x: area.x as i32,
            y: area.y as i32,
        };
        // SAFETY: as in `size`.
        if unsafe { ClientToScreen(self.window, &raw mut corner) } == 0 {
            return Err("the window is gone".to_owned());
        }
        copy.take(corner).map_err(|error| error.to_string())
    }
}

/// A picture in memory that Windows draws into.
struct Copy {
    size: (u32, u32),
    memory: HDC,
    bitmap: HBITMAP,
    /// What `memory` held before `bitmap`: put back before it is deleted.
    before: HGDIOBJ,
    /// The points of `bitmap`, which owns them.
    points: *const [u8; 4],
}

impl Copy {
    fn new(size: (u32, u32)) -> io::Result<Self> {
        let layout = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0 as i32,
                // Negative: from the top row down.
                biHeight: -(size.1 as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: null: a context like the screen's. Deleted in `drop`.
        let memory = unsafe { CreateCompatibleDC(ptr::null_mut()) };
        if memory.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut points = ptr::null_mut();
        // SAFETY: `layout` describes a bitmap without a palette and outlives the call; Windows allocates the
        // points and says where they are.
        let bitmap = unsafe {
            CreateDIBSection(
                memory,
                &raw const layout,
                DIB_RGB_COLORS,
                &raw mut points,
                ptr::null_mut(),
                0,
            )
        };
        if bitmap.is_null() || points.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: made above, used nowhere else.
            unsafe { DeleteDC(memory) };
            return Err(error);
        }
        // SAFETY: both were made above.
        let before = unsafe { SelectObject(memory, bitmap) };
        Ok(Self {
            size,
            memory,
            bitmap,
            before,
            points: points.cast_const().cast(),
        })
    }

    /// What the screen shows from this point on.
    fn take(&mut self, corner: POINT) -> io::Result<&[[u8; 4]]> {
        let (width, height) = self.size;
        // SAFETY: null: the whole screen; released just below. Asked of the screen, not of the window: a
        // game draws without telling the window's own context.
        let screen = unsafe { GetDC(ptr::null_mut()) };
        if screen.is_null() {
            return Err(io::Error::other("Windows does not give the screen"));
        }
        // SAFETY: two live contexts; the picture is of this size.
        let drawn = unsafe {
            BitBlt(
                self.memory,
                0,
                0,
                width as i32,
                height as i32,
                screen,
                corner.x,
                corner.y,
                SRCCOPY,
            )
        };
        let error = io::Error::last_os_error();
        // SAFETY: given by `GetDC` above, for no window.
        unsafe { ReleaseDC(ptr::null_mut(), screen) };
        if drawn == 0 {
            return Err(error);
        }
        // SAFETY: no argument. Windows has then finished drawing into the points.
        unsafe { GdiFlush() };
        // SAFETY: the bitmap holds width x height points of 4 bytes, lives as long as `self`, and only the
        // call above writes into it, which needs `self` for itself.
        Ok(unsafe { std::slice::from_raw_parts(self.points, width as usize * height as usize) })
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        // SAFETY: all three were made in `new` and are used nowhere else; the bitmap leaves the context before
        // it is deleted.
        unsafe {
            SelectObject(self.memory, self.before);
            DeleteObject(self.bitmap);
            DeleteDC(self.memory);
        }
    }
}
