//! The demo's keyboards: a K70 LUX RGB and an Apex Pro made up from Rigsapp's device base (its keys, their
//! labels and places on the drawing), changed as the service would change the real one, with
//! the same rules as the page shows its changes ahead ([`crate::view::keyboard::apply`]).
//! Nothing is written anywhere; "pending" never shows (the demo has nothing to wait for).

use rigsapp_core::actions::Library;
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::keyboard_setup::{Depth, Part, Setup, Setups, Shortcuts, Touch};
use rigsapp_core::light_show::{Colour, Show};
use rigsapp_core::matches::{Game, Looks};
use rigsapp_core::onboard_profile::{Competition, OnboardContent, OnboardLight};
use rigsapp_devices::kept_macros;
use rigsapp_devices::tuned::KeyTable;
use rigsapp_ipc::protocol::KeyboardAbilities;
use rigsapp_ipc::{
    KeyPlace, KeyboardDetails, KeyboardEdit, KeyboardKey, OnboardDetails, ReplyBody, RequestBody, SetupDetails,
    SetupEdit, SetupGame, StoreResult, StoredSetups,
};

use crate::view::keyboard::apply;
use crate::view::mouse::parse_hex;

/// The made-up keyboard: what it keeps, what is tried in RAM only (if anything), and what
/// "undo" goes back to.
pub struct DemoKeyboard {
    kept: KeyboardDetails,
    trial: Option<KeyboardDetails>,
    mark: Option<KeyboardDetails>,
    /// Its keys and its screen, if it has such ones.
    setups: Option<(KeyTable, Setups)>,
    /// The profiles in its memory: an invented one takes them at once.
    stored: StoredSetups,
    /// The profiles in the memory of one like the miniSTREAK, the one in use, and whether one
    /// was written.
    profiles: Vec<OnboardContent>,
    active: u8,
    written: bool,
}

impl DemoKeyboard {
    /// `id`: its id in the device base.
    pub fn new(id: &str) -> Self {
        let table = DeviceDb::builtin()
            .ok()
            .and_then(|db| db.find_id(id).and_then(KeyTable::of));
        let profiles = if table.as_ref().is_some_and(|table| table.board().has_memory()) {
            5
        } else {
            0
        };
        Self {
            kept: made_up(id, table.is_some()),
            trial: None,
            mark: None,
            setups: table.map(|table| (table, Setups::default())),
            stored: StoredSetups {
                names: (1..=profiles).map(|number| format!("Config {number}")).collect(),
                ..StoredSetups::default()
            },
            profiles: vec![made_up_profile(); 4],
            active: 1,
            written: false,
        }
    }

    /// The profiles in its own memory, answered as the service would.
    pub fn onboard(&mut self, request: &RequestBody) -> ReplyBody {
        let shown = match request {
            RequestBody::Onboard { profile, .. } => profile.unwrap_or(self.active),
            RequestBody::StoreOnboard { profile, .. }
            | RequestBody::RestoreOnboard { profile, .. }
            | RequestBody::ChooseOnboard { profile, .. } => *profile,
            _ => 0,
        };
        let Some(kept) = self.profiles.get_mut(usize::from(shown).wrapping_sub(1)) else {
            return ReplyBody::Error {
                message: "no such profile".to_owned(),
            };
        };
        match request {
            RequestBody::StoreOnboard { content, .. } => (*kept, self.written) = ((**content).clone(), true),
            RequestBody::RestoreOnboard { .. } => *kept = made_up_profile(),
            RequestBody::ChooseOnboard { .. } => self.active = shown,
            _ => {}
        }
        // Every key but Fn: what each types matters little to a demo.
        let keys = self
            .kept
            .keys
            .iter()
            .filter(|key| !["fn", "fnlock"].contains(&key.key.as_str()));
        ReplyBody::Onboard(Box::new(OnboardDetails {
            device: self.kept.device.clone(),
            profile: shown,
            profiles: self.kept.onboard,
            active: self.active,
            content: kept.clone(),
            can_change: keys
                .map(|key| (key.key.clone(), if key.key == "esc" { 0x29 } else { 0 }))
                .collect(),
            restorable: self.written,
            vendor_app: None,
        }))
    }

