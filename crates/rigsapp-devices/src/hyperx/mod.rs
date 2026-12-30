//! The wireless headsets of HyperX, its first Pulsefire Haste mice, and the lights of its keyboards
//! and microphones, given and changed as Logitech's are ([`crate::logitech`]). The Cloud Alpha
//! Wireless has a page of its own ([`crate::headset`]); the Pulsefire Haste 2 keep their settings
//! themselves ([`crate::small_makers`]).
//!
//! What the user chose is given back when a device comes back. A light is drawn picture after
//! picture by [`Painters`], while the service runs.
//!
//! Written from documentation, and tried on simulated devices only.

mod painters;

use rigsapp_hid::Transport;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::hyperx_haste::{self as haste, Haste, HasteEndpoint};
use rigsapp_hid::hyperx_headsets::{self as headsets, Cloud, CloudEndpoint};
use rigsapp_hid::hyperx_lights::{self as lights, LampsEndpoint, models};
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionValue};
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DeviceType, GameKeys};

use crate::Error;
use crate::battery::ask::{Answer, ask};
use crate::battery::{Sample, Via};
use crate::inventory::instance;
use crate::logitech::{AllWanted, Changed, Device, Events, HYPERX_INDEX, Maker, Place, Scan, Wanted, another, asleep};
pub use painters::Painters;

/// The start of the battery keys of these devices.
pub(crate) const BUS: &str = "hyperx";
/// HyperX belonged to Kingston, then to HP.
/// HyperX before HP bought it.
pub const KINGSTON: u16 = models::KINGSTON;
pub const VENDORS: [u16; 2] = [KINGSTON, models::HP];
pub(crate) const VENDOR: u16 = models::HP;

enum Endpoint {
    Headset(CloudEndpoint),
    /// With the collection that takes its light, for those whose light is documented.
    Mouse(HasteEndpoint, Option<LampsEndpoint>),
    Lamps(LampsEndpoint),
}

fn endpoints(list: &HidList) -> Vec<Endpoint> {
    let mut lit = lights::find_endpoints(list);
    let mut found: Vec<Endpoint> = headsets::find_endpoints(list)
        .into_iter()
        .map(Endpoint::Headset)
        .collect();
    for mouse in haste::find_endpoints(list) {
        let light = lit.iter().position(|lamps| lamps.instance == mouse.instance);
        found.push(Endpoint::Mouse(mouse, light.map(|at| lit.remove(at))));
    }
    // A mouse is known by its settings.
    lit.retain(|lamps| lamps.model.kind != DeviceType::Mouse);
    found.extend(lit.into_iter().map(Endpoint::Lamps));
    found
}

impl Endpoint {
    fn path(&self) -> &str {
        match self {
            Self::Headset(headset) => headset.path(),
            Self::Mouse(mouse, _) => &mouse.path,
            Self::Lamps(lamps) => &lamps.path,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Headset(headset) => headset.model.name,
            Self::Mouse(mouse, _) => mouse.model.name,
            Self::Lamps(lamps) => lamps.model.name,
        }
    }

    /// For the log.
    fn called(&self) -> String {
        let (vendor, product) = match self {
            Self::Headset(headset) => (headset.vendor_id, headset.product_id),
            Self::Mouse(mouse, _) => (mouse.vendor_id, mouse.product_id),
            Self::Lamps(lamps) => (lamps.vendor_id, lamps.product_id),
        };
        format!("HyperX {} ({vendor:04X}:{product:04X})", self.name())
    }

    fn kind(&self) -> DeviceType {
        match self {
            Self::Headset(_) => DeviceType::Headset,
            Self::Mouse(..) => DeviceType::Mouse,
            Self::Lamps(lamps) => lamps.model.kind,
        }
    }

    /// Nothing tells two wireless mice of one model apart: by its receiver or by its cable, it is
    /// the same one.
    fn key(&self) -> String {
        let instance_of = |known: &str| instance(BUS, &format!("{}|{known}", self.name()));
        match self {
            Self::Headset(headset) => instance_of(&headset.instance),
            Self::Mouse(mouse, _) if mouse.model.has_battery => instance(BUS, self.name()),
            Self::Mouse(mouse, _) => instance_of(&mouse.instance),
            Self::Lamps(lamps) => instance_of(&lamps.instance),
        }
    }

