//! Devices of the base behind a Logitech receiver.
//!
//! A receiver's USB ID says nothing of the devices paired to it: each slot is asked who is
//! there, and the name that comes back is looked for in the device base (`wireless_name`), then
//! the product IDs the device gives (`wireless_id`, `product_id`).
//! Only receivers are opened (both HID++ collections, a USB ID the base does not know), and
//! only questions are sent.
//!
//! What was found is remembered while the program runs, for two reasons: opening the mouse
//! again (at each change made on its page) then asks one slot only; and a mouse asleep, which
//! does not answer, is still known to be there.

use std::sync::{Mutex, MutexGuard, PoisonError};

use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_hid::Transport;
use rigsapp_hid::listing::{HidList, Wanted};
use rigsapp_hid::logitech_hidpp20::{
    self as hidpp, DEVICE_INDEX_CORDED, Hidpp20Device, HidppEndpoint, RECEIVER_SLOTS, Slot,
};

use crate::Error;
use crate::battery::LOGITECH;
use crate::inventory::instance;
use crate::open::OpenDevice;

/// A device of the base, in a receiver's slot.
#[derive(Debug, Clone)]
pub struct Paired {
    pub spec: DeviceSpec,
    pub receiver: HidppEndpoint,
    pub slot: u8,
}

impl Paired {
    /// Opaque key of this place, for the inventory: never a path.
    pub fn instance(&self) -> String {
        instance("paired", &format!("{}#{}", path(&self.receiver), self.slot))
    }

    /// Opens the receiver, on this device's slot. Who is there is asked again: another device
    /// may have been paired since.
    pub fn open(self) -> Result<OpenDevice, Error> {
        let mut hidpp = Hidpp20Device::new(self.receiver.open()?, DEVICE_INDEX_CORDED);
        let who = hidpp.go_to_slot(self.slot)?;
        // Asleep, it is still there; another device, and it no longer is: the next opening
        // looks for it everywhere.
        let same = is(&mut hidpp, &who, &self.spec);
        if matches!(who, Slot::Device(_)) && !same {
            remembered().retain(|place| !place.is(path(&self.receiver), self.slot));
        }
        check(&who, same, &self.spec)?;
        Ok(OpenDevice {
            spec: self.spec,
            endpoint: self.receiver,
            hidpp,
            lamparray_path: None,
        })
    }
}

/// Where a device was found.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    receiver: String,
    slot: u8,
    /// Its id in the base.
    model: String,
    /// It answered the last time its receiver was asked.
    awake: bool,
}

impl Place {
    fn is(&self, receiver: &str, slot: u8) -> bool {
        self.receiver == receiver && self.slot == slot
    }
}

/// `Mutex::new` can run at compile time: a global without a "first use" to synchronise, as a
/// C++ `constinit std::mutex` next to its data, except that the data can only be reached by
/// locking.
static REMEMBERED: Mutex<Vec<Place>> = Mutex::new(Vec::new());

fn remembered() -> MutexGuard<'static, Vec<Place>> {
    // A panic elsewhere left the list whole: still usable.
    REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn path(endpoint: &HidppEndpoint) -> &str {
    endpoint
        .long_path
        .as_deref()
        .or(endpoint.short_path.as_deref())
        .unwrap_or_default()
}

/// The devices of the base behind the receivers plugged in, those asleep since they were last
/// seen included. A device also plugged in by its cable is left out: it answers there.
pub fn find(db: &DeviceDb) -> Result<Vec<Paired>, Error> {
    if !db.devices().iter().any(DeviceSpec::is_wireless) {
        return Ok(Vec::new());
    }
    let list = HidList::of([Wanted::vendor(LOGITECH)])?;
    let mut places = remembered().clone();
    let mut asked = Vec::new();
    let mut found = Vec::new();
    for receiver in receivers(&list, db) {
        // A receiver that cannot be opened or read now keeps what was known of it.
        if let Ok(transport) = receiver.open() {
            let mut hidpp = Hidpp20Device::new(transport, DEVICE_INDEX_CORDED);
            let _ = survey(&mut hidpp, db, path(&receiver), &mut places);
        }
        asked.push(receiver);
    }
    forget_moved(&mut places);
    for receiver in asked {
        for place in places.iter().filter(|place| place.receiver == path(&receiver)) {
            found.extend(db.find_id(&place.model).map(|spec| Paired {
                spec: spec.clone(),
                receiver: receiver.clone(),
                slot: place.slot,
            }));
        }
    }
    *remembered() = places;
    found.retain(|paired| !by_cable(&list, &paired.spec));
    Ok(found)
}

