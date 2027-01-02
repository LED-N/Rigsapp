//! Settings given to a friend in a file, and a friend's (`rigsapp_devices::shared`): what is in
//! the file, chosen one by one, then written, or added to the user's.
//!
//! A thread of its own does everything: it reads the user's files and asks the service with its
//! own connection. In the demo, a made-up PC takes a made-up friend's file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use rigsapp_audio::calibration;
use rigsapp_audio::preset::{self, Preset};
use rigsapp_core::actions::{Action, Library};
use rigsapp_core::device_db::DeviceDb;
use rigsapp_core::keyboard_setup::{Depth, Part, Setup, Setups, Touch};
use rigsapp_core::macros::{Macro, Step};
use rigsapp_core::{gamepad, light_show, log, storage};
use rigsapp_devices::profiles::{self, DeviceSettings, MicrophoneSettings, Profile};
use rigsapp_devices::shared::{self, Examined, Fate, Here, Host, Kept, Keyboard, Note, Piece, Plan, Refused, Voice};
use rigsapp_ipc::{
    Client, KeyboardDetails, LibraryEdit, MouseDetails, ReplyBody, RequestBody, SetupDetails, SetupEdit,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::keys::KeyNames;
use crate::{AppWindow, Command, Share, ShareKey, ShareRow, ShareText, share_art, view, with_controller};

/// A device answers the service in a second or so; one that sleeps, never.
const PATIENCE: Duration = Duration::from_secs(20);
/// What was received last, and what was there before.
const RECEIVED: &str = "received.json";
const MAX_RECEIVED: u64 = 16 * 1024 * 1024;
/// Keys and buttons of a macro shown, at most.
const SHOWN_PRESSES: usize = 40;

enum Request {
    /// The page was opened: whether something can be put back.
    Open,
    /// Everything, or this profile alone to begin with.
    Send(Option<String>),
    Receive,
    Toggle(usize, bool),
    Accept,
    Close,
    Undo,
}

/// Where the settings are.
enum Pc {
    Real(Box<Service>),
    Demo(Box<Here>),
}

/// The user's files, and the service.
struct Service {
    client: Client,
}

impl Service {
    fn connect() -> Result<Self, &'static str> {
        Client::connect(&crate::service::client_name())
            .map(|client| Self { client })
            .map_err(|error| {
                log::line(format_args!("Sharing settings: {error}"));
                "service"
            })
    }

    fn ask(&mut self, body: RequestBody) -> Result<ReplyBody, String> {
        match self.client.request_waiting(body, PATIENCE) {
            Ok(ReplyBody::Error { message }) => Err(message),
            Ok(reply) => Ok(reply),
            Err(error) => Err(error.to_string()),
        }
    }

    /// The ids of the keyboards, or the mice, of the device base plugged in.
    fn devices(&mut self, kind: &str) -> Vec<(String, String)> {
        let Ok(ReplyBody::State(state)) = self.ask(RequestBody::State) else {
            return Vec::new();
        };
        let devices = state.devices.into_iter().filter(|device| device.kind == kind);
        devices.map(|device| (device.id, device.name)).collect()
    }

    fn keyboard_setup(&mut self, device: &str, program: Option<String>) -> Result<SetupDetails, String> {
        let device = device.to_owned();
        match self.ask(RequestBody::KeyboardSetup { device, program })? {
            ReplyBody::KeyboardSetup(details) => Ok(*details),
            other => Err(format!("unexpected reply: {other:?}")),
        }
    }

    fn setups(&mut self, device: &str) -> Option<Setups> {
        let details = self.keyboard_setup(device, None).ok()?;
        let mut setups = Setups {
            everyday: details.setup,
            ..Setups::default()
        };
        for game in details.games {
            setups.add_game(&game.name, &game.program).ok()?;
            let setup = self.keyboard_setup(device, Some(game.program.clone())).ok()?.setup;
            *setups.setup_mut(Some(&game.program))? = setup;
        }
        Some(setups)
    }

    /// `lights`: what each keyboard shows too, which takes asking it.
    fn read(&mut self, lights: bool) -> Result<Here, String> {
        let text = |error: rigsapp_devices::Error| error.to_string();
        let profiles = profiles::list().map_err(text)?;
        let folder = preset::user_preset_dir();
        let voices = preset::list_presets(folder.as_deref()).map_err(|error| error.to_string())?;
        let controllers = match self.ask(RequestBody::Gamepads) {
            Ok(ReplyBody::Gamepads { settings, .. }) => Some(*settings),
            _ => None,
        };
        let keyboards = self.devices("keyboard");
        Ok(Here {
            profiles: profiles
                .into_iter()
                .map(|listed| (listed.name, listed.profile.ok()))
                .collect(),
            voices: voices
                .into_iter()
                .map(|source| Voice {
                    own: !source.is_builtin(),
                    preset: source.load(48_000.0).ok(),
                    name: source.name,
                })
                .collect(),
            library: Library::load().map_err(|error| error.to_string())?,
            controllers,
            keyboards: keyboards
                .into_iter()
                .map(|(id, name)| Keyboard {
                    light: lights.then(|| self.light(&id)).flatten(),
                    setups: self.setups(&id),
                    id,
                    name,
                })
                .collect(),
            made_voice: String::new(),
        })
    }

    fn light(&mut self, id: &str) -> Option<DeviceSettings> {
        match self.ask(RequestBody::Keyboard { device: id.to_owned() }) {
            Ok(ReplyBody::Keyboard(details)) => light_of(&details),
            _ => None,
        }
    }

    /// The mice's sensitivities, to be copied by hand.
    fn mice(&mut self) -> Vec<Piece> {
        let mice = self.devices("mouse");
        mice.into_iter()
            .filter_map(
                |(device, _)| match self.ask(RequestBody::Mouse { device, profile: None }) {
                    Ok(ReplyBody::Mouse(details)) => mouse_of(&details),
                    _ => None,
                },
            )
            .collect()
    }

    fn edit_library(&mut self, edit: LibraryEdit) -> Result<(), String> {
        self.ask(RequestBody::EditLibrary { edit }).map(|_| ())
    }

    fn edit_setup(&mut self, keyboard: &str, program: Option<&str>, edit: SetupEdit) -> Result<(), String> {
        let request = RequestBody::EditKeyboardSetup {
            device: keyboard.to_owned(),
            program: program.map(str::to_owned),
            over: None,
            edit,
        };
        self.ask(request).map(|_| ())
    }
}

