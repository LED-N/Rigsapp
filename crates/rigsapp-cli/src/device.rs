//! Choosing the device a command works on (opening it is `rigsapp_devices::open`), and output
//! helpers shared by the commands.

use std::fmt::Display;

use rigsapp_core::device_db::{DeviceDb, DeviceSpec, Protocol};
use rigsapp_core::{conflicts, dynamic_lighting};
pub use rigsapp_devices::open::{Endpoint, Family, OpenDevice, OpenKeyboard, Opened, optional, reachable_devices};
use rigsapp_devices::open::{list, open};
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::logitech_hidpp20::{self as hidpp, Hidpp20Device, OnboardMode};

use crate::CliResult;

/// Width of the label column in the output.
const LABEL_WIDTH: usize = 12;

/// Explains, on stderr, whether Windows Dynamic Lighting may override the device's lighting.
pub fn warn_about_dynamic_lighting(device: &OpenDevice) {
    let Some(path) = &device.lamparray_path else { return };
    match dynamic_lighting::read_state(Some(path)).may_control() {
        Some(false) => {}
        Some(true) => {
            eprintln!("warning: Windows Dynamic Lighting is on for this device and may override its lighting.");
            eprintln!("         Turn it off for this device in Settings > Personalization > Dynamic Lighting.");
        }
        None => eprintln!(
            "note: could not tell whether Windows Dynamic Lighting drives this device \
             (Settings > Personalization > Dynamic Lighting)."
        ),
    }
}

/// One line describing Dynamic Lighting for this device, for `led get`.
pub fn dynamic_lighting_summary(device: &OpenDevice) -> &'static str {
    let Some(path) = &device.lamparray_path else {
        return "not exposed by this device";
    };
    match dynamic_lighting::read_state(Some(path)).may_control() {
        Some(false) => "off for this device",
        Some(true) => "ON for this device: Windows may override the lighting",
        None => "unknown (Settings > Personalization > Dynamic Lighting)",
    }
}

pub fn print_field(label: &str, value: impl Display) {
    println!("{label:<LABEL_WIDTH$}{value}");
}

