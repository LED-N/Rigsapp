//! What the user sets on a keyboard with magnetic switches and a small screen, besides its
//! colours: how deep each key acts, what each key does, and what the screen shows. One setup
//! for every day, and one per game, used while that game is in front.
//!
//! Each part is set or not: a game that says nothing of the screen keeps the everyday one, and
//! what the everyday setup leaves out stays as the keyboard's own profile has it. Rigsapp sends
//! nothing for a part nobody set.
//!
//! Keys are named by their id in the device base ("z", "space"). The same types go in the
//! user's file and through the local channel. No input or output here.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::light_show::Light;
use crate::screen::Screen;

/// Depths are in tenths of a millimetre, from 1 to this.
pub const MAX_DEPTH: u8 = 40;
pub const DEFAULT_DEPTH: u8 = 18;
/// How far a key moves back to be released with Rapid Trigger, when it is switched on.
pub const DEFAULT_RAPID: u8 = 2;
/// The most pairs of Rapid Tap.
pub const MAX_PAIRS: usize = 10;
/// The ways Rapid Tap settles two keys held together: the last one pressed counts (0), always
/// the first of the pair (1), always the second (2), neither (3).
pub const MAX_TAP_MODE: u8 = 3;
/// The most keys one key sends together.
pub const MAX_TOGETHER: usize = 4;
/// The most games with a setup of their own.
pub const MAX_GAMES: usize = 64;

/// How deep one key acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Depth {
    pub press: u8,
    /// Rapid Trigger: the key is released once it moves back this much, and acts again once it
    /// goes down as much. Absent: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rapid: Option<u8>,
    /// Protection: a key pressed next to this one makes it harder to press for a moment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shield: bool,
    /// Where its second action happens, deeper than `press`. Absent: it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<u8>,
}

impl Default for Depth {
    fn default() -> Self {
        Self {
            press: DEFAULT_DEPTH,
            rapid: None,
            shield: false,
            second: None,
        }
    }
}

impl Depth {
    /// The nearest depths the keyboard can do: the second action stays under the first.
    fn settled(self) -> Self {
        let press = self.press.clamp(1, MAX_DEPTH - 1);
        Self {
            press,
            rapid: self.rapid.map(|rapid| rapid.clamp(1, MAX_DEPTH)),
            shield: self.shield,
            second: self.second.map(|second| second.clamp(press + 1, MAX_DEPTH)),
        }
    }
}

/// Rapid Tap: two opposed keys, of which only one acts when both are held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub first: String,
    pub second: String,
    /// 0 to [`MAX_TAP_MODE`].
    #[serde(default)]
    pub mode: u8,
    /// Both act when both are pressed to the bottom.
    #[serde(default)]
    pub both: bool,
}

/// How deep the keys act, and Rapid Tap.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Touch {
    /// Rapid Tap is on.
    #[serde(default)]
    pub tap: bool,
    /// Every key that `keys` does not name.
    #[serde(default)]
    pub every: Depth,
    #[serde(default)]
    pub keys: BTreeMap<String, Depth>,
    #[serde(default)]
    pub pairs: Vec<Pair>,
}

impl Touch {
    pub fn depth(&self, key: &str) -> Depth {
        self.keys.get(key).copied().unwrap_or(self.every)
    }

