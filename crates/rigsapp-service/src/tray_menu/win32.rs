//! The tray menu's window: shows what `drawn.rs` paints, and moves it.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).
//!
//! It lives only while the menu is open, on the tray's thread, whose messages it goes on
//! handling, as Windows' own menus do. It closes on a choice, on Escape and as soon as another
//! window comes forward: nothing is hooked, nothing watches the pointer elsewhere.
//!
//! A timer runs only while something moves: the menu as it opens, a page that takes the place of
//! another, the line of the user's voice while they speak. None of it where Windows is asked to
//! show no animation.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::io;
use std::mem;
use std::ptr;
use std::time::{Duration, Instant};

use rigsapp_core::wide;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CLEARTYPE_QUALITY, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, FW_MEDIUM, FrameRect, GetMonitorInfoW,
    HBITMAP, HDC, HFONT, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SRCCOPY,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE, VK_F10, VK_LEFT, VK_MENU, VK_RETURN,
    VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_FOCUS, GetMessageW,
    HWND_TOPMOST, IDC_ARROW, KillTimer, LWA_ALPHA, LoadCursorW, MSG, OBJID_CLIENT, PostMessageW, PostQuitMessage,
    RegisterClassW, SPI_GETCLIENTAREAANIMATION, SW_SHOW, SWP_NOACTIVATE, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW,
    TranslateMessage, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::drawn::{self, Align, Moment, Text, eased};
use super::paint::{Canvas, Colour};
use super::{Act, Entry, ROW, Session, Voice, scaled};
use crate::log;

/// What [`Menu::choice`] returns when something the menu shows changed ([`changed`]).
pub const READ_AGAIN: usize = usize::MAX;

/// The size at 100 % of the texts left to Windows, in pixels.
const TEXT_SIZE: i32 = 13;

const TIMER: usize = 1;
/// Between two drawings, in milliseconds: of a movement, then of the line of the voice alone.
const QUICK: u32 = 15;
const SLOW: u32 = 33;
/// How long the menu takes to open, and one page to take the place of another.
const TURN: Duration = Duration::from_millis(260);
/// The colour of a tile, on its way to another one.
const SLIDE: Duration = Duration::from_millis(220);
/// Until the gauges are full.
const FILL: Duration = Duration::from_millis(1000);
/// How far under its place the menu starts, at 100 %.
const RISE: i32 = 20;
/// The line of a voice that says nothing: not quite flat.
const QUIET: f32 = 0.08;

/// As Windows writes colours: blue first.
fn colour_ref([r, g, b]: Colour) -> COLORREF {
    u32::from_le_bytes([r, g, b, 0])
}

/// The menu open on this thread.
struct Open {
    window: HWND,
    session: Session,
    look: Look,
    /// Where the icon was clicked: the menu grows from there, away from the taskbar.
    anchor: POINT,
    /// To the left of that point, and above it: decided once, whatever the groups add.
    towards: (bool, bool),
    /// The part of the screen the menu may cover.
    screen: RECT,
    size: (i32, i32),
    /// The rows above the window's top, in pixels: only when they do not all fit.
    scrolled: i32,
    /// The pointer where it last was: opening the menu under it is not a move.
    pointer: Option<(i32, i32)>,
    /// When it opened.
    since: Instant,
    /// A page takes the place of another: since when, from the right or not, and the height of
    /// the one it replaces.
    turn: Option<(Instant, bool, i32)>,
    /// The tile that was on before, and since when another one is.
    slide: Option<(Instant, usize)>,
    /// How loud the line of the voice is, from 0 to 1, and how loud the voice is.
    loud: f32,
    heard: f32,
    /// How long that line has moved, in seconds, and when it last did.
    waved: f32,
    ticked: Instant,
    /// What the timer waits between two drawings; 0: it does not run.
    timer: u32,
    /// Everything but the line of the voice, as long as nothing else changes.
    drawn: Option<drawn::Page>,
    /// Windows is asked to show no animation.
    calm: bool,
    /// Set when the menu is over: the choice, 0 for none.
    over: Option<usize>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// The menu, open until it is dropped.
pub struct Menu(HWND);

impl Menu {
    /// Shows the menu near (`x`, `y`); `None` when it cannot be shown (the log says why).
    pub fn open(entries: Vec<Entry>, x: i32, y: i32) -> Option<Self> {
        Self::create(Session::new(entries), POINT { x, y })
            .inspect_err(|error| log::line(format_args!("Cannot show the tray menu: {error}")))
            .ok()
    }

