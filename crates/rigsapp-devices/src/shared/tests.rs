use std::collections::BTreeMap;

use rigsapp_core::gamepad::Binding;
use rigsapp_core::keyboard_setup::{Depth, KeyAction, Shortcuts, Touch};
use rigsapp_core::light_show::{Film, Layer, Motion, Show, presets, usual};
use rigsapp_core::macros::Step;

use super::*;
use crate::profiles::MicrophoneSettings;

/// The id of a sound of the soundboard.
const SOUND: &str = "0123456789abcdef";

fn db() -> DeviceDb {
    DeviceDb::builtin().expect("the device base")
}

fn a_voice(gain: f32) -> Preset {
    Preset::parse(&format!("[[effect]]\ntype = \"gate\"\nthreshold_db = {gain}\n")).expect("a preset")
}

fn voice(name: &str, gain: f32) -> Voice {
    Voice {
        name: name.to_owned(),
        own: true,
        preset: Some(a_voice(gain)),
    }
}

fn lights(keys: &str) -> DeviceSettings {
    DeviceSettings {
        brightness: Some(2),
        colours: vec![(keys.to_owned(), "FF0000".to_owned())],
        ..DeviceSettings::default()
    }
}

fn key(usage: u8, down: bool) -> Step {
    Step::Key { usage, down }
}

fn a_macro(name: &str) -> Macro {
    Macro {
        name: name.to_owned(),
        steps: vec![key(4, true), key(4, false)],
        ..Macro::default()
    }
}

/// A keyboard with depths, which every setup of these tests fits.
fn apex(id: &str) -> Keyboard {
    let mut setups = Setups::default();
    setups.everyday.touch = Some(Touch {
        keys: BTreeMap::from([(
            "q".to_owned(),
            Depth {
                press: 3,
                ..Depth::default()
            },
        )]),
        ..Touch::default()
    });
    setups.add_game("Fortnite", "fortnite.exe").expect("a game");
    setups.games[0].setup.shortcuts = Some(Shortcuts {
        normal: BTreeMap::from([("e".to_owned(), KeyAction::Keys { usages: vec![5] })]),
        ..Shortcuts::default()
    });
    Keyboard {
        id: id.to_owned(),
        name: "Apex Pro TKL Gen 3 · #2".to_owned(),
        light: Some(lights("all")),
        setups: Some(setups),
    }
}

/// A friend's PC with one of everything.
fn friend() -> Here {
    let mut library = Library::default();
    library.set_macro(a_macro("Copy")).expect("a macro");
    let actions = [
        (
            "Site",
            Action::Open {
                target: "https://example.com/a".to_owned(),
                arguments: String::new(),
            },
        ),
        (
            "Game",
            Action::Open {
                target: r"C:\Users\Zoe\game.exe".to_owned(),
                arguments: String::new(),
            },
        ),
        (
            "Horn",
            Action::PlaySound {
                sound: SOUND.to_owned(),
            },
        ),
        (
            "Copy that",
            Action::PlayMacro {
                name: "Copy".to_owned(),
            },
        ),
        (
            "Play",
            Action::ApplyProfile {
                name: "Night".to_owned(),
            },
        ),
    ];
    for (name, action) in actions {
        library.set_action(name, action).expect("an action");
    }
    let mut controllers = gamepad::Settings::default();
    controllers.profile.buttons[0] = Binding::key(b'A', 0);
    controllers
        .games
        .insert("steam#730".to_owned(), controllers.profile.clone());
    let path = gamepad::game_token("file", r"C:\Users\Zoe\game.exe");
    controllers.games.insert(path, controllers.profile.clone());
    let profile = Profile {
        programs: vec!["cs2.exe".to_owned()],
        devices: BTreeMap::from([
            ("apex--unit-SERIAL123".to_owned(), lights("q,w")),
            (
                "g502".to_owned(),
                DeviceSettings {
                    onboard: Some(2),
                    ..DeviceSettings::default()
                },
            ),
        ]),
        microphone: Some(MicrophoneSettings {
            preset: "Deep".to_owned(),
        }),
        windows: None,
    };
    Here {
        profiles: vec![("Night".to_owned(), Some(profile))],
        voices: vec![
            voice("Deep", -40.0),
            Voice {
                own: false,
                ..voice("raw", -30.0)
            },
        ],
        library,
        controllers: Some(controllers),
        keyboards: vec![apex("apex--unit-SERIAL123")],
        made_voice: String::new(),
    }
}

