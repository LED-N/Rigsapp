//! `rigsapp-cli service decks …`: the key decks (Stream Deck and the like), through the service, as
//! the interface shows them.

use std::error::Error;
use std::thread;
use std::time::Duration;

use rigsapp_core::decks::{Edit, Key};
use rigsapp_ipc::{Client, DeckDetails, DeckInfo, ReplyBody, RequestBody};

use super::{connect, unexpected};
use crate::device::print_field;
use crate::{CliResult, usage_error};

/// Opening a deck and sending it a page.
const SETTLE: Duration = Duration::from_secs(2);

pub fn run(args: &[&str]) -> CliResult {
    let mut client = connect()?;
    let decks = match client.request(RequestBody::State)? {
        ReplyBody::State(state) => state.decks.clone(),
        other => return Err(unexpected(&other)),
    };
    match args {
        [] => {
            if decks.is_empty() {
                println!("No key deck Rigsapp knows is plugged in.");
            }
            for (index, deck) in decks.iter().enumerate() {
                if index > 0 {
                    println!();
                }
                print(index + 1, deck, &read(&mut client, deck)?);
            }
            return Ok(());
        }
        ["mark"] => {
            return match client.request(RequestBody::MarkDecks)? {
                ReplyBody::Done { .. } => Ok(()),
                other => Err(unexpected(&other)),
            };
        }
        _ => {}
    }
    let (number, change) = args.split_first().ok_or_else(usage_error)?;
    let place = number.parse::<usize>().ok().and_then(|number| number.checked_sub(1));
    let deck = place
        .and_then(|place| decks.get(place))
        .ok_or_else(|| format!("no deck {number}: `rigsapp-cli service decks` lists them"))?;
    let edit = match change {
        ["start"] => Edit::Start { ready: true },
        ["leave"] => Edit::Leave,
        ["brightness", percent] => Edit::Brightness {
            percent: percent.parse()?,
        },
        ["sleep", on] => Edit::Sleep { on: super::switch(on)? },
        ["page", page] => {
            let details = read(&mut client, deck)?;
            let pages = details.profiles.get(details.profile).map(|profile| &profile.pages);
            let place = page.parse::<usize>().ok().and_then(|page| page.checked_sub(1));
            let page = pages.zip(place).and_then(|(pages, place)| pages.get(place));
            Edit::Show {
                profile: details.profile,
                page: page.ok_or("no such page")?.id,
            }
        }
        ["undo"] => {
            let request = RequestBody::UndoDeckChanges {
                deck: deck.deck.clone(),
                profile: None,
                page: None,
            };
            answer(&mut client, request)?;
            return show(&mut client, number, deck);
        }
        _ => return Err(usage_error()),
    };
    let request = RequestBody::EditDeck {
        deck: deck.deck.clone(),
        profile: None,
        page: None,
        edit: Box::new(edit),
    };
    answer(&mut client, request)?;
    show(&mut client, number, deck)
}

fn show(client: &mut Client, number: &str, deck: &DeckInfo) -> CliResult {
    thread::sleep(SETTLE);
    print(number.parse()?, deck, &read(client, deck)?);
    Ok(())
}

fn read(client: &mut Client, deck: &DeckInfo) -> Result<DeckDetails, Box<dyn Error>> {
    let request = RequestBody::Deck {
        deck: deck.deck.clone(),
        profile: None,
        page: None,
    };
    answer(client, request)
}

fn answer(client: &mut Client, request: RequestBody) -> Result<DeckDetails, Box<dyn Error>> {
    match client.request(request)? {
        ReplyBody::Deck(details) => Ok(*details),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

fn print(number: usize, deck: &DeckInfo, details: &DeckDetails) {
    println!("{number}. {}", deck.name);
    let shape = deck.shape;
    let mut has = format!("{} keys in {} columns", shape.keys, shape.columns);
    if let Some((width, height)) = deck.key {
        has += &format!(" ({width} x {height})");
    }
    if shape.buttons > 0 {
        has += &format!(", {} plain buttons", shape.buttons);
    }
    if shape.dials > 0 {
        has += &format!(", {} dials", shape.dials);
    }
    print_field("  It has", has);
    if let Some(app) = &details.vendor_app {
        print_field("  Left to", app);
    }
    if !details.driven {
        print_field("  Rigsapp", "leaves it alone (`start`, or its page in Rigsapp)");
        return;
    }
    print_field(
        "  Rigsapp",
        match (&details.problem, details.works) {
            (Some(problem), _) => problem.as_str(),
            (None, true) => "drives it",
            (None, false) => "not open yet",
        },
    );
    print_field("  Brightness", format!("{} %", details.brightness));
    for (index, profile) in details.profiles.iter().enumerate() {
        let name = if index == 0 { "every day" } else { &profile.name };
        let pages: Vec<&str> = profile
            .pages
            .iter()
            .map(|page| if page.name.is_empty() { "unnamed" } else { &page.name })
            .collect();
        let mut text = format!("{} page(s): {}", pages.len(), pages.join(", "));
        if !profile.programs.is_empty() {
            text += &format!("; with {}", profile.programs.join(", "));
        }
        print_field(&format!("  {name}"), text);
    }
    for (key, set) in &details.page.keys {
        print_field(&format!("  Key {}", key + 1), about(set));
    }
}

fn about(key: &Key) -> String {
    let written = if key.face.text.is_empty() {
        key.face.icon.as_deref().unwrap_or("no text")
    } else {
        &key.face.text
    };
    format!("{written}, {} step(s)", key.steps().count())
}
