//! What a friend's settings become here: each piece fitted to this PC, before anything changes.

use std::collections::BTreeMap;

use rigsapp_audio::calibration;
use rigsapp_audio::preset::{self, Preset};
use rigsapp_core::actions::{Action, Library, MAX_ACTIONS, MAX_MACROS, Trigger};
use rigsapp_core::device_db::{DeviceDb, DeviceKind, DeviceSpec};
use rigsapp_core::gamepad::{self, Binding};
use rigsapp_core::keyboard_setup::{KeyAction, Keys, MAX_GAMES, Part, Setup, Setups, Shortcuts, Touch};
use rigsapp_core::light_show::{Light, MAX_BRIGHTNESS, Show};
use rigsapp_core::macros::{self, Macro, Step};

use super::{Here, Keyboard, MAX_EFFECTS, Piece, SAMPLE_RATE, is_name, is_site, model_id};
use crate::keys;
use crate::open::{Family, target_spec};
use crate::profiles::{self, DeviceSettings, MicrophoneSettings, Profile};
use crate::tuned::KeyTable;
use crate::webcam::background;

/// Groups of keys and colours read in one lighting: no keyboard has as many keys.
const MAX_PAIRS: usize = 256;
/// F13 to F24, by HID usage and as Windows numbers them: here they stand for the user's own
/// actions, which no one else may set off.
const ACTION_KEYS: std::ops::RangeInclusive<u8> = 0x68..=0x73;
const ACTION_VIRTUAL_KEYS: std::ops::RangeInclusive<u32> = 0x7C..=0x87;

/// What taking a piece does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// Beside what is here, which stays as it is.
    New,
    /// In the place of what is here, which can be put back.
    Replaces,
    /// Nothing: it is here already.
    Same,
    /// Nothing: only to be read.
    Shown,
    Refused(Refused),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It would start a program or open a file.
    Opens,
    /// No keyboard here can do it.
    NoKeyboard,
    /// It works with something the file does not hold.
    Incomplete,
    /// No more room for one of these.
    Full,
    /// Values no device takes.
    Damaged,
    /// Nothing of it means anything here.
    Nothing,
    /// The settings it would go in cannot be read.
    Unavailable,
}

/// What to know of a piece before taking it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// The name it had: another thing has it here.
    Renamed(String),
    /// Made for this keyboard, fitted to the one here.
    OtherKeyboard { made_for: String, here: String },
    /// Its keyboard is not plugged in: it will wait for it.
    NotPlugged,
    /// This keyboard has no effects: only the still colours are kept.
    NoEffects,
    /// This many keys or buttons do not exist here, or would set off an action of the user's.
    Left(usize),
    /// This game has a profile already.
    GameTaken(String),
    /// Its voice is not in the file.
    NoVoice,
    /// It presses the Windows key, which opens menus and runs commands.
    WindowsKey,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Examined {
    /// As it would be here: under a free name, with the keys that exist.
    pub piece: Piece,
    pub fate: Fate,
    pub notes: Vec<Note>,
}

impl Examined {
    fn new(piece: Piece, fate: Fate) -> Self {
        Self {
            piece,
            fate,
            notes: Vec::new(),
        }
    }

    pub fn can_be_taken(&self) -> bool {
        matches!(self.fate, Fate::New | Fate::Replaces)
    }

    /// Chosen beforehand: it only adds, and does nothing in the user's place.
    pub fn is_suggested(&self) -> bool {
        self.fate == Fate::New && !self.piece.is_delicate()
    }
}

/// Names taken here, and what those of the file became.
#[derive(Default)]
struct Names {
    taken: Vec<String>,
    became: BTreeMap<String, String>,
}

impl Names {
    fn of(taken: impl Iterator<Item = String>) -> Self {
        Self {
            taken: taken.collect(),
            became: BTreeMap::new(),
        }
    }

    fn is_taken(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.taken.iter().any(|taken| taken.to_lowercase() == name)
    }

