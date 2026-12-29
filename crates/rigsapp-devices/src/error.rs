use std::fmt;
use std::io;

use rigsapp_core::device_db::DbError;
use rigsapp_hid::TransportError;
use rigsapp_hid::corsair_nxp as nxp;
use rigsapp_hid::fnatic_streak as streak;
use rigsapp_hid::hyperx;
use rigsapp_hid::logitech_hidpp20 as hidpp;
use rigsapp_hid::logitech_hidpp20::onboard::FormatError;
use rigsapp_hid::rongyuan_mouse as rongyuan;
use rigsapp_hid::steelseries_apex as apex;

/// What can go wrong between Rigsapp and a device. Written by hand (no error crate): each
/// variant wraps the error of one layer, and `From` lets `?` convert them, as a C++
/// converting constructor would.
#[derive(Debug)]
pub enum Error {
    /// A HID++ device (Logitech mouse).
    Hidpp(hidpp::Error),
    /// A Corsair NXP keyboard.
    Nxp(nxp::Error),
    /// A SteelSeries Apex keyboard.
    Apex(apex::Error),
    /// A Fnatic STREAK keyboard.
    Streak(streak::Error),
    /// A HyperX headset, by its dongle.
    Hyperx(hyperx::Error),
    /// A mouse of the RongYuan platform (Attack Shark).
    Rongyuan(rongyuan::Error),
    Transport(TransportError),
    Audio(rigsapp_audio::Error),
    Io(io::Error),
    /// Said in words: a refusal, a file that cannot be read…
    Message(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hidpp(error) => write!(f, "{error}"),
            Self::Nxp(error) => write!(f, "{error}"),
            Self::Apex(error) => write!(f, "{error}"),
            Self::Streak(error) => write!(f, "{error}"),
            Self::Hyperx(error) => write!(f, "{error}"),
            Self::Rongyuan(error) => write!(f, "{error}"),
            Self::Transport(error) => write!(f, "{error}"),
            Self::Audio(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Message(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<hidpp::Error> for Error {
    fn from(error: hidpp::Error) -> Self {
        Self::Hidpp(error)
    }
}

impl From<nxp::Error> for Error {
    fn from(error: nxp::Error) -> Self {
        Self::Nxp(error)
    }
}

impl From<apex::Error> for Error {
    fn from(error: apex::Error) -> Self {
        Self::Apex(error)
    }
}

impl From<apex::MacroError> for Error {
    fn from(error: apex::MacroError) -> Self {
        error.to_string().into()
    }
}

impl From<streak::Error> for Error {
    fn from(error: streak::Error) -> Self {
        Self::Streak(error)
    }
}

impl From<hyperx::Error> for Error {
    fn from(error: hyperx::Error) -> Self {
        Self::Hyperx(error)
    }
}

impl From<rongyuan::Error> for Error {
    fn from(error: rongyuan::Error) -> Self {
        Self::Rongyuan(error)
    }
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

impl From<rigsapp_audio::Error> for Error {
    fn from(error: rigsapp_audio::Error) -> Self {
        Self::Audio(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self::Message(message.to_owned())
    }
}

impl From<DbError> for Error {
    fn from(error: DbError) -> Self {
        Self::Message(error.to_string())
    }
}

impl From<FormatError> for Error {
    fn from(error: FormatError) -> Self {
        Self::Message(error.to_string())
    }
}
