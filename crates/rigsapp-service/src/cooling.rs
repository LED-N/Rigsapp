//! Fans, pumps and coolers: turns them the way the user chose, and gives them back when the
//! service stops. No Win32 here.
//!
//! A thread of its own ([`run`]): a cooler that hangs keeps nothing else waiting. It wakes up every
//! 2 s while at least one fan is driven, and sleeps otherwise, unless a client asks how things
//! are.
//!
//! What a cooler does without Rigsapp differs from one to the other (`rigsapp_core::cooling::Left`):
//! everything is released when the service stops, for whatever reason that lets it say so.
//!
//! The same thread has those with lights show what was chosen for them (`crate::light_sync`),
//! always after the speeds: a light never delays a fan by more than its own few packets.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::cooling::{self, Channel, Choice, Choices, Follower, Heat, Left, Mode, Order, Place};
use rigsapp_core::light_sync::{self, Chosen, beat};
use rigsapp_core::storage;
use rigsapp_devices::cooling::{HelperState, Lamp, Look, Machine, Moment, Pc};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::{CoolingDetails, FanHelper, ReplyBody};

use crate::app::Wake;
use crate::log;

const TICK: Duration = Duration::from_secs(2);
/// A look this recent answers a client.
const FRESH: Duration = Duration::from_millis(1500);
/// Every so many ticks, everything is asked for again: a device may have been reset, or the
/// helper restarted.
const AGAIN: u32 = 5;
/// Ticks during which a helper that starts after the service is still waited for.
const LATE: u32 = 60;
/// Nobody has asked for this long: the page is closed.
const CLOSED: Duration = Duration::from_secs(20);
const THREAD: &str = "cooling";
const STOPS: Duration = Duration::from_secs(5);

/// Where a panic of the service asks for the fans to be given back ([`release_now`]).
static RUNNING: OnceLock<Sender<Job>> = OnceLock::new();

type Client = (ClientId, u32);

enum Job {
    Read(Client),
    Set {
        client: Client,
        unit: String,
        channel: String,
        choice: Choice,
    },
    Mark,
    Undo(Client),
    Scan,
    WokeUp,
    Lights(Box<Chosen>),
    ScreenSeen(bool),
    Stop(Sender<()>),
}

pub struct Finished {
    pub client: ClientId,
    pub id: u32,
    pub body: ReplyBody,
}

pub struct Cooling {
    jobs: Sender<Job>,
    finished: Receiver<Finished>,
    shared: Arc<Shared>,
}

/// What the thread says without being asked.
#[derive(Default)]
struct Shared {
    present: AtomicBool,
    lamps: Mutex<Vec<Lamp>>,
}

impl Cooling {
    pub fn start(wake: Wake) -> Self {
        let (jobs, inbox) = mpsc::channel();
        let (outbox, finished) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let said = shared.clone();
        let spawned = thread::Builder::new().name(THREAD.to_owned()).spawn(move || {
            let file = storage::folder().map(|folder| folder.join("cooling.json"));
            let regulator = Regulator::new(Pc::new(), file.ok());
            run(regulator, &inbox, &outbox, &said, &*wake);
        });
        if let Err(error) = spawned {
            log::line(format_args!("Cooling: its thread did not start ({error})."));
        }
        let _ = RUNNING.set(jobs.clone());
        let _ = jobs.send(Job::Scan);
        Self { jobs, finished, shared }
    }

    /// Whether there is anything to show.
    pub fn present(&self) -> bool {
        self.shared.present.load(Ordering::Relaxed)
    }

    /// Has those with lights show what the user chose for them, or no longer.
    pub fn set_lights(&self, chosen: Chosen) {
        let _ = self.jobs.send(Job::Lights(Box::new(chosen)));
    }

    /// Whether anyone may be looking: lights only move then.
    pub fn screen_seen(&self, seen: bool) {
        let _ = self.jobs.send(Job::ScreenSeen(seen));
    }

