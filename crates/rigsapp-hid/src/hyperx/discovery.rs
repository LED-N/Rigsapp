//! Locating the collections of a HyperX dongle.
//!
//! The documentation names interface 3 (`MI_03`), its first collection (`Col01`), but not its
//! usage page. Rigsapp opens only the vendor-defined collections of that interface (usage
//! page 0xFF00 and above), never the headset's audio controls or anything else (principle 2),
//! and probes nothing: a dongle without such a collection is listed by [`collections`], for
//! the report and the log, and left alone.

use super::{Dialect, INTERFACE, Model, VENDOR_ID, model};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::transport::TransportError;

/// The first vendor-defined usage page.
const VENDOR_PAGES: u16 = 0xFF00;

/// The vendor collections of one dongle's interface 3.
#[derive(Debug, Clone)]
pub struct DongleEndpoint {
    /// The headset, from Rigsapp's list ([`super::DONGLES`]).
    pub model: &'static Model,
    /// What the dongle calls itself.
    pub product: Option<String>,
    pub serial: Option<String>,
    /// The collections, `Col01` first: the requests go to the first one.
    pub collections: Vec<(String, u16, u16)>,
    /// The USB device ([`Collection::device`](crate::listing::Collection::device)).
    device: Option<String>,
}

impl DongleEndpoint {
    pub fn dialect(&self) -> Dialect {
        self.model.dialect
    }

    /// The first collection's path: names the dongle in the service.
    pub fn key(&self) -> String {
        self.collections
            .first()
            .map(|(path, _, _)| path.clone())
            .unwrap_or_default()
    }

    /// The collection that takes the requests: "usage page:usage".
    pub fn usage(&self) -> String {
        self.collections
            .first()
            .map(|&(_, page, usage)| format!("{page:04X}:{usage:04X}"))
            .unwrap_or_default()
    }

    /// Opens the collections as one transport: requests go to the first one, replies are
    /// read from all of them.
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        let taken = [self.dialect().report_id()];
        let specs: Vec<CollectionSpec> = self
            .collections
            .iter()
            .enumerate()
            .map(|(position, (path, _, _))| CollectionSpec {
                path,
                output_report_ids: if position == 0 { &taken } else { &[] },
            })
            .collect();
        HidTransport::open(&specs)
    }
}

/// One collection of a known dongle, whatever its interface: for the report and the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DongleCollection {
    pub product_id: u16,
    pub product: Option<String>,
    pub interface_number: i32,
    pub usage_page: u16,
    pub usage: u16,
    pub path: String,
}

/// Every collection of the known dongles among the devices in `list`.
pub fn collections(list: &HidList) -> Vec<DongleCollection> {
    let mut found: Vec<DongleCollection> = Vec::new();
    for info in list.collections() {
        if info.vendor_id != VENDOR_ID || model(info.product_id).is_none() {
            continue;
        }
        found.push(DongleCollection {
            product_id: info.product_id,
            product: info.product.clone(),
            interface_number: info.interface_number,
            usage_page: info.usage_page,
            usage: info.usage,
            path: info.path.clone(),
        });
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// The known dongles plugged in, with their vendor collections on interface 3 (grouped by USB
/// device).
pub fn find_dongles(list: &HidList) -> Vec<DongleEndpoint> {
    let mut dongles: Vec<DongleEndpoint> = Vec::new();
    for info in list.collections() {
        if info.vendor_id != VENDOR_ID || info.interface_number != INTERFACE || info.usage_page < VENDOR_PAGES {
            continue;
        }
        let Some(model) = model(info.product_id) else {
            continue;
        };
        let position = dongles
            .iter()
            .position(|dongle| dongle.model == model && dongle.device == info.device);
        let dongle = match position {
            Some(position) => &mut dongles[position],
            None => {
                dongles.push(DongleEndpoint {
                    model,
                    product: info.product.clone(),
                    serial: info.serial.clone(),
                    collections: Vec::new(),
                    device: info.device.clone(),
                });
                dongles.last_mut().expect("just pushed")
            }
        };
        dongle
            .collections
            .push((info.path.clone(), info.usage_page, info.usage));
    }
    for dongle in &mut dongles {
        // `Col01` before `Col02`: the paths differ only there.
        dongle.collections.sort_by(|a, b| a.0.cmp(&b.0));
    }
    dongles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Collection;

    #[test]
    fn a_dongle_keeps_its_vendor_collections_in_order() {
        let ids = (VENDOR_ID, super::super::DONGLES[0].product_id);
        let collection = |usages, interface, device, path| Collection::sample(ids, usages, interface, device, path);
        let list = HidList {
            collections: vec![
                collection((0x000C, 0x0001), 3, "dongle", "consumer"),
                collection((0xFF13, 0x0002), 3, "dongle", "Col03"),
                collection((0xFF13, 0x0001), 3, "dongle", "Col02"),
                collection((0xFF00, 0x0001), 2, "dongle", "other interface"),
                collection((0xFF13, 0x0001), 3, "another", "Col02 of another"),
            ],
        };
        let dongles = find_dongles(&list);
        assert_eq!(dongles.len(), 2);
        assert_eq!(dongles[0].key(), "Col02");
        assert_eq!(dongles[0].usage(), "FF13:0001");
        assert_eq!(dongles[0].collections.len(), 2);
        assert_eq!(collections(&list).len(), 5);
    }
}
