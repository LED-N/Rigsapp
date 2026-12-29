//! What the interface's home page shows of the devices plugged in: which devices of the base
//! are there (listed without opening anything), and what each one says now (opened briefly:
//! a mouse's active profile and DPI, a keyboard's firmware). Reads only.

use rigsapp_core::device_db::{DeviceDb, DeviceKind, DeviceSpec};
use rigsapp_core::inventory::Feature;
use rigsapp_hid::corsair_nxp::format_version;
use rigsapp_hid::logitech_hidpp20 as hidpp;

use crate::Error;
use crate::onboard::OnboardState;
use crate::open::{self, OpenDevice, OpenKeyboard, Opened, optional};
use crate::paired;
use crate::rongyuan::{self, OpenBlockMouse};

/// A device of the base, plugged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugged {
    /// Its id in the base ("g502").
    pub id: String,
    pub name: String,
    /// "mouse", "keyboard".
    pub kind: &'static str,
}

impl Plugged {
    fn of(spec: &DeviceSpec) -> Self {
        Self {
            id: spec.id.clone(),
            name: spec.name.clone(),
            kind: kind_name(spec.kind),
        }
    }
}

/// A device plugged in, and what it says now; a value it has not, or that could not be read,
/// is absent (`error` then says why).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub plugged: Plugged,
    /// A mouse's active onboard profile (1-based); none in host mode (G HUB…).
    pub onboard_profile: Option<u8>,
    pub dpi: Option<u16>,
    /// "3.08".
    pub firmware: Option<String>,
    pub error: Option<String>,
    /// The actual unit and features it reports, when the read succeeded.
    pub verified: Option<(String, Vec<Feature>)>,
}

impl Details {
    /// Nothing read yet.
    fn of(spec: &DeviceSpec) -> Self {
        Self {
            plugged: Plugged::of(spec),
            onboard_profile: None,
            dpi: None,
            firmware: None,
            error: None,
            verified: None,
        }
    }
}

/// What each device plugged in says now. A device that cannot be read is listed with its
/// error: the others are still read.
pub fn details() -> Result<Vec<Details>, Error> {
    let db = DeviceDb::builtin()?;
    let all = open::list(&db)?;
    let mut details: Vec<Details> = all
        .groups()
        .into_iter()
        .filter_map(|list| {
            let first = list.collections().next()?;
            let model = db.find(first.vendor_id, first.product_id)?;
            let (spec, support) = open::scoped(&all, &list, model);
            if support != rigsapp_core::inventory::Support::Configurable {
                return None;
            }
            let (_, endpoint) = open::plugged_devices(&list, &db).into_iter().next()?;
            let mut details = Details::of(&spec);
            let key = list
                .collections()
                .find(|c| (c.vendor_id, c.product_id) == (spec.vendor_id, spec.product_id))
                .map(|c| crate::inventory::instance(&spec.usb_id(), c.instance()));
            let read = open::open(&list, spec, endpoint).and_then(|opened| match opened {
                Opened::Hidpp(mut mouse) => read_mouse(&mut mouse, &mut details),
                Opened::CorsairNxp(mut keyboard) => read_keyboard(&mut keyboard, &mut details),
                Opened::CorsairLive(mut keyboard) => {
                    details.firmware = keyboard.live.firmware()?;
                    Ok(vec![Feature::Lighting, Feature::Brightness])
                }
                Opened::Apex(mut keyboard) => {
                    details.firmware = keyboard.apex.firmware()?;
                    Ok(vec![Feature::Lighting, Feature::Brightness])
                }
                Opened::Streak(mut keyboard) => {
                    details.firmware = Some(keyboard.streak.firmware()?.to_string());
                    Ok(vec![Feature::Lighting, Feature::Brightness])
                }
                Opened::Rongyuan(mut mouse) => read_block_mouse(&mut mouse, &mut details),
            });
            match read {
                Ok(features) => details.verified = key.map(|key| (key, features)),
                Err(error) => details.error = Some(error.to_string()),
            }
            Some(details)
        })
        .collect();
    for paired in paired::find(&db)? {
        let mut mouse = Details::of(&paired.spec);
        let key = paired.instance();
        match paired.open().and_then(|mut opened| read_mouse(&mut opened, &mut mouse)) {
            Ok(features) => mouse.verified = Some((key, features)),
            Err(error) => mouse.error = Some(error.to_string()),
        }
        details.push(mouse);
    }
    for place in rongyuan::find(&db)? {
        let mut mouse = Details::of(&place.spec);
        let key = format!("{}-mouse", place.instance());
        match place
            .open()
            .and_then(|mut opened| read_block_mouse(&mut opened, &mut mouse))
        {
            Ok(features) => mouse.verified = Some((key, features)),
            Err(error) => mouse.error = Some(error.to_string()),
        }
        details.push(mouse);
    }
    Ok(details)
}

fn read_block_mouse(mouse: &mut OpenBlockMouse, details: &mut Details) -> Result<Vec<Feature>, Error> {
    details.firmware = Some(mouse.mouse.firmware()?);
    let config = mouse.mouse.read()?;
    details.onboard_profile = Some(config.profile() + 1);
    details.dpi = config.stages().get(config.active_stage()).map(|stage| stage.dpi);
    Ok(vec![
        Feature::Dpi,
        Feature::ReportRate,
        Feature::Profiles,
        Feature::Buttons,
    ])
}

fn read_mouse(mouse: &mut OpenDevice, details: &mut Details) -> Result<Vec<Feature>, Error> {
    let mut features = Vec::new();
    details.dpi = optional(mouse.hidpp.sensor_dpi(0))?.map(|dpi| dpi.current);
    if details.dpi.is_some() {
        features.push(Feature::Dpi);
    }
    match OnboardState::read(&mut mouse.hidpp) {
        Ok(state) => {
            details.onboard_profile = state.active;
            if !state.directory.is_empty() {
                features.push(Feature::Profiles);
                if state.description.button_count > 0 {
                    features.push(Feature::Buttons);
                }
            }
        }
        Err(Error::Hidpp(hidpp::Error::FeatureNotSupported(_))) => {}
        Err(error) => return Err(error),
    }
    if mouse
        .hidpp
        .feature_index(hidpp::feature::ADJUSTABLE_REPORT_RATE)?
        .is_some()
    {
        features.push(Feature::ReportRate);
    }
    if mouse.hidpp.feature_index(hidpp::feature::COLOR_LED_EFFECTS)?.is_some() {
        features.push(Feature::Lighting);
    }
    Ok(features)
}

fn read_keyboard(keyboard: &mut OpenKeyboard, details: &mut Details) -> Result<Vec<Feature>, Error> {
    let identity = keyboard.nxp.identity()?;
    if identity.bootloader_mode {
        return Ok(Vec::new());
    }
    details.firmware = Some(format_version(identity.firmware));
    Ok(vec![Feature::Lighting, Feature::Brightness])
}

/// The kind as the local channel names it.
pub fn kind_name(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Mouse => "mouse",
        DeviceKind::Keyboard => "keyboard",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_named_as_the_device_files_name_them() {
        let db = DeviceDb::builtin().unwrap();
        let g502 = db.find_id("g502").unwrap();
        let k70 = db.find_id("k70").unwrap();
        assert_eq!(
            Plugged::of(g502),
            Plugged {
                id: "g502".to_owned(),
                name: g502.name.clone(),
                kind: "mouse",
            }
        );
        assert_eq!(Plugged::of(k70).kind, "keyboard");
    }
}
