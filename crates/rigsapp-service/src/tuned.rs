//! What a keyboard with magnetic switches and a small screen does besides its colours (the
//! interface's keyboard page): the user's setups, everyday and per game, kept in their file and
//! done by the keyboard's own thread (`tuned_worker.rs`). No Win32 here: `tray.rs` tells which
//! program is in front, runs the timer that saves the file, and passes the wake-ups.
//!
//! One such keyboard at a time: the first of the device base plugged in.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use rigsapp_core::actions::Library;
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::game_reports;
use rigsapp_core::keyboard_setup::{Part, Setup, Setups, Shortcuts};
use rigsapp_core::light_show::Light;
use rigsapp_core::matches::{Game, Match};
use rigsapp_core::screen::{BatteryFact, Page};
use rigsapp_devices::kept_macros;
use rigsapp_devices::open::{self, Opened};
use rigsapp_devices::safeguards::Safeguards;
use rigsapp_devices::stored::Content;
use rigsapp_devices::tuned::{self, KeyTable};
use rigsapp_hid::Transport;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::steelseries_apex::{ApexDevice, PROFILES};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{
    Battery, Charge, Device, ReplyBody, SetupDetails, SetupEdit, SetupGame, StoreResult, StoredSetups,
};

use crate::app::Wake;
use crate::log;
use crate::tuned_worker::{Guards, News, Open, Order, WorkerThread};

/// The programs in front lately that the interface can offer.
const MAX_RECENT: usize = 12;
/// What the keyboard keeps of a profile's name.
const MAX_STORED_NAME: usize = 23;
/// Rigsapp's own window. While it is in front, the setup of the game left for it stays: the
/// user may be trying it.
const INTERFACE: &str = "Rigsapp.exe";
/// Never a game: the desktop, the taskbar, the switch between windows.
const SHELL: [&str; 6] = [
    "explorer.exe",
    "ShellExperienceHost.exe",
    "StartMenuExperienceHost.exe",
    "SearchHost.exe",
    "LockApp.exe",
    "ApplicationFrameHost.exe",
];

/// The keyboard plugged in, or the last one that was.
struct Known {
    spec: DeviceSpec,
    table: KeyTable,
    file: Result<PathBuf, String>,
    setups: Setups,
    /// Why the user's file could not be read: it is not written over.
    broken: Option<String>,
    /// Changes not saved yet.
    dirty: bool,
    /// What the keyboard does by itself, once read.
    own: Option<Setup>,
    /// What it was last told to do.
    told: Setup,
    /// The colours of the game in front, for `lights.rs`; and whether they changed since they
    /// were taken ([`TunedKeyboards::take_light`]).
    light: Option<Light>,
    light_changed: bool,
    present: bool,
    problem: Option<String>,
    /// The profiles in its own memory.
    stored: StoredSetups,
    news: Receiver<News>,
    worker: WorkerThread,
}

impl Known {
    fn shows_games(&self) -> bool {
        let setups = self.setups.games.iter().map(|game| &game.setup);
        setups
            .chain([&self.setups.everyday])
            .filter_map(|setup| setup.screen.as_ref())
            .any(|screen| screen.pages.contains(&Page::Game))
    }
}

impl Known {
    /// Has profile `profile` (1 to 5) of its memory written, one at a time.
    fn write(&mut self, profile: u8, order: impl FnOnce(u8) -> Order) -> Result<(), String> {
        if !(1..=PROFILES).contains(&profile) {
            return Err(format!("this keyboard has profiles 1 to {PROFILES}"));
        }
        if self.stored.writing.is_some() {
            return Err("the keyboard's memory is being written: wait for the end".to_owned());
        }
        self.stored.writing = Some(profile);
        self.stored.last = None;
        self.worker.order(order(profile - 1));
        Ok(())
    }
}

pub struct TunedKeyboards {
    wake: Wake,
    db: Option<DeviceDb>,
    known: Option<Known>,
    /// The program in front.
    front: Option<String>,
    recent: Vec<String>,
    batteries: Vec<BatteryFact>,
    /// What the keys that ask the PC for something stand for.
    library: Library,
    seen: bool,
    /// It was plugged in again, or the PC woke up.
    back: bool,
    revision: u64,
    /// Of the setups: grows with each change.
    version: u64,
    /// The client that made the last changes, and the version it made them on.
    author: Option<(ClientId, u64)>,
}

impl TunedKeyboards {
    pub fn new(wake: Wake, seen: bool) -> Self {
        Self {
            wake,
            db: DeviceDb::builtin().ok(),
            known: None,
            front: None,
            recent: Vec::new(),
            batteries: Vec::new(),
            library: Library::default(),
            seen,
            back: false,
            revision: 0,
            version: 0,
            author: None,
        }
    }