    /// Changes `keys`, among `all` the keys that have a depth. The most common depth becomes
    /// the one of every key: a file that sets them all stays short.
    pub fn change<S: AsRef<str>>(&mut self, all: &[S], keys: &[S], change: impl Fn(&mut Depth)) {
        let mut depths: Vec<(&str, Depth)> = all.iter().map(|key| (key.as_ref(), self.depth(key.as_ref()))).collect();
        for (key, depth) in &mut depths {
            if keys.iter().any(|changed| changed.as_ref() == *key) {
                change(depth);
                *depth = depth.settled();
            }
        }
        let count = |of: Depth| depths.iter().filter(|(_, depth)| *depth == of).count();
        if let Some(common) = depths.iter().map(|&(_, depth)| depth).max_by_key(|&depth| count(depth)) {
            self.every = common;
        }
        self.keys = depths
            .into_iter()
            .filter(|(_, depth)| *depth != self.every)
            .map(|(key, depth)| (key.to_owned(), depth))
            .collect();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wheel {
    Up,
    Down,
    Left,
    Right,
}

/// What a key does instead of its own. Usages are HID ones: a position on a US keyboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "does", rename_all = "kebab-case", deny_unknown_fields)]
pub enum KeyAction {
    Nothing,
    /// These keys together, modifiers (0xE0 to 0xE7) included.
    Keys {
        usages: Vec<u8>,
    },
    /// A media key (HID consumer usage).
    Media {
        usage: u16,
    },
    /// A mouse button: 1 left, 2 right, 3 wheel, 4 back, 5 forward.
    Click {
        button: u8,
    },
    Scroll {
        to: Wheel,
    },
}

/// The three things a key can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Layer {
    /// Pressed.
    Normal,
    /// Pressed with the Fn key.
    Fn,
    /// Pressed further, to its second depth.
    Second,
}

/// A key that has the PC do something ([`crate::actions`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcKey {
    pub key: String,
    pub layer: Layer,
    /// The action's name in the user's library.
    pub name: String,
    /// Why Rigsapp must run for it, even once the setup is in the keyboard's own memory; `None`:
    /// a macro the keyboard then plays by itself.
    #[serde(default)]
    pub needs: Option<Needs>,
}

/// What keeps a keyboard from doing by itself what a key asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Needs {
    /// Only a PC does it: a program, a text, the microphone…
    Pc,
    /// A macro, but with Fn or on a deeper press.
    Layer,
    /// It plays something else when the key is released.
    Release,
    /// It turns the wheel, or presses another mouse button than the left one.
    Mouse,
    /// It presses media keys.
    Media,
    /// The keyboard has no room left for it.
    Room,
    /// A reason this version does not know.
    #[serde(other)]
    Unknown,
}

/// What the keys do that is not their own; the others are left as the keyboard has them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Shortcuts {
    /// The key that opens the Fn layer. Absent: the keyboard's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fn_key: Option<String>,
    #[serde(default)]
    pub normal: BTreeMap<String, KeyAction>,
    #[serde(default, rename = "fn")]
    pub function: BTreeMap<String, KeyAction>,
    #[serde(default)]
    pub second: BTreeMap<String, KeyAction>,
}

impl Shortcuts {
    pub fn layer(&self, layer: Layer) -> &BTreeMap<String, KeyAction> {
        match layer {
            Layer::Normal => &self.normal,
            Layer::Fn => &self.function,
            Layer::Second => &self.second,
        }
    }

