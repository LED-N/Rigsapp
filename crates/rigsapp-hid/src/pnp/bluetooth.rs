//! Windows Bluetooth batteries (Classic and LE). Only the PnP database is
//! queried. We never initiate a Bluetooth connection or wake a peripheral.
//! Windows may retain old battery levels even for long-disconnected devices.
use super::{Node, strings, wide};
use std::collections::{BTreeMap, BTreeSet};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Devices::DeviceQuery::DevObjectTypeDeviceContainer;
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_FriendlyName, DEVPKEY_DeviceContainer_IsConnected, DEVPROP_STORE_SYSTEM, DEVPROP_TYPE_BOOLEAN,
    DEVPROP_TYPE_BYTE, DEVPROP_TYPE_STRING, DEVPROPCOMPKEY, DEVPROPERTY,
};
use windows_sys::Win32::Foundation::DEVPROPKEY;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::{GUID, w};

// The Bluetooth stack's byte on a BTHLE device or a classic BTHENUM profile.
// This differs from the Shell property System.Devices.BatteryLife.
const BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// Local PnP container, used only to disambiguate devices on the same PC.
    pub container: String,
    pub name: String,
    pub percent: u8,
}

#[derive(Default)]
struct Group {
    name: Option<String>,
    device: BTreeSet<u8>,
    profiles: BTreeSet<u8>,
}

impl Group {
    fn add(&mut self, root: bool, name: Option<String>, percent: Option<u8>) {
        if root && let Some(s) = name {
            let s = s.trim();
            if !s.is_empty() && s.len() <= 160 && !s.chars().any(char::is_control) {
                self.name = Some(s.to_owned());
            }
        }
        if let Some(p @ 0..=100) = percent {
            if root {
                self.device.insert(p);
            } else {
                self.profiles.insert(p);
            }
        }
    }

    fn reading(self, container: String, connected: impl FnOnce(&str) -> Option<bool>) -> Option<Reading> {
        let values = if self.device.is_empty() {
            self.profiles
        } else {
            self.device
        };
        // No guessed level for two different readings on the same container.
        if values.len() != 1 || connected(&container) != Some(true) {
            return None;
        }
        Some(Reading {
            container,
            name: self.name.unwrap_or_else(|| "Bluetooth".to_owned()),
            percent: *values.first()?,
        })
    }
}

/// Convert the raw little-endian Windows GUID into a device-container identity.
fn identity([a, b, c, d]: [u32; 4]) -> String {
    let c = c.swap_bytes();
    format!(
        "{{{a:08x}-{:04x}-{:04x}-{:04x}-{:04x}{:08x}}}",
        b & 0xffff,
        b >> 16,
        c >> 16,
        c & 0xffff,
        d.swap_bytes()
    )
}

fn nodes(bus: &str) -> Vec<String> {
    let bus = wide(bus);
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    for _ in 0..3 {
        let mut size = 0;
        // SAFETY: NUL-terminated enumerator, valid output pointer. No service is created.
        let result = unsafe { CM_Get_Device_ID_List_SizeW(&raw mut size, bus.as_ptr(), flags) };
        if result != CR_SUCCESS || !(2..=1_048_576).contains(&size) {
            break;
        }
        let mut text = vec![0_u16; size as usize];
        // SAFETY: text has size UTF-16 elements, bus is still live.
        let result = unsafe { CM_Get_Device_ID_ListW(bus.as_ptr(), text.as_mut_ptr(), size, flags) };
        if result == CR_BUFFER_SMALL {
            continue;
        }
        if result == CR_SUCCESS {
            return strings(&text);
        }
        break;
    }
    Vec::new()
}

fn percent(node: Node) -> Option<u8> {
    let mut kind = 0;
    let mut value = 0_u8;
    let mut size = 1;
    // SAFETY: the three outputs are live, and the declared one-byte buffer
    // cannot be overrun even if a driver publishes a different type.
    let result = unsafe { CM_Get_DevNode_PropertyW(node.0, &BATTERY, &raw mut kind, &raw mut value, &raw mut size, 0) };
    (result == CR_SUCCESS && kind == DEVPROP_TYPE_BYTE && size == 1 && value <= 100).then_some(value)
}

// DevQuery is optional on older systems. cfgmgr32 is already statically
// imported by this module for CM_Get_*, so it stays loaded for our lifetime.
type Get =
    unsafe extern "system" fn(i32, *const u16, u32, u32, *const DEVPROPCOMPKEY, *mut u32, *mut *mut DEVPROPERTY) -> i32;
