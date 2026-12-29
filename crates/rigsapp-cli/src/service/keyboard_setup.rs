//! `rigsapp-cli service keyboard setup …`: what a keyboard does besides its colours, through
//! the service: how deep its keys act, Rapid Tap, what its screen shows, every day or in one
//! game, and what its keys send.

use std::error::Error;
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::actions::Trigger;
use rigsapp_core::keyboard_setup::{Depth, KeyAction, Layer, Needs, Pair, Part, PcKey, Setup, Shortcuts, Touch};
use rigsapp_core::screen::{DEFAULT_STAY, Page, Screen};
use rigsapp_hid::hid_usage::{consumer_name, consumer_usage, keyboard_name};
use rigsapp_ipc::{Client, KeyboardDetails, Library, ReplyBody, RequestBody, SetupDetails, SetupEdit};

use super::unexpected;
use crate::device::print_field;
use crate::{CliResult, usage_error};

/// Keys of one depth are named up to this many; beyond, they are counted.
const NAMED_KEYS: usize = 12;
/// Reading, backing up, erasing, writing and reading back the keyboard's memory.
const WRITE_TIME: Duration = Duration::from_secs(60);

/// `words`: what follows `setup`.
pub fn run(client: &mut Client, keyboard: &KeyboardDetails, words: &[&str], program: Option<String>) -> CliResult {
    if !keyboard.tuned {
        return Err(format!("{} has colours only: no depths and no screen to set", keyboard.name).into());
    }
    let library = super::library::ask(client, None)?;
    // What a change starts from: refused if the window changes it meanwhile.
    let mut seen = None;
    let mut asked = |edit: Option<SetupEdit>| {
        let device = keyboard.device.clone();
        let program = program.clone();
        let shown = details(client.request_waiting(
            match edit {
                None => RequestBody::KeyboardSetup { device, program },
                Some(edit) => RequestBody::EditKeyboardSetup {
                    device,
                    program,
                    over: seen,
                    edit,
                },
            },
            super::keyboard::READ_TIME,
        )?)?;
        seen = Some(shown.version);
        Ok::<_, Box<dyn Error>>(shown)
    };
    let now = asked(None)?;
    let edit = match words {
        [] => {
            print(&now, &library);
            return Ok(());
        }
        ["depth", "keyboard"] => part(Part::Touch { touch: None }),
        ["depth", keys, depth, rest @ ..] => {
            let mut touch = touch_of(&now);
            let press = millimetres(depth)?;
            let options = depth_options(rest)?;
            let keys = super::keyboard::resolve_keys(keyboard, keys)?;
            let keys: Vec<String> = keys.into_iter().filter(|key| now.depth_keys.contains(key)).collect();
            if keys.is_empty() {
                return Err("none of these keys has a depth to set".into());
            }
            touch.change(&now.depth_keys, &keys, |of| *of = Depth { press, ..options });
            part(Part::Touch { touch: Some(touch) })
        }
        ["tap", state @ ("on" | "off")] => {
            let mut touch = touch_of(&now);
            touch.tap = *state == "on";
            part(Part::Touch { touch: Some(touch) })
        }
        ["tap", first, second, mode] => {
            let mut touch = touch_of(&now);
            let (first, second) = ((*first).to_owned(), (*second).to_owned());
            touch.pairs.retain(|pair| {
                ![&pair.first, &pair.second]
                    .iter()
                    .any(|key| **key == first || **key == second)
            });
            touch.pairs.push(Pair {
                first,
                second,
                mode: mode.parse().map_err(|_| "the mode of a pair is a number from 0 to 3")?,
                both: false,
            });
            touch.tap = true;
            part(Part::Touch { touch: Some(touch) })
        }
        ["screen", "keyboard"] => part(Part::Screen { screen: None }),
        ["screen", pages @ ..] if !pages.is_empty() => {
            let pages = pages.iter().map(|page| screen_page(page)).collect::<Result<_, _>>()?;
            if let Some(before) = now.setup.screen.as_ref().filter(|screen| !screen.pages.is_empty()) {
                let names: Vec<String> = before.pages.iter().map(page_name).collect();
                println!("Replaces the pages there were: {}.", names.join(", "));
            }
            part(Part::Screen {
                screen: Some(Screen {
                    pages,
                    stay: DEFAULT_STAY,
                }),
            })
        }
        ["keys", "keyboard"] => part(Part::Shortcuts { shortcuts: None }),
        ["key", key, "fn", action @ ..] => shortcut(&now, key, Layer::Fn, key_action(&library, action)?)?,
        ["key", key, "second", action @ ..] => shortcut(&now, key, Layer::Second, key_action(&library, action)?)?,
        ["key", key, action @ ..] => shortcut(&now, key, Layer::Normal, key_action(&library, action)?)?,
        ["import", profile] => SetupEdit::ImportStored {
            profile: profile_number(profile)?,
        },
        // Only when asked: what the keyboard is set to may be shown to others, not what runs here.
        ["add-game"] => {
            println!("Programs in front lately: {}", now.recent.join(", "));
            return Ok(());
        }
        ["add-game", game, name @ ..] => SetupEdit::AddGame {
            name: name.join(" "),
            program: (*game).to_owned(),
        },
        ["remove-game", game] => SetupEdit::RemoveGame {
            program: (*game).to_owned(),
        },
        ["connect-game", game] => SetupEdit::ConnectGame {
            program: (*game).to_owned(),
        },
        ["store", profile, name @ ..] => {
            asked(Some(SetupEdit::Store {
                profile: profile_number(profile)?,
                name: (!name.is_empty()).then(|| name.join(" ")),
            }))?;
            return written(&mut asked);
        }
        ["restore-stored", profile] => {
            asked(Some(SetupEdit::RestoreStored {
                profile: profile_number(profile)?,
            }))?;
            return written(&mut asked);
        }
        _ => return Err(usage_error()),
    };
    print(&asked(Some(edit))?, &library);
    Ok(())
}

