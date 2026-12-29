//! What a mouse of the RongYuan platform answers, in full: for a model Rigsapp has not been
//! tried on, or does not know. Questions only: nothing is written.

use std::fmt::Write as _;

use rigsapp_core::device_db::DeviceDb;
use rigsapp_hid::Transport;
use rigsapp_hid::backup_file::BackupIdentity;
use rigsapp_hid::listing::{HidList, Wanted};
use rigsapp_hid::rongyuan_mouse::{self as protocol, BlockMouse, Link, VENDOR};

use crate::Error;

/// A text to send to whoever works on Rigsapp. It holds no serial number and no path.
pub fn read_all(db: &DeviceDb) -> Result<String, Error> {
    let list = HidList::of([Wanted::vendor(VENDOR)])?;
    let mut text = String::from("Rigsapp mouse report (nothing was written to the mouse)\n");
    // Writing to a `String` cannot fail.
    for collection in list.collections() {
        let _ = writeln!(
            text,
            "{:04X}:{:04X} interface {} usage {:04X}:{:04X} {}",
            collection.vendor_id,
            collection.product_id,
            collection.interface_number,
            collection.usage_page,
            collection.usage,
            collection.product.as_deref().unwrap_or("-"),
        );
    }
    let endpoints = protocol::find_endpoints(&list);
    if endpoints.is_empty() {
        text.push_str("No Attack Shark or other RongYuan mouse, nor its receiver.\n");
    }
    for endpoint in endpoints {
        let _ = writeln!(text, "\n{:04X} by {:?}", endpoint.product_id, endpoint.link);
        match endpoint.open() {
            Ok(mut mouse) => one(&mut mouse, db, &mut text),
            Err(error) => {
                let _ = writeln!(text, "not opened: {error}");
            }
        }
    }
    Ok(text)
}

pub(super) fn one<T: Transport>(mouse: &mut BlockMouse<T>, db: &DeviceDb, text: &mut String) {
    if mouse.link() == Link::Receiver {
        let _ = match mouse.relay() {
            Ok(relay) => writeln!(text, "receiver: online {}, battery {:?}", relay.online, relay.battery),
            Err(error) => writeln!(text, "receiver: {error}"),
        };
    }
    let identity = match mouse.identity() {
        Ok(identity) => identity,
        Err(error) => {
            let _ = writeln!(text, "identity: {error}");
            return;
        }
    };
    let known = db.find_runtime(identity.id);
    let name = known.map_or("not known to Rigsapp", |spec| &spec.name);
    let _ = writeln!(text, "model {} ({name}), raw {:02X?}", identity.id, identity.raw);
    let Some(spec) = known else { return };
    let firmware = mouse.identify().and_then(|_| mouse.firmware());
    let read = mouse.read().and_then(|config| Ok((config, mouse.back_up()?)));
    match read {
        Ok((config, backup)) => {
            let stages: Vec<_> = config
                .stages()
                .iter()
                .map(|stage| format!("{} #{}", stage.dpi, stage.colour))
                .collect();
            let _ = writeln!(
                text,
                "profile {}, DPI [{}], stage {} in use, {:?} Hz, click delay {} ms, lift-off {} tenths of a mm",
                config.profile() + 1,
                stages.join(", "),
                config.active_stage() + 1,
                config.rate(),
                config.debounce(),
                config.lift_off(),
            );
            text.push_str(&backup.to_text(&BackupIdentity {
                device: spec.name.clone(),
                vendor_id: spec.vendor_id,
                product_id: spec.product_id,
                unit_id: None,
                firmware: firmware.ok(),
                created: "report".to_owned(),
            }));
        }
        Err(error) => {
            let _ = writeln!(text, "not read: {error}");
        }
    }
}
