//! FFI module: text drawn by Windows (GDI) into a small picture in memory.

#![allow(unsafe_code)]

use std::io;
use std::mem::size_of;
use std::ptr;

use rigsapp_core::decks::face::{Shape, Writer};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_EDITCONTROL,
    DT_END_ELLIPSIS, DT_NOPREFIX, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, FW_SEMIBOLD, GdiFlush, HDC, HFONT,
    OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

/// Fonts kept: a deck uses few sizes.
const FONTS: usize = 6;

pub struct Letters {
    memory: HDC,
    /// By height of the letters.
    fonts: Vec<(usize, HFONT)>,
}

// SAFETY: a memory context and fonts belong to the process, not to a thread; only one thread uses
// them at a time (`&mut self`).
unsafe impl Send for Letters {}

impl Letters {
    pub fn new() -> io::Result<Self> {
        // SAFETY: null: a context like the screen's, deleted in `drop`.
        let memory = unsafe { CreateCompatibleDC(ptr::null_mut()) };
        if memory.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: our own context.
        unsafe {
            SetBkMode(memory, TRANSPARENT as i32);
            SetTextColor(memory, 0x00FF_FFFF);
        }
        Ok(Self {
            memory,
            fonts: Vec::new(),
        })
    }

    fn font(&mut self, height: usize) -> HFONT {
        if let Some((_, font)) = self.fonts.iter().find(|(known, _)| *known == height) {
            return *font;
        }
        if self.fonts.len() == FONTS {
            let (_, old) = self.fonts.remove(0);
            // SAFETY: made by CreateFontW, in no context any more, deleted once.
            unsafe { DeleteObject(old) };
        }
        let name: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
        // SAFETY: the name is NUL-terminated and lives until the end of the call. Grey edges,
        // never coloured ones: what is read back is how much each point is covered.
        let font = unsafe {
            CreateFontW(
                -(height as i32),
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_DEFAULT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                ANTIALIASED_QUALITY.into(),
                0,
                name.as_ptr(),
            )
        };
        self.fonts.push((height, font));
        font
    }

    /// The room `text` takes in letters of `height`, on lines of `width` at most.
    fn measured(&mut self, text: &mut [u16], height: usize, width: usize) -> (usize, usize) {
        let font = self.font(height);
        let mut room = RECT {
            right: width as i32,
            ..RECT::default()
        };
        // SAFETY: our own context and font, put back after; the text's length is given; `room`
        // is for Windows to fill (DT_CALCRECT draws nothing).
        unsafe {
            let before = SelectObject(self.memory, font);
            DrawTextW(
                self.memory,
                text.as_mut_ptr(),
                text.len() as i32,
                &raw mut room,
                DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
            );
            SelectObject(self.memory, before);
        }
        (room.right.max(0) as usize, room.bottom.max(0) as usize)
    }

    fn drawn(&mut self, text: &mut [u16], height: usize, (width, tall): (usize, usize)) -> Shape {
        let nothing = Shape::default();
        if width == 0 || tall == 0 {
            return nothing;
        }
        let font = self.font(height);
        let layout = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative: from the top row down.
                biHeight: -(tall as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut points = ptr::null_mut();
        // SAFETY: `layout` describes the picture, whose points Windows allocates (all black) and
        // gives in `points`; no file behind it.
        let bitmap = unsafe {
            CreateDIBSection(
                self.memory,
                &raw const layout,
                DIB_RGB_COLORS,
                &raw mut points,
                ptr::null_mut(),
                0,
            )
        };
        if bitmap.is_null() || points.is_null() {
            return nothing;
        }
        let mut room = RECT {
            right: width as i32,
            bottom: tall as i32,
            ..RECT::default()
        };
        // SAFETY: our own context, font and picture; what the context held is put back before the
        // picture is deleted. `points` holds width × tall points of 4 bytes, read once Windows has
        // finished drawing and before the picture is deleted. DT_END_ELLIPSIS without
        // DT_MODIFYSTRING does not write in the text.
        unsafe {
            let font_before = SelectObject(self.memory, font);
            let bitmap_before = SelectObject(self.memory, bitmap);
            DrawTextW(
                self.memory,
                text.as_mut_ptr(),
                text.len() as i32,
                &raw mut room,
                DT_CENTER | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS | DT_EDITCONTROL,
            );
            GdiFlush();
            let read = std::slice::from_raw_parts(points.cast::<[u8; 4]>(), width * tall);
            let covered = read.iter().map(|point| point[1]).collect();
            SelectObject(self.memory, bitmap_before);
            SelectObject(self.memory, font_before);
            DeleteObject(bitmap);
            Shape {
                width,
                height: tall,
                covered,
            }
        }
    }
}

impl Writer for Letters {
    fn write(&mut self, text: &str, height: usize, width: usize, lines: usize) -> Shape {
        let mut text: Vec<u16> = text.encode_utf16().collect();
        // Too long for its room: smaller letters, then what does not fit is cut.
        let mut chosen = height;
        loop {
            let (wide, tall) = self.measured(&mut text, chosen, width);
            let line = self.measured(&mut [u16::from(b'X')], chosen, width).1;
            let fits = wide <= width && tall <= line * lines;
            if fits || chosen <= 9 || chosen * 10 <= height * 6 {
                return self.drawn(&mut text, chosen, (wide.min(width), tall.min(line * lines)));
            }
            chosen -= 1;
        }
    }
}

impl Drop for Letters {
    fn drop(&mut self) {
        // SAFETY: made by us, in no context any more, deleted once.
        unsafe {
            for (_, font) in self.fonts.drain(..) {
                DeleteObject(font);
            }
            DeleteDC(self.memory);
        }
    }
}
