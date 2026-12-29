//! Commands for Fnatic STREAK keyboards: identity, colours shown while the command runs, and
//! the four profiles in their memory, read or saved here; the interface is what changes them.

use std::fs;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use rigsapp_core::console;
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::macros::Step;
use rigsapp_core::onboard_profile::{OnboardAction, OnboardContent, OnboardEffect, Strokes};
use rigsapp_devices::keys::{parse_changes, with_changes};
use rigsapp_devices::onboard_keyboard::{Onboard, Unit};
use rigsapp_devices::open::OpenStreak;
use rigsapp_devices::safeguards::Safeguards;
use rigsapp_devices::streak_report;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::fnatic_streak::{self as streak, KEEP_ALIVE, PROFILES, Shape, StreakEndpoint};
use rigsapp_hid::hid_usage::keyboard_name;
use rigsapp_hid::key_colours::KeyColours;

use crate::args::Args;
use crate::device::print_field;
use crate::keyboard::{DEFAULT_TEST_STEP_MS, check_brightness, print_keys};
use crate::{CliResult, usage_error};

const FULL: u8 = 3;

/// "commands and replies on FF00:0001 (interface 1)".
pub fn collections(endpoint: &StreakEndpoint) -> String {
    format!(
        "commands and replies on {:04X}:{:04X} (interface 1)",
        endpoint.usage_page, endpoint.usage
    )
}

/// Only reads. Each answer missing is said, not fatal: this is what a tester sends back.
pub fn info(keyboard: &mut OpenStreak) -> CliResult {
    let spec = &keyboard.spec;
    print_field("Device", &spec.name);
    print_field(
        "USB ID",
        format!("{} ({}, {})", spec.usb_id(), spec.kind, collections(&keyboard.endpoint)),
    );
    print_field("Protocol", "Fnatic STREAK");
    let usb = keyboard.endpoint.usb_version();
    print_field("USB version", usb.as_deref().unwrap_or("not told"));
    let streak = &mut keyboard.streak;
    print_field("Firmware", told(streak.firmware()));
    let shape = streak.shape().map(|shape| match shape {
        Some(Shape::Us) => "US (ANSI)",
        Some(Shape::Iso) => "European (ISO)",
        None => "unknown",
    });
    print_field("Layout", told(shape));
    print_field("Profile in use", told(streak.active_profile()));
    Ok(())
}

/// Reads all it can of the keyboard and writes nothing to it. The text goes to `file`, or on
/// the screen.
pub fn report(file: Option<&str>) -> CliResult {
    let text = streak_report::read_all(&DeviceDb::builtin()?, &Safeguards::for_user()?)?;
    match file {
        Some(file) => {
            fs::write(file, text).map_err(|error| format!("cannot write {file}: {error}"))?;
            print_field("Report", file);
        }
        None => print!("{text}"),
    }
    Ok(())
}

fn told<T: std::fmt::Display>(answer: Result<T, streak::Error>) -> String {
    answer.map_or_else(|error| format!("not told ({error})"), |answer| answer.to_string())
}

pub fn led(keyboard: &mut OpenStreak, words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    // Taken and of no effect: nothing here is ever permanent.
    let _ = args.persistence();
    let brightness: Option<u8> = args.option("--brightness")?;
    match args.positionals()?.as_slice() {
        ["set", pairs @ ..] if !pairs.is_empty() => {
            let changes = parse_changes(&keyboard.spec, pairs)?;
            let brightness = check_brightness(brightness.unwrap_or(FULL))?;
            keyboard
                .streak
                .show(&with_changes(&KeyColours::default(), &changes), brightness)?;
            println!("Shown until you press a key in this window; keys not named are off.");
            println!("To keep colours: `rigsapp-cli service keyboard set <keys> <RRGGBB>`.");
            hold_until_a_key(keyboard)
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
            "`rigsapp-cli memory` shows the lighting of its profiles, `rigsapp-cli service keyboard` \
             the colours Rigsapp remembers"
                .into(),
        ),
        _ => Err(usage_error()),
    }
}

/// Lights the keys of the device file one by one, in file order, to check the LED table.
fn test(keyboard: &mut OpenStreak, step_ms: u64) -> CliResult {
    let white = Rgb::new(0xFF, 0xFF, 0xFF);
    println!(
        "Lighting the {} keys one by one in white ({step_ms} ms each). Note any key that does not",
        keyboard.spec.keys.len()
    );
    println!("light up when its name is printed. Nothing is stored in the keyboard.");
    let mut all = KeyColours::default();
    for key in &keyboard.spec.keys {
        let mut colours = KeyColours::default();
        colours.set(key.led, white);
        all.set(key.led, white);
        keyboard.streak.show(&colours, FULL)?;
        println!("  0x{:02X}  {:<12} {}", key.led, key.id, key.name);
        let end = Instant::now() + Duration::from_millis(step_ms);
        while let Some(left) = end
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        {
            std::thread::sleep(left.min(KEEP_ALIVE));
            keyboard.streak.keep_alive()?;
        }
    }
    keyboard.streak.show(&all, FULL)?;
    println!("Now every key of the table is white: a key that stays dark is missing from the table.");
    println!("Press a key in this window to give the keyboard its own lighting back.");
    hold_until_a_key(keyboard)
}

