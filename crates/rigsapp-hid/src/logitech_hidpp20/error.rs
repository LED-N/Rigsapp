//! Errors of the HID++ layer.
//!
//! Written by hand rather than with `thiserror`: an error type in Rust is just a type that
//! implements `Debug`, `Display` and `std::error::Error`.

use std::fmt;

use super::adjustable_dpi::DpiList;
use super::feature_names::feature_name;
use super::onboard::{FormatError, Sector};
use crate::transport::TransportError;

/// Error code of a HID++ 2.0 error reply (feature index 0xFF).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidpp20ErrorCode {
    Unknown,
    InvalidArgument,
    OutOfRange,
    HardwareError,
    LogitechInternal,
    InvalidFeatureIndex,
    InvalidFunctionId,
    Busy,
    Unsupported,
    Other(u8),
}

impl From<u8> for Hidpp20ErrorCode {
    fn from(code: u8) -> Self {
        match code {
            0x01 => Self::Unknown,
            0x02 => Self::InvalidArgument,
            0x03 => Self::OutOfRange,
            0x04 => Self::HardwareError,
            0x05 => Self::LogitechInternal,
            0x06 => Self::InvalidFeatureIndex,
            0x07 => Self::InvalidFunctionId,
            0x08 => Self::Busy,
            0x09 => Self::Unsupported,
            other => Self::Other(other),
        }
    }
}

impl fmt::Display for Hidpp20ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("unknown error"),
            Self::InvalidArgument => f.write_str("invalid argument"),
            Self::OutOfRange => f.write_str("out of range"),
            Self::HardwareError => f.write_str("hardware error"),
            Self::LogitechInternal => f.write_str("Logitech internal error"),
            Self::InvalidFeatureIndex => f.write_str("invalid feature index"),
            Self::InvalidFunctionId => f.write_str("invalid function"),
            Self::Busy => f.write_str("busy"),
            Self::Unsupported => f.write_str("unsupported"),
            Self::Other(code) => write!(f, "error code 0x{code:02X}"),
        }
    }
}

/// Error code of a HID++ 1.0 error reply (sub-ID 0x8F).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidpp10ErrorCode {
    InvalidSubId,
    InvalidAddress,
    InvalidValue,
    ConnectFail,
    TooManyDevices,
    AlreadyExists,
    Busy,
    UnknownDevice,
    ResourceError,
    RequestUnavailable,
    InvalidParamValue,
    WrongPinCode,
    Other(u8),
}

impl From<u8> for Hidpp10ErrorCode {
    fn from(code: u8) -> Self {
        match code {
            0x01 => Self::InvalidSubId,
            0x02 => Self::InvalidAddress,
            0x03 => Self::InvalidValue,
            0x04 => Self::ConnectFail,
            0x05 => Self::TooManyDevices,
            0x06 => Self::AlreadyExists,
            0x07 => Self::Busy,
            0x08 => Self::UnknownDevice,
            0x09 => Self::ResourceError,
            0x0A => Self::RequestUnavailable,
            0x0B => Self::InvalidParamValue,
            0x0C => Self::WrongPinCode,
            other => Self::Other(other),
        }
    }
}

impl fmt::Display for Hidpp10ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSubId => f.write_str("invalid sub-ID"),
            Self::InvalidAddress => f.write_str("invalid address"),
            Self::InvalidValue => f.write_str("invalid value"),
            Self::ConnectFail => f.write_str("connection failed"),
            Self::TooManyDevices => f.write_str("too many devices"),
            Self::AlreadyExists => f.write_str("already exists"),
            Self::Busy => f.write_str("busy"),
            Self::UnknownDevice => f.write_str("unknown device"),
            Self::ResourceError => f.write_str("resource error"),
            Self::RequestUnavailable => f.write_str("request unavailable"),
            Self::InvalidParamValue => f.write_str("invalid parameter value"),
            Self::WrongPinCode => f.write_str("wrong PIN code"),
            Self::Other(code) => write!(f, "error code 0x{code:02X}"),
        }
    }
}

