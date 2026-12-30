//! Battery status for the numbered 64-byte Keychron 8K mouse protocol.
//! Only the "get device info" request. No pairing, settings, slot selection,
//! keyboard, firmware or RGB commands. The 65-byte Nordic protocol is distinct.
//! Protocol references, supported IDs and limits: docs/compatibilite.md.
use crate::listing::{Collection, HidList};
#[cfg(any(test, windows))]
use crate::{
    Transport,
    battery::{BatteryLevel, BatteryStatus, Charging},
};
#[cfg(any(test, windows))]
use std::time::{Duration, Instant};

pub const VENDOR: u16 = 0x3434;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    pub receiver: bool,
}

pub fn candidate(c: &Collection) -> Option<Model> {
    if (c.vendor_id, c.usage_page, c.usage) != (VENDOR, 0xffc1, 1)
        || c.interface_number < 0
        || !c.instance().get(..4).is_some_and(|s| s.eq_ignore_ascii_case("USB\\"))
    {
        return None;
    }
    let (name, receiver) = match c.product_id {
        0xd028 => ("Keychron Ultra-Link 8K", true),
        0xd05a => ("Keychron TurboLink 8K", true),
        0xd048 => ("Keychron M5", false),
        0xd09d => ("Keychron G6 HE 8K", false),
        _ => return None,
    };
    Some(Model { name, receiver })
}

pub fn unique(group: &HidList) -> Option<(&Collection, Model)> {
    let mut candidates = group.collections().filter_map(|c| Some((c, candidate(c)?)));
    let item = candidates.next()?;
    candidates.next().is_none().then_some(item)
}

#[cfg(any(test, windows))]
fn decode(report: &[u8]) -> Option<BatteryStatus> {
    // Includes the HID report number. A zero level is also used for sleep.
    if report.len() != 64 || report[..2] != [0xb4, 6] {
        return None;
    }
    let power = report[20];
    let level = power & 127;
    (1..=100).contains(&level).then_some(BatteryStatus {
        feature: 0,
        level: BatteryLevel::Percent(level),
        charging: if power & 128 != 0 {
            Charging::Charging
        } else {
            Charging::Discharging
        },
        raw: [0xb4, 6, power, 0],
    })
}

#[cfg(any(test, windows))]
fn read(transport: &mut impl Transport) -> Option<BatteryStatus> {
    let mut query = [0; 64];
    query[0] = 0xb3;
    query[1] = 6;
    if !transport.can_write(0xb3) {
        return None;
    }
    transport.write(&query).ok()?;
    let until = Instant::now() + Duration::from_millis(500);
    for _ in 0..16 {
        let timeout = until.checked_duration_since(Instant::now())?;
        let reply = transport.read(timeout).ok()??;
        if let Some(level) = decode(&reply) {
            return Some(level);
        }
    }
    None
}

#[cfg(windows)]
/// Each mouse plugged in, and what `ask` makes of it: it is handed the name of the device and
/// how to read it, as often as it wants.
pub fn connected<T>(
    ask: impl Fn(&str, &Model, &mut dyn FnMut() -> Result<Option<BatteryStatus>, crate::TransportError>) -> Option<T>,
) -> Vec<(String, Model, T)> {
    use crate::{hid_transport::HidTransport, listing::Wanted};
    let Ok(list) = HidList::of([Wanted::vendor(VENDOR)]) else {
        return Vec::new();
    };
    list.groups()
        .into_iter()
        .filter_map(|group| {
            let (c, model) = unique(&group)?;
            if !crate::gamepad::physical(&c.path) {
                return None;
            }
            // Verify VID, PID, usage, lengths and both report IDs on the handle
            // itself. Never fall back to another report or protocol on failure.
            let mut read = || Ok(read(&mut HidTransport::vendor_pair(c, 0xb4, 0xb3, 64)?));
            let told = ask(c.instance(), &model, &mut read)?;
            Some((c.instance().to_owned(), model, told))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeTransport;
    fn reply(byte: u8) -> Vec<u8> {
        let mut d = vec![0; 64];
        d[0] = 0xb4;
        d[1] = 6;
        d[20] = byte;
        d
    }
    #[test]
    fn restrict_vendor_query_to_unique_usb_mouse_status_endpoint() {
        let c = Collection::sample((VENDOR, 0xd05a), (0xffc1, 1), 2, r"USB\A", "feature");
        assert!(candidate(&c).unwrap().receiver);
        assert!(unique(&HidList::from_collections(vec![c.clone(), c.clone()])).is_none());
        let cable = Collection {
            product_id: 0xd09d,
            ..c.clone()
        };
        assert!(!candidate(&cable).unwrap().receiver);
        for bad in [
            Collection {
                usage_page: 1,
                usage: 2,
                ..c.clone()
            },
            Collection {
                usage_page: 0xff0a,
                ..c.clone()
            },
            Collection { usage: 2, ..c.clone() },
            Collection {
                vendor_id: 1,
                ..c.clone()
            },
            Collection {
                product_id: 0xd086,
                ..c.clone()
            },
            Collection {
                device: None,
                ..c.clone()
            },
            Collection {
                interface_number: -1,
                ..c.clone()
            },
        ] {
            assert!(candidate(&bad).is_none());
        }
    }
    #[test]
    fn one_device_info_request_no_fallback_and_strict_percentages() {
        let mut request = vec![0; 64];
        request[..2].copy_from_slice(&[0xb3, 6]);
        let mut fake = FakeTransport::with_output_reports(&[0xb3]);
        let mut wrong = reply(62);
        wrong[1] = 0x07;
        fake.expect(request.clone(), vec![wrong, reply(0x80 | 61)]);
        let status = read(&mut fake).unwrap();
        assert_eq!(status.charging, Charging::Charging);
        assert_eq!(status.level.percent(), Some(61));
        fake.expect(request, vec![]);
        assert!(read(&mut fake).is_none());
        fake.assert_script_done();
        assert!(read(&mut FakeTransport::new()).is_none());
        for v in [0_u8, 128, 101, 255] {
            assert!(decode(&reply(v)).is_none());
        }
        for n in 0..64 {
            assert!(decode(&reply(100)[..n]).is_none());
        }
        assert_eq!(decode(&reply(100)).unwrap().charging, Charging::Discharging);
    }
}
