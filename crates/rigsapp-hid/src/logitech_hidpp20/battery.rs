//! Battery of wireless devices. Logitech gave its devices four features over the years, and a
//! device has one of them:
//!
//! | Feature | Gives | Seen on |
//! |---|---|---|
//! | 0x1004 Unified battery | a percentage (or a coarse level) and the charging state | recent devices (PRO X Superlight, G502 X) |
//! | 0x1000 Battery status | a percentage and the charging state | G305 |
//! | 0x1001 Battery voltage | the cell's voltage, converted here | G Pro Wireless, G502 Lightspeed |
//! | 0x1F20 ADC measurement | the same, for headsets on their own dongle | G535, G733, PRO X Wireless |
//!
//! Each feature also sends its reply's layout as an event (function 0, software ID 0) when the
//! level or the charging state changes: [`decode_battery`] reads both.
//!
//! Layouts from the protocol's public descriptions (the Linux kernel's driver and Solaar read
//! as documentation, nothing copied). Not yet checked on hardware: the user's mouse is wired.

use super::error::Error;
use super::report::Message;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

/// 0x1000: level (%), next level, status.
pub(crate) const STATUS_GET_LEVEL: u8 = 0x0;
/// 0x1001: voltage (mV, big-endian), flags.
pub(crate) const VOLTAGE_GET: u8 = 0x0;
/// 0x1004: supported levels, flags.
pub(crate) const UNIFIED_GET_CAPABILITIES: u8 = 0x0;
/// 0x1004: state of charge (%), level, charging status, external power.
pub(crate) const UNIFIED_GET_STATUS: u8 = 0x1;
/// 0x1F20: voltage (mV, big-endian), flags.
pub(crate) const ADC_GET: u8 = 0x0;

/// 0x1004 capabilities flag: the device reports a real percentage, not only a coarse level.
const UNIFIED_HAS_PERCENTAGE: u8 = 0x02;

/// The order the features are tried in.
const FEATURES: [u16; 4] = [
    feature::UNIFIED_BATTERY,
    feature::BATTERY_STATUS,
    feature::BATTERY_VOLTAGE,
    feature::ADC_MEASUREMENT,
];

/// Rough state of charge of one lithium-ion cell from its voltage: (millivolts, percent),
/// interpolated linearly in between. Written for Rigsapp from the usual shape of a Li-ion
/// discharge (steep near full and empty, flat in the middle); not a manufacturer's table.
const CELL_CURVE: [(u16, u8); 10] = [
    (3500, 0),
    (3600, 3),
    (3650, 8),
    (3700, 17),
    (3750, 30),
    (3800, 44),
    (3900, 64),
    (4000, 78),
    (4100, 90),
    (4200, 100),
];

pub use crate::battery::{BatteryLevel, BatteryReading, BatteryStatus, Charging, CoarseLevel};

/// Where a device's battery is read: its battery feature, that feature's index on the device,
/// and (0x1004) whether its percentage is real. Also what tells its events apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatterySource {
    pub feature: u16,
    pub index: u8,
    pub has_percentage: bool,
}

impl BatterySource {
    /// The battery event in `message`, if it is one of this source's: its feature index,
    /// function 0, software ID 0. The caller checks which device sent it (its device index).
    pub fn decode_event(&self, message: &Message) -> Option<BatteryReading> {
        let is_event = message.feature_index() == self.index && message.function() == 0 && message.software_id() == 0;
        if !is_event {
            return None;
        }
        decode_battery(self.feature, message.params(), self.has_percentage)
    }
}

impl<T: Transport> Hidpp20Device<T> {
    /// The battery, through whichever battery feature the device has.
    pub fn battery(&mut self) -> Result<BatteryReading, Error> {
        match self.battery_source()? {
            Some(source) => self.read_battery(&source),
            None => Ok(BatteryReading::NoBattery),
        }
    }

    /// The battery feature of the device at the current index; `None`: it has no battery.
    pub fn battery_source(&mut self) -> Result<Option<BatterySource>, Error> {
        for feature_id in FEATURES {
            let Some(index) = self.feature_index(feature_id)? else {
                continue;
            };
            let has_percentage = if feature_id == feature::UNIFIED_BATTERY {
                let capabilities = self.call(feature_id, UNIFIED_GET_CAPABILITIES, &[])?;
                capabilities.params()[1] & UNIFIED_HAS_PERCENTAGE != 0
            } else {
                false
            };
            return Ok(Some(BatterySource {
                feature: feature_id,
                index,
                has_percentage,
            }));
        }
        Ok(None)
    }

