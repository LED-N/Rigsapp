//! Commands for Corsair NXP keyboards (K70 LUX RGB): identity, lighting, backups.

use std::fs;

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_devices::backups;
use rigsapp_devices::keyboard::{self as devices, ColoursStored};
use rigsapp_devices::keys::{Change, parse_changes, with_changes};
use rigsapp_devices::safeguards::Safeguards;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::corsair_nxp::{self as nxp, KeyColours, StoredBackup, StoredLighting, format_version};

use crate::args::{Args, Persistence};
use crate::device::{OpenKeyboard, print_field};
use crate::{CliResult, usage_error};

/// Width of the wrapped key lists.
const LINE_WIDTH: usize = 100;

/// "commands to FFC2:0004 (interface 1), replies from FFC2:0003 (interface 0)".
pub fn collections() -> String {
    format!(
        "commands to {page:04X}:{:04X} (interface {}), replies from {page:04X}:{:04X} (interface {})",
        nxp::NXP_USAGE,
        nxp::NXP_INTERFACE,
        nxp::NXP_REPLY_USAGE,
        nxp::NXP_REPLY_INTERFACE,
        page = nxp::NXP_USAGE_PAGE
    )
}

pub fn info(keyboard: &mut OpenKeyboard) -> CliResult {
    let identity = keyboard.nxp.identity()?;
    let spec = &keyboard.spec;
    print_field("Device", &spec.name);
    print_field(
        "USB ID",
        format!("{} ({}, {})", spec.usb_id(), spec.kind, collections()),
    );
    print_field("Protocol", "Corsair NXP");
    if !identity.is_device(spec.vendor_id, spec.product_id) {
        eprintln!(
            "warning: the keyboard reports USB ID {:04X}:{:04X}, not {}.",
            identity.vendor_id,
            identity.product_id,
            spec.usb_id()
        );
    }
    if identity.bootloader_mode {
        print_field("Firmware", "none running: the keyboard waits in its bootloader");
    } else {
        print_field(
            "Firmware",
            format!(
                "{} (bootloader {})",
                format_version(identity.firmware),
                format_version(identity.bootloader)
            ),
        );
    }
    let kind = identity
        .device_type_name()
        .map_or_else(|| format!("unknown (0x{:02X})", identity.device_type), str::to_owned);
    print_field("Type", kind);
    print_field(
        "Layout",
        format!("{} (the shape of the board, not its language)", identity.layout),
    );
    let rate = match identity.poll_interval_ms {
        interval @ (1 | 2 | 4 | 8) => format!("{} Hz ({interval} ms)", 1000 / u32::from(interval)),
        other => format!("unexpected value {other}"),
    };
    print_field(
        "Poll rate",
        format!("{rate}, set by the switch at the back of the keyboard"),
    );
    if let Some(serial) = keyboard.endpoint.serial.as_deref().filter(|serial| !serial.is_empty()) {
        print_field("Serial", serial);
    }
    Ok(())
}

pub fn led(keyboard: &mut OpenKeyboard, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let persistence = args.persistence();
    let brightness: Option<u8> = args.option("--brightness")?;
    match args.positionals()?.as_slice() {
        ["get"] | [] => {
            let stored = keyboard.nxp.read_stored_lighting()?;
            print_stored_lighting(&keyboard.spec, &stored);
            Ok(())
        }
        ["set", pairs @ ..] if !pairs.is_empty() => {
            let changes = parse_changes(&keyboard.spec, pairs)?;
            let brightness = check_brightness(brightness.unwrap_or(nxp::MAX_BRIGHTNESS))?;
            match persistence {
                Persistence::Ram => set_live(keyboard, &changes, brightness),
                Persistence::Permanent => set_permanent(keyboard, &changes, brightness),
            }
        }
        ["test"] => test(keyboard, DEFAULT_TEST_STEP_MS),
        ["test", step] => test(
            keyboard,
            step.parse().map_err(|_| format!("invalid delay \"{step}\" (ms)"))?,
        ),
        ["brightness", level] => {
            let level = check_brightness(
                level
                    .parse()
                    .map_err(|_| format!("invalid brightness \"{level}\" (0 to 3)"))?,
            )?;
            keyboard.nxp.set_software_lighting(level)?;
            println!(
                "Brightness {level} of {} (the colours shown stay; the brightness key also cycles it).",
                nxp::MAX_BRIGHTNESS
            );
            Ok(())
        }
        ["keys"] => {
            print_keys(&keyboard.spec);
            Ok(())
        }
        _ => Err(usage_error()),
    }
}