/// "g502 (Logitech G502 HERO), k70 (Corsair K70 LUX RGB)".
fn device_list<'a>(specs: impl Iterator<Item = &'a DeviceSpec>) -> String {
    specs
        .map(|spec| format!("{} ({})", spec.id, spec.name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Picks the device a command works on: the one named by `--device`, otherwise the only
/// plugged device whose family supports the command.
fn choose(
    db: &DeviceDb,
    plugged: Vec<(DeviceSpec, Endpoint)>,
    choice: Option<&str>,
    families: &[Family],
) -> Result<(DeviceSpec, Endpoint), String> {
    let supports = |spec: &DeviceSpec| families.contains(&Family::of(spec.protocol));
    if let Some(id) = choice {
        let spec = db
            .find_id(id)
            .ok_or_else(|| format!("unknown device \"{id}\" (known: {})", device_list(db.devices().iter())))?;
        if !supports(spec) {
            return Err(format!("this command is not available for the {}", spec.name));
        }
        let mut matching = plugged.into_iter().filter(|(plugged, _)| plugged.id == spec.id);
        let found = matching.next().ok_or_else(|| {
            let hint = match spec.protocol {
                Protocol::CorsairNxp {} | Protocol::CorsairLive {} => " (or its poll-rate switch is on BIOS)",
                Protocol::LogitechHidpp20 { .. } if spec.is_wireless() => {
                    ", and no receiver has it awake (move it to wake it up)"
                }
                Protocol::RongyuanMouse {} => ", or asleep (move it to wake it up)",
                Protocol::LogitechHidpp20 { .. } | Protocol::SteelseriesApex {} | Protocol::FnaticStreak {} => "",
            };
            format!("the {} is not plugged in{hint}", spec.name)
        })?;
        if matching.next().is_some() {
            return Err(format!(
                "several {} are plugged in: disconnect duplicate units",
                spec.name
            ));
        }
        return Ok(found);
    }
    let any_plugged = !plugged.is_empty();
    let mut candidates: Vec<(DeviceSpec, Endpoint)> = plugged.into_iter().filter(|(spec, _)| supports(spec)).collect();
    match candidates.len() {
        0 if any_plugged => Err("no plugged device supports this command".to_owned()),
        0 => Err("no supported device found (`rigsapp-cli list --all` shows every HID collection)".to_owned()),
        1 => Ok(candidates.remove(0)),
        _ => {
            let mut ids: Vec<&DeviceSpec> = candidates.iter().map(|(spec, _)| spec).collect();
            ids.dedup_by(|a, b| a.id == b.id);
            if ids.len() == 1 {
                return Err(format!(
                    "several {} are plugged in: disconnect duplicate units",
                    ids[0].name
                ));
            }
            Err(format!(
                "several devices can do this: {}. Choose one with --device <id>",
                device_list(ids.into_iter())
            ))
        }
    }
}

/// Opens the device a command works on and runs `command` on it.
pub fn with_device(
    choice: Option<&str>,
    families: &[Family],
    command: impl FnOnce(&mut Opened) -> CliResult,
) -> CliResult {
    let db = DeviceDb::builtin()?;
    if let Some(id) = choice.filter(|id| id.contains("--unit-")) {
        let target = rigsapp_devices::open::target_spec(&db, id).ok_or("invalid device selector")?;
        if !families.contains(&Family::of(target.protocol)) {
            return Err("unsupported device family".into());
        }
        warn_about_vendor_apps(target.vendor_id);
        return command(&mut rigsapp_devices::open::by_id(&db, id)?);
    }
    let listed = list(&db)?;
    // Receivers are only asked when it matters: a keyboard is never behind one.
    let plugged = if families.contains(&Family::Hidpp) || families.contains(&Family::Rongyuan) {
        reachable_devices(&listed, &db)?
    } else {
        rigsapp_devices::open::plugged_devices(&listed, &db)
    };
    let (spec, endpoint) = choose(&db, plugged, choice, families)?;

    // Warn before opening the device: vendor software may re-apply its own settings.
    warn_about_vendor_apps(spec.vendor_id);

    let mut opened = open(&listed, spec, endpoint)?;
    command(&mut opened)
}

/// Runs a HID++-only command (DPI, report rate, buttons…).
pub fn with_hidpp(choice: Option<&str>, command: impl FnOnce(&mut OpenDevice) -> CliResult) -> CliResult {
    with_device(choice, &[Family::Hidpp], |opened| match opened {
        Opened::Hidpp(device) => command(device),
        Opened::CorsairNxp(_) | Opened::CorsairLive(_) | Opened::Apex(_) | Opened::Streak(_) | Opened::Rongyuan(_) => {
            Err("this command is only for HID++ devices".into())
        }
    })
}

fn warn_about_vendor_apps(vendor_id: u16) {
    match conflicts::running_vendor_apps(vendor_id) {
        Ok(apps) => {
            for running in apps {
                eprintln!(
                    "warning: {} is running ({}).",
                    running.app.name,
                    running.processes.join(", ")
                );
                eprintln!("         It may re-apply its own settings over Rigsapp's: quit it for reliable results.");
            }
        }
        Err(error) => eprintln!("warning: could not check for vendor software: {error}"),
    }
}

/// Prints the onboard-profile state and returns the mode, if the device has the feature.
pub fn print_onboard_status(hidpp: &mut Hidpp20Device<HidTransport>) -> Result<Option<OnboardMode>, hidpp::Error> {
    let Some(mode) = optional(hidpp.onboard_mode())? else {
        return Ok(None);
    };
    let text = match mode {
        OnboardMode::Onboard => {
            let profile = hidpp.onboard_current_profile()?;
            let description = hidpp.onboard_description()?;
            // The active DPI slot is informative only: it must not fail the command.
            let slot = hidpp
                .onboard_current_dpi_index()
                .map(|index| format!(", DPI slot {}", index + 1))
                .unwrap_or_default();
            format!(
                "onboard mode: profile {profile} of {} from internal memory{slot}",
                description.profile_count
            )
        }
        OnboardMode::Host => "host mode: settings are driven by software".to_owned(),
        OnboardMode::Other(value) => format!("unknown mode 0x{value:02X}"),
    };
    print_field("Onboard", text);
    Ok(Some(mode))
}
