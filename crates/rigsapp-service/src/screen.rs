/// `WM_WTSSESSION_CHANGE` events (`WTS_*` in Windows' headers).
const CONSOLE_CONNECT: u32 = 1;
const CONSOLE_DISCONNECT: u32 = 2;
const REMOTE_CONNECT: u32 = 3;
const REMOTE_DISCONNECT: u32 = 4;
const SESSION_LOCK: u32 = 7;
const SESSION_UNLOCK: u32 = 8;

/// `GUID_CONSOLE_DISPLAY_STATE` values: 0 off, 1 on, 2 dimmed (still seen).
const DISPLAY_OFF: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Screen {
    locked: bool,
    disconnected: bool,
    display_off: bool,
}

impl Screen {
    /// A `WM_WTSSESSION_CHANGE` event; `true` when it changed whether the screen is seen.
    pub fn session_changed(&mut self, event: u32) -> bool {
        let before = self.seen();
        match event {
            SESSION_LOCK => self.locked = true,
            SESSION_UNLOCK => self.locked = false,
            CONSOLE_CONNECT | REMOTE_CONNECT => self.disconnected = false,
            CONSOLE_DISCONNECT | REMOTE_DISCONNECT => self.disconnected = true,
            // Logon, logoff, remote control…: nothing about who sees the screen.
            _ => {}
        }
        self.seen() != before
    }

    /// The display's state (`GUID_CONSOLE_DISPLAY_STATE`); `true` when it changed whether the
    /// screen is seen.
    pub fn display_changed(&mut self, state: u32) -> bool {
        let before = self.seen();
        self.display_off = state == DISPLAY_OFF;
        self.seen() != before
    }

    /// Someone may be looking: the session is unlocked, connected, and the display is on.
    pub fn seen(&self) -> bool {
        !self.locked && !self.disconnected && !self.display_off
    }

    /// Why no one is looking, for the log; `None` while someone may be.
    pub fn why_unseen(&self) -> Option<&'static str> {
        if self.locked {
            Some("session locked")
        } else if self.disconnected {
            Some("session disconnected")
        } else if self.display_off {
            Some("display off")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_session_or_a_dark_display_is_not_seen() {
        let mut screen = Screen::default();
        assert!(screen.seen());
        assert!(screen.session_changed(SESSION_LOCK));
        assert_eq!(screen.why_unseen(), Some("session locked"));
        // Off while locked: still unseen, no change.
        assert!(!screen.display_changed(DISPLAY_OFF));
        assert!(!screen.session_changed(SESSION_UNLOCK), "the display is still off");
        assert_eq!(screen.why_unseen(), Some("display off"));
        assert!(screen.display_changed(2), "dimmed: seen again");
        assert!(screen.seen());
        assert!(!screen.display_changed(1));
        assert!(screen.seen());
    }

    #[test]
    fn a_disconnected_session_is_not_seen_until_connected_again() {
        let mut screen = Screen::default();
        assert!(screen.session_changed(CONSOLE_DISCONNECT));
        assert_eq!(screen.why_unseen(), Some("session disconnected"));
        // Taken over from a remote desktop: seen there.
        assert!(screen.session_changed(REMOTE_CONNECT));
        assert!(screen.seen());
        assert!(screen.session_changed(REMOTE_DISCONNECT));
        assert!(!screen.session_changed(5), "a logon says nothing");
        assert!(screen.session_changed(CONSOLE_CONNECT));
        assert!(screen.seen());
    }
}