    /// `name`, or the first free one after it: "voice 2".
    fn free(&self, name: &str) -> String {
        if !self.is_taken(name) {
            return name.to_owned();
        }
        let numbered = |number: usize| {
            let end = format!(" {number}");
            // Names have 40 characters at most, of every kind.
            let start: String = name.chars().take(macros::MAX_NAME_LEN - end.len()).collect();
            format!("{}{end}", start.trim_end())
        };
        (2..)
            .map(numbered)
            .find(|name| !self.is_taken(name))
            .unwrap_or_default()
    }

    fn keep(&mut self, from: &str, name: &str) {
        self.taken.push(name.to_owned());
        self.became
            .entry(from.to_lowercase())
            .or_insert_with(|| name.to_owned());
    }

    fn now(&self, from: &str) -> Option<&String> {
        self.became.get(&from.to_lowercase())
    }
}

/// What each piece would do here, in the order of the file.
pub fn examine(pieces: Vec<Piece>, here: &Here, db: &DeviceDb) -> Vec<Examined> {
    let mut fitter = Fitter {
        here,
        db,
        voices: Names::of(here.voices.iter().map(|voice| voice.name.clone())),
        profiles: Names::of(here.profiles.iter().map(|(name, _)| name.clone())),
        macros: Names::of(here.library.macros.iter().map(|one| one.name.clone())),
        actions: Names::of(here.library.actions.iter().map(|one| one.name.clone())),
        programs: here
            .profiles
            .iter()
            .filter_map(|(_, profile)| profile.as_ref())
            .flat_map(|profile| profile.programs.iter().map(|program| program.to_lowercase()))
            .collect(),
        controller_games: here.controllers.as_ref().map_or(0, |settings| settings.games.len()),
        seen: Vec::new(),
    };
    // What others name comes first: a voice before the profile that has it.
    let rank = |piece: &Piece| match piece {
        Piece::Voice { .. } | Piece::Macro { .. } => 0,
        Piece::Action { .. } => 2,
        _ => 1,
    };
    let mut fitted: Vec<(usize, Examined)> = Vec::new();
    for now in 0..3 {
        for (at, piece) in pieces.iter().enumerate().filter(|(_, piece)| rank(piece) == now) {
            fitted.push((at, fitter.fit(piece.clone())));
        }
    }
    fitted.sort_by_key(|(at, _)| *at);
    fitted.into_iter().map(|(_, examined)| examined).collect()
}

struct Fitter<'a> {
    here: &'a Here,
    db: &'a DeviceDb,
    voices: Names,
    profiles: Names,
    macros: Names,
    actions: Names,
    /// The programs a profile is for already, in lower case.
    programs: Vec<String>,
    controller_games: usize,
    /// The places the file has filled: two pieces never go in the same one.
    seen: Vec<String>,
}