/// What a keyboard shows, unless it is its own lighting or that of the active profile, which is
/// given with the profile.
fn light_of(details: &KeyboardDetails) -> Option<DeviceSettings> {
    if details.own_lighting || details.trial || details.profile.is_some() {
        return None;
    }
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for key in &details.keys {
        match groups.iter_mut().find(|(colour, _)| *colour == key.color) {
            Some((_, keys)) => keys.push(&key.key),
            None => groups.push((&key.color, vec![&key.key])),
        }
    }
    groups.sort_by_key(|(_, keys)| std::cmp::Reverse(keys.len()));
    let dark = groups.iter().all(|(colour, _)| *colour == "000000");
    // A clip is a file of this PC: it stays here.
    let effects = details.show.without_clips();
    if dark && effects.is_empty() {
        return None;
    }
    // The most common colour is every key's: another keyboard has other keys.
    let colours = groups.into_iter().enumerate().map(|(at, (colour, keys))| {
        let keys = if at == 0 { "all".to_owned() } else { keys.join(",") };
        (keys, colour.to_owned())
    });
    Some(DeviceSettings {
        onboard: None,
        brightness: details.brightness,
        colours: colours.collect(),
        effects,
    })
}

fn mouse_of(details: &MouseDetails) -> Option<Piece> {
    let dpi: Vec<u16> = details.dpi_slots.iter().flatten().copied().collect();
    let rate_hz = match &details.tuning {
        Some(tuning) => Some(u32::from(tuning.report_rate_hz)),
        None => 1000u32.checked_div(u32::from(details.report_interval_ms)),
    };
    (!dpi.is_empty()).then(|| Piece::Mouse {
        model: details.name.clone(),
        dpi,
        rate_hz: rate_hz.filter(|&rate| rate > 0),
    })
}

impl Host for Service {
    fn here(&mut self) -> Result<Here, String> {
        self.read(false)
    }

    fn add_voice(&mut self, name: &str, preset: &Preset) -> Result<(), String> {
        let folder = preset::user_preset_dir().ok_or("no presets folder")?;
        preset::create_preset(name, preset, &folder)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn remove_voice(&mut self, name: &str) -> Result<(), String> {
        // The service: a microphone may speak with it.
        self.ask(RequestBody::DeletePreset { name: name.to_owned() })
            .map(|_| ())
    }

    fn add_profile(&mut self, name: &str, profile: &Profile) -> Result<(), String> {
        profiles::create(name, profile)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn remove_profile(&mut self, name: &str) -> Result<(), String> {
        profiles::delete(name).map(|_| ()).map_err(|error| error.to_string())
    }

    fn add_macro(&mut self, one: &Macro) -> Result<(), String> {
        self.edit_library(LibraryEdit::SetMacro { one: one.clone() })
    }

    fn remove_macro(&mut self, name: &str) -> Result<(), String> {
        self.edit_library(LibraryEdit::RemoveMacro { name: name.to_owned() })
    }

    fn add_action(&mut self, name: &str, action: &Action) -> Result<(), String> {
        self.edit_library(LibraryEdit::SetAction {
            name: name.to_owned(),
            action: action.clone(),
        })
    }

    fn remove_action(&mut self, name: &str) -> Result<(), String> {
        self.edit_library(LibraryEdit::RemoveAction { name: name.to_owned() })
    }

    fn set_controllers(&mut self, settings: &gamepad::Settings) -> Result<(), String> {
        let ReplyBody::Gamepads { status, .. } = self.ask(RequestBody::Gamepads)? else {
            return Err("unexpected reply".to_owned());
        };
        self.ask(RequestBody::SetGamepads {
            expected_revision: status.revision,
            settings: Box::new(settings.clone()),
        })
        .map(|_| ())
    }

    fn add_game(&mut self, keyboard: &str, name: &str, program: &str) -> Result<(), String> {
        let (name, program) = (name.to_owned(), program.to_owned());
        self.edit_setup(keyboard, None, SetupEdit::AddGame { name, program })
    }

    fn remove_game(&mut self, keyboard: &str, program: &str) -> Result<(), String> {
        let program = program.to_owned();
        self.edit_setup(keyboard, None, SetupEdit::RemoveGame { program })
    }

    fn set_part(&mut self, keyboard: &str, program: Option<&str>, part: Part) -> Result<(), String> {
        self.edit_setup(keyboard, program, SetupEdit::Set { part })
    }
}

impl Pc {
    fn read(&mut self, lights: bool) -> Result<Here, &'static str> {
        match self {
            Self::Real(service) => service.read(lights).map_err(|error| {
                log::line(format_args!("Sharing settings: {error}"));
                "service"
            }),
            Self::Demo(here) => Ok((**here).clone()),
        }
    }
}

/// The settings on screen, to choose.
enum Sheet {
    Send {
        pieces: Vec<Piece>,
        kept: Vec<Kept>,
    },
    Receive {
        pieces: Vec<Piece>,
        examined: Vec<Examined>,
        file: String,
        ignored: usize,
    },
}

/// What a request did, for the page: a code, how many, and names.
#[derive(Default)]
struct Outcome {
    issue: &'static str,
    done: &'static str,
    count: usize,
    failed: Vec<String>,
    /// The user's settings are no longer what the window shows.
    changed: bool,
    /// The profile to use again: the one in use was among those that went away.
    apply: Option<String>,
}

impl Outcome {
    fn issue(issue: &'static str) -> Self {
        Self {
            issue,
            ..Self::default()
        }
    }
}

struct Worker {
    db: DeviceDb,
    /// The demo's PC, and what it received.
    demo: Option<(Here, Plan)>,
    /// See [`Here::made_voice`].
    made_voice: String,
    sheet: Option<Sheet>,
    chosen: BTreeSet<usize>,
}

impl Worker {
    fn pc(&self) -> Result<Pc, &'static str> {
        match &self.demo {
            Some((here, _)) => Ok(Pc::Demo(Box::new(here.clone()))),
            None => Service::connect().map(|service| Pc::Real(Box::new(service))),
        }
    }

