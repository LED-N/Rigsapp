//! Commands for SteelSeries Apex keyboards: identity, colours shown now, and the profiles in
//! their memory, only read here; the service is what keeps colours (`service keyboard`).

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_devices::backups;
use rigsapp_devices::keys::{parse_changes, with_changes};
use rigsapp_devices::open::OpenApex;
use rigsapp_devices::tuned::{KeyTable, Own};
use rigsapp_hid::color::Rgb;
use rigsapp_hid::hid_usage::{consumer_name, keyboard_name};
use rigsapp_hid::key_colours::KeyColours;
use rigsapp_hid::steelseries_apex::onboard::UNKNOWN_PARTS;
use rigsapp_hid::steelseries_apex::{
    self as apex, Action, Board, Layer, MAX_BRIGHTNESS, PROFILES, ProfileImage, SCREEN_LEN,
};

use crate::args::Args;
use crate::device::print_field;
use crate::keyboard::{DEFAULT_TEST_STEP_MS, check_brightness, print_keys};
use crate::service::keyboard_setup::print_touch;
use crate::{CliResult, usage_error};

/// "commands and replies on FFC0:0001 (interface 1)".
pub fn collections(interface: i32) -> String {
    format!(
        "commands and replies on {:04X}:{:04X} (interface {interface})",
        apex::USAGE_PAGE,
        apex::USAGE
    )
}

pub fn info(keyboard: &mut OpenApex) -> CliResult {
    let spec = &keyboard.spec;
    print_field("Device", &spec.name);
    print_field(
        "USB ID",
        format!(
            "{} ({}, {})",
            spec.usb_id(),
            spec.kind,
            collections(keyboard.endpoint.interface_number)
        ),
    );
    print_field("Protocol", "SteelSeries Apex");
    let firmware = keyboard.apex.firmware()?;
    print_field("Firmware", firmware.as_deref().unwrap_or("not told"));
    if spec.untested {
        print_field(
            "Warning",
            "written from documentation: nobody tried this model with Rigsapp yet",
        );
    }
    if let Some((percent, charging)) = keyboard.apex.battery()? {
        let charging = if charging { ", charging" } else { "" };
        print_field("Battery", format!("{percent} %{charging}"));
    }
    if !keyboard.apex.board().has_memory() {
        return Ok(());
    }
    let layout = match keyboard.apex.layout()? {
        Some(0) => "US (ANSI)".to_owned(),
        Some(1) => "European (ISO)".to_owned(),
        Some(2) => "Japanese (JIS)".to_owned(),
        Some(other) => format!("unknown ({other})"),
        None => "not told".to_owned(),
    };
    print_field("Layout", layout);
    let region = match keyboard.apex.region()? {
        Some(6) => "6 (France)".to_owned(),
        Some(other) => other.to_string(),
        None => "not told".to_owned(),
    };
    print_field("Region", region);
    Ok(())
}

