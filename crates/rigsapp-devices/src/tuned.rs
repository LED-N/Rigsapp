//! A keyboard with magnetic switches and a small screen (the Apex Pro): its setups
//! ([`Setups`]: everyday and per game) in the user's file, and what they are sent as.
//!
//! The keyboard keeps nothing of it: everything goes to its RAM, and the service sends it again
//! after a replug. Its own memory is never written here (`stored.rs` does, when asked).
//!
//! What the keys do now cannot all be read back. What a setup leaves out therefore goes back
//! to the keyboard's first profile ([`Own`]), and only once Rigsapp has changed it: a part that
//! nobody set is never sent.
//!
//! The file, `%APPDATA%\Rigsapp\keyboards\<id>.toml`, is what `toml` makes of the types of
//! `rigsapp_core::keyboard_setup`, which document it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::keyboard_setup::{
    self as setup, Depth, KeyAction, Keys, Pair, Part, Setup, Setups, Shortcuts, Touch, Wheel,
};
use rigsapp_core::screen::{Canvas, Page, Picture, Screen};
use rigsapp_core::storage;
use rigsapp_hid::Transport;
use rigsapp_hid::steelseries_apex::tuning::{KeyDepth, TapPair, Tuning};
use rigsapp_hid::steelseries_apex::{Action, Actions, ApexDevice, Board, Layer, ProfileImage};

use crate::open::Family;
use crate::{Error, profiles};

const HEADER: &str = "\
# Rigsapp: how deep the keys of this keyboard act, what they do, and what its screen shows.
# Written by Rigsapp's window; a mistake is reported when it is read.
# Depths are in tenths of a millimetre, usages are HID ones (0xE0 = 224: left Ctrl).

";

/// The other `#` of a keyboard: depending on the country, the key left of Enter is one or the
/// other for the keyboard. A setting for one goes to both.
const TWINS: (u8, u8) = (0x31, 0x32);

/// A keyboard's keys, by their id in the device base and as it numbers them.
#[derive(Debug, Clone)]
pub struct KeyTable {
    board: &'static Board,
    usages: BTreeMap<String, u8>,
    /// Every key with a light, those that keep their action included.
    lit: BTreeSet<String>,
}

impl KeyTable {
    /// `None`: this device has no depths nor screen that Rigsapp sets.
    pub fn of(spec: &DeviceSpec) -> Option<Self> {
        if Family::of(spec.protocol) != Family::Apex {
            return None;
        }
        let board = Board::of(spec.product_id)?;
        let rebindable = board.rebindable();
        let usages = spec
            .keys
            .iter()
            .filter_map(|key| Some((key.id.clone(), board.usage_of(key.led)?)))
            .filter(|&(_, usage)| rebindable.contains(&usage) || board.is_adjustable(usage))
            .collect();
        let lit = spec.keys.iter().map(|key| key.id.clone()).collect();
        Some(Self { board, usages, lit })
    }

