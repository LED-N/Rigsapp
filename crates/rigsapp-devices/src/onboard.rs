//! The profiles in a mouse's internal memory (HID++ feature 0x8100, Onboard profiles): which
//! exist, which are enabled, which is active; switching to one (in RAM) and enabling or
//! disabling one (a write to the memory).

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::Transport;
use rigsapp_hid::logitech_hidpp20::onboard::{DirectoryEntry, Profile, Sector, parse_directory, with_profile_enabled};
use rigsapp_hid::logitech_hidpp20::{Hidpp20Device, OnboardDescription, OnboardMode};

use crate::Error;
use crate::safeguards::{BackupFile, Safeguards};

/// What a command needs to know about the onboard profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardState {
    pub description: OnboardDescription,
    pub directory: Vec<DirectoryEntry>,
    /// Active profile number (1-based), in onboard mode only.
    pub active: Option<u8>,
}

impl OnboardState {
    pub fn read<T: Transport>(hidpp: &mut Hidpp20Device<T>) -> Result<Self, Error> {
        let description = hidpp.onboard_description()?;
        let directory = parse_directory(&hidpp.read_sector(Sector::DIRECTORY, description.sector_size)?);
        let active = match hidpp.onboard_mode()? {
            OnboardMode::Onboard => {
                let current = hidpp.onboard_current_profile()?.sector();
                directory
                    .iter()
                    .position(|entry| entry.sector == current)
                    .and_then(|index| u8::try_from(index + 1).ok())
            }
            _ => None,
        };
        Ok(Self {
            description,
            directory,
            active,
        })
    }

    /// Sector of profile `number` (1-based), from the directory.
    pub fn sector_of(&self, number: u8) -> Result<Sector, String> {
        usize::from(number)
            .checked_sub(1)
            .and_then(|index| self.directory.get(index))
            .map(|entry| entry.sector)
            .ok_or_else(|| format!("there is no profile {number} (profiles 1 to {})", self.directory.len()))
    }

    /// `requested`, or the active profile when `None`.
    pub fn resolve(&self, requested: Option<u8>) -> Result<u8, String> {
        match requested.or(self.active) {
            Some(number) => self.sector_of(number).map(|_| number),
            None => Err("no onboard profile is active (host mode): choose one with --onboard <n>".to_owned()),
        }
    }

    pub fn read_profile<T: Transport>(&self, hidpp: &mut Hidpp20Device<T>, number: u8) -> Result<Profile, Error> {
        let sector = self.sector_of(number)?;
        let bytes = hidpp.read_sector(sector, self.description.sector_size)?;
        Ok(Profile::parse(self.description.profile_format, bytes)?)
    }

    pub fn is_enabled(&self, number: u8) -> bool {
        usize::from(number)
            .checked_sub(1)
            .and_then(|index| self.directory.get(index))
            .is_some_and(|entry| entry.enabled)
    }

    pub fn enabled_count(&self) -> usize {
        self.directory.iter().filter(|entry| entry.enabled).count()
    }

    /// "2 (active, enabled)".
    pub fn label(&self, number: u8) -> String {
        let mut tags = Vec::new();
        if self.active == Some(number) {
            tags.push("active");
        }
        tags.push(if self.is_enabled(number) { "enabled" } else { "disabled" });
        format!("{number} ({})", tags.join(", "))
    }
}

/// What [`switch_to`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// It was the active profile already: not reloaded (live changes stay).
    AlreadyActive,
    /// Switched, from this profile (none in host mode).
    Switched { from: Option<u8> },
}

pub fn switch_to<T: Transport>(hidpp: &mut Hidpp20Device<T>, number: u8) -> Result<Switch, Error> {
    if hidpp.onboard_mode()? != OnboardMode::Onboard {
        return Err(Error::Message(
            "the mouse is not in onboard mode: its profiles are driven by software".to_owned(),
        ));
    }
    let state = OnboardState::read(hidpp)?;
    let sector = state.sector_of(number)?;

    if !state.is_enabled(number) {
        return Err(Error::Message(format!(
            "profile {number} of the mouse is disabled: the mouse only activates enabled profiles \
             (`rigsapp-cli memory enable {number}` enables it)"
        )));
    }
    if state.active == Some(number) {
        return Ok(Switch::AlreadyActive);
    }
    hidpp.set_onboard_current_profile(sector)?;
    if OnboardState::read(hidpp)?.active != Some(number) {
        return Err(Error::Message(format!("the mouse did not switch to profile {number}")));
    }
    Ok(Switch::Switched { from: state.active })
}

/// What [`set_profile_enabled`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnableOutcome {
    /// The profile already was so: nothing written.
    Unchanged,
    /// The directory was written (and read back), after a backup of the memory.
    Written { backup: BackupFile },
}

/// Enables or disables profile `number` in the profile directory (sector 0): the profile
/// button cycles through the enabled profiles, and only those can be made active. A write to
/// the mouse's memory, so: refused while the vendor's software runs → one Rigsapp program at a
/// time → the whole memory saved to a backup file → only the directory written (the library
/// checks it again and reads it back).
///
/// Refused as well: enabling a profile whose sector fails its CRC (the mouse would load
/// whatever it holds), disabling the active profile or the last enabled one.
pub fn set_profile_enabled<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: &mut Safeguards,
    number: u8,
    enabled: bool,
) -> Result<EnableOutcome, Error> {
    safeguards.refuse_if_vendor_app_runs(spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let state = OnboardState::read(hidpp)?;
    state.sector_of(number)?;
    if state.is_enabled(number) == enabled {
        return Ok(EnableOutcome::Unchanged);
    }
    if enabled {
        if !state.read_profile(hidpp, number)?.crc_ok() {
            return Err(Error::Message(format!(
                "profile {number} fails its CRC: Rigsapp will not let the mouse load it"
            )));
        }
    } else if state.active == Some(number) {
        return Err(Error::Message(format!(
            "profile {number} is the active one: switch to another profile first"
        )));
    } else if state.enabled_count() <= 1 {
        return Err(Error::Message(format!(
            "profile {number} is the only enabled one: the mouse needs one"
        )));
    }
    let current = hidpp.read_sector(Sector::DIRECTORY, state.description.sector_size)?;
    let wanted = with_profile_enabled(&current, number, enabled)?;
    let (backup, snapshot) = safeguards.mouse_backup(hidpp, spec)?;
    hidpp.write_sector(Sector::DIRECTORY, &wanted, &snapshot)?;
    if OnboardState::read(hidpp)?.is_enabled(number) != enabled {
        return Err(Error::Message(
            "the directory was written, yet the mouse does not show the change".to_owned(),
        ));
    }
    Ok(EnableOutcome::Written { backup })
}
