//! Locating the control collection of a STREAK.
//!
//! On interface 1 (interface 0 is the keyboard itself, never opened: principle 2). Its usage is
//! not documented: any vendor-defined page (0xFF00 and above) of that interface is taken, and
//! nothing else is. `rigsapp-cli list --all` tells the page if it is another one.

use super::REPORT_ID;
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::transport::TransportError;

const INTERFACE: i32 = 1;
const VENDOR_PAGES: u16 = 0xFF00;

/// The control collection of one keyboard.
#[derive(Debug, Clone)]
pub struct StreakEndpoint {
    pub usage_page: u16,
    pub usage: u16,
    pub serial: Option<String>,
    /// The version it gives USB.
    pub revision: Option<u16>,
    pub path: String,
}

impl StreakEndpoint {
    /// "1.05"; the keyboard is not asked.
    pub fn usb_version(&self) -> Option<String> {
        self.revision.map(|bcd| format!("{:X}.{:02X}", bcd >> 8, bcd & 0xFF))
    }

    pub fn open(&self) -> Result<HidTransport, TransportError> {
        HidTransport::open(&[CollectionSpec {
            path: &self.path,
            output_report_ids: &[REPORT_ID],
        }])
    }
}

/// The control collections of the keyboards with this USB ID, among the devices in `list`.
pub fn find_endpoints(list: &HidList, vendor_id: u16, product_id: u16) -> Vec<StreakEndpoint> {
    list.collections()
        .filter(|info| {
            (info.vendor_id, info.product_id) == (vendor_id, product_id)
                && info.interface_number == INTERFACE
                && info.usage_page >= VENDOR_PAGES
        })
        .map(|info| StreakEndpoint {
            usage_page: info.usage_page,
            usage: info.usage,
            serial: info.serial.clone(),
            revision: info.revision,
            path: info.path.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Collection;

    #[test]
    fn takes_the_vendor_collection_of_interface_1_only() {
        const ID: (u16, u16) = (0x2F0E, 0x0102);
        let list = HidList {
            collections: vec![
                Collection::sample(ID, (0x0001, 0x0006), 0, "usb-1", "keyboard"),
                Collection::sample(ID, (0xFF01, 0x0001), 0, "usb-1", "elsewhere"),
                Collection::sample(ID, (0x000C, 0x0001), 1, "usb-1", "media"),
                Collection::sample(ID, (0xFF00, 0x0001), 1, "usb-1", "control"),
                Collection::sample((0x2F0E, 0x0101), (0xFF00, 0x0001), 1, "usb-2", "other"),
            ],
        };
        let found = find_endpoints(&list, ID.0, ID.1);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].path.as_str(), found[0].usage_page), ("control", 0xFF00));
        let endpoint = StreakEndpoint {
            revision: Some(0x0105),
            ..found[0].clone()
        };
        assert_eq!(endpoint.usb_version().as_deref(), Some("1.05"));
    }
}