    pub fn layer_mut(&mut self, layer: Layer) -> &mut BTreeMap<String, KeyAction> {
        match layer {
            Layer::Normal => &mut self.normal,
            Layer::Fn => &mut self.function,
            Layer::Second => &mut self.second,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// What a keyboard does, part by part; `None`: not set here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch: Option<Touch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcuts: Option<Shortcuts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<Screen>,
    /// The colours and effects of a game. Every day's are not here: they are remembered with
    /// the keyboard's colours, or in the active profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<Light>,
}

/// One part of a setup, set or (`None`) left out: what the interface sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "part", rename_all = "kebab-case")]
pub enum Part {
    Touch { touch: Option<Touch> },
    Shortcuts { shortcuts: Option<Shortcuts> },
    Screen { screen: Option<Screen> },
    Light { light: Option<Light> },
}

impl Setup {
    pub fn set(&mut self, part: Part) {
        match part {
            Part::Touch { touch } => self.touch = touch,
            Part::Shortcuts { shortcuts } => self.shortcuts = shortcuts,
            Part::Screen { screen } => self.screen = screen,
            Part::Light { light } => self.light = light,
        }
    }

    /// `keys` says which keys the keyboard has, and which of those have a depth.
    pub fn check(&self, keys: &impl Keys) -> Result<(), String> {
        let known = |key: &str| {
            if keys.exists(key) {
                Ok(())
            } else {
                Err(format!("this keyboard has no key \"{key}\" that can be set"))
            }
        };
        let deep = |key: &str| {
            if keys.has_depth(key) {
                Ok(())
            } else {
                Err(format!("key \"{key}\" has no depth to set"))
            }
        };
        if let Some(light) = &self.light {
            light.check(|key| keys.is_lit(key))?;
        }
        if let Some(touch) = &self.touch {
            for depth in touch.keys.values().chain([&touch.every]) {
                if *depth != depth.settled() {
                    return Err(format!(
                        "depths go from 0.1 to {:.1} mm, the second one deeper than the first",
                        f32::from(MAX_DEPTH) / 10.0
                    ));
                }
            }
            for key in touch.keys.keys() {
                deep(key)?;
            }
            if touch.pairs.len() > MAX_PAIRS {
                return Err(format!("Rapid Tap has {MAX_PAIRS} pairs at most"));
            }
            for pair in &touch.pairs {
                deep(&pair.first)?;
                deep(&pair.second)?;
                if pair.first == pair.second || pair.mode > MAX_TAP_MODE {
                    return Err("a pair of Rapid Tap is two different keys, in mode 0 to 3".to_owned());
                }
            }
        }
        if let Some(shortcuts) = &self.shortcuts {
            if let Some(key) = &shortcuts.fn_key {
                known(key)?;
            }
            for layer in [Layer::Normal, Layer::Fn, Layer::Second] {
                for (key, action) in shortcuts.layer(layer) {
                    known(key)?;
                    if layer == Layer::Second {
                        deep(key)?;
                    }
                    action.check()?;
                }
            }
        }
        self.screen.as_ref().map_or(Ok(()), Screen::check)
    }
}

impl KeyAction {
    fn check(&self) -> Result<(), String> {
        match self {
            Self::Keys { usages } if usages.is_empty() || usages.len() > MAX_TOGETHER || usages.contains(&0) => {
                Err(format!("a key sends 1 to {MAX_TOGETHER} keys together"))
            }
            Self::Click { button } if !(1..=8).contains(button) => Err("a mouse has buttons 1 to 8".to_owned()),
            _ => Ok(()),
        }
    }
}

/// The keys of a keyboard, as far as a setup is concerned.
pub trait Keys {
    /// It exists, and can do something else than its own.
    fn exists(&self, key: &str) -> bool;
    fn has_depth(&self, key: &str) -> bool;
    /// It has a light.
    fn is_lit(&self, key: &str) -> bool;
}

/// A game (or any program), and what the keyboard does while it is in front.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Game {
    /// What the user calls it.
    pub name: String,
    /// The name of its program: "cs2.exe".
    pub program: String,
    #[serde(default)]
    pub setup: Setup,
}

/// Every setup of one keyboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setups {
    /// Every day, and under what a game does not set.
    #[serde(default)]
    pub everyday: Setup,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<Game>,
}

impl Setups {
    pub fn game(&self, program: &str) -> Option<&Game> {
        self.games
            .iter()
            .find(|game| game.program.eq_ignore_ascii_case(program))
    }

    /// The setup of `program`, or (`None`) the everyday one.
    pub fn setup_mut(&mut self, program: Option<&str>) -> Option<&mut Setup> {
        match program {
            None => Some(&mut self.everyday),
            Some(program) => self
                .games
                .iter_mut()
                .find(|game| game.program.eq_ignore_ascii_case(program))
                .map(|game| &mut game.setup),
        }
    }