    /// Which keyboard it is: what it can be set to.
    pub fn board(&self) -> &'static Board {
        self.board
    }

    /// Why this keyboard cannot take `part`, if so.
    pub fn refuses(&self, part: &Part) -> Option<&'static str> {
        match part {
            Part::Touch { touch: Some(touch) } => {
                let deeper = std::iter::once(&touch.every)
                    .chain(touch.keys.values())
                    .any(|depth| depth.second.is_some());
                if !self.board.has_depths() {
                    Some("the depth of this keyboard's keys is not something Rigsapp can set")
                } else if (touch.tap || !touch.pairs.is_empty()) && !self.board.has_tap() {
                    Some("Rigsapp cannot set Rapid Tap on this keyboard, or not by this cable")
                } else if deeper && !self.board.has_second() {
                    Some("Rigsapp cannot set a second action on this keyboard")
                } else {
                    None
                }
            }
            Part::Shortcuts { shortcuts: Some(set) } if !set.is_empty() => {
                if self.all().is_empty() {
                    Some("what this keyboard's keys do is not something Rigsapp can set")
                } else if !set.second.is_empty() && !self.board.has_second() {
                    Some("Rigsapp cannot set a second action on this keyboard")
                } else {
                    None
                }
            }
            Part::Screen { screen: Some(_) } if !self.board.has_screen() => Some("this keyboard has no screen"),
            _ => None,
        }
    }

    /// The keys whose depth is set, in the order of the device base.
    pub fn with_depth(&self) -> Vec<String> {
        self.usages
            .iter()
            .filter(|&(_, &usage)| self.board.is_adjustable(usage))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Every key that can do something else than its own.
    pub fn all(&self) -> Vec<String> {
        let rebindable = self.board.rebindable();
        self.usages
            .iter()
            .filter(|&(_, usage)| rebindable.contains(usage))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn usage(&self, key: &str) -> Option<u8> {
        self.usages.get(key).copied()
    }

    fn id(&self, usage: u8) -> Option<&str> {
        self.usages
            .iter()
            .find(|&(_, &of)| of == usage)
            .map(|(id, _)| id.as_str())
    }

    /// The numbers of a key: one, or two for the twin.
    pub(crate) fn numbers(&self, key: &str) -> Vec<u8> {
        match self.usage(key) {
            Some(usage) if usage == TWINS.0 || usage == TWINS.1 => vec![TWINS.0, TWINS.1],
            other => other.into_iter().collect(),
        }
    }

    fn tuning(&self, touch: &Touch) -> Tuning {
        let depth = |depth: Depth| KeyDepth {
            press: depth.press,
            rapid: depth.rapid,
            shield: depth.shield,
            second: depth.second,
        };
        let mut keys: BTreeMap<u8, KeyDepth> = adjustable(self.board)
            .map(|usage| (usage, depth(touch.every)))
            .collect();
        for (key, of) in &touch.keys {
            for usage in self.numbers(key) {
                keys.insert(usage, depth(*of));
            }
        }
        let pairs = touch.pairs.iter().filter_map(|pair| {
            Some(TapPair {
                first: self.usage(&pair.first)?,
                second: self.usage(&pair.second)?,
                mode: pair.mode,
                both: pair.both,
            })
        });
        Tuning {
            keys,
            tap: touch.tap,
            pairs: pairs.collect(),
        }
    }

    /// What the keyboard says, in the user's terms.
    fn touch(&self, tuning: &Tuning) -> Touch {
        let mut touch = Touch {
            tap: tuning.tap,
            ..Touch::default()
        };
        let all = self.with_depth();
        for key in &all {
            let Some(usage) = self.usage(key) else { continue };
            let read = tuning.key(usage);
            touch.keys.insert(
                key.clone(),
                Depth {
                    press: read.press,
                    rapid: read.rapid,
                    shield: read.shield,
                    second: read.second,
                },
            );
        }
        // Finds the most common depth, and settles what another program left out of order.
        touch.change(&all, &all, |_| {});
        touch.pairs = tuning
            .pairs
            .iter()
            .filter_map(|pair| {
                Some(Pair {
                    first: self.id(pair.first)?.to_owned(),
                    second: self.id(pair.second)?.to_owned(),
                    mode: pair.mode,
                    both: pair.both,
                })
            })
            .collect();
        touch
    }

    /// `own` changed by what the user set on `layer`.
    fn actions(&self, own: &Actions, shortcuts: &Shortcuts, layer: Layer) -> Actions {
        let mut actions = own.clone();
        for (key, action) in shortcuts.layer(layer_of(layer)) {
            for usage in self.numbers(key) {
                actions.insert(usage, to_action(action));
            }
        }
        actions
    }

    /// Writes in `image` what the keys do under `setup`, `own` for what it leaves out. A macro
    /// of another profile would not run in this one: that key stays as `image` has it.
    pub(crate) fn fill(&self, image: &mut ProfileImage, own: &Own, setup: &Setup) {
        let tuning = setup.touch.as_ref().map(|touch| self.tuning(touch));
        image.set_tuning(self.board, tuning.as_ref().unwrap_or(&own.tuning));
        let shortcuts = setup.shortcuts.clone().unwrap_or_default();
        for (own, layer) in own.actions.iter().zip(Layer::ALL) {
            // A second action goes with its depth, which stays as it is on such a keyboard.
            if layer == Layer::Second && !self.board.has_second() {
                continue;
            }
            let mut actions = self.actions(own, &shortcuts, layer);
            actions.retain(|_, action| !matches!(action, Action::Other(..)));
            image.set_actions(layer, &actions);
        }
        let fn_key = shortcuts.fn_key.as_deref().and_then(|key| self.usage(key));
        image.set_fn_key(fn_key.unwrap_or(own.fn_key));
    }
}

impl KeyTable {
    /// What a profile of the keyboard's memory says, as a setup. The keyboard's own functions
    /// and its macros have no name here: those keys are left out, and stay as `own` has them.
    pub fn setup_of(&self, image: &ProfileImage, own: &Own) -> Setup {
        let read = Own::of(self.board, image);
        let mut shortcuts = Shortcuts {
            fn_key: read
                .fn_key(self)
                .filter(|_| read.fn_key != own.fn_key)
                .map(str::to_owned),
            ..Shortcuts::default()
        };
        for (actions, layer) in read.actions.iter().zip(Layer::ALL) {
            if layer == Layer::Second && !self.board.has_second() {
                continue;
            }
            let changed = actions
                .iter()
                .filter_map(|(&usage, action)| Some((self.id(usage)?.to_owned(), from_action(action)?)));
            shortcuts.layer_mut(layer_of(layer)).extend(changed);
        }
        let picture = Canvas::from_bytes(image.screen(self.board));
        let screen = (picture != Canvas::default()).then(|| Screen {
            pages: vec![Page::Picture {
                picture: Picture(Box::new(picture)),
            }],
            ..Screen::default()
        });
        Setup {
            touch: self.board.has_depths().then(|| read.touch(self)),
            shortcuts: Some(shortcuts).filter(|shortcuts| !shortcuts.is_empty()),
            screen,
            light: None,
        }
    }
}

impl Keys for KeyTable {
    fn exists(&self, key: &str) -> bool {
        self.usages.contains_key(key)
    }

    fn has_depth(&self, key: &str) -> bool {
        self.usage(key).is_some_and(|usage| self.board.is_adjustable(usage))
    }

    fn is_lit(&self, key: &str) -> bool {
        self.lit.contains(key)
    }
}

/// Every key of `board` with a depth, whether the device base names it or not.
fn adjustable(board: &Board) -> impl Iterator<Item = u8> {
    (0..=u8::MAX).filter(|&usage| board.is_adjustable(usage))
}

fn layer_of(layer: Layer) -> setup::Layer {
    match layer {
        Layer::Normal => setup::Layer::Normal,
        Layer::Fn => setup::Layer::Fn,
        Layer::Second => setup::Layer::Second,
    }
}

fn to_action(action: &KeyAction) -> Action {
    match action {
        KeyAction::Nothing => Action::Nothing,
        KeyAction::Keys { usages } => {
            let mut together = [0; 4];
            for (to, usage) in together.iter_mut().zip(usages) {
                *to = *usage;
            }
            Action::Keys(together)
        }
        KeyAction::Media { usage } => Action::Media(*usage),
        KeyAction::Click { button } => Action::MouseButton(*button),
        KeyAction::Scroll { to } => match to {
            Wheel::Up => Action::WheelUp,
            Wheel::Down => Action::WheelDown,
            Wheel::Left => Action::WheelLeft,
            Wheel::Right => Action::WheelRight,
        },
    }
}

/// `None`: the key's own, or something only the keyboard knows.
fn from_action(action: &Action) -> Option<KeyAction> {
    let scroll = |to| Some(KeyAction::Scroll { to });
    match *action {
        Action::Nothing => Some(KeyAction::Nothing),
        Action::Keys(together) => {
            let usages: Vec<u8> = together.into_iter().filter(|&usage| usage != 0).collect();
            Some(KeyAction::Keys { usages })
        }
        Action::Media(usage) => Some(KeyAction::Media { usage }),
        Action::MouseButton(button) => Some(KeyAction::Click { button }),
        Action::WheelUp => scroll(Wheel::Up),
        Action::WheelDown => scroll(Wheel::Down),
        Action::WheelLeft => scroll(Wheel::Left),
        Action::WheelRight => scroll(Wheel::Right),
        Action::Own | Action::Keyboard(_) | Action::Other(..) => None,
    }
}

/// The usage these keyboards give their Fn key.
const FN: u8 = 0xF0;

/// What the keyboard does by itself: its first profile.
#[derive(Debug, Clone)]
pub struct Own {
    tuning: Tuning,
    actions: [Actions; 3],
    fn_key: u8,
}

impl Own {
    /// Only reads. A keyboard whose profiles Rigsapp cannot read says what it can: its depths
    /// (a wireless one), or what its keys do now. What Rigsapp gave the keys of the Fn layer
    /// before it last stopped is then taken for its own, until a replug.
    pub fn read<T: Transport>(apex: &mut ApexDevice<T>) -> Result<Self, Error> {
        let board = apex.board();
        if board.has_images() {
            let mut own = Self::of(board, &apex.read_profile(0)?);
            if board.has_depths() {
                own.tuning = apex.own_tuning()?.unwrap_or(own.tuning);
            }
            return Ok(own);
        }
        let mut own = Self {
            tuning: apex.own_tuning()?.unwrap_or_default(),
            actions: Default::default(),
            fn_key: FN,
        };
        if !board.rebindable().is_empty() {
            own.actions[1] = apex.actions(Layer::Fn)?;
        }
        Ok(own)
    }

    /// What a profile of the memory of `board` says.
    pub fn of(board: &Board, profile: &ProfileImage) -> Self {
        Self {
            tuning: profile.tuning(board),
            actions: Layer::ALL.map(|layer| profile.actions(layer)),
            fn_key: profile.fn_key(),
        }
    }

    pub fn touch(&self, table: &KeyTable) -> Touch {
        table.touch(&self.tuning)
    }

    /// The key that opens the Fn layer.
    pub fn fn_key<'a>(&self, table: &'a KeyTable) -> Option<&'a str> {
        table.id(self.fn_key)
    }
}

