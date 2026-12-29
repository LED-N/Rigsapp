mod valve;
use super::native::{Native, Target, WindowsInput, driver_present, foreground_pid};
use rigsapp_core::gamepad::{Context, Family, Meter, Output, Priority, Profile, Settings, State, Status};
use rigsapp_core::process_list::running_processes;
use rigsapp_hid::{
    gamepad::{self, Frame, Sony},
    listing::{HidList, Wanted},
};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};
use valve::Valve;

const CONTROL_INTERVAL: Duration = Duration::from_millis(220);
/// The same with no controller to hand over: looking at every program of the PC is not free.
const IDLE_INTERVAL: Duration = Duration::from_secs(1);
const HOTPLUG_INTERVAL: Duration = Duration::from_secs(2);
const METER_INTERVAL: Duration = Duration::from_millis(90);
/// The same when no page shows the controllers: only so that the service knows how it goes.
const ALONE_INTERVAL: Duration = Duration::from_secs(1);
/// Between two readings of the controllers.
const POLL: Duration = Duration::from_millis(4);
/// Lines of the service that are not settings: a page shows the controllers, or no longer.
const WATCHED: &[u8] = b"watched\n";
const ALONE: &[u8] = b"alone\n";

/// What the service says.
#[derive(Debug, PartialEq)]
enum Said {
    Settings(Box<Settings>),
    Watched(bool),
}

struct Auxiliary {
    frame: Frame,
    target: Option<Target>,
    updated: Instant,
}
impl Default for Auxiliary {
    fn default() -> Self {
        Self {
            frame: Frame::default(),
            target: None,
            updated: Instant::now(),
        }
    }
}

impl Auxiliary {
    fn write(&mut self, native: &Native, frame: Frame, driver: bool) -> Result<u16, State> {
        self.frame = frame;
        self.updated = Instant::now();
        if !driver {
            return Ok(0);
        }
        if self.target.is_none() {
            self.target = Some(native.target()?);
        }
        native.feed(self.target.as_mut().expect("target created above"), &frame)
    }
}

struct Engine {
    native: Native,
    family: Family,
    priority: Priority,
    profile: Profile,
    driver: bool,
    scan_at: Instant,
    failed: Option<State>,
    sony: BTreeMap<String, (Sony, Auxiliary)>,
    wgi: Option<WindowsInput>,
    windows: BTreeMap<u64, Auxiliary>,
    generic: Option<(crate::generic::Source, Auxiliary)>,
    valve: Option<Valve>,
}

impl Engine {
    fn new(settings: &Settings, profile: &Profile) -> Result<Self, State> {
        let mut native = Native::new()?;
        native.configure(profile)?;
        Ok(Self {
            native,
            family: settings.family,
            priority: settings.priority,
            profile: profile.clone(),
            driver: false,
            scan_at: Instant::now(),
            failed: None,
            sony: BTreeMap::new(),
            wgi: None,
            windows: BTreeMap::new(),
            valve: None,
            generic: if settings.family == Family::Generic {
                Some((
                    crate::generic::Source::new(settings.generic.clone())?,
                    Auxiliary::default(),
                ))
            } else {
                None
            },
        })
    }

    fn update(&mut self, profile: &Profile) -> Result<(), State> {
        if self.profile != *profile {
            for aux in self.windows.values_mut().chain(self.sony.values_mut().map(|(_, a)| a)) {
                if let Some(target) = &mut aux.target {
                    target.reset();
                }
            }
            if let Some((_, aux)) = &mut self.generic
                && let Some(target) = &mut aux.target
            {
                target.reset();
            }
            for (device, _) in self.sony.values_mut() {
                device.release_motors();
            }
            self.native.configure(profile)?;
            if let Some(valve) = &self.valve {
                valve.configure(profile)?;
            }
            self.profile = profile.clone();
        }
        if Instant::now() < self.scan_at {
            return Ok(());
        }
        self.scan_at = Instant::now() + HOTPLUG_INTERVAL;
        self.failed = None;
        let driver = self.profile.output == Output::Desktop || driver_present();
        if self.driver && !driver {
            return Err(State::NoDriver);
        }
        self.driver = driver;
        if let Some((source, aux)) = &mut self.generic {
            if !source.scan()? {
                *aux = Auxiliary::default()
            }
            return Ok(());
        }
        if self.family.includes(Family::Windows) {
            if self.wgi.is_none() {
                self.wgi = WindowsInput::new().ok();
            }
            match self.wgi.as_mut().map(WindowsInput::list) {
                Some(Ok(ids)) => {
                    self.windows.retain(|id, _| ids.contains(id));
                    for id in ids {
                        self.windows.entry(id).or_default();
                    }
                }
                _ => {
                    self.windows.clear();
                    self.wgi = None;
                    if self.family == Family::Windows {
                        return Err(State::Unknown);
                    }
                }
            }
        }
        if self.driver
            && (self.family.includes(Family::Steam) || self.family == Family::Classic)
            && self.valve.as_ref().is_none_or(Valve::ended)
        {
            self.valve = Some(Valve::new(
                self.profile.clone(),
                self.priority != Priority::Steam,
                self.family == Family::Classic,
            )?);
        }
        if self.family.includes(Family::Sony) {
            let list = HidList::of([Wanted::vendor(0x054c)]).map_err(|_| State::Unknown)?;
            self.sony
                .retain(|path, _| list.collections().any(|c| c.path == *path && gamepad::sony(c)));
            for c in list.collections().filter(|c| gamepad::sony(c)) {
                if !self.sony.contains_key(&c.path) && gamepad::physical(&c.path) {
                    match Sony::open(c) {
                        Ok(source) => {
                            self.sony.insert(c.path.clone(), (source, Auxiliary::default()));
                        }
                        Err(_) => self.failed = Some(State::Blocked),
                    }
                }
            }
        }
        Ok(())
    }

