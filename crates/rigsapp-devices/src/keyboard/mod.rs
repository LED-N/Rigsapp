//! A keyboard's lighting: what it stores, showing colours now, storing them, and putting a
//! backup back. Shared by the CLI and the service; nothing here prints.
//!
//! [`Board`] is what the service asks of a keyboard, whatever its family. A Corsair NXP
//! keyboard stores colours; a SteelSeries Apex only shows them, and Rigsapp remembers them
//! ([`remembered`]). A Fnatic STREAK is the same, with profiles of its own, written on request
//! ([`Onboard`](crate::onboard_keyboard::Onboard)). The rest of this page is about the Corsair family:
//! - what the keyboard stores is one static colour per key, shown when no program drives its
//!   lighting ([`KeyboardState`]); neither a brightness nor an animation;
//! - [`show`] makes it show colours now, in RAM: a replug brings back the stored ones, and
//!   nothing else does (no packet gives the lighting back to the keyboard);
//! - [`write`]: storing colours, or a backup's, through the
//!   [`Safeguards`](crate::safeguards::Safeguards);
//! - [`remembered`]: what Rigsapp remembers because the keyboard cannot (its brightness, and
//!   the active profile's colours, shown again after a replug).
//!
//! A change is a [`Change`](crate::keys::Change): some keys, one colour.
//!
//! Every function takes a `CorsairNxpDevice<T>` for any transport `T` (like a C++ template
//! constrained by a concept): the programs pass the real one, the tests a simulated keyboard.
//! The unit ID is the keyboard's USB serial number, which Windows knows and the protocol does
//! not: the caller gives it ([`OpenKeyboard::unit_id`](crate::open::OpenKeyboard::unit_id)).

pub mod remembered;
pub mod stage;
pub mod write;

use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::onboard_profile::OnboardLight;
use rigsapp_hid::Transport;
use rigsapp_hid::corsair_nxp::live::LiveKeyboard;
use rigsapp_hid::corsair_nxp::{CorsairNxpDevice, PhysicalLayout, StoredLighting, format_version};
use rigsapp_hid::fnatic_streak::{self as streak, StreakDevice};
use rigsapp_hid::key_colours::KeyColours;
use rigsapp_hid::steelseries_apex::ApexDevice;

pub use remembered::{Look, Remembered, restore_look};
pub use write::{ColoursStored, RestorePlan, plan_restore, restore, store_colours};

use crate::Error;
use crate::keys::Change;
use crate::onboard_keyboard::{Onboard, effect_of};
use crate::open::{self, Opened};
use crate::safeguards::Safeguards;

/// What the keyboard says of itself and stores: everything the keyboard page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardState {
    /// "3.08"; empty when the keyboard does not say.
    pub firmware: String,
    /// The shape of the board (not its language), when its family tells it.
    pub layout: Option<PhysicalLayout>,
    /// `None`: it stores no colours Rigsapp can read.
    pub stored: Option<StoredLighting>,
}

impl KeyboardState {
    /// Reads the keyboard. Only reads.
    pub fn read<T: Transport>(nxp: &mut CorsairNxpDevice<T>) -> Result<Self, Error> {
        let identity = nxp.identity()?;
        let stored = nxp.read_stored_lighting()?;
        Ok(Self {
            firmware: format_version(identity.firmware),
            layout: Some(identity.layout),
            stored: Some(stored),
        })
    }
}

/// Makes the keyboard show `colours` at `brightness` (0 off to 3 full), in RAM only. From then
/// on it shows what programs send it, until it is replugged.
pub fn show<T: Transport>(nxp: &mut CorsairNxpDevice<T>, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
    nxp.set_software_lighting(brightness)?;
    nxp.show_colours(colours)?;
    Ok(())
}

const NO_RELEASE: &str = "no command gives this keyboard its lighting back: unplug it and plug it in again";

/// What the service asks of an open keyboard, whatever its family.
///
/// A trait used through `&mut dyn Board` (a pointer and a table of functions, as a C++ base
/// class with virtual functions): which keyboard is plugged in is only known when it runs.
pub trait Board {
    /// What it says of itself and stores. Only reads.
    fn state(&mut self) -> Result<KeyboardState, Error>;

    /// Shows `colours` at `brightness` (0 off to 3 full) now; nothing is stored.
    fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error>;

    /// Gives the lighting back to the keyboard.
    fn release(&mut self) -> Result<(), Error>;

    /// Stores `changes` made on the stored colours ([`store_colours`]). `None`: nothing
    /// written, the keyboard already stores them or has no memory Rigsapp writes to.
    fn store(
        &mut self,
        spec: &DeviceSpec,
        unit_id: Option<&str>,
        safeguards: &mut Safeguards,
        changes: &[Change],
    ) -> Result<Option<ColoursStored>, Error>;

    /// It blinks at each picture ([`Family::plays_alone`](crate::open::Family::plays_alone)).
    fn plays_alone(&mut self) -> Result<bool, Error> {
        Ok(false)
    }

    /// The keyboard plays `light` by itself from now on; nothing is stored. Only for the lights
    /// [`own_effect`](stage::own_effect) gives.
    fn play(&mut self, _light: &OnboardLight) -> Result<(), Error> {
        Err("this keyboard plays no effect by itself".to_owned().into())
    }

    /// What it was shown stays a little longer: for the families with a
    /// [`Family::keep_alive`](crate::open::Family::keep_alive), that often at least.
    fn keep_alive(&mut self) -> Result<(), Error> {
        Ok(())
    }

    /// The profiles it keeps, for the families with
    /// [`Family::onboard_profiles`](crate::open::Family::onboard_profiles).
    fn onboard(&mut self) -> Option<&mut dyn Onboard> {
        None
    }
}