fn mine() -> Here {
    Here {
        controllers: Some(gamepad::Settings::default()),
        keyboards: vec![Keyboard {
            light: None,
            setups: Some(Setups::default()),
            ..apex("apex")
        }],
        ..Here::default()
    }
}

fn received(from: &Here) -> Vec<Piece> {
    let (pieces, _) = offered(from, &db(), Vec::new());
    let file = write(pieces.iter().collect()).expect("a file");
    let read = read(&file).expect("the same file");
    assert_eq!(read.ignored, 0);
    assert_eq!(read.pieces, pieces, "nothing is lost on the way");
    read.pieces
}

fn one(piece: Piece, here: &Here) -> Examined {
    examine(vec![piece], here, &db()).remove(0)
}

fn all(examined: &[Examined]) -> BTreeSet<usize> {
    (0..examined.len()).collect()
}

#[test]
fn nothing_personal_is_in_the_file() {
    let (pieces, kept) = offered(&friend(), &db(), Vec::new());
    let text = String::from_utf8(write(pieces.iter().collect()).expect("a file")).expect("text");
    for personal in ["SERIAL", "unit", "Zoe", "C:", "game.exe", "file#", "onboard", "g502"] {
        assert!(!text.contains(personal), "{personal} is in {text}");
    }
    assert_eq!(kept.len(), 3, "{kept:?}");
    assert!(kept.contains(&Kept::Opens("Game".to_owned())));
    assert!(kept.contains(&Kept::Plays("Horn".to_owned())));
    assert!(text.contains("https://example.com/a"));
}

/// A clip is a file of this PC, made from one of the user's own.
#[test]
fn a_clip_stays_on_the_pc() {
    let film = Film {
        id: "0123456789abcdef".to_owned(),
        whole: false,
        vivid: true,
    };
    let mut show = Show::default();
    show.set_effect(&["a".to_owned()], Some(presets::clip(film, 1000)));
    show.set_effect(&["b".to_owned()], Some(usual(Motion::Wave, None)));
    let shared = show.without_clips();
    assert_eq!(shared.layers.len(), 1);
    assert_eq!(shared.layers[0].keys, ["b"]);
}

#[test]
fn what_a_friend_has_comes_in_and_goes_out_again() {
    let mut here = mine();
    let before = here.clone();
    let examined = examine(received(&friend()), &here, &db());
    for one in &examined {
        assert_eq!(one.fate, Fate::New, "{one:?}");
    }
    let mut plan = plan(&examined, &all(&examined), &here, None);
    assert_eq!(plan.len(), examined.len());
    let kept = serde_json::to_string(&plan).expect("a plan is kept in a file");
    assert_eq!(plan, serde_json::from_str(&kept).expect("and read again"));

    assert_eq!(plan.take(&mut here), Vec::new());
    let profile = here
        .profiles
        .iter()
        .find(|(name, _)| name == "Night")
        .and_then(|(_, profile)| profile.as_ref());
    let profile = profile.expect("the profile");
    assert_eq!(profile.devices.keys().collect::<Vec<_>>(), ["apex"]);
    assert_eq!(profile.programs, ["cs2.exe"]);
    assert!(here.library.macro_named("Copy").is_some());
    let games = &here.controllers.as_ref().expect("controllers").games;
    assert_eq!(games.keys().collect::<Vec<_>>(), ["steam#730"]);
    let setups = here.keyboards[0].setups.as_ref().expect("setups");
    assert!(setups.everyday.touch.is_some() && setups.game("fortnite.exe").is_some());

    let again = examine(received(&friend()), &here, &db());
    for one in &again {
        assert_eq!(one.fate, Fate::Same, "{one:?}");
    }

    assert_eq!(plan.undo(&mut here), (Vec::new(), Vec::new()));
    assert!(plan.is_empty());
    assert_eq!(here.profiles, before.profiles);
    assert_eq!(here.voices, before.voices);
    assert_eq!(here.library, before.library);
    assert_eq!(here.controllers, before.controllers);
    assert_eq!(here.keyboards, before.keyboards);
}

