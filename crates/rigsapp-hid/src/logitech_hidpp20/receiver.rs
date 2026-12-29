use super::error::Error;
use super::report::{Message, REPORT_ID_SHORT};
use super::{Access, DEVICE_INDEX_CORDED, Hidpp20Device};
use crate::transport::Transport;

/// Register 0x00 bit: a notification when a paired device connects or disconnects.
pub const NOTIFY_WIRELESS: u32 = 0x00_0100;
/// Register 0x00 bit: HID++ software runs on the host.
pub const NOTIFY_SOFTWARE_PRESENT: u32 = 0x00_0800;
/// The only bits of register 0x00 Rigsapp may change.
pub const NOTIFICATION_BITS: u32 = NOTIFY_WIRELESS | NOTIFY_SOFTWARE_PRESENT;

const REGISTER_NOTIFICATIONS: u8 = 0x00;
/// Sub-IDs of the short (3-byte) register requests.
const SET_SHORT_REGISTER: u8 = 0x80;
const GET_SHORT_REGISTER: u8 = 0x81;

/// Every (sub-ID, register) Rigsapp may send to a receiver. Anything else is refused before it
/// reaches the receiver: pairing, unpairing, the receiver's firmware…
const ALLOWED_REGISTERS: &[(u8, u8, Access)] = &[
    (GET_SHORT_REGISTER, REGISTER_NOTIFICATIONS, Access::Read),
    // Only `NOTIFICATION_BITS` may change (`write_notification_flags`).
    (SET_SHORT_REGISTER, REGISTER_NOTIFICATIONS, Access::Volatile),
];

/// Sub-IDs of the receiver's notifications.
const DEVICE_UNPAIRED: u8 = 0x40;
const DEVICE_CONNECTION: u8 = 0x41;
/// In a connection notification's first parameter: the link is *not* established.
const LINK_NOT_ESTABLISHED: u8 = 0x40;

/// Register 0x00 before and after a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagsChange {
    pub before: u32,
    pub after: u32,
}

impl FlagsChange {
    pub fn changed(&self) -> bool {
        self.before != self.after
    }
}

/// What a receiver says on its own about a paired device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiverNotice {
    /// The device in `slot` got (`linked`) or lost its radio link. `wireless_pid`: the
    /// device's own product ID on the radio link.
    Link { slot: u8, linked: bool, wireless_pid: u16 },
    /// The device in `slot` was unpaired.
    Unpaired { slot: u8 },
}

/// The receiver notification in `message`, if it is one Rigsapp reads.
///
/// Connection (sub-ID 0x41): byte 3 is the radio protocol, byte 4 flags (bit 6 set: the link
/// is not established), bytes 5 and 6 the wireless product ID, low byte first.
pub fn receiver_notice(message: &Message) -> Option<ReceiverNotice> {
    let slot = message.device_index();
    if !super::RECEIVER_SLOTS.contains(&slot) {
        return None;
    }
    let params = message.params();
    match message.feature_index() {
        DEVICE_CONNECTION => Some(ReceiverNotice::Link {
            slot,
            linked: params[0] & LINK_NOT_ESTABLISHED == 0,
            wireless_pid: u16::from_le_bytes([params[1], params[2]]),
        }),
        DEVICE_UNPAIRED => Some(ReceiverNotice::Unpaired { slot }),
        _ => None,
    }
}

fn flags_of(params: &[u8]) -> u32 {
    u32::from_be_bytes([0, params[0], params[1], params[2]])
}

fn flags_bytes(flags: u32) -> [u8; 3] {
    let [_, high, middle, low] = flags.to_be_bytes();
    [high, middle, low]
}

impl<T: Transport> Hidpp20Device<T> {
    /// The receiver's notification flags (register 0x00).
    pub fn notification_flags(&mut self) -> Result<u32, Error> {
        let reply = self.register(GET_SHORT_REGISTER, REGISTER_NOTIFICATIONS, [0; 3])?;
        Ok(flags_of(reply.payload()))
    }

