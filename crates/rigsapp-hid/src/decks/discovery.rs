//! Which decks are plugged in, from what Windows knows, and opening one.

use std::io;

use super::models::Family;
use super::{Deck, Listener, MODELS, Model};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList, Wanted};
use crate::transport::{Transport, TransportError};

/// A deck that is plugged in.
#[derive(Debug, Clone)]
pub struct Found {
    pub model: &'static Model,
    /// The same as long as it stays on the same USB socket (or for good, with a serial number).
    pub key: String,
    pub serial: Option<String>,
    product_id: u16,
    /// Where it listens: its HID collections, or its serial port.
    collections: Vec<Collection>,
    port: Option<String>,
}

/// Those plugged in: none is opened.
pub fn find() -> io::Result<Vec<Found>> {
    let wanted = MODELS
        .iter()
        .filter(|model| model.family != Family::Loupedeck)
        .flat_map(|model| model.usb)
        .map(|&(vendor_id, product_id)| Wanted::product(vendor_id, product_id));
    let mut found = among(&HidList::of(wanted)?);
    found.extend(ports()?);
    found.sort_by(|a, b| (a.model.name, &a.key).cmp(&(b.model.name, &b.key)));
    Ok(found)
}

/// Whether a collection is the deck's own: the makers' pages, and the only collection of an
/// Elgato deck, which it declares as "consumer control" (it never sends a media key). Never
/// a keyboard's or a mouse's.
fn its_own(collection: &Collection) -> bool {
    const ELGATO: u16 = 0x0FD9;
    const CONSUMER: u16 = 0x000C;
    collection.usage_page >= 0xFF00 || (collection.vendor_id == ELGATO && collection.usage_page == CONSUMER)
}

fn among(list: &HidList) -> Vec<Found> {
    list.groups()
        .iter()
        .filter_map(|group| {
            let first = group.collections().next()?;
            let mut collections: Vec<_> = group.collections().filter(|c| its_own(c)).cloned().collect();
            collections.sort_by_key(|c| (c.interface_number, c.usage));
            Some(Found {
                model: Model::of_usb((first.vendor_id, first.product_id))?,
                key: first.instance().to_owned(),
                serial: first.serial.clone(),
                product_id: first.product_id,
                collections,
                port: None,
            })
        })
        .collect()
}

#[cfg(windows)]
fn ports() -> io::Result<Vec<Found>> {
    use crate::listing::usb_ids;
    use crate::pnp::Node;

    Ok(super::serial_port::paths()?
        .into_iter()
        .filter_map(|path| {
            let ids = usb_ids(&path)?;
            let model = Model::of_usb(ids).filter(|model| model.family == Family::Loupedeck)?;
            // The port is one interface of the device, or the device itself.
            let mut node = Node::of_path(&path)?;
            let mut id = node.instance_id()?;
            if id.to_ascii_uppercase().contains("&MI_") {
                node = node.parent()?;
                id = node.instance_id()?;
            }
            let serial = id
                .rsplit('\\')
                .next()
                .filter(|end| !end.contains('&'))
                .map(str::to_owned);
            Some(Found {
                model,
                key: id,
                serial,
                product_id: ids.1,
                collections: Vec::new(),
                port: Some(path),
            })
        })
        .collect())
}

#[cfg(not(windows))]
fn ports() -> io::Result<Vec<Found>> {
    Ok(Vec::new())
}

/// Either way of talking to a deck.
pub type Io = Box<dyn Transport + Send>;

impl Transport for Io {
    fn can_write(&self, report_id: u8) -> bool {
        (**self).can_write(report_id)
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        (**self).write(report)
    }

    fn read(&mut self, timeout: std::time::Duration) -> Result<Option<Vec<u8>>, TransportError> {
        (**self).read(timeout)
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        (**self).send_feature(report)
    }
}

impl Found {
    /// Opens it twice: to write to it, and to listen to it.
    pub fn open(&self) -> Result<(Deck<Io>, Listener<Io>), TransportError> {
        let (write, read): (Io, Io) = match &self.port {
            Some(path) => open_port(path)?,
            None => (Box::new(self.open_hid()?), Box::new(self.open_hid()?)),
        };
        Ok((
            Deck::new(write, self.model, self.product_id),
            Listener::new(read, self.model),
        ))
    }

    fn open_hid(&self) -> Result<HidTransport, TransportError> {
        let ids: &[u8] = match self.model.family {
            Family::Elgato => &[0x02, 0x03],
            Family::ElgatoFirst | Family::ElgatoMini => &[0x02, 0x05, 0x0B],
            _ => &[0x00],
        };
        let mut failure = TransportError::NoOutputFor(ids[0]);
        for collection in &self.collections {
            match HidTransport::open(&[CollectionSpec {
                path: &collection.path,
                output_report_ids: ids,
            }]) {
                // The pedal has nothing to be sent.
                Ok(io) if io.output_len(ids[0]).is_some() || !self.model.has_screen() => return Ok(io),
                Ok(_) => {}
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }

    /// For the log: where it listens, or why it cannot be driven.
    pub fn describe(&self) -> String {
        if self.port.is_some() {
            return "serial port".to_owned();
        }
        if self.collections.is_empty() {
            return "no collection of its own".to_owned();
        }
        let pages = self
            .collections
            .iter()
            .map(|c| format!("interface {}, {:04X}:{:04X}", c.interface_number, c.usage_page, c.usage));
        pages.collect::<Vec<_>>().join("; ")
    }
}

#[cfg(windows)]
fn open_port(path: &str) -> Result<(Io, Io), TransportError> {
    let (write, read) = super::serial_port::open(path)?;
    Ok((Box::new(write), Box::new(read)))
}

#[cfg(not(windows))]
fn open_port(_: &str) -> Result<(Io, Io), TransportError> {
    Err(io::Error::from(io::ErrorKind::Unsupported).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_deck_s_own_collections_are_opened() {
        let list = HidList::from_collections(vec![
            Collection::sample((0x0FD9, 0x0084), (0x000C, 1), 0, "plus", "a"),
            Collection::sample((0x5548, 0x6674), (0x0001, 6), 1, "ajazz", "keyboard"),
            Collection::sample((0x5548, 0x6674), (0x000C, 1), 1, "ajazz", "media"),
            Collection::sample((0x5548, 0x6674), (0xFFA0, 1), 0, "ajazz", "own"),
            Collection::sample((0x0FD9, 0x1234), (0xFF00, 1), 0, "camera", "b"),
        ]);
        let found = among(&list);
        let paths: Vec<_> = found
            .iter()
            .map(|deck| {
                (
                    deck.model.id,
                    deck.collections.iter().map(|c| c.path.as_str()).collect(),
                )
            })
            .collect::<Vec<(_, Vec<_>)>>();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&("stream-deck-plus", vec!["a"])));
        assert!(paths.contains(&("akp153", vec!["own"])));
    }
}
