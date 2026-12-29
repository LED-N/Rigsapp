//! Which of the user's macros a keyboard plays by itself once a setup is in its own memory.
//!
//! A key that has the PC do something sends a key no keyboard has, which the service hears
//! ([`rigsapp_core::actions`]): without Rigsapp it does nothing. When that something is a macro
//! and the keyboard has all it takes, the profile written gets the macro itself.

use rigsapp_core::actions::{Action, Library, Trigger};
use rigsapp_core::keyboard_setup::{KeyAction, Layer, Needs, PcKey, Setup};
use rigsapp_core::macros::{Macro, Play, Step};
use rigsapp_hid::steelseries_apex::macros::{DEFAULT_PAUSE, Event, KeyMacro, KeyMacros, LEFT_BUTTON, ROOM, Repeat};

use crate::tuned::KeyTable;

/// The keys of `setup` that have the PC do something, and why Rigsapp is still needed for each,
/// if so; then the macros the keyboard takes.
pub fn of(table: &KeyTable, setup: &Setup, library: &Library) -> (Vec<PcKey>, KeyMacros) {
    let mut keys = Vec::new();
    let mut kept = KeyMacros::new();
    let mut room = ROOM;
    let Some(shortcuts) = &setup.shortcuts else {
        return (keys, kept);
    };
    for layer in [Layer::Normal, Layer::Fn, Layer::Second] {
        for (key, action) in shortcuts.layer(layer) {
            let Some(asked) = trigger(action).and_then(|trigger| library.action_of(trigger)) else {
                continue;
            };
            let numbers = table.numbers(key);
            let taken = kept_macro(&asked.action, layer, library).and_then(|one| {
                let size = one.size() * numbers.len();
                room = room.checked_sub(size).ok_or(Needs::Room)?;
                Ok(one)
            });
            keys.push(PcKey {
                key: key.clone(),
                layer,
                name: asked.name.clone(),
                needs: taken.as_ref().err().copied(),
            });
            if let Ok(one) = taken {
                kept.extend(numbers.into_iter().map(|number| (number, one.clone())));
            }
        }
    }
    (keys, kept)
}

/// The key of `setup` numbered `usage` has the PC do something when pressed.
pub fn asks_the_pc(table: &KeyTable, setup: &Setup, usage: u8) -> bool {
    setup.shortcuts.as_ref().is_some_and(|shortcuts| {
        let mut keys = shortcuts.layer(Layer::Normal).iter();
        keys.any(|(key, action)| trigger(action).is_some() && table.numbers(key).contains(&usage))
    })
}

fn trigger(action: &KeyAction) -> Option<Trigger> {
    match action {
        KeyAction::Keys { usages } => Trigger::of_keys(usages),
        _ => None,
    }
}

fn kept_macro(action: &Action, layer: Layer, library: &Library) -> Result<KeyMacro, Needs> {
    let Action::PlayMacro { name } = action else {
        return Err(Needs::Pc);
    };
    let one = library.macro_named(name).ok_or(Needs::Pc)?;
    if layer != Layer::Normal {
        return Err(Needs::Layer);
    }
    in_the_keyboard(one)
}

