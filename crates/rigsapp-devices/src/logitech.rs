//! Every Logitech device that answers, whatever its model: the settings it says it has
//! ([`hidpp::options`]) and the buttons that can tell their presses to Rigsapp instead of doing
//! their own work. An MX mouse, a keyboard or a headset needs no file in the device base: a mouse
//! that has one is here for what is outside its onboard profiles only.
//!
//! These settings last until the device is turned off (some models keep them longer): what the
//! user chose is given back each time the device comes back ([`Wanted`]). A button that tells
//! its presses does nothing by itself: [`release`] gives it back before the service stops.
//!
//! A gaming keyboard also has keys G1, G2… that tell their presses all together, and lights that
//! Rigsapp drives while it runs ([`Lights`]): both are given back as well.
//!
//! Its recent headsets (PRO X 2 LIGHTSPEED, G522) speak another protocol
//! ([`logitech_centurion`]), and are given and changed here as the others are.
//!
//! Razer's devices ([`crate::razer`]) and Corsair's ([`crate::corsair`]) are given and changed here
//! too; the latter are then driven by [`crate::corsair::Drivers`]. So are the mice of the small
//! makers ([`crate::small_makers`]) and the keyboards of Wooting and Keychron
//! ([`crate::kept_keyboards`]), which keep everything in their own memory, and the mice and headsets
//! of SteelSeries ([`crate::steelseries`]). The lights of HyperX's devices ([`crate::hyperx`]) are drawn by
//! [`crate::painters`].
//!
//! Game controllers are here as well: with the small makers' mice when they keep their settings,
//! in [`crate::pads`] when they forget them.
//!
//! Written from documentation, and tried on simulated devices only.

use std::collections::HashMap;

use rigsapp_core::device_db::DeviceDb;
use rigsapp_core::process_list;
use rigsapp_hid::Transport;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::kept_keyboards::Live;
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_centurion::{self as centurion, Centurion, CenturionEndpoint};
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionValue};
use rigsapp_hid::logitech_hidpp20::{
    self as hidpp, Control, DEVICE_INDEX_CORDED, DeviceType, GameKeyFeatures, GameKeys, Hidpp20Device, Light, Lights,
    RECEIVER_SLOTS, Slot, feature,
};

use crate::Error;
use crate::battery::ask::{Answer, ask};
use crate::battery::{EndpointKey, LOGITECH, Sample, Via, endpoint_key, logitech_endpoints};
use crate::corsair;
use crate::hyperx;
use crate::inventory::instance;
use crate::kept_keyboards;
use crate::pads;
use crate::paired::who_is;
use crate::razer::{self, KeyDepth, Remap};
use crate::small_makers;
use crate::steelseries;
use crate::vendor;

/// Where a device answers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    pub endpoint: EndpointKey,
    /// A receiver's slot, 0xFF, [`HEADSET_INDEX`], [`RAZER_INDEX`], [`SMALL_INDEX`],
    /// [`KEYBOARD_INDEX`], [`RIVAL_INDEX`], [`ARCTIS_INDEX`], [`HYPERX_INDEX`], [`PAD_INDEX`] or one of Corsair's.
    pub device_index: u8,
}

/// In the place of a device's index: a recent headset, which has none.
const HEADSET_INDEX: u8 = 0;
/// In the same place: a Razer device.
pub(crate) const RAZER_INDEX: u8 = 0xFE;
/// In the same place: a small maker's mouse.
pub(crate) const SMALL_INDEX: u8 = 0xFD;
/// In the same place: a Wooting or a Keychron keyboard.
pub(crate) const KEYBOARD_INDEX: u8 = 0xFC;
/// In the same place: a SteelSeries mouse.
pub(crate) const RIVAL_INDEX: u8 = 0xFB;
/// In the same place: a SteelSeries headset.
pub(crate) const ARCTIS_INDEX: u8 = 0xFA;
/// In the same place: a HyperX device.
pub(crate) const HYPERX_INDEX: u8 = 0xF9;
/// In the same place: a Sony controller.
pub(crate) const PAD_INDEX: u8 = 0xF8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maker {
    Logitech,
    Razer,
    Corsair,
    SteelSeries,
    HyperX,
    /// Sony's controllers ([`crate::pads`]).
    PlayStation,
    /// A small maker, by its name ([`crate::small_makers`], [`crate::kept_keyboards`]).
    Small(&'static str),
}

impl Maker {
    pub fn name(self) -> &'static str {
        match self {
            Self::Logitech => "Logitech",
            Self::Razer => "Razer",
            Self::Corsair => "Corsair",
            Self::SteelSeries => "SteelSeries",
            Self::HyperX => "HyperX",
            Self::PlayStation => "PlayStation",
            Self::Small(name) => name,
        }
    }
}

