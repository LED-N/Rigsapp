//! What Rigsapp does for a Corsair device while it drives it: a thread for each device, asleep
//! until its next picture, its next sign of life, a press, or a change of the user's.
//!
//! The device forgets everything when it is turned off, or when nobody calls it for a while: the
//! driver notices when it answers again, and gives it everything back.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::light_sync::beat;
use rigsapp_hid::Transport;
use rigsapp_hid::corsair_bragi::keys::{self, BUTTONS, KEYS, LIGHT_KEY, LOCK_KEY};
use rigsapp_hid::corsair_bragi::models::{Model, Role};
use rigsapp_hid::corsair_bragi::{self as bragi, Bragi, DPI, DPI_STEPS, Heard, dpi_step, lights};
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::logitech_hidpp20::Light;
use rigsapp_hid::logitech_hidpp20::options::DeviceOption;

use super::{Found, change_depths, has_dpi, is_driven};
use crate::logitech::{Device, Wanted};
use crate::razer::SNIPER_DPI;

/// A device in software mode wants to hear from the program this often; the documentation says
/// 20 s by cable and 10 s by radio.
const SIGN_OF_LIFE: Duration = Duration::from_secs(10);
/// Once it stopped answering: a receiver says when it comes back, but it may be missed.
const TRY_AGAIN: Duration = Duration::from_secs(20);
/// A device that just came back is left alone for a moment.
const SETTLE: Duration = Duration::from_millis(500);
/// The longest wait of a stopping program for a device.
const STOP_WAIT: Duration = Duration::from_secs(2);
const STACK_SIZE: usize = 256 * 1024;
const LISTENER_STACK_SIZE: usize = 64 * 1024;

/// What a button does to the DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DpiMove {
    Next,
    Up,
    Down,
    /// A low DPI while the button is held (`true`), then the one before.
    Sniper(bool),
}

/// What a driver tells the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// Every control held now that the service answers for.
    Held(Vec<u16>),
    /// The dial turned by a notch.
    Turned(u16),
    /// For the log.
    Said(String),
    /// It is back, or no longer answers.
    There(bool),
}

enum Order {
    Give(Box<Wanted>),
    Dpi(DpiMove),
    Seen(bool),
    Heard(Vec<u8>),
    /// Back to its own ways, its receiver too when it is the last one behind it.
    Stop {
        receiver: bool,
        done: Sender<()>,
    },
}

pub(super) struct Session<T: Transport> {
    device: Bragi<T>,
    /// What it is behind.
    receiver: Option<Bragi<T>>,
    model: &'static Model,
    target: u8,
    radio_keyboard: bool,
    dialect: bragi::Dialect,
    /// Every setting it has, with its value before the user's.
    options: Vec<DeviceOption>,
    wanted: Wanted,
    /// The DPI in use, and the one to go back to.
    dpi: u16,
    before_sniper: Option<u16>,
    awake: bool,
    seen: bool,
    lit: bool,
    /// The keys were given depths: they get theirs back when the user no longer wants any.
    deepened: bool,
    /// The clock of the moving lights starts here, for every device.
    started: Instant,
    next_sign: Instant,
    next_picture: Option<Instant>,
    held: Vec<u16>,
}

impl<T: Transport> Session<T> {
    fn new(
        found: &Found,
        device: Bragi<T>,
        receiver: Option<Bragi<T>>,
        options: Vec<DeviceOption>,
        now: Instant,
    ) -> Self {
        let dpi = number(&options, &Wanted::default(), DPI);
        Self {
            device,
            receiver,
            model: found.model,
            target: found.target,
            radio_keyboard: found.is_radio_keyboard(),
            dialect: found.dialect,
            options,
            wanted: Wanted::default(),
            dpi: dpi.unwrap_or_default(),
            before_sniper: None,
            awake: false,
            seen: true,
            lit: false,
            deepened: false,
            started: beat().min(now),
            next_sign: now,
            next_picture: None,
            held: Vec::new(),
        }
    }

    fn number(&self, id: &str) -> Option<u16> {
        number(&self.options, &self.wanted, id)
    }

