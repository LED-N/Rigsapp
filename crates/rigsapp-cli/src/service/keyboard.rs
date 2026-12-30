use std::error::Error;
use std::time::{Duration, Instant};

use rigsapp_core::light_show::presets::{self, PRESETS};
use rigsapp_core::light_show::{Colour, Echo, Effect, Idle, Reaction, Show};
use rigsapp_core::matches::Game;
use rigsapp_ipc::{Client, Event, KeyboardDetails, KeyboardEdit, ReplyBody, RequestBody};

use super::{connect, current_state, done, keyboard_setup, unexpected};
use crate::device::print_field;
use crate::{CliResult, usage_error};

/// How long reading a keyboard may take: its identity and its stored colours.
pub(super) const READ_TIME: Duration = Duration::from_secs(10);
/// How long the service may take to store a change: a second after it, then the write (a
/// backup, the colours, their reading back).
const WRITE_TIME: Duration = Duration::from_secs(15);
/// Keys of one colour are named up to this many; beyond, they are counted.
const NAMED_KEYS: usize = 12;

/// `service keyboard [--ram] [set <keys> <RRGGBB> | brightness <n> | end-trial
/// | effect <keys> <preset|none> | press <light|glow|row|ripple> <RRGGBB> [<ms>] | press none
/// | away <minutes> <preset|off> | away none | match <game> <on|off> | own-lighting | mark | undo | setup … [--game <program>]]`.
pub fn run(args: &[&str], device: Option<&str>) -> CliResult {
    let mut ram = false;
    let mut game = None;
    let mut words = Vec::new();
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        match arg {
            "--ram" => ram = true,
            "--game" => game = Some((*args.next().ok_or_else(usage_error)?).to_owned()),
            word => words.push(word),
        }
    }
    let mut client = connect()?;
    let device = match device {
        Some(device) => device.to_owned(),
        None => current_state(&mut client)?
            .devices
            .into_iter()
            .find(|device| device.kind == "keyboard")
            .map(|device| device.id)
            .ok_or("no keyboard of Rigsapp's device base is plugged in")?,
    };
    let details = read(&mut client, &device)?;
    if let ["setup", rest @ ..] = words.as_slice()
        && !ram
    {
        return keyboard_setup::run(&mut client, &details, rest, game);
    }
    if game.is_some() {
        return Err(usage_error());
    }
    let edit = match words.as_slice() {
        [] if !ram => {
            print_details(&details);
            return Ok(());
        }
        ["set", keys, colour] => KeyboardEdit::Colour {
            keys: resolve_keys(&details, keys)?,
            color: (*colour).to_owned(),
        },
        ["brightness", level] => KeyboardEdit::Brightness {
            level: level
                .parse()
                .map_err(|_| format!("the brightness is a number from 0 to {}", details.max_brightness))?,
        },
        ["effect", keys, preset] => KeyboardEdit::Effect {
            keys: resolve_keys(&details, keys)?,
            effect: match *preset {
                "none" => None,
                id => Some(preset_effect(id)?),
            },
        },
        ["press", "none"] => KeyboardEdit::Reaction { reaction: None },
        ["press", echo, colour, rest @ ..] => KeyboardEdit::Reaction {
            reaction: Some(reaction(echo, colour, rest)?),
        },
        ["away", "none"] => KeyboardEdit::Idle { idle: None },
        ["away", minutes, preset] => {
            let minutes: u32 = minutes.parse().map_err(|_| "how long is a number of minutes")?;
            KeyboardEdit::Idle {
                idle: Some(Idle {
                    after_s: minutes.saturating_mul(60),
                    effect: match *preset {
                        "off" => None,
                        id => Some(preset_effect(id)?),
                    },
                }),
            }
        }
        ["match", name, on] if !ram => {
            let looks = details.matches.as_ref().ok_or("this keyboard cannot show a match")?;
            let game = Game::ALL.into_iter().find(|game| game.id() == *name);
            let game = game.ok_or("the games are league, counter-strike, dota and rocket-league")?;
            let mut look = looks.of(game);
            look.on = match *on {
                "on" => true,
                "off" => false,
                _ => return Err(usage_error()),
            };
            KeyboardEdit::Match { game, look }
        }
        ["end-trial"] => {
            ram = true;
            KeyboardEdit::EndTrial
        }
        ["own-lighting"] => KeyboardEdit::OwnLighting,
        ["mark"] if !ram => {
            done(client.request(RequestBody::MarkKeyboard { device })?)?;
            println!("\"Undo\" now goes back to the keyboard's colours and brightness as they are.");
            return Ok(());
        }
        ["undo"] if !ram => {
            let request = RequestBody::UndoKeyboardChanges { device: device.clone() };
            return change(&mut client, &device, request);
        }
        _ => return Err(usage_error()),
    };
    let request = RequestBody::EditKeyboard {
        device: device.clone(),
        ram,
        edit,
    };
    if ram {
        let details = keyboard_details(client.request(request)?)?;
        print_details(&details);
        return Ok(());
    }
    change(&mut client, &device, request)
}

