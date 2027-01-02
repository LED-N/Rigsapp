//! `profiles`: Rigsapp's own profiles, what to set on each device, applied together (the
//! profiles stored in a mouse are `memory.rs`). The work is in `rigsapp_devices`: here are
//! the words and the output.
//!
//! `apply` goes through the service when it runs: it then knows the active profile at once,
//! and applies the keyboard's colours again when it comes back.

use std::error::Error;
use std::time::Duration;

use rigsapp_audio::preset::{Origin, find_preset, user_preset_dir};
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_devices::apply::{self, Outcome, PartReport};
use rigsapp_devices::keys;
use rigsapp_devices::open::Family;
use rigsapp_devices::profiles::{self, DeviceSettings, MicrophoneSettings, Profile};
use rigsapp_hid::color::Rgb;
use rigsapp_ipc::{PartOutcome, PartResult, ReplyBody, RequestBody};

use crate::args::Args;
use crate::device::print_field;
use crate::memory::parse_number;
use crate::pointer;
use crate::service;
use crate::{CliResult, usage_error};

/// How long the service may take to apply a profile: it talks to each device, and storing a
/// keyboard's colours reads and writes its memory.
const APPLY_TIME: Duration = Duration::from_secs(30);
/// The part of a profile that is Windows' own settings.
const WINDOWS: &str = "windows";

pub fn run(words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let store = args.flag("--store");
    let brightness = args.option::<u8>("--brightness")?;
    let positionals = args.positionals()?;
    let command = positionals.first().copied().unwrap_or("list");
    if store && command != "apply" {
        return Err("--store only goes with `profiles apply`".into());
    }
    if brightness.is_some() && command != "set" {
        return Err("--brightness only goes with `profiles set`".into());
    }
    match positionals.as_slice() {
        [] | ["list"] => list(),
        ["show", name] => show(name),
        ["apply", name] => apply(name, store),
        ["programs", name, programs @ ..] if !programs.is_empty() => set_programs(name, programs),
        ["set", name, part, values @ ..] => set(name, part, values, brightness),
        ["unset", name, part] => unset(name, part),
        ["delete", name] => delete(name),
        _ => Err(usage_error()),
    }
}

fn list() -> CliResult {
    let db = DeviceDb::builtin()?;
    let listed = profiles::list()?;
    let folder = profiles::folder()?;
    if listed.is_empty() {
        println!("No profile yet. Create one with `rigsapp-cli profiles set <name> …` (see `rigsapp-cli help`).");
        println!("They will be in {}", folder.display());
        return Ok(());
    }
    let active = profiles::active()?;
    for profile in &listed {
        let is_active = active
            .as_deref()
            .is_some_and(|active| active.eq_ignore_ascii_case(&profile.name));
        println!("{}{}", profile.name, if is_active { "  (active)" } else { "" });
        match &profile.profile {
            Ok(settings) if settings.is_empty() => println!("  sets nothing"),
            Ok(settings) => print_rows("  ", &describe(settings, &db)),
            Err(error) => println!("  unreadable: {}", first_line(error)),
        }
    }
    println!();
    println!(
        "In {}. Apply one with: rigsapp-cli profiles apply <name>",
        folder.display()
    );
    Ok(())
}

fn show(name: &str) -> CliResult {
    let db = DeviceDb::builtin()?;
    let listed = profiles::load(name)?;
    print_field("Profile", &listed.name);
    print_field("File", listed.path.display());
    let profile = listed.profile.map_err(|error| unreadable(&listed.path, &error))?;
    println!();
    if profile.is_empty() {
        println!("It sets nothing: every device stays as it is.");
    }
    print_rows("", &describe(&profile, &db));
    if let Err(error) = profile.check(&db) {
        println!();
        println!("It cannot be applied as it is: {error}");
    }
    Ok(())
}

