//! The user's settings in one file, to give to a friend, and a friend's file received.
//!
//! The file (`.rigsapp`, JSON) is a list of [`Piece`]s, each read on its own: one from a newer
//! version is left out, the others still serve. The sender chooses the pieces ([`offered`]);
//! what is personal never goes in: serial numbers, paths, programs started, pictures of the PC.
//!
//! A file received is a stranger's text:
//! - [`read`] bounds it, and refuses names and texts with signs that hide what they say;
//! - [`examine`] fits each piece to what is here (other keyboard, name already taken…), says what
//!   it would change, and never lets in what starts a program;
//! - [`plan`] keeps what was there before for each piece chosen, so that [`Plan::undo`] puts it
//!   back. Nothing here ever goes in a device's own memory: only in Rigsapp's files, through
//!   [`Host`].

mod fit;
mod memory;
mod plan;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use rigsapp_audio::preset::Preset;
use rigsapp_core::actions::{Action, Library};
use rigsapp_core::device_db::{DeviceDb, DeviceKind};
use rigsapp_core::gamepad;
use rigsapp_core::keyboard_setup::{Part, Setup, Setups};
use rigsapp_core::macros::Macro;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use fit::{Examined, Fate, Note, Refused, examine};
pub use plan::{Host, Plan, plan};

use crate::open;
use crate::profiles::{DeviceSettings, Profile};

/// What the file's name ends with.
pub const EXTENSION: &str = "rigsapp";
/// Larger than any real one: a keyboard's screen can hold animations.
pub const MAX_FILE: usize = 2 * 1024 * 1024;
const FORMAT: &str = "rigsapp-settings";
const VERSION: u32 = 1;
const MAX_PIECES: usize = 400;
/// The rate the voice is worked at: what a preset is checked for.
const SAMPLE_RATE: f32 = 48_000.0;
const MAX_EFFECTS: usize = 24;

/// One thing the sender can choose to give, and the receiver to take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "piece", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Piece {
    Profile {
        name: String,
        profile: Profile,
    },
    /// What a keyboard shows every day. Received, it becomes a profile: used only when chosen.
    Lights {
        /// Its id in the device base.
        keyboard: String,
        model: String,
        light: DeviceSettings,
    },
    /// A preset of the microphone, as in its file.
    Voice {
        name: String,
        preset: String,
    },
    Macro {
        #[serde(rename = "macro")]
        one: Macro,
    },
    /// What a button can have the PC do, without the key that stands for it here.
    Action {
        name: String,
        action: Action,
    },
    /// What controllers do every day.
    Controller {
        profile: Box<gamepad::Profile>,
    },
    ControllerGame {
        game: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        profile: Box<gamepad::Profile>,
    },
    /// One part of what a keyboard does every day.
    Keyboard {
        keyboard: String,
        model: String,
        #[serde(rename = "set")]
        part: Part,
    },
    /// What it does in a game.
    KeyboardGame {
        keyboard: String,
        model: String,
        name: String,
        program: String,
        setup: Box<Setup>,
    },
    /// Only to be read: a mouse keeps these in its own memory, where nothing received goes.
    Mouse {
        model: String,
        dpi: Vec<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rate_hz: Option<u32>,
    },
}

impl Piece {
    /// May hold what the sender would not want to give, and does things in the receiver's place:
    /// chosen by hand, never beforehand.
    pub fn is_delicate(&self) -> bool {
        match self {
            Self::Macro { .. } => true,
            Self::Action { action, .. } => matches!(action, Action::Open { .. } | Action::Text { .. }),
            _ => false,
        }
    }

