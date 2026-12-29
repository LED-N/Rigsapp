//! Finding these keyboards: by their maker's own HID collection, which is the only one opened.

use super::{
    KeptKeyboard, ajazz, asus, atk, aula, bytech, evision, glorious, hfd, keychron, refused, royuan, royuan_models,
    si_magnetic, via, wooting,
};
use crate::asus::{ASUS, OMNI, OMNI_PAGE, OMNI_REPORT};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList};
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Wooting,
    Keychron,
    AulaCable,
    AulaReceiver,
    Bytech,
    SiMagnetic,
    Hfd(hfd::Way),
    EVision,
    Glorious,
    Asus,
    Royuan,
    Via,
    Atk,
    AjazzCable,
    AjazzReceiver,
}

/// Every USB vendor with such a keyboard.
pub fn vendors() -> Vec<u16> {
    let mut vendors = vec![
        wooting::WOOTING,
        keychron::KEYCHRON,
        aula::CABLE.0,
        aula::RECEIVER.0,
        bytech::VENDOR,
        si_magnetic::NUMBERS.0,
        hfd::VENDOR,
        evision::VENDOR,
        glorious::VENDORS[0],
        glorious::VENDORS[1],
        glorious::VENDORS[2],
        ASUS,
        atk::VENDOR,
        ajazz::VENDOR,
    ];
    vendors.extend(royuan_models::usb_numbers().map(|(vendor, _)| vendor));
    vendors.extend(via::vendors());
    vendors.sort_unstable();
    vendors.dedup();
    vendors
}

pub fn is_vendor(vendor_id: u16) -> bool {
    vendors().contains(&vendor_id)
}

/// Where one of these keyboards, or its receiver, may answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub family: Family,
    pub path: String,
    /// The collection of its receiver itself, which says what is paired with it.
    pub receiver: Option<String>,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub usb_name: Option<String>,
    pub serial: Option<String>,
    /// The same for all the collections of one device.
    pub instance: String,
}

impl Endpoint {
    /// Whether it is worth asking for its charge from time to time.
    pub fn may_tell_battery(&self) -> bool {
        matches!(self.family, Family::AjazzReceiver | Family::Bytech | Family::Hfd(_))
            || self.family == Family::Asus && asus::may_have_battery(self.product_id)
    }

    /// Opens the keyboard and asks it who it is. A silence: it is asleep, or its receiver is alone.
    pub fn connect(&self) -> Result<Box<dyn KeptKeyboard>, Error> {
        let output_report_ids = match self.family {
            Family::Wooting => wooting::REPORTS,
            Family::Keychron | Family::Via | Family::Atk | Family::AjazzReceiver | Family::Hfd(_) => &[0],
            Family::AulaReceiver => &[aula::RECEIVER_REPORT],
            Family::Bytech => &[bytech::REPORT],
            Family::SiMagnetic => &[si_magnetic::REPORT],
            Family::EVision => &[evision::REPORT],
            Family::Glorious => glorious::reports(self.vendor_id, self.product_id),
            Family::Asus => asus::reports(self.product_id),
            Family::AulaCable => {
                // Two others of its collections look the same but for the length of their report.
                let transport = HidTransport::settings_only(&self.path, aula::CABLE_LEN)?;
                return Ok(Box::new(aula::Aula::connect(transport, aula::Way::Cable)?));
            }
            Family::AjazzCable => {
                let transport = HidTransport::settings_only(&self.path, ajazz::CABLE_LEN)?;
                return Ok(Box::new(ajazz::Ajazz::connect(transport, ajazz::Way::Cable)?));
            }
            Family::Royuan => {
                let transport = HidTransport::settings_only(&self.path, royuan::REPORT_LEN)?;
                return Ok(Box::new(royuan::Royuan::connect(
                    transport,
                    self.vendor_id,
                    self.product_id,
                )?));
            }
        };
        let mut collections = vec![CollectionSpec {
            path: &self.path,
            output_report_ids,
        }];
        collections.extend(self.receiver.iter().map(|path| CollectionSpec {
            path,
            output_report_ids: &[OMNI_REPORT],
        }));
        let transport = HidTransport::open(&collections)?;
        Ok(match self.family {
            Family::Wooting => Box::new(wooting::Wooting::connect(
                transport,
                self.product_id,
                self.serial.clone(),
            )?),
            Family::Keychron => Box::new(keychron::Keychron::connect(
                transport,
                self.product_id,
                self.usb_name.as_deref(),
                self.serial.clone(),
            )?),
            Family::Via => Box::new(keychron::Keychron::connect_via(
                transport,
                (self.vendor_id, self.product_id),
                self.usb_name.as_deref(),
                self.serial.clone(),
            )?),
            Family::Atk => Box::new(atk::Atk::connect(transport, self.product_id, self.serial.clone())?),
            Family::Bytech => Box::new(bytech::Bytech::connect(transport, self.product_id)?),
            Family::SiMagnetic => Box::new(si_magnetic::SiMagnetic::connect(transport)?),
            Family::Hfd(way) => Box::new(hfd::Hfd::connect(transport, way)?),
            Family::EVision => Box::new(evision::EVision::connect(transport, self.product_id)?),
            Family::Glorious => Box::new(glorious::Glorious::connect(transport, self.vendor_id, self.product_id)?),
            Family::Asus => Box::new(asus::Asus::connect(transport, self.product_id)?),
            Family::AjazzReceiver => {
                if transport.output_len(0).is_some_and(|len| len != ajazz::RECEIVER_LEN) {
                    return Err(refused("this is another channel of the receiver"));
                }
                Box::new(ajazz::Ajazz::connect(transport, ajazz::Way::Receiver)?)
            }
            Family::AulaCable | Family::AulaReceiver | Family::Royuan | Family::AjazzCable => {
                Box::new(aula::Aula::connect(transport, aula::Way::Receiver)?)
            }
        })
    }
}

