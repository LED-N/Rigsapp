//! Extended adjustable report rate (0x8061): up to 8000 Hz, each connection with its own rates.
//!
//! From the documentation of other projects (Solaar, OpenMouse): no such mouse was tried.

use super::error::Error;
use super::onboard::{Link, rate_from_index, rate_to_index};
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_RATE_LIST: u8 = 0x1;
pub(crate) const GET_RATE: u8 = 0x2;
pub(crate) const SET_RATE: u8 = 0x3;

/// The rates of a mask (bit n: the rate of index n), slowest first.
fn rates_of(mask: u16) -> Vec<u16> {
    (0..=6)
        .filter(|index| mask & (1 << index) != 0)
        .filter_map(rate_from_index)
        .collect()
}

impl<T: Transport> Hidpp20Device<T> {
    /// The rates the mouse accepts over `link`, in Hz, slowest first.
    pub fn report_rates_hz(&mut self, link: Link) -> Result<Vec<u16>, Error> {
        let connection = match link {
            Link::Wired => 0,
            Link::Wireless => 1,
        };
        let reply = self.call(feature::EXTENDED_REPORT_RATE, GET_RATE_LIST, &[connection])?;
        Ok(rates_of(reply.u16_at(0)))
    }

    /// The rate used now, in Hz.
    pub fn live_report_rate_hz(&mut self) -> Result<Option<u16>, Error> {
        let reply = self.call(feature::EXTENDED_REPORT_RATE, GET_RATE, &[])?;
        Ok(rate_from_index(reply.params()[0]))
    }

    /// Changes the live rate. A mouse on its onboard profiles refuses it.
    pub(super) fn set_live_report_rate_hz(&mut self, hertz: u16) -> Result<(), Error> {
        let index = rate_to_index(hertz).ok_or_else(|| Error::Refused(format!("{hertz} Hz is not a report rate")))?;
        self.call(feature::EXTENDED_REPORT_RATE, SET_RATE, &[index])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    #[test]
    fn reads_the_rates_of_each_connection() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8061, 0x08)
            .expect_call(0x08, 1, &[1], &[0x00, 0x7F])
            .expect_call(0x08, 1, &[0], &[0x00, 0x0F])
            .expect_call(0x08, 2, &[], &[0x04]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(
            device.report_rates_hz(Link::Wireless).unwrap(),
            [125, 250, 500, 1000, 2000, 4000, 8000]
        );
        assert_eq!(device.report_rates_hz(Link::Wired).unwrap(), [125, 250, 500, 1000]);
        assert_eq!(device.live_report_rate_hz().unwrap(), Some(2000));
        device.transport.assert_script_done();
    }
}
