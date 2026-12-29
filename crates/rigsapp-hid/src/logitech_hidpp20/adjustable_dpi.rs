//! Adjustable DPI (0x2201): supported DPI values, current DPI, DPI change.
//!
//! `setSensorDpi` only changes the sensor's live setting, in RAM. When the mouse runs in
//! onboard mode, its active profile (in flash) takes over again on the next DPI button
//! press, profile switch or replug: nothing is ever written to the device's memory here.

use std::fmt;

use super::error::Error;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_SENSOR_COUNT: u8 = 0x0;
pub(crate) const GET_SENSOR_DPI_LIST: u8 = 0x1;
pub(crate) const GET_SENSOR_DPI: u8 = 0x2;
pub(crate) const SET_SENSOR_DPI: u8 = 0x3;

/// A list value whose top 3 bits are set is a step, not a DPI: `min, 0xE000 | step, max`
/// describes the range from `min` to `max` in increments of `step`.
const STEP_MARKER: u16 = 0xE000;

/// Part of a sensor's supported DPI list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DpiSegment {
    Value(u16),
    Range { min: u16, max: u16, step: u16 },
}

/// DPI values a sensor accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpiList {
    segments: Vec<DpiSegment>,
}

impl DpiList {
    /// Parses the big-endian 16-bit list that follows the sensor index in the reply,
    /// terminated by 0 or by the end of the report.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        const MALFORMED: Error = Error::Malformed("invalid DPI list");

        let mut values = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .take_while(|&value| value != 0);
        let mut segments = Vec::new();
        while let Some(value) = values.next() {
            if value & STEP_MARKER != STEP_MARKER {
                segments.push(DpiSegment::Value(value));
                continue;
            }
            let step = value & !STEP_MARKER;
            // The range starts at the previous value, or where the previous range ended.
            let min = match segments.pop() {
                Some(DpiSegment::Value(min)) => min,
                Some(range @ DpiSegment::Range { max, .. }) => {
                    segments.push(range);
                    max
                }
                None => return Err(MALFORMED),
            };
            let max = values.next().ok_or(MALFORMED)?;
            if step == 0 || max & STEP_MARKER == STEP_MARKER || max < min {
                return Err(MALFORMED);
            }
            segments.push(DpiSegment::Range { min, max, step });
        }
        if segments.is_empty() {
            return Err(MALFORMED);
        }
        Ok(Self { segments })
    }

    pub fn segments(&self) -> &[DpiSegment] {
        &self.segments
    }

    pub fn contains(&self, dpi: u16) -> bool {
        self.segments.iter().any(|segment| match *segment {
            DpiSegment::Value(value) => value == dpi,
            DpiSegment::Range { min, max, step } => (min..=max).contains(&dpi) && (dpi - min) % step == 0,
        })
    }

    /// The accepted value closest to `dpi`.
    pub fn nearest(&self, dpi: u16) -> u16 {
        self.segments
            .iter()
            .flat_map(|segment| match *segment {
                DpiSegment::Value(value) => [value, value],
                DpiSegment::Range { min, max, step } => {
                    let inside = dpi.clamp(min, max);
                    let below = inside - (inside - min) % step;
                    [below, below.saturating_add(step).min(max)]
                }
            })
            .min_by_key(|value| value.abs_diff(dpi))
            .unwrap_or(dpi)
    }
}

impl fmt::Display for DpiList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for segment in &self.segments {
            match segment {
                DpiSegment::Value(value) => write!(f, "{separator}{value}")?,
                DpiSegment::Range { min, max, step } => write!(f, "{separator}{min}-{max} step {step}")?,
            }
            separator = ", ";
        }
        Ok(())
    }
}

/// Current DPI of a sensor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorDpi {
    pub current: u16,
    /// Factory default, when the device reports one.
    pub default: Option<u16>,
}

impl<T: Transport> Hidpp20Device<T> {
    /// The mouse has the newer feature (0x2202) instead of this one: the methods below then
    /// go through it, so that callers need not know which one a mouse has.
    pub(super) fn has_extended_dpi_only(&mut self) -> Result<bool, Error> {
        Ok(self.feature_index(feature::ADJUSTABLE_DPI)?.is_none()
            && self.feature_index(feature::EXTENDED_ADJUSTABLE_DPI)?.is_some())
    }

    pub fn dpi_sensor_count(&mut self) -> Result<u8, Error> {
        if self.has_extended_dpi_only()? {
            return self.extended_dpi_sensor_count();
        }
        Ok(self.call(feature::ADJUSTABLE_DPI, GET_SENSOR_COUNT, &[])?.params()[0])
    }

    pub fn dpi_list(&mut self, sensor: u8) -> Result<DpiList, Error> {
        if self.has_extended_dpi_only()? {
            return self.extended_dpi_list(sensor, 0);
        }
        let reply = self.call(feature::ADJUSTABLE_DPI, GET_SENSOR_DPI_LIST, &[sensor])?;
        DpiList::parse(&reply.params()[1..])
    }

