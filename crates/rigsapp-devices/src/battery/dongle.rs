use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::hyperx::{self, Dongle, DongleCollection, DongleEndpoint};
use rigsapp_hid::listing::{HidList, Wanted};
use rigsapp_hid::logitech_hidpp20::DeviceType;

use super::{BatteryReading, EndpointKey, Power, Via, Wireless};
use crate::Error;

/// A dongle, and what reading its headset gave.
#[derive(Debug, Clone)]
pub struct ScannedDongle {
    pub key: EndpointKey,
    pub product_id: u16,
    /// The headset's name, from Rigsapp's list of dongles.
    pub name: String,
    /// What the dongle calls itself.
    pub product: Option<String>,
    /// The collection the requests went to ("usage page:usage").
    pub usage: String,
    /// The dongle took the requests only as feature reports.
    pub by_feature: bool,
    /// The dongle let its output reports hang, and took them through the control channel.
    pub by_control: bool,
    pub reading: Result<BatteryReading, String>,
    /// The replies, raw, in order.
    pub replies: Vec<Vec<u8>>,
}

impl ScannedDongle {
    /// The product string, or the USB IDs when there is none.
    pub fn product_label(&self) -> String {
        self.product
            .clone()
            .unwrap_or_else(|| format!("{:04X}:{:04X}", hyperx::VENDOR_ID, self.product_id))
    }
}

/// The dongles Rigsapp knows, to list.
pub(crate) fn wanted() -> impl Iterator<Item = Wanted> {
    hyperx::DONGLES
        .iter()
        .map(|model| Wanted::product(hyperx::VENDOR_ID, model.product_id))
}

/// Every known HyperX dongle plugged in, its headset read now, and every collection of these
/// dongles (for the report: the one Rigsapp needs may be missing).
pub fn scan_hyperx() -> Result<(Vec<ScannedDongle>, Vec<DongleCollection>), Error> {
    let list = HidList::of(wanted())?;
    let dongles = hyperx::find_dongles(&list).iter().map(scan_dongle).collect();
    Ok((dongles, hyperx::collections(&list)))
}

pub(super) fn scan_dongle(endpoint: &DongleEndpoint) -> ScannedDongle {
    let (reading, replies, by_feature, by_control) = match endpoint.open() {
        Err(error) => (Err(error.to_string()), Vec::new(), false, false),
        Ok(transport) => {
            let mut dongle = Dongle::new(transport, endpoint.dialect());
            let reading = dongle.read().map_err(|error| error.to_string());
            (
                reading,
                dongle.last_replies().to_vec(),
                dongle.by_feature(),
                dongle.by_control(),
            )
        }
    };
    ScannedDongle {
        key: endpoint.key(),
        product_id: endpoint.model.product_id,
        name: endpoint.model.name.to_owned(),
        product: endpoint.product.clone(),
        usage: endpoint.usage(),
        by_feature,
        by_control,
        reading,
        replies,
    }
}

/// The headsets of the dongles [`scan_hyperx`] found, as the CLI lists them.
pub fn dongle_wireless(dongles: &[ScannedDongle]) -> Vec<Wireless> {
    dongles
        .iter()
        .map(|dongle| Wireless {
            name: dongle.name.clone(),
            kind: Some(DeviceType::Headset),
            via: Via::Direct {
                product: dongle.product_label(),
            },
            power: match &dongle.reading {
                Ok(BatteryReading::Status(status)) => Power::Battery(*status),
                Ok(BatteryReading::HeadsetOff) => Power::HeadsetOff,
                Ok(BatteryReading::NoBattery) => Power::Failed("no battery".to_owned()),
                Err(error) => Power::Failed(error.clone()),
            },
        })
        .collect()
}

/// The dongle `key`, opened again.
pub(super) fn open_dongle(key: &str) -> Result<Dongle<HidTransport>, Error> {
    let list = HidList::of(wanted())?;
    let endpoint = hyperx::find_dongles(&list)
        .into_iter()
        .find(|endpoint| endpoint.key() == key)
        .ok_or("the dongle is no longer plugged in")?;
    Ok(Dongle::new(endpoint.open()?, endpoint.dialect()))
}
