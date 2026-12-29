//! `memory`: the onboard profiles stored in a mouse's internal memory (Rigsapp's own profiles
//! are `profiles.rs`).

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_devices::backups;
use rigsapp_devices::mouse::{self, describe_changes, sector_label};
pub use rigsapp_devices::onboard::OnboardState;
use rigsapp_devices::onboard::{self, EnableOutcome, Switch};
use rigsapp_devices::safeguards::Safeguards;
use rigsapp_hid::logitech_hidpp20::onboard::{
    BINDING_SLOTS, ButtonBinding, LED_SLOT_COUNT, OnboardBackup, Profile, sector_crc_ok,
};
use rigsapp_hid::logitech_hidpp20::{OnboardDescription, format_rate};

use crate::args::Args;
use crate::device::{OpenDevice, print_field, print_onboard_status};
use crate::writes::apply_live;
use crate::{CliResult, usage_error};

pub fn run(device: &mut OpenDevice, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let yes = args.flag("--yes");
    match args.positionals()?.as_slice() {
        [] => overview(device),
        ["restore", file] => restore(device, file, yes),
        ["show"] => show(device, None),
        ["show", number] => show(device, Some(parse_number(number)?)),
        ["dump"] => dump(device, None),
        ["dump", "all"] => dump_all(device),
        ["dump", number] => dump(device, Some(parse_number(number)?)),
        ["backup"] => backup(device),
        ["switch", number] => switch(device, parse_number(number)?),
        ["enable", number] => set_enabled(device, parse_number(number)?, true),
        ["disable", number] => set_enabled(device, parse_number(number)?, false),
        _ => Err(usage_error()),
    }
}

/// Makes profile `number` the active one, as the profile button does (no profile is changed).
fn switch(device: &mut OpenDevice, number: u8) -> CliResult {
    let switched = onboard::switch_to(&mut device.hidpp, number)?;
    let state = OnboardState::read(&mut device.hidpp)?;
    print_field("Profile", state.label(number));
    match switched {
        Switch::AlreadyActive => {
            println!("Already active. Live (--ram) changes stay until a switch to another profile or a replug.");
        }
        Switch::Switched { .. } => {
            println!("Read back from the device. No profile was changed; the mouse keeps this one after a replug.")
        }
    }
    Ok(())
}

/// Enables or disables profile `number` in the directory: the profile button cycles through
/// the enabled profiles, and only those can be made active. Writes the directory, after a
/// backup of the whole memory.
fn set_enabled(device: &mut OpenDevice, number: u8, enabled: bool) -> CliResult {
    let verb = if enabled { "enabled" } else { "disabled" };
    let mut safeguards = Safeguards::for_user()?;
    match onboard::set_profile_enabled(&mut device.hidpp, &device.spec, &mut safeguards, number, enabled)? {
        EnableOutcome::Unchanged => println!("Profile {number} is {verb} already: nothing was written."),
        EnableOutcome::Written { backup } => {
            print_field("Backup", backup.path.display());
            print_field(
                "Written",
                format!("profile directory (sector 0): profile {number} {verb}, read back identical"),
            );
        }
    }
    let state = OnboardState::read(&mut device.hidpp)?;
    let enabled: Vec<String> = (1..=state.directory.len())
        .filter_map(|number| u8::try_from(number).ok())
        .filter(|&number| state.is_enabled(number))
        .map(|number| number.to_string())
        .collect();
    print_field(
        "Enabled",
        format!("{} (the profile button cycles through them)", enabled.join(", ")),
    );
    Ok(())
}

pub fn parse_number(text: &str) -> Result<u8, String> {
    text.parse().map_err(|_| format!("invalid profile number: {text}"))
}

/// DPI slots in one line, 1-based: `400 800 [1600] 2400`, default in brackets, `^` = shift.
fn dpi_summary(profile: &Profile) -> String {
    let mut parts = Vec::new();
    for (slot, dpi) in profile.dpi_slots().iter().enumerate() {
        let Some(dpi) = dpi else { continue };
        let mut text = dpi.to_string();
        if usize::from(profile.shift_dpi_slot()) == slot {
            text.push('^');
        }
        if usize::from(profile.default_dpi_slot()) == slot {
            text = format!("[{text}]");
        }
        parts.push(text);
    }
    parts.join(" ")
}

fn led_zone_name(spec: &DeviceSpec, slot: usize) -> String {
    spec.leds
        .iter()
        .find(|led| led.profile_slot.map(usize::from) == Some(slot))
        .map_or_else(|| format!("LED slot {slot}"), |led| led.id.clone())
}