/// The keyboard goes back to its own lighting by itself once nobody tells it to wait.
fn hold_until_a_key(keyboard: &mut OpenStreak) -> CliResult {
    let (pressed, wait) = mpsc::channel();
    // Ends with the program: `read_key` cannot be interrupted.
    std::thread::spawn(move || {
        let _ = console::read_key();
        let _ = pressed.send(());
    });
    while wait.recv_timeout(KEEP_ALIVE) == Err(RecvTimeoutError::Timeout) {
        keyboard.streak.keep_alive()?;
    }
    println!("The keyboard shows its own lighting again in a moment.");
    Ok(())
}

/// `memory`: the four profiles the keyboard keeps. Nothing is written in them here.
pub fn memory(keyboard: &mut OpenStreak, words: &[&str]) -> CliResult {
    let serial = keyboard.endpoint.serial.clone().filter(|serial| !serial.is_empty());
    let spec = &keyboard.spec;
    let streak = &mut keyboard.streak;
    match Args::new(words).positionals()?.as_slice() {
        [] | ["show"] => {
            for number in 1..=PROFILES {
                let read = streak.read(spec, Some(number))?;
                let used = if read.active == number { " (in use)" } else { "" };
                print_field(
                    &format!("Profile {number}"),
                    format!("{}{used}", summary(&read.content)),
                );
            }
            Ok(())
        }
        ["show", number] => {
            print_profile(spec, &streak.read(spec, Some(profile(number)?))?.content);
            Ok(())
        }
        ["backup"] => {
            let unit = Unit {
                spec,
                id: serial.as_deref(),
            };
            print_field("Backup", streak.backup(unit, &Safeguards::for_user()?)?.display());
            Ok(())
        }
        ["switch", number] => {
            let number = profile(number)?;
            streak.choose(number)?;
            println!("The keyboard uses its profile {number}.");
            Ok(())
        }
        _ => Err(usage_error()),
    }
}

fn profile(number: &str) -> Result<u8, Box<dyn std::error::Error>> {
    match number.parse::<u8>() {
        Ok(number @ 1..=PROFILES) => Ok(number),
        _ => Err(format!("this keyboard has profiles 1 to {PROFILES}, not \"{number}\"").into()),
    }
}

fn lighting(content: &OnboardContent) -> String {
    let Some(light) = &content.light else {
        return "a lighting Rigsapp does not know".to_owned();
    };
    let mut text = format!("{:?}", light.effect).to_lowercase();
    if light.effect == OnboardEffect::Still {
        return format!("{text}, {} keys lit", content.colours.len());
    }
    if !light.effect.styles().is_empty() {
        text += &format!(", {:?}", light.style()).to_lowercase();
    }
    for stop in &light.stops[..light.colours_used()] {
        text += &format!(" {}@{}", stop.colour, stop.at);
    }
    if light.effect.has_speed() {
        text += &format!(", speed {}", light.speed);
    }
    if light.effect.has_direction() {
        text += &format!(", {:?}", light.direction).to_lowercase();
    }
    if light.effect.reacts() && light.on_release {
        text += ", when let go";
    }
    text
}

/// What stands out of a profile, in a few words.
fn summary(content: &OnboardContent) -> String {
    let off = content
        .competition
        .as_ref()
        .map_or(0, |competition| competition.off.len());
    format!(
        "{}; {} keys changed, {} with Fn; {off} off in competition mode",
        lighting(content),
        content.normal.len(),
        content.function.len()
    )
}

fn print_profile(spec: &DeviceSpec, content: &OnboardContent) {
    print_field("Lighting", lighting(content));
    for key in &spec.keys {
        if let Some(colour) = content.colours.get(&key.id) {
            print_field("", format!("{}: {colour}", key.id));
        }
    }
    for (name, layer) in [("Keys", &content.normal), ("With Fn", &content.function)] {
        print_field(name, if layer.is_empty() { "nothing of their own" } else { "" });
        for (key, action) in layer {
            print_field("", format!("{key}: {}", action_text(action)));
        }
    }
    match &content.competition {
        None => print_field("Competition mode", "a form Rigsapp does not know"),
        Some(mode) => {
            let off: Vec<&str> = mode.off.iter().map(String::as_str).collect();
            let off = if off.is_empty() {
                "no key".to_owned()
            } else {
                off.join(", ")
            };
            let colour = if mode.random {
                "random".to_owned()
            } else {
                mode.colour.to_string()
            };
            let brightness = mode
                .brightness
                .map_or_else(String::new, |level| format!(", brightness {level}"));
            print_field("Competition mode", format!("{off} off; colour {colour}{brightness}"));
        }
    }
}

fn action_text(action: &OnboardAction) -> String {
    match action {
        OnboardAction::Key { key } => key.clone(),
        OnboardAction::Macro {
            strokes: Strokes(steps),
        } => {
            let steps = steps.iter().map(|step| match *step {
                Step::Key { usage, down } => {
                    let name = keyboard_name(usage).map_or_else(|| format!("0x{usage:02X}"), str::to_owned);
                    format!("{}{name}", if down { '+' } else { '-' })
                }
                Step::Wait { ms } => format!("{ms} ms"),
                _ => "?".to_owned(),
            });
            format!("macro {}", steps.collect::<Vec<_>>().join(" "))
        }
        OnboardAction::Unknown => "something Rigsapp does not know (left alone)".to_owned(),
    }
}
