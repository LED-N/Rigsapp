//! Report-level transport abstraction.
//!
//! A trait is Rust's equivalent of a C++ pure virtual interface. Protocol code is generic
//! over `T: Transport` and gets compiled once per concrete type (like a template), so there
//! is no vtable cost: the real device uses `HidTransport`, unit tests a scripted fake.

use std::fmt;
use std::time::Duration;

/// Sends and receives raw HID reports. The first byte of every report is its report ID.
///
/// Exception: a collection without report IDs takes writes that start with
/// 0x00, and its input reports are read without that byte.
pub trait Transport {
    /// Whether this transport has an output path for reports with this ID.
    fn can_write(&self, report_id: u8) -> bool;

    /// How long the reports with this ID are, the ID included, when the device says it.
    fn output_len(&self, report_id: u8) -> Option<usize> {
        let _ = report_id;
        None
    }

    /// Sends one output report.
    fn write(&mut self, report: &[u8]) -> Result<(), TransportError>;

    /// Waits at most `timeout` for the next input report; `Ok(None)` means the timeout
    /// expired. A zero timeout only returns a report that is already waiting.
    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, TransportError>;

    /// Sends one feature report (SET_FEATURE), to the collection that takes output reports
    /// with its ID. Only some devices take their requests this way (a HyperX dongle that
    /// refuses output reports); a transport that cannot answers [`TransportError::NoFeatureReports`].
    ///
    /// A default implementation, like a C++ virtual function that already has a body: the
    /// transports that do not need it have nothing to write.
    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let _ = report;
        Err(TransportError::NoFeatureReports)
    }

    /// Sends one output report through the device's control channel (SET_REPORT) instead of the
    /// channel [`Transport::write`] uses: for a device that lets that one hang.
    fn write_by_control(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let _ = report;
        Err(TransportError::NoControlReports)
    }

    /// Reads the feature report with this ID back (GET_FEATURE), without its ID when it is 0:
    /// how some devices answer the feature report they were just sent.
    fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        let _ = report_id;
        Err(TransportError::NoFeatureReports)
    }

    /// Asks for the input report with this ID (GET_REPORT), its ID first: some devices only say
    /// how they are when asked this way.
    fn read_input(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        let _ = report_id;
        Err(TransportError::NoFeatureReports)
    }
}

/// Failure of the transport itself, as opposed to an error answered by the device.
#[derive(Debug)]
pub enum TransportError {
    /// Error reported by Windows (open or write).
    Io(std::io::Error),
    /// An empty report has no report ID and cannot be sent.
    EmptyReport,
    /// None of the opened HID collections accepts output reports with this ID.
    NoOutputFor(u8),
    /// The device stopped answering reads, usually because it was unplugged.
    Disconnected(String),
    /// This transport cannot send feature reports.
    NoFeatureReports,
    /// This transport cannot send output reports through the control channel.
    NoControlReports,
}

impl TransportError {
    /// The device was still not done with the report when its time was up.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Io(error) if error.kind() == std::io::ErrorKind::TimedOut)
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "HID error: {error}"),
            Self::EmptyReport => f.write_str("cannot send an empty report"),
            Self::NoOutputFor(id) => write!(f, "no opened HID collection accepts report 0x{id:02X}"),
            Self::Disconnected(reason) => write!(f, "device disconnected: {reason}"),
            Self::NoFeatureReports => f.write_str("this transport cannot send feature reports"),
            Self::NoControlReports => f.write_str("this transport cannot send control reports"),
        }
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

// A `From` impl lets the `?` operator convert errors automatically.
impl From<std::io::Error> for TransportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
