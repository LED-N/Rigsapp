//! Encoding, decoding and classification of HID++ reports.

use super::error::{Hidpp10ErrorCode, Hidpp20ErrorCode};

pub const REPORT_ID_SHORT: u8 = 0x10;
pub const REPORT_ID_LONG: u8 = 0x11;
/// Only the colours of the older keyboards' keys travel in this one (`older_key_lights`).
pub const REPORT_ID_VERY_LONG: u8 = 0x12;

/// Report ID, device index, feature index, function | software ID.
const HEADER_LEN: usize = 4;
const SHORT_PARAMS_LEN: usize = 3;
pub(crate) const LONG_PARAMS_LEN: usize = 16;

/// Software ID stamped in the low nibble of byte 3 of every request, unless the program picks
/// another one ([`super::set_default_software_id`]).
///
/// Replies carry it back. That tells our replies apart from device notifications (software
/// ID 0) and from the traffic of other programs talking to the same device, such as G HUB:
/// Windows delivers every input report to every open handle.
pub const SOFTWARE_ID: u8 = 0x0A;

/// Byte 2 of a HID++ 2.0 error reply.
const HIDPP20_ERROR: u8 = 0xFF;
/// Byte 2 of a HID++ 1.0 error reply.
const HIDPP10_ERROR: u8 = 0x8F;

/// Byte 2 of the notifications a receiver sends on its own, in HID++ 1.0 (a paired device
/// connected or disconnected…): their sub-ID. HID++ 2.0 feature indices stay below 0x40 (no
/// device has 64 features), and 0x80 and above are register requests, replies and errors.
const HIDPP10_NOTIFICATIONS: std::ops::RangeInclusive<u8> = 0x40..=0x7F;

/// Short (0x10) or long (0x11) HID++ report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    Short,
    Long,
}

impl ReportKind {
    pub const fn report_id(self) -> u8 {
        match self {
            Self::Short => REPORT_ID_SHORT,
            Self::Long => REPORT_ID_LONG,
        }
    }

    pub const fn params_len(self) -> usize {
        match self {
            Self::Short => SHORT_PARAMS_LEN,
            Self::Long => LONG_PARAMS_LEN,
        }
    }

    /// Total size of the report, report ID included.
    pub const fn report_len(self) -> usize {
        HEADER_LEN + self.params_len()
    }
}

/// One decoded HID++ report: a request, a reply or a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    kind: ReportKind,
    device_index: u8,
    feature_index: u8,
    function_and_sw_id: u8,
    /// Parameters, zero-padded to the long size for short reports.
    params: [u8; LONG_PARAMS_LEN],
}

/// How an incoming message relates to a pending request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    Response,
    Hidpp20Error(Hidpp20ErrorCode),
    Hidpp10Error(Hidpp10ErrorCode),
    /// A notification, or traffic for another request, program or device.
    Unrelated,
}

impl Message {
    /// Builds a request from Rigsapp. The caller guarantees that `function` and `software_id`
    /// fit in a nibble and that `params` fits in `kind`.
    pub(crate) fn request(
        kind: ReportKind,
        device_index: u8,
        feature_index: u8,
        function: u8,
        software_id: u8,
        params: &[u8],
    ) -> Self {
        debug_assert!(function <= 0x0F, "function {function} does not fit in a nibble");
        debug_assert!(
            software_id <= 0x0F,
            "software ID {software_id} does not fit in a nibble"
        );
        debug_assert!(params.len() <= kind.params_len(), "too many parameters for {kind:?}");
        let mut buffer = [0; LONG_PARAMS_LEN];
        let len = params.len().min(kind.params_len());
        buffer[..len].copy_from_slice(&params[..len]);
        Self {
            kind,
            device_index,
            feature_index,
            function_and_sw_id: (function << 4) | (software_id & 0x0F),
            params: buffer,
        }
    }

    /// A HID++ 1.0 register request to a receiver: the sub-ID (read or write, short or long
    /// register) in byte 2, the register's address in byte 3, always as a short report. HID++
    /// 1.0 has no software ID: the reply echoes the sub-ID and the address.
    pub(crate) fn register_request(device_index: u8, sub_id: u8, register: u8, params: [u8; 3]) -> Self {
        let mut buffer = [0; LONG_PARAMS_LEN];
        buffer[..3].copy_from_slice(&params);
        Self {
            kind: ReportKind::Short,
            device_index,
            feature_index: sub_id,
            function_and_sw_id: register,
            params: buffer,
        }
    }