    /// Sets [`NOTIFICATION_BITS`] in the receiver's register 0x00, the other bits left as they
    /// are; nothing is written when they are set already. Read back.
    pub fn enable_receiver_notifications(&mut self) -> Result<FlagsChange, Error> {
        let current = self.notification_flags()?;
        self.write_notification_flags(current, current | NOTIFICATION_BITS)
    }

    /// Puts [`NOTIFICATION_BITS`] back as they were in `before` (what
    /// [`Self::enable_receiver_notifications`] found), the other bits left as they are now.
    pub fn restore_receiver_notifications(&mut self, before: u32) -> Result<FlagsChange, Error> {
        let current = self.notification_flags()?;
        let wanted = (current & !NOTIFICATION_BITS) | (before & NOTIFICATION_BITS);
        self.write_notification_flags(current, wanted)
    }

    /// Writes `wanted` over `current` (just read), if they differ only in
    /// [`NOTIFICATION_BITS`], then reads it back.
    fn write_notification_flags(&mut self, current: u32, wanted: u32) -> Result<FlagsChange, Error> {
        let unchanged = FlagsChange {
            before: current,
            after: current,
        };
        if wanted == current {
            return Ok(unchanged);
        }
        if (current ^ wanted) & !NOTIFICATION_BITS != 0 {
            return Err(Error::Refused(format!(
                "register 0x00 may only change bits 0x{NOTIFICATION_BITS:06X} (0x{current:06X} → 0x{wanted:06X})"
            )));
        }
        self.register(SET_SHORT_REGISTER, REGISTER_NOTIFICATIONS, flags_bytes(wanted))?;
        let read = self.notification_flags()?;
        if read != wanted {
            return Err(Error::RegisterMismatch {
                register: REGISTER_NOTIFICATIONS,
                wrote: wanted,
                read,
            });
        }
        Ok(FlagsChange {
            before: current,
            after: read,
        })
    }

    /// Sends a register request to the receiver itself (device index 0xFF), after checking it
    /// against [`ALLOWED_REGISTERS`].
    fn register(&mut self, sub_id: u8, register: u8, params: [u8; 3]) -> Result<Message, Error> {
        let allowed = ALLOWED_REGISTERS
            .iter()
            .any(|&(allowed_sub_id, allowed_register, _)| allowed_sub_id == sub_id && allowed_register == register);
        if !allowed {
            return Err(Error::BlockedRegister { sub_id, register });
        }
        if !self.transport.can_write(REPORT_ID_SHORT) {
            return Err(Error::NoUsableReport { params_len: 3 });
        }
        let request = Message::register_request(DEVICE_INDEX_CORDED, sub_id, register, params);
        self.exchange(&request, sub_id, register)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeTransport, short_at};

    const RECEIVER: u8 = 0xFF;

    fn get(flags: [u8; 3]) -> (Vec<u8>, Vec<Vec<u8>>) {
        (
            short_at(RECEIVER, GET_SHORT_REGISTER, 0x00, &[]),
            vec![short_at(RECEIVER, GET_SHORT_REGISTER, 0x00, &flags)],
        )
    }

    fn set(flags: [u8; 3]) -> (Vec<u8>, Vec<Vec<u8>>) {
        (
            short_at(RECEIVER, SET_SHORT_REGISTER, 0x00, &flags),
            vec![short_at(RECEIVER, SET_SHORT_REGISTER, 0x00, &[])],
        )
    }

    fn receiver(script: Vec<(Vec<u8>, Vec<Vec<u8>>)>) -> Hidpp20Device<FakeTransport> {
        let mut fake = FakeTransport::new();
        for (request, replies) in script {
            fake.expect(request, replies);
        }
        Hidpp20Device::new(fake, RECEIVER)
    }