/// A device, as it was when it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The same from one day to the next, and says nothing of its serial number.
    pub key: String,
    pub maker: Maker,
    pub name: String,
    pub kind: Option<DeviceType>,
    /// Its id in the device base.
    pub base: Option<String>,
    pub place: Place,
    pub options: Vec<DeviceOption>,
    /// The buttons that can tell their presses.
    pub controls: Vec<Control>,
    /// The wheel under the thumb: how much a notch counts in what it tells.
    pub thumb_wheel_notch: Option<u16>,
    pub game_keys: GameKeys,
    /// The lights Rigsapp can drive; a mouse of the base is lit through its profiles.
    pub lights: Option<Lights>,
    /// How one that keeps all it is given can be lit for a moment, if it can.
    pub live: Option<Live>,
    /// What they show, when the device keeps it itself; `None`: something Rigsapp does not know.
    pub light: Option<Light>,
    pub events: Events,
    /// The buttons or keys the device itself gives another job (Razer, small makers).
    pub remappable: Vec<u16>,
    /// Those that a small maker's mouse says do something else than when it was new; `None`:
    /// something Rigsapp does not know.
    pub jobs: Vec<(u16, Option<Remap>)>,
    /// Whether these buttons can be keys; without, they are clicks and DPI only.
    pub takes_keys: bool,
    /// What a small maker's mouse can do by itself when a button is pressed.
    pub can: Vec<Remap>,
    /// How deep each analog key acts, and how far they go, in tenths of a millimetre.
    pub depths: Vec<KeyDepth>,
    pub travel: u8,
    /// The settings that the device does not tell: until the user chose, what is shown is what a new
    /// one does.
    pub guessed: Vec<String>,
    /// Rigsapp does not change it: it is not sure how yet.
    pub read_only: bool,
    /// What the user chose and the device would not take back.
    pub refused: Vec<String>,
}

/// The features whose notifications matter, by their index on the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Events {
    pub controls: Option<u8>,
    pub thumb_wheel: Option<u8>,
    /// Tells when the device forgot what it was given.
    pub status: Option<u8>,
    pub game_keys: GameKeyFeatures,
    /// Tells when nobody touches the device any more, once Rigsapp drives its lights.
    pub lights: Option<u8>,
}

impl Events {
    pub fn all(&self) -> impl Iterator<Item = u8> {
        let keys = self.game_keys;
        [
            self.controls,
            self.thumb_wheel,
            self.status,
            keys.g,
            keys.m,
            keys.record,
            self.lights,
        ]
        .into_iter()
        .flatten()
    }
}

/// What the user chose for a device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wanted {
    pub options: Vec<(String, OptionValue)>,
    /// The buttons that tell their presses, and whether the moves of the mouse too.
    pub controls: Vec<(u16, bool)>,
    pub thumb_wheel: bool,
    /// The keys G1, G2… tell their presses, and this M key shows which set they do; `None`: they
    /// do their own work.
    pub game_keys: Option<u8>,
    /// None: the device lights itself.
    pub light: Option<Light>,
    /// See [`Device::remappable`] and [`Device::depths`].
    pub remaps: Vec<(u16, Remap)>,
    pub depths: Vec<KeyDepth>,
}

/// By [`Device::key`].
pub type AllWanted = HashMap<String, Wanted>;

/// What [`scan`] found.
#[derive(Debug, Clone, Default)]
pub struct Scan {
    /// Every endpoint plugged in: a device of one of them that did not answer is only asleep.
    pub endpoints: Vec<EndpointKey>,
    pub devices: Vec<Device>,
    /// The recent headsets and the other makers' devices that could not be read, and why: for the log.
    pub unread: Vec<String>,
}

/// The settings a mouse of the base keeps in its profiles: its page has them already.
fn is_in_profiles(id: &str) -> bool {
    matches!(id, "dpi" | "dpi-vertical" | "lift-off" | "report-rate") || id.starts_with("light-")
}

/// Reads every device of these makers that answers, and gives each what the user chose for it.
pub fn scan(wanted: &AllWanted) -> Result<Scan, Error> {
    let db = DeviceDb::builtin()?;
    let list = HidList::of([listing::Wanted::vendor(LOGITECH)])?;
    let mut scan = Scan::default();
    for endpoint in logitech_endpoints(&list) {
        let key = endpoint_key(&endpoint);
        // One that cannot be opened or read now is still plugged in.
        let read = endpoint.open().map_err(hidpp::Error::from).and_then(|transport| {
            let mut hidpp = Hidpp20Device::new(transport, DEVICE_INDEX_CORDED);
            let base = db.find(LOGITECH, endpoint.product_id).map(|spec| spec.id.as_str());
            read_endpoint(&mut hidpp, &key, base, &db, wanted, &mut scan)
        });
        if let Err(error) = read {
            scan.unread.push(format!(
                "Logitech {} ({LOGITECH:04X}:{:04X}): {error}",
                endpoint.product.as_deref().unwrap_or("device"),
                endpoint.product_id
            ));
        }
        scan.endpoints.push(key);
    }
    for endpoint in centurion::find_endpoints(&list) {
        let read = endpoint
            .open()
            .map_err(hidpp::Error::from)
            .and_then(Centurion::connect)
            .and_then(|mut headset| read_headset(&mut headset, &endpoint, wanted));
        match read {
            Ok(device) => scan.devices.extend(device),
            Err(error) => scan.unread.push(format!("{}: {error}", called(&endpoint))),
        }
        scan.endpoints.push(endpoint.path);
    }
    razer::scan(wanted, &mut scan)?;
    corsair::scan(wanted, &mut scan)?;
    small_makers::scan(&mut scan)?;
    kept_keyboards::scan(&mut scan)?;
    steelseries::scan(wanted, &mut scan)?;
    hyperx::scan(wanted, &mut scan)?;
    pads::scan(wanted, &mut scan)?;
    Ok(scan)
}