    /// What was received last.
    fn received(&self) -> Plan {
        match &self.demo {
            Some((_, plan)) => plan.clone(),
            None => received_path()
                .map(|path| storage::load_mended(&path, MAX_RECEIVED))
                .unwrap_or_default(),
        }
    }

    fn keep(&mut self, plan: &Plan) -> Result<(), &'static str> {
        if let Some((_, kept)) = &mut self.demo {
            kept.clone_from(plan);
            return Ok(());
        }
        let path = received_path().ok_or("keep")?;
        let kept = if plan.is_empty() {
            std::fs::remove_file(&path)
        } else {
            storage::save(&path, plan)
        };
        kept.map_err(|error| {
            log::line(format_args!("Sharing settings: {}: {error}", path.display()));
            "keep"
        })
    }

    fn act(&mut self, request: Request) -> Outcome {
        let done = match request {
            Request::Open => Ok(Outcome::default()),
            Request::Send(profile) => self.send(profile.as_deref()),
            Request::Receive => self.receive(),
            Request::Toggle(piece, on) => {
                self.toggle(piece, on);
                Ok(Outcome::default())
            }
            Request::Accept => match self.sheet {
                Some(Sheet::Send { .. }) => self.write(),
                Some(Sheet::Receive { .. }) => self.take(),
                None => Ok(Outcome::default()),
            },
            Request::Close => {
                self.sheet = None;
                Ok(Outcome::default())
            }
            Request::Undo => self.undo(),
        };
        done.unwrap_or_else(Outcome::issue)
    }

    fn send(&mut self, profile: Option<&str>) -> Result<Outcome, &'static str> {
        let mut pc = self.pc()?;
        let here = pc.read(true)?;
        let mice = match &mut pc {
            Pc::Real(service) => service.mice(),
            Pc::Demo(_) => vec![demo_mouse()],
        };
        let (pieces, kept) = shared::offered(&here, &self.db, mice);
        if pieces.is_empty() {
            return Err("nothing-here");
        }
        // Not what may hold a password, nor what needs it.
        self.chosen = BTreeSet::new();
        let all: Vec<&Piece> = pieces.iter().collect();
        let plain = |at: usize| !all[at].is_delicate();
        let only = profile.and_then(|wanted| {
            (all.iter()).position(|piece| matches!(piece, Piece::Profile { name, .. } if name == wanted))
        });
        if let Some(at) = only {
            shared::choose(&all, |_| true, &mut self.chosen, at, true);
            self.sheet = Some(Sheet::Send { pieces, kept });
            return Ok(Outcome::default());
        }
        for at in (0..all.len()).filter(|&at| plain(at)) {
            shared::choose(&all, |_| true, &mut self.chosen, at, true);
        }
        for at in (0..all.len()).filter(|&at| !plain(at)) {
            shared::choose(&all, |_| true, &mut self.chosen, at, false);
        }
        self.sheet = Some(Sheet::Send { pieces, kept });
        Ok(Outcome::default())
    }

    fn receive(&mut self) -> Result<Outcome, &'static str> {
        let (bytes, file) = if self.demo.is_some() {
            (demo_file(&self.db), "Zoé.rigsapp".to_owned())
        } else {
            let Some(path) = crate::setup_page::choose_settings() else {
                return Ok(Outcome::default());
            };
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            (read_file(&path)?, name)
        };
        let received = shared::read(&bytes).map_err(|why| match why {
            shared::Unreadable::TooLarge => "too-large",
            shared::Unreadable::Other => "other",
            shared::Unreadable::Newer => "newer",
        })?;
        let here = self.pc()?.read(false)?;
        let examined = self.examine(received.pieces.clone(), here);
        self.chosen = shared::suggested(&examined);
        self.sheet = Some(Sheet::Receive {
            pieces: received.pieces,
            examined,
            file,
            ignored: received.ignored,
        });
        Ok(Outcome::default())
    }

    fn examine(&self, pieces: Vec<Piece>, here: Here) -> Vec<Examined> {
        let here = Here {
            made_voice: self.made_voice.clone(),
            ..here
        };
        shared::examine(pieces, &here, &self.db)
    }

    fn toggle(&mut self, piece: usize, on: bool) {
        match &self.sheet {
            Some(Sheet::Send { pieces, .. }) => {
                let pieces: Vec<&Piece> = pieces.iter().collect();
                shared::choose(&pieces, |_| true, &mut self.chosen, piece, on);
            }
            Some(Sheet::Receive { examined, .. }) => {
                let pieces: Vec<&Piece> = examined.iter().map(|one| &one.piece).collect();
                let can = |at: usize| examined[at].can_be_taken();
                shared::choose(&pieces, can, &mut self.chosen, piece, on);
            }
            None => {}
        }
    }

    fn write(&mut self) -> Result<Outcome, &'static str> {
        let Some(Sheet::Send { pieces, .. }) = &self.sheet else {
            return Ok(Outcome::default());
        };
        let given: Vec<&Piece> = self.chosen.iter().filter_map(|&at| pieces.get(at)).collect();
        let count = given.len();
        let bytes = shared::write(given).map_err(|_| "write")?;
        if self.demo.is_none() {
            let Some(path) = crate::setup_page::save_settings(&format!("Rigsapp.{}", shared::EXTENSION)) else {
                return Ok(Outcome::default());
            };
            storage::atomic(&path, &bytes).map_err(|error| {
                log::line(format_args!("The settings to give were not saved: {error}"));
                "write"
            })?;
        }
        log::line(format_args!("{count} settings written in a file to give."));
        self.sheet = None;
        Ok(Outcome {
            done: "written",
            count,
            ..Outcome::default()
        })
    }

    fn take(&mut self) -> Result<Outcome, &'static str> {
        let Some(Sheet::Receive { pieces, examined, .. }) = &self.sheet else {
            return Ok(Outcome::default());
        };
        let mut pc = self.pc()?;
        let here = pc.read(false)?;
        // The user, or a game, may have changed something since the list was made.
        let now = self.examine(pieces.clone(), here.clone());
        if now != *examined {
            self.chosen.retain(|&at| now[at].can_be_taken());
            if let Some(Sheet::Receive { examined, .. }) = &mut self.sheet {
                *examined = now;
            }
            return Err("changed");
        }
        let active = profiles::active().ok().flatten().filter(|_| self.demo.is_none());
        let mut plan = shared::plan(&now, &self.chosen, &here, active);
        let before = self.received();
        // Before the first change: it can be undone even if this stops half way.
        self.keep(&plan)?;
        let failed = match &mut pc {
            Pc::Real(service) => plan.take(service.as_mut()),
            Pc::Demo(here) => plan.take(here.as_mut()),
        };
        // Nothing came in: what was received before can still be put back.
        self.settle(pc, if plan.is_empty() { &before } else { &plan });
        self.sheet = None;
        log::line(format_args!("{} settings received were added.", plan.len()));
        Ok(Outcome {
            done: "taken",
            count: plan.len(),
            failed: names(failed),
            changed: true,
            ..Outcome::default()
        })
    }

    fn undo(&mut self) -> Result<Outcome, &'static str> {
        let mut plan = self.received();
        let mut pc = self.pc()?;
        let in_use = profiles::active().ok().flatten().filter(|_| self.demo.is_none());
        let used = in_use.is_some_and(|name| plan.brought(&name));
        let apply = plan.active.clone().filter(|_| used);
        let (left, failed) = match &mut pc {
            Pc::Real(service) => plan.undo(service.as_mut()),
            Pc::Demo(here) => plan.undo(here.as_mut()),
        };
        self.settle(pc, &plan);
        log::line(format_args!(
            "The settings received last were taken off ({} left as they are, {} failed).",
            left.len(),
            failed.len()
        ));
        // It may be one of those the user changed, and is still there.
        let gone = || profiles::active().ok().flatten().is_none();
        Ok(Outcome {
            done: "undone",
            failed: left.into_iter().chain(names(failed)).collect(),
            changed: true,
            apply: apply.filter(|_| gone()),
            ..Outcome::default()
        })
    }

    /// Keeps what is left to undo, and in the demo, the PC as it is now.
    fn settle(&mut self, pc: Pc, plan: &Plan) {
        if let (Pc::Demo(now), Some((here, _))) = (pc, &mut self.demo) {
            *here = *now;
        }
        // Said in the log; what was kept before the change undoes the same things.
        let _ = self.keep(plan);
    }
}

