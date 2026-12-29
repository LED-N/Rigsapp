//! Extended adjustable DPI (0x2202): newer mice have it instead of 0x2201, with a DPI for each
//! direction and a lift-off distance. Live values only, as in `adjustable_dpi`, whose methods
//! come here by themselves on such a mouse.
//!
//! From the documentation of other projects (Solaar, OpenMouse): no such mouse was tried.

use super::adjustable_dpi::{DpiList, SensorDpi};
use super::error::Error;
use super::onboard::LiftOff;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_SENSOR_COUNT: u8 = 0x0;
pub(crate) const GET_CAPABILITIES: u8 = 0x1;
pub(crate) const GET_DPI_RANGES: u8 = 0x2;
pub(crate) const GET_DPI: u8 = 0x5;
pub(crate) const SET_DPI: u8 = 0x6;

/// Pages of a DPI list, at most: a mouse whose list never ends is not asked for ever.
const MAX_PAGES: u8 = 16;

/// What the sensor can do beyond one DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtendedDpiCapabilities {
    /// A DPI of its own for vertical moves.
    pub vertical: bool,
    pub lift_off: bool,
}

/// The sensor's live values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtendedDpi {
    pub x: u16,
    pub default_x: u16,
    /// 0 without [`ExtendedDpiCapabilities::vertical`].
    pub y: u16,
    /// `None`: the mouse does not set it, or does not say.
    pub lift_off: Option<LiftOff>,
}

impl<T: Transport> Hidpp20Device<T> {
    pub(super) fn extended_dpi_sensor_count(&mut self) -> Result<u8, Error> {
        Ok(self
            .call(feature::EXTENDED_ADJUSTABLE_DPI, GET_SENSOR_COUNT, &[])?
            .params()[0])
    }

    pub fn extended_dpi_capabilities(&mut self, sensor: u8) -> Result<ExtendedDpiCapabilities, Error> {
        let reply = self.call(feature::EXTENDED_ADJUSTABLE_DPI, GET_CAPABILITIES, &[sensor])?;
        let flags = reply.params()[2];
        Ok(ExtendedDpiCapabilities {
            vertical: flags & 0x01 != 0,
            lift_off: flags & 0x02 != 0,
        })
    }

    /// The values accepted in one direction (0 horizontal, 1 vertical).
    pub fn extended_dpi_list(&mut self, sensor: u8, axis: u8) -> Result<DpiList, Error> {
        let mut bytes = Vec::new();
        for page in 0..MAX_PAGES {
            let reply = self.call(feature::EXTENDED_ADJUSTABLE_DPI, GET_DPI_RANGES, &[sensor, axis, page])?;
            let values = &reply.params()[3..];
            // The list goes on over pages, cut anywhere, also inside a value: a 0 ends it.
            bytes.extend_from_slice(values);
            if bytes.chunks_exact(2).any(|pair| pair == [0, 0]) {
                break;
            }
        }
        DpiList::parse(&bytes)
    }

    pub fn extended_dpi(&mut self, sensor: u8) -> Result<ExtendedDpi, Error> {
        let reply = self.call(feature::EXTENDED_ADJUSTABLE_DPI, GET_DPI, &[sensor])?;
        let or_default = |value: u16, default: u16| if value == 0 { default } else { value };
        let default_x = reply.u16_at(3);
        Ok(ExtendedDpi {
            x: or_default(reply.u16_at(1), default_x),
            default_x,
            y: or_default(reply.u16_at(5), reply.u16_at(7)),
            lift_off: LiftOff::from_wire(reply.params()[9]),
        })
    }

    pub(super) fn extended_sensor_dpi(&mut self, sensor: u8) -> Result<SensorDpi, Error> {
        let dpi = self.extended_dpi(sensor)?;
        Ok(SensorDpi {
            current: dpi.x,
            default: (dpi.default_x != 0).then_some(dpi.default_x),
        })
    }

    /// Sets the live DPI (`y`: vertical, ignored where the mouse has one DPI for both) and
    /// lift-off distance (`None`: as it is). The values are not checked here.
    pub fn set_extended_dpi(&mut self, sensor: u8, x: u16, y: u16, lift_off: Option<LiftOff>) -> Result<(), Error> {
        let can = self.extended_dpi_capabilities(sensor)?;
        let kept = self
            .call(feature::EXTENDED_ADJUSTABLE_DPI, GET_DPI, &[sensor])?
            .params()[9];
        let y = if can.vertical { y } else { 0 };
        let lift_off = match lift_off {
            Some(distance) if can.lift_off => distance.to_wire(),
            _ => kept,
        };
        let ([x_high, x_low], [y_high, y_low]) = (x.to_be_bytes(), y.to_be_bytes());
        self.call(
            feature::EXTENDED_ADJUSTABLE_DPI,
            SET_DPI,
            &[sensor, x_high, x_low, y_high, y_low, lift_off],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    #[test]
    fn a_mouse_with_the_new_feature_answers_the_same_questions() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x2201, 0)
            .expect_feature_lookup(0x2202, 0x09)
            // 100 to 200 by 1, to 1000 by 5, to 44000 by 50: 7 values over two pages.
            .expect_call(
                0x09,
                2,
                &[0, 0, 0],
                &[
                    0, 0, 0, 0x00, 0x64, 0xE0, 0x01, 0x00, 0xC8, 0xE0, 0x05, 0x03, 0xE8, 0xE0, 0x32, 0xAB,
                ],
            )
            .expect_call(0x09, 2, &[0, 0, 1], &[0, 0, 1, 0xE0, 0x00, 0x00]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let list = device.dpi_list(0).unwrap();
        assert!(list.contains(101) && list.contains(205) && list.contains(44000));
        assert!(!list.contains(201) && !list.contains(1025));
        assert_eq!(
            (list.nearest(203), list.nearest(1026), list.nearest(60000)),
            (205, 1050, 44000)
        );

        // A live DPI: both directions, the lift-off distance as it was.
        let live = [0, 0x03, 0x20, 0x06, 0x40, 0x03, 0x20, 0x06, 0x40, 0x02];
        device
            .transport
            .expect_call(0x09, 2, &[0, 0, 0], &[0, 0, 0, 0x00, 0x64, 0xE0, 0x32, 0xAB, 0xE0])
            .expect_call(0x09, 1, &[0], &[0, 0, 0x03])
            .expect_call(0x09, 5, &[0], &live)
            .expect_call(0x09, 6, &[0, 0x04, 0xB0, 0x04, 0xB0, 0x02], &[])
            .expect_call(
                0x09,
                5,
                &[0],
                &[0, 0x04, 0xB0, 0x06, 0x40, 0x04, 0xB0, 0x06, 0x40, 0x02],
            );
        assert_eq!(
            device.set_sensor_dpi(0, 1200).unwrap(),
            SensorDpi {
                current: 1200,
                default: Some(1600)
            }
        );
        device.transport.assert_script_done();
    }
}
