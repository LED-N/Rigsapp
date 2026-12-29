use rigsapp_core::decks::{Again, Dial, Edit, Page, Profile};
use rigsapp_core::screen::Now;

use super::super::letters::Blocks;
use super::super::tests::Shown;
use super::*;

fn model(id: &str) -> &'static Model {
    Model::find(id).unwrap()
}

fn key(step: Step) -> Key {
    Key {
        press: vec![step],
        ..Key::default()
    }
}

fn copy() -> Step {
    Step::Shortcut {
        usage: 0x06,
        modifiers: 1,
    }
}

fn media() -> Step {
    Step::Media { usage: 0xCD }
}

/// Two pages, a folder on the first, a profile for a game.
fn layout() -> Layout {
    let mut layout = Layout::empty();
    let page = |id, parent, keys: Vec<(u8, Key)>| Page {
        id,
        parent,
        keys: keys.into_iter().collect(),
        ..Page::default()
    };
    layout.profiles[0].pages = vec![
        page(
            0,
            None,
            vec![
                (0, key(media())),
                (1, key(Step::OpenPage { page: 2 })),
                (2, key(copy())),
            ],
        ),
        page(1, None, vec![(0, key(Step::Timer { minutes: 1 }))]),
        page(2, Some(0), vec![(0, key(Step::Back))]),
    ];
    let dial = Dial {
        left: vec![Step::PreviousPage],
        right: vec![media()],
        ..Dial::default()
    };
    layout.profiles[0].pages[0].dials.insert(0, dial);
    layout.profiles.push(Profile {
        name: "Jeu".to_owned(),
        programs: vec!["game.exe".to_owned()],
        pages: vec![Page::default()],
    });
    layout.check().unwrap();
    layout
}

struct Bench {
    runner: Runner,
    panel: Shown,
    now: Instant,
    facts: Facts,
    muted: bool,
    alone: Duration,
}

impl Bench {
    fn new(id: &str, layout: Layout) -> Self {
        let now = Instant::now();
        Self {
            runner: Runner::new(model(id), layout, true, now),
            panel: Shown::new(model(id)),
            now,
            facts: Facts::default(),
            muted: false,
            alone: Duration::ZERO,
        }
    }

    fn draw(&mut self) -> Option<Duration> {
        let mut around = Around {
            facts: &self.facts,
            muted: self.muted,
            into_minute: Duration::from_secs(20),
            alone: self.alone,
            film: &mut |_| None,
            writer: &mut Blocks,
        };
        self.runner.draw(&mut self.panel, &mut around, self.now).unwrap()
    }

    /// The keys drawn again.
    fn drawn(&mut self) -> Vec<u8> {
        self.panel.keys.clear();
        self.draw();
        self.panel.keys.clone()
    }

    fn does(&mut self, event: Event) -> Vec<Order> {
        self.runner.event(event, self.now)
    }

    fn down(&mut self, key: u8) -> Vec<Order> {
        self.does(Event::Key { key, down: true })
    }

    fn up(&mut self, key: u8) -> Vec<Order> {
        self.does(Event::Key { key, down: false })
    }

    fn later(&mut self, ms: u64) {
        self.now += Duration::from_millis(ms);
    }
}

#[test]
fn only_what_changed_is_drawn_again() {
    let mut bench = Bench::new("stream-deck-mini", layout());
    assert_eq!(bench.drawn(), [0, 1, 2, 3, 4, 5]);
    assert_eq!(bench.panel.brightness, 70);
    assert!(bench.drawn().is_empty());
    let changed = Edit::Key {
        profile: 0,
        page: 0,
        key: 2,
        set: None,
    };
    let changed = changed.apply(
        Some(bench.runner.layout()),
        rigsapp_core::decks::Shape {
            keys: 6,
            releases: true,
            ..Default::default()
        },
    );
    bench.runner.set_layout(changed.unwrap().unwrap(), bench.now);
    assert_eq!(bench.drawn(), [2]);
}

#[test]
fn nothing_wakes_a_page_that_does_not_change() {
    let mut still = layout();
    still.rest_after = None;
    assert_eq!(Bench::new("stream-deck-mini", still.clone()).draw(), None);
    // Some decks go dark if they hear nothing.
    assert_eq!(
        Bench::new(
            "ulanzi-d200",
            Layout {
                info: Info::Nothing,
                ..still
            }
        )
        .draw(),
        Some(Duration::from_secs(10))
    );
}

