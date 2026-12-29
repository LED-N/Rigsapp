use super::battery::{BatteryReading, BatterySource};
use super::device_name::DeviceType;
use super::error::{Error, Hidpp10ErrorCode};
use super::feature_set::FeatureEntry;
use super::root::ProtocolVersion;
use super::{DEVICE_INDEX_CORDED, Hidpp20Device, RECEIVER_SLOTS};
use crate::transport::Transport;

#[derive(Debug)]
pub enum Survey {
    /// A device plugged directly: by cable, or a headset on its own dongle.
    Direct(Found),
    /// A receiver, and the devices in its slots (those it says are empty left out).
    Receiver(Vec<Found>),
}

#[derive(Debug)]
pub struct Found {
    /// HID++ device index: a receiver's slot, or 0xFF.
    pub device_index: u8,
    pub state: FoundState,
    /// The name Rigsapp's device base gives its model, and the number of this very unit: filled
    /// in by whoever knows the base.
    pub model: Option<String>,
    pub unit: Option<String>,
}

impl Found {
    pub fn new(device_index: u8, state: FoundState) -> Self {
        Self {
            device_index,
            state,
            model: None,
            unit: None,
        }
    }
}

#[derive(Debug)]
pub enum FoundState {
    Answered {
        protocol: ProtocolVersion,
        name: Option<String>,
        kind: Option<DeviceType>,
        battery: Result<BatteryReading, Error>,
        /// Where its battery is read, and its events told apart; `None` without a battery,
        /// or when it could not be found.
        battery_source: Option<BatterySource>,
        /// The feature table, when it was asked for (diagnostic reports).
        features: Option<Result<Vec<FeatureEntry>, Error>>,
    },
    /// An older device that speaks HID++ 1.0 only: not read.
    Hidpp10,
    /// Paired, but no answer: asleep, switched off or out of range.
    NoAnswer,
    /// Answered with an error.
    Failed(Error),
}

/// What a receiver's slot holds, told as briefly as possible ([`Hidpp20Device::go_to_slot`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    /// Nothing is paired there, or a device asleep behind a receiver that says no more (see the
    /// module's documentation).
    Empty,
    /// A device is paired, but does not answer: asleep, switched off or out of range.
    Silent,
    /// A device answered: the name it gives itself, if it has one.
    Device(Option<String>),
}

impl<T: Transport> Hidpp20Device<T> {
    /// Whether this endpoint is a receiver. Leaves the device index at
    /// [`DEVICE_INDEX_CORDED`].
    pub fn is_receiver(&mut self) -> Result<bool, Error> {
        self.set_device_index(DEVICE_INDEX_CORDED);
        match self.protocol_version() {
            Err(Error::Hidpp10 { .. }) => Ok(true),
            Ok(protocol) if protocol.major < 2 => Ok(true),
            // A receiver that speaks HID++ 2.0 for itself says so in its type.
            Ok(_) => Ok(matches!(self.device_type(), Ok(DeviceType::Receiver))),
            Err(error) => Err(error),
        }
    }

    /// Sends the next requests to the device in `slot` of this receiver, and says what is
    /// there. The device index stays on `slot`.
    pub fn go_to_slot(&mut self, slot: u8) -> Result<Slot, Error> {
        self.set_device_index(slot);
        let mut answer = self.protocol_version();
        // As in `probe_slot`: the first request may only wake the device up.
        if matches!(answer, Err(Error::Timeout { .. })) {
            answer = self.protocol_version();
        }
        let named = answer.and_then(|protocol| {
            if protocol.major < 2 {
                return Ok(None);
            }
            match self.device_name() {
                Ok(name) => Ok(Some(name)),
                Err(Error::FeatureNotSupported(_)) => Ok(None),
                Err(error) => Err(error),
            }
        });
        match named {
            Ok(name) => Ok(Slot::Device(name)),
            Err(Error::Hidpp10 {
                code: Hidpp10ErrorCode::UnknownDevice,
                ..
            }) => Ok(Slot::Empty),
            // The receiver knows the device, but cannot reach it (any more).
            Err(
                Error::Timeout { .. }
                | Error::Hidpp10 {
                    code: Hidpp10ErrorCode::ResourceError,
                    ..
                },
            ) => Ok(Slot::Silent),
            Err(error) => Err(error),
        }
    }

