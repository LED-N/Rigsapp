//! `dpi`: sensor resolution, live and in the onboard profiles.

use rigsapp_devices::mouse::{self, Edit};
use rigsapp_hid::logitech_hidpp20::OnboardMode;
use rigsapp_hid::logitech_hidpp20::onboard::{DPI_SLOT_COUNT, Profile};

use crate::args::{Args, Persistence};
use crate::device::{OpenDevice, print_field, print_onboard_status};
use crate::memory::{OnboardState, onboard_option};
use crate::writes::write_and_apply;
use crate::{CliResult, usage_error};

/// The G502 has a single sensor; the live DPI shown is the first one's.
const DPI_SENSOR: u8 = 0;

pub fn run(device: &mut OpenDevice, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let requested = onboard_option(&mut args)?;
    let slot = args.option::<u8>("--slot")?;
    let persistence = args.persistence();
    match args.positionals()?.as_slice() {
        ["get"] => get(device, requested),
        ["set", values @ ..] if !values.is_empty() => {
            let values = values
                .iter()
                .map(|value| value.parse::<u16>().map_err(|_| format!("invalid DPI value: {value}")))
                .collect::<Result<Vec<u16>, String>>()?;
            match (persistence, values.as_slice()) {
                (Persistence::Ram, [dpi]) if slot.is_none() && requested.is_none() => set_live(device, *dpi),
                (Persistence::Ram, _) => Err("--ram takes a single value, without --slot or --onboard".into()),
                (Persistence::Permanent, _) => set_permanent(device, requested, slot, &values),
            }
        }
        ["slot", number] => select_slot(device, parse_slot(number)?),
        ["default", number] => set_slot_role(device, requested, Role::Default, parse_slot(number)?),
        ["shift", number] => set_slot_role(device, requested, Role::Shift, parse_slot(number)?),
        _ => Err(usage_error()),
    }
}

/// DPI slot number, 1 to 5.
fn parse_slot(text: &str) -> Result<u8, String> {
    text.parse::<u8>()
        .ok()
        .filter(|slot| (1..=5).contains(slot))
        .ok_or_else(|| format!("invalid DPI slot: {text} (1 to {DPI_SLOT_COUNT})"))
}

/// `1: 400   2: 800   3: 1600 (default)`.
fn slots_line(profile: &Profile) -> String {
    let slots: Vec<String> = profile
        .dpi_slots()
        .iter()
        .enumerate()
        .filter_map(|(slot, dpi)| {
            let dpi = (*dpi)?;
            let default = if usize::from(profile.default_dpi_slot()) == slot {
                " (default)"
            } else {
                ""
            };
            Some(format!("{}: {dpi}{default}", slot + 1))
        })
        .collect();
    slots.join("   ")
}

fn get(device: &mut OpenDevice, requested: Option<u8>) -> CliResult {
    let hidpp = &mut device.hidpp;
    for sensor in 0..hidpp.dpi_sensor_count()? {
        let dpi = hidpp.sensor_dpi(sensor)?;
        let supported = hidpp.dpi_list(sensor)?;
        let default = dpi
            .default
            .map(|value| format!(" (factory default {value})"))
            .unwrap_or_default();
        print_field(
            &format!("Sensor {sensor}"),
            format!("{} DPI live{default}", dpi.current),
        );
        print_field("", format!("supported: {supported}"));
    }
    if print_onboard_status(hidpp)?.is_some() {
        let state = OnboardState::read(hidpp)?;
        let number = state.resolve(requested)?;
        let profile = state.read_profile(hidpp, number)?;
        print_field(&format!("Profile {number}"), slots_line(&profile));
    }
    Ok(())
}

/// Permanent change, written to the profile in the onboard memory.
///
/// One value: changes one slot (`--slot`, else the slot in use on the active profile, else
/// the profile's default slot). Several values: replace all the slots in a single write.
fn set_permanent(device: &mut OpenDevice, requested: Option<u8>, slot: Option<u8>, values: &[u16]) -> CliResult {
    let slot = match (slot, values.len()) {
        (Some(_), 2..) => return Err("--slot goes with a single value".into()),
        (Some(number), _) => Some(usize::from(parse_slot(&number.to_string())? - 1)),
        (None, _) => None,
    };
    let state = OnboardState::read(&mut device.hidpp)?;
    let number = state.resolve(requested)?;
    let edit = match values {
        [dpi] => {
            let slot = match slot {
                Some(slot) => slot,
                None if state.active == Some(number) => usize::from(device.hidpp.onboard_current_dpi_index()?),
                None => usize::from(state.read_profile(&mut device.hidpp, number)?.default_dpi_slot()),
            };
            Edit::Dpi { slot, dpi: *dpi }
        }
        _ => Edit::DpiSlots(values.to_vec()),
    };
    if let Some(after) = write_and_apply(device, number, &[edit])? {
        print_field(&format!("Profile {number}"), slots_line(&after));
    }
    Ok(())
}

/// What a DPI slot is chosen for in a profile.
#[derive(Clone, Copy)]
enum Role {
    /// The slot selected when the profile becomes active.
    Default,
    /// The slot used while the DPI shift ("sniper") button is held.
    Shift,
}

/// Makes slot `slot` (1-based) the profile's default or DPI-shift slot (permanent).
fn set_slot_role(device: &mut OpenDevice, requested: Option<u8>, role: Role, slot: u8) -> CliResult {
    let number = OnboardState::read(&mut device.hidpp)?.resolve(requested)?;
    let slot = usize::from(slot - 1);
    let edit = match role {
        Role::Default => Edit::DefaultDpiSlot(slot),
        Role::Shift => Edit::ShiftDpiSlot(slot),
    };
    if let Some(after) = write_and_apply(device, number, &[edit])? {
        print_field(&format!("Profile {number}"), slots_line(&after));
        print_field("DPI shift", format!("slot {}", after.shift_dpi_slot() + 1));
    }
    Ok(())
}

fn set_live(device: &mut OpenDevice, dpi: u16) -> CliResult {
    let hidpp = &mut device.hidpp;
    let mode = print_onboard_status(hidpp)?;
    let shown = mouse::set_live_dpi(hidpp, dpi)?;
    print_field(
        &format!("Sensor {DPI_SENSOR}"),
        format!("{shown} DPI (read back from the device)"),
    );
    println!();
    println!("Temporary change: only the sensor's live setting was changed, nothing was written");
    println!("to the device's memory.");
    match mode {
        Some(OnboardMode::Onboard) => println!(
            "The active profile's DPI comes back when you press a DPI button, switch profile or replug the mouse."
        ),
        _ => println!("It lasts until the device is replugged or another program changes it."),
    }
    Ok(())
}

/// Makes DPI slot `slot` (1-based) of the active profile the live one, as the DPI buttons do.
fn select_slot(device: &mut OpenDevice, slot: u8) -> CliResult {
    let selected = mouse::select_dpi_slot(&mut device.hidpp, usize::from(slot - 1))?;
    print_field(
        "DPI slot",
        format!(
            "{} of profile {} (read back from the device)",
            selected.slot + 1,
            selected.profile
        ),
    );
    print_field(&format!("Sensor {DPI_SENSOR}"), format!("{} DPI live", selected.dpi));
    println!();
    println!("Nothing was written to the device's memory: the profile's default slot comes back");
    println!("on a profile switch or a replug.");
    Ok(())
}
