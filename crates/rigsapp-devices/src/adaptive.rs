//! Dynamic HID++ 2.0 discovery for mice absent from the model database.
//! Never assumes an onboard format. Only an advertised 0x2201 can set DPI.
//! Every write resolves both the receiver slot and the peripheral's identity.
use crate::{Error, battery::LOGITECH, inventory::instance, paired, vendor};
use rigsapp_core::device_db::DeviceDb;
use rigsapp_hid::{
    Transport,
    listing::{HidList, Wanted},
    logitech_hidpp20::{self as hidpp, DeviceType, FoundState, Hidpp20Device, HidppEndpoint, Survey},
};

#[derive(Clone, Debug)]
pub struct Mouse {
    pub key: String,
    pub name: String,
    pub slot: u8,
    pub dpi: u16,
    pub available: String,
    pub rate: Option<u16>,
    pub writable: bool,
}

fn unknown_devices() -> Result<Vec<HidppEndpoint>, Error> {
    let db = DeviceDb::builtin()?;
    let list = HidList::of([Wanted::vendor(LOGITECH)])?;
    let mut endpoints = Vec::new();
    for group in list.groups() {
        let Some(c) = group.collections().next() else { continue };
        if db.find(LOGITECH, c.product_id).is_none() {
            endpoints.extend(hidpp::find_endpoints(&group, LOGITECH, c.product_id));
        }
    }
    Ok(endpoints)
}

fn identity(endpoint: &HidppEndpoint, slot: u8, unit: Option<&str>) -> String {
    let path = endpoint
        .long_path
        .as_ref()
        .or(endpoint.short_path.as_ref())
        .map_or("", String::as_str);
    instance("hidpp", &format!("{path}#{slot}#{}", unit.unwrap_or_default()))
}
fn settings<T: Transport>(mouse: &mut Hidpp20Device<T>) -> Result<(u16, String), Error> {
    if mouse.dpi_sensor_count()? == 0 {
        return Err("no DPI sensor".into());
    }
    let supported = mouse.dpi_list(0)?;
    let current = mouse.sensor_dpi(0)?.current;
    Ok((current, supported.to_string()))
}
fn describe(db: &DeviceDb, endpoint: &HidppEndpoint, slot: u8, name: Option<String>) -> Result<Mouse, Error> {
    let mut mouse = Hidpp20Device::new(endpoint.open()?, slot);
    // A mouse of the base has its own page.
    if paired::who_is(&mut mouse, db, name.as_deref()).is_some() {
        return Err("a mouse of the base".into());
    }
    let unit = mouse.unit_id().ok().flatten();
    let (dpi, available) = settings(&mut mouse)?;
    let rate = mouse
        .report_interval_ms()
        .ok()
        .and_then(|i| 1000u16.checked_div(i.into()));
    let key = identity(endpoint, slot, unit.as_deref());
    Ok(Mouse {
        key,
        name: name
            .or_else(|| endpoint.product.clone())
            .unwrap_or_else(|| "Logitech HID++".to_owned()),
        slot,
        dpi,
        available,
        rate,
        writable: unit.is_some(),
    })
}

pub fn scan() -> Result<Vec<Mouse>, Error> {
    let db = DeviceDb::builtin()?;
    let mut result = Vec::new();
    for endpoint in unknown_devices()? {
        let Ok(transport) = endpoint.open() else { continue };
        let mut device = Hidpp20Device::new(transport, hidpp::DEVICE_INDEX_CORDED);
        let devices = match device.survey(false) {
            Ok(Survey::Direct(found)) => vec![found],
            Ok(Survey::Receiver(slots)) => slots,
            Err(_) => continue,
        };
        drop(device);
        for found in devices {
            if let FoundState::Answered {
                kind: Some(DeviceType::Mouse | DeviceType::Trackball),
                name,
                ..
            } = found.state
            {
                if let Ok(mouse) = describe(&db, &endpoint, found.device_index, name) {
                    result.push(mouse)
                }
            }
        }
    }
    Ok(result)
}

fn set_checked<T: Transport>(device: &mut Hidpp20Device<T>, dpi: u16) -> Result<u16, Error> {
    if dpi == 0 || !device.dpi_list(0)?.contains(dpi) {
        return Err("DPI not supported by this sensor".into());
    }
    let new = device.set_sensor_dpi(0, dpi)?.current;
    if new != dpi {
        return Err(format!("device reported {new} DPI after setting {dpi}").into());
    }
    Ok(new)
}

/// No fallback to a neighbouring slot if the mouse was replaced or went to sleep.
pub fn set_dpi(key: &str, dpi: u16) -> Result<u16, Error> {
    if let Some(app) = vendor::running_vendor_app(LOGITECH)? {
        return Err(format!("close {app} first").into());
    }
    let mut candidates = scan()?.into_iter().filter(|m| m.key == key && m.writable);
    let mouse = candidates.next().ok_or("mouse unavailable or missing unit ID")?;
    if candidates.next().is_some() {
        return Err("ambiguous device".into());
    }
    for endpoint in unknown_devices()? {
        let Ok(transport) = endpoint.open() else { continue };
        let mut device = Hidpp20Device::new(transport, mouse.slot);
        let Ok(Some(unit)) = device.unit_id() else { continue };
        if identity(&endpoint, mouse.slot, Some(&unit)) != key {
            continue;
        }
        if !matches!(device.device_type()?, DeviceType::Mouse | DeviceType::Trackball) {
            return Err("device changed".into());
        }
        return set_checked(&mut device, dpi);
    }
    Err("device changed during discovery".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_hid::fake::SimulatedMouse;
    #[test]
    fn generic_dpi_has_no_flash_path() {
        let mut device = Hidpp20Device::new(SimulatedMouse::g502(), hidpp::DEVICE_INDEX_CORDED);
        assert!(set_checked(&mut device, 801).is_err());
        assert_eq!(device.transport().calls(hidpp::feature::ADJUSTABLE_DPI, 3), 0);
        assert_eq!(set_checked(&mut device, 800).unwrap(), 800);
        assert!(device.transport().sectors_written().is_empty());
    }
}
