//! What the service does with wireless devices for their battery, on its devices' thread:
//! survey the Logitech endpoints and the HyperX dongles (and the recent Logitech headsets), set a receiver's notification flags,
//! listen to what the devices send, read a battery again. Which device, and when, is decided
//! by the [`super::Tracker`] and the service.
//!
//! Listening costs nothing at rest: one thread per endpoint, asleep in the HID read (as the
//! CLI's transport does), forwarding each report to the service. It stops on its own when the
//! endpoint is unplugged (the read fails). It never sends anything.

use std::collections::HashSet;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rigsapp_core::device_db::DeviceDb;
use rigsapp_hid::Transport;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::hyperx::{self, Dongle, DongleCollection, DongleEndpoint};
use rigsapp_hid::listing::{HidList, Wanted};
use rigsapp_hid::logitech_centurion::{self as centurion, Centurion, CenturionEndpoint};
use rigsapp_hid::logitech_hidpp20::{
    self as hidpp, BatteryReading, DEVICE_INDEX_CORDED, FlagsChange, Found, FoundState, Hidpp20Device, HidppEndpoint,
    Message, Survey, feature,
};

use super::dongle::{self, ScannedDongle, open_dongle, scan_dongle};
use super::tracker::Reader;
use super::{EndpointKey, LOGITECH, Scanned, endpoint_key, identify, identify_all, logitech_endpoints, scanned};
use crate::Error;

/// A listener thread only holds a few reports: a small stack is plenty.
const LISTENER_STACK_SIZE: usize = 64 * 1024;

/// What a listener hears on its endpoint.
#[derive(Debug, Clone)]
pub enum ListenerEvent {
    /// A HID++ notification: a device's event, or the receiver's own.
    Notification(Message),
    /// A report from a HyperX dongle, raw: unasked, or a reply to anyone's request.
    Hyperx(Vec<u8>),
    /// A recent Logitech headset or its dongle said something: worth reading again.
    Lightspeed,
    /// The listener stopped: the endpoint was unplugged (or cannot be read any more): why.
    Stopped(String),
}

/// Where listeners send what they hear, from their own threads: it must not block.
pub type Sink = Arc<dyn Fn(&EndpointKey, ListenerEvent) + Send + Sync>;

/// What [`watch`] found, and the listeners it started.
#[derive(Debug, Default)]
pub struct Watch {
    pub logitech: Vec<Watched>,
    pub hyperx: Vec<WatchedDongle>,
    /// The recent Logitech headsets listened to from now on, or why not.
    pub lightspeed: Vec<(EndpointKey, Result<(), String>)>,
    /// Every collection of the known HyperX dongles: tells why one could not be used.
    pub hyperx_collections: Vec<DongleCollection>,
}

/// One Logitech endpoint, as [`watch`] left it.
#[derive(Debug)]
pub struct Watched {
    pub scanned: Scanned,
    /// A receiver with paired devices: its notification flags (changed or not), or why they
    /// could not be set.
    pub flags: Option<Result<FlagsChange, String>>,
    /// Listening to it started now, or why it could not; `None`: listened to already, or
    /// nothing to hear on it (a wired mouse).
    pub listener: Option<Result<(), String>>,
}

/// One HyperX dongle, as [`watch`] left it.
#[derive(Debug)]
pub struct WatchedDongle {
    pub dongle: ScannedDongle,
    /// As for [`Watched::listener`].
    pub listener: Option<Result<(), String>>,
}

