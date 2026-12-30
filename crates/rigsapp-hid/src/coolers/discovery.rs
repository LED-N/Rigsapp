//! Which coolers and hubs are known, and where they listen.

use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList, Wanted};
use crate::transport::{Transport, TransportError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Hydro,
    CommanderPro,
    CommanderCore,
    CommanderXt,
    Link,
    KrakenX2,
    KrakenX3,
    KrakenZ,
    Kraken2023,
    /// Smart Device V1 and Grid+ V3.
    NzxtOld,
    Nzxt,
    NzxtHub,
    NzxtH1,
    LianLi(LianLi),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LianLi {
    Sl,
    Al,
    SlInfinity,
    /// SL V2 and AL V2.
    V2,
}

/// What happens to the cooling once Rigsapp no longer drives the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// The cooler follows its liquid by itself, whatever happens to Rigsapp.
    FollowsLiquid,
    /// Its own behaviour comes back, even if Rigsapp was killed (after a moment).
    ItsOwn,
    /// The motherboard drives it again; killed, Rigsapp leaves it at its last speed.
    Motherboard,
    /// It has none: a speed that cools; killed, Rigsapp leaves it at its last speed.
    Fixed,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: &'static str,
    pub family: Family,
    /// Fans it can have (its hubs say which are plugged in).
    pub fans: u8,
}

impl Model {
    /// Whether it can follow the temperature of its own liquid.
    pub fn follows_liquid(&self) -> bool {
        self.left() == Left::FollowsLiquid
    }

    pub fn left(&self) -> Left {
        match self.family {
            Family::Hydro | Family::KrakenX2 | Family::KrakenX3 | Family::KrakenZ | Family::Kraken2023 => {
                Left::FollowsLiquid
            }
            Family::CommanderCore | Family::CommanderXt | Family::Link => Left::ItsOwn,
            Family::LianLi(_) => Left::Motherboard,
            Family::CommanderPro | Family::NzxtOld | Family::Nzxt | Family::NzxtHub | Family::NzxtH1 => Left::Fixed,
        }
    }

    /// Whether driving its fans also stops the lights it plays by itself.
    pub fn loses_lights(&self) -> bool {
        self.left() == Left::ItsOwn
    }

    pub fn find(vendor_id: u16, product_id: u16) -> Option<&'static Self> {
        MODELS
            .iter()
            .find(|model| (model.vendor_id, model.product_id) == (vendor_id, product_id))
    }
}

const fn model(vendor_id: u16, product_id: u16, name: &'static str, family: Family, fans: u8) -> Model {
    Model {
        vendor_id,
        product_id,
        name,
        family,
        fans,
    }
}

const CORSAIR: u16 = 0x1B1C;
const NZXT: u16 = 0x1E71;
const LIAN_LI: u16 = 0x0CF2;

