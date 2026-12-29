//! LED control (0x1300): the device's simple indicator LEDs (DPI, profile, battery…).
//!
//! Diagnostic, read-only. `setSWControl` would hand these LEDs to software, and the firmware
//! would stop showing DPI or profile changes on them: it is not in the allow-list.

use std::fmt;

use super::error::Error;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_COUNT: u8 = 0x0;
pub(crate) const GET_INFO: u8 = 0x1;
pub(crate) const GET_SW_CONTROL: u8 = 0x2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndicatorKind {
    Battery,
    Dpi,
    Profile,
    Logo,
    Cosmetic,
    Other(u8),
}

impl From<u8> for IndicatorKind {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Battery,
            2 => Self::Dpi,
            3 => Self::Profile,
            4 => Self::Logo,
            5 => Self::Cosmetic,
            other => Self::Other(other),
        }
    }
}

impl fmt::Display for IndicatorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Battery => f.write_str("battery"),
            Self::Dpi => f.write_str("DPI"),
            Self::Profile => f.write_str("profile"),
            Self::Logo => f.write_str("logo"),
            Self::Cosmetic => f.write_str("cosmetic"),
            Self::Other(value) => write!(f, "type {value}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndicatorInfo {
    pub index: u8,
    pub kind: IndicatorKind,
    /// Physical LEDs behind this logical LED.
    pub physical_count: u8,
    /// Supported modes: 0x01 off, 0x02 on, 0x04 blink, 0x08 travel, 0x10 ramp up,
    /// 0x20 ramp down, 0x40 heartbeat, 0x80 breathing.
    pub modes: u16,
}

impl<T: Transport> Hidpp20Device<T> {
    pub fn indicator_count(&mut self) -> Result<u8, Error> {
        Ok(self.call(feature::LED_CONTROL, GET_COUNT, &[])?.params()[0])
    }

    pub fn indicator_info(&mut self, index: u8) -> Result<IndicatorInfo, Error> {
        let reply = self.call(feature::LED_CONTROL, GET_INFO, &[index])?;
        let params = reply.params();
        Ok(IndicatorInfo {
            index,
            kind: params[1].into(),
            physical_count: params[2],
            modes: reply.u16_at(3),
        })
    }

    /// Whether software (rather than the firmware) currently drives the indicator LEDs.
    pub fn indicators_under_software_control(&mut self) -> Result<bool, Error> {
        Ok(self.call(feature::LED_CONTROL, GET_SW_CONTROL, &[])?.params()[0] != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    #[test]
    fn reads_indicators() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x1300, 0x05)
            .expect_call(0x05, 0, &[], &[0x01])
            .expect_call(0x05, 1, &[0x00], &[0x00, 0x02, 0x03, 0x00, 0x03])
            .expect_call(0x05, 2, &[], &[0x00]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.indicator_count().unwrap(), 1);
        let info = device.indicator_info(0).unwrap();
        assert_eq!(
            (info.kind, info.physical_count, info.modes),
            (IndicatorKind::Dpi, 3, 0x0003)
        );
        assert!(!device.indicators_under_software_control().unwrap());
    }
}
