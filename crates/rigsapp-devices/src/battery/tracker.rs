//! What the service knows of the wireless devices, kept up to date from the surveys, the
//! readings and what the devices send. Pure logic: no I/O, and the time is passed in. What
//! this returns tells the service what is worth reading ([`Heard`]).
//!
//! A device asleep keeps its last reading: the service shows it dimmed. A device that never
//! answered since the service started (asleep at sign-in) is kept without a name until it
//! wakes up: the receiver says so (or the device speaks), and the service then reads it.
//!
//! A HyperX headset is known by its dongle as soon as it is plugged in; switched off, it keeps
//! its last reading too.

use std::collections::BTreeMap;
use std::time::Instant;

use rigsapp_hid::hyperx::{self, Report};
use rigsapp_hid::logitech_hidpp20::{
    BatteryLevel, BatteryReading, BatterySource, BatteryStatus, DEVICE_INDEX_CORDED, DeviceType, Found, FoundState,
    Message, RECEIVER_SLOTS, ReceiverNotice, Survey, receiver_notice,
};

use super::dongle::ScannedDongle;
use super::{EndpointKey, Scanned, Via};

/// A HyperX headset's index on its dongle: it has only one.
pub const DONGLE_INDEX: u8 = 0;

/// How a device's battery is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// A Logitech HID++ feature.
    Hidpp(BatterySource),
    /// A HyperX dongle's requests.
    Hyperx,
}

/// A device: the endpoint it is reached through, and its HID++ device index there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceKey {
    pub endpoint: EndpointKey,
    pub index: u8,
}

/// Why nobody knows for sure that a device is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Silence {
    /// It answered, or its receiver says it is linked.
    #[default]
    None,
    /// It did not answer the last time. That happens to a mouse in use: only a second miss in a
    /// row counts as asleep, and it is asked again, since no receiver will say that it is back.
    Missed,
    /// Its receiver says that it is gone, and will say when it is back.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracked {
    pub key: DeviceKey,
    /// `None` until it answers.
    pub name: Option<String>,
    pub kind: Option<DeviceType>,
    pub via: Via,
    /// No persistent reader for battery snapshots or a device that has not answered yet.
    pub source: Option<Reader>,
    /// Linked and answering; otherwise asleep, switched off or out of range.
    pub connected: bool,
    pub silence: Silence,
    /// A headset its dongle says is switched off or out of range. A mouse behind a receiver
    /// never is: its receiver says the same of one asleep and of one switched off.
    pub off: bool,
    /// The last battery state known: kept while it sleeps.
    pub last: Option<BatteryStatus>,
    /// When it was last read, or last sent its battery.
    pub heard_at: Option<Instant>,
    /// Which unit it says it is: the same by its cable and behind its receiver.
    pub unit: Option<String>,
    /// For one that does not say it: [`super::Sample::product_id`].
    pub product_id: Option<u16>,
}

impl Tracked {
    /// It answered once, and has a battery: worth showing.
    pub fn is_known(&self) -> bool {
        self.name.is_some()
            && (self.source.is_some()
                || (self.via.is_radio_snapshot() && self.last.is_some())
                || (matches!(self.via, Via::Bluetooth | Via::Keychron { .. }) && self.connected && self.last.is_some()))
    }

    /// It did not answer, and nothing said that it is off or gone: nobody knows. Nothing may
    /// tell when it is back either: it has to be asked again.
    pub fn is_unread(&self) -> bool {
        self.source.is_some() && !self.connected && !self.off && self.silence != Silence::Gone
    }

    /// Worth a place in the taskbar or the tray: known, and there. A device that is only
    /// asleep stays, with its last level, or it would come and go all day long; a headset that
    /// is off, or a device that never told its level and no longer answers, does not.
    pub fn is_present(&self) -> bool {
        self.is_known() && (self.connected || (!self.off && self.last.is_some()))
    }

    /// Plugged in itself, not behind a receiver.
    fn is_direct(&self) -> bool {
        matches!(self.via, Via::Direct { .. })
    }

    pub fn has_name_of(&self, other: &Self) -> bool {
        match (&self.name, &other.name) {
            (Some(name), Some(other)) => name.eq_ignore_ascii_case(other),
            _ => false,
        }
    }

    /// Whether this is `other`, reached another way: a mouse charging by its cable while its
    /// receiver, still plugged in, keeps its place. Two mice of one model are told apart by their
    /// unit; without it, one is taken for the other only when it is silent and the other is not,
    /// each reached by another kind of link.
    fn is_same_unit(&self, other: &Self) -> bool {
        if let (Some(unit), Some(other)) = (&self.unit, &other.unit) {
            return unit == other;
        }
        let is_other_link = match (self.product_id, other.product_id) {
            (Some(product), Some(other)) => product != other,
            (None, None) => self.is_direct() != other.is_direct(),
            _ => false,
        };
        self.has_name_of(other) && is_other_link && self.connected != other.connected
    }

    /// The best place to show a device from comes last: where it answers, by its cable, where it
    /// was heard last.
    pub fn rank(&self) -> (bool, bool, Option<Instant>, &DeviceKey) {
        (self.connected, self.is_direct(), self.heard_at, &self.key)
    }

    /// What the service shows of it (not when it was heard).
    fn shown(&self) -> (Option<&String>, bool, bool, Option<BatteryStatus>) {
        (self.name.as_ref(), self.connected, self.off, self.last)
    }

