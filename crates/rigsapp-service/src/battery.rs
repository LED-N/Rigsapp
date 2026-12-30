use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use rigsapp_devices::battery::{
    self as devices, BatteryLevel, BatteryReading, BatterySource, BatteryStatus, Charging, CoarseLevel, DONGLE_INDEX,
    DeviceKey, DeviceType, DongleCollection, EndpointKey, Found, FoundState, HYPERX, Heard, LOGITECH, ListenerEvent,
    Message, Reader, Scanned, Silence, Sink, Survey, Tracked, Tracker, Via, Watch, Watched, WatchedDongle, report_hex,
};
use rigsapp_devices::vendor;
use rigsapp_hid::logitech_hidpp20::RECEIVER_SLOTS;
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{self, Charge, ReplyBody};

use crate::app::{Notice, NoticeDevice, Wake};
use crate::battery_history::Remembered;
use crate::devices::DeviceQueue;
use crate::icon::{BatteryLook, Shows, Tone};
use crate::log;
use crate::taskbar::{self, glyph, glyph_for_name};
use crate::words::pick;

/// A connected device that sent nothing for this long is read again.
pub const SLOW_READ: Duration = Duration::from_secs(5 * 60);
/// When the menu opens, devices not heard for this long are read again.
const MENU_READ: Duration = Duration::from_secs(60);
/// A headset that speaks is read again this many times at most, within this long.
const HEADSET_READS: usize = 3;
const HEADSET_READS_WITHIN: Duration = Duration::from_secs(60);
/// Notifications Rigsapp does not read are logged, up to this many per run.
const LOGGED_OTHER_NOTIFICATIONS: u32 = 20;
/// Thresholds of the notifications (percent), and the level that rearms them.
const LOW: u8 = 15;
const CRITICAL: u8 = 5;
const REARM: u8 = 20;

/// One tray icon: its number among the window's icons (stable for a device's name, so that
/// Windows remembers where the user put it), what it shows, and its tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryIcon {
    pub id: u16,
    pub look: BatteryLook,
    pub tooltip: String,
}

/// What the listeners heard that concerns the Logitech devices' settings and buttons
/// (`logitech.rs`), which have no listener of their own.
#[derive(Debug, Clone)]
pub enum LogitechNews {
    /// A notification of a feature it [follows](Batteries::follow).
    Event(EndpointKey, Message),
    /// A device connected to its receiver.
    Back(DeviceKey),
    /// Asleep, switched off or out of range.
    Lost(DeviceKey),
    Unplugged(EndpointKey),
}

/// A feature of a device: its endpoint, its index there, the feature's index on it.
pub type Followed = (EndpointKey, u8, u8);

/// From the devices' thread and the listeners.
enum Inbound {
    Snapshot {
        levels: Vec<devices::Sample>,
        usb: bool,
    },
    Watched(Result<Watch, String>),
    Read {
        results: Vec<(DeviceKey, Result<BatteryReading, String>)>,
        /// Endpoints that could not be opened: why.
        failed: Vec<(EndpointKey, String)>,
        for_clients: bool,
    },
    Probed {
        key: DeviceKey,
        result: Result<Option<Found>, String>,
    },
    Listener {
        endpoint: EndpointKey,
        event: ListenerEvent,
    },
}

/// The notification already given for the current discharge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Alert {
    None,
    Low,
    Critical,
}

/// What a battery state means for the notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Charging, or back above [`REARM`]: the next discharge is told again.
    Rearm,
    /// Between the thresholds: as before.
    Keep,
    Reach(Alert),
}

/// A reply for the local channel.
pub struct Reply {
    pub client: ClientId,
    pub id: u32,
    pub body: ReplyBody,
}

/// A device of the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuDevice {
    pub name: String,
    /// One of `taskbar::glyph`.
    pub kind: char,
    pub look: BatteryLook,
}

pub struct Batteries {
    /// `None` in the demonstration: no device is touched.
    queue: Option<DeviceQueue>,
    wake: Wake,
    sender: Sender<Inbound>,
    inbox: Receiver<Inbound>,
    tracker: Tracker,
    snapshot_pending: [bool; 2],
    snapshot_updated: Option<Instant>,
    /// Endpoints with a listener.
    listening: HashSet<EndpointKey>,
    /// Receivers whose notification flags Rigsapp changed: the value they had.
    flags_before: BTreeMap<EndpointKey, u32>,
    alerts: HashMap<DeviceKey, Alert>,
    icon_ids: BTreeMap<DeviceKey, u16>,
    /// Devices being read or probed: not asked again meanwhile.
    busy: HashSet<DeviceKey>,
    /// Clients waiting for a reading (`batteries` request).
    waiting: Vec<(ClientId, u32)>,
    other_notifications: u32,
    /// A device came back behind a receiver ([`Batteries::take_linked`]).
    linked: bool,
    followed: HashSet<Followed>,
    logitech_news: Vec<LogitechNews>,
    /// The last [`Batteries::take_inbox`] had nothing but followed notifications.
    only_followed: bool,
    /// A recent Logitech headset spoke ([`Batteries::take_headset_spoke`]), and when it was
    /// listened to lately.
    headset_spoke: bool,
    headset_heard: Vec<Instant>,
    /// A headset was switched on or off, or one of its own settings changed
    /// ([`Batteries::take_headset_changed`]).
    headset_changed: bool,
    /// The levels of the last days, for the devices' pages.
    remembered: Remembered,
}

impl Batteries {
    /// Looks for the wireless devices, and listens to them from now on.
    pub fn start(queue: DeviceQueue, wake: Wake) -> Self {
        let mut batteries = Self::new(Some(queue), wake);
        batteries.remembered = Remembered::load();
        batteries.rescan("at start");
        batteries
    }

    /// Made-up devices showing every look of the icons, and their notifications; no device is
    /// touched (`rigsapp-service --demo-batteries`).
    pub fn demo(wake: Wake) -> (Self, Vec<Notice>) {
        let mut batteries = Self::new(None, wake);
        let now = Instant::now();
        let devices: [(&str, DeviceType, BatteryLevel, Charging, bool); 7] = [
            (
                "Demo mouse",
                DeviceType::Mouse,
                BatteryLevel::Percent(87),
                Charging::Discharging,
                true,
            ),
            (
                "Demo headset",
                DeviceType::Headset,
                BatteryLevel::Percent(12),
                Charging::Discharging,
                true,
            ),
            (
                "Demo keyboard",
                DeviceType::Keyboard,
                BatteryLevel::Percent(4),
                Charging::Discharging,
                true,
            ),
            (
                "Demo earbuds",
                DeviceType::Headset,
                BatteryLevel::Percent(45),
                Charging::Charging,
                true,
            ),
            (
                "Demo trackball",
                DeviceType::Trackball,
                BatteryLevel::Percent(64),
                Charging::Discharging,
                false,
            ),
            (
                "Demo presenter",
                DeviceType::Presenter,
                BatteryLevel::Coarse(CoarseLevel::Good),
                Charging::Discharging,
                true,
            ),
            (
                "Demo touchpad",
                DeviceType::Touchpad,
                BatteryLevel::Percent(100),
                Charging::Full,
                true,
            ),
        ];
        for (slot, (name, kind, level, charging, connected)) in (1..).zip(devices) {
            batteries.tracker.insert(Tracked {
                key: DeviceKey {
                    endpoint: "demo".to_owned(),
                    index: slot,
                },
                name: Some(name.to_owned()),
                kind: Some(kind),
                via: Via::Receiver {
                    product: "Demo receiver".to_owned(),
                    slot,
                },
                source: Some(Reader::Hidpp(BatterySource {
                    feature: 0x1004, // Unified battery
                    index: 0x06,
                    has_percentage: true,
                })),
                connected,
                silence: Silence::None,
                off: false,
                last: Some(BatteryStatus {
                    feature: 0x1004,
                    level,
                    charging,
                    raw: [0; 4],
                }),
                heard_at: Some(now),
                unit: None,
                product_id: None,
            });
        }
        log::line("Battery: demonstration, with made-up devices (no device is read).");
        let keys: Vec<DeviceKey> = batteries
            .tracker
            .devices()
            .iter()
            .map(|device| device.key.clone())
            .collect();
        let notices = keys.iter().filter_map(|key| batteries.check_alert(key)).collect();
        batteries.assign_icon_ids();
        (batteries, notices)
    }

