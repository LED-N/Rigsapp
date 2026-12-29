//! Locating the HID++ collections of a device among the system's HID collections.
//!
//! HID++ uses the vendor usage page 0xFF00: usage 0x0001 carries short reports (0x10),
//! usage 0x0002 long reports (0x11). On Windows each one is a separate collection with
//! its own path. The older gaming keyboards have them on page 0xFF43. Keyboard and mouse collections are never opened (principle 2).

use super::report::{REPORT_ID_LONG, REPORT_ID_SHORT, REPORT_ID_VERY_LONG};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::transport::TransportError;

pub const HIDPP_USAGE_PAGE: u16 = 0xFF00;
pub const HIDPP_USAGE_SHORT: u16 = 0x0001;
pub const HIDPP_USAGE_LONG: u16 = 0x0002;
/// The page of the devices connected over Bluetooth, of the gaming keyboards on a cable and of some
/// headsets (from the documentation of other projects: not seen here). The high byte of a usage says
/// which reports the device has, the low one which of them this collection carries.
const OTHER_USAGE_PAGE: u16 = 0xFF43;

/// Whether a collection of a Logitech device may speak HID++.
pub fn is_hidpp(usage_page: u16, usage: u16) -> bool {
    usage_page == HIDPP_USAGE_PAGE || (usage_page == OTHER_USAGE_PAGE && reports_of(usage_page, usage).is_some())
}

/// The reports a collection carries, by their ID.
fn reports_of(usage_page: u16, usage: u16) -> Option<u8> {
    match (usage_page, usage) {
        (HIDPP_USAGE_PAGE, HIDPP_USAGE_SHORT) => Some(REPORT_ID_SHORT),
        (HIDPP_USAGE_PAGE, HIDPP_USAGE_LONG) => Some(REPORT_ID_LONG),
        (OTHER_USAGE_PAGE, _) if usage >> 8 != 0 => match usage & 0xFF {
            0x01 => Some(REPORT_ID_SHORT),
            0x02 => Some(REPORT_ID_LONG),
            0x04 => Some(REPORT_ID_VERY_LONG),
            _ => None,
        },
        _ => None,
    }
}

/// Logitech's webcams. Some (the Brio 300, 046D:0942) have a collection on HID++'s page and
/// usage that speaks something else, in reports of 5 bytes: it is never opened as HID++.
/// Logitech gives its webcams the product IDs 0x08xx and 0x09xx, and no HID++ device is there.
pub fn is_webcam(vendor_id: u16, product_id: u16) -> bool {
    vendor_id == 0x046D && matches!(product_id >> 8, 0x08 | 0x09)
}

/// The HID++ collections of one interface of one physical device.
#[derive(Debug, Clone)]
pub struct HidppEndpoint {
    pub vendor_id: u16,
    pub product_id: u16,
    pub interface_number: i32,
    pub product: Option<String>,
    pub short_path: Option<String>,
    pub long_path: Option<String>,
    /// The colours of the older keyboards' keys go there.
    pub very_long_path: Option<String>,
    /// The USB device it is on ([`Collection::device`](crate::listing::Collection::device)).
    device: Option<String>,
}

impl HidppEndpoint {
    fn path_of(&self, reports: u8) -> &Option<String> {
        match reports {
            REPORT_ID_SHORT => &self.short_path,
            REPORT_ID_LONG => &self.long_path,
            _ => &self.very_long_path,
        }
    }

    fn path_mut(&mut self, reports: u8) -> &mut Option<String> {
        match reports {
            REPORT_ID_SHORT => &mut self.short_path,
            REPORT_ID_LONG => &mut self.long_path,
            _ => &mut self.very_long_path,
        }
    }

    /// Opens the endpoint's collections as one transport.
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        let mut collections = Vec::with_capacity(3);
        if let Some(path) = &self.short_path {
            collections.push(CollectionSpec {
                path,
                output_report_ids: &[REPORT_ID_SHORT],
            });
        }
        if let Some(path) = &self.long_path {
            collections.push(CollectionSpec {
                path,
                output_report_ids: &[REPORT_ID_LONG],
            });
        }
        if let Some(path) = &self.very_long_path {
            collections.push(CollectionSpec {
                path,
                output_report_ids: &[REPORT_ID_VERY_LONG],
            });
        }
        HidTransport::open(&collections)
    }
}

