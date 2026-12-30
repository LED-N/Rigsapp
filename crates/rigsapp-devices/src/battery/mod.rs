//! Battery of the wireless devices plugged in, known to the device database or not: a
//! Logitech HID++ device describes itself (name, type, battery feature), whether it is plugged
//! directly (a cable, a headset's own dongle) or paired to a receiver. A friend's mouse needs no
//! file in `devices/`.
//!
//! A HyperX headset is read through its dongle ([`scan_hyperx`]), known by the dongle's USB
//! IDs.
//!
//! Reads only, from the CLI: nothing is written to any device. A request to a sleeping device
//! behind a receiver wakes it up for a moment (that is how it is found): the CLI asks on
//! demand. The service rather listens to what devices send on their own ([`watch`]), and keeps
//! what it learns in a [`Tracker`]; it sets a receiver's notification flags (in its RAM) for
//! that.

pub(crate) mod ask;
pub(crate) mod dongle;
pub mod history;
mod tracker;
mod watch;

use rigsapp_core::device_db::DeviceDb;
use rigsapp_hid::Transport;
use rigsapp_hid::listing::{HidList, Wanted};
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DEVICE_INDEX_CORDED, Hidpp20Device, HidppEndpoint, find_endpoints};

pub use dongle::{ScannedDongle, dongle_wireless, scan_hyperx};
pub use rigsapp_hid::hyperx::{DongleCollection, VENDOR_ID as HYPERX, describe as report_hex};
pub use rigsapp_hid::logitech_hidpp20::{
    BatteryLevel, BatteryReading, BatterySource, BatteryStatus, Charging, CoarseLevel, DeviceType, FlagsChange, Found,
    FoundState, Message, Survey,
};
pub use tracker::{DONGLE_INDEX, DeviceKey, Heard, Reader, Silence, Tracked, Tracker};
pub use watch::{
    LevelRead, ListenerEvent, Sink, Watch, Watched, WatchedDongle, probe, read_levels, restore_flags, watch,
};

use crate::Error;

/// Logitech's USB vendor ID.
pub const LOGITECH: u16 = 0x046D;

/// Names an endpoint while it stays plugged in: the path of one of its collections (another
/// USB port, or a replug, gives another one).
pub type EndpointKey = String;

/// One HID++ endpoint (collections of one interface) and what answered on it.
#[derive(Debug)]
pub struct Scanned {
    pub key: EndpointKey,
    pub vendor_id: u16,
    pub product_id: u16,
    pub interface_number: i32,
    /// The USB product string ("USB Receiver", a headset's name…).
    pub product: Option<String>,
    pub survey: Result<Survey, hidpp::Error>,
}

impl Scanned {
    /// The product string, or the USB IDs when there is none.
    pub fn product_label(&self) -> String {
        self.product
            .clone()
            .unwrap_or_else(|| format!("{:04X}:{:04X}", self.vendor_id, self.product_id))
    }
}

/// Surveys every Logitech HID++ endpoint plugged in; `with_features` adds each device's
/// feature table (diagnostic reports).
pub fn scan(with_features: bool) -> Result<Vec<Scanned>, Error> {
    let db = DeviceDb::builtin()?;
    let list = HidList::of([Wanted::vendor(LOGITECH)])?;
    let scanned = logitech_endpoints(&list)
        .into_iter()
        .map(|endpoint| {
            let survey = endpoint.open().map_err(hidpp::Error::from).and_then(|transport| {
                let mut device = Hidpp20Device::new(transport, DEVICE_INDEX_CORDED);
                let mut survey = device.survey(with_features)?;
                identify_all(&mut device, &db, endpoint.product_id, &mut survey);
                Ok(survey)
            });
            scanned(&endpoint, survey)
        })
        .collect();
    Ok(scanned)
}

/// [`identify`], for everything a survey found.
fn identify_all<T: Transport>(device: &mut Hidpp20Device<T>, db: &DeviceDb, product_id: u16, survey: &mut Survey) {
    match survey {
        Survey::Direct(found) => identify(device, db, product_id, found),
        Survey::Receiver(slots) => {
            for found in slots {
                identify(device, db, product_id, found);
            }
        }
    }
}

/// Tells which model of the base a device with a battery is, and which unit. The name it gives
/// itself is often not the base's ("G502 LIGHTSPEED Wireless Gaming Mouse"): taken as it is, the
/// battery would look like that of another mouse. `product_id`: of the endpoint.
fn identify<T: Transport>(device: &mut Hidpp20Device<T>, db: &DeviceDb, product_id: u16, found: &mut Found) {
    let FoundState::Answered {
        name,
        kind,
        battery_source: Some(_),
        ..
    } = &found.state
    else {
        return;
    };
    device.set_device_index(found.device_index);
    let spec = if found.device_index == DEVICE_INDEX_CORDED {
        db.find(LOGITECH, product_id)
    } else {
        crate::paired::who_is(device, db, name.as_deref())
    };
    // A headset may bear the name of a mouse ("PRO X Wireless").
    found.model = spec
        .filter(|spec| kind.is_none_or(|kind| kind.to_string() == spec.kind.to_string()))
        .map(|spec| spec.name.strip_prefix("Logitech ").unwrap_or(&spec.name).to_owned());
    found.unit = device.unit_id().ok().flatten();
    device.set_device_index(DEVICE_INDEX_CORDED);
}