    fn new(queue: Option<DeviceQueue>, wake: Wake) -> Self {
        let (sender, inbox) = mpsc::channel();
        Self {
            queue,
            wake,
            sender,
            inbox,
            tracker: Tracker::new(),
            snapshot_pending: [false; 2],
            snapshot_updated: None,
            listening: HashSet::new(),
            flags_before: BTreeMap::new(),
            alerts: HashMap::new(),
            icon_ids: BTreeMap::new(),
            busy: HashSet::new(),
            waiting: Vec::new(),
            other_notifications: 0,
            linked: false,
            followed: HashSet::new(),
            logitech_news: Vec::new(),
            only_followed: false,
            headset_spoke: false,
            headset_heard: Vec::new(),
            headset_changed: false,
            remembered: Remembered::default(),
        }
    }

    /// A device was plugged in: `true` if it is worth looking for wireless devices again (the
    /// caller waits for its collections to settle, then calls [`Batteries::rescan`]).
    pub fn usb_arrived(&self, vendor_id: u16) -> bool {
        let is_known = matches!(
            vendor_id,
            LOGITECH
                | HYPERX
                | rigsapp_devices::hyperx::KINGSTON
                | rigsapp_devices::rongyuan::VENDOR
                | rigsapp_devices::razer::VENDOR
                | rigsapp_devices::corsair::VENDOR
                | rigsapp_devices::steelseries::VENDOR
        );
        let keeps_its_settings = rigsapp_devices::small_makers::is_vendor(vendor_id)
            || rigsapp_devices::kept_keyboards::is_vendor(vendor_id)
            || rigsapp_devices::pads::is_vendor(vendor_id);
        (is_known || keeps_its_settings) && self.queue.is_some()
    }

    /// Called after coalescing plug events. The same FIFO as other requests
    /// keeps client replies behind a pending Windows snapshot.
    pub fn snapshot(&mut self, usb: bool) {
        let Some(queue) = &self.queue else { return };
        if self.snapshot_pending[1] || self.snapshot_pending[usize::from(usb)] {
            return;
        }
        self.snapshot_pending[usize::from(usb)] = true;
        let (sender, wake) = (self.sender.clone(), Arc::clone(&self.wake));
        queue.run(move || {
            if sender
                .send(Inbound::Snapshot {
                    levels: devices::snapshot(usb),
                    usb,
                })
                .is_ok()
            {
                wake();
            }
        });
    }

    /// Surveys every Logitech endpoint and HyperX dongle again (`why`: for the log), and listens
    /// to the new ones.
    pub fn rescan(&mut self, why: &str) {
        self.snapshot(true);
        let Some(queue) = &self.queue else {
            return;
        };
        log::line(format_args!("Battery: looking for wireless devices ({why})."));
        let listening = self.listening.clone();
        let sink = self.sink();
        let (sender, wake) = (self.sender.clone(), Arc::clone(&self.wake));
        queue.run(move || {
            let watched = devices::watch(&listening, &sink).map_err(|error| error.to_string());
            if sender.send(Inbound::Watched(watched)).is_ok() {
                wake();
            }
        });
    }

    /// Where the listeners send what they hear: to this module, through the tray's thread.
    fn sink(&self) -> Sink {
        let (sender, wake) = (self.sender.clone(), Arc::clone(&self.wake));
        Arc::new(move |endpoint: &EndpointKey, event| {
            let inbound = Inbound::Listener {
                endpoint: endpoint.clone(),
                event,
            };
            if sender.send(inbound).is_ok() {
                wake();
            }
        })
    }

    /// The menu opens: devices not heard for a minute are read.
    pub fn refresh_for_menu(&mut self) {
        if self.snapshot_updated.is_none_or(|t| t.elapsed() >= MENU_READ) {
            self.snapshot(true);
        }
        let targets = self.tracker.to_read(Instant::now().checked_sub(MENU_READ));
        self.read(targets, false);
    }

    /// A client asks for the batteries: every connected device is read, then the client gets
    /// them all; `Some`: the answer right away (nothing to read).
    pub fn refresh_for_client(&mut self, client: ClientId, id: u32) -> Option<ReplyBody> {
        let targets = self.tracker.to_read(None);
        self.snapshot(true);
        if self.queue.is_none() {
            return Some(ReplyBody::Batteries {
                batteries: self.states(),
            });
        }
        self.waiting.push((client, id));
        self.read(targets, true);
        None
    }

    /// Every [`SLOW_READ`]: the connected devices that sent nothing meanwhile are read.
    pub fn slow_read(&mut self) {
        self.remember();
        self.snapshot(true);
        let targets = self.tracker.to_read(Instant::now().checked_sub(SLOW_READ));
        self.read(targets, false);
    }

    /// Whether the slow reading has something to do: a connected device, or one asleep whose
    /// receiver does not tell when it is back.
    pub fn needs_slow_timer(&self) -> bool {
        self.queue.is_some()
            && self
                .tracker
                .devices()
                .iter()
                .any(|device| device.connected || device.is_unread() || device.via.is_radio_snapshot())
    }

    fn read(&mut self, targets: Vec<(DeviceKey, Reader)>, for_clients: bool) {
        let Some(queue) = &self.queue else {
            return;
        };
        let mut by_endpoint: BTreeMap<EndpointKey, Vec<(u8, Reader)>> = BTreeMap::new();
        for (key, reader) in targets {
            // Being read already: its result is on the way.
            if self.busy.insert(key.clone()) || for_clients {
                by_endpoint.entry(key.endpoint).or_default().push((key.index, reader));
            }
        }
        if by_endpoint.is_empty() && !for_clients {
            return;
        }
        let (sender, wake) = (self.sender.clone(), Arc::clone(&self.wake));
        queue.run(move || {
            let mut results = Vec::new();
            let mut failed = Vec::new();
            for (endpoint, targets) in by_endpoint {
                match devices::read_levels(&endpoint, &targets) {
                    Ok(read) => results.extend(read.into_iter().map(|(index, result)| {
                        let key = DeviceKey {
                            endpoint: endpoint.clone(),
                            index,
                        };
                        (key, result)
                    })),
                    Err(error) => failed.push((endpoint, error.to_string())),
                }
            }
            let inbound = Inbound::Read {
                results,
                failed,
                for_clients,
            };
            if sender.send(inbound).is_ok() {
                wake();
            }
        });
    }

    fn probe(&mut self, key: DeviceKey) {
        let Some(queue) = &self.queue else {
            return;
        };
        if !self.busy.insert(key.clone()) {
            return;
        }
        let (sender, wake) = (self.sender.clone(), Arc::clone(&self.wake));
        queue.run(move || {
            let result = devices::probe(&key.endpoint, key.index).map_err(|error| error.to_string());
            if sender.send(Inbound::Probed { key, result }).is_ok() {
                wake();
            }
        });
    }

    /// Whether a device came back behind a receiver since the last call.
    pub fn take_linked(&mut self) -> bool {
        std::mem::take(&mut self.linked)
    }

    /// The notifications to pass on rather than read here.
    pub fn follow(&mut self, features: HashSet<Followed>) {
        self.followed = features;
    }

    /// What the listeners heard for the Logitech devices since the last call; `true`: and nothing
    /// else came (the mouse's moves during a gesture: nothing to draw again).
    pub fn take_logitech_news(&mut self) -> (Vec<LogitechNews>, bool) {
        (std::mem::take(&mut self.logitech_news), self.only_followed)
    }

