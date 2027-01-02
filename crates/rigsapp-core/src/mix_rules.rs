//! What Rigsapp does by itself in Windows' mixer, as the user chose it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MixRules {
    /// The others get quieter while somebody talks in a voice chat.
    pub talk_first: bool,
    /// No program is much louder than another.
    pub even: bool,
}

impl MixRules {
    pub fn any(self) -> bool {
        self.talk_first || self.even
    }
}