    /// Shows what the menu holds now, a choice made in it.
    pub fn show(&self, entries: Vec<Entry>) {
        OPEN.with_borrow_mut(|open| {
            if let Some(open) = open {
                let before = open.session.tile_on();
                open.session.show(entries);
                open.slide_from(before);
            }
        });
        arrange(self.0);
        told(self.0);
        animate(self.0);
    }

    fn create(session: Session, anchor: POINT) -> io::Result<Self> {
        let class = wide("Rigsapp.Menu");
        // SAFETY: null name: the module of the running program.
        let module = unsafe { GetModuleHandleW(ptr::null()) };
        let description = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(window_procedure),
            hInstance: module,
            // SAFETY: null module: one of Windows' own cursors.
            hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
            lpszClassName: class.as_ptr(),
            // SAFETY: a plain C structure, valid when zeroed.
            ..unsafe { mem::zeroed() }
        };
        // SAFETY: `description` and the name live until the end of the call. Registered again
        // each time the menu opens: refused then, and still there.
        unsafe { RegisterClassW(&raw const description) };
        // SAFETY: the class name lives until the end of the call; no parent, no parameter. Made
        // at the anchor, so that Windows gives it the scale of that screen.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                anchor.x,
                anchor.y,
                1,
                1,
                ptr::null_mut(),
                ptr::null_mut(),
                module,
                ptr::null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        let this = Self(window);
        // SAFETY: our own window, alive.
        let dpi = i32::try_from(unsafe { GetDpiForWindow(window) }).unwrap_or(96).max(96);
        let mut open = Open {
            window,
            session,
            look: Look::new(dpi, dress(window))?,
            anchor,
            screen: work_area(anchor),
            size: (0, 0),
            scrolled: 0,
            pointer: None,
            since: Instant::now(),
            turn: None,
            slide: None,
            loud: QUIET,
            heard: 0.0,
            waved: 0.0,
            ticked: Instant::now(),
            timer: 0,
            drawn: None,
            calm: !animations(),
            towards: (false, false),
            over: None,
        };
        let (width, height) = open.session.cells(dpi).1;
        open.towards = (
            anchor.x + width > open.screen.right,
            anchor.y + height > open.screen.bottom,
        );
        OPEN.with_borrow_mut(|cell| *cell = Some(open));
        arrange(window);
        animate(window);
        // SAFETY: our own window. In the foreground, it learns when the user goes elsewhere; the
        // click on the icon gives this process the right to come forward.
        unsafe {
            ShowWindow(window, SW_SHOW);
            SetForegroundWindow(window);
            SetFocus(window);
        }
        Ok(this)
    }

    /// Waits for a choice: its number, or 0 once the menu is dismissed.
    pub fn choice(&self) -> usize {
        loop {
            let over = OPEN.with_borrow_mut(|open| match open {
                // Dismissed: said again to whoever asks again.
                Some(open) if open.over == Some(0) => Some(0),
                // What is chosen is done once its page has left: doing it may take a moment.
                Some(open) if open.turning() => None,
                Some(open) => open.over.take(),
                None => Some(0),
            });
            if let Some(choice) = over {
                return choice;
            }
            // SAFETY: a plain C structure, valid when zeroed.
            let mut message: MSG = unsafe { mem::zeroed() };
            // SAFETY: `message` is a live local; no filter: the tray's own messages go on.
            match unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } {
                -1 => return 0,
                0 => {
                    // The service stops while the menu is open: said again to its own loop.
                    // SAFETY: no pointer.
                    unsafe { PostQuitMessage(i32::try_from(message.wParam).unwrap_or(0)) };
                    return 0;
                }
                // SAFETY: the message just received.
                _ => unsafe {
                    TranslateMessage(&raw const message);
                    DispatchMessageW(&raw const message);
                },
            }
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // Taken out first: destroying the window sends it messages.
        let open = OPEN.with_borrow_mut(Option::take);
        // SAFETY: made by CreateWindowExW on this thread, destroyed once.
        unsafe { DestroyWindow(self.0) };
        drop(open);
    }
}

