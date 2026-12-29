//! Adjustable report rate (0x8060): how often the mouse reports to the computer.
//!
//! Rates are expressed as an interval in milliseconds: 1 ms = 1000 Hz, 8 ms = 125 Hz.

use std::fmt;

use super::error::Error;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_REPORT_RATE_LIST: u8 = 0x0;
pub(crate) const GET_REPORT_RATE: u8 = 0x1;
pub(crate) const SET_REPORT_RATE: u8 = 0x2;

/// Report intervals a device supports: bit `n` set means `n + 1` ms is supported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportIntervals(pub u8);

impl ReportIntervals {
    pub fn contains(self, interval_ms: u8) -> bool {
        (1..=8).contains(&interval_ms) && self.0 & (1 << (interval_ms - 1)) != 0
    }

    /// Supported intervals, shortest (fastest) first.
    pub fn iter(self) -> impl Iterator<Item = u8> {
        (1..=8).filter(move |&interval| self.contains(interval))
    }
}

impl fmt::Display for ReportIntervals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rates: Vec<String> = self.iter().map(format_rate).collect();
        f.write_str(&rates.join(", "))
    }
}

/// `1` → "1000 Hz"; intervals that do not divide 1000 are shown with one decimal.
pub fn format_rate(interval_ms: u8) -> String {
    match interval_ms {
        0 => "0 ms (invalid)".to_owned(),
        ms if 1000 % u32::from(ms) == 0 => format!("{} Hz", 1000 / u32::from(ms)),
        ms => format!("{:.1} Hz", 1000.0 / f64::from(ms)),
    }
}

impl<T: Transport> Hidpp20Device<T> {
    pub fn report_intervals(&mut self) -> Result<ReportIntervals, Error> {
        Ok(ReportIntervals(
            self.call(feature::ADJUSTABLE_REPORT_RATE, GET_REPORT_RATE_LIST, &[])?
                .params()[0],
        ))
    }

    /// Current report interval, in ms.
    pub fn report_interval_ms(&mut self) -> Result<u8, Error> {
        Ok(self
            .call(feature::ADJUSTABLE_REPORT_RATE, GET_REPORT_RATE, &[])?
            .params()[0])
    }

    /// Changes the live report interval (RAM only) and returns the interval read back.
    /// An interval outside the device's list is refused before anything is sent.
    pub fn set_report_interval_ms(&mut self, interval_ms: u8) -> Result<u8, Error> {
        let supported = self.report_intervals()?;
        if !supported.contains(interval_ms) {
            return Err(Error::Refused(format!(
                "{} is not a supported report rate (supported: {supported})",
                format_rate(interval_ms)
            )));
        }
        self.call(feature::ADJUSTABLE_REPORT_RATE, SET_REPORT_RATE, &[interval_ms])?;
        self.report_interval_ms()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    #[test]
    fn decodes_the_supported_intervals() {
        let intervals = ReportIntervals(0x8B); // 1, 2, 4 and 8 ms
        assert_eq!(intervals.iter().collect::<Vec<_>>(), [1, 2, 4, 8]);
        assert!(intervals.contains(4) && !intervals.contains(3) && !intervals.contains(0));
        assert!(!intervals.contains(9));
        assert_eq!(intervals.to_string(), "1000 Hz, 500 Hz, 250 Hz, 125 Hz");
        assert_eq!(format_rate(3), "333.3 Hz");
    }

    #[test]
    fn reads_the_report_rate() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8060, 0x0B)
            .expect_call(0x0B, 0, &[], &[0x8B])
            .expect_call(0x0B, 1, &[], &[0x01]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.report_intervals().unwrap(), ReportIntervals(0x8B));
        assert_eq!(device.report_interval_ms().unwrap(), 1);
        device.transport.assert_script_done();
    }

    #[test]
    fn sets_a_supported_rate_and_reads_it_back() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8060, 0x0B)
            .expect_call(0x0B, 0, &[], &[0x8B])
            .expect_call(0x0B, 2, &[0x02], &[])
            .expect_call(0x0B, 1, &[], &[0x02]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.set_report_interval_ms(2).unwrap(), 2);
        device.transport.assert_script_done();
    }

    #[test]
    fn refuses_an_unsupported_rate_without_sending_it() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8060, 0x0B)
            .expect_call(0x0B, 0, &[], &[0x8B]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert!(matches!(device.set_report_interval_ms(3), Err(Error::Refused(_))));
        assert_eq!(
            device.transport.written.len(),
            2,
            "only the lookup and the list request"
        );
    }
}