    /// Those with lights, as the light of every device sees them.
    pub fn followers(&self, look: &light_sync::Look) -> Vec<light_sync::Follower> {
        let lamps = self.shared.lamps.lock().unwrap_or_else(PoisonError::into_inner);
        lamps.iter().filter_map(|lamp| lamp.follower(look)).collect()
    }

    /// The same, as parts of the PC that have a light each.
    pub fn parts(&self) -> Vec<light_sync::LitPart> {
        let lamps = self.shared.lamps.lock().unwrap_or_else(PoisonError::into_inner);
        lamps.iter().map(Lamp::part).collect()
    }

    pub fn read(&self, client: ClientId, id: u32) {
        let _ = self.jobs.send(Job::Read((client, id)));
    }

    pub fn set(&self, client: ClientId, id: u32, unit: String, channel: String, choice: Choice) -> Result<(), String> {
        if let Mode::Curve { points } = &choice.mode
            && !cooling::valid_curve(points)
        {
            return Err("a curve has 2 to 8 points, and never goes down".to_owned());
        }
        let _ = self.jobs.send(Job::Set {
            client: (client, id),
            unit,
            channel,
            choice,
        });
        Ok(())
    }

    pub fn mark(&self) {
        let _ = self.jobs.send(Job::Mark);
    }

    pub fn undo(&self, client: ClientId, id: u32) {
        let _ = self.jobs.send(Job::Undo((client, id)));
    }

    /// Something was plugged in or out, or the helper was installed.
    pub fn scan(&self) {
        let _ = self.jobs.send(Job::Scan);
    }

    pub fn woke_up(&self) {
        let _ = self.jobs.send(Job::WokeUp);
    }

    pub fn take_finished(&self) -> Vec<Finished> {
        self.finished.try_iter().collect()
    }

    /// Gives every fan back.
    pub fn shutdown(self) {
        stop(&self.jobs, STOPS);
    }
}

fn stop(jobs: &Sender<Job>, wait: Duration) {
    let (done, stopped) = mpsc::channel();
    if jobs.send(Job::Stop(done)).is_ok() {
        let _ = stopped.recv_timeout(wait);
    }
}

/// The service is about to end on a panic: the fans first, if it is not theirs.
pub fn release_now() {
    if thread::current().name() != Some(THREAD)
        && let Some(jobs) = RUNNING.get()
    {
        stop(jobs, TICK);
    }
}

