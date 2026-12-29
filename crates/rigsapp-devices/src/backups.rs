//! Where backups of what devices store are kept, and how they are named. None is ever deleted.
//!
//! `%LOCALAPPDATA%\Rigsapp\backups\<device>_<unit>_<UTC date>.toml`. The first backup of a
//! unit is suffixed `_original`; files are never overwritten.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::Transport;
use rigsapp_hid::backup_file::BackupIdentity;
use rigsapp_hid::corsair_nxp::{CorsairNxpDevice, StoredBackup, StoredLighting, format_version};
use rigsapp_hid::fnatic_streak::{self as streak, StreakDevice};
use rigsapp_hid::logitech_hidpp20::Hidpp20Device;
use rigsapp_hid::logitech_hidpp20::onboard::OnboardBackup;
use rigsapp_hid::rongyuan_mouse::{Backup, BlockMouse};
use rigsapp_hid::small_makers;
use rigsapp_hid::steelseries_apex::{ApexDevice, MemoryBackup};

use crate::Error;
use crate::open::optional;

pub fn backup_dir() -> Result<PathBuf, String> {
    let base = rigsapp_core::user_folders::var("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(base).join("Rigsapp").join("backups"))
}

/// Reads the whole onboard memory of a HID++ device and saves it to a new file in `dir`.
pub fn take_backup<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    dir: &Path,
) -> Result<(PathBuf, OnboardBackup), Error> {
    let memory = hidpp.read_onboard_memory()?;
    let unit_id = optional(hidpp.unit_id())?.flatten();
    let firmware = optional(hidpp.firmware_entities())?
        .and_then(|entities| entities.into_iter().find(|entity| entity.active))
        .map(|entity| entity.to_string());
    let now = UtcTime::now();
    let backup = OnboardBackup {
        identity: BackupIdentity {
            device: spec.name.clone(),
            vendor_id: spec.vendor_id,
            product_id: spec.product_id,
            unit_id,
            firmware,
            created: now.readable(),
        },
        memory,
    };
    let path = save_new(dir, &backup.identity, now, &backup.to_text())?;
    Ok((path, backup))
}

/// Reads what a Corsair NXP keyboard stores (names, IDs, colours) and saves it to a new file
/// in `dir`. `unit_id` is the keyboard's USB serial number, as Windows knows it.
pub fn take_keyboard_backup<T: Transport>(
    nxp: &mut CorsairNxpDevice<T>,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    dir: &Path,
) -> Result<(PathBuf, StoredBackup), Error> {
    let lighting = nxp.read_stored_lighting()?;
    save_keyboard_backup(nxp, spec, unit_id, lighting, dir)
}

/// Saves `lighting`, just read from the keyboard, to a new backup file in `dir`.
pub fn save_keyboard_backup<T: Transport>(
    nxp: &mut CorsairNxpDevice<T>,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    lighting: StoredLighting,
    dir: &Path,
) -> Result<(PathBuf, StoredBackup), Error> {
    let identity = nxp.identity()?;
    let now = UtcTime::now();
    let backup = StoredBackup {
        identity: BackupIdentity {
            device: spec.name.clone(),
            vendor_id: spec.vendor_id,
            product_id: spec.product_id,
            unit_id: unit_id.map(str::to_owned),
            firmware: Some(format_version(identity.firmware)),
            created: now.readable(),
        },
        lighting,
    };
    let path = save_new(dir, &backup.identity, now, &backup.to_text())?;
    Ok((path, backup))
}

/// Reads the five profiles of a SteelSeries Apex keyboard and saves them to a new file in
/// `dir`. `unit_id` is the keyboard's USB serial number, as Windows knows it.
pub fn take_apex_backup<T: Transport>(
    apex: &mut ApexDevice<T>,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    dir: &Path,
) -> Result<(PathBuf, MemoryBackup), Error> {
    let memory = apex.read_memory()?;
    // Only told for information: without it, the backup is as good.
    let firmware = match apex.firmware() {
        Err(rigsapp_hid::steelseries_apex::Error::Timeout(_)) => None,
        firmware => firmware?,
    };
    let now = UtcTime::now();
    let backup = MemoryBackup {
        identity: BackupIdentity {
            device: spec.name.clone(),
            vendor_id: spec.vendor_id,
            product_id: spec.product_id,
            unit_id: unit_id.map(str::to_owned),
            firmware,
            created: now.readable(),
        },
        memory,
    };
    let path = save_new(dir, &backup.identity, now, &backup.to_text())?;
    Ok((path, backup))
}

/// Reads the four profiles of a Fnatic STREAK keyboard (`keys`: the numbers of its keys) and
/// saves them to a new file in `dir`. `unit_id`: as for [`take_apex_backup`].
pub fn take_streak_backup<T: Transport>(
    device: &mut StreakDevice<T>,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    keys: &[u8],
    dir: &Path,
) -> Result<(PathBuf, streak::MemoryBackup), Error> {
    let firmware = device.firmware()?.to_string();
    let memory = device.read_memory(keys)?;
    let now = UtcTime::now();
    let backup = streak::MemoryBackup {
        identity: BackupIdentity {
            device: spec.name.clone(),
            vendor_id: spec.vendor_id,
            product_id: spec.product_id,
            unit_id: unit_id.map(str::to_owned),
            firmware: Some(firmware),
            created: now.readable(),
        },
        memory,
    };
    let path = save_new(dir, &backup.identity, now, &backup.to_text())?;
    Ok((path, backup))
}