#[test]
fn undoing_leaves_what_changed_since() {
    let mut here = mine();
    let examined = examine(received(&friend()), &here, &db());
    let mut plan = plan(&examined, &all(&examined), &here, None);
    plan.take(&mut here);
    let mine = |here: &mut Here| here.profiles[0].1.as_mut().expect("a profile").programs.clear();
    mine(&mut here);
    let (left, failed) = plan.undo(&mut here);
    // The profile is the user's now, and it still speaks with this voice.
    assert_eq!(
        (left, failed),
        (vec!["Night".to_owned(), "Deep".to_owned()], Vec::new())
    );
    assert_eq!(here.profiles.len(), 1);
    assert_eq!(here.voices.len(), 1);
    assert!(here.library.actions.is_empty());
}

#[test]
fn what_is_here_is_put_back_after_being_replaced() {
    let mut here = mine();
    let setups = here.keyboards[0].setups.as_mut().expect("setups");
    setups.everyday.touch = Some(Touch::default());
    setups.add_game("Mine", "fortnite.exe").expect("a game");
    setups.games[0].setup.touch = Some(Touch::default());
    here.controllers.as_mut().expect("controllers").profile.buttons[1] = Binding::OFF;
    let before = here.clone();

    let examined = examine(received(&friend()), &here, &db());
    let replaced = examined.iter().filter(|one| one.fate == Fate::Replaces).count();
    assert_eq!(replaced, 3, "{examined:?}");
    let first = suggested(&examined);
    assert!(first.iter().all(|&at| examined[at].fate == Fate::New));
    let mut plan = plan(&examined, &all(&examined), &here, None);
    assert_eq!(plan.take(&mut here), Vec::new());
    assert_ne!(here.keyboards, before.keyboards);
    assert_eq!(plan.undo(&mut here), (Vec::new(), Vec::new()));
    assert_eq!(here.keyboards, before.keyboards);
    assert_eq!(here.controllers, before.controllers);
}

#[test]
fn a_name_already_taken_is_never_written_over() {
    let mut here = mine();
    here.voices.push(voice("deep", -20.0));
    here.profiles.push(("NIGHT".to_owned(), None));
    here.library
        .set_macro(Macro {
            steps: vec![key(9, true), key(9, false)],
            ..a_macro("Copy")
        })
        .expect("a macro");
    let examined = examine(received(&friend()), &here, &db());
    let mut seen = 0;
    for one in &examined {
        match &one.piece {
            Piece::Voice { name, .. } => assert_eq!(name, "Deep 2"),
            Piece::Macro { one } => assert_eq!(one.name, "Copy 2"),
            Piece::Profile { name, profile } if name.starts_with("Night") => {
                assert_eq!(name, "Night 2");
                assert_eq!(profile.microphone.as_ref().expect("a voice").preset, "Deep 2");
                assert_eq!(one.notes, [Note::Renamed("Night".to_owned())]);
            }
            Piece::Action {
                action: Action::PlayMacro { name },
                ..
            } => assert_eq!(name, "Copy 2"),
            Piece::Action {
                action: Action::ApplyProfile { name },
                ..
            } => assert_eq!(name, "Night 2"),
            _ => continue,
        }
        seen += 1;
    }
    assert_eq!(seen, 5);
}

