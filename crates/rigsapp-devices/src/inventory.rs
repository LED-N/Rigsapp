//! Inventory shared by the tray and CLI. Only Windows metadata is read here, except for the
//! devices behind a Logitech receiver, which it is asked for (`paired.rs`). In particular, a
//! vendor name, HID usage or a receiver is never a licence to write.

use rigsapp_audio::{DeviceInfo, Direction};
use rigsapp_core::device_db::{DeviceDb, DeviceSpec, Protocol};
use rigsapp_core::dynamic_lighting::LAMPARRAY_USAGE_PAGE;
use rigsapp_core::inventory::{Access, Entry, Feature, Support};
use rigsapp_hid::{
    hyperx, listing::HidList, logitech_centurion as centurion, logitech_hidpp20 as hidpp, razer, steelseries_headsets,
    steelseries_mice,
};

use crate::paired::{self, Paired};
use crate::rongyuan::{self, Place};
use crate::{Error, open};

/// Stable label for a local PnP instance, never a secret or proof of identity.
/// A serial-less device can change keys when moved. Always resolve again before I/O.
pub(crate) fn instance(source: &str, identity: &str) -> String {
    let hash = identity.bytes().fold(0xcbf29ce484222325u64, |acc, b| {
        (acc ^ u64::from(b.to_ascii_uppercase())).wrapping_mul(0x100000001b3)
    });
    format!("{source}-{hash:016x}")
}

pub fn hid() -> Result<Vec<Entry>, Error> {
    let db = DeviceDb::builtin()?;
    let mut list = HidList::all()?;
    rigsapp_hid::steelseries_apex::without_idle_receivers(&mut list);
    let mut entries = classify(&list, &db);
    entries.extend(paired_entries(&paired::find(&db)?));
    add_rongyuan(&mut entries, &rongyuan::find(&db)?);
    sort(&mut entries, &db);
    Ok(entries)
}

pub fn audio() -> Result<Vec<Entry>, Error> {
    let mut entries: Vec<_> = rigsapp_audio::list_devices()?.iter().map(audio_entry).collect();
    entries.sort_by(|a, b| (&a.kind, &a.name, &a.instance).cmp(&(&b.kind, &b.name, &b.instance)));
    Ok(entries)
}

/// One entry per device of the base behind a receiver.
fn paired_entries(paired: &[Paired]) -> Vec<Entry> {
    paired
        .iter()
        .map(|device| {
            let alone = paired.iter().filter(|other| other.spec.id == device.spec.id).count() == 1;
            Entry {
                instance: device.instance(),
                name: device.spec.name.clone(),
                kind: device.spec.kind.to_string(),
                model: Some(device.spec.id.clone()),
                usb_id: None,
                collections: 0,
                support: if alone {
                    Support::Configurable
                } else {
                    Support::Ambiguous
                },
                verified: false,
                capabilities: if alone { adapter(&device.spec) } else { Vec::new() },
            }
        })
        .collect()
}

/// One entry per mouse of the RongYuan platform that said what it is; by its cable, in the
/// place of the unnamed one Windows lists.
fn add_rongyuan(entries: &mut Vec<Entry>, places: &[Place]) {
    for place in places {
        let instance = place.instance();
        entries.retain(|entry| entry.instance != instance || place.behind_receiver());
        entries.push(Entry {
            instance: format!("{instance}-mouse"),
            name: place.spec.name.clone(),
            kind: place.spec.kind.to_string(),
            model: Some(place.spec.id.clone()),
            usb_id: Some(place.usb_id()),
            collections: 0,
            support: Support::Configurable,
            verified: false,
            capabilities: adapter(&place.spec),
        });
    }
}

fn audio_entry(device: &DeviceInfo) -> Entry {
    let (kind, feature) = match device.direction {
        Direction::Capture => ("input", Feature::AudioInput),
        Direction::Render => ("output", Feature::AudioOutput),
    };
    Entry {
        instance: instance(kind, &device.id),
        name: device.name.clone(),
        kind: kind.into(),
        model: None,
        usb_id: None,
        collections: 0,
        support: Support::Audio,
        verified: false,
        capabilities: vec![(feature, Access::Read)],
    }
}

