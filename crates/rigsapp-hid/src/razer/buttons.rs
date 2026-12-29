//! What each button, or key, does: the device does it alone, whatever program runs, but only
//! until it is turned off.
//!
//! A control has one number here: the button's own (Razer's), or the key's (see
//! [`keys`](super::keys)), after [`BUTTONS`], [`HYPERSHIFT`] or [`KEYS`]. The second layer,
//! Hypershift, is what the buttons do while one of them, chosen for that, is held.

use super::{Answer, KEPT, Razer, WORKING};
use crate::logitech_hidpp20::{DeviceType, Error};
use crate::transport::Transport;

pub const BUTTONS: u16 = 0x5000;
/// The same buttons while the Hypershift one is held.
pub const HYPERSHIFT: u16 = 0x6000;
pub const KEYS: u16 = 0x7000;

const SET_BUTTON: u8 = 0x0C;
const GET_BUTTON: u8 = 0x8C;
const SET_KEY: u8 = 0x0D;
const GET_KEY: u8 = 0x8D;
const SIZE: u8 = 0x0A;
const DATA: usize = 5;
/// Viper V3 Pro: it ignores a new job sent with its usual transaction id.
const VIPER_V3_PRO: [u16; 2] = [0x00C0, 0x00C1];
const THEIR_TRANSACTION: u8 = 0x10;

const LEFT_CLICK: u8 = 1;

/// A job for a button or a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remap {
    Key {
        /// HID usage; 0: the modifiers alone.
        usage: u8,
        modifiers: u8,
    },
    /// A usage of the HID consumer page.
    Media(u16),
    /// A button of a plain mouse: 1 left, 2 right, 3 middle, 4 back, 5 forward.
    Mouse(u8),
    Special(Special),
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Hypershift,
    DpiUp,
    DpiDown,
    DpiCycle,
    /// While held.
    Sniper(u16),
    WheelMode,
    TiltLeft,
    TiltRight,
}

impl Remap {
    /// The kind, then its data.
    fn encode(self) -> (u8, Vec<u8>) {
        match self {
            Self::Nothing => (0x00, Vec::new()),
            Self::Mouse(button) => (0x01, vec![button]),
            Self::Special(Special::TiltLeft) => (0x01, vec![0x68]),
            Self::Special(Special::TiltRight) => (0x01, vec![0x69]),
            Self::Key { usage, modifiers } => (0x02, vec![modifiers, usage]),
            Self::Special(Special::DpiUp) => (0x06, vec![1]),
            Self::Special(Special::DpiDown) => (0x06, vec![2]),
            Self::Special(Special::DpiCycle) => (0x06, vec![6]),
            Self::Special(Special::Sniper(dpi)) => {
                let [high, low] = dpi.to_be_bytes();
                (0x06, vec![5, high, low, high, low])
            }
            Self::Media(usage) => (0x0A, usage.to_be_bytes().to_vec()),
            Self::Special(Special::Hypershift) => (0x0C, vec![1]),
            Self::Special(Special::WheelMode) => (0x12, vec![1]),
        }
    }
}

/// Where a control is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    id: u8,
    layer: u8,
    is_key: bool,
}

impl<T: Transport> Razer<T> {
    /// The controls that can have another job, in the order they are shown.
    pub fn remappable(&mut self) -> Result<Vec<u16>, Error> {
        let model = self.model;
        if model.kind == DeviceType::Keyboard {
            let Some(layout) = model.layout else {
                return Ok(Vec::new());
            };
            let keys: Vec<(u8, u8)> = layout.keys().collect();
            // One is asked for all: those that answer have the same table.
            let answered = match keys.first() {
                Some(&(_, id)) => self
                    .job(
                        Place {
                            id,
                            layer: 0,
                            is_key: true,
                        },
                        KEPT,
                    )?
                    .is_some(),
                None => false,
            };
            let keys = keys.into_iter().filter(|_| answered);
            return Ok(keys.map(|(key, _)| KEYS + u16::from(key)).collect());
        }
        let mut controls = Vec::new();
        for &button in model.buttons.iter().filter(|&&button| button != LEFT_CLICK) {
            let place = Place {
                id: button,
                layer: 0,
                is_key: false,
            };
            if self.job(place, KEPT)?.is_some() {
                controls.push(BUTTONS + u16::from(button));
            }
        }
        controls.extend_from_within(..);
        let half = controls.len() / 2;
        for control in &mut controls[half..] {
            *control += HYPERSHIFT - BUTTONS;
        }
        Ok(controls)
    }