    /// Every word of it a person reads before choosing says what it seems to.
    fn is_plain(&self) -> bool {
        match self {
            Self::Profile { name, profile } => {
                plain(name)
                    && profile.programs.iter().all(|program| plain(program))
                    && profile.devices.keys().all(|id| plain(id))
                    && profile.microphone.as_ref().is_none_or(|m| plain(&m.preset))
            }
            Self::Lights { keyboard, model, .. } => plain(keyboard) && plain(model),
            Self::Voice { name, .. } => plain(name),
            Self::Macro { one } => plain(&one.name),
            Self::Action { name, action } => {
                plain(name)
                    && match action {
                        Action::Open { target, arguments } => plain(target) && plain(arguments),
                        Action::Text { text } => !text.contains(HIDDEN),
                        Action::PlayMacro { name } | Action::ApplyProfile { name } => plain(name),
                        Action::ChangeVoice { voice } => plain(voice),
                        Action::PlaySound { sound } => plain(sound),
                        Action::ToggleMicrophone | Action::StopSounds => true,
                    }
            }
            Self::Controller { .. } => true,
            Self::ControllerGame { game, title, .. } => plain(game) && title.as_deref().is_none_or(plain),
            Self::Keyboard { keyboard, model, .. } => plain(keyboard) && plain(model),
            Self::KeyboardGame {
                keyboard,
                model,
                name,
                program,
                ..
            } => [keyboard, model, name, program].into_iter().all(|text| plain(text)),
            Self::Mouse { model, dpi, .. } => plain(model) && dpi.len() <= 16,
        }
    }
}

/// Signs that show nothing, or turn the text around them the other way.
const HIDDEN: [char; 16] = [
    '\u{200B}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2060}',
    '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{061C}', '\u{FEFF}', '\u{00AD}',
];

/// Longest name, model or address: an address has [`Action::Open`]'s own limit.
const MAX_WORDS: usize = 400;

fn plain(text: &str) -> bool {
    text.len() <= MAX_WORDS && !text.contains(HIDDEN) && !text.chars().any(char::is_control)
}

/// A setting of the sender's that never goes in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// An action that opens a program, a file or a folder of this PC.
    Opens(String),
    /// An action that plays one of the soundboard's sounds: the sound itself is not sent.
    Plays(String),
    /// The controllers' settings of a game known here by where it is installed.
    Installed(String),
}