    /// Whether a recent Logitech headset said something since the last call: perhaps switched on
    /// or off. The caller lets it settle, then looks again.
    pub fn take_headset_spoke(&mut self) -> bool {
        std::mem::take(&mut self.headset_spoke)
    }

    /// Whether a headset was switched on or off, or changed a setting by itself (its mute
    /// button), since the last call.
    pub fn take_headset_changed(&mut self) -> bool {
        std::mem::take(&mut self.headset_changed)
    }

    /// What the devices' thread and the listeners sent: what the user should know, and the
    /// replies for the clients that waited.
    pub fn take_inbox(&mut self) -> (Vec<Notice>, Vec<Reply>) {
        let mut notices = Vec::new();
        let mut replies = Vec::new();
        let now = Instant::now();
        self.only_followed = true;
        while let Ok(inbound) = self.inbox.try_recv() {
            if let Inbound::Listener {
                endpoint,
                event: ListenerEvent::Notification(message),
            } = &inbound
                && message.is_notification()
                && !self.followed.is_empty()
                && self
                    .followed
                    .contains(&(endpoint.clone(), message.device_index(), message.feature_index()))
            {
                self.logitech_news.push(LogitechNews::Event(endpoint.clone(), *message));
                continue;
            }
            self.only_followed = false;
            let touched = match inbound {
                Inbound::Snapshot { levels, usb } => {
                    self.snapshot_pending[usize::from(usb)] = false;
                    if usb {
                        self.snapshot_updated = Some(now);
                    }
                    let awake = |tracker: &Tracker| -> Vec<DeviceKey> {
                        let devices = tracker.devices().iter();
                        devices
                            .filter(|d| d.connected && d.via == Via::Rongyuan)
                            .map(|d| d.key.clone())
                            .collect()
                    };
                    let headsets = |tracker: &Tracker| -> Vec<(DeviceKey, bool)> {
                        let devices = tracker.devices().iter();
                        devices
                            .filter(|d| d.via.has_page_to_refresh())
                            .map(|d| (d.key.clone(), d.connected))
                            .collect()
                    };
                    let before = awake(&self.tracker);
                    let headsets_before = headsets(&self.tracker);
                    let keys = self.tracker.snapshot(levels, usb, now);
                    // A mouse that did not answer until now: it can be listed and read.
                    self.linked |= awake(&self.tracker).iter().any(|key| !before.contains(key));
                    // A headset switched on or off without a word: its page follows.
                    self.headset_spoke |= headsets(&self.tracker)
                        .iter()
                        .any(|(key, on)| headsets_before.contains(&(key.clone(), !on)));
                    self.alerts.retain(|key, _| {
                        !(key.endpoint.starts_with("bt-")
                            || usb
                                && [
                                    "keychron-",
                                    "rongyuan-",
                                    "lightspeed-",
                                    "razer-",
                                    "corsair-",
                                    "steelseries-",
                                    "small-",
                                    "kept-",
                                    "hyperx-",
                                ]
                                .iter()
                                .any(|bus| key.endpoint.starts_with(bus)))
                            || keys.contains(key)
                    });
                    keys
                }
                Inbound::Watched(result) => self.watched(result, now),
                Inbound::Read {
                    results,
                    failed,
                    for_clients,
                } => {
                    let touched = self.read_back(results, failed, now);
                    if for_clients {
                        let batteries = self.states();
                        replies.extend(self.waiting.drain(..).map(|(client, id)| Reply {
                            client,
                            id,
                            body: ReplyBody::Batteries {
                                batteries: batteries.clone(),
                            },
                        }));
                    }
                    touched
                }
                Inbound::Probed { key, result } => self.probed(key, result, now),
                Inbound::Listener { endpoint, event } => self.listened(&endpoint, event, now),
            };
            notices.extend(touched.iter().filter_map(|key| self.check_alert(key)));
        }
        self.assign_icon_ids();
        if !self.only_followed {
            self.remember();
        }
        (notices, replies)
    }

    /// Keeps the levels known now. No waking up for it: called when something was heard, and
    /// at each slow reading.
    fn remember(&mut self) {
        self.remembered.look(self.tracker.devices(), self.queue.as_ref());
    }

    /// The PC slept: the levels were not followed meanwhile.
    pub fn slept(&mut self) {
        self.remembered.slept();
    }

    /// The last days of a device's battery, and how long it lasts.
    pub fn history(&self, name: &str) -> ReplyBody {
        self.remembered.told(name)
    }

    /// A survey of every endpoint; the devices it touched.
    fn watched(&mut self, result: Result<Watch, String>, now: Instant) -> Vec<DeviceKey> {
        let mut watch = match result {
            Ok(watch) => watch,
            Err(error) => {
                log::line(format_args!("Battery: the devices could not be listed: {error}"));
                return Vec::new();
            }
        };
        // Every endpoint, wired ones too: a device that should show and does not is explained
        // there (its battery feature not found…).
        for endpoint in &watch.logitech {
            let scanned = &endpoint.scanned;
            log_endpoint(endpoint);
            if let Some(Ok(change)) = &endpoint.flags
                && change.changed()
            {
                self.flags_before.entry(scanned.key.clone()).or_insert(change.before);
            }
            if let Some(Ok(())) = endpoint.listener {
                self.listening.insert(scanned.key.clone());
            }
            self.tracker.surveyed(scanned, now);
        }
        for watched in &watch.hyperx {
            log_dongle(watched);
            if let Some(Ok(())) = watched.listener {
                self.listening.insert(watched.dongle.key.clone());
            }
            self.tracker.dongle_surveyed(&watched.dongle, now);
        }
        for (endpoint, listener) in watch.lightspeed.drain(..) {
            match listener {
                Ok(()) => {
                    log::line(format_args!("Battery: listening to a Logitech headset ({endpoint})."));
                    self.listening.insert(endpoint);
                }
                Err(error) => log::line(format_args!("Battery: {endpoint} not listened to: {error}")),
            }
        }
        log_unused_dongles(&watch);
        if self.tracker.devices().is_empty() {
            log::line("Battery: no wireless device (wired ones have no battery to show).");
        }
        // Endpoints gone meanwhile: their listeners say so on their own.
        self.tracker.devices().iter().map(|device| device.key.clone()).collect()
    }

    fn read_back(
        &mut self,
        results: Vec<(DeviceKey, Result<BatteryReading, String>)>,
        failed: Vec<(EndpointKey, String)>,
        now: Instant,
    ) -> Vec<DeviceKey> {
        let mut touched = Vec::new();
        for (key, result) in results {
            self.busy.remove(&key);
            let label = self.label(&key);
            let reading = match result {
                Ok(reading) => Some(reading),
                Err(error) => {
                    log::line(format_args!(
                        "Battery: {label} not read ({error}): it will be asked again."
                    ));
                    None
                }
            };
            if self.tracker.read(&key, reading, now) {
                if let Some(BatteryReading::Status(status)) = reading {
                    log::line(format_args!(
                        "Battery: {label}: {status} (read, raw {:02X?}).",
                        status.raw
                    ));
                }
                touched.push(key);
            }
        }
        for (endpoint, error) in failed {
            log::line(format_args!("Battery: {endpoint} not opened to read: {error}"));
            self.busy.retain(|key| key.endpoint != endpoint);
        }
        touched
    }

    fn probed(&mut self, key: DeviceKey, result: Result<Option<Found>, String>, now: Instant) -> Vec<DeviceKey> {
        self.busy.remove(&key);
        match result {
            Ok(found) => {
                match &found {
                    Some(found) => log::line(format_args!(
                        "Battery: slot {} of {}: {}",
                        key.index,
                        key.endpoint,
                        describe_found(found)
                    )),
                    None => log::line(format_args!(
                        "Battery: slot {} of {} is empty.",
                        key.index, key.endpoint
                    )),
                }
                self.linked |= RECEIVER_SLOTS.contains(&key.index)
                    && matches!(&found, Some(found) if matches!(found.state, FoundState::Answered { .. }));
                self.tracker.probed(&key, found.as_ref(), now);
                vec![key]
            }
            Err(error) => {
                log::line(format_args!(
                    "Battery: slot {} of {} not asked: {error}",
                    key.index, key.endpoint
                ));
                Vec::new()
            }
        }
    }