/// The one device `spec` behind a receiver, for opening it: where it was last seen if that
/// receiver is still plugged in, otherwise wherever it is found. `None`: nowhere.
pub fn locate(db: &DeviceDb, spec: &DeviceSpec) -> Result<Option<Paired>, Error> {
    if !spec.is_wireless() {
        return Ok(None);
    }
    let known: Vec<Place> = remembered()
        .iter()
        .filter(|place| place.model == spec.id)
        .cloned()
        .collect();
    let mut found = Vec::new();
    if !known.is_empty() {
        let list = HidList::of(known.iter().filter_map(|place| Wanted::at_path(&place.receiver)))?;
        let receivers = receivers(&list, db);
        found.extend(known.iter().filter_map(|place| {
            let receiver = receivers.iter().find(|receiver| path(receiver) == place.receiver)?;
            Some(Paired {
                spec: spec.clone(),
                receiver: receiver.clone(),
                slot: place.slot,
            })
        }));
    }
    if found.is_empty() {
        found = find(db)?;
        found.retain(|paired| paired.spec.id == spec.id);
    }
    if found.len() > 1 {
        return Err(format!(
            "ambiguous device {}: several are paired, switch the others off",
            spec.id
        )
        .into());
    }
    Ok(found.pop())
}

fn by_cable(list: &HidList, spec: &DeviceSpec) -> bool {
    list.collections()
        .any(|c| (c.vendor_id, c.product_id) == (spec.vendor_id, spec.product_id))
}

/// The endpoints that may be receivers: a webcam or a headset has one HID++ collection only,
/// and a device of the base is not a receiver.
fn receivers(list: &HidList, db: &DeviceDb) -> Vec<HidppEndpoint> {
    let mut products: Vec<u16> = list
        .collections()
        .filter(|c| c.vendor_id == LOGITECH && hidpp::is_hidpp(c.usage_page, c.usage))
        .map(|c| c.product_id)
        .filter(|&product| db.find(LOGITECH, product).is_none())
        .collect();
    products.sort_unstable();
    products.dedup();
    products
        .into_iter()
        .flat_map(|product| hidpp::find_endpoints(list, LOGITECH, product))
        .filter(|endpoint| endpoint.short_path.is_some() && endpoint.long_path.is_some())
        .collect()
}

/// A mouse that answers is not asleep in another place too: it was paired again, and its old
/// receiver does not know. (Two mice of the model, one of them asleep, look the same: the one
/// awake is then the one shown.)
fn forget_moved(places: &mut Vec<Place>) {
    let awake: Vec<String> = places
        .iter()
        .filter(|place| place.awake)
        .map(|place| place.model.clone())
        .collect();
    places.retain(|place| place.awake || !awake.contains(&place.model));
}

/// Asks each slot of `receiver` who is there, and brings `places` up to date.
fn survey<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    db: &DeviceDb,
    receiver: &str,
    places: &mut Vec<Place>,
) -> Result<(), hidpp::Error> {
    for place in places.iter_mut().filter(|place| place.receiver == receiver) {
        place.awake = false;
    }
    if !hidpp.is_receiver()? {
        return Ok(());
    }
    for slot in RECEIVER_SLOTS {
        let model = match hidpp.go_to_slot(slot)? {
            // Asleep, or an empty slot (some receivers answer the same for both): whoever was
            // there last still is.
            Slot::Silent | Slot::Empty => continue,
            Slot::Device(name) => who_is(hidpp, db, name.as_deref()).map(|spec| spec.id.clone()),
        };
        places.retain(|place| !place.is(receiver, slot));
        if let Some(model) = model {
            places.push(Place {
                receiver: receiver.to_owned(),
                slot,
                model,
                awake: true,
            });
        }
    }
    Ok(())
}

/// The model of the device `hidpp` talks to, behind a receiver, which gave itself `name`.
pub(crate) fn who_is<'a, T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    db: &'a DeviceDb,
    name: Option<&str>,
) -> Option<&'a DeviceSpec> {
    db.find_wireless(name, &[])
        .or_else(|| db.find_wireless(None, &hidpp.product_ids().unwrap_or_default()))
}

/// The slot `hidpp` was sent to, which answered `who`, holds `spec`.
fn is<T: Transport>(hidpp: &mut Hidpp20Device<T>, who: &Slot, spec: &DeviceSpec) -> bool {
    let Slot::Device(name) = who else { return false };
    if name.is_some() && spec.wireless_name == *name {
        return true;
    }
    let ids = hidpp.product_ids().unwrap_or_default();
    ids.contains(&spec.product_id) || spec.wireless_id.is_some_and(|id| ids.contains(&id))
}