    /// What the user wants from now on; returns what the device refused.
    fn give(&mut self, wanted: Wanted, now: Instant) -> Vec<String> {
        let before = std::mem::replace(&mut self.wanted, wanted);
        if let Some(dpi) = self.number(DPI)
            && (!self.awake || number(&self.options, &before, DPI) != Some(dpi))
        {
            self.dpi = dpi;
            self.before_sniper = None;
        }
        let only_light = Wanted {
            light: self.wanted.light.clone(),
            ..before
        } == self.wanted;
        if self.awake && only_light {
            return self.show(now).err().into_iter().collect();
        }
        self.engage(now)
    }

    /// Takes the device in hand, and gives it everything.
    fn engage(&mut self, now: Instant) -> Vec<String> {
        self.awake = false;
        self.lit = false;
        self.next_picture = None;
        self.next_sign = now + TRY_AGAIN;
        if let Some(receiver) = &mut self.receiver
            && let Err(error) = receiver.drive(false)
            && !bragi::is_silence(&error)
        {
            return vec![format!("its receiver: {error}")];
        }
        match self.device.drive(self.radio_keyboard) {
            Ok(()) => {}
            Err(error) if bragi::is_silence(&error) => return Vec::new(),
            Err(error) => return vec![error.to_string()],
        }
        self.awake = true;
        self.next_sign = now + SIGN_OF_LIFE;
        let mut refused = Vec::new();
        for (id, value) in &self.wanted.options {
            // The DPI may have been changed with a button since.
            if bragi::is_kept_by_rigsapp(id) || id == DPI {
                continue;
            }
            if let Some(option) = self.options.iter().find(|option| option.id == *id)
                && let Err(error) = self.device.set_option(self.model, option, *value)
            {
                refused.push(format!("{id}: {error}"));
            }
        }
        if has_dpi(self.model)
            && let Err(error) = self.device.set_dpi(self.model, self.dpi)
        {
            refused.push(format!("dpi: {error}"));
        }
        let told = self.told();
        if let Err(error) = self.device.assign(self.model, &told) {
            refused.push(format!("buttons: {error}"));
        }
        if self.deepened || !self.wanted.depths.is_empty() {
            self.deepened = !self.wanted.depths.is_empty();
            let mut depths = keys::depths(self.model);
            change_depths(&mut depths, &self.wanted.depths);
            if let Err(error) = self.device.set_depths(self.model, &depths) {
                refused.push(format!("depth of the keys: {error}"));
            }
        }
        if lights::lights(self.model).is_some() {
            match self.device.open_lights(self.model) {
                Ok(true) => {
                    self.lit = true;
                    refused.extend(self.show(now).err());
                }
                Ok(false) => refused.push("lights: it does not take colours".to_owned()),
                Err(error) => refused.push(format!("lights: {error}")),
            }
        }
        refused
    }

    /// The controls whose presses come here: those with a job, and those the device leaves to
    /// the program.
    fn told(&self) -> Vec<u16> {
        let own = |control: &u16| keys::is_ours(*control) || self.has_job(*control);
        keys::controls(self.model).into_iter().filter(own).collect()
    }

    fn has_job(&self, control: u16) -> bool {
        self.wanted.controls.iter().any(|(known, _)| *known == control)
    }

    fn light(&self) -> Light {
        self.wanted.light.clone().unwrap_or_else(lights::first_light)
    }

    /// Shows the picture of now, and plans the next one.
    fn show(&mut self, now: Instant) -> Result<(), String> {
        if !self.lit {
            return Ok(());
        }
        let light = self.light();
        let ms = u64::try_from(now.duration_since(self.started).as_millis()).unwrap_or(0);
        let picture = lights::picture(self.model, &light, ms);
        self.next_picture =
            (lights::moves(&light) && self.seen).then(|| now + Duration::from_millis(lights::FRAME_MS.into()));
        self.device.show(self.model, &picture).map_err(|error| {
            // Perhaps it forgot: the next sign of life gives everything again.
            self.lit = false;
            self.next_picture = None;
            format!("lights: {error}")
        })
    }

