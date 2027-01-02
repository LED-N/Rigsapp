//! The user's soundboard: the sounds they added, what each is called, how loud it is and which
//! shortcut plays it.
//!
//! One file, `%APPDATA%\Rigsapp\sounds.json`; the sounds themselves are beside it, in `sounds`,
//! each under its `id` (`rigsapp_audio::sound_file` makes them). Nothing is played here.
//!
//! A shortcut is asked of Windows (`RegisterHotKey`), which then keeps it from every other
//! program: only what a program or a game hardly needs is accepted ([`refused`]).

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::actions::Trigger;
use crate::decks::icons;
use crate::macros::check_name;
use crate::storage;

const FILE: &str = "sounds.json";
const FOLDER: &str = "sounds";
const MAX_FILE: u64 = 1024 * 1024;

pub const MAX_SOUNDS: usize = 64;
/// In percent: twice the sound as it was added.
pub const MAX_VOLUME: u8 = 200;
const MAX_NAME: usize = 40;

/// The icon of a sound the user gave none.
const PLAIN_ICON: &str = "music";
/// The icons that suit a sound, in the order they are offered.
pub const ICONS: [&str; 24] = [
    PLAIN_ICON,
    "horn",
    "bell",
    "drum",
    "party",
    "trophy",
    "laugh",
    "sad",
    "surprise",
    "ghost",
    "skull",
    "boom",
    "heart",
    "star",
    "bolt",
    "phone",
    "message",
    "timer",
    "sleep",
    "controller",
    "live",
    "microphone",
    "louder",
    "muted",
];

const CTRL: u8 = 0x01;
const SHIFT: u8 = 0x02;
const ALT: u8 = 0x04;
const WINDOWS: u8 = 0x08;

/// A sound of the user's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    /// Names its file, and stands for it in the user's actions.
    pub id: String,
    pub name: String,
    /// One of [`crate::decks::icons`]; without one, or with one this version does not have: a note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub length_ms: u32,
    /// In percent, up to [`MAX_VOLUME`].
    #[serde(default = "as_added")]
    pub volume: u8,
    /// Plays again and again until stopped.
    #[serde(default)]
    pub looped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<Trigger>,
}

impl Kept {
    /// The icon to show.
    pub fn icon(&self) -> &str {
        self.icon
            .as_deref()
            .filter(|icon| icons::exists(icon))
            .unwrap_or(PLAIN_ICON)
    }
}

const fn as_added() -> u8 {
    100
}

/// An older Rigsapp, which does not know it, still reads a file without it.
fn untouched(percent: &u8) -> bool {
    *percent == as_added()
}

const fn yes() -> bool {
    true
}

const fn half() -> u8 {
    50
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    #[serde(default)]
    pub sounds: Vec<Kept>,
    /// The user hears the sounds too, in their headset.
    #[serde(default = "yes")]
    pub hear: bool,
    /// How loud, in percent: 50 is the sound as the others get it.
    #[serde(default = "half")]
    pub hear_volume: u8,
    /// Over the volume of each sound, for the others as for the user, in percent.
    #[serde(default = "as_added", skip_serializing_if = "untouched")]
    pub all_volume: u8,
    /// Stops every sound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<Trigger>,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            sounds: Vec::new(),
            hear: yes(),
            hear_volume: half(),
            all_volume: as_added(),
            stop: None,
        }
    }
}

/// One change to the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum Edit {
    Rename {
        sound: String,
        name: String,
    },
    Icon {
        sound: String,
        icon: String,
    },
    Volume {
        sound: String,
        percent: u8,
    },
    Loop {
        sound: String,
        on: bool,
    },
    /// `null`: no shortcut any more.
    Shortcut {
        sound: String,
        shortcut: Option<Trigger>,
    },
    /// To this place in the list, from 0.
    Move {
        sound: String,
        to: usize,
    },
    Remove {
        sound: String,
    },
    Hear {
        on: bool,
    },
    HearVolume {
        percent: u8,
    },
    /// Of every sound at once.
    AllVolume {
        percent: u8,
    },
    StopShortcut {
        shortcut: Option<Trigger>,
    },
    #[serde(other)]
    Unknown,
}

