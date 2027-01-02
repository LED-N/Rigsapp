//! Made-up key decks for `--demo`: one in use, one never set.

use rigsapp_core::actions::Action;
use rigsapp_core::decks::{Edit, Face, Key, Layout, Page, Profile, Shape, Step};
use rigsapp_core::light_show::Colour;
use rigsapp_ipc::{DeckDetails, DeckInfo, DeckPlace, ReplyBody, RequestBody};

struct DemoDeck {
    info: DeckInfo,
    layout: Option<Layout>,
    marked: Option<Layout>,
    shown: DeckPlace,
    asleep: bool,
}

pub struct DemoDecks {
    decks: Vec<DemoDeck>,
}

fn key(text: &str, icon: &str, ground: [u8; 3], step: Step) -> Key {
    Key {
        face: Face {
            text: text.to_owned(),
            ground: Colour(ground),
            ..Face::icon(icon)
        },
        press: vec![step],
        ..Key::default()
    }
}

fn open(target: &str) -> Step {
    Step::Pc {
        action: Action::Open {
            target: target.to_owned(),
            arguments: String::new(),
        },
    }
}

fn layout(shape: Shape) -> Layout {
    let mut layout = Layout::ready(shape);
    let everyday = &mut layout.profiles[0];
    everyday.pages.push(Page {
        id: 1,
        name: "Stream".to_owned(),
        parent: None,
        keys: [
            (0, key("Live", "live", [150, 20, 30], open("https://www.twitch.tv"))),
            (1, key("Discord", "headset", [70, 80, 190], open("discord://"))),
            (2, key("5 min", "timer", [28, 28, 32], Step::Timer { minutes: 5 })),
        ]
        .into(),
        dials: Default::default(),
    });
    layout.profiles.push(Profile {
        name: "Fortnite".to_owned(),
        programs: vec!["fortniteclient-win64-shipping.exe".to_owned()],
        pages: vec![Page::default()],
    });
    layout
}

impl DemoDecks {
    pub fn new() -> Self {
        let plus = DeckInfo {
            deck: "demo-plus".to_owned(),
            name: "Elgato Stream Deck +".to_owned(),
            model: "stream-deck-plus".to_owned(),
            shape: Shape {
                keys: 8,
                buttons: 0,
                columns: 4,
                dials: 4,
                releases: true,
            },
            key: Some((120, 120)),
            dial_screens: 4,
            dial_screen: Some((200, 100)),
            touch: true,
            ..DeckInfo::default()
        };
        let mk2 = DeckInfo {
            deck: "demo-mk2".to_owned(),
            name: "Elgato Stream Deck MK.2".to_owned(),
            model: "stream-deck-mk2".to_owned(),
            shape: Shape {
                keys: 15,
                buttons: 0,
                columns: 5,
                dials: 0,
                releases: true,
            },
            key: Some((72, 72)),
            ..DeckInfo::default()
        };
        let set = layout(plus.shape);
        let deck = |info, layout: Option<Layout>| DemoDeck {
            info,
            marked: layout.clone(),
            layout,
            shown: DeckPlace { profile: 0, page: 0 },
            asleep: false,
        };
        Self {
            decks: vec![deck(plus, Some(set)), deck(mk2, None)],
        }
    }

    pub fn decks(&self) -> Vec<DeckInfo> {
        self.decks.iter().map(|deck| deck.info.clone()).collect()
    }

    pub fn answer(&mut self, request: &RequestBody) -> ReplyBody {
        let (name, view) = match request {
            RequestBody::Deck { deck, profile, page }
            | RequestBody::EditDeck {
                deck, profile, page, ..
            }
            | RequestBody::UndoDeckChanges { deck, profile, page } => (deck, (*profile, *page)),
            _ => {
                for deck in &mut self.decks {
                    deck.marked = deck.layout.clone();
                }
                return ReplyBody::Done { warnings: Vec::new() };
            }
        };
        let Some(deck) = self.decks.iter_mut().find(|deck| deck.info.deck == *name) else {
            return ReplyBody::Error {
                message: "this deck is not plugged in".to_owned(),
            };
        };
        match request {
            RequestBody::EditDeck { edit, .. } => match &**edit {
                Edit::Show { profile, page } => {
                    deck.shown = DeckPlace {
                        profile: *profile,
                        page: *page,
                    };
                }
                Edit::Sleep { on } => deck.asleep = *on,
                edit => match edit.apply(deck.layout.as_ref(), deck.info.shape) {
                    Ok(layout) => deck.layout = layout,
                    Err(message) => return ReplyBody::Error { message },
                },
            },
            RequestBody::UndoDeckChanges { .. } => deck.layout = deck.marked.clone(),
            _ => {}
        }
        let mut details = deck.layout.as_ref().map_or_else(DeckDetails::default, |layout| {
            let known = layout.profiles.get(deck.shown.profile);
            let there = known.is_some_and(|known| known.page(deck.shown.page).is_some());
            DeckDetails::of(layout, view, there.then_some(deck.shown))
        });
        details.deck.clone_from(name);
        details.driven = deck.layout.is_some();
        details.works = details.driven;
        details.asleep = deck.asleep;
        details.can_undo = deck.layout != deck.marked;
        ReplyBody::Deck(Box::new(details))
    }
}
