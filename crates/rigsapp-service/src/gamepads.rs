//! Supervise an optional child in the user's session. The tray thread never
//! waits for HID, the virtual bus, foreground discovery, or the worker's stdout.
use rigsapp_core::{
    gamepad::{Priority, Settings, State, Status},
    log, storage,
};
use rigsapp_ipc::ReplyBody;
use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, RecvTimeoutError, Sender},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const NAME: &str = "controllers.json";
/// A page asks several times a second: silent for this long, it is closed.
const PAGE_CLOSED: Duration = Duration::from_secs(3);
/// While it asks, the supervisor is told again after this.
const PAGE_SEEN: Duration = Duration::from_secs(1);

enum Order {
    /// What the engine should do; `None`: it stops.
    Run(Option<Box<Settings>>),
    /// A page shows the controllers.
    Watched,
}
type Shared = Arc<Mutex<(Status, Instant)>>;

#[derive(Clone, Copy)]
pub struct Menu {
    pub revision: u64,
    pub enabled: bool,
    pub games_only: bool,
    pub priority: Priority,
    pub state: State,
}

pub enum Quick {
    Enable(bool),
    Priority(Priority),
    GamesOnly(bool),
}

pub struct Gamepads {
    revision: u64,
    settings: Settings,
    status: Shared,
    visible: bool,
    tx: Option<Sender<Order>>,
    /// When the supervisor was last told that a page shows the controllers.
    watched: Cell<Option<Instant>>,
    thread: Option<JoinHandle<()>>,
}

impl Gamepads {
    pub fn start(visible: bool) -> Self {
        let loaded = storage::folder()
            .and_then(|p| storage::load::<Settings>(&p.join(NAME), 192 * 1024))
            .and_then(|s| {
                s.validate().map_err(io::Error::other)?;
                Ok(s)
            });
        let (settings, state) = match loaded {
            Ok(settings) => (settings, State::Off),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (Settings::default(), State::Off),
            Err(e) => {
                log::line(format_args!("Invalid controller preferences: {e}"));
                (Settings::default(), State::InvalidSettings)
            }
        };
        let status = Arc::new(Mutex::new((
            Status {
                state,
                ..Status::default()
            },
            Instant::now(),
        )));
        let (tx, rx) = mpsc::channel();
        let shared = Arc::clone(&status);
        let thread = thread::Builder::new()
            .name("gamepad supervisor".into())
            .spawn(move || supervise(shared, rx))
            .ok();
        let this = Self {
            revision: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64,
            settings,
            status,
            visible,
            tx: Some(tx),
            watched: Cell::new(None),
            thread,
        };
        if this.settings.enabled {
            this.send();
        }
        this
    }