/// Every Logitech HID++ endpoint in `list`.
pub(crate) fn logitech_endpoints(list: &HidList) -> Vec<HidppEndpoint> {
    let mut product_ids: Vec<u16> = list
        .collections()
        .filter(|info| info.vendor_id == LOGITECH && hidpp::is_hidpp(info.usage_page, info.usage))
        .map(|info| info.product_id)
        .collect();
    product_ids.sort_unstable();
    product_ids.dedup();
    product_ids
        .into_iter()
        .flat_map(|product_id| find_endpoints(list, LOGITECH, product_id))
        .collect()
}

pub(crate) fn endpoint_key(endpoint: &HidppEndpoint) -> EndpointKey {
    endpoint
        .short_path
        .as_ref()
        .or(endpoint.long_path.as_ref())
        .cloned()
        .unwrap_or_default()
}

fn scanned(endpoint: &HidppEndpoint, survey: Result<Survey, hidpp::Error>) -> Scanned {
    Scanned {
        key: endpoint_key(endpoint),
        vendor_id: endpoint.vendor_id,
        product_id: endpoint.product_id,
        interface_number: endpoint.interface_number,
        product: endpoint.product.clone(),
        survey,
    }
}

/// Batteries read by snapshot instead of a persistent HID listener. Never
/// export container IDs, PnP paths or serial numbers to the user interface.
#[derive(Clone, Debug)]
pub struct Sample {
    pub key: String,
    pub name: String,
    /// `None`: not said; the last one known stays.
    pub status: Option<BatteryStatus>,
    pub via: Via,
    /// `false`: asleep, switched off or out of range.
    pub connected: bool,
    /// The USB product it is reached by, for a model that has another one by its cable and does
    /// not say which unit it is.
    pub product_id: Option<u16>,
}

impl Sample {
    pub fn bluetooth(key: String, name: String, percent: u8) -> Self {
        Self {
            key,
            name,
            via: Via::Bluetooth,
            status: Some(Self::percent(percent)),
            connected: true,
            product_id: None,
        }
    }

    /// A level without a word on charging.
    pub fn percent(percent: u8) -> BatteryStatus {
        BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            charging: Charging::Unknown(255),
            raw: [0; 4],
        }
    }

    pub fn kind(&self) -> Option<DeviceType> {
        match self.via {
            Via::Keychron { .. } | Via::Rongyuan => Some(DeviceType::Mouse),
            Via::Lightspeed | Via::Razer { headset: true } => Some(DeviceType::Headset),
            Via::Razer { headset: false } => Some(DeviceType::Mouse),
            Via::Corsair { kind } | Via::SteelSeries { kind } | Via::HyperX { kind } | Via::Small { kind } => {
                Some(kind)
            }
            _ => None,
        }
    }
}

/// A Bluetooth refresh may be prompted by a change in audio endpoints alone.
/// Recheck USB on a HID event, timer, or explicit request.
#[cfg(windows)]
pub fn snapshot(usb: bool) -> Vec<Sample> {
    let mut list: Vec<_> = rigsapp_hid::bluetooth::connected()
        .into_iter()
        .map(|b| Sample::bluetooth(crate::inventory::instance("bt", &b.container), b.name, b.percent))
        .collect();
    if usb {
        list.extend(
            rigsapp_hid::keychron::connected(|id, model, read| ask::ask(id, model.name, |_| false, read))
                .into_iter()
                .map(|(id, model, answer)| Sample {
                    key: crate::inventory::instance("keychron", &id),
                    name: model.name.to_owned(),
                    connected: matches!(answer, ask::Answer::Told(_)),
                    status: match answer {
                        ask::Answer::Told(status) => Some(status),
                        ask::Answer::Silent => None,
                    },
                    via: Via::Keychron {
                        receiver: model.receiver,
                    },
                    product_id: None,
                }),
        );
        list.extend(crate::rongyuan::batteries());
        list.extend(crate::logitech::headset_batteries());
        list.extend(crate::razer::batteries());
        list.extend(crate::corsair::batteries());
        list.extend(crate::small_makers::batteries());
        list.extend(crate::kept_keyboards::batteries());
        list.extend(crate::steelseries::batteries());
        list.extend(crate::hyperx::batteries());
    }
    list
}
#[cfg(not(windows))]
pub fn snapshot(_usb: bool) -> Vec<Sample> {
    Vec::new()
}

