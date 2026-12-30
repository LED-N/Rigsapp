//! The supported devices plugged in, found through the device database, and opening one.
//!
//! Only the devices of the database are listed, by USB ID: see [`rigsapp_hid::listing`]. Those
//! behind a receiver have no USB ID of their own: see [`crate::paired`].

use std::time::Duration;

use rigsapp_core::device_db::{DeviceDb, DeviceSpec, Protocol};
use rigsapp_core::dynamic_lighting;
use rigsapp_core::inventory::Support;
use rigsapp_hid::corsair_nxp::live::{self, LiveEndpoint, LiveKeyboard};
use rigsapp_hid::corsair_nxp::{self as nxp, CorsairNxpDevice, NxpEndpoint};
use rigsapp_hid::fnatic_streak::{self as streak, StreakDevice, StreakEndpoint};
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::listing::{HidList, Wanted};
use rigsapp_hid::logitech_hidpp20::{self as hidpp, Hidpp20Device, HidppEndpoint};
use rigsapp_hid::steelseries_apex::{self as apex, ApexDevice, ApexEndpoint};

use crate::Error;
use crate::paired::{self, Paired};
use crate::rongyuan::{self, OpenBlockMouse, Place};

/// A HID++ device (Logitech mouse), open.
pub struct OpenDevice {
    pub spec: DeviceSpec,
    pub endpoint: HidppEndpoint,
    pub hidpp: Hidpp20Device<HidTransport>,
    /// Path of the device's LampArray collection (Windows Dynamic Lighting), if any.
    /// Only its name is used, to find the device's Dynamic Lighting settings: it is never opened.
    pub lamparray_path: Option<String>,
}

/// A Corsair NXP keyboard, open.
pub struct OpenKeyboard {
    pub spec: DeviceSpec,
    pub endpoint: NxpEndpoint,
    pub nxp: CorsairNxpDevice<HidTransport>,
}

impl OpenKeyboard {
    /// What tells this keyboard from another of its model: its USB serial number, as Windows
    /// knows it (the protocol has none).
    pub fn unit_id(&self) -> Option<&str> {
        self.endpoint.serial.as_deref().filter(|serial| !serial.is_empty())
    }
}

/// An older Corsair keyboard Rigsapp only shows colours on, open.
pub struct OpenLive {
    pub spec: DeviceSpec,
    pub endpoint: LiveEndpoint,
    pub live: LiveKeyboard<HidTransport>,
}

/// A SteelSeries Apex keyboard, open.
pub struct OpenApex {
    pub spec: DeviceSpec,
    pub endpoint: ApexEndpoint,
    pub apex: ApexDevice<HidTransport>,
}

/// A Fnatic STREAK keyboard, open.
pub struct OpenStreak {
    pub spec: DeviceSpec,
    pub endpoint: StreakEndpoint,
    pub streak: StreakDevice<HidTransport>,
}

/// An open device, whatever its protocol family.
///
/// An enum with data in its variants: like a C++ `std::variant`, but `match` must handle
/// every variant, so adding a family later makes the compiler list each place to update.
pub enum Opened {
    Hidpp(OpenDevice),
    CorsairNxp(OpenKeyboard),
    CorsairLive(OpenLive),
    Apex(OpenApex),
    Streak(OpenStreak),
    Rongyuan(OpenBlockMouse),
}

impl Opened {
    pub fn spec(&self) -> &DeviceSpec {
        match self {
            Self::Hidpp(device) => &device.spec,
            Self::CorsairNxp(keyboard) => &keyboard.spec,
            Self::CorsairLive(keyboard) => &keyboard.spec,
            Self::Apex(keyboard) => &keyboard.spec,
            Self::Streak(keyboard) => &keyboard.spec,
            Self::Rongyuan(mouse) => &mouse.spec,
        }
    }
}

/// Protocol families, as far as command support goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Hidpp,
    CorsairNxp,
    CorsairLive,
    Apex,
    Streak,
    Rongyuan,
}

impl Family {
    pub const ALL: &[Self] = &[
        Self::Hidpp,
        Self::CorsairNxp,
        Self::CorsairLive,
        Self::Apex,
        Self::Streak,
        Self::Rongyuan,
    ];

