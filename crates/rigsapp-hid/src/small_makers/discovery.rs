//! Finding these mice: by their maker's own HID collection, which is the only one opened.

use super::{
    SmallMouse, areson, asus, asus_headsets, atk_nearlink, audeze, aula, compx, compx_pages, cooler_master,
    cooler_master_keys, cooler_master_mm712, darmoshark, endgame, endgame_ot, epos, finalmouse, glorious,
    glorious_wireless, gwolves, hyperx, incott, infinity, inzone, keychron, keychron_nordic, ksnake, lamps, mchose,
    mchose_a5, mchose_v3, microsoft, ninjutso, pulsar_xs1, pwnage, rapoo_vt2, rawm, redragon, redragon_m690, roccat,
    roccat_kone, soundlink, vaxee, wallhack, wlmouse_4k, zaunkoenig,
};
use crate::asus::{OMNI, OMNI_PAGE, OMNI_REPORT};
use crate::controllers;
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList};
use crate::logitech_hidpp20::Error;

/// A protocol, shared by the makers that use the same chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Compx,
    CompxPages,
    Vaxee,
    Ninjutso,
    SoraV2,
    Finalmouse,
    GWolves,
    Endgame,
    EndgameOt,
    BeastX4k,
    Wallhack,
    Rawm,
    Infinity,
    Zaunkoenig,
    Pwnage,
    Darmoshark,
    Microsoft,
    Mchose,
    MchoseV3,
    Keychron,
    KeychronNordic,
    Incott,
    PulsarXs1,
    AtkNearlink,
    RapooVt2,
    ModelO,
    ModelI,
    Haste2,
    MchoseA5,
    GloriousWireless,
    Areson,
    Redragon,
    RedragonM690,
    AulaSc380,
    AulaSc590,
    Asus,
    Ksnake,
    KoneProAir,
    Kone,
    CoolerMaster,
    Mm712,
    /// Keyboards, and mice of which only the lights are known.
    Lamps,
    CoolerMasterKeys,
    /// Not mice: headsets, then game controllers, kept and set the same way.
    AsusHeadset,
    Audeze,
    Inzone,
    Epos,
    Soundlink,
    Controller(controllers::Family),
}

/// Every USB vendor with such a mouse.
pub fn vendors() -> impl Iterator<Item = u16> {
    [
        compx::COMPX,
        compx::PULSAR,
        compx::ATK,
        compx::G_WOLVES,
        compx::ENDGAME,
        compx::ARESON,
        compx_pages::WLMOUSE,
        compx_pages::ODM,
        compx_pages::LAMZU,
        compx_pages::HITSCAN,
        vaxee::VAXEE,
        ninjutso::PIXART,
        ninjutso::NORDIC,
        finalmouse::FINALMOUSE,
        zaunkoenig::ZAUNKOENIG,
        pwnage::PWNAGE,
        microsoft::MICROSOFT,
        mchose::MCHOSE,
        mchose::REALTEK,
        keychron::KEYCHRON,
        incott::INCOTT,
        compx::DAREU,
        compx::CORSAIR,
        rapoo_vt2::RAPOO,
        hyperx::HP,
        mchose_a5::VENDOR,
        glorious_wireless::MODEL_O3,
        redragon::HOLTEK,
        aula::SC590,
        crate::asus::ASUS,
        audeze::AUDEZE,
        inzone::SONY,
        epos::EPOS,
        soundlink::C_MEDIA,
        roccat::ROCCAT,
        cooler_master::COOLER_MASTER,
        wallhack::WALLHACK,
        infinity::MEDIATEK,
        infinity::ANGRY_MIAO,
    ]
    .into_iter()
    .chain(glorious::VENDORS)
    .chain(ksnake::VENDORS)
    .chain(lamps::VENDORS)
    .chain(controllers::vendors())
}

/// Where one of these mice, or its receiver, may answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub family: Family,
    pub path: String,
    /// The mouse answers there, when it is not where it listens; or its receiver listens there.
    pub answers: Option<String>,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub usb_name: Option<String>,
    /// The same for all the collections of one device.
    pub instance: String,
}

impl Endpoint {
    pub fn is_controller(&self) -> bool {
        matches!(self.family, Family::Controller(_))
    }

