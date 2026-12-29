//! Writes to the keyboard's memory: its stored colours changed, or those of a backup put back.
//! Both go through [`Safeguards`] (principle 5).

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::Transport;
use rigsapp_hid::corsair_nxp::{CorsairNxpDevice, KeyColours, SaveOutcome, StoredBackup};

use crate::Error;
use crate::keys::{self, Change};
use crate::safeguards::{BackupFile, Safeguards};

/// Colours written to the keyboard's memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColoursStored {
    pub before: KeyColours,
    pub after: KeyColours,
    /// The backup the write relied on.
    pub backup: BackupFile,
    /// The colours were read back identical; `false`: the keyboard already held them.
    pub read_back: bool,
}

impl ColoursStored {
    /// Number of LED indices whose stored colour changed.
    pub fn changed(&self) -> usize {
        keys::changed_leds(&self.before, &self.after)
    }
}

/// Makes `changes`, in this order, on the colours the keyboard stores (on `base` when given:
/// a profile starts from every key off, "undo my changes" from the colours as they were), and
/// stores the result. Returns `None` when the keyboard already stores it (nothing written).
///
/// Refused while the vendor's software runs; then one Rigsapp program at a time: the stored
/// colours are read, changed in memory and compared, everything the keyboard stores is saved
/// (as `safeguards` says), and the colours written (the library checks them again and reads
/// them back). Names and IDs are never written.
///
/// The keyboard keeps showing what it showed: the caller shows the new colours ([`super::show`]).
pub fn store_colours<T: Transport>(
    nxp: &mut CorsairNxpDevice<T>,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    safeguards: &mut Safeguards,
    base: Option<&KeyColours>,
    changes: &[Change],
) -> Result<Option<ColoursStored>, Error> {
    safeguards.refuse_if_vendor_app_runs(spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let stored = nxp.read_stored_lighting()?;
    let before = stored.colours.clone();
    let after = keys::with_changes(base.unwrap_or(&before), changes);
    if after == before {
        return Ok(None);
    }
    let (backup, snapshot) = safeguards.keyboard_backup(nxp, spec, unit_id, stored)?;
    let outcome = nxp.write_stored_colours(&after, &snapshot)?;
    Ok(Some(ColoursStored {
        before,
        after,
        backup,
        read_back: outcome == SaveOutcome::Written,
    }))
}

/// What putting a backup back would change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    /// The backup was taken from another unit of the same model: its unit ID.
    pub other_unit: Option<String>,
    /// The backup's names or IDs differ from the keyboard's: they stay as they are (Rigsapp
    /// never writes them).
    pub names_differ: bool,
    /// Number of LED indices whose stored colour would change.
    pub changed: usize,
    /// The backup's colours.
    pub wanted: KeyColours,
}

/// Compares a backup with the keyboard, without writing anything. Refuses a backup of another
/// model.
pub fn plan_restore<T: Transport>(
    nxp: &mut CorsairNxpDevice<T>,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    saved: &StoredBackup,
) -> Result<RestorePlan, Error> {
    let source = &saved.identity;
    if (source.vendor_id, source.product_id) != (spec.vendor_id, spec.product_id) {
        return Err(Error::Message(format!(
            "this backup comes from a {} ({:04X}:{:04X}), not a {}",
            source.device, source.vendor_id, source.product_id, spec.name
        )));
    }
    // Windows may write the serial number in another case than the backup has it.
    let other_unit = match (source.unit_id.as_deref(), unit_id) {
        (Some(from), Some(here)) if !from.eq_ignore_ascii_case(here) => Some(from.to_owned()),
        _ => None,
    };
    let stored = nxp.read_stored_lighting()?;
    let wanted = &saved.lighting;
    let names_differ = (
        &stored.profile_name,
        &stored.mode_name,
        &stored.profile_id,
        &stored.mode_id,
    ) != (
        &wanted.profile_name,
        &wanted.mode_name,
        &wanted.profile_id,
        &wanted.mode_id,
    );
    Ok(RestorePlan {
        other_unit,
        names_differ,
        changed: keys::changed_leds(&stored.colours, &wanted.colours),
        wanted: wanted.colours.clone(),
    })
}

/// Stores the colours of `plan`, after the same safeguards as any write: what the keyboard
/// stores now is saved first. `None`: the keyboard already stores them.
pub fn restore<T: Transport>(
    nxp: &mut CorsairNxpDevice<T>,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    safeguards: &mut Safeguards,
    plan: &RestorePlan,
) -> Result<Option<ColoursStored>, Error> {
    store_colours(nxp, spec, unit_id, safeguards, Some(&plan.wanted), &[])
}