fn classify(list: &HidList, db: &DeviceDb) -> Vec<Entry> {
    use rigsapp_core::catalog;
    let catalog = catalog::current().unwrap_or_else(|_| catalog::Catalog::builtin());
    let mut entries = Vec::new();
    for group in list.groups() {
        let Some(first) = group.collections().next() else {
            continue;
        };
        let (vid, pid) = (first.vendor_id, first.product_id);
        let id = format!("{vid:04X}:{pid:04X}");
        let usage = |page, usage| group.collections().any(|c| (c.usage_page, c.usage) == (page, usage));
        let kind = match (usage(1, 2), usage(1, 6), usage(1, 5) || usage(1, 4)) {
            (_, _, true) => "gamepad",
            (true, false, _) => "mouse",
            (false, true, _) => "keyboard",
            _ => "hid",
        };
        let mut entry = Entry {
            instance: instance(&id, first.instance()),
            name: group
                .collections()
                .filter_map(|c| c.product.as_ref())
                .min()
                .cloned()
                .unwrap_or_else(|| format!("HID {id}")),
            kind: kind.into(),
            model: None,
            usb_id: Some(id),
            collections: group.collections().count(),
            support: Support::Detected,
            verified: false,
            capabilities: Vec::new(),
        };
        // Labels alone never affect the protocol checks below. A shared
        // receiver describes the transport, not the mouse currently paired to it.
        if let Some(model) = catalog.lookup(vid, pid, &entry.name) {
            entry.name = model.name.clone();
            entry.kind = model.kind.clone();
        }
        if usage(LAMPARRAY_USAGE_PAGE, 1) {
            entry.capabilities.push((Feature::LampArray, Access::Detected));
        }
        let valve = group.collections().any(rigsapp_hid::gamepad::valve);
        let classic = group.collections().any(rigsapp_hid::gamepad::classic);
        let sony = group.collections().any(rigsapp_hid::gamepad::sony);
        let xbox = kind == "gamepad" && vid == 0x045e && pid != 0x028e;
        #[cfg(windows)]
        let physical = (!sony && kind != "gamepad")
            || group
                .collections()
                .any(|c| c.usage_page == 1 && matches!(c.usage, 4 | 5) && rigsapp_hid::gamepad::physical(&c.path));
        #[cfg(not(windows))]
        let physical = true;
        if valve || classic || ((sony || xbox) && physical) {
            entry.kind = "gamepad".into();
            entry.name = match (vid, pid) {
                (0x28de, 0x1102) => "Steam Controller 2015 · USB".into(),
                (0x28de, 0x1142) => "Steam Controller 2015 · Wireless".into(),
                (0x28de, 0x1304) => "Steam Controller · Puck".into(),
                (0x28de, 0x1305) => "Steam Controller · Nereid".into(),
                (0x28de, _) => "Steam Controller 2026".into(),
                (0x054c, 0x0ce6) => "DualSense".into(),
                (0x054c, 0x0df2) => "DualSense Edge".into(),
                (0x054c, _) => "DualShock 4".into(),
                _ => entry.name,
            };
            entry.support = Support::Controller;
            for feature in [
                Feature::VirtualPad,
                Feature::KeyboardMouse,
                Feature::Buttons,
                Feature::Triggers,
                Feature::Sticks,
                Feature::Profiles,
            ] {
                entry.capabilities.push((feature, Access::Temporary));
            }
            if valve || sony || classic {
                entry.capabilities.push((Feature::Touchpads, Access::Temporary));
            }
            if valve || sony {
                entry.capabilities.push((Feature::Motion, Access::Temporary));
            }
            if valve || classic || (sony && pid == 0x0df2) {
                entry.capabilities.push((Feature::Paddles, Access::Temporary));
            }
            if !classic {
                entry.capabilities.push((Feature::Rumble, Access::Temporary));
                entry.capabilities.push((Feature::Battery, Access::Read));
            }
        } else if let Some((_, model)) = rigsapp_hid::keychron::unique(&group) {
            entry.kind = if model.receiver { "receiver" } else { "mouse" }.into();
            entry.name = model.name.to_owned();
            entry.support = Support::Battery;
            entry.capabilities.push((Feature::Battery, Access::Detected));
        } else if kind == "gamepad" && physical && !matches!((vid, pid), (0x28de, _) | (0x045e, 0x028e)) {
            // The raw WGI adapter must still corroborate the device at runtime.
            entry.capabilities.push((Feature::ManualMapping, Access::Detected));
        } else if let Some(model) = rigsapp_hid::coolers::Model::find(vid, pid) {
            entry.kind = "cooler".into();
            entry.name = model.name.to_owned();
            entry.support = Support::Configurable;
            entry.capabilities.push((Feature::FanSpeed, Access::Temporary));
            if model.follows_liquid() {
                entry.capabilities.push((Feature::Temperature, Access::Read));
                entry.capabilities.push((Feature::PumpSpeed, Access::Temporary));
            }
        } else if let Some(receiver) = rongyuan::is_receiver(&group) {
            if receiver {
                entry.kind = "receiver".into();
            }
        } else if let Some(spec) = db.find(vid, pid) {
            let (unit, support) = open::scoped(list, &group, spec);
            entry.name = unit.name.clone();
            entry.kind = spec.kind.to_string();
            entry.model = Some(unit.id);
            match support {
                Support::Configurable => {
                    entry.support = Support::Configurable;
                    entry.capabilities.extend(adapter(spec));
                }
                other => entry.support = other,
            }
        } else if let Some(dongle) = hyperx::find_dongles(&group).first() {
            entry.name = dongle.model.name.into();
            entry.kind = "headset".into();
            entry.support = Support::Battery;
            entry.capabilities.push((Feature::Battery, Access::Read));
            if dongle.dialect().has_settings() {
                entry.capabilities.push((Feature::HeadsetSettings, Access::Stored));
            }
        } else if !centurion::find_endpoints(&group).is_empty() {
            entry.kind = "headset".into();
            entry.support = Support::Battery;
            entry.capabilities.push((Feature::Battery, Access::Read));
        } else if let Some(model) = razer::models::model(pid).filter(|_| vid == razer::VENDOR_ID) {
            entry.kind = model.kind.to_string();
        } else if let Some((model, _)) =
            steelseries_mice::models::model(pid).filter(|_| vid == steelseries_mice::VENDOR_ID)
        {
            (entry.name, entry.kind) = (format!("SteelSeries {}", model.name), "mouse".into());
        } else if let Some(model) =
            steelseries_headsets::models::model(pid).filter(|_| vid == steelseries_mice::VENDOR_ID)
        {
            (entry.name, entry.kind) = (format!("SteelSeries {}", model.name), "headset".into());
        } else if let Some((name, kind)) = crate::hyperx::model(vid, pid) {
            (entry.name, entry.kind) = (format!("HyperX {name}"), kind.to_string());
        } else if hidpp::is_webcam(vid, pid) {
            // Its picture is set through Windows' camera driver (`webcam`), not this interface.
            entry.kind = "webcam".into();
        } else if vid == crate::battery::LOGITECH && !hidpp::find_endpoints(&group, vid, pid).is_empty() {
            // A HID++ receiver may have zero or many battery-powered peers.
            // Only the battery tracker knows which ones actually answer.
            entry.kind = "hid++".into();
        }
        entries.push(entry);
    }
    sort(&mut entries, db);
    entries
}

