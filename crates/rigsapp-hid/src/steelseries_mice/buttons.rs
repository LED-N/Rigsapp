//! What each button does: one command with all of them, so the buttons left alone are told what
//! they do on a new mouse.

use super::Mouse;
use super::models::{Buttons, Slot};
use crate::logitech_hidpp20::Error;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

/// A button, in front of the number of its role: 1 left, 2 right, 3 wheel, 4 back, 5 forward, 6
/// DPI, 19 and more: on the side, from the front.
pub const BUTTONS: u16 = 0xC000;

pub(super) const NOTHING: u8 = 0x00;
pub(super) const DPI: u8 = 0x30;
pub(super) const WHEEL_UP: u8 = 0x31;
pub(super) const WHEEL_DOWN: u8 = 0x32;
/// The first modifier, as a key.
const LEFT_CTRL: u8 = 0xE0;

/// What each button does when it is not what it does on a new mouse.
pub type Jobs = Vec<(u16, Remap)>;

/// Everything a button can do by itself, keys aside.
pub fn possible() -> Vec<Remap> {
    let mut can: Vec<Remap> = (1..=5).map(Remap::Mouse).collect();
    can.push(Remap::Special(Special::DpiCycle));
    can
}

impl Slot {
    fn control(self) -> Option<u16> {
        (self.role != 0).then(|| BUTTONS + u16::from(self.role))
    }
}

impl Buttons {
    fn field(&self, job: Remap) -> Result<Vec<u8>, Error> {
        let refused = |why: &str| Err(Error::Refused(why.to_owned()));
        let bytes = match job {
            Remap::Nothing => vec![NOTHING],
            Remap::Mouse(button @ 1..=5) => vec![button],
            Remap::Special(Special::DpiCycle) => vec![DPI],
            Remap::Key { usage, modifiers: 0 } if usage != 0 => vec![self.key, usage],
            Remap::Key { usage: 0, modifiers } if modifiers.count_ones() == 1 => {
                vec![self.key, LEFT_CTRL + modifiers.trailing_zeros() as u8]
            }
            Remap::Key { .. } => return refused("this mouse only sends one key at a time"),
            Remap::Media(usage) => match u8::try_from(usage) {
                Ok(usage) => vec![self.media, usage],
                Err(_) => return refused("this mouse does not have this media key"),
            },
            _ => return refused("this mouse cannot do that"),
        };
        Ok(bytes)
    }

    fn packet(&self, jobs: &[(u16, Remap)]) -> Result<Vec<u8>, Error> {
        let mut packet = self.command.to_vec();
        for slot in self.slots {
            let own = jobs.iter().find(|(control, _)| Some(*control) == slot.control());
            let mut field = match own {
                Some((_, job)) => self.field(*job)?,
                None if slot.types != 0 => vec![slot.factory, slot.types],
                None => vec![slot.factory],
            };
            field.resize(self.field, 0);
            packet.extend(field);
        }
        Ok(packet)
    }
}

/// Whether the mouse can still click: the one thing the user could not take back with it.
fn still_clicks(buttons: &Buttons, jobs: &[(u16, Remap)]) -> bool {
    buttons.slots.iter().any(|slot| {
        let own = jobs.iter().find(|(control, _)| Some(*control) == slot.control());
        own.map_or(slot.factory == 1, |(_, job)| *job == Remap::Mouse(1))
    })
}

impl<T: Transport> Mouse<T> {
    /// The buttons that can do something else.
    pub fn remappable(&self) -> Vec<u16> {
        let slots = self.model.buttons.iter().flat_map(|buttons| buttons.slots);
        slots.filter_map(|slot| slot.control()).collect()
    }

    /// Tells every button what it does.
    pub fn set_jobs(&mut self, jobs: &[(u16, Remap)]) -> Result<(), Error> {
        let Some(buttons) = &self.model.buttons else {
            return Err(Error::Refused("how this mouse is told is not known".to_owned()));
        };
        if !still_clicks(buttons, jobs) {
            return Err(Error::Refused("no button would left click any more".to_owned()));
        }
        let packet = buttons.packet(jobs)?;
        match buttons.by_feature {
            true => self.tell_feature(&packet),
            false => self.tell(&packet),
        }
    }
}
