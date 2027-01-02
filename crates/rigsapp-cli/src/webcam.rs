//! `webcam`: the settings of the webcams plugged in, read and set straight on the camera (no
//! video is started). What is set is kept, and given back by the service like the window's.

use std::error::Error;

use rigsapp_devices::webcam::background::{self, Kind, Module, Store, Wall};
use rigsapp_devices::webcam::presets::{Preset, Presets};
use rigsapp_devices::webcam::{self, Adjust, Adjustment, Camera, Control, Look, Reading, Saved, Setting, Settings};

use crate::{CliResult, usage_error};

pub fn run(args: &[&str]) -> CliResult {
    match args {
        [] | ["list"] => list(),
        ["set", rest @ ..] if !rest.is_empty() && rest.len() % 2 == 0 => {
            let mut settings = Settings::new();
            for pair in rest.chunks_exact(2) {
                let control = Control::from_id(pair[0]).ok_or_else(|| {
                    let ids: Vec<_> = Control::ALL.iter().map(|control| control.id()).collect();
                    format!("no setting is called '{}' ({})", pair[0], ids.join(", "))
                })?;
                settings.insert(control, setting(pair[1])?);
            }
            let (camera, readings) = only()?;
            for (control, asked) in &mut settings {
                let reading = readings
                    .iter()
                    .find(|reading| reading.control == *control)
                    .ok_or_else(|| format!("{} has no '{}' setting", camera.name, control.id()))?;
                if asked.auto {
                    if !reading.can_auto {
                        return Err(format!("'{}' has no automatic mode on this webcam", control.id()).into());
                    }
                    asked.value = reading.value;
                }
            }
            change(&camera, &readings, &settings)
        }
        ["look", id] => {
            let look = Look::from_id(id).ok_or_else(|| {
                let ids: Vec<_> = Look::ALL.iter().map(|look| look.id()).collect();
                format!("no look is called '{id}' ({})", ids.join(", "))
            })?;
            let (camera, readings) = only()?;
            change(&camera, &readings, &look.settings(&readings))
        }
        ["reset"] => {
            let (camera, readings) = only()?;
            change(&camera, &readings, &webcam::defaults(&readings))?;
            Saved::forget(&Saved::path()?, &camera.key)?;
            Store::new()?.set_adjust(&Adjust::default())?;
            Ok(())
        }
        ["adjust"] => adjustments(),
        ["adjust", rest @ ..] if rest.len() % 2 == 0 => {
            let store = Store::new()?;
            let mut adjust = store.adjust();
            for pair in rest.chunks_exact(2) {
                let adjustment = Adjustment::from_id(pair[0]).ok_or_else(|| {
                    let ids: Vec<_> = Adjustment::ALL.iter().map(|adjustment| adjustment.id()).collect();
                    format!("no adjustment is called '{}' ({})", pair[0], ids.join(", "))
                })?;
                let (min, max, _) = adjustment.range();
                let value = pair[1].parse().ok().filter(|value| (min..=max).contains(value));
                let value = value.ok_or_else(|| format!("'{}' goes from {min} to {max}", adjustment.id()))?;
                adjust.set(adjustment, value);
            }
            store.set_adjust(&adjust)?;
            adjustments()
        }
        ["preset"] => {
            let presets = Presets::load(&Presets::path()?)?;
            for camera in webcam::list()? {
                println!("{}:", camera.name);
                for (name, _) in presets.of(&camera.key) {
                    println!("  {name}");
                }
            }
            Ok(())
        }
        ["preset", action @ ("save" | "use" | "delete"), name] => {
            let (camera, readings) = only()?;
            let (path, store) = (Presets::path()?, Store::new()?);
            let mut presets = Presets::load(&path)?;
            match *action {
                "save" => {
                    presets.add(
                        &camera.key,
                        name,
                        Preset::of(&readings, &store.adjust(), &store.choice()),
                    )?;
                    presets.save(&path)?;
                }
                "delete" => {
                    presets.remove(&camera.key, name);
                    presets.save(&path)?;
                }
                _ => {
                    let preset = presets.of(&camera.key).find(|(of, _)| of == name);
                    let (_, preset) = preset.ok_or_else(|| format!("no preset is called '{name}'"))?;
                    store.set_adjust(&preset.adjust())?;
                    if let Some(background) = preset.background(&store.choice()) {
                        store.choose(&background)?;
                    }
                    change(&camera, &readings, &preset.settings)?;
                }
            }
            Ok(())
        }
        ["restore"] => {
            for camera in webcam::restore()? {
                let count = camera.result.map_err(|error| format!("{}: {error}", camera.name))?;
                println!("{}: {count} setting(s) given back.", camera.name);
            }
            Ok(())
        }
        ["background"] => backgrounds(),
        ["background", rest @ ..] => {
            let store = Store::new()?;
            let mut choice = store.choice();
            match rest {
                ["off"] => choice.kind = Kind::Off,
                ["blur", strength] => {
                    choice.kind = Kind::Blur;
                    choice.strength = strength
                        .parse()
                        .ok()
                        .filter(|strength| (1..=100).contains(strength))
                        .ok_or_else(|| format!("'{strength}' is not a blur from 1 to 100"))?;
                }
                ["picture"] => choice.kind = Kind::Own,
                [id] => {
                    let wall = Wall::from_id(id).ok_or_else(|| {
                        let ids: Vec<_> = Wall::ALL.iter().map(|wall| wall.id()).collect();
                        format!("no background is called '{id}' ({})", ids.join(", "))
                    })?;
                    choice.kind = Kind::Wall;
                    choice.wall = wall.id().to_owned();
                }
                _ => return Err(usage_error()),
            }
            store.choose(&choice)?;
            backgrounds()
        }
        _ => Err(usage_error()),
    }
}