#[test]
fn a_press_does_what_was_set() {
    let mut bench = Bench::new("stream-deck-mini", layout());
    assert_eq!(bench.down(0), [Order::Do(vec![media()])]);
    assert!(bench.up(0).is_empty());
    assert!(bench.down(5).is_empty());
    // A shortcut alone stays down with its key.
    assert_eq!(
        bench.down(2),
        [Order::Hold {
            usage: 6,
            modifiers: 1,
            down: true
        }]
    );
    assert_eq!(
        bench.up(2),
        [Order::Hold {
            usage: 6,
            modifiers: 1,
            down: false
        }]
    );
    // Unplugged or locked while held: let go all the same.
    bench.down(2);
    assert_eq!(
        bench.runner.set_seen(false, bench.now),
        [Order::Hold {
            usage: 6,
            modifiers: 1,
            down: false
        }]
    );
}

#[test]
fn a_deck_that_never_says_a_key_is_let_go_holds_nothing() {
    let mut bench = Bench::new("akp153", layout());
    assert_eq!(bench.down(2), [Order::Do(vec![copy()])]);
    assert_eq!(bench.down(2), [Order::Do(vec![copy()])]);
    assert!(bench.runner.let_go().is_empty());
}

#[test]
fn a_long_press_does_something_else() {
    let mut set = layout();
    set.profiles[0].pages[0].keys.insert(
        3,
        Key {
            press: vec![media()],
            hold: vec![Step::Sleep],
            ..Key::default()
        },
    );
    let mut bench = Bench::new("stream-deck-mini", set);
    assert!(bench.down(3).is_empty());
    assert_eq!(bench.draw(), Some(LONG));
    bench.later(100);
    assert!(bench.runner.time(bench.now).is_empty());
    assert_eq!(bench.up(3), [Order::Do(vec![media()])]);
    bench.down(3);
    bench.later(600);
    assert_eq!(bench.runner.time(bench.now), [Order::Do(vec![Step::Sleep])]);
    assert!(bench.runner.time(bench.now).is_empty());
    assert!(bench.up(3).is_empty());
}

#[test]
fn a_key_goes_back_and_forth() {
    let mut set = layout();
    let again = Again {
        face: Face::icon("stop"),
        press: vec![Step::Sleep],
    };
    set.profiles[0].pages[0].keys.insert(
        0,
        Key {
            again: Some(again),
            ..key(media())
        },
    );
    let mut bench = Bench::new("stream-deck-mini", set);
    bench.draw();
    assert_eq!(bench.down(0), [Order::Do(vec![media()])]);
    assert_eq!(bench.drawn(), [0]);
    bench.up(0);
    assert_eq!(bench.down(0), [Order::Do(vec![Step::Sleep])]);
    assert_eq!(bench.drawn(), [0]);
}

#[test]
fn pages_folders_and_profiles_are_opened() {
    let mut bench = Bench::new("stream-deck-plus", layout());
    let step = |bench: &mut Bench, step| bench.runner.own_step(&step, bench.now);
    step(&mut bench, Step::OpenPage { page: 2 });
    assert_eq!(bench.runner.shown(), (0, 2));
    step(&mut bench, Step::Back);
    bench.does(Event::Swipe { forward: true });
    assert_eq!(bench.runner.shown(), (0, 1));
    // The folder is not among them.
    bench.does(Event::Swipe { forward: true });
    assert_eq!(bench.runner.shown(), (0, 0));
    step(&mut bench, Step::Profile { name: "Jeu".to_owned() });
    assert_eq!(bench.runner.shown(), (1, 0));
    assert!(step(&mut bench, Step::Brightness { by: 100 }));
    assert!(!step(&mut bench, Step::Brightness { by: 5 }));
    assert_eq!(bench.runner.layout().brightness, 100);
}

#[test]
fn a_program_has_its_profile_while_it_is_in_front() {
    let mut bench = Bench::new("stream-deck-plus", layout());
    bench.runner.in_front("GAME.exe", bench.now);
    assert_eq!(bench.runner.shown().0, 1);
    // Another chosen by hand stays, until another program comes.
    bench.runner.own_step(&Step::Profile { name: String::new() }, bench.now);
    bench.runner.in_front("game.exe", bench.now);
    assert_eq!(bench.runner.shown().0, 0);
    bench.runner.in_front("other.exe", bench.now);
    bench.runner.in_front("game.exe", bench.now);
    assert_eq!(bench.runner.shown().0, 1);
}