    pub fn of(protocol: Protocol) -> Self {
        match protocol {
            Protocol::LogitechHidpp20 { .. } => Self::Hidpp,
            Protocol::CorsairNxp {} => Self::CorsairNxp,
            Protocol::CorsairLive {} => Self::CorsairLive,
            Protocol::SteelseriesApex {} => Self::Apex,
            Protocol::FnaticStreak {} => Self::Streak,
            Protocol::RongyuanMouse {} => Self::Rongyuan,
        }
    }

    /// What a profile sets on such a device is lost when it is unplugged: a Corsair NXP
    /// keyboard shows its stored colours again, an Apex or a STREAK its own lighting. A mouse keeps its
    /// active onboard profile.
    pub fn forgets_on_replug(self) -> bool {
        match self {
            Self::Hidpp | Self::Rongyuan => false,
            Self::CorsairNxp | Self::CorsairLive | Self::Apex | Self::Streak => true,
        }
    }

    /// Rigsapp can store colours in such a keyboard, and read them back. For the others it
    /// remembers them itself, and shows them again when the keyboard comes back.
    pub fn stores_colours(self) -> bool {
        match self {
            Self::CorsairNxp => true,
            Self::Hidpp | Self::CorsairLive | Self::Apex | Self::Streak | Self::Rongyuan => false,
        }
    }

    /// It blinks at each picture it is sent: it plays its effects by itself, as near as it can
    /// ([`rigsapp_core::light_show::alone`]), and is only sent a picture that stays.
    ///
    /// Only a STREAK with firmware 2, as far as is known: with firmware 1 it is documented as
    /// driven at 60 pictures a second.
    pub fn plays_alone(self, firmware: &str) -> bool {
        self == Self::Streak && !firmware.starts_with("1.")
    }

    /// The most pictures a second Rigsapp may show on such a keyboard, for its lighting
    /// effects; `None`: only still colours.
    ///
    /// An Apex takes a picture in one report, and mixes two up when they come faster. A Corsair
    /// NXP keyboard takes thirteen packets for one: what the K70 LUX RGB stands is still to be
    /// measured; the others are documented as driven at 30, and get half of it. A
    /// STREAK takes six, and is documented as driven at 60 pictures a second.
    pub fn pictures_per_second(self) -> Option<u32> {
        match self {
            Self::Apex | Self::Streak => Some(30),
            Self::CorsairLive => Some(15),
            Self::Hidpp | Self::CorsairNxp | Self::Rongyuan => None,
        }
    }

    /// Such a keyboard drops what Rigsapp shows unless it is told, at least this often, that a
    /// program is still there; `None`: it keeps it.
    pub fn keep_alive(self) -> Option<Duration> {
        match self {
            Self::Streak => Some(streak::KEEP_ALIVE),
            Self::Hidpp | Self::CorsairNxp | Self::CorsairLive | Self::Apex | Self::Rongyuan => None,
        }
    }

    /// How many profiles of its own such a keyboard keeps, with a lighting and what its keys do
    /// ([`Onboard`](crate::onboard_keyboard::Onboard)); 0: none that Rigsapp reads this way.
    pub fn onboard_profiles(self) -> u8 {
        match self {
            Self::Streak => streak::PROFILES,
            Self::Hidpp | Self::CorsairNxp | Self::CorsairLive | Self::Apex | Self::Rongyuan => 0,
        }
    }
}

/// Where a plugged-in device can be reached.
pub enum Endpoint {
    Hidpp(HidppEndpoint),
    CorsairNxp(NxpEndpoint),
    CorsairLive(LiveEndpoint),
    Apex(ApexEndpoint),
    Streak(StreakEndpoint),
    /// Behind a receiver.
    Paired(Paired),
    /// Told by the number it gives itself.
    Rongyuan(Place),
}

/// The HID collections of the devices of the database plugged in.
pub fn list(db: &DeviceDb) -> Result<HidList, Error> {
    let mut list = HidList::of(db.devices().iter().map(wanted))?;
    apex::without_idle_receivers(&mut list);
    Ok(list)
}