    /// A message nobody asked for: a HID++ 2.0 event from a device (software ID 0), or a
    /// receiver's own HID++ 1.0 notification (a paired device connected…). Replies, errors and
    /// other programs' traffic are not.
    pub fn is_notification(&self) -> bool {
        if HIDPP10_NOTIFICATIONS.contains(&self.feature_index) {
            return true;
        }
        self.feature_index < *HIDPP10_NOTIFICATIONS.start() && self.software_id() == 0
    }

    /// Decodes a raw input report; `None` if it is not a HID++ short or long report.
    pub fn decode(report: &[u8]) -> Option<Self> {
        let kind = match *report.first()? {
            REPORT_ID_SHORT => ReportKind::Short,
            REPORT_ID_LONG => ReportKind::Long,
            _ => return None,
        };
        if report.len() < kind.report_len() {
            return None;
        }
        let mut params = [0; LONG_PARAMS_LEN];
        let len = kind.params_len();
        params[..len].copy_from_slice(&report[HEADER_LEN..HEADER_LEN + len]);
        Some(Self {
            kind,
            // Over Bluetooth, a device may call itself 0 instead of 0xFF; no receiver's slot is 0.
            device_index: if report[1] == 0 { 0xFF } else { report[1] },
            feature_index: report[2],
            function_and_sw_id: report[3],
            params,
        })
    }