/// 0 (off) to 3 (full), the levels of the keyboard's brightness key.
pub fn check_brightness(level: u8) -> Result<u8, String> {
    if level <= nxp::MAX_BRIGHTNESS {
        Ok(level)
    } else {
        Err(format!("invalid brightness {level} (0 to {})", nxp::MAX_BRIGHTNESS))
    }
}

/// Delay between two keys of `led test`.
pub const DEFAULT_TEST_STEP_MS: u64 = 300;

/// Shows the stored colours with `changes` applied, without storing anything.
fn set_live(keyboard: &mut OpenKeyboard, changes: &[Change], brightness: u8) -> CliResult {
    let stored = keyboard.nxp.read_stored_lighting()?;
    let colours = with_changes(&stored.colours, changes);
    devices::show(&mut keyboard.nxp, &colours, brightness)?;
    println!("Shown (not stored: a replug brings back the keyboard's own lighting):");
    for line in colour_summary(&keyboard.spec, &colours) {
        println!("  {line}");
    }
    println!("Each `led set --ram` starts again from the stored colours: give every change in one command.");
    Ok(())
}

/// Stores the stored colours with `changes` applied, then shows them. The writing itself is
/// `rigsapp_devices::keyboard` (shared with the service), through the safeguards: refused
/// while iCUE runs → one Rigsapp program at a time → read what is stored → apply the changes →
/// stop if nothing changes → save everything to a backup file → write (the library checks
/// again and reads back).
fn set_permanent(keyboard: &mut OpenKeyboard, changes: &[Change], brightness: u8) -> CliResult {
    let mut safeguards = Safeguards::for_user()?;
    let unit_id = keyboard.unit_id().map(str::to_owned);
    let stored = devices::store_colours(
        &mut keyboard.nxp,
        &keyboard.spec,
        unit_id.as_deref(),
        &mut safeguards,
        None,
        changes,
    )?;
    let colours = match &stored {
        Some(stored) => stored.after.clone(),
        // Nothing to store: the stored colours are the ones asked for.
        None => keyboard.nxp.read_stored_lighting()?.colours,
    };
    print_stored(stored.as_ref());
    show_stored(keyboard, &colours, brightness)
}

fn print_stored(stored: Option<&ColoursStored>) {
    let Some(stored) = stored else {
        println!("The keyboard already stores these colours: nothing was written.");
        return;
    };
    print_field("Backup", stored.backup.path.display());
    let result = if stored.read_back {
        "read back identical"
    } else {
        "already up to date"
    };
    let changed = stored.changed();
    let unit = if changed == 1 { "LED" } else { "LEDs" };
    print_field("Stored", format!("{changed} {unit} changed, {result}"));
}

/// Shows now the colours the keyboard stores: it only shows its memory after a replug.
fn show_stored(keyboard: &mut OpenKeyboard, colours: &KeyColours, brightness: u8) -> CliResult {
    devices::show(&mut keyboard.nxp, colours, brightness)?;
    println!("Shown now, and stored: the keyboard shows them on its own after a replug:");
    for line in colour_summary(&keyboard.spec, colours) {
        println!("  {line}");
    }
    Ok(())
}