    /// See [`State::setup_revision`](rigsapp_ipc::protocol::State::setup_revision).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Such a keyboard is plugged in: the program in front matters.
    pub fn is_present(&self) -> bool {
        self.known.as_ref().is_some_and(|known| known.present)
    }

    /// A device was plugged in: if it is the keyboard, it forgot what it was told.
    pub fn arrived(&mut self, vendor_id: u16, product_id: u16) {
        self.back |= self
            .known
            .as_ref()
            .is_some_and(|known| (known.spec.vendor_id, known.spec.product_id) == (vendor_id, product_id));
    }

    /// The user's actions and macros, at first and each time they change.
    pub fn set_library(&mut self, library: Library) {
        if self.library != library {
            self.library = library;
            self.revision += u64::from(self.is_present());
        }
    }

    pub fn woke_up(&mut self) {
        self.back = true;
    }

    /// The devices plugged in, once settled.
    pub fn plugged(&mut self, devices: &[Device]) {
        let found = self.db.as_ref().and_then(|db| {
            devices.iter().find_map(|device| {
                let spec = open::target_spec(db, &device.id)?;
                KeyTable::of(&spec).map(|table| (spec, table))
            })
        });
        let back = std::mem::take(&mut self.back);
        match (found, &mut self.known) {
            (None, Some(known)) if known.present => {
                known.present = false;
                known.worker.order(Order::Gone);
                self.revision += 1;
            }
            (None, _) => {}
            (Some((spec, _)), Some(known)) if known.spec.id == spec.id => {
                if back || !known.present {
                    known.present = true;
                    known.worker.order(Order::Back);
                    self.revision += 1;
                }
            }
            (Some((spec, table)), _) => {
                let id = spec.id.clone();
                let open: Open<_> = Box::new(move || open_keyboard(&id));
                let guards = Box::new(|| Safeguards::for_user().map_err(|error| error.to_string()));
                self.start(spec, table, open, guards, None);
            }
        }
    }