    pub fn sensor_dpi(&mut self, sensor: u8) -> Result<SensorDpi, Error> {
        if self.has_extended_dpi_only()? {
            return self.extended_sensor_dpi(sensor);
        }
        let reply = self.call(feature::ADJUSTABLE_DPI, GET_SENSOR_DPI, &[sensor])?;
        if reply.params()[0] != sensor {
            return Err(Error::Malformed("the DPI reply is for another sensor"));
        }
        let default = reply.u16_at(3);
        Ok(SensorDpi {
            current: reply.u16_at(1),
            default: (default != 0).then_some(default),
        })
    }

    /// Sets the sensor's live DPI (RAM only) and returns the DPI read back from the device.
    ///
    /// The value is first checked against the sensor's supported list: an unsupported value
    /// is refused before anything is sent.
    pub fn set_sensor_dpi(&mut self, sensor: u8, dpi: u16) -> Result<SensorDpi, Error> {
        let supported = self.dpi_list(sensor)?;
        if !supported.contains(dpi) {
            return Err(Error::UnsupportedDpi {
                sensor,
                requested: dpi,
                supported,
            });
        }
        if self.has_extended_dpi_only()? {
            self.set_extended_dpi(sensor, dpi, dpi, None)?;
            return self.sensor_dpi(sensor);
        }
        let [high, low] = dpi.to_be_bytes();
        self.call(feature::ADJUSTABLE_DPI, SET_SENSOR_DPI, &[sensor, high, low])?;
        self.sensor_dpi(sensor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    /// 100 to 25600 DPI in steps of 50, as a reply to getSensorDpiList (sensor 0).
    const RANGE_REPLY: [u8; 7] = [0x00, 0x00, 0x64, 0xE0, 0x32, 0x64, 0x00];

    #[test]
    fn parses_a_range() {
        let list = DpiList::parse(&RANGE_REPLY[1..]).unwrap();
        assert_eq!(
            list.segments(),
            [DpiSegment::Range {
                min: 100,
                max: 25600,
                step: 50
            }]
        );
        assert_eq!(list.to_string(), "100-25600 step 50");
        for dpi in [100, 800, 1600, 25600] {
            assert!(list.contains(dpi), "{dpi}");
        }
        for dpi in [0, 50, 825, 25650] {
            assert!(!list.contains(dpi), "{dpi}");
        }
    }

    #[test]
    fn parses_discrete_values() {
        let list = DpiList::parse(&[0x01, 0x90, 0x03, 0x20, 0x06, 0x40, 0x00, 0x00, 0x12, 0x34]).unwrap();
        assert_eq!(
            list.segments(),
            [DpiSegment::Value(400), DpiSegment::Value(800), DpiSegment::Value(1600)]
        );
        assert_eq!(list.to_string(), "400, 800, 1600");
        assert!(list.contains(800) && !list.contains(1200));
    }

    #[test]
    fn rejects_malformed_lists() {
        let cases: [&[u8]; 5] = [
            &[0x00, 0x00],                         // empty
            &[0xE0, 0x32, 0x64, 0x00],             // step without a start
            &[0x00, 0x64, 0xE0, 0x32],             // step without an end
            &[0x00, 0x64, 0xE0, 0x00, 0x64, 0x00], // zero step
            &[0x64, 0x00, 0xE0, 0x32, 0x00, 0x64], // end below start
        ];
        for bytes in cases {
            assert!(DpiList::parse(bytes).is_err(), "{bytes:02X?}");
        }
    }

    #[test]
    fn reads_sensor_dpi() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x2201, 0x0B)
            .expect_call(0x0B, 0, &[], &[1])
            .expect_call(0x0B, 2, &[0], &[0x00, 0x06, 0x40, 0x03, 0x20]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.dpi_sensor_count().unwrap(), 1);
        assert_eq!(
            device.sensor_dpi(0).unwrap(),
            SensorDpi {
                current: 1600,
                default: Some(800)
            }
        );
    }

    #[test]
    fn sets_a_supported_dpi_and_reads_it_back() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x2201, 0x0B)
            .expect_call(0x0B, 1, &[0], &RANGE_REPLY)
            .expect_call(0x0B, 3, &[0x00, 0x03, 0x20], &[0x00, 0x03, 0x20])
            .expect_call(0x0B, 2, &[0], &[0x00, 0x03, 0x20, 0x06, 0x40]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.set_sensor_dpi(0, 800).unwrap().current, 800);
        device.transport.assert_script_done();
    }

    #[test]
    fn refuses_an_unsupported_dpi_without_sending_it() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x2201, 0x0B)
            .expect_call(0x0B, 1, &[0], &RANGE_REPLY);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let error = device.set_sensor_dpi(0, 825).unwrap_err();
        assert!(
            matches!(
                error,
                Error::UnsupportedDpi {
                    sensor: 0,
                    requested: 825,
                    ..
                }
            ),
            "{error}"
        );
        assert_eq!(
            device.transport.written.len(),
            2,
            "only the lookup and the list request"
        );
    }
}
