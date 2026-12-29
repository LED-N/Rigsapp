//! Ctrl+C handler and raw key reading through the Win32 console API.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3). Reading a key blocks
//! the calling thread in the system until a key is pressed: nothing polls.

#![allow(unsafe_code)]

use std::io;
use std::sync::{Mutex, Once};

use windows_sys::Win32::Foundation::{FALSE, INVALID_HANDLE_VALUE, TRUE};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, GetConsoleMode, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
    STD_INPUT_HANDLE, SetConsoleCtrlHandler,
};
use windows_sys::core::BOOL;

type Action = Box<dyn Fn() + Send + Sync>;

/// What Ctrl+C does; `None`: what it always does (end the program).
static CTRL_C_ACTION: Mutex<Option<Action>> = Mutex::new(None);
static REGISTER: Once = Once::new();

pub(super) fn on_ctrl_c(action: Action) -> io::Result<()> {
    let mut result = Ok(());
    REGISTER.call_once(|| {
        // SAFETY: `handle_console_event` matches PHANDLER_ROUTINE and lives as long as the
        // program; adding a handler has no other effect.
        if unsafe { SetConsoleCtrlHandler(Some(handle_console_event), TRUE) } == FALSE {
            result = Err(io::Error::last_os_error());
        }
    });
    result?;
    *CTRL_C_ACTION.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(action);
    Ok(())
}

pub(super) fn clear_ctrl_c() {
    *CTRL_C_ACTION.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Called by the system on a thread of its own. Returning TRUE means "handled": the program
/// goes on; FALSE passes the event on to the default handler, which ends the program.
extern "system" fn handle_console_event(kind: u32) -> BOOL {
    if kind != CTRL_C_EVENT && kind != CTRL_BREAK_EVENT {
        return FALSE;
    }
    match CTRL_C_ACTION.lock() {
        Ok(guard) => match guard.as_ref() {
            Some(action) => {
                action();
                TRUE
            }
            None => FALSE,
        },
        Err(_) => FALSE,
    }
}

/// The next key pressed on the console: `Ok(None)` when the input is not a console.
pub(super) fn read_console_key() -> io::Result<Option<Option<char>>> {
    // SAFETY: plain call with a documented constant; the handle returned is not ours to close.
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if input.is_null() || input == INVALID_HANDLE_VALUE {
        return Ok(None);
    }
    let mut mode = 0;
    // SAFETY: `mode` is a valid out-pointer; failing only means "not a console".
    if unsafe { GetConsoleMode(input, &mut mode) } == FALSE {
        return Ok(None);
    }
    loop {
        // SAFETY: INPUT_RECORD is a plain C struct (integers and unions of them), for which
        // all-zero bytes are a valid value.
        let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
        let mut read = 0u32;
        // SAFETY: `input` is a console input handle (GetConsoleMode accepted it); room for one
        // record, and `read` is a valid out-pointer.
        if unsafe { ReadConsoleInputW(input, &mut record, 1, &mut read) } == FALSE {
            return Err(io::Error::last_os_error());
        }
        if read == 0 || u32::from(record.EventType) != KEY_EVENT {
            continue;
        }
        // SAFETY: EventType is KEY_EVENT, so the union holds a KEY_EVENT_RECORD, whose `uChar`
        // is read as UTF-16 (we called the W function).
        let (down, unit) = unsafe { (record.Event.KeyEvent.bKeyDown, record.Event.KeyEvent.uChar.UnicodeChar) };
        if down == FALSE || unit == 0 {
            continue;
        }
        if let Some(key) = char::from_u32(u32::from(unit)) {
            return Ok(Some(Some(key)));
        }
    }
}