/// Something the menu shows is no longer so: whoever waits for a choice reads it again.
pub fn changed() {
    OPEN.with_borrow_mut(|open| {
        if let Some(open) = open {
            open.over.get_or_insert(READ_AGAIN);
        }
    });
}

/// The user's voice is this loud, in dBFS: its line follows, when a menu is open.
pub fn heard(dbfs: f32) {
    let window = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut()?;
        open.heard = ((dbfs + 52.0) / 42.0).clamp(0.0, 1.0);
        Some(open.window)
    });
    if let Some(window) = window {
        animate(window);
    }
}

/// Whether Windows shows animations (Settings, Accessibility, Visual effects).
fn animations() -> bool {
    let mut on: i32 = 1;
    // SAFETY: this question is answered in a BOOL, a live local; refused, it stays as it is.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    on != 0
}

/// The corners and the border of Windows 11's own menus. False: this Windows has neither, the
/// border is drawn.
fn dress(window: HWND) -> bool {
    let set = |attribute: i32, value: u32| {
        // SAFETY: `value` lives until the end of the call, with its size; an attribute this
        // Windows does not know is refused.
        unsafe {
            DwmSetWindowAttribute(
                window,
                attribute as u32,
                (&raw const value).cast(),
                size_of::<u32>() as u32,
            ) >= 0
        }
    };
    set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32) && set(DWMWA_BORDER_COLOR, colour_ref(drawn::BORDER))
}

/// The screen around `point`, less the taskbar.
fn work_area(point: POINT) -> RECT {
    // SAFETY: a plain C structure, valid when zeroed.
    let mut info: MONITORINFO = unsafe { mem::zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    // SAFETY: always a screen; `info` is a live local whose size is set.
    unsafe { GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), &raw mut info) };
    info.rcWork
}

/// Along one axis: a menu of `size` from `at` or up to it, inside the screen.
fn along(at: i32, before: bool, size: i32, low: i32, high: i32) -> i32 {
    let start = if before { at - size } else { at };
    start.min(high - size).max(low)
}

/// Gives the window the size of its rows, at its place, on the way there while it moves. A page
/// taller than the one before grows upwards, near the bottom of the screen.
fn arrange(window: HWND) {
    let place = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut()?;
        let (width, height) = open.session.cells(open.look.dpi).1;
        let screen = open.screen;
        let mut tall = height.min(screen.bottom - screen.top);
        if let Some((since, _, from)) = open.turn {
            let part = eased(share(since, TURN));
            tall = from + ((tall - from) as f32 * part).round() as i32;
        }
        open.size = (width, tall);
        open.drawn = None;
        open.scrolled = open.scrolled.clamp(0, (height - tall).max(0));
        let x = along(open.anchor.x, open.towards.0, width, screen.left, screen.right);
        let y = along(open.anchor.y, open.towards.1, tall, screen.top, screen.bottom);
        let shown = if open.calm { 1.0 } else { eased(share(open.since, TURN)) };
        let low = (scaled(RISE, open.look.dpi) as f32 * (1.0 - shown)).round() as i32;
        let y = if open.towards.1 { y + low } else { y - low };
        Some((x, y, width, tall, (shown * 255.0).round() as u8))
    });
    if let Some((x, y, width, height, seen)) = place {
        // SAFETY: our own window; no pointer. No borrow is held: it sends messages.
        unsafe {
            SetLayeredWindowAttributes(window, 0, seen, LWA_ALPHA);
            SetWindowPos(window, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
            InvalidateRect(window, ptr::null(), 0);
        }
    }
}

/// How much of `whole` has gone by since then, from 0 to 1.
fn share(since: Instant, whole: Duration) -> f32 {
    (since.elapsed().as_secs_f32() / whole.as_secs_f32()).min(1.0)
}