/// One of Rigsapp's ready-made effects, by its id.
fn preset_effect(id: &str) -> Result<Effect, Box<dyn Error>> {
    presets::preset(id).ok_or_else(|| {
        let ids: Vec<&str> = PRESETS.iter().map(|preset| preset.id).collect();
        format!("unknown effect \"{id}\"; there are: {}", ids.join(", ")).into()
    })
}

/// `ripple 00CCFF 600` → what the keyboard does when a key is pressed.
fn reaction(echo: &str, colour: &str, rest: &[&str]) -> Result<Reaction, Box<dyn Error>> {
    Ok(Reaction {
        echo: match echo {
            "light" => Echo::Fade,
            "glow" => Echo::Glow,
            "row" => Echo::Line,
            "ripple" => Echo::Ripple,
            _ => return Err(usage_error()),
        },
        colour: colour
            .parse::<Colour>()
            .map_err(|_| "a colour is six hexadecimal digits, like FF8800")?,
        lasts_ms: match rest {
            [] => 600,
            [ms] => ms
                .parse()
                .map_err(|_| "how long it lasts is a number of milliseconds")?,
            _ => return Err(usage_error()),
        },
    })
}

fn read(client: &mut Client, device: &str) -> Result<KeyboardDetails, Box<dyn Error>> {
    let request = RequestBody::Keyboard {
        device: device.to_owned(),
    };
    keyboard_details(client.request_waiting(request, READ_TIME)?)
}