    /// Finds what answers on this endpoint, with its battery; `with_features` adds each
    /// device's feature table. Leaves the device index at [`DEVICE_INDEX_CORDED`].
    pub fn survey(&mut self, with_features: bool) -> Result<Survey, Error> {
        self.set_device_index(DEVICE_INDEX_CORDED);
        let protocol = match self.protocol_version() {
            // Whatever the error code, a HID++ 1.0 answer comes from a receiver.
            Err(Error::Hidpp10 { .. }) => ProtocolVersion { major: 1, minor: 0 },
            other => other?,
        };
        if protocol.major >= 2 {
            let found = self.describe(protocol, with_features);
            // A receiver that speaks HID++ 2.0 for itself says so in its type.
            let is_receiver = matches!(
                found.state,
                FoundState::Answered {
                    kind: Some(DeviceType::Receiver),
                    ..
                }
            );
            if !is_receiver {
                return Ok(Survey::Direct(found));
            }
        }
        let mut slots = Vec::new();
        for slot in RECEIVER_SLOTS {
            self.set_device_index(slot);
            slots.extend(self.probe_slot(with_features));
        }
        self.set_device_index(DEVICE_INDEX_CORDED);
        Ok(Survey::Receiver(slots))
    }

    /// What answers at `device_index` (a receiver's slot, or [`DEVICE_INDEX_CORDED`]) now;
    /// `None` for an empty slot. Leaves the device index at [`DEVICE_INDEX_CORDED`].
    pub fn probe(&mut self, device_index: u8) -> Option<Found> {
        self.set_device_index(device_index);
        let found = self.probe_slot(false);
        self.set_device_index(DEVICE_INDEX_CORDED);
        found
    }

    /// The device in the current slot; `None` for an empty slot.
    fn probe_slot(&mut self, with_features: bool) -> Option<Found> {
        let mut answer = self.protocol_version();
        if matches!(answer, Err(Error::Timeout { .. })) {
            answer = self.protocol_version();
        }
        let state = match answer {
            Ok(protocol) => return Some(self.describe(protocol, with_features)),
            Err(Error::Hidpp10 {
                code: Hidpp10ErrorCode::UnknownDevice,
                ..
            }) => return None,
            // The receiver knows the device, but cannot reach it.
            Err(
                Error::Timeout { .. }
                | Error::Hidpp10 {
                    code: Hidpp10ErrorCode::ResourceError,
                    ..
                },
            ) => FoundState::NoAnswer,
            Err(error) => FoundState::Failed(error),
        };
        Some(Found::new(self.device_index(), state))
    }