    #[test]
    fn sets_only_the_missing_bits_and_reads_them_back() {
        // A battery-status bit (0x100000) set by someone else stays as it is.
        let mut device = receiver(vec![
            get([0x10, 0x00, 0x00]),
            set([0x10, 0x09, 0x00]),
            get([0x10, 0x09, 0x00]),
        ]);
        let change = device.enable_receiver_notifications().unwrap();
        assert_eq!(
            change,
            FlagsChange {
                before: 0x10_0000,
                after: 0x10_0900
            }
        );
        assert!(change.changed());
        device.transport.assert_script_done();
    }

    #[test]
    fn writes_nothing_when_the_bits_are_set_already() {
        let mut device = receiver(vec![get([0x00, 0x09, 0x00])]);
        let change = device.enable_receiver_notifications().unwrap();
        assert!(!change.changed());
        device.transport.assert_script_done();
    }

    #[test]
    fn puts_back_the_bits_it_found() {
        // Wireless was set before Rigsapp, software present was not; someone set 0x000001 since.
        let mut device = receiver(vec![
            get([0x00, 0x09, 0x01]),
            set([0x00, 0x01, 0x01]),
            get([0x00, 0x01, 0x01]),
        ]);
        let change = device.restore_receiver_notifications(0x00_0100).unwrap();
        assert_eq!(change.after, 0x00_0101);
        device.transport.assert_script_done();
    }

    #[test]
    fn a_value_that_does_not_read_back_is_an_error() {
        let mut device = receiver(vec![
            get([0x00, 0x00, 0x00]),
            set([0x00, 0x09, 0x00]),
            get([0x00, 0x01, 0x00]),
        ]);
        let error = device.enable_receiver_notifications().unwrap_err();
        assert!(
            matches!(
                error,
                Error::RegisterMismatch {
                    register: 0x00,
                    wrote: 0x00_0900,
                    read: 0x00_0100
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn refuses_other_registers_and_other_bits() {
        let mut device = receiver(vec![]);
        // Pairing (0xB2), the connection state (0x02), long registers (0x82, 0x83), a device's
        // registers through the receiver.
        for (sub_id, register) in [
            (0x80, 0xB2),
            (0x80, 0x02),
            (0x82, 0xB5),
            (0x83, 0xB5),
            (0x80, 0x01),
            (0x81, 0x07),
        ] {
            let error = device.register(sub_id, register, [0; 3]).unwrap_err();
            assert!(
                matches!(error, Error::BlockedRegister { sub_id: s, register: r } if s == sub_id && r == register),
                "{error}"
            );
        }
        let error = device.write_notification_flags(0x00_0000, 0x10_0100).unwrap_err();
        assert!(matches!(error, Error::Refused(_)), "{error}");
        assert!(device.transport.written.is_empty(), "nothing may reach the receiver");
        assert!(
            ALLOWED_REGISTERS.iter().all(|&(.., access)| access != Access::Flash),
            "no register write reaches the receiver's flash"
        );
    }

    #[test]
    fn reads_connections_and_disconnections() {
        let notice = |raw: Vec<u8>| receiver_notice(&Message::decode(&raw).unwrap());
        assert_eq!(
            notice(short_at(0x01, 0x41, 0x0C, &[0x02, 0x9A, 0x40])),
            Some(ReceiverNotice::Link {
                slot: 1,
                linked: true,
                wireless_pid: 0x409A
            })
        );
        assert_eq!(
            notice(short_at(0x02, 0x41, 0x0C, &[0x42, 0x9A, 0x40])),
            Some(ReceiverNotice::Link {
                slot: 2,
                linked: false,
                wireless_pid: 0x409A
            })
        );
        assert_eq!(
            notice(short_at(0x03, 0x40, 0x02, &[])),
            Some(ReceiverNotice::Unpaired { slot: 3 })
        );
        // Not from a slot, or not a connection.
        assert_eq!(notice(short_at(0xFF, 0x41, 0x0C, &[0x02, 0x9A, 0x40])), None);
        assert_eq!(notice(short_at(0x01, 0x4A, 0x01, &[])), None);
    }
}