/// What could not be done, in the log, and its names for the page.
fn names(failed: Vec<(String, String)>) -> Vec<String> {
    for (name, error) in &failed {
        log::line(format_args!("Sharing settings: \"{name}\": {error}"));
    }
    failed.into_iter().map(|(name, _)| name).collect()
}

fn received_path() -> Option<PathBuf> {
    storage::folder().ok().map(|folder| folder.join(RECEIVED))
}

/// Never more of the file than is needed to see that it is too large.
fn read_file(path: &std::path::Path) -> Result<Vec<u8>, &'static str> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(shared::MAX_FILE as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| {
            log::line(format_args!("A friend's settings could not be read: {error}"));
            "unreadable"
        })?;
    Ok(bytes)
}

/// The group a piece is shown in, in the order of the page.
fn group(piece: &Piece) -> (u8, &'static str) {
    match piece {
        Piece::Profile { .. } => (0, "profiles"),
        Piece::Lights { .. } | Piece::Keyboard { .. } | Piece::KeyboardGame { .. } => (1, "keyboard"),
        Piece::Controller { .. } | Piece::ControllerGame { .. } => (2, "controllers"),
        Piece::Voice { .. } => (3, "voices"),
        Piece::Mouse { .. } => (4, "mouse"),
        Piece::Action { .. } => (5, "actions"),
        Piece::Macro { .. } => (6, "macros"),
    }
}

/// Writes the rows, in the user's language.
struct Words<'a> {
    text: ShareText<'a>,
    keys: KeyNames,
    db: &'a DeviceDb,
}

