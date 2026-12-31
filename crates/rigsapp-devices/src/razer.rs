//! Razer's devices, given and changed as Logitech's are ([`crate::logitech`]).
//!
//! Everything goes to a device's working memory: it forgets it when it is turned off, and what
//! the user chose is given back when it comes back. Meanwhile the device does it alone, buttons
//! included: nothing is given back when the service stops.
//!
//! Written from documentation, and tried on simulated devices only.

use rigsapp_hid::Transport;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionValue};
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DeviceType, GameKeys, Light};
pub use rigsapp_hid::razer::buttons::{BUTTONS, HYPERSHIFT, KEYS};
use rigsapp_hid::razer::headset::BlackShark;
use rigsapp_hid::razer::{self, Kind, Razer, RazerEndpoint};
pub use rigsapp_hid::razer::{KeyDepth, Remap, Special, VENDOR_ID as VENDOR};

use crate::Error;
use crate::battery::ask::{Answer, ask};
use crate::battery::{Sample, Via};
use crate::inventory::instance;
use crate::logitech::{
    AllWanted, Changed, Device, Events, Maker, Place, RAZER_INDEX, Scan, Wanted, another, asleep, give_options,
};

/// The start of the battery keys of these devices.
pub(crate) const BUS: &str = "razer";

/// The DPI while the sniper button is held.
pub const SNIPER_DPI: u16 = 400;

pub(crate) enum Open<T: Transport> {
    Device(Razer<T>),
    BlackShark(BlackShark<T>),
}

impl<T: Transport> Open<T> {
    fn connect(transport: T, kind: Kind) -> Result<Self, hidpp::Error> {
        Ok(match kind {
            Kind::Device(model) => Self::Device(Razer::connect(transport, model)?),
            Kind::BlackShark => {
                let mut headset = BlackShark::new(transport);
                // Its dongle answers for it.
                if !headset.is_on()? {
                    return Err(hidpp::Error::Timeout {
                        feature_index: 0,
                        function: 0,
                    });
                }
                Self::BlackShark(headset)
            }
        })
    }

    fn key(&mut self, endpoint: &RazerEndpoint) -> String {
        let serial = match self {
            Self::Device(device) => device.serial().ok().flatten(),
            Self::BlackShark(headset) => headset.serial().ok(),
        };
        let who = serial.filter(|serial| !serial.is_empty());
        let who = who.unwrap_or_else(|| endpoint.instance.clone());
        instance(BUS, &format!("{}|{who}", endpoint.kind.name()))
    }

    fn set_option(&mut self, option: &DeviceOption, value: OptionValue) -> Result<DeviceOption, hidpp::Error> {
        match self {
            Self::Device(device) => device.set_option(option, value),
            Self::BlackShark(headset) => headset.set_option(option, value),
        }
    }

    fn options(&mut self) -> Result<Vec<DeviceOption>, hidpp::Error> {
        match self {
            Self::Device(device) => device.read_options(),
            Self::BlackShark(headset) => headset.read_options(),
        }
    }

    pub(crate) fn device(&mut self) -> Result<&mut Razer<T>, Error> {
        match self {
            Self::Device(device) => Ok(device),
            Self::BlackShark(_) => Err("a headset has none of this".into()),
        }
    }
}

fn list() -> Result<HidList, Error> {
    Ok(HidList::of([listing::Wanted::vendor(VENDOR)])?)
}

/// Opens the collection of `endpoints`, all of one device, that answers.
fn connect(endpoints: &[RazerEndpoint]) -> Result<(Open<HidTransport>, &RazerEndpoint), hidpp::Error> {
    first_that_answers(endpoints, |endpoint| Open::connect(endpoint.open()?, endpoint.kind))
}

/// When none does, a silence tells more than the collections that are not the right one: the
/// device is asleep.
fn first_that_answers<O>(
    endpoints: &[RazerEndpoint],
    mut open: impl FnMut(&RazerEndpoint) -> Result<O, hidpp::Error>,
) -> Result<(O, &RazerEndpoint), hidpp::Error> {
    let mut why = None;
    for endpoint in endpoints {
        match open(endpoint) {
            Ok(open) => return Ok((open, endpoint)),
            Err(error) if why.is_none() || razer::is_silence(&error) => why = Some(error),
            Err(_) => {}
        }
    }
    Err(why.unwrap_or_else(|| hidpp::Error::Refused("it has no collection to talk to".to_owned())))
}