    /// Does what is due, and says how long there is nothing to do.
    fn tick(&mut self, now: Instant) -> (Duration, Vec<String>) {
        let mut said = Vec::new();
        if self.next_sign <= now {
            // Late by this much: the PC slept, and the device may have forgotten everything.
            if self.awake && now.duration_since(self.next_sign) < TRY_AGAIN {
                self.next_sign = now + SIGN_OF_LIFE;
                if let Some(receiver) = &mut self.receiver {
                    let _ = receiver.hello_receiver();
                }
                match self.device.hello(self.model) {
                    Err(error) if bragi::is_silence(&error) => {
                        self.awake = false;
                        self.next_picture = None;
                        self.next_sign = now + TRY_AGAIN;
                    }
                    _ if !self.lit && lights::lights(self.model).is_some() => said.extend(self.engage(now)),
                    _ => {}
                }
            } else {
                said.extend(self.engage(now));
            }
        }
        if self.next_picture.is_some_and(|next| next <= now) {
            said.extend(self.show(now).err());
        }
        let next = self
            .next_picture
            .map_or(self.next_sign, |next| next.min(self.next_sign));
        (next.saturating_duration_since(now), said)
    }

    /// Nobody can see the lights: moving pictures wait.
    fn seen(&mut self, seen: bool, now: Instant) {
        self.seen = seen;
        if self.awake && lights::moves(&self.light()) {
            self.next_picture = seen.then_some(now);
        }
    }

    fn heard(&mut self, report: &[u8], now: Instant) -> Vec<News> {
        match Heard::decode(self.model, self.dialect, self.target, report) {
            Some(Heard::Held(held)) => self.pressed(held),
            Some(Heard::Turned(control)) => vec![News::Turned(control)],
            Some(Heard::Presence { on, product_id }) => {
                let ours = product_id.is_none_or(|id| self.model.product_ids.contains(&id));
                if ours && on {
                    self.awake = false;
                    self.next_picture = None;
                    self.next_sign = now + SETTLE;
                } else if ours {
                    self.awake = false;
                    self.next_picture = None;
                    self.next_sign = now + TRY_AGAIN;
                    self.held.clear();
                }
                Vec::new()
            }
            Some(Heard::Battery) | None => Vec::new(),
        }
    }

    fn pressed(&mut self, held: Vec<u16>) -> Vec<News> {
        let before = std::mem::replace(&mut self.held, held);
        let role = |role: Role| BUTTONS + role as u16;
        let mut said = Vec::new();
        // What the device would do by itself, was it not driven.
        let own: Vec<(u16, bool)> = (self.held.iter().filter(|control| !before.contains(control)))
            .map(|&control| (control, true))
            .chain((before.iter().filter(|control| !self.held.contains(control))).map(|&control| (control, false)))
            .filter(|&(control, _)| !self.has_job(control))
            .collect();
        for (control, down) in own {
            let done = if control == role(Role::Sniper) {
                self.move_dpi(DpiMove::Sniper(down))
            } else if !down {
                Ok(())
            } else if control == role(Role::Dpi) {
                self.move_dpi(DpiMove::Next)
            } else if control == role(Role::DpiUp) {
                self.move_dpi(DpiMove::Up)
            } else if control == role(Role::DpiDown) {
                self.move_dpi(DpiMove::Down)
            } else if control == KEYS + u16::from(LIGHT_KEY) {
                self.device
                    .next_brightness()
                    .map(drop)
                    .map_err(|error| error.to_string())
            } else if control == KEYS + u16::from(LOCK_KEY) {
                self.device
                    .turn_windows_key(self.model)
                    .map_err(|error| error.to_string())
            } else {
                Ok(())
            };
            said.extend(done.err().map(News::Said));
        }
        let told = self.told();
        let held = |held: &[u16]| {
            held.iter()
                .copied()
                .filter(|control| told.contains(control))
                .collect::<Vec<_>>()
        };
        let (old, new) = (held(&before), held(&self.held));
        if old != new {
            said.push(News::Held(new));
        }
        said
    }

    fn move_dpi(&mut self, to: DpiMove) -> Result<(), String> {
        let count = i32::from(self.number(DPI_STEPS).unwrap_or(1));
        let steps: Vec<u16> = (1..=count).filter_map(|step| self.number(&dpi_step(step))).collect();
        let now = self.before_sniper.unwrap_or(self.dpi);
        let at = steps.iter().position(|step| *step == now);
        let step = |at: usize| steps.get(at).copied();
        let next = match (to, at) {
            (DpiMove::Sniper(true), _) => {
                if self.before_sniper.is_none() {
                    self.before_sniper = Some(self.dpi);
                }
                Some(SNIPER_DPI)
            }
            (DpiMove::Sniper(false), _) => self.before_sniper.take(),
            // One the user set apart from the steps.
            (_, None) => step(0),
            (DpiMove::Next, Some(at)) => step((at + 1) % steps.len()),
            (DpiMove::Up, Some(at)) => step(at + 1),
            (DpiMove::Down, Some(at)) => at.checked_sub(1).and_then(step),
        };
        let Some(next) = next else { return Ok(()) };
        if !matches!(to, DpiMove::Sniper(_)) {
            self.before_sniper = None;
        }
        self.dpi = next;
        self.device
            .set_dpi(self.model, next)
            .map_err(|error| format!("dpi: {error}"))
    }