#[test]
fn nothing_received_starts_a_program_or_reads_a_file() {
    let here = mine();
    for target in [
        r"C:\Windows\System32\cmd.exe",
        "calc",
        "file:///C:/a.exe",
        r"\\server\share\a.exe",
        "ms-settings:display",
        "https://good.com@bad.com/",
        "https://exа mple.com",
        "https://localhost",
        "http://exаmple.com",
    ] {
        let action = Action::Open {
            target: target.to_owned(),
            arguments: String::new(),
        };
        let examined = one(
            Piece::Action {
                name: "Mail".to_owned(),
                action,
            },
            &here,
        );
        assert_eq!(examined.fate, Fate::Refused(Refused::Opens), "{target}");
    }
    let action = Action::Open {
        target: "https://example.com".to_owned(),
        arguments: "/x".to_owned(),
    };
    let examined = one(
        Piece::Action {
            name: "Mail".to_owned(),
            action,
        },
        &here,
    );
    assert_eq!(examined.fate, Fate::Refused(Refused::Opens));

    let action = Action::PlaySound {
        sound: SOUND.to_owned(),
    };
    let examined = one(
        Piece::Action {
            name: "Horn".to_owned(),
            action,
        },
        &here,
    );
    assert_eq!(examined.fate, Fate::Refused(Refused::Incomplete));

    // A preset's path would be read, and a server's would be given the user's password.
    for path in [r"\\server\share\voice.toml", r"C:\voice.toml", "missing"] {
        let profile = Profile {
            microphone: Some(MicrophoneSettings {
                preset: path.to_owned(),
            }),
            devices: BTreeMap::from([("apex".to_owned(), lights("q"))]),
            ..Profile::default()
        };
        let examined = one(
            Piece::Profile {
                name: "Voice".to_owned(),
                profile,
            },
            &here,
        );
        assert_eq!(examined.notes, [Note::NoVoice]);
        assert!(matches!(&examined.piece, Piece::Profile { profile, .. } if profile.microphone.is_none()));
    }
    // An action that works with something of the user's own, not of the file.
    let mut here = here;
    here.library.set_macro(a_macro("Mine")).expect("a macro");
    let action = Action::PlayMacro {
        name: "Mine".to_owned(),
    };
    let examined = one(
        Piece::Action {
            name: "Mail".to_owned(),
            action,
        },
        &here,
    );
    assert_eq!(examined.fate, Fate::Refused(Refused::Incomplete));
}

#[test]
fn what_acts_for_the_user_is_never_chosen_beforehand() {
    let examined = examine(received(&friend()), &mine(), &db());
    let first = suggested(&examined);
    for (at, one) in examined.iter().enumerate() {
        let acts = match &one.piece {
            Piece::Macro { .. } => true,
            // Its macro would come with it.
            Piece::Action { action, .. } => !matches!(action, Action::ApplyProfile { .. }),
            _ => false,
        };
        assert_eq!(first.contains(&at), !acts, "{one:?}");
    }
    // Chosen by hand, it brings its macro; the macro taken off takes it along.
    let pieces: Vec<&Piece> = examined.iter().map(|one| &one.piece).collect();
    let place = |wanted: &dyn Fn(&Piece) -> bool| pieces.iter().position(|piece| wanted(piece)).expect("this piece");
    let action = place(&|piece| {
        matches!(
            piece,
            Piece::Action {
                action: Action::PlayMacro { .. },
                ..
            }
        )
    });
    let its_macro = place(&|piece| matches!(piece, Piece::Macro { .. }));
    let mut chosen = first.clone();
    choose(&pieces, |_| true, &mut chosen, action, true);
    assert!(chosen.contains(&its_macro));
    choose(&pieces, |_| true, &mut chosen, its_macro, false);
    assert_eq!(chosen, first);
}