    fn listened(&mut self, endpoint: &EndpointKey, event: ListenerEvent, now: Instant) -> Vec<DeviceKey> {
        let (heard, raw) = match event {
            ListenerEvent::Notification(message) => (self.tracker.heard(endpoint, &message, now), hex(&message)),
            ListenerEvent::Hyperx(report) => (self.tracker.heard_hyperx(endpoint, &report, now), report_hex(&report)),
            ListenerEvent::Lightspeed => {
                // Not more than a few times a minute: reading it might make it speak again.
                self.headset_heard
                    .retain(|&heard| now.duration_since(heard) < HEADSET_READS_WITHIN);
                if self.headset_heard.len() < HEADSET_READS && !self.headset_spoke {
                    self.headset_heard.push(now);
                    self.headset_spoke = true;
                }
                return Vec::new();
            }
            ListenerEvent::Stopped(reason) => {
                log::line(format_args!("Battery: stopped listening to {endpoint} ({reason})."));
                self.listening.remove(endpoint);
                self.logitech_news.push(LogitechNews::Unplugged(endpoint.clone()));
                // A receiver unplugged forgets its flags: nothing to put back.
                self.flags_before.remove(endpoint);
                let gone: Vec<DeviceKey> = self
                    .tracker
                    .devices()
                    .iter()
                    .filter(|device| &device.key.endpoint == endpoint)
                    .map(|device| device.key.clone())
                    .collect();
                for key in &gone {
                    log::line(format_args!("Battery: {} gone.", self.label(key)));
                    self.alerts.remove(key);
                }
                self.tracker.endpoint_gone(endpoint);
                return Vec::new();
            }
        };
        match heard {
            Heard::Battery { key, changed } => {
                let label = self.label(&key);
                let status = self
                    .tracker
                    .get(&key)
                    .and_then(|device| device.last)
                    .map_or_else(|| "no level".to_owned(), |status| status.to_string());
                let note = if changed { "" } else { ", unchanged" };
                log::line(format_args!("Battery: {label}: {status} (event {raw}{note})."));
                vec![key]
            }
            Heard::Linked(key) => {
                self.linked |= RECEIVER_SLOTS.contains(&key.index);
                self.headset_changed |= key.index == DONGLE_INDEX;
                self.logitech_news.push(LogitechNews::Back(key.clone()));
                log::line(format_args!("Battery: {} connected ({raw}).", self.label(&key)));
                if let Some(source) = self.tracker.get(&key).and_then(|device| device.source) {
                    self.read(vec![(key.clone(), source)], false);
                }
                Vec::new()
            }
            Heard::Unlinked(key) => {
                self.headset_changed |= key.index == DONGLE_INDEX;
                self.logitech_news.push(LogitechNews::Lost(key.clone()));
                log::line(format_args!(
                    "Battery: {} asleep, switched off or out of range ({raw}).",
                    self.label(&key)
                ));
                vec![key]
            }
            Heard::Unpaired(key) => {
                log::line(format_args!("Battery: slot {} unpaired ({raw}).", key.index));
                self.alerts.remove(&key);
                Vec::new()
            }
            Heard::Unknown(key) => {
                self.logitech_news.push(LogitechNews::Back(key.clone()));
                log::line(format_args!(
                    "Battery: slot {} of {endpoint} speaks ({raw}): asking what it is.",
                    key.index
                ));
                self.probe(key);
                Vec::new()
            }
            Heard::Setting(key) => {
                self.headset_changed = true;
                log::line(format_args!("Headset: {} changed a setting ({raw}).", self.label(&key)));
                Vec::new()
            }
            Heard::Nothing => Vec::new(),
            Heard::Ignored => {
                if self.other_notifications < LOGGED_OTHER_NOTIFICATIONS {
                    self.other_notifications += 1;
                    let last = if self.other_notifications == LOGGED_OTHER_NOTIFICATIONS {
                        " (the next ones are not logged)"
                    } else {
                        ""
                    };
                    log::line(format_args!(
                        "Battery: notification not read from {endpoint}: {raw}{last}"
                    ));
                }
                Vec::new()
            }
        }
    }

    fn label(&self, key: &DeviceKey) -> String {
        self.tracker
            .get(key)
            .map_or_else(|| format!("slot {} of {}", key.index, key.endpoint), Tracked::label)
    }

    /// The notification `key`'s battery calls for, if any (once per discharge and threshold).
    fn check_alert(&mut self, key: &DeviceKey) -> Option<Notice> {
        let device = self.tracker.get(key)?;
        let status = device.last.filter(|_| device.connected)?;
        let current = self.alerts.get(key).copied().unwrap_or(Alert::None);
        match verdict(&status) {
            Verdict::Rearm => {
                self.alerts.insert(key.clone(), Alert::None);
                None
            }
            Verdict::Keep => None,
            Verdict::Reach(alert) if alert > current => {
                let name = device.label();
                let shown = NoticeDevice {
                    name: name.clone(),
                    kind: glyph_of(device),
                };
                self.alerts.insert(key.clone(), alert);
                let notice = match alert {
                    Alert::Critical => Notice::new(
                        &pick(
                            format!("{name}: battery almost empty"),
                            format!("{name}\u{A0}: batterie presque vide"),
                        ),
                        pick(
                            format!("Battery: {}. Charge it now.", status.level),
                            format!(
                                "Batterie\u{A0}: {}. Recharge-le maintenant.",
                                level_in_french(status.level)
                            ),
                        ),
                    ),
                    _ => Notice::new(
                        &pick(format!("{name}: battery low"), format!("{name}\u{A0}: batterie faible")),
                        pick(
                            format!("Battery: {}. Charge it soon.", status.level),
                            format!(
                                "Batterie\u{A0}: {}. Pense à le recharger.",
                                level_in_french(status.level)
                            ),
                        ),
                    ),
                };
                log::line(format_args!("Battery: notification \"{}\".", notice.title));
                Some(notice.about(shown))
            }
            Verdict::Reach(_) => None,
        }
    }

    /// Gives each device shown an icon number, kept while it stays.
    fn assign_icon_ids(&mut self) {
        let shown: Vec<(DeviceKey, String)> = self
            .tracker
            .each_once()
            .map(|device| (device.key.clone(), device.label()))
            .collect();
        self.icon_ids
            .retain(|key, _| shown.iter().any(|(shown, _)| shown == key));
        for (key, name) in shown {
            if !self.icon_ids.contains_key(&key) {
                let taken: BTreeSet<u16> = self.icon_ids.values().copied().collect();
                self.icon_ids.insert(key, icon_id(&name, &taken));
            }
        }
    }

    /// The icons to show, one per device that is there: not a headset that is off.
    pub fn icons(&self) -> Vec<BatteryIcon> {
        self.tracker
            .each_once()
            .filter(|device| device.is_present())
            .filter_map(|device| {
                Some(BatteryIcon {
                    id: *self.icon_ids.get(&device.key)?,
                    look: look_of(device),
                    tooltip: tooltip_of(device),
                })
            })
            .collect()
    }

    /// The same devices, for the taskbar.
    pub fn taskbar_items(&self, french: bool) -> Vec<taskbar::Item> {
        self.tracker
            .each_once()
            .filter(|device| device.is_present())
            .map(|device| taskbar_item(device, french))
            .collect()
    }

    /// The devices of the tray menu, those that are there: what is known when it opens (the
    /// reading it starts updates the icons at once, and the menu the next time).
    pub fn menu_devices(&self) -> Vec<MenuDevice> {
        self.tracker
            .each_once()
            .filter(|device| device.is_present())
            .map(|device| MenuDevice {
                name: device.label(),
                kind: glyph_of(device),
                look: look_of(device),
            })
            .collect()
    }