#[test]
fn a_dial_turned_fast_does_it_several_times() {
    let mut bench = Bench::new("stream-deck-plus", layout());
    assert_eq!(bench.does(Event::Turn { dial: 0, by: 3 }).len(), 3);
    assert_eq!(
        bench.does(Event::Turn { dial: 0, by: -1 }),
        [Order::Do(vec![Step::PreviousPage])]
    );
    assert!(bench.does(Event::Turn { dial: 1, by: 1 }).is_empty());
    assert!(bench.does(Event::Dial { dial: 0, down: true }).is_empty());
}

#[test]
fn a_timer_counts_rings_and_stops() {
    let mut bench = Bench::new("stream-deck-mini", layout());
    bench.runner.go(0, 1, bench.now);
    bench.draw();
    assert!(bench.down(0).is_empty());
    assert_eq!(bench.drawn(), [0]);
    bench.later(1500);
    assert_eq!(bench.drawn(), [0]);
    // The next second, and no sooner.
    assert_eq!(bench.draw(), Some(Duration::from_millis(501)));
    bench.later(59_000);
    assert_eq!(bench.runner.time(bench.now), [Order::Ring]);
    bench.draw();
    bench.later(500);
    assert_eq!(bench.drawn(), [0]);
    bench.up(0);
    assert!(bench.down(0).is_empty());
    bench.draw();
    assert!(bench.runner.time(bench.now + Duration::from_secs(600)).is_empty());
}

#[test]
fn it_rests_when_nobody_is_there_and_wakes_without_doing_anything() {
    let mut set = layout();
    set.rest_after = Some(1);
    let mut bench = Bench::new("stream-deck-mini", set);
    assert_eq!(bench.draw(), Some(Duration::from_secs(60)));
    bench.later(61_000);
    // Someone types: not resting.
    bench.draw();
    assert_eq!(bench.panel.brightness, 70);
    bench.alone = Duration::from_secs(61);
    assert_eq!(bench.draw(), Some(LOOK));
    assert_eq!(bench.panel.brightness, 0);
    assert!(bench.down(0).is_empty());
    bench.draw();
    assert_eq!(bench.panel.brightness, 70);
    assert_eq!(bench.down(0), [Order::Do(vec![media()])]);
    // Back at the PC, without touching the deck.
    bench.later(61_000);
    bench.draw();
    assert_eq!(bench.panel.brightness, 0);
    bench.alone = Duration::ZERO;
    bench.draw();
    assert_eq!(bench.panel.brightness, 70);
}

#[test]
fn its_clock_covers_the_deck() {
    let mut set = layout();
    (set.rest_after, set.rest) = (Some(1), Rest::Clock);
    let mut bench = Bench::new("stream-deck-mk2", set);
    bench.draw();
    bench.later(61_000);
    bench.alone = Duration::from_secs(61);
    assert_eq!(bench.drawn().len(), 15);
    assert_eq!(bench.panel.brightness, 30);
    assert!(bench.drawn().is_empty());
    bench.facts.now = Now {
        minute: 1,
        ..Now::default()
    };
    assert_eq!(bench.drawn().len(), 15);
}

#[test]
fn a_locked_pc_opens_nothing() {
    let mut bench = Bench::new("stream-deck-mini", layout());
    bench.draw();
    bench.runner.set_seen(false, bench.now);
    bench.draw();
    assert_eq!(bench.panel.brightness, 0);
    assert!(bench.down(0).is_empty() && bench.does(Event::Swipe { forward: true }).is_empty());
    bench.runner.set_seen(true, bench.now);
    bench.draw();
    assert_eq!(bench.panel.brightness, 70);
}

#[test]
fn a_muted_microphone_is_seen_on_its_key() {
    let mut set = layout();
    let mute = Step::Pc {
        action: Action::ToggleMicrophone,
    };
    set.profiles[0].pages[0].keys.insert(
        4,
        Key {
            face: Face::icon("microphone"),
            ..key(mute)
        },
    );
    let mut bench = Bench::new("stream-deck-mini", set);
    bench.draw();
    bench.muted = true;
    assert_eq!(bench.drawn(), [4]);
}