/// What is here: the sender's, or the receiver's before anything is taken.
#[derive(Debug, Clone, Default)]
pub struct Here {
    /// `None`: a file that cannot be read, whose name is taken all the same.
    pub profiles: Vec<(String, Option<Profile>)>,
    pub voices: Vec<Voice>,
    pub library: Library,
    /// `None`: they cannot be read or changed now.
    pub controllers: Option<gamepad::Settings>,
    /// The keyboards of the device base plugged in.
    pub keyboards: Vec<Keyboard>,
    /// What a voice made for its sender by listening to them is called here, in the user's
    /// language: its own name would pass for one made here.
    pub made_voice: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub name: String,
    /// The user's own, not one of Rigsapp's.
    pub own: bool,
    pub preset: Option<Preset>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keyboard {
    pub id: String,
    pub name: String,
    /// What it shows now; `None`: its own lighting.
    pub light: Option<DeviceSettings>,
    /// What it does besides; `None`: not something Rigsapp sets on it.
    pub setups: Option<Setups>,
}

/// The device's id without what tells one unit from another: that comes from its serial number.
fn model_id(id: &str) -> &str {
    id.split_once(open::UNIT).map_or(id, |(model, _)| model)
}

/// Everything of `here` that can be given, `mice` with it, and what stays.
pub fn offered(here: &Here, db: &DeviceDb, mice: Vec<Piece>) -> (Vec<Piece>, Vec<Kept>) {
    let mut kept = Vec::new();
    let mut pieces: Vec<Piece> = here
        .profiles
        .iter()
        .filter_map(|(name, profile)| {
            let profile = given_profile(profile.as_ref()?, db);
            (!profile.is_empty()).then(|| Piece::Profile {
                name: name.clone(),
                profile,
            })
        })
        .collect();
    for keyboard in &here.keyboards {
        let model = keyboard.name.split(" · #").next().unwrap_or_default().to_owned();
        let id = model_id(&keyboard.id).to_owned();
        if let Some(light) = &keyboard.light {
            pieces.push(Piece::Lights {
                keyboard: id.clone(),
                model: model.clone(),
                light: light.clone(),
            });
        }
        let Some(setups) = &keyboard.setups else { continue };
        let Setup {
            touch,
            shortcuts,
            screen,
            ..
        } = setups.everyday.clone();
        let parts = [
            touch.is_some().then_some(Part::Touch { touch }),
            shortcuts
                .as_ref()
                .is_some_and(|shortcuts| !shortcuts.is_empty())
                .then_some(Part::Shortcuts { shortcuts }),
            screen.is_some().then_some(Part::Screen { screen }),
        ];
        pieces.extend(parts.into_iter().flatten().map(|part| Piece::Keyboard {
            keyboard: id.clone(),
            model: model.clone(),
            part,
        }));
        let games = setups.games.iter().filter(|game| game.setup != Setup::default());
        let given = |setup: &Setup| {
            let mut setup = setup.clone();
            if let Some(light) = &mut setup.light {
                light.show = light.show.without_clips();
            }
            Box::new(setup)
        };
        pieces.extend(games.map(|game| Piece::KeyboardGame {
            keyboard: id.clone(),
            model: model.clone(),
            name: game.name.clone(),
            program: game.program.clone(),
            setup: given(&game.setup),
        }));
    }
    pieces.extend(here.voices.iter().filter(|voice| voice.own).filter_map(|voice| {
        Some(Piece::Voice {
            name: voice.name.clone(),
            preset: voice_text(&voice.name, voice.preset.as_ref()?),
        })
    }));
    if let Some(controllers) = &here.controllers {
        if controllers.profile != gamepad::Profile::default() {
            pieces.push(Piece::Controller {
                profile: Box::new(controllers.profile.clone()),
            });
        }
        for (game, profile) in &controllers.games {
            // Such a key comes from where the game is installed: a trace of a path.
            if game.starts_with("file#") || game.starts_with("dir#") {
                kept.push(Kept::Installed(controllers.title(game).to_owned()));
                continue;
            }
            pieces.push(Piece::ControllerGame {
                game: game.clone(),
                title: controllers.titles.get(game).cloned(),
                profile: Box::new(profile.clone()),
            });
        }
    }
    pieces.extend(mice);
    for assigned in &here.library.actions {
        if let Action::Open { target, arguments } = &assigned.action
            && !(is_site(target) && arguments.is_empty())
        {
            kept.push(Kept::Opens(assigned.name.clone()));
            continue;
        }
        if matches!(assigned.action, Action::PlaySound { .. }) {
            kept.push(Kept::Plays(assigned.name.clone()));
            continue;
        }
        pieces.push(Piece::Action {
            name: assigned.name.clone(),
            action: assigned.action.clone(),
        });
    }
    let macros = here.library.macros.iter();
    pieces.extend(macros.map(|one| Piece::Macro { one: one.clone() }));
    // What the other side would refuse to read is not given either.
    pieces.retain(Piece::is_plain);
    pieces.truncate(MAX_PIECES);
    (pieces, kept)
}

/// A preset as its file has it, without the help at its top.
fn voice_text(name: &str, preset: &Preset) -> String {
    let text = preset.to_toml(name);
    let lines: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
    lines.join("\n")
}

/// A profile without what only means something on this PC: a mouse's own memory holds the
/// settings its number stands for, and a preset may be a file.
fn given_profile(profile: &Profile, db: &DeviceDb) -> Profile {
    let mut given = profile.clone();
    given.devices.clear();
    for (id, settings) in &profile.devices {
        let id = model_id(id);
        if db.find_id(id).is_some_and(|spec| spec.kind == DeviceKind::Keyboard) {
            given.devices.entry(id.to_owned()).or_insert_with(|| DeviceSettings {
                effects: settings.effects.without_clips(),
                ..settings.clone()
            });
        }
    }
    given.microphone = given.microphone.filter(|voice| is_name(&voice.preset));
    given.webcam = given.webcam.filter(|webcam| webcam.background != "own");
    given
}

/// The name of a preset, not the path of a file: this one is read as soon as it is checked.
fn is_name(preset: &str) -> bool {
    rigsapp_audio::preset::check_name(preset).is_ok()
}

/// The address of a site, and nothing that Windows would take for something else.
fn is_site(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // Nothing before an "@", which would pass for the site; no letter that looks like another.
    let named = host.contains('.')
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':'));
    named && plain(target) && !target.contains([' ', '"', '<', '>', '\\', '^', '|'])
}