/// One step of what moves. The timer stops once nothing does.
fn tick(window: HWND) {
    let moving = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut()?;
        let gone = open.ticked.elapsed().as_secs_f32().min(0.1);
        open.ticked = Instant::now();
        let goal = open.goal();
        open.loud += (goal - open.loud) * (gone * 9.0).min(1.0);
        open.waved += gone;
        let moving = open.since.elapsed() < TURN || open.turn.is_some();
        open.turn = open.turn.filter(|turn| turn.0.elapsed() < TURN);
        open.slide = open.slide.filter(|slide| slide.0.elapsed() < SLIDE);
        if moving || open.slide.is_some() || open.since.elapsed() < FILL {
            open.drawn = None;
        }
        Some(moving)
    });
    if moving == Some(true) {
        arrange(window);
    }
    // SAFETY: our own window; no rectangle: all of it.
    unsafe { InvalidateRect(window, ptr::null(), 0) };
    animate(window);
}

/// Starts the timer, slows it or stops it, by what moves now.
fn animate(window: HWND) {
    let timer = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut()?;
        let wait = open.pace();
        if open.timer == 0 && wait > 0 {
            open.ticked = Instant::now();
        }
        (std::mem::replace(&mut open.timer, wait) != wait).then_some(wait)
    });
    // SAFETY: our own window, its own timer; no function of ours to call.
    unsafe {
        match timer {
            Some(0) => {
                KillTimer(window, TIMER);
                // As it is now that nothing moves.
                InvalidateRect(window, ptr::null(), 0);
            }
            Some(wait) => {
                SetTimer(window, TIMER, wait, None);
            }
            None => {}
        }
    }
}

/// Something else is aimed at: drawn, and told to screen readers, which read the window's name.
fn told(window: HWND) {
    let name = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut()?;
        open.drawn = None;
        open.reveal();
        let (cells, _) = open.session.cells(open.look.dpi);
        let cell = open.session.aimed().and_then(|at| cells.get(at))?;
        Some(cell.shown.said())
    });
    if let Some(name) = name {
        let name = wide(&name);
        // SAFETY: our own window; the text lives until the end of the call.
        unsafe {
            SetWindowTextW(window, name.as_ptr());
            NotifyWinEvent(EVENT_OBJECT_FOCUS, window, OBJID_CLIENT, 0);
        }
    }
    // SAFETY: our own window; no rectangle: all of it.
    unsafe { InvalidateRect(window, ptr::null(), 0) };
}

fn close(window: HWND, choice: usize) {
    OPEN.with_borrow_mut(|open| {
        if let Some(open) = open {
            // Dismissed for good; a choice is taken by `choice`.
            if choice == 0 || open.over.is_none() {
                open.over = Some(choice);
            }
        }
    });
    // SAFETY: our own window; wakes the loop of `wait`.
    unsafe { PostMessageW(window, WM_NULL, 0, 0) };
}

/// A click, or Enter, on what is aimed at. Nothing while a page takes the place of another: the
/// second half of a double click is not for what came under the pointer.
fn act(window: HWND) {
    let acted = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut().filter(|open| !open.turning())?;
        let (before, height) = (open.session.tile_on(), open.size.1);
        let acted = open.session.act();
        open.slide_from(before);
        match acted {
            Act::Into => open.turn_from(height, true),
            Act::Back(_) => open.turn_from(height, false),
            Act::Choose(_) | Act::Nothing => {}
        }
        Some(acted)
    });
    match acted {
        Some(Act::Choose(id)) => close(window, id),
        Some(Act::Back(Some(id))) => {
            turned(window);
            close(window, id);
        }
        Some(Act::Into | Act::Back(None)) => turned(window),
        Some(Act::Nothing) | None => {}
    }
    animate(window);
}

/// Another page shows.
fn turned(window: HWND) {
    arrange(window);
    told(window);
    animate(window);
}

fn key(window: HWND, key: u16) {
    let moved = |action: &dyn Fn(&mut Session)| {
        OPEN.with_borrow_mut(|open| {
            if let Some(open) = open {
                let (before, height) = (open.session.open, open.size.1);
                action(&mut open.session);
                if open.session.open != before {
                    open.turn_from(height, open.session.open.is_some());
                }
            }
        });
    };
    match key {
        // From a page, back to the menu first.
        VK_ESCAPE if OPEN.with_borrow(|open| open.as_ref().is_some_and(|open| open.session.open.is_some())) => {
            moved(&Session::fold);
        }
        VK_ESCAPE | VK_TAB | VK_MENU | VK_F10 => return close(window, 0),
        VK_RETURN | VK_SPACE => {
            act(window);
            return;
        }
        VK_DOWN => moved(&|session| session.step(true)),
        VK_UP => moved(&|session| session.step(false)),
        VK_RIGHT => moved(&|session| session.arrow(true)),
        VK_LEFT => moved(&|session| session.arrow(false)),
        _ => return,
    }
    turned(window);
}

