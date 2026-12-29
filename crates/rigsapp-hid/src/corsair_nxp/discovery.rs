use super::REPORT_ID;
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::transport::TransportError;

pub const NXP_USAGE_PAGE: u16 = 0xFFC2;
/// Collection that takes the commands.
pub const NXP_USAGE: u16 = 0x0004;
pub const NXP_INTERFACE: i32 = 1;
/// Collection that carries the replies.
pub const NXP_REPLY_USAGE: u16 = 0x0003;
pub const NXP_REPLY_INTERFACE: i32 = 0;

/// The command and reply collections of one keyboard.
#[derive(Debug, Clone)]
pub struct NxpEndpoint {
    pub vendor_id: u16,
    pub product_id: u16,
    pub product: Option<String>,
    pub serial: Option<String>,
    pub command_path: String,
    pub reply_path: String,
}

impl NxpEndpoint {
    /// Opens both collections as one transport: writes (without report ID, i.e. report
    /// 0x00) go to the command collection, replies are read from the reply collection.
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        HidTransport::open(&[
            CollectionSpec {
                path: &self.command_path,
                output_report_ids: &[REPORT_ID],
            },
            CollectionSpec {
                path: &self.reply_path,
                output_report_ids: &[],
            },
        ])
    }
}

/// Collections of the keyboards with this USB ID, among the devices in `list`.
///
/// The two collections of one keyboard are paired by USB device.
pub fn find_endpoints(list: &HidList, vendor_id: u16, product_id: u16) -> Vec<NxpEndpoint> {
    let mut commands = Vec::new();
    let mut replies = Vec::new();
    for info in list.collections() {
        if info.vendor_id != vendor_id || info.product_id != product_id || info.usage_page != NXP_USAGE_PAGE {
            continue;
        }
        match (info.usage, info.interface_number) {
            (NXP_USAGE, NXP_INTERFACE) => commands.push(info),
            (NXP_REPLY_USAGE, NXP_REPLY_INTERFACE) => replies.push(info),
            _ => {}
        }
    }
    let mut endpoints = Vec::new();
    for command in commands {
        let Some(position) = replies.iter().position(|reply| reply.device == command.device) else {
            continue;
        };
        endpoints.push(NxpEndpoint {
            vendor_id,
            product_id,
            product: command.product.clone(),
            serial: command.serial.clone(),
            command_path: command.path.clone(),
            reply_path: replies.remove(position).path.clone(),
        });
    }
    endpoints
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Collection;

    #[test]
    fn pairs_the_two_collections_of_each_keyboard() {
        const K70: (u16, u16) = (0x1B1C, 0x1B33);
        let collection = |usages, interface, device, path| Collection::sample(K70, usages, interface, device, path);
        let list = HidList {
            collections: vec![
                // Corsair key reports: never opened.
                collection((0xFFC0, 0x0002), 0, "first", "keys"),
                collection((0xFFC2, 0x0003), 0, "second", "second reply"),
                collection((0xFFC2, 0x0003), 0, "first", "first reply"),
                collection((0xFFC2, 0x0004), 1, "first", "first command"),
                collection((0xFFC2, 0x0004), 1, "second", "second command"),
                // On "BIOS", a keyboard shows no reply collection.
                collection((0xFFC2, 0x0004), 1, "third", "third command"),
            ],
        };
        let endpoints = find_endpoints(&list, K70.0, K70.1);
        let paths: Vec<_> = endpoints
            .iter()
            .map(|endpoint| (endpoint.command_path.as_str(), endpoint.reply_path.as_str()))
            .collect();
        assert_eq!(
            paths,
            [("first command", "first reply"), ("second command", "second reply")]
        );
    }
}
