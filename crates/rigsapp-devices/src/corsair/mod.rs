//! Corsair's recent devices, given and changed as Logitech's are ([`crate::logitech`]).
//!
//! What such a device does by itself is stored in it, and Rigsapp never writes there. What the
//! user chose is done by the program instead, as iCUE does: [`Drivers`] keeps the device in its
//! software mode, shows its lights, changes its DPI and tells which buttons are pressed. A device
//! nobody chose anything for is only read, and works by itself.
//!
//! Written from documentation, and tried on simulated devices only.

mod driver;

use rigsapp_hid::Transport;
use rigsapp_hid::corsair_bragi::models::{Feature, Model, Parts};
use rigsapp_hid::corsair_bragi::{self as bragi, Bragi, BragiEndpoint, Dialect, keys, lights};
pub use rigsapp_hid::corsair_bragi::{
    VENDOR_ID as VENDOR,
    keys::{BUTTONS, DIAL_LEFT, DIAL_RIGHT, own_media},
};
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionValue};
use rigsapp_hid::logitech_hidpp20::{self as hidpp, Control, GameKeys};

pub use driver::{DpiMove, Drivers, News, Sink};

use crate::Error;
use crate::battery::ask::{Answer, ask, say_once};
use crate::battery::{Sample, Via};
use crate::inventory::instance;
use crate::logitech::{AllWanted, Changed, Device, Events, Maker, Place, Scan, Wanted, another, asleep};
use crate::razer::KeyDepth;

/// The start of the battery keys of these devices.
pub(crate) const BUS: &str = "corsair";
/// In the place of a device's index: this, plus its place behind the receiver.
const INDEX: u8 = 0xE0;

/// Whether a device at this index is one of these.
pub(crate) fn is_index(device_index: u8) -> bool {
    (INDEX..INDEX + 8).contains(&device_index)
}

/// A device that answers or not, and how to ask it.
#[derive(Clone)]
struct Found {
    endpoint: BragiEndpoint,
    model: &'static Model,
    dialect: Dialect,
    /// 0: plugged in itself.
    target: u8,
    /// Only to tell two devices apart.
    serial: String,
}

impl Found {
    fn key(&self) -> String {
        // The same by its cable and by radio, when it gives the same serial number.
        instance(BUS, &format!("{}|{}", self.model.name, self.serial))
    }

    fn place(&self) -> Place {
        Place {
            endpoint: self.endpoint.path.clone(),
            device_index: INDEX + self.target,
        }
    }

    fn connect(&self) -> Result<Bragi<HidTransport>, hidpp::Error> {
        Bragi::connect(self.endpoint.open()?, self.dialect, self.target)
    }

    /// A keyboard by radio has a software mode of its own.
    fn is_radio_keyboard(&self) -> bool {
        self.target > 0 && self.model.is_keyboard()
    }
}

fn list() -> Result<HidList, Error> {
    Ok(HidList::of([listing::Wanted::vendor(VENDOR)])?)
}

/// What is plugged in, and what its receiver knows, one endpoint at a time: a device behind a
/// receiver, or why it could not be asked.
fn look_at(endpoint: &BragiEndpoint, list: &HidList) -> Result<Vec<Found>, hidpp::Error> {
    let Some(receiver) = endpoint.receiver else {
        let serial = list
            .collections()
            .find(|info| info.path == endpoint.path)
            .and_then(|info| info.serial.clone())
            .unwrap_or_else(|| endpoint.instance.clone());
        return Ok((endpoint.model.into_iter())
            .map(|model| Found {
                endpoint: endpoint.clone(),
                model,
                dialect: model.dialect,
                target: 0,
                serial: serial.clone(),
            })
            .collect());
    };
    let mut asked = Bragi::connect(endpoint.open()?, receiver.dialects.0, 0)?;
    Ok(asked
        .paired(receiver.short)?
        .into_iter()
        .filter_map(|paired| {
            let Some(model) = bragi::model(paired.product_id) else {
                let what = format!("{VENDOR:04X}:{:04X} behind it: not known here", paired.product_id);
                say_once(&endpoint.path, &called(endpoint), &what);
                return None;
            };
            let serial = if paired.serial.is_empty() {
                format!("{}|{}", endpoint.instance, paired.target)
            } else {
                paired.serial
            };
            Some(Found {
                endpoint: endpoint.clone(),
                model,
                dialect: receiver.dialects.1,
                target: paired.target,
                serial,
            })
        })
        .collect())
}

