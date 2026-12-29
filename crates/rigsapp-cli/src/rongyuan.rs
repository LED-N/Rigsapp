//! Mice of the RongYuan platform (Attack Shark X3 Pro): what they are, their backups, and the
//! report a user sends when Rigsapp was never tried on their mouse. Their settings go through
//! the service (`service mouse`).

use std::fs;
use std::path::Path;

use rigsapp_core::device_db::DeviceDb;
use rigsapp_devices::backups;
use rigsapp_devices::rongyuan::{self as devices, Backup, BlockState, OpenBlockMouse, Target};
use rigsapp_devices::safeguards::Safeguards;

use crate::CliResult;
use crate::device::print_field;

pub fn info(opened: &mut OpenBlockMouse) -> CliResult {
    print_field("Device", &opened.spec.name);
    print_field("Protocol", opened.spec.protocol);
    print_field("Model", format!("{} (as the mouse numbers itself)", opened.model.id));
    print_field("Firmware", opened.mouse.firmware()?);
    print_field(
        "DPI",
        format!(
            "{} to {}, in steps of {}",
            opened.model.min_dpi, opened.model.max_dpi, opened.model.dpi_step
        ),
    );
    print_field("Profile", opened.mouse.profile()? + 1);
    println!("Its settings: `rigsapp-cli service mouse --device {}`.", opened.spec.id);
    Ok(())
}

pub fn memory(opened: &mut OpenBlockMouse, args: &[&str]) -> CliResult {
    match args {
        ["backup"] => {
            let safeguards = Safeguards::for_user()?;
            let (path, _) = backups::take_block_mouse_backup(&mut opened.mouse, &opened.spec, safeguards.backup_dir())?;
            print_field("Backup", path.display());
            Ok(())
        }
        ["restore", file] => restore(opened, file, false),
        ["restore", file, "--yes"] => restore(opened, file, true),
        _ => Err("for this mouse: memory backup, or memory restore <file> [--yes]".into()),
    }
}

fn restore(opened: &mut OpenBlockMouse, file: &str, yes: bool) -> CliResult {
    let text = fs::read_to_string(file).map_err(|error| format!("cannot read {file}: {error}"))?;
    let (identity, backup) = Backup::from_text(&text)?;
    let state = BlockState::read(&mut opened.mouse, &opened.unit)?;
    print_field(
        "Restoring",
        format!("{file} ({}, profile {})", identity.created, backup.profile() + 1),
    );
    if state.config == backup.config()? && state.config.profile() == backup.profile() {
        println!("The mouse already has the settings of the backup (its macros are not compared).");
    }
    if !yes {
        println!("Nothing was written. Add --yes to put this profile and its macros back.");
        return Ok(());
    }
    let mut target = Target {
        mouse: &mut opened.mouse,
        spec: &opened.spec,
        unit: &opened.unit,
    };
    let before = devices::restore(&mut target, &mut Safeguards::for_user()?, &backup)?;
    print_field("Backup", format!("{} (as it was before)", before.display()));
    println!("Put back, and read again to check.");
    Ok(())
}

/// Reads all it can of the mouse and writes nothing to it. The text goes to `file`, or on the
/// screen.
pub fn report(file: Option<&str>) -> CliResult {
    let text = devices::report::read_all(&DeviceDb::builtin()?)?;
    match file {
        Some(file) => {
            fs::write(file, text).map_err(|error| format!("cannot write {file}: {error}"))?;
            print_field("Report", Path::new(file).display());
        }
        None => print!("{text}"),
    }
    Ok(())
}