/// The two coordinates of a mouse message, from the window's corner.
fn position(lparam: LPARAM) -> (i32, i32) {
    let half = |value: isize| i32::from(value as u16 as i16);
    (half(lparam), half(lparam >> 16))
}

/// The pointer is over the menu at `at`, or left it.
fn pointed(window: HWND, at: Option<(i32, i32)>) {
    let changed = OPEN.with_borrow_mut(|open| {
        let Some(open) = open.as_mut() else { return false };
        let first = open.pointer.is_none();
        if at.is_some() && open.pointer == at {
            // Windows sends a move when a window changes under a still pointer: the arrows
            // would lose their row.
            return false;
        }
        open.pointer = at;
        let cell = at.and_then(|(x, y)| {
            let (cells, _) = open.session.cells(open.look.dpi);
            cells
                .iter()
                .position(|cell| cell.shown.stops() && cell.area.holds(x, y + open.scrolled))
        });
        // The first move says where the pointer is; the leaving is asked for once.
        if first && at.is_some() {
            let mut leave = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            // SAFETY: `leave` is a live local, with its size.
            unsafe { TrackMouseEvent(&raw mut leave) };
        }
        let changed = open.session.aim(cell);
        if changed {
            open.drawn = None;
        }
        changed
    });
    if changed {
        // SAFETY: our own window; no rectangle: all of it.
        unsafe { InvalidateRect(window, ptr::null(), 0) };
    }
}

unsafe extern "system" fn window_procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => paint(window),
        // All is drawn by WM_PAINT.
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE => pointed(window, Some(position(lparam))),
        WM_MOUSELEAVE => pointed(window, None),
        WM_LBUTTONUP | WM_RBUTTONUP => {
            OPEN.with_borrow_mut(|open| {
                if let Some(open) = open {
                    // What is under the pointer, whatever the arrows aimed at since it moved.
                    open.pointer = None;
                }
            });
            pointed(window, Some(position(lparam)));
            act(window);
        }
        WM_TIMER => tick(window),
        WM_MOUSEWHEEL => {
            let turned = i32::from((wparam >> 16) as u16 as i16);
            OPEN.with_borrow_mut(|open| {
                if let Some(open) = open {
                    open.scrolled -= turned * scaled(ROW, open.look.dpi) * 3 / 120;
                }
            });
            arrange(window);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => key(window, wparam as u16),
        // No sound for a key that means nothing here.
        WM_CHAR => {}
        // Another window comes forward.
        WM_ACTIVATE if wparam as u32 & 0xFFFF == WA_INACTIVE => close(window, 0),
        // SAFETY: the message as Windows gave it.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    0
}

fn paint(window: HWND) {
    // SAFETY: a plain C structure, valid when zeroed.
    let mut painted: PAINTSTRUCT = unsafe { mem::zeroed() };
    // SAFETY: our own window, during WM_PAINT; ended below.
    let screen = unsafe { BeginPaint(window, &raw mut painted) };
    if !screen.is_null() {
        OPEN.with_borrow_mut(|open| {
            if let Some(open) = open {
                open.draw(screen);
            }
        });
    }
    // SAFETY: pairs with BeginPaint above.
    unsafe { EndPaint(window, &raw const painted) };
}

impl Open {
    /// Scrolls to what is aimed at, when all does not fit.
    fn reveal(&mut self) {
        let (cells, _) = self.session.cells(self.look.dpi);
        let Some(area) = self.session.aimed().and_then(|at| cells.get(at)).map(|cell| cell.area) else {
            return;
        };
        let edge = scaled(super::EDGE, self.look.dpi);
        let low = area.bottom() + edge - self.size.1;
        self.scrolled = self.scrolled.max(low).min(area.y - edge).max(0);
    }

