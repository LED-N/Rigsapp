use super::{Board, REPORT_ID};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::transport::TransportError;

/// SteelSeries.
pub const VENDOR: u16 = 0x1038;
pub const USAGE_PAGE: u16 = 0xFFC0;
pub const USAGE: u16 = 0x0001;

/// The control collection of one keyboard.
#[derive(Debug, Clone)]
pub struct ApexEndpoint {
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
    pub interface_number: i32,
    pub path: String,
}

impl ApexEndpoint {
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        HidTransport::open(&[CollectionSpec {
            path: &self.path,
            output_report_ids: &[REPORT_ID],
        }])
    }
}

/// Leaves out the receiver of a wireless keyboard plugged in by its cable: it is one keyboard,
/// which answers by its cable then.
pub fn without_idle_receivers(list: &mut HidList) {
    let plugged: Vec<u16> = list
        .collections()
        .filter(|info| info.vendor_id == VENDOR)
        .map(|info| info.product_id)
        .collect();
    list.retain(|info| {
        let cable = Board::of(info.product_id).and_then(|board| board.cable);
        info.vendor_id != VENDOR || cable.is_none_or(|cable| !plugged.contains(&cable))
    });
}

/// The control collections of the keyboards with this USB ID, among the devices in `list`.
pub fn find_endpoints(list: &HidList, vendor_id: u16, product_id: u16) -> Vec<ApexEndpoint> {
    list.collections()
        .filter(|info| {
            (info.vendor_id, info.product_id) == (vendor_id, product_id)
                && (info.usage_page, info.usage) == (USAGE_PAGE, USAGE)
        })
        .map(|info| ApexEndpoint {
            vendor_id,
            product_id,
            serial: info.serial.clone(),
            interface_number: info.interface_number,
            path: info.path.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Collection;

    #[test]
    fn a_wireless_keyboard_by_its_cable_is_one_keyboard() {
        let of = |product| Collection::sample((VENDOR, product), (USAGE_PAGE, USAGE), 1, "apex", "p");
        let left = |products: &[u16]| {
            let mut list = HidList::from_collections(products.iter().map(|&product| of(product)).collect());
            without_idle_receivers(&mut list);
            list.collections().map(|info| info.product_id).collect::<Vec<_>>()
        };
        assert_eq!(left(&[0x1644, 0x1646, 0x1642]), [0x1646, 0x1642]);
        assert_eq!(left(&[0x1644, 0x1642, 0x1632]), [0x1644, 0x1642, 0x1632]);
    }

    /// The collections of an Apex Pro TKL Gen 3 as Windows lists them.
    #[test]
    fn finds_the_control_collection_only() {
        const APEX: (u16, u16) = (0x1038, 0x1642);
        let collection = |usages, interface, path| Collection::sample(APEX, usages, interface, "apex", path);
        let list = HidList {
            collections: vec![
                collection((0x0001, 0x0006), 0, "keyboard"),
                collection((0xFFC0, 0x0001), 1, "control"),
                collection((0x0001, 0x0006), 2, "all keys"),
                collection((0x000C, 0x0001), 3, "media keys"),
                collection((0x0001, 0x0002), 3, "mouse"),
                collection((0xFFC1, 0x0001), 4, "notifications"),
            ],
        };
        let found = find_endpoints(&list, APEX.0, APEX.1);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].path.as_str(), found[0].interface_number), ("control", 1));
        assert!(find_endpoints(&list, 0x1038, 0x1644).is_empty());
    }
}