/// What Rigsapp last sent: only what differs is sent again. `Default`: nothing since the
/// keyboard was plugged in.
#[derive(Debug, Clone, Default)]
pub struct Sent {
    tuning: Option<Tuning>,
    actions: [Option<Actions>; 3],
    fn_key: Option<u8>,
}

/// Makes the keyboard do what `setup` says of its keys (the screen is another matter: it
/// changes all the time). Returns what was sent, in words.
pub fn apply<T: Transport>(
    apex: &mut ApexDevice<T>,
    table: &KeyTable,
    own: &Own,
    setup: &Setup,
    sent: &mut Sent,
) -> Result<Vec<&'static str>, Error> {
    let mut done = Vec::new();
    let board = table.board();
    let tuning = setup
        .touch
        .as_ref()
        .filter(|_| board.has_depths())
        .map(|touch| table.tuning(touch));
    if tuning.is_some() || sent.tuning.is_some() {
        let tuning = tuning.unwrap_or_else(|| own.tuning.clone());
        if sent.tuning.as_ref() != Some(&tuning) {
            // Before sending: half sent is not what was sent before either.
            sent.tuning = None;
            let result = apex.tune(&tuning);
            sent.tuning = Some(tuning);
            if let Err(error) = result {
                *sent = Sent::default();
                return Err(error.into());
            }
            done.push("depths");
        }
    }
    let shortcuts = setup.shortcuts.clone().unwrap_or_default();
    for (index, layer) in Layer::ALL.into_iter().enumerate() {
        let changed = !shortcuts.layer(layer_of(layer)).is_empty() && !board.rebindable().is_empty();
        if !changed && sent.actions[index].is_none() {
            continue;
        }
        let actions = table.actions(&own.actions[index], &shortcuts, layer);
        if sent.actions[index].as_ref() != Some(&actions) {
            apex.set_actions(layer, &actions)?;
            sent.actions[index] = Some(actions);
            done.push(match layer {
                Layer::Normal => "actions",
                Layer::Fn => "Fn actions",
                Layer::Second => "second actions",
            });
        }
    }
    let fn_key = shortcuts.fn_key.as_deref().and_then(|key| table.usage(key));
    if fn_key.is_some() || sent.fn_key.is_some() {
        let key = fn_key.unwrap_or(own.fn_key);
        if sent.fn_key != Some(key) {
            apex.set_fn_key(key)?;
            sent.fn_key = Some(key);
            done.push("Fn key");
        }
    }
    Ok(done)
}