    /// Its name, or where it is.
    pub fn label(&self) -> String {
        match (&self.name, &self.via) {
            (Some(name), _) => name.clone(),
            (None, Via::Receiver { slot, .. }) => format!("Device in slot {slot}"),
            (None, Via::Direct { product }) => product.clone(),
            (None, Via::Bluetooth) => "Bluetooth".to_owned(),
            (None, Via::Keychron { .. }) => "Keychron".to_owned(),
            (None, Via::Rongyuan) => "2.4 GHz mouse".to_owned(),
            (None, Via::Lightspeed) => "Logitech headset".to_owned(),
            (None, Via::Razer { .. }) => "Razer".to_owned(),
            (None, Via::Corsair { .. }) => "Corsair".to_owned(),
            (None, Via::SteelSeries { .. }) => "SteelSeries".to_owned(),
            (None, Via::HyperX { .. }) => "HyperX".to_owned(),
            (None, Via::Small { kind }) => Via::unnamed(*kind).to_owned(),
        }
    }
}

/// What a notification meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// A battery event from a known device; `changed`: what it shows changed.
    Battery { key: DeviceKey, changed: bool },
    /// The receiver says this known device got its link back: worth reading.
    Linked(DeviceKey),
    /// … lost it: asleep, switched off or out of range.
    Unlinked(DeviceKey),
    /// … was unpaired: gone.
    Unpaired(DeviceKey),
    /// A device not known yet woke up or spoke: worth asking what it is.
    Unknown(DeviceKey),
    /// One of its own settings was changed on the headset itself (its mute button…).
    Setting(DeviceKey),
    /// What a known device said changes nothing (a HyperX dongle's reply to a request).
    Nothing,
    /// Nothing Rigsapp reads (another feature's event…).
    Ignored,
}

/// What the tracker knows of an endpoint.
#[derive(Debug, Clone)]
struct EndpointInfo {
    product: String,
    receiver: bool,
}

#[derive(Debug, Default)]
pub struct Tracker {
    /// Sorted by key: the order the service shows them in.
    devices: Vec<Tracked>,
    endpoints: BTreeMap<EndpointKey, EndpointInfo>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn devices(&self) -> &[Tracked] {
        &self.devices
    }

    /// The devices known, each once whatever the ways it is reached.
    pub fn each_once(&self) -> impl Iterator<Item = &Tracked> {
        let known = || self.devices.iter().filter(|device| device.is_known());
        known().filter(move |device| {
            !known().any(|other| other.key != device.key && device.is_same_unit(other) && other.rank() > device.rank())
        })
    }

    pub fn get(&self, key: &DeviceKey) -> Option<&Tracked> {
        self.devices.iter().find(|device| &device.key == key)
    }

    /// Adds a device made up by the caller (the service's demonstration).
    pub fn insert(&mut self, device: Tracked) {
        self.remove(&device.key);
        let at = self.devices.partition_point(|other| other.key < device.key);
        self.devices.insert(at, device);
    }

    /// Windows keeps a battery percentage even after a Bluetooth peripheral
    /// disconnects. Replace only the buses that have just been checked.
    pub fn snapshot(&mut self, snapshot: Vec<super::Sample>, usb: bool, now: Instant) -> Vec<DeviceKey> {
        let (checked, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.devices).into_iter().partition(|d| {
            d.via == Via::Bluetooth || (usb && (d.via.is_radio_snapshot() || matches!(d.via, Via::Keychron { .. })))
        });
        self.devices = kept;
        let mut touched = Vec::new();
        for b in snapshot {
            let is_valid = match &b.via {
                Via::Bluetooth => b.key.starts_with("bt-"),
                Via::Keychron { .. } => usb && b.key.starts_with("keychron-"),
                Via::Rongyuan => usb && b.key.starts_with("rongyuan-"),
                Via::Lightspeed => usb && b.key.starts_with(crate::logitech::HEADSET_BUS),
                Via::Razer { .. } => usb && b.key.starts_with(crate::razer::BUS),
                Via::Corsair { .. } => usb && b.key.starts_with(crate::corsair::BUS),
                Via::SteelSeries { .. } => usb && b.key.starts_with(crate::steelseries::BUS),
                Via::HyperX { .. } => usb && b.key.starts_with(crate::hyperx::BUS),
                Via::Small { .. } => {
                    usb && (b.key.starts_with(crate::small_makers::BUS)
                        || b.key.starts_with(crate::kept_keyboards::BUS))
                }
                _ => false,
            };
            let before = checked.iter().find(|d| d.key.endpoint == b.key);
            let status = b.status.or_else(|| before?.last);
            // A headset switched off since the start is followed (not shown): it is read again.
            let is_worth = match status {
                Some(status) => status.level.percent().is_some_and(|percent| percent <= 100),
                None => b.via.has_page_to_refresh(),
            };
            if !is_valid || !is_worth {
                continue;
            }
            let heard_at = if b.connected {
                Some(now)
            } else {
                before.and_then(|d| d.heard_at)
            };
            let kind = b.kind();
            let off = b.via.is_headset_dongle() && !b.connected;
            let key = DeviceKey {
                endpoint: b.key,
                index: 0,
            };
            // Silent, it is only known by what Windows calls it: its own name stays.
            let name = before
                .filter(|_| !b.connected)
                .and_then(|d| d.name.clone())
                .unwrap_or(b.name);
            self.insert(Tracked {
                key: key.clone(),
                name: Some(name),
                kind,
                via: b.via,
                source: None,
                connected: b.connected,
                silence: Silence::None,
                // Its dongle answers without it. A mouse only sleeps.
                off,
                last: status,
                heard_at,
                unit: None,
                product_id: b.product_id,
            });
            touched.push(key);
        }
        touched
    }

