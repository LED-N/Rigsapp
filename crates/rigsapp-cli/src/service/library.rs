//! `rigsapp-cli service actions …` and `service macros …`: what buttons and keys can have the
//! PC do, and the user's macros (`rigsapp_core::actions`). The service holds them: it is the one
//! doing them.

use std::error::Error;

use rigsapp_core::actions::Action;
use rigsapp_core::macros::{Macro, Play, Step};
use rigsapp_hid::hid_usage;
use rigsapp_ipc::{Client, Library, LibraryEdit, ReplyBody, RequestBody};

use super::{connect, unexpected};
use crate::{CliResult, usage_error};

/// `service actions [open <name> <target> [<arguments>] | text <name> <text> | macro <name>
/// <macro> | profile <name> <profile> | mute <name> | voice <name> <voice> | rename <name> <new> | remove <name>]`.
pub fn actions(words: &[&str]) -> CliResult {
    let set = |name: &str, action| {
        let name = name.to_owned();
        LibraryEdit::SetAction { name, action }
    };
    let edit = match words {
        [] => None,
        ["open", name, target, arguments @ ..] => Some(set(
            name,
            Action::Open {
                target: (*target).to_owned(),
                arguments: arguments.join(" "),
            },
        )),
        ["text", name, text] => Some(set(
            name,
            Action::Text {
                text: (*text).to_owned(),
            },
        )),
        ["macro", name, one] => Some(set(
            name,
            Action::PlayMacro {
                name: (*one).to_owned(),
            },
        )),
        ["profile", name, profile] => Some(set(
            name,
            Action::ApplyProfile {
                name: (*profile).to_owned(),
            },
        )),
        ["mute", name] => Some(set(name, Action::ToggleMicrophone)),
        ["voice", name, voice] => Some(set(
            name,
            Action::ChangeVoice {
                voice: (*voice).to_owned(),
            },
        )),
        ["sound", name, sound] => Some(set(
            name,
            Action::PlaySound {
                sound: (*sound).to_owned(),
            },
        )),
        ["stop-sounds", name] => Some(set(name, Action::StopSounds)),
        ["rename", name, new] => Some(LibraryEdit::RenameAction {
            name: (*name).to_owned(),
            new: (*new).to_owned(),
        }),
        ["remove", name] => Some(LibraryEdit::RemoveAction {
            name: (*name).to_owned(),
        }),
        _ => return Err(usage_error()),
    };
    let library = ask(&mut connect()?, edit)?;
    if library.actions.is_empty() {
        println!("No action yet.");
    }
    for action in &library.actions {
        let taken = if library.taken.contains(&action.name) {
            "  (NOT WORKING: another program has its key)"
        } else {
            ""
        };
        println!("{:<24}{}{taken}", action.name, action_text(&action.action));
    }
    problem(&library)
}

/// `service macros [show <name> | set <name> [held|toggle] <step>… | rename <name> <new> |
/// remove <name>]`.
pub fn macros(words: &[&str]) -> CliResult {
    let mut client = connect()?;
    let edit = match words {
        [] => None,
        ["show", name] => {
            let name = (*name).to_owned();
            return match client.request(RequestBody::Macro { name })? {
                ReplyBody::Macro(one) => {
                    print_macro(&one);
                    Ok(())
                }
                ReplyBody::Error { message } => Err(message.into()),
                other => Err(unexpected(&other)),
            };
        }
        ["set", name, steps @ ..] => Some(LibraryEdit::SetMacro {
            one: parse_macro(name, steps)?,
        }),
        ["rename", name, new] => Some(LibraryEdit::RenameMacro {
            name: (*name).to_owned(),
            new: (*new).to_owned(),
        }),
        ["remove", name] => Some(LibraryEdit::RemoveMacro {
            name: (*name).to_owned(),
        }),
        _ => return Err(usage_error()),
    };
    let library = ask(&mut client, edit)?;
    if library.macros.is_empty() {
        println!("No macro yet.");
    }
    for one in &library.macros {
        println!(
            "{:<24}{} steps, {} ms, {}",
            one.name,
            one.steps,
            one.duration_ms,
            play_text(one.play)
        );
    }
    problem(&library)
}

