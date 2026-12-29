//! `rigsapp-cli keyboards`: what Rigsapp reads in the keyboards that keep their settings, without the
//! service; a backup of what they keep, and one put back.

use std::path::Path;

use rigsapp_devices::kept_keyboards as devices;
use rigsapp_hid::hid_usage;
use rigsapp_ipc::logitech::key_usage;

use crate::CliResult;
use crate::device::print_field;
use crate::mice::{self, print_options};

/// Reads each keyboard and writes nothing: the first thing to try with one nobody has tried.
pub fn report() -> CliResult {
    let keyboards = devices::report()?;
    if keyboards.is_empty() {
        println!("No keyboard that keeps its settings is plugged in.");
    }
    for keyboard in keyboards {
        let (keyboard, firmware) = match keyboard {
            Ok(keyboard) => keyboard,
            Err(why) => {
                println!("Not read: {why}");
                continue;
            }
        };
        println!("{} {}", keyboard.maker.name(), keyboard.name);
        print_field("firmware", firmware.as_deref().unwrap_or("not told"));
        print_options(&keyboard.options);
        print_field("lighting", format!("{:?}", keyboard.light));
        for depth in &keyboard.depths {
            print_field(&key_name(depth.key), format!("{depth:?}"));
        }
        for (control, job) in &keyboard.jobs {
            let layer = if *control < devices::FN_KEYS { "" } else { "Fn + " };
            let job = job.map_or_else(
                || "something Rigsapp does not know".to_owned(),
                |job| format!("{job:?}"),
            );
            print_field(&format!("{layer}{}", key_name(*control as u8)), job);
        }
        println!();
    }
    Ok(())
}

fn key_name(key: u8) -> String {
    key_usage(key)
        .and_then(hid_usage::keyboard_name)
        .map_or_else(|| format!("key {key}"), str::to_owned)
}

/// Saves what every keyboard keeps, on this PC; nothing is written in them.
pub fn back_up() -> CliResult {
    let files = devices::back_up_all()?;
    if files.is_empty() {
        println!("No keyboard that keeps its settings and answers is plugged in.");
    }
    for file in files {
        println!("Saved: {}", file.display());
    }
    Ok(())
}

pub fn restore(file: &str, write: bool) -> CliResult {
    let file = Path::new(file);
    if !mice::print_plan(&devices::plan_restore(file)?, write) {
        return Ok(());
    }
    println!(
        "Put back in {} place(s), and read again to check.",
        devices::restore(file)?
    );
    Ok(())
}