    /// What its keys and its screen do, answered as the service would.
    pub fn setup(&mut self, request: &RequestBody, library: &Library) -> ReplyBody {
        match self.setup_details(request, library) {
            Ok(details) => ReplyBody::KeyboardSetup(Box::new(details)),
            Err(message) => ReplyBody::Error { message },
        }
    }

    fn setup_details(&mut self, request: &RequestBody, library: &Library) -> Result<SetupDetails, String> {
        let (table, setups) = self.setups.as_mut().ok_or("this keyboard has no such keys")?;
        let mut program = match request {
            RequestBody::KeyboardSetup { program, .. } | RequestBody::EditKeyboardSetup { program, .. } => {
                program.clone()
            }
            _ => None,
        };
        if let RequestBody::EditKeyboardSetup { edit, .. } = request {
            let mut changed = setups.clone();
            match edit {
                SetupEdit::Set { part } => {
                    if let Some(refusal) = table.refuses(part) {
                        return Err(refusal.to_owned());
                    }
                    let setup = changed.setup_mut(program.as_deref()).ok_or("no such game")?;
                    setup.set(part.clone());
                }
                SetupEdit::AddGame { name, program: added } => {
                    changed.add_game(name, added)?;
                    program = Some(added.clone());
                }
                SetupEdit::RemoveGame { program: removed } => {
                    changed.remove_game(removed);
                    program = None;
                }
                SetupEdit::Store { profile, .. } | SetupEdit::RestoreStored { profile } => {
                    let restored = matches!(edit, SetupEdit::RestoreStored { .. });
                    let wanted = match edit {
                        SetupEdit::Store { name, .. } => name.clone(),
                        _ => None,
                    };
                    let game = program.as_deref().and_then(|program| changed.game(program));
                    let slot = usize::from(*profile).wrapping_sub(1);
                    *self.stored.names.get_mut(slot).ok_or("no such profile")? = match game {
                        _ if restored => format!("Config {profile}"),
                        _ if wanted.is_some() => wanted.unwrap_or_default(),
                        Some(game) => game.name.clone(),
                        None => "Rigsapp".to_owned(),
                    };
                    self.stored.restorable = true;
                    self.stored.last = Some(StoreResult {
                        profile: *profile,
                        restored,
                        error: None,
                    });
                }
                SetupEdit::ImportStored { .. } => {
                    let every = Depth {
                        press: 8,
                        rapid: Some(3),
                        ..Depth::default()
                    };
                    let touch = Some(Touch {
                        every,
                        ..Touch::default()
                    });
                    let setup = changed.setup_mut(program.as_deref()).ok_or("no such game")?;
                    setup.set(Part::Touch { touch });
                }
                SetupEdit::ConnectGame { .. } | SetupEdit::Unknown => {
                    return Err("not in the demo".to_owned());
                }
            }
            changed.check(table)?;
            *setups = changed;
        }
        let own = Setup {
            touch: Some(Touch::default()),
            shortcuts: Some(Shortcuts {
                fn_key: Some("fn".to_owned()),
                ..Shortcuts::default()
            }),
            screen: None,
            light: None,
        };
        let (setup, under) = match &program {
            None => (setups.everyday.clone(), own),
            Some(program) => {
                let everyday = setups.everyday.clone();
                let game = setups.game(program).ok_or("no such game")?;
                let under = Setup {
                    touch: everyday.touch.or(own.touch),
                    shortcuts: everyday.shortcuts.or(own.shortcuts),
                    screen: everyday.screen,
                    light: None,
                };
                (game.setup.clone(), under)
            }
        };
        let live = program
            .as_deref()
            .filter(|program| *program == "cs2.exe")
            .map(|_| false);
        let mut stored = self.stored.clone();
        if table.board().has_memory() {
            stored.pc_keys = kept_macros::of(table, &setups.in_front(program.as_deref()), library).0;
        }
        Ok(SetupDetails {
            device: self.kept.device.clone(),
            name: self.kept.name.clone(),
            program,
            setup,
            under,
            depth_keys: table.with_depth(),
            keys: table.all(),
            games: setups
                .games
                .iter()
                .map(|game| SetupGame {
                    name: game.name.clone(),
                    program: game.program.clone(),
                })
                .collect(),
            in_use: None,
            live,
            recent: ["cs2.exe", "RocketLeague.exe", "chrome.exe"]
                .iter()
                .filter(|program| setups.game(program).is_none())
                .map(|program| (*program).to_owned())
                .collect(),
            problem: None,
            stored,
            version: 0,
        })
    }

