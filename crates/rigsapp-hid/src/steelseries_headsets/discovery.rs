//! Finding the Arctis headsets plugged in, or their dongles. Only the collection SteelSeries made
//! for its own program is opened.

use super::models::{self, Channel, Model};
use super::screen::{self, StationScreen};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList};
use crate::steelseries_apex::{USAGE, USAGE_PAGE};
use crate::steelseries_mice::VENDOR_ID;
use crate::transport::TransportError;

/// The pages a maker gives its own meaning: never a keyboard nor a mouse.
const VENDOR_PAGES: u16 = 0xFF00;

#[derive(Debug, Clone)]
pub struct ArctisEndpoint {
    pub model: &'static Model,
    pub path: String,
    pub product_id: u16,
    pub instance: String,
    /// The collection of its station's screen, for those that have one.
    pub screen: Option<String>,
}

impl ArctisEndpoint {
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        HidTransport::open(&[CollectionSpec {
            path: &self.path,
            output_report_ids: &[self.model.report_id],
        }])
    }

    /// The screen of its station; `None`: it has none.
    pub fn open_screen(&self) -> Option<Result<StationScreen<HidTransport>, TransportError>> {
        let transport = HidTransport::open(&[CollectionSpec {
            path: self.screen.as_deref()?,
            output_report_ids: &[self.model.report_id],
        }]);
        Some(transport.map(|transport| StationScreen::new(transport, self.model.report_id)))
    }
}

/// Some dongles have a second such collection, on a later interface, that only tells news: the
/// first one takes the commands.
pub fn find_endpoints(list: &HidList) -> Vec<ArctisEndpoint> {
    let mut ours: Vec<_> = list
        .collections
        .iter()
        .filter(|info| info.vendor_id == VENDOR_ID && info.usage_page >= VENDOR_PAGES)
        .filter_map(|info| Some((models::model(info.product_id)?, info)))
        .filter(|(model, info)| match model.channel {
            Channel::Usual => (info.usage_page, info.usage) == (USAGE_PAGE, USAGE),
            Channel::Interface(number) => info.interface_number == number,
        })
        .collect();
    ours.sort_by_key(|(_, info)| (info.instance().to_owned(), info.interface_number, info.path.clone()));
    ours.dedup_by_key(|(_, info)| info.instance().to_owned());
    ours.into_iter()
        .map(|(model, info)| ArctisEndpoint {
            model,
            path: info.path.clone(),
            product_id: info.product_id,
            instance: info.instance().to_owned(),
            screen: screen_of(list, info),
        })
        .collect()
}

fn screen_of(list: &HidList, headset: &Collection) -> Option<String> {
    let is_screen = |info: &&Collection| {
        info.vendor_id == VENDOR_ID
            && info.instance() == headset.instance()
            && info.interface_number == headset.interface_number
            && (info.usage_page, info.usage) == (USAGE_PAGE, USAGE)
    };
    screen::has_screen(headset.product_id)
        .then(|| list.collections.iter().find(is_screen))?
        .map(|info| info.path.clone())
}