    /// Takes in the survey of one endpoint: what it found replaces what was known there (an
    /// asleep device keeps its last reading). `true` if anything changed.
    pub fn surveyed(&mut self, scanned: &Scanned, now: Instant) -> bool {
        let Ok(survey) = &scanned.survey else {
            return false;
        };
        let before = self.devices.clone();
        let product = scanned.product_label();
        let (found, receiver): (Vec<&Found>, bool) = match survey {
            Survey::Direct(found) => (vec![found], false),
            Survey::Receiver(slots) => (slots.iter().collect(), true),
        };
        self.endpoints.insert(
            scanned.key.clone(),
            EndpointInfo {
                product: product.clone(),
                receiver,
            },
        );
        let missing =
            |key: &DeviceKey| key.endpoint == scanned.key && !found.iter().any(|f| f.device_index == key.index);
        if receiver {
            // Some receivers answer for a device asleep as for an empty slot: it is kept, until
            // the receiver says it is unpaired.
            self.devices.retain(|device| device.is_known() || !missing(&device.key));
            for device in self.devices.iter_mut().filter(|device| missing(&device.key)) {
                device.connected = false;
                device.silence = Silence::Gone;
            }
        } else {
            self.devices.retain(|device| !missing(&device.key));
        }
        for found in found {
            self.take(&scanned.key, found, now);
        }
        self.devices != before
    }

    /// Takes in what answered at `key` when it was probed (`None`: an empty slot, or a device
    /// asleep behind a receiver that does not tell them apart).
    pub fn probed(&mut self, key: &DeviceKey, found: Option<&Found>, now: Instant) -> bool {
        let before = self.devices.clone();
        match found {
            Some(found) => self.take(&key.endpoint, found, now),
            None => match self.get_mut(key) {
                Some(device) if device.is_known() => {
                    device.connected = false;
                    device.silence = Silence::Gone;
                }
                _ => {
                    self.remove(key);
                }
            },
        }
        self.devices != before
    }

    /// Takes in a reading of `key`'s battery (`None`: it did not answer). `true` if what is
    /// shown of it changed.
    pub fn read(&mut self, key: &DeviceKey, reading: Option<BatteryReading>, now: Instant) -> bool {
        let Some(device) = self.get_mut(key) else {
            return false;
        };
        let before = device.clone();
        apply(device, reading, now);
        device.shown() != before.shown()
    }

    /// The endpoint was unplugged: its devices are forgotten.
    pub fn endpoint_gone(&mut self, endpoint: &str) -> bool {
        self.endpoints.remove(endpoint);
        let count = self.devices.len();
        self.devices.retain(|device| device.key.endpoint != endpoint);
        self.devices.len() != count
    }

    /// Takes in a notification heard on `endpoint`.
    pub fn heard(&mut self, endpoint: &str, message: &Message, now: Instant) -> Heard {
        let key = DeviceKey {
            endpoint: endpoint.to_owned(),
            index: message.device_index(),
        };
        let receiver = self.endpoints.get(endpoint).is_some_and(|info| info.receiver);
        if let Some(notice) = receiver_notice(message) {
            if !receiver {
                return Heard::Ignored;
            }
            return match notice {
                ReceiverNotice::Link { linked, .. } => match self.get_mut(&key) {
                    Some(device) if device.is_known() => {
                        // The receiver knows better than a reading that may be missed.
                        device.connected = linked;
                        if linked {
                            device.silence = Silence::None;
                            Heard::Linked(key)
                        } else {
                            device.silence = Silence::Gone;
                            Heard::Unlinked(key)
                        }
                    }
                    _ if linked => Heard::Unknown(key),
                    _ => Heard::Ignored,
                },
                ReceiverNotice::Unpaired { .. } => {
                    if self.remove(&key) {
                        Heard::Unpaired(key)
                    } else {
                        Heard::Ignored
                    }
                }
            };
        }
        match self.get_mut(&key) {
            Some(device) => match device.source.and_then(|reader| match reader {
                Reader::Hidpp(source) => source.decode_event(message),
                Reader::Hyperx => None,
            }) {
                Some(reading) => {
                    let before = device.clone();
                    apply(device, Some(reading), now);
                    let changed = device.shown() != before.shown();
                    Heard::Battery { key, changed }
                }
                None if !device.is_known() => Heard::Unknown(key),
                // Taken for asleep, and it speaks (a button, a new DPI…): it is there.
                None => {
                    device.silence = Silence::None;
                    if std::mem::replace(&mut device.connected, true) {
                        Heard::Ignored
                    } else {
                        Heard::Linked(key)
                    }
                }
            },
            None if receiver && RECEIVER_SLOTS.contains(&key.index) => Heard::Unknown(key),
            None => Heard::Ignored,
        }
    }

