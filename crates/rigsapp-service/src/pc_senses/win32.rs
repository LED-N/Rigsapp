//! FFI module: the colours of the main screen (GDI, shrunk by Windows to a few points), and the
//! time of the last key or mouse movement.

#![allow(unsafe_code)]

use std::io;
use std::mem::size_of;
use std::ptr;
use std::time::Duration;

use rigsapp_core::light_show::{Colour, MIRROR_COLUMNS};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode,
    StretchBlt,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

use super::{POINTS, WIDTH, blocks, strip};
use crate::light_player::See;

/// For how long nobody has touched the keyboard or the mouse, in this session.
pub fn left_alone() -> Duration {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: a structure of the size it says, for Windows to fill.
    if unsafe { GetLastInputInfo(&raw mut last) } == 0 {
        return Duration::ZERO;
    }
    // SAFETY: no argument. Both count milliseconds and start again from 0 every 49 days.
    let now = unsafe { GetTickCount() };
    Duration::from_millis(now.wrapping_sub(last.dwTime).into())
}

/// A small picture in memory, that Windows draws the screen into.
pub struct ScreenColours {
    memory: HDC,
    bitmap: HBITMAP,
    /// What `memory` held before `bitmap`: put back before it is deleted.
    before: HGDIOBJ,
    /// The points of `bitmap`, which owns them.
    points: *const [u8; 4],
}

impl ScreenColours {
    pub fn open() -> io::Result<Self> {
        let layout = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH as i32,
                // Negative: from the top row down.
                biHeight: -(POINTS as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: null: a context like the screen's. Released in `drop`.
        let memory = unsafe { CreateCompatibleDC(ptr::null_mut()) };
        if memory.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut points = ptr::null_mut();
        // SAFETY: `layout` describes a bitmap without a palette and outlives the call; Windows
        // allocates the points and says where they are.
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
        // SAFETY: as above. Points are skipped, not averaged: `blocks` averages those left, and
        // Windows' own average costs much more.
        unsafe { SetStretchBltMode(memory, COLORONCOLOR) };
        Ok(Self {
            memory,
            bitmap,
            before,
            points: points.cast_const().cast(),
        })
    }
}

impl See for ScreenColours {
    fn row(&mut self, row: usize) -> Result<[Colour; MIRROR_COLUMNS], String> {
        // SAFETY: no pointer.
        let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let (first, lines) = strip(row, height);
        // SAFETY: null: the whole screen; released just below.
        let screen = unsafe { GetDC(ptr::null_mut()) };
        if screen.is_null() {
            return Err("Windows does not give the screen".to_owned());
        }
        // SAFETY: two live contexts; the main screen starts at 0, 0.
        let drawn = unsafe {
            StretchBlt(
                self.memory,
                0,
                0,
                WIDTH as i32,
                POINTS as i32,
                screen,
                0,
                first,
                width,
                lines,
                SRCCOPY,
            )
        };
        // SAFETY: no pointer; read before anything else can change it.
        let error = unsafe { GetLastError() };
        // SAFETY: given by `GetDC` above, for no window.
        unsafe { ReleaseDC(ptr::null_mut(), screen) };
        if drawn == 0 {
            return Err(io::Error::from_raw_os_error(error as i32).to_string());
        }
        // SAFETY: no argument. Windows has then finished drawing into the points.
        unsafe { GdiFlush() };
        // SAFETY: the bitmap holds WIDTH x POINTS points of 4 bytes, lives as long as `self`,
        // and only the call above, on this thread, writes into it.
        let points = unsafe { std::slice::from_raw_parts(self.points, WIDTH * POINTS) };
        Ok(blocks(points))
    }
}

impl Drop for ScreenColours {
    fn drop(&mut self) {
        // SAFETY: all three were made in `open` and are used nowhere else; the bitmap leaves
        // the context before it is deleted.
        unsafe {
            SelectObject(self.memory, self.before);
            DeleteObject(self.bitmap);
            DeleteDC(self.memory);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use rigsapp_core::light_show::MIRROR_ROWS;
    use windows_sys::Win32::System::Threading::GetCurrentThread;
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

    use super::*;

    fn cycles() -> u64 {
        let mut cycles = 0;
        // SAFETY: this thread's pseudo handle, and a number for Windows to fill.
        unsafe { QueryThreadCycleTime(GetCurrentThread(), &raw mut cycles) };
        cycles
    }

    /// Only times are printed: nothing of what the screen shows.
    fn measure(name: &str, per_second: f64, mut look: impl FnMut(usize)) {
        const LOOKS: usize = 64;
        let (mut spent, mut lasted) = (0, Duration::ZERO);
        for turn in 0..LOOKS {
            // As far apart as the service's own looks: a tight loop would keep caches warm.
            thread::sleep(Duration::from_millis(66));
            let (start, before) = (Instant::now(), cycles());
            look(turn);
            spent += cycles() - before;
            lasted += start.elapsed();
        }
        println!(
            "{name:<28} {:>7.3} ms of processor, {:>7.3} ms long",
            spent as f64 / per_second / LOOKS as f64 * 1000.0,
            lasted.as_secs_f64() / LOOKS as f64 * 1000.0,
        );
    }

    /// What a look at the screen costs: one row, as the service does, and all of them.
    /// `cargo test --release -p rigsapp-service screen_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measure, not a check"]
    fn screen_cost() {
        let (start, before) = (Instant::now(), cycles());
        while start.elapsed() < Duration::from_millis(300) {
            std::hint::spin_loop();
        }
        let per_second = (cycles() - before) as f64 / start.elapsed().as_secs_f64();
        let mut screen = ScreenColours::open().unwrap();
        for _ in 0..2 {
            measure("one row", per_second, |turn| {
                screen.row(turn % MIRROR_ROWS).unwrap();
            });
            measure("every row", per_second, |_| {
                for row in 0..MIRROR_ROWS {
                    screen.row(row).unwrap();
                }
            });
        }
    }
}
