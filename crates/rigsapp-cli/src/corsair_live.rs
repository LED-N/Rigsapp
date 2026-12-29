//! Commands for the older Corsair keyboards Rigsapp only shows colours on: identity and
//! lighting. The service is what keeps colours (`service keyboard`).

use std::thread;
use std::time::Duration;

use rigsapp_devices::keyboard::Board;
use rigsapp_devices::keys::{parse_changes, with_changes};
use rigsapp_devices::open::OpenLive;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::corsair_nxp::MAX_BRIGHTNESS;
use rigsapp_hid::key_colours::KeyColours;

use crate::args::Args;
use crate::device::print_field;
use crate::keyboard::{DEFAULT_TEST_STEP_MS, check_brightness, collections, print_keys};
use crate::{CliResult, usage_error};

pub fn info(keyboard: &mut OpenLive) -> CliResult {
    let spec = &keyboard.spec;
    print_field("Device", &spec.name);
    print_field(
        "USB ID",
        format!("{} ({}, {})", spec.usb_id(), spec.kind, collections()),
    );
    print_field("Protocol", "Corsair NXP, colours shown only");
    let firmware = keyboard.live.firmware()?;
    print_field("Firmware", firmware.as_deref().unwrap_or("not told"));
    if let Some(layout) = keyboard.live.layout()? {
        print_field("Layout", layout);
    }
    print_field(
        "Warning",
        "written from documentation: nobody tried this model with Rigsapp yet",
    );
    Ok(())
}

pub fn led(keyboard: &mut OpenLive, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    // Taken and of no effect: nothing here is ever permanent.
    let _ = args.persistence();
    let brightness: Option<u8> = args.option("--brightness")?;
    match args.positionals()?.as_slice() {
        ["set", pairs @ ..] if !pairs.is_empty() => {
            let changes = parse_changes(&keyboard.spec, pairs)?;
            let brightness = check_brightness(brightness.unwrap_or(MAX_BRIGHTNESS))?;
            keyboard
                .live
                .show(&with_changes(&KeyColours::default(), &changes), brightness)?;
            println!("Shown until a replug, or until the service shows other colours; keys not named are off.");
            println!("To keep colours: `rigsapp-cli service keyboard set <keys> <RRGGBB>`.");
            Ok(())
        }
        ["release"] => {
            Board::release(&mut keyboard.live)?;
            println!("The keyboard shows its own lighting again.");
            Ok(())
        }
        ["test"] => test(keyboard, DEFAULT_TEST_STEP_MS),
        ["test", step] => test(
            keyboard,
            step.parse().map_err(|_| format!("invalid delay \"{step}\" (ms)"))?,
        ),
        ["keys"] => {
            print_keys(&keyboard.spec);
            Ok(())
        }
        ["get"] | [] => Err(
            "this keyboard does not tell its colours: `rigsapp-cli service keyboard` shows those Rigsapp remembers"
                .into(),
        ),
        _ => Err(usage_error()),
    }
}

/// Lights the keys of the device file one by one, in file order, to check the LED table.
fn test(keyboard: &mut OpenLive, step_ms: u64) -> CliResult {
    let white = Rgb::new(0xFF, 0xFF, 0xFF);
    println!("Each key should light up when its name is printed ({step_ms} ms each).");
    let mut all = KeyColours::default();
    for key in &keyboard.spec.keys {
        let mut colours = KeyColours::default();
        colours.set(key.led, white);
        all.set(key.led, white);
        keyboard.live.show(&colours, MAX_BRIGHTNESS)?;
        println!("  0x{:02X}  {:<12} {}", key.led, key.id, key.name);
        thread::sleep(Duration::from_millis(step_ms));
    }
    keyboard.live.show(&all, MAX_BRIGHTNESS)?;
    println!("Now every key of the table is white: a key that stays dark is missing from the table.");
    Ok(())
}