    /// The devices, for the local channel. Of two units of one model, the second comes last.
    pub fn states(&self) -> Vec<protocol::Battery> {
        let shown: Vec<&Tracked> = self.tracker.each_once().collect();
        let mut states: Vec<_> = shown
            .iter()
            .map(|device| {
                let is_first = |other: &&Tracked| {
                    other.unit.is_some()
                        && other.key != device.key
                        && other.has_name_of(device)
                        && other.rank() > device.rank()
                };
                protocol::Battery {
                    twin: device.unit.is_some() && shown.iter().any(is_first),
                    ..to_protocol(device)
                }
            })
            .collect();
        states.sort_by_key(|battery| battery.twin);
        states
    }

    /// Puts back the notification flags Rigsapp changed. Called once the devices' thread has
    /// stopped (this waits for the receivers: a few milliseconds each). Not while G HUB runs:
    /// it set them too, and needs them.
    pub fn shutdown(&mut self) {
        self.remember();
        self.remembered.save();
        if self.flags_before.is_empty() {
            return;
        }
        if let Ok(Some(app)) = vendor::running_vendor_app(LOGITECH) {
            log::line(format_args!(
                "Battery: {app} runs: the receivers' notification flags are left set (it uses them)."
            ));
            return;
        }
        for (endpoint, before) in std::mem::take(&mut self.flags_before) {
            match devices::restore_flags(&endpoint, before) {
                Ok(change) => log::line(format_args!(
                    "Battery: notification flags of {endpoint} put back: 0x{:06X} → 0x{:06X}.",
                    change.before, change.after
                )),
                Err(error) => log::line(format_args!(
                    "Battery: notification flags of {endpoint} not put back (0x{before:06X}): {error}"
                )),
            }
        }
    }
}

/// What `status` means for the notifications.
fn verdict(status: &BatteryStatus) -> Verdict {
    if is_charging(status.charging) {
        return Verdict::Rearm;
    }
    match status.level {
        BatteryLevel::Percent(percent) | BatteryLevel::Estimated { percent, .. } => {
            if percent <= CRITICAL {
                Verdict::Reach(Alert::Critical)
            } else if percent <= LOW {
                Verdict::Reach(Alert::Low)
            } else if percent > REARM {
                Verdict::Rearm
            } else {
                Verdict::Keep
            }
        }
        BatteryLevel::Coarse(CoarseLevel::Critical) => Verdict::Reach(Alert::Critical),
        BatteryLevel::Coarse(CoarseLevel::Low) => Verdict::Reach(Alert::Low),
        BatteryLevel::Coarse(CoarseLevel::Good | CoarseLevel::Full) => Verdict::Rearm,
        BatteryLevel::Unknown => Verdict::Keep,
    }
}

pub fn is_charging(charging: Charging) -> bool {
    matches!(charging, Charging::Charging | Charging::ChargingSlowly | Charging::Full)
}

fn look_of(device: &Tracked) -> BatteryLook {
    let level = device.last.map(|status| status.level);
    let shows = match level {
        Some(BatteryLevel::Percent(percent) | BatteryLevel::Estimated { percent, .. }) => Shows::Percent(percent),
        Some(BatteryLevel::Coarse(level)) => Shows::Bars(match level {
            CoarseLevel::Critical => 1,
            CoarseLevel::Low => 2,
            CoarseLevel::Good => 3,
            CoarseLevel::Full => 4,
        }),
        Some(BatteryLevel::Unknown) | None => Shows::Unknown,
    };
    let tone = match device.last {
        _ if !device.connected => Tone::Asleep,
        Some(status) if is_charging(status.charging) => Tone::Charging,
        Some(status) => match verdict(&status) {
            Verdict::Reach(Alert::Critical) => Tone::Critical,
            Verdict::Reach(_) => Tone::Low,
            _ => Tone::Normal,
        },
        None => Tone::Normal,
    };
    BatteryLook { shows, tone }
}

/// The kind of a device, as a character of `taskbar::glyph`.
fn glyph_of(device: &Tracked) -> char {
    match device.kind {
        Some(DeviceType::Mouse | DeviceType::Trackball | DeviceType::Touchpad) => glyph::MOUSE,
        Some(DeviceType::Keyboard | DeviceType::Numpad) => glyph::KEYBOARD,
        Some(DeviceType::Headset) => glyph::HEADSET,
        _ => glyph_for_name(&device.label()).unwrap_or(if device.via == Via::Bluetooth {
            glyph::BLUETOOTH
        } else {
            glyph::OTHER
        }),
    }
}

fn taskbar_item(device: &Tracked, french: bool) -> taskbar::Item {
    let look = look_of(device);
    let kind = glyph_of(device);
    let mut icons = String::from(kind);
    if look.tone == Tone::Charging {
        icons.push(glyph::CHARGING);
    }
    let text = match look.shows {
        // French puts a (narrow, unbreakable) space before the sign.
        Shows::Percent(percent) if french => format!("{percent}\u{202F}%"),
        Shows::Percent(percent) => format!("{percent}%"),
        Shows::Bars(bars) => {
            icons.push(glyph::LEVELS[usize::from(bars.clamp(1, 4)) - 1]);
            String::new()
        }
        Shows::Unknown => "\u{2013}".to_owned(),
    };
    let level = match look.shows {
        Shows::Percent(_) => text.clone(),
        Shows::Bars(bars) => {
            let words = if french {
                ["presque vide", "faible", "bonne", "pleine"]
            } else {
                ["almost empty", "low", "good", "full"]
            };
            words[usize::from(bars.clamp(1, 4)) - 1].to_owned()
        }
        Shows::Unknown => if french { "pas encore lue" } else { "not read yet" }.to_owned(),
    };
    let state = match (look.tone, french) {
        (Tone::Charging, false) => " (charging)",
        (Tone::Charging, true) => " (en charge)",
        (Tone::Asleep, false) => " (asleep or off)",
        (Tone::Asleep, true) => " (en veille ou éteint)",
        _ => "",
    };
    let colon = if french { "\u{A0}:" } else { ":" };
    taskbar::Item {
        icons,
        text,
        tone: look.tone,
        tooltip: format!("{}{colon} {level}{state}", device.label()),
    }
}

fn tooltip_of(device: &Tracked) -> String {
    let name = device.label();
    match (device.connected, device.last) {
        (true, Some(status)) if device.via == Via::Bluetooth => {
            format!("{name}\nBluetooth · {}", level_text(status.level))
        }
        (true, Some(status)) => format!("{name}\n{}", status_text(status)),
        (true, None) => format!("{name}\n{}", pick("Battery not read yet", "Batterie pas encore lue")),
        (false, last) => format!(
            "{name}\n{}{}",
            pick("Asleep, off or out of range", "En veille, éteint ou hors de portée"),
            last_text(last)
        ),
    }
}

/// The level a sleeping device had, after what it does now; nothing if it never gave it.
fn last_text(last: Option<BatteryStatus>) -> String {
    last.map(|status| {
        pick(
            format!(" (last: {})", status.level),
            format!(" (dernière valeur\u{A0}: {})", level_in_french(status.level)),
        )
    })
    .unwrap_or_default()
}

fn level_text(level: BatteryLevel) -> String {
    pick(level.to_string(), level_in_french(level))
}

fn status_text(status: BatteryStatus) -> String {
    let charging = match status.charging {
        // The usual state says nothing more.
        Charging::Discharging => "",
        Charging::Charging => ", en charge",
        Charging::ChargingSlowly => ", en charge lente",
        Charging::Full => ", chargée et branchée",
        Charging::Error => ", problème de charge",
        Charging::Unknown(_) => ", état de charge inconnu",
    };
    pick(
        status.to_string(),
        format!("{}{charging}", level_in_french(status.level)),
    )
}

