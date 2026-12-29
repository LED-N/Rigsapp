//! Corsair keyboards of the "NXP" generation (K70 RGB, K70 LUX RGB, K95 RGB, Strafe RGB…),
//! named after the NXP microcontroller they run on.
//!
//! Every packet is 64 bytes, zero-padded, written as an output report to the vendor
//! collection FFC2:0004 of interface 1. That collection has no report IDs, so the transport wants a
//! leading 0x00 on writes. Replies come back on another collection (see `discovery.rs`).
//!
//! ```text
//! byte 0    command: 0x0E read a field, 0x07 write a field, 0x7F data stream, 0xFF bulk read
//! byte 1    field (0x0E, 0x07) or 1-based packet counter (0x7F, 0xFF)
//! byte 2..  parameters
//! ```
//!
//! A read (0x0E, 0xFF) is answered by an input report that starts by echoing the request's
//! first bytes (its report ID, 0x0E, doubles as that echo); writes and streams get no reply.
//! Unlike HID++, nothing says who sent a request: replies to another program talking to the
//! keyboard at the same time could be mistaken for ours, which is one more reason to refuse
//! to run beside iCUE.
//!
//! Protocol knowledge comes from public documentation, with ckb-next and OpenRGB used as
//! references; no code was copied from them.

mod backup;

mod discovery;
mod error;
mod identity;
mod lighting;
pub mod live;
mod stored;

use std::thread;
use std::time::{Duration, Instant};

use crate::transport::Transport;

pub use crate::key_colours::{Channel, KeyColours, LED_COUNT};
pub use backup::StoredBackup;
pub use discovery::{
    NXP_INTERFACE, NXP_REPLY_INTERFACE, NXP_REPLY_USAGE, NXP_USAGE, NXP_USAGE_PAGE, NxpEndpoint, find_endpoints,
};
pub use error::Error;
pub use identity::{Identity, PhysicalLayout, format_version};
pub use lighting::MAX_BRIGHTNESS;
pub use stored::{ID_LEN, NAME_LEN, SaveOutcome, StoredLighting, decode_name};

/// Size of every packet, report ID excluded.
pub const PACKET_LEN: usize = 64;

/// How long to wait for the reply to a read.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);

/// One packet, zero-padded.
type Packet = [u8; PACKET_LEN];

/// The vendor collection has no report IDs: the transport wants 0x00 in front of every write.
const REPORT_ID: u8 = 0x00;

/// Byte 0 of a packet.
mod command {
    /// Reads a field; the keyboard replies.
    pub const READ: u8 = 0x0E;
    /// Writes a field; no reply.
    pub const WRITE: u8 = 0x07;
    /// One chunk of data for the next write; no reply.
    pub const STREAM: u8 = 0x7F;
    /// One chunk of the data a read prepared; the keyboard replies.
    pub const BULK_READ: u8 = 0xFF;
}

/// Byte 1 of a read or write packet.
mod field {
    /// Firmware, USB IDs, poll rate, physical layout.
    pub const IDENTITY: u8 = 0x01;
    /// Who leads the keyboard: itself or a program (`live.rs` only).
    pub const LEADER: u8 = 0x04;
    /// Hardware or software lighting.
    pub const LIGHTING: u8 = 0x05;
    /// Colours stored in the keyboard's memory (the "hardware profile").
    pub const STORED_COLOURS: u8 = 0x14;
    /// Stored profile and mode IDs.
    pub const STORED_ID: u8 = 0x15;
    /// Stored profile and mode names.
    pub const STORED_NAME: u8 = 0x16;
    /// Shows one streamed colour channel (24-bit colours).
    pub const FRAME_COMMIT: u8 = 0x28;
    /// Shows the colours of a keyboard lit by zones (`live.rs` only).
    pub const ZONES: u8 = 0x25;
    /// What each key does (`live.rs` only, and only to give keys back).
    pub const KEY_ROLES: u8 = 0x40;
}

/// Pause between packets of a stored-memory transfer, and before and after it, as the
/// reference implementations do ("the device can be overwhelmed").
const STORED_PACKET_GAP: Duration = Duration::from_millis(10);
const STORED_SETTLE: Duration = Duration::from_millis(100);

/// Pause after a lighting-mode packet, and between the packets of a colour frame.
const MODE_SETTLE: Duration = Duration::from_millis(30);
const FRAME_PACKET_GAP: Duration = Duration::from_millis(1);