/// Shows what restoring a backup would change; with `yes`, stores its colours.
fn restore(keyboard: &mut OpenKeyboard, file: &str, yes: bool) -> CliResult {
    let text = fs::read_to_string(file).map_err(|error| format!("cannot read {file}: {error}"))?;
    let backup = StoredBackup::from_text(&text)?;
    let unit_id = keyboard.unit_id().map(str::to_owned);
    let plan = devices::plan_restore(&mut keyboard.nxp, &keyboard.spec, unit_id.as_deref(), &backup)?;
    if let Some(from) = &plan.other_unit {
        eprintln!(
            "note: this backup comes from another {} (unit {from}).",
            keyboard.spec.name
        );
    }
    print_field("Restoring", format!("{} ({})", file, backup.identity.created));
    if plan.names_differ {
        println!("Names and IDs differ from the backup: they stay as they are (Rigsapp never writes them).");
    }
    if plan.changed == 0 {
        println!("The keyboard already stores the backup's colours: nothing to restore.");
        return Ok(());
    }
    println!(
        "Restoring would change the stored colour of {} LED indices, to:",
        plan.changed
    );
    for line in colour_summary(&keyboard.spec, &plan.wanted) {
        println!("  {line}");
    }
    if !yes {
        println!("Nothing was written. Add --yes to restore these colours.");
        return Ok(());
    }
    let mut safeguards = Safeguards::for_user()?;
    let stored = devices::restore(
        &mut keyboard.nxp,
        &keyboard.spec,
        unit_id.as_deref(),
        &mut safeguards,
        &plan,
    )?;
    print_stored(stored.as_ref());
    show_stored(keyboard, &plan.wanted, nxp::MAX_BRIGHTNESS)
}

/// Lights the keys of the device file one by one, in file order, to check the LED table.
fn test(keyboard: &mut OpenKeyboard, step_ms: u64) -> CliResult {
    let white = Rgb::new(0xFF, 0xFF, 0xFF);
    keyboard.nxp.set_software_lighting(nxp::MAX_BRIGHTNESS)?;
    println!(
        "Lighting the {} keys one by one in white ({step_ms} ms each). Note any key that does not",
        keyboard.spec.keys.len()
    );
    println!("light up when its name is printed.");
    for key in &keyboard.spec.keys {
        let mut colours = KeyColours::default();
        colours.set(key.led, white);
        keyboard.nxp.show_colours(&colours)?;
        println!("  0x{:02X}  {:<12} {}", key.led, key.id, key.name);
        std::thread::sleep(std::time::Duration::from_millis(step_ms));
    }
    let mut all = KeyColours::default();
    for key in &keyboard.spec.keys {
        all.set(key.led, white);
    }
    keyboard.nxp.show_colours(&all)?;
    println!("Now every key of the table is white: a key that stays dark is missing from the table.");
    println!("A replug brings back the keyboard's own lighting.");
    Ok(())
}

pub fn print_keys(spec: &DeviceSpec) {
    println!("Keys of the {} (ids as typed on the command line):", spec.name);
    for group in spec.key_groups() {
        let ids: Vec<&str> = spec.keys_in_group(group).map(|key| key.id.as_str()).collect();
        for line in wrap(group, &ids) {
            println!("  {line}");
        }
    }
    let others: Vec<&str> = spec
        .keys
        .iter()
        .filter(|key| key.group.is_none())
        .map(|key| key.id.as_str())
        .collect();
    for line in wrap("other keys", &others) {
        println!("  {line}");
    }
    println!("Lists combine ids and groups with commas (z,q,s,d or letters,numpad); `all` is every key;");
    println!("0x0A is a raw LED index.");
}

pub fn memory(keyboard: &mut OpenKeyboard, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let yes = args.flag("--yes");
    match args.positionals()?.as_slice() {
        [] | ["show"] => {
            let stored = keyboard.nxp.read_stored_lighting()?;
            print_stored_lighting(&keyboard.spec, &stored);
            Ok(())
        }
        ["backup"] => {
            let unit_id = keyboard.unit_id().map(str::to_owned);
            let (path, _) = backups::take_keyboard_backup(
                &mut keyboard.nxp,
                &keyboard.spec,
                unit_id.as_deref(),
                &backups::backup_dir()?,
            )?;
            print_field("Backup", path.display());
            Ok(())
        }
        ["restore", file] => restore(keyboard, file, yes),
        _ => Err(usage_error()),
    }
}

