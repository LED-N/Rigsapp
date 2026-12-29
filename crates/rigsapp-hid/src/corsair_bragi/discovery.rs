//! Finding the Corsair devices and receivers plugged in. Only their two vendor-defined
//! collections are opened: the one that takes requests, and the one that tells what happens.

use super::models::{self, Model, Receiver};
use super::{Dialect, VENDOR_ID};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList};
use crate::transport::TransportError;

const PAGE: u16 = 0xFF42;
const REQUESTS: u16 = 1;
const EVENTS: u16 = 2;

/// Of the mice of before: the collection that takes packets, as on their keyboards, and the page
/// of the one that tells the buttons.
const EARLY: (u16, u16) = (0xFFC2, 0x0004);
const EARLY_EVENTS: u16 = 0xFFC0;
const EARLY_EVENTS_INTERFACE: i32 = 0;
const EARLY_HEADSET_INTERFACE: i32 = 3;

/// What is plugged in.
#[derive(Clone)]
pub struct BragiEndpoint {
    /// Its model, unless it is a receiver.
    pub model: Option<&'static Model>,
    pub receiver: Option<&'static Receiver>,
    /// The collection that takes requests.
    pub path: String,
    /// The one that tells what happens; a headset may tell it on the first.
    pub events: Option<String>,
    pub product_id: u16,
    /// The same for all the collections of one device.
    pub instance: String,
    /// What it calls itself.
    pub product: Option<String>,
}

impl BragiEndpoint {
    /// Of its own requests.
    pub fn dialect(&self) -> Dialect {
        match (self.receiver, self.model) {
            (Some(receiver), _) => receiver.dialects.0,
            (None, Some(model)) => model.dialect,
            (None, None) => Dialect::Older,
        }
    }

    pub fn open(&self) -> Result<HidTransport, TransportError> {
        HidTransport::open(&[CollectionSpec {
            path: &self.path,
            output_report_ids: self.dialect().report_ids(),
        }])
    }

    /// Only to listen.
    pub fn open_events(&self) -> Result<HidTransport, TransportError> {
        HidTransport::open(&[CollectionSpec {
            path: self.events.as_deref().unwrap_or(&self.path),
            output_report_ids: &[],
        }])
    }
}

pub fn find_endpoints(list: &HidList) -> Vec<BragiEndpoint> {
    let ours = |usage: u16| {
        list.collections
            .iter()
            .filter(move |info| info.vendor_id == VENDOR_ID && (info.usage_page, info.usage) == (PAGE, usage))
    };
    let mut found: Vec<BragiEndpoint> = ours(REQUESTS)
        .filter_map(|info| {
            let receiver = models::receiver(info.product_id);
            let model = models::model(info.product_id).filter(|_| receiver.is_none());
            (receiver.is_some() || model.is_some()).then_some(())?;
            let events = ours(EVENTS).find(|other| other.instance() == info.instance());
            Some(BragiEndpoint {
                model,
                receiver,
                path: info.path.clone(),
                events: events.map(|other| other.path.clone()),
                product_id: info.product_id,
                instance: info.instance().to_owned(),
                product: info.product.clone(),
            })
        })
        .collect();
    found.extend(early(list));
    found.sort_by(|a, b| (&a.instance, &a.path).cmp(&(&b.instance, &b.path)));
    found
}

/// The devices of before Bragi. Their documentation tells the interface, not always the collection:
/// only vendor-defined ones are looked at.
fn early(list: &HidList) -> Vec<BragiEndpoint> {
    let mut found: Vec<BragiEndpoint> = Vec::new();
    for info in &list.collections {
        let Some(model) = models::model(info.product_id)
            .filter(|model| model.dialect.is_early() && info.vendor_id == VENDOR_ID && info.usage_page >= 0xFF00)
        else {
            continue;
        };
        if found.iter().any(|known| known.instance == info.instance()) {
            continue;
        }
        let siblings = || {
            list.collections
                .iter()
                .filter(|other| other.instance() == info.instance() && other.usage_page >= 0xFF00)
        };
        let headset = model.dialect == Dialect::EarlyHeadset;
        let requests = if headset {
            siblings().find(|other| other.interface_number == EARLY_HEADSET_INTERFACE)
        } else {
            let takes_packets = |other: &&Collection| (other.usage_page, other.usage) == EARLY;
            siblings()
                .find(takes_packets)
                .or_else(|| siblings().max_by_key(|other| other.interface_number))
        };
        let Some(requests) = requests else { continue };
        let events = siblings()
            .filter(|other| !headset && other.interface_number == EARLY_EVENTS_INTERFACE)
            .find(|other| other.usage_page == EARLY_EVENTS);
        found.push(BragiEndpoint {
            model: Some(model),
            receiver: None,
            path: requests.path.clone(),
            events: events.map(|other| other.path.clone()),
            product_id: info.product_id,
            instance: info.instance().to_owned(),
            product: info.product.clone(),
        });
    }
    found
}

/// The Corsair devices plugged in that this protocol does not reach: `(product id, name)`.
pub fn unknown(list: &HidList) -> Vec<(u16, String)> {
    let reached = find_endpoints(list);
    let mut found: Vec<(u16, String)> = list
        .collections
        .iter()
        .filter(|info| info.vendor_id == VENDOR_ID && info.usage_page >= 0xFF00)
        .filter(|info| reached.iter().all(|endpoint| endpoint.instance != info.instance()))
        .map(|info| (info.product_id, info.product.clone().unwrap_or_default()))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}
