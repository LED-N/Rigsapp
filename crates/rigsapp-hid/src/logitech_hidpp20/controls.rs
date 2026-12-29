//! Reprogrammable controls (0x1B04): the buttons of an MX mouse, the special keys of a
//! keyboard. The device says which ones there are and what each may become.
//!
//! Two changes exist, both undone when the device is turned off:
//! - remapped, a control does the job of another one, by itself;
//! - diverted, it does nothing by itself any more: it tells the program that asked for it when
//!   it is pressed, and (raw XY) how the mouse moves meanwhile, which makes gestures. Windows'
//!   own input is not touched. The diversion that survives a power cut is never asked for: it
//!   would leave the button dead without Rigsapp.
//!
//! From the documentation of other projects (Solaar, OpenMouse): no such device was tried.

use super::error::Error;
use super::report::Message;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_COUNT: u8 = 0x0;
pub(crate) const GET_INFO: u8 = 0x1;
pub(crate) const GET_REPORTING: u8 = 0x2;
pub(crate) const SET_REPORTING: u8 = 0x3;

const FLAG_REPROGRAMMABLE: u8 = 0x10;
const FLAG_DIVERTABLE: u8 = 0x20;
const FLAG_VIRTUAL: u8 = 0x80;
const EXTRA_RAW_XY: u8 = 0x01;

const REPORTING_DIVERTED: u8 = 0x01;
const REPORTING_RAW_XY: u8 = 0x10;

/// Notifications of the feature, by their function.
const EVENT_BUTTONS: u8 = 0x0;
const EVENT_RAW_XY: u8 = 0x1;

/// One control of a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    /// Which control it is (0x0053: back), the same on every device.
    pub id: u16,
    /// What it does by itself.
    pub task: u16,
    /// What it does now: its own ID, or the one of the control it stands for.
    pub mapped_to: u16,
    /// The controls it may stand for, itself included; empty: none.
    pub targets: Vec<u16>,
    /// Its presses can go to Rigsapp.
    pub divertable: bool,
    /// So can the moves of the mouse while it is held.
    pub gestures: bool,
    pub diverted: bool,
}

/// What a diverted control tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlEvent {
    /// The diverted controls held now; empty: all released.
    Held(Vec<u16>),
    /// The mouse moved while a control was held, right and down positive.
    Moved { x: i16, y: i16 },
}

impl ControlEvent {
    /// Reads a notification of the feature, given its index on the device.
    pub fn decode(message: &Message, feature_index: u8) -> Option<Self> {
        if !message.is_notification() || message.feature_index() != feature_index {
            return None;
        }
        match message.function() {
            EVENT_BUTTONS => Some(Self::Held(
                (0..4)
                    .map(|place| message.u16_at(2 * place))
                    .take_while(|&control| control != 0)
                    .collect(),
            )),
            EVENT_RAW_XY => {
                let signed = |at: usize| i16::from_be_bytes(message.u16_at(at).to_be_bytes());
                Some(Self::Moved {
                    x: signed(0),
                    y: signed(2),
                })
            }
            _ => None,
        }
    }
}

struct Info {
    id: u16,
    task: u16,
    flags: u8,
    group: u8,
    accepts: u8,
    extra: u8,
}

impl<T: Transport> Hidpp20Device<T> {
    /// The controls the user can press, with what each may become.
    pub fn controls(&mut self) -> Result<Vec<Control>, Error> {
        let count = self.call(feature::CONTROLS, GET_COUNT, &[])?.params()[0];
        let mut known = Vec::with_capacity(count.into());
        for index in 0..count {
            let reply = self.call(feature::CONTROLS, GET_INFO, &[index])?;
            let params = reply.params();
            known.push(Info {
                id: reply.u16_at(0),
                task: reply.u16_at(2),
                flags: params[4],
                group: params[6],
                accepts: params[7],
                extra: params[8],
            });
        }
        let mut controls = Vec::new();
        for info in known.iter().filter(|info| info.flags & FLAG_VIRTUAL == 0) {
            let (mapped_to, reporting) = self.control_reporting(info.id)?;
            let mut targets: Vec<u16> = Vec::new();
            if info.flags & FLAG_REPROGRAMMABLE != 0 && info.accepts != 0 {
                targets.push(info.id);
                targets.extend(
                    known
                        .iter()
                        .filter(|other| other.id != info.id && (1..=8).contains(&other.group))
                        .filter(|other| info.accepts & (1 << (other.group - 1)) != 0)
                        .map(|other| other.id),
                );
            }
            controls.push(Control {
                id: info.id,
                task: info.task,
                mapped_to,
                targets,
                divertable: info.flags & FLAG_DIVERTABLE != 0,
                gestures: info.extra & EXTRA_RAW_XY != 0,
                diverted: reporting & REPORTING_DIVERTED != 0,
            });
        }
        Ok(controls)
    }

    /// What a control stands for, and its reporting flags.
    fn control_reporting(&mut self, control: u16) -> Result<(u16, u8), Error> {
        let reply = self.call(feature::CONTROLS, GET_REPORTING, &control.to_be_bytes())?;
        if reply.u16_at(0) != control {
            return Err(Error::Malformed("the control reply is for another control"));
        }
        let mapped = reply.u16_at(3);
        Ok((if mapped == 0 { control } else { mapped }, reply.params()[2]))
    }

