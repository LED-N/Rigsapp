//! FFI module: a low-level keyboard hook, set by the thread of the tray's window, whose message
//! loop Windows calls it from. It looks at one number and answers: nothing typed is kept.

#![allow(unsafe_code)]

use std::cell::Cell;
use std::ptr;

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_SYSKEYDOWN,
};

use super::Kept;
use crate::log;

thread_local! {
    static HOOK: Cell<HHOOK> = const { Cell::new(ptr::null_mut()) };
    static KEPT: Cell<Kept> = const { Cell::new(Kept::none()) };
}

/// Something has the whole screen, as Windows tells before it shows a notification.
pub fn full_screen() -> bool {
    let mut state = 0;
    // SAFETY: `state` is ours, for Windows to fill.
    let asked = unsafe { SHQueryUserNotificationState(&raw mut state) };
    asked == 0 && matches!(state, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// Keeps the key from Windows from now on, or no longer.
pub fn follow(keep: bool) {
    let hook = HOOK.get();
    if keep == !hook.is_null() {
        return;
    }
    if keep {
        KEPT.set(Kept::none());
        // SAFETY: `key` has the signature Windows asks for and lives in this program; the hook is
        // removed below, by this thread.
        let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(key), GetModuleHandleW(ptr::null()), 0) };
        if hook.is_null() {
            log::line("The Windows key could not be held during the game.");
        }
        HOOK.set(hook);
    } else {
        // SAFETY: a hook set by this thread, removed once.
        unsafe { UnhookWindowsHookEx(hook) };
        HOOK.set(ptr::null_mut());
    }
}

/// Called by the message loop at each key.
extern "system" fn key(code: i32, what: WPARAM, about: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: Windows gives a pointer to this structure with this code, for the time of the call.
        let pressed = unsafe { &*(about as *const KBDLLHOOKSTRUCT) };
        let mut kept = KEPT.get();
        let takes = kept.takes(pressed.vkCode, matches!(what as u32, WM_KEYDOWN | WM_SYSKEYDOWN));
        KEPT.set(kept);
        if takes {
            return 1;
        }
    }
    // SAFETY: the values Windows gave, handed on.
    unsafe { CallNextHookEx(ptr::null_mut(), code, what, about) }
}