/// For the log.
fn called(endpoint: &BragiEndpoint) -> String {
    format!("Corsair ({VENDOR:04X}:{:04X})", endpoint.product_id)
}

/// The endpoints, receivers first: the same device by its cable, read last, takes its place.
fn endpoints(list: &HidList) -> Vec<BragiEndpoint> {
    let mut endpoints = bragi::find_endpoints(list);
    endpoints.sort_by_key(|endpoint| endpoint.receiver.is_none());
    endpoints
}

pub(crate) fn scan(wanted: &AllWanted, scan: &mut Scan) -> Result<(), Error> {
    let list = list()?;
    for endpoint in endpoints(&list) {
        let who = called(&endpoint);
        match look_at(&endpoint, &list) {
            Ok(found) => {
                for found in found {
                    let read = found
                        .connect()
                        .and_then(|mut open| read_device(&mut open, &found, wanted));
                    match read {
                        Ok(device) => scan.devices.push(device),
                        Err(error) => scan.unread.push(format!("{who} {}: {error}", found.model.name)),
                    }
                }
            }
            Err(error) => scan.unread.push(format!("{who}: {error}")),
        }
        scan.endpoints.push(endpoint.path);
    }
    let base = rigsapp_core::device_db::DeviceDb::builtin()?;
    let others = rigsapp_hid::small_makers::find_endpoints(&list);
    for (product_id, name) in bragi::unknown(&list) {
        if others.iter().any(|other| other.product_id == product_id) {
            continue;
        }
        if base.find(VENDOR, product_id).is_none() {
            scan.unread.push(format!(
                "Corsair {name} ({VENDOR:04X}:{product_id:04X}): not a device Rigsapp knows"
            ));
        }
    }
    Ok(())
}

