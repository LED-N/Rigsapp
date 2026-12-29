//! Permanent changes of the mouse, as the CLI shows them. The writing itself is
//! `rigsapp_devices::mouse` (shared with the service), through the safeguards: refused while
//! the vendor's software runs → one Rigsapp program at a time → read the profile → change it in
//! memory → stop if nothing changes → save the whole memory to a backup file → write the
//! sector (the library checks it again and reads it back). Then the mouse is told, if it does
//! not use the change by itself.

use std::error::Error;

use rigsapp_devices::mouse::{self, Edit, Live, LiveChange, ProfileWritten};
use rigsapp_devices::safeguards::Safeguards;
use rigsapp_hid::logitech_hidpp20::format_rate;
use rigsapp_hid::logitech_hidpp20::onboard::Profile;

use crate::CliResult;
use crate::device::{OpenDevice, print_field};

/// Makes `edits` on profile `number` and writes it to the onboard memory, then makes the mouse
/// use it now if it is the active profile. Returns the profile written, or `None` when it
/// already had the change (nothing written).
pub fn write_and_apply(device: &mut OpenDevice, number: u8, edits: &[Edit]) -> Result<Option<Profile>, Box<dyn Error>> {
    let mut safeguards = Safeguards::for_user()?;
    let Some(written) = mouse::write_profile(&mut device.hidpp, &device.spec, &mut safeguards, number, edits)? else {
        println!("Profile {number} already has this setting: nothing was written.");
        return Ok(None);
    };
    print_written(&written);
    apply_live(device, number, &written.before, &written.after)?;
    Ok(Some(written.after))
}

fn print_written(written: &ProfileWritten) {
    print_field("Backup", written.backup.path.display());
    let result = if written.read_back {
        "read back identical"
    } else {
        "already up to date"
    };
    print_field(
        "Written",
        format!(
            "profile {} (sector {}): {}, {result}",
            written.number,
            written.sector,
            written.changes()
        ),
    );
}

/// After a write of profile `number`: when it is the active profile, checks each changed
/// setting on the mouse and applies live what the mouse does not show yet.
pub fn apply_live(device: &mut OpenDevice, number: u8, before: &Profile, after: &Profile) -> CliResult {
    match mouse::apply_live(&mut device.hidpp, &device.spec, number, before, after)? {
        Live::NotActive => {
            println!("Profile {number} is not the active profile: the change applies when it becomes active.");
        }
        Live::Active(changes) => {
            for change in &changes {
                print_field("Live", describe_live(change));
            }
        }
    }
    Ok(())
}

fn describe_live(change: &LiveChange) -> String {
    let now = |applied: bool, already: &str| {
        if applied {
            "applied now".to_owned()
        } else {
            already.to_owned()
        }
    };
    match change {
        LiveChange::Dpi { slot, dpi, applied } => format!(
            "DPI {dpi} (slot {}): {}",
            slot + 1,
            now(*applied, "already used by the mouse")
        ),
        LiveChange::Lighting { zone, applied } => format!("{zone}: {}", now(*applied, "already shown by the mouse")),
        LiveChange::ReportRate { interval, in_use: true } => {
            format!("{}: already used by the mouse", format_rate(*interval))
        }
        LiveChange::ReportRate {
            interval,
            in_use: false,
        } => format!(
            "{}: replug the mouse to use it (no live change in onboard mode)",
            format_rate(*interval)
        ),
        LiveChange::ReportRateHz(Some(rate)) => format!("report rate: {rate} Hz in use now"),
        LiveChange::ReportRateHz(None) => "report rate: used once the mouse reloads the profile".to_owned(),
        LiveChange::Buttons => {
            "buttons: used as soon as the mouse reloads the profile (right away on the G502)".to_owned()
        }
    }
}
