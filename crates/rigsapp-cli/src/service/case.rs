//! `rigsapp-cli service case …`: the lights inside the PC, each with a light of its own, through
//! the service, as the interface sets them.

use std::error::Error;

use rigsapp_core::light_sync::{LightProblem, Look, OwnLight, PartNeeds, Pattern};
use rigsapp_ipc::{Client, ReplyBody, RequestBody};

use super::lights::{change_look, described};
use super::{connect, current_state, done, print_warnings};
use crate::{CliResult, usage_error};

pub fn run(args: &[&str]) -> CliResult {
    // Both ask the helper itself.
    let lines = match args {
        // Nothing is changed, and the service needs not run.
        ["registers"] => Some(rigsapp_devices::cooling::look_at_helper_light()?),
        ["pins"] => Some(rigsapp_devices::cooling::try_helper_light_pins()?),
        _ => None,
    };
    if let Some(lines) = lines {
        for line in lines {
            println!("{line}");
        }
        return Ok(());
    }
    let mut client = connect()?;
    if !args.is_empty() {
        let [which, light @ ..] = args else {
            return Err(usage_error());
        };
        let state = current_state(&mut client)?.lights;
        let number = which.parse::<usize>().ok();
        let parts: Vec<_> = (state.parts.iter().enumerate())
            .filter(|(index, _)| *which == "all" || number == Some(index + 1))
            .map(|(_, part)| part)
            .collect();
        if parts.is_empty() {
            return Err(format!("no part {which}: `rigsapp-cli service case` lists them").into());
        }
        let mut lights = state.own;
        for part in parts {
            let next = match light {
                ["own"] => None,
                ["off"] => Some(OwnLight::Dark),
                _ => {
                    let mut look = match lights.get(&part.id) {
                        Some(OwnLight::Look(look)) => *look,
                        _ => Look {
                            pattern: Pattern::Fixed,
                            ..Look::default()
                        },
                    };
                    change_look(&mut look, light)?;
                    Some(OwnLight::Look(look))
                }
            };
            match next {
                Some(light) => lights.insert(part.id.clone(), light),
                None => lights.remove(&part.id),
            };
        }
        match client.request(RequestBody::SetOwnLights { lights })? {
            ReplyBody::Error { message } => return Err(message.into()),
            reply => print_warnings(done(reply)?),
        }
    }
    print(&mut client)
}

fn print(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let lights = current_state(client)?.lights;
    if lights.parts.is_empty() {
        println!("Nothing in this PC has lights Rigsapp can set.");
    }
    for (index, part) in lights.parts.iter().enumerate() {
        let shows = match (part.needs, lights.sync.look_of(&part.id), lights.own.get(&part.id)) {
            (Some(PartNeeds::Helper), ..) => "to turn on once, on the page PC case".to_owned(),
            (Some(PartNeeds::NoWay), ..) => "its own light: tried on a real one, nothing changes it".to_owned(),
            (Some(PartNeeds::Fans), ..) => "lit only while Rigsapp turns its fans (`service cooling set`)".to_owned(),
            (None, Some(look), _) => format!("the light of all the devices ({})", described(&look)),
            (None, None, None) => "its own light".to_owned(),
            (None, None, Some(OwnLight::Dark)) => "off".to_owned(),
            (None, None, Some(OwnLight::Look(look))) => described(look),
        };
        let after = if part.keeps_last {
            "; may keep its last colour until the PC is turned off"
        } else {
            ""
        };
        let problem = match &part.problem {
            None => String::new(),
            Some(LightProblem::Refused) => "; it refuses it (see service.log)".to_owned(),
            Some(LightProblem::Held(app)) => format!("; left to {app}, which is running"),
        };
        println!("{}. {}: {shows}{after}{problem}", index + 1, part.name);
    }
    Ok(())
}
