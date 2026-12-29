use super::models::{self, Model};
use super::{REPORT_LEN, VENDOR_ID, headset};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList};
use crate::transport::TransportError;

const VENDOR_PAGES: u16 = 0xFF00;

/// What a collection belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A mouse, a keyboard, a keypad.
    Device(&'static Model),
    BlackShark,
}

impl Kind {
    fn of(product_id: u16) -> Option<Self> {
        if headset::PRODUCTS.contains(&product_id) {
            return Some(Self::BlackShark);
        }
        models::model(product_id).map(Self::Device)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Device(model) => model.name,
            Self::BlackShark => headset::NAME,
        }
    }
}

/// A collection of a known device: one of them is where it listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RazerEndpoint {
    pub kind: Kind,
    pub path: String,
    pub usage_page: u16,
    pub usage: u16,
    pub product_id: u16,
    /// The same for all the collections of one device.
    pub instance: String,
}

impl RazerEndpoint {
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        match self.kind {
            Kind::Device(_) => HidTransport::settings_only(&self.path, REPORT_LEN + 1),
            Kind::BlackShark => HidTransport::open(&[CollectionSpec {
                path: &self.path,
                output_report_ids: &[headset::REPORT_ID],
            }]),
        }
    }
}

/// In which order the collections of a mouse or a keyboard are tried; `None`: never.
fn rank(info: &Collection) -> Option<u8> {
    match (info.usage_page, info.usage) {
        (VENDOR_PAGES.., _) => Some(0),
        // Mouse, media keys, keyboard.
        (0x01, 0x02) => Some(1),
        (0x0C, 0x01) => Some(2),
        (0x01, 0x06) => Some(3),
        _ => None,
    }
}

/// The collections to try, those of one device together.
pub fn find_endpoints(list: &HidList) -> Vec<RazerEndpoint> {
    let mut found: Vec<(u8, RazerEndpoint)> = known(list)
        .filter_map(|(kind, info)| {
            let rank = match kind {
                Kind::BlackShark => (info.usage_page == headset::USAGE_PAGE).then_some(0),
                Kind::Device(_) => rank(info),
            }?;
            let endpoint = RazerEndpoint {
                kind,
                path: info.path.clone(),
                usage_page: info.usage_page,
                usage: info.usage,
                product_id: info.product_id,
                instance: info.instance().to_owned(),
            };
            Some((rank, endpoint))
        })
        .collect();
    found.sort_by(|(a_rank, a), (b_rank, b)| (&a.instance, a_rank, &a.path).cmp(&(&b.instance, b_rank, &b.path)));
    found.into_iter().map(|(_, endpoint)| endpoint).collect()
}

/// The known devices plugged in without such a collection: `(product id, name)`.
pub fn out_of_reach(list: &HidList) -> Vec<(u16, &'static str)> {
    let reached = find_endpoints(list);
    let mut found: Vec<(&str, u16, &'static str)> = known(list)
        .map(|(kind, info)| (info.instance(), info.product_id, kind.name()))
        .filter(|(instance, ..)| reached.iter().all(|endpoint| endpoint.instance != *instance))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
        .into_iter()
        .map(|(_, product_id, name)| (product_id, name))
        .collect()
}

fn known(list: &HidList) -> impl Iterator<Item = (Kind, &Collection)> {
    list.collections
        .iter()
        .filter(|info| info.vendor_id == VENDOR_ID)
        .filter_map(|info| Some((Kind::of(info.product_id)?, info)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_device_may_listen() {
        let sample = |product, usages, device, path| Collection::sample((VENDOR_ID, product), usages, 0, device, path);
        let list = HidList {
            collections: vec![
                sample(0x00C1, (0x0001, 0x0002), "viper", "viper mouse"),
                sample(0x00C1, (0x0001, 0x0006), "viper", "viper keyboard"),
                sample(0x00C1, (0x000C, 0x0001), "viper", "viper media"),
                sample(0x00C1, (0x0001, 0x0080), "viper", "viper power"),
                sample(0x00B7, (0x0001, 0x0080), "other", "other power"),
                sample(0x006E, (0x0001, 0x0002), "essential", "essential mouse"),
                sample(0x006E, (0xFF00, 0x0001), "essential", "essential vendor"),
                sample(0x0565, (0x000C, 0x0001), "shark", "shark buttons"),
                sample(0x0565, (0xFF00, 0x0001), "shark", "shark other"),
                sample(0x0565, (0xFF14, 0x0001), "shark", "shark"),
                sample(0x1234, (0xFF00, 0x0001), "unknown", "unknown"),
            ],
        };
        let paths: Vec<String> = find_endpoints(&list).into_iter().map(|found| found.path).collect();
        assert_eq!(
            paths,
            [
                "essential vendor",
                "essential mouse",
                "shark",
                "viper mouse",
                "viper media",
                "viper keyboard"
            ]
        );
        let name = models::model(0x00B7).unwrap().name;
        assert_eq!(out_of_reach(&list), [(0x00B7, name)]);
    }
}