/// What Rigsapp does to the pictures itself. Programs receive it like a background.
fn adjustments() -> CliResult {
    let adjust = Store::new()?.adjust();
    for adjustment in Adjustment::ALL {
        let (min, max, default) = adjustment.range();
        println!(
            "  {:<14} {:>4}   from {min} to {max}, default {default}",
            adjustment.id(),
            adjust.get(adjustment)
        );
    }
    Ok(())
}

/// The background chosen, and which webcams give it to the programs that film. Turning that on
/// takes an administrator's agreement: only the window asks for it.
fn backgrounds() -> CliResult {
    let choice = Store::new()?.choice();
    let chosen = match choice.kind {
        Kind::Off => "none".to_owned(),
        Kind::Blur => format!("blur, {} out of 100", choice.strength),
        Kind::Wall => choice.wall,
        Kind::Own => format!("your picture ({})", choice.own),
    };
    println!("Background: {chosen}");
    for camera in webcam::list()? {
        let state = match background::module(&camera) {
            Ok(Module::Present) => "every program receives it".to_owned(),
            Ok(Module::Outdated) => "every program receives it, from an older module".to_owned(),
            Ok(Module::Absent) => "only Rigsapp's preview shows it (turn it on in the window)".to_owned(),
            Err(error) => format!("not known: {error}"),
        };
        println!("{}: {state}", camera.name);
    }
    Ok(())
}

fn setting(text: &str) -> Result<Setting, Box<dyn Error>> {
    if text == "auto" {
        return Ok(Setting { value: 0, auto: true });
    }
    let value = text
        .parse()
        .map_err(|_| format!("'{text}' is neither a whole number nor 'auto'"))?;
    Ok(Setting { value, auto: false })
}

fn list() -> CliResult {
    let cameras = webcam::list()?;
    if cameras.is_empty() {
        println!("No webcam plugged in.");
    }
    for camera in cameras {
        println!("{} [{}]", camera.name, camera.key);
        // One that cannot be read does not hide the others.
        match webcam::open(&camera).and_then(|mut port| webcam::read(&mut port)) {
            Ok(readings) => show(&readings),
            Err(error) => println!("  not read: {error}"),
        }
    }
    Ok(())
}

fn show(readings: &[Reading]) {
    for reading in readings {
        let range = reading.range;
        let default = range
            .default
            .map_or_else(|| "unknown".to_owned(), |value| value.to_string());
        let auto = match (reading.auto, reading.can_auto) {
            (true, _) => ", automatic now",
            (false, true) => ", can be automatic",
            (false, false) => "",
        };
        println!(
            "  {:<14} {:>6}   from {} to {} by {}, default {default}{auto}",
            reading.control.id(),
            reading.value,
            range.min,
            range.max,
            range.step
        );
    }
}

/// The webcam plugged in: with several, the window chooses.
fn only() -> Result<(Camera, Vec<Reading>), Box<dyn Error>> {
    let mut cameras = webcam::list()?;
    if cameras.len() > 1 {
        return Err("several webcams are plugged in: choose the one to set in Rigsapp's window".into());
    }
    let camera = cameras.pop().ok_or("no webcam plugged in")?;
    let readings = webcam::read(&mut webcam::open(&camera)?)?;
    Ok((camera, readings))
}

fn change(camera: &Camera, readings: &[Reading], settings: &Settings) -> CliResult {
    let mut port = webcam::open(camera)?;
    let (_, refused) = webcam::apply(&mut port, readings, settings);
    let mut kept = settings.clone();
    for (control, _) in &refused {
        kept.remove(control);
    }
    if !kept.is_empty() {
        Saved::keep(&Saved::path()?, &camera.key, &kept)?;
    }
    println!("{}, read again:", camera.name);
    show(&webcam::read(&mut port)?);
    if refused.is_empty() {
        return Ok(());
    }
    let refused: Vec<_> = refused
        .iter()
        .map(|(control, error)| format!("{}: {error}", control.id()))
        .collect();
    Err(format!("the webcam refused {}", refused.join("; ")).into())
}
