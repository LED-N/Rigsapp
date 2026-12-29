//! Finding the SteelSeries mice plugged in. Only the collection SteelSeries made for its own
//! program is opened, never the mouse's nor the keyboard's.

use super::VENDOR_ID;
use super::models::{self, Link, Model};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList};
use crate::steelseries_apex::{USAGE, USAGE_PAGE};
use crate::transport::TransportError;

#[derive(Debug, Clone)]
pub struct RivalEndpoint {
    pub model: &'static Model,
    pub link: Link,
    pub path: String,
    pub product_id: u16,
    pub instance: String,
}

impl RivalEndpoint {
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        HidTransport::open(&[CollectionSpec {
            path: &self.path,
            output_report_ids: &[0],
        }])
    }
}

fn is_ours(info: &Collection) -> bool {
    info.vendor_id == VENDOR_ID && (info.usage_page, info.usage) == (USAGE_PAGE, USAGE)
}

/// The receivers first: the same mouse by its cable, read last, takes its place.
pub fn find_endpoints(list: &HidList) -> Vec<RivalEndpoint> {
    let mut found: Vec<RivalEndpoint> = list
        .collections
        .iter()
        .filter(|info| is_ours(info))
        .filter_map(|info| {
            let (model, link) = models::model(info.product_id)?;
            Some(RivalEndpoint {
                model,
                link,
                path: info.path.clone(),
                product_id: info.product_id,
                instance: info.instance().to_owned(),
            })
        })
        .collect();
    found.sort_by_key(|endpoint| (endpoint.link == Link::Cable, endpoint.path.clone()));
    found
}

/// The SteelSeries devices with such a collection that nothing here knows: `(product id, name)`.
pub fn unknown(list: &HidList, is_known: impl Fn(u16) -> bool) -> Vec<(u16, String)> {
    let mut found: Vec<(u16, String)> = list
        .collections
        .iter()
        .filter(|info| is_ours(info) && models::model(info.product_id).is_none() && !is_known(info.product_id))
        .map(|info| (info.product_id, info.product.clone().unwrap_or_default()))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}
