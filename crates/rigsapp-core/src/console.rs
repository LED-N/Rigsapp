//! Console helpers for interactive commands: Ctrl+C as a request to stop cleanly, and single
//! key presses (no Enter needed).

use std::io;

#[cfg(windows)]
mod win32;

/// From now on, Ctrl+C (and Ctrl+Break) runs `action` instead of ending the program, until
/// `clear_ctrl_c`. `action` runs on a thread of its own, created by the system: it should only
/// signal the program (set an event, send a message), and return.
pub fn on_ctrl_c(action: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    #[cfg(windows)]
    {
        win32::on_ctrl_c(Box::new(action))
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Ok(())
    }
}

/// Ctrl+C ends the program again.
pub fn clear_ctrl_c() {
    #[cfg(windows)]
    win32::clear_ctrl_c();
}

/// Waits for a key press and returns its character, without echo; `None` at the end of the
/// input. When the input is not a console (redirected), reads a line and returns its first
/// character instead.
pub fn read_key() -> io::Result<Option<char>> {
    #[cfg(windows)]
    if let Some(key) = win32::read_console_key()? {
        return Ok(key);
    }
    read_line_key()
}

fn read_line_key() -> io::Result<Option<char>> {
    loop {
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if let Some(key) = line.trim().chars().next() {
            return Ok(Some(key));
        }
    }
}
