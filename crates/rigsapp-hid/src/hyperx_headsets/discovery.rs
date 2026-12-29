//! Finding the dongles of these headsets. The documentation does not say which of their
//! collections takes the commands: those that HyperX made for its own program are tried in turn,
//! and no other is ever opened.

use super::models::{self, Model};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::transport::TransportError;

const VENDOR_PAGES: u16 = 0xFF00;

#[derive(Debug, Clone)]
pub struct CloudEndpoint {
    pub model: &'static Model,
    /// Its vendor collections, by interface.
    pub paths: Vec<String>,
    pub vendor_id: u16,
    pub product_id: u16,
    pub instance: String,
}

impl CloudEndpoint {
    /// The one that tells the dongle apart.
    pub fn path(&self) -> &str {
        &self.paths[0]
    }

    /// Everything open to be read, and the commands sent to the collection of this number.
    pub fn open(&self, writer: usize) -> Result<HidTransport, TransportError> {
        let taken = [self.model.dialect.ask[0]];
        let specs: Vec<CollectionSpec> = self
            .paths
            .iter()
            .enumerate()
            .map(|(at, path)| CollectionSpec {
                path,
                output_report_ids: if at == writer { &taken } else { &[] },
            })
            .collect();
        HidTransport::open(&specs)
    }
}

pub fn find_endpoints(list: &HidList) -> Vec<CloudEndpoint> {
    let mut ours: Vec<_> = list
        .collections
        .iter()
        .filter(|info| info.usage_page >= VENDOR_PAGES)
        .filter_map(|info| Some((models::of(info.vendor_id, info.product_id)?, info)))
        .collect();
    ours.sort_by_key(|(_, info)| (info.instance().to_owned(), info.interface_number, info.path.clone()));
    let mut found: Vec<CloudEndpoint> = Vec::new();
    for (model, info) in ours {
        match found.last_mut() {
            Some(last) if last.instance == info.instance() => last.paths.push(info.path.clone()),
            _ => found.push(CloudEndpoint {
                model,
                paths: vec![info.path.clone()],
                vendor_id: info.vendor_id,
                product_id: info.product_id,
                instance: info.instance().to_owned(),
            }),
        }
    }
    found
}