fn in_the_keyboard(one: &Macro) -> Result<KeyMacro, Needs> {
    if !one.release.is_empty() {
        return Err(Needs::Release);
    }
    let events = one.steps.iter().map(|step| match *step {
        Step::Key { usage, down } => Ok(Event::Key { usage, down }),
        Step::Button { button, down } if button == LEFT_BUTTON => Ok(Event::Button { button, down }),
        Step::Button { .. } | Step::Wheel { .. } => Err(Needs::Mouse),
        Step::Media { .. } => Err(Needs::Media),
        Step::Wait { ms } => Ok(Event::Wait { ms }),
    });
    Ok(KeyMacro {
        repeat: match one.play {
            Play::Once => Repeat::Once,
            Play::WhileHeld => Repeat::WhileHeld,
            Play::UntilPressedAgain => Repeat::UntilPressedAgain,
        },
        pause: DEFAULT_PAUSE,
        events: events.collect::<Result<_, _>>()?,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_core::keyboard_setup::Shortcuts;

    use super::*;

    const TAP: [Step; 3] = [
        Step::Key {
            usage: 0x04,
            down: true,
        },
        Step::Wait { ms: 30 },
        Step::Key {
            usage: 0x04,
            down: false,
        },
    ];

    /// Each of `steps` as a macro on one of the first letters.
    pub(crate) fn setup_with(made: &[(&str, Macro)]) -> (Setup, Library) {
        let (mut library, mut shortcuts) = (Library::default(), Shortcuts::default());
        for (key, one) in made {
            library.set_macro(one.clone()).unwrap();
            let action = Action::PlayMacro { name: one.name.clone() };
            let usages = library.set_action(&one.name, action).unwrap().keys();
            shortcuts.normal.insert((*key).to_owned(), KeyAction::Keys { usages });
        }
        let setup = Setup {
            shortcuts: Some(shortcuts),
            ..Setup::default()
        };
        (setup, library)
    }

    pub(crate) fn typing(name: &str) -> Macro {
        Macro {
            name: name.to_owned(),
            steps: TAP.to_vec(),
            ..Macro::default()
        }
    }

    #[test]
    fn says_which_keys_still_need_rigsapp() {
        let table = KeyTable::of(DeviceDb::builtin().unwrap().find_id("apex").unwrap()).unwrap();
        let with = |name: &str, step: Step| Macro {
            steps: TAP.into_iter().chain([step]).collect(),
            ..typing(name)
        };
        let released = Macro {
            release: TAP.to_vec(),
            ..typing("Released")
        };
        let held = Macro {
            play: Play::WhileHeld,
            ..typing("Held")
        };
        let (mut setup, mut library) = setup_with(&[
            ("a", typing("Typed")),
            ("b", released),
            ("c", with("Wheel", Step::Wheel { by: 1 })),
            (
                "d",
                with(
                    "Louder",
                    Step::Media {
                        usage: 0xE9,
                        down: false,
                    },
                ),
            ),
            ("e", held),
        ]);
        let shortcuts = setup.shortcuts.as_mut().unwrap();
        shortcuts.function.insert("a".to_owned(), shortcuts.normal["a"].clone());
        let text = Action::Text { text: "gg".to_owned() };
        let usages = library.set_action("GG", text).unwrap().keys();
        shortcuts.normal.insert("f".to_owned(), KeyAction::Keys { usages });
        // Not the PC's: the keyboard sends it by itself.
        shortcuts
            .normal
            .insert("g".to_owned(), KeyAction::Keys { usages: vec![0x05] });

        let (keys, kept) = of(&table, &setup, &library);
        let needs = |key: &str, layer| {
            let found = keys.iter().find(|one| one.key == key && one.layer == layer);
            found.map(|one| one.needs)
        };
        assert_eq!(needs("a", Layer::Normal), Some(None));
        assert_eq!(needs("a", Layer::Fn), Some(Some(Needs::Layer)));
        assert_eq!(needs("b", Layer::Normal), Some(Some(Needs::Release)));
        assert_eq!(needs("c", Layer::Normal), Some(Some(Needs::Mouse)));
        assert_eq!(needs("d", Layer::Normal), Some(Some(Needs::Media)));
        assert_eq!(needs("e", Layer::Normal), Some(None));
        assert_eq!(needs("f", Layer::Normal), Some(Some(Needs::Pc)));
        assert_eq!(needs("g", Layer::Normal), None);
        assert_eq!(kept.len(), 2);
        assert!(kept.values().any(|one| one.repeat == Repeat::WhileHeld));
        assert!(asks_the_pc(&table, &setup, table.numbers("a")[0]));
        assert!(!asks_the_pc(&table, &setup, table.numbers("g")[0]));
    }

    #[test]
    fn what_does_not_fit_is_said() {
        let table = KeyTable::of(DeviceDb::builtin().unwrap().find_id("apex").unwrap()).unwrap();
        let long = |name: String| Macro {
            steps: vec![Step::Wait { ms: 1 }; 200],
            ..typing(&name)
        };
        let ids: Vec<String> = ('a'..='n').map(String::from).collect();
        let made: Vec<_> = ids.iter().map(|id| (id.as_str(), long(format!("Long {id}")))).collect();
        let (setup, library) = setup_with(&made);
        let (keys, kept) = of(&table, &setup, &library);
        assert_eq!((keys.len(), kept.len()), (14, 11));
        assert_eq!(keys.last().unwrap().needs, Some(Needs::Room));
    }
}