    /// Gives a control another job.
    pub fn remap(&mut self, control: u16, to: Remap) -> Result<(), Error> {
        let place = self.place(control)?;
        let has_wheel_mode = self.model.buttons.contains(&0x34);
        let fits = match to {
            Remap::Mouse(button) => (1..=5).contains(&button),
            Remap::Special(Special::WheelMode | Special::TiltLeft | Special::TiltRight) => has_wheel_mode,
            Remap::Special(Special::Hypershift) => place.layer == 0,
            Remap::Special(Special::Sniper(dpi)) => (100..=self.model.max_dpi).contains(&dpi),
            Remap::Special(_) => self.model.max_dpi > 0,
            Remap::Key { .. } | Remap::Media(_) | Remap::Nothing => true,
        };
        if !fits {
            return Err(Error::Refused("the device has no such action".to_owned()));
        }
        // Without it, a PC with one mouse can no longer be clicked.
        if !place.is_key && place.layer == 0 && place.id == LEFT_CLICK && to != Remap::Mouse(LEFT_CLICK) {
            return Err(Error::Refused("the left click stays as it is".to_owned()));
        }
        let (kind, data) = to.encode();
        self.set_job(place, kind, &data)
    }

    /// Gives it back the one it has by itself.
    pub fn remap_back(&mut self, control: u16) -> Result<(), Error> {
        let place = self.place(control)?;
        let kept = match self.job(place, KEPT)? {
            // Nothing of its own on this layer: as on the other.
            None if place.layer == 1 => self.job(Place { layer: 0, ..place }, KEPT)?,
            kept => kept,
        };
        let kept = kept.ok_or_else(|| Error::Refused("the device does not say what this button did".to_owned()))?;
        let length = usize::from(kept[4]).min(DATA);
        self.set_job(place, kept[3], &kept[5..5 + length])
    }

    fn place(&self, control: u16) -> Result<Place, Error> {
        let [high, low] = control.to_be_bytes();
        let button = |layer| {
            let known = self.model.buttons.contains(&low);
            known.then_some(Place {
                id: low,
                layer,
                is_key: false,
            })
        };
        match u16::from(high) << 8 {
            BUTTONS => button(0),
            HYPERSHIFT => button(1),
            KEYS => self.model.layout.and_then(|layout| layout.razer(low)).map(|id| Place {
                id,
                layer: 0,
                is_key: true,
            }),
            _ => None,
        }
        .ok_or_else(|| Error::Refused(format!("this device has no button {control:#06X}")))
    }

    fn job(&mut self, place: Place, profile: u8) -> Result<Option<Answer>, Error> {
        let command = if place.is_key { GET_KEY } else { GET_BUTTON };
        let answer = self.ask(0x02, command, SIZE, &[profile, place.id, place.layer])?;
        // Another's: a device that does not know this one may answer with what it had.
        Ok(answer.filter(|answer| answer[1] == place.id))
    }

    fn set_job(&mut self, place: Place, kind: u8, data: &[u8]) -> Result<(), Error> {
        let command = if place.is_key { SET_KEY } else { SET_BUTTON };
        let length = data.len() as u8;
        let args = [&[WORKING, place.id, place.layer, kind, length], data].concat();
        let usual = self.transaction;
        if VIPER_V3_PRO.contains(&self.model.product_id) {
            self.transaction = THEIR_TRANSACTION;
        }
        let told = self.tell(0x02, command, SIZE, &args);
        self.transaction = usual;
        told?;
        let now = self.job(place, WORKING)?;
        // The second layer is not always told back.
        let same = |now: &Answer| now[3] == kind && now[5..].starts_with(data);
        if place.layer == 0 && now.is_some_and(|now| !same(&now)) {
            return Err(Error::Refused("the device kept the button as it was".to_owned()));
        }
        Ok(())
    }
}
