//! The decks of keys with pictures (Stream Deck and the like): shows the pages the user made, and
//! does what is pressed. No Win32 here.
//!
//! One thread for all of them ([`run`]), which sleeps until something happens or something shown
//! changes; one more per deck driven, asleep until a key is pressed. **A deck where the user set
//! nothing is not even opened**, nor is one whose maker's program runs: they would both draw on it.

mod doer;
mod letters;
mod panel;
mod runner;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::actions::Action;
use rigsapp_core::decks::face::Writer;
use rigsapp_core::decks::pictures::{self, Film};
use rigsapp_core::decks::{self, Edit, Layout, Layouts, Shape, Step};
use rigsapp_core::screen::Facts;
use rigsapp_core::{language, local_time, process_list, storage};
use rigsapp_hid::decks::{Event, Family, Found, Model};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::{DeckDetails, DeckInfo, DeckPlace, ReplyBody};

use crate::actions::{Grip, Hands};
use crate::app::Wake;
use crate::log;
use crate::screen_pages::{Measures, Player, windows_player};

use doer::Doer;
use panel::Panel;
use runner::{Around, Order, Runner};

/// A deck's thread looks this often whether it must stop.
const LISTEN: Duration = Duration::from_secs(1);
/// A deck that failed is tried again after this.
const AGAIN: Duration = Duration::from_secs(10);
/// The maker's program is looked for this often, to give it the deck when it starts, and to take
/// the deck back when it stops.
const MAKER: Duration = Duration::from_secs(30);
/// The file that could not be written is tried again after this.
const SAVE_AGAIN: Duration = Duration::from_secs(30);
/// Failures in a row after which it is left until it is plugged in again.
const PATIENCE: u32 = 5;
const STOPS: Duration = Duration::from_secs(3);
/// The file is written this long after the last change.
const SAVE: Duration = Duration::from_secs(1);

type Client = (ClientId, u32);

/// Where a client looks: a profile and a page; what the deck shows, if it does not say.
pub type View = (Option<usize>, Option<u16>);

pub enum Job {
    Read {
        client: Client,
        deck: String,
        view: View,
    },
    Edit {
        client: Client,
        deck: String,
        view: View,
        edit: Box<Edit>,
    },
    Mark,
    Undo {
        client: Client,
        deck: String,
        view: View,
    },
    Scan,
    WokeUp,
    /// Something was done on a deck; `opened`: which opening of it.
    Events {
        deck: String,
        opened: u64,
        events: Vec<Event>,
    },
    /// It no longer answers.
    Lost {
        deck: String,
        opened: u64,
        why: String,
    },
    /// A step about the deck itself.
    Own {
        deck: String,
        step: Step,
    },
    Front(String),
    Seen(bool),
    Muted(bool),
    /// A swipe of a touch strip shows another page, or does nothing.
    Swipes(bool),
    Music,
    Stop(Sender<()>),
}

pub struct Finished {
    pub client: ClientId,
    pub id: u32,
    pub body: ReplyBody,
}

/// What the state says of them.
#[derive(Default)]
struct Told {
    decks: Vec<DeckInfo>,
    revision: u64,
    per_program: bool,
}

pub struct Decks {
    jobs: Sender<Job>,
    finished: Receiver<Finished>,
    asked: Receiver<(Action, Grip)>,
    told: Arc<Mutex<Told>>,
}

