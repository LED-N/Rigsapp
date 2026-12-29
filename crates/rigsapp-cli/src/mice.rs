//! `rigsapp-cli mice`: what Rigsapp reads in the mice of the small makers (Lamzu, Pulsar, ATK…) and
//! ASUS, in its headsets and in game controllers, without the service; and a backup put back in one.

use std::path::Path;

use rigsapp_devices::RestorePlan;
use rigsapp_devices::logitech::Device;
use rigsapp_devices::small_makers as devices;
use rigsapp_hid::logitech_hidpp20::DeviceType;
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionKind};

use crate::CliResult;
use crate::device::print_field;

/// Reads each mouse, or each controller, and writes nothing: the first thing to try with one
/// nobody has tried.
pub fn report(controllers: bool) -> CliResult {
    let mut found = devices::report()?;
    found.retain(|device| {
        let controller = |device: &Device| device.kind == Some(DeviceType::Gamepad);
        device.as_ref().map_or(true, |device| controller(device) == controllers)
    });
    if found.is_empty() {
        let what = if controllers {
            "controller Rigsapp can set"
        } else {
            "mouse of these makers"
        };
        println!("No {what} is plugged in.");
    }
    for mouse in found {
        let mouse = match mouse {
            Ok(mouse) => mouse,
            Err(why) => {
                println!("Not read: {why}");
                continue;
            }
        };
        println!("{} {}", mouse.maker.name(), mouse.name);
        print_options(&mouse.options);
        for (control, job) in &mouse.jobs {
            let job = job.map_or_else(
                || "something Rigsapp does not know".to_owned(),
                |job| format!("{job:?}"),
            );
            print_field(&format!("button {}", control - devices::BUTTONS), job);
        }
        println!();
    }
    Ok(())
}

/// Each setting, its value and what it accepts.
pub(crate) fn print_options(options: &[DeviceOption]) {
    for option in options {
        let accepts = match &option.kind {
            OptionKind::Switch => "0 or 1".to_owned(),
            OptionKind::Choice(values) => {
                let values: Vec<String> = values.iter().map(ToString::to_string).collect();
                values.join(", ")
            }
            OptionKind::Range { min, max, step } => format!("{min} to {max} by {step}"),
            OptionKind::Light(_) => "a colour".to_owned(),
        };
        print_field(&option.id, format!("{} ({accepts})", option.value));
    }
}

pub fn restore(file: &str, write: bool) -> CliResult {
    let file = Path::new(file);
    if !print_plan(&devices::plan_restore(file)?, write) {
        return Ok(());
    }
    println!(
        "Put back in {} place(s), and read again to check.",
        devices::restore(file)?
    );
    Ok(())
}

/// Shows what a backup would change; returns whether it is now to be written.
pub(crate) fn print_plan(plan: &RestorePlan, write: bool) -> bool {
    println!("{}", plan.model);
    if plan.places.is_empty() {
        println!("It already is as in this file.");
        return false;
    }
    for (setting, now, then) in &plan.settings {
        print_field(setting, format!("{now} -> {then}"));
    }
    for (place, bytes) in &plan.places {
        print_field(&format!("place {place:#06X}"), format!("{bytes} byte(s) differ"));
    }
    if !write {
        println!("Nothing was written. Add --yes to put this back.");
    }
    write
}