/// Applies a profile and makes it the active one: through the service when it runs, here
/// otherwise.
fn apply(name: &str, store: bool) -> CliResult {
    let (profile, parts, by) = match service::running()? {
        Some(mut client) => {
            let request = RequestBody::ApplyProfile {
                name: name.to_owned(),
                store,
            };
            match client.request_waiting(request, APPLY_TIME)? {
                ReplyBody::ProfileApplied { profile, parts } => {
                    (profile, parts.into_iter().map(part_report).collect(), "by the service")
                }
                other => return Err(format!("unexpected answer from the service: {other:?}").into()),
            }
        }
        None => {
            let mut applied = apply::apply_named(name, store)?;
            if !applied.room.is_empty() {
                applied.parts.push(PartReport {
                    part: "Headset sound and lights".to_owned(),
                    outcome: Outcome::Skipped("Rigsapp's service does it, and is not running".to_owned()),
                });
            }
            (applied.profile, applied.parts, "here (the service is not running)")
        }
    };
    print_field("Profile", format!("{profile}, applied {by}"));
    println!();
    if parts.is_empty() {
        println!("It sets nothing: every device stays as it is.");
    }
    let mut rows = Vec::new();
    let mut failed = 0;
    for PartReport { part, outcome } in &parts {
        match outcome {
            Outcome::Applied(lines) => {
                for (index, line) in lines.iter().enumerate() {
                    let label = if index == 0 { part.clone() } else { String::new() };
                    rows.push((label, line.clone()));
                }
            }
            Outcome::Skipped(reason) => rows.push((part.clone(), format!("skipped: {reason}"))),
            Outcome::Failed(error) => {
                failed += 1;
                rows.push((part.clone(), format!("NOT APPLIED: {error}")));
            }
        }
    }
    print_rows("", &rows);
    if failed > 0 {
        return Err(format!("{failed} of the {} parts of the profile were not applied", parts.len()).into());
    }
    Ok(())
}

fn part_report(result: PartResult) -> PartReport {
    PartReport {
        part: result.part,
        outcome: match result.outcome {
            PartOutcome::Applied { lines } => Outcome::Applied(lines),
            PartOutcome::Skipped { reason } => Outcome::Skipped(reason),
            PartOutcome::Failed { error } => Outcome::Failed(error),
            PartOutcome::Unknown => {
                Outcome::Failed("an outcome this program does not know (the service is newer)".to_owned())
            }
        },
    }
}

/// `set <name> microphone <preset>`, `set <name> <mouse> <n>`, or
/// `set <name> <keyboard> <keys> <RRGGBB>… [--brightness <0-3>]`. Creates the profile if needed.
fn set(name: &str, part: &str, values: &[&str], brightness: Option<u8>) -> CliResult {
    let db = DeviceDb::builtin()?;
    let (name, mut profile) = load_or_new(name)?;
    if is_microphone(part) {
        let [preset] = values else {
            return Err("expected one preset: `rigsapp-cli profiles set <name> microphone <preset>`".into());
        };
        if brightness.is_some() {
            return Err("--brightness is for a keyboard".into());
        }
        profile.microphone = Some(MicrophoneSettings {
            preset: preset_reference(preset)?,
        });
    } else if part == WINDOWS {
        if brightness.is_some() {
            return Err("--brightness is for a keyboard".into());
        }
        profile.windows = Some(pointer::parse(values)?);
    } else {
        let spec = find_device(&db, part)?;
        let settings = match Family::of(spec.protocol) {
            Family::Hidpp | Family::Rongyuan => {
                let [number] = values else {
                    return Err(format!(
                        "expected the {}'s onboard profile number: `rigsapp-cli profiles set <name> {} <n>`",
                        spec.name, spec.id
                    )
                    .into());
                };
                if brightness.is_some() {
                    return Err("--brightness is for a keyboard".into());
                }
                DeviceSettings {
                    onboard: Some(parse_number(number)?),
                    ..DeviceSettings::default()
                }
            }
            Family::CorsairNxp | Family::CorsairLive | Family::Apex | Family::Streak => {
                let mut settings = profile.devices.get(&spec.id).cloned().unwrap_or_default();
                if values.is_empty() && brightness.is_none() {
                    return Err(format!(
                        "expected <keys> <RRGGBB> pairs and/or --brightness: `rigsapp-cli profiles set <name> {} all 202020 z,q,s,d ff0000`",
                        spec.id
                    )
                    .into());
                }
                if !values.is_empty() {
                    keys::parse_changes(&spec, values)?;
                    settings.colours = values
                        .chunks_exact(2)
                        .map(|pair| Ok((pair[0].to_owned(), pair[1].parse::<Rgb>()?.to_string())))
                        .collect::<Result<_, String>>()?;
                }
                if brightness.is_some() {
                    settings.brightness = brightness;
                }
                settings
            }
        };
        profile.devices.insert(spec.id.clone(), settings);
    }
    save(&name, &profile, &db)
}