    /// Controllers are plugged in that `poll` reads.
    fn is_read(&self) -> bool {
        !self.windows.is_empty()
            || !self.sony.is_empty()
            || self.generic.as_ref().is_some_and(|(source, _)| source.connected())
    }

    fn has_controllers(&self) -> bool {
        self.is_read() || self.valve.is_some()
    }

    fn poll(&mut self) {
        if let Some((source, aux)) = &mut self.generic {
            if !source.connected() {
                return;
            }
            let Some(frame) = source.read() else {
                *aux = Auxiliary::default();
                source.reading.selected.clear();
                self.failed = Some(State::Blocked);
                return;
            };
            if let Err(e) = aux.write(&self.native, frame, self.driver && source.layout.output) {
                *aux = Auxiliary::default();
                source.reading.selected.clear();
                self.failed = Some(e);
            }
            return;
        }
        let scale = |v: u16| ((v as u32 * u32::from(self.profile.rumble)) / 100) as u16;
        if let Some(wgi) = &mut self.wgi {
            self.windows.retain(|&id, aux| {
                let Some(frame) = wgi.read(id) else {
                    wgi.vibrate(id, 0);
                    return false;
                };
                match aux.write(&self.native, frame, self.driver) {
                    Ok(motors) => {
                        wgi.vibrate(id, scale(motors & 255) | (scale(motors >> 8) << 8));
                        true
                    }
                    Err(e) => {
                        wgi.vibrate(id, 0);
                        self.failed = Some(e);
                        false
                    }
                }
            });
        }
        self.sony.retain(|_, (device, aux)| match device.poll() {
            Ok(Some(frame)) => match aux.write(&self.native, frame, self.driver) {
                Ok(motors) => {
                    if self.profile.sony.vibration && self.profile.output != Output::Desktop {
                        device.vibrate(scale(motors & 255) | (scale(motors >> 8) << 8));
                    }
                    true
                }
                Err(e) => {
                    self.failed = Some(e);
                    false
                }
            },
            Ok(None) => {
                if aux.updated.elapsed() > Duration::from_millis(300) && aux.target.is_some() {
                    aux.target = None;
                    aux.frame = Frame::default();
                    device.release_motors();
                }
                aux.updated.elapsed() < Duration::from_secs(2)
            }
            Err(_) => false,
        });
    }

    fn meter(&self, status: &mut Status) {
        status.state = self.failed.unwrap_or(State::WaitingDevice);
        if let Some((source, aux)) = &self.generic {
            status.generic = Some(Box::new(source.reading.clone()));
            status.buttons = aux.frame.buttons;
            status.levels = aux.frame.levels();
            if !source.layout.output {
                status.state = self.failed.unwrap_or(State::Learning)
            } else if !self.driver {
                status.state = State::NoDriver
            } else if aux.target.is_some() {
                status.state = State::Active;
                status.count = 1
            }
            return;
        }
        if let Some(valve) = &self.valve {
            valve.meter(status);
        }
        status.feedback_unavailable = self.profile.sony.vibration
            && self.profile.output != Output::Desktop
            && self
                .sony
                .values()
                .any(|(device, aux)| aux.target.is_some() && device.vibration_unavailable());
        let windows = self.windows.values().map(|a| (Family::Windows, a));
        let sony = self.sony.values().map(|(_, a)| (Family::Sony, a));
        for (family, aux) in windows.chain(sony) {
            if aux.target.is_some() || !self.driver {
                status.push_meter(Meter {
                    family,
                    levels: aux.frame.levels(),
                    buttons: aux.frame.buttons,
                    battery: aux.frame.battery,
                });
            }
            if aux.target.is_some() {
                status.count += 1;
                if status.state != State::Shared {
                    status.state = State::Active
                }
            }
        }
        if !self.driver {
            status.state = State::NoDriver;
        }
    }
}

#[derive(Default)]
struct Worker {
    focus: crate::library::Focus,
    engine: Option<Engine>,
    status: Status,
}