#[test]
fn no_button_received_sets_off_the_users_own_actions() {
    let here = mine();
    let mut profile = gamepad::Profile::default();
    profile.buttons[0] = Binding::key(0x87, 0);
    let examined = one(
        Piece::Controller {
            profile: Box::new(profile),
        },
        &here,
    );
    assert_eq!(examined.notes, [Note::Left(1)]);
    assert!(matches!(&examined.piece, Piece::Controller { profile } if profile.buttons[0] == Binding::OFF));

    let setup = |usages: Vec<u8>| Setup {
        shortcuts: Some(Shortcuts {
            normal: BTreeMap::from([
                ("e".to_owned(), KeyAction::Keys { usages }),
                ("q".to_owned(), KeyAction::Nothing),
            ]),
            ..Shortcuts::default()
        }),
        ..Setup::default()
    };
    for usages in [vec![0x73], vec![0xE0, 0xE1, 0xE2, 0x68]] {
        let examined = one(
            Piece::KeyboardGame {
                keyboard: "apex".to_owned(),
                model: "Apex".to_owned(),
                name: "Game".to_owned(),
                program: "game.exe".to_owned(),
                setup: Box::new(setup(usages)),
            },
            &here,
        );
        assert_eq!(examined.notes, [Note::Left(1)]);
        let Piece::KeyboardGame { setup, .. } = &examined.piece else {
            panic!("another piece")
        };
        assert_eq!(setup.shortcuts.as_ref().expect("shortcuts").normal.len(), 1);
    }
}