/// The devices of `list`, those behind a receiver first: the same one by its cable, read last,
/// takes its place.
fn by_device(list: &HidList) -> Vec<Vec<RazerEndpoint>> {
    let mut devices: Vec<Vec<RazerEndpoint>> = Vec::new();
    for endpoint in razer::find_endpoints(list) {
        match devices.last_mut() {
            Some(last) if last[0].instance == endpoint.instance => last.push(endpoint),
            _ => devices.push(vec![endpoint]),
        }
    }
    devices.sort_by_key(|device| !matches!(device[0].kind, Kind::Device(model) if model.is_receiver));
    devices
}

pub(crate) fn scan(wanted: &AllWanted, scan: &mut Scan) -> Result<(), Error> {
    let list = list()?;
    for endpoints in by_device(&list) {
        let read = connect(&endpoints).and_then(|(mut open, endpoint)| read_device(&mut open, endpoint, wanted));
        match read {
            Ok(device) => scan.devices.push(device),
            Err(error) => scan.unread.push(unread(&endpoints[0], &error)),
        }
        scan.endpoints
            .extend(endpoints.into_iter().map(|endpoint| endpoint.path));
    }
    for (product_id, name) in razer::out_of_reach(&list) {
        scan.unread.push(format!(
            "Razer {name} ({VENDOR:04X}:{product_id:04X}): Windows shows no collection where it could listen"
        ));
    }
    Ok(())
}

fn unread(endpoint: &RazerEndpoint, error: &hidpp::Error) -> String {
    format!("{}: {error}", called(endpoint))
}

/// For the log.
fn called(endpoint: &RazerEndpoint) -> String {
    let RazerEndpoint {
        product_id,
        usage_page,
        usage,
        ..
    } = endpoint;
    format!(
        "Razer {} ({VENDOR:04X}:{product_id:04X}, {usage_page:04X}:{usage:04X})",
        endpoint.kind.name()
    )
}