    /// Reads the battery through `source`, found earlier on the device at the current index
    /// (no feature lookup again).
    pub fn read_battery(&mut self, source: &BatterySource) -> Result<BatteryReading, Error> {
        self.feature_indices
            .insert((self.device_index, source.feature), Some(source.index));
        let function = if source.feature == feature::UNIFIED_BATTERY {
            UNIFIED_GET_STATUS
        } else {
            0
        };
        let reply = self.call(source.feature, function, &[])?;
        Ok(decode_battery(source.feature, reply.params(), source.has_percentage).unwrap_or(BatteryReading::NoBattery))
    }
}

/// Decodes the status reply, or the event, of battery feature `feature_id`; `None` for any
/// other feature. `unified_has_percentage` only matters for 0x1004, whose capabilities say
/// whether its percentage is real.
pub fn decode_battery(feature_id: u16, params: &[u8; 16], unified_has_percentage: bool) -> Option<BatteryReading> {
    let raw = [params[0], params[1], params[2], params[3]];
    let status = |level, charging| {
        Some(BatteryReading::Status(BatteryStatus {
            feature: feature_id,
            level,
            charging,
            raw,
        }))
    };
    match feature_id {
        feature::UNIFIED_BATTERY => {
            let level = if unified_has_percentage {
                percent(params[0])
            } else {
                coarse(params[1])
            };
            let charging = match params[2] {
                0 => Charging::Discharging,
                1 => Charging::Charging,
                2 => Charging::ChargingSlowly,
                3 => Charging::Full,
                4 => Charging::Error,
                other => Charging::Unknown(other),
            };
            status(level, charging)
        }
        feature::BATTERY_STATUS => {
            let charging = match params[2] {
                0 => Charging::Discharging,
                // 2: in the final stage of charging.
                1 | 2 => Charging::Charging,
                3 => Charging::Full,
                4 => Charging::ChargingSlowly,
                // Invalid battery, thermal error, other charging error.
                5..=7 => Charging::Error,
                other => Charging::Unknown(other),
            };
            status(percent(params[0]), charging)
        }
        feature::BATTERY_VOLTAGE => {
            let millivolts = u16::from_be_bytes([params[0], params[1]]);
            let flags = params[2];
            // Bit 7: on external power; the low bits then say how charging goes.
            let charging = if flags & 0x80 == 0 {
                Charging::Discharging
            } else {
                match flags & 0x07 {
                    0 => Charging::Charging,
                    1 => Charging::Full,
                    _ => Charging::Unknown(flags),
                }
            };
            status(estimated(millivolts), charging)
        }
        feature::ADC_MEASUREMENT => {
            let flags = params[2];
            // Bit 0: the headset is linked to its dongle; bit 1 charging; bit 2 full.
            if flags & 0x01 == 0 {
                return Some(BatteryReading::HeadsetOff);
            }
            let charging = if flags & 0x04 != 0 {
                Charging::Full
            } else if flags & 0x02 != 0 {
                Charging::Charging
            } else {
                Charging::Discharging
            };
            status(estimated(u16::from_be_bytes([params[0], params[1]])), charging)
        }
        _ => None,
    }
}

fn percent(value: u8) -> BatteryLevel {
    if value <= 100 {
        BatteryLevel::Percent(value)
    } else {
        BatteryLevel::Unknown
    }
}

fn estimated(millivolts: u16) -> BatteryLevel {
    if millivolts == 0 {
        return BatteryLevel::Unknown;
    }
    BatteryLevel::Estimated {
        millivolts,
        percent: percent_from_millivolts(millivolts),
    }
}

/// The highest level whose bit is set: 0x08 full, 0x04 good, 0x02 low, 0x01 critical.
fn coarse(bits: u8) -> BatteryLevel {
    [
        (0x08, CoarseLevel::Full),
        (0x04, CoarseLevel::Good),
        (0x02, CoarseLevel::Low),
        (0x01, CoarseLevel::Critical),
    ]
    .into_iter()
    .find(|&(bit, _)| bits & bit != 0)
    .map_or(BatteryLevel::Unknown, |(_, level)| BatteryLevel::Coarse(level))
}