impl Fitter<'_> {
    fn fit(&mut self, piece: Piece) -> Examined {
        match piece {
            Piece::Voice { name, preset } => self.voice(name, preset),
            Piece::Macro { one } => self.one_macro(one),
            Piece::Profile { name, profile } => self.profile(name, profile),
            Piece::Lights { keyboard, model, light } => {
                let profile = Profile {
                    devices: BTreeMap::from([(keyboard, light)]),
                    ..Profile::default()
                };
                // A name a file can have: "Apex Pro TKL (Gen 3)" would not do.
                let name: String = model
                    .chars()
                    .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
                    .collect();
                self.profile(name.trim().to_owned(), profile)
            }
            Piece::Action { name, action } => self.action(name, action),
            Piece::Controller { mut profile } => {
                let left = quiet_profile(&mut profile);
                let valid = profile.validate().is_ok() && !profile.follow_default;
                let fate = match &self.here.controllers {
                    None => Fate::Refused(Refused::Unavailable),
                    Some(_) if !valid || !self.first("controller") => Fate::Refused(Refused::Damaged),
                    Some(now) if now.profile == *profile => Fate::Same,
                    Some(now) if now.profile == gamepad::Profile::default() => Fate::New,
                    Some(_) => Fate::Replaces,
                };
                with_left(Examined::new(Piece::Controller { profile }, fate), left)
            }
            Piece::ControllerGame { game, title, profile } => self.controller_game(game, title, profile),
            Piece::Keyboard { keyboard, model, part } => self.keyboard(keyboard, model, part),
            Piece::KeyboardGame {
                keyboard,
                model,
                name,
                program,
                setup,
            } => self.keyboard_game(keyboard, model, (name, program), *setup),
            Piece::Mouse { .. } => Examined::new(piece, Fate::Shown),
        }
    }

    /// Whether nothing in the file goes in `place` already.
    fn first(&mut self, place: &str) -> bool {
        let new = !self.seen.iter().any(|seen| seen == place);
        self.seen.push(place.to_owned());
        new
    }

    fn voice(&mut self, name: String, text: String) -> Examined {
        let read = Preset::parse(&text)
            .ok()
            .filter(|preset| preset.effects.len() <= MAX_EFFECTS && preset.validate(SAMPLE_RATE).is_ok());
        let Some(preset) = read.filter(|_| is_name(&name)) else {
            return Examined::new(Piece::Voice { name, preset: text }, Fate::Refused(Refused::Damaged));
        };
        let same = |voice: &&super::Voice| {
            voice
                .preset
                .as_ref()
                .is_some_and(|known| known.effects == preset.effects)
        };
        if let Some(known) = self.here.voices.iter().find(same) {
            self.voices.keep(&name, &known.name);
            let name = known.name.clone();
            return Examined::new(Piece::Voice { name, preset: text }, Fate::Same);
        }
        let stamp = name.strip_prefix(calibration::NAME_PREFIX);
        let made = stamp.is_some_and(|stamp| stamp.parse::<u64>().is_ok()) && is_name(&self.here.made_voice);
        let mut preset = preset;
        if made {
            preset.description.clear();
        }
        let free = self.voices.free(if made { &self.here.made_voice } else { &name });
        self.voices.keep(&name, &free);
        let name = if made { free.clone() } else { name };
        // Written again from what was read: nothing else of the text comes in.
        let preset = super::voice_text(&free, &preset);
        renamed(name, free, |name| Piece::Voice { name, preset }, Fate::New)
    }

    fn one_macro(&mut self, one: Macro) -> Examined {
        if one.check().is_err() {
            return Examined::new(Piece::Macro { one }, Fate::Refused(Refused::Damaged));
        }
        let known = self.here.library.macros.iter().find(|known| known.plays_like(&one));
        if let Some(known) = known {
            self.macros.keep(&one.name, &known.name);
            return Examined::new(Piece::Macro { one: known.clone() }, Fate::Same);
        }
        if self.macros.taken.len() >= MAX_MACROS {
            return Examined::new(Piece::Macro { one }, Fate::Refused(Refused::Full));
        }
        let free = self.macros.free(&one.name);
        self.macros.keep(&one.name, &free);
        let menus = one.steps.iter().chain(&one.release).any(|step| {
            matches!(
                step,
                Step::Key {
                    usage: 0xE3 | 0xE7,
                    down: true
                }
            )
        });
        let name = one.name.clone();
        let mut examined = renamed(
            name,
            free,
            |name| Piece::Macro {
                one: Macro { name, ..one },
            },
            Fate::New,
        );
        if menus {
            examined.notes.push(Note::WindowsKey);
        }
        examined
    }

    fn action(&mut self, name: String, mut action: Action) -> Examined {
        let missing = |fate| Fate::Refused(fate);
        let refused = match &mut action {
            // Whatever the file says of it: a program, a file, a folder, a command.
            Action::Open { target, arguments } if !is_site(target) || !arguments.is_empty() => {
                Some(missing(Refused::Opens))
            }
            // Sounds are not sent: the id would name nothing here.
            Action::PlaySound { .. } => Some(missing(Refused::Incomplete)),
            Action::PlayMacro { name } => match self.macros.now(name) {
                Some(now) => {
                    name.clone_from(now);
                    None
                }
                None => Some(missing(Refused::Incomplete)),
            },
            Action::ApplyProfile { name } => match self.profiles.now(name) {
                Some(now) => {
                    name.clone_from(now);
                    None
                }
                None => Some(missing(Refused::Incomplete)),
            },
            _ => None,
        };
        // Checked with the macro it plays, which is not here yet.
        let mut alone = Library::default();
        if let Action::PlayMacro { name } = &action {
            alone.macros.push(Macro {
                name: name.clone(),
                ..Macro::default()
            });
        }
        let refused = refused.or_else(|| {
            alone
                .set_action(&name, action.clone())
                .is_err()
                .then_some(missing(Refused::Damaged))
        });
        if let Some(fate) = refused {
            return Examined::new(Piece::Action { name, action }, fate);
        }
        if let Some(known) = self.here.library.actions.iter().find(|known| known.action == action) {
            let name = known.name.clone();
            return Examined::new(Piece::Action { name, action }, Fate::Same);
        }
        if self.actions.taken.len() >= MAX_ACTIONS {
            return Examined::new(Piece::Action { name, action }, missing(Refused::Full));
        }
        let free = self.actions.free(&name);
        self.actions.keep(&name, &free);
        renamed(name, free, |name| Piece::Action { name, action }, Fate::New)
    }

    fn profile(&mut self, name: String, given: Profile) -> Examined {
        let mut notes = Vec::new();
        let mut profile = Profile {
            programs: Vec::new(),
            devices: self.lights(&given.devices, &mut notes),
            microphone: None,
            windows: given
                .windows
                .filter(|windows| !windows.is_empty() && windows.check().is_ok()),
            hours: given.hours,
            headset: given.headset.clone().filter(|headset| headset.check().is_ok()),
            // The sender's own picture stays with the sender.
            webcam: (given.webcam.clone())
                .filter(|webcam| webcam.background != "own" && webcam.over(&background::Choice::default()).is_ok()),
            lights: given.lights,
        };
        if let Some(voice) = &given.microphone {
            let known = self
                .voices
                .now(&voice.preset)
                .cloned()
                .or_else(|| preset::is_builtin_name(&voice.preset).then(|| voice.preset.clone()));
            if known.is_none() {
                notes.push(Note::NoVoice);
            }
            profile.microphone = known.map(|preset| MicrophoneSettings { preset });
        }
        let damaged = profiles::check_name(&name).is_err();
        if damaged || profile.is_empty() {
            let why = if damaged { Refused::Damaged } else { Refused::Nothing };
            let mut examined = Examined::new(Piece::Profile { name, profile: given }, Fate::Refused(why));
            examined.notes = notes;
            return examined;
        }
        let same = |known: &Profile| {
            let sets = |one: &Profile| (one.devices.clone(), one.microphone.clone(), one.windows);
            sets(known) == sets(&profile) && given.programs.iter().all(|program| known.is_for(program))
        };
        let mut known = self.here.profiles.iter();
        if let Some((known, _)) = known.find(|(_, known)| known.as_ref().is_some_and(same)) {
            self.profiles.keep(&name, known);
            profile.programs = given.programs;
            let name = known.clone();
            return Examined::new(Piece::Profile { name, profile }, Fate::Same);
        }
        for program in given.programs {
            if profiles::check_program(&program).is_err() || profile.programs.len() >= 32 {
                continue;
            }
            if self.programs.contains(&program.to_lowercase()) {
                notes.push(Note::GameTaken(program));
            } else {
                self.programs.push(program.to_lowercase());
                profile.programs.push(program);
            }
        }
        let free = self.profiles.free(&name);
        self.profiles.keep(&name, &free);
        let mut examined = renamed(name, free, |name| Piece::Profile { name, profile }, Fate::New);
        examined.notes.extend(notes);
        examined
    }

    /// The keyboards' lights, on the keyboard here when it is another model.
    fn lights(
        &self,
        given: &BTreeMap<String, DeviceSettings>,
        notes: &mut Vec<Note>,
    ) -> BTreeMap<String, DeviceSettings> {
        let mut fitted = BTreeMap::new();
        let mut left = 0;
        for (id, settings) in given {
            let id = model_id(id);
            let own = self.db.find_id(id);
            // A mouse's number stands for what is in the memory of the friend's own.
            if settings.onboard.is_some() || own.is_some_and(|spec| spec.kind != DeviceKind::Keyboard) {
                continue;
            }
            let plugged = |same: bool| {
                self.here
                    .keyboards
                    .iter()
                    .find(|keyboard| !same || model_id(&keyboard.id) == id)
                    .and_then(|keyboard| target_spec(self.db, &keyboard.id))
            };
            let spec = if let Some(spec) = plugged(true) {
                spec
            } else if let Some(spec) = plugged(false) {
                notes.push(Note::OtherKeyboard {
                    made_for: own.map_or_else(|| id.to_owned(), |own| own.name.clone()),
                    here: spec.name.clone(),
                });
                spec
            } else if let Some(own) = own {
                notes.push(Note::NotPlugged);
                own.clone()
            } else {
                continue;
            };
            // For the model, not for this unit alone.
            let target = model_id(&spec.id).to_owned();
            if fitted.contains_key(&target) {
                continue;
            }
            let (settings, missing) = fit_light(&spec, settings, model_id(&spec.id) == id);
            if !settings.effects.is_empty() && Family::of(spec.protocol).pictures_per_second().is_none() {
                notes.push(Note::NoEffects);
            }
            left += missing;
            let settings = DeviceSettings {
                effects: if profiles::check_effects(&spec, &settings.effects).is_ok() {
                    settings.effects
                } else {
                    Show::default()
                },
                ..settings
            };
            if !settings.colours.is_empty() || !settings.effects.is_empty() || settings.brightness == Some(0) {
                fitted.insert(target, settings);
            }
        }
        if left > 0 {
            notes.push(Note::Left(left));
        }
        fitted
    }

    fn controller_game(&mut self, game: String, title: Option<String>, mut profile: Box<gamepad::Profile>) -> Examined {
        let left = quiet_profile(&mut profile);
        let title = title.filter(|title| gamepad::valid_title(title));
        let known = gamepad::game_key(&game).as_deref() == Some(game.as_str())
            || (gamepad::scoped_game(&game) && !game.starts_with("file#") && !game.starts_with("dir#"));
        let fate = match &self.here.controllers {
            None => Fate::Refused(Refused::Unavailable),
            Some(_) if !known || profile.validate().is_err() || !self.first(&game) => Fate::Refused(Refused::Damaged),
            Some(now) => match now.games.get(&game) {
                Some(there) if *there == *profile => Fate::Same,
                Some(_) => Fate::Replaces,
                None if self.controller_games >= gamepad::MAX_GAMES => Fate::Refused(Refused::Full),
                None => {
                    self.controller_games += 1;
                    Fate::New
                }
            },
        };
        with_left(
            Examined::new(Piece::ControllerGame { game, title, profile }, fate),
            left,
        )
    }

    /// The keyboard here that takes `setup`: the same model first, or the first that can do some
    /// of it; with what is left of it there.
    fn fit_setup(&self, keyboard: &str, setup: &Setup) -> Option<(&Keyboard, &Setups, Setup, usize)> {
        let mut here: Vec<&Keyboard> = self.here.keyboards.iter().collect();
        here.sort_by_key(|here| model_id(&here.id) != keyboard);
        here.into_iter().find_map(|here| {
            let table = KeyTable::of(&target_spec(self.db, &here.id)?)?;
            let (fitted, left) = fit_setup(&table, setup);
            (fitted != Setup::default() && fitted.check(&table).is_ok()).then_some((
                here,
                here.setups.as_ref()?,
                fitted,
                left,
            ))
        })
    }

    fn keyboard(&mut self, keyboard: String, model: String, part: Part) -> Examined {
        let mut setup = Setup::default();
        setup.set(part.clone());
        // The everyday colours are a profile's.
        let found = self.fit_setup(&keyboard, &setup).filter(|_| setup.light.is_none());
        let Some((here, setups, fitted, left)) = found else {
            let refused = if self.here.keyboards.is_empty() {
                Refused::NoKeyboard
            } else {
                Refused::Nothing
            };
            return Examined::new(Piece::Keyboard { keyboard, model, part }, Fate::Refused(refused));
        };
        let (now, part) = match &part {
            Part::Touch { .. } => (setups.everyday.touch.is_some(), Part::Touch { touch: fitted.touch }),
            Part::Shortcuts { .. } => (
                setups.everyday.shortcuts.as_ref().is_some_and(|now| !now.is_empty()),
                Part::Shortcuts {
                    shortcuts: fitted.shortcuts,
                },
            ),
            _ => (setups.everyday.screen.is_some(), Part::Screen { screen: fitted.screen }),
        };
        let mut after = setups.everyday.clone();
        after.set(part.clone());
        let fate = match now {
            _ if after == setups.everyday => Fate::Same,
            true => Fate::Replaces,
            false => Fate::New,
        };
        let (id, name) = (here.id.clone(), here.name.clone());
        let place = format!("{id} {:?}", std::mem::discriminant(&part));
        let fate = if self.first(&place) {
            fate
        } else {
            Fate::Refused(Refused::Damaged)
        };
        fitted_here(&keyboard, model, &id, name, left, fate, |keyboard, model| {
            Piece::Keyboard { keyboard, model, part }
        })
    }

    fn keyboard_game(&mut self, keyboard: String, model: String, game: (String, String), setup: Setup) -> Examined {
        let (name, program) = game;
        let named = Setups::default().add_game(&name, &program).is_ok() && profiles::check_program(&program).is_ok();
        let found = self.fit_setup(&keyboard, &setup).filter(|_| named);
        let Some((here, setups, fitted, left)) = found else {
            let refused = match (named, self.here.keyboards.is_empty()) {
                (false, _) => Refused::Damaged,
                (_, true) => Refused::NoKeyboard,
                _ => Refused::Nothing,
            };
            let setup = Box::new(setup);
            return Examined::new(
                Piece::KeyboardGame {
                    keyboard,
                    model,
                    name,
                    program,
                    setup,
                },
                Fate::Refused(refused),
            );
        };
        let fate = match setups.game(&program) {
            Some(known) if known.setup == fitted => Fate::Same,
            Some(known) if known.setup != Setup::default() => Fate::Replaces,
            Some(_) => Fate::New,
            None if setups.games.len() >= MAX_GAMES => Fate::Refused(Refused::Full),
            None => Fate::New,
        };
        let (id, here) = (here.id.clone(), here.name.clone());
        let place = format!("{id} {}", program.to_lowercase());
        let fate = if self.first(&place) {
            fate
        } else {
            Fate::Refused(Refused::Damaged)
        };
        fitted_here(&keyboard, model, &id, here, left, fate, |keyboard, model| {
            Piece::KeyboardGame {
                keyboard,
                model,
                name,
                program,
                setup: Box::new(fitted),
            }
        })
    }
}