pub(crate) fn read_at(place: &Place, wanted: &AllWanted) -> Result<Option<Device>, Error> {
    let endpoints = [endpoint_at(place)?];
    match connect(&endpoints) {
        Ok((mut open, endpoint)) => Ok(Some(read_device(&mut open, endpoint, wanted)?)),
        Err(error) if razer::is_silence(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    let option = device.options.iter().find(|option| option.id == id);
    let option = option.ok_or_else(|| format!("the {} has no \"{id}\"", device.name))?;
    let mut open = open_same(device)?;
    let option = open.set_option(option, value)?;
    let all = open.options()?;
    Ok(Changed {
        option,
        all: Some(all),
        device: None,
    })
}

pub(crate) fn set_light(device: &Device, light: Option<&Light>) -> Result<(), Error> {
    let mut open = open_same(device)?;
    let razer = open.device()?;
    match light {
        Some(light) => razer.show_light(light)?,
        None => razer.show_own_light()?,
    }
    Ok(())
}

/// Gives a button or a key another job, or its own back.
pub fn remap(device: &Device, control: u16, to: Option<Remap>) -> Result<(), Error> {
    let mut open = open_same(device)?;
    let razer = open.device()?;
    match to {
        Some(to) => razer.remap(control, to)?,
        None => razer.remap_back(control)?,
    }
    Ok(())
}

/// Sets how deep some keys act, or gives them all their own depth back (`None`); returns every
/// key's.
pub fn set_depths(device: &Device, wanted: Option<&[KeyDepth]>) -> Result<Vec<KeyDepth>, Error> {
    let mut open = open_same(device)?;
    let razer = open.device()?;
    Ok(match wanted {
        Some(wanted) => razer.set_depths(wanted)?,
        None => {
            let own = razer.own_depths()?;
            razer.set_depths(&own)?
        }
    })
}

/// The battery of each device that has one, and answers or did.
pub(crate) fn batteries() -> Vec<Sample> {
    let Ok(list) = list() else {
        return Vec::new();
    };
    by_device(&list)
        .iter()
        .filter(|endpoints| match endpoints[0].kind {
            Kind::Device(model) => model.has_battery,
            Kind::BlackShark => true,
        })
        .filter_map(|endpoints| {
            let sample = |status, connected| Sample {
                key: instance(BUS, &endpoints[0].instance),
                name: format!("Razer {}", endpoints[0].kind.name()),
                status,
                via: Via::Razer {
                    headset: endpoints[0].kind == Kind::BlackShark,
                },
                connected,
                product_id: Some(endpoints[0].product_id),
            };
            let who = called(&endpoints[0]);
            let read = || match connect(endpoints)?.0 {
                Open::Device(mut device) => device.battery(),
                Open::BlackShark(mut headset) => headset.battery().map(Some),
            };
            Some(match ask(&endpoints[0].path, &who, razer::is_silence, read)? {
                Answer::Told(status) => sample(Some(status), true),
                Answer::Silent => sample(None, false),
            })
        })
        .collect()
}

fn endpoint_at(place: &Place) -> Result<RazerEndpoint, Error> {
    let wanted = listing::Wanted::at_path(&place.endpoint).unwrap_or(listing::Wanted::vendor(VENDOR));
    razer::find_endpoints(&HidList::of([wanted])?)
        .into_iter()
        .find(|endpoint| endpoint.path == place.endpoint)
        .ok_or_else(|| "the device is no longer plugged in".into())
}

/// Opens `device`, unless another one took its place.
pub(crate) fn open_same(device: &Device) -> Result<Open<HidTransport>, Error> {
    let endpoints = [endpoint_at(&device.place)?];
    match connect(&endpoints) {
        Ok((mut open, endpoint)) => {
            if open.key(endpoint) != device.key {
                return Err(another(device).into());
            }
            Ok(open)
        }
        Err(error) if razer::is_silence(&error) => Err(asleep(device).into()),
        Err(error) => Err(error.into()),
    }
}

/// The device, given what the user chose for it.
fn read_device<T: Transport>(
    open: &mut Open<T>,
    endpoint: &RazerEndpoint,
    wanted: &AllWanted,
) -> Result<Device, hidpp::Error> {
    let mut device = Device {
        key: open.key(endpoint),
        maker: Maker::Razer,
        name: endpoint.kind.name().to_owned(),
        kind: Some(DeviceType::Headset),
        base: None,
        place: Place {
            endpoint: endpoint.path.clone(),
            device_index: RAZER_INDEX,
        },
        options: Vec::new(),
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
    match open {
        Open::Device(razer) => {
            device.kind = Some(razer.model().kind);
            device.options = razer.read_options()?;
            device.lights = razer.lights();
            device.remappable = razer.remappable()?;
            device.depths = razer.depths()?;
            device.travel = razer.model().travel;
        }
        Open::BlackShark(headset) => device.options = headset.read_options()?,
    }
    if let Some(wanted) = wanted.get(&device.key) {
        give(open, &mut device, wanted);
    }
    Ok(device)
}

/// Gives the device what the user chose, where it differs.
fn give<T: Transport>(open: &mut Open<T>, device: &mut Device, wanted: &Wanted) {
    // The number of DPI steps makes their settings, and a step may be the DPI in use; the bands of
    // the equalizer are there once the user's curve is chosen.
    let turn = |id: &str| match id {
        "dpi-steps" | "equalizer-preset" => 0,
        id if id.starts_with("dpi-step-") => 1,
        _ => 2,
    };
    for now in 0..3 {
        let wanted = Wanted {
            options: wanted
                .options
                .iter()
                .filter(|(id, _)| turn(id) == now)
                .cloned()
                .collect(),
            ..Wanted::default()
        };
        let known = device.options.clone();
        let mut asked = false;
        give_options(device, &wanted, |id, value| {
            asked = true;
            let option = known.iter().find(|option| option.id == id);
            open.set_option(option.ok_or(hidpp::Error::Malformed("no such setting"))?, value)
        });
        if asked && let Ok(options) = open.options() {
            device.options = options;
        }
    }
    let Ok(razer) = open.device() else { return };
    for &(control, to) in &wanted.remaps {
        if device.remappable.contains(&control)
            && let Err(error) = razer.remap(control, to)
        {
            device.refused.push(format!("button {control:04X}: {error}"));
        }
    }
    let new: Vec<KeyDepth> = wanted
        .depths
        .iter()
        .filter(|depth| device.depths.iter().any(|now| now.key == depth.key && now != *depth))
        .copied()
        .collect();
    if !new.is_empty() {
        match razer.set_depths(&new) {
            Ok(depths) => device.depths = depths,
            Err(error) => device.refused.push(format!("depth of the keys: {error}")),
        }
    }
    if let Some(light) = &wanted.light
        && let Err(error) = razer.show_light(light)
    {
        device.refused.push(format!("light: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rigsapp_hid::color::Rgb;
    use rigsapp_hid::fake::{SimulatedBlackShark, SimulatedRazer};
    use rigsapp_hid::razer::models;

    use super::*;

    fn endpoint(kind: Kind) -> RazerEndpoint {
        RazerEndpoint {
            kind,
            path: "path".to_owned(),
            usage_page: 0x01,
            usage: 0x02,
            product_id: 0,
            instance: "instance".to_owned(),
        }
    }

    #[test]
    fn a_sleeping_device_is_not_an_error() {
        let model = models::model(0x02A6).unwrap();
        let endpoints = ["other", "right", "keys"].map(|path| RazerEndpoint {
            path: path.to_owned(),
            ..endpoint(Kind::Device(model))
        });
        let silence = || hidpp::Error::Timeout {
            feature_index: 0,
            function: 0,
        };
        let refused = || hidpp::Error::Refused("not this one".to_owned());
        let asleep = first_that_answers::<()>(&endpoints, |endpoint| match endpoint.path.as_str() {
            "right" => Err(silence()),
            _ => Err(refused()),
        });
        assert!(razer::is_silence(&asleep.unwrap_err()));
        let awake = first_that_answers(&endpoints, |endpoint| match endpoint.path.as_str() {
            "right" => Ok(()),
            _ => Err(refused()),
        });
        assert_eq!(awake.unwrap().1.path, "right");
    }

    #[test]
    fn a_device_that_comes_back_gets_everything_again() {
        let model = models::model(0x02A6).unwrap();
        let endpoint = endpoint(Kind::Device(model));
        let start = || Open::Device(Razer::with_wait(SimulatedRazer::new(model), model, Duration::ZERO).unwrap());
        let first = read_device(&mut start(), &endpoint, &AllWanted::new()).unwrap();
        assert_eq!((first.name.as_str(), first.travel), ("Huntsman V3 Pro", 40));
        let key = first.depths[0].key;
        let wanted = Wanted {
            options: vec![("last-key-wins".to_owned(), 1.into()), ("gone".to_owned(), 1.into())],
            remaps: vec![(first.remappable[0], Remap::Nothing), (0x7FFF, Remap::Nothing)],
            depths: vec![KeyDepth {
                key,
                press: 5,
                rapid: 1,
            }],
            light: Some(Light::Reactive {
                colour: Rgb::new(1, 2, 3),
            }),
            ..Wanted::default()
        };
        let mut back = start();
        let all = AllWanted::from([(first.key.clone(), wanted)]);
        let again = read_device(&mut back, &endpoint, &all).unwrap();
        assert_eq!((&again.key, again.refused.len()), (&first.key, 0));
        assert_eq!((again.depths[0].press, again.depths[0].rapid), (5, 1));
        let pair = again.options.iter().find(|option| option.id == "last-key-wins");
        assert_eq!(pair.unwrap().value, 1.into());
        let sent = back.device().unwrap().transport().writes.clone();
        let commands: Vec<(u8, u8)> = sent.iter().map(|&(class, command, _)| (class, command)).collect();
        assert_eq!(commands, [(2, 0x21), (2, 0x0D), (2, 0x19), (2, 0x1A), (0x0F, 2)]);
    }

    #[test]
    fn dpi_steps_come_back_with_their_number() {
        let model = models::model(0x00AA).unwrap();
        let endpoint = endpoint(Kind::Device(model));
        let start = || Open::Device(Razer::with_wait(SimulatedRazer::new(model), model, Duration::ZERO).unwrap());
        let first = read_device(&mut start(), &endpoint, &AllWanted::new()).unwrap();
        let find = |device: &Device, id: &str| {
            let option = device.options.iter().find(|option| option.id == id)?;
            option.value.number()
        };
        let steps = find(&first, "dpi-steps").unwrap();
        let new = if steps == 5 { 4 } else { steps + 1 };
        let last = format!("dpi-step-{new}");
        let options = [(last.as_str(), 2000), ("dpi", 1500), ("dpi-steps", new)];
        let wanted = Wanted {
            options: options.map(|(id, value)| (id.to_owned(), value.into())).to_vec(),
            ..Wanted::default()
        };
        let again = read_device(&mut start(), &endpoint, &AllWanted::from([(first.key, wanted)])).unwrap();
        assert!(again.refused.is_empty(), "{:?}", again.refused);
        assert_eq!(
            options.map(|(id, _)| find(&again, id)),
            [Some(2000), Some(1500), Some(new)]
        );
    }

    #[test]
    fn a_headset_has_settings_only() {
        let mut open = Open::connect(SimulatedBlackShark::new(), Kind::BlackShark).unwrap();
        let device = read_device(&mut open, &endpoint(Kind::BlackShark), &AllWanted::new()).unwrap();
        assert_eq!(device.kind, Some(DeviceType::Headset));
        assert_eq!(device.options.len(), 6);
        assert!(device.lights.is_none() && device.remappable.is_empty());
        let mut off = SimulatedBlackShark::new();
        off.off = true;
        assert!(razer::is_silence(&Open::connect(off, Kind::BlackShark).err().unwrap()));
    }
}