/// The user's file for keyboard `id`.
pub fn file(id: &str) -> Result<PathBuf, Error> {
    let folder = profiles::folder()?.with_file_name("keyboards");
    // One keyboard among several of its model has "/" nor ":" in its id either.
    Ok(folder.join(format!("{id}.toml")))
}

/// What the file says; no file: nothing set.
pub fn load(file: &Path, table: &KeyTable) -> Result<Setups, Error> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Setups::default()),
        Err(error) => return Err(error.into()),
    };
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let wrong = |error: String| {
        Error::Message(format!(
            "{} cannot be read ({}): fix the file or delete it",
            file.display(),
            error.trim_end()
        ))
    };
    let setups: Setups = toml::from_str(text).map_err(|error| wrong(error.to_string()))?;
    setups.check(table).map_err(wrong)?;
    Ok(setups)
}

pub fn save(file: &Path, setups: &Setups) -> Result<(), Error> {
    let text = toml::to_string(setups).map_err(|error| Error::Message(error.to_string()))?;
    Ok(storage::atomic(file, format!("{HEADER}{text}").as_bytes())?)
}

#[cfg(test)]
mod tests {
    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_hid::fake::{SimulatedApex, SimulatedApexOther};

    use super::*;

    fn keyboard() -> (ApexDevice<SimulatedApex>, KeyTable) {
        let db = DeviceDb::builtin().unwrap();
        let spec = db.devices().iter().find(|spec| spec.id == "apex").unwrap();
        let k70 = db.devices().iter().find(|spec| spec.id == "k70").unwrap();
        assert!(KeyTable::of(k70).is_none());
        (
            ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses(),
            KeyTable::of(spec).unwrap(),
        )
    }