/// What to list to find this device.
pub fn wanted(spec: &DeviceSpec) -> Wanted {
    Wanted::product(spec.vendor_id, spec.product_id)
}

/// Supported devices plugged in, in device-database order.
pub fn plugged_devices(list: &HidList, db: &DeviceDb) -> Vec<(DeviceSpec, Endpoint)> {
    let mut found = Vec::new();
    for spec in db.devices() {
        match spec.protocol {
            Protocol::LogitechHidpp20 { .. } => {
                for endpoint in hidpp::find_endpoints(list, spec.vendor_id, spec.product_id) {
                    found.push((spec.clone(), Endpoint::Hidpp(endpoint)));
                }
            }
            Protocol::CorsairNxp {} => {
                for endpoint in nxp::find_endpoints(list, spec.vendor_id, spec.product_id) {
                    found.push((spec.clone(), Endpoint::CorsairNxp(endpoint)));
                }
            }
            Protocol::CorsairLive {} => {
                for endpoint in live::find_endpoints(list, spec.vendor_id, spec.product_id) {
                    found.push((spec.clone(), Endpoint::CorsairLive(endpoint)));
                }
            }
            Protocol::SteelseriesApex {} => {
                for endpoint in apex::find_endpoints(list, spec.vendor_id, spec.product_id) {
                    found.push((spec.clone(), Endpoint::Apex(endpoint)));
                }
            }
            Protocol::FnaticStreak {} => {
                for endpoint in streak::find_endpoints(list, spec.vendor_id, spec.product_id) {
                    found.push((spec.clone(), Endpoint::Streak(endpoint)));
                }
            }
            // Its USB ID is not its own: [`reachable_devices`] asks it.
            Protocol::RongyuanMouse {} => {}
        }
    }
    found
}

/// Supported devices plugged in, then those that must be asked what they are: behind a
/// receiver, or of the RongYuan platform.
pub fn reachable_devices(list: &HidList, db: &DeviceDb) -> Result<Vec<(DeviceSpec, Endpoint)>, Error> {
    let mut found = plugged_devices(list, db);
    found.extend(
        paired::find(db)?
            .into_iter()
            .map(|paired| (paired.spec.clone(), Endpoint::Paired(paired))),
    );
    found.extend(
        rongyuan::find(db)?
            .into_iter()
            .map(|place| (place.spec.clone(), Endpoint::Rongyuan(place))),
    );
    Ok(found)
}

/// The same eligibility check governs discovery and the last step before I/O.
/// Even a second *incomplete* unit makes a model-only target ambiguous.
pub fn availability(list: &HidList, spec: &DeviceSpec) -> Support {
    let (vid, pid) = (spec.vendor_id, spec.product_id);
    let mut matching = list.collections().filter(|c| (c.vendor_id, c.product_id) == (vid, pid));
    let Some(first) = matching.next() else {
        return Support::Unavailable;
    };
    if matching.any(|c| c.instance() != first.instance()) {
        return Support::Ambiguous;
    }
    let count = match spec.protocol {
        Protocol::LogitechHidpp20 { .. } => hidpp::find_endpoints(list, vid, pid).len(),
        Protocol::CorsairNxp {} => nxp::find_endpoints(list, vid, pid).len(),
        Protocol::CorsairLive {} => live::find_endpoints(list, vid, pid).len(),
        Protocol::SteelseriesApex {} => apex::find_endpoints(list, vid, pid).len(),
        Protocol::FnaticStreak {} => streak::find_endpoints(list, vid, pid).len(),
        Protocol::RongyuanMouse {} => 0,
    };
    match count {
        0 => Support::Unavailable,
        1 => Support::Configurable,
        _ => Support::Ambiguous,
    }
}

/// A model can have several physical units. A selector is intentionally a bare
/// TOML key so even the keyboard's per-unit brightness stays serializable.
pub(crate) const UNIT: &str = "--unit-";

fn unit_key(spec: &DeviceSpec, identity: &str) -> String {
    let key = crate::inventory::instance(&spec.usb_id(), identity);
    key.rsplit_once('-').expect("instance contains a suffix").1.to_owned()
}