fn level_in_french(level: BatteryLevel) -> String {
    match level {
        BatteryLevel::Percent(percent) => format!("{percent}\u{202F}%"),
        BatteryLevel::Estimated { percent, .. } => format!("environ {percent}\u{202F}%"),
        BatteryLevel::Coarse(level) => match level {
            CoarseLevel::Critical => "presque vide",
            CoarseLevel::Low => "faible",
            CoarseLevel::Good => "bonne",
            CoarseLevel::Full => "pleine",
        }
        .to_owned(),
        BatteryLevel::Unknown => "niveau inconnu".to_owned(),
    }
}

fn to_protocol(device: &Tracked) -> protocol::Battery {
    let level = device.last.map(|status| status.level);
    protocol::Battery {
        name: device.label(),
        kind: device.kind.map(|kind| kind.to_string()),
        via: via_text(&device.via),
        twin: false,
        connected: device.connected,
        percent: level.and_then(|level| level.percent()),
        estimated: matches!(level, Some(BatteryLevel::Estimated { .. })),
        coarse: match level {
            Some(BatteryLevel::Coarse(level)) => Some(level.to_string()),
            _ => None,
        },
        charging: match device.last.map(|status| status.charging) {
            Some(Charging::Discharging) => Charge::Discharging,
            Some(Charging::Charging) => Charge::Charging,
            Some(Charging::ChargingSlowly) => Charge::ChargingSlowly,
            Some(Charging::Full) => Charge::Full,
            Some(Charging::Error) => Charge::Error,
            Some(Charging::Unknown(_)) | None => Charge::Unknown,
        },
    }
}

fn via_text(via: &Via) -> String {
    match via {
        Via::Bluetooth => "Bluetooth".to_owned(),
        Via::Rongyuan
        | Via::Lightspeed
        | Via::Razer { .. }
        | Via::Corsair { .. }
        | Via::SteelSeries { .. }
        | Via::HyperX { .. }
        | Via::Small { .. } => "2.4 GHz".to_owned(),
        Via::Keychron { receiver } => if *receiver { "2.4 GHz" } else { "USB" }.to_owned(),
        Via::Direct { product } => format!("plugged in ({product})"),
        Via::Receiver { product, slot } => format!("{product}, slot {slot}"),
    }
}

/// An icon number for a device named `name`: the same each time (Windows remembers by it
/// whether the user keeps the icon in sight), another one if taken. In 0x0100..0xFF00: the
/// tray's messages carry it in 16 bits, and Rigsapp's own icon is 1.
fn icon_id(name: &str, taken: &BTreeSet<u16>) -> u16 {
    const FIRST: u32 = 0x0100;
    const COUNT: u32 = 0xFE00;
    // FNV-1a: a tiny hash that stays the same from one build to the next (unlike the standard
    // library's, which is randomised).
    let hash = name.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    let mut offset = hash % COUNT;
    loop {
        let id = u16::try_from(FIRST + offset).unwrap_or(0x0100);
        if !taken.contains(&id) {
            return id;
        }
        offset = (offset + 1) % COUNT;
    }
}

/// A HID++ message as the log shows it: "11 FF 0C 00 …".
pub fn hex(message: &Message) -> String {
    let mut text = String::new();
    for (at, byte) in message.to_bytes().iter().enumerate() {
        if at > 0 {
            text.push(' ');
        }
        let _ = write!(text, "{byte:02X}");
    }
    text
}

/// One endpoint of a survey, and its devices, for the log.
fn log_endpoint(watched: &Watched) {
    let scanned: &Scanned = &watched.scanned;
    let mut line = format!(
        "Battery: {:04X}:{:04X} interface {} \"{}\"",
        scanned.vendor_id,
        scanned.product_id,
        scanned.interface_number,
        scanned.product.as_deref().unwrap_or("?")
    );
    match &scanned.survey {
        Err(error) => {
            let _ = write!(line, ": not read ({error})");
        }
        Ok(Survey::Direct(_)) => line.push_str(": plugged in directly"),
        Ok(Survey::Receiver(slots)) => {
            let _ = write!(line, ": receiver, {} device(s) paired", slots.len());
        }
    }
    match &watched.flags {
        Some(Ok(change)) if change.changed() => {
            let _ = write!(
                line,
                "; notification flags 0x{:06X} → 0x{:06X}",
                change.before, change.after
            );
        }
        Some(Ok(change)) => {
            let _ = write!(line, "; notification flags 0x{:06X} (set already)", change.after);
        }
        Some(Err(error)) => {
            let _ = write!(line, "; notification flags not set: {error}");
        }
        None => {}
    }
    match &watched.listener {
        Some(Ok(())) => line.push_str("; listening"),
        Some(Err(error)) => {
            let _ = write!(line, "; not listened to: {error}");
        }
        None => {}
    }
    let _ = write!(line, " [{}]", scanned.key);
    log::line(line);
    let found: Vec<&Found> = match &scanned.survey {
        Ok(Survey::Direct(found)) => vec![found],
        Ok(Survey::Receiver(slots)) => slots.iter().collect(),
        Err(_) => Vec::new(),
    };
    for found in found {
        let place = if found.device_index == 0xFF {
            "device".to_owned()
        } else {
            format!("slot {}", found.device_index)
        };
        log::line(format_args!("Battery:   {place}: {}", describe_found(found)));
    }
}

/// A HyperX dongle of a survey, for the log: the collection used, its replies raw.
fn log_dongle(watched: &WatchedDongle) {
    let dongle = &watched.dongle;
    let mut line = format!(
        "Battery: {HYPERX:04X}:{:04X} \"{}\": HyperX dongle of a {}, collection {}",
        dongle.product_id,
        dongle.product.as_deref().unwrap_or("?"),
        dongle.name,
        dongle.usage
    );
    if dongle.by_feature {
        line.push_str(" (feature reports)");
    }
    if dongle.by_control {
        line.push_str(" (its output reports hang: sent through the control channel)");
    }
    match &dongle.reading {
        Ok(BatteryReading::Status(status)) => {
            let _ = write!(line, "; {status}");
        }
        Ok(BatteryReading::HeadsetOff) => line.push_str("; headset switched off or out of range"),
        Ok(BatteryReading::NoBattery) => line.push_str("; no battery"),
        Err(error) => {
            let _ = write!(line, "; not read: {error}");
        }
    }
    match &watched.listener {
        Some(Ok(())) => line.push_str("; listening"),
        Some(Err(error)) => {
            let _ = write!(line, "; not listened to: {error}");
        }
        None => {}
    }
    let _ = write!(line, " [{}]", dongle.key);
    log::line(line);
    for reply in &dongle.replies {
        log::line(format_args!("Battery:   reply {}", report_hex(reply)));
    }
}

/// A known HyperX dongle that Rigsapp could not use (no vendor collection on its interface 3):
/// all its collections, to find the right one from afar.
fn log_unused_dongles(watch: &Watch) {
    let unused: Vec<&DongleCollection> = watch
        .hyperx_collections
        .iter()
        .filter(|collection| {
            !watch
                .hyperx
                .iter()
                .any(|watched| watched.dongle.product_id == collection.product_id)
        })
        .collect();
    if unused.is_empty() {
        return;
    }
    log::line("Battery: a HyperX dongle without the collection Rigsapp reads; its collections:");
    for collection in unused {
        log::line(format_args!(
            "Battery:   {HYPERX:04X}:{:04X} interface {} usage {:04X}:{:04X} \"{}\" [{}]",
            collection.product_id,
            collection.interface_number,
            collection.usage_page,
            collection.usage,
            collection.product.as_deref().unwrap_or("?"),
            collection.path
        ));
    }
}

