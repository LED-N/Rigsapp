//! `rigsapp-cli service lamps …`: the connected lamps of the room, through the service, as the
//! interface links and sets them.

use std::collections::BTreeSet;
use std::error::Error;
use std::thread;
use std::time::Duration;

use rigsapp_core::lamps::{Glow, KELVINS, Lamp, LampLight, full};
use rigsapp_core::light_sync::{Look, Pattern};
use rigsapp_ipc::{Client, LampsDetails, ReplyBody, RequestBody};

use super::lights::{change_look, described};
use super::{connect, switch};
use crate::{CliResult, usage_error};

/// A lamp takes a few seconds not to answer.
const PATIENCE: Duration = Duration::from_secs(30);

pub fn run(args: &[&str]) -> CliResult {
    let mut client = connect()?;
    let now = ask(&mut client, RequestBody::Lamps)?;
    let after = match args {
        [] => now,
        ["search", at @ ..] => {
            let (at, ask_maker) = match at {
                [] => (None, false),
                ["philips"] => (None, true),
                [address] => (Some((*address).to_owned()), false),
                _ => return Err(usage_error()),
            };
            println!("Looking on this network for a few seconds...");
            ask(&mut client, RequestBody::SearchLamps { at, ask_maker })?;
            wait(&mut client, |details| details.searching)?
        }
        ["link", number] => {
            let found = nth(&now.found, number)?;
            if found.brand.has_button() {
                println!("Press the button of \"{}\" (a Nanoleaf: hold it for 7 s).", found.name);
            }
            let found = found.id.clone();
            ask(&mut client, RequestBody::LinkLamps { found })?;
            let after = wait(&mut client, |details| details.linking.is_some())?;
            if let Some(problem) = after.problem {
                return Err(problem.into());
            }
            after
        }
        ["unlink", number] => {
            let linked = nth(&now.linked, number)?.id.clone();
            ask(&mut client, RequestBody::UnlinkLamps { linked })?
        }
        ["follow", value] => {
            let (on, left_out) = (switch(value)?, now.left_out);
            ask(&mut client, RequestBody::FollowLamps { on, left_out })?
        }
        ["scene", number] => {
            let scene = nth(&now.scenes, number)?.id.clone();
            ask(&mut client, RequestBody::PlayLampScene { scene })?
        }
        ["leave", number, value] => {
            let mut left_out: BTreeSet<String> = now.left_out.iter().cloned().collect();
            let lamp = nth(&now.lamps, number)?.id.clone();
            if switch(value)? {
                left_out.insert(lamp);
            } else {
                left_out.remove(&lamp);
            }
            let (on, left_out) = (now.follow, left_out.into_iter().collect());
            ask(&mut client, RequestBody::FollowLamps { on, left_out })?
        }
        [which, light @ ..] => {
            let lamps = match *which {
                "all" => now.lamps.iter().filter(|lamp| lamp.reachable).collect(),
                number => vec![nth(&now.lamps, number)?],
            };
            let change = |lamp: &Lamp| Ok((lamp.id.clone(), changed(&lamp.light, light)?));
            let lights = lamps.into_iter().map(change).collect::<Result<_, Box<dyn Error>>>()?;
            ask(&mut client, RequestBody::SetLamps { lights })?
        }
    };
    print(&after);
    Ok(())
}

fn ask(client: &mut Client, request: RequestBody) -> Result<LampsDetails, Box<dyn Error>> {
    match client.request_waiting(request, PATIENCE)? {
        ReplyBody::Lamps(details) => Ok(*details),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(format!("unexpected reply: {other:?}").into()),
    }
}

fn wait(client: &mut Client, busy: impl Fn(&LampsDetails) -> bool) -> Result<LampsDetails, Box<dyn Error>> {
    loop {
        thread::sleep(Duration::from_secs(1));
        let details = ask(client, RequestBody::Lamps)?;
        if !busy(&details) {
            return Ok(details);
        }
    }
}

fn nth<'a, T>(list: &'a [T], number: &str) -> Result<&'a T, Box<dyn Error>> {
    (number.parse::<usize>().ok())
        .and_then(|number| list.get(number.checked_sub(1)?))
        .ok_or_else(|| format!("no number {number}: `rigsapp-cli service lamps` lists them").into())
}