fn print_stored_lighting(spec: &DeviceSpec, stored: &StoredLighting) {
    print_field("Device", &spec.name);
    print_field(
        "Stored",
        format!(
            "profile \"{}\", mode \"{}\" (one of each on this keyboard)",
            stored.profile_name_text(),
            stored.mode_name_text()
        ),
    );
    println!("Colours stored in the keyboard, shown when no program drives its lighting:");
    for line in colour_summary(spec, &stored.colours) {
        println!("  {line}");
    }
    println!("The live colours cannot be read back: these are the stored ones.");
}

/// The keys grouped by colour, e.g. `FF0000  esc f1 f2`, plus lit LEDs that no key of the
/// device file sits on.
fn colour_summary(spec: &DeviceSpec, colours: &KeyColours) -> Vec<String> {
    let mut groups: Vec<(Rgb, Vec<&str>)> = Vec::new();
    for key in &spec.keys {
        let Some(colour) = colours.get(key.led) else { continue };
        match groups.iter_mut().find(|(known, _)| *known == colour) {
            Some((_, keys)) => keys.push(&key.id),
            None => groups.push((colour, vec![&key.id])),
        }
    }
    let mut lines = Vec::new();
    if let [(colour, keys)] = groups.as_slice() {
        lines.push(format!("{colour}  all {} keys", keys.len()));
    } else {
        for (colour, keys) in &groups {
            lines.extend(wrap(&colour.to_string(), keys));
        }
    }
    let others: Vec<String> = (0..=u8::MAX)
        .filter(|&led| spec.key_at_led(led).is_none())
        .filter_map(|led| colours.get(led).map(|colour| (led, colour)))
        .filter(|&(_, colour)| colour != Rgb::BLACK)
        .map(|(led, colour)| format!("0x{led:02X}={colour}"))
        .collect();
    if !others.is_empty() {
        let others: Vec<&str> = others.iter().map(String::as_str).collect();
        lines.extend(wrap("other LEDs", &others));
    }
    lines
}

/// `label  word word word`, wrapped under the first word.
fn wrap(label: &str, words: &[&str]) -> Vec<String> {
    let indent = " ".repeat(label.len() + 2);
    let mut lines = Vec::new();
    let mut line = format!("{label} ");
    for word in words {
        if line.len() + word.len() + 1 > LINE_WIDTH && line.len() > indent.len() {
            lines.push(line);
            line = indent.clone();
        } else {
            line.push(' ');
        }
        line.push_str(word);
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_core::device_db::DeviceDb;

    fn k70() -> DeviceSpec {
        DeviceDb::builtin().unwrap().find_id("k70").unwrap().clone()
    }

    #[test]
    fn summarises_uniform_colours() {
        let spec = k70();
        let colours = KeyColours::uniform(Rgb::new(0xFF, 0x00, 0x00));
        let lines = colour_summary(&spec, &colours);
        assert_eq!(lines[0], "FF0000  all 113 keys");
        // The LEDs no key sits on are lit too: they are listed.
        assert!(lines[1].starts_with("other LEDs  0x0A=FF0000"), "{lines:?}");
    }

    #[test]
    fn groups_keys_by_colour() {
        let spec = k70();
        let mut colours = KeyColours::default();
        let blue = Rgb::new(0, 0, 0xFF);
        for id in ["z", "q", "s", "d"] {
            colours.set(spec.key(id).unwrap().led, blue);
        }
        let lines = colour_summary(&spec, &colours);
        assert!(lines[0].starts_with("000000  esc f1"), "{lines:?}");
        assert!(lines.iter().any(|line| line == "0000FF  z q s d"), "{lines:?}");
        assert!(lines.iter().all(|line| line.len() <= LINE_WIDTH), "{lines:?}");
    }
}
