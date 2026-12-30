//! `rigsapp-cli service lights …`: the same light on every device, through the service, as the
//! interface sets it.

use std::error::Error;

use rigsapp_core::light_show::{SCENES, scene};
use rigsapp_core::light_sync::{BRIGHTNESS, Follows, Look, PERIODS, Pattern, Sync};
use rigsapp_ipc::{Client, ReplyBody, RequestBody};

use super::{connect, current_state, done, print_warnings, switch};
use crate::device::print_field;
use crate::{CliResult, usage_error};

pub fn run(args: &[&str]) -> CliResult {
    let mut client = connect()?;
    if !args.is_empty() {
        let lights = current_state(&mut client)?.lights;
        let mut sync = lights.sync;
        match args {
            ["follow", number, value] => {
                let place = number.parse::<usize>().ok().and_then(|number| number.checked_sub(1));
                let device = place
                    .and_then(|place| lights.devices.get(place))
                    .ok_or_else(|| format!("no device {number}: `rigsapp-cli service lights` lists them"))?;
                if switch(value)? {
                    sync.left_out.remove(&device.id);
                } else {
                    sync.left_out.insert(device.id.clone());
                }
            }
            _ => change(&mut sync, args)?,
        }
        match client.request(RequestBody::SetLightSync { sync })? {
            ReplyBody::Error { message } => return Err(message.into()),
            reply => print_warnings(done(reply)?),
        }
    }
    print(&mut client)
}

fn change(sync: &mut Sync, args: &[&str]) -> CliResult {
    match args {
        ["look"] => {
            let names: Vec<&str> = SCENES.iter().map(|scene| scene.id).collect();
            return Err(format!("the looks are: {}", names.join(", ")).into());
        }
        ["look", name] => {
            let scene =
                scene(name).ok_or_else(|| format!("no look is named \"{name}\": `service lights look` lists them"))?;
            sync.look = Look::of_scene(scene, sync.look.brightness);
            sync.on = true;
        }
        [value] if !matches!(*value, "cycle" | "wave") => sync.on = switch(value)?,
        _ => change_look(&mut sync.look, args)?,
    }
    Ok(())
}

/// `fixed <RRGGBB>`, `breathing <RRGGBB> [<seconds>]`, `cycle|wave [<seconds>]`,
/// `brightness <percent>`.
pub fn change_look(look: &mut Look, args: &[&str]) -> CliResult {
    match args {
        ["brightness", percent] => {
            let percent = percent.trim_end_matches('%').parse().ok();
            look.brightness = percent
                .filter(|percent| BRIGHTNESS.contains(percent))
                .ok_or_else(usage_error)?;
        }
        [pattern @ ("fixed" | "breathing"), colour, round @ ..] => {
            look.pattern = match *pattern {
                "fixed" => Pattern::Fixed,
                _ => Pattern::Breathing,
            };
            look.colour = colour.parse()?;
            look.scene = None;
            set_round(look, round)?;
        }
        ["cycle", round @ ..] => {
            look.pattern = Pattern::Cycle;
            look.scene = None;
            set_round(look, round)?;
        }
        ["wave", round @ ..] => {
            look.pattern = Pattern::Wave;
            look.scene = None;
            set_round(look, round)?;
        }
        _ => return Err(usage_error()),
    }
    Ok(())
}

fn set_round(look: &mut Look, round: &[&str]) -> CliResult {
    let seconds: f32 = match round {
        [] => return Ok(()),
        [seconds] => seconds.parse().map_err(|_| usage_error())?,
        _ => return Err(usage_error()),
    };
    // A cast from `f32` to `u16` stops at both ends in Rust.
    let period = (seconds * 1000.0).round() as u16;
    if !PERIODS.contains(&period) {
        return Err("one round takes 1 to 20 seconds".into());
    }
    look.period_ms = period;
    Ok(())
}

/// A light in a few words.
pub fn described(look: &Look) -> String {
    if let Some(scene) = &look.scene {
        let seconds = f32::from(look.period_ms) / 1000.0;
        return format!(
            "the look {}, one round in {seconds} s, {} %",
            scene.scene().id,
            look.brightness
        );
    }
    let colour = match look.pattern.has_colour() {
        true => format!(" {}", look.colour),
        false => String::new(),
    };
    let round = match look.pattern.moves() {
        true => format!(", one round in {} s", f32::from(look.period_ms) / 1000.0),
        false => String::new(),
    };
    format!("{}{colour}{round}, {} %", name(look.pattern), look.brightness)
}

fn name(pattern: Pattern) -> &'static str {
    match pattern {
        Pattern::Fixed => "fixed",
        Pattern::Breathing => "breathing",
        Pattern::Cycle => "cycle",
        Pattern::Wave => "wave",
    }
}

fn print(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let lights = current_state(client)?.lights;
    let on = if lights.sync.on { "on" } else { "off" };
    print_field("Same light", on);
    print_field("Light", described(&lights.sync.look));
    if lights.devices.is_empty() {
        println!("No device with lights Rigsapp can set.");
    }
    for (index, device) in lights.devices.iter().enumerate() {
        let left_out = lights.sync.left_out.contains(&device.id);
        let how = match device.follows {
            Follows::NeedsFans => "lit only while Rigsapp turns its fans (`service cooling set`)".to_owned(),
            Follows::NeedsHelper => "to turn on once, on the page PC case".to_owned(),
            Follows::Not => "keeps its own light (it would store every change)".to_owned(),
            _ if left_out => "left out".to_owned(),
            Follows::Exactly => "follows".to_owned(),
            Follows::Nearly(pattern) => format!("follows, with {}", name(pattern)),
        };
        let after = if device.keeps_last && device.follows.can() {
            "; may keep its last colour until the PC is turned off"
        } else {
            ""
        };
        println!("{}. {}: {how}{after}", index + 1, device.name);
    }
    Ok(())
}