/// `on|off`, `white <kelvin>`, `brightness <1-100>`, `effect <name>`, or a light of
/// [`change_look`].
fn changed(now: &LampLight, args: &[&str]) -> Result<LampLight, Box<dyn Error>> {
    let mut light = LampLight {
        on: true,
        ..now.clone()
    };
    match args {
        [value @ ("on" | "off")] => light.on = switch(value)?,
        ["white", kelvin] => {
            let kelvin = kelvin.parse().ok().filter(|kelvin| KELVINS.contains(kelvin));
            light.glow = Glow::White {
                kelvin: kelvin.ok_or_else(usage_error)?,
            };
        }
        ["brightness", percent] => {
            let percent = percent.trim_end_matches('%').parse().ok();
            light.brightness = percent
                .filter(|percent| (1..=100).contains(percent))
                .ok_or_else(usage_error)?;
        }
        ["effect", name] => light.glow = Glow::Own((*name).to_owned()),
        _ => {
            let mut look = Look::default();
            change_look(&mut look, args)?;
            light.glow = LampLight::of_look(&look).glow;
            if look.pattern.has_colour() {
                // A darker colour is a dimmer lamp.
                let share = full(look.colour).1;
                if share < 1.0 {
                    light.brightness = ((share * 100.0).round() as u8).max(1);
                }
            }
        }
    }
    Ok(light)
}

fn print(details: &LampsDetails) {
    if details.linked.is_empty() {
        println!("No lamp is linked: `rigsapp-cli service lamps search`, then `link <n>`.");
    }
    for (index, link) in details.linked.iter().enumerate() {
        let problem = link
            .problem
            .map_or_else(String::new, |problem| format!(": {problem:?}"));
        println!("Linked {}. {} ({:?}){problem}", index + 1, link.name, link.brand);
        if link.smoother_again {
            println!("  Its effects can be smoother: link it again in Rigsapp, on the lamps page.");
        }
    }
    for (index, found) in details.found.iter().enumerate() {
        println!(
            "Found {}. {} ({:?}, {})",
            index + 1,
            found.name,
            found.brand,
            found.host
        );
    }
    if details.follow {
        println!("They show the light of all the devices (`rigsapp-cli service lights`).");
    }
    for (index, lamp) in details.lamps.iter().enumerate() {
        let room = lamp.room.as_ref().map_or_else(String::new, |room| format!(", {room}"));
        let left_out = if details.follow && details.left_out.contains(&lamp.id) {
            ", left out"
        } else {
            ""
        };
        println!("{}. {}{room}: {}{left_out}", index + 1, lamp.name, said(lamp));
        if !lamp.effects.is_empty() {
            println!("   effects: {}", lamp.effects.join(", "));
        }
    }
    for (index, scene) in details.scenes.iter().enumerate() {
        let room = scene.room.as_ref().map_or_else(String::new, |room| format!("{room}, "));
        println!("Scene {}. {room}{}", index + 1, scene.name);
    }
}

fn said(lamp: &Lamp) -> String {
    let light = &lamp.light;
    if !lamp.reachable {
        return "does not answer".to_owned();
    }
    if !light.on {
        return "off".to_owned();
    }
    match &light.glow {
        Glow::White { kelvin } => format!("white {kelvin} K, {} %", light.brightness),
        Glow::Own(effect) => format!("its own effect {effect}, {} %", light.brightness),
        Glow::Colour(colour) => described(&Look {
            pattern: Pattern::Fixed,
            colour: *colour,
            brightness: light.brightness,
            ..Look::default()
        }),
        Glow::Moves {
            pattern,
            colour,
            period_ms,
        } => described(&Look {
            pattern: *pattern,
            colour: *colour,
            period_ms: *period_ms,
            brightness: light.brightness,
            scene: None,
        }),
        Glow::Painted { scene, .. } => format!("the look {}, {} %", scene.scene().id, light.brightness),
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::light_show::Colour;

    use super::*;

    #[test]
    fn lights_are_read_as_typed() {
        let now = LampLight {
            on: false,
            brightness: 60,
            glow: Glow::White { kelvin: 2700 },
        };
        let on = changed(&now, &["on"]).unwrap();
        assert!(on.on && on.glow == now.glow);
        assert_eq!(
            changed(&now, &["white", "4000"]).unwrap().glow,
            Glow::White { kelvin: 4000 }
        );
        let dim = changed(&now, &["fixed", "800000"]).unwrap();
        assert_eq!((dim.glow, dim.brightness), (Glow::Colour(Colour([255, 0, 0])), 50));
        assert!(changed(&now, &["cycle", "4"]).unwrap().glow.moves());
        for wrong in [&["white", "9"][..], &["brightness", "0"], &["blink"], &[]] {
            assert!(changed(&now, wrong).is_err(), "{wrong:?}");
        }
    }
}