/// Surveys every Logitech HID++ endpoint and every HyperX dongle, sets the notification flags
/// of the receivers, and listens to each endpoint with something to
/// hear, unless `listening` holds it already.
pub fn watch(listening: &HashSet<EndpointKey>, sink: &Sink) -> Result<Watch, Error> {
    let db = DeviceDb::builtin()?;
    let list = HidList::of(dongle::wanted().chain([Wanted::vendor(LOGITECH)]))?;
    let mut watch = Watch::default();
    for endpoint in logitech_endpoints(&list) {
        let (survey, flags, tells) = match endpoint.open() {
            Err(error) => (Err(hidpp::Error::from(error)), None, false),
            Ok(transport) => {
                let mut device = Hidpp20Device::new(transport, DEVICE_INDEX_CORDED);
                let mut survey = device.survey(false);
                if let Ok(survey) = &mut survey {
                    identify_all(&mut device, &db, endpoint.product_id, survey);
                }
                let flags = match &survey {
                    // Even with no device in sight: some receivers (046D:C547) answer for a mouse
                    // asleep as for an empty slot, and only this tells when it wakes up.
                    Ok(Survey::Receiver(_)) => Some(
                        device
                            .enable_receiver_notifications()
                            .map_err(|error| error.to_string()),
                    ),
                    _ => None,
                };
                let tells = matches!(survey, Ok(Survey::Direct(_))) && tells_its_keys(&mut device);
                (survey, flags, tells)
            }
        };
        let key = endpoint_key(&endpoint);
        let worth_hearing = match &survey {
            Ok(Survey::Receiver(_)) => true,
            Ok(Survey::Direct(found)) => tells || has_battery(found),
            Err(_) => false,
        };
        let listener = (worth_hearing && !listening.contains(&key)).then(|| listen(&endpoint, key, sink));
        watch.logitech.push(Watched {
            scanned: scanned(&endpoint, survey),
            flags,
            listener,
        });
    }
    for endpoint in hyperx::find_dongles(&list) {
        let dongle = scan_dongle(&endpoint);
        // Listened to even when the first reading failed: what it says unasked explains why.
        let listener = (!listening.contains(&dongle.key)).then(|| listen_to_dongle(&endpoint, &dongle.key, sink));
        watch.hyperx.push(WatchedDongle { dongle, listener });
    }
    for endpoint in centurion::find_endpoints(&list) {
        if !listening.contains(&endpoint.path) {
            let listener = listen_to_headset(&endpoint, sink);
            watch.lightspeed.push((endpoint.path, listener));
        }
    }
    watch.hyperx_collections = hyperx::collections(&list);
    Ok(watch)
}

/// Whether its buttons or its keys can tell Rigsapp their presses, as those of a wired keyboard
/// that has no battery.
fn tells_its_keys<T: Transport>(device: &mut Hidpp20Device<T>) -> bool {
    [feature::CONTROLS, feature::G_KEYS]
        .into_iter()
        .any(|id| matches!(device.feature_index(id), Ok(Some(_))))
}

fn has_battery(found: &Found) -> bool {
    matches!(
        found.state,
        FoundState::Answered {
            battery_source: Some(_),
            ..
        }
    )
}

/// Starts a thread that forwards every notification heard on `endpoint` to `sink`.
fn listen(endpoint: &HidppEndpoint, key: EndpointKey, sink: &Sink) -> Result<(), String> {
    let transport = endpoint.open().map_err(|error| error.to_string())?;
    let mut device = Hidpp20Device::new(transport, DEVICE_INDEX_CORDED);
    spawn_listener(key, sink, move || {
        device
            .next_notification(Duration::MAX)
            .map(|message| message.map(ListenerEvent::Notification))
            .map_err(|error| error.to_string())
    })
}

/// Starts a thread that forwards every report of the dongle `endpoint` to `sink`.
fn listen_to_dongle(endpoint: &DongleEndpoint, key: &str, sink: &Sink) -> Result<(), String> {
    let transport = endpoint.open().map_err(|error| error.to_string())?;
    let mut dongle = Dongle::new(transport, endpoint.dialect());
    spawn_listener(key.to_owned(), sink, move || {
        dongle
            .next_report(Duration::MAX)
            .map(|report| report.map(ListenerEvent::Hyperx))
            .map_err(|error| error.to_string())
    })
}

/// Starts a thread that tells `sink` when a recent Logitech headset says something unasked.
fn listen_to_headset(endpoint: &CenturionEndpoint, sink: &Sink) -> Result<(), String> {
    let mut transport = endpoint.open().map_err(|error| error.to_string())?;
    spawn_listener(endpoint.path.clone(), sink, move || {
        Centurion::wait_for_news(&mut transport, Duration::MAX)
            .map(|news| news.then_some(ListenerEvent::Lightspeed))
            .map_err(|error| error.to_string())
    })
}