    /// `file`: elsewhere than the user's (the tests).
    fn start<T: Transport + 'static>(
        &mut self,
        spec: DeviceSpec,
        table: KeyTable,
        open: Open<T>,
        guards: Guards,
        file: Option<PathBuf>,
    ) {
        self.save();
        let file = match file {
            Some(file) => Ok(file),
            None => tuned::file(&spec.id).map_err(|error| error.to_string()),
        };
        let (setups, broken) = match file.as_ref().map(|file| tuned::load(file, &table)) {
            Ok(Ok(setups)) => (setups, None),
            Ok(Err(error)) => (Setups::default(), Some(error.to_string())),
            Err(error) => (Setups::default(), Some(error.clone())),
        };
        if let Some(error) = &broken {
            log::line(format_args!("Keyboard {}: {error}.", spec.id));
        }
        let (news, heard) = mpsc::channel();
        let worker = match WorkerThread::start(spec.clone(), table.clone(), open, guards, news, self.wake.clone()) {
            Ok(worker) => worker,
            Err(error) => {
                log::line(format_args!(
                    "Keyboard {}: its thread did not start ({error}).",
                    spec.id
                ));
                return;
            }
        };
        worker.order(Order::Seen(self.seen));
        worker.order(Order::Batteries(self.batteries.clone()));
        self.known = Some(Known {
            spec,
            table,
            file,
            setups,
            broken,
            dirty: false,
            own: None,
            told: Setup::default(),
            light: None,
            light_changed: false,
            present: true,
            problem: None,
            stored: StoredSetups::default(),
            news: heard,
            worker,
        });
        self.revision += 1;
        self.follow();
    }

    /// Tells the keyboard what to do now, if that changed.
    fn follow(&mut self) {
        let Some(known) = &mut self.known else { return };
        let mut wanted = known.setups.in_front(self.front.as_deref());
        // Not the business of the keys' thread.
        let light = wanted.light.take();
        if light != known.light {
            known.light = light;
            known.light_changed = true;
        }
        if wanted != known.told {
            known.told = wanted.clone();
            known.worker.order(Order::Setup(Box::new(wanted)));
        }
    }

    /// The keyboard and the colours of the game in front (`None`: it has none, or no game is),
    /// if they changed since the last call.
    pub fn take_light(&mut self) -> Option<(String, Option<Light>)> {
        let known = self.known.as_mut()?;
        std::mem::take(&mut known.light_changed).then(|| (known.spec.id.clone(), known.light.clone()))
    }

    fn in_use(&self) -> Option<String> {
        let front = self.front.as_deref()?;
        let game = self.known.as_ref()?.setups.game(front)?;
        Some(game.program.clone())
    }

    /// Program `program` is in front now.
    pub fn in_front(&mut self, program: &str) {
        if program.eq_ignore_ascii_case(INTERFACE) || self.front.as_deref() == Some(program) {
            return;
        }
        let before = self.in_use();
        self.front = Some(program.to_owned());
        if !SHELL.iter().any(|shell| shell.eq_ignore_ascii_case(program)) {
            self.recent.retain(|recent| !recent.eq_ignore_ascii_case(program));
            self.recent.insert(0, program.to_owned());
            self.recent.truncate(MAX_RECENT);
        }
        let now = self.in_use();
        if now != before {
            // The log is sent to whoever helps: it names the games the user set, no other program.
            match &now {
                Some(game) => log::line(format_args!("Keyboard: {game} in front, its own setup.")),
                None => log::line("Keyboard: no game in front any more, the everyday setup."),
            }
            self.revision += 1;
        }
        self.follow();
    }

    /// A small screen has a page for the match being played.
    pub fn wants_matches(&self) -> bool {
        self.known.as_ref().is_some_and(Known::shows_games)
    }

    /// The match now, or `None`: over.
    pub fn play_match(&self, game: Option<&Match>) {
        if let Some(known) = self.known.as_ref().filter(|known| known.shows_games()) {
            known.worker.order(Order::Game(game.cloned()));
        }
    }

    pub fn screen_seen(&mut self, seen: bool) {
        self.seen = seen;
        if let Some(known) = &self.known {
            known.worker.order(Order::Seen(seen));
        }
    }

    pub fn batteries(&mut self, batteries: &[Battery]) {
        let facts = battery_facts(batteries);
        if facts != self.batteries {
            self.batteries = facts;
            if let Some(known) = &self.known {
                known.worker.order(Order::Batteries(self.batteries.clone()));
            }
        }
    }

    /// What the keyboard's thread said since the last call. `true`: the file is to be saved a
    /// moment later.
    pub fn take_news(&mut self) -> bool {
        let Some(known) = &mut self.known else { return false };
        let mut imported = false;
        while let Ok(news) = known.news.try_recv() {
            // Only what a client would see: one that reads again has the keyboard tried again,
            // and the same failure must not have it read once more.
            self.revision += u64::from(match &news {
                News::Own { .. } | News::Profiles { .. } | News::Stored { .. } | News::Imported { .. } => true,
                News::Sent(_) => false,
                News::Works => known.problem.is_some(),
                News::Problem(problem) => known.problem.as_ref() != Some(problem),
            });
            let id = &known.spec.id;
            match news {
                News::Own { touch, fn_key } => {
                    log::line(format_args!(
                        "Keyboard {id}: its own settings read (depth {:.1} mm, Fn key {}).",
                        f32::from(touch.every.press) / 10.0,
                        fn_key.as_deref().unwrap_or("unknown")
                    ));
                    known.own = Some(Setup {
                        touch: Some(touch),
                        shortcuts: Some(Shortcuts {
                            fn_key,
                            ..Shortcuts::default()
                        }),
                        screen: None,
                        light: None,
                    });
                }
                News::Profiles { names, restorable } => {
                    log::line(format_args!("Keyboard {id}: its profiles: {}.", names.join(", ")));
                    known.stored.names = names;
                    known.stored.restorable = restorable;
                }
                News::Stored {
                    profile,
                    restored,
                    result,
                } => {
                    let done = if restored { "put back as it was" } else { "written" };
                    let number = profile + 1;
                    match &result {
                        Ok(Some(backup)) => log::line(format_args!(
                            "Keyboard {id}: profile {number} of its memory {done}, read back identical (backup: {}).",
                            backup.display()
                        )),
                        Ok(None) => log::line(format_args!(
                            "Keyboard {id}: profile {number} of its memory already was so."
                        )),
                        Err(error) => log::line(format_args!(
                            "Keyboard {id}: profile {number} of its memory not {done}: {error}."
                        )),
                    }
                    known.stored.writing = None;
                    known.stored.last = Some(StoreResult {
                        profile: number,
                        restored,
                        error: result.err(),
                    });
                }
                News::Imported {
                    profile,
                    program,
                    result,
                } => {
                    let number = profile + 1;
                    let taken = result.and_then(|setup| {
                        let mut setups = known.setups.clone();
                        let into = setups
                            .setup_mut(program.as_deref())
                            .ok_or("its game was removed meanwhile")?;
                        into.touch = setup.touch;
                        into.shortcuts = setup.shortcuts;
                        if setup.screen.is_some() {
                            into.screen = setup.screen;
                        }
                        setups.check(&known.table)?;
                        Ok(setups)
                    });
                    match taken {
                        Ok(setups) => {
                            log::line(format_args!(
                                "Keyboard {id}: profile {number} of its memory copied into the setup of {}.",
                                program.as_deref().unwrap_or("every day")
                            ));
                            known.dirty |= setups != known.setups;
                            known.setups = setups;
                            imported = true;
                        }
                        Err(error) => {
                            log::line(format_args!(
                                "Keyboard {id}: profile {number} of its memory not copied: {error}."
                            ));
                            known.problem = Some(format!("profile {number} of the keyboard was not copied: {error}"));
                        }
                    }
                }
                News::Sent(what) => log::line(format_args!("Keyboard {id}: sent its {}.", what.join(", "))),
                News::Works => {
                    known.problem = None;
                    log::line(format_args!("Keyboard {id}: answers again."));
                }
                News::Problem(problem) => {
                    log::line(format_args!("Keyboard {id}: {problem}."));
                    known.problem = Some(problem);
                }
            }
        }
        if imported {
            // Nobody's own work: a change made on what was before is refused.
            self.author = None;
            self.version += 1;
            self.follow();
        }
        imported
    }

    fn known_as(&self, device: &str) -> Result<&Known, String> {
        self.known
            .as_ref()
            .filter(|known| known.present && known.spec.id.eq_ignore_ascii_case(device))
            .ok_or_else(|| format!("\"{device}\" is not a keyboard plugged in whose keys or screen Rigsapp sets"))
    }

    pub fn read(&mut self, device: &str, program: Option<&str>) -> ReplyBody {
        let read = self.known_as(device).and_then(|known| {
            known.worker.order(Order::Look);
            self.details(known, program)
        });
        reply(read)
    }

    fn details(&self, known: &Known, program: Option<&str>) -> Result<SetupDetails, String> {
        let own = known.own.clone().unwrap_or_default();
        let game = program
            .map(|program| {
                known
                    .setups
                    .game(program)
                    .ok_or_else(|| format!("{program} has no setup of its own"))
            })
            .transpose()?;
        let everyday = &known.setups.everyday;
        let (setup, under) = match game {
            None => (everyday.clone(), own),
            Some(game) => (
                game.setup.clone(),
                Setup {
                    touch: everyday.touch.clone().or(own.touch),
                    shortcuts: everyday.shortcuts.clone().or(own.shortcuts),
                    // Its pictures take room: only when they are what the screen shows.
                    screen: everyday.screen.clone().filter(|_| game.setup.screen.is_none()),
                    light: None,
                },
            ),
        };
        Ok(SetupDetails {
            device: known.spec.id.clone(),
            name: known.spec.name.clone(),
            program: game.map(|game| game.program.clone()),
            setup,
            under,
            depth_keys: known.table.with_depth(),
            keys: known.table.all(),
            games: known
                .setups
                .games
                .iter()
                .map(|game| SetupGame {
                    name: game.name.clone(),
                    program: game.program.clone(),
                })
                .collect(),
            in_use: self.in_use(),
            live: game.and_then(|game| game_reports::connected(Game::of_program(&game.program)?)),
            recent: self
                .recent
                .iter()
                .filter(|program| known.setups.game(program).is_none())
                .cloned()
                .collect(),
            problem: known.broken.clone().or_else(|| known.problem.clone()),
            stored: StoredSetups {
                pc_keys: if known.table.board().has_memory() {
                    kept_macros::of(&known.table, &known.setups.in_front(program), &self.library).0
                } else {
                    Vec::new()
                },
                ..known.stored.clone()
            },
            version: self.version,
        })
    }

    /// Changes a setup, asked by `client` on what it was at version `over`; the second value:
    /// the file is to be saved a moment later.
    pub fn edit(
        &mut self,
        client: ClientId,
        device: &str,
        program: Option<&str>,
        over: Option<u64>,
        edit: SetupEdit,
    ) -> (ReplyBody, bool) {
        let result = self
            .known_as(device)
            .map(|_| ())
            .and_then(|()| match (&edit, over) {
                (SetupEdit::Set { .. }, Some(over)) if over < self.changed_by_others(client) => {
                    Err("another program changed this meanwhile: look at it again, then change it".to_owned())
                }
                _ => Ok(()),
            })
            .and_then(|()| self.change(program, edit));
        match result {
            Ok(program) => {
                if self.author.is_none_or(|(author, _)| author != client) {
                    self.author = Some((client, self.version));
                    // The others show what was before.
                    self.revision += 1;
                }
                self.version += 1;
                self.follow();
                (self.read(device, program.as_deref()), true)
            }
            Err(message) => (ReplyBody::Error { message }, false),
        }
    }

    /// The last version that is not `client`'s own work.
    fn changed_by_others(&self, client: ClientId) -> u64 {
        match self.author {
            Some((author, before)) if author == client => before,
            _ => self.version,
        }
    }

    /// Returns the game to show then.
    fn change(&mut self, program: Option<&str>, edit: SetupEdit) -> Result<Option<String>, String> {
        let known = self.known.as_mut().ok_or("no keyboard")?;
        if let Some(broken) = &known.broken {
            return Err(broken.clone());
        }
        let in_memory = matches!(
            edit,
            SetupEdit::Store { .. } | SetupEdit::ImportStored { .. } | SetupEdit::RestoreStored { .. }
        );
        if in_memory && !known.table.board().has_memory() {
            return Err("the memory of this keyboard is not something Rigsapp reads or writes".to_owned());
        }
        let mut setups = known.setups.clone();
        let show = match edit {
            SetupEdit::Set { part } => {
                if let Some(refusal) = known.table.refuses(&part) {
                    return Err(refusal.to_owned());
                }
                let setup = setups
                    .setup_mut(program)
                    .ok_or_else(|| format!("{} has no setup of its own", program.unwrap_or_default()))?;
                setup.set(tidied(part));
                program.map(str::to_owned)
            }
            SetupEdit::AddGame { name, program } => {
                setups.add_game(&name, &program)?;
                self.revision += 1;
                Some(program.trim().to_owned())
            }
            SetupEdit::RemoveGame { program } => {
                setups.remove_game(&program);
                self.revision += 1;
                None
            }
            SetupEdit::ConnectGame { program: of } => {
                let game = Game::of_program(&of).ok_or_else(|| format!("{of} cannot say what happens in it"))?;
                game_reports::connect(game)?;
                log::line(format_args!(
                    "{of} will say what happens in it, from its next start on."
                ));
                program.map(str::to_owned)
            }
            SetupEdit::Store { profile, name } => {
                let game = program.map(|program| {
                    let game = setups.game(program);
                    game.ok_or_else(|| format!("{program} has no setup of its own"))
                });
                let given = game.transpose()?.map_or("Rigsapp", |game| &game.name).to_owned();
                let name = match name {
                    Some(name) if name.trim().is_empty() || name.trim().len() > MAX_STORED_NAME || !name.is_ascii() => {
                        return Err(format!(
                            "a profile of the keyboard has a name of 1 to {MAX_STORED_NAME} letters without accents"
                        ));
                    }
                    Some(name) => name.trim().to_owned(),
                    None => given,
                };
                let content = Box::new(Content {
                    setup: setups.in_front(program),
                    name,
                    library: self.library.clone(),
                });
                known.write(profile, |profile| Order::Store { profile, content })?;
                program.map(str::to_owned)
            }
            SetupEdit::ImportStored { profile } => {
                if !(1..=PROFILES).contains(&profile) {
                    return Err(format!("this keyboard has profiles 1 to {PROFILES}"));
                }
                if setups.setup_mut(program).is_none() {
                    return Err(format!("{} has no setup of its own", program.unwrap_or_default()));
                }
                known.worker.order(Order::Import {
                    profile: profile - 1,
                    program: program.map(str::to_owned),
                });
                program.map(str::to_owned)
            }
            SetupEdit::RestoreStored { profile } => {
                known.write(profile, |profile| Order::Restore { profile })?;
                program.map(str::to_owned)
            }
            SetupEdit::Unknown => return Err("this service does not know this change".to_owned()),
        };
        setups.check(&known.table)?;
        known.dirty |= setups != known.setups;
        known.setups = setups;
        Ok(show)
    }

    /// Writes the user's file if something changed.
    pub fn save(&mut self) {
        let Some(known) = &mut self.known else { return };
        if !known.dirty {
            return;
        }
        let saved = match &known.file {
            Ok(file) => tuned::save(file, &known.setups).map_err(|error| error.to_string()),
            Err(error) => Err(error.clone()),
        };
        match saved {
            Ok(()) => {
                known.dirty = false;
                log::line(format_args!("Keyboard {}: setups saved.", known.spec.id));
            }
            Err(error) => {
                log::line(format_args!("Keyboard {}: setups not saved: {error}.", known.spec.id));
                known.problem = Some(format!("the settings are not saved: {error}"));
                self.revision += 1;
            }
        }
    }

    /// The service stops: the file is saved, and the keyboard goes back to the everyday setup
    /// and to its own screen.
    pub fn shutdown(&mut self) {
        self.save();
        self.front = None;
        self.follow();
        // Waits for its thread.
        self.known = None;
    }
}

