//! Errors of the Corsair NXP layer.

use std::fmt;

use crate::transport::TransportError;

/// Everything that can go wrong while talking to a Corsair NXP keyboard.
#[derive(Debug)]
pub enum Error {
    Transport(TransportError),
    /// No reply within the timeout to the packet starting with these bytes.
    Timeout(String),
    /// The packet is not in Rigsapp's allow-list (it may reset the keyboard, change its
    /// firmware or write to its memory); it was not sent.
    Blocked(String),
    /// The keyboard's reply does not have the expected shape.
    Malformed(String),
    /// Rigsapp refused the request before changing anything (unsupported firmware, invalid
    /// value…).
    Refused(String),
    /// Backup data with an unexpected shape.
    Format(String),
    /// What the keyboard stores reads back different from what was written.
    WriteMismatch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => write!(f, "{error}"),
            Self::Timeout(packet) => write!(f, "no reply from the keyboard (request {packet})"),
            Self::Blocked(packet) => write!(
                f,
                "refused to send packet {packet}: it is not in Rigsapp's list of allowed packets"
            ),
            Self::Malformed(what) => write!(f, "unexpected reply from the keyboard: {what}"),
            Self::Refused(reason) => write!(f, "{reason} (nothing was changed on the keyboard)"),
            Self::Format(what) => write!(f, "invalid backup: {what}"),
            Self::WriteMismatch => f.write_str(
                "the colours stored in the keyboard read back different from what was written: \
                 restore a backup (rigsapp-cli memory restore)",
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            _ => None,
        }
    }
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}