impl Words<'_> {
    fn detail(&self, kind: &str, name: &str) -> String {
        self.text.invoke_detail(kind.into(), name.into()).to_string()
    }

    fn title(&self, piece: &Piece) -> SharedString {
        let (kind, name) = match piece {
            Piece::Profile { name, .. } | Piece::Action { name, .. } => ("", name.clone()),
            Piece::Voice { name, .. } => return self.voice(name),
            Piece::Lights { .. } => ("lights", String::new()),
            Piece::Macro { one } => ("", one.name.clone()),
            Piece::Controller { .. } => ("controller", String::new()),
            Piece::ControllerGame { game, title, .. } => {
                let title = title.clone().unwrap_or_else(|| view::setup::game_name(game));
                ("controller-game", title)
            }
            Piece::Keyboard { part, .. } => match part {
                Part::Touch { .. } => ("touch", String::new()),
                Part::Shortcuts { .. } => ("shortcuts", String::new()),
                Part::Screen { .. } | Part::Light { .. } => ("screen", String::new()),
            },
            Piece::KeyboardGame { name, .. } => ("keyboard-game", name.clone()),
            Piece::Mouse { model, .. } => ("", model.clone()),
        };
        self.text.invoke_title(kind.into(), name.into())
    }

    fn voice(&self, name: &str) -> SharedString {
        if name.starts_with(calibration::NAME_PREFIX) {
            return self.text.get_made_for_you();
        }
        self.text.invoke_voice(name.into())
    }

    /// What a piece does, line by line: all of it for what acts in the user's place.
    fn lines(&self, piece: &Piece) -> Vec<String> {
        match piece {
            Piece::Profile { profile, .. } => {
                let keyboards = profile.devices.keys().map(|id| {
                    let name = self.db.find_id(id).map_or(id.as_str(), |spec| spec.name.as_str());
                    self.detail("lights", name)
                });
                let mut lines: Vec<String> = keyboards.collect();
                if let Some(voice) = &profile.microphone {
                    lines.push(self.detail("voice", &self.voice(&voice.preset)));
                }
                if !profile.programs.is_empty() {
                    let games: Vec<String> = profile.programs.iter().map(|p| view::setup::game_name(p)).collect();
                    lines.push(self.detail("games", &games.join(", ")));
                }
                if profile.windows.is_some() {
                    lines.push(self.detail("windows", ""));
                }
                lines
            }
            Piece::Keyboard {
                model,
                part: Part::Touch { touch: Some(touch) },
                ..
            } => vec![model.clone(), self.depths(touch)],
            Piece::Lights { model, .. } | Piece::Keyboard { model, .. } => vec![model.clone()],
            Piece::KeyboardGame { model, setup, .. } => {
                let parts = [
                    (setup.touch.is_some(), "touch"),
                    (setup.shortcuts.is_some(), "shortcuts"),
                    (setup.screen.is_some(), "screen"),
                    (setup.light.is_some(), "lights"),
                ];
                let parts = parts.iter().filter(|(set, _)| *set);
                let parts: Vec<String> = parts
                    .map(|(_, kind)| self.text.invoke_title((*kind).into(), "".into()).to_string())
                    .collect();
                let depths = setup.touch.as_ref().map(|touch| self.depths(touch));
                [model.clone(), parts.join(", ")].into_iter().chain(depths).collect()
            }
            Piece::Voice { .. } | Piece::Controller { .. } | Piece::ControllerGame { .. } => Vec::new(),
            Piece::Mouse { dpi, rate_hz, .. } => {
                let dpi: Vec<String> = dpi.iter().map(u16::to_string).collect();
                let mut lines = vec![self.detail("dpi", &dpi.join(", "))];
                lines.extend(rate_hz.map(|rate| self.detail("rate", &rate.to_string())));
                lines
            }
            Piece::Action { action, .. } => vec![match action {
                Action::Open { target, .. } => self.detail("opens", target),
                // On one line: nothing in it can pass for the application's own words.
                Action::Text { text } => self.detail("types", &text.replace('\n', " ↵ ").replace('\t', " ⇥ ")),
                Action::PlayMacro { name } => self.detail("plays", name),
                Action::ApplyProfile { name } => self.detail("applies", name),
                Action::ToggleMicrophone => self.detail("mutes", ""),
                Action::ChangeVoice { .. } => self.detail("changes-voice", ""),
                Action::PlaySound { .. } => self.detail("plays-sound", ""),
                Action::StopSounds => self.detail("stops-sounds", ""),
            }],
            Piece::Macro { .. } => Vec::new(),
        }
    }

    fn depths(&self, touch: &Touch) -> String {
        let every = self.text.invoke_depth(f32::from(touch.every.press) / 10.0);
        if touch.keys.is_empty() {
            return every.into();
        }
        format!("{every}, {}", self.text.invoke_other_depths(count(touch.keys.len())))
    }

    /// The keys and buttons of a macro, in order: a "+" goes before those pressed while another
    /// one is held.
    fn presses(&self, one: &Macro) -> Vec<ShareKey> {
        let press = |kind: &str, code: i32| self.text.invoke_press(kind.into(), code);
        let mut keys = Vec::new();
        let (mut held, mut count) = (0usize, 0);
        for step in one.steps.iter().chain(&one.release) {
            let (name, holds) = match *step {
                Step::Key { usage, down: true } => (self.keys.name(usage).into(), true),
                Step::Button { button, down: true } => {
                    // The page's own list has one bit for each button.
                    (press("button", 1 << button.saturating_sub(1).min(15)), true)
                }
                Step::Media { usage, down: true } => (press("media", usage.into()), true),
                Step::Wheel { by } => (press(if by > 0 { "up" } else { "down" }, 0), false),
                Step::Wait { .. } => continue,
                _ => {
                    held = held.saturating_sub(1);
                    continue;
                }
            };
            count += 1;
            if count <= SHOWN_PRESSES {
                keys.push(ShareKey { name, joined: held > 0 });
            }
            held += usize::from(holds);
        }
        if count > SHOWN_PRESSES {
            let more = i32::try_from(count - SHOWN_PRESSES).unwrap_or(i32::MAX);
            keys.push(ShareKey {
                name: self.text.invoke_more(more),
                joined: false,
            });
        }
        keys
    }

    fn note(&self, note: &Note) -> String {
        let count = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
        let (kind, name, count) = match note {
            Note::Renamed(from) => ("renamed", from.clone(), 0),
            Note::OtherKeyboard { made_for, .. } => ("made-for", made_for.clone(), 0),
            Note::NotPlugged => ("not-plugged", String::new(), 0),
            Note::NoEffects => ("no-effects", String::new(), 0),
            Note::Left(n) => ("left", String::new(), count(*n)),
            Note::GameTaken(program) => ("game-taken", view::setup::game_name(program), 0),
            Note::NoVoice => ("no-voice", String::new(), 0),
            Note::WindowsKey => ("windows-key", String::new(), 0),
        };
        self.text.invoke_note(kind.into(), name.into(), count).to_string()
    }

    fn rows(&self, sheet: &Sheet, chosen: &BTreeSet<usize>, window: &AppWindow) -> Vec<ShareRow> {
        let (pieces, examined): (Vec<&Piece>, Option<&[Examined]>) = match sheet {
            Sheet::Send { pieces, .. } => (pieces.iter().collect(), None),
            Sheet::Receive { examined, .. } => (examined.iter().map(|one| &one.piece).collect(), Some(examined)),
        };
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.sort_by_key(|&at| group(pieces[at]).0);
        let row = |at: usize| {
            let piece = pieces[at];
            let mut notes = Vec::new();
            let mut state = SharedString::new();
            if let Some(one) = examined.map(|examined| &examined[at]) {
                if one.fate == Fate::Replaces {
                    notes.push(self.text.invoke_note("replaces".into(), "".into(), 0).into());
                }
                if one.fate == Fate::Shown {
                    notes.push(self.detail("by-hand", ""));
                }
                notes.extend(one.notes.iter().map(|note| self.note(note)));
                state = self.text.invoke_state(why(one.fate).into());
            }
            let keys = match piece {
                Piece::Macro { one } => self.presses(one),
                _ => Vec::new(),
            };
            let art = share_art::of(piece, self.db, window);
            ShareRow {
                id: i32::try_from(at).unwrap_or(-1),
                group: self.text.invoke_group(group(piece).1.into()),
                title: self.title(piece),
                detail: self.lines(piece).join("\n").into(),
                note: notes.join("\n").into(),
                acts: acts(piece).into(),
                keys: ModelRc::new(VecModel::from(keys)),
                can: examined.is_none_or(|examined| examined[at].can_be_taken()),
                chosen: chosen.contains(&at),
                state,
                art: art.kind.into(),
                drawing: art.drawing,
                caps: art.keys,
                columns: art.columns,
                rows: art.rows,
                screen: art.screen,
                depth: art.depth,
                glow: art.glow,
                lead: false,
            }
        };
        order.into_iter().map(row).collect()
    }
}