fn label(mut spec: DeviceSpec, key: &str) -> DeviceSpec {
    spec.id = format!("{}{UNIT}{key}", spec.id);
    spec.name = format!("{} · #{:.6}", spec.name, key);
    spec
}

pub fn target_spec(db: &DeviceDb, id: &str) -> Option<DeviceSpec> {
    if let Some(spec) = db.find_id(id) {
        return Some(spec.clone());
    }
    let (model, key) = id.rsplit_once(UNIT)?;
    if key.len() != 16 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(label(db.find_id(model)?.clone(), &key.to_ascii_lowercase()))
}

/// A single incomplete collection or an instance-key collision must not make
/// one unit look like another. Resolve again before every opening.
pub fn select_unit(all: &HidList, spec: &DeviceSpec) -> Result<HidList, Error> {
    locate(all, spec)?.ok_or_else(|| Error::Message(format!("no device \"{}\" is plugged in", spec.id)))
}

pub(crate) fn same_model(a: &str, b: &str) -> bool {
    a.split_once(UNIT)
        .map_or(a, |v| v.0)
        .eq_ignore_ascii_case(b.split_once(UNIT).map_or(b, |v| v.0))
}

pub(crate) fn locate(all: &HidList, spec: &DeviceSpec) -> Result<Option<HidList>, Error> {
    let key = spec.id.rsplit_once(UNIT).map(|(_, key)| key);
    let mut groups = all.groups().into_iter().filter(|group| {
        group.collections().next().is_some_and(|c| {
            (c.vendor_id, c.product_id) == (spec.vendor_id, spec.product_id)
                && key.is_none_or(|key| c.device.is_some() && unit_key(spec, c.instance()) == key)
        })
    });
    let group = groups.next();
    if groups.next().is_some() {
        return Err(format!("ambiguous device {}: select a unit from the inventory", spec.id).into());
    }
    Ok(group)
}

pub(crate) fn scoped(all: &HidList, group: &HidList, model: &DeviceSpec) -> (DeviceSpec, Support) {
    if availability(all, model) != Support::Ambiguous {
        return (model.clone(), availability(group, model));
    }
    let Some(c) = group.collections().next().filter(|c| c.device.is_some()) else {
        return (model.clone(), Support::Ambiguous);
    };
    let spec = label(model.clone(), &unit_key(model, c.instance()));
    match select_unit(all, &spec) {
        Ok(list) => (spec, availability(&list, model)),
        Err(_) => (model.clone(), Support::Ambiguous),
    }
}

/// A fresh, uniquely selected group. No fallback to a device of the same model.
pub fn by_id(db: &DeviceDb, id: &str) -> Result<Opened, Error> {
    let spec = target_spec(db, id).ok_or_else(|| Error::Message(format!("unknown device \"{id}\"")))?;
    if Family::of(spec.protocol) == Family::Rongyuan {
        return rongyuan::open_mouse(db, &spec).map(Opened::Rongyuan);
    }
    let all = HidList::of([wanted(&spec)])?;
    // By its cable first: a wireless mouse plugged in no longer answers through its receiver.
    if locate(&all, &spec)?.is_none()
        && let Some(paired) = paired::locate(db, &spec)?
    {
        return paired.open().map(Opened::Hidpp);
    }
    let list = select_unit(&all, &spec)?;
    let endpoint = plugged_devices(&list, db)
        .into_iter()
        .next()
        .ok_or_else(|| Error::Message(format!("{} has no supported interface", spec.name)))?
        .1;
    open(&list, spec, endpoint)
}