    fn release(&mut self, receiver: bool) {
        let _ = self.device.release();
        if receiver && let Some(receiver) = &mut self.receiver {
            let _ = receiver.release();
        }
    }
}

/// A setting as the user wants it, or as it was.
fn number(options: &[DeviceOption], wanted: &Wanted, id: &str) -> Option<u16> {
    let chosen = wanted
        .options
        .iter()
        .find(|(known, _)| known == id)
        .map(|(_, value)| *value);
    let value = chosen.or_else(|| options.iter().find(|option| option.id == id).map(|option| option.value));
    u16::try_from(value?.number()?).ok()
}

struct Driver {
    orders: Sender<Order>,
    /// The device may be elsewhere than when it was started.
    endpoint: String,
    device_index: u8,
    given: Wanted,
    thread: thread::JoinHandle<()>,
}

/// One replaced or forgotten stops by itself: its listener would otherwise keep it going.
impl Drop for Driver {
    fn drop(&mut self) {
        let (done, _) = mpsc::channel();
        let _ = self.orders.send(Order::Stop { receiver: false, done });
    }
}

/// Called with a device's key, on its driver's thread.
pub type Sink = Arc<dyn Fn(&str, News) + Send + Sync>;

/// The devices Rigsapp drives.
pub struct Drivers {
    sink: Sink,
    drivers: HashMap<String, Driver>,
    seen: bool,
}

impl Drivers {
    pub fn new(sink: Sink) -> Self {
        Self {
            sink,
            drivers: HashMap::new(),
            seen: true,
        }
    }

    /// Has `device` do what the user wants, from now on; returns at once. Nothing wanted: it is
    /// given back to itself.
    pub fn give(&mut self, device: &Device, wanted: Wanted) {
        let there = |driver: &Driver| {
            driver.endpoint == device.place.endpoint
                && driver.device_index == device.place.device_index
                && !driver.thread.is_finished()
        };
        if self.drivers.get(&device.key).is_some_and(|driver| !there(driver)) {
            self.drivers.remove(&device.key);
        }
        if !is_driven(&wanted) {
            return self.stop(&device.key);
        }
        if let Some(driver) = self.drivers.get_mut(&device.key) {
            if driver.given != wanted {
                driver.given = wanted.clone();
                let _ = driver.orders.send(Order::Give(Box::new(wanted)));
            }
            return;
        }
        match start(device, self.sink.clone()) {
            Ok((orders, thread)) => {
                let _ = orders.send(Order::Seen(self.seen));
                let _ = orders.send(Order::Give(Box::new(wanted.clone())));
                let driver = Driver {
                    orders,
                    endpoint: device.place.endpoint.clone(),
                    device_index: device.place.device_index,
                    given: wanted,
                    thread,
                };
                self.drivers.insert(device.key.clone(), driver);
            }
            Err(error) => (self.sink)(&device.key, News::Said(format!("not driven: {error}"))),
        }
    }

    /// Forgets those that are no longer there.
    pub fn keep(&mut self, keys: &[&str]) {
        self.drivers.retain(|key, _| keys.contains(&key.as_str()));
    }

    pub fn move_dpi(&self, key: &str, to: DpiMove) {
        if let Some(driver) = self.drivers.get(key) {
            let _ = driver.orders.send(Order::Dpi(to));
        }
    }

    pub fn screen_seen(&mut self, seen: bool) {
        self.seen = seen;
        for driver in self.drivers.values() {
            let _ = driver.orders.send(Order::Seen(seen));
        }
    }

    fn stop(&mut self, key: &str) {
        if let Some(driver) = self.drivers.remove(key) {
            let alone = self.drivers.values().all(|other| other.endpoint != driver.endpoint);
            // Nobody waits for it.
            let (done, _) = mpsc::channel();
            let _ = driver.orders.send(Order::Stop { receiver: alone, done });
        }
    }