/// The battery of each of the recent headsets whose dongle is plugged in.
pub(crate) fn headset_batteries() -> Vec<Sample> {
    let Ok(list) = HidList::of([listing::Wanted::vendor(LOGITECH)]) else {
        return Vec::new();
    };
    centurion::find_endpoints(&list)
        .iter()
        .filter_map(|endpoint| {
            let sample = |name, status, connected| Sample {
                key: instance(HEADSET_BUS, &endpoint.path),
                name,
                status,
                via: Via::Lightspeed,
                connected,
                product_id: None,
            };
            let read = || {
                let mut headset = Centurion::connect(endpoint.open()?)?;
                let status = headset.battery()?;
                Ok(status.map(|status| (name_of(&mut headset, endpoint), status)))
            };
            Some(
                match ask(&endpoint.path, &called(endpoint), centurion::is_silence, read)? {
                    Answer::Told((name, status)) => sample(name, Some(status), true),
                    Answer::Silent => sample(usb_name(endpoint), None, false),
                },
            )
        })
        .collect()
}

/// The start of the battery keys of these headsets.
pub(crate) const HEADSET_BUS: &str = "lightspeed";

/// The name of a headset that did not give its own.
fn usb_name(endpoint: &CenturionEndpoint) -> String {
    endpoint.product.clone().unwrap_or_else(|| "Logitech".to_owned())
}

/// For the log.
fn called(endpoint: &CenturionEndpoint) -> String {
    format!("{} ({LOGITECH:04X}:{:04X})", usb_name(endpoint), endpoint.product_id)
}

fn name_of<T: Transport>(headset: &mut Centurion<T>, endpoint: &CenturionEndpoint) -> String {
    headset.name().ok().flatten().unwrap_or_else(|| usb_name(endpoint))
}

/// Reads again the device at `place` (it woke up, or forgot its settings). `None`: it does not
/// answer.
pub fn read_at(place: &Place, wanted: &AllWanted) -> Result<Option<Device>, Error> {
    if place.device_index == RAZER_INDEX {
        return razer::read_at(place, wanted);
    }
    if place.device_index == SMALL_INDEX {
        return small_makers::read_at(place);
    }
    if place.device_index == KEYBOARD_INDEX {
        return kept_keyboards::read_at(place);
    }
    if corsair::is_index(place.device_index) {
        return corsair::read_at(place, wanted);
    }
    if steelseries::is_index(place.device_index) {
        return steelseries::read_at(place, wanted);
    }
    if place.device_index == HYPERX_INDEX {
        return hyperx::read_at(place, wanted);
    }
    if place.device_index == PAD_INDEX {
        return pads::read_at(place, wanted);
    }
    if place.device_index == HEADSET_INDEX {
        let endpoint = headset_endpoint(place)?;
        return match Centurion::connect(endpoint.open().map_err(hidpp::Error::from)?) {
            Ok(mut headset) => Ok(read_headset(&mut headset, &endpoint, wanted)?),
            Err(error) if centurion::is_silence(&error) => Ok(None),
            Err(error) => Err(error.into()),
        };
    }
    let db = DeviceDb::builtin()?;
    let (mut hidpp, product) = open(place)?;
    let base = db.find(LOGITECH, product).map(|spec| spec.id.as_str());
    Ok(read_place(&mut hidpp, place, base, &db, wanted)?)
}

/// A setting that was changed, as the device now gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    pub option: DeviceOption,
    /// Every setting, when one may change another.
    pub all: Option<Vec<DeviceOption>>,
    /// The whole device, when it may change more than settings.
    pub device: Option<Box<Device>>,
}

impl Changed {
    fn alone(option: DeviceOption) -> Self {
        Self {
            option,
            all: None,
            device: None,
        }
    }
}

/// Changes a setting of `device`.
pub fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    if device.place.device_index == KEYBOARD_INDEX {
        return kept_keyboards::set_option(device, id, value);
    }
    match device.maker {
        Maker::Razer => return razer::set_option(device, id, value),
        Maker::Corsair => return corsair::set_option(device, id, value),
        Maker::SteelSeries => return steelseries::set_option(device, id, value),
        Maker::HyperX => return hyperx::set_option(device, id, value),
        Maker::PlayStation => return pads::set_option(device, id, value),
        Maker::Small(_) => return small_makers::set_option(device, id, value),
        Maker::Logitech => {}
    }
    if device.place.device_index != HEADSET_INDEX {
        return Ok(Changed::alone(open_same(device)?.set_option(id, value)?));
    }
    let endpoint = headset_endpoint(&device.place)?;
    let connected = Centurion::connect(endpoint.open().map_err(hidpp::Error::from)?);
    let mut headset = match connected {
        Err(error) if centurion::is_silence(&error) => return Err(asleep(device).into()),
        connected => connected?,
    };
    if headset_key(&mut headset, &endpoint) != device.key {
        return Err(another(device).into());
    }
    Ok(Changed::alone(headset.set_option(id, value)?))
}