/// Opens a device found by [`plugged_devices`] or [`reachable_devices`].
pub fn open(list: &HidList, spec: DeviceSpec, endpoint: Endpoint) -> Result<Opened, Error> {
    if let Endpoint::Paired(paired) = endpoint {
        return paired.open().map(Opened::Hidpp);
    }
    if let Endpoint::Rongyuan(place) = endpoint {
        return place.open().map(Opened::Rongyuan);
    }
    if let Some((_, key)) = spec.id.rsplit_once(UNIT) {
        let first = list
            .collections()
            .find(|c| (c.vendor_id, c.product_id) == (spec.vendor_id, spec.product_id));
        if first.is_none_or(|c| c.device.is_none() || unit_key(&spec, c.instance()) != key) {
            return Err("device instance changed".into());
        }
    }
    match availability(list, &spec) {
        Support::Configurable => {}
        Support::Ambiguous => {
            return Err(format!(
                "ambiguous device {}: disconnect duplicate units before editing",
                spec.id
            )
            .into());
        }
        _ => return Err(format!("{} has no supported interface", spec.name).into()),
    }
    match (spec.protocol, endpoint) {
        (Protocol::LogitechHidpp20 { device_index }, Endpoint::Hidpp(endpoint)) => {
            if !hidpp::find_endpoints(list, spec.vendor_id, spec.product_id)
                .iter()
                .any(|e| e.short_path == endpoint.short_path && e.long_path == endpoint.long_path)
            {
                return Err("HID++ endpoint does not belong to selected unit".into());
            }
            let lamparray_path = list
                .collections()
                .find(|info| {
                    info.vendor_id == spec.vendor_id
                        && info.product_id == spec.product_id
                        && info.usage_page == dynamic_lighting::LAMPARRAY_USAGE_PAGE
                })
                .map(|info| info.path.clone());
            let transport = endpoint.open()?;
            Ok(Opened::Hidpp(OpenDevice {
                hidpp: Hidpp20Device::new(transport, device_index),
                spec,
                endpoint,
                lamparray_path,
            }))
        }
        (Protocol::CorsairNxp {}, Endpoint::CorsairNxp(endpoint)) => {
            if !nxp::find_endpoints(list, spec.vendor_id, spec.product_id)
                .iter()
                .any(|e| e.command_path == endpoint.command_path && e.reply_path == endpoint.reply_path)
            {
                return Err("keyboard endpoint does not belong to selected unit".into());
            }
            let transport = endpoint.open()?;
            Ok(Opened::CorsairNxp(OpenKeyboard {
                nxp: CorsairNxpDevice::new(transport),
                spec,
                endpoint,
            }))
        }
        (Protocol::CorsairLive {}, Endpoint::CorsairLive(endpoint)) => {
            if !live::find_endpoints(list, spec.vendor_id, spec.product_id)
                .iter()
                .any(|e| e.path == endpoint.path && e.reply_path == endpoint.reply_path)
            {
                return Err("keyboard endpoint does not belong to selected unit".into());
            }
            let board = live::Board::of(spec.product_id).ok_or("no known keyboard has this product ID")?;
            let transport = endpoint.open()?;
            Ok(Opened::CorsairLive(OpenLive {
                live: LiveKeyboard::new(board, transport),
                spec,
                endpoint,
            }))
        }
        (Protocol::SteelseriesApex {}, Endpoint::Apex(endpoint)) => {
            if !apex::find_endpoints(list, spec.vendor_id, spec.product_id)
                .iter()
                .any(|e| e.path == endpoint.path)
            {
                return Err("keyboard endpoint does not belong to selected unit".into());
            }
            let board = apex::Board::of(spec.product_id).ok_or("no known keyboard has this product ID")?;
            let transport = endpoint.open()?;
            Ok(Opened::Apex(OpenApex {
                apex: ApexDevice::of(board, transport),
                spec,
                endpoint,
            }))
        }
        (Protocol::FnaticStreak {}, Endpoint::Streak(endpoint)) => {
            if !streak::find_endpoints(list, spec.vendor_id, spec.product_id)
                .iter()
                .any(|e| e.path == endpoint.path)
            {
                return Err("keyboard endpoint does not belong to selected unit".into());
            }
            let transport = endpoint.open()?;
            Ok(Opened::Streak(OpenStreak {
                streak: StreakDevice::new(transport),
                spec,
                endpoint,
            }))
        }
        _ => Err(Error::Message(
            "internal error: device and endpoint families differ".to_owned(),
        )),
    }
}

/// Treats "feature not supported" as an absent value rather than an error.
pub fn optional<T>(result: Result<T, hidpp::Error>) -> Result<Option<T>, hidpp::Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(hidpp::Error::FeatureNotSupported(_)) => Ok(None),
        Err(error) => Err(error),
    }
}