/// What it does in the user's place; empty: it is a setting.
fn acts(piece: &Piece) -> &'static str {
    match piece {
        Piece::Macro { .. } => "macro",
        Piece::Action { action, .. } => match action {
            Action::Open { .. } => "opens",
            Action::Text { .. } => "types",
            Action::PlayMacro { .. } => "macro",
            Action::ApplyProfile { .. } => "applies",
            Action::ToggleMicrophone | Action::ChangeVoice { .. } | Action::PlaySound { .. } | Action::StopSounds => {
                "voice"
            }
        },
        _ => "",
    }
}

/// Why a piece cannot be chosen.
fn why(fate: Fate) -> &'static str {
    match fate {
        Fate::New | Fate::Replaces => "",
        Fate::Same => "same",
        Fate::Shown => "shown",
        Fate::Refused(refused) => match refused {
            Refused::Opens => "opens",
            Refused::NoKeyboard => "no-keyboard",
            Refused::Incomplete => "incomplete",
            Refused::Full => "full",
            Refused::Damaged => "damaged",
            Refused::Nothing => "nothing",
            Refused::Unavailable => "unavailable",
        },
    }
}

/// What the page shows from now on.
struct Shown {
    outcome: Outcome,
    view: &'static str,
    file: String,
    kept: Vec<String>,
    ignored: usize,
    chosen: usize,
    can_undo: usize,
}

/// The demo's PC: what `profiles_page` and the other pages show there, in short.
fn demo_here() -> Here {
    let mut library = Library::default();
    let _ = library.set_macro(Macro {
        name: "Copier".to_owned(),
        steps: [(0xE0, true), (0x06, true), (0x06, false), (0xE0, false)]
            .map(|(usage, down)| Step::Key { usage, down })
            .to_vec(),
        ..Macro::default()
    });
    let actions = [
        (
            "Discord",
            Action::Open {
                target: r"C:\Discord\Update.exe".to_owned(),
                arguments: String::new(),
            },
        ),
        (
            "Copier la ligne",
            Action::PlayMacro {
                name: "Copier".to_owned(),
            },
        ),
        ("Couper le micro", Action::ToggleMicrophone),
    ];
    for (name, action) in actions {
        let _ = library.set_action(name, action);
    }
    let mut setups = Setups::default();
    setups.everyday.touch = Some(Touch::default());
    let game = Profile {
        programs: vec!["cs2.exe".to_owned()],
        devices: BTreeMap::from([("apex".to_owned(), demo_light("7353F0"))]),
        microphone: Some(MicrophoneSettings {
            preset: "broadcast".to_owned(),
        }),
        ..Profile::default()
    };
    let builtin = preset::list_presets(None).unwrap_or_default();
    Here {
        profiles: vec![("jeu".to_owned(), Some(game)), ("normal".to_owned(), None)],
        voices: builtin
            .into_iter()
            .map(|source| Voice {
                own: false,
                preset: source.load(48_000.0).ok(),
                name: source.name,
            })
            .collect(),
        library,
        controllers: Some(gamepad::Settings::default()),
        keyboards: vec![Keyboard {
            id: "apex".to_owned(),
            name: "SteelSeries Apex Pro TKL Gen 3".to_owned(),
            light: Some(demo_effect("rainbow")),
            setups: Some(setups),
        }],
        made_voice: String::new(),
    }
}