/// A device as it answered, for the log: protocol, name, type, battery and its raw bytes.
fn describe_found(found: &Found) -> String {
    match &found.state {
        FoundState::NoAnswer => "no answer (asleep, switched off or out of range)".to_owned(),
        FoundState::Hidpp10 => "HID++ 1.0 device, not read".to_owned(),
        FoundState::Failed(error) => format!("error {error}"),
        FoundState::Answered {
            protocol,
            name,
            kind,
            battery,
            battery_source,
            ..
        } => {
            let battery = match (battery, battery_source) {
                (Ok(BatteryReading::Status(status)), Some(source)) => format!(
                    "battery 0x{:04X} at index 0x{:02X}{}, raw {:02X?}: {status}",
                    source.feature,
                    source.index,
                    if source.has_percentage { " (percent)" } else { "" },
                    status.raw
                ),
                (Ok(BatteryReading::HeadsetOff), _) => "headset switched off".to_owned(),
                (Ok(_), _) => "no battery".to_owned(),
                (Err(error), _) => format!("battery not read: {error}"),
            };
            let model = found
                .model
                .as_ref()
                .map_or_else(String::new, |model| format!(" ({model})"));
            format!(
                "HID++ {protocol}, \"{}\"{model}, {}, {battery}",
                name.as_deref().unwrap_or("no name"),
                kind.map_or_else(|| "type unknown".to_owned(), |kind| kind.to_string())
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(level: BatteryLevel, charging: Charging) -> BatteryStatus {
        BatteryStatus {
            feature: 0x1004,
            level,
            charging,
            raw: [0; 4],
        }
    }

    fn percent(value: u8) -> BatteryStatus {
        status(BatteryLevel::Percent(value), Charging::Discharging)
    }

    fn device(last: Option<BatteryStatus>, connected: bool) -> Tracked {
        Tracked {
            key: DeviceKey {
                endpoint: "receiver".to_owned(),
                index: 1,
            },
            name: Some("G502 X LIGHTSPEED".to_owned()),
            kind: Some(DeviceType::Mouse),
            via: Via::Receiver {
                product: "USB Receiver".to_owned(),
                slot: 1,
            },
            source: Some(Reader::Hidpp(BatterySource {
                feature: 0x1004,
                index: 0x06,
                has_percentage: true,
            })),
            connected,
            silence: Silence::None,
            off: false,
            last,
            heard_at: None,
            unit: None,
            product_id: None,
        }
    }

    fn noop() -> Wake {
        Arc::new(|| {})
    }

    #[test]
    fn a_headset_that_is_off_leaves_the_taskbar_and_the_tray() {
        let mut batteries = Batteries::new(None, noop());
        let headset = |off| Tracked {
            key: DeviceKey {
                endpoint: "dongle".to_owned(),
                index: 0,
            },
            name: Some("HyperX Cloud Alpha Wireless".to_owned()),
            kind: Some(DeviceType::Headset),
            off,
            ..device(Some(percent(39)), !off)
        };
        let mut shown = |off| {
            batteries.tracker.insert(headset(off));
            batteries.assign_icon_ids();
            (batteries.taskbar_items(false).len(), batteries.icons().len())
        };
        assert_eq!(shown(false), (1, 1));
        assert_eq!(shown(true), (0, 0));
        assert_eq!(shown(false), (1, 1), "back once it is on");
        batteries.tracker.insert(headset(true));
        assert!(batteries.menu_devices().is_empty(), "nor in the menu");
    }

    #[test]
    fn writes_each_device_for_the_taskbar() {
        let item = |last, connected, french| taskbar_item(&device(last, connected), french);
        let usual = item(Some(percent(87)), true, true);
        assert_eq!(usual.icons, glyph::MOUSE.to_string());
        assert_eq!(usual.text, "87\u{202F}%");
        assert_eq!(usual.tooltip, "G502 X LIGHTSPEED\u{A0}: 87\u{202F}%");
        assert_eq!(item(Some(percent(87)), true, false).text, "87%");
        assert_eq!(item(Some(percent(12)), true, false).tone, Tone::Low);

        let charging = item(Some(status(BatteryLevel::Percent(40), Charging::Charging)), true, false);
        assert_eq!(charging.icons, format!("{}{}", glyph::MOUSE, glyph::CHARGING));
        assert_eq!(charging.tooltip, "G502 X LIGHTSPEED: 40% (charging)");

        let asleep = item(Some(percent(64)), false, true);
        assert_eq!((asleep.tone, asleep.text.as_str()), (Tone::Asleep, "64\u{202F}%"));
        assert_eq!(item(None, true, false).tooltip, "G502 X LIGHTSPEED: not read yet");

        let rough = status(BatteryLevel::Coarse(CoarseLevel::Good), Charging::Discharging);
        let rough = item(Some(rough), true, false);
        assert_eq!(rough.icons, format!("{}{}", glyph::MOUSE, glyph::LEVELS[2]));
        assert_eq!(
            (rough.text.as_str(), rough.tooltip.as_str()),
            ("", "G502 X LIGHTSPEED: good")
        );

        let earbuds = Tracked {
            name: Some("Galaxy Buds2 Pro".to_owned()),
            kind: None,
            via: Via::Bluetooth,
            ..device(Some(percent(50)), true)
        };
        assert_eq!(taskbar_item(&earbuds, false).icons, glyph::HEADSET.to_string());
    }

    #[test]
    fn notifies_once_per_threshold_and_discharge() {
        let mut batteries = Batteries::new(None, noop());
        let key = device(None, true).key;
        let mut at = |level: BatteryStatus, connected: bool| {
            batteries.tracker.insert(device(Some(level), connected));
            batteries.check_alert(&key).map(|notice| notice.title)
        };
        assert_eq!(at(percent(40), true), None);
        assert_eq!(at(percent(15), true).as_deref(), Some("G502 X LIGHTSPEED: battery low"));
        assert_eq!(at(percent(14), true), None, "once");
        assert_eq!(at(percent(16), true), None, "between the thresholds: no rearm");
        assert_eq!(at(percent(15), true), None);
        assert_eq!(
            at(percent(5), true).as_deref(),
            Some("G502 X LIGHTSPEED: battery almost empty")
        );
        assert_eq!(at(percent(3), true), None);
        assert_eq!(at(percent(3), false), None, "asleep: what it said last is not news");
        // Charged a little: rearmed.
        assert_eq!(at(status(BatteryLevel::Percent(8), Charging::Charging), true), None);
        assert_eq!(
            at(percent(8), true).as_deref(),
            Some("G502 X LIGHTSPEED: battery low"),
            "the next discharge is told again"
        );
        assert_eq!(
            at(
                status(BatteryLevel::Coarse(CoarseLevel::Critical), Charging::Discharging),
                true
            )
            .as_deref(),
            Some("G502 X LIGHTSPEED: battery almost empty"),
            "a rough level counts too"
        );
    }

    #[test]
    fn the_icon_says_level_charge_and_sleep() {
        let look = |last: Option<BatteryStatus>, connected: bool| look_of(&device(last, connected));
        assert_eq!(
            look(Some(percent(87)), true),
            BatteryLook {
                shows: Shows::Percent(87),
                tone: Tone::Normal
            }
        );
        assert_eq!(look(Some(percent(12)), true).tone, Tone::Low);
        assert_eq!(look(Some(percent(4)), true).tone, Tone::Critical);
        assert_eq!(
            look(Some(status(BatteryLevel::Percent(45), Charging::Charging)), true).tone,
            Tone::Charging
        );
        assert_eq!(look(Some(percent(4)), false).tone, Tone::Asleep);
        assert_eq!(
            look(
                Some(status(BatteryLevel::Coarse(CoarseLevel::Good), Charging::Discharging)),
                true
            )
            .shows,
            Shows::Bars(3)
        );
        assert_eq!(look(None, true).shows, Shows::Unknown);

        assert_eq!(
            tooltip_of(&device(Some(percent(87)), true)),
            "G502 X LIGHTSPEED\n87%, discharging"
        );
        assert_eq!(
            tooltip_of(&device(Some(percent(64)), false)),
            "G502 X LIGHTSPEED\nAsleep, off or out of range (last: 64%)"
        );
    }

    #[test]
    fn the_channel_gets_each_device() {
        let battery = to_protocol(&device(
            Some(status(
                BatteryLevel::Estimated {
                    millivolts: 3850,
                    percent: 54,
                },
                Charging::ChargingSlowly,
            )),
            true,
        ));
        assert_eq!(battery.name, "G502 X LIGHTSPEED");
        assert_eq!(battery.kind.as_deref(), Some("mouse"));
        assert_eq!(battery.via, "USB Receiver, slot 1");
        assert_eq!((battery.percent, battery.estimated), (Some(54), true));
        assert_eq!(battery.charging, Charge::ChargingSlowly);
    }

    #[test]
    fn bluetooth_uses_the_same_icons_without_asking_hid_to_read_it() {
        let (mut service, _) = Batteries::demo(noop());
        let starting = service.states();
        let wired_targets = service.tracker.to_read(None);
        let fresh = || Inbound::Snapshot {
            usb: false,
            levels: vec![
                devices::Sample::bluetooth("bt-01".into(), "Gamepad".into(), 5),
                devices::Sample::bluetooth("bt-02".into(), "Gamepad".into(), 98),
            ],
        };
        service.sender.send(fresh()).unwrap();
        assert_eq!(service.take_inbox().0.len(), 1);
        assert_eq!(service.tracker.to_read(None), wired_targets);
        let levels: Vec<_> = service.states().into_iter().filter(|b| b.via == "Bluetooth").collect();
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].charging, Charge::Unknown);
        assert_eq!(levels[1].percent, Some(98));
        assert_eq!(service.icons().len(), starting.len() + 2);
        let shown = service.menu_devices();
        let pad = shown.iter().find(|device| device.name == "Gamepad").unwrap();
        assert_eq!((pad.kind, pad.look.shows), (glyph::GAMEPAD, Shows::Percent(5)));
        let ids: BTreeSet<_> = service.icons().iter().map(|i| i.id).collect();
        assert_eq!(ids.len(), service.icons().len());
        service.sender.send(fresh()).unwrap();
        assert!(service.take_inbox().0.is_empty());
        service
            .sender
            .send(Inbound::Snapshot {
                levels: Vec::new(),
                usb: false,
            })
            .unwrap();
        assert!(service.take_inbox().0.is_empty());
        assert_eq!(service.states(), starting);
        assert_eq!(service.icons().len(), starting.len());
    }

    #[test]
    fn a_headset_switched_on_or_off_is_looked_at_again_but_not_for_ever() {
        let mut service = Batteries::new(None, noop());
        let read = |service: &mut Batteries, connected: bool| {
            let sample = devices::Sample {
                key: "lightspeed-a".into(),
                name: "PRO X 2 LIGHTSPEED".into(),
                status: connected.then(|| percent(73)),
                via: Via::Lightspeed,
                connected,
                product_id: None,
            };
            let levels = vec![sample];
            service.sender.send(Inbound::Snapshot { usb: true, levels }).unwrap();
            service.take_inbox();
            service.take_headset_spoke()
        };
        // Off since the start: followed, not shown.
        assert!(!read(&mut service, false));
        assert!(service.states().is_empty());
        assert!(service.tracker.devices()[0].off);
        assert!(read(&mut service, true));
        assert_eq!(service.states()[0].percent, Some(73));
        assert!(!read(&mut service, true));
        // Off again: its last level is kept, and it leaves the icons.
        assert!(read(&mut service, false));
        assert_eq!(service.states()[0].percent, Some(73));
        assert!(service.icons().is_empty());

        let mut spoken = 0;
        for _ in 0..10 {
            let endpoint = "path".to_owned();
            let event = ListenerEvent::Lightspeed;
            service.sender.send(Inbound::Listener { endpoint, event }).unwrap();
            service.take_inbox();
            spoken += usize::from(service.take_headset_spoke());
        }
        assert_eq!(spoken, HEADSET_READS);
    }

    #[test]
    fn audio_refresh_does_not_remove_usb_levels_or_issue_any_request() {
        let mut service = Batteries::new(None, noop());
        service
            .sender
            .send(Inbound::Snapshot {
                usb: true,
                levels: vec![devices::Sample {
                    key: "keychron-a".into(),
                    name: "Keychron TurboLink 8K".into(),
                    status: Some(percent(49)),
                    via: Via::Keychron { receiver: true },
                    connected: true,
                    product_id: None,
                }],
            })
            .unwrap();
        service.take_inbox();
        service
            .sender
            .send(Inbound::Snapshot {
                usb: false,
                levels: Vec::new(),
            })
            .unwrap();
        service.take_inbox();
        let levels = service.states();
        assert_eq!(levels.len(), 1);
        assert_eq!((levels[0].via.as_str(), levels[0].percent), ("2.4 GHz", Some(49)));
        assert!(service.tracker.to_read(None).is_empty());
        service
            .sender
            .send(Inbound::Snapshot {
                usb: true,
                levels: Vec::new(),
            })
            .unwrap();
        service.take_inbox();
        assert!(service.states().is_empty());
    }
    #[test]
    fn icon_numbers_stay_the_same_for_a_name() {
        let none = BTreeSet::new();
        let id = icon_id("G502 X LIGHTSPEED", &none);
        assert_eq!(
            id,
            icon_id("G502 X LIGHTSPEED", &none),
            "the same from one run to the next"
        );
        assert!((0x0100..0xFF00).contains(&id));
        let taken = BTreeSet::from([id]);
        assert_ne!(icon_id("G502 X LIGHTSPEED", &taken), id, "another one when taken");
    }

    #[test]
    fn the_demonstration_shows_every_look() {
        let (batteries, notices) = Batteries::demo(noop());
        let icons = batteries.icons();
        assert_eq!(icons.len(), 7);
        let tones: BTreeSet<String> = icons.iter().map(|icon| format!("{:?}", icon.look.tone)).collect();
        assert_eq!(tones.len(), 5, "every tone: {tones:?}");
        let titles: Vec<&str> = notices.iter().map(|notice| notice.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Demo headset: battery low", "Demo keyboard: battery almost empty"]
        );
        let devices: Vec<_> = notices.into_iter().filter_map(|notice| notice.device).collect();
        assert_eq!(
            devices.iter().map(|device| device.kind).collect::<Vec<_>>(),
            [glyph::HEADSET, glyph::KEYBOARD],
            "each shows its device"
        );
        assert!(!batteries.needs_slow_timer(), "nothing to read");
        let shown = batteries.menu_devices();
        assert_eq!(shown.len(), 7);
        assert_eq!((shown[0].name.as_str(), shown[0].kind), ("Demo mouse", glyph::MOUSE));
        assert_eq!(shown[4].look.tone, Tone::Asleep);
        assert_eq!(shown[4].look.shows, Shows::Percent(64), "its last level");
    }

    #[test]
    fn two_mice_of_one_model_are_two_and_one_reached_twice_is_one() {
        let mut service = Batteries::new(None, noop());
        let unit = |unit: &str, index, connected| Tracked {
            key: DeviceKey {
                endpoint: "receiver".to_owned(),
                index,
            },
            unit: Some(unit.to_owned()),
            ..device(Some(percent(79)), connected)
        };
        let twins = |service: &Batteries| service.states().iter().map(|state| state.twin).collect::<Vec<_>>();
        service.tracker.insert(unit("A", 1, false));
        service.tracker.insert(Tracked {
            key: DeviceKey {
                endpoint: "cable".to_owned(),
                index: 0xFF,
            },
            via: Via::Direct {
                product: "G502".to_owned(),
            },
            ..unit("A", 1, true)
        });
        assert_eq!(twins(&service), [false]);
        assert_eq!(service.taskbar_items(true).len(), 1);
        service.assign_icon_ids();
        assert_eq!(service.icons().len(), 1);
        // The other sleeps: it is still another one.
        service.tracker.insert(unit("B", 2, false));
        assert_eq!(twins(&service), [false, true]);
        assert!(service.states()[0].connected);
        assert_eq!(service.taskbar_items(true).len(), 2);
    }
}
