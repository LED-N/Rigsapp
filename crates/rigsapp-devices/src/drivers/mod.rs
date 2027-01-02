//! The Windows driver of each device, and newer ones.
//!
//! The only source is Windows Update: Windows itself asks it for the drivers that fit the
//! devices of this PC, then downloads, checks (their signature) and installs them. Rigsapp
//! fetches no file and knows no address. A device's own firmware is never touched.
//!
//! Looking ([`search`]) needs no right and changes nothing. Installing needs an administrator:
//! [`install`] starts this same program again through Windows' prompt (`--install-drivers`),
//! which [`install_now`] then serves, with no other window.
//!
//! Everything here is asked for by the user: nothing is looked for in the background.

#[cfg(windows)]
mod update_agent;
#[cfg(windows)]
pub use update_agent::{install, install_now, search};

use std::collections::BTreeSet;

pub use rigsapp_hid::driver_node::{DriverNode, InstalledDriver};

/// The argument that makes a program install drivers and end; then the drivers' [`DriverId`]s.
pub const INSTALL_ARGUMENT: &str = "--install-drivers";
/// At most this many at once: more is not something Rigsapp asked for.
const MOST: usize = 16;

/// Every device plugged in, and its driver.
pub fn nodes() -> std::io::Result<Vec<DriverNode>> {
    #[cfg(windows)]
    return rigsapp_hid::drivers::nodes();
    #[cfg(not(windows))]
    Ok(Vec::new())
}

/// What Windows Update calls a driver: a GUID and a revision. Checked when read: it goes in a
/// command line run as administrator, and in a search.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DriverId {
    guid: String,
    revision: u32,
}

impl DriverId {
    pub fn new(guid: &str, revision: i32) -> Option<Self> {
        let parts: Vec<&str> = guid.split('-').collect();
        let shape = parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]);
        let hexadecimal = parts.iter().all(|part| part.bytes().all(|b| b.is_ascii_hexdigit()));
        (shape && hexadecimal).then_some(())?;
        Some(Self {
            guid: guid.to_ascii_lowercase(),
            revision: u32::try_from(revision).ok()?,
        })
    }

    /// As [`std::fmt::Display`] writes it.
    pub fn parse(text: &str) -> Option<Self> {
        let (guid, revision) = text.split_once('/')?;
        // `parse` alone would take "+1".
        if !revision.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Self::new(guid, revision.parse().ok()?)
    }
}

impl std::fmt::Display for DriverId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.guid, self.revision)
    }
}

/// The drivers named after [`INSTALL_ARGUMENT`]; `None` if anything there is not one.
pub fn requested<S: AsRef<str>>(arguments: &[S]) -> Option<Vec<DriverId>> {
    if arguments.is_empty() || arguments.len() > MOST {
        return None;
    }
    arguments.iter().map(|text| DriverId::parse(text.as_ref())).collect()
}

/// A driver Windows Update has for a device of this PC, and does not have installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub id: DriverId,
    pub title: String,
    pub provider: String,
    /// The device's hardware ID it is for.
    pub hardware_id: String,
    pub class: String,
    /// In days since 1970-01-01.
    pub date: Option<i32>,
    /// Its licence has not been accepted: only the user can, in Windows' own settings.
    pub licence: bool,
}

/// What a page is about, as Windows can find it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Usb(u16, u16),
    /// Whatever is of this class: "Display", the graphics cards.
    Class(&'static str),
    /// A camera or an audio device, by the name Windows gives it.
    Named {
        class: &'static [&'static str],
        name: String,
    },
}

impl Target {
    /// From "046D:C547".
    pub fn usb(id: &str) -> Option<Self> {
        let (vendor, product) = id.split_once(':')?;
        Some(Self::Usb(
            u16::from_str_radix(vendor, 16).ok()?,
            u16::from_str_radix(product, 16).ok()?,
        ))
    }

    fn is(&self, node: &DriverNode) -> bool {
        match self {
            Self::Usb(vendor, product) => {
                let wanted = format!("VID_{vendor:04X}&PID_{product:04X}");
                node.instance.to_ascii_uppercase().contains(&wanted)
            }
            Self::Class(class) => node.class == *class,
            Self::Named { class, name } => class.contains(&node.class.as_str()) && node.name == *name,
        }
    }
}

/// Everything the targets are for Windows: a mouse is a USB device, its interfaces, their HID
/// collections… each with its driver.
pub fn device<'a>(nodes: &'a [DriverNode], targets: &[Target]) -> Vec<&'a DriverNode> {
    let found: Vec<&DriverNode> = nodes
        .iter()
        .filter(|node| targets.iter().any(|target| target.is(node)))
        .collect();
    let containers: BTreeSet<&str> = found.iter().filter_map(|node| node.container.as_deref()).collect();
    // What is built in the PC has no container: only the device and what it hangs from.
    let parents: BTreeSet<&str> = found
        .iter()
        .filter(|node| node.container.is_none())
        .filter_map(|node| node.parent.as_deref())
        .collect();
    nodes
        .iter()
        .filter(|node| {
            found.iter().any(|other| std::ptr::eq(*other, *node))
                || node.container.as_deref().is_some_and(|id| containers.contains(id))
                || parents.contains(node.instance.as_str())
        })
        .collect()
}