/// Why a change was not made: what the window explains in the user's language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Refused {
    /// A typing or function key alone.
    NeedsCtrlOrAlt,
    /// Ctrl and a letter (copy, paste…), Alt+F4: every program has its own use for it.
    UsedByPrograms,
    /// Ctrl+Alt is AltGr, which writes characters.
    AltGr,
    /// A key Windows keeps for itself or that cannot be a shortcut.
    NotAShortcut,
    /// Another sound, or "stop everything", has it.
    TakenByASound,
    /// Another program has it.
    TakenByAProgram,
    /// There are [`MAX_SOUNDS`] already.
    Full,
    /// Longer than what a sound can be.
    TooLong,
    Silent,
    Unreadable,
    /// No such sound, a name that is none, a file not written…: the message says.
    #[serde(other)]
    Other,
}

/// `shortcut` with its right modifiers as left ones: Windows does not tell them apart.
pub fn plain(shortcut: Trigger) -> Trigger {
    Trigger {
        usage: shortcut.usage,
        modifiers: (shortcut.modifiers | shortcut.modifiers >> 4) & 0x0F,
    }
}

/// Why `shortcut` (as [`plain`] gives it) cannot play a sound.
pub fn refused(shortcut: Trigger) -> Option<Refused> {
    let Trigger { usage, modifiers } = shortcut;
    let with = |bit: u8| modifiers & bit != 0;
    if with(WINDOWS) {
        return Some(Refused::NotAShortcut);
    }
    match usage {
        // The number pad: 1 to 9, 0, the point, and its signs but Enter. Alone is what it is for.
        0x54..=0x57 | 0x59..=0x63 => None,
        // Letters, digits, punctuation.
        0x04..=0x27 | 0x2D..=0x38 | 0x64 => {
            if !with(CTRL) && !with(ALT) {
                Some(Refused::NeedsCtrlOrAlt)
            } else if modifiers == CTRL | ALT {
                Some(Refused::AltGr)
            } else if modifiers == CTRL {
                Some(Refused::UsedByPrograms)
            } else {
                None
            }
        }
        // F1 to F12.
        0x3A..=0x45 => {
            if !with(CTRL) && !with(ALT) {
                Some(Refused::NeedsCtrlOrAlt)
            } else if usage == 0x3D && !with(CTRL) || modifiers == CTRL | SHIFT | ALT {
                // Alt+F4; and the shortcuts a keyboard sends for the user's actions
                // (`onboard_profile::shortcut_of`).
                Some(Refused::UsedByPrograms)
            } else {
                None
            }
        }
        // Insert to the arrows.
        0x49..=0x52 => {
            if !with(CTRL) && !with(ALT) {
                Some(Refused::NeedsCtrlOrAlt)
            } else if modifiers == CTRL {
                Some(Refused::UsedByPrograms)
            } else {
                None
            }
        }
        _ => Some(Refused::NotAShortcut),
    }
}

/// Whether `id` can be the one of a sound.
pub fn is_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A name for the sound of the file `stem`.
pub fn name_from(stem: &str) -> String {
    let words = stem
        .chars()
        .map(|c| if c.is_control() || c == '_' { ' ' } else { c })
        .collect::<String>();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(MAX_NAME).collect();
    let short = short.trim();
    if short.is_empty() {
        "?".to_owned()
    } else {
        short.to_owned()
    }
}

impl Board {
    pub fn path() -> io::Result<PathBuf> {
        Ok(storage::folder()?.join(FILE))
    }

    /// Where the sounds are.
    pub fn folder() -> io::Result<PathBuf> {
        Ok(storage::folder()?.join(FOLDER))
    }