    /// Makes `control` do the job of `target` (its own ID: its own job again).
    pub fn remap_control(&mut self, control: u16, target: u16) -> Result<(), Error> {
        let known = self.controls()?;
        let allowed = known
            .iter()
            .any(|known| known.id == control && known.targets.contains(&target));
        if !allowed {
            return Err(Error::Refused(format!(
                "control 0x{control:04X} cannot do the job of 0x{target:04X}"
            )));
        }
        let ([high, low], [to_high, to_low]) = (control.to_be_bytes(), target.to_be_bytes());
        self.call(feature::CONTROLS, SET_REPORTING, &[high, low, 0, to_high, to_low])?;
        if self.control_reporting(control)?.0 != target {
            return Err(Error::Malformed("the control does not do the job asked for"));
        }
        Ok(())
    }

    /// Sends the presses of `control` to this program (`moves`: and the moves of the mouse while
    /// it is held), or gives the control back.
    pub fn divert_control(&mut self, control: u16, on: bool, moves: bool) -> Result<(), Error> {
        // Each flag comes with a second bit, just above it, that says it changes.
        let flag = |flag: u8, on: bool| (flag << 1) | if on { flag } else { 0 };
        let flags = flag(REPORTING_DIVERTED, on) | flag(REPORTING_RAW_XY, on && moves);
        let [high, low] = control.to_be_bytes();
        self.call(feature::CONTROLS, SET_REPORTING, &[high, low, flags, 0, 0])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport, long};

    /// Left click (changes to nothing), back and the gesture button, then a virtual control.
    fn script(fake: &mut FakeTransport) {
        fake.expect_call(4, 0, &[], &[4])
            .expect_call(4, 1, &[0], &[0, 0x50, 0, 0x38, 0x01, 0, 1, 0, 0x04])
            .expect_call(4, 1, &[1], &[0, 0x53, 0, 0x3C, 0x31, 0, 2, 0x03, 0x05])
            .expect_call(4, 1, &[2], &[0, 0xC3, 0, 0x9C, 0x31, 0, 3, 0x07, 0x05])
            .expect_call(4, 1, &[3], &[0, 0xD7, 0, 0xB4, 0xA0, 0, 0, 0, 0x03]);
    }

    fn reporting(fake: &mut FakeTransport, back: &[u8]) {
        fake.expect_call(4, 2, &[0, 0x50], &[0, 0x50, 0, 0, 0])
            .expect_call(4, 2, &[0, 0x53], back)
            .expect_call(4, 2, &[0, 0xC3], &[0, 0xC3, 0x01, 0, 0]);
    }

    #[test]
    fn lists_the_controls_and_what_each_may_become() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x1B04, 4);
        script(&mut fake);
        reporting(&mut fake, &[0, 0x53, 0, 0, 0xC3]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let controls = device.controls().unwrap();
        device.transport.assert_script_done();
        assert_eq!(controls.len(), 3, "the virtual control has no button");
        assert!(controls[0].targets.is_empty(), "the left click stays");
        assert_eq!(controls[1].targets, [0x53, 0x50]);
        assert_eq!(controls[1].mapped_to, 0xC3);
        assert_eq!(controls[2].targets, [0xC3, 0x50, 0x53]);
        assert!(controls[2].diverted && controls[2].gestures && controls[2].divertable);
    }

    #[test]
    fn remaps_what_the_device_allows_only() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x1B04, 4);
        for _ in 0..2 {
            script(&mut fake);
            reporting(&mut fake, &[0, 0x53, 0, 0, 0]);
        }
        fake.expect_call(4, 3, &[0, 0x53, 0, 0, 0x50], &[])
            .expect_call(4, 2, &[0, 0x53], &[0, 0x53, 0, 0, 0x50])
            .expect_call(4, 3, &[0, 0xC3, 0x33, 0, 0], &[])
            .expect_call(4, 3, &[0, 0xC3, 0x22, 0, 0], &[]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert!(matches!(device.remap_control(0x50, 0x53), Err(Error::Refused(_))));
        device.remap_control(0x53, 0x50).unwrap();
        device.divert_control(0xC3, true, true).unwrap();
        device.divert_control(0xC3, false, true).unwrap();
        device.transport.assert_script_done();
    }

    #[test]
    fn reads_what_a_diverted_control_tells() {
        let read = |bytes: Vec<u8>| ControlEvent::decode(&Message::decode(&bytes).unwrap(), 4);
        assert_eq!(read(long(4, 0x00, &[0, 0xC3])), Some(ControlEvent::Held(vec![0xC3])));
        assert_eq!(read(long(4, 0x00, &[])), Some(ControlEvent::Held(Vec::new())));
        assert_eq!(
            read(long(4, 0x10, &[0xFF, 0xF6, 0x00, 0x05])),
            Some(ControlEvent::Moved { x: -10, y: 5 })
        );
        assert_eq!(read(long(5, 0x00, &[0, 0xC3])), None);
    }
}