    #[test]
    fn the_limits_are_the_keyboard_s() {
        use rigsapp_hid::steelseries_apex::tuning;
        assert_eq!(setup::MAX_DEPTH, tuning::MAX_DEPTH);
        assert_eq!(setup::MAX_PAIRS, tuning::MAX_PAIRS);
        assert_eq!(setup::MAX_TAP_MODE, tuning::MAX_TAP_MODE);
        assert_eq!(
            rigsapp_core::screen::LEN,
            rigsapp_hid::steelseries_apex::onboard::SCREEN_LEN
        );
        let (_, table) = keyboard();
        // Of the 68: one key where the table has the two "#", and no Japanese key.
        assert_eq!(table.with_depth().len(), 62);
        assert!(table.exists("f1") && !table.has_depth("f1") && !table.exists("media"));
    }

    #[test]
    fn every_apex_of_the_base_is_known_with_its_keys() {
        let db = DeviceDb::builtin().unwrap();
        let apexes = db
            .devices()
            .iter()
            .filter(|spec| Family::of(spec.protocol) == Family::Apex);
        let mut found = 0;
        for spec in apexes {
            let table = KeyTable::of(spec).unwrap_or_else(|| panic!("{} has no board", spec.name));
            let board = table.board();
            let lights: BTreeSet<u8> = board.leds().collect();
            let keys: BTreeSet<u8> = spec.keys.iter().map(|key| key.led).collect();
            assert!(keys.is_subset(&lights), "{}: {:02X?}", spec.name, &keys - &lights);
            // Lit and not in the base: the second "#" and the American backslash of a French one.
            let missing: Vec<u8> = (&lights - &keys).into_iter().collect();
            assert!(missing.len() <= 1, "{}: {missing:02X?}", spec.name);
            assert_eq!(table.with_depth().is_empty(), !board.has_depths(), "{}", spec.name);
            assert_eq!(spec.untested, spec.id != "apex", "{}", spec.name);
            found += 1;
        }
        assert_eq!(found, rigsapp_hid::steelseries_apex::boards::all().count());
    }

    fn part(depth: impl FnOnce(&mut Touch)) -> Part {
        let mut touch = Touch::default();
        depth(&mut touch);
        Part::Touch { touch: Some(touch) }
    }