type Free = unsafe extern "system" fn(u32, *const DEVPROPERTY);
struct Query(Get, Free);
impl Query {
    fn api() -> Option<Self> {
        // SAFETY: constant DLL name, terminated export names, and signatures
        // from devquery.h. Both exports are required before issuing a query.
        unsafe {
            let module = GetModuleHandleW(w!("cfgmgr32.dll"));
            if module.is_null() {
                return None;
            }
            let get = GetProcAddress(module, c"DevGetObjectProperties".as_ptr().cast())?;
            let free = GetProcAddress(module, c"DevFreeObjectProperties".as_ptr().cast())?;
            Some(Self(
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Get>(get),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Free>(free),
            ))
        }
    }

    fn connected(&self, id: &str) -> Option<bool> {
        let id = wide(id);
        let key = DEVPROPCOMPKEY {
            Key: DEVPKEY_DeviceContainer_IsConnected,
            Store: DEVPROP_STORE_SYSTEM,
            LocaleName: std::ptr::null(),
        };
        let mut size = 0;
        let mut properties: *mut DEVPROPERTY = std::ptr::null_mut();
        // SAFETY: one live request key, a NUL-terminated id and two valid output pointers.
        let hr = unsafe {
            (self.0)(
                DevObjectTypeDeviceContainer,
                id.as_ptr(),
                0,
                1,
                &key,
                &raw mut size,
                &raw mut properties,
            )
        };
        if hr < 0 || properties.is_null() {
            return None;
        }
        // SAFETY: the success result owns size records. Missing properties are
        // returned as EMPTY. Copy the single byte before freeing the entire result.
        unsafe {
            let value = if size == 1
                && (*properties).Type == DEVPROP_TYPE_BOOLEAN
                && (*properties).BufferSize == 1
                && !(*properties).Buffer.is_null()
            {
                Some(*(*properties).Buffer.cast::<u8>() != 0)
            } else {
                None
            };
            (self.1)(size, properties);
            value
        }
    }
}

pub fn connected() -> Vec<Reading> {
    let Some(query) = Query::api() else { return Vec::new() };
    let mut groups = BTreeMap::<[u32; 4], Group>::new();
    for bus in ["BTHLE", "BTHENUM"] {
        for id in nodes(bus) {
            let Some(node) = Node::of_id(&id) else { continue };
            let Some(guid) = node.container_guid() else { continue };
            let main = id
                .split('\\')
                .nth(1)
                .is_some_and(|s| s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("DEV_")));
            let name = if main {
                node.property(&DEVPKEY_Device_FriendlyName, DEVPROP_TYPE_STRING)
                    .and_then(|mut v| v.pop())
            } else {
                None
            };
            groups.entry(guid).or_default().add(main, name, percent(node));
        }
    }
    groups
        .into_iter()
        .filter_map(|(id, group)| group.reading(identity(id), |s| query.connected(s)))
        .take(32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_disconnected_invalid_or_conflicting_readings_are_never_live() {
        for connection in [None, Some(false)] {
            let mut group = Group::default();
            group.add(true, Some("Old headset".into()), Some(65));
            assert!(group.reading(String::new(), |_| connection).is_none());
        }
        let mut group = Group::default();
        group.add(false, None, Some(255));
        assert!(group.reading(String::new(), |_| panic!("no valid value")).is_none());
        let mut group = Group::default();
        group.add(false, None, Some(17));
        group.add(false, None, Some(18));
        assert!(group.reading(String::new(), |_| Some(true)).is_none());
    }
    #[test]
    fn classic_profiles_join_their_parent_and_device_level_takes_precedence() {
        let mut group = Group::default();
        group.add(false, Some("Hands-Free".into()), Some(73));
        group.add(true, Some(" Headphones ".into()), None);
        group.add(false, None, Some(73));
        let id = identity([0x104ea319, 0x47016ee2, 0xdb8d47bd, 0xe5bb25f4]);
        assert_eq!(id, "{104ea319-6ee2-4701-bd47-8ddbf425bbe5}");
        let record = group.reading(id, |_| Some(true)).unwrap();
        assert_eq!(record.name, "Headphones");
        assert_eq!(record.percent, 73);
        let mut group = Group::default();
        group.add(true, Some("x\nbad".into()), Some(0));
        group.add(false, None, Some(90));
        let record = group.reading("y".into(), |_| Some(true)).unwrap();
        assert_eq!((record.name.as_str(), record.percent), ("Bluetooth", 0));
    }
    #[test]
    fn passive_windows_database_probe() {
        let levels = connected();
        assert!(levels.iter().all(|l| l.percent <= 100));
        let count = Query::api().map(|q| {
            super::super::hid_paths()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| Node::of_path(&p)?.container_guid())
                .collect::<BTreeSet<_>>()
                .iter()
                .filter(|id| q.connected(&identity(**id)).is_some())
                .count()
        });
        println!(
            "Windows container states available: {count:?}, connected Bluetooth batteries: {}",
            levels.len()
        );
    }
}