pub(crate) fn read_at(place: &Place, wanted: &AllWanted) -> Result<Option<Device>, Error> {
    let Some(found) = found_at(place)? else {
        return Ok(None);
    };
    match found.connect() {
        Ok(mut open) => Ok(Some(read_device(&mut open, &found, wanted)?)),
        Err(error) if bragi::is_silence(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Changes a setting now, so that the device says whether it takes it; its driver gives it again
/// when needed.
pub(crate) fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    let option = device.options.iter().find(|option| option.id == id);
    let option = option.ok_or_else(|| format!("the {} has no \"{id}\"", device.name))?;
    let (mut open, found) = open_same(device)?;
    open.drive(found.is_radio_keyboard())?;
    let option = open.set_option(found.model, option, value)?;
    let mut all = device.options.clone();
    if let Some(shown) = all.iter_mut().find(|shown| shown.id == id) {
        *shown = option.clone();
    }
    Ok(Changed {
        option,
        all: Some(all),
        device: None,
    })
}

/// The depths of all the keys once `wanted` are changed, or when each has its own again
/// (`None`): the keyboard's driver tells them all together.
pub fn set_depths(device: &Device, wanted: Option<&[KeyDepth]>) -> Result<Vec<KeyDepth>, Error> {
    let Some(wanted) = wanted else {
        let model = bragi::models::MODELS.iter().find(|model| model.name == device.name);
        return Ok(model.map(keys::depths).unwrap_or_default());
    };
    if !wanted.iter().all(keys::is_depth) {
        return Err("the keys do not go there".into());
    }
    let mut depths = device.depths.clone();
    change_depths(&mut depths, wanted);
    Ok(depths)
}

fn change_depths(depths: &mut [KeyDepth], wanted: &[KeyDepth]) {
    for depth in depths {
        if let Some(new) = wanted.iter().find(|new| new.key == depth.key) {
            *depth = *new;
        }
    }
}

/// The battery of each device that has one, and answers or did.
pub(crate) fn batteries() -> Vec<Sample> {
    let Ok(list) = list() else {
        return Vec::new();
    };
    let found = endpoints(&list)
        .into_iter()
        .filter_map(|endpoint| {
            let place = format!("{}#devices", endpoint.path);
            let who = called(&endpoint);
            match ask(&place, &who, bragi::is_silence, || look_at(&endpoint, &list).map(Some))? {
                Answer::Told(found) => Some(found),
                Answer::Silent => None,
            }
        })
        .flatten();
    found
        .filter(|found| found.model.has(Feature::Battery))
        .filter_map(|found| {
            let sample = |status, connected| Sample {
                key: found.key(),
                name: format!("Corsair {}", found.model.name),
                status,
                via: Via::Corsair { kind: found.model.kind },
                connected,
                product_id: None,
            };
            let place = format!("{}#{}", found.endpoint.path, found.target);
            let who = format!("{} {}", called(&found.endpoint), found.model.name);
            let read = || found.connect()?.battery();
            Some(match ask(&place, &who, bragi::is_silence, read)? {
                Answer::Told(status) => sample(Some(status), true),
                Answer::Silent => sample(None, false),
            })
        })
        .collect()
}

fn found_at(place: &Place) -> Result<Option<Found>, Error> {
    let wanted = listing::Wanted::at_path(&place.endpoint).unwrap_or(listing::Wanted::vendor(VENDOR));
    let list = HidList::of([wanted])?;
    let endpoint = bragi::find_endpoints(&list)
        .into_iter()
        .find(|endpoint| endpoint.path == place.endpoint)
        .ok_or("the device is no longer plugged in")?;
    let target = place.device_index - INDEX;
    match look_at(&endpoint, &list) {
        Ok(found) => Ok(found.into_iter().find(|found| found.target == target)),
        Err(error) if bragi::is_silence(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Opens `device`, unless another one took its place.
fn open_same(device: &Device) -> Result<(Bragi<HidTransport>, Found), Error> {
    let found = found_at(&device.place)?.ok_or_else(|| asleep(device))?;
    if found.key() != device.key {
        return Err(another(device).into());
    }
    match found.connect() {
        Ok(open) => Ok((open, found)),
        Err(error) if bragi::is_silence(&error) => Err(asleep(device).into()),
        Err(error) => Err(error.into()),
    }
}

/// The device as it is, with what the user chose: its driver sees to it.
fn read_device<T: Transport>(open: &mut Bragi<T>, found: &Found, wanted: &AllWanted) -> Result<Device, hidpp::Error> {
    let model = found.model;
    let options = open.read_options(model)?;
    // One of before says nothing of itself.
    let guessed = (options.iter())
        .filter(|option| model.dialect.is_early() && !bragi::is_kept_by_rigsapp(&option.id))
        .map(|option| option.id.clone())
        .collect();
    let mut device = Device {
        key: found.key(),
        maker: Maker::Corsair,
        name: model.name.to_owned(),
        kind: Some(model.kind),
        base: None,
        place: found.place(),
        options,
        controls: keys::controls(model).into_iter().map(control).collect(),
        thumb_wheel_notch: None,
        game_keys: GameKeys::default(),
        live: None,
        lights: lights::lights(model),
        light: None,
        events: Events::default(),
        remappable: Vec::new(),
        jobs: Vec::new(),
        takes_keys: true,
        can: Vec::new(),
        depths: keys::depths(model),
        travel: if model.has(Feature::Depth) { keys::TRAVEL } else { 0 },
        guessed,
        read_only: false,
        refused: Vec::new(),
    };
    if let Some(wanted) = wanted.get(&device.key) {
        show_wanted(&mut device.options, wanted);
        change_depths(&mut device.depths, &wanted.depths);
    }
    Ok(device)
}

fn control(id: u16) -> Control {
    Control {
        id,
        task: 0,
        mapped_to: id,
        targets: Vec::new(),
        divertable: true,
        gestures: false,
        diverted: false,
    }
}

fn show_wanted(options: &mut [DeviceOption], wanted: &Wanted) {
    for option in options {
        let chosen = wanted.options.iter().find(|(id, _)| *id == option.id);
        if let Some(&(_, value)) = chosen
            && option.accepts(value)
        {
            option.value = value;
        }
    }
}

/// Whether the user chose anything: only then is the device driven.
fn is_driven(wanted: &Wanted) -> bool {
    !(wanted.options.is_empty() && wanted.controls.is_empty() && wanted.light.is_none() && wanted.depths.is_empty())
}

/// Whether this one has a wheel or a button for the DPI, which Rigsapp then has to change.
fn has_dpi(model: &Model) -> bool {
    matches!(model.parts, Parts::Mouse { dpi, .. } if dpi.1 > 0)
}

#[cfg(test)]
mod tests;