/// A part that sets nothing is not set.
fn tidied(part: Part) -> Part {
    match part {
        Part::Shortcuts { shortcuts } => Part::Shortcuts {
            shortcuts: shortcuts.filter(|shortcuts| !shortcuts.is_empty()),
        },
        other => other,
    }
}

fn reply(details: Result<SetupDetails, String>) -> ReplyBody {
    match details {
        Ok(details) => ReplyBody::KeyboardSetup(Box::new(details)),
        Err(message) => ReplyBody::Error { message },
    }
}

fn open_keyboard(id: &str) -> Result<(ApexDevice<HidTransport>, Option<String>), String> {
    let opened = DeviceDb::builtin()
        .map_err(|error| error.to_string())
        .and_then(|db| open::by_id(&db, id).map_err(|error| error.to_string()))?;
    match opened {
        Opened::Apex(keyboard) => Ok((keyboard.apex, keyboard.endpoint.serial)),
        _ => Err(format!("{id} has no such keys")),
    }
}

/// Without the brand: the screen is 128 points wide.
fn short_name(name: &str) -> String {
    ["Logitech ", "HyperX ", "SteelSeries ", "Corsair ", "Fnatic "]
        .iter()
        .find_map(|brand| name.strip_prefix(brand))
        .unwrap_or(name)
        .trim_end_matches(" Wireless")
        .to_owned()
}