/// Stale input reports drained before a request, at most (bounds the loop if the keyboard
/// keeps sending).
const MAX_DRAINED: usize = 64;

/// What a packet changes on the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Only reads the keyboard's state.
    Read,
    /// Changes the live state in RAM, which a replug undoes.
    Volatile,
    /// Fills the keyboard's upload buffer, which only the next commit packet uses. Only the
    /// colour functions send it, each chunk set immediately followed by its commit.
    Stream,
    /// Writes to the keyboard's persistent memory (flash). Only the guarded colour-saving
    /// function may send it, after its safety checks.
    Flash,
}

/// What a packet changes on the keyboard, or `None` when Rigsapp must never send it.
///
/// This is Rigsapp's allow-list (principle 5): any packet not matched here is refused before
/// it reaches the keyboard. Each arm matches one exact packet shape, padding included. Never
/// add resets (07 02), firmware updates (07 0C, 07 0D), the poll-rate write (07 0A) or the key
/// input modes (07 04, 07 40, which can take keys away from Windows): a test checks it.
fn classify(packet: &Packet) -> Option<Access> {
    use command::{BULK_READ, READ, STREAM, WRITE};
    // Slice patterns: `[a, b, rest @ ..]` matches the first bytes and binds the remainder,
    // like a `switch` on the packet's prefix, with guards (`if`) for what patterns can't say.
    let access = match packet.as_slice() {
        [READ, field::IDENTITY, rest @ ..] if zeros(rest) => Access::Read,
        // Prepares the stored colours of channel 1-3 (24-bit format, mode 1) for bulk reads.
        [READ, field::STORED_COLOURS, 0x03, 0x01, 0x01, 0x01, 1..=3, rest @ ..] if zeros(rest) => Access::Read,
        // Stored profile (0) or mode (1) ID or name.
        [
            READ,
            field::STORED_ID | field::STORED_NAME,
            0x01,
            0x00 | 0x01,
            rest @ ..,
        ] if zeros(rest) => Access::Read,
        [BULK_READ, 1..=3, length, 0x00, rest @ ..] if *length <= 60 && zeros(rest) => Access::Read,
        // Software lighting at brightness 0-3: the keyboard shows the colours Rigsapp sends.
        // (07 05 01, said to give the lighting back to the keyboard, does nothing on the K70 LUX
        // RGB: left out.)
        [WRITE, field::LIGHTING, 0x02, 0x00, 0..=3, rest @ ..] if zeros(rest) => Access::Volatile,
        // Shows the streamed channel 1-3 (3 chunks), 01 = more channels follow, 02 = last one.
        [WRITE, field::FRAME_COMMIT, 1..=3, 0x03, 0x01 | 0x02, rest @ ..] if zeros(rest) => Access::Volatile,
        [STREAM, 1..=3, length, 0x00, rest @ ..] if *length <= 60 && zeros(&rest[usize::from(*length)..]) => {
            Access::Stream
        }
        // Saves the streamed channel 1-3 as the stored colours of mode 1.
        [WRITE, field::STORED_COLOURS, 0x03, 0x01, 0x01, 0x01, 1..=3, rest @ ..] if zeros(rest) => Access::Flash,
        _ => return None,
    };
    Some(access)
}

fn zeros(bytes: &[u8]) -> bool {
    bytes.iter().all(|&byte| byte == 0)
}

/// A packet zero-padded to its full size.
fn pad(bytes: &[u8]) -> Packet {
    let mut packet = [0u8; PACKET_LEN];
    packet[..bytes.len()].copy_from_slice(bytes);
    packet
}

/// "07 02 AA": the packet in hexadecimal, without its zero padding (at least 2 bytes).
fn describe(packet: &[u8]) -> String {
    let end = packet.iter().rposition(|&byte| byte != 0).map_or(0, |last| last + 1);
    let shown = &packet[..end.clamp(2.min(packet.len()), packet.len().min(16))];
    let hex: Vec<String> = shown.iter().map(|byte| format!("{byte:02X}")).collect();
    let more = if end > 16 { " …" } else { "" };
    format!("{}{more}", hex.join(" "))
}

/// A Corsair NXP keyboard, reached through any [`Transport`].
pub struct CorsairNxpDevice<T: Transport> {
    transport: T,
    timeout: Duration,
    /// Read once, on first use.
    identity: Option<Identity>,
    /// Pauses between packets; off in unit tests only.
    paced: bool,
}