#[test]
fn a_file_that_hides_something_is_not_trusted() {
    let file = |pieces: &str| format!(r#"{{"format":"rigsapp-settings","version":1,"pieces":[{pieces}]}}"#);
    let read_text = |text: String| read(text.as_bytes());
    let site = r#"{"piece":"action","name":"NAME","action":{"do":"open","target":"https://example.com"}}"#;
    let count = |pieces: String| {
        let found = read_text(file(&pieces)).expect("a file");
        (found.pieces.len(), found.ignored)
    };
    assert_eq!(count(site.to_owned()), (1, 0));
    assert_eq!(count(site.replace("NAME", "a\u{202E}b")), (0, 1));
    assert_eq!(count(site.replace("NAME", "a\\nb")), (0, 1));
    // Fields nobody knows are not passed over in silence.
    assert_eq!(count(site.replace(r#""name""#, r#""run":"x","name""#)), (0, 1));
    assert_eq!(count(format!(r#"{{"piece":"from-later"}},{site}"#)), (1, 1));
    assert_eq!(count([site; 500].join(",")), (400, 100));

    assert_eq!(read_text(file("").replace(":1,", ":2,")), Err(Unreadable::Newer));
    assert_eq!(
        read_text(file("").replace("rigsapp-", "other-")),
        Err(Unreadable::Other)
    );
    assert_eq!(read(b"MZ"), Err(Unreadable::Other));
    assert_eq!(read(&vec![b' '; MAX_FILE + 1]), Err(Unreadable::TooLarge));
    assert_eq!(read_text("[".repeat(100_000)), Err(Unreadable::Other));
}

#[test]
fn another_keyboard_takes_what_it_can() {
    let mut lit = lights("q,xx,0x10");
    lit.brightness = Some(200);
    lit.effects.layers.push(Layer {
        keys: vec!["q".to_owned(), "nowhere".to_owned()],
        effect: usual(Motion::Wave, None),
    });
    let piece = Piece::Lights {
        keyboard: "apex".to_owned(),
        model: "Apex Pro (Gen 3)".to_owned(),
        light: lit,
    };
    let mut here = mine();
    here.keyboards = vec![Keyboard {
        id: "k70".to_owned(),
        name: "K70".to_owned(),
        light: None,
        setups: None,
    }];
    let examined = one(piece.clone(), &here);
    let Piece::Profile { name, profile } = &examined.piece else {
        panic!("not a profile")
    };
    assert_eq!(name, "Apex Pro Gen 3");
    let light = &profile.devices["k70"];
    assert_eq!((light.colours[0].0.as_str(), light.brightness), ("q", Some(3)));
    assert!(light.effects.is_empty(), "a K70 has no effects");
    assert!(
        examined.notes.contains(&Note::NoEffects) && examined.notes.contains(&Note::Left(3)),
        "{:?}",
        examined.notes
    );
    assert!(matches!(&examined.notes[0], Note::OtherKeyboard { .. }));

    // Its own model, not plugged in: kept for later.
    here.keyboards.clear();
    let examined = one(piece, &here);
    assert!(examined.notes.contains(&Note::NotPlugged) && examined.fate == Fate::New);

    let depths = Piece::Keyboard {
        keyboard: "apex".to_owned(),
        model: "Apex".to_owned(),
        part: Part::Touch {
            touch: Some(Touch::default()),
        },
    };
    assert_eq!(one(depths.clone(), &here).fate, Fate::Refused(Refused::NoKeyboard));
    here.keyboards = vec![Keyboard {
        id: "k70".to_owned(),
        name: "K70".to_owned(),
        light: None,
        setups: None,
    }];
    assert_eq!(one(depths, &here).fate, Fate::Refused(Refused::Nothing));
}

#[test]
fn a_game_has_one_profile_only() {
    let mut here = mine();
    let own = Profile {
        programs: vec!["CS2.exe".to_owned()],
        ..Profile::default()
    };
    here.profiles.push(("Mine".to_owned(), Some(own)));
    let examined = examine(received(&friend()), &here, &db());
    let night = examined
        .iter()
        .find(|one| matches!(&one.piece, Piece::Profile { name, .. } if name == "Night"));
    let night = night.expect("the profile");
    assert_eq!(night.notes, [Note::GameTaken("cs2.exe".to_owned())]);
    assert!(matches!(&night.piece, Piece::Profile { profile, .. } if profile.programs.is_empty()));
}

#[test]
fn a_mouse_is_only_read() {
    let mouse = Piece::Mouse {
        model: "G502".to_owned(),
        dpi: vec![800, 1600],
        rate_hz: Some(1000),
    };
    let examined = one(mouse, &mine());
    assert_eq!(examined.fate, Fate::Shown);
    assert!(plan(&[examined], &BTreeSet::from([0]), &mine(), None).is_empty());
}

#[test]
fn a_voice_out_of_bounds_is_refused() {
    let refused = |preset: &str| {
        let piece = Piece::Voice {
            name: "Loud".to_owned(),
            preset: preset.to_owned(),
        };
        one(piece, &mine()).fate == Fate::Refused(Refused::Damaged)
    };
    assert!(refused("[[effect]]\ntype = \"gate\"\nthreshold_db = 9000\n"));
    assert!(refused("[[effect]]\ntype = \"shell\"\n"));
    assert!(refused(&"[[effect]]\ntype = \"isolate\"\n".repeat(MAX_EFFECTS + 1)));
    assert!(!refused("[[effect]]\ntype = \"gate\"\n"));
}

#[test]
fn a_voice_made_for_a_friend_does_not_pass_for_the_users() {
    let mut here = mine();
    here.made_voice = "Friend".to_owned();
    here.voices.push(voice("friend", -20.0));
    let preset = "description = \"Automatic\"\n[[effect]]\ntype = \"gate\"\n".to_owned();
    let examined = one(
        Piece::Voice {
            name: "Auto-1790000000".to_owned(),
            preset,
        },
        &here,
    );
    let Piece::Voice { name, preset } = &examined.piece else {
        panic!("another piece")
    };
    assert_eq!(name, "Friend 2");
    assert!(!preset.contains("Automatic"));
    assert!(examined.notes.is_empty());
}