#[test]
fn every_model_shows_a_page() {
    for model in rigsapp_hid::decks::MODELS {
        let shape = super::super::shape_of(model);
        let mut set = Layout::ready(shape);
        set.glow = Some(Colour([1, 2, 3]));
        set.rest = Rest::Clock;
        let mut bench = Bench::new(model.id, set);
        bench.draw();
        assert_eq!(bench.panel.keys.len(), usize::from(model.keys), "{}", model.name);
        assert_eq!(bench.panel.others.contains(&"glow"), model.glow > 0, "{}", model.name);
        assert_eq!(
            bench.panel.others.contains(&"info"),
            model.info.is_some(),
            "{}",
            model.name
        );
        assert_eq!(
            bench.panel.others.contains(&"button"),
            model.button_lights,
            "{}",
            model.name
        );
        // Then its clock.
        bench.later(16 * 60_000);
        bench.alone = Duration::from_secs(16 * 60);
        bench.draw();
    }
}

fn macro_named(name: &str) -> Step {
    Step::Pc {
        action: Action::PlayMacro { name: name.to_owned() },
    }
}

#[test]
fn two_presses_in_a_row_do_something_else() {
    let mut set = layout();
    let double = Key {
        double: vec![Step::Sleep],
        ..key(media())
    };
    set.profiles[0].pages[0].keys.insert(3, double);
    for (deck, releases) in [("stream-deck-mini", true), ("akp153", false)] {
        let mut bench = Bench::new(deck, set.clone());
        let press = |bench: &mut Bench| {
            let mut orders = bench.down(3);
            if releases {
                orders.extend(bench.up(3));
            }
            orders
        };
        assert!(press(&mut bench).is_empty(), "{deck}: perhaps the first of two");
        assert_eq!(bench.draw(), Some(DOUBLE));
        bench.later(100);
        assert_eq!(press(&mut bench), [Order::Do(vec![Step::Sleep])], "{deck}");
        bench.later(1000);
        assert!(bench.runner.time(bench.now).is_empty(), "{deck}: only the double one");
        press(&mut bench);
        bench.later(400);
        assert_eq!(
            bench.runner.time(bench.now),
            [Order::Do(vec![media()])],
            "{deck}: it was alone"
        );
    }
}

#[test]
fn one_step_is_drawn_at_random() {
    let mut set = layout();
    let random = Key {
        press: vec![media(), Step::Sleep],
        random: true,
        ..Key::default()
    };
    set.profiles[0].pages[0].keys.insert(0, random);
    let mut bench = Bench::new("akp153", set);
    let (one, other) = (Order::Do(vec![media()]), Order::Do(vec![Step::Sleep]));
    let drawn: Vec<Order> = (0..64).flat_map(|_| bench.down(0)).collect();
    assert_eq!(drawn.len(), 64);
    assert!(drawn.contains(&one) && drawn.contains(&other));
    assert!(drawn.iter().all(|order| *order == one || *order == other));
}

#[test]
fn a_dial_turned_while_held_does_something_else() {
    let mut set = layout();
    let dial = Dial {
        right: vec![media()],
        press: vec![Step::Sleep],
        held_right: vec![Step::NextPage],
        ..Dial::default()
    };
    set.profiles[0].pages[0].dials.insert(0, dial);
    let mut bench = Bench::new("stream-deck-plus", set);
    let dial = |down| Event::Dial { dial: 0, down };
    let turn = Event::Turn { dial: 0, by: 1 };
    assert_eq!(bench.does(turn), [Order::Do(vec![media()])]);
    assert!(bench.does(dial(true)).is_empty());
    assert_eq!(bench.does(turn), [Order::Do(vec![Step::NextPage])]);
    assert!(bench.does(dial(false)).is_empty(), "it was turned: not a press");
    bench.does(dial(true));
    assert_eq!(bench.does(dial(false)), [Order::Do(vec![Step::Sleep])]);
    assert_eq!(bench.does(turn), [Order::Do(vec![media()])]);
}

#[test]
fn a_macro_knows_how_long_its_key_is_held() {
    let mut set = layout();
    set.profiles[0].pages[0].keys.insert(0, key(macro_named("Tir")));
    let mut bench = Bench::new("stream-deck-mini", set.clone());
    let grip = |orders: &[Order]| match orders {
        [Order::DoHeld(steps, grip)] if *steps == [macro_named("Tir")] => grip.clone(),
        other => panic!("{other:?}"),
    };
    let held = grip(&bench.down(0));
    assert!(held.is_held());
    bench.up(0);
    assert!(!held.is_held());
    // The PC is locked, or the deck is gone.
    let held = grip(&bench.down(0));
    bench.runner.let_go();
    assert!(!held.is_held());
    let mut bench = Bench::new("akp153", set);
    assert_eq!(bench.down(0), [Order::Do(vec![macro_named("Tir")])]);
}
