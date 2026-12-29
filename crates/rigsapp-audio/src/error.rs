//! Errors of the audio layer.

use std::fmt;

/// Everything that can go wrong with audio devices and audio files.
#[derive(Debug)]
pub enum Error {
    /// A Windows audio call failed.
    Os {
        call: &'static str,
        code: i32,
        message: String,
    },
    /// The device was unplugged, disabled or given another format (in the Windows sound
    /// settings) while in use.
    DeviceLost,
    /// No audio device matches the request, or several do.
    NoDevice(String),
    /// The device stopped delivering audio.
    NoData(String),
    /// An audio file has an unexpected shape, or the request makes no sense.
    Format(String),
    /// A preset cannot be found, read or used.
    Preset(String),
    /// The settings file cannot be read.
    Settings(String),
    Io(std::io::Error),
    /// Audio devices are only supported on Windows.
    Unsupported,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Os { call, code, message } => {
                write!(f, "{call} failed: {message} (0x{code:08X})")
            }
            Self::DeviceLost => f.write_str("the audio device was unplugged, disabled or given another format"),
            Self::NoDevice(what)
            | Self::NoData(what)
            | Self::Format(what)
            | Self::Preset(what)
            | Self::Settings(what) => f.write_str(what),
            Self::Io(error) => write!(f, "{error}"),
            Self::Unsupported => f.write_str("audio devices are only supported on Windows"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