fn family(collection: &Collection) -> Option<Family> {
    let page = (collection.usage_page, collection.usage);
    match collection.vendor_id {
        wooting::WOOTING if page == (0xFF55, 1) && wooting::is_known(collection.product_id) => Some(Family::Wooting),
        keychron::KEYCHRON if page == (0xFF60, 0x61) => Some(Family::Keychron),
        atk::VENDOR if page == atk::USAGE && atk::is_known(collection.product_id) => Some(Family::Atk),
        bytech::VENDOR if page == bytech::USAGE && bytech::is_known(collection.product_id) => Some(Family::Bytech),
        hfd::VENDOR if hfd::way(collection.product_id, page).is_some() => {
            hfd::way(collection.product_id, page).map(Family::Hfd)
        }
        ajazz::VENDOR if ajazz::way(collection.product_id, page.0).is_some() => {
            ajazz::way(collection.product_id, page.0).map(|way| match way {
                ajazz::Way::Cable => Family::AjazzCable,
                ajazz::Way::Receiver => Family::AjazzReceiver,
            })
        }
        evision::VENDOR if page.0 == evision::USAGE_PAGE && evision::name(collection.product_id).is_some() => {
            Some(Family::EVision)
        }
        _ => match (collection.vendor_id, collection.product_id) {
            aula::CABLE if page == (0xFF00, 1) => Some(Family::AulaCable),
            si_magnetic::NUMBERS if page == si_magnetic::USAGE => Some(Family::SiMagnetic),
            aula::RECEIVER if page == (0xFF02, 2) => Some(Family::AulaReceiver),
            (vendor, product) if asus::is_known(vendor, product, page, collection.interface_number) => {
                Some(Family::Asus)
            }
            (vendor, product) if glorious::is_known(vendor, product, page) => Some(Family::Glorious),
            numbers if page == royuan::USAGE && royuan_models::usb_numbers().any(|known| known == numbers) => {
                Some(Family::Royuan)
            }
            (vendor, product) if page == via::USAGE && via::is_known(vendor, product) => Some(Family::Via),
            _ => None,
        },
    }
}

pub fn find_endpoints(list: &HidList) -> Vec<Endpoint> {
    let mut endpoints: Vec<Endpoint> = list
        .collections()
        .filter_map(|collection| {
            let is_receiver = |other: &&Collection| {
                other.usage_page == OMNI_PAGE
                    && other.instance() == collection.instance()
                    && other.interface_number == collection.interface_number
            };
            let receiver = (collection.vendor_id, collection.product_id) == (ASUS, OMNI);
            let receiver = receiver.then(|| list.collections().find(is_receiver)).flatten();
            Some(Endpoint {
                family: family(collection)?,
                path: collection.path.clone(),
                receiver: receiver.map(|other| other.path.clone()),
                vendor_id: collection.vendor_id,
                product_id: collection.product_id,
                usage_page: collection.usage_page,
                usage: collection.usage,
                usb_name: collection.product.clone(),
                serial: collection.serial.clone(),
                instance: collection.instance().to_owned(),
            })
        })
        .collect();
    endpoints.sort_by(|a, b| a.path.cmp(&b.path));
    endpoints
}