/// The library, after `edit` if there is one.
pub(super) fn ask(client: &mut Client, edit: Option<LibraryEdit>) -> Result<Library, Box<dyn Error>> {
    let request = edit.map_or(RequestBody::Library, |edit| RequestBody::EditLibrary { edit });
    match client.request(request)? {
        ReplyBody::Library(library) => Ok(library),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

fn problem(library: &Library) -> CliResult {
    match &library.problem {
        Some(problem) => Err(problem.as_str().into()),
        None => Ok(()),
    }
}

fn action_text(action: &Action) -> String {
    match action {
        Action::Open { target, arguments } if arguments.is_empty() => format!("opens {target}"),
        Action::Open { target, arguments } => format!("opens {target} {arguments}"),
        Action::Text { text } => format!("writes {text:?}"),
        Action::PlayMacro { name } => format!("plays the macro \"{name}\""),
        Action::ToggleMicrophone => "mutes the microphone, or no longer".to_owned(),
        Action::ChangeVoice { voice } => format!("changes the voice ({voice}), or gives the user's own back"),
        Action::PlaySound { sound } => format!("plays the sound {sound} of the soundboard, or stops it"),
        Action::StopSounds => "stops every sound of the soundboard".to_owned(),
        Action::ApplyProfile { name } => format!("applies the profile \"{name}\""),
    }
}

/// Steps: `ctrl+c` (pressed together, then released), `down:<key>`, `up:<key>`, `click:<1-5>`,
/// `media:<name>`, `wheel:<n>`, `wait:<ms>`; after `release`, what plays once the button is
/// released.
fn parse_macro(name: &str, words: &[&str]) -> Result<Macro, Box<dyn Error>> {
    let (play, words) = match words {
        ["held", rest @ ..] => (Play::WhileHeld, rest),
        ["toggle", rest @ ..] => (Play::UntilPressedAgain, rest),
        _ => (Play::Once, words),
    };
    let mut one = Macro {
        name: name.to_owned(),
        play,
        ..Macro::default()
    };
    let mut released = false;
    for word in words {
        if *word == "release" && !released {
            released = true;
            continue;
        }
        let steps = if released { &mut one.release } else { &mut one.steps };
        parse_step(word, steps)?;
    }
    let one = one.closed();
    one.check()?;
    Ok(one)
}

fn parse_step(word: &str, steps: &mut Vec<Step>) -> Result<(), Box<dyn Error>> {
    let number = |text: &str| text.parse::<i32>().map_err(|_| format!("\"{text}\" is not a number"));
    let (what, value) = word.split_once(':').unwrap_or(("press", word));
    match what {
        "press" => {
            let usages = usages(value)?;
            steps.extend(usages.iter().map(|&usage| Step::Key { usage, down: true }));
            steps.extend(usages.iter().rev().map(|&usage| Step::Key { usage, down: false }));
        }
        "down" | "up" => steps.push(Step::Key {
            usage: usage(value)?,
            down: what == "down",
        }),
        "click" => {
            let button = u8::try_from(number(value)?)?;
            steps.extend([true, false].map(|down| Step::Button { button, down }));
        }
        "media" => {
            let usage = hid_usage::consumer_usage(value).ok_or_else(|| format!("unknown media key \"{value}\""))?;
            steps.extend([true, false].map(|down| Step::Media { usage, down }));
        }
        "wheel" => steps.push(Step::Wheel {
            by: i8::try_from(number(value)?)?,
        }),
        "wait" => steps.push(Step::Wait {
            ms: u16::try_from(number(value)?)?,
        }),
        _ => return Err(format!("unknown step \"{word}\" (rigsapp-cli help lists them)").into()),
    }
    Ok(())
}

/// `ctrl+shift+t`: the keys in this order.
pub(super) fn usages(combination: &str) -> Result<Vec<u8>, String> {
    combination.split('+').map(usage).collect()
}

/// A key by its name, "ctrl", "shift", "alt" and "win" being the left ones.
fn usage(name: &str) -> Result<u8, String> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" => Ok(0xE0),
        "shift" => Ok(0xE1),
        "alt" => Ok(0xE2),
        "win" => Ok(0xE3),
        _ => hid_usage::keyboard_usage(name)
            .ok_or_else(|| format!("unknown key \"{name}\" (rigsapp-cli button actions lists them)")),
    }
}

fn print_macro(one: &Macro) {
    println!("{}: {}", one.name, play_text(one.play));
    let print = |steps: &[Step]| {
        for step in steps {
            println!("  {}", step_text(*step));
        }
    };
    print(&one.steps);
    if !one.release.is_empty() {
        println!("Once released:");
        print(&one.release);
    }
}

fn play_text(play: Play) -> &'static str {
    match play {
        Play::Once => "played once",
        Play::WhileHeld => "again and again while held",
        Play::UntilPressedAgain => "again and again until pressed a second time",
    }
}

fn step_text(step: Step) -> String {
    let way = |down: bool| if down { "down" } else { "up" };
    match step {
        Step::Key { usage, down } => {
            let name = hid_usage::keyboard_name(usage).map_or_else(|| format!("0x{usage:02X}"), str::to_owned);
            format!("{name} {}", way(down))
        }
        Step::Button { button, down } => format!("mouse button {button} {}", way(down)),
        Step::Media { usage, down } => {
            let name = hid_usage::consumer_name(usage).map_or_else(|| format!("0x{usage:04X}"), str::to_owned);
            format!("{name} {}", way(down))
        }
        Step::Wheel { by } => format!("wheel {by:+}"),
        Step::Wait { ms } => format!("wait {ms} ms"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macros_are_typed_step_by_step() {
        let one = parse_macro("Copy", &["ctrl+c", "wait:50", "click:1", "wheel:-2"]).unwrap();
        let key = |usage, down| Step::Key { usage, down };
        assert_eq!(
            one.steps,
            [
                key(0xE0, true),
                key(0x06, true),
                key(0x06, false),
                key(0xE0, false),
                Step::Wait { ms: 50 },
                Step::Button { button: 1, down: true },
                Step::Button { button: 1, down: false },
                Step::Wheel { by: -2 },
            ]
        );
        // What is left pressed is released.
        let held = parse_macro("Run", &["down:shift", "release", "a"]).unwrap();
        assert_eq!(held.steps, [key(0xE1, true)]);
        assert_eq!(held.release.last(), Some(&key(0xE1, false)));
        for wrong in ["fly", "wait:x", "wait:0", "click:9", "media:nothing", "jump:a"] {
            assert!(parse_macro("Wrong", &[wrong]).is_err(), "{wrong}");
        }
    }
}