fn overview(device: &mut OpenDevice) -> CliResult {
    print_onboard_status(&mut device.hidpp)?;
    let state = OnboardState::read(&mut device.hidpp)?;
    let d = &state.description;
    let mut extras = Vec::new();
    if d.has_g_shift() {
        extras.push("G-shift");
    }
    if d.has_dpi_shift() {
        extras.push("DPI shift");
    }
    print_field(
        "Memory",
        format!(
            "{} profiles (format {}) + {} factory profiles, {} buttons, {} sectors of {} bytes{}",
            d.profile_count,
            d.profile_format,
            d.profile_count_oob,
            d.button_count,
            d.sector_count,
            d.sector_size,
            extras.iter().map(|extra| format!(", {extra}")).collect::<String>()
        ),
    );
    println!();
    println!(
        "{:<22}{:<11}{:<30}Lighting",
        "Profile", "Rate", "DPI ([default], ^shift)"
    );
    for number in 1..=d.profile_count {
        let profile = state.read_profile(&mut device.hidpp, number)?;
        let lighting: Vec<String> = (0..LED_SLOT_COUNT)
            .filter_map(|slot| {
                profile
                    .led(slot)
                    // A mouse without lighting still has these bytes in its profiles.
                    .filter(|_| !device.spec.leds.is_empty())
                    .map(|effect| format!("{}: {effect}", led_zone_name(&device.spec, slot)))
            })
            .collect();
        let crc = if profile.crc_ok() { "" } else { "  (CRC mismatch!)" };
        println!(
            "{:<22}{:<11}{:<30}{}{crc}",
            state.label(number),
            format_rate(profile.report_interval_ms()),
            dpi_summary(&profile),
            lighting.join(" | ")
        );
    }
    println!();
    println!("The profile button only cycles through enabled profiles. Details: rigsapp-cli memory show <n>");
    Ok(())
}

fn show(device: &mut OpenDevice, requested: Option<u8>) -> CliResult {
    let state = OnboardState::read(&mut device.hidpp)?;
    let number = state.resolve(requested)?;
    let profile = state.read_profile(&mut device.hidpp, number)?;
    print_field("Profile", state.label(number));
    print_field("Name", profile.name().unwrap_or_else(|| "(none)".to_owned()));
    print_field("Report rate", format_rate(profile.report_interval_ms()));
    let slots: Vec<String> = profile
        .dpi_slots()
        .iter()
        .enumerate()
        .map(|(slot, dpi)| {
            let value = dpi.map_or_else(|| "unused".to_owned(), |dpi| dpi.to_string());
            let default = if usize::from(profile.default_dpi_slot()) == slot {
                " (default)"
            } else {
                ""
            };
            format!("{}: {value}{default}", slot + 1)
        })
        .collect();
    print_field("DPI slots", slots.join("   "));
    print_field("DPI shift", format!("slot {}", profile.shift_dpi_slot() + 1));
    for slot in 0..LED_SLOT_COUNT {
        if let Some(effect) = profile.led(slot).filter(|_| !device.spec.leds.is_empty()) {
            let label = if slot == 0 { "Lighting" } else { "" };
            print_field(label, format!("{}: {effect}", led_zone_name(&device.spec, slot)));
        }
    }
    println!();
    print_bindings(&device.spec, &state.description, &profile);
    println!();
    print_field("CRC", if profile.crc_ok() { "ok" } else { "MISMATCH" });
    Ok(())
}

/// One line per button: ID, name, action, and action while G-shift is held.
pub fn print_bindings(spec: &DeviceSpec, description: &OnboardDescription, profile: &Profile) {
    let count = usize::from(description.button_count).min(BINDING_SLOTS);
    let with_shift = description.has_g_shift();
    println!(
        "{:<12}{:<22}{:<28}{}",
        "Button",
        "Name",
        "Action",
        if with_shift { "With G-shift" } else { "" }
    );
    for slot in 0..count {
        let button = u8::try_from(slot).ok().and_then(|index| spec.button_at(index));
        let (id, name) = button.map_or_else(
            || (format!("#{}", slot + 1), String::new()),
            |button| (button.id.clone(), button.name.clone()),
        );
        let action = profile
            .binding(slot)
            .map(|binding| binding.to_string())
            .unwrap_or_default();
        let shifted = match profile.shift_binding(slot) {
            Some(ButtonBinding::Disabled) | None => "-".to_owned(),
            Some(binding) => binding.to_string(),
        };
        println!(
            "{id:<12}{name:<22}{action:<28}{}",
            if with_shift { shifted } else { String::new() }
        );
    }
}

