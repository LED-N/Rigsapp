//! Analog buttons (0x1B0C): the main buttons of a PRO X2 SUPERSTRIKE measure how far they are
//! pressed. Only what they accept is read here: their settings are in the onboard profile.
//!
//! From the documentation of other projects (Solaar, OpenMouse): no such mouse was tried.

use super::error::Error;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_CAPABILITIES: u8 = 0x0;

/// The highest step of each setting; the click point and the rapid trigger start at 1, the
/// strength of the click at 0 (not felt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalogLimits {
    pub click_point: u8,
    pub rapid_trigger: u8,
    pub haptics: u8,
}

impl<T: Transport> Hidpp20Device<T> {
    pub fn analog_limits(&mut self) -> Result<AnalogLimits, Error> {
        let reply = self.call(feature::ANALOG_BUTTONS, GET_CAPABILITIES, &[])?;
        let step = |at: usize, usual: u8| match reply.params()[at] >> 2 {
            0 => usual,
            steps => steps,
        };
        Ok(AnalogLimits {
            click_point: step(2, 10),
            rapid_trigger: step(3, 5),
            haptics: step(4, 5),
        })
    }
}