/// Waits for the write of the keyboard's memory to end, and says how it did.
fn written(asked: &mut impl FnMut(Option<SetupEdit>) -> Result<SetupDetails, Box<dyn Error>>) -> CliResult {
    let end = Instant::now() + WRITE_TIME;
    loop {
        thread::sleep(Duration::from_millis(500));
        let stored = asked(None)?.stored;
        if let (None, Some(last)) = (stored.writing, stored.last) {
            let number = last.profile;
            match last.error {
                Some(error) => return Err(format!("profile {number} was not written: {error}").into()),
                None if last.restored => println!("Profile {number} is as it was before Rigsapp, read back identical."),
                None => println!("Profile {number} written, read back identical (backup: see the service's log)."),
            }
            print_pc_keys(&stored.pc_keys);
            return Ok(());
        }
        if Instant::now() > end {
            return Err("the write has not ended yet: see the service's log".into());
        }
    }
}

/// What a profile of its memory does of the keys that ask the PC for something.
fn print_pc_keys(keys: &[PcKey]) {
    for key in keys {
        let layer = match key.layer {
            Layer::Normal => "",
            Layer::Fn => " with Fn",
            Layer::Second => " deeper",
        };
        let how = match key.needs {
            None => "a macro the keyboard plays by itself once stored",
            Some(Needs::Pc) => "needs Rigsapp: only the PC does it",
            Some(Needs::Layer) => "needs Rigsapp: the keyboard plays macros on a plain press only",
            Some(Needs::Release) => "needs Rigsapp: it does something else on release",
            Some(Needs::Mouse) => "needs Rigsapp: it turns the wheel or presses another button than the left one",
            Some(Needs::Media) => "needs Rigsapp: it presses media keys",
            Some(Needs::Room) => "needs Rigsapp: the keyboard has no room left for it",
            Some(Needs::Unknown) => "needs Rigsapp",
        };
        print_field("", format!("{}{layer}: \"{}\", {how}", key.key, key.name));
    }
}

fn profile_number(text: &str) -> Result<u8, Box<dyn Error>> {
    text.parse().map_err(|_| "a profile is a number from 1 to 5".into())
}

/// What a key does on one layer; `None`: its own again.
fn shortcut(
    now: &SetupDetails,
    key: &str,
    layer: Layer,
    action: Option<KeyAction>,
) -> Result<SetupEdit, Box<dyn Error>> {
    if !now.keys.iter().any(|known| known == key) {
        return Err(format!("\"{key}\" is not a key whose action can be set (`led keys` lists the keys)").into());
    }
    let set = now.setup.shortcuts.clone();
    let mut shortcuts = set.or_else(|| now.under.shortcuts.clone()).unwrap_or_default();
    match action {
        Some(action) => shortcuts.layer_mut(layer).insert(key.to_owned(), action),
        None => shortcuts.layer_mut(layer).remove(key),
    };
    Ok(part(Part::Shortcuts {
        shortcuts: Some(shortcuts),
    }))
}

/// `nothing`, `key ctrl+c`, `media volumeup`, `click 4`, `pc <name>` or `own`.
fn key_action(library: &Library, words: &[&str]) -> Result<Option<KeyAction>, Box<dyn Error>> {
    Ok(Some(match words {
        ["own"] => return Ok(None),
        ["nothing"] => KeyAction::Nothing,
        ["key", combination] => KeyAction::Keys {
            usages: super::library::usages(combination)?,
        },
        ["media", name] => KeyAction::Media {
            usage: consumer_usage(name).ok_or_else(|| format!("unknown media key \"{name}\""))?,
        },
        ["click", button] => KeyAction::Click {
            button: button.parse().map_err(|_| "a mouse button is a number from 1 to 5")?,
        },
        ["pc", name] => {
            let mut actions = library.actions.iter();
            let action = actions
                .find(|action| action.name == *name)
                .ok_or_else(|| format!("no action is named \"{name}\" (`service actions` lists them)"))?;
            KeyAction::Keys {
                usages: action.trigger.keys(),
            }
        }
        _ => return Err(usage_error()),
    }))
}