fn run<M: Machine>(
    mut regulator: Regulator<M>,
    jobs: &Receiver<Job>,
    finished: &Sender<Finished>,
    shared: &Shared,
    wake: &(dyn Fn() + Send + Sync),
) {
    let reply = |(client, id): Client, body: ReplyBody| {
        let _ = finished.send(Finished { client, id, body });
        wake();
    };
    let mut next = Instant::now();
    let mut lights = Lights::default();
    loop {
        let look_at = regulator.awake().then_some(next);
        let rest_at = regulator.looked.filter(|_| look_at.is_none() && !regulator.rested);
        let rest_at = rest_at.map(|looked| looked + CLOSED);
        let job = match [look_at, lights.next, rest_at].into_iter().flatten().min() {
            Some(until) => jobs.recv_timeout(until.saturating_duration_since(Instant::now())),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match job {
            Ok(Job::Read(client)) => {
                if regulator.looked.is_none_or(|looked| looked.elapsed() > FRESH) {
                    regulator.tick();
                    next = Instant::now() + TICK;
                }
                reply(client, ReplyBody::Cooling(Box::new(regulator.details())));
            }
            Ok(Job::Set {
                client,
                unit,
                channel,
                choice,
            }) => {
                let body = match regulator.choose(&unit, &channel, choice) {
                    Ok(()) => ReplyBody::Cooling(Box::new(regulator.details())),
                    Err(message) => ReplyBody::Error { message },
                };
                reply(client, body);
            }
            Ok(Job::Mark) => regulator.marked = Some(regulator.choices.clone()),
            Ok(Job::Undo(client)) => {
                regulator.undo();
                reply(client, ReplyBody::Cooling(Box::new(regulator.details())));
            }
            Ok(Job::Scan) => {
                regulator.machine.scan();
                regulator.forget_sent();
                next = Instant::now();
            }
            Ok(Job::WokeUp) => {
                regulator.machine.woke_up();
                regulator.forget_sent();
                next = Instant::now();
            }
            Ok(Job::Lights(chosen)) => lights.chosen = *chosen,
            Ok(Job::ScreenSeen(seen)) => lights.unseen = !seen,
            Ok(Job::Stop(done)) => {
                regulator.release_all();
                regulator.save();
                lights.end(&mut regulator.machine);
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                regulator.release_all();
                lights.end(&mut regulator.machine);
                return;
            }
        }
        if rest_at.is_some_and(|at| Instant::now() >= at) {
            regulator.machine.rest();
            regulator.rested = true;
        }
        // The fans first, however many jobs or lights there are.
        if regulator.awake() && Instant::now() >= next {
            regulator.tick();
            next = Instant::now() + TICK;
        }
        lights.show(&mut regulator.machine);
        let any = regulator.machine.any();
        let mut news = shared.present.swap(any, Ordering::Relaxed) != any;
        let lamps = regulator.machine.lamps();
        let mut said = shared.lamps.lock().unwrap_or_else(PoisonError::into_inner);
        if *said != lamps {
            *said = lamps;
            news = true;
        }
        drop(said);
        if news {
            wake();
        }
    }
}

/// The lights of those of this thread.
#[derive(Default)]
struct Lights {
    chosen: Chosen,
    unseen: bool,
    /// The clock of the lights, where it stood when someone last looked.
    ms: u64,
    /// When the next picture is due.
    next: Option<Instant>,
}

impl Lights {
    fn show<M: Machine>(&mut self, machine: &mut M) {
        if !self.unseen {
            self.ms = u64::try_from(beat().elapsed().as_millis()).unwrap_or(u64::MAX);
        }
        let shown = machine.light(&Moment {
            chosen: &self.chosen,
            now: Instant::now(),
            ms: self.ms,
            seen: !self.unseen,
        });
        self.next = shown.next;
        for (name, problem) in shown.problems {
            log::line(format_args!("Cooling: \"{name}\" does not take its light: {problem}."));
        }
    }

    fn end<M: Machine>(&mut self, machine: &mut M) {
        self.chosen = Chosen::default();
        self.show(machine);
    }
}

/// A fan driven now.
#[derive(Default)]
struct Driven {
    follower: Follower,
    sent: Option<Order>,
}

struct Regulator<M> {
    machine: M,
    file: Option<PathBuf>,
    choices: Choices,
    /// Those when the client opened its page.
    marked: Option<Choices>,
    unsaved: bool,
    look: Look,
    looked: Option<Instant>,
    /// Since the last look.
    rested: bool,
    ticks: u32,
    driven: BTreeMap<(String, String), Driven>,
    /// Said once in the log, by unit.
    problems: BTreeMap<String, String>,
}

impl<M: Machine> Regulator<M> {
    fn new(machine: M, file: Option<PathBuf>) -> Self {
        let choices = file
            .as_ref()
            .map_or_else(Choices::new, |file| storage::load_mended(file, 256 * 1024));
        Self {
            machine,
            file,
            choices,
            marked: None,
            unsaved: false,
            look: Look::default(),
            looked: None,
            rested: false,
            ticks: 0,
            driven: BTreeMap::new(),
            problems: BTreeMap::new(),
        }
    }

    /// Whether [`Regulator::tick`] is needed without anybody asking.
    fn awake(&self) -> bool {
        self.unsaved || !self.driven.is_empty() || (self.wanted() && (self.machine.any() || self.ticks < LATE))
    }

    fn wanted(&self) -> bool {
        self.choices
            .values()
            .flat_map(BTreeMap::values)
            .any(|choice| choice.mode != Mode::Own)
    }

    /// Looks at everything, and turns each fan as its temperature asks.
    fn tick(&mut self) {
        if !self.machine.any() {
            self.machine.scan();
        }
        self.look = self.machine.look();
        self.looked = Some(Instant::now());
        self.rested = false;
        self.ticks = self.ticks.wrapping_add(1);
        self.regulate();
        self.save();
        for unit in &self.look.units {
            let Some(problem) = &unit.problem else {
                self.problems.remove(&unit.key);
                continue;
            };
            if self.problems.get(&unit.key) != Some(problem) {
                log::line(format_args!("Cooling: \"{}\": {problem}.", unit.name));
                self.problems.insert(unit.key.clone(), problem.clone());
            }
        }
    }

    fn regulate(&mut self) {
        let mut there = Vec::new();
        for unit in &self.look.units {
            if unit.vendor_app.is_some() {
                continue;
            }
            let heat = Heat {
                processor: self.look.processor_c,
                graphics: self.look.graphics_c,
                liquid: unit.liquid_c,
                probes: &unit.probes,
            };
            // A hub that forgets what it was told a few seconds after silence.
            let again = self.ticks % AGAIN == 0 || (unit.place == Place::Usb && unit.left == Left::ItsOwn);
            let mut orders = Vec::new();
            let mut changed = false;
            for channel in &unit.channels {
                let at = (unit.key.clone(), channel.id.clone());
                let choice = self.choices.get(&unit.key).and_then(|of| of.get(&channel.id));
                let choice = choice.filter(|choice| choice.mode != Mode::Own && channel.settable);
                let Some(choice) = choice else {
                    if self.driven.contains_key(&at) {
                        orders.push((channel.id.clone(), Order::Own));
                        changed = true;
                    }
                    continue;
                };
                let driven = self.driven.entry(at.clone()).or_default();
                there.push(at);
                let order = driven.follower.order(unit, channel, choice, &heat);
                changed |= driven.sent.as_ref() != Some(&order);
                orders.push((channel.id.clone(), order));
            }
            if orders.is_empty() || !(changed || again) {
                // Nothing new: what they do now stays.
                continue;
            }
            match self.machine.order(&unit.key, &orders) {
                Ok(()) => {
                    for (channel, order) in orders {
                        let at = (unit.key.clone(), channel);
                        if order == Order::Own {
                            self.driven.remove(&at);
                        } else if let Some(driven) = self.driven.get_mut(&at) {
                            driven.sent = Some(order);
                        }
                    }
                }
                Err(problem) => {
                    if self.problems.get(&unit.key) != Some(&problem) {
                        log::line(format_args!("Cooling: \"{}\" not set: {problem}.", unit.name));
                        self.problems.insert(unit.key.clone(), problem);
                    }
                    // Still to give back, or to set, at the next tick.
                    there.extend(orders.into_iter().map(|(channel, _)| (unit.key.clone(), channel)));
                }
            }
        }
        // Unplugged, or its maker's program took it. One that did not answer this time is kept.
        let silent = |unit: &str| self.look.units.iter().any(|u| u.key == unit && u.problem.is_some());
        self.driven.retain(|at, _| there.contains(at) || silent(&at.0));
    }

    fn choose(&mut self, unit: &str, channel: &str, mut choice: Choice) -> Result<(), String> {
        let of = self
            .look
            .units
            .iter()
            .find(|of| of.key == unit)
            .ok_or("this cooler is gone")?;
        if let Some(app) = &of.vendor_app {
            return Err(format!("{app} is running and drives it: quit it first"));
        }
        let settable = |of: &Channel| of.id == channel && of.settable;
        if !of.channels.iter().any(settable) {
            return Err("this fan cannot be set".to_owned());
        }
        choice.name = choice
            .name
            .map(|name| {
                name.trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(40)
                    .collect::<String>()
            })
            .filter(|name| !name.is_empty());
        let of_unit = self.choices.entry(unit.to_owned()).or_default();
        if choice == Choice::default() {
            of_unit.remove(channel);
        } else {
            of_unit.insert(channel.to_owned(), choice);
        }
        self.choices.retain(|_, of| !of.is_empty());
        self.unsaved = true;
        self.regulate();
        Ok(())
    }

    fn undo(&mut self) {
        if let Some(marked) = &self.marked
            && self.choices != *marked
        {
            self.choices.clone_from(marked);
            self.unsaved = true;
            self.regulate();
        }
    }

    fn save(&mut self) {
        if !self.unsaved {
            return;
        }
        self.unsaved = false;
        let Some(file) = &self.file else { return };
        if let Err(error) = storage::save(file, &self.choices) {
            log::line(format_args!("Cooling: the choices could not be saved ({error})."));
        }
    }

    fn forget_sent(&mut self) {
        for driven in self.driven.values_mut() {
            driven.sent = None;
        }
    }

    fn release_all(&mut self) {
        let mut units: Vec<String> = std::mem::take(&mut self.driven)
            .into_keys()
            .map(|(unit, _)| unit)
            .collect();
        units.dedup();
        for unit in units {
            match self.machine.release(&unit) {
                Ok(()) => log::line("Cooling: fans given back."),
                Err(problem) => log::line(format_args!("Cooling: fans not given back: {problem}.")),
            }
        }
    }

    fn details(&self) -> CoolingDetails {
        CoolingDetails {
            processor_c: self.look.processor_c,
            processor_w: self.look.processor_w,
            board_c: self.look.board_c,
            memory_c: self.look.memory_c,
            graphics_c: self.look.graphics_c,
            helper: match self.look.helper {
                HelperState::Absent => FanHelper::Absent,
                HelperState::GraphicsOnly => FanHelper::GraphicsOnly,
                HelperState::UnknownBoard => FanHelper::UnknownBoard,
                HelperState::Ready => FanHelper::Ready,
                HelperState::Outdated => FanHelper::Outdated,
            },
            units: self.look.units.clone(),
            choices: self.choices.clone(),
            can_undo: self.marked.as_ref().is_some_and(|marked| *marked != self.choices),
        }
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::cooling::Unit;
    use rigsapp_devices::cooling::Shown;

    use super::*;

    #[derive(Default)]
    struct Invented {
        processor: f32,
        vendor_app: Option<String>,
        broken: bool,
        orders: Vec<(String, Order)>,
        released: usize,
        /// In order: "look", "order", "release", "light", "dark".
        done: Arc<Mutex<Vec<&'static str>>>,
        /// Between two pictures.
        moving: Option<Duration>,
    }

    impl Machine for Invented {
        fn scan(&mut self) {}

        fn any(&self) -> bool {
            true
        }

        fn look(&mut self) -> Look {
            self.done.lock().unwrap().push("look");
            let channel = |id: &str| Channel {
                id: id.to_owned(),
                pump: false,
                name: None,
                number: 1,
                rpm: Some(800),
                speed: Some(40),
                least: 20,
                settable: true,
                stalled: false,
                unmoved: false,
            };
            Look {
                processor_c: Some(self.processor),
                units: vec![Unit {
                    key: "hub".to_owned(),
                    name: "Hub".to_owned(),
                    place: Place::Usb,
                    left: Left::Steady,
                    follows_liquid: false,
                    loses_lights: false,
                    liquid_c: None,
                    probes: Vec::new(),
                    channels: vec![channel("1"), channel("2")],
                    vendor_app: self.vendor_app.clone(),
                    problem: None,
                }],
                ..Default::default()
            }
        }

        fn order(&mut self, _: &str, orders: &[(String, Order)]) -> Result<(), String> {
            if self.broken {
                return Err("no answer".to_owned());
            }
            self.done.lock().unwrap().push("order");
            self.orders.extend_from_slice(orders);
            Ok(())
        }

        fn release(&mut self, _: &str) -> Result<(), String> {
            self.done.lock().unwrap().push("release");
            self.released += 1;
            Ok(())
        }

        fn woke_up(&mut self) {}

        fn lamps(&self) -> Vec<Lamp> {
            Vec::new()
        }

        fn light(&mut self, at: &Moment<'_>) -> Shown {
            self.done
                .lock()
                .unwrap()
                .push(if at.chosen.sync.on { "light" } else { "dark" });
            Shown {
                next: self.moving.filter(|_| at.chosen.sync.on).map(|moving| at.now + moving),
                problems: Vec::new(),
            }
        }
    }

    fn regulator() -> Regulator<Invented> {
        let mut regulator = Regulator::new(
            Invented {
                processor: 40.0,
                ..Default::default()
            },
            None,
        );
        regulator.tick();
        regulator
    }

    fn mode(mode: Mode) -> Choice {
        Choice {
            mode,
            ..Default::default()
        }
    }

    #[test]
    fn only_the_fans_chosen_are_driven_and_all_are_given_back() {
        let mut regulator = regulator();
        assert!(!regulator.awake(), "asleep while nothing is chosen");
        regulator.choose("hub", "1", mode(Mode::Balanced)).unwrap();
        assert_eq!(regulator.machine.orders, [("1".to_owned(), Order::Speed(30))]);
        regulator.tick();
        assert_eq!(regulator.machine.orders.len(), 1, "nothing new to say");
        regulator.machine.processor = 97.0;
        regulator.tick();
        assert_eq!(
            regulator.machine.orders.last(),
            Some(&("1".to_owned(), Order::Speed(100)))
        );
        assert!(regulator.awake());
        regulator.release_all();
        assert_eq!(regulator.machine.released, 1);
    }

    #[test]
    fn a_choice_is_undone() {
        let mut regulator = regulator();
        regulator.marked = Some(regulator.choices.clone());
        regulator.choose("hub", "2", mode(Mode::Fixed { speed: 5 })).unwrap();
        assert_eq!(regulator.machine.orders, [("2".to_owned(), Order::Speed(20))]);
        assert!(regulator.details().can_undo);
        regulator.undo();
        assert_eq!(regulator.machine.orders.last(), Some(&("2".to_owned(), Order::Own)));
        regulator.save();
        assert!(!regulator.details().can_undo && !regulator.awake());
    }

    #[test]
    fn a_fan_that_could_not_be_given_back_is_tried_again() {
        let mut regulator = regulator();
        regulator.choose("hub", "1", mode(Mode::Quiet)).unwrap();
        regulator.machine.broken = true;
        regulator.choose("hub", "1", Choice::default()).unwrap();
        assert!(regulator.awake());
        regulator.machine.broken = false;
        regulator.tick();
        assert_eq!(regulator.machine.orders.last(), Some(&("1".to_owned(), Order::Own)));
        assert!(!regulator.awake());
    }

    #[test]
    fn the_makers_program_has_the_last_word() {
        let mut regulator = regulator();
        regulator.choose("hub", "1", mode(Mode::Fast)).unwrap();
        let before = regulator.machine.orders.len();
        regulator.machine.vendor_app = Some("iCUE".to_owned());
        regulator.machine.processor = 80.0;
        regulator.tick();
        assert_eq!(regulator.machine.orders.len(), before);
        assert!(regulator.choose("hub", "1", mode(Mode::Quiet)).is_err());
        assert!(regulator.wanted(), "the choice is kept for later");
    }

    #[test]
    fn moving_lights_never_hold_the_fans_back() {
        let mut regulator = regulator();
        regulator.choose("hub", "1", mode(Mode::Balanced)).unwrap();
        regulator.machine.moving = Some(Duration::from_millis(5));
        let done = Arc::clone(&regulator.machine.done);
        done.lock().unwrap().clear();
        let (jobs, inbox) = mpsc::channel();
        let (finished, _replies) = mpsc::channel();
        let mut chosen = Box::<Chosen>::default();
        chosen.sync.on = true;
        let thread = thread::spawn(move || run(regulator, &inbox, &finished, &Shared::default(), &|| {}));
        jobs.send(Job::Lights(chosen)).unwrap();
        thread::sleep(TICK + Duration::from_millis(300));
        stop(&jobs, STOPS);
        thread.join().unwrap();

        let done = done.lock().unwrap();
        let count = |what: &str| done.iter().filter(|&&one| one == what).count();
        assert_eq!(count("look"), 2, "at once, then 2 s later: {done:?}");
        assert!(count("light") > 20, "{done:?}");
        assert_eq!(done[done.len() - 2..], ["release", "dark"], "the fans first");
    }
}