fn renamed(from: String, name: String, piece: impl FnOnce(String) -> Piece, fate: Fate) -> Examined {
    let notes = if from == name {
        Vec::new()
    } else {
        vec![Note::Renamed(from)]
    };
    Examined {
        piece: piece(name),
        fate,
        notes,
    }
}

fn with_left(mut examined: Examined, left: usize) -> Examined {
    if left > 0 {
        examined.notes.push(Note::Left(left));
    }
    examined
}

/// A piece for the keyboard here, `id`, that was made for `keyboard`.
fn fitted_here(
    keyboard: &str,
    model: String,
    id: &str,
    here: String,
    left: usize,
    fate: Fate,
    piece: impl FnOnce(String, String) -> Piece,
) -> Examined {
    let mut examined = Examined::new(piece(id.to_owned(), here.clone()), fate);
    if model_id(id) != keyboard {
        examined.notes.push(Note::OtherKeyboard { made_for: model, here });
    }
    with_left(examined, left)
}

/// A lighting on the keys `spec` has, and how many it does not. The effects it cannot show stay:
/// up to the caller.
fn fit_light(spec: &DeviceSpec, given: &DeviceSettings, same_model: bool) -> (DeviceSettings, usize) {
    let mut left = 0;
    let mut colours = Vec::new();
    for (list, colour) in given.colours.iter().take(MAX_PAIRS) {
        let fits = |word: &&str| {
            // A bare number of a light means another key on another model.
            (same_model || !word.to_ascii_lowercase().starts_with("0x"))
                && keys::parse_pairs(spec, &[((*word).to_owned(), colour.clone())]).is_ok()
        };
        let (known, unknown): (Vec<&str>, Vec<&str>) = list.split(',').partition(fits);
        left += unknown.len();
        if !known.is_empty() {
            colours.push((known.join(","), colour.clone()));
        }
    }
    let (effects, missing) = fit_show(&given.effects, |key| spec.key(key).is_some());
    let settings = DeviceSettings {
        onboard: None,
        brightness: given.brightness.map(|level| level.min(MAX_BRIGHTNESS)),
        colours,
        effects,
    };
    (settings, left + missing)
}

