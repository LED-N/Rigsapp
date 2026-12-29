//! Writes to the mouse's onboard memory: a profile changed by [`Edit`]s, or the sectors of a
//! backup put back. Both go through [`Safeguards`] (principle 5).

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::Transport;
use rigsapp_hid::logitech_hidpp20::onboard::{OnboardBackup, Profile, Sector, parse_directory, sector_crc_ok};
use rigsapp_hid::logitech_hidpp20::{Hidpp20Device, OnboardDescription, WriteOutcome};

use super::edit::{Edit, Limits};
use crate::Error;
use crate::onboard::OnboardState;
use crate::open::optional;
use crate::safeguards::{BackupFile, Safeguards};

/// A profile written to the onboard memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileWritten {
    /// Profile number (1-based).
    pub number: u8,
    pub sector: Sector,
    pub before: Profile,
    pub after: Profile,
    /// The backup the write relied on.
    pub backup: BackupFile,
    /// The sector was read back identical; `false`: the mouse already held it.
    pub read_back: bool,
}

impl ProfileWritten {
    /// "4 bytes changed (5-6, 254-255)".
    pub fn changes(&self) -> String {
        describe_changes(self.before.bytes(), self.after.bytes())
    }
}

/// Makes `edits` on profile `number` (1-based), in this order, and writes the profile to the
/// onboard memory. Returns `None` when the profile already has them (nothing written).
///
/// Refused while the vendor's software runs; then one Rigsapp program at a time: the profile
/// is read, checked (CRC), changed in memory and compared, the whole memory saved (as
/// `safeguards` says), and the sector written (the library checks it again and reads it
/// back). Each edit is checked against what the mouse accepts; one refused edit refuses
/// them all.
pub fn write_profile<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: &mut Safeguards,
    number: u8,
    edits: &[Edit],
) -> Result<Option<ProfileWritten>, Error> {
    write_profile_from(hidpp, spec, safeguards, number, None, edits)
}

/// As [`write_profile`], but the edits are made on `base` when given, instead of the profile
/// read from the mouse: "undo my changes" puts a profile back as it was. `base` must be a
/// whole profile sector of this mouse, with a valid CRC.
pub fn write_profile_from<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: &mut Safeguards,
    number: u8,
    base: Option<&Profile>,
    edits: &[Edit],
) -> Result<Option<ProfileWritten>, Error> {
    safeguards.refuse_if_vendor_app_runs(spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let state = OnboardState::read(hidpp)?;
    let sector = state.sector_of(number)?;
    let before = state.read_profile(hidpp, number)?;
    let start = base.unwrap_or(&before);
    if !start.crc_ok() || start.format() != before.format() || start.bytes().len() != before.bytes().len() {
        return Err(Error::Message(format!(
            "profile {number} has a wrong CRC: Rigsapp will not build on it"
        )));
    }
    let limits = Limits::read(hidpp, spec)?;
    let mut after = start.clone();
    for edit in edits {
        edit.apply(&mut after, &limits)?;
    }
    if after == before {
        return Ok(None);
    }
    let (backup, snapshot) = safeguards.mouse_backup(hidpp, spec)?;
    let outcome = hidpp.write_sector(sector, after.bytes(), &snapshot)?;
    Ok(Some(ProfileWritten {
        number,
        sector,
        before,
        after,
        backup,
        read_back: outcome == WriteOutcome::Written,
    }))
}

/// "4 bytes changed (5-6, 254-255)".
pub fn describe_changes(before: &[u8], after: &[u8]) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (offset, (old, new)) in before.iter().zip(after).enumerate() {
        if old == new {
            continue;
        }
        match ranges.last_mut() {
            Some((_, end)) if *end + 1 == offset => *end = offset,
            _ => ranges.push((offset, offset)),
        }
    }
    let count: usize = ranges.iter().map(|(start, end)| end - start + 1).sum();
    let list: Vec<String> = ranges
        .iter()
        .map(|&(start, end)| {
            if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            }
        })
        .collect();
    let unit = if count == 1 { "byte" } else { "bytes" };
    format!("{count} {unit} changed ({})", list.join(", "))
}

/// "profile directory", "profile 2", "page 7 (macros)".
pub fn sector_label(sector: Sector, description: &OnboardDescription) -> String {
    match sector.page() {
        0 => "profile directory".to_owned(),
        page if page <= description.profile_count => format!("profile {page}"),
        page => format!("page {page} (macros)"),
    }
}