    /// Name, type and battery of the device at the current index, which answered.
    fn describe(&mut self, protocol: ProtocolVersion, with_features: bool) -> Found {
        let device_index = self.device_index();
        if protocol.major < 2 {
            return Found::new(device_index, FoundState::Hidpp10);
        }
        // A device without the name feature is still worth its battery.
        let name = self.device_name().ok();
        let kind = self.device_type().ok();
        let (battery, battery_source) = match self.battery_source() {
            Ok(Some(source)) => (self.read_battery(&source), Some(source)),
            Ok(None) => (Ok(BatteryReading::NoBattery), None),
            Err(error) => (Err(error), None),
        };
        let features = with_features.then(|| self.features());
        Found::new(
            device_index,
            FoundState::Answered {
                protocol,
                name,
                kind,
                battery,
                battery_source,
                features,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::battery::BatteryReading;
    use super::super::feature;
    use super::*;
    use crate::fake::{FakeTransport, fsw, long_at, short_at};

    const PING: [u8; 3] = [0x00, 0x00, 0x5A];

    fn expect_ping(fake: &mut FakeTransport, index: u8, replies: Vec<Vec<u8>>) {
        fake.expect(long_at(index, 0x00, fsw(1), &PING), replies);
    }

    /// The receiver's HID++ 1.0 error for a request to `index` (Root, function 1).
    fn hidpp10_error(index: u8, code: u8) -> Vec<u8> {
        short_at(index, 0x8F, 0x00, &[fsw(1), code])
    }

    /// A device at `index` without the name feature, with a unified battery at index 6.
    fn expect_unified_device(fake: &mut FakeTransport, index: u8, percent: u8) {
        expect_ping(fake, index, vec![long_at(index, 0x00, fsw(1), &[4, 5, 0x5A])]);
        fake.expect_feature_lookup_at(index, feature::DEVICE_NAME, 0)
            .expect_feature_lookup_at(index, feature::UNIFIED_BATTERY, 0x06)
            .expect_call_at(index, 0x06, 0, &[], &[0x0F, 0x03])
            .expect_call_at(index, 0x06, 1, &[], &[percent, 0x04, 0x00, 0x00]);
    }

    fn percent(found: &Found) -> Option<u8> {
        match &found.state {
            FoundState::Answered {
                battery: Ok(BatteryReading::Status(status)),
                ..
            } => status.level.percent(),
            _ => None,
        }
    }

    #[test]
    fn a_device_plugged_directly_is_read_at_its_own_index() {
        let mut fake = FakeTransport::new();
        expect_unified_device(&mut fake, DEVICE_INDEX_CORDED, 64);
        let mut device = Hidpp20Device::new(fake, DEVICE_INDEX_CORDED);
        let Survey::Direct(found) = device.survey(false).unwrap() else {
            panic!("not a direct device");
        };
        assert_eq!(found.device_index, 0xFF);
        assert_eq!(percent(&found), Some(64));
        device.transport.assert_script_done();
    }

    #[test]
    fn a_receiver_lists_its_paired_devices() {
        let mut fake = FakeTransport::new();
        // The receiver itself: a HID++ 1.0 answer to the ping.
        expect_ping(&mut fake, 0xFF, vec![hidpp10_error(0xFF, 0x01)]);
        // Slot 1: a mouse; slot 2: empty; slot 3: asleep (no answer, twice);
        // slot 4: asleep, woken by the first request; slot 5: unreachable; slot 6: empty.
        expect_unified_device(&mut fake, 1, 87);
        expect_ping(&mut fake, 2, vec![hidpp10_error(2, 0x08)]);
        expect_ping(&mut fake, 3, vec![]);
        expect_ping(&mut fake, 3, vec![]);
        expect_ping(&mut fake, 4, vec![]);
        expect_unified_device(&mut fake, 4, 12);
        expect_ping(&mut fake, 5, vec![hidpp10_error(5, 0x09)]);
        expect_ping(&mut fake, 6, vec![hidpp10_error(6, 0x08)]);
        let mut device = Hidpp20Device::new(fake, DEVICE_INDEX_CORDED);

        let Survey::Receiver(slots) = device.survey(false).unwrap() else {
            panic!("not a receiver");
        };
        let indices: Vec<u8> = slots.iter().map(|found| found.device_index).collect();
        assert_eq!(indices, [1, 3, 4, 5]);
        assert_eq!(percent(&slots[0]), Some(87));
        assert!(matches!(slots[1].state, FoundState::NoAnswer));
        assert_eq!(percent(&slots[2]), Some(12));
        assert!(matches!(slots[3].state, FoundState::NoAnswer));
        assert_eq!(device.device_index(), 0xFF, "back to the receiver");
        device.transport.assert_script_done();
    }

    #[test]
    fn each_paired_device_keeps_its_own_feature_indices() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup_at(1, feature::UNIFIED_BATTERY, 0x06)
            .expect_feature_lookup_at(2, feature::UNIFIED_BATTERY, 0x09);
        let mut device = Hidpp20Device::new(fake, 1);
        assert_eq!(device.feature_index(feature::UNIFIED_BATTERY).unwrap(), Some(0x06));
        device.set_device_index(2);
        assert_eq!(device.feature_index(feature::UNIFIED_BATTERY).unwrap(), Some(0x09));
        device.set_device_index(1);
        assert_eq!(
            device.feature_index(feature::UNIFIED_BATTERY).unwrap(),
            Some(0x06),
            "cached"
        );
        device.transport.assert_script_done();
    }

    #[test]
    fn a_receiver_that_speaks_hidpp20_is_still_a_receiver() {
        let mut fake = FakeTransport::new();
        expect_ping(&mut fake, 0xFF, vec![long_at(0xFF, 0x00, fsw(1), &[4, 2, 0x5A])]);
        fake.expect_feature_lookup(feature::DEVICE_NAME, 0x03)
            .expect_call(0x03, 0, &[], &[12]);
        // getNameLength 12, then the name in one chunk, then the type (7 = receiver).
        fake.expect_call(0x03, 1, &[0], b"USB Receiver")
            .expect_call(0x03, 2, &[], &[7]);
        for feature_id in [
            feature::UNIFIED_BATTERY,
            feature::BATTERY_STATUS,
            feature::BATTERY_VOLTAGE,
            feature::ADC_MEASUREMENT,
        ] {
            fake.expect_feature_lookup(feature_id, 0);
        }
        for slot in RECEIVER_SLOTS {
            expect_ping(&mut fake, slot, vec![hidpp10_error(slot, 0x08)]);
        }
        let mut device = Hidpp20Device::new(fake, DEVICE_INDEX_CORDED);
        let Survey::Receiver(slots) = device.survey(false).unwrap() else {
            panic!("not a receiver");
        };
        assert!(slots.is_empty());
        device.transport.assert_script_done();
    }
}