/// Has these keys act there, or each where it did (`None`); returns the depth of every key.
pub fn set_depths(device: &Device, wanted: Option<&[KeyDepth]>) -> Result<Vec<KeyDepth>, Error> {
    match device.maker {
        Maker::Small(_) => kept_keyboards::set_depths(device, wanted),
        Maker::Corsair => corsair::set_depths(device, wanted),
        _ => razer::set_depths(device, wanted),
    }
}

/// Gives a button or a key of a device that keeps everything another job, or its own back;
/// returns the device as it now is.
pub fn remap(device: &Device, control: u16, to: Option<Remap>) -> Result<Device, Error> {
    if device.place.device_index == KEYBOARD_INDEX {
        kept_keyboards::remap(device, control, to)
    } else {
        small_makers::remap(device, control, to)
    }
}

/// Has a button tell its presses (`on`; with `moves`, those of the mouse too), or work by itself.
pub fn divert(device: &Device, control: u16, on: bool, moves: bool) -> Result<(), Error> {
    // Its driver does it.
    if device.maker == Maker::Corsair {
        return Ok(());
    }
    Ok(open_same(device)?.divert_control(control, on, moves)?)
}

/// Has the wheel under the thumb tell its turns, or scroll again.
pub fn divert_thumb_wheel(device: &Device, on: bool) -> Result<(), Error> {
    Ok(open_same(device)?.divert_thumb_wheel(on)?)
}

/// Has the keys G1, G2… tell their presses, with the light of this M key on, or work by
/// themselves (`None`).
pub fn divert_game_keys(device: &Device, set: Option<u8>) -> Result<(), Error> {
    Ok(give_game_keys(&mut open_same(device)?, device.game_keys, set)?)
}

/// Shows `light`, or has the device light itself again. Returns the device as it now is when it
/// keeps its light itself.
pub fn set_light(device: &Device, light: Option<&Light>) -> Result<Option<Box<Device>>, Error> {
    match device.maker {
        Maker::Razer => return razer::set_light(device, light).map(|()| None),
        Maker::SteelSeries => return steelseries::set_light(device, light).map(|()| None),
        // Its driver does it.
        Maker::Corsair | Maker::HyperX | Maker::PlayStation => return Ok(None),
        Maker::Small(_) => return kept_keyboards::set_light(device, light).map(Some),
        Maker::Logitech => {}
    }
    let lights = device.lights.as_ref().ok_or("this device has no such light")?;
    let mut hidpp = open_same(device)?;
    match light {
        Some(light) => hidpp.show_light(lights, light)?,
        None => hidpp.give_lights_back()?,
    }
    Ok(None)
}

/// Turns off the lights Rigsapp drives while nobody touches the device (`light`: `None`), or shows
/// them again.
pub fn rest_lights(device: &Device, light: Option<&Light>) -> Result<(), Error> {
    let lights = device.lights.as_ref().ok_or("this device has no such light")?;
    let mut hidpp = open_same(device)?;
    match light {
        Some(light) => {
            hidpp.wake_lights()?;
            hidpp.show_light(lights, light)?;
        }
        None => hidpp.rest_lights()?,
    }
    Ok(())
}

fn give_game_keys<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    keys: GameKeys,
    set: Option<u8>,
) -> Result<(), hidpp::Error> {
    if keys.g > 0 {
        hidpp.divert_game_keys(set.is_some())?;
        // Its own light comes back by itself.
        if let Some(set) = set.filter(|_| keys.m > 0) {
            hidpp.light_m_key(set)?;
        }
    }
    Ok(())
}

/// Gives the buttons, the wheel and the lights of `device` back to it.
///
/// Not to a Razer or a SteelSeries device, which works by itself with what it was given, nor to a Corsair one, which
/// its driver gives back, nor to a HyperX one, whose own light comes back by itself, nor to a
/// controller, which works by itself with what it was given until it is turned off.
pub fn release(device: &Device, wanted: &Wanted) -> Result<(), Error> {
    if device.maker != Maker::Logitech {
        return Ok(());
    }
    if wanted.controls.is_empty() && !wanted.thumb_wheel && wanted.game_keys.is_none() && wanted.light.is_none() {
        return Ok(());
    }
    let mut hidpp = open_same(device)?;
    if wanted.game_keys.is_some() {
        give_game_keys(&mut hidpp, device.game_keys, None)?;
    }
    if wanted.light.is_some() && device.lights.is_some() {
        hidpp.give_lights_back()?;
    }
    for &(control, _) in &wanted.controls {
        hidpp.divert_control(control, false, false)?;
    }
    if wanted.thumb_wheel {
        hidpp.divert_thumb_wheel(false)?;
    }
    Ok(())
}