    /// The keyboard as it shows now: what is tried, else what it keeps.
    pub fn details(&self) -> KeyboardDetails {
        let mut details = self.trial.as_ref().unwrap_or(&self.kept).clone();
        details.trial = self.trial.is_some();
        details.can_undo = self.mark.as_ref().is_some_and(|mark| *mark != self.kept);
        details
    }

    pub fn mark(&mut self) {
        self.mark = Some(self.kept.clone());
    }

    /// What the keyboard keeps back to the mark; a trial ends.
    pub fn undo(&mut self) -> KeyboardDetails {
        if let Some(mark) = &self.mark {
            self.kept.clone_from(mark);
        }
        self.trial = None;
        self.details()
    }

    pub fn edit(&mut self, ram: bool, edit: &KeyboardEdit) -> Result<KeyboardDetails, String> {
        match edit {
            KeyboardEdit::Colour { keys, color } => {
                if parse_hex(color).is_none() {
                    return Err(format!("\"{color}\" is not a colour (RRGGBB)"));
                }
                if let Some(unknown) = keys.iter().find(|id| !self.kept.keys.iter().any(|key| &key.key == *id)) {
                    return Err(format!("this keyboard has no key \"{unknown}\""));
                }
            }
            KeyboardEdit::Brightness { level } if *level > self.kept.max_brightness => {
                return Err(format!("brightness goes from 0 to {}", self.kept.max_brightness));
            }
            KeyboardEdit::Brightness { .. } => {}
            KeyboardEdit::Effect { .. } | KeyboardEdit::Reaction { .. } | KeyboardEdit::Idle { .. } => {
                if !self.kept.effects {
                    return Err("this keyboard shows still colours only".to_owned());
                }
            }
            KeyboardEdit::Match { .. } => {
                if self.kept.matches.is_none() {
                    return Err("this keyboard cannot show a match".to_owned());
                }
                for details in std::iter::once(&mut self.kept).chain(&mut self.trial) {
                    apply(details, edit);
                }
                return Ok(self.details());
            }
            KeyboardEdit::EndTrial => {
                self.trial = None;
                return Ok(self.details());
            }
            KeyboardEdit::OwnLighting if !self.kept.stores => {}
            KeyboardEdit::OwnLighting => return Err("this keyboard stores its colours".to_owned()),
            KeyboardEdit::Unknown => return Err("unknown change".to_owned()),
        }
        if ram {
            apply(self.trial.get_or_insert_with(|| self.kept.clone()), edit);
        } else {
            // A change that is kept ends the trial, as with the service.
            self.trial = None;
            apply(&mut self.kept, edit);
        }
        Ok(self.details())
    }
}

fn made_up_profile() -> OnboardContent {
    OnboardContent {
        light: Some(OnboardLight::default()),
        colours: ["z", "q", "s", "d"]
            .map(|key| (key.to_owned(), Colour([0xFF, 0x59, 0x00])))
            .into(),
        competition: Some(Competition {
            off: ["leftwin".to_owned()].into(),
            colour: Colour([0xFF, 0x59, 0x00]),
            random: false,
            brightness: Some(100),
        }),
        ..OnboardContent::default()
    }
}

/// As the service says them.
fn abilities(spec: Option<&DeviceSpec>) -> KeyboardAbilities {
    let board = spec.and_then(KeyTable::of).map(|table| table.board());
    board.map_or_else(KeyboardAbilities::default, |board| KeyboardAbilities {
        depth: board.has_depths(),
        second: board.has_second(),
        tap: board.has_tap(),
        actions: !board.rebindable().is_empty(),
        screen: board.has_screen(),
        memory: board.has_memory(),
        own_lighting: board.has_own_lighting(),
    })
}

