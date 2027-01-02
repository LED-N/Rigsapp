//! `rigsapp-cli service sounds …`: the soundboard, through the service, as the interface shows it.

use std::error::Error;
use std::path::Path;
use std::time::Duration;

use rigsapp_core::actions::Trigger;
use rigsapp_core::soundboard::{Edit, Kept, Refused};
use rigsapp_hid::hid_usage;
use rigsapp_ipc::{Client, ReplyBody, RequestBody, SoundsDetails};

use super::{connect, library, unexpected};
use crate::{CliResult, usage_error};

/// Reading a long audio file.
const ADD_TIME: Duration = Duration::from_secs(60);
const MODIFIERS: [(u8, &str); 4] = [(0x01, "ctrl"), (0x02, "shift"), (0x04, "alt"), (0x08, "win")];

/// Sounds are named by their place in the list, from 1.
pub fn run(args: &[&str]) -> CliResult {
    let mut client = connect()?;
    let sounds = read(client.request(RequestBody::Sounds)?)?;
    let of = |number: &str| {
        let place = number.parse::<usize>().ok().and_then(|number| number.checked_sub(1));
        place
            .and_then(|place| sounds.board.sounds.get(place))
            .map(|sound| sound.id.clone())
            .ok_or_else(|| format!("no sound {number}: `rigsapp-cli service sounds` lists them"))
    };
    let on = |value: &str| super::switch(value);
    let edit = match args {
        [] => return print(&sounds),
        ["add", file] => {
            // The service has another folder of its own.
            let file = std::path::absolute(Path::new(file))?.to_string_lossy().into_owned();
            return print(&read(
                client.request_waiting(RequestBody::AddSound { file }, ADD_TIME)?,
            )?);
        }
        ["play", number, rest @ ..] => {
            let only_me = match rest {
                [] => false,
                ["me"] => true,
                _ => return Err(usage_error()),
            };
            return done(
                &mut client,
                RequestBody::PlaySound {
                    sound: of(number)?,
                    on: true,
                    only_me,
                },
            );
        }
        ["stop"] => return done(&mut client, RequestBody::StopSounds),
        ["name", number, name] => Edit::Rename {
            sound: of(number)?,
            name: (*name).to_owned(),
        },
        ["icon", number, icon] => Edit::Icon {
            sound: of(number)?,
            icon: (*icon).to_owned(),
        },
        ["volume", "all", percent] => Edit::AllVolume {
            percent: percent.parse()?,
        },
        ["volume", number, percent] => Edit::Volume {
            sound: of(number)?,
            percent: percent.parse()?,
        },
        ["loop", number, value] => Edit::Loop {
            sound: of(number)?,
            on: on(value)?,
        },
        ["key", "stop", keys] => Edit::StopShortcut {
            shortcut: shortcut(keys)?,
        },
        ["key", number, keys] => Edit::Shortcut {
            sound: of(number)?,
            shortcut: shortcut(keys)?,
        },
        ["remove", number] => Edit::Remove { sound: of(number)? },
        ["hear", percent] if percent.parse::<u8>().is_ok() => Edit::HearVolume {
            percent: percent.parse()?,
        },
        ["hear", value] => Edit::Hear { on: on(value)? },
        _ => return Err(usage_error()),
    };
    print(&read(client.request(RequestBody::EditSound { edit })?)?)
}

fn done(client: &mut Client, request: RequestBody) -> CliResult {
    match client.request(request)? {
        ReplyBody::Done { .. } => Ok(()),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

fn read(reply: ReplyBody) -> Result<SoundsDetails, Box<dyn Error>> {
    match reply {
        ReplyBody::Sounds(sounds) => match sounds.refused {
            Some(refused) => Err(refused_text(refused).into()),
            None => Ok(*sounds),
        },
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

fn refused_text(refused: Refused) -> &'static str {
    match refused {
        Refused::NeedsCtrlOrAlt => "this key needs Ctrl+Shift or Alt with it: alone, it is one the user types",
        Refused::UsedByPrograms => "other programs use this shortcut",
        Refused::AltGr => "Ctrl+Alt is AltGr, which writes characters",
        Refused::NotAShortcut => "this key cannot be a shortcut",
        Refused::TakenByASound => "another sound has this shortcut",
        Refused::TakenByAProgram => "another program has this shortcut",
        Refused::Full => "the soundboard is full",
        Refused::TooLong => "this sound is too long",
        Refused::Silent => "there is no sound in this file",
        Refused::Unreadable => "Windows cannot read this file as a sound",
        Refused::Other => "this cannot be done",
    }
}

/// `ctrl+shift+1`; `none`: no shortcut.
fn shortcut(keys: &str) -> Result<Option<Trigger>, Box<dyn Error>> {
    if keys == "none" {
        return Ok(None);
    }
    let usages = library::usages(keys)?;
    let (&usage, held) = usages.split_last().ok_or_else(usage_error)?;
    let mut modifiers = 0;
    for key in held {
        if !(0xE0..=0xE7).contains(key) {
            return Err(format!("\"{keys}\": Ctrl, Shift or Alt first, then one key").into());
        }
        modifiers |= 1 << (key - 0xE0);
    }
    Ok(Some(Trigger { usage, modifiers }))
}

fn shortcut_text(shortcut: Trigger) -> String {
    let mut text = String::new();
    for (bit, name) in MODIFIERS {
        if shortcut.modifiers & bit != 0 {
            text.push_str(name);
            text.push('+');
        }
    }
    text.push_str(hid_usage::keyboard_name(shortcut.usage).unwrap_or("?"));
    text
}

fn print(sounds: &SoundsDetails) -> CliResult {
    if sounds.board.sounds.is_empty() {
        println!("No sound yet: rigsapp-cli service sounds add <file>");
    }
    for (index, sound) in sounds.board.sounds.iter().enumerate() {
        println!("{:>2}  {}", index + 1, line(sound, sounds.taken.contains(&sound.id)));
    }
    if let Some(stop) = sounds.board.stop {
        let taken = if sounds.stop_taken { TAKEN } else { "" };
        println!("Stop them all: {}{taken}", shortcut_text(stop));
    }
    println!("All of them: at {}%", sounds.board.all_volume);
    println!(
        "The user hears them: {}",
        if sounds.board.hear {
            format!("yes, at {} (50: as the others do)", sounds.board.hear_volume)
        } else {
            "no".to_owned()
        }
    );
    match &sounds.problem {
        Some(problem) => Err(problem.as_str().into()),
        None => Ok(()),
    }
}

const TAKEN: &str = "  (NOT WORKING: another program has it)";

fn line(sound: &Kept, taken: bool) -> String {
    let mut line = format!(
        "{:<32}{}{:>7.1} s  {:>3} %",
        sound.name,
        sound.id,
        f64::from(sound.length_ms) / 1000.0,
        sound.volume
    );
    if sound.looped {
        line.push_str("  again and again");
    }
    if let Some(shortcut) = sound.shortcut {
        line.push_str("  ");
        line.push_str(&shortcut_text(shortcut));
        if taken {
            line.push_str(TAKEN);
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_typed_and_shown_the_same_way() {
        for keys in ["ctrl+shift+a", "alt+f6"] {
            let shortcut = shortcut(keys).unwrap().unwrap();
            assert_eq!(shortcut_text(shortcut), keys);
        }
        assert_eq!(shortcut("none").unwrap(), None);
        assert!(shortcut("a+b").is_err());
    }
}