/// The programs the profile is applied for by itself; `none`: it no longer is.
fn set_programs(name: &str, programs: &[&str]) -> CliResult {
    let db = DeviceDb::builtin()?;
    let (name, mut profile) = load_or_new(name)?;
    profile.programs = match programs {
        ["none"] => Vec::new(),
        programs => programs.iter().map(|&program| program.to_owned()).collect(),
    };
    save(&name, &profile, &db)
}

/// Leaves a device (or the microphone) out of a profile: applying it no longer touches it.
fn unset(name: &str, part: &str) -> CliResult {
    let db = DeviceDb::builtin()?;
    let listed = profiles::load(name)?;
    let mut profile = listed.profile.map_err(|error| unreadable(&listed.path, &error))?;
    let removed = if is_microphone(part) {
        profile.microphone.take().is_some()
    } else if part == WINDOWS {
        profile.windows.take().is_some()
    } else if part == "headset" {
        profile.headset.take().is_some()
    } else if part == "webcam" {
        profile.webcam.take().is_some()
    } else if part == "lights" {
        profile.lights.take().is_some()
    } else {
        // A device the database no longer knows can still be removed by its id.
        let id = db.find_id(part).map_or(part, |spec| spec.id.as_str());
        profile.devices.remove(id).is_some()
    };
    if !removed {
        println!("Profile \"{}\" leaves {part} out already: nothing to do.", listed.name);
        return Ok(());
    }
    save(&listed.name, &profile, &db)
}

fn delete(name: &str) -> CliResult {
    let path = profiles::delete(name)?;
    print_field("Deleted", path.display());
    tell_service()?;
    Ok(())
}

/// The service, if it runs, looks again at which profile is for the program in front.
fn tell_service() -> CliResult {
    if let Some(mut client) = service::running()? {
        client.request(RequestBody::ProfilesChanged)?;
    }
    Ok(())
}

/// The profile named `name` (with the case of its file), or a new empty one.
fn load_or_new(name: &str) -> Result<(String, Profile), Box<dyn Error>> {
    profiles::check_name(name)?;
    let found = profiles::list()?
        .into_iter()
        .find(|listed| listed.name.eq_ignore_ascii_case(name));
    match found {
        Some(listed) => {
            let profile = listed.profile.map_err(|error| unreadable(&listed.path, &error))?;
            Ok((listed.name, profile))
        }
        None => Ok((name.to_owned(), Profile::default())),
    }
}

/// Checks the profile as `apply` would, then writes it and shows what it sets.
fn save(name: &str, profile: &Profile, db: &DeviceDb) -> CliResult {
    profile.check(db)?;
    let path = profiles::save(name, profile)?;
    tell_service()?;
    print_field("Profile", name);
    print_field("Saved", path.display());
    if profile.is_empty() {
        println!();
        println!("It sets nothing now. `rigsapp-cli profiles delete {name}` removes it.");
        return Ok(());
    }
    println!();
    print_rows("", &describe(profile, db));
    Ok(())
}