fn fit_show(given: &Show, exists: impl Fn(&str) -> bool) -> (Show, usize) {
    // A clip is a file of the friend's PC.
    let mut show = given.without_clips();
    let count = |show: &Show| show.layers.iter().map(|layer| layer.keys.len()).sum::<usize>();
    for layer in &mut show.layers {
        layer.keys.retain(|key| exists(key));
    }
    show.layers.retain(|layer| !layer.keys.is_empty());
    let left = count(given) - count(&show);
    (show, left)
}

/// Only what this keyboard can do of `given`.
fn fit_setup(table: &KeyTable, given: &Setup) -> (Setup, usize) {
    let board = table.board();
    let mut left = 0;
    let touch = given.touch.as_ref().filter(|_| board.has_depths()).map(|given| {
        let mut touch = Touch {
            tap: given.tap && board.has_tap(),
            ..given.clone()
        };
        touch.keys.retain(|key, _| table.has_depth(key));
        touch
            .pairs
            .retain(|pair| board.has_tap() && table.has_depth(&pair.first) && table.has_depth(&pair.second));
        left += given.keys.len() - touch.keys.len() + given.pairs.len() - touch.pairs.len();
        if !board.has_second() {
            touch.every.second = None;
            touch.keys.values_mut().for_each(|depth| depth.second = None);
        }
        touch
    });
    let shortcuts = given.shortcuts.as_ref().map(|given| {
        let mut fitted = Shortcuts {
            fn_key: given.fn_key.clone().filter(|key| table.exists(key)),
            ..given.clone()
        };
        let sizes = |one: &Shortcuts| one.normal.len() + one.function.len() + one.second.len();
        for layer in [&mut fitted.normal, &mut fitted.function, &mut fitted.second] {
            layer.retain(|key, action| table.exists(key) && !sets_off(action));
        }
        fitted
            .second
            .retain(|key, _| board.has_second() && table.has_depth(key));
        left += sizes(given) - sizes(&fitted);
        fitted
    });
    let light = given.light.as_ref().map(|given| {
        let (show, missing) = fit_show(&given.show, |key| table.is_lit(key));
        let mut keys = given.keys.clone();
        keys.retain(|key, _| table.is_lit(key));
        left += missing + given.keys.len() - keys.len();
        Light {
            brightness: given.brightness.min(MAX_BRIGHTNESS),
            keys,
            show,
        }
    });
    let setup = Setup {
        touch,
        shortcuts: shortcuts.filter(|shortcuts| !shortcuts.is_empty()),
        screen: given.screen.clone().filter(|_| board.has_screen()),
        light,
    };
    (setup, left)
}