/// Reads the profiles of a RongYuan mouse, and the macros they play, and saves them to a new
/// file in `dir`. The mouse has no serial number: units of a model share their names.
pub fn take_block_mouse_backup<T: Transport>(
    mouse: &mut BlockMouse<T>,
    spec: &DeviceSpec,
    dir: &Path,
) -> Result<(PathBuf, Backup), Error> {
    let firmware = mouse.firmware()?;
    let backup = mouse.back_up()?;
    let now = UtcTime::now();
    let identity = BackupIdentity {
        device: spec.name.clone(),
        vendor_id: spec.vendor_id,
        product_id: spec.product_id,
        unit_id: None,
        firmware: Some(firmware),
        created: now.readable(),
    };
    let path = save_new(dir, &identity, now, &backup.to_text(&identity))?;
    Ok((path, backup))
}

/// Saves what was read from a small maker's mouse to a new file in `dir`.
pub(crate) fn save_small_mouse(
    backup: &small_makers::MemoryBackup,
    identity: BackupIdentity,
    dir: &Path,
) -> Result<PathBuf, Error> {
    let now = UtcTime::now();
    let identity = BackupIdentity {
        created: now.readable(),
        ..identity
    };
    save_new(dir, &identity, now, &backup.to_text(&identity))
}

/// Writes `text` to a new backup file in `dir`, named after the device and unit; returns its
/// path.
fn save_new(dir: &Path, identity: &BackupIdentity, now: UtcTime, text: &str) -> Result<PathBuf, Error> {
    fs::create_dir_all(dir)?;
    let prefix = prefix(&identity.device, identity.unit_id.as_deref());
    let first = !fs::read_dir(dir)?
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().starts_with(&format!("{prefix}_")));
    let suffix = if first { "_original" } else { "" };
    // Two backups within the same second (two quick writes): "-2", "-3"… after the time.
    for attempt in 1..=100 {
        let count = if attempt == 1 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let path = dir.join(format!("{prefix}_{}{count}{suffix}.toml", now.compact()));
        // `create_new` refuses to replace an existing file.
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()) {
            // Half a backup would pass for the unit's original one.
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(error.into());
        }
        return Ok(path);
    }
    Err(Error::Message(format!(
        "too many backups of the {} within one second",
        identity.device
    )))
}

/// How the names of a unit's backups start.
fn prefix(device: &str, unit_id: Option<&str>) -> String {
    // Characters a file name cannot hold become "-"; the case is kept (earlier names used it).
    let unit: String = unit_id.map_or_else(
        || "unit".to_owned(),
        |unit| {
            unit.chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect()
        },
    );
    format!("{}_{unit}", slug(device))
}

/// The first backup of a unit, from before Rigsapp wrote in it.
pub fn original(dir: &Path, device: &str, unit_id: Option<&str>) -> Option<PathBuf> {
    let prefix = format!("{}_", prefix(device, unit_id));
    let named = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with(&prefix) && name.ends_with("_original.toml")
    };
    let files = fs::read_dir(dir).ok()?;
    files.filter_map(|entry| Some(entry.ok()?.path())).find(named)
}

/// "Logitech G502 HERO" → "logitech-g502-hero".
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_owned()
}

/// A UTC date and time, computed from the system clock without a date library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UtcTime {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

impl UtcTime {
    pub(crate) fn now() -> Self {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        Self::from_unix(seconds)
    }

    /// Converts seconds since 1970-01-01 to a calendar date (proleptic Gregorian calendar,
    /// days-to-civil algorithm by Howard Hinnant).
    fn from_unix(seconds: u64) -> Self {
        let days = i64::try_from(seconds / 86_400).unwrap_or(0);
        let in_day = seconds % 86_400;
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let day_of_era = z.rem_euclid(146_097);
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        // Every value below fits its type by construction (day <= 31, month <= 12…).
        Self {
            year,
            month: u32::try_from(month).unwrap_or(1),
            day: u32::try_from(day).unwrap_or(1),
            hour: u32::try_from(in_day / 3600).unwrap_or(0),
            minute: u32::try_from(in_day % 3600 / 60).unwrap_or(0),
            second: u32::try_from(in_day % 60).unwrap_or(0),
        }
    }

    pub(crate) fn readable(self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    fn compact(self) -> String {
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_unix_time_to_utc_dates() {
        assert_eq!(UtcTime::from_unix(0).readable(), "1970-01-01 00:00:00 UTC");
        assert_eq!(UtcTime::from_unix(946_684_800).readable(), "2000-01-01 00:00:00 UTC");
        assert_eq!(UtcTime::from_unix(951_825_600).readable(), "2000-02-29 12:00:00 UTC");
        assert_eq!(UtcTime::from_unix(1_798_761_599).compact(), "20261231-235959");
    }

    #[test]
    fn slugs_device_names() {
        assert_eq!(slug("Logitech G502 HERO"), "logitech-g502-hero");
        assert_eq!(slug("  Corsair K70 / LUX  "), "corsair-k70-lux");
    }

    #[test]
    fn never_deletes_an_older_backup() {
        let dir = std::env::temp_dir().join(format!("rigsapp-backups-{}-all", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let identity = BackupIdentity {
            device: "Logitech G502".to_owned(),
            vendor_id: 0x046D,
            product_id: 0xC08B,
            unit_id: Some("AB".to_owned()),
            firmware: None,
            created: String::new(),
        };
        let mut saved = Vec::new();
        for day in 0..30 {
            let now = UtcTime::from_unix(1_798_761_599 + day * 86_400);
            saved.push(save_new(&dir, &identity, now, "").unwrap());
        }
        assert!(saved[0].to_string_lossy().ends_with("_original.toml"));
        assert!(saved.iter().all(|path| path.is_file()));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 30);
        fs::remove_dir_all(&dir).unwrap();
    }
}