    /// What the keyboard should do while `front` is the program in front.
    pub fn in_front(&self, front: Option<&str>) -> Setup {
        let everyday = self.everyday.clone();
        match front.and_then(|program| self.game(program)) {
            Some(Game { setup, .. }) => Setup {
                touch: setup.touch.clone().or(everyday.touch),
                shortcuts: setup.shortcuts.clone().or(everyday.shortcuts),
                screen: setup.screen.clone().or(everyday.screen),
                light: setup.light.clone(),
            },
            None => everyday,
        }
    }

    /// Adds a game with nothing set yet; one already there is only renamed.
    pub fn add_game(&mut self, name: &str, program: &str) -> Result<(), String> {
        let (name, program) = (name.trim(), program.trim());
        if program.is_empty() || program.len() > 128 || program.contains(['\\', '/', ':', '"']) {
            return Err(format!("\"{program}\" is not the name of a program"));
        }
        let name = if name.is_empty() { program } else { name };
        if name.chars().count() > 60 {
            return Err("the name of a game has 60 characters at most".to_owned());
        }
        if let Some(game) = self
            .games
            .iter_mut()
            .find(|game| game.program.eq_ignore_ascii_case(program))
        {
            game.name = name.to_owned();
            return Ok(());
        }
        if self.games.len() == MAX_GAMES {
            return Err(format!("{MAX_GAMES} games at most have a setup of their own"));
        }
        self.games.push(Game {
            name: name.to_owned(),
            program: program.to_owned(),
            setup: Setup::default(),
        });
        self.games.sort_by_key(|game| game.name.to_lowercase());
        Ok(())
    }

    pub fn remove_game(&mut self, program: &str) {
        self.games.retain(|game| !game.program.eq_ignore_ascii_case(program));
    }