impl<T: Transport> Board for CorsairNxpDevice<T> {
    fn state(&mut self) -> Result<KeyboardState, Error> {
        KeyboardState::read(self)
    }

    fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
        show(self, colours, brightness)
    }

    fn release(&mut self) -> Result<(), Error> {
        Err(NO_RELEASE.into())
    }

    fn store(
        &mut self,
        spec: &DeviceSpec,
        unit_id: Option<&str>,
        safeguards: &mut Safeguards,
        changes: &[Change],
    ) -> Result<Option<ColoursStored>, Error> {
        store_colours(self, spec, unit_id, safeguards, None, changes)
    }
}

impl<T: Transport> Board for LiveKeyboard<T> {
    fn state(&mut self) -> Result<KeyboardState, Error> {
        Ok(KeyboardState {
            firmware: self.firmware()?.unwrap_or_default(),
            layout: self.layout()?,
            stored: None,
        })
    }

    fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
        Ok(LiveKeyboard::show(self, colours, brightness)?)
    }

    fn release(&mut self) -> Result<(), Error> {
        if LiveKeyboard::release(self)? {
            Ok(())
        } else {
            Err(NO_RELEASE.into())
        }
    }

    fn store(
        &mut self,
        _spec: &DeviceSpec,
        _unit_id: Option<&str>,
        _safeguards: &mut Safeguards,
        _changes: &[Change],
    ) -> Result<Option<ColoursStored>, Error> {
        Ok(None)
    }
}

impl<T: Transport> Board for ApexDevice<T> {
    /// A keyboard that does not say its firmware can still be lit.
    fn state(&mut self) -> Result<KeyboardState, Error> {
        let firmware = match self.firmware() {
            Ok(firmware) => firmware.unwrap_or_default(),
            Err(rigsapp_hid::steelseries_apex::Error::Timeout(_)) => String::new(),
            Err(error) => return Err(error.into()),
        };
        Ok(KeyboardState {
            firmware,
            layout: None,
            stored: None,
        })
    }

    fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
        // The method of the device itself: an inherent one goes before the trait's.
        Ok(ApexDevice::show(self, colours, brightness)?)
    }

    fn release(&mut self) -> Result<(), Error> {
        match ApexDevice::release(self) {
            // The Apex 3: only a replug does.
            Err(rigsapp_hid::steelseries_apex::Error::NotOnThisModel) => Err(NO_RELEASE.into()),
            released => Ok(released?),
        }
    }

    fn store(
        &mut self,
        _spec: &DeviceSpec,
        _unit_id: Option<&str>,
        _safeguards: &mut Safeguards,
        _changes: &[Change],
    ) -> Result<Option<ColoursStored>, Error> {
        Ok(None)
    }
}

impl<T: Transport> Board for StreakDevice<T> {
    /// A keyboard that does not say its firmware can still be lit.
    fn state(&mut self) -> Result<KeyboardState, Error> {
        let firmware = match self.firmware() {
            Ok(firmware) => firmware.to_string(),
            Err(streak::Error::Timeout(_)) => String::new(),
            Err(error) => return Err(error.into()),
        };
        Ok(KeyboardState {
            firmware,
            layout: None,
            stored: None,
        })
    }

    fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
        Ok(StreakDevice::show(self, colours, brightness)?)
    }

    /// Nothing to send: left alone, it goes back to its profile a couple of seconds later.
    fn release(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn store(
        &mut self,
        _spec: &DeviceSpec,
        _unit_id: Option<&str>,
        _safeguards: &mut Safeguards,
        _changes: &[Change],
    ) -> Result<Option<ColoursStored>, Error> {
        Ok(None)
    }

    fn plays_alone(&mut self) -> Result<bool, Error> {
        Ok(self.format()? == streak::Format::V2)
    }

    fn play(&mut self, light: &OnboardLight) -> Result<(), Error> {
        Ok(StreakDevice::play(self, &effect_of(light, KeyColours::default()))?)
    }

    fn keep_alive(&mut self) -> Result<(), Error> {
        Ok(StreakDevice::keep_alive(self)?)
    }

    fn onboard(&mut self) -> Option<&mut dyn Onboard> {
        Some(self)
    }
}

/// An open keyboard of any family.
pub struct AnyKeyboard {
    pub spec: DeviceSpec,
    /// What tells it from another of its model: its USB serial number, as Windows knows it.
    pub unit_id: Option<String>,
    pub board: Box<dyn Board>,
}

impl AnyKeyboard {
    pub fn from_opened(opened: Opened) -> Result<Self, Error> {
        let (spec, serial, board): (_, _, Box<dyn Board>) = match opened {
            Opened::CorsairNxp(keyboard) => (keyboard.spec, keyboard.endpoint.serial, Box::new(keyboard.nxp)),
            Opened::CorsairLive(keyboard) => (keyboard.spec, keyboard.endpoint.serial, Box::new(keyboard.live)),
            Opened::Apex(keyboard) => (keyboard.spec, keyboard.endpoint.serial, Box::new(keyboard.apex)),
            Opened::Streak(keyboard) => (keyboard.spec, keyboard.endpoint.serial, Box::new(keyboard.streak)),
            other @ (Opened::Hidpp(_) | Opened::Rongyuan(_)) => {
                return Err(format!("device \"{}\" is not a keyboard", other.spec().id).into());
            }
        };
        Ok(Self {
            spec,
            unit_id: serial.filter(|serial| !serial.is_empty()),
            board,
        })
    }
}

/// Opens the unique plugged keyboard of the device base whose id is `id` ("k70").
pub fn open_keyboard(id: &str) -> Result<AnyKeyboard, Error> {
    AnyKeyboard::from_opened(open::by_id(&DeviceDb::builtin()?, id)?)
}

#[cfg(test)]
mod tests;