    /// Empty when there is no file yet.
    pub fn load() -> io::Result<Self> {
        match storage::load::<Self>(&Self::path()?, MAX_FILE) {
            Ok(board) => {
                board.check().map_err(io::Error::other)?;
                Ok(board)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        storage::save(&Self::path()?, self)
    }

    fn check(&self) -> Result<(), String> {
        if self.sounds.len() > MAX_SOUNDS {
            return Err(format!("{MAX_SOUNDS} sounds at most"));
        }
        for (index, sound) in self.sounds.iter().enumerate() {
            check_name(&sound.name)?;
            if !is_id(&sound.id) || self.sounds[..index].iter().any(|other| other.id == sound.id) {
                return Err(format!("\"{}\" names no sound, or two", sound.id));
            }
            if sound.volume > MAX_VOLUME {
                return Err(format!("\"{}\" is too loud", sound.name));
            }
        }
        Ok(())
    }

    pub fn sound(&self, id: &str) -> Option<&Kept> {
        self.sounds.iter().find(|sound| sound.id == id)
    }

    /// Adds a sound at the end. One already there stays as it is.
    pub fn add(&mut self, id: &str, name: &str, length_ms: u32) -> Result<(), Refused> {
        if self.sound(id).is_some() {
            return Ok(());
        }
        if self.sounds.len() >= MAX_SOUNDS {
            return Err(Refused::Full);
        }
        self.sounds.push(Kept {
            id: id.to_owned(),
            name: name.to_owned(),
            icon: None,
            length_ms,
            volume: as_added(),
            looped: false,
            shortcut: None,
        });
        Ok(())
    }

    /// Every shortcut, with the sound it plays (`None`: it stops them all).
    pub fn shortcuts(&self) -> impl Iterator<Item = (Trigger, Option<&Kept>)> {
        let sounds = self.sounds.iter();
        sounds
            .filter_map(|sound| Some((sound.shortcut?, Some(sound))))
            .chain(self.stop.map(|stop| (stop, None)))
    }

    /// What `shortcut` plays: `Some(None)` stops everything.
    pub fn pressed(&self, shortcut: Trigger) -> Option<Option<&Kept>> {
        self.shortcuts()
            .find(|(known, _)| *known == shortcut)
            .map(|(_, sound)| sound)
    }

    fn free(&self, shortcut: Option<Trigger>, of: Option<&str>) -> Result<Option<Trigger>, Refused> {
        let Some(shortcut) = shortcut.map(plain) else {
            return Ok(None);
        };
        if let Some(refused) = refused(shortcut) {
            return Err(refused);
        }
        let taken = self
            .shortcuts()
            .any(|(known, sound)| known == shortcut && sound.map(|sound| sound.id.as_str()) != of);
        if taken {
            Err(Refused::TakenByASound)
        } else {
            Ok(Some(shortcut))
        }
    }

    pub fn edit(&mut self, edit: Edit) -> Result<(), Refused> {
        let at = |sound: &str| {
            self.sounds
                .iter()
                .position(|known| known.id == sound)
                .ok_or(Refused::Other)
        };
        match edit {
            Edit::Rename { sound, name } => {
                let (at, name) = (at(&sound)?, name.trim());
                if check_name(name).is_err() || name.chars().count() > MAX_NAME {
                    return Err(Refused::Other);
                }
                self.sounds[at].name = name.to_owned();
            }
            Edit::Icon { sound, icon } => {
                let at = at(&sound)?;
                if !icons::exists(&icon) {
                    return Err(Refused::Other);
                }
                self.sounds[at].icon = Some(icon).filter(|icon| icon != PLAIN_ICON);
            }
            Edit::Volume { sound, percent } => {
                let at = at(&sound)?;
                self.sounds[at].volume = percent.min(MAX_VOLUME);
            }
            Edit::Loop { sound, on } => {
                let at = at(&sound)?;
                self.sounds[at].looped = on;
            }
            Edit::Shortcut { sound, shortcut } => {
                let at = at(&sound)?;
                self.sounds[at].shortcut = self.free(shortcut, Some(&sound))?;
            }
            Edit::Move { sound, to } => {
                let moved = self.sounds.remove(at(&sound)?);
                self.sounds.insert(to.min(self.sounds.len()), moved);
            }
            Edit::Remove { sound } => {
                self.sounds.remove(at(&sound)?);
            }
            Edit::Hear { on } => self.hear = on,
            Edit::HearVolume { percent } => self.hear_volume = percent.min(100),
            Edit::AllVolume { percent } => self.all_volume = percent.min(100),
            Edit::StopShortcut { shortcut } => self.stop = self.free(shortcut, None)?,
            Edit::Unknown => return Err(Refused::Other),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HORN: &str = "0123456789abcdef";
    const LAUGH: &str = "fedcba9876543210";

    fn board() -> Board {
        let mut board = Board::default();
        board.add(HORN, "Horn", 1200).unwrap();
        board.add(LAUGH, "Laugh", 3000).unwrap();
        board
    }

    fn shortcut(sound: &str, usage: u8, modifiers: u8) -> Edit {
        Edit::Shortcut {
            sound: sound.to_owned(),
            shortcut: Some(Trigger { usage, modifiers }),
        }
    }

    #[test]
    fn a_shortcut_leaves_the_other_programs_their_keys() {
        let refused = |usage, modifiers| refused(plain(Trigger { usage, modifiers }));
        // The number pad alone; its 5 and its +.
        assert_eq!((refused(0x5D, 0), refused(0x57, 0)), (None, None));
        // Enter, of the pad or not, and Num Lock.
        assert_eq!(refused(0x58, CTRL), Some(Refused::NotAShortcut));
        assert_eq!(refused(0x28, CTRL), Some(Refused::NotAShortcut));
        assert_eq!(refused(0x53, 0), Some(Refused::NotAShortcut));
        assert_eq!(refused(0x04, 0), Some(Refused::NeedsCtrlOrAlt));
        assert_eq!(refused(0x04, SHIFT), Some(Refused::NeedsCtrlOrAlt));
        assert_eq!(refused(0x06, CTRL), Some(Refused::UsedByPrograms));
        assert_eq!(refused(0x06, CTRL | ALT), Some(Refused::AltGr));
        // The right Alt key and Ctrl.
        assert_eq!(refused(0x06, 0x40 | CTRL), Some(Refused::AltGr));
        assert_eq!((refused(0x06, ALT), refused(0x06, CTRL | SHIFT)), (None, None));
        assert_eq!(refused(0x3D, ALT), Some(Refused::UsedByPrograms));
        assert_eq!((refused(0x3D, CTRL), refused(0x3A, 0x10)), (None, None));
        assert_eq!(refused(0x3A, 0), Some(Refused::NeedsCtrlOrAlt));
        assert_eq!(refused(0x04, WINDOWS | CTRL), Some(Refused::NotAShortcut));
        assert_eq!(refused(0x68, CTRL), Some(Refused::NotAShortcut));
    }

    #[test]
    fn the_shortcuts_of_the_actions_never_play_a_sound() {
        for trigger in Trigger::all() {
            assert!(refused(plain(trigger)).is_some());
            assert!(refused(plain(crate::onboard_profile::shortcut_of(trigger))).is_some());
        }
    }

    #[test]
    fn one_shortcut_does_one_thing() {
        let mut board = board();
        board.edit(shortcut(HORN, 0x59, 0)).unwrap();
        assert_eq!(board.edit(shortcut(LAUGH, 0x59, 0)), Err(Refused::TakenByASound));
        board.edit(shortcut(HORN, 0x59, 0)).unwrap();
        let stop = |usage| Edit::StopShortcut {
            shortcut: Some(Trigger { usage, modifiers: 0 }),
        };
        assert_eq!(board.edit(stop(0x59)), Err(Refused::TakenByASound));
        board.edit(stop(0x62)).unwrap();
        board.edit(stop(0x62)).unwrap();
        assert_eq!(board.edit(shortcut(LAUGH, 0x62, 0)), Err(Refused::TakenByASound));
        let pressed = |usage| board.pressed(Trigger { usage, modifiers: 0 });
        assert_eq!(pressed(0x59).unwrap().unwrap().name, "Horn");
        assert_eq!(pressed(0x62), Some(None));
        assert_eq!(pressed(0x5A), None);
    }

    #[test]
    fn a_sound_has_one_of_the_icons_there_are() {
        assert!(ICONS.iter().all(|icon| icons::exists(icon)));
        let mut board = board();
        let icon = |icon: &str| Edit::Icon {
            sound: HORN.to_owned(),
            icon: icon.to_owned(),
        };
        assert_eq!(board.sounds[0].icon(), PLAIN_ICON);
        board.edit(icon("horn")).unwrap();
        assert_eq!(board.edit(icon("nothing")), Err(Refused::Other));
        assert_eq!(board.sounds[0].icon(), "horn");
        board.edit(icon(PLAIN_ICON)).unwrap();
        assert_eq!(board.sounds[0].icon, None);
        // Written by a later version, perhaps.
        board.sounds[0].icon = Some("nothing".to_owned());
        assert_eq!((board.check(), board.sounds[0].icon()), (Ok(()), PLAIN_ICON));
    }

    #[test]
    fn changes_are_made_or_refused_whole() {
        let mut board = board();
        let sound = || HORN.to_owned();
        board
            .edit(Edit::Rename {
                sound: sound(),
                name: " Air horn ".to_owned(),
            })
            .unwrap();
        board
            .edit(Edit::Volume {
                sound: sound(),
                percent: 255,
            })
            .unwrap();
        board.edit(Edit::Move { sound: sound(), to: 9 }).unwrap();
        let last = board.sounds.last().unwrap();
        assert_eq!((last.name.as_str(), last.volume), ("Air horn", MAX_VOLUME));
        let before = board.clone();
        for edit in [
            Edit::Remove {
                sound: "nothing".to_owned(),
            },
            Edit::Rename {
                sound: sound(),
                name: " ".to_owned(),
            },
            Edit::Unknown,
        ] {
            assert_eq!(board.edit(edit), Err(Refused::Other));
        }
        assert_eq!(board, before);
        board.edit(Edit::Remove { sound: sound() }).unwrap();
        assert_eq!(board.sounds.len(), 1);
    }

    #[test]
    fn the_same_sound_is_there_once_and_there_is_an_end() {
        let mut board = board();
        board.add(HORN, "Again", 1200).unwrap();
        assert_eq!((board.sounds.len(), board.sounds[0].name.as_str()), (2, "Horn"));
        for index in 0..MAX_SOUNDS - 2 {
            board.add(&format!("{index:016x}"), "One", 1).unwrap();
        }
        assert_eq!(board.add("00000000000000ff", "More", 1), Err(Refused::Full));
        board.check().unwrap();
        // It fits in one message of the local channel, with names of the longest.
        board.sounds.iter_mut().for_each(|sound| {
            sound.name = "é".repeat(MAX_NAME);
            sound.shortcut = Some(Trigger {
                usage: 0x59,
                modifiers: 7,
            });
        });
        assert!(serde_json::to_vec(&board).unwrap().len() < 40_000);
    }

    #[test]
    fn a_file_with_nothing_but_sounds_has_the_usual_settings() {
        let board: Board = serde_json::from_str("{}").unwrap();
        assert_eq!(board, Board::default());
        let edit: Edit = serde_json::from_str(r#"{"change":"later"}"#).unwrap();
        assert_eq!(edit, Edit::Unknown);
    }

    #[test]
    fn names_come_from_the_file() {
        assert_eq!(name_from("air_horn__(1)"), "air horn (1)");
        assert_eq!(name_from(""), "?");
        assert_eq!(name_from(&"é".repeat(90)).chars().count(), MAX_NAME);
        assert!(check_name(&name_from("a\nb ")).is_ok());
    }
}