    pub fn is_keyboard(&self) -> bool {
        match self.family {
            Family::Lamps => lamps::is_keyboard(self.vendor_id, self.product_id),
            Family::CoolerMasterKeys => true,
            _ => false,
        }
    }

    pub fn is_headset(&self) -> bool {
        matches!(
            self.family,
            Family::AsusHeadset | Family::Audeze | Family::Inzone | Family::Epos | Family::Soundlink
        )
    }

    /// The numbers of the reports it is sent.
    fn reports(&self) -> &'static [u8] {
        match self.family {
            Family::Compx | Family::Areson => &[compx::REPORT],
            Family::CompxPages | Family::GWolves | Family::Pwnage | Family::Darmoshark => &[0],
            Family::Endgame => endgame::REPORTS,
            Family::EndgameOt | Family::KeychronNordic => &[0],
            Family::BeastX4k => &[wlmouse_4k::REPORT],
            Family::Wallhack => &[wallhack::REPORT],
            Family::Rawm => &[0],
            Family::Infinity => infinity::REPORTS,
            Family::Zaunkoenig => zaunkoenig::REPORTS,
            Family::Microsoft => microsoft::REPORTS,
            Family::Mchose => mchose::REPORTS,
            Family::MchoseV3 => &[mchose_v3::REPORT],
            Family::Keychron => keychron::REPORTS,
            Family::Incott => &[incott::REPORT],
            Family::PulsarXs1 => &[0],
            Family::AtkNearlink => &[atk_nearlink::REPORT],
            Family::RapooVt2 => rapoo_vt2::REPORTS,
            Family::ModelO => glorious::REPORTS,
            Family::ModelI => glorious::I_REPORTS,
            Family::Vaxee => &[vaxee::REPORT],
            Family::Ninjutso => ninjutso::REPORTS,
            Family::SoraV2 => ninjutso::V2_REPORTS,
            Family::Haste2 => hyperx::REPORTS,
            Family::MchoseA5
            | Family::GloriousWireless
            | Family::Ksnake
            | Family::KoneProAir
            | Family::CoolerMaster
            | Family::Mm712 => &[0],
            Family::Kone => roccat_kone::REPORTS,
            Family::Lamps => lamps::reports(self.vendor_id, self.product_id),
            Family::CoolerMasterKeys => &[0],
            Family::Redragon => &[redragon::REPORT],
            Family::RedragonM690 => redragon_m690::REPORTS,
            Family::AulaSc380 => &[aula::SC380_REPORT],
            Family::AulaSc590 => &[aula::SC590_REPORT],
            Family::Asus => asus::reports(self.product_id),
            Family::AsusHeadset => asus_headsets::reports(self.product_id),
            Family::Audeze => audeze::REPORTS,
            Family::Inzone => inzone::REPORTS,
            Family::Epos => epos::REPORTS,
            Family::Soundlink => soundlink::REPORTS,
            Family::Finalmouse => finalmouse::reports(self.product_id),
            Family::Controller(family) => family.reports(self.product_id),
        }
    }

    /// Opens the mouse and asks it who it is. A silence: it is asleep, or its receiver is alone.
    pub fn connect(&self) -> Result<SmallMouse, Error> {
        if self.family == Family::Compx && endgame::is_known(self.vendor_id, self.product_id) {
            // One number, two protocols: which one, only the collection's reports tell.
            let recent = Self {
                family: Family::Endgame,
                answers: None,
                ..self.clone()
            };
            match recent.connect() {
                Err(error) if !super::is_silence(&error) => {}
                answer => return answer,
            }
        }
        if matches!(
            self.family,
            Family::CompxPages
                | Family::GWolves
                | Family::Pwnage
                | Family::PulsarXs1
                | Family::MchoseA5
                | Family::GloriousWireless
        ) {
            // Another of its collections, for a receiver's screen, takes longer reports.
            return self.connect_to(HidTransport::settings_only(&self.path, compx_pages::REPORT_LEN)?);
        }
        if self.family == Family::Controller(controllers::Family::DualSenseEdge) {
            let product = (self.vendor_id, self.product_id);
            return self.connect_to(HidTransport::gamepad(
                &self.path,
                product,
                &[48, 63, 64],
                self.reports(),
            )?);
        }
        if self.family == Family::Inzone && self.product_id == inzone::SERIAL {
            return self.connect_serial();
        }
        let mut collections = vec![CollectionSpec {
            path: &self.path,
            output_report_ids: self.reports(),
        }];
        if let Some(answers) = &self.answers {
            collections.push(CollectionSpec {
                path: answers,
                // The Omni receiver is asked who is paired with it.
                output_report_ids: if self.family == Family::Asus {
                    &[OMNI_REPORT]
                } else {
                    &[]
                },
            });
        }
        let transport = HidTransport::open(&collections)?;
        self.connect_to(transport)
    }

    /// The dongle's control channel is its serial port.
    #[cfg(windows)]
    fn connect_serial(&self) -> Result<SmallMouse, Error> {
        let id = format!("vid_{:04x}&pid_{:04x}", self.vendor_id, self.product_id);
        let paths = crate::decks::serial_port::paths().map_err(crate::transport::TransportError::from)?;
        let path = paths.into_iter().find(|path| path.to_lowercase().contains(&id));
        let path = path.ok_or_else(|| Error::Refused("its dongle has no serial port".to_owned()))?;
        let port = crate::decks::serial_port::open_at(&path, inzone::BAUD)?;
        inzone::connect(port, self.product_id, true)
    }

    #[cfg(not(windows))]
    fn connect_serial(&self) -> Result<SmallMouse, Error> {
        Err(Error::Refused("serial ports are only read on Windows".to_owned()))
    }

    fn connect_to(&self, transport: HidTransport) -> Result<SmallMouse, Error> {
        let usb_name = self.usb_name.as_deref();
        match self.family {
            Family::Compx => {
                let link = compx::Compx::new(transport, compx::by_feature(self.vendor_id));
                compx::connect(link, self.vendor_id, self.product_id, usb_name)
            }
            Family::CompxPages => {
                compx_pages::connect(compx_pages::Pages::new(transport), self.vendor_id, self.product_id)
            }
            Family::Vaxee => vaxee::connect(vaxee::Vaxee::new(transport), self.product_id),
            Family::Ninjutso => ninjutso::connect(ninjutso::Recent::new(transport), self.product_id),
            Family::SoraV2 => ninjutso::connect_v2(ninjutso::SoraV2::new(transport, usb_name), self.product_id),
            Family::GWolves => gwolves::connect(gwolves::GWolves::new(transport, self.product_id), self.product_id),
            Family::KeychronNordic => {
                keychron_nordic::connect(keychron_nordic::Nordic::new(transport, self.product_id))
            }
            Family::BeastX4k => wlmouse_4k::connect(wlmouse_4k::BeastX4k::new(transport)),
            Family::Wallhack => wallhack::connect(wallhack::Wallhack::new(transport)),
            Family::Rawm => rawm::connect(rawm::Rawm::new(transport, self.product_id), self.product_id),
            Family::Infinity => {
                let link = infinity::Infinity::new(transport, self.vendor_id, self.product_id, usb_name)
                    .ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
                infinity::connect(link)
            }
            Family::EndgameOt => endgame_ot::connect(endgame_ot::EndgameOt::new(transport), self.product_id),
            Family::Endgame => endgame::connect(endgame::Endgame::new(transport, self.product_id), self.product_id),
            Family::Zaunkoenig => zaunkoenig::connect(zaunkoenig::Zaunkoenig(transport), self.product_id),
            Family::Pwnage => pwnage::connect(pwnage::Pwnage::new(transport), self.product_id),
            Family::Darmoshark => {
                darmoshark::connect(darmoshark::Darmoshark::new(transport, self.product_id), self.product_id)
            }
            Family::Microsoft => Ok(microsoft::connect(microsoft::IntelliMouse::new(transport))),
            Family::Mchose => mchose::connect(mchose::Mchose::new(transport), self.vendor_id, self.product_id),
            Family::MchoseV3 => mchose_v3::connect(mchose_v3::MchoseV3::new(transport), self.product_id),
            Family::Keychron => keychron::connect(keychron::Keychron::new(transport), self.product_id),
            Family::Incott => incott::connect(incott::Incott::new(transport), self.product_id),
            Family::PulsarXs1 => pulsar_xs1::connect(pulsar_xs1::Xs1::new(transport), self.product_id),
            Family::AtkNearlink => atk_nearlink::connect(atk_nearlink::AtkNearlink::new(transport, self.product_id)),
            Family::RapooVt2 => rapoo_vt2::connect(rapoo_vt2::RapooVt2::new(transport, self.product_id)),
            Family::ModelO => glorious::connect(glorious::ModelO::new(transport), self.vendor_id, self.product_id),
            Family::ModelI => glorious::connect_i(glorious::ModelI::new(transport)),
            Family::Haste2 => hyperx::connect(hyperx::Haste2::new(transport), self.product_id),
            Family::MchoseA5 => mchose_a5::connect(mchose_a5::MchoseA5::new(transport), self.product_id),
            Family::GloriousWireless => {
                let link = glorious_wireless::Wireless::new(transport, self.vendor_id, self.product_id)
                    .ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
                glorious_wireless::connect(link, self.vendor_id, self.product_id)
            }
            Family::Areson => {
                let link = areson::Areson::new(compx::Compx::new(transport, true));
                areson::connect(link, self.vendor_id, self.product_id, usb_name)
            }
            Family::Redragon => {
                let link = redragon::Holtek::new(transport, self.product_id)
                    .ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
                redragon::connect(link, self.product_id)
            }
            Family::RedragonM690 => redragon_m690::connect(redragon_m690::M690Pro::new(transport, self.product_id)),
            Family::AulaSc380 => aula::connect_sc380(aula::Sc380Pro::new(transport)),
            Family::AulaSc590 => aula::connect_sc590(aula::Sc590Pro::new(transport, self.product_id)),
            Family::Asus => asus::connect(transport, self.product_id, usb_name),
            Family::Ksnake => ksnake::connect(ksnake::Ksnake::new(transport), self.vendor_id, usb_name),
            Family::KoneProAir => roccat::connect(roccat::KoneProAir::new(transport)),
            Family::Kone => roccat_kone::connect(roccat_kone::Kone::new(transport), self.product_id),
            Family::CoolerMaster => {
                let link = cooler_master::CoolerMaster::new(transport, self.product_id)
                    .ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
                cooler_master::connect(link)
            }
            Family::Lamps
                if transport
                    .lengths()
                    .is_some_and(|lengths| lamps::is_deaf(self.vendor_id, self.product_id, lengths)) =>
            {
                Err(Error::Refused("this collection does not take its lights".to_owned()))
            }
            Family::Lamps => lamps::connect(transport, self.vendor_id, self.product_id),
            Family::CoolerMasterKeys => cooler_master_keys::connect(transport, self.product_id),
            Family::Mm712 => cooler_master_mm712::connect(cooler_master_mm712::Mm712::new(transport, self.product_id)),
            Family::AsusHeadset => asus_headsets::connect(transport, self.product_id),
            Family::Audeze => audeze::connect(transport, self.product_id),
            Family::Inzone => inzone::connect(transport, self.product_id, false),
            Family::Epos => epos::connect(transport, self.product_id),
            Family::Soundlink => soundlink::connect(transport, self.vendor_id, self.product_id),
            Family::Controller(family) => family.connect(transport, self.product_id),
            Family::Finalmouse => finalmouse::connect(finalmouse::Finalmouse::new(transport, self.product_id)),
        }
    }
}