/// The maker's program that runs, and may set the devices back its own way. Not a reason to
/// refuse anything: these settings wear no memory.
pub fn running_maker_app(maker: Maker) -> Option<&'static str> {
    let other = match maker {
        Maker::Razer => Some(razer::VENDOR),
        Maker::Corsair => Some(corsair::VENDOR),
        Maker::SteelSeries => Some(steelseries::VENDOR),
        Maker::HyperX | Maker::Small("HyperX") => Some(hyperx::VENDOR),
        Maker::Logitech => None,
        // Its light belongs to nobody's program.
        Maker::PlayStation => return None,
        Maker::Small(kept_keyboards::WOOTING) => Some(kept_keyboards::WOOTING_VENDOR),
        // They are set from a web page, or by a program that only runs while it is open.
        Maker::Small(_) => return None,
    };
    if let Some(vendor_id) = other {
        return vendor::running_vendor_app(vendor_id).ok().flatten();
    }
    if let Ok(Some(app)) = vendor::running_vendor_app(LOGITECH) {
        return Some(app);
    }
    let options_plus = ["logioptionsplus.exe", "logioptionsplus_agent.exe"];
    let processes = process_list::running_processes().ok()?;
    processes
        .iter()
        .any(|process| options_plus.iter().any(|name| process.name.eq_ignore_ascii_case(name)))
        .then_some("Logi Options+")
}

fn open(place: &Place) -> Result<(Hidpp20Device<HidTransport>, u16), Error> {
    // This endpoint only: the others are left alone.
    let wanted = listing::Wanted::at_path(&place.endpoint).unwrap_or(listing::Wanted::vendor(LOGITECH));
    let endpoint = logitech_endpoints(&HidList::of([wanted])?)
        .into_iter()
        .find(|endpoint| endpoint_key(endpoint) == place.endpoint)
        .ok_or("the device is no longer plugged in")?;
    let product = endpoint.product_id;
    let mut hidpp = Hidpp20Device::new(endpoint.open()?, DEVICE_INDEX_CORDED);
    hidpp.set_device_index(place.device_index);
    Ok((hidpp, product))
}

fn headset_endpoint(place: &Place) -> Result<CenturionEndpoint, Error> {
    let wanted = listing::Wanted::at_path(&place.endpoint).unwrap_or(listing::Wanted::vendor(LOGITECH));
    centurion::find_endpoints(&HidList::of([wanted])?)
        .into_iter()
        .find(|endpoint| endpoint.path == place.endpoint)
        .ok_or_else(|| "the headset is no longer plugged in".into())
}

pub(crate) fn asleep(device: &Device) -> String {
    format!(
        "the {} does not answer: asleep, switched off or out of range",
        device.name
    )
}

pub(crate) fn another(device: &Device) -> String {
    format!("another device took the place of the {}", device.name)
}

/// Opens `device`, unless another one took its place.
pub(crate) fn open_same(device: &Device) -> Result<Hidpp20Device<HidTransport>, Error> {
    let (mut hidpp, _) = open(&device.place)?;
    match hidpp.go_to_slot(device.place.device_index)? {
        Slot::Empty | Slot::Silent => Err(asleep(device).into()),
        Slot::Device(name) if key_of(&mut hidpp, name.as_deref(), &device.place) == device.key => Ok(hidpp),
        Slot::Device(_) => Err(another(device).into()),
    }
}

fn read_endpoint<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    endpoint: &str,
    base: Option<&str>,
    db: &DeviceDb,
    wanted: &AllWanted,
    scan: &mut Scan,
) -> Result<(), hidpp::Error> {
    let receiver = hidpp.is_receiver()?;
    let indices = if receiver {
        RECEIVER_SLOTS.collect()
    } else {
        vec![DEVICE_INDEX_CORDED]
    };
    for device_index in indices {
        let place = Place {
            endpoint: endpoint.to_owned(),
            device_index,
        };
        // One that stops answering half-way does not hide the others.
        match read_place(hidpp, &place, base, db, wanted) {
            Ok(Some(device)) => scan.devices.push(device),
            Ok(None) => {}
            Err(error) => scan.unread.push(format!("Logitech, place {device_index}: {error}")),
        }
    }
    Ok(())
}

fn key_of<T: Transport>(hidpp: &mut Hidpp20Device<T>, name: Option<&str>, place: &Place) -> String {
    let who = match hidpp.unit_id() {
        Ok(Some(unit)) => unit,
        // Without a number of its own, it is known by where it is plugged in.
        _ => format!("{}#{}", place.endpoint, place.device_index),
    };
    instance("logitech", &format!("{}|{who}", name.unwrap_or_default()))
}

