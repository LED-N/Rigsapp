//! The connected lamps of the room: linking them, lighting them the way the user chose, and playing
//! the lights that move. No Win32 here.
//!
//! A thread of its own ([`run`]): a lamp that does not answer keeps nothing else waiting. It
//! sleeps as long as no lamp shows a light that Rigsapp has to move, and nothing on the network is
//! looked for before the user asks.
//!
//! What a lamp keeps by itself stays when the service stops; one that Rigsapp was moving gets its
//! own light back.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::lamps::{Found, LINK_SECONDS, LampLight, Linking, Problem};
use rigsapp_core::light_sync::{Look, beat};
use rigsapp_core::storage;
use rigsapp_devices::lamps::{self, Lamps as Room};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::{LampsDetails, LampsState, ReplyBody};

use crate::app::Wake;
use crate::log;

const SEARCH: Duration = Duration::from_secs(5);
/// Between two tries while the user goes and presses the button.
const TRY: Duration = Duration::from_secs(1);
/// A client that shows the lamps asks this often or less: what is younger answers it.
const FRESH: Duration = Duration::from_millis(1500);
/// Nobody has asked for this long: the page was closed.
const CLOSED: Duration = Duration::from_secs(20);
const STOPS: Duration = Duration::from_secs(5);
/// What fits in a message with room to spare.
const MOST_LAMPS: usize = 60;
const MOST_SCENES: usize = 120;
const MOST_FOUND: usize = 40;

type Client = (ClientId, u32);

pub enum Ask {
    Read,
    Set(BTreeMap<String, LampLight>),
    Follow {
        on: bool,
        left_out: Vec<String>,
    },
    /// Everyone on the network; else at this address, or where their maker says.
    Search {
        at: Option<String>,
        ask_maker: bool,
    },
    Link(String),
    StopLinking,
    Unlink(String),
    Scene(String),
}

enum Job {
    Ask(Client, Ask),
    Found(Found),
    Searched,
    /// The light of all the devices, if there is one.
    Shared(Option<Look>),
    WokeUp,
    /// All of them go off, until the PC wakes up or Rigsapp starts again.
    Off(Sender<()>),
    Stop(Sender<()>),
}

pub struct Finished {
    pub client: ClientId,
    pub id: u32,
    pub body: ReplyBody,
}

pub struct Lamps {
    jobs: Sender<Job>,
    finished: Receiver<Finished>,
    state: Arc<Mutex<LampsState>>,
}

impl Lamps {
    pub fn start(wake: Wake) -> Self {
        let (jobs, inbox) = mpsc::channel();
        let (outbox, finished) = mpsc::channel();
        let state = Arc::new(Mutex::new(LampsState::default()));
        let (own, said) = (jobs.clone(), state.clone());
        let spawned = thread::Builder::new().name("lamps".to_owned()).spawn(move || {
            let file = storage::folder().map(|folder| folder.join("lamps.json"));
            let keeper = Keeper::new(Room::open(file.ok()), own);
            run(keeper, &inbox, &outbox, &said, &*wake);
        });
        if let Err(error) = spawned {
            log::line(format_args!("Lamps: their thread did not start ({error})."));
        }
        Self { jobs, finished, state }
    }