/// The levels, as the small screens show them.
pub(crate) fn battery_facts(batteries: &[Battery]) -> Vec<BatteryFact> {
    batteries
        .iter()
        .map(|battery| BatteryFact {
            name: short_name(&battery.name),
            percent: battery.percent,
            charging: matches!(battery.charging, Charge::Charging | Charge::ChargingSlowly),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use rigsapp_hid::fake::{SimulatedApex, SimulatedApexOther};

    use super::*;

    const WINDOW: ClientId = ClientId(1);
    use rigsapp_core::keyboard_setup::Touch;

    fn depths(tap: bool) -> Part {
        Part::Touch {
            touch: Some(Touch {
                tap,
                ..Touch::default()
            }),
        }
    }

    fn service(tag: &str) -> (TunedKeyboards, PathBuf) {
        let folder = std::env::temp_dir().join(format!("rigsapp-setups-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut service = TunedKeyboards::new(Arc::new(|| {}), true);
        plug(&mut service, &folder);
        (service, folder)
    }

    fn plug(service: &mut TunedKeyboards, folder: &std::path::Path) {
        let db = DeviceDb::builtin().unwrap();
        let spec = open::target_spec(&db, "apex").unwrap();
        let table = KeyTable::of(&spec).unwrap();
        let open: Open<_> = Box::new(|| Ok((ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses(), None)));
        let backups = folder.join("backups");
        let guards = Box::new(move || {
            let lock = format!(r"Local\Rigsapp.Test-{}-stored", std::process::id());
            Ok(Safeguards::new(backups.clone(), |_| Ok(None), lock))
        });
        service.start(spec, table, open, guards, Some(folder.join("apex.toml")));
    }

    fn details(reply: ReplyBody) -> SetupDetails {
        match reply {
            ReplyBody::KeyboardSetup(details) => *details,
            other => panic!("{other:?}"),
        }
    }

    fn wait(service: &mut TunedKeyboards, until: impl Fn(&TunedKeyboards) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !until(service) {
            assert!(Instant::now() < end, "too long");
            std::thread::sleep(Duration::from_millis(5));
            service.take_news();
        }
    }

    #[test]
    fn a_keyboard_with_less_takes_only_what_it_has() {
        let folder = std::env::temp_dir().join(format!("rigsapp-setups-{}-mini", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut service = TunedKeyboards::new(Arc::new(|| {}), true);
        let spec = open::target_spec(&DeviceDb::builtin().unwrap(), "apexpromini").unwrap();
        let table = KeyTable::of(&spec).unwrap();
        let board = table.board();
        let open: Open<_> = Box::new(|| {
            Ok((
                ApexDevice::of(board, SimulatedApexOther::wired()).without_pauses(),
                None,
            ))
        });
        let guards = Box::new(|| Err("nothing is ever written in this one".to_owned()));
        service.start(spec, table, open, guards, Some(folder.join("apexpromini.toml")));
        assert!(details(service.read("apexpromini", None)).depth_keys.is_empty());
        wait(&mut service, |service| service.known.as_ref().unwrap().own.is_some());

        let store = SetupEdit::Store { profile: 1, name: None };
        for refused in [SetupEdit::Set { part: depths(true) }, store] {
            let (reply, save) = service.edit(WINDOW, "apexpromini", None, None, refused);
            assert!(matches!(reply, ReplyBody::Error { .. }) && !save);
        }
        let mut shortcuts = Shortcuts::default();
        let nothing = rigsapp_core::keyboard_setup::KeyAction::Nothing;
        shortcuts.normal.insert("capslock".to_owned(), nothing);
        let part = Part::Shortcuts {
            shortcuts: Some(shortcuts),
        };
        let (reply, save) = service.edit(WINDOW, "apexpromini", None, None, SetupEdit::Set { part });
        let shown = details(reply);
        assert!(save && shown.setup.shortcuts.is_some() && shown.stored.names.is_empty());
        service.shutdown();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_game_in_front_has_its_own_setup() {
        let (mut service, folder) = service("game");
        assert_eq!(details(service.read("apex", None)).setup, Setup::default());
        wait(&mut service, |service| service.known.as_ref().unwrap().own.is_some());
        let shown = details(service.read("apex", None));
        assert!(shown.under.touch.is_some(), "what the keyboard does by itself");

        service.in_front("explorer.exe");
        service.in_front("cs2.exe");
        service.in_front("Rigsapp.exe");
        assert_eq!(details(service.read("apex", None)).recent, ["cs2.exe"]);
        let add = SetupEdit::AddGame {
            name: "Counter-Strike 2".to_owned(),
            program: "cs2.exe".to_owned(),
        };
        let (reply, save) = service.edit(WINDOW, "apex", None, None, add);
        let game = details(reply);
        assert!(save && game.recent.is_empty());
        assert_eq!(game.program.as_deref(), Some("cs2.exe"));
        assert_eq!(
            game.in_use.as_deref(),
            Some("cs2.exe"),
            "Rigsapp's window does not count"
        );
        let (reply, _) = service.edit(
            WINDOW,
            "apex",
            Some("cs2.exe"),
            None,
            SetupEdit::Set { part: depths(true) },
        );
        assert!(details(reply).setup.touch.unwrap().tap);
        assert!(service.known.as_ref().unwrap().told.touch.is_some());
        service.in_front("explorer.exe");
        assert_eq!(service.known.as_ref().unwrap().told, Setup::default());

        service.shutdown();
        plug(&mut service, &folder);
        assert_eq!(details(service.read("apex", None)).games.len(), 1, "saved");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn two_programs_do_not_undo_each_other_s_changes() {
        let (mut service, folder) = service("two");
        let cli = ClientId(9);
        let mut set = |client, over, tap| {
            let part = depths(tap);
            let (reply, _) = service.edit(client, "apex", None, over, SetupEdit::Set { part });
            (reply, service.revision())
        };
        // A slider dragged: each change is sent before the answer to the one before.
        let (reply, before) = set(WINDOW, Some(0), true);
        assert_eq!(details(reply).version, 1);
        let (reply, now) = set(WINDOW, Some(0), false);
        assert_eq!(
            (details(reply).version, now),
            (2, before),
            "its own: nothing to read again"
        );
        // The CLI changes it: the window is told, and what it sends meanwhile is refused.
        let (reply, now) = set(cli, Some(2), true);
        assert_eq!(details(reply).version, 3);
        assert!(now > before);
        let (reply, _) = set(WINDOW, Some(2), false);
        assert!(matches!(reply, ReplyBody::Error { .. }));
        let (reply, _) = set(WINDOW, Some(3), false);
        assert!(!details(reply).setup.touch.unwrap().tap);
        service.shutdown();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_wrong_change_or_a_file_not_read_changes_nothing() {
        let (mut service, folder) = service("wrong");
        let wrong = Part::Shortcuts {
            shortcuts: Some(Shortcuts {
                fn_key: Some("nope".to_owned()),
                ..Shortcuts::default()
            }),
        };
        let (reply, save) = service.edit(WINDOW, "apex", None, None, SetupEdit::Set { part: wrong });
        assert!(matches!(reply, ReplyBody::Error { message } if message.contains("nope")) && !save);
        let (reply, _) = service.edit(
            WINDOW,
            "apex",
            Some("doom.exe"),
            None,
            SetupEdit::Set { part: depths(true) },
        );
        assert!(matches!(reply, ReplyBody::Error { .. }));
        assert!(matches!(service.read("k70", None), ReplyBody::Error { .. }));
        service.shutdown();
        assert!(!folder.join("apex.toml").exists());

        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("apex.toml"), "nope = 1").unwrap();
        plug(&mut service, &folder);
        assert!(details(service.read("apex", None)).problem.is_some());
        let (reply, save) = service.edit(WINDOW, "apex", None, None, SetupEdit::Set { part: depths(true) });
        assert!(matches!(reply, ReplyBody::Error { .. }) && !save);
        service.shutdown();
        assert_eq!(std::fs::read_to_string(folder.join("apex.toml")).unwrap(), "nope = 1");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_setup_is_written_in_the_keyboard_s_memory_and_put_back() {
        let (mut service, folder) = service("stored");
        let stored = |service: &mut TunedKeyboards| details(service.read("apex", None)).stored;
        let ready = |service: &TunedKeyboards| {
            let stored = &service.known.as_ref().unwrap().stored;
            stored.names.len() == 5 && stored.writing.is_none()
        };
        service.edit(WINDOW, "apex", None, None, SetupEdit::Set { part: depths(true) });
        stored(&mut service);
        wait(&mut service, ready);
        assert!(!stored(&mut service).restorable, "never written");

        let (reply, _) = service.edit(WINDOW, "apex", None, None, SetupEdit::Store { profile: 5, name: None });
        assert_eq!(details(reply).stored.writing, Some(5));
        let (reply, _) = service.edit(WINDOW, "apex", None, None, SetupEdit::Store { profile: 4, name: None });
        assert!(matches!(reply, ReplyBody::Error { .. }), "one at a time");
        wait(&mut service, |service| {
            service.known.as_ref().unwrap().stored.names.last().map(String::as_str) == Some("Rigsapp")
        });
        let now = stored(&mut service);
        assert!(now.restorable && now.last.unwrap().error.is_none());

        service.edit(WINDOW, "apex", None, None, SetupEdit::RestoreStored { profile: 5 });
        wait(&mut service, |service| {
            service.known.as_ref().unwrap().stored.names.last().map(String::as_str) == Some("Config 5")
        });
        let (reply, _) = service.edit(WINDOW, "apex", None, None, SetupEdit::Store { profile: 6, name: None });
        assert!(matches!(reply, ReplyBody::Error { .. }));
        service.shutdown();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_profile_of_the_keyboard_becomes_a_game_s_setup() {
        let (mut service, folder) = service("import");
        let import = |profile| SetupEdit::ImportStored { profile };
        let (reply, _) = service.edit(WINDOW, "apex", Some("cs2.exe"), None, import(2));
        assert!(matches!(reply, ReplyBody::Error { .. }), "no such game yet");
        let add = SetupEdit::AddGame {
            name: "Counter-Strike 2".to_owned(),
            program: "cs2.exe".to_owned(),
        };
        service.edit(WINDOW, "apex", None, None, add);
        let (reply, _) = service.edit(WINDOW, "apex", None, None, import(6));
        assert!(matches!(reply, ReplyBody::Error { .. }));
        let before = details(service.edit(WINDOW, "apex", Some("cs2.exe"), None, import(2)).0);
        assert_eq!(before.setup, Setup::default(), "a moment later");
        wait(&mut service, |service| {
            let setups = &service.known.as_ref().unwrap().setups;
            setups.games[0].setup.touch.is_some()
        });
        let after = details(service.read("apex", Some("cs2.exe")));
        assert!(after.version > before.version);
        assert_eq!(details(service.read("apex", None)).setup, Setup::default());
        let stale = SetupEdit::Set { part: depths(true) };
        let (reply, _) = service.edit(WINDOW, "apex", Some("cs2.exe"), Some(before.version), stale);
        assert!(matches!(reply, ReplyBody::Error { .. }), "made on what was before");
        service.shutdown();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn unplugged_it_is_no_longer_offered() {
        let (mut service, _folder) = service("gone");
        service.plugged(&[]);
        assert!(!service.is_present());
        assert!(matches!(service.read("apex", None), ReplyBody::Error { .. }));
        service.shutdown();
        assert_eq!(short_name("HyperX Cloud Alpha Wireless"), "Cloud Alpha");
        assert_eq!(short_name("G502 X LIGHTSPEED"), "G502 X LIGHTSPEED");
    }
}