    /// Gives every device back to itself before the program stops.
    pub fn stop_all(&mut self) {
        let waits: Vec<Receiver<()>> = std::mem::take(&mut self.drivers)
            .into_values()
            .filter_map(|driver| {
                let (done, wait) = mpsc::channel();
                driver.orders.send(Order::Stop { receiver: true, done }).ok()?;
                Some(wait)
            })
            .collect();
        let end = Instant::now() + STOP_WAIT;
        for wait in waits {
            let _ = wait.recv_timeout(end.saturating_duration_since(Instant::now()));
        }
    }
}

fn start(device: &Device, sink: Sink) -> Result<(Sender<Order>, thread::JoinHandle<()>), String> {
    let (orders, received) = mpsc::channel();
    let (key, place, options) = (device.key.clone(), device.place.clone(), device.options.clone());
    let heard = orders.clone();
    let thread = thread::Builder::new()
        .name("corsair driver".to_owned())
        .stack_size(STACK_SIZE)
        .spawn(move || {
            let say = |news: News| sink(&key, news);
            let found = match super::found_at(&place) {
                Ok(Some(found)) => found,
                Ok(None) => {
                    return say(News::Said(
                        "not driven: its receiver does not know it any more".to_owned(),
                    ));
                }
                Err(error) => return say(News::Said(format!("not driven: {error}"))),
            };
            let session = open(&found, options);
            // Its own sender goes to the listener: this thread ends when the service lets go.
            match session.and_then(|session| {
                listen(&found, heard)?;
                Ok(session)
            }) {
                Ok(session) => run(session, &received, &say),
                Err(error) => say(News::Said(format!("not driven: {error}"))),
            }
        })
        .map_err(|error| format!("cannot start a thread: {error}"))?;
    Ok((orders, thread))
}

fn open(found: &Found, options: Vec<DeviceOption>) -> Result<Session<HidTransport>, String> {
    let transport = || found.endpoint.open().map_err(|error| error.to_string());
    let device = Bragi::new(transport()?, found.dialect, found.target);
    let receiver = match found.target {
        0 => None,
        _ => Some(Bragi::new(transport()?, found.endpoint.dialect(), 0)),
    };
    Ok(Session::new(found, device, receiver, options, Instant::now()))
}

/// Sends what the device says to its driver, until it is unplugged or nobody listens.
fn listen(found: &Found, orders: Sender<Order>) -> Result<(), String> {
    let mut transport = found.endpoint.open_events().map_err(|error| error.to_string())?;
    thread::Builder::new()
        .name("corsair listener".to_owned())
        .stack_size(LISTENER_STACK_SIZE)
        .spawn(move || {
            loop {
                match transport.read(Duration::from_secs(3600)) {
                    Ok(Some(report)) => {
                        if orders.send(Order::Heard(report)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    // Unplugged: there is nothing left to drive.
                    Err(_) => {
                        let (done, _) = mpsc::channel();
                        let _ = orders.send(Order::Stop { receiver: false, done });
                        break;
                    }
                }
            }
        })
        .map(drop)
        .map_err(|error| format!("cannot start a thread: {error}"))
}

fn run<T: Transport>(mut session: Session<T>, orders: &Receiver<Order>, say: &dyn Fn(News)) {
    // The first order is what the user wants: until then the device is left alone.
    let mut given = false;
    // What the service believes.
    let mut there = true;
    // Said once, not at each picture.
    let mut last = Vec::new();
    let mut tell = |said: Vec<String>| {
        if !said.is_empty() && said != last {
            said.iter().for_each(|one| say(News::Said(one.clone())));
            last = said;
        }
    };
    loop {
        let wait = if given {
            let (wait, said) = session.tick(Instant::now());
            tell(said);
            if session.awake != there {
                there = session.awake;
                say(News::There(there));
            }
            wait
        } else {
            TRY_AGAIN
        };
        let now = Instant::now();
        match orders.recv_timeout(wait) {
            Ok(Order::Give(wanted)) => {
                given = true;
                tell(session.give(*wanted, now));
            }
            Ok(Order::Dpi(to)) => tell(session.move_dpi(to).err().into_iter().collect()),
            Ok(Order::Seen(seen)) => session.seen(seen, now),
            Ok(Order::Heard(report)) if given => session.heard(&report, Instant::now()).into_iter().for_each(say),
            Ok(Order::Heard(_)) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Order::Stop { receiver, done }) => {
                session.release(receiver);
                let _ = done.send(());
                break;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests;