/// A keyboard of the device base, dimly lit, with the movement keys in red.
fn made_up(id: &str, tuned: bool) -> KeyboardDetails {
    let spec = DeviceDb::builtin().ok().and_then(|db| db.find_id(id).cloned());
    let (keys, area) = match &spec {
        Some(spec) => (
            spec.keys
                .iter()
                .map(|key| KeyboardKey {
                    key: key.id.clone(),
                    name: key.name.clone(),
                    fr: key.fr.clone(),
                    label: key.label().to_owned(),
                    group: key.group.clone(),
                    place: key.at.as_ref().map(|at| KeyPlace {
                        x: at.x,
                        y: at.y,
                        w: at.w,
                        h: at.h,
                    }),
                    color: match key.id.as_str() {
                        "z" | "q" | "s" | "d" => "FF0000",
                        _ if key.group.as_deref() == Some("function") => "0060FF",
                        _ => "303030",
                    }
                    .to_owned(),
                })
                .collect(),
            spec.key_area(),
        ),
        None => (Vec::new(), None),
    };
    KeyboardDetails {
        device: id.to_owned(),
        name: spec.as_ref().map_or_else(|| id.to_owned(), |spec| spec.name.clone()),
        firmware: match id {
            "k70" => "3.08",
            "apex" => "1.19.7",
            _ => "1.0.5",
        }
        .to_owned(),
        width: area.map(|(width, _)| width),
        height: area.map(|(_, height)| height),
        keys,
        // The others store none of Rigsapp's.
        stores: id == "k70",
        own_lighting: false,
        tuned,
        can: abilities(spec.as_ref()),
        untested: spec.is_some_and(|spec| spec.untested),
        onboard: if id == "ministreak" { 4 } else { 0 },
        brightness: Some(3),
        max_brightness: 3,
        profile: Some("jeu".to_owned()),
        trial: false,
        pending: false,
        can_undo: false,
        not_written: None,
        vendor_app: None,
        // The K70 takes too long to show a picture.
        effects: id != "k70",
        plays_alone: id == "ministreak",
        matches: (id != "k70").then(Looks::default),
        // The Apex shows every game; the others, how the page says that one is not on this PC.
        missing_games: if id == "apex" { Vec::new() } else { vec![Game::Dota] },
        show: Show::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colour(keys: &[&str], color: &str) -> KeyboardEdit {
        KeyboardEdit::Colour {
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            color: color.to_owned(),
        }
    }

    fn colour_of<'a>(details: &'a KeyboardDetails, key: &str) -> &'a str {
        &details.keys.iter().find(|k| k.key == key).expect("the key").color
    }

    #[test]
    fn is_the_keyboard_of_the_device_base() {
        let details = DemoKeyboard::new("k70").details();
        assert_eq!(details.keys.len(), 113);
        assert!(details.width.is_some_and(|width| width > 20.0));
        assert!(details.keys.iter().filter(|key| key.place.is_some()).count() > 100);
        assert_eq!(colour_of(&details, "z"), "FF0000");
    }

    #[test]
    fn keeps_changes_tries_others_and_undoes() {
        let mut keyboard = DemoKeyboard::new("k70");
        keyboard.mark();
        let kept = keyboard.edit(false, &colour(&["a", "e"], "00FF00")).unwrap();
        assert_eq!(colour_of(&kept, "a"), "00FF00");
        assert!(kept.can_undo && !kept.trial && !kept.pending);

        // Tried in RAM only: shown, never kept.
        let tried = keyboard.edit(true, &colour(&["a"], "0000FF")).unwrap();
        assert_eq!(colour_of(&tried, "a"), "0000FF");
        assert!(tried.trial);
        let tried = keyboard.edit(true, &KeyboardEdit::Brightness { level: 1 }).unwrap();
        assert_eq!((tried.brightness, colour_of(&tried, "a")), (Some(1), "0000FF"));
        let ended = keyboard.edit(true, &KeyboardEdit::EndTrial).unwrap();
        assert_eq!((ended.brightness, colour_of(&ended, "a")), (Some(3), "00FF00"));
        assert!(!ended.trial);

        assert!(keyboard.edit(false, &colour(&["nope"], "00FF00")).is_err());
        assert!(keyboard.edit(false, &colour(&["a"], "green")).is_err());
        assert!(keyboard.edit(false, &KeyboardEdit::Brightness { level: 4 }).is_err());

        let undone = keyboard.undo();
        assert_eq!(colour_of(&undone, "a"), "303030");
        assert!(!undone.can_undo);
    }
}