    /// Takes in a HyperX dongle found by a survey, and its headset's reading. `true` if what
    /// is shown changed.
    pub fn dongle_surveyed(&mut self, dongle: &ScannedDongle, now: Instant) -> bool {
        let before = self.devices.clone();
        let product = dongle.product_label();
        self.endpoints.insert(
            dongle.key.clone(),
            EndpointInfo {
                product: product.clone(),
                receiver: false,
            },
        );
        let key = DeviceKey {
            endpoint: dongle.key.clone(),
            index: DONGLE_INDEX,
        };
        let device = self.entry(key, Via::Direct { product });
        device.name = Some(dongle.name.clone());
        device.kind = Some(DeviceType::Headset);
        device.source = Some(Reader::Hyperx);
        apply(device, dongle.reading.as_ref().ok().copied(), now);
        self.devices != before
    }

    /// Takes in a report heard on the HyperX dongle `endpoint`: unasked, or a reply to a
    /// request (Rigsapp's own, or another program's).
    pub fn heard_hyperx(&mut self, endpoint: &str, report: &[u8], now: Instant) -> Heard {
        let key = DeviceKey {
            endpoint: endpoint.to_owned(),
            index: DONGLE_INDEX,
        };
        let Some(device) = self.get_mut(&key) else {
            return Heard::Ignored;
        };
        let before = device.clone();
        match hyperx::decode(report) {
            Report::Other => return Heard::Ignored,
            // The headset's own settings: `crate::headset` reads them, nothing here shows them.
            Report::Sidetone(_)
            | Report::SidetoneVolume(_)
            | Report::AutoOff(_)
            | Report::VoicePrompts(_)
            | Report::MicrophoneMuted(_)
            | Report::MicrophonePlugged(_) => {
                return if hyperx::is_reply(report) {
                    Heard::Nothing
                } else {
                    Heard::Setting(key)
                };
            }
            // Switched on: a reading fills in the rest.
            Report::Connected(true) | Report::Battery(Some(_)) if !device.connected => return Heard::Linked(key),
            Report::Connected(true) | Report::Battery(None) => {}
            Report::Connected(false) => {
                device.connected = false;
                device.off = true;
            }
            Report::Battery(Some(percent)) => {
                if let Some(status) = device.last.as_mut() {
                    status.level = BatteryLevel::Percent(percent);
                    status.raw[..3].copy_from_slice(&hyperx::values(report));
                }
                device.heard_at = Some(now);
            }
            // Not taken while it is off: a dongle may answer for a headset it does not hear.
            Report::Charging(charging) => {
                if let Some(status) = device.last.as_mut().filter(|_| device.connected) {
                    status.charging = charging;
                    status.raw[3] = hyperx::values(report)[0];
                }
            }
        }
        if device.shown() != before.shown() {
            if device.connected {
                Heard::Battery { key, changed: true }
            } else {
                Heard::Unlinked(key)
            }
        } else if hyperx::is_reply(report) {
            Heard::Nothing
        } else {
            Heard::Battery { key, changed: false }
        }
    }

    /// The known devices worth reading again: connected or silent
    /// ([`Tracked::is_unread`]), and not heard since `heard_before` (`None`: all of them).
    pub fn to_read(&self, heard_before: Option<Instant>) -> Vec<(DeviceKey, Reader)> {
        self.devices
            .iter()
            .filter(|device| device.connected || device.is_unread())
            .filter(|device| match (heard_before, device.heard_at) {
                (Some(limit), Some(heard_at)) => heard_at <= limit,
                _ => true,
            })
            .filter_map(|device| Some((device.key.clone(), device.source?)))
            .collect()
    }

    fn get_mut(&mut self, key: &DeviceKey) -> Option<&mut Tracked> {
        self.devices.iter_mut().find(|device| &device.key == key)
    }

    fn remove(&mut self, key: &DeviceKey) -> bool {
        let count = self.devices.len();
        self.devices.retain(|device| &device.key != key);
        self.devices.len() != count
    }

    /// The device `found` on `endpoint`, as it answered.
    fn take(&mut self, endpoint: &str, found: &Found, now: Instant) {
        let key = DeviceKey {
            endpoint: endpoint.to_owned(),
            index: found.device_index,
        };
        let product = self
            .endpoints
            .get(endpoint)
            .map_or_else(String::new, |info| info.product.clone());
        let via = if key.index == DEVICE_INDEX_CORDED {
            Via::Direct { product }
        } else {
            Via::Receiver {
                product,
                slot: key.index,
            }
        };
        match &found.state {
            FoundState::Answered {
                name,
                kind,
                battery,
                battery_source,
                ..
            } => {
                let Some(source) = battery_source else {
                    // No battery, or it could not be found: nothing to show.
                    self.remove(&key);
                    return;
                };
                let device = self.entry(key, via);
                let fallback = device.label();
                let name = found.model.clone().or_else(|| name.clone());
                device.name = Some(name.filter(|name| !name.is_empty()).unwrap_or(fallback));
                device.unit.clone_from(&found.unit);
                device.kind = *kind;
                device.source = Some(Reader::Hidpp(*source));
                apply(device, battery.as_ref().ok().copied(), now);
            }
            // Paired, but asleep: kept, with what it said last.
            FoundState::NoAnswer | FoundState::Failed(_) if key.index != DEVICE_INDEX_CORDED => {
                let device = self.entry(key, via);
                device.connected = false;
                if device.silence != Silence::Gone {
                    device.silence = Silence::Missed;
                }
            }
            _ => {
                self.remove(&key);
            }
        }
    }

