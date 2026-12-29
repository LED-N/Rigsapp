//! Device Name and Type (0x0005).

use std::fmt;

use super::error::Error;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_NAME_LENGTH: u8 = 0x0;
pub(crate) const GET_NAME: u8 = 0x1;
pub(crate) const GET_TYPE: u8 = 0x2;

/// Kind of device, as reported by the device itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    Keyboard,
    RemoteControl,
    Numpad,
    Mouse,
    Touchpad,
    Trackball,
    Presenter,
    Receiver,
    Headset,
    /// No Logitech device says so: those of other makers.
    Microphone,
    Gamepad,
    Other(u8),
}

impl From<u8> for DeviceType {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Keyboard,
            1 => Self::RemoteControl,
            2 => Self::Numpad,
            3 => Self::Mouse,
            4 => Self::Touchpad,
            5 => Self::Trackball,
            6 => Self::Presenter,
            7 => Self::Receiver,
            8 => Self::Headset,
            other => Self::Other(other),
        }
    }
}

impl fmt::Display for DeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keyboard => f.write_str("keyboard"),
            Self::RemoteControl => f.write_str("remote control"),
            Self::Numpad => f.write_str("numpad"),
            Self::Mouse => f.write_str("mouse"),
            Self::Touchpad => f.write_str("touchpad"),
            Self::Trackball => f.write_str("trackball"),
            Self::Presenter => f.write_str("presenter"),
            Self::Receiver => f.write_str("receiver"),
            Self::Headset => f.write_str("headset"),
            Self::Microphone => f.write_str("microphone"),
            Self::Gamepad => f.write_str("gamepad"),
            Self::Other(value) => write!(f, "type {value}"),
        }
    }
}

impl<T: Transport> Hidpp20Device<T> {
    /// Marketing name stored in the device, read chunk by chunk.
    pub fn device_name(&mut self) -> Result<String, Error> {
        let length = usize::from(self.call(feature::DEVICE_NAME, GET_NAME_LENGTH, &[])?.params()[0]);
        let mut name = Vec::with_capacity(length);
        while name.len() < length {
            // `length` comes from a u8, so the offset always fits in one.
            let offset = name.len() as u8;
            let reply = self.call(feature::DEVICE_NAME, GET_NAME, &[offset])?;
            // 16 characters per long reply, 3 per short one.
            let chunk = reply.payload();
            let take = chunk.len().min(length - name.len());
            name.extend_from_slice(&chunk[..take]);
        }
        let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
        Ok(String::from_utf8_lossy(&name[..end]).into_owned())
    }

    pub fn device_type(&mut self) -> Result<DeviceType, Error> {
        Ok(self.call(feature::DEVICE_NAME, GET_TYPE, &[])?.params()[0].into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport};

    #[test]
    fn reads_a_name_spanning_several_replies() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x0005, 0x02)
            .expect_call(0x02, 0, &[], &[22])
            .expect_call(0x02, 1, &[0], b"G502 HERO Gaming")
            .expect_call(0x02, 1, &[16], b" Mouse")
            .expect_call(0x02, 2, &[], &[3]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.device_name().unwrap(), "G502 HERO Gaming Mouse");
        assert_eq!(device.device_type().unwrap(), DeviceType::Mouse);
        device.transport.assert_script_done();
    }
}