#[rustfmt::skip]
pub const MODELS: &[Model] = &[
    model(CORSAIR, 0x0C18, "Corsair H100i Platinum", Family::Hydro, 2),
    model(CORSAIR, 0x0C19, "Corsair H100i Platinum SE", Family::Hydro, 2),
    model(CORSAIR, 0x0C17, "Corsair H115i Platinum", Family::Hydro, 2),
    model(CORSAIR, 0x0C29, "Corsair H60i Pro XT", Family::Hydro, 2),
    model(CORSAIR, 0x0C30, "Corsair H60i Pro XT", Family::Hydro, 2),
    model(CORSAIR, 0x0C20, "Corsair H100i Pro XT", Family::Hydro, 2),
    model(CORSAIR, 0x0C2D, "Corsair H100i Pro XT", Family::Hydro, 2),
    model(CORSAIR, 0x0C21, "Corsair H115i Pro XT", Family::Hydro, 2),
    model(CORSAIR, 0x0C22, "Corsair H150i Pro XT", Family::Hydro, 3),
    model(CORSAIR, 0x0C35, "Corsair iCUE H100i Elite RGB", Family::Hydro, 2),
    model(CORSAIR, 0x0C36, "Corsair iCUE H115i Elite RGB", Family::Hydro, 2),
    model(CORSAIR, 0x0C37, "Corsair iCUE H150i Elite RGB", Family::Hydro, 3),
    model(CORSAIR, 0x0C40, "Corsair iCUE H100i Elite RGB", Family::Hydro, 2),
    model(CORSAIR, 0x0C41, "Corsair iCUE H150i Elite RGB", Family::Hydro, 3),
    model(CORSAIR, 0x0C10, "Corsair Commander Pro", Family::CommanderPro, 6),
    model(CORSAIR, 0x1D00, "Corsair Obsidian 1000D", Family::CommanderPro, 6),
    model(CORSAIR, 0x0C1C, "Corsair Commander Core", Family::CommanderCore, 6),
    model(CORSAIR, 0x0C32, "Corsair Commander Core", Family::CommanderCore, 6),
    model(CORSAIR, 0x0C2A, "Corsair Commander Core XT", Family::CommanderXt, 6),
    model(CORSAIR, 0x0C3F, "Corsair iCUE LINK System Hub", Family::Link, 14),
    model(NZXT, 0x170E, "NZXT Kraken X", Family::KrakenX2, 1),
    model(NZXT, 0x2007, "NZXT Kraken X", Family::KrakenX3, 0),
    model(NZXT, 0x2014, "NZXT Kraken X", Family::KrakenX3, 0),
    model(NZXT, 0x3008, "NZXT Kraken Z", Family::KrakenZ, 1),
    model(NZXT, 0x300E, "NZXT Kraken 2023", Family::Kraken2023, 1),
    model(NZXT, 0x300C, "NZXT Kraken Elite 2023", Family::Kraken2023, 1),
    model(NZXT, 0x3012, "NZXT Kraken Elite 2024", Family::Kraken2023, 1),
    model(NZXT, 0x3014, "NZXT Kraken Plus 2024", Family::Kraken2023, 1),
    model(NZXT, 0x1714, "NZXT Smart Device", Family::NzxtOld, 3),
    model(NZXT, 0x1711, "NZXT Grid+ V3", Family::NzxtOld, 6),
    model(NZXT, 0x2006, "NZXT Smart Device V2", Family::Nzxt, 3),
    model(NZXT, 0x200D, "NZXT Smart Device V2", Family::Nzxt, 3),
    model(NZXT, 0x200F, "NZXT Smart Device V2", Family::Nzxt, 3),
    model(NZXT, 0x2009, "NZXT RGB & Fan Controller", Family::Nzxt, 3),
    model(NZXT, 0x200E, "NZXT RGB & Fan Controller", Family::Nzxt, 3),
    model(NZXT, 0x2010, "NZXT RGB & Fan Controller", Family::Nzxt, 3),
    model(NZXT, 0x2011, "NZXT RGB & Fan Controller", Family::Nzxt, 3),
    model(NZXT, 0x2019, "NZXT RGB & Fan Controller", Family::Nzxt, 3),
    model(NZXT, 0x201F, "NZXT RGB & Fan Controller", Family::Nzxt, 3),
    model(NZXT, 0x2020, "NZXT RGB & Fan Controller", Family::Nzxt, 3),
    model(NZXT, 0x2022, "NZXT Control Hub", Family::NzxtHub, 5),
    model(NZXT, 0x2015, "NZXT H1 V2", Family::NzxtH1, 2),
    model(LIAN_LI, 0x7750, "Lian Li UNI FAN SL", Family::LianLi(LianLi::Sl), 4),
    model(LIAN_LI, 0xA100, "Lian Li UNI FAN SL", Family::LianLi(LianLi::Sl), 4),
    model(LIAN_LI, 0xA101, "Lian Li UNI FAN AL", Family::LianLi(LianLi::Al), 4),
    model(LIAN_LI, 0xA102, "Lian Li UNI FAN SL-Infinity", Family::LianLi(LianLi::SlInfinity), 4),
    model(LIAN_LI, 0xA103, "Lian Li UNI FAN SL V2", Family::LianLi(LianLi::V2), 4),
    model(LIAN_LI, 0xA104, "Lian Li UNI FAN AL V2", Family::LianLi(LianLi::V2), 4),
    model(LIAN_LI, 0xA105, "Lian Li UNI FAN SL V2", Family::LianLi(LianLi::V2), 4),
];

/// A cooler or hub that is plugged in.
#[derive(Debug, Clone)]
pub struct Found {
    pub model: &'static Model,
    /// The same as long as it stays on the same USB socket, and different for two identical ones.
    pub key: String,
    collections: Vec<Collection>,
}

/// Those plugged in, from what Windows knows: none is opened.
pub fn find() -> std::io::Result<Vec<Found>> {
    let list = HidList::of(MODELS.iter().map(|m| Wanted::product(m.vendor_id, m.product_id)))?;
    Ok(among(&list))
}

fn among(list: &HidList) -> Vec<Found> {
    let mut found: Vec<Found> = list
        .groups()
        .iter()
        .filter_map(|group| {
            let first = group.collections().next()?;
            let model = Model::find(first.vendor_id, first.product_id)?;
            // Only what the maker keeps for itself; the hubs of Corsair listen on their first
            // interface.
            let corsair_hub = matches!(model.family, Family::CommanderCore | Family::CommanderXt | Family::Link);
            let mut collections: Vec<_> = group
                .collections()
                .filter(|c| c.usage_page >= 0xFF00 && (!corsair_hub || c.interface_number <= 0))
                .cloned()
                .collect();
            collections.sort_by_key(|c| (!is_the_documented_one(c), c.interface_number, c.usage));
            Some(Found {
                model,
                key: first.instance().to_owned(),
                collections,
            })
        })
        .collect();
    found.sort_by(|a, b| (a.model.name, &a.key).cmp(&(b.model.name, &b.key)));
    found
}