impl<T: Transport> CorsairNxpDevice<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            timeout: DEFAULT_TIMEOUT,
            identity: None,
            paced: true,
        }
    }

    /// A device that never pauses between packets: for a test double, which needs no rest.
    #[cfg(any(test, feature = "fake"))]
    pub fn without_pauses(transport: T) -> Self {
        Self {
            paced: false,
            ..Self::new(transport)
        }
    }

    /// The transport: tests look at a test double through it after the packets.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    fn pause(&self, duration: Duration) {
        if self.paced {
            thread::sleep(duration);
        }
    }

    /// Sends `packet` if the allow-list classifies it as `expected`; refuses it otherwise.
    fn send(&mut self, packet: &Packet, expected: Access) -> Result<(), Error> {
        if classify(packet) != Some(expected) {
            return Err(Error::Blocked(describe(packet)));
        }
        let mut report = [0u8; PACKET_LEN + 1];
        report[0] = REPORT_ID;
        report[1..].copy_from_slice(packet);
        self.transport.write(&report)?;
        Ok(())
    }

    /// Sends a read and returns the first input report that `is_reply` accepts. Reports
    /// waiting from before are dropped first; other reports (another program's traffic) are
    /// skipped.
    fn query(&mut self, request: &[u8], is_reply: impl Fn(&Packet) -> bool) -> Result<Packet, Error> {
        let packet = pad(request);
        if classify(&packet) != Some(Access::Read) {
            return Err(Error::Blocked(describe(&packet)));
        }
        for _ in 0..MAX_DRAINED {
            if self.transport.read(Duration::ZERO)?.is_none() {
                break;
            }
        }
        self.send(&packet, Access::Read)?;
        let deadline = Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let Some(report) = self.transport.read(remaining)? else {
                return Err(Error::Timeout(describe(&packet)));
            };
            if report.len() < 4 {
                continue;
            }
            let reply = pad(&report[..report.len().min(PACKET_LEN)]);
            if is_reply(&reply) {
                return Ok(reply);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Packets as the fake transport sees them.

    use super::*;
    use crate::fake::FakeTransport;

    /// A fake keyboard: only output reports without report ID.
    pub(crate) fn keyboard() -> FakeTransport {
        FakeTransport::with_output_reports(&[REPORT_ID])
    }

    /// A request as written: report ID 0, then the zero-padded packet.
    pub(crate) fn request(bytes: &[u8]) -> Vec<u8> {
        let mut report = vec![REPORT_ID];
        report.extend_from_slice(&pad(bytes));
        report
    }

    /// A reply as read: the zero-padded packet, without report ID.
    pub(crate) fn reply(bytes: &[u8]) -> Vec<u8> {
        pad(bytes).to_vec()
    }

    /// A device without pauses, so that tests run instantly.
    pub(crate) fn device(transport: FakeTransport) -> CorsairNxpDevice<FakeTransport> {
        let mut device = CorsairNxpDevice::new(transport);
        device.paced = false;
        device
    }

    /// Identity reply of a K70 LUX RGB, ISO layout, firmware 2.05, 1 ms polling.
    pub(crate) const K70_IDENTITY: &[u8] = &[
        0x0E, 0x01, 0x00, 0x00, 0x01, 0x01, 0x00, 0x01, 0x05, 0x02, 0x11, 0x00, 0x1C, 0x1B, 0x33, 0x1B, 0x01, 0x01,
        0x01, 0x01, 0xC0, 0xFF, 0x40, 0x01,
    ];

    pub(crate) fn expect_identity(transport: &mut FakeTransport) {
        transport.expect(request(&[0x0E, 0x01]), vec![reply(K70_IDENTITY)]);
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    /// Packets that reset the keyboard, update its firmware, change its poll rate or take
    /// keys away from Windows, plus unknown fields: none may ever be sent.
    const FORBIDDEN: &[&[u8]] = &[
        &[0x07, 0x02, 0x00],
        &[0x07, 0x02, 0x01],
        &[0x07, 0x02, 0x03],
        &[0x07, 0x02, 0xAA],
        &[0x07, 0x02, 0xF0],
        &[0x07, 0x0C, 0xF0, 0x01],
        &[0x07, 0x0D, 0xF0],
        &[0x07, 0x04, 0x02],
        &[0x07, 0x04, 0x01],
        &[0x07, 0x40, 0x1E],
        &[0x07, 0x0A, 0x00, 0x00, 0x01],
        &[0x07, 0x13, 0x01],
        &[0x07, 0x17, 0x01],
        &[0x07, 0xAA],
        &[0x07, 0xAD],
        &[0x07, 0x15, 0x01, 0x00, 0x12],
        &[0x07, 0x16, 0x01, 0x00, 0x41],
        &[0x07, 0x05, 0x02, 0x00, 0x03, 0x01],
        &[0x07, 0x05, 0x02, 0x00, 0x04],
        &[0x07, 0x05, 0x01],
        &[0x07, 0x05, 0x03],
        &[0x07, 0x28, 0x04, 0x03, 0x01],
        &[0x07, 0x28, 0x01, 0x02, 0x01],
        &[0x07, 0x14, 0x02, 0x00, 0x01, 0x01],
        &[0x07, 0x27, 0x00, 0x00, 0xD8],
        &[0x0E, 0x0E],
        &[0x0E, 0x01, 0x00, 0x00, 0x01],
        &[0x0E, 0x14, 0x03, 0x01, 0x01, 0x01, 0x04],
        &[0x0E, 0x15, 0x01, 0x02],
        &[0xFF, 0x04, 0x3C, 0x00],
        &[0xFF, 0x01, 0x3D, 0x00],
        &[0x7F, 0x04, 0x3C, 0x00],
        &[0x00],
    ];

    #[test]
    fn dangerous_packets_are_never_allowed() {
        for bytes in FORBIDDEN {
            assert_eq!(classify(&pad(bytes)), None, "{}", describe(bytes));
        }
        // A stream chunk must not carry data beyond its announced length.
        let mut stream = pad(&[0x7F, 0x03, 0x18, 0x00]);
        assert_eq!(classify(&stream), Some(Access::Stream));
        stream[4 + 0x18] = 1;
        assert_eq!(classify(&stream), None);
    }

    #[test]
    fn refuses_packets_outside_the_allow_list_without_touching_the_device() {
        let mut device = device(keyboard());
        for bytes in FORBIDDEN {
            assert!(matches!(device.query(bytes, |_| true), Err(Error::Blocked(_))));
            for access in [Access::Read, Access::Volatile, Access::Stream, Access::Flash] {
                assert!(matches!(device.send(&pad(bytes), access), Err(Error::Blocked(_))));
            }
        }
        // An allowed packet is still refused when sent for another purpose.
        let save = pad(&[0x07, 0x14, 0x03, 0x01, 0x01, 0x01, 0x01]);
        assert!(matches!(device.send(&save, Access::Volatile), Err(Error::Blocked(_))));
        let lighting = [0x07, 0x05, 0x02, 0x00, 0x03];
        assert!(matches!(device.query(&lighting, |_| true), Err(Error::Blocked(_))));
        assert!(device.transport.written.is_empty());
    }

    #[test]
    fn describes_packets_without_their_padding() {
        assert_eq!(describe(&pad(&[0x07, 0x02, 0xAA])), "07 02 AA");
        assert_eq!(describe(&pad(&[0x0E])), "0E 00");
        assert_eq!(describe(&[0x11; 64]).matches("11").count(), 16);
    }

    #[test]
    fn skips_stale_and_foreign_reports() {
        let mut transport = keyboard();
        transport.queue(reply(&[0x0E, 0x01, 0x00, 0x00, 0x99]));
        transport.expect(
            request(&[0x0E, 0x01]),
            vec![reply(&[0x0E, 0x16, 0x01, 0x00]), reply(&[0x0E, 0x01, 0x00, 0x00, 0x42])],
        );
        let mut device = device(transport);
        let answer = device.query(&[0x0E, 0x01], |reply| reply[..2] == [0x0E, 0x01]).unwrap();
        assert_eq!(answer[4], 0x42);
        device.transport.assert_script_done();
    }

    #[test]
    fn reports_a_missing_reply() {
        let mut transport = keyboard();
        transport.expect(request(&[0x0E, 0x01]), vec![]);
        let mut device = device(transport);
        let error = device.query(&[0x0E, 0x01], |_| true).unwrap_err();
        assert!(matches!(&error, Error::Timeout(packet) if packet == "0E 01"), "{error}");
    }
}