fn keyboard_details(reply: ReplyBody) -> Result<KeyboardDetails, Box<dyn Error>> {
    match reply {
        ReplyBody::Keyboard(details) => Ok(details),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

/// `z,q,s,d`, `letters`, `all` → key ids, from what the service says of the keyboard (the
/// service itself takes ids only).
pub(super) fn resolve_keys(details: &KeyboardDetails, list: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let mut ids = Vec::new();
    for word in list.split(',') {
        if word.eq_ignore_ascii_case("all") {
            ids.extend(details.keys.iter().map(|key| key.key.clone()));
        } else if let Some(key) = details.keys.iter().find(|key| key.key.eq_ignore_ascii_case(word)) {
            ids.push(key.key.clone());
        } else {
            let group: Vec<String> = details
                .keys
                .iter()
                .filter(|key| {
                    key.group
                        .as_deref()
                        .is_some_and(|group| group.eq_ignore_ascii_case(word))
                })
                .map(|key| key.key.clone())
                .collect();
            if group.is_empty() {
                return Err(format!("unknown key or group \"{word}\" (`rigsapp-cli led keys` lists them)").into());
            }
            ids.extend(group);
        }
    }
    Ok(ids)
}

/// Sends a change, then waits for the service to store it (its keyboard revision changes once
/// it is done) and shows the page.
fn change(client: &mut Client, device: &str, request: RequestBody) -> CliResult {
    let before = current_state(client)?.keyboard_revision;
    client.request(RequestBody::Subscribe { meters: false })?;
    let details = keyboard_details(client.request(request)?)?;
    if !details.pending {
        println!("The keyboard already has this: nothing to store.");
        return Ok(());
    }
    println!("Changed and shown; the service stores it a second after the last change.");
    let deadline = Instant::now() + WRITE_TIME;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.next_event(Some(left))? {
            Some(Event::State(state)) if state.keyboard_revision != before => {
                let details = read(client, device)?;
                if !details.pending {
                    print_details(&details);
                    return match details.not_written {
                        // The page shows the keyboard as it is: without the change.
                        Some(error) => Err(format!("the change was not stored: {error}").into()),
                        None => Ok(()),
                    };
                }
            }
            Some(_) => {}
            None => {
                return Err("the service did not store the change in time (its log, service.log, says why)".into());
            }
        }
    }
}

fn print_details(details: &KeyboardDetails) {
    print_field(
        "Keyboard",
        format!("{} ({}), firmware {}", details.name, details.device, details.firmware),
    );
    print_field(
        "Colours",
        match &details.profile {
            _ if details.own_lighting => "its own lighting, which Rigsapp cannot read".to_owned(),
            Some(profile) if !details.stores => format!("those of profile \"{profile}\" (changes go to it)"),
            None if !details.stores => "those Rigsapp remembers (the keyboard stores none)".to_owned(),
            Some(profile) => format!("those of profile \"{profile}\" (changes go to it and to the keyboard's memory)"),
            None => "those stored in the keyboard".to_owned(),
        },
    );
    if let Some(looks) = &details.matches {
        let shown: Vec<_> = looks.on().map(Game::name).collect();
        print_field(
            "Matches",
            if shown.is_empty() {
                "none shown on the keys".to_owned()
            } else {
                format!("shown on the keys: {}", shown.join(", "))
            },
        );
    }
    if details.own_lighting {
        return;
    }
    // By colour, in the keyboard's order.
    let mut by_colour: Vec<(&str, Vec<&str>)> = Vec::new();
    for key in &details.keys {
        match by_colour.iter_mut().find(|(colour, _)| *colour == key.color) {
            Some((_, keys)) => keys.push(&key.key),
            None => by_colour.push((&key.color, vec![&key.key])),
        }
    }
    for (colour, keys) in by_colour {
        let which = if keys.len() > NAMED_KEYS {
            format!("{} keys", keys.len())
        } else {
            keys.join(", ")
        };
        print_field(colour, which);
    }
    print_show(&details.show);
    print_field(
        "Brightness",
        match details.brightness {
            Some(level) => format!("{level} of {}", details.max_brightness),
            None => "never set by Rigsapp (the keyboard's own)".to_owned(),
        },
    );
    if details.trial {
        print_field("Trial", "shown in RAM only, neither stored nor remembered");
    }
    if details.pending {
        print_field("Pending", "changes not stored yet");
    }
    if details.untested {
        print_field(
            "Warning",
            "written from documentation: nobody tried this model with Rigsapp yet",
        );
    }
    if let Some(app) = &details.vendor_app {
        print_field("Warning", format!("{app} is running: nothing can be stored meanwhile"));
    }
}

/// What moves over the colours: effects, the answer to key presses, the lighting while away.
fn print_show(show: &Show) {
    let name = |effect: &Effect| {
        PRESETS.iter().find(|preset| preset.effect() == *effect).map_or_else(
            || format!("{:?}, set by hand", effect.motion),
            |preset| preset.id.to_owned(),
        )
    };
    for layer in &show.layers {
        let which = if layer.keys.len() > NAMED_KEYS {
            format!("{} keys", layer.keys.len())
        } else {
            layer.keys.join(", ")
        };
        print_field("Effect", format!("{} on {which}", name(&layer.effect)));
    }
    if let Some(reaction) = &show.reaction {
        print_field(
            "Key presses",
            format!(
                "{:?}, {} ms (read only while this is on)",
                reaction.echo, reaction.lasts_ms
            ),
        );
    }
    if let Some(idle) = &show.idle {
        let what = idle.effect.as_ref().map_or_else(|| "off".to_owned(), name);
        print_field("Away", format!("{what} after {} s", idle.after_s));
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_ipc::KeyboardKey;
    use rigsapp_ipc::protocol::KeyboardAbilities;

    use super::*;

    fn key(id: &str, group: Option<&str>) -> KeyboardKey {
        KeyboardKey {
            key: id.to_owned(),
            name: id.to_uppercase(),
            fr: None,
            label: id.to_uppercase(),
            group: group.map(str::to_owned),
            place: None,
            color: "000000".to_owned(),
        }
    }

    #[test]
    fn key_lists_become_ids() {
        let details = KeyboardDetails {
            device: "k70".to_owned(),
            name: "Corsair K70 LUX RGB".to_owned(),
            firmware: "3.08".to_owned(),
            width: None,
            height: None,
            keys: vec![key("esc", None), key("a", Some("letters")), key("z", Some("letters"))],
            stores: true,
            own_lighting: false,
            tuned: false,
            can: KeyboardAbilities::default(),
            untested: false,
            onboard: 0,
            effects: false,
            plays_alone: false,
            show: Show::default(),
            matches: None,
            missing_games: Vec::new(),
            brightness: None,
            max_brightness: 3,
            profile: None,
            trial: false,
            pending: false,
            can_undo: false,
            not_written: None,
            vendor_app: None,
        };
        assert_eq!(resolve_keys(&details, "Z,esc").unwrap(), ["z", "esc"]);
        assert_eq!(resolve_keys(&details, "letters").unwrap(), ["a", "z"]);
        assert_eq!(resolve_keys(&details, "all").unwrap().len(), 3);
        assert!(resolve_keys(&details, "a,nope").is_err());
        assert!(resolve_keys(&details, "").is_err());
    }

    #[test]
    fn effects_and_reactions_are_read() {
        assert!(preset_effect("nope").is_err());
        for preset in PRESETS {
            assert_eq!(preset_effect(preset.id).unwrap(), preset.effect());
        }
        let ripple = reaction("ripple", "00CCFF", &["900"]).unwrap();
        assert_eq!((ripple.echo, ripple.lasts_ms), (Echo::Ripple, 900));
        assert_eq!(reaction("row", "00CCFF", &[]).unwrap().lasts_ms, 600);
        assert!(reaction("blink", "00CCFF", &[]).is_err());
        assert!(reaction("row", "blue", &[]).is_err());
    }
}
