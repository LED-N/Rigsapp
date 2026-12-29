//! A Puck exposes silent slots as well as live ones. Probing those slots
//! can take several report intervals. Keep this work off the WGI/Sony poll loop.
use super::{HOTPLUG_INTERVAL, METER_INTERVAL, Native, Profile, State, Status};
use rigsapp_hid::listing::{HidList, Wanted};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

type Latest = Arc<Mutex<Status>>;

pub(super) struct Valve {
    tx: Option<mpsc::SyncSender<Profile>>,
    thread: Option<JoinHandle<()>>,
    latest: Latest,
    stop: Arc<AtomicBool>,
}

impl Valve {
    pub fn new(profile: Profile, shared: bool, classic: bool) -> Result<Self, State> {
        let latest = Arc::new(Mutex::new(Status {
            state: State::Starting,
            ..Status::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let meter = Arc::clone(&latest);
        let (tx, rx) = mpsc::sync_channel(2);
        let thread = thread::Builder::new()
            .name("Valve gamepads".into())
            .spawn(move || {
                if let Err(state) = run(profile, shared, classic, rx, &cancelled, &meter) {
                    *meter.lock().unwrap_or_else(|e| e.into_inner()) = Status {
                        state,
                        ..Status::default()
                    };
                }
            })
            .map_err(|_| State::WorkerError)?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
            latest,
            stop,
        })
    }

    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn configure(&self, profile: &Profile) -> Result<(), State> {
        self.tx
            .as_ref()
            .ok_or(State::WorkerError)?
            .try_send(profile.clone())
            .map_err(|_| State::WorkerError)
    }

    pub fn meter(&self, status: &mut Status) {
        let reading = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        if reading.state != State::WaitingDevice || status.state == State::WaitingDevice {
            status.state = reading.state;
        }
        status.meters.clone_from(&reading.meters);
        status.battery = reading.battery;
        status.count = reading.count;
        status.buttons = reading.buttons;
        status.levels = reading.levels;
    }
}

impl Drop for Valve {
    fn drop(&mut self) {
        // Disconnect, bypass any pending profile change and synchronously release
        // all handles before acknowledging Steam handoff or another configuration.
        self.stop.store(true, Ordering::Release);
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    profile: Profile,
    shared: bool,
    classic: bool,
    rx: mpsc::Receiver<Profile>,
    stop: &AtomicBool,
    latest: &Latest,
) -> Result<(), State> {
    let mut native = Native::new()?;
    native.configure(&profile)?;
    let mut scan_at = Instant::now();
    let mut state = State::WaitingDevice;
    while !stop.load(Ordering::Acquire) {
        if Instant::now() >= scan_at {
            let devices = HidList::of([Wanted::vendor(0x28de)]).map_err(|_| State::Unknown)?;
            if stop.load(Ordering::Acquire) {
                break;
            }
            state = match native.sync(devices.collections(), shared, classic) {
                Ok(()) => State::WaitingDevice,
                Err(State::Blocked) => State::Blocked,
                Err(e) => return Err(e),
            };
            scan_at = Instant::now() + HOTPLUG_INTERVAL;
        }
        let mut reading = Status {
            state,
            ..Status::default()
        };
        native.meter(&mut reading, classic);
        *latest.lock().unwrap_or_else(|e| e.into_inner()) = reading;
        match rx.recv_timeout(METER_INTERVAL) {
            Ok(next) if !stop.load(Ordering::Acquire) => native.configure(&next)?,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            _ => break,
        }
    }
    Ok(())
}