    /// A page takes the place of one of this height.
    fn turn_from(&mut self, height: i32, forward: bool) {
        self.scrolled = 0;
        if !self.calm {
            self.turn = Some((Instant::now(), forward, height));
        }
    }

    fn turning(&self) -> bool {
        self.turn.is_some_and(|turn| turn.0.elapsed() < TURN)
    }

    /// The colour leaves the tile that was on, when another one is.
    fn slide_from(&mut self, before: Option<usize>) {
        if let Some(before) = before.filter(|_| !self.calm && self.session.tile_on() != before) {
            self.slide = Some((Instant::now(), before));
        }
    }

    fn voice(&self) -> Option<Voice> {
        self.session.entries.iter().find_map(|entry| match entry {
            Entry::Voice(voice) => Some(*voice),
            _ => None,
        })
    }

    /// How loud the line of the voice should be.
    fn goal(&self) -> f32 {
        match self.voice() {
            Some(Voice::Clean | Voice::Raw) => self.heard.max(QUIET),
            _ => 0.0,
        }
    }

    /// What the timer waits between two drawings.
    fn pace(&self) -> u32 {
        if self.calm {
            return 0;
        }
        let goal = self.goal();
        if self.since.elapsed() < FILL || self.turn.is_some() || self.slide.is_some() {
            QUICK
        } else if self.session.open.is_none() && (goal > QUIET || (goal - self.loud).abs() > 0.01) {
            SLOW
        } else {
            0
        }
    }

    fn moment(&self) -> Moment {
        if self.calm {
            return Moment::REST;
        }
        Moment {
            age: self.since.elapsed().as_secs_f32() * 1000.0,
            turned: self.turn.map_or(1.0, |turn| eased(share(turn.0, TURN))),
            forward: self.turn.is_none_or(|turn| turn.1),
            slid: self.slide.map(|(since, from)| (from, eased(share(since, SLIDE)))),
        }
    }

    /// Draws in memory, then on the screen at once: no flicker. While the voice alone moves, the
    /// rest is only copied.
    fn draw(&mut self, screen: HDC) {
        let (width, height) = self.size;
        let drawn = self.drawn.take();
        let drawn =
            drawn.unwrap_or_else(|| drawn::page(&self.session, self.look.dpi, self.size, self.scrolled, self.moment()));
        let mut canvas = drawn.canvas.clone();
        if let Some((area, voice)) = drawn.voice {
            let loud = if self.calm { self.goal() } else { self.loud };
            drawn::voice(&mut canvas, area, voice, self.look.dpi, loud, self.waved);
        }
        // SAFETY: `screen` is a live context.
        let memory = unsafe { CreateCompatibleDC(screen) };
        if let Some(bitmap) = Bitmap::new(memory, &canvas, self.size) {
            // SAFETY: a live context and bitmap; the bitmap is taken out again before it goes.
            unsafe {
                let before = SelectObject(memory, bitmap.0);
                SetBkMode(memory, TRANSPARENT as i32);
                for text in &drawn.texts {
                    self.look.write(memory, text);
                }
                if !self.look.framed {
                    let whole = RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    };
                    let brush = Brush::new(colour_ref(drawn::BORDER));
                    FrameRect(memory, &raw const whole, brush.0);
                }
                BitBlt(screen, 0, 0, width, height, memory, 0, 0, SRCCOPY);
                SelectObject(memory, before);
            }
        }
        self.drawn = Some(drawn);
        // SAFETY: made above, holds nothing of ours any more, deleted once.
        unsafe { DeleteDC(memory) };
    }
}

/// What Windows writes with, at the scale of the menu's screen.
struct Look {
    dpi: i32,
    /// Windows', for the letters the window's typeface lacks.
    font: Font,
    /// Windows draws the border itself.
    framed: bool,
}

impl Look {
    fn new(dpi: i32, framed: bool) -> io::Result<Self> {
        Ok(Self {
            dpi,
            font: Font::new("Segoe UI", scaled(TEXT_SIZE, dpi), FW_MEDIUM)?,
            framed,
        })
    }