/// HID++ endpoints of the devices with this USB ID, among the devices in `list`.
///
/// Collections are grouped by USB device and interface.
pub fn find_endpoints(list: &HidList, vendor_id: u16, product_id: u16) -> Vec<HidppEndpoint> {
    let mut endpoints: Vec<HidppEndpoint> = Vec::new();
    if is_webcam(vendor_id, product_id) {
        return endpoints;
    }
    let collections = list.collections().filter(|info| {
        info.vendor_id == vendor_id && info.product_id == product_id && is_hidpp(info.usage_page, info.usage)
    });
    for info in collections {
        let Some(reports) = reports_of(info.usage_page, info.usage) else {
            continue;
        };
        let existing = endpoints.iter().position(|endpoint| {
            endpoint.interface_number == info.interface_number
                && endpoint.device == info.device
                && endpoint.path_of(reports).is_none()
        });
        let index = match existing {
            Some(index) => index,
            None => {
                endpoints.push(HidppEndpoint {
                    vendor_id,
                    product_id,
                    interface_number: info.interface_number,
                    product: info.product.clone(),
                    short_path: None,
                    long_path: None,
                    very_long_path: None,
                    device: info.device.clone(),
                });
                endpoints.len() - 1
            }
        };
        *endpoints[index].path_mut(reports) = Some(info.path.clone());
    }
    endpoints
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Collection;

    #[test]
    fn a_webcam_is_not_a_hidpp_device() {
        const BRIO_300: (u16, u16) = (0x046D, 0x0942);
        let list = HidList {
            collections: vec![Collection::sample(BRIO_300, (0xFF00, 0x0001), 4, "brio", "brio")],
        };
        assert!(find_endpoints(&list, BRIO_300.0, BRIO_300.1).is_empty());
        // The G502 HERO, a receiver, a headset's dongle.
        for product in [0xC08B, 0xC547, 0x0ABA] {
            assert!(!is_webcam(0x046D, product));
        }
        assert!(!is_webcam(0x03F0, 0x098D));
    }

    #[test]
    fn an_older_keyboard_has_its_collections_on_another_page() {
        const G810: (u16, u16) = (0x046D, 0xC337);
        let collection = |usages, path| Collection::sample(G810, usages, 1, "g810", path);
        let list = HidList {
            collections: vec![
                collection((0xFF43, 0x0604), "colours"),
                collection((0xFF43, 0x0602), "long"),
                collection((0x0001, 0x0080), "power keys"),
                collection((0xFF43, 0x0000), "something else"),
            ],
        };
        let endpoints = find_endpoints(&list, G810.0, G810.1);
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].short_path, None);
        assert_eq!(endpoints[0].long_path.as_deref(), Some("long"));
        assert_eq!(endpoints[0].very_long_path.as_deref(), Some("colours"));
    }

    #[test]
    fn two_identical_mice_are_two_endpoints() {
        const G502: (u16, u16) = (0x046D, 0xC08B);
        let collection = |usages, interface, device, path| Collection::sample(G502, usages, interface, device, path);
        let list = HidList {
            collections: vec![
                // The keyboard collection and the Dynamic Lighting one are left alone.
                collection((0x0001, 0x0006), 1, "first", "keyboard"),
                collection((0xFF00, 0x0002), 1, "first", "first long"),
                collection((0xFF00, 0x0002), 1, "second", "second long"),
                collection((0xFF00, 0x0001), 1, "second", "second short"),
                collection((0xFF00, 0x0001), 1, "first", "first short"),
                collection((0x0059, 0x0001), -1, "first", "lighting"),
                Collection::sample((0x046D, 0xC547), (0xFF00, 0x0001), 2, "receiver", "receiver"),
            ],
        };
        let endpoints = find_endpoints(&list, G502.0, G502.1);
        let paths: Vec<_> = endpoints
            .iter()
            .map(|endpoint| (endpoint.short_path.as_deref(), endpoint.long_path.as_deref()))
            .collect();
        assert_eq!(
            paths,
            [
                (Some("first short"), Some("first long")),
                (Some("second short"), Some("second long"))
            ]
        );
    }
}
