//! The wheel under the thumb of an MX mouse (0x2150), when it does something else than scroll
//! sideways: it then tells the program how it turns, and does nothing by itself, until it is
//! given back or the mouse is turned off. (Its direction is one of the [options](super::options).)
//!
//! From the documentation of other projects (Solaar, OpenMouse): no such mouse was tried.

use super::error::Error;
use super::options::mouse::{THUMB_WHEEL_GET, THUMB_WHEEL_INFO, THUMB_WHEEL_SET};
use super::report::Message;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

const EVENT_TURNED: u8 = 0x0;

/// How far a turn goes, given the feature's index on the device: above 0, to the front.
pub fn thumb_wheel_turn(message: &Message, feature_index: u8) -> Option<i16> {
    (message.is_notification() && message.feature_index() == feature_index && message.function() == EVENT_TURNED)
        .then(|| i16::from_be_bytes(message.u16_at(0).to_be_bytes()))
}

impl<T: Transport> Hidpp20Device<T> {
    /// How much a turn of one notch counts once the wheel is diverted; `None`: no such wheel.
    pub fn thumb_wheel_notch(&mut self) -> Result<Option<u16>, Error> {
        if self.feature_index(feature::THUMB_WHEEL)?.is_none() {
            return Ok(None);
        }
        // Counts in a whole turn, by itself and diverted.
        let info = self.call(feature::THUMB_WHEEL, THUMB_WHEEL_INFO, &[])?;
        let (own, diverted) = (info.u16_at(0), info.u16_at(2));
        Ok((diverted != 0).then(|| (diverted / own.max(1)).max(1)))
    }

    /// Has the wheel tell its turns instead of scrolling, or scroll again.
    pub fn divert_thumb_wheel(&mut self, on: bool) -> Result<(), Error> {
        let now = *self.call(feature::THUMB_WHEEL, THUMB_WHEEL_GET, &[])?.params();
        if (now[0] & 1 != 0) != on {
            self.call(feature::THUMB_WHEEL, THUMB_WHEEL_SET, &[u8::from(on), now[1]])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::SimulatedLogitech;

    #[test]
    fn a_diverted_wheel_keeps_its_direction_and_its_direction_keeps_it_diverted() {
        let mut mouse = Hidpp20Device::new(SimulatedLogitech::mx_master_4(), 0xFF);
        assert_eq!(mouse.thumb_wheel_notch().unwrap(), Some(6));
        mouse.set_option("thumb-wheel-invert", 1.into()).unwrap();
        mouse.divert_thumb_wheel(true).unwrap();
        assert_eq!(mouse.transport().answer_of(0x2150, 1), [1, 1]);
        mouse.set_option("thumb-wheel-invert", 0.into()).unwrap();
        assert_eq!(mouse.transport().answer_of(0x2150, 1), [1, 0]);
        mouse.divert_thumb_wheel(false).unwrap();
        assert_eq!(mouse.transport().answer_of(0x2150, 1), [0, 0]);

        let mut keyboard = Hidpp20Device::new(SimulatedLogitech::mx_keys(), 0xFF);
        assert_eq!(keyboard.thumb_wheel_notch().unwrap(), None);
    }

    #[test]
    fn a_turn_is_signed() {
        let report = |bytes: [u8; 2]| {
            let mut report = vec![0x11, 1, 9, 0x00, bytes[0], bytes[1]];
            report.resize(20, 0);
            Message::decode(&report).unwrap()
        };
        assert_eq!(thumb_wheel_turn(&report([0xFF, 0xFA]), 9), Some(-6));
        assert_eq!(thumb_wheel_turn(&report([0, 6]), 9), Some(6));
        assert_eq!(thumb_wheel_turn(&report([0, 6]), 8), None);
    }
}