/// The driver to show for a device: its maker's if one of its parts has it, the newest first;
/// otherwise the one that came with Windows.
pub fn shown<'a>(device: &[&'a DriverNode]) -> Option<&'a InstalledDriver> {
    device
        .iter()
        .filter_map(|node| node.driver.as_ref())
        .max_by_key(|driver| (!generic(driver), driver.date, driver.version.as_str()))
}

/// It came with Windows: it follows Windows' own updates.
pub fn generic(driver: &InstalledDriver) -> bool {
    driver.provider.eq_ignore_ascii_case("Microsoft")
}

/// The offers for this device that are worth installing.
///
/// Windows Update also lists drivers older than the one already there (seen: a motherboard's,
/// ten years old): only a newer one is an update. A driver that came with Windows is often
/// dated 2006 whatever its age: any later one of the maker's then replaces it.
/// "Software components" are left out: they install the maker's own program (G HUB…), not a
/// driver. Windows Update gives them the class "OtherHardware" too: their hardware ID tells.
pub fn offers<'a>(device: &[&DriverNode], all: &'a [Offer]) -> Vec<&'a Offer> {
    all.iter()
        .filter(|offer| {
            let id = offer.hardware_id.to_ascii_uppercase();
            !id.starts_with(r"SWC\") && !offer.class.eq_ignore_ascii_case("SoftwareComponent")
        })
        .filter(|offer| {
            device
                .iter()
                .filter(|node| node.ids.iter().any(|id| id.eq_ignore_ascii_case(&offer.hardware_id)))
                .any(|node| {
                    node.driver
                        .as_ref()
                        .is_none_or(|driver| offer.date.is_some() && offer.date > driver.date)
                })
        })
        .collect()
}

/// `(year, month, day)` of a number of days since 1970-01-01 (Howard Hinnant's algorithm).
pub fn civil(days: i32) -> (i32, u32, u32) {
    let days = i64::from(days) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted + 2) / 5 + 1) as u32;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 } as u32;
    ((year_of_era + era * 400) as i32 + i32::from(month <= 2), month, day)
}

/// How an installation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    /// Installed, and used once Windows restarts.
    Restart,
    /// The user said no to Windows' prompt.
    Refused,
    Failed(Problem),
}

/// Why Windows could not look, or install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Offline,
    /// Another update is being installed, or waits for a restart.
    Busy,
    /// Windows Update is switched off on this PC.
    Disabled,
    /// No longer offered.
    Gone,
    Other(u32),
}

/// The exit codes of the program that installs: Windows' error code otherwise.
const DONE: u32 = 0;
/// ERROR_SUCCESS_REBOOT_REQUIRED.
const DONE_RESTART: u32 = 3010;
/// Rigsapp's own, outside the codes Windows gives.
const NOT_OFFERED: u32 = 0x2000_0001;

impl Outcome {
    fn from_code(code: u32) -> Self {
        match code {
            DONE => Self::Installed,
            DONE_RESTART => Self::Restart,
            code => Self::Failed(Problem::from_code(code)),
        }
    }
}

impl Problem {
    fn from_code(code: u32) -> Self {
        match code {
            NOT_OFFERED => Self::Gone,
            // WU_E_PT_* of the network, WU_E_NO_CONNECTION, and WinINet/WinHTTP's name not
            // resolved, connection refused, lost or timed out.
            0x8024_401B..=0x8024_4023
            | 0x8024_402C
            | 0x8024_001F
            | 0x8007_2EE2
            | 0x8007_2EE7
            | 0x8007_2EFD
            | 0x8007_2EFE => Self::Offline,
            // WU_E_OPERATIONINPROGRESS, WU_E_INSTALL_NOT_ALLOWED.
            0x8024_0009 | 0x8024_0016 => Self::Busy,
            // WU_E_WU_DISABLED, ERROR_SERVICE_DISABLED.
            0x8024_002E | 0x8007_0422 => Self::Disabled,
            code => Self::Other(code),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline => f.write_str("Windows Update cannot be reached"),
            Self::Busy => f.write_str("Windows is installing another update, or waits for a restart"),
            Self::Disabled => f.write_str("Windows Update is switched off"),
            Self::Gone => f.write_str("Windows Update does not offer it any more"),
            Self::Other(code) => write!(f, "Windows' error 0x{code:08X}"),
        }
    }
}

#[cfg(test)]
mod tests;