    /// `&` in a name is a letter like another (`DT_NOPREFIX`).
    fn write(&self, to: HDC, text: &Text) {
        let align = match text.align {
            Align::Left => 0,
            Align::Right => DT_RIGHT,
        };
        let letters: Vec<u16> = text.text.encode_utf16().collect();
        let count = i32::try_from(letters.len()).unwrap_or(0);
        let mut area = RECT {
            left: text.area.x,
            top: text.area.y,
            right: text.area.right(),
            bottom: text.area.bottom(),
        };
        // SAFETY: a live context and font, taken out again; the text and the rectangle live until
        // the end of the call, the text with its length.
        unsafe {
            let before = SelectObject(to, self.font.0);
            SetTextColor(to, colour_ref(text.colour));
            DrawTextW(
                to,
                letters.as_ptr(),
                count,
                &raw mut area,
                DT_SINGLELINE | DT_NOPREFIX | DT_VCENTER | DT_END_ELLIPSIS | align,
            );
            SelectObject(to, before);
        }
    }
}

/// What was painted, as Windows holds it.
struct Bitmap(HBITMAP);

impl Bitmap {
    fn new(to: HDC, canvas: &Canvas, (width, height): (i32, i32)) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the rows go from the top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let size = usize::try_from(width).ok()? * usize::try_from(height).ok()? * 4;
        if canvas.bgra.len() != size {
            return None;
        }
        let mut pixels = ptr::null_mut();
        // SAFETY: `info` and `pixels` are live locals; no file behind it.
        let bitmap =
            unsafe { CreateDIBSection(to, &raw const info, DIB_RGB_COLORS, &raw mut pixels, ptr::null_mut(), 0) };
        if bitmap.is_null() || pixels.is_null() {
            return None;
        }
        // SAFETY: Windows gave `width * height` pixels of four bytes, not drawn in yet; the
        // canvas has as many, checked above.
        unsafe { ptr::copy_nonoverlapping(canvas.bgra.as_ptr(), pixels.cast(), size) };
        Some(Self(bitmap))
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: made by CreateDIBSection, in no context any more, deleted once.
        unsafe { DeleteObject(self.0) };
    }
}

struct Brush(windows_sys::Win32::Graphics::Gdi::HBRUSH);

impl Brush {
    fn new(colour: COLORREF) -> Self {
        // SAFETY: no pointer.
        Self(unsafe { CreateSolidBrush(colour) })
    }
}

impl Drop for Brush {
    fn drop(&mut self) {
        // SAFETY: made by CreateSolidBrush, in no context, deleted once.
        unsafe { DeleteObject(self.0) };
    }
}

struct Font(HFONT);

impl Font {
    fn new(face: &str, size: i32, weight: u32) -> io::Result<Self> {
        let face = wide(face);
        // SAFETY: `face` is NUL-terminated and lives until the end of the call.
        let font = unsafe {
            CreateFontW(
                -size,
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                0,
                0,
                u32::from(CLEARTYPE_QUALITY),
                0,
                face.as_ptr(),
            )
        };
        if font.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(font))
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: made by CreateFontW, in no context any more, deleted once.
        unsafe { DeleteObject(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_stays_on_the_screen() {
        assert_eq!(along(100, false, 200, 0, 1000), 100);
        assert_eq!(along(990, true, 200, 0, 960), 760);
        // A group opened: pushed back only as far as needed.
        assert_eq!(along(700, false, 400, 0, 1000), 600);
        assert_eq!(along(300, true, 400, 0, 1000), 0);
        // Larger than the screen.
        assert_eq!(along(500, false, 2000, 0, 1000), 0);
    }

    /// The menu with made-up entries, to look at: `-- --ignored the_menu_on_the_screen`, with
    /// the menu to show in `RIGSAPP_MENU` (`tray::tests`).
    #[test]
    #[ignore = "opens a window and waits for a choice"]
    fn the_menu_on_the_screen() {
        let shown = std::env::var("RIGSAPP_MENU").unwrap_or_default();
        let menu = Menu::open(crate::tray::made_up_menu(&shown), 900, 1000).expect("a menu");
        heard(-18.0);
        loop {
            let choice = menu.choice();
            println!("chosen: {choice}");
            if choice == 0 {
                break;
            }
        }
    }
}
