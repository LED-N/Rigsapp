//! Manual mapping for Windows raw game controllers. Index zero is unassigned.
//! A negative axis reverses that channel. Input collection is opt-in and starts
//! in a monitor-only mode without creating a virtual device or sending keys.
use serde::{Deserialize, Serialize};

pub const BUTTONS: usize = 128;
pub const AXES: usize = 32;
pub const HATS: usize = 8;
pub const DEVICES: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Layout {
    pub device: String,
    pub output: bool,
    pub buttons: [u8; 15],
    pub axes: [i8; 6],
    pub triggers: [u8; 2],
    pub hat: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub key: String,
    pub name: String,
    pub buttons: u8,
    pub axes: u8,
    pub hats: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub devices: Vec<Device>,
    pub selected: String,
    pub pressed: Vec<u8>,
    pub axes: Vec<u16>,
    pub hats: Vec<u8>,
}

impl Layout {
    pub(super) fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub fn compatible(&self, device: &Device) -> bool {
        self.device == device.key
            && !self.device.is_empty()
            && self.buttons.iter().chain(&self.triggers).all(|n| *n <= device.buttons)
            && self.axes.iter().all(|a| a.unsigned_abs() <= device.axes)
            && self.hat <= device.hats
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if (!self.device.is_empty() && (self.device.len() != 32 || !self.device.bytes().all(|b| b.is_ascii_hexdigit())))
            || self.axes.iter().any(|a| usize::from(a.unsigned_abs()) > AXES)
            || self
                .buttons
                .iter()
                .chain(&self.triggers)
                .any(|b| usize::from(*b) > BUTTONS)
            || usize::from(self.hat) > HATS
        {
            return Err("invalid generic gamepad mapping");
        }
        if self.output
            && (self.device.is_empty()
                || (self.axes == [0; 6] && self.buttons == [0; 15] && self.triggers == [0; 2] && self.hat == 0))
        {
            return Err("select and map a physical gamepad before enabling output");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_implicit_output_invalid_axes_and_replaced_controllers() {
        let mut layout = Layout {
            output: true,
            ..Default::default()
        };
        assert!(layout.validate().is_err());
        layout.device = "a".repeat(32);
        layout.axes[0] = i8::MIN;
        assert!(layout.validate().is_err());
        layout.axes[0] = -3;
        assert!(layout.validate().is_ok());
        let mut d = Device {
            key: layout.device.clone(),
            axes: 3,
            ..Default::default()
        };
        assert!(layout.compatible(&d));
        d.axes = 2;
        assert!(!layout.compatible(&d));
        d.key = "b".repeat(32);
        d.axes = 3;
        assert!(!layout.compatible(&d));
    }
}
