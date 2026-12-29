//! Locating the collection these headsets (or their dongles) speak on.

use super::{REPORT_ADDRESSED, REPORT_PLAIN};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::transport::TransportError;

pub const USAGE_PAGE: u16 = 0xFFA0;
const LOGITECH: u16 = 0x046D;

#[derive(Debug, Clone)]
pub struct CenturionEndpoint {
    pub product_id: u16,
    /// What the dongle or the headset calls itself over USB.
    pub product: Option<String>,
    pub path: String,
}

impl CenturionEndpoint {
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        // Which of the two it takes is not known before asking.
        HidTransport::open(&[CollectionSpec {
            path: &self.path,
            output_report_ids: &[REPORT_PLAIN, REPORT_ADDRESSED],
        }])
    }
}

/// The endpoints among the devices in `list`.
pub fn find_endpoints(list: &HidList) -> Vec<CenturionEndpoint> {
    list.collections()
        .filter(|info| info.vendor_id == LOGITECH && info.usage_page == USAGE_PAGE)
        .map(|info| CenturionEndpoint {
            product_id: info.product_id,
            product: info.product.clone(),
            path: info.path.clone(),
        })
        .collect()
}