/// The device at `place`, given what the user chose for it. `None`: no answer, or nothing that
/// Rigsapp could set.
fn read_place<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    place: &Place,
    base: Option<&str>,
    db: &DeviceDb,
    wanted: &AllWanted,
) -> Result<Option<Device>, hidpp::Error> {
    let Slot::Device(name) = hidpp.go_to_slot(place.device_index)? else {
        return Ok(None);
    };
    let base = if place.device_index == DEVICE_INDEX_CORDED {
        base.map(str::to_owned)
    } else {
        who_is(hidpp, db, name.as_deref()).map(|spec| spec.id.clone())
    };
    let key = key_of(hidpp, name.as_deref(), place);
    let mut options = hidpp.read_options()?;
    if base.is_some() {
        options.retain(|option| !is_in_profiles(&option.id));
    }
    let controls = match hidpp.feature_index(feature::CONTROLS)? {
        Some(_) => hidpp.controls()?,
        None => Vec::new(),
    };
    let lights = match base {
        Some(_) => None,
        None => hidpp.lights().unwrap_or_default(),
    };
    let lights_feature = match lights {
        Some(_) => hidpp.feature_index(feature::RGB_EFFECTS)?,
        None => None,
    };
    let mut device = Device {
        key,
        maker: Maker::Logitech,
        name: name.unwrap_or_else(|| "Logitech".to_owned()),
        kind: hidpp.device_type().ok(),
        base,
        place: place.clone(),
        options,
        controls: controls.into_iter().filter(|control| control.divertable).collect(),
        thumb_wheel_notch: hidpp.thumb_wheel_notch().unwrap_or_default(),
        game_keys: hidpp.game_keys().unwrap_or_default(),
        live: None,
        lights,
        light: None,
        events: Events {
            controls: hidpp.feature_index(feature::CONTROLS)?,
            thumb_wheel: hidpp.feature_index(feature::THUMB_WHEEL)?,
            status: hidpp.feature_index(feature::WIRELESS_STATUS)?,
            game_keys: hidpp.game_key_features()?,
            lights: lights_feature,
        },
        remappable: Vec::new(),
        jobs: Vec::new(),
        takes_keys: true,
        can: Vec::new(),
        depths: Vec::new(),
        travel: 0,
        guessed: Vec::new(),
        read_only: false,
        refused: Vec::new(),
    };
    let nothing = device.options.is_empty() && device.controls.is_empty();
    if nothing && device.game_keys.is_none() && device.lights.is_none() {
        return Ok(None);
    }
    if let Some(wanted) = wanted.get(&device.key) {
        give(hidpp, &mut device, wanted);
    }
    Ok(Some(device))
}

fn headset_key<T: Transport>(headset: &mut Centurion<T>, endpoint: &CenturionEndpoint) -> String {
    let who = match headset.serial() {
        Ok(Some(serial)) => serial,
        _ => endpoint.path.clone(),
    };
    let name = name_of(headset, endpoint);
    instance("logitech", &format!("{name}|{who}"))
}

/// As [`read_place`], for a recent headset.
fn read_headset<T: Transport>(
    headset: &mut Centurion<T>,
    endpoint: &CenturionEndpoint,
    wanted: &AllWanted,
) -> Result<Option<Device>, hidpp::Error> {
    let mut device = Device {
        key: headset_key(headset, endpoint),
        maker: Maker::Logitech,
        name: name_of(headset, endpoint),
        kind: Some(DeviceType::Headset),
        base: None,
        place: Place {
            endpoint: endpoint.path.clone(),
            device_index: HEADSET_INDEX,
        },
        options: headset.read_options()?,
        controls: Vec::new(),
        thumb_wheel_notch: None,
        game_keys: GameKeys::default(),
        live: None,
        lights: None,
        light: None,
        events: Events::default(),
        remappable: Vec::new(),
        jobs: Vec::new(),
        takes_keys: true,
        can: Vec::new(),
        depths: Vec::new(),
        travel: 0,
        guessed: Vec::new(),
        read_only: false,
        refused: Vec::new(),
    };
    if device.options.is_empty() {
        return Ok(None);
    }
    if let Some(wanted) = wanted.get(&device.key) {
        give_options(&mut device, wanted, |id, value| headset.set_option(id, value));
    }
    Ok(Some(device))
}

/// The settings of [`give`]; `set` changes one on the device.
pub(crate) fn give_options(
    device: &mut Device,
    wanted: &Wanted,
    mut set: impl FnMut(&str, OptionValue) -> Result<DeviceOption, hidpp::Error>,
) {
    for (id, value) in &wanted.options {
        let Some(option) = device.options.iter_mut().find(|option| option.id == *id) else {
            continue;
        };
        if option.value == *value || !option.is_remembered() {
            continue;
        }
        match set(id, *value) {
            Ok(now) => *option = now,
            Err(error) => device.refused.push(format!("{id}: {error}")),
        }
    }
}