fn demo_light(colour: &str) -> DeviceSettings {
    DeviceSettings {
        brightness: Some(3),
        colours: vec![("all".to_owned(), colour.to_owned())],
        ..DeviceSettings::default()
    }
}

fn demo_effect(preset: &str) -> DeviceSettings {
    let mut settings = demo_light("000000");
    let keys = |db: DeviceDb| Some(db.find_id("apex")?.keys.iter().map(|key| key.id.clone()).collect());
    if let (Some(effect), Some(keys)) = (
        light_show::presets::preset(preset),
        DeviceDb::builtin().ok().and_then(keys),
    ) {
        settings.effects.layers = vec![light_show::Layer { keys, effect }];
    }
    settings
}

fn demo_mouse() -> Piece {
    Piece::Mouse {
        model: "Logitech G502 X LIGHTSPEED".to_owned(),
        dpi: vec![800, 1600],
        rate_hz: Some(1000),
    }
}

/// A friend's file, with something of every kind: another keyboard, a name taken, an action
/// that starts a program.
fn demo_file(db: &DeviceDb) -> Vec<u8> {
    let mut friend = demo_here();
    let mut light = demo_light("2F7BFF");
    light.colours.push(("z,q,s,d".to_owned(), "FF5030".to_owned()));
    friend.profiles = vec![(
        "jeu".to_owned(),
        Some(Profile {
            programs: vec!["cs2.exe".to_owned(), "RocketLeague.exe".to_owned()],
            devices: BTreeMap::from([("k70".to_owned(), light.clone())]),
            microphone: Some(MicrophoneSettings {
                preset: "Voix grave".to_owned(),
            }),
            ..Profile::default()
        }),
    )];
    let deep = preset::list_presets(None).unwrap_or_default();
    let deep = deep.into_iter().find(|source| source.name == "broadcast");
    friend.voices = deep
        .and_then(|source| source.load(48_000.0).ok())
        .map(|mut preset| {
            preset.effects.truncate(4);
            Voice {
                name: "Voix grave".to_owned(),
                own: true,
                preset: Some(preset),
            }
        })
        .into_iter()
        .collect();
    let depth = Touch {
        every: Depth {
            press: 8,
            ..Depth::default()
        },
        ..Touch::default()
    };
    let everyday = Setup {
        touch: Some(depth),
        ..Setup::default()
    };
    let mut setups = Setups {
        everyday: everyday.clone(),
        ..Setups::default()
    };
    let _ = setups.add_game("Fortnite", "FortniteClient-Win64-Shipping.exe");
    if let Some(game) = setups.games.first_mut() {
        let fast = Depth {
            press: 4,
            ..Depth::default()
        };
        game.setup = everyday;
        if let Some(touch) = &mut game.setup.touch {
            touch.keys = ["z", "q", "s", "d"].map(|key| (key.to_owned(), fast)).into();
        }
    }
    friend.keyboards = vec![Keyboard {
        id: "apex".to_owned(),
        name: "SteelSeries Apex Pro TKL Gen 3".to_owned(),
        light: Some(demo_effect("prism")),
        setups: Some(setups),
    }];
    let _ = friend.library.set_action(
        "Son clan",
        Action::Open {
            target: "https://example.com/clan".to_owned(),
            arguments: String::new(),
        },
    );
    if let Some(one) = friend.library.macros.first_mut() {
        one.steps.push(Step::Key {
            usage: 0x28,
            down: true,
        });
        one.steps.push(Step::Key {
            usage: 0x28,
            down: false,
        });
    }
    let (mut pieces, _) = shared::offered(&friend, db, vec![demo_mouse()]);
    pieces.push(Piece::Action {
        name: "Outil".to_owned(),
        action: Action::Open {
            target: r"C:\Outils\outil.exe".to_owned(),
            arguments: String::new(),
        },
    });
    shared::write(pieces.iter().collect()).unwrap_or_default()
}