/// The protocol of this collection, when it is where such a mouse listens.
fn family(info: &Collection) -> Option<Family> {
    let usage = (info.usage_page, info.usage);
    let controller = controllers::family(info.vendor_id, info.product_id, info.usage_page, info.interface_number);
    if let Some(controller) = controller {
        return Some(Family::Controller(controller));
    }
    // Never a mouse or keyboard collection.
    if info.usage_page < 0xFF00 {
        return None;
    }
    if compx::is_known(info.vendor_id, info.product_id) {
        let listens = match info.vendor_id {
            compx::ATK => matches!(usage, (0xFF02 | 0xFF04, 2)),
            vendor if compx::by_feature(vendor) => info.usage_page == 0xFF02,
            _ => usage == (0xFF02, 2),
        };
        if listens {
            return Some(Family::Compx);
        }
    }
    if wlmouse_4k::is_known(info.vendor_id, info.product_id) {
        return Some(Family::BeastX4k);
    }
    if wallhack::is_known(info.vendor_id, info.product_id) && info.usage_page == wallhack::USAGE_PAGE {
        return Some(Family::Wallhack);
    }
    if rawm::is_known(info.vendor_id, info.product_id) && usage == rawm::USAGE {
        return Some(Family::Rawm);
    }
    if infinity::is_known(info.vendor_id, info.product_id) {
        return Some(Family::Infinity);
    }
    if compx_pages::is_known(info.vendor_id, info.product_id) {
        return Some(Family::CompxPages);
    }
    if gwolves::is_known(info.vendor_id, info.product_id) {
        return Some(Family::GWolves);
    }
    if vaxee::is_known(info.vendor_id, info.product_id) && usage == vaxee::USAGE {
        return Some(Family::Vaxee);
    }
    if ninjutso::is_known(info.vendor_id, info.product_id) {
        return Some(Family::Ninjutso);
    }
    if ninjutso::is_v2(info.vendor_id, info.product_id) {
        return Some(Family::SoraV2);
    }
    if finalmouse::is_known(info.vendor_id, info.product_id) && info.usage_page == 0xFF00 {
        return Some(Family::Finalmouse);
    }
    if endgame::is_known(info.vendor_id, info.product_id) {
        return Some(Family::Endgame);
    }
    if endgame_ot::is_known(info.vendor_id, info.product_id) && usage == endgame_ot::USAGE {
        return Some(Family::EndgameOt);
    }
    if zaunkoenig::is_known(info.vendor_id, info.product_id) && info.usage_page == 0xFF00 {
        return Some(Family::Zaunkoenig);
    }
    if pwnage::is_known(info.vendor_id, info.product_id) {
        return Some(Family::Pwnage);
    }
    if darmoshark::is_known(info.vendor_id, info.product_id) && usage == darmoshark::USAGE {
        return Some(Family::Darmoshark);
    }
    if usage == mchose::USAGE {
        if mchose::is_known(info.vendor_id, info.product_id) {
            return Some(Family::Mchose);
        }
        if mchose_v3::is_known(info.vendor_id, info.product_id) {
            return Some(Family::MchoseV3);
        }
    }
    if keychron::is_known(info.vendor_id, info.product_id) && usage == keychron::USAGE {
        return Some(Family::Keychron);
    }
    if keychron_nordic::is_known(info.vendor_id) && usage == darmoshark::USAGE {
        return Some(Family::KeychronNordic);
    }
    if incott::is_known(info.vendor_id, info.product_id) && info.usage_page == incott::USAGE_PAGE {
        return Some(Family::Incott);
    }
    if pulsar_xs1::is_known(info.vendor_id, info.product_id) && usage == pulsar_xs1::USAGE {
        return Some(Family::PulsarXs1);
    }
    if atk_nearlink::is_known(info.vendor_id, info.product_id) && usage == atk_nearlink::USAGE {
        return Some(Family::AtkNearlink);
    }
    if rapoo_vt2::is_known(info.vendor_id, info.product_id) && usage == rapoo_vt2::USAGE {
        return Some(Family::RapooVt2);
    }
    if glorious::is_known(info.vendor_id, info.product_id) && info.usage_page == glorious::USAGE_PAGE {
        return Some(Family::ModelO);
    }
    if glorious::is_model_i(info.vendor_id, info.product_id) && usage == glorious::I_USAGE {
        return Some(Family::ModelI);
    }
    if hyperx::is_known(info.vendor_id, info.product_id, usage) {
        return Some(Family::Haste2);
    }
    if microsoft::is_known(info.vendor_id, info.product_id) && usage == microsoft::USAGE {
        return Some(Family::Microsoft);
    }
    if areson::is_known(info.vendor_id, info.product_id) && info.usage_page == 0xFF02 {
        return Some(Family::Areson);
    }
    if mchose_a5::is_known(info.vendor_id, info.product_id) && info.usage_page == mchose_a5::USAGE_PAGE {
        return Some(Family::MchoseA5);
    }
    if glorious_wireless::is_known(info.vendor_id, info.product_id) {
        return Some(Family::GloriousWireless);
    }
    if redragon::is_known(info.vendor_id, info.product_id) && usage == redragon::USAGE {
        return Some(Family::Redragon);
    }
    if redragon_m690::is_known(info.vendor_id, info.product_id) && usage == redragon_m690::USAGE {
        return Some(Family::RedragonM690);
    }
    if aula::is_sc380(info.vendor_id, info.product_id, usage) {
        return Some(Family::AulaSc380);
    }
    if aula::is_sc590(info.vendor_id, info.product_id, usage) {
        return Some(Family::AulaSc590);
    }
    if asus::is_known(info.vendor_id, info.product_id, usage) {
        return Some(Family::Asus);
    }
    if asus_headsets::is_known(info.vendor_id, info.product_id, info.usage_page) {
        return Some(Family::AsusHeadset);
    }
    if ksnake::is_known(info.vendor_id, info.product_id) && usage == ksnake::USAGE {
        return Some(Family::Ksnake);
    }
    if roccat::is_known(info.vendor_id, info.product_id, usage) {
        return Some(Family::KoneProAir);
    }
    if roccat_kone::is_known(info.vendor_id, info.product_id, usage) {
        return Some(Family::Kone);
    }
    if cooler_master::is_known(info.vendor_id, info.product_id) && usage == cooler_master::USAGE {
        return Some(Family::CoolerMaster);
    }
    if cooler_master_mm712::is_known(info.vendor_id, info.product_id) && usage == cooler_master_mm712::USAGE {
        return Some(Family::Mm712);
    }
    if lamps::is_known(info.vendor_id, info.product_id, usage, info.interface_number) {
        return Some(Family::Lamps);
    }
    if cooler_master_keys::is_known(info.vendor_id, info.product_id, usage, info.interface_number) {
        return Some(Family::CoolerMasterKeys);
    }
    if audeze::is_known(info.vendor_id, info.product_id, usage) {
        return Some(Family::Audeze);
    }
    if inzone::is_known(info.vendor_id, info.product_id, info.usage_page) {
        return Some(Family::Inzone);
    }
    if epos::is_known(info.vendor_id, info.product_id, usage) {
        return Some(Family::Epos);
    }
    if soundlink::is_known(info.vendor_id, info.product_id, usage) {
        return Some(Family::Soundlink);
    }
    None
}