/// Where the documentation says the commands go, on those with several: Corsair's hubs, and the
/// chip of Lian Li's hubs and ASUS' motherboards.
pub(crate) fn is_the_documented_one(collection: &Collection) -> bool {
    matches!((collection.usage_page, collection.usage), (0xFF42, 1) | (0xFF72, 0xA1))
}

impl Found {
    /// The one opened refused the first command, or never answered: [`Self::open`] starts with the
    /// next one. Windows may list first a collection that takes nothing.
    pub fn try_the_next(&mut self) {
        if !self.collections.is_empty() {
            self.collections.rotate_left(1);
        }
    }

    /// Opens the collection that takes its commands.
    pub fn open(&self) -> Result<super::Cooler<HidTransport>, TransportError> {
        let ids = self.model.family.output_reports();
        let mut failure = TransportError::NoOutputFor(ids[0]);
        for collection in &self.collections {
            match HidTransport::open(&[CollectionSpec {
                path: &collection.path,
                output_report_ids: ids,
            }]) {
                Ok(io)
                    if io
                        .output_len(ids[0])
                        .is_some_and(|len| len >= self.model.family.report_len()) =>
                {
                    return Ok(super::Cooler::new(io, self.model));
                }
                Ok(_) => {}
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }

    /// Every collection of the device, for a report.
    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }
}

impl Family {
    fn output_reports(self) -> &'static [u8] {
        match self {
            Self::Hydro | Self::CommanderPro | Self::CommanderCore | Self::CommanderXt | Self::Link => &[0x00],
            Self::KrakenX2 => &[0x02],
            Self::KrakenX3 => &[0x70, 0x72, 0x2A],
            Self::KrakenZ | Self::Kraken2023 => &[0x70, 0x72, 0x74, 0x2A, 0x26],
            Self::NzxtOld => &[0x01, 0x02, 0x03],
            Self::Nzxt | Self::NzxtH1 => &[0x60, 0x62, 0x28],
            Self::NzxtHub => &[0x60, 0x62, 0x66, 0x2A, 0x26],
            Self::LianLi(_) => &[0xE0],
        }
    }

    /// The least its output reports hold, the report ID included.
    fn report_len(self) -> usize {
        match self {
            Self::Link => 513,
            Self::CommanderXt => 385,
            Self::Hydro | Self::CommanderPro | Self::CommanderCore => 65,
            Self::KrakenX3 | Self::KrakenZ | Self::Kraken2023 => 44,
            Self::KrakenX2 | Self::NzxtOld => 5,
            Self::Nzxt | Self::NzxtHub | Self::NzxtH1 => 8,
            Self::LianLi(_) => 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_has_its_own_number() {
        for (index, model) in MODELS.iter().enumerate() {
            assert!(
                MODELS[..index]
                    .iter()
                    .all(|other| (other.vendor_id, other.product_id) != (model.vendor_id, model.product_id)),
                "{model:?}"
            );
        }
    }

    #[test]
    fn only_the_makers_own_collections_are_opened() {
        let list = HidList::from_collections(vec![
            Collection::sample((CORSAIR, 0x0C3F), (0xFF42, 1), 0, "hub", "a"),
            Collection::sample((CORSAIR, 0x0C3F), (0xFF42, 2), 1, "hub", "b"),
            Collection::sample((LIAN_LI, 0xA102), (0x0001, 6), 0, "fans", "c"),
            Collection::sample((LIAN_LI, 0xA102), (0xFF72, 0xA1), 1, "fans", "d"),
            Collection::sample((CORSAIR, 0x0C99), (0xFF42, 1), 0, "unknown", "e"),
        ]);
        let found = among(&list);
        assert_eq!(found.len(), 2);
        let paths = |index: usize| {
            found[index]
                .collections
                .iter()
                .map(|c| c.path.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!((found[0].model.family, paths(0)), (Family::Link, vec!["a"]));
        assert_eq!(paths(1), ["d"]);
    }

    #[test]
    fn the_documented_collection_comes_first_and_the_others_after_a_refusal() {
        let list = HidList::from_collections(vec![
            Collection::sample((LIAN_LI, 0xA102), (0xFF00, 1), 0, "fans", "first"),
            Collection::sample((LIAN_LI, 0xA102), (0xFF72, 0xA1), 1, "fans", "documented"),
        ]);
        let mut found = among(&list).remove(0);
        let first = |found: &Found| found.collections[0].path.clone();
        assert_eq!(first(&found), "documented");
        found.try_the_next();
        assert_eq!(first(&found), "first");
        found.try_the_next();
        assert_eq!(first(&found), "documented");
    }
}