fn part(part: Part) -> SetupEdit {
    SetupEdit::Set { part }
}

fn details(reply: ReplyBody) -> Result<SetupDetails, Box<dyn Error>> {
    match reply {
        ReplyBody::KeyboardSetup(details) => Ok(*details),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

/// What a change of the depths starts from: what is set here, or else what applies.
fn touch_of(details: &SetupDetails) -> Touch {
    let set = details.setup.touch.clone();
    set.or_else(|| details.under.touch.clone()).unwrap_or_default()
}

/// "1.8" (or "1,8") → 18.
fn millimetres(text: &str) -> Result<u8, Box<dyn Error>> {
    text.replace(',', ".")
        .parse::<f32>()
        .ok()
        .map(|depth| (depth * 10.0).round())
        .filter(|tenths| (1.0..=40.0).contains(tenths))
        .map(|tenths| tenths as u8)
        .ok_or_else(|| format!("\"{text}\" is not a depth from 0.1 to 4 mm").into())
}

/// `[rapid <mm>] [second <mm>]`.
fn depth_options(words: &[&str]) -> Result<Depth, Box<dyn Error>> {
    let mut options = Depth::default();
    let mut words = words.iter();
    while let Some(option) = words.next() {
        let mut depth = || words.next().ok_or_else(usage_error).and_then(|word| millimetres(word));
        match *option {
            "rapid" => options.rapid = Some(depth()?),
            "second" => options.second = Some(depth()?),
            "shield" => options.shield = true,
            _ => return Err(usage_error()),
        }
    }
    Ok(options)
}

fn screen_page(word: &str) -> Result<Page, Box<dyn Error>> {
    Ok(match word {
        "clock" => Page::Clock {
            seconds: false,
            date: true,
        },
        "system" => Page::System,
        "music" => Page::Music,
        "batteries" => Page::Batteries,
        "game" => Page::Game,
        _ => match word.strip_prefix("text:") {
            Some(text) => Page::Text { text: text.to_owned() },
            None => return Err(format!("\"{word}\" is not something the screen shows").into()),
        },
    })
}

fn print(details: &SetupDetails, library: &Library) {
    print_field("Keyboard", format!("{} ({})", details.name, details.device));
    print_field(
        "Setup",
        match &details.program {
            Some(program) => format!("while {program} is in front"),
            None => "every day".to_owned(),
        },
    );
    if let Some(problem) = &details.problem {
        print_field("Problem", problem);
    }
    let Setup {
        touch,
        shortcuts,
        screen,
        light,
    } = &details.setup;
    // What is not set here, but applies: said as such.
    let origin = |set: bool| match (set, &details.program) {
        (true, _) => "set by Rigsapp",
        (false, Some(_)) => "as every day",
        (false, None) => "the keyboard's own",
    };
    print_field("Depths", origin(touch.is_some()));
    if let Some(touch) = touch.as_ref().or(details.under.touch.as_ref()) {
        print_touch(touch, &details.depth_keys);
    }
    print_field("Keys", origin(shortcuts.is_some()));
    if let Some(shortcuts) = shortcuts.as_ref().or(details.under.shortcuts.as_ref()) {
        print_shortcuts(shortcuts, library);
    }
    print_field("Screen", origin(screen.is_some()));
    if let Some(screen) = screen.as_ref().or(details.under.screen.as_ref()) {
        for page in &screen.pages {
            print_field("", page_name(page));
        }
        print_field("", format!("{} s each", screen.stay));
    }
    if details.program.is_some() {
        print_field("Colours", if light.is_some() { "its own" } else { "as every day" });
    }
    for game in &details.games {
        let used = details.in_use.as_deref() == Some(&*game.program);
        print_field(
            "Game",
            format!(
                "{} ({}){}",
                game.name,
                game.program,
                if used { ", in use now" } else { "" }
            ),
        );
    }
    if let Some(live) = details.live {
        print_field(
            "Live",
            if live {
                "the game says what happens in it"
            } else {
                "not asked yet (`connect-game`)"
            },
        );
    }
    print_pc_keys(&details.stored.pc_keys);
    for (number, name) in (1..).zip(&details.stored.names) {
        print_field(&format!("Memory {number}"), name);
    }
}

pub fn print_touch(touch: &Touch, keys: &[String]) {
    let mut by_depth: Vec<(Depth, Vec<&str>)> = Vec::new();
    for key in keys {
        let depth = touch.depth(key);
        match by_depth.iter_mut().find(|(of, _)| *of == depth) {
            Some((_, keys)) => keys.push(key),
            None => by_depth.push((depth, vec![key])),
        }
    }
    for (depth, keys) in by_depth {
        let which = if keys.len() > NAMED_KEYS {
            format!("{} keys", keys.len())
        } else {
            keys.join(", ")
        };
        print_field("", format!("{}: {which}", depth_text(depth)));
    }
    print_field("Rapid Tap", if touch.tap { "on" } else { "off" });
    for pair in &touch.pairs {
        let both = if pair.both { ", both at the bottom" } else { "" };
        print_field(
            "",
            format!("{} / {}, {}{both}", pair.first, pair.second, tap_text(pair)),
        );
    }
}

/// Which one counts when both are held.
fn tap_text(pair: &Pair) -> String {
    match pair.mode {
        0 => "the last one pressed".to_owned(),
        1 => format!("always {}", pair.first),
        2 => format!("always {}", pair.second),
        3 => "neither".to_owned(),
        other => format!("mode {other}"),
    }
}

fn depth_text(depth: Depth) -> String {
    let mm = |tenths: u8| format!("{:.1} mm", f32::from(tenths) / 10.0);
    let mut text = mm(depth.press);
    if let Some(rapid) = depth.rapid {
        text += &format!(", Rapid Trigger {}", mm(rapid));
    }
    if depth.shield {
        text += ", protected";
    }
    if let Some(second) = depth.second {
        text += &format!(", second action at {}", mm(second));
    }
    text
}

fn print_shortcuts(shortcuts: &Shortcuts, library: &Library) {
    if let Some(key) = &shortcuts.fn_key {
        print_field("", format!("Fn key: {key}"));
    }
    for (layer, name) in [(Layer::Normal, ""), (Layer::Fn, "Fn + "), (Layer::Second, "deep ")] {
        for (key, action) in shortcuts.layer(layer) {
            print_field("", format!("{name}{key}: {}", action_text(action, library)));
        }
    }
}

fn action_text(action: &KeyAction, library: &Library) -> String {
    match action {
        KeyAction::Nothing => "nothing".to_owned(),
        KeyAction::Keys { usages } if let Some(name) = pc_action(library, usages) => {
            format!("\"{name}\", done by the PC")
        }
        KeyAction::Keys { usages } => usages
            .iter()
            .map(|&usage| keyboard_name(usage).map_or_else(|| format!("0x{usage:02X}"), str::to_owned))
            .collect::<Vec<_>>()
            .join(" + "),
        KeyAction::Media { usage } => {
            consumer_name(*usage).map_or_else(|| format!("media 0x{usage:04X}"), str::to_owned)
        }
        KeyAction::Click { button } => format!("mouse button {button}"),
        KeyAction::Scroll { to } => format!("wheel {to:?}").to_lowercase(),
    }
}

/// The user's action these keys stand for.
fn pc_action<'a>(library: &'a Library, usages: &[u8]) -> Option<&'a str> {
    let trigger = Trigger::of_keys(usages)?;
    let action = library.actions.iter().find(|action| action.trigger == trigger)?;
    Some(&action.name)
}