    pub fn state(&self) -> LampsState {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answered with [`ReplyBody::Lamps`] once done ([`Lamps::take_finished`]).
    pub fn ask(&self, client: ClientId, id: u32, ask: Ask) {
        let _ = self.jobs.send(Job::Ask((client, id), ask));
    }

    pub fn set_shared(&self, look: Option<Look>) {
        let _ = self.jobs.send(Job::Shared(look));
    }

    pub fn woke_up(&self) {
        let _ = self.jobs.send(Job::WokeUp);
    }

    pub fn take_finished(&self) -> Vec<Finished> {
        self.finished.try_iter().collect()
    }

    /// Every lamp goes off: the PC does, or sleeps. Waits for it at most this long.
    pub fn turn_off(&self, wait: Duration) {
        let (done, off) = mpsc::channel();
        if self.jobs.send(Job::Off(done)).is_ok() {
            let _ = off.recv_timeout(wait);
        }
    }

    /// Gives back the lamps that Rigsapp was moving.
    pub fn shutdown(self) {
        let (done, stopped) = mpsc::channel();
        if self.jobs.send(Job::Stop(done)).is_ok() {
            let _ = stopped.recv_timeout(STOPS);
        }
    }
}

fn run(
    mut keeper: Keeper,
    jobs: &Receiver<Job>,
    finished: &Sender<Finished>,
    state: &Mutex<LampsState>,
    wake: &(dyn Fn() + Send + Sync),
) {
    let mut next = Some(Instant::now());
    loop {
        let said = LampsState {
            linked: keeper.room.linked().len(),
            revision: keeper.revision,
        };
        let mut before = state.lock().unwrap_or_else(PoisonError::into_inner);
        let news = *before != said;
        *before = said;
        drop(before);
        if news {
            wake();
        }
        let until = next
            .into_iter()
            .chain(keeper.linking.as_ref().map(|linking| linking.next))
            .min();
        let job = match until {
            Some(until) => jobs.recv_timeout(until.saturating_duration_since(Instant::now())),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match job {
            Ok(Job::Ask((client, id), ask)) => {
                let body = match keeper.answer(ask) {
                    Ok(()) => ReplyBody::Lamps(Box::new(keeper.details())),
                    Err(message) => ReplyBody::Error { message },
                };
                let _ = finished.send(Finished { client, id, body });
                wake();
            }
            Ok(Job::Found(found)) => keeper.found(found),
            Ok(Job::Searched) => {
                keeper.searching = false;
                keeper.revision += 1;
            }
            Ok(Job::Shared(look)) => keeper.room.set_shared(look),
            Ok(Job::WokeUp) => keeper.room.woke_up(),
            Ok(Job::Off(done)) => {
                keeper.room.turn_off();
                let _ = done.send(());
            }
            Ok(Job::Stop(done)) => {
                keeper.room.close();
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                keeper.room.close();
                return;
            }
        }
        keeper.try_to_link();
        let ms = u64::try_from(beat().elapsed().as_millis()).unwrap_or(u64::MAX);
        next = keeper.room.play(Instant::now(), ms);
        keeper.log_problems();
    }
}

/// Waiting for a button to be pressed.
struct Waiting {
    found: Found,
    until: Instant,
    next: Instant,
}

struct Keeper {
    room: Room,
    jobs: Sender<Job>,
    /// Answered the last search, not linked.
    found: Vec<Found>,
    searching: bool,
    linking: Option<Waiting>,
    /// Why the last link was not made.
    problem: Option<String>,
    revision: u64,
    asked: Option<Instant>,
    /// Said once in the log, by link.
    problems: BTreeMap<String, Problem>,
}

impl Keeper {
    fn new(room: Room, jobs: Sender<Job>) -> Self {
        Self {
            room,
            jobs,
            found: Vec::new(),
            searching: false,
            linking: None,
            problem: None,
            revision: 0,
            asked: None,
            problems: BTreeMap::new(),
        }
    }

    fn answer(&mut self, ask: Ask) -> Result<(), String> {
        let read = matches!(ask, Ask::Read);
        match ask {
            Ask::Read => {
                // The page just opened: those that were silent are given another chance.
                let opened = self
                    .asked
                    .replace(Instant::now())
                    .is_none_or(|asked| asked.elapsed() > CLOSED);
                self.room.refresh(FRESH, opened);
            }
            Ask::Set(lights) => self.room.set(&lights)?,
            Ask::Follow { on, left_out } => self.room.follow(on, left_out),
            Ask::Search { at, ask_maker } => self.search(at, ask_maker)?,
            Ask::Link(id) => {
                let found = self.found.iter().find(|found| found.id == id).cloned();
                let found = found.or_else(|| self.room.again(&id));
                let found = found.ok_or("this lamp is gone: search again")?;
                let now = Instant::now();
                self.problem = None;
                self.linking = Some(Waiting {
                    until: now + Duration::from_secs(LINK_SECONDS.into()),
                    next: now,
                    found,
                });
                self.try_to_link();
            }
            Ask::StopLinking => self.linking = None,
            Ask::Unlink(id) => {
                self.room.unlink(&id);
                log::line("Lamps: one is no longer linked.");
            }
            Ask::Scene(id) => {
                self.room.play_scene(&id)?;
                // It takes the lamps a moment to be as it says.
                thread::sleep(Duration::from_millis(300));
                self.room.refresh(Duration::ZERO, false);
            }
        }
        if !read {
            self.revision += 1;
        }
        Ok(())
    }

    fn search(&mut self, at: Option<String>, ask_maker: bool) -> Result<(), String> {
        if self.searching {
            return Ok(());
        }
        let jobs = self.jobs.clone();
        let spawned = thread::Builder::new().name("lamp search".to_owned()).spawn(move || {
            let mut tell = |found| {
                let _ = jobs.send(Job::Found(found));
            };
            if let Some(address) = at {
                lamps::at(&address).into_iter().for_each(&mut tell);
            } else if ask_maker {
                lamps::ask_maker().into_iter().for_each(&mut tell);
            } else {
                lamps::search(SEARCH, &mut tell);
            }
            let _ = jobs.send(Job::Searched);
        });
        spawned.map_err(|error| format!("the search did not start: {error}"))?;
        self.found.clear();
        self.problem = None;
        self.searching = true;
        Ok(())
    }

    fn found(&mut self, found: Found) {
        let known = self.found.iter().any(|other| other.id == found.id);
        if !known && self.found.len() < MOST_FOUND {
            log::line(format_args!("Lamps: {:?} answered the search.", found.brand));
            self.found.push(found);
            self.revision += 1;
        }
    }

    fn try_to_link(&mut self) {
        let Some(waiting) = self.linking.as_mut().filter(|waiting| Instant::now() >= waiting.next) else {
            return;
        };
        waiting.next = Instant::now() + TRY;
        let late = Instant::now() >= waiting.until;
        match lamps::pair(&waiting.found) {
            Ok(Some(link)) => {
                log::line(format_args!("Lamps: {:?} is linked.", waiting.found.brand));
                self.linking = None;
                self.room.add(link);
                self.room.refresh(Duration::ZERO, true);
                self.revision += 1;
            }
            Ok(None) if !late => {}
            // Slow to answer, perhaps: until the time is over.
            Err(_) if !late => {}
            other => {
                self.problem = Some(other.err().unwrap_or_else(|| "its button was not pressed".to_owned()));
                self.linking = None;
                self.revision += 1;
            }
        }
    }

    fn log_problems(&mut self) {
        for news in self.room.take_news() {
            log::line(format_args!("Lamps: {news}"));
        }
        for linked in self.room.linked() {
            let known = self.problems.get(&linked.id).copied();
            if known == linked.problem {
                continue;
            }
            match linked.problem {
                Some(problem) => {
                    log::line(format_args!("Lamps: {:?}: {problem:?}.", linked.brand));
                    self.problems.insert(linked.id, problem);
                }
                None => {
                    log::line(format_args!("Lamps: {:?} answers again.", linked.brand));
                    self.problems.remove(&linked.id);
                }
            }
        }
    }

    fn details(&self) -> LampsDetails {
        let linked = self.room.linked();
        let choice = self.room.choice();
        let mut lamps = self.room.lamps();
        lamps.truncate(MOST_LAMPS);
        let mut scenes = self.room.scenes();
        scenes.truncate(MOST_SCENES);
        let new = self
            .found
            .iter()
            .filter(|found| !linked.iter().any(|link| link.id == found.id && link.problem.is_none()));
        LampsDetails {
            found: new.cloned().collect(),
            linked,
            lamps,
            scenes,
            follow: choice.follow,
            left_out: choice.left_out.iter().cloned().collect(),
            searching: self.searching,
            linking: self.linking.as_ref().map(|waiting| Linking {
                id: waiting.found.id.clone(),
                brand: waiting.found.brand,
                seconds_left: u8::try_from(waiting.until.saturating_duration_since(Instant::now()).as_secs())
                    .unwrap_or(LINK_SECONDS),
            }),
            problem: self.problem.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::lamps::Brand;

    use super::*;

    fn found(id: &str, brand: Brand, host: &str) -> Found {
        Found {
            id: id.to_owned(),
            brand,
            name: "Lamp".to_owned(),
            host: host.to_owned(),
        }
    }

    #[test]
    fn a_lamp_without_a_button_is_linked_at_once() {
        let (jobs, _inbox) = mpsc::channel();
        let mut keeper = Keeper::new(Room::open(None), jobs);
        assert!(keeper.answer(Ask::Link("govee-1".to_owned())).is_err(), "never found");
        keeper.found(found("govee-1", Brand::Govee, "127.0.0.1:4003"));
        keeper.found(found("govee-1", Brand::Govee, "127.0.0.1:4003"));
        assert_eq!(keeper.details().found.len(), 1);
        keeper.answer(Ask::Link("govee-1".to_owned())).unwrap();
        let details = keeper.details();
        assert_eq!((details.linked.len(), details.linking), (1, None));
        keeper.answer(Ask::Unlink("govee-1".to_owned())).unwrap();
        assert!(keeper.details().linked.is_empty());
    }

    #[test]
    fn a_button_is_waited_for_then_given_up() {
        let (jobs, _inbox) = mpsc::channel();
        let mut keeper = Keeper::new(Room::open(None), jobs);
        // Nothing answers there.
        keeper.found(found("hue-1", Brand::Hue, "127.0.0.1:9"));
        keeper.answer(Ask::Link("hue-1".to_owned())).unwrap();
        assert!(
            keeper
                .details()
                .linking
                .is_some_and(|linking| linking.seconds_left >= 50)
        );
        let waiting = keeper.linking.as_mut().unwrap();
        (waiting.until, waiting.next) = (Instant::now(), Instant::now());
        keeper.try_to_link();
        let details = keeper.details();
        assert!(details.linking.is_none() && details.problem.is_some());
        keeper.found(found("hue-2", Brand::Hue, "8.8.8.8:443"));
        keeper.answer(Ask::Link("hue-2".to_owned())).unwrap();
        keeper.answer(Ask::StopLinking).unwrap();
        assert!(keeper.details().linking.is_none());
    }

    #[test]
    fn the_thread_answers_and_stops() {
        let lamps = Lamps::start(Arc::new(|| {}));
        assert_eq!(lamps.state().linked, 0);
        lamps.shutdown();
    }
}