impl Decks {
    pub fn start(wake: Wake, hands: Arc<dyn Hands>, seen: bool) -> Self {
        let (jobs, inbox) = mpsc::channel();
        let (outbox, finished) = mpsc::channel();
        let (asks, asked) = mpsc::channel();
        let told = Arc::<Mutex<Told>>::default();
        let (own_jobs, own_told) = (jobs.clone(), Arc::clone(&told));
        let spawned = thread::Builder::new().name("decks".to_owned()).spawn(move || {
            let doer = Doer::new(hands, own_jobs.clone(), asks, wake.clone());
            let rig = Pc {
                jobs: own_jobs.clone(),
                found: BTreeMap::new(),
                stops: BTreeMap::new(),
            };
            let mut desk = Desk::new(rig, decks::path().ok(), seen, own_jobs);
            desk.pictures = pictures::folder().ok();
            run(desk, &inbox, &outbox, &own_told, &doer, &*wake);
        });
        if let Err(error) = spawned {
            log::line(format_args!("Decks: their thread did not start ({error})."));
        }
        let _ = jobs.send(Job::Scan);
        Self {
            jobs,
            finished,
            asked,
            told,
        }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    fn told<R>(&self, read: impl FnOnce(&Told) -> R) -> R {
        read(&self.told.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn devices(&self) -> Vec<DeckInfo> {
        self.told(|told| told.decks.clone())
    }

    pub fn revision(&self) -> u64 {
        self.told(|told| told.revision)
    }

    /// A deck plugged in has a profile for a program: the one in front must be known.
    pub fn follows_programs(&self) -> bool {
        self.told(|told| told.per_program)
    }

    pub fn take_finished(&self) -> (Vec<Finished>, Vec<(Action, Grip)>) {
        (self.finished.try_iter().collect(), self.asked.try_iter().collect())
    }

    /// Gives every deck back.
    pub fn shutdown(self) {
        let (done, stopped) = mpsc::channel();
        if self.jobs.send(Job::Stop(done)).is_ok() {
            let _ = stopped.recv_timeout(STOPS);
        }
    }
}

/// The decks of this PC; made-up ones in the tests.
trait Rig {
    /// Those plugged in: their name in the file, their model, and what the log says of them.
    fn find(&mut self) -> Result<Vec<(String, &'static Model, String)>, String>;
    /// Opens one, whose events come as [`Job::Events`] marked `opened`.
    fn open(&mut self, deck: &str, opened: u64) -> Result<Box<dyn Panel>, String>;
    fn close(&mut self, deck: &str);
    /// The maker's program that runs.
    fn vendor_app(&self, model: &Model) -> Option<&'static str>;
    fn alone(&self) -> Duration;
}

struct Pc {
    jobs: Sender<Job>,
    found: BTreeMap<String, Found>,
    /// What tells each deck's thread to stop.
    stops: BTreeMap<String, Arc<AtomicBool>>,
}

impl Rig for Pc {
    fn find(&mut self) -> Result<Vec<(String, &'static Model, String)>, String> {
        let found = rigsapp_hid::decks::find().map_err(|error| error.to_string())?;
        self.found.clear();
        for one in found {
            let base = match &one.serial {
                Some(serial) => format!("{}-{serial}", one.model.id),
                None => one.model.id.to_owned(),
            };
            // Two of the same that do not say which is which: in the order they are plugged.
            let names = std::iter::once(base.clone()).chain((2..).map(|number| format!("{base}-{number}")));
            let mut names = names.filter(|name| !self.found.contains_key(name));
            if let Some(name) = names.next() {
                self.found.insert(name, one);
            }
        }
        Ok(self
            .found
            .iter()
            .map(|(name, found)| (name.clone(), found.model, found.describe()))
            .collect())
    }

    fn open(&mut self, deck: &str, opened: u64) -> Result<Box<dyn Panel>, String> {
        let found = self.found.get(deck).ok_or("it is gone")?;
        let (mut panel, mut listener) = found.open().map_err(|error| error.to_string())?;
        panel.wake().map_err(|error| error.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, jobs, name) = (Arc::clone(&stop), self.jobs.clone(), deck.to_owned());
        thread::Builder::new()
            .name("deck".to_owned())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    let job = match listener.listen(LISTEN) {
                        Ok(events) if events.is_empty() => continue,
                        Ok(events) => Job::Events {
                            deck: name.clone(),
                            opened,
                            events,
                        },
                        Err(error) => {
                            let why = error.to_string();
                            let _ = jobs.send(Job::Lost {
                                deck: name,
                                opened,
                                why,
                            });
                            return;
                        }
                    };
                    if jobs.send(job).is_err() {
                        return;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        self.close(deck);
        self.stops.insert(deck.to_owned(), stop);
        Ok(Box::new(panel))
    }

    fn close(&mut self, deck: &str) {
        if let Some(stop) = self.stops.remove(deck) {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn vendor_app(&self, model: &Model) -> Option<&'static str> {
        let (name, programs) = maker_programs(model.family);
        // No list of programs: as if none ran.
        let running = process_list::running_processes().ok()?;
        let runs = |program: &&str| running.iter().any(|process| process.name.eq_ignore_ascii_case(program));
        programs.iter().any(runs).then_some(name)
    }

    fn alone(&self) -> Duration {
        crate::pc_senses::left_alone()
    }
}

/// The program each maker gives with its decks. From documentation or a guess: none was
/// seen running. A Razer deck is driven by Loupedeck's, not by Synapse.
fn maker_programs(family: Family) -> (&'static str, &'static [&'static str]) {
    match family {
        Family::Elgato | Family::ElgatoFirst | Family::ElgatoMini => ("Elgato Stream Deck", &["StreamDeck.exe"]),
        Family::Mirabox(_) => (
            "Stream Dock",
            &["StreamDock.exe", "Stream Dock.exe", "Stream Dock AJAZZ.exe"],
        ),
        Family::Ulanzi => (
            "Ulanzi Studio",
            &["UlanziStudio.exe", "UlanziDeck.exe", "Ulanzi Studio.exe"],
        ),
        Family::Loupedeck => (
            "Loupedeck",
            &[
                "LoupedeckService.exe",
                "Loupedeck2.exe",
                "LoupedeckConfig.exe",
                "LogiPluginService.exe",
            ],
        ),
    }
}

/// A deck plugged in.
struct Unit {
    model: &'static Model,
    /// Driven now.
    live: Option<(Runner, Box<dyn Panel>)>,
    opened: u64,
    problem: Option<String>,
    vendor_app: Option<&'static str>,
    failures: u32,
    retry_at: Option<Instant>,
    /// While it is driven: when its maker's program is looked for next.
    look_at: Instant,
}

struct Desk<R: Rig> {
    rig: R,
    layouts: Layouts,
    marked: Layouts,
    file: Option<PathBuf>,
    /// Why the user's file could not be read: it is not written over.
    broken: Option<String>,
    save_at: Option<Instant>,
    /// Why the last change is not in the file yet.
    not_saved: Option<String>,
    pictures: Option<PathBuf>,
    films: BTreeMap<String, Option<Rc<Film>>>,
    units: BTreeMap<String, Unit>,
    openings: u64,
    revision: u64,
    seen: bool,
    front: Option<String>,
    muted: bool,
    swipes: bool,
    facts: Facts,
    measures: Measures,
    player: Option<Player>,
    jobs: Sender<Job>,
    /// Who waits for the end: told once the keys held are let go too.
    stopping: Option<Sender<()>>,
    writer: Box<dyn Writer>,
}

impl<R: Rig> Desk<R> {
    fn new(rig: R, file: Option<PathBuf>, seen: bool, jobs: Sender<Job>) -> Self {
        let (layouts, broken) = match file.as_deref().map(decks::load) {
            Some(Ok(layouts)) => (layouts, None),
            Some(Err(error)) => {
                log::line(format_args!("Decks: the user's file could not be read: {error}"));
                (Layouts::new(), Some(format!("your keys could not be read: {error}")))
            }
            None => (Layouts::new(), None),
        };
        Self {
            rig,
            marked: layouts.clone(),
            layouts,
            file,
            broken,
            save_at: None,
            not_saved: None,
            pictures: None,
            films: BTreeMap::new(),
            units: BTreeMap::new(),
            openings: 0,
            revision: 0,
            seen,
            front: None,
            muted: false,
            swipes: true,
            facts: Facts::default(),
            measures: Measures::default(),
            player: None,
            jobs,
            stopping: None,
            writer: letters::writer(),
        }
    }

    fn scan(&mut self, now: Instant) {
        let found = match self.rig.find() {
            Ok(found) => found,
            Err(error) => {
                log::line(format_args!("Decks: not looked for: {error}"));
                return;
            }
        };
        let gone: Vec<String> = self
            .units
            .keys()
            .filter(|name| !found.iter().any(|(known, ..)| known == *name))
            .cloned()
            .collect();
        for name in gone {
            self.rig.close(&name);
            self.units.remove(&name);
            self.revision += 1;
            log::line("Decks: one was unplugged.");
        }
        for (name, model, how) in found {
            let unit = self.units.entry(name).or_insert_with(|| {
                log::line(format_args!("Decks: {} ({how}).", model.name));
                self.revision += 1;
                Unit {
                    model,
                    live: None,
                    opened: 0,
                    problem: None,
                    vendor_app: None,
                    failures: 0,
                    retry_at: None,
                    look_at: now,
                }
            });
            unit.failures = 0;
            unit.retry_at = Some(now);
        }
    }

    /// Opens those the user set and that are not driven yet.
    fn drive(&mut self, now: Instant, orders: &mut Vec<(String, Order)>) {
        for (name, unit) in &mut self.units {
            let Some(layout) = self.layouts.get(name) else {
                if let Some((mut runner, mut panel)) = unit.live.take() {
                    orders.extend(runner.let_go().into_iter().map(|order| (name.clone(), order)));
                    let _ = runner.leave(&mut *panel);
                    self.rig.close(name);
                }
                (unit.problem, unit.vendor_app, unit.retry_at) = (None, None, Some(now));
                continue;
            };
            if unit.live.is_some() && unit.look_at <= now {
                unit.look_at = now + MAKER;
                if let Some(app) = self.rig.vendor_app(unit.model)
                    && let Some((mut runner, mut panel)) = unit.live.take()
                {
                    log::line(format_args!(
                        "Decks: {app} started: the {} is left to it.",
                        unit.model.name
                    ));
                    orders.extend(runner.let_go().into_iter().map(|order| (name.clone(), order)));
                    let _ = runner.leave(&mut *panel);
                    self.rig.close(name);
                    unit.vendor_app = Some(app);
                    (unit.failures, unit.retry_at) = (1, Some(now + MAKER));
                    self.revision += 1;
                }
            }
            if unit.live.is_some() || unit.retry_at.is_none_or(|at| at > now) {
                continue;
            }
            unit.retry_at = None;
            let vendor_app = self.rig.vendor_app(unit.model);
            if vendor_app != unit.vendor_app {
                unit.vendor_app = vendor_app;
                self.revision += 1;
            }
            if let Some(app) = vendor_app {
                if unit.problem.take().is_some() || unit.failures == 0 {
                    log::line(format_args!("Decks: {app} runs and drives the {}.", unit.model.name));
                }
                unit.failures = 1;
                unit.retry_at = Some(now + MAKER);
                continue;
            }
            self.openings += 1;
            unit.opened = self.openings;
            match self.rig.open(name, unit.opened) {
                Ok(panel) => {
                    let mut runner = Runner::new(unit.model, layout.clone(), self.seen, now);
                    if let Some(program) = &self.front {
                        runner.in_front(program, now);
                    }
                    unit.live = Some((runner, panel));
                    unit.look_at = now + MAKER;
                    log::line(format_args!("Decks: the {} is driven.", unit.model.name));
                    self.revision += 1;
                }
                Err(error) => failed(unit, error, now, &mut self.revision),
            }
        }
    }

    /// Draws what changed on each; returns when to look again.
    fn draw(&mut self, now: Instant, orders: &mut Vec<(String, Order)>) -> Option<Instant> {
        let needs = self
            .units
            .values()
            .filter_map(|unit| unit.live.as_ref())
            .map(|(runner, _)| runner.needs());
        let (measured, track) = needs.fold((false, false), |all, one| (all.0 | one.0, all.1 | one.1));
        if measured {
            self.measures.take(now, &mut self.facts);
        } else {
            self.measures = Measures::default();
        }
        if track && self.player.is_none() {
            let jobs = self.jobs.clone();
            self.player = windows_player(move || drop(jobs.send(Job::Music)));
            self.facts.track = self.player.as_mut().and_then(|player| player());
        } else if !track {
            self.player = None;
            self.facts.track = None;
        }
        let (time, milliseconds) = local_time::now();
        self.facts.now = time;
        self.facts.french = language::is_french();
        let into_minute = Duration::from_millis(u64::from(time.second) * 1000 + u64::from(milliseconds));
        let alone = self.rig.alone();
        let (films, folder) = (&mut self.films, self.pictures.as_deref());
        let mut film = |name: &str| {
            let read = || folder.and_then(|folder| pictures::load(folder, name).ok()).map(Rc::new);
            films.entry(name.to_owned()).or_insert_with(read).clone()
        };
        let mut next: Option<Instant> = None;
        let mut soon = |at: Instant| next = Some(next.map_or(at, |next| next.min(at)));
        for (name, unit) in &mut self.units {
            if let Some((runner, panel)) = &mut unit.live {
                orders.extend(runner.time(now).into_iter().map(|order| (name.clone(), order)));
                let mut around = Around {
                    facts: &self.facts,
                    muted: self.muted,
                    into_minute,
                    alone,
                    film: &mut film,
                    writer: &mut *self.writer,
                };
                match runner.draw(&mut **panel, &mut around, now) {
                    Ok(wait) => {
                        unit.failures = 0;
                        unit.problem = None;
                        if let Some(wait) = wait {
                            soon(now + wait);
                        }
                        soon(unit.look_at);
                    }
                    Err(error) => {
                        orders.extend(runner.let_go().into_iter().map(|order| (name.clone(), order)));
                        unit.live = None;
                        self.rig.close(name);
                        failed(unit, error.to_string(), now, &mut self.revision);
                    }
                }
            }
            if let Some(at) = unit
                .retry_at
                .filter(|_| unit.live.is_none() && self.layouts.contains_key(name))
            {
                soon(at);
            }
        }
        if let Some(at) = self.save_at {
            soon(at);
        }
        next
    }

    fn save(&mut self, now: Instant) {
        self.save_at = None;
        let Some(file) = &self.file else { return };
        let why = storage::save(file, &self.layouts).err().map(|error| error.to_string());
        if why == self.not_saved && why.is_none() {
            return;
        }
        if let Some(why) = &why {
            self.save_at = Some(now + SAVE_AGAIN);
            if self.not_saved.is_none() {
                log::line(format_args!("Decks: the user's keys were not saved: {why}"));
            }
        }
        self.not_saved = why;
        self.revision += 1;
    }

    fn edit(&mut self, deck: &str, edit: &Edit, now: Instant) -> Result<(), String> {
        if let Some(broken) = &self.broken {
            return Err(broken.clone());
        }
        let unit = self.units.get_mut(deck).ok_or("this deck is no longer plugged in")?;
        let layout = edit.apply(self.layouts.get(deck), shape_of(unit.model))?;
        if let Edit::Show { profile, page } = edit {
            if let Some((runner, _)) = &mut unit.live {
                runner.go(*profile, *page, now);
            }
            return Ok(());
        }
        if let Edit::Sleep { on } = edit {
            if let Some((runner, _)) = &mut unit.live {
                runner.sleep(*on, now);
            }
            return Ok(());
        }
        self.replace(deck, layout, now);
        Ok(())
    }

    fn replace(&mut self, deck: &str, layout: Option<Layout>, now: Instant) {
        if self.layouts.get(deck) == layout.as_ref() {
            return;
        }
        if let (Some(layout), Some(unit)) = (&layout, self.units.get_mut(deck)) {
            match &mut unit.live {
                Some((runner, _)) => runner.set_layout(layout.clone(), now),
                None => {
                    unit.failures = 0;
                    unit.retry_at = Some(now);
                }
            }
        }
        match layout {
            Some(layout) => drop(self.layouts.insert(deck.to_owned(), layout)),
            None => drop(self.layouts.remove(deck)),
        }
        self.changed(now);
    }

    fn changed(&mut self, now: Instant) {
        // Those no key shows any more are read again if they come back.
        let used: Vec<&str> = self.layouts.values().flat_map(Layout::pictures).collect();
        self.films
            .retain(|name, film| film.is_some() && used.contains(&name.as_str()));
        self.revision += 1;
        self.save_at = Some(now + SAVE);
    }

    fn details(&self, deck: &str, view: View) -> ReplyBody {
        let Some(unit) = self.units.get(deck) else {
            return ReplyBody::Error {
                message: "this deck is no longer plugged in".to_owned(),
            };
        };
        let shown = unit.live.as_ref().map(|(runner, _)| runner.shown());
        let shown = shown.map(|(profile, page)| DeckPlace { profile, page });
        let layout = self.layouts.get(deck);
        let details = match layout {
            Some(layout) => DeckDetails::of(layout, view, shown),
            None => DeckDetails::of(&Layout::empty(), view, shown),
        };
        ReplyBody::Deck(Box::new(DeckDetails {
            deck: deck.to_owned(),
            driven: layout.is_some(),
            works: unit.live.is_some(),
            problem: self
                .broken
                .clone()
                .or(self
                    .not_saved
                    .as_ref()
                    .map(|why| format!("your keys could not be saved: {why}")))
                .or(unit.problem.clone()),
            vendor_app: unit.vendor_app.map(str::to_owned),
            asleep: unit.live.as_ref().is_some_and(|(runner, _)| runner.asleep()),
            can_undo: self.marked.get(deck) != layout,
            ..details
        }))
    }

    fn tell(&self, told: &Mutex<Told>) -> bool {
        let decks: Vec<DeckInfo> = self.units.iter().map(|(name, unit)| info(name, unit.model)).collect();
        let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
        if told.revision == self.revision && told.decks == decks {
            return false;
        }
        let layouts = self.units.keys().filter_map(|name| self.layouts.get(name));
        let per_program = layouts
            .flat_map(|layout| &layout.profiles)
            .any(|profile| !profile.programs.is_empty());
        *told = Told {
            decks,
            revision: self.revision,
            per_program,
        };
        true
    }

    fn leave_all(&mut self) -> Vec<(String, Order)> {
        let mut orders = Vec::new();
        for (name, unit) in &mut self.units {
            if let Some((mut runner, mut panel)) = unit.live.take() {
                orders.extend(runner.let_go().into_iter().map(|order| (name.clone(), order)));
                if let Err(error) = runner.leave(&mut *panel) {
                    log::line(format_args!(
                        "Decks: the {} was not given back: {error}",
                        unit.model.name
                    ));
                }
                self.rig.close(name);
            }
        }
        orders
    }

    /// `false`: stop.
    fn take(
        &mut self,
        job: Job,
        now: Instant,
        orders: &mut Vec<(String, Order)>,
        finished: &mut Vec<Finished>,
    ) -> bool {
        let mut reply = |(client, id): Client, body| finished.push(Finished { client, id, body });
        match job {
            Job::Read { client, deck, view } => reply(client, self.details(&deck, view)),
            Job::Edit {
                client,
                deck,
                view,
                edit,
            } => {
                let edited = self.edit(&deck, &edit, now);
                reply(
                    client,
                    match edited {
                        Ok(()) => {
                            // Opened now, so that the answer says whether it works.
                            self.drive(now, orders);
                            self.details(&deck, view)
                        }
                        Err(message) => ReplyBody::Error { message },
                    },
                );
            }
            Job::Mark => self.marked = self.layouts.clone(),
            Job::Undo { client, deck, view } => {
                self.replace(&deck, self.marked.get(&deck).cloned(), now);
                self.drive(now, orders);
                reply(client, self.details(&deck, view));
            }
            Job::Scan => self.scan(now),
            Job::WokeUp => {
                for unit in self.units.values_mut() {
                    if let Some((runner, _)) = &mut unit.live {
                        runner.forget_drawn();
                    }
                }
                self.scan(now);
            }
            Job::Events { deck, opened, events } => {
                if let Some((runner, _)) = self
                    .units
                    .get_mut(&deck)
                    .filter(|unit| unit.opened == opened)
                    .and_then(|unit| unit.live.as_mut())
                {
                    let before = (runner.shown(), runner.asleep());
                    let swipes = self.swipes;
                    let meant = |event: &Event| swipes || !matches!(event, Event::Swipe { .. });
                    for event in events.into_iter().filter(meant) {
                        orders.extend(runner.event(event, now).into_iter().map(|order| (deck.clone(), order)));
                    }
                    self.revision += u64::from((runner.shown(), runner.asleep()) != before);
                }
            }
            Job::Lost { deck, opened, why } => {
                if let Some(unit) = self
                    .units
                    .get_mut(&deck)
                    .filter(|unit| unit.opened == opened && unit.live.is_some())
                {
                    if let Some((runner, _)) = &mut unit.live {
                        orders.extend(runner.let_go().into_iter().map(|order| (deck.clone(), order)));
                    }
                    unit.live = None;
                    self.rig.close(&deck);
                    failed(unit, why, now, &mut self.revision);
                }
            }
            Job::Own { deck, step } => {
                let live = self.units.get_mut(&deck).and_then(|unit| unit.live.as_mut());
                if let Some((runner, _)) = live {
                    let before = (runner.shown(), runner.asleep());
                    let kept = runner.own_step(&step, now);
                    self.revision += u64::from((runner.shown(), runner.asleep()) != before);
                    if kept {
                        let layout = runner.layout().clone();
                        self.layouts.insert(deck, layout);
                        self.changed(now);
                    }
                }
            }
            Job::Front(program) => {
                for unit in self.units.values_mut() {
                    if let Some((runner, _)) = &mut unit.live {
                        let before = (runner.shown(), runner.asleep());
                        runner.in_front(&program, now);
                        self.revision += u64::from((runner.shown(), runner.asleep()) != before);
                    }
                }
                self.front = Some(program);
            }
            Job::Seen(seen) => {
                self.seen = seen;
                for (name, unit) in &mut self.units {
                    if let Some((runner, _)) = &mut unit.live {
                        orders.extend(
                            runner
                                .set_seen(seen, now)
                                .into_iter()
                                .map(|order| (name.clone(), order)),
                        );
                    }
                }
            }
            Job::Muted(muted) => self.muted = muted,
            Job::Swipes(on) => self.swipes = on,
            Job::Music => self.facts.track = self.player.as_mut().and_then(|player| player()),
            Job::Stop(done) => {
                orders.extend(self.leave_all());
                if self.save_at.is_some() {
                    self.save(now);
                }
                self.stopping = Some(done);
                return false;
            }
        }
        true
    }

    /// Everything due now; returns when to look again.
    fn step(&mut self, now: Instant, orders: &mut Vec<(String, Order)>) -> Option<Instant> {
        if self.save_at.is_some_and(|at| at <= now) {
            self.save(now);
        }
        self.drive(now, orders);
        self.draw(now, orders)
    }
}

fn failed(unit: &mut Unit, error: String, now: Instant, revision: &mut u64) {
    if unit.problem.as_ref() != Some(&error) {
        log::line(format_args!("Decks: the {} does not work: {error}", unit.model.name));
        *revision += 1;
    }
    unit.problem = Some(error);
    unit.failures += 1;
    unit.retry_at = (unit.failures < PATIENCE).then(|| now + AGAIN);
}

fn shape_of(model: &Model) -> Shape {
    Shape {
        keys: model.keys,
        buttons: model.buttons,
        columns: model.columns,
        dials: model.dials,
        releases: model.releases,
    }
}

fn info(name: &str, model: &Model) -> DeckInfo {
    let size = |shape: Option<rigsapp_hid::decks::Shape>| shape.map(|shape| (shape.width, shape.height));
    DeckInfo {
        deck: name.to_owned(),
        name: model.name.to_owned(),
        model: model.id.to_owned(),
        shape: shape_of(model),
        key: size(model.key),
        silent: model.silent.to_vec(),
        dial_screens: model.dial_screens,
        dial_screen: size(model.dial_screen),
        info: size(model.info),
        button_lights: model.button_lights,
        dial_lights: model.dial_lights,
        glow: model.glow > 0,
        touch: model.touch,
        may_lack_dials: model.may_lack_dials(),
    }
}

fn run<R: Rig>(
    mut desk: Desk<R>,
    jobs: &Receiver<Job>,
    finished: &Sender<Finished>,
    told: &Mutex<Told>,
    doer: &Doer,
    wake: &(dyn Fn() + Send + Sync),
) {
    let mut next: Option<Instant> = None;
    loop {
        let first = match next {
            Some(at) => jobs.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let now = Instant::now();
        let (mut orders, mut replies) = (Vec::new(), Vec::new());
        let mut goes_on = match first {
            Ok(job) => desk.take(job, now, &mut orders, &mut replies),
            Err(RecvTimeoutError::Timeout) => true,
            Err(RecvTimeoutError::Disconnected) => false,
        };
        // A slider dragged on the page sends many: drawn once.
        while goes_on && let Ok(job) = jobs.try_recv() {
            goes_on = desk.take(job, now, &mut orders, &mut replies);
        }
        if goes_on {
            next = desk.step(now, &mut orders);
        }
        for (deck, order) in orders {
            doer.follow(&deck, order);
        }
        let answered = !replies.is_empty();
        for reply in replies {
            let _ = finished.send(reply);
        }
        if desk.tell(told) || answered {
            wake();
        }
        if !goes_on {
            doer.stop();
            if let Some(done) = desk.stopping.take() {
                let _ = done.send(());
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests;
