//! The window of the batteries in the taskbar.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).
//!
//! It is a child of Explorer's taskbar: it moves, hides (full-screen games, automatic hiding) and
//! goes with it. Windows then ties the input of the two threads together, so a slow thread of
//! Rigsapp could hold the taskbar up: the window has a thread of its own, which does nothing
//! else and never waits for the rest of the service. It exists only while the option is on, and
//! sleeps in `GetMessageW`: woken by a new level, a click, or the taskbar moving, hiding or
//! coming back (WinEvent hooks limited to the taskbar's thread; nothing is injected). Only while
//! the taskbar is missing or hidden does it look again by itself, less and less often.
//!
//! A program that replaces the taskbar hides Explorer's and may have a window of the same class.
//! Nothing is ever put in that one, and nobody would see what is in a hidden one: each device
//! then has its icon, which such a program shows with the others.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::io;
use std::ptr;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::taskbar_theme;
use rigsapp_core::wide;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FW_NORMAL, GdiFlush, GetTextFaceW, HDC, HFONT,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Controls::{
    TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP,
    TTS_NOPREFIX, TTTOOLINFOW,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::NIN_SELECT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_SHOW, FindWindowExW, GetMessageW, GetShellWindow, GetWindowRect, GetWindowThreadProcessId, HWND_TOP,
    IDC_ARROW, IsWindowVisible, KillTimer, LoadCursorW, MA_NOACTIVATE, MSG, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW,
    PostMessageW, PostThreadMessageW, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW, SetTimer,
    SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WINEVENT_OUTOFCONTEXT, WM_APP, WM_CONTEXTMENU,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_QUIT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_POPUP,
};

use super::{Area, Item, colour, place, tint};
use crate::log;

/// To the thread: the items, the theme or the taskbar may have changed.
const UPDATE: u32 = WM_APP + 1;
/// The taskbar moved: looked at once it has stopped for this long.
const PLACE_TIMER: usize = 1;
const PLACE_DELAY_MS: u32 = 100;
/// The batteries could not be placed (a hidden taskbar…): looked at again after a while.
const RETRY_TIMER: usize = 2;
/// To the thread, from its window: Explorer took it along with the taskbar.
const GONE: u32 = WM_APP + 2;
/// How long before looking again for a taskbar missing or hidden: twice as long each time.
const FIRST_WAIT_MS: u32 = 1_000;
const LONGEST_WAIT_MS: u32 = 16_000;
/// How long the batteries are neither in the taskbar nor icons, at the start or when something
/// hides the taskbar for a moment.
const PATIENCE: Duration = Duration::from_secs(5);
/// Sizes at 100 %, in pixels: Windows' own text and icons in the taskbar.
const TEXT_SIZE: i32 = 12;
const ICON_SIZE: i32 = 16;
/// Around the whole, between two devices, and between an icon and its text.
const MARGIN: i32 = 8;
const BETWEEN: i32 = 12;
const AFTER_ICON: i32 = 4;
const TOOLTIP_WIDTH: i32 = 500;

type Items = Arc<Mutex<Vec<Item>>>;

/// The batteries in the taskbar, as the tray's thread sees them.
pub struct Taskbar {
    owner: HWND,
    /// Sent to `owner` when `state` changes (`wparam`: [`State::code`]); `lparam`: which thread says so, for [`Taskbar::told`].
    news: u32,
    /// Sent to `owner` for a click, as an icon of the notification area would.
    clicks: u32,
    thread: Option<u32>,
    items: Items,
    state: State,
}

/// What the window's thread says of the batteries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing yet, or nothing to write.
    Waiting,
    Shown,
    /// They cannot be there, and have not been for a while: an icon each instead.
    Impossible,
}

impl State {
    fn code(self) -> WPARAM {
        match self {
            Self::Waiting => 2,
            Self::Shown => 1,
            Self::Impossible => 0,
        }
    }

    fn of(code: WPARAM) -> Self {
        match code {
            2 => Self::Waiting,
            1 => Self::Shown,
            _ => Self::Impossible,
        }
    }
}

impl Taskbar {
    pub fn new(owner: HWND, news: u32, clicks: u32) -> Self {
        Self {
            owner,
            news,
            clicks,
            thread: None,
            items: Items::default(),
            state: State::Waiting,
        }
    }

    pub fn is_on(&self) -> bool {
        self.thread.is_some()
    }