    /// Raw report, ready to be written.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.kind.report_len());
        bytes.extend_from_slice(&[
            self.kind.report_id(),
            self.device_index,
            self.feature_index,
            self.function_and_sw_id,
        ]);
        bytes.extend_from_slice(self.payload());
        bytes
    }

    pub fn kind(&self) -> ReportKind {
        self.kind
    }

    pub fn device_index(&self) -> u8 {
        self.device_index
    }

    pub fn feature_index(&self) -> u8 {
        self.feature_index
    }

    pub fn function(&self) -> u8 {
        self.function_and_sw_id >> 4
    }

    pub fn software_id(&self) -> u8 {
        self.function_and_sw_id & 0x0F
    }

    /// Parameters actually carried by the report: 3 bytes (short) or 16 bytes (long).
    pub fn payload(&self) -> &[u8] {
        &self.params[..self.kind.params_len()]
    }

    /// All 16 parameter bytes; those beyond a short report's payload are zero.
    pub fn params(&self) -> &[u8; LONG_PARAMS_LEN] {
        &self.params
    }

    /// Big-endian 16-bit parameter at `offset` (HID++ is big-endian).
    pub(crate) fn u16_at(&self, offset: usize) -> u16 {
        u16::from_be_bytes([self.params[offset], self.params[offset + 1]])
    }

    /// Classifies `incoming` with respect to this request.
    pub(crate) fn classify(&self, incoming: &Message) -> Reply {
        if incoming.device_index != self.device_index {
            return Reply::Unrelated;
        }
        // Error replies echo the request's feature index and function byte, then the code:
        // [report ID, device, 0xFF or 0x8F, feature index, function | sw ID, code, ...]
        let echoes_request =
            incoming.function_and_sw_id == self.feature_index && incoming.params[0] == self.function_and_sw_id;
        match incoming.feature_index {
            index if index == self.feature_index && incoming.function_and_sw_id == self.function_and_sw_id => {
                Reply::Response
            }
            HIDPP20_ERROR if echoes_request => Reply::Hidpp20Error(incoming.params[1].into()),
            HIDPP10_ERROR if echoes_request => Reply::Hidpp10Error(incoming.params[1].into()),
            _ => Reply::Unrelated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{fsw, long, short};

    #[test]
    fn encodes_long_requests() {
        let request = Message::request(ReportKind::Long, 0xFF, 0x0B, 3, SOFTWARE_ID, &[0x00, 0x03, 0x20]);
        let mut expected = vec![0x11, 0xFF, 0x0B, 0x3A, 0x00, 0x03, 0x20];
        expected.resize(20, 0);
        assert_eq!(request.to_bytes(), expected);
    }

    #[test]
    fn encodes_short_requests() {
        let request = Message::request(ReportKind::Short, 0xFF, 0x00, 1, SOFTWARE_ID, &[0x00, 0x00, 0x5A]);
        assert_eq!(request.to_bytes(), [0x10, 0xFF, 0x00, 0x1A, 0x00, 0x00, 0x5A]);
        let request = Message::request(ReportKind::Short, 0xFF, 0x00, 1, 0x0B, &[0x00, 0x00, 0x5A]);
        assert_eq!(request.to_bytes()[3], 0x1B, "another software ID");
    }

    #[test]
    fn encodes_register_requests() {
        let request = Message::register_request(0xFF, 0x81, 0x00, [0, 0, 0]);
        assert_eq!(request.to_bytes(), [0x10, 0xFF, 0x81, 0x00, 0x00, 0x00, 0x00]);
        let request = Message::register_request(0xFF, 0x80, 0x00, [0x00, 0x09, 0x00]);
        assert_eq!(request.to_bytes(), [0x10, 0xFF, 0x80, 0x00, 0x00, 0x09, 0x00]);
        // The reply echoes the sub-ID and the address; a HID++ 1.0 error echoes them after 0x8F.
        let classify = |raw: Vec<u8>| request.classify(&Message::decode(&raw).unwrap());
        assert_eq!(classify(short(0x80, 0x00, &[])), Reply::Response);
        assert_eq!(
            classify(short(0x8F, 0x80, &[0x00, 0x03])),
            Reply::Hidpp10Error(Hidpp10ErrorCode::InvalidValue)
        );
        assert_eq!(
            classify(short(0x81, 0x00, &[])),
            Reply::Unrelated,
            "a read is not a write"
        );
    }

    #[test]
    fn tells_notifications_from_replies() {
        let notification = |raw: Vec<u8>| Message::decode(&raw).unwrap().is_notification();
        assert!(notification(long(0x06, 0x00, &[87, 0x04])), "a battery event");
        assert!(
            notification(short(0x41, 0x04, &[0x61, 0x8D, 0x40])),
            "a device connected"
        );
        assert!(!notification(long(0x06, fsw(1), &[87])), "our reply");
        assert!(!notification(long(0x06, 0x13, &[87])), "another program's reply");
        // Bytes that look like software ID 0, but are errors and register replies.
        assert!(!notification(long(0xFF, 0x10, &[0x1A, 0x02])), "a HID++ 2.0 error");
        assert!(!notification(short(0x8F, 0x00, &[0x1A, 0x08])), "a HID++ 1.0 error");
        assert!(!notification(short(0x81, 0x00, &[0, 0x09, 0])), "a register reply");
    }

    #[test]
    fn decodes_both_report_kinds() {
        let message = Message::decode(&long(0x0B, 0x2A, &[0x00, 0x06, 0x40])).unwrap();
        assert_eq!(message.kind(), ReportKind::Long);
        assert_eq!((message.device_index(), message.feature_index()), (0xFF, 0x0B));
        assert_eq!((message.function(), message.software_id()), (2, 0x0A));
        assert_eq!(message.u16_at(1), 1600);
        assert_eq!(message.payload().len(), 16);

        let message = Message::decode(&short(0x00, 0x1A, &[4, 2, 0x5A])).unwrap();
        assert_eq!(message.kind(), ReportKind::Short);
        assert_eq!(message.payload(), [4, 2, 0x5A]);
        assert_eq!(message.params()[3..], [0; 13]);
    }

    #[test]
    fn rejects_reports_that_are_not_hidpp() {
        assert_eq!(Message::decode(&[]), None);
        assert_eq!(Message::decode(&[0x01, 0xFF, 0x00, 0x1A]), None);
        assert_eq!(
            Message::decode(&[0x11, 0xFF, 0x00, 0x1A, 0x00]),
            None,
            "truncated long report"
        );
    }

    #[test]
    fn round_trips_through_bytes() {
        let request = Message::request(ReportKind::Long, 0xFF, 0x05, 1, SOFTWARE_ID, &[0x10]);
        assert_eq!(Message::decode(&request.to_bytes()), Some(request));
    }

    #[test]
    fn classifies_replies() {
        let request = Message::request(ReportKind::Long, 0xFF, 0x0B, 2, SOFTWARE_ID, &[0x00]);
        let classify = |raw: Vec<u8>| request.classify(&Message::decode(&raw).unwrap());

        assert_eq!(classify(long(0x0B, fsw(2), &[0x00, 0x03, 0x20])), Reply::Response);
        assert_eq!(
            classify(long(0xFF, 0x0B, &[fsw(2), 0x03])),
            Reply::Hidpp20Error(Hidpp20ErrorCode::OutOfRange)
        );
        assert_eq!(
            classify(short(0x8F, 0x0B, &[fsw(2), 0x01])),
            Reply::Hidpp10Error(Hidpp10ErrorCode::InvalidSubId)
        );
        // Notification (software ID 0), another program's reply, an error for another request.
        assert_eq!(classify(long(0x0B, 0x00, &[])), Reply::Unrelated);
        assert_eq!(classify(long(0x0B, 0x23, &[])), Reply::Unrelated);
        assert_eq!(classify(long(0xFF, 0x0C, &[fsw(2), 0x02])), Reply::Unrelated);
    }
}