    #[test]
    fn each_model_takes_only_what_it_has() {
        let db = DeviceDb::builtin().unwrap();
        let table = |id: &str| KeyTable::of(db.find_id(id).unwrap()).unwrap();
        let screen = Part::Screen {
            screen: Some(Screen::default()),
        };
        let tap = part(|touch| touch.tap = true);
        let second = part(|touch| touch.every.second = Some(30));
        let shortcuts = Part::Shortcuts {
            shortcuts: Some(Shortcuts {
                fn_key: Some("rightwin".to_owned()),
                ..Shortcuts::default()
            }),
        };
        let refused = |id: &str| [&screen, &tap, &second, &shortcuts].map(|part| table(id).refuses(part).is_some());
        assert_eq!(refused("apex"), [false; 4]);
        assert_eq!(refused("apexprotkl"), [false; 4]);
        assert_eq!(refused("apexprotklwlgen3"), [false, false, true, true]);
        assert_eq!(refused("apexprotklwlgen3-cable"), [false, true, true, true]);
        assert_eq!(refused("apexpromini"), [true, true, true, false]);
        assert_eq!(refused("apex3"), [true; 4]);
        assert!(table("apex3").with_depth().is_empty() && table("apex3").all().is_empty());
    }

    #[test]
    fn other_models_are_read_and_set_as_far_as_they_go() {
        let db = DeviceDb::builtin().unwrap();
        let everything = |table: &KeyTable, own: &Own| {
            let mut touch = own.touch(table);
            touch.change(&table.with_depth(), &["z".to_owned()], |depth| depth.press = 10);
            let mut shortcuts = Shortcuts::default();
            shortcuts.normal.insert("capslock".to_owned(), KeyAction::Nothing);
            Setup {
                touch: Some(touch),
                shortcuts: Some(shortcuts),
                ..Setup::default()
            }
        };
        for (id, simulated, sent) in [
            ("apexprotklwlgen3", SimulatedApexOther::wireless(), vec!["depths"]),
            ("apexpromini", SimulatedApexOther::wired(), vec!["actions"]),
            ("apexpro", SimulatedApexOther::wired(), vec![]),
            ("apex3", SimulatedApexOther::wired(), vec![]),
        ] {
            let table = KeyTable::of(db.find_id(id).unwrap()).unwrap();
            let mut apex = ApexDevice::of(table.board(), simulated).without_pauses();
            let own = Own::read(&mut apex).unwrap();
            let setup = everything(&table, &own);
            let done = apply(&mut apex, &table, &own, &setup, &mut Sent::default()).unwrap();
            assert_eq!(done, sent, "{id}");
        }
    }

    #[test]
    fn a_profile_of_its_memory_becomes_a_setup() {
        let (mut apex, table) = keyboard();
        let own = Own::read(&mut apex).unwrap();
        let mut image = apex.read_profile(3).unwrap();
        assert_eq!(
            table.setup_of(&image, &own).shortcuts,
            None,
            "its own functions stay its own"
        );

        let mut touch = own.touch(&table);
        touch.change(&table.with_depth(), &["z".to_owned()], |depth| depth.press = 10);
        touch.tap = true;
        let mut shortcuts = Shortcuts {
            fn_key: Some("rightwin".to_owned()),
            ..Shortcuts::default()
        };
        shortcuts.normal.insert("leftwin".to_owned(), KeyAction::Nothing);
        let copy = KeyAction::Keys {
            usages: vec![0xE0, 0x06],
        };
        shortcuts.function.insert("c".to_owned(), copy);
        shortcuts
            .second
            .insert("z".to_owned(), KeyAction::Scroll { to: Wheel::Up });
        let mut setup = Setup {
            light: None,
            touch: Some(touch),
            shortcuts: Some(shortcuts),
            screen: None,
        };
        table.fill(&mut image, &own, &setup);
        let mut picture = Canvas::default();
        picture.set(3, 4, true);
        image.set_screen(table.board(), picture.bytes());
        setup.screen = Some(Screen {
            pages: vec![Page::Picture {
                picture: Picture(Box::new(picture)),
            }],
            ..Screen::default()
        });
        let read = table.setup_of(&image, &own);
        assert_eq!(read, setup);
        read.check(&table).unwrap();
    }