    /// The batteries are in the taskbar.
    pub fn is_shown(&self) -> bool {
        self.state == State::Shown
    }

    /// No icon each: they are in the taskbar, or about to be. An icon shown for an instant would
    /// stay for ever in Windows' list of icons.
    pub fn replaces_icons(&self) -> bool {
        self.is_on() && self.state != State::Impossible
    }

    /// Starts the window's thread (again, if it runs: Explorer made a new taskbar).
    pub fn start(&mut self) -> io::Result<()> {
        self.stop();
        let (started, ready) = mpsc::sync_channel(1);
        let link = Link {
            // A window handle is a number for Windows to look up, not memory.
            owner: self.owner as isize,
            news: self.news,
            clicks: self.clicks,
            items: Arc::clone(&self.items),
        };
        thread::Builder::new()
            .name("taskbar".to_owned())
            .stack_size(256 * 1024)
            .spawn(move || {
                let mut message = MSG::default();
                // SAFETY: `message` is a MSG to fill. This makes the thread's message queue, so
                // that what the tray posts from now on is not lost.
                unsafe { PeekMessageW(&raw mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
                // SAFETY: no pointer.
                let _ = started.send(unsafe { GetCurrentThreadId() });
                run(link);
            })?;
        // The thread answers before anything that could wait for Explorer.
        self.thread = Some(ready.recv().map_err(io::Error::other)?);
        Ok(())
    }

    /// Takes the batteries out of the taskbar. The thread ends by itself: nothing waits for it.
    pub fn stop(&mut self) {
        self.post(WM_QUIT);
        self.thread = None;
        self.state = State::Waiting;
    }

    /// What to write.
    pub fn set_items(&self, items: Vec<Item>) {
        let mut current = self.items.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = *current != items;
        *current = items;
        drop(current);
        // Not shown: perhaps the taskbar is back (Windows does not always tell).
        if changed || !self.is_shown() {
            self.update();
        }
    }

    /// Windows' colours changed, perhaps the taskbar's.
    pub fn update(&self) {
        self.post(UPDATE);
    }

    /// The message `news` arrived; `true` when it says something new.
    pub fn told(&mut self, wparam: WPARAM, lparam: LPARAM) -> bool {
        // From a thread stopped since: too late.
        if self.thread.map(|thread| thread as LPARAM) != Some(lparam) {
            return false;
        }
        let state = State::of(wparam);
        std::mem::replace(&mut self.state, state) != state
    }

    fn post(&self, message: u32) {
        if let Some(thread) = self.thread {
            // SAFETY: no pointer; a thread that has ended is refused.
            unsafe { PostThreadMessageW(thread, message, 0, 0) };
        }
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the window's thread knows of the tray's.
struct Link {
    owner: isize,
    news: u32,
    clicks: u32,
    items: Items,
}

impl Link {
    fn post(&self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        // SAFETY: no pointer; posting to a window that is gone fails harmlessly.
        unsafe { PostMessageW(self.owner as HWND, message, wparam, lparam) };
    }
}

/// The window's thread.
struct Widget {
    link: Link,
    window: HWND,
    tooltip: HWND,
    taskbar: HWND,
    notifications: HWND,
    /// What was drawn: not drawn again when nothing changed.
    drawn: Option<Drawn>,
    /// The left edge and size given to the window.
    placed: Option<(i32, i32, i32)>,
    told: Option<State>,
    /// Before the next look at a taskbar where they cannot be.
    wait_ms: u32,
    /// Since when they cannot be there.
    trouble: Option<Instant>,
}

#[derive(Clone, PartialEq, Eq)]
struct Drawn {
    items: Vec<Item>,
    height: i32,
    dpi: i32,
    light: bool,
    width: i32,
}

thread_local! {
    static WIDGET: RefCell<Option<Widget>> = const { RefCell::new(None) };
}

fn with_widget<R>(f: impl FnOnce(&mut Widget) -> R) -> Option<R> {
    WIDGET.with(|widget| widget.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Until the option is turned off: a taskbar that is not there yet, or no longer, is waited for.
fn run(mut link: Link) {
    let mut wait_ms = FIRST_WAIT_MS;
    let mut missing: Option<Instant> = None;
    loop {
        match create(link) {
            Ok(hooks) => {
                with_widget(Widget::update);
                let gone = follow();
                match remove(hooks) {
                    Some(back) if gone => link = back,
                    _ => return,
                }
                wait_ms = FIRST_WAIT_MS;
                missing = None;
            }
            Err((back, error)) => {
                link = back;
                if missing.is_none() {
                    log::line(format_args!("Batteries not written in the taskbar for now: {error}."));
                }
                if missing.get_or_insert_with(Instant::now).elapsed() >= PATIENCE {
                    // SAFETY: no pointer.
                    let thread = unsafe { GetCurrentThreadId() };
                    link.post(link.news, State::Impossible.code(), thread as LPARAM);
                }
            }
        }
        if !pause(wait_ms) {
            return;
        }
        wait_ms = (wait_ms * 2).min(LONGEST_WAIT_MS);
    }
}

/// The window's messages. `true`: it went with the taskbar; `false`: the thread must end.
fn follow() -> bool {
    let mut message = MSG::default();
    // SAFETY: `message` is a MSG for Windows to fill; null = this thread's windows and messages.
    while unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } > 0 {
        match message.message {
            UPDATE if message.hwnd.is_null() => {
                with_widget(Widget::update);
            }
            GONE if message.hwnd.is_null() => return true,
            // SAFETY: `message` was just filled by GetMessageW.
            _ => unsafe {
                DispatchMessageW(&raw const message);
            },
        }
    }
    false
}

/// Takes the window and its hooks away, and gives back the link to the tray.
fn remove(hooks: [HWINEVENTHOOK; 2]) -> Option<Link> {
    for hook in hooks.into_iter().filter(|hook| !hook.is_null()) {
        // SAFETY: the hook was set by this thread, and is removed once.
        unsafe { UnhookWinEvent(hook) };
    }
    // Taken out first: destroying the window calls its procedure, which must find nothing.
    let widget = WIDGET.with(|widget| widget.borrow_mut().take())?;
    // SAFETY: windows of this thread; one already gone with the taskbar is refused.
    unsafe {
        DestroyWindow(widget.tooltip);
        DestroyWindow(widget.window);
    }
    Some(widget.link)
}

/// Sleeps before the next search. `false`: the thread must end.
fn pause(wait_ms: u32) -> bool {
    // SAFETY: no window and no procedure: the timer posts WM_TIMER to this thread.
    let timer = unsafe { SetTimer(ptr::null_mut(), 0, wait_ms, None) };
    let mut message = MSG::default();
    // SAFETY: `message` is a MSG for Windows to fill; null = this thread's windows and messages.
    while unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } > 0 {
        if message.hwnd.is_null() && message.message == WM_TIMER && message.wParam == timer {
            // SAFETY: the timer set above.
            unsafe { KillTimer(ptr::null_mut(), timer) };
            return true;
        }
    }
    // Windows ends the timer with its thread.
    false
}

/// Makes the window in the taskbar, and the hooks that tell when the taskbar moves or hides.
fn create(link: Link) -> Result<[HWINEVENTHOOK; 2], (Link, String)> {
    let Some((taskbar, notifications)) = find_taskbar() else {
        return Err((link, "the taskbar was not found".to_owned()));
    };
    let window = match create_window(taskbar) {
        Ok(window) => window,
        Err(error) => return Err((link, error.to_string())),
    };
    let tooltip = create_tooltip(window);
    WIDGET.with(|widget| {
        *widget.borrow_mut() = Some(Widget {
            link,
            window,
            tooltip,
            taskbar,
            notifications,
            drawn: None,
            placed: None,
            told: None,
            wait_ms: FIRST_WAIT_MS,
            trouble: None,
        });
    });
    let mut process = 0;
    // SAFETY: `process` is a u32 to fill.
    let thread = unsafe { GetWindowThreadProcessId(taskbar, &raw mut process) };
    let hooks = [
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
    ]
    .map(|(first, last)| {
        // SAFETY: the hook calls `taskbar_moved` on this thread, from its message loop (out of
        // context: nothing is loaded into Explorer).
        let hook = unsafe {
            SetWinEventHook(
                first,
                last,
                ptr::null_mut(),
                Some(taskbar_moved),
                process,
                thread,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            log::line(format_args!(
                "Batteries in the taskbar: its moves will not be followed ({}).",
                io::Error::last_os_error()
            ));
        }
        hook
    });
    Ok(hooks)
}

/// Explorer's taskbar and its notification area. Another program may have windows of the same
/// classes, even in front: Explorer's are those of the program that draws the desktop.
fn find_taskbar() -> Option<(HWND, HWND)> {
    let taskbar_class = wide("Shell_TrayWnd");
    let notifications_class = wide("TrayNotifyWnd");
    // SAFETY: no pointer; null while there is no desktop yet.
    let shell = Some(process_of(unsafe { GetShellWindow() })).filter(|&shell| shell != 0)?;
    let mut taskbar = ptr::null_mut();
    loop {
        // SAFETY: NUL-terminated class names that live until the end of the calls; null parent:
        // the windows of the desktop, after the last one found. One gone since ends the search.
        let notifications = unsafe {
            taskbar = FindWindowExW(ptr::null_mut(), taskbar, taskbar_class.as_ptr(), ptr::null());
            if taskbar.is_null() {
                return None;
            }
            FindWindowExW(taskbar, ptr::null_mut(), notifications_class.as_ptr(), ptr::null())
        };
        if !notifications.is_null() && process_of(taskbar) == shell {
            return Some((taskbar, notifications));
        }
    }
}

/// 0: no such window.
fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: `process` is a u32 to fill; a window that is gone is refused.
    unsafe { GetWindowThreadProcessId(window, &raw mut process) };
    process
}

fn create_window(taskbar: HWND) -> io::Result<HWND> {
    let class_name = wide("Rigsapp.Taskbar");
    // SAFETY: a null name asks for this program's own module; IDC_ARROW is a system cursor.
    let (instance, cursor) = unsafe { (GetModuleHandleW(ptr::null()), LoadCursorW(ptr::null_mut(), IDC_ARROW)) };
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hCursor: cursor,
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };
    // SAFETY: `class` and its name live until the end of the call. Registered already (the option
    // was on before): refused, and the class is there. The window is a child of the taskbar, made
    // hidden and shown once it is drawn and placed; no menu (an identifier for a child) or data.
    let window = unsafe {
        RegisterClassW(&raw const class);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            ptr::null(),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            taskbar,
            ptr::null_mut(),
            instance,
            ptr::null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

/// The tooltip that names the devices; null if it cannot be made (nothing else needs it).
fn create_tooltip(window: HWND) -> HWND {
    // SAFETY: a class of Windows; no owner, menu or data. The messages carry a number, or a tool
    // that lives until the end of the call.
    unsafe {
        let tooltip = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            TOOLTIPS_CLASSW,
            ptr::null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        if !tooltip.is_null() {
            // A width makes the line breaks count.
            SendMessageW(tooltip, TTM_SETMAXTIPWIDTH, 0, TOOLTIP_WIDTH as LPARAM);
            let mut text = wide("");
            let tool = tool(window, &mut text);
            SendMessageW(tooltip, TTM_ADDTOOLW, 0, (&raw const tool) as LPARAM);
        }
        tooltip
    }
}

/// The whole window as one tool. `text` must outlive the use of the result.
fn tool(window: HWND, text: &mut [u16]) -> TTTOOLINFOW {
    TTTOOLINFOW {
        // The first version of the structure: the one every version of the controls accepts.
        cbSize: std::mem::offset_of!(TTTOOLINFOW, lParam) as u32,
        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd: window,
        uId: window as usize,
        lpszText: text.as_mut_ptr(),
        ..Default::default()
    }
}

extern "system" fn taskbar_moved(
    _hook: HWINEVENTHOOK,
    _event: u32,
    moved: HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if object != OBJID_WINDOW {
        return;
    }
    with_widget(|widget| {
        if moved == widget.taskbar || moved == widget.notifications {
            // SAFETY: our own window; setting the timer again restarts it.
            unsafe { SetTimer(widget.window, PLACE_TIMER, PLACE_DELAY_MS, None) };
        }
    });
}

extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let mut corner = RECT::default();
            // SAFETY: `corner` is a RECT to fill; `window` is alive.
            unsafe { GetWindowRect(window, &raw mut corner) };
            // As an icon says it: the place on the screen in `wparam`, the event in `lparam`.
            let x = corner.left + i32::from((lparam & 0xFFFF) as i16);
            let y = corner.top + i32::from(((lparam >> 16) & 0xFFFF) as i16);
            let place = (x & 0xFFFF) as usize | ((y & 0xFFFF) as usize) << 16;
            let event = if message == WM_LBUTTONUP {
                NIN_SELECT
            } else {
                WM_CONTEXTMENU
            };
            with_widget(|widget| widget.link.post(widget.link.clicks, place, event as LPARAM));
            0
        }
        // The taskbar's own menu must not open over Rigsapp's.
        WM_CONTEXTMENU => 0,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_TIMER if wparam == PLACE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, PLACE_TIMER) };
            with_widget(Widget::update);
            0
        }
        WM_TIMER if wparam == RETRY_TIMER => {
            with_widget(Widget::update);
            0
        }
        WM_NCDESTROY => {
            // Explorer took it along with the taskbar: `run` looks for the new one.
            with_widget(|_| {
                // SAFETY: no pointer.
                unsafe { PostThreadMessageW(GetCurrentThreadId(), GONE, 0, 0) };
            });
            // SAFETY: the arguments are those Windows passed.
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
        // SAFETY: the arguments are those Windows passed to this window procedure.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

impl Widget {
    /// Draws and places the window as things are now; what has not changed is left alone.
    fn update(&mut self) {
        // SAFETY: our own window; refused when the timer is not set.
        unsafe { KillTimer(self.window, RETRY_TIMER) };
        let state = match self.show() {
            Ok(true) => Some(State::Shown),
            Ok(false) => Some(State::Waiting),
            Err(error) => {
                let patient = self.trouble.get_or_insert_with(Instant::now).elapsed() < PATIENCE;
                if !patient && self.told != Some(State::Impossible) {
                    log::line(format_args!("Batteries not written in the taskbar: {error}."));
                }
                // Windows does not always tell that a hidden taskbar is back. Anything else (no
                // room, a vertical taskbar) changes with a move of the taskbar, which it tells.
                // SAFETY: no pointer; a window that is gone is not visible.
                if patient || unsafe { IsWindowVisible(self.taskbar) } == 0 {
                    // SAFETY: our own window; setting the timer again restarts it.
                    unsafe { SetTimer(self.window, RETRY_TIMER, self.wait_ms, None) };
                    self.wait_ms = (self.wait_ms * 2).min(LONGEST_WAIT_MS);
                }
                (!patient).then_some(State::Impossible)
            }
        };
        if state.is_some_and(|state| state != State::Impossible) {
            self.trouble = None;
            self.wait_ms = FIRST_WAIT_MS;
        }
        if state != Some(State::Shown) {
            // SAFETY: our own window.
            unsafe { ShowWindow(self.window, SW_HIDE) };
            self.placed = None;
        }
        if let Some(state) = state {
            self.tell(state);
        }
    }

    fn tell(&mut self, state: State) {
        if self.told != Some(state) {
            self.told = Some(state);
            // SAFETY: no pointer.
            let thread = unsafe { GetCurrentThreadId() };
            self.link.post(self.link.news, state.code(), thread as LPARAM);
        }
    }

    /// `false`: nothing to write.
    fn show(&mut self) -> io::Result<bool> {
        let items = self.link.items.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if items.is_empty() {
            return Ok(false);
        }
        // SAFETY: no pointer; a window that is gone is not visible.
        if unsafe { IsWindowVisible(self.taskbar) } == 0 {
            return Err(io::Error::other("another program hides Windows' taskbar"));
        }
        let taskbar = area(self.taskbar)?;
        let notifications = area(self.notifications)?;
        // SAFETY: no pointer; 0 for a window that is gone.
        let dpi = match unsafe { GetDpiForWindow(self.taskbar) } {
            0 => 96,
            dpi => dpi as i32,
        };
        let light = taskbar_theme::is_light();
        let height = taskbar.height();
        let same = self
            .drawn
            .as_ref()
            .filter(|drawn| drawn.items == items && drawn.height == height && drawn.dpi == dpi && drawn.light == light);
        let picture = match same {
            Some(_) => None,
            None => Some(Picture::draw(&items, height, dpi, light)?),
        };
        let width = match (&picture, same) {
            (Some(picture), _) => picture.width,
            (None, drawn) => drawn.map_or(0, |drawn| drawn.width),
        };
        let left = place(taskbar, notifications, width).ok_or_else(|| {
            io::Error::other(format!(
                "no room for {width} pixels (taskbar {taskbar:?}, notification area {notifications:?})"
            ))
        })?;
        if let Some(picture) = picture {
            picture.show(self.window)?;
            self.set_tooltip(&items);
            self.drawn = Some(Drawn {
                items,
                height,
                dpi,
                light,
                width,
            });
        }
        // Above the taskbar's other children each time: Explorer may have added some since.
        // SAFETY: our own window; coordinates in its parent.
        let placed = unsafe {
            SetWindowPos(
                self.window,
                HWND_TOP,
                left,
                0,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if placed == 0 {
            return Err(io::Error::last_os_error());
        }
        if self.placed.is_none() {
            log::line(format_args!(
                "Batteries written in the taskbar: {width} × {height} pixels at {left} ({dpi} dpi, taskbar {taskbar:?}, \
                 notification area {notifications:?})."
            ));
        }
        self.placed = Some((left, width, height));
        Ok(true)
    }

    fn set_tooltip(&self, items: &[Item]) {
        if self.tooltip.is_null() {
            return;
        }
        let lines: Vec<&str> = items.iter().map(|item| item.tooltip.as_str()).collect();
        let mut text = wide(&lines.join("\r\n"));
        let tool = tool(self.window, &mut text);
        // SAFETY: `tool` and `text` live until the end of the call, which copies them.
        unsafe { SendMessageW(self.tooltip, TTM_UPDATETIPTEXTW, 0, (&raw const tool) as LPARAM) };
    }
}

fn area(window: HWND) -> io::Result<Area> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a RECT to fill; a window that is gone is refused.
    if unsafe { GetWindowRect(window, &raw mut rect) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Area {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

/// A memory device context, deleted when dropped.
struct Canvas(HDC);

impl Canvas {
    fn new() -> io::Result<Self> {
        // SAFETY: null: compatible with the screen.
        let dc = unsafe { CreateCompatibleDC(ptr::null_mut()) };
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(dc))
    }

    /// The width of `text`, or where it is drawn: from `left`, centred in `height`.
    fn text(&self, font: &Font, text: &str, left: i32, height: i32, only_measure: bool) -> i32 {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT {
            left,
            top: 0,
            right: left,
            bottom: height,
        };
        let format = DT_SINGLELINE | DT_NOPREFIX;
        // SAFETY: the context and font are alive; `units` is given with its length, `rect` is
        // filled by DT_CALCRECT. The font is taken out of the context before it can be deleted.
        unsafe {
            let before = SelectObject(self.0, font.0);
            DrawTextW(
                self.0,
                units.as_mut_ptr(),
                units.len() as i32,
                &raw mut rect,
                format | DT_CALCRECT,
            );
            if !only_measure {
                rect.top = 0;
                rect.bottom = height;
                DrawTextW(
                    self.0,
                    units.as_mut_ptr(),
                    units.len() as i32,
                    &raw mut rect,
                    format | DT_VCENTER,
                );
            }
            SelectObject(self.0, before);
        }
        rect.right - rect.left
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: made by CreateCompatibleDC, deleted once.
        unsafe { DeleteDC(self.0) };
    }
}

struct Font(HFONT);

impl Font {
    fn new(face: &str, size: i32) -> io::Result<Self> {
        let face = wide(face);
        // SAFETY: `face` is NUL-terminated and lives until the end of the call. Grey smoothing:
        // coloured (ClearType) edges need to know what is behind.
        let font = unsafe {
            CreateFontW(
                -size,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                0,
                0,
                u32::from(ANTIALIASED_QUALITY),
                0,
                face.as_ptr(),
            )
        };
        if font.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(font))
    }

    /// The icon font of this Windows: the first of the two it really has.
    fn icons(canvas: &Canvas, size: i32) -> io::Result<Self> {
        let fluent = Self::new("Segoe Fluent Icons", size)?;
        let mut name = [0u16; 32];
        // SAFETY: the context and font are alive; at most `name.len()` units are written. The
        // font is taken out of the context again.
        let length = unsafe {
            let before = SelectObject(canvas.0, fluent.0);
            let length = GetTextFaceW(canvas.0, name.len() as i32, name.as_mut_ptr());
            SelectObject(canvas.0, before);
            length
        };
        let name = String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0).min(name.len())]);
        if name.trim_end_matches('\0') == "Segoe Fluent Icons" {
            Ok(fluent)
        } else {
            Self::new("Segoe MDL2 Assets", size)
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: made by CreateFontW, in no context any more, deleted once.
        unsafe { DeleteObject(self.0) };
    }
}

/// The batteries drawn, ready for the window.
struct Picture {
    canvas: Canvas,
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    /// What the context held before the bitmap.
    before: windows_sys::Win32::Graphics::Gdi::HGDIOBJ,
    width: i32,
    height: i32,
}

impl Picture {
    fn draw(items: &[Item], height: i32, dpi: i32, light: bool) -> io::Result<Self> {
        let scaled = |size: i32| (size * dpi + 48) / 96;
        let canvas = Canvas::new()?;
        let text_font = Font::new("Segoe UI", scaled(TEXT_SIZE))?;
        let icon_font = Font::icons(&canvas, scaled(ICON_SIZE))?;
        // Where each device's icons, its text and its end are.
        let mut columns = Vec::with_capacity(items.len());
        let mut x = scaled(MARGIN);
        for item in items {
            let icons = x;
            x += canvas.text(&icon_font, &item.icons, 0, height, true);
            let text = if item.text.is_empty() {
                x
            } else {
                x + scaled(AFTER_ICON)
            };
            x = text;
            if !item.text.is_empty() {
                x += canvas.text(&text_font, &item.text, 0, height, true);
            }
            columns.push((icons, text, x));
            x += scaled(BETWEEN);
        }
        let width = x - scaled(BETWEEN) + scaled(MARGIN);
        let size = usize::try_from(width)
            .ok()
            .zip(usize::try_from(height).ok())
            .filter(|&(width, height)| width > 0 && height > 0 && width <= 8192 && height <= 1024)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // rows from top to bottom
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = ptr::null_mut();
        // SAFETY: `info` describes a 32-bit image and lives until the end of the call; Windows
        // allocates its pixels, zeroed (black), and puts their address in `bits`.
        let bitmap = unsafe {
            CreateDIBSection(
                canvas.0,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                ptr::null_mut(),
                0,
            )
        };
        if bitmap.is_null() || bits.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the context and the bitmap are alive; `before` is put back in `drop`.
        let before = unsafe {
            SetBkMode(canvas.0, TRANSPARENT as i32);
            SetTextColor(canvas.0, 0x00FF_FFFF);
            SelectObject(canvas.0, bitmap)
        };
        let picture = Self {
            canvas,
            bitmap,
            before,
            width,
            height,
        };
        let mut spans = Vec::with_capacity(items.len());
        for (item, &(icons, text, end)) in items.iter().zip(&columns) {
            picture.canvas.text(&icon_font, &item.icons, icons, height, false);
            if !item.text.is_empty() {
                picture.canvas.text(&text_font, &item.text, text, height, false);
            }
            // Letters may lean over their box by a pixel or two: still this device's.
            let span = usize::try_from(icons - scaled(MARGIN / 2)).unwrap_or(0)
                ..usize::try_from(end + scaled(MARGIN / 2)).unwrap_or(0);
            spans.push((span, colour(item.tone, light)));
        }
        // SAFETY: once the drawing is flushed, the pixels are only ours: `width` × `height` of 4
        // bytes, without padding, alive as long as the bitmap (owned by `picture`).
        let pixels = unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(bits.cast::<u8>(), size.0 * size.1 * 4)
        };
        tint(pixels, size.0, &spans);
        Ok(picture)
    }

    fn show(&self, window: HWND) -> io::Result<()> {
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: `window` is our layered window; the context holds a premultiplied 32-bit bitmap
        // of `size`; the structures live until the end of the call. No position: kept.
        let done = unsafe {
            UpdateLayeredWindow(
                window,
                ptr::null_mut(),
                ptr::null(),
                &raw const size,
                self.canvas.0,
                &raw const origin,
                0,
                &raw const blend,
                ULW_ALPHA,
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the bitmap leaves the context, then is deleted once; the context goes after.
        unsafe {
            SelectObject(self.canvas.0, self.before);
            DeleteObject(self.bitmap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon::Tone;

    fn item(text: &str, tone: Tone) -> Item {
        Item {
            icons: super::super::glyph::MOUSE.to_string(),
            text: text.to_owned(),
            tone,
            tooltip: String::new(),
        }
    }

    #[test]
    fn draws_wider_with_more_devices_and_at_higher_scales() {
        let one = [item("87%", Tone::Normal)];
        let two = [item("87%", Tone::Normal), item("12%", Tone::Low)];
        let width = |items: &[Item], dpi| Picture::draw(items, dpi / 2, dpi, false).unwrap().width;
        assert!(width(&one, 96) > 2 * MARGIN + ICON_SIZE);
        assert!(width(&two, 96) > width(&one, 96) + BETWEEN);
        assert!(width(&two, 144) > width(&two, 96));
    }
}