/// Everything that can go wrong while talking HID++ 2.0.
#[derive(Debug)]
pub enum Error {
    Transport(TransportError),
    /// No reply within the timeout.
    Timeout {
        feature_index: u8,
        function: u8,
    },
    /// The device rejected the request with a HID++ 2.0 error.
    Hidpp20 {
        feature_index: u8,
        function: u8,
        code: Hidpp20ErrorCode,
    },
    /// The device answered with a HID++ 1.0 error (typical of a HID++ 1.0 device).
    Hidpp10 {
        feature_index: u8,
        function: u8,
        code: Hidpp10ErrorCode,
    },
    /// The device does not have this feature.
    FeatureNotSupported(u16),
    /// The call is not in Rigsapp's allow-list (it may write to the device's memory).
    Blocked {
        feature_id: u16,
        function: u8,
    },
    /// The receiver register request is not in Rigsapp's allow-list.
    BlockedRegister {
        sub_id: u8,
        register: u8,
    },
    /// A receiver register reads back different from what was written.
    RegisterMismatch {
        register: u8,
        wrote: u32,
        read: u32,
    },
    /// No report the device accepts can carry that many parameter bytes.
    NoUsableReport {
        params_len: usize,
    },
    /// The device's reply does not have the expected shape.
    Malformed(&'static str),
    /// The requested DPI is not in the sensor's list; nothing was sent.
    UnsupportedDpi {
        sensor: u8,
        requested: u16,
        supported: DpiList,
    },
    /// Rigsapp refused the request before changing anything (invalid value, unsafe write…).
    Refused(String),
    /// What was written is not what the device then says: part of it may have stayed.
    NotKept(String),
    /// Onboard-memory data with an unexpected shape.
    Format(FormatError),
    /// A sector read back after a write differs from what was written.
    WriteMismatch(Sector),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => write!(f, "{error}"),
            Self::Timeout {
                feature_index,
                function,
            } => {
                write!(
                    f,
                    "no reply from the device (feature index 0x{feature_index:02X}, function {function})"
                )
            }
            Self::Hidpp20 {
                feature_index,
                function,
                code,
            } => write!(
                f,
                "the device rejected the request: {code} (feature index 0x{feature_index:02X}, function {function})"
            ),
            Self::Hidpp10 {
                feature_index,
                function,
                code,
            } => write!(
                f,
                "the device answered with a HID++ 1.0 error: {code} \
                 (feature index 0x{feature_index:02X}, function {function})"
            ),
            Self::FeatureNotSupported(id) => {
                write!(f, "the device does not support HID++ feature 0x{id:04X}")?;
                match feature_name(*id) {
                    Some(name) => write!(f, " ({name})"),
                    None => Ok(()),
                }
            }
            Self::Blocked { feature_id, function } => write!(
                f,
                "refused to send function {function} of feature 0x{feature_id:04X}: \
                 it is not in Rigsapp's list of allowed calls"
            ),
            Self::BlockedRegister { sub_id, register } => write!(
                f,
                "refused to send sub-ID 0x{sub_id:02X} for register 0x{register:02X} to the receiver: \
                 it is not in Rigsapp's list of allowed registers"
            ),
            Self::RegisterMismatch { register, wrote, read } => write!(
                f,
                "receiver register 0x{register:02X} reads 0x{read:06X} after 0x{wrote:06X} was written"
            ),
            Self::NoUsableReport { params_len } => {
                write!(
                    f,
                    "the device has no HID++ report able to carry {params_len} parameter bytes"
                )
            }
            Self::Malformed(what) => write!(f, "unexpected reply from the device: {what}"),
            Self::UnsupportedDpi {
                sensor,
                requested,
                supported,
            } => {
                write!(
                    f,
                    "{requested} DPI is not supported by sensor {sensor} (supported: {supported})"
                )
            }
            Self::Refused(reason) => write!(f, "{reason} (nothing was changed on the device)"),
            Self::NotKept(reason) => write!(f, "{reason} (part of it may have stayed on the device)"),
            Self::Format(error) => write!(f, "invalid onboard memory data: {error}"),
            Self::WriteMismatch(sector) => write!(
                f,
                "sector {sector} of the onboard memory reads back different from what was written: \
                 restore a backup"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::Format(error) => Some(error),
            _ => None,
        }
    }
}

impl From<FormatError> for Error {
    fn from(error: FormatError) -> Self {
        Self::Format(error)
    }
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}