impl Worker {
    fn check(&mut self, settings: &Settings) -> Result<(), State> {
        let processes = running_processes().map_err(|_| State::Unknown)?;
        let mut context = Context::from_processes(&processes, foreground_pid(), settings.family);
        if context.steam && settings.priority == Priority::SteamGame {
            context.steam_game = rigsapp_core::gamepad::steamless::steam_game_running();
        }
        self.status = Status {
            steam: context.steam,
            other_mapper: context.other_mapper,
            ..Status::default()
        };
        settings.availability(&context)?;
        let foreground = self.focus.game(settings, context.foreground);
        context.foreground = &foreground;
        let (game, profile) = settings.select(&context)?;
        self.status.game = settings.title(game).to_owned();
        if self.engine.as_ref().is_some_and(|e| {
            e.priority != settings.priority
                || e.family != settings.family
                || e.profile.output != profile.output
                || e.generic
                    .as_ref()
                    .is_some_and(|(source, _)| source.layout != settings.generic)
        }) {
            self.engine = None;
        }
        if self.engine.is_none() {
            self.engine = Some(Engine::new(settings, &profile)?);
        }
        self.engine.as_mut().expect("engine just created").update(&profile)
    }
}

fn receive(input: &mut impl BufRead) -> io::Result<Option<Said>> {
    let mut line = Vec::new();
    if input.take(65537).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.len() > 65536 || !line.ends_with(b"\n") {
        return Err(io::Error::other("truncated settings"));
    }
    if [WATCHED, ALONE].contains(&line.as_slice()) {
        return Ok(Some(Said::Watched(line == WATCHED)));
    }
    let settings: Settings = serde_json::from_slice(&line)?;
    settings.validate().map_err(io::Error::other)?;
    Ok(Some(Said::Settings(Box::new(settings))))
}

pub fn run() -> io::Result<()> {
    let (tx, rx) = mpsc::sync_channel(4);
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(Some(said)) = receive(&mut input) {
            if tx.send(said).is_err() {
                break;
            }
        }
    });
    let mut watched = false;
    let mut settings = loop {
        match rx.recv() {
            Ok(Said::Settings(settings)) => break settings,
            Ok(Said::Watched(now)) => watched = now,
            Err(_) => return Ok(()),
        }
    };
    let mut worker = Worker::default();
    let mut control = Instant::now();
    let mut meter = control;
    let mut out = io::stdout().lock();
    loop {
        if Instant::now() >= control {
            if let Err(state) = worker.check(&settings) {
                // Drop on every handoff, including scan failures. No device handle
                // or virtual controller may survive the transition.
                worker.engine = None;
                worker.status = Status {
                    state,
                    steam: worker.status.steam,
                    other_mapper: worker.status.other_mapper,
                    ..Status::default()
                };
            }
            let interval = if worker.engine.as_ref().is_some_and(Engine::has_controllers) {
                CONTROL_INTERVAL
            } else {
                IDLE_INTERVAL
            };
            control = Instant::now() + interval;
        }
        let mut reads = false;
        if let Some(engine) = worker.engine.as_mut().filter(|engine| engine.is_read()) {
            engine.poll();
            reads = true;
        }
        if Instant::now() >= meter {
            let mut status = worker.status.clone();
            if let Some(engine) = &worker.engine {
                engine.meter(&mut status);
            }
            serde_json::to_writer(&mut out, &status)?;
            out.write_all(b"\n")?;
            out.flush()?;
            let moves = watched && worker.engine.as_ref().is_some_and(Engine::has_controllers);
            meter = Instant::now() + if moves { METER_INTERVAL } else { ALONE_INTERVAL };
        }
        let pause = control.min(meter).saturating_duration_since(Instant::now());
        // Windows wakes a thread that waits for a channel every 15.6 ms at best; `sleep` has a
        // precise timer of its own. Only while a controller is read.
        let said = if reads {
            std::thread::sleep(pause.min(POLL));
            rx.try_recv().map_err(|error| match error {
                TryRecvError::Empty => RecvTimeoutError::Timeout,
                TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            })
        } else {
            rx.recv_timeout(pause)
        };
        match said {
            Ok(Said::Watched(now)) => {
                watched = now;
                meter = Instant::now();
            }
            Ok(Said::Settings(next)) => {
                settings = next;
                control = Instant::now();
                meter = control;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_partial_unknown_or_oversize_preferences() {
        for s in ["{}", "{\"bogus\":true}\n", "{\"family\":\"invalid\"}\n"] {
            assert!(receive(&mut s.as_bytes()).is_err());
        }
        assert!(receive(&mut vec![b' '; 65537].as_slice()).is_err());
        assert_eq!(
            receive(&mut b"{}\n".as_slice()).unwrap(),
            Some(Said::Settings(Box::default()))
        );
        assert_eq!(
            receive(&mut b"watched\n".as_slice()).unwrap(),
            Some(Said::Watched(true))
        );
        assert_eq!(receive(&mut { ALONE }).unwrap(), Some(Said::Watched(false)));
        assert!(receive(&mut b"".as_slice()).unwrap().is_none());
    }
}
