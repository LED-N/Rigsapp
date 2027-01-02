//! What Rigsapp does by itself, whatever the device, and that the user may not want.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Habits {
    /// A profile comes with its programs or at its hour.
    pub profiles_alone: bool,
    /// A notification when a battery is nearly empty.
    pub battery_warnings: bool,
    /// Another page of a deck comes when its touch strip is swiped.
    pub deck_swipe: bool,
    /// The connected lamps go off when the PC does, or sleeps.
    pub lamps_off: bool,
    /// The Windows key does nothing while a game is in front.
    pub windows_key_held: bool,
    /// The small screen of a keyboard goes dark with the PC's.
    pub screens_rest: bool,
}

impl Default for Habits {
    fn default() -> Self {
        Self {
            profiles_alone: true,
            battery_warnings: true,
            deck_swipe: true,
            lamps_off: false,
            windows_key_held: false,
            screens_rest: true,
        }
    }
}