/// Preserves the model order of the home page and deterministic ordering for peers.
fn sort(entries: &mut [Entry], db: &DeviceDb) {
    entries.sort_by_key(|e| {
        (
            db.devices()
                .iter()
                .position(|s| Some(&s.id) == e.model.as_ref())
                .unwrap_or(usize::MAX),
            e.instance.clone(),
        )
    });
}

/// Operations implemented by the validated model adapter. Per-unit values
/// (DPI ranges, actual rates and LED effects) are queried on the editor path.
fn adapter(spec: &DeviceSpec) -> Vec<(Feature, Access)> {
    use Access::*;
    use Feature::*;
    let mut features = Vec::new();
    match spec.protocol {
        Protocol::LogitechHidpp20 { .. } => {
            features.extend([
                (Dpi, TemporaryAndStored),
                (ReportRate, Stored),
                (Profiles, TemporaryAndStored),
            ]);
            if !spec.buttons.is_empty() {
                features.push((Buttons, Stored));
            }
            if !spec.leds.is_empty() {
                features.push((Lighting, TemporaryAndStored));
            }
        }
        Protocol::CorsairNxp {} => {
            features.push((Brightness, Temporary));
            if !spec.keys.is_empty() {
                features.push((Lighting, TemporaryAndStored));
            }
        }
        Protocol::CorsairLive {} | Protocol::SteelseriesApex {} => {
            features.push((Brightness, Temporary));
            if !spec.keys.is_empty() {
                features.push((Lighting, Temporary));
            }
        }
        // Its profiles take a lighting too, on request.
        Protocol::FnaticStreak {} => {
            features.push((Brightness, Temporary));
            if !spec.keys.is_empty() {
                features.push((Lighting, TemporaryAndStored));
            }
        }
        Protocol::RongyuanMouse {} => {
            features.extend([(Dpi, Stored), (ReportRate, Stored), (Profiles, Stored)]);
            if !spec.buttons.is_empty() {
                features.push((Buttons, Stored));
            }
        }
    }
    features
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_hid::listing::Collection;

    fn collection(id: (u16, u16), device: &str, usage: (u16, u16), interface: i32) -> Collection {
        Collection {
            path: format!("path-{device}-{interface}-{usage:?}"),
            vendor_id: id.0,
            product_id: id.1,
            usage_page: usage.0,
            usage: usage.1,
            interface_number: interface,
            product: None,
            serial: Some("private-serial".into()),
            revision: None,
            device: Some(device.into()),
        }
    }

    fn mouse(unit: &str) -> Collection {
        collection((0x046D, 0xC08B), unit, (0xFF00, 2), 1)
    }

    fn scan(items: Vec<Collection>) -> Vec<Entry> {
        classify(&HidList::from_collections(items), &DeviceDb::builtin().unwrap())
    }

    #[test]
    fn a_mouse_behind_a_receiver_has_its_own_entry() {
        let db = DeviceDb::builtin().unwrap();
        let list = HidList::from_collections(vec![
            collection((0x046D, 0xC547), "receiver", (0xFF00, 1), 2),
            collection((0x046D, 0xC547), "receiver", (0xFF00, 2), 2),
        ]);
        let receiver = hidpp::find_endpoints(&list, 0x046D, 0xC547).remove(0);
        let mouse = |slot| Paired {
            spec: db.find_id("g502x").unwrap().clone(),
            receiver: receiver.clone(),
            slot,
        };
        let rows = paired_entries(&[mouse(1)]);
        assert!(rows[0].configurable());
        assert_eq!(rows[0].model.as_deref(), Some("g502x"));
        assert_eq!(rows[0].access(Feature::Buttons), Some(Access::Stored));
        assert_eq!(rows[0].access(Feature::Lighting), None);
        assert!(!format!("{rows:?}").contains("path-"));
        // Two of the same model cannot be told apart by their id.
        let two = paired_entries(&[mouse(1), mouse(2)]);
        assert!(two.iter().all(|entry| !entry.configurable()));
        assert_ne!(two[0].instance, two[1].instance);
    }

    #[test]
    fn catalog_labels_cannot_grant_device_access() {
        let rows = scan(vec![collection((0x1038, 0x1642), "tkl", (1, 6), 0)]);
        assert_eq!(rows[0].name, "SteelSeries Apex Pro TKL Gen 3");
        assert!(!rows[0].configurable());
        assert!(rows[0].capabilities.is_empty());
    }
    /// The other mouse sold as an X3 Pro: named, never set.
    #[test]
    fn the_beken_x3_pro_is_named_and_not_configurable() {
        let rows = |pid| {
            let id = (0x1D57, pid);
            scan(vec![
                collection(id, "shark", (1, 2), 1),
                collection(id, "shark", (1, 6), 0),
                collection(id, "shark", (0xFF00, 1), 2),
            ])
        };
        for (pid, kind) in [(0x211F, "mouse"), (0xFA60, "receiver"), (0xFA65, "receiver")] {
            let rows = rows(pid);
            assert_eq!((rows.len(), rows[0].kind.as_str()), (1, kind));
            assert!(rows[0].name.contains("Attack Shark"));
            assert_eq!(rows[0].support, Support::Detected);
            assert!(rows[0].capabilities.is_empty() && !rows[0].configurable());
        }
        assert_eq!(rows(0x211F)[0].name, "Attack Shark X3 Pro");
    }

    #[test]
    fn one_card_per_device_and_no_serial_or_path() {
        let long = mouse("private-unit");
        let mut short = long.clone();
        short.usage = 1;
        short.path = "another-path".into();
        let mut lamp = long.clone();
        lamp.usage_page = LAMPARRAY_USAGE_PAGE;
        lamp.usage = 1;
        lamp.path = "lamp".into();
        let entries = scan(vec![short.clone(), long.clone(), lamp.clone()]);
        assert_eq!(entries, scan(vec![lamp, long, short]));
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.collections, 3);
        assert!(entry.configurable());
        assert_eq!(entry.access(Feature::LampArray), Some(Access::Detected));
        assert_eq!(entry.access(Feature::Dpi), Some(Access::TemporaryAndStored));
        assert!(!format!("{entry:?}").contains("private"));
    }

    #[test]
    fn valve_receiver_is_one_controller_entry_despite_mouse_and_keyboard() {
        let id = (0x28de, 0x1304);
        let rows = scan(vec![
            collection(id, "puck", (1, 2), 0),
            collection(id, "puck", (1, 6), 1),
            collection(id, "puck", (0xff00, 1), 2),
            collection(id, "puck", (0xff00, 1), 3),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].support, Support::Controller);
        assert_eq!(rows[0].access(Feature::Touchpads), Some(Access::Temporary));
        assert!(rows[0].access(Feature::Dpi).is_none());
    }

    #[test]
    fn matching_model_does_not_make_two_units_addressable() {
        let list = HidList::from_collections(vec![mouse("left"), mouse("right")]);
        let db = DeviceDb::builtin().unwrap();
        let entries = classify(&list, &db);
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0].instance, entries[1].instance);
        assert!(entries.iter().all(Entry::configurable));
        assert_ne!(entries[0].model, entries[1].model);
        for entry in &entries {
            let spec = open::target_spec(&db, entry.model.as_deref().unwrap()).unwrap();
            let selected = open::select_unit(&list, &spec).unwrap();
            let first = selected.collections().next().unwrap();
            assert_eq!(instance(&spec.usb_id(), first.instance()), entry.instance);
            let remaining = HidList::from_collections(
                list.collections()
                    .filter(|c| c.instance() != first.instance())
                    .cloned()
                    .collect(),
            );
            assert!(open::select_unit(&remaining, &spec).is_err());
        }
        assert!(open::select_unit(&list, db.find_id("g502").unwrap()).is_err());
        for (spec, endpoint) in open::plugged_devices(&list, &db) {
            assert!(
                matches!(open::open(&list,spec,endpoint),Err(Error::Message(message)) if message.contains("ambiguous"))
            );
        }
        let mut incomplete = mouse("other");
        incomplete.usage_page = 1;
        assert_eq!(
            scan(vec![mouse("left"), incomplete])
                .iter()
                .filter(|e| e.configurable())
                .count(),
            1
        );
    }

    #[test]
    fn missing_vendor_collection_and_unknown_model_have_no_controls() {
        let mut missing = mouse("known");
        missing.usage_page = 1;
        let mut unknown = mouse("unknown");
        unknown.product_id = 0x1234;
        let entries = scan(vec![unknown, missing]);
        assert_eq!(entries[0].support, Support::Unavailable);
        assert_eq!(entries[1].support, Support::Detected);
        assert!(entries.iter().all(|e| e.capabilities.is_empty()));
    }

    #[test]
    fn keyboard_needs_paired_endpoints_and_brightness_is_volatile() {
        let id = (0x1B1C, 0x1B33);
        let command = collection(id, "one", (0xFFC2, 4), 1);
        let mut reply = collection(id, "two", (0xFFC2, 3), 0);
        assert!(
            scan(vec![command.clone(), reply.clone()])
                .iter()
                .all(|e| !e.configurable())
        );
        reply.device = command.device.clone();
        let entries = scan(vec![command, reply]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].access(Feature::Brightness), Some(Access::Temporary));
        assert_eq!(entries[0].access(Feature::Lighting), Some(Access::TemporaryAndStored));
    }

    #[test]
    fn separate_paths_without_a_parent_and_a_read_only_dongle() {
        let mut a = mouse("left");
        a.device = None;
        let mut b = mouse("right");
        b.device = None;
        let dongle = collection((0x03F0, 0x05B7), "dongle", (0xFF00, 1), 3);
        let entries = scan(vec![a, b, dongle]);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[2].access(Feature::Battery), Some(Access::Read));
        assert!(entries.iter().all(|e| !e.configurable()));
    }

    #[test]
    fn only_a_dongle_that_takes_settings_says_so() {
        let alpha = collection((0x03F0, 0x098D), "alpha", (0xFF43, 0x0202), 3);
        let cloud_iii = collection((0x03F0, 0x05B7), "three", (0xFF00, 1), 3);
        let entries = scan(vec![alpha, cloud_iii]);
        let settings: Vec<_> = entries
            .iter()
            .filter(|entry| entry.access(Feature::HeadsetSettings) == Some(Access::Stored))
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(settings, ["HyperX Cloud Alpha Wireless"]);
        assert!(entries.iter().all(|entry| entry.support == Support::Battery));
    }

    #[test]
    fn audio_direction_and_instance_do_not_depend_on_the_name() {
        let capture = audio_entry(&DeviceInfo::known(Direction::Capture, "one", "USB"));
        let other = audio_entry(&DeviceInfo::known(Direction::Capture, "two", "USB"));
        let render = audio_entry(&DeviceInfo::known(Direction::Render, "one", "USB"));
        assert_ne!(capture.instance, other.instance);
        assert_ne!(capture.instance, render.instance);
        assert_eq!(capture.access(Feature::AudioInput), Some(Access::Read));
        assert_eq!(render.access(Feature::AudioOutput), Some(Access::Read));
        assert!(!render.configurable());
    }
}
