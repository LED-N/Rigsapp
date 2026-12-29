//! The window opens once per session: a second launch (a click on the tray icon, a shortcut)
//! brings the first one's window to the front, then ends.
//!
//! The second program may do it: Windows lets the program the user just started take the
//! foreground (the service passes its right on when it starts the window). The first one,
//! in the background, could only make its taskbar button flash.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr;

use rigsapp_core::process_list;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, EnumWindows, GW_OWNER, GetClassNameW, GetWindow, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, MSG, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE,
};
use windows_sys::core::BOOL;

/// Brings to the front the window of another process running `program` ("Rigsapp.exe");
/// `false` if there is none (still starting, or closing).
pub fn show_other_instance(program: &str) -> bool {
    let own = std::process::id();
    let Ok(processes) = process_list::running_processes() else {
        return false;
    };
    processes
        .iter()
        .filter(|process| process.id != own && process.name.eq_ignore_ascii_case(program))
        .find_map(|process| main_window_of(process.id))
        .is_some_and(bring_forward)
}

/// This program's window, as another program names it; 0: none.
pub fn own_window() -> isize {
    main_window_of(std::process::id()).map_or(0, |window| window as isize)
}

/// What another program is about to show may come over this window.
pub fn let_others_forward() {
    // SAFETY: no pointer; without the right to give, the call only fails.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// winit (Slint's windows) receives the events of the whole program through a second window,
/// invisible to the user but "visible" for Windows.
const EVENT_TARGET: &str = "Winit Thread Event Target";

fn is_event_target(window: HWND) -> bool {
    let mut name = [0_u16; 64];
    // SAFETY: the buffer is as long as said; a window that no longer exists only makes the call
    // return 0.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    let name = &name[..usize::try_from(length).unwrap_or(0)];
    name.iter().copied().eq(EVENT_TARGET.encode_utf16())
}

/// Whether this message, one the event loop is about to handle, asks that second window to
/// close. Task Manager, `taskkill` or an installer do: they close every window of a program, or
/// the first one they find. Left to Windows, it would be destroyed: the program would then no
/// longer hear of anything, not even that it has to end.
pub fn closes_event_target(message: *const c_void) -> bool {
    // SAFETY: winit gives its hook a pointer to the `MSG` it has just received, valid during the
    // call (`EventLoopBuilderExtWindows::with_msg_hook`).
    let message = unsafe { &*message.cast::<MSG>() };
    message.message == WM_CLOSE && is_event_target(message.hwnd)
}

/// What `visit` looks for, and what it found.
struct Search {
    process_id: u32,
    found: HWND,
}

/// The visible top-level window of `process_id` that no other window owns (not a dialog, not
/// the hidden windows a toolkit keeps for itself).
fn main_window_of(process_id: u32) -> Option<HWND> {
    let mut search = Search {
        process_id,
        found: ptr::null_mut(),
    };
    // SAFETY: `visit` matches WNDENUMPROC and reads the LPARAM as the `Search` passed here,
    // which outlives the call: EnumWindows returns once every window was visited (or `visit`
    // stopped it), and calls `visit` on this thread only.
    unsafe { EnumWindows(Some(visit), (&raw mut search) as LPARAM) };
    (!search.found.is_null()).then_some(search.found)
}

unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `Search` of `main_window_of`, alive for the whole enumeration, and
    // not used by anything else meanwhile.
    let search = unsafe { &mut *(data as *mut Search) };
    let mut owner_process = 0;
    // SAFETY: `window` comes from EnumWindows; a window that closes meanwhile only makes these
    // calls return 0 (no process, not visible).
    let (visible, owned) = unsafe {
        GetWindowThreadProcessId(window, &raw mut owner_process);
        (IsWindowVisible(window) != 0, !GetWindow(window, GW_OWNER).is_null())
    };
    if owner_process == search.process_id && visible && !owned && !is_event_target(window) {
        search.found = window;
        return 0; // found: stop
    }
    1 // go on
}

fn bring_forward(window: HWND) -> bool {
    // SAFETY: `window` is a top-level window found just before; if it closed meanwhile, the
    // calls fail without harm.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window) != 0
    }
}