/// A sector of a backup that differs from the mouse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectorChange {
    pub sector: Sector,
    /// What the mouse holds now.
    pub current: Vec<u8>,
    /// What the backup holds.
    pub wanted: Vec<u8>,
}

/// What putting a backup back would change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    pub description: OnboardDescription,
    /// The backup was taken from another unit of the same model.
    pub other_unit: bool,
    /// The sectors to write, the directory last (it never points to a profile not written yet).
    pub changes: Vec<SectorChange>,
    /// Sectors that differ but hold no valid CRC in the backup (unused pages): left as they are.
    pub skipped: Vec<Sector>,
}

/// Compares a backup with the mouse, without writing anything. Refuses a backup of another
/// model or of another memory layout.
pub fn plan_restore<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    saved: &OnboardBackup,
) -> Result<RestorePlan, Error> {
    let identity = &saved.identity;
    if (identity.vendor_id, identity.product_id) != (spec.vendor_id, spec.product_id) {
        return Err(Error::Message(format!(
            "this backup comes from another model ({}, {:04X}:{:04X})",
            identity.device, identity.vendor_id, identity.product_id
        )));
    }
    let description = hidpp.onboard_description()?;
    if saved.memory.description != description {
        return Err(Error::Message(
            "the backup's memory layout differs from the device's: refusing to restore it".to_owned(),
        ));
    }
    let unit_id = optional(hidpp.unit_id())?.flatten();
    let other_unit = identity.unit_id.is_some() && identity.unit_id != unit_id;

    let mut changes = Vec::new();
    let mut skipped = Vec::new();
    for page in 0..description.sector_count {
        let sector = Sector::writable(page);
        let wanted = saved
            .memory
            .sector(sector)
            .ok_or_else(|| format!("the backup lacks sector {sector}"))?;
        let current = hidpp.read_sector(sector, description.sector_size)?;
        if current == wanted {
            continue;
        }
        if sector_crc_ok(wanted) {
            changes.push(SectorChange {
                sector,
                current,
                wanted: wanted.to_vec(),
            });
        } else {
            skipped.push(sector);
        }
    }
    // As when a profile is disabled alone: never the one the mouse is using (it keeps using
    // it, replug included, and what its profile button then does is not known).
    if let Some(directory) = changes.iter().find(|change| change.sector == Sector::DIRECTORY) {
        let state = OnboardState::read(hidpp)?;
        if let Some(number) = state.active {
            let sector = state.sector_of(number)?;
            let kept = parse_directory(&directory.wanted)
                .iter()
                .any(|entry| entry.sector == sector && entry.enabled);
            if !kept {
                return Err(Error::Message(format!(
                    "this backup disables profile {number}, which the mouse is using: \
                     switch to a profile the backup keeps enabled first"
                )));
            }
        }
    }
    // `false` sorts before `true`, and the sort is stable: the directory goes last.
    changes.sort_by_key(|change| change.sector == Sector::DIRECTORY);
    Ok(RestorePlan {
        description,
        other_unit,
        changes,
        skipped,
    })
}

/// What [`restore`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// The backup of the memory as it was before.
    pub backup: BackupFile,
    /// The sectors written, in this order.
    pub written: Vec<Sector>,
    /// The active profile (number, before, after) when it was among them: the mouse may have
    /// to be told (see [`super::apply_live`]).
    pub active: Option<(u8, Profile, Profile)>,
}

/// Writes the sectors of `plan`, after the same safeguards as any write: the memory as it is
/// now is saved first.
pub fn restore<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: &mut Safeguards,
    plan: &RestorePlan,
) -> Result<Restored, Error> {
    safeguards.refuse_if_vendor_app_runs(spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let (backup, snapshot) = safeguards.mouse_backup(hidpp, spec)?;
    let mut written = Vec::new();
    for change in &plan.changes {
        hidpp.write_sector(change.sector, &change.wanted, &snapshot)?;
        written.push(change.sector);
    }
    let state = OnboardState::read(hidpp)?;
    let mut active = None;
    if let Some(number) = state.active {
        let sector = state.sector_of(number)?;
        if let Some(change) = plan.changes.iter().find(|change| change.sector == sector) {
            let format = plan.description.profile_format;
            let before = Profile::parse(format, change.current.clone())?;
            let after = Profile::parse(format, change.wanted.clone())?;
            active = Some((number, before, after));
        }
    }
    Ok(Restored {
        backup,
        written,
        active,
    })
}