fn print_hex(label: &str, bytes: &[u8]) {
    println!("{label}: CRC {}", if sector_crc_ok(bytes) { "ok" } else { "mismatch" });
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|byte| format!("{byte:02X}")).collect();
        println!("  {:03}  {}", row * 16, hex.join(" "));
    }
}

fn dump(device: &mut OpenDevice, requested: Option<u8>) -> CliResult {
    let state = OnboardState::read(&mut device.hidpp)?;
    let number = state.resolve(requested)?;
    let sector = state.sector_of(number)?;
    let bytes = device.hidpp.read_sector(sector, state.description.sector_size)?;
    print_hex(&format!("Profile {} (sector {sector})", state.label(number)), &bytes);
    Ok(())
}

fn dump_all(device: &mut OpenDevice) -> CliResult {
    let memory = device.hidpp.read_onboard_memory()?;
    println!("{:?}", memory.description);
    for data in &memory.sectors {
        let kind = if data.sector.is_rom() { "ROM sector" } else { "Sector" };
        print_hex(&format!("{kind} {}", data.sector), &data.bytes);
    }
    println!("ROM sectors carry no CRC of the same kind: a mismatch there is expected.");
    Ok(())
}

fn backup(device: &mut OpenDevice) -> CliResult {
    let (path, backup) = backups::take_backup(&mut device.hidpp, &device.spec, &backups::backup_dir()?)?;
    let writable = backup
        .memory
        .sectors
        .iter()
        .filter(|data| !data.sector.is_rom())
        .count();
    let rom = backup.memory.sectors.len() - writable;
    println!("Saved {writable} sectors (+{rom} factory sectors for reference) to:");
    println!("  {}", path.display());
    println!("Keep a copy somewhere safe. Restore with: rigsapp-cli memory restore <file>");
    Ok(())
}

/// Writes back the sectors of a backup that differ from the device.
///
/// Without `--yes`, only shows what would change. With it: saves the current memory first,
/// writes the profiles and macro pages, and the directory last (so the directory never
/// points to a profile that is not written yet).
fn restore(device: &mut OpenDevice, file: &str, yes: bool) -> CliResult {
    let text = std::fs::read_to_string(file).map_err(|error| format!("cannot read {file}: {error}"))?;
    let saved = OnboardBackup::from_text(&text)?;
    let plan = mouse::plan_restore(&mut device.hidpp, &device.spec, &saved)?;
    if plan.other_unit {
        eprintln!("note: this backup was taken from another unit of the same model.");
    }
    print_field(
        "Backup",
        format!("{} ({})", saved.identity.created, saved.identity.device),
    );
    for sector in &plan.skipped {
        // Unused pages hold no valid CRC: they cannot be written, and nothing needs them.
        print_field(
            "Skipped",
            format!(
                "sector {sector} ({}): no valid CRC in the backup, left as is",
                sector_label(*sector, &plan.description)
            ),
        );
    }
    for change in &plan.changes {
        print_field(
            "To restore",
            format!(
                "sector {} ({}): {}",
                change.sector,
                sector_label(change.sector, &plan.description),
                describe_changes(&change.current, &change.wanted)
            ),
        );
    }
    if plan.changes.is_empty() {
        println!("The onboard memory already matches this backup: nothing to restore.");
        return Ok(());
    }
    if !yes {
        println!();
        println!("Nothing was written. Run the same command with --yes to restore these sectors.");
        return Ok(());
    }

    let mut safeguards = Safeguards::for_user()?;
    let restored = mouse::restore(&mut device.hidpp, &device.spec, &mut safeguards, &plan)?;
    print_field(
        "Backup",
        format!("current memory saved first to {}", restored.backup.path.display()),
    );
    for sector in &restored.written {
        print_field(
            "Restored",
            format!(
                "sector {sector} ({}), read back identical",
                sector_label(*sector, &plan.description)
            ),
        );
    }
    // Show the restored settings now on the active profile, as after any other write.
    if let Some((number, before, after)) = &restored.active {
        apply_live(device, *number, before, after)?;
    }
    println!("The onboard memory matches the backup.");
    Ok(())
}

/// Onboard profile number from `--onboard <n>`, if given.
pub fn onboard_option(args: &mut Args<'_>) -> Result<Option<u8>, String> {
    args.option::<u8>("--onboard")
}