/// The collections to try, those of one device together.
pub fn find_endpoints(list: &HidList) -> Vec<Endpoint> {
    let mut found: Vec<Endpoint> = list
        .collections()
        .filter_map(|info| {
            let family = family(info)?;
            let second_page = match family {
                Family::Compx | Family::Areson if compx::by_feature(info.vendor_id) => Some(0xFF01),
                Family::Asus if info.product_id == OMNI => Some(OMNI_PAGE),
                _ => None,
            };
            let answers = second_page.and_then(|page| {
                list.collections()
                    .find(|other| {
                        other.usage_page == page
                            && other.instance() == info.instance()
                            && other.interface_number == info.interface_number
                    })
                    .map(|other| other.path.clone())
            });
            Some(Endpoint {
                family,
                path: info.path.clone(),
                answers,
                vendor_id: info.vendor_id,
                product_id: info.product_id,
                usage_page: info.usage_page,
                usage: info.usage,
                usb_name: info.product.clone(),
                instance: info.instance().to_owned(),
            })
        })
        .collect();
    // A receiver that has both speaks the first.
    let known: Vec<String> = found
        .iter()
        .filter(|endpoint| endpoint.family == Family::Compx)
        .map(|endpoint| endpoint.instance.clone())
        .collect();
    found.retain(|endpoint| endpoint.family != Family::PulsarXs1 || !known.contains(&endpoint.instance));
    // The M6 4K has both, and listens to the other Keychron mice's.
    let elsewhere: Vec<String> = list
        .collections()
        .filter(|info| info.vendor_id == keychron::KEYCHRON && info.usage_page == keychron::USAGE.0)
        .map(|info| info.instance().to_owned())
        .collect();
    found.retain(|endpoint| endpoint.family != Family::KeychronNordic || !elsewhere.contains(&endpoint.instance));
    found.sort_by(|a, b| (&a.instance, &a.path).cmp(&(&b.instance, &b.path)));
    found
}