/// The key would set off one of the user's own actions.
fn sets_off(action: &KeyAction) -> bool {
    let KeyAction::Keys { usages } = action else {
        return false;
    };
    Trigger::of_keys(usages).is_some() || usages.iter().any(|usage| ACTION_KEYS.contains(usage))
}

/// Turns off the buttons that would set off one of the user's own actions; returns how many.
fn quiet_profile(profile: &mut gamepad::Profile) -> usize {
    let mut left = 0;
    let gamepad::Profile {
        desktop,
        sony,
        buttons,
        back,
        pads,
        triggers,
        ..
    } = profile;
    let on_pads = pads
        .iter_mut()
        .flat_map(|pad| [&mut pad.click, &mut pad.touch].into_iter().chain(&mut pad.directions));
    let bindings = buttons
        .iter_mut()
        .chain(back)
        .chain(&mut desktop.actions)
        .chain([&mut sony.click, &mut sony.mic])
        .chain(on_pads)
        .chain(triggers.iter_mut().map(|trigger| &mut trigger.full));
    for binding in bindings {
        if (binding.0 >> 16) & 0xFF == 1 && ACTION_VIRTUAL_KEYS.contains(&(binding.0 & 0xFFFF)) {
            *binding = Binding::OFF;
            left += 1;
        }
    }
    left
}