/// Refuses a slot that does not hold `spec` now (`same`: it does).
fn check(who: &Slot, same: bool, spec: &DeviceSpec) -> Result<(), Error> {
    match who {
        _ if same => Ok(()),
        Slot::Silent | Slot::Empty => Err(Error::Message(format!(
            "the {} does not answer: asleep, switched off or out of range (move it to wake it up)",
            spec.name
        ))),
        Slot::Device(_) => Err(Error::Message(format!(
            "the {} is no longer paired to this receiver",
            spec.name
        ))),
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::SimulatedMouse;
    use rigsapp_hid::listing::Collection;

    use super::*;

    const RECEIVER: &str = "receiver";

    fn collection(product_id: u16, usage: u16) -> Collection {
        Collection {
            path: format!("{product_id:04X}-{usage}"),
            vendor_id: LOGITECH,
            product_id,
            usage_page: hidpp::HIDPP_USAGE_PAGE,
            usage,
            interface_number: 2,
            product: None,
            serial: None,
            revision: None,
            device: Some(format!("{product_id:04X}")),
        }
    }

    #[test]
    fn a_mouse_is_found_in_its_slot_and_kept_while_it_sleeps() {
        let db = DeviceDb::builtin().unwrap();
        let mut receiver = Hidpp20Device::new(SimulatedMouse::g502x(), DEVICE_INDEX_CORDED);
        let mut places = Vec::new();
        survey(&mut receiver, &db, RECEIVER, &mut places).unwrap();
        let place = |slot, awake| Place {
            receiver: RECEIVER.to_owned(),
            slot,
            model: "g502x".to_owned(),
            awake,
        };
        let found = [place(1, true)];
        assert_eq!(places, found);
        let spec = db.find_id("g502x").unwrap();
        let now = |receiver: &mut Hidpp20Device<SimulatedMouse>| {
            let who = receiver.go_to_slot(1).unwrap();
            let same = is(receiver, &who, spec);
            check(&who, same, spec)
        };
        now(&mut receiver).unwrap();
        assert!(receiver.sensor_dpi(0).is_ok(), "the mouse itself answers now");

        receiver.transport_mut().asleep = true;
        survey(&mut receiver, &db, RECEIVER, &mut places).unwrap();
        assert_eq!(places, [place(1, false)], "asleep, but still there");
        let error = now(&mut receiver).unwrap_err().to_string();
        assert!(error.contains("does not answer"), "{error}");

        // The same behind a receiver that answers for it as for an empty slot.
        receiver.transport_mut().asleep_as_empty = true;
        assert_eq!(receiver.go_to_slot(1).unwrap(), Slot::Empty);
        survey(&mut receiver, &db, RECEIVER, &mut places).unwrap();
        assert_eq!(places, [place(1, false)]);
        let error = check(&Slot::Empty, false, spec).unwrap_err().to_string();
        assert!(error.contains("does not answer"), "{error}");

        // Another mouse was paired in its slot.
        receiver.transport_mut().asleep = false;
        receiver.transport_mut().name = "Another mouse".to_owned();
        assert!(now(&mut receiver).is_err());
        survey(&mut receiver, &db, RECEIVER, &mut places).unwrap();
        assert!(places.is_empty());

        // A mouse whose name Rigsapp does not know, told by its IDs.
        receiver.transport_mut().product_ids = Some([0x409F, 0xC098]);
        now(&mut receiver).unwrap();
        survey(&mut receiver, &db, RECEIVER, &mut places).unwrap();
        assert_eq!(places, found);

        // Paired again in another slot: the old one is not kept as if it slept there.
        places = vec![place(1, false), place(2, true)];
        forget_moved(&mut places);
        assert_eq!(places, [place(2, true)]);
    }

    #[test]
    fn a_device_never_seen_awake_is_not_guessed() {
        let mut mouse = SimulatedMouse::g502x();
        mouse.asleep = true;
        let mut places = Vec::new();
        let mut receiver = Hidpp20Device::new(mouse, DEVICE_INDEX_CORDED);
        survey(&mut receiver, &DeviceDb::builtin().unwrap(), RECEIVER, &mut places).unwrap();
        assert!(places.is_empty());
    }

    #[test]
    fn a_wired_mouse_is_not_taken_for_a_receiver() {
        let mut wired = Hidpp20Device::new(SimulatedMouse::g502(), DEVICE_INDEX_CORDED);
        let mut places = Vec::new();
        survey(&mut wired, &DeviceDb::builtin().unwrap(), RECEIVER, &mut places).unwrap();
        assert!(places.is_empty());
    }

    #[test]
    fn only_receivers_are_opened() {
        // A LIGHTSPEED receiver, a Brio 300 webcam and a G502 HERO: the webcam has a
        // single HID++ collection.
        let list = HidList::from_collections(vec![
            collection(0xC547, 1),
            collection(0xC547, 2),
            collection(0x0942, 1),
            collection(0xC08B, 1),
            collection(0xC08B, 2),
        ]);
        let db = DeviceDb::builtin().unwrap();
        let found: Vec<u16> = receivers(&list, &db)
            .iter()
            .map(|receiver| receiver.product_id)
            .collect();
        assert_eq!(found, [0xC547]);
        let spec = db.find_id("g502x").unwrap();
        assert!(!by_cable(&list, spec));
        assert!(by_cable(&HidList::from_collections(vec![collection(0xC098, 2)]), spec));
    }
}