    #[test]
    fn sends_what_is_set_and_goes_back_to_the_keyboard_s_own() {
        let (mut apex, table) = keyboard();
        let own = Own::read(&mut apex).unwrap();
        let untouched = apex.transport().ram.clone();
        let mut sent = Sent::default();
        let nothing = apply(&mut apex, &table, &own, &Setup::default(), &mut sent).unwrap();
        assert!(nothing.is_empty(), "nobody set anything");

        let mut touch = own.touch(&table);
        let all = table.with_depth();
        touch.change(&all, &["z", "q", "s", "d"].map(str::to_owned), |depth| {
            depth.press = 6;
            depth.rapid = Some(2);
        });
        touch.tap = true;
        touch.pairs.push(Pair {
            first: "q".to_owned(),
            second: "d".to_owned(),
            mode: 0,
            both: false,
        });
        let mut shortcuts = Shortcuts::default();
        shortcuts
            .normal
            .insert("capslock".to_owned(), KeyAction::Keys { usages: vec![0xE0] });
        shortcuts
            .function
            .insert("f1".to_owned(), KeyAction::Media { usage: 0xCD });
        let game = Setup {
            touch: Some(touch),
            shortcuts: Some(shortcuts),
            screen: None,
            light: None,
        };
        let done = apply(&mut apex, &table, &own, &game, &mut sent).unwrap();
        assert_eq!(done, ["depths", "actions", "Fn actions"]);
        // `z` of an AZERTY keyboard is where a US one has `w`.
        let ram = &apex.transport().ram;
        assert_eq!(ram.tuning(table.board()).key(0x1A).press, 6);
        assert_eq!(ram.tuning(table.board()).key(0x1A).rapid, Some(2));
        assert_eq!(
            ram.tuning(table.board()).key(0x2C).press,
            untouched.tuning(table.board()).key(0x2C).press
        );
        assert!(ram.tuning(table.board()).tap);
        assert_eq!(ram.actions(Layer::Normal)[&0x39], Action::Keys([0xE0, 0, 0, 0]));
        assert_eq!(ram.actions(Layer::Fn)[&0x3A], Action::Media(0xCD));
        // The keyboard's own Fn shortcuts stay.
        let kept = |usage: u8| {
            (
                ram.actions(Layer::Fn).get(&usage).copied(),
                untouched.actions(Layer::Fn).get(&usage).copied(),
            )
        };
        for usage in table.board().rebindable().into_iter().filter(|&usage| usage != 0x3A) {
            let (now, before) = kept(usage);
            assert_eq!(now, before, "{usage:02X}");
        }
        assert!(apply(&mut apex, &table, &own, &game, &mut sent).unwrap().is_empty());

        // The game is over.
        apply(&mut apex, &table, &own, &Setup::default(), &mut sent).unwrap();
        let ram = &apex.transport().ram;
        assert_eq!(ram.tuning(table.board()), untouched.tuning(table.board()));
        for layer in Layer::ALL {
            assert_eq!(ram.actions(layer), untouched.actions(layer), "{layer:?}");
        }
        assert!(apex.transport().unknown.is_empty());
        assert_eq!(apex.transport().erased, 0);
    }

    #[test]
    fn the_file_keeps_everything() {
        let (_, table) = keyboard();
        let folder = std::env::temp_dir().join(format!("rigsapp-tuned-{}", std::process::id()));
        let file = folder.join("apex.toml");
        assert_eq!(load(&file, &table).unwrap(), Setups::default());
        let mut setups = Setups::default();
        setups.everyday.screen = Some(Screen {
            pages: vec![
                Page::Clock {
                    seconds: false,
                    date: true,
                },
                Page::Text {
                    text: "Été \"26\"".to_owned(),
                },
            ],
            stay: 5,
        });
        setups.add_game("CS2", "cs2.exe").unwrap();
        setups.games[0].setup.touch = Some(Touch::default());
        save(&file, &setups).unwrap();
        assert_eq!(load(&file, &table).unwrap(), setups);
        fs::write(&file, "[everyday.touch.keys.nope]\npress = 3\n").unwrap();
        assert!(load(&file, &table).unwrap_err().to_string().contains("nope"));
        fs::remove_dir_all(&folder).unwrap();
    }
}
