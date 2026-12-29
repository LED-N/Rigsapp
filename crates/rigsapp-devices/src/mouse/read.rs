//! What the interface's mouse page shows: every onboard profile, what the mouse accepts, what
//! it uses now, and its factory profiles. Reads only.

use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_hid::Transport;
use rigsapp_hid::logitech_hidpp20::onboard::{Profile, Sector, parse_directory};
use rigsapp_hid::logitech_hidpp20::{Hidpp20Device, OnboardDescription, OnboardMode};

use super::DPI_SENSOR;
use super::edit::Limits;
use super::macros::{self, KnownMacro};
use crate::Error;
use crate::onboard::OnboardState;
use crate::open::{self, OpenDevice, Opened, optional};

/// A mouse's onboard profiles and what it uses now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseState {
    /// Which unit of the model this is (its HID++ unit ID); `None`: it does not say.
    pub unit_id: Option<String>,
    /// The mouse runs on its onboard profiles; `false`: a program drives it (host mode).
    pub onboard_mode: bool,
    pub onboard: OnboardState,
    pub limits: Limits,
    /// Profile `n` (1-based) at index `n - 1`, in directory order.
    pub profiles: Vec<Profile>,
    /// The macros its buttons play from its own memory.
    pub macros: Vec<KnownMacro>,
    /// In onboard mode: the DPI slot in use (0-based).
    pub dpi_slot: Option<usize>,
    /// The sensor's live DPI.
    pub dpi: Option<u16>,
}

impl MouseState {
    /// Reads everything: the directory and each profile (a sector each), what the mouse
    /// accepts, and what it uses now. About a hundred requests: a fraction of a second.
    pub fn read<T: Transport>(hidpp: &mut Hidpp20Device<T>, spec: &DeviceSpec) -> Result<Self, Error> {
        let unit_id = optional(hidpp.unit_id())?.flatten();
        let onboard = OnboardState::read(hidpp)?;
        let limits = Limits::read(hidpp, spec)?;
        let mut profiles = Vec::with_capacity(onboard.directory.len());
        for number in 1..=onboard.directory.len() {
            let number = u8::try_from(number).map_err(|_| "too many profiles in the directory")?;
            profiles.push(onboard.read_profile(hidpp, number)?);
        }
        let macros = macros::read_known(hidpp, &limits.description, &profiles)?;
        let mut state = Self {
            unit_id,
            onboard_mode: false,
            onboard,
            limits,
            profiles,
            macros,
            dpi_slot: None,
            dpi: None,
        };
        state.read_live(hidpp)?;
        Ok(state)
    }

    /// Reads again what the mouse uses now (mode, active profile, DPI slot, DPI): a few
    /// requests, after a change in RAM.
    pub fn read_live<T: Transport>(&mut self, hidpp: &mut Hidpp20Device<T>) -> Result<(), Error> {
        self.onboard_mode = hidpp.onboard_mode()? == OnboardMode::Onboard;
        self.onboard.active = if self.onboard_mode {
            let current = hidpp.onboard_current_profile()?.sector();
            self.onboard
                .directory
                .iter()
                .position(|entry| entry.sector == current)
                .and_then(|index| u8::try_from(index + 1).ok())
        } else {
            None
        };
        self.dpi_slot = if self.onboard_mode {
            Some(usize::from(hidpp.onboard_current_dpi_index()?))
        } else {
            None
        };
        self.dpi = Some(hidpp.sensor_dpi(DPI_SENSOR)?.current);
        Ok(())
    }

    /// Profile `number` (1-based).
    pub fn profile(&self, number: u8) -> Option<&Profile> {
        usize::from(number)
            .checked_sub(1)
            .and_then(|index| self.profiles.get(index))
    }
}

pub fn factory_profiles<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    description: &OnboardDescription,
    count: usize,
) -> Vec<Option<Profile>> {
    let size = description.sector_size;
    let rom_directory = hidpp
        .read_sector(Sector::ROM_DIRECTORY, size)
        .map(|bytes| parse_directory(&bytes))
        .unwrap_or_default();
    let mut read: Vec<(Sector, Option<Profile>)> = Vec::new();
    (0..count)
        .map(|index| {
            let sector = rom_directory
                .get(index)
                .map(|entry| entry.sector)
                .filter(|sector| sector.is_rom())
                .unwrap_or(Sector::rom(1));
            if let Some((_, profile)) = read.iter().find(|(known, _)| *known == sector) {
                return profile.clone();
            }
            let profile = hidpp
                .read_sector(sector, size)
                .ok()
                .and_then(|bytes| Profile::parse(description.profile_format, bytes).ok());
            read.push((sector, profile.clone()));
            profile
        })
        .collect()
}

/// Opens the unique plugged mouse of the device base whose id is `id` ("g502").
pub fn open_mouse(id: &str) -> Result<OpenDevice, Error> {
    let db = DeviceDb::builtin()?;
    match open::by_id(&db, id)? {
        Opened::Hidpp(mouse) => Ok(mouse),
        Opened::CorsairNxp(_) | Opened::CorsairLive(_) | Opened::Streak(_) | Opened::Apex(_) => {
            Err(Error::Message(format!("device \"{id}\" is not a mouse")))
        }
        Opened::Rongyuan(mouse) => Err(Error::Message(format!(
            "the {} is not set by this command: use `service mouse`",
            mouse.spec.name
        ))),
    }
}
