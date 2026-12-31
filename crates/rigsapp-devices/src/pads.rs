//! What Sony's controllers take from the PC and forget when they are turned off: lights,
//! strength of the vibration, triggers of a DualSense ([`rigsapp_hid::controllers::sony`]). Given
//! and changed as Logitech's devices are ([`crate::logitech`]), and given back when the
//! controller comes back.
//!
//! What a controller keeps itself, a DualSense Edge's profiles included, is with the small makers'
//! mice ([`crate::small_makers`]).
//!
//! Written from documentation, and tried on simulated controllers only.

use rigsapp_hid::Transport;
use rigsapp_hid::controllers::sony::{self, Model, SonyPad};
use rigsapp_hid::listing::{self, Collection, HidList};
use rigsapp_hid::logitech_hidpp20::options::OptionValue;
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DeviceType, GameKeys};

use crate::Error;
use crate::inventory::instance;
use crate::logitech::{AllWanted, Changed, Device, Events, Maker, PAD_INDEX, Place, Scan, Wanted, another};

/// The start of the keys of these controllers.
const BUS: &str = "playstation";

/// Whether one of these controllers may have this USB vendor.
pub fn is_vendor(vendor_id: u16) -> bool {
    vendor_id == sony::SONY
}

fn collections(wanted: listing::Wanted) -> Result<Vec<(Collection, Model)>, Error> {
    let list = HidList::of([wanted])?;
    let pads = list.collections().filter_map(|info| {
        let model = Model::of(info.vendor_id, info.product_id)?;
        ((info.usage_page, info.usage) == (1, 5)).then(|| (info.clone(), model))
    });
    Ok(pads.collect())
}

fn key_of(info: &Collection, model: Model) -> String {
    instance(BUS, &format!("{}|{}", model.name(), info.instance()))
}

pub(crate) fn scan(wanted: &AllWanted, scan: &mut Scan) -> Result<(), Error> {
    for (info, model) in collections(listing::Wanted::vendor(sony::SONY))? {
        match sony::open(&info).and_then(|mut pad| read(&mut pad, &info, model, wanted)) {
            Ok(device) => scan.devices.push(device),
            Err(error) => scan.unread.push(format!(
                "{} ({:04X}:{:04X}): {error}",
                model.name(),
                info.vendor_id,
                info.product_id
            )),
        }
        scan.endpoints.push(info.path);
    }
    Ok(())
}

fn at(place: &Place) -> Result<(Collection, Model), Error> {
    let wanted = listing::Wanted::at_path(&place.endpoint).unwrap_or(listing::Wanted::vendor(sony::SONY));
    collections(wanted)?
        .into_iter()
        .find(|(info, _)| info.path == place.endpoint)
        .ok_or_else(|| "the controller is no longer plugged in".into())
}

pub(crate) fn read_at(place: &Place, wanted: &AllWanted) -> Result<Option<Device>, Error> {
    let (info, model) = at(place)?;
    Ok(Some(read(&mut sony::open(&info)?, &info, model, wanted)?))
}

pub(crate) fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    let (info, model) = at(&device.place)?;
    if key_of(&info, model) != device.key {
        return Err(another(device).into());
    }
    change(&mut sony::open(&info)?, device, id, value)
}

fn change<T: Transport>(pad: &mut SonyPad<T>, device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    // It does not tell what it was given.
    pad.recall(device.options.iter().map(|option| (option.id.as_str(), option.value)));
    Ok(Changed {
        option: pad.set_option(id, value)?,
        all: Some(pad.options()),
        device: None,
    })
}

fn read<T: Transport>(
    pad: &mut SonyPad<T>,
    info: &Collection,
    model: Model,
    wanted: &AllWanted,
) -> Result<Device, hidpp::Error> {
    let key = key_of(info, model);
    let chosen: &[(String, OptionValue)] = wanted.get(&key).map_or(&[], |wanted: &Wanted| &wanted.options);
    let mut refused = Vec::new();
    // The effect of a trigger decides on what else it takes.
    let in_order = |is_effect: bool| {
        let ends = move |id: &str| id.ends_with("-trigger-effect");
        let chosen = chosen.iter().filter(move |(id, _)| ends(id) == is_effect);
        chosen.map(|(id, value)| (id.as_str(), *value))
    };
    if let Err(error) = pad.give(in_order(true).chain(in_order(false))) {
        refused.push(error.to_string());
    }
    let options = pad.options();
    Ok(Device {
        key,
        maker: Maker::PlayStation,
        name: model.name().to_owned(),
        kind: Some(DeviceType::Gamepad),
        base: None,
        place: Place {
            endpoint: info.path.clone(),
            device_index: PAD_INDEX,
        },
        guessed: options.iter().map(|option| option.id.clone()).collect(),
        read_only: false,
        options,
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
        refused,
    })
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::Answering;

    use super::*;

    #[test]
    fn what_the_user_chose_comes_back_and_stays() {
        let info = Collection::sample((sony::SONY, 0x0CE6), (1, 5), 3, "DualSense", "path");
        let fake = Answering::new(Vec::new(), |sent: &mut Vec<Vec<u8>>, report: &[u8]| {
            sent.push(report.to_vec());
            None
        });
        let new = || SonyPad::new(fake.clone(), Model::DualSense, false);
        let device = read(&mut new(), &info, Model::DualSense, &AllWanted::new()).unwrap();
        assert!(fake.state().is_empty(), "nothing chosen, nothing sent");
        assert_eq!(device.guessed.len(), device.options.len());

        let changed = change(&mut new(), &device, "right-trigger-effect", 1.into()).unwrap();
        let all = changed.all.unwrap();
        assert!(all.iter().any(|option| option.id == "right-trigger-effect-force"));

        // In the order of the user's file.
        let options = [
            ("right-trigger-effect", 1),
            ("right-trigger-effect-force", 7),
            ("vibration-strength", 3),
        ];
        let wanted = Wanted {
            options: options.map(|(id, value)| (id.to_owned(), value.into())).to_vec(),
            ..Wanted::default()
        };
        let wanted = AllWanted::from([(device.key.clone(), wanted)]);
        let device = read(&mut new(), &info, Model::DualSense, &wanted).unwrap();
        for (id, value) in options {
            let option = device.options.iter().find(|option| option.id == id).unwrap();
            assert_eq!(option.value, value.into());
        }
        assert_eq!(fake.state().len(), 2);
    }
}