/// A device with a battery, found by [`scan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wireless {
    /// The device's own name, or where it was found when it did not answer.
    pub name: String,
    pub kind: Option<DeviceType>,
    pub via: Via,
    pub power: Power,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Via {
    /// Percentage associated with a connected Bluetooth container by Windows.
    Bluetooth,
    /// The radio identifies its receiver, never the paired mouse model.
    Keychron { receiver: bool },
    /// A mouse of the RongYuan platform, by its receiver.
    Rongyuan,
    /// A recent Logitech headset, by its dongle or its cable.
    Lightspeed,
    /// A Razer mouse or headset.
    Razer { headset: bool },
    /// A Corsair device, by its cable or its receiver.
    Corsair { kind: DeviceType },
    /// A SteelSeries device, by its cable or its receiver.
    SteelSeries { kind: DeviceType },
    /// A HyperX headset or mouse, by its cable or its dongle.
    HyperX { kind: DeviceType },
    /// A small maker's mouse or a game controller, by its cable or its receiver.
    Small { kind: DeviceType },
    /// Plugged directly: by cable, or a headset on its own dongle (`product`).
    Direct { product: String },
    /// Paired to a receiver (`product`), in slot `slot` (1 to 6).
    Receiver { product: String, slot: u8 },
}

impl Via {
    /// What to call one that never answered.
    pub(crate) fn unnamed(kind: DeviceType) -> &'static str {
        match kind {
            DeviceType::Gamepad => "Wireless controller",
            DeviceType::Keyboard => "Wireless keyboard",
            DeviceType::Headset => "Wireless headset",
            _ => "Wireless mouse",
        }
    }

    /// By a dongle or a receiver that is asked again from time to time.
    pub fn is_radio_snapshot(&self) -> bool {
        matches!(
            self,
            Self::Rongyuan
                | Self::Lightspeed
                | Self::Razer { .. }
                | Self::Corsair { .. }
                | Self::SteelSeries { .. }
                | Self::HyperX { .. }
                | Self::Small { .. }
        )
    }

    /// By a dongle that answers when its headset is off.
    pub fn is_headset_dongle(&self) -> bool {
        matches!(
            self,
            Self::Lightspeed
                | Self::Razer { headset: true }
                | Self::Corsair {
                    kind: DeviceType::Headset
                }
                | Self::SteelSeries {
                    kind: DeviceType::Headset
                }
                | Self::HyperX {
                    kind: DeviceType::Headset
                }
        )
    }

    /// Whether its page follows when it comes back: it is worth following before it answered.
    pub fn has_page_to_refresh(&self) -> bool {
        matches!(
            self,
            Self::Lightspeed
                | Self::Razer { .. }
                | Self::Corsair { .. }
                | Self::SteelSeries { .. }
                | Self::HyperX { .. }
                | Self::Small { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Power {
    Battery(BatteryStatus),
    /// A headset's dongle whose headset is switched off or out of range.
    HeadsetOff,
    /// Paired, but no answer: asleep, switched off or out of range.
    NoAnswer,
    /// It answered, but its battery could not be read: why.
    Failed(String),
}

/// The devices with a battery among what [`scan`] found. Devices without one (a wired mouse)
/// and endpoints that could not be read are left out: [`scan`] keeps them for reports.
pub fn wireless(scanned: &[Scanned]) -> Vec<Wireless> {
    let mut list = Vec::new();
    for endpoint in scanned {
        let product = endpoint.product_label();
        match &endpoint.survey {
            Ok(Survey::Direct(found)) => {
                let via = Via::Direct {
                    product: product.clone(),
                };
                list.extend(device(found, via, &product));
            }
            Ok(Survey::Receiver(slots)) => {
                for found in slots {
                    let via = Via::Receiver {
                        product: product.clone(),
                        slot: found.device_index,
                    };
                    let unnamed = format!("Device in slot {}", found.device_index);
                    list.extend(device(found, via, &unnamed));
                }
            }
            Err(_) => {}
        }
    }
    list
}

fn device(found: &Found, via: Via, unnamed: &str) -> Option<Wireless> {
    let (name, kind, power) = match &found.state {
        FoundState::Answered {
            name, kind, battery, ..
        } => {
            let power = match battery {
                Ok(BatteryReading::Status(status)) => Power::Battery(*status),
                Ok(BatteryReading::HeadsetOff) => Power::HeadsetOff,
                Ok(BatteryReading::NoBattery) => return None,
                Err(error) => Power::Failed(error.to_string()),
            };
            (found.model.clone().or_else(|| name.clone()), *kind, power)
        }
        FoundState::NoAnswer => (None, None, Power::NoAnswer),
        FoundState::Hidpp10 => (
            None,
            None,
            Power::Failed("an older HID++ 1.0 device: its battery is not read yet".to_owned()),
        ),
        FoundState::Failed(error) => (None, None, Power::Failed(error.to_string())),
    };
    Some(Wireless {
        name: name
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| unnamed.to_owned()),
        kind,
        via,
        power,
    })
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::logitech_hidpp20::{BatteryLevel, Charging, ProtocolVersion, feature};

    use super::*;

    fn answered(battery: BatteryReading, name: &str, kind: DeviceType) -> FoundState {
        FoundState::Answered {
            protocol: ProtocolVersion { major: 4, minor: 5 },
            name: Some(name.to_owned()),
            kind: Some(kind),
            battery: Ok(battery),
            battery_source: None,
            features: None,
        }
    }

    fn status(percent: u8) -> BatteryStatus {
        BatteryStatus {
            feature: feature::UNIFIED_BATTERY,
            level: BatteryLevel::Percent(percent),
            charging: Charging::Discharging,
            raw: [percent, 0x04, 0, 0],
        }
    }

    fn scanned(product: &str, survey: Survey) -> Scanned {
        Scanned {
            key: format!("endpoint of {product}"),
            vendor_id: LOGITECH,
            product_id: 0xC547,
            interface_number: 2,
            product: Some(product.to_owned()),
            survey: Ok(survey),
        }
    }

    #[test]
    fn lists_the_devices_with_a_battery() {
        let found = vec![
            scanned(
                "G502 HERO Gaming Mouse",
                Survey::Direct(Found {
                    device_index: 0xFF,
                    model: None,
                    unit: None,
                    state: answered(BatteryReading::NoBattery, "G502 HERO", DeviceType::Mouse),
                }),
            ),
            scanned(
                "USB Receiver",
                Survey::Receiver(vec![
                    Found {
                        device_index: 1,
                        model: None,
                        unit: None,
                        state: answered(
                            BatteryReading::Status(status(87)),
                            "G502 X LIGHTSPEED",
                            DeviceType::Mouse,
                        ),
                    },
                    Found {
                        device_index: 2,
                        model: None,
                        unit: None,
                        state: FoundState::NoAnswer,
                    },
                ]),
            ),
            scanned(
                "PRO X Wireless Gaming Headset",
                Survey::Direct(Found {
                    device_index: 0xFF,
                    model: None,
                    unit: None,
                    state: answered(BatteryReading::HeadsetOff, "PRO X Wireless", DeviceType::Headset),
                }),
            ),
        ];
        let list = wireless(&found);
        assert_eq!(list.len(), 3, "the wired mouse is left out: {list:?}");
        assert_eq!(list[0].name, "G502 X LIGHTSPEED");
        assert_eq!(
            list[0].via,
            Via::Receiver {
                product: "USB Receiver".to_owned(),
                slot: 1
            }
        );
        assert_eq!(list[0].power, Power::Battery(status(87)));
        assert_eq!(list[1].name, "Device in slot 2");
        assert_eq!(list[1].power, Power::NoAnswer);
        assert_eq!(list[2].kind, Some(DeviceType::Headset));
        assert_eq!(list[2].power, Power::HeadsetOff);
    }

    #[test]
    fn a_mouse_of_the_base_has_the_name_of_the_base() {
        use rigsapp_hid::fake::SimulatedMouse;

        let db = DeviceDb::builtin().unwrap();
        // The G502 LIGHTSPEED: its own name is not the one of the base, its IDs tell.
        let told = |index: u8, product_id: u16, kind| {
            let mut mouse = SimulatedMouse::g502x();
            mouse.name = "G502 LIGHTSPEED Wireless Gaming Mouse".to_owned();
            mouse.product_ids = Some([0x407F, 0xC08D]);
            let mut device = Hidpp20Device::new(mouse, DEVICE_INDEX_CORDED);
            let name = "G502 LIGHTSPEED Wireless Gaming Mouse";
            let mut found = Found::new(index, answered(BatteryReading::Status(status(79)), name, kind));
            if let FoundState::Answered { battery_source, .. } = &mut found.state {
                *battery_source = Some(BatterySource {
                    feature: feature::UNIFIED_BATTERY,
                    index: 6,
                    has_percentage: true,
                });
            }
            identify(&mut device, &db, product_id, &mut found);
            (found.model, found.unit)
        };
        let known = Some("G502 LIGHTSPEED".to_owned());
        assert_eq!(
            told(1, 0xC539, DeviceType::Mouse),
            (known.clone(), Some("12345678".to_owned()))
        );
        assert_eq!(told(DEVICE_INDEX_CORDED, 0xC08D, DeviceType::Mouse).0, known);
        assert_eq!(told(1, 0xC539, DeviceType::Headset).0, None);
    }
}