/// Gives the device what the user chose, where it differs.
fn give<T: Transport>(hidpp: &mut Hidpp20Device<T>, device: &mut Device, wanted: &Wanted) {
    give_options(device, wanted, |id, value| hidpp.set_option(id, value));
    for &(id, moves) in &wanted.controls {
        let Some(control) = device.controls.iter_mut().find(|control| control.id == id) else {
            continue;
        };
        match hidpp.divert_control(id, true, moves && control.gestures) {
            Ok(()) => control.diverted = true,
            Err(error) => device.refused.push(format!("button 0x{id:04X}: {error}")),
        }
    }
    if wanted.thumb_wheel
        && device.thumb_wheel_notch.is_some()
        && let Err(error) = hidpp.divert_thumb_wheel(true)
    {
        device.refused.push(format!("thumb wheel: {error}"));
    }
    if wanted.game_keys.is_some()
        && let Err(error) = give_game_keys(hidpp, device.game_keys, wanted.game_keys)
    {
        device.refused.push(format!("G keys: {error}"));
    }
    if let (Some(light), Some(lights)) = (&wanted.light, &device.lights)
        && let Err(error) = hidpp.show_light(lights, light)
    {
        device.refused.push(format!("light: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::{SimulatedCenturion, SimulatedLogitech};

    use super::*;

    fn read(device: SimulatedLogitech, wanted: &AllWanted) -> (Vec<Device>, SimulatedLogitech) {
        let mut hidpp = Hidpp20Device::new(device, DEVICE_INDEX_CORDED);
        let mut scan = Scan::default();
        read_endpoint(
            &mut hidpp,
            "endpoint",
            None,
            &DeviceDb::builtin().unwrap(),
            wanted,
            &mut scan,
        )
        .unwrap();
        (scan.devices, hidpp.transport().clone())
    }

    fn value(device: &Device, id: &str) -> Option<i32> {
        device.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn an_mx_mouse_shows_what_it_has_and_nothing_is_written() {
        let (devices, after) = read(SimulatedLogitech::mx_master_4(), &AllWanted::new());
        let [mouse] = devices.as_slice() else {
            panic!("one device")
        };
        assert_eq!(
            (mouse.name.as_str(), mouse.kind),
            ("MX Master 4", Some(DeviceType::Mouse))
        );
        assert_eq!(value(mouse, "dpi"), Some(1000));
        // Left and right click cannot tell their presses.
        let ids: Vec<u16> = mouse.controls.iter().map(|control| control.id).collect();
        assert_eq!(ids, [0x52, 0x53, 0x56, 0xC3]);
        assert_eq!(mouse.thumb_wheel_notch, Some(6));
        assert!(mouse.events.controls.is_some() && mouse.events.status.is_none());
        assert!(after.writes.is_empty());
        assert!(!mouse.key.contains("ABCD"), "no serial number: {}", mouse.key);
    }

    #[test]
    fn what_the_user_chose_is_given_back_once() {
        let mouse = SimulatedLogitech::mx_master_4();
        let key = read(mouse.clone(), &AllWanted::new()).0[0].key.clone();
        let wanted = AllWanted::from([(
            key,
            Wanted {
                options: vec![
                    ("dpi".to_owned(), 1600.into()),
                    ("wheel-invert".to_owned(), 0.into()),
                    ("change-host".to_owned(), 1.into()),
                    ("dpi-of-another-model".to_owned(), 1.into()),
                    ("haptic".to_owned(), 5000.into()),
                ],
                controls: vec![(0xC3, true), (0x53, false)],
                thumb_wheel: true,
                ..Wanted::default()
            },
        )]);
        let (devices, after) = read(mouse, &wanted);
        assert_eq!(value(&devices[0], "dpi"), Some(1600));
        let written: Vec<u16> = after.writes.iter().map(|&(feature, ..)| feature).collect();
        // The DPI, two buttons, the wheel: nothing else.
        assert_eq!(written, [0x2201, 0x1B04, 0x1B04, 0x2150]);
        assert_eq!(devices[0].refused.len(), 1, "{:?}", devices[0].refused);
        let mut after = after;
        after.writes.clear();
        let again = read(after, &wanted);
        assert_eq!(again.1.writes.len(), 2, "only the buttons, to be sure of them");
    }

    #[test]
    fn a_mouse_of_the_base_leaves_its_profiles_to_its_page() {
        let mut hidpp = Hidpp20Device::new(SimulatedLogitech::mx_master_4(), DEVICE_INDEX_CORDED);
        let mut scan = Scan::default();
        let db = DeviceDb::builtin().unwrap();
        read_endpoint(&mut hidpp, "e", Some("g502"), &db, &AllWanted::new(), &mut scan).unwrap();
        assert_eq!(scan.devices[0].base.as_deref(), Some("g502"));
        assert_eq!(value(&scan.devices[0], "dpi"), None);
        assert!(value(&scan.devices[0], "wheel-mode").is_some());
    }

    #[test]
    fn a_gaming_keyboard_gets_its_keys_and_its_lights_back() {
        let (devices, after) = read(SimulatedLogitech::g915(), &AllWanted::new());
        assert!(after.writes.is_empty(), "nothing asked for, nothing sent");
        let keyboard = &devices[0];
        assert_eq!((keyboard.game_keys.g, keyboard.game_keys.m), (5, 3));
        assert!(keyboard.lights.as_ref().unwrap().keys.contains(&184));
        assert_eq!(keyboard.events.all().count(), 4);
        let red = rigsapp_hid::color::Rgb::new(255, 0, 0);
        let light = Light::Colours {
            everywhere: rigsapp_hid::color::Rgb::BLACK,
            keys: vec![(1, red)],
        };
        let wanted = AllWanted::from([(
            keyboard.key.clone(),
            Wanted {
                game_keys: Some(2),
                light: Some(light),
                ..Wanted::default()
            },
        )]);
        let (devices, after) = read(SimulatedLogitech::g915(), &wanted);
        assert!(devices[0].refused.is_empty(), "{:?}", devices[0].refused);
        assert_eq!(after.writes[0], (0x8010, 2, [&[1u8][..], &[0; 15]].concat()));
        assert_eq!(after.writes[1], (0x8020, 1, [&[2u8][..], &[0; 15]].concat()));
        assert_eq!((after.shown[&1], after.shown[&2]), ([255, 0, 0], [0, 0, 0]));
    }

    #[test]
    fn an_older_gaming_keyboard_has_a_colour_for_each_key_too() {
        use rigsapp_hid::color::Rgb;

        let (devices, after) = read(SimulatedLogitech::g810(), &AllWanted::new());
        assert!(after.writes.is_empty(), "nothing asked for, nothing sent");
        let keyboard = &devices[0];
        let lights = keyboard.lights.as_ref().unwrap();
        // A, left Ctrl, mute, the logo, the game mode light; not the volume, which has none.
        for key in [1, 104, 156, 210, 162] {
            assert!(lights.keys.contains(&key), "{key}");
        }
        assert_eq!(lights.keys.len(), 98 + 8 + 5 + 1 + 5);
        assert_eq!(lights.country, Some(4));
        assert!(keyboard.options.is_empty(), "its zones are in the same lights");
        assert_eq!(keyboard.events.lights, None);

        let light = Light::Colours {
            everywhere: Rgb::new(0, 0, 9),
            keys: vec![(1, Rgb::new(255, 0, 0))],
        };
        let wanted = AllWanted::from([(
            keyboard.key.clone(),
            Wanted {
                light: Some(light),
                ..Wanted::default()
            },
        )]);
        let (devices, after) = read(SimulatedLogitech::g810(), &wanted);
        assert!(devices[0].refused.is_empty(), "{:?}", devices[0].refused);
        assert_eq!((after.shown[&0x04], after.shown[&0x05]), ([255, 0, 0], [0, 0, 9]));
        assert_eq!(after.shown[&0xE7], [0, 0, 9]);
        // The zone is never kept in its memory.
        let zones: Vec<_> = after.writes.iter().filter(|write| write.0 == 0x8070).collect();
        assert_eq!((zones.len(), zones[0].2[12]), (1, 0));
        let mut hidpp = Hidpp20Device::new(after, DEVICE_INDEX_CORDED);
        hidpp.give_lights_back().unwrap();
        let after = hidpp.transport().clone();
        assert_eq!(
            after.writes.last().unwrap().2[..2],
            [0, 3],
            "its colours change by themselves"
        );
    }

    #[test]
    fn a_device_that_does_not_answer_is_no_device() {
        let mut gone = SimulatedLogitech::mx_keys();
        gone.gone = true;
        let mut hidpp = Hidpp20Device::new(gone, DEVICE_INDEX_CORDED);
        let mut scan = Scan::default();
        let db = DeviceDb::builtin().unwrap();
        assert!(read_endpoint(&mut hidpp, "e", None, &db, &AllWanted::new(), &mut scan).is_err());
        assert!(scan.devices.is_empty());
    }

    #[test]
    fn a_recent_headset_is_one_of_them() {
        let endpoint = CenturionEndpoint {
            product_id: 0x0B18,
            product: Some("USB Receiver".to_owned()),
            path: "path".to_owned(),
        };
        let mut headset = Centurion::connect(SimulatedCenturion::g522()).unwrap();
        let device = read_headset(&mut headset, &endpoint, &AllWanted::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            (device.name.as_str(), device.kind),
            ("G522 LIGHTSPEED", Some(DeviceType::Headset))
        );
        assert!(!device.key.contains("2345AB"), "no serial number: {}", device.key);
        assert!(headset.transport().writes.is_empty());
        // What the user chose comes back with it, and only that.
        let wanted = AllWanted::from([(
            device.key.clone(),
            Wanted {
                options: vec![("mix".to_owned(), 40.into()), ("eco".to_owned(), 0.into())],
                ..Wanted::default()
            },
        )]);
        let again = read_headset(&mut headset, &endpoint, &wanted).unwrap().unwrap();
        assert_eq!(
            (again.key.as_str(), value(&again, "mix")),
            (device.key.as_str(), Some(40))
        );
        assert_eq!(headset.transport().writes, [(0x0609, 1, vec![40])]);
    }
}