/// Labels and values, the values lined up after the widest label (device names are longer
/// than the usual label column).
fn print_rows(indent: &str, rows: &[(String, String)]) {
    let width = rows.iter().map(|(label, _)| label.chars().count()).max().unwrap_or(0) + 2;
    for (label, value) in rows {
        println!("{indent}{label:<width$}{value}");
    }
}

fn clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// What a profile sets, one line per part: (device name or "Microphone", settings).
fn describe(profile: &Profile, db: &DeviceDb) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    for (id, settings) in &profile.devices {
        let Some(spec) = rigsapp_devices::open::target_spec(db, id) else {
            parts.push((id.clone(), "unknown device".to_owned()));
            continue;
        };
        let mut what = Vec::new();
        if let Some(onboard) = settings.onboard {
            what.push(format!("onboard profile {onboard}"));
        }
        if !matches!(Family::of(spec.protocol), Family::Hidpp | Family::Rongyuan) {
            if settings.colours.is_empty() {
                what.push("every key off".to_owned());
            } else {
                let pairs: Vec<String> = settings
                    .colours
                    .iter()
                    .map(|(keys, colour)| format!("{keys} {colour}"))
                    .collect();
                what.push(pairs.join(", "));
            }
            if let Some(brightness) = settings.brightness {
                what.push(format!("brightness {brightness}"));
            }
        }
        parts.push((spec.name.clone(), what.join(", ")));
    }
    if let Some(microphone) = &profile.microphone {
        parts.push(("Microphone".to_owned(), format!("preset {}", microphone.preset)));
    }
    if let Some(windows) = &profile.windows {
        let settings: Vec<String> = pointer::describe(windows)
            .into_iter()
            .map(|(name, value)| format!("{name} {value}"))
            .collect();
        parts.push(("Windows".to_owned(), settings.join(", ")));
    }
    if let Some(headset) = &profile.headset {
        let volume = headset.volume.map(|volume| format!("volume {volume} %"));
        let bands = headset.bands.map(|bands| format!("equalizer {bands:?} dB"));
        let what: Vec<String> = volume.into_iter().chain(bands).collect();
        parts.push(("Headset".to_owned(), what.join(", ")));
    }
    if let Some(webcam) = &profile.webcam {
        parts.push(("Webcam".to_owned(), format!("background {}", webcam.background)));
    }
    if let Some(lights) = &profile.lights {
        let what = if lights.together {
            "every device the same"
        } else {
            "each device its own"
        };
        parts.push(("Lights".to_owned(), what.to_owned()));
    }
    if let Some(hours) = &profile.hours {
        parts.push((
            "By itself".to_owned(),
            format!("every day from {} to {}", clock(hours.from()), clock(hours.until())),
        ));
    }
    if !profile.programs.is_empty() {
        parts.push((
            "By itself".to_owned(),
            format!("while {} is in front", profile.programs.join(" or ")),
        ));
    }
    parts
}

fn is_microphone(part: &str) -> bool {
    part.eq_ignore_ascii_case("microphone") || part.eq_ignore_ascii_case("mic")
}

fn find_device(db: &DeviceDb, id: &str) -> Result<DeviceSpec, String> {
    rigsapp_devices::open::target_spec(db, id).ok_or_else(|| {
        let known: Vec<&str> = db.devices().iter().map(|spec| spec.id.as_str()).collect();
        format!(
            "unknown device \"{id}\": expected microphone or a device id ({})",
            known.join(", ")
        )
    })
}

/// A preset as the profile keeps it: its name, or the full path of a preset file (a relative
/// path would depend on the folder `apply` runs from).
fn preset_reference(preset: &str) -> Result<String, Box<dyn Error>> {
    let source = find_preset(preset, user_preset_dir().as_deref())?;
    Ok(match &source.origin {
        Origin::File(file) => std::path::absolute(file)?.display().to_string(),
        Origin::BuiltIn(_) | Origin::User(_) => source.name.clone(),
    })
}

fn unreadable(path: &std::path::Path, error: &str) -> String {
    format!("{} cannot be read ({error}): fix the file or delete it", path.display())
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}