/// The pieces `piece` does not work without.
fn needs(pieces: &[&Piece], piece: usize) -> Vec<usize> {
    let find = |wanted: &dyn Fn(&Piece) -> bool| pieces.iter().position(|piece| wanted(piece));
    let same = str::eq_ignore_ascii_case;
    let needed = match pieces[piece] {
        Piece::Profile { profile, .. } => profile
            .microphone
            .as_ref()
            .and_then(|voice| find(&|other| matches!(other, Piece::Voice { name, .. } if same(name, &voice.preset)))),
        Piece::Action { action, .. } => match action {
            Action::PlayMacro { name: wanted } => {
                find(&|other| matches!(other, Piece::Macro { one } if one.name == *wanted))
            }
            Action::ApplyProfile { name: wanted } => {
                find(&|other| matches!(other, Piece::Profile { name, .. } if same(name, wanted)))
            }
            _ => None,
        },
        _ => None,
    };
    needed.into_iter().collect()
}

/// Chooses `piece` or no longer: what it needs comes with it, and what needs it goes with it.
/// `can`: whether a piece can be chosen at all.
pub fn choose(pieces: &[&Piece], can: impl Fn(usize) -> bool, chosen: &mut BTreeSet<usize>, piece: usize, on: bool) {
    let mut waiting = vec![piece];
    while let Some(at) = waiting.pop() {
        if at >= pieces.len() || chosen.contains(&at) == on || (on && !can(at)) {
            continue;
        }
        if on {
            chosen.insert(at);
            waiting.extend(needs(pieces, at));
        } else {
            chosen.remove(&at);
            waiting.extend((0..pieces.len()).filter(|&other| needs(pieces, other).contains(&at)));
        }
    }
}

/// The pieces of a file chosen before the user looks: those that only add something, do nothing
/// in the user's place, and need none that would.
pub fn suggested(examined: &[Examined]) -> BTreeSet<usize> {
    let pieces: Vec<&Piece> = examined.iter().map(|one| &one.piece).collect();
    let fits = |at: usize| examined[at].is_suggested();
    (0..examined.len())
        .filter(|&at| fits(at))
        .filter(|&at| {
            let mut needed = needs(&pieces, at).into_iter();
            needed.all(|other| fits(other) || !examined[other].can_be_taken())
        })
        .collect()
}

#[derive(Serialize)]
struct Written<'a> {
    format: &'static str,
    version: u32,
    pieces: Vec<&'a Piece>,
}

/// The file that holds `pieces`.
pub fn write(pieces: Vec<&Piece>) -> Result<Vec<u8>, String> {
    let written = Written {
        format: FORMAT,
        version: VERSION,
        pieces,
    };
    let bytes = serde_json::to_vec_pretty(&written).map_err(|error| error.to_string())?;
    if bytes.len() <= MAX_FILE {
        return Ok(bytes);
    }
    Err("these settings are too large for one file".to_owned())
}

/// Why a file is not read at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    TooLarge,
    /// Not settings shared by Rigsapp, or damaged.
    Other,
    /// Made by a version of Rigsapp that writes them another way.
    Newer,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Received {
    pub pieces: Vec<Piece>,
    /// Pieces this version does not know, or that hide something: not shown one by one.
    pub ignored: usize,
}

/// Reads a file, however it was made.
pub fn read(bytes: &[u8]) -> Result<Received, Unreadable> {
    #[derive(Deserialize)]
    struct Found {
        format: String,
        version: u32,
        #[serde(default)]
        pieces: Vec<Value>,
    }
    if bytes.len() > MAX_FILE {
        return Err(Unreadable::TooLarge);
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let found: Found = serde_json::from_slice(bytes).map_err(|_| Unreadable::Other)?;
    if found.format != FORMAT {
        return Err(Unreadable::Other);
    }
    if found.version > VERSION {
        return Err(Unreadable::Newer);
    }
    let count = found.pieces.len();
    let pieces: Vec<Piece> = found
        .pieces
        .into_iter()
        .take(MAX_PIECES)
        .filter_map(|piece| serde_json::from_value(piece).ok())
        .filter(Piece::is_plain)
        .collect();
    Ok(Received {
        ignored: count - pieces.len(),
        pieces,
    })
}