/// Rough percentage of one lithium-ion cell at `millivolts` (see `CELL_CURVE`).
pub fn percent_from_millivolts(millivolts: u16) -> u8 {
    let (first, last) = (CELL_CURVE[0], CELL_CURVE[CELL_CURVE.len() - 1]);
    if millivolts <= first.0 {
        return first.1;
    }
    if millivolts >= last.0 {
        return last.1;
    }
    let upper = CELL_CURVE
        .iter()
        .position(|&(point, _)| point >= millivolts)
        .unwrap_or(CELL_CURVE.len() - 1);
    let (low_mv, low_percent) = CELL_CURVE[upper - 1];
    let (high_mv, high_percent) = CELL_CURVE[upper];
    let rise = high_percent - low_percent;
    let span = u32::from(high_mv - low_mv);
    let offset = u32::from(millivolts - low_mv);
    // Rounded to the nearest percent: at most `rise`, since `offset` is at most `span`.
    let extra = (offset * u32::from(rise) + span / 2) / span;
    low_percent + u8::try_from(extra).unwrap_or(rise)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    fn params(bytes: &[u8]) -> [u8; 16] {
        let mut params = [0; 16];
        params[..bytes.len()].copy_from_slice(bytes);
        params
    }

    fn status(reading: Option<BatteryReading>) -> BatteryStatus {
        match reading {
            Some(BatteryReading::Status(status)) => status,
            other => panic!("not a status: {other:?}"),
        }
    }

    #[test]
    fn decodes_unified_battery() {
        let reading = status(decode_battery(
            feature::UNIFIED_BATTERY,
            &params(&[87, 0x04, 0, 0]),
            true,
        ));
        assert_eq!(reading.level, BatteryLevel::Percent(87));
        assert_eq!(reading.charging, Charging::Discharging);
        assert_eq!(reading.to_string(), "87%, discharging");

        // Without a real percentage, the level bits say it.
        let reading = status(decode_battery(
            feature::UNIFIED_BATTERY,
            &params(&[0, 0x02, 1, 1]),
            false,
        ));
        assert_eq!(reading.level, BatteryLevel::Coarse(CoarseLevel::Low));
        assert_eq!(reading.charging, Charging::Charging);
        assert_eq!(
            status(decode_battery(
                feature::UNIFIED_BATTERY,
                &params(&[100, 0x08, 3, 1]),
                true
            ))
            .charging,
            Charging::Full
        );
    }

    #[test]
    fn decodes_battery_status() {
        let reading = status(decode_battery(feature::BATTERY_STATUS, &params(&[50, 20, 0]), false));
        assert_eq!(
            (reading.level, reading.charging),
            (BatteryLevel::Percent(50), Charging::Discharging)
        );
        assert_eq!(
            status(decode_battery(feature::BATTERY_STATUS, &params(&[90, 0, 2]), false)).charging,
            Charging::Charging
        );
        assert_eq!(
            status(decode_battery(feature::BATTERY_STATUS, &params(&[90, 0, 6]), false)).charging,
            Charging::Error
        );
        assert_eq!(
            status(decode_battery(feature::BATTERY_STATUS, &params(&[200, 0, 0]), false)).level,
            BatteryLevel::Unknown
        );
    }

    #[test]
    fn estimates_the_level_from_the_voltage() {
        let reading = status(decode_battery(
            feature::BATTERY_VOLTAGE,
            &params(&[0x0F, 0x0A, 0x00]),
            false,
        ));
        assert_eq!(
            reading.level,
            BatteryLevel::Estimated {
                millivolts: 3850,
                percent: 54
            }
        );
        assert_eq!(reading.to_string(), "about 54% (3.85 V), discharging");
        let charging = |flags| {
            status(decode_battery(
                feature::BATTERY_VOLTAGE,
                &params(&[0x10, 0x04, flags]),
                false,
            ))
            .charging
        };
        assert_eq!(charging(0x80), Charging::Charging);
        assert_eq!(charging(0x81), Charging::Full);
        assert_eq!(charging(0x82), Charging::Unknown(0x82));
    }

    #[test]
    fn reads_headsets_and_tells_when_they_are_off() {
        assert_eq!(
            decode_battery(feature::ADC_MEASUREMENT, &params(&[0x0F, 0xA0, 0x00]), false),
            Some(BatteryReading::HeadsetOff)
        );
        let reading = status(decode_battery(
            feature::ADC_MEASUREMENT,
            &params(&[0x0F, 0xA0, 0x03]),
            false,
        ));
        assert_eq!(reading.level.percent(), Some(78));
        assert_eq!(reading.charging, Charging::Charging);
        assert_eq!(
            status(decode_battery(
                feature::ADC_MEASUREMENT,
                &params(&[0x10, 0x68, 0x07]),
                false
            ))
            .charging,
            Charging::Full
        );
        assert_eq!(decode_battery(feature::ADJUSTABLE_DPI, &params(&[]), false), None);
    }

    #[test]
    fn the_cell_curve_is_monotonic_and_clamped() {
        assert_eq!(percent_from_millivolts(0), 0);
        assert_eq!(percent_from_millivolts(3500), 0);
        assert_eq!(percent_from_millivolts(3850), 54);
        assert_eq!(percent_from_millivolts(4200), 100);
        assert_eq!(percent_from_millivolts(4350), 100);
        let mut previous = 0;
        for millivolts in (3400..=4300).step_by(5) {
            let percent = percent_from_millivolts(millivolts);
            assert!(percent >= previous && percent <= 100, "{millivolts} mV");
            previous = percent;
        }
    }

    #[test]
    fn reads_the_first_battery_feature_the_device_has() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(feature::UNIFIED_BATTERY, 0x06)
            .expect_call(0x06, 0, &[], &[0x0F, 0x03])
            .expect_call(0x06, 1, &[], &[87, 0x04, 0x00, 0x00]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let BatteryReading::Status(reading) = device.battery().unwrap() else {
            panic!("no status");
        };
        assert_eq!(reading.feature, feature::UNIFIED_BATTERY);
        assert_eq!(reading.level, BatteryLevel::Percent(87));
        device.transport.assert_script_done();

        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(feature::UNIFIED_BATTERY, 0)
            .expect_feature_lookup(feature::BATTERY_STATUS, 0)
            .expect_feature_lookup(feature::BATTERY_VOLTAGE, 0x07)
            .expect_call(0x07, 0, &[], &[0x0F, 0x0A, 0x80]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let BatteryReading::Status(reading) = device.battery().unwrap() else {
            panic!("no status");
        };
        assert_eq!(reading.level.percent(), Some(54));
        assert_eq!(reading.charging, Charging::Charging);
        device.transport.assert_script_done();
    }

    #[test]
    fn reads_again_and_decodes_events_through_the_source() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(feature::UNIFIED_BATTERY, 0x06)
            .expect_call(0x06, 0, &[], &[0x0F, 0x03])
            .expect_call(0x06, 1, &[], &[87, 0x04, 0x00, 0x00])
            // Read again later: no lookup, no capabilities.
            .expect_call(0x06, 1, &[], &[86, 0x04, 0x00, 0x00]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let source = device.battery_source().unwrap().unwrap();
        assert_eq!(
            source,
            BatterySource {
                feature: feature::UNIFIED_BATTERY,
                index: 0x06,
                has_percentage: true
            }
        );
        for expected in [87, 86] {
            let BatteryReading::Status(status) = device.read_battery(&source).unwrap() else {
                panic!("no status");
            };
            assert_eq!(status.level, BatteryLevel::Percent(expected));
        }
        device.transport.assert_script_done();

        let event = |raw: Vec<u8>| source.decode_event(&Message::decode(&raw).unwrap());
        let Some(BatteryReading::Status(status)) = event(crate::fake::long(0x06, 0x00, &[85, 0x04, 0x01, 0x01])) else {
            panic!("not an event");
        };
        assert_eq!(
            (status.level, status.charging),
            (BatteryLevel::Percent(85), Charging::Charging)
        );
        assert_eq!(event(crate::fake::long(0x06, 0x1A, &[85])), None, "a reply");
        assert_eq!(event(crate::fake::long(0x07, 0x00, &[85])), None, "another feature");
        assert_eq!(event(crate::fake::long(0x06, 0x10, &[85])), None, "another function");
    }

    #[test]
    fn a_wired_mouse_has_no_battery() {
        let mut fake = FakeTransport::new();
        for feature_id in FEATURES {
            fake.expect_feature_lookup(feature_id, 0);
        }
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.battery().unwrap(), BatteryReading::NoBattery);
        device.transport.assert_script_done();
    }
}