fn worker(rx: mpsc::Receiver<Request>, window: slint::Weak<AppWindow>, demo: bool, made_voice: String) {
    let Ok(db) = DeviceDb::builtin() else { return };
    let mut worker = Worker {
        demo: demo.then(|| (demo_here(), Plan::default())),
        db,
        made_voice,
        sheet: None,
        chosen: BTreeSet::new(),
    };
    for request in rx {
        let quiet = matches!(request, Request::Toggle(..));
        let outcome = worker.act(request);
        let mut shown = Shown {
            outcome,
            view: "",
            file: String::new(),
            kept: Vec::new(),
            ignored: 0,
            chosen: worker.chosen.len(),
            // A file read again at each click would be for nothing.
            can_undo: if quiet { 0 } else { worker.received().len() },
        };
        match &worker.sheet {
            Some(Sheet::Send { kept, .. }) => {
                shown.view = "send";
                shown.kept = kept
                    .iter()
                    .map(|(Kept::Opens(name) | Kept::Plays(name) | Kept::Installed(name))| name.clone())
                    .collect();
            }
            Some(Sheet::Receive { file, ignored, .. }) => {
                shown.view = "receive";
                shown.file.clone_from(file);
                shown.ignored = *ignored;
            }
            None => {}
        }
        // The phrases are the window's: the rows are written on its thread.
        let sheet = worker.sheet.take();
        let chosen = worker.chosen.clone();
        let db = worker.db.clone();
        let (back, returned) = mpsc::channel();
        let update = window.upgrade_in_event_loop(move |window| {
            if quiet {
                let _ = back.send(sheet);
                tick(&window, &chosen);
                return;
            }
            let rows = sheet.as_ref().map(|sheet| {
                let words = Words {
                    text: window.global::<ShareText>(),
                    keys: KeyNames::of_layout(),
                    db: &db,
                };
                words.rows(sheet, &chosen, &window)
            });
            let _ = back.send(sheet);
            show(&window, shown, rows.unwrap_or_default(), demo);
        });
        if update.is_err() {
            break;
        }
        let Ok(sheet) = returned.recv() else { break };
        worker.sheet = sheet;
    }
}

fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// Only what is chosen changed: the drawings stay as they are.
fn tick(window: &AppWindow, chosen: &BTreeSet<usize>) {
    let share = window.global::<Share>();
    share.set_count(count(chosen.len()));
    share.set_busy(SharedString::new());
    for rows in [share.get_rows(), share.get_acts()] {
        for (at, mut row) in rows.iter().enumerate() {
            let on = usize::try_from(row.id).is_ok_and(|id| chosen.contains(&id));
            if row.chosen != on {
                row.chosen = on;
                rows.set_row_data(at, row);
            }
        }
    }
}

/// The user's own devices, for the way in: what the settings sent are those of.
fn show_rig(window: &AppWindow) {
    let rig = ["headset", "keyboard", "mouse"].map(|kind| {
        share_art::first(kind, window).unwrap_or_else(|| crate::Gear {
            kind: kind.into(),
            ..crate::Gear::default()
        })
    });
    window
        .global::<Share>()
        .set_rig(ModelRc::new(VecModel::from(rig.to_vec())));
}

fn show(window: &AppWindow, shown: Shown, rows: Vec<ShareRow>, demo: bool) {
    let share = window.global::<Share>();
    share.set_count(count(shown.chosen));
    let (acts, mut settings): (Vec<_>, Vec<_>) = rows.into_iter().partition(|row| !row.acts.is_empty());
    // A keyboard in its colours is what shows best: large, before the rest.
    if let Some(at) = settings.iter().position(|row| row.art == "keys" && row.can) {
        settings[..=at].rotate_right(1);
        settings[0].lead = true;
    }
    share.set_rows(ModelRc::new(VecModel::from(settings)));
    share.set_acts(ModelRc::new(VecModel::from(acts)));
    show_rig(window);
    share.set_file(shown.file.into());
    share.set_ignored(count(shown.ignored));
    share.set_kept(shown.kept.join(", ").into());
    share.set_can_undo(count(shown.can_undo));
    share.set_issue(shown.outcome.issue.into());
    share.set_done(shown.outcome.done.into());
    share.set_done_count(count(shown.outcome.count));
    share.set_failed(shown.outcome.failed.join(", ").into());
    share.set_view(shown.view.into());
    share.set_busy(SharedString::new());
    if !shown.outcome.changed || demo {
        return;
    }
    let apply = shown.outcome.apply;
    with_controller(|c| {
        c.studio(RequestBody::ProfilesChanged);
        if let Some(name) = apply {
            c.send(Command::ApplyProfile(name));
        }
        c.send(Command::ReadProfiles);
        // Other pages show these.
        c.studio(RequestBody::Library);
        c.studio(RequestBody::Gamepads);
    });
    window.global::<crate::Scenes>().invoke_reload();
}

pub fn connect(window: &AppWindow) {
    let share = window.global::<Share>();
    let demo = window.get_demo();
    let made_voice = window.global::<ShareText>().get_made_voice().to_string();
    let (tx, rx) = mpsc::channel();
    let ui = window.as_weak();
    // One request at a time, but for the switches, which are quick.
    let submit = move |request: Request, busy: &str| {
        let Some(window) = ui.upgrade() else { return };
        let share = window.global::<Share>();
        if share.get_busy().is_empty() {
            share.set_busy(busy.into());
            if tx.send(request).is_err() {
                share.set_busy(SharedString::new());
            }
        }
    };
    let ask = submit.clone();
    share.on_open(move || ask(Request::Open, ""));
    let ask = submit.clone();
    share.on_send(move || ask(Request::Send(None), "reading"));
    let ask = submit.clone();
    share.on_send_profile(move |name| ask(Request::Send(Some(name.into())), "reading"));
    let ask = submit.clone();
    share.on_receive(move || ask(Request::Receive, "opening"));
    let ask = submit.clone();
    share.on_toggle(move |piece, on| {
        if let Ok(piece) = usize::try_from(piece) {
            ask(Request::Toggle(piece, on), "");
        }
    });
    let ask = submit.clone();
    share.on_accept(move || ask(Request::Accept, "saving"));
    let ask = submit.clone();
    share.on_close(move || ask(Request::Close, ""));
    share.on_undo(move || submit(Request::Undo, "undoing"));
    let ui = window.as_weak();
    let _ = std::thread::Builder::new()
        .name("shared settings".into())
        .spawn(move || worker(rx, ui, demo, made_voice));
}