    /// The device at `key`, added (unknown, asleep) if needed.
    fn entry(&mut self, key: DeviceKey, via: Via) -> &mut Tracked {
        let at = match self.devices.binary_search_by(|device| device.key.cmp(&key)) {
            Ok(at) => at,
            Err(at) => {
                self.devices.insert(
                    at,
                    Tracked {
                        key,
                        name: None,
                        kind: None,
                        via,
                        source: None,
                        connected: false,
                        silence: Silence::None,
                        off: false,
                        last: None,
                        heard_at: None,
                        unit: None,
                        product_id: None,
                    },
                );
                at
            }
        };
        &mut self.devices[at]
    }
}

/// A reading of `device` (`None`: no answer).
fn apply(device: &mut Tracked, reading: Option<BatteryReading>, now: Instant) {
    match reading {
        Some(BatteryReading::Status(status)) => {
            device.last = Some(status);
            device.connected = true;
            device.silence = Silence::None;
            device.off = false;
            device.heard_at = Some(now);
        }
        // A headset's dongle answers for it: the headset is off.
        Some(BatteryReading::HeadsetOff) => {
            device.connected = false;
            device.off = true;
            device.heard_at = Some(now);
        }
        Some(BatteryReading::NoBattery) => {}
        // Not read: it may well be on.
        None => {
            let is_first_miss = device.silence == Silence::None;
            device.connected &= is_first_miss && matches!(device.source, Some(Reader::Hidpp(_)));
            if is_first_miss {
                device.silence = Silence::Missed;
            }
            device.off = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rigsapp_hid::logitech_hidpp20::{BatteryLevel, Charging, ProtocolVersion, feature};

    use super::*;

    const RECEIVER: &str = "receiver";
    const SOURCE: BatterySource = BatterySource {
        feature: feature::UNIFIED_BATTERY,
        index: 0x06,
        has_percentage: true,
    };

    fn status(percent: u8) -> BatteryStatus {
        BatteryStatus {
            feature: feature::UNIFIED_BATTERY,
            level: BatteryLevel::Percent(percent),
            charging: Charging::Discharging,
            raw: [percent, 0x04, 0, 0],
        }
    }

    fn mouse(index: u8, percent: u8) -> Found {
        Found {
            device_index: index,
            model: None,
            unit: None,
            state: FoundState::Answered {
                protocol: ProtocolVersion { major: 4, minor: 5 },
                name: Some("G502 X LIGHTSPEED".to_owned()),
                kind: Some(DeviceType::Mouse),
                battery: Ok(BatteryReading::Status(status(percent))),
                battery_source: Some(SOURCE),
                features: None,
            },
        }
    }

    fn asleep(index: u8) -> Found {
        Found {
            device_index: index,
            model: None,
            unit: None,
            state: FoundState::NoAnswer,
        }
    }

    fn receiver(slots: Vec<Found>) -> Scanned {
        Scanned {
            key: RECEIVER.to_owned(),
            vendor_id: 0x046D,
            product_id: 0xC547,
            interface_number: 2,
            product: Some("USB Receiver".to_owned()),
            survey: Ok(Survey::Receiver(slots)),
        }
    }

    fn key(index: u8) -> DeviceKey {
        DeviceKey {
            endpoint: RECEIVER.to_owned(),
            index,
        }
    }

    fn message(raw: &[u8]) -> Message {
        let mut report = raw.to_vec();
        report.resize(if raw[0] == 0x10 { 7 } else { 20 }, 0);
        Message::decode(&report).unwrap()
    }

    #[test]
    fn a_survey_lists_the_devices_and_keeps_what_an_asleep_one_said() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        assert!(tracker.surveyed(&receiver(vec![mouse(1, 87), asleep(2)]), now));
        let devices = tracker.devices();
        assert_eq!(devices.len(), 2);
        assert!(devices[0].is_known() && devices[0].connected);
        assert_eq!(devices[0].last, Some(status(87)));
        assert_eq!(
            devices[0].via,
            Via::Receiver {
                product: "USB Receiver".to_owned(),
                slot: 1
            }
        );
        assert!(!devices[1].is_known(), "asleep since the start: not known yet");
        assert_eq!(devices[1].label(), "Device in slot 2");

        // Later the mouse sleeps, and the other one was unpaired.
        assert!(tracker.surveyed(&receiver(vec![asleep(1)]), now));
        let devices = tracker.devices();
        assert_eq!(devices.len(), 1);
        assert!(!devices[0].connected);
        assert_eq!(devices[0].last, Some(status(87)), "kept while it sleeps");
        assert!(!tracker.surveyed(&receiver(vec![asleep(1)]), now), "nothing new");
    }

    #[test]
    fn battery_events_update_the_device() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        tracker.surveyed(&receiver(vec![mouse(1, 87)]), now);
        let later = now + Duration::from_secs(60);
        // 0x1004 event (function 0, software ID 0) from slot 1: 86 %, charging.
        let heard = tracker.heard(RECEIVER, &message(&[0x11, 0x01, 0x06, 0x00, 86, 0x04, 0x01]), later);
        assert_eq!(
            heard,
            Heard::Battery {
                key: key(1),
                changed: true
            }
        );
        let device = tracker.get(&key(1)).unwrap();
        assert_eq!(device.last.unwrap().level, BatteryLevel::Percent(86));
        assert_eq!(device.last.unwrap().charging, Charging::Charging);
        assert_eq!(device.heard_at, Some(later));
        // Another feature's event, or a reply: ignored.
        assert_eq!(
            tracker.heard(RECEIVER, &message(&[0x11, 0x01, 0x09, 0x00, 1]), later),
            Heard::Ignored
        );
    }

    #[test]
    fn the_receiver_tells_when_devices_wake_up_and_fall_asleep() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        tracker.surveyed(&receiver(vec![mouse(1, 87), asleep(2)]), now);
        let link =
            |slot: u8, linked: bool| message(&[0x10, slot, 0x41, 0x0C, if linked { 0x02 } else { 0x42 }, 0x9A, 0x40]);

        assert_eq!(tracker.heard(RECEIVER, &link(1, false), now), Heard::Unlinked(key(1)));
        assert!(!tracker.get(&key(1)).unwrap().connected);
        assert_eq!(tracker.heard(RECEIVER, &link(1, true), now), Heard::Linked(key(1)));
        // The one never seen: worth asking what it is; a new one too.
        assert_eq!(tracker.heard(RECEIVER, &link(2, true), now), Heard::Unknown(key(2)));
        assert_eq!(tracker.heard(RECEIVER, &link(3, true), now), Heard::Unknown(key(3)));
        assert_eq!(tracker.heard(RECEIVER, &link(3, false), now), Heard::Ignored);
        // A device not known yet that speaks.
        assert_eq!(
            tracker.heard(RECEIVER, &message(&[0x11, 0x04, 0x06, 0x00, 50]), now),
            Heard::Unknown(key(4))
        );
        // Unpaired.
        assert_eq!(
            tracker.heard(RECEIVER, &message(&[0x10, 0x01, 0x40, 0x02]), now),
            Heard::Unpaired(key(1))
        );
        assert!(tracker.get(&key(1)).is_none());
    }

    #[test]
    fn probing_and_reading_complete_what_is_known() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        tracker.surveyed(&receiver(vec![asleep(2)]), now);
        assert!(tracker.probed(&key(2), Some(&mouse(2, 40)), now));
        let device = tracker.get(&key(2)).unwrap();
        assert!(device.is_known() && device.connected);

        let later = now + Duration::from_secs(400);
        assert!(!tracker.read(&key(2), Some(BatteryReading::Status(status(40))), later));
        assert_eq!(tracker.get(&key(2)).unwrap().heard_at, Some(later));
        assert!(!tracker.read(&key(2), None, later), "one miss says nothing");
        assert!(tracker.read(&key(2), None, later), "no answer again: asleep");
        assert!(!tracker.get(&key(2)).unwrap().connected);

        // Its receiver may answer for it as for an empty slot: kept.
        tracker.probed(&key(2), None, later);
        assert!(tracker.to_read(None).is_empty(), "it will say when it is back");
        assert!(!tracker.surveyed(&receiver(Vec::new()), later));
        assert_eq!(tracker.get(&key(2)).unwrap().last, Some(status(40)));
        // Never heard of: nothing to keep.
        assert!(tracker.surveyed(&receiver(vec![asleep(3)]), later));
        assert!(tracker.probed(&key(3), None, later));
        assert_eq!(tracker.devices().len(), 1);
    }

    #[test]
    fn a_missed_reading_does_not_put_a_mouse_in_use_to_sleep() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        tracker.surveyed(&receiver(vec![mouse(1, 55)]), now);
        let connected = |tracker: &Tracker| tracker.get(&key(1)).unwrap().connected;
        let answer = Some(BatteryReading::Status(status(55)));

        // Misses that do not follow each other: it never sleeps.
        for _ in 0..3 {
            assert!(!tracker.read(&key(1), None, now));
            assert!(connected(&tracker));
            assert_eq!(tracker.to_read(Some(now)).len(), 1, "asked again");
            tracker.read(&key(1), answer, now);
        }

        // Asleep after two in a row, still asked: its receiver never said that it left.
        tracker.read(&key(1), None, now);
        assert!(tracker.read(&key(1), None, now));
        assert!(!connected(&tracker));
        assert_eq!(tracker.to_read(Some(now)).len(), 1);
        assert!(tracker.read(&key(1), answer, now));
        assert!(connected(&tracker));

        // Taken for asleep, one of its buttons speaks for it.
        tracker.read(&key(1), None, now);
        tracker.read(&key(1), None, now);
        let button = message(&[0x11, 0x01, 0x09, 0x10, 1]);
        assert_eq!(tracker.heard(RECEIVER, &button, now), Heard::Linked(key(1)));
        assert!(connected(&tracker));
        assert_eq!(tracker.heard(RECEIVER, &button, now), Heard::Ignored);

        // Its receiver says that it left: left alone until it says that it is back, and then a
        // missed reading changes nothing.
        let link = |flags: u8| message(&[0x10, 0x01, 0x41, 0x11, flags, 0x9F, 0x40]);
        assert_eq!(tracker.heard(RECEIVER, &link(0x72), now), Heard::Unlinked(key(1)));
        assert!(!connected(&tracker) && tracker.to_read(None).is_empty());
        assert_eq!(tracker.heard(RECEIVER, &link(0xB2), now), Heard::Linked(key(1)));
        tracker.read(&key(1), None, now);
        assert!(connected(&tracker));
    }

    #[test]
    fn says_which_devices_to_read_again() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        tracker.surveyed(&receiver(vec![mouse(1, 87), mouse(3, 50), asleep(2)]), now);
        tracker.read(
            &key(3),
            Some(BatteryReading::Status(status(49))),
            now + Duration::from_secs(200),
        );
        let keys = |list: Vec<(DeviceKey, Reader)>| list.into_iter().map(|(key, _)| key.index).collect::<Vec<_>>();
        assert_eq!(keys(tracker.to_read(None)), [1, 3], "the asleep one is left alone");
        assert_eq!(keys(tracker.to_read(Some(now + Duration::from_secs(100)))), [1]);
    }

    fn dongle(reading: Result<BatteryReading, String>) -> ScannedDongle {
        ScannedDongle {
            key: DONGLE.to_owned(),
            product_id: 0x0C9D,
            name: "HyperX Cloud III Wireless".to_owned(),
            product: Some("HyperX Cloud III Wireless".to_owned()),
            usage: "FF90:0303".to_owned(),
            by_feature: false,
            by_control: false,
            reading,
            replies: Vec::new(),
        }
    }

    const DONGLE: &str = "dongle";

    fn headset_status(percent: u8) -> BatteryStatus {
        BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            charging: Charging::Discharging,
            raw: [0x0F, 0xA0, percent, 0x00],
        }
    }

    fn headset() -> DeviceKey {
        DeviceKey {
            endpoint: DONGLE.to_owned(),
            index: DONGLE_INDEX,
        }
    }

    fn report(bytes: &[u8]) -> Vec<u8> {
        let mut report = bytes.to_vec();
        report.resize(64, 0);
        report
    }

    #[test]
    fn a_dongle_shows_its_headset() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        assert!(tracker.dongle_surveyed(&dongle(Ok(BatteryReading::Status(headset_status(87)))), now));
        let device = tracker.get(&headset()).unwrap();
        assert!(device.is_known() && device.connected);
        assert_eq!(device.kind, Some(DeviceType::Headset));
        assert_eq!(device.source, Some(Reader::Hyperx));
        assert_eq!(
            device.via,
            Via::Direct {
                product: "HyperX Cloud III Wireless".to_owned()
            }
        );
        assert_eq!(tracker.to_read(None), [(headset(), Reader::Hyperx)]);

        // Switched off: kept, with its last reading.
        assert!(tracker.dongle_surveyed(&dongle(Ok(BatteryReading::HeadsetOff)), now));
        let device = tracker.get(&headset()).unwrap();
        assert!(device.is_known() && !device.connected);
        assert_eq!(device.last, Some(headset_status(87)));
        assert!(tracker.to_read(None).is_empty(), "never asked while off");

        // A dongle that could not be read is shown all the same (the log says why).
        let mut tracker = Tracker::new();
        tracker.dongle_surveyed(&dongle(Err("no reply".to_owned())), now);
        assert!(tracker.get(&headset()).unwrap().is_known());
    }

    #[test]
    fn a_headset_that_is_off_is_not_present_and_a_mouse_asleep_is() {
        let now = Instant::now();
        let present = |tracker: &Tracker, key: &DeviceKey| tracker.get(key).unwrap().is_present();
        // Already off when Rigsapp starts, then switched on, then off.
        let mut tracker = Tracker::new();
        tracker.dongle_surveyed(&dongle(Ok(BatteryReading::HeadsetOff)), now);
        assert!(!present(&tracker, &headset()));
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x21, 0xBB, 0x24, 0x02]), now),
            Heard::Linked(headset()),
            "read at once"
        );
        assert!(tracker.read(&headset(), Some(BatteryReading::Status(headset_status(39))), now));
        assert!(present(&tracker, &headset()));
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x21, 0xBB, 0x24, 0x01]), now),
            Heard::Unlinked(headset())
        );
        assert!(!present(&tracker, &headset()));

        // A reading that fails does not say that it is off; without any level, nothing to show.
        tracker.read(&headset(), Some(BatteryReading::Status(headset_status(39))), now);
        tracker.read(&headset(), None, now);
        assert!(present(&tracker, &headset()));
        let mut tracker = Tracker::new();
        tracker.dongle_surveyed(&dongle(Err("no reply".to_owned())), now);
        assert!(!present(&tracker, &headset()));
        // It is asked again, until its dongle answers.
        assert_eq!(tracker.to_read(Some(now)), [(headset(), Reader::Hyperx)]);
        tracker.read(&headset(), Some(BatteryReading::Status(headset_status(39))), now);
        assert!(present(&tracker, &headset()));

        // The mouse falls asleep, and answers no more surveys: it stays.
        tracker.surveyed(&receiver(vec![mouse(1, 70)]), now);
        tracker.heard(RECEIVER, &message(&[0x10, 1, 0x41, 0x0C, 0x42, 0x9A, 0x40]), now);
        assert!(!tracker.get(&key(1)).unwrap().connected && present(&tracker, &key(1)));
        tracker.surveyed(&receiver(Vec::new()), now);
        assert!(present(&tracker, &key(1)));
    }

    #[test]
    fn a_cloud_alpha_says_its_mute_button_apart_from_its_battery() {
        let mut tracker = Tracker::new();
        let now = Instant::now();
        tracker.dongle_surveyed(&dongle(Ok(BatteryReading::Status(headset_status(87)))), now);
        // Its mute button, then the reply to a program that asks the same thing.
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x21, 0xBB, 0x23, 0x01]), now),
            Heard::Setting(headset())
        );
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x21, 0xBB, 0x0A, 0x01]), now),
            Heard::Nothing
        );
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x21, 0xBB, 0x25, 0x40, 0x0F, 0x3C]), now),
            Heard::Battery {
                key: headset(),
                changed: true
            }
        );
        let status = tracker.get(&headset()).unwrap().last.unwrap();
        assert_eq!(status.level, BatteryLevel::Percent(0x40));
        assert_eq!(status.raw[..3], [0x40, 0x0F, 0x3C]);
    }

    #[test]
    fn a_dongle_tells_the_battery_charge_and_power() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        tracker.dongle_surveyed(&dongle(Ok(BatteryReading::Status(headset_status(87)))), now);
        let later = now + Duration::from_secs(60);

        // Unasked: battery, then charge.
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0D, 0x0F, 0x90, 86]), later),
            Heard::Battery {
                key: headset(),
                changed: true
            }
        );
        let device = tracker.get(&headset()).unwrap();
        assert_eq!(device.last.unwrap().level, BatteryLevel::Percent(86));
        assert_eq!(device.last.unwrap().raw, [0x0F, 0x90, 86, 0x00]);
        assert_eq!(device.heard_at, Some(later));
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0C, 0x01]), later),
            Heard::Battery {
                key: headset(),
                changed: true
            }
        );
        assert_eq!(
            tracker.get(&headset()).unwrap().last.unwrap().charging,
            Charging::Charging
        );

        // The same again: unasked, logged; a reply to a request, not.
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0C, 0x01]), later),
            Heard::Battery {
                key: headset(),
                changed: false
            }
        );
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x8A, 0x01]), later),
            Heard::Nothing
        );
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x82, 0x01]), later),
            Heard::Nothing
        );

        // The mute button, and another program's reports: not read.
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0A, 0x01]), later),
            Heard::Ignored
        );
        assert_eq!(
            tracker.heard_hyperx("other", &report(&[0x66, 0x0C, 0x01]), later),
            Heard::Ignored
        );

        // Switched off, then on again: worth reading.
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0B, 0x00]), later),
            Heard::Unlinked(headset())
        );
        assert!(!tracker.get(&headset()).unwrap().connected);
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0C, 0x00]), later),
            Heard::Battery {
                key: headset(),
                changed: false
            },
            "a charge while off is not taken"
        );
        assert_eq!(
            tracker.get(&headset()).unwrap().last.unwrap().charging,
            Charging::Charging
        );
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0B, 0x01]), later),
            Heard::Linked(headset())
        );
        assert_eq!(
            tracker.heard_hyperx(DONGLE, &report(&[0x66, 0x0D, 0x0F, 0x90, 80]), later),
            Heard::Linked(headset()),
            "a battery level means it is on"
        );

        // Unplugged.
        assert!(tracker.endpoint_gone(DONGLE));
        assert!(tracker.devices().is_empty());
    }

    #[test]
    fn an_unplugged_endpoint_takes_its_devices_along() {
        let now = Instant::now();
        let mut tracker = Tracker::new();
        tracker.surveyed(&receiver(vec![mouse(1, 87)]), now);
        assert!(tracker.endpoint_gone(RECEIVER));
        assert!(tracker.devices().is_empty());
        assert_eq!(
            tracker.heard(RECEIVER, &message(&[0x11, 0x01, 0x06, 0x00, 50]), now),
            Heard::Ignored,
            "no longer a receiver it knows"
        );
    }

    #[test]
    fn a_silent_receiver_is_not_a_second_mouse() {
        // A maker whose mice do not say which unit they are: other USB numbers by the cable.
        let sample = |key: &str, product_id: u16, connected: bool| super::super::Sample {
            key: format!("{}-{key}", crate::razer::BUS),
            name: "Razer Viper".to_owned(),
            status: connected.then(|| status(80)),
            via: Via::Razer { headset: false },
            connected,
            product_id: Some(product_id),
        };
        let now = Instant::now();
        let mut tracker = Tracker::new();
        let shown = |tracker: &Tracker| tracker.each_once().map(|device| device.connected).collect::<Vec<_>>();
        tracker.snapshot(vec![sample("radio", 1, true)], true, now);
        assert_eq!(shown(&tracker), [true]);
        tracker.snapshot(vec![sample("radio", 1, false), sample("wire", 2, true)], true, now);
        assert_eq!(shown(&tracker), [true], "charging by its cable");
        // Two receivers: two mice, one of them asleep.
        tracker.snapshot(vec![sample("radio", 1, false), sample("other", 1, true)], true, now);
        assert_eq!(shown(&tracker).len(), 2);
        // Unplugged, asleep: still there.
        tracker.snapshot(vec![sample("radio", 1, false)], true, now);
        assert_eq!(shown(&tracker), [false]);
    }
}