    fn lamps(self) -> Option<LampsEndpoint> {
        match self {
            Self::Headset(_) => None,
            Self::Mouse(_, lamps) => lamps,
            Self::Lamps(lamps) => Some(lamps),
        }
    }

    fn device(&self) -> Device {
        let model = match self {
            Self::Headset(_) => None,
            Self::Mouse(_, lamps) => lamps.as_ref().map(|lamps| lamps.model),
            Self::Lamps(lamps) => Some(lamps.model),
        };
        Device {
            key: self.key(),
            maker: Maker::HyperX,
            name: self.name().to_owned(),
            kind: Some(self.kind()),
            base: None,
            place: Place {
                endpoint: self.path().to_owned(),
                device_index: HYPERX_INDEX,
            },
            options: Vec::new(),
            controls: Vec::new(),
            thumb_wheel_notch: None,
            game_keys: GameKeys::default(),
            lights: model.and_then(lights::lights),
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
        }
    }

    fn read(&self, wanted: &AllWanted) -> Result<Device, hidpp::Error> {
        let mut device = self.device();
        let wanted = wanted.get(&device.key);
        match self {
            Self::Headset(endpoint) => read_headset(&mut endpoint.connect()?, &mut device, wanted)?,
            Self::Mouse(endpoint, _) => read_mouse(&mut endpoint.connect()?, &mut device, wanted)?,
            // It says nothing, and its light is a painter's work.
            Self::Lamps(_) => {}
        }
        Ok(device)
    }
}

/// A headset or a mouse that is switched off or away.
fn is_silence(error: &hidpp::Error) -> bool {
    headsets::is_silence(error) || haste::is_silence(error)
}

fn list() -> Result<HidList, Error> {
    Ok(HidList::of(VENDORS.map(listing::Wanted::vendor))?)
}

pub(crate) fn scan(wanted: &AllWanted, scan: &mut Scan) -> Result<(), Error> {
    for endpoint in endpoints(&list()?) {
        match endpoint.read(wanted) {
            Ok(device) => {
                // The same wireless mouse by its receiver, then by its cable.
                scan.devices.retain(|known| known.key != device.key);
                scan.devices.push(device);
            }
            Err(error) => scan.unread.push(format!("{}: {error}", endpoint.called())),
        }
        scan.endpoints.push(endpoint.path().to_owned());
    }
    Ok(())
}

fn at(place: &Place) -> Result<Endpoint, Error> {
    let list = match listing::Wanted::at_path(&place.endpoint) {
        Some(wanted) => HidList::of([wanted])?,
        None => list()?,
    };
    endpoints(&list)
        .into_iter()
        .find(|endpoint| endpoint.path() == place.endpoint)
        .ok_or_else(|| "the device is no longer plugged in".into())
}

