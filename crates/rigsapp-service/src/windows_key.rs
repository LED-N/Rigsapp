//! The Windows key does nothing during a game, if the user wants it: pressed by mistake, it leaves
//! the game. Windows asks us about each key only while a game is in front.

#[cfg(windows)]
mod win32;

#[cfg(windows)]
pub use win32::{follow, full_screen};

/// What fills the screen and is no game.
const NO_GAMES: [&str; 12] = [
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "vlc.exe",
    "mpc-hc64.exe",
    "powerpnt.exe",
    "explorer.exe",
    "applicationframehost.exe",
    "obs64.exe",
];

/// Whether `program`, in front, is a game as far as this key goes: the user made a profile for it, or
/// it has the whole screen.
pub fn is_a_game(program: &str, has_profile: bool, full_screen: bool) -> bool {
    has_profile || (full_screen && !NO_GAMES.iter().any(|one| program.eq_ignore_ascii_case(one)))
}

/// The two Windows keys: those whose press was kept from Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Kept([bool; 2]);

impl Kept {
    pub const fn none() -> Self {
        Self([false; 2])
    }

    /// Whether Windows is not told about this. A release is only kept when its press was: the key
    /// would stay down for Windows otherwise.
    pub fn takes(&mut self, key: u32, down: bool) -> bool {
        const LEFT: u32 = 0x5B;
        const RIGHT: u32 = 0x5C;
        if !(LEFT..=RIGHT).contains(&key) {
            return false;
        }
        let kept = &mut self.0[(key - LEFT) as usize];
        std::mem::replace(kept, down) || down
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_windows_keys_are_kept_and_never_a_release_alone() {
        let mut kept = Kept::none();
        assert!(!kept.takes(0x41, true), "A");
        assert!(!kept.takes(0x5B, false), "it went down before the game");
        assert!(kept.takes(0x5B, true) && kept.takes(0x5B, true) && kept.takes(0x5B, false));
        assert!(!kept.takes(0x5B, false));
        assert!(kept.takes(0x5C, true));
        assert_eq!(kept, Kept([false, true]));
    }

    #[test]
    fn a_video_in_full_screen_is_no_game() {
        assert!(is_a_game("cs2.exe", false, true) && is_a_game("notepad.exe", true, false));
        assert!(!is_a_game("Chrome.exe", false, true) && !is_a_game("cs2.exe", false, false));
    }
}