pub fn led(keyboard: &mut OpenApex, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    // Taken and of no effect: nothing here is ever permanent.
    let _ = args.persistence();
    let brightness: Option<u8> = args.option("--brightness")?;
    match args.positionals()?.as_slice() {
        ["set", pairs @ ..] if !pairs.is_empty() => {
            let changes = parse_changes(&keyboard.spec, pairs)?;
            let brightness = check_brightness(brightness.unwrap_or(MAX_BRIGHTNESS))?;
            keyboard
                .apex
                .show(&with_changes(&KeyColours::default(), &changes), brightness)?;
            println!(
                "Shown until `led release`, a replug, or the service shows other colours; keys not named are off."
            );
            println!("To keep colours: `rigsapp-cli service keyboard set <keys> <RRGGBB>`.");
            Ok(())
        }
        ["release"] => {
            keyboard.apex.release()?;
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
fn test(keyboard: &mut OpenApex, step_ms: u64) -> CliResult {
    let white = Rgb::new(0xFF, 0xFF, 0xFF);
    println!(
        "Lighting the {} keys one by one in white ({step_ms} ms each). Note any key that does not",
        keyboard.spec.keys.len()
    );
    println!("light up when its name is printed.");
    let mut all = KeyColours::default();
    for key in &keyboard.spec.keys {
        let mut colours = KeyColours::default();
        colours.set(key.led, white);
        all.set(key.led, white);
        keyboard.apex.show(&colours, MAX_BRIGHTNESS)?;
        println!("  0x{:02X}  {:<12} {}", key.led, key.id, key.name);
        std::thread::sleep(std::time::Duration::from_millis(step_ms));
    }
    keyboard.apex.show(&all, MAX_BRIGHTNESS)?;
    println!("Now every key of the table is white: a key that stays dark is missing from the table.");
    println!("`rigsapp-cli led release` gives the keyboard its own lighting back.");
    Ok(())
}

/// `memory`: the five profiles the keyboard keeps. Only reads.
pub fn memory(keyboard: &mut OpenApex, words: &[&str]) -> CliResult {
    if !keyboard.apex.board().has_memory() {
        return Err("the memory of this keyboard is not something Rigsapp reads".into());
    }
    match Args::new(words).positionals()?.as_slice() {
        [] | ["show"] => {
            let memory = keyboard.apex.read_memory()?;
            for (number, image) in (1..).zip(memory.profiles()) {
                let what = match image {
                    Ok(image) => format!("\"{}\", {}", image.name(), summary(keyboard.apex.board(), &image)),
                    Err(error) => error.to_string(),
                };
                print_field(&format!("Profile {number}"), what);
            }
            Ok(())
        }
        ["show", number] => {
            let image = keyboard.apex.read_profile(profile(number)?)?;
            print_profile(keyboard.apex.board(), &keyboard.spec, &image);
            Ok(())
        }
        ["dump"] => {
            let memory = keyboard.apex.read_memory()?;
            for number in 0..PROFILES {
                println!("Profile {}", number + 1);
                print_bytes(0, memory.bytes(number).unwrap_or_default());
            }
            Ok(())
        }
        ["dump", number] => {
            let number = profile(number)?;
            print_bytes(0, keyboard.apex.read_memory()?.bytes(number).unwrap_or_default());
            Ok(())
        }
        ["backup"] => {
            let serial = keyboard.endpoint.serial.clone();
            let (path, _) = backups::take_apex_backup(
                &mut keyboard.apex,
                &keyboard.spec,
                serial.as_deref(),
                &backups::backup_dir()?,
            )?;
            print_field("Backup", path.display());
            Ok(())
        }
        _ => Err(usage_error()),
    }
}

/// "1" to "5" → 0 to 4.
fn profile(number: &str) -> Result<u8, Box<dyn std::error::Error>> {
    match number.parse::<u8>() {
        Ok(number @ 1..=PROFILES) => Ok(number - 1),
        _ => Err(format!("this keyboard has profiles 1 to {PROFILES}, not \"{number}\"").into()),
    }
}

/// What stands out of a profile, in a few words.
fn summary(board: &Board, image: &ProfileImage) -> String {
    let changed = |layer| {
        let actions = image.actions(layer);
        actions.values().filter(|&&action| action != Action::Own).count()
    };
    let macros = match image.macros() {
        Some(macros) => format!("{} macros", macros.len()),
        None => "macros Rigsapp cannot read".to_owned(),
    };
    let screen = if image.screen(board) == [0; SCREEN_LEN] {
        "no picture"
    } else {
        "a picture"
    };
    format!(
        "{} keys changed, {} with Fn, {} deep, {screen}, {macros}",
        changed(Layer::Normal),
        changed(Layer::Fn),
        changed(Layer::Second)
    )
}

fn used(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte != 0).count()
}

fn print_profile(board: &Board, spec: &DeviceSpec, image: &ProfileImage) {
    let key = |usage: u8| {
        let known = spec.keys.iter().find(|key| board.usage_of(key.led) == Some(usage));
        known.map_or_else(|| format!("0x{usage:02X}"), |key| key.id.clone())
    };
    print_field("Name", image.name());
    print_field("Fn key", key(image.fn_key()));
    if let Some(table) = KeyTable::of(spec) {
        print_field("Depths", "");
        print_touch(&Own::of(board, image).touch(&table), &table.with_depth());
    }
    for (layer, name) in [(Layer::Normal, "Keys"), (Layer::Fn, "With Fn"), (Layer::Second, "Deep")] {
        let actions = image.actions(layer);
        let mut changed = actions.iter().filter(|&(_, &action)| action != Action::Own).peekable();
        print_field(
            name,
            if changed.peek().is_none() {
                "nothing of their own"
            } else {
                ""
            },
        );
        for (&usage, &action) in changed {
            print_field("", format!("{}: {}", key(usage), action_text(action)));
        }
    }
    match image.macros() {
        Some(macros) if macros.is_empty() => print_field("Macros", "none"),
        Some(macros) => {
            print_field("Macros", "");
            for (usage, one) in macros {
                let how = format!(
                    "{} steps, {:?}, {} ms between two",
                    one.events.len(),
                    one.repeat,
                    one.pause
                );
                print_field("", format!("{}: {how}", key(usage)));
            }
        }
        None => print_field("Macros", "some Rigsapp cannot read"),
    }
    print_field("Screen", "");
    print_screen(&image.screen(board));
    println!("Parts nobody documents:");
    for (name, part) in UNKNOWN_PARTS {
        let bytes = &image.as_bytes()[part.clone()];
        print_field(name, format!("{} of {} bytes used", used(bytes), bytes.len()));
        print_bytes(part.start, bytes);
    }
}

fn action_text(action: Action) -> String {
    let codes = |codes: [u8; 4]| codes.map(|code| format!("{code:02X}")).join(" ");
    match action {
        Action::Own => "its own".to_owned(),
        Action::Nothing => "nothing".to_owned(),
        Action::Keys(usages) => {
            let names = usages.iter().filter(|&&usage| usage != 0).map(|&usage| {
                let name = keyboard_name(usage).map(str::to_owned);
                name.unwrap_or_else(|| format!("0x{usage:02X}"))
            });
            names.collect::<Vec<_>>().join(" + ")
        }
        Action::Media(usage) => consumer_name(usage).map_or_else(|| format!("media 0x{usage:04X}"), str::to_owned),
        Action::MouseButton(button) => format!("mouse button {button}"),
        Action::WheelUp => "wheel up".to_owned(),
        Action::WheelDown => "wheel down".to_owned(),
        Action::WheelLeft => "wheel left".to_owned(),
        Action::WheelRight => "wheel right".to_owned(),
        Action::Keyboard(of) => format!("the keyboard's own function {}", codes(of)),
        Action::Other(action, of) => format!("unknown action {action:02X} {}", codes(of)),
    }
}

/// The 128 × 40 pixels, two rows per line. Each byte is eight pixels of a column, the lowest
/// bit on top.
fn print_screen(screen: &[u8; SCREEN_LEN]) {
    if screen.iter().all(|&byte| byte == 0) {
        println!("  (nothing)");
        return;
    }
    let lit = |x: usize, y: usize| screen[y / 8 * 128 + x] >> (y % 8) & 1 == 1;
    for y in (0..40).step_by(2) {
        let line: String = (0..128)
            .map(|x| match (lit(x, y), lit(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            })
            .collect();
        println!("  {}", line.trim_end());
    }
}

/// Hexadecimal, 32 bytes a line; lines that repeat the one before are one `*`.
fn print_bytes(start: usize, bytes: &[u8]) {
    let mut last: Option<&[u8]> = None;
    let mut skipped = false;
    for (index, line) in bytes.chunks(32).enumerate() {
        if last == Some(line) {
            if !skipped {
                println!("  *");
            }
            skipped = true;
            continue;
        }
        let hex: Vec<String> = line.iter().map(|byte| format!("{byte:02X}")).collect();
        println!("  {:5}  {}", start + 32 * index, hex.join(" "));
        (last, skipped) = (Some(line), false);
    }
    if start == 0 {
        println!("  {:5}  end", bytes.len());
    }
}