pub(crate) fn read_at(place: &Place, wanted: &AllWanted) -> Result<Option<Device>, Error> {
    match at(place)?.read(wanted) {
        Ok(device) => Ok(Some(device)),
        Err(error) if is_silence(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    let endpoint = at(&device.place)?;
    if endpoint.key() != device.key {
        return Err(another(device).into());
    }
    let changed = match &endpoint {
        Endpoint::Headset(endpoint) => endpoint
            .connect()
            .and_then(|mut headset| headset.set_option(id, value))
            .map(|option| (option, None)),
        Endpoint::Mouse(endpoint, _) => endpoint
            .connect()
            .and_then(|mut mouse| changed_together(&mut mouse, id, value))
            .map(|(option, all)| (option, Some(all))),
        Endpoint::Lamps(_) => return Err("this device has no such setting".into()),
    };
    match changed {
        Ok((option, all)) => Ok(Changed {
            option,
            all,
            device: None,
        }),
        Err(error) if is_silence(&error) => Err(asleep(device).into()),
        Err(error) => Err(error.into()),
    }
}

fn changed_together<T: Transport>(
    mouse: &mut Haste<T>,
    id: &str,
    value: OptionValue,
) -> Result<(DeviceOption, Vec<DeviceOption>), hidpp::Error> {
    let all = mouse.set_option(id, value)?;
    let option = all.iter().find(|option| option.id == id).cloned();
    Ok((option.ok_or(hidpp::Error::Malformed("this setting is gone"))?, all))
}

/// Whether what the user chose has to be given: the device says otherwise, or says nothing.
fn is_to_give(device: &Device, id: &str, value: OptionValue) -> bool {
    let option = device.options.iter().find(|option| option.id == id);
    option.is_some_and(|option| {
        option.is_remembered() && (option.value != value || device.guessed.iter().any(|guessed| guessed == id))
    })
}

fn chosen(wanted: Option<&Wanted>) -> &[(String, OptionValue)] {
    wanted.map_or(&[], |wanted| &wanted.options)
}

fn read_headset<T: Transport>(
    headset: &mut Cloud<T>,
    device: &mut Device,
    wanted: Option<&Wanted>,
) -> Result<(), hidpp::Error> {
    let (options, untold) = headset.read_options()?;
    device.options = options;
    device.guessed = untold.into_iter().map(str::to_owned).collect();
    for (id, value) in chosen(wanted) {
        if !is_to_give(device, id, *value) {
            continue;
        }
        match headset.set_option(id, *value) {
            Ok(now) => device
                .options
                .iter_mut()
                .filter(|option| option.id == *id)
                .for_each(|option| {
                    *option = now.clone();
                }),
            Err(error) => device.refused.push(format!("{id}: {error}")),
        }
    }
    Ok(())
}

fn read_mouse<T: Transport>(
    mouse: &mut Haste<T>,
    device: &mut Device,
    wanted: Option<&Wanted>,
) -> Result<(), hidpp::Error> {
    let (options, untold) = mouse.read_options()?;
    device.options = options;
    device.guessed = untold.into_iter().map(str::to_owned).collect();
    let mut chosen: Vec<_> = chosen(wanted).iter().collect();
    // How many DPI steps there are decides on what the others take.
    chosen.sort_by_key(|(id, _)| id != "dpi-steps");
    for (id, value) in chosen {
        if !is_to_give(device, id, *value) {
            continue;
        }
        match mouse.set_option(id, *value) {
            Ok(all) => device.options = all,
            Err(error) => device.refused.push(format!("{id}: {error}")),
        }
    }
    Ok(())
}

/// The battery of each device that has one, and answers or did. The Cloud III Wireless has a reader
/// of its own ([`crate::battery`]).
pub(crate) fn batteries() -> Vec<Sample> {
    let Ok(list) = list() else {
        return Vec::new();
    };
    let mut samples: Vec<Sample> = Vec::new();
    for endpoint in endpoints(&list) {
        let has_battery = match &endpoint {
            Endpoint::Headset(headset) => !headset.model.has_own_battery_reader,
            Endpoint::Mouse(mouse, _) => mouse.model.has_battery,
            Endpoint::Lamps(_) => false,
        };
        if !has_battery {
            continue;
        }
        let read = || match &endpoint {
            Endpoint::Headset(headset) => headset.connect()?.battery().map(Some),
            Endpoint::Mouse(mouse, _) => mouse.connect()?.battery().map(Some),
            Endpoint::Lamps(_) => Ok(None),
        };
        let (status, connected) = match ask(endpoint.path(), &endpoint.called(), is_silence, read) {
            Some(Answer::Told(status)) => (Some(status), true),
            Some(Answer::Silent) => (None, false),
            None => continue,
        };
        let key = endpoint.key();
        match samples.iter_mut().find(|known| known.key == key) {
            Some(known) if connected => (known.status, known.connected) = (status, true),
            Some(_) => {}
            None => samples.push(Sample {
                key,
                name: format!("HyperX {}", endpoint.name()),
                status,
                via: Via::HyperX { kind: endpoint.kind() },
                connected,
                product_id: None,
            }),
        }
    }
    samples
}

/// The model behind these USB numbers, for a device that is only listed.
pub(crate) fn model(vendor: u16, product: u16) -> Option<(&'static str, DeviceType)> {
    if let Some(model) = headsets::models::of(vendor, product) {
        return Some((model.name, DeviceType::Headset));
    }
    if let Some((model, _)) = haste::of(vendor, product) {
        return Some((model.name, DeviceType::Mouse));
    }
    models::of(vendor, product).map(|model| (model.name, model.kind))
}

/// Opens what takes the pictures of the device at `place`.
fn open_lamps(place: &Place) -> Result<lights::Painter<HidTransport>, String> {
    let endpoint = at(place).map_err(|error| error.to_string())?;
    let lamps = endpoint.lamps().ok_or("it has no light")?;
    lamps.open().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rigsapp_hid::fake::{SimulatedCloud, SimulatedHaste};
    use rigsapp_hid::listing::Collection;

    use super::*;

    const HASTE: (u16, u16) = (0x03F0, 0x0F8F);
    const HASTE_RADIO: (u16, u16) = (0x03F0, 0x028E);
    const HASTE_CABLE: (u16, u16) = (0x03F0, 0x048E);
    const CLOUD_2: (u16, u16) = (0x03F0, 0x018B);

    /// Ids, page and usage, interface, USB device.
    type Listed = ((u16, u16), (u16, u16), i32, &'static str);

    fn listed(collections: &[Listed]) -> Vec<Endpoint> {
        let collections = collections
            .iter()
            .enumerate()
            .map(|(at, &(ids, usages, interface, device))| {
                Collection::sample(ids, usages, interface, device, &format!("path {at}"))
            })
            .collect();
        endpoints(&HidList::sample(collections))
    }

    fn wanted(options: &[(&str, i32)]) -> Wanted {
        let options = options.iter().map(|(id, value)| ((*id).to_owned(), (*value).into()));
        Wanted {
            options: options.collect(),
            ..Wanted::default()
        }
    }

    fn value(device: &Device, id: &str) -> Option<i32> {
        device.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn a_mouse_and_its_light_are_one_device() {
        let found = listed(&[
            (HASTE, (0xFF90, 1), 3, "one"),
            (HASTE, (0xFF00, 1), 1, "one"),
            ((0x0951, 0x16E5), (0xFF90, 1), 3, "two"),
        ]);
        let devices: Vec<Device> = found.iter().map(Endpoint::device).collect();
        let names: Vec<&str> = devices.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["Pulsefire Haste", "Alloy Origins"]);
        assert_eq!(devices[0].place.endpoint, "path 1");
        assert_eq!(devices[0].lights.as_ref().unwrap().keys.len(), 1);
        assert_eq!(devices[1].kind, Some(DeviceType::Keyboard));
    }

    #[test]
    fn a_wireless_mouse_is_the_same_by_its_cable() {
        let found = listed(&[
            (HASTE_RADIO, (0xFF00, 1), 1, "one"),
            (HASTE_CABLE, (0xFF00, 1), 1, "two"),
        ]);
        assert_eq!(found[0].key(), found[1].key());
        let wired = listed(&[(HASTE, (0xFF00, 1), 1, "one"), (HASTE, (0xFF00, 1), 1, "two")]);
        assert_ne!(wired[0].key(), wired[1].key());
    }

    #[test]
    fn a_mouse_that_comes_back_gets_its_settings_again() {
        let fake = SimulatedHaste::new_mouse();
        let mut mouse = Haste::new(fake.clone(), false).unwrap().without_pauses();
        let mut device = listed(&[(HASTE, (0xFF00, 1), 1, "one")])[0].device();
        // The third step exists only once there are four again.
        let wanted = wanted(&[
            ("dpi-active", 4),
            ("dpi-step-4", 6400),
            ("dpi-steps", 4),
            ("report-rate", 1000),
        ]);
        read_mouse(&mut mouse, &mut device, Some(&wanted)).unwrap();
        assert_eq!(device.refused, [""; 0]);
        assert_eq!(
            (value(&device, "dpi-active"), value(&device, "dpi-step-4")),
            (Some(4), Some(6400))
        );
        // It is not told: 1000 Hz is sent all the same.
        assert_eq!(fake.state().rate, Some(3));
    }

    #[test]
    fn a_headset_gets_back_what_differs_but_never_a_mute() {
        let model = headsets::models::MODELS
            .iter()
            .find(|model| model.has_own_battery_reader)
            .unwrap();
        let fake = SimulatedCloud::cloud_3();
        let mut headset = Cloud::with_pause(fake.clone(), model, Duration::ZERO);
        let mut device = listed(&[(CLOUD_2, (0xFF00, 1), 0, "one")])
            .first()
            .map_or_else(|| panic!("the Cloud II Wireless is known"), Endpoint::device);
        let wanted = wanted(&[("auto-off", 30), ("microphone-muted", 1)]);
        read_headset(&mut headset, &mut device, Some(&wanted)).unwrap();
        assert_eq!(value(&device, "auto-off"), Some(30));
        assert_eq!(value(&device, "microphone-muted"), Some(0));
        assert_eq!(fake.state().told.len(), 1);
    }
}