    pub fn visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if self.settings.enabled {
                self.send();
            }
        }
    }

    fn send(&self) {
        let request = (self.settings.enabled && self.visible).then(|| Box::new(self.settings.clone()));
        let state = if !self.settings.enabled {
            State::Off
        } else if !self.visible {
            State::Locked
        } else {
            State::Starting
        };
        publish(&self.status, state);
        if self.tx.as_ref().is_none_or(|tx| tx.send(Order::Run(request)).is_err()) {
            publish(&self.status, State::WorkerError);
        }
    }

    pub fn menu(&self) -> Menu {
        Menu {
            revision: self.revision,
            enabled: self.settings.enabled,
            games_only: self.settings.games_only,
            priority: self.settings.priority,
            state: self.status().state,
        }
    }

    pub fn quick(&mut self, menu: Menu, change: Quick) -> ReplyBody {
        if self.status().state == State::InvalidSettings {
            return ReplyBody::Error {
                message: "Invalid controller settings".into(),
            };
        }
        let mut settings = self.settings.clone();
        match change {
            Quick::Enable(value) => settings.enabled = value,
            Quick::Priority(priority) => settings.priority = priority,
            Quick::GamesOnly(only) => settings.games_only = only,
        }
        self.apply(settings, menu.revision)
    }

    pub fn apply(&mut self, settings: Settings, expected_revision: u64) -> ReplyBody {
        if expected_revision != self.revision {
            return ReplyBody::Error {
                message: "Controller settings changed. Reload the current configuration.".into(),
            };
        }
        if let Err(message) = settings.validate() {
            return ReplyBody::Error {
                message: message.to_owned(),
            };
        }
        let result = storage::folder().and_then(|p| storage::save(&p.join(NAME), &settings));
        if let Err(e) = result {
            return ReplyBody::Error {
                message: format!("Cannot save controller settings: {e}"),
            };
        }
        self.settings = settings;
        self.revision = self.revision.wrapping_add(1);
        self.send();
        self.details()
    }

    pub fn status(&self) -> Status {
        let mut current = self.status.lock().unwrap_or_else(|e| e.into_inner()).0.clone();
        if self.settings.enabled && !self.visible {
            current = Status {
                state: State::Locked,
                ..Status::default()
            };
        }
        if !self.settings.enabled && current.state != State::InvalidSettings {
            current = Status::default();
            // The editor can explain why enabling support would yield before
            // the user starts a worker. No HID or driver calls on this path.
            if let Ok(processes) = rigsapp_core::process_list::running_processes() {
                let context = rigsapp_core::gamepad::Context::from_processes(&processes, 0, self.settings.family);
                current.steam = context.steam;
                current.other_mapper = context.other_mapper;
            }
        }
        current.revision = self.revision;
        current
    }

    /// The same for a page that shows it live.
    pub fn watched_status(&self) -> Status {
        if self.watched.get().is_none_or(|told| told.elapsed() > PAGE_SEEN) {
            self.watched.set(Some(Instant::now()));
            if let Some(tx) = &self.tx {
                let _ = tx.send(Order::Watched);
            }
        }
        self.status()
    }

    pub fn details(&self) -> ReplyBody {
        ReplyBody::Gamepads {
            settings: Box::new(self.settings.clone()),
            status: self.status(),
        }
    }
}
impl Drop for Gamepads {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn publish(shared: &Shared, state: State) {
    *shared.lock().unwrap_or_else(|e| e.into_inner()) = (
        Status {
            state,
            ..Status::default()
        },
        Instant::now(),
    );
}

struct Worker {
    child: Child,
    reader: Option<JoinHandle<()>>,
    writer: Option<Sender<Vec<u8>>>,
}
impl Worker {
    fn start(shared: Shared) -> io::Result<Self> {
        let exe = std::env::current_exe()?.with_file_name("rigsapp-pad.exe");
        let mut child = Command::new(exe)
            .arg("--worker")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let mut worker = Self {
            child,
            reader: None,
            writer: None,
        };
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        thread::Builder::new().name("gamepad settings".into()).spawn(move || {
            for line in rx {
                if input.write_all(&line).is_err() {
                    break;
                }
            }
        })?;
        worker.writer = Some(tx);
        worker.reader = Some(thread::Builder::new().name("gamepad status".into()).spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if line.len() > 4096 {
                    continue;
                }
                if let Ok(status) = serde_json::from_str::<Status>(&line) {
                    *shared.lock().unwrap_or_else(|e| e.into_inner()) = (status, Instant::now());
                }
            }
        })?);
        Ok(worker)
    }
    fn configure(&self, settings: &Settings) -> bool {
        let Ok(mut line) = serde_json::to_vec(settings) else {
            return false;
        };
        line.push(b'\n');
        self.say(line)
    }
    /// How often it tells what the controllers do.
    fn watch(&self, watched: bool) {
        self.say(if watched {
            b"watched\n".to_vec()
        } else {
            b"alone\n".to_vec()
        });
    }
    fn say(&self, line: Vec<u8>) -> bool {
        self.writer.as_ref().is_some_and(|tx| tx.send(line).is_ok())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.writer.take(); // EOF tells the engine to return the pad to desktop mode.
        let until = Instant::now() + Duration::from_secs(3);
        while self.child.try_wait().is_ok_and(|s| s.is_none()) {
            if Instant::now() >= until {
                // Only our own unresponsive child. Never terminate Steam or another mapper.
                let _ = self.child.kill();
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn supervise(shared: Shared, rx: Receiver<Order>) {
    let mut desired: Option<Box<Settings>> = None;
    let mut watched: Option<Instant> = None;
    let mut worker: Option<Worker> = None;
    let mut retry = Instant::now();
    loop {
        let interval = if desired.is_none() {
            Duration::from_secs(3600)
        } else {
            Duration::from_secs(2)
        };
        match rx.recv_timeout(interval) {
            Err(RecvTimeoutError::Disconnected) => break,
            Ok(Order::Watched) => {
                if watched.replace(Instant::now()).is_none()
                    && let Some(child) = &worker
                {
                    child.watch(true);
                }
            }
            Ok(Order::Run(request)) => {
                desired = request;
                retry = Instant::now();
                match (&worker, &desired) {
                    (Some(child), Some(settings)) if child.configure(settings) => {}
                    _ => {
                        worker = None;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if watched.is_some_and(|seen| seen.elapsed() > PAGE_CLOSED) {
            watched = None;
            if let Some(child) = &worker {
                child.watch(false);
            }
        }
        let Some(settings) = &desired else { continue };
        if let Some(child) = &mut worker {
            let stale = shared.lock().unwrap_or_else(|e| e.into_inner()).1.elapsed() > Duration::from_secs(10);
            if stale || !matches!(child.child.try_wait(), Ok(None)) {
                worker = None;
                publish(&shared, State::WorkerError);
                retry = Instant::now() + Duration::from_secs(10);
            }
        }
        if worker.is_none() && Instant::now() >= retry {
            publish(&shared, State::Starting);
            match Worker::start(Arc::clone(&shared)) {
                Ok(child) if child.configure(settings) => {
                    if watched.is_some() {
                        child.watch(true);
                    }
                    worker = Some(child);
                }
                _ => {
                    publish(&shared, State::WorkerError);
                    retry = Instant::now() + Duration::from_secs(30);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(state: State) -> Gamepads {
        Gamepads {
            revision: 42,
            settings: Settings {
                enabled: true,
                ..Settings::default()
            },
            status: Arc::new(Mutex::new((
                Status {
                    state,
                    ..Status::default()
                },
                Instant::now(),
            ))),
            visible: true,
            tx: None,
            watched: Cell::new(None),
            thread: None,
        }
    }

    #[test]
    fn stale_menu_or_editor_never_overwrites_a_newer_configuration() {
        let mut pads = fake(State::Active);
        let menu = pads.menu();
        assert_eq!(menu.revision, 42);
        pads.revision += 1;
        assert!(matches!(
            pads.quick(menu, Quick::Enable(false)),
            ReplyBody::Error { .. }
        ));
        assert!(matches!(pads.apply(Settings::default(), 42), ReplyBody::Error { .. }));
        assert!(pads.settings.enabled);
        let mut status = pads.status.lock().unwrap();
        status.0.revision = 123;
        drop(status);
        assert_eq!(pads.status().revision, 43);
    }

    #[test]
    fn locking_the_session_requests_release_and_unlocking_rechecks_settings() {
        let mut pads = fake(State::Active);
        let (tx, rx) = mpsc::channel();
        pads.tx = Some(tx);
        pads.visible(false);
        assert!(matches!(rx.try_recv(), Ok(Order::Run(None))));
        assert_eq!(pads.status().state, State::Locked);
        pads.visible(false);
        assert!(rx.try_recv().is_err());
        pads.visible(true);
        assert!(matches!(rx.try_recv(), Ok(Order::Run(Some(settings))) if *settings == pads.settings));
        assert_eq!(pads.status().state, State::Starting);
    }
}