fn page_name(page: &Page) -> String {
    match page {
        Page::Clock { .. } => "clock".to_owned(),
        Page::Text { text } => format!("text:{text}"),
        Page::Picture { .. } => "a picture".to_owned(),
        Page::Animation { frames } => format!("an animation of {} pictures", frames.len()),
        Page::System => "system".to_owned(),
        Page::Music => "music".to_owned(),
        Page::Batteries => "batteries".to_owned(),
        Page::Game => "game".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depths_are_typed_in_millimetres() {
        assert_eq!(millimetres("1.8").unwrap(), 18);
        assert_eq!(millimetres("0,1").unwrap(), 1);
        assert_eq!(millimetres("4").unwrap(), 40);
        for wrong in ["0", "4.1", "deep", "-1", "NaN"] {
            assert!(millimetres(wrong).is_err(), "{wrong}");
        }
        let options = depth_options(&["rapid", "0.2", "shield"]).unwrap();
        assert_eq!((options.rapid, options.second, options.shield), (Some(2), None, true));
        assert!(!depth_options(&["second", "3"]).unwrap().shield);
        assert!(depth_options(&["rapid"]).is_err());
    }

    #[test]
    fn screen_pages_are_named() {
        assert_eq!(page_name(&screen_page("text:Hi all").unwrap()), "text:Hi all");
        assert!(screen_page("weather").is_err());
    }
}