    pub fn check(&self, keys: &impl Keys) -> Result<(), String> {
        self.everyday.check(keys)?;
        if self.everyday.light.is_some() {
            return Err("the everyday colours are not part of the everyday setup".to_owned());
        }
        for (index, game) in self.games.iter().enumerate() {
            game.setup
                .check(keys)
                .map_err(|error| format!("{}: {error}", game.name))?;
            if self.games[..index]
                .iter()
                .any(|other| other.program.eq_ignore_ascii_case(&game.program))
            {
                return Err(format!("{} has two setups", game.program));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::Page;

    struct Few;
    impl Keys for Few {
        fn exists(&self, key: &str) -> bool {
            self.has_depth(key) || key == "f1"
        }
        fn has_depth(&self, key: &str) -> bool {
            matches!(key, "a" | "z" | "e" | "q")
        }
        fn is_lit(&self, key: &str) -> bool {
            self.exists(key) || key == "logo"
        }
    }

    fn deeper(press: u8) -> impl Fn(&mut Depth) {
        move |depth| depth.press = press
    }

    #[test]
    fn the_most_common_depth_is_every_key_s() {
        let all = ["a", "z", "e", "q"];
        let mut touch = Touch::default();
        touch.change(&all, &["a"], deeper(8));
        assert_eq!(touch.depth("a").press, 8);
        assert_eq!(touch.depth("z").press, DEFAULT_DEPTH);
        assert_eq!(touch.keys.len(), 1);
        touch.change(&all, &all, deeper(12));
        assert!(touch.keys.is_empty());
        assert_eq!(touch.every.press, 12);
        // The second action stays deeper than the first.
        touch.change(&all, &["a"], |depth| {
            depth.second = Some(5);
        });
        assert_eq!(touch.depth("a").second, Some(13));
        touch.change(&all, &["a"], deeper(40));
        assert_eq!((touch.depth("a").press, touch.depth("a").second), (39, Some(40)));
    }

    #[test]
    fn a_game_covers_only_what_it_sets() {
        let mut setups = Setups::default();
        let everyday = Screen {
            pages: vec![Page::System],
            ..Screen::default()
        };
        setups.everyday.screen = Some(everyday.clone());
        setups.add_game("Counter-Strike 2", "cs2.exe").unwrap();
        setups.add_game("Apex", "r5apex.exe").unwrap();
        assert_eq!(setups.games[0].name, "Apex");
        setups.setup_mut(Some("CS2.exe")).unwrap().set(Part::Touch {
            touch: Some(Touch::default()),
        });
        let front = setups.in_front(Some("cs2.exe"));
        assert_eq!((front.touch.is_some(), front.screen), (true, Some(everyday)));
        assert_eq!(setups.in_front(Some("explorer.exe")).touch, None);
        // Colours are only a game's here.
        let mut light = Light::default();
        light.set_colour(&["logo".to_owned()], crate::light_show::Colour([0xFF, 0, 0]));
        let part = Part::Light { light: Some(light) };
        setups.setup_mut(Some("cs2.exe")).unwrap().set(part.clone());
        assert!(setups.in_front(Some("cs2.exe")).light.is_some());
        assert!(setups.in_front(None).light.is_none());
        setups.check(&Few).unwrap();
        let mut wrong = setups.clone();
        wrong.everyday.set(part);
        assert!(wrong.check(&Few).is_err());
        setups.add_game("CS", "CS2.EXE").unwrap();
        assert_eq!(setups.games.len(), 2);
        setups.remove_game("cs2.exe");
        assert_eq!(setups.games.len(), 1);
        assert!(setups.add_game("x", r"C:\x.exe").is_err());
    }

    #[test]
    fn a_setup_is_checked_and_keeps_through_toml() {
        let mut touch = Touch {
            tap: true,
            pairs: vec![Pair {
                first: "q".to_owned(),
                second: "e".to_owned(),
                mode: 1,
                both: false,
            }],
            ..Touch::default()
        };
        touch.change(&["a", "z"], &["z"], |depth| {
            *depth = Depth {
                press: 5,
                rapid: Some(1),
                shield: true,
                second: Some(30),
            }
        });
        let mut shortcuts = Shortcuts {
            fn_key: Some("f1".to_owned()),
            ..Shortcuts::default()
        };
        shortcuts.layer_mut(Layer::Second).insert(
            "z".to_owned(),
            KeyAction::Keys {
                usages: vec![0xE1, 0x1A],
            },
        );
        shortcuts
            .layer_mut(Layer::Fn)
            .insert("a".to_owned(), KeyAction::Scroll { to: Wheel::Down });
        let mut setups = Setups {
            everyday: Setup {
                touch: Some(touch),
                shortcuts: Some(shortcuts),
                screen: Some(Screen::default()),
                light: None,
            },
            games: Vec::new(),
        };
        setups.add_game("CS", "cs2.exe").unwrap();
        setups.check(&Few).unwrap();
        let text = toml::to_string(&setups).unwrap();
        assert_eq!(toml::from_str::<Setups>(&text).unwrap(), setups, "{text}");
        let json = serde_json::to_string(&setups).unwrap();
        assert_eq!(serde_json::from_str::<Setups>(&json).unwrap(), setups);

        let refused = |change: &dyn Fn(&mut Setup)| {
            let mut wrong = setups.everyday.clone();
            change(&mut wrong);
            wrong.check(&Few).unwrap_err()
        };
        refused(&|setup| setup.touch.as_mut().unwrap().every.press = 0);
        refused(&|setup| setup.touch.as_mut().unwrap().pairs[0].second = "q".to_owned());
        refused(&|setup| {
            setup
                .shortcuts
                .as_mut()
                .unwrap()
                .second
                .insert("f1".to_owned(), KeyAction::Nothing);
        });
        refused(&|setup| {
            let nothing = KeyAction::Keys { usages: Vec::new() };
            setup.shortcuts.as_mut().unwrap().normal.insert("a".to_owned(), nothing);
        });
    }
}