/// The listener's thread: `next` waits for what the endpoint says (`None`: nothing yet),
/// until it fails.
///
/// `impl FnMut() -> … + Send + 'static`: any closure that may be called repeatedly, be moved
/// to another thread, and holds no borrowed data, like a C++ template parameter constrained
/// to that shape; each call site gets its own compiled copy.
fn spawn_listener(
    key: EndpointKey,
    sink: &Sink,
    mut next: impl FnMut() -> Result<Option<ListenerEvent>, String> + Send + 'static,
) -> Result<(), String> {
    let sink = Arc::clone(sink);
    // `move`: the endpoint (inside `next`) and the sink now belong to the thread.
    thread::Builder::new()
        .name("battery-listener".to_owned())
        .stack_size(LISTENER_STACK_SIZE)
        .spawn(move || {
            loop {
                match next() {
                    Ok(Some(event)) => sink(&key, event),
                    // Not without a deadline; harmless if it ever happens.
                    Ok(None) => {}
                    Err(error) => {
                        sink(&key, ListenerEvent::Stopped(error));
                        break;
                    }
                }
            }
        })
        .map(drop)
        .map_err(|error| format!("cannot start a thread: {error}"))
}

/// A device's index on its endpoint, and what reading its battery gave (or why not).
pub type LevelRead = (u8, Result<BatteryReading, String>);

/// Reads the battery of the devices at these indices on the endpoint `key`, each the way it
/// is read. A device asleep does not answer (and is not asked twice: that could wake it).
pub fn read_levels(key: &str, targets: &[(u8, Reader)]) -> Result<Vec<LevelRead>, Error> {
    let mut read = Vec::new();
    // A dongle has its headset only: one reading answers for it.
    if targets.iter().any(|&(_, reader)| reader == Reader::Hyperx) {
        let reading = open_dongle(key)?.read().map_err(|error| error.to_string());
        read.extend(
            targets
                .iter()
                .filter(|&&(_, reader)| reader == Reader::Hyperx)
                .map(|&(index, _)| (index, reading.clone())),
        );
    }
    let hidpp: Vec<_> = targets
        .iter()
        .filter_map(|&(index, reader)| match reader {
            Reader::Hidpp(source) => Some((index, source)),
            Reader::Hyperx => None,
        })
        .collect();
    if !hidpp.is_empty() {
        let mut device = open(key)?;
        read.extend(hidpp.into_iter().map(|(index, source)| {
            device.set_device_index(index);
            (index, device.read_battery(&source).map_err(|error| error.to_string()))
        }));
    }
    Ok(read)
}

/// What answers at `device_index` on the endpoint `key` now (`None`: an empty slot).
pub fn probe(key: &str, device_index: u8) -> Result<Option<Found>, Error> {
    let db = DeviceDb::builtin()?;
    let (mut device, product_id) = open_endpoint(key)?;
    let mut found = device.probe(device_index);
    if let Some(found) = &mut found {
        identify(&mut device, &db, product_id, found);
    }
    Ok(found)
}

/// Puts the notification flags of the receiver `key` back as `before` had them.
pub fn restore_flags(key: &str, before: u32) -> Result<FlagsChange, Error> {
    Ok(open(key)?.restore_receiver_notifications(before)?)
}

fn open(key: &str) -> Result<Hidpp20Device<HidTransport>, Error> {
    open_endpoint(key).map(|(device, _)| device)
}

/// The endpoint `key`, and its USB product ID.
fn open_endpoint(key: &str) -> Result<(Hidpp20Device<HidTransport>, u16), Error> {
    // This device only: the others (a Logitech microphone…) are left alone.
    let list = HidList::of([Wanted::at_path(key).unwrap_or(Wanted::vendor(LOGITECH))])?;
    let endpoint = logitech_endpoints(&list)
        .into_iter()
        .find(|endpoint| endpoint_key(endpoint) == key)
        .ok_or("the device is no longer plugged in")?;
    let device = Hidpp20Device::new(endpoint.open()?, DEVICE_INDEX_CORDED);
    Ok((device, endpoint.product_id))
}
