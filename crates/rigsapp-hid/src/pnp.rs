//! What Windows already knows about the HID devices plugged in (the Plug and Play database),
//! through the configuration manager (`cfgmgr32`).
//!
//! No device is opened and nothing is asked of any: USB IDs, usages, names and serial numbers
//! were read by Windows when each device was plugged in. Asking again is what hidapi did, and
//! it made a Blue Yeti's audio skip, or took 5 s per question with a device that hangs (see
//! `listing`).
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

pub mod bluetooth;
pub mod drivers;

use std::{io, ptr};

pub use rigsapp_core::wide;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_ALL_DEVICES, CM_GET_DEVICE_INTERFACE_LIST_FLAGS, CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
    CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
    CM_Get_Device_Interface_PropertyW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_MapCrToWin32Err,
    CONFIGRET, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::GUID_DEVINTERFACE_HID;
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_ContainerId, DEVPKEY_Device_FriendlyName,
    DEVPKEY_Device_HardwareIds, DEVPKEY_Device_InstanceId, DEVPKEY_DeviceInterface_FriendlyName, DEVPROP_TYPE_GUID,
    DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
};
use windows_sys::Win32::Foundation::{DEVPROPKEY, ERROR_INVALID_DATA};
use windows_sys::core::GUID;

/// Longest property read here, in UTF-16 units: an instance ID is at most 200, and a HID
/// collection has a handful of hardware IDs.
const PROPERTY_LEN: usize = 4096;

/// The device interface path of every HID collection plugged in.
pub fn hid_paths() -> io::Result<Vec<String>> {
    interface_paths(&GUID_DEVINTERFACE_HID)
}

/// The name an interface has of its own, whatever its device is called.
pub fn interface_name(path: &str) -> Option<String> {
    let path = wide(path);
    property(DEVPROP_TYPE_STRING, |kind, buffer, size| {
        // SAFETY: a NUL-terminated path and a live key; `property` guarantees the rest.
        unsafe {
            CM_Get_Device_Interface_PropertyW(
                path.as_ptr(),
                &DEVPKEY_DeviceInterface_FriendlyName,
                kind,
                buffer,
                size,
                0,
            )
        }
    })?
    .pop()
}

/// The path of every interface of this class that is there now.
pub fn interface_paths(class: &GUID) -> io::Result<Vec<String>> {
    listed(class, CM_GET_DEVICE_INTERFACE_LIST_PRESENT)
}

/// The same, with those of devices unplugged since (or plugged in elsewhere).
pub fn known_interface_paths(class: &GUID) -> io::Result<Vec<String>> {
    listed(class, CM_GET_DEVICE_INTERFACE_LIST_ALL_DEVICES)
}

fn listed(class: &GUID, which: CM_GET_DEVICE_INTERFACE_LIST_FLAGS) -> io::Result<Vec<String>> {
    // A device plugged in between the two calls makes the list longer: asked again.
    loop {
        let mut length = 0u32;
        // SAFETY: the out-pointer is a valid local; a null device ID means every device.
        let result = unsafe { CM_Get_Device_Interface_List_SizeW(&raw mut length, class, ptr::null(), which) };
        check(result)?;
        let mut buffer = vec![0u16; length as usize];
        // SAFETY: `buffer` has room for `length` UTF-16 units, which the call never exceeds.
        let result = unsafe { CM_Get_Device_Interface_ListW(class, ptr::null(), buffer.as_mut_ptr(), length, which) };
        if result == CR_BUFFER_SMALL {
            continue;
        }
        check(result)?;
        return Ok(strings(&buffer));
    }
}

/// A device in the tree Windows keeps (a collection, its USB interface, the USB device, its
/// hub…): a number, valid as long as the device is there.
#[derive(Debug, Clone, Copy)]
pub struct Node(u32);

impl Node {
    /// Windows' own number for it, for the calls made elsewhere.
    pub fn number(self) -> u32 {
        self.0
    }

    /// The device behind an interface path; `None` when it has just gone.
    pub fn of_path(path: &str) -> Option<Self> {
        let path = wide(path);
        let id = property(DEVPROP_TYPE_STRING, |kind, buffer, size| {
            // SAFETY: a NUL-terminated path, and what `property` guarantees for the rest.
            unsafe {
                CM_Get_Device_Interface_PropertyW(path.as_ptr(), &DEVPKEY_Device_InstanceId, kind, buffer, size, 0)
            }
        })?;
        Self::of_id(id.first()?)
    }

    fn of_id(instance: &str) -> Option<Self> {
        let id = wide(instance);
        let mut node = 0;
        // SAFETY: the out-pointer is a valid local, `id` is NUL-terminated.
        let result = unsafe { CM_Locate_DevNodeW(&raw mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
        (result == CR_SUCCESS).then_some(Self(node))
    }

    /// What this device hangs from: the interface of a collection, the device of an interface…
    pub fn parent(self) -> Option<Self> {
        let mut parent = 0;
        // SAFETY: the out-pointer is a valid local.
        let result = unsafe { CM_Get_Parent(&raw mut parent, self.0, 0) };
        (result == CR_SUCCESS).then_some(Self(parent))
    }

    /// Such as `USB\VID_046D&PID_C08B\0A6A31493833`.
    pub fn instance_id(self) -> Option<String> {
        self.property(&DEVPKEY_Device_InstanceId, DEVPROP_TYPE_STRING)?.pop()
    }

    /// Non-USB collections may still belong to a common Windows device container.
    pub fn container(self) -> Option<String> {
        self.container_guid().map(|guid| format!("container:{guid:08x?}"))
    }

    fn container_guid(self) -> Option<[u32; 4]> {
        let mut guid = [0u32; 4];
        let mut size = 16;
        let mut kind = 0;
        // SAFETY: the three out-pointers are valid; guid holds exactly size bytes.
        let result = unsafe {
            CM_Get_DevNode_PropertyW(
                self.0,
                &DEVPKEY_Device_ContainerId,
                &raw mut kind,
                guid.as_mut_ptr().cast(),
                &raw mut size,
                0,
            )
        };
        // The system container is shared by unrelated built-in devices.
        if result != CR_SUCCESS
            || kind != DEVPROP_TYPE_GUID
            || size != 16
            || guid == [0; 4]
            || guid == [u32::MAX, u32::MAX, u32::MAX, 0xfeff_ffff]
        {
            return None;
        }
        Some(guid)
    }

    /// From the most precise to the most general.
    pub fn hardware_ids(self) -> Vec<String> {
        self.property(&DEVPKEY_Device_HardwareIds, DEVPROP_TYPE_STRING_LIST)
            .unwrap_or_default()
    }

    /// What the device calls itself (its USB product name).
    pub fn reported_name(self) -> Option<String> {
        self.property(&DEVPKEY_Device_BusReportedDeviceDesc, DEVPROP_TYPE_STRING)?
            .pop()
    }

    /// What Windows shows it as, when its driver gives it a name of its own.
    pub fn friendly_name(self) -> Option<String> {
        self.property(&DEVPKEY_Device_FriendlyName, DEVPROP_TYPE_STRING)?.pop()
    }

    fn property(self, key: &DEVPROPKEY, expected: u32) -> Option<Vec<String>> {
        property(expected, |kind, buffer, size| {
            // SAFETY: a live key, and what `property` guarantees for the rest.
            unsafe { CM_Get_DevNode_PropertyW(self.0, key, kind, buffer, size, 0) }
        })
    }
}

/// Reads a text property (or a list of texts) with `read`, which gets pointers to: the
/// property's type, a buffer, and that buffer's size in bytes (updated). `None` when the
/// device has none, or has gone.
fn property(expected: u32, read: impl FnOnce(*mut u32, *mut u8, *mut u32) -> CONFIGRET) -> Option<Vec<String>> {
    // UTF-16 units rather than bytes: aligned for what Windows writes.
    let mut buffer = vec![0u16; PROPERTY_LEN];
    let mut size = (PROPERTY_LEN * 2) as u32;
    let mut kind = 0;
    let result = read(&raw mut kind, buffer.as_mut_ptr().cast(), &raw mut size);
    if result != CR_SUCCESS || kind != expected {
        return None;
    }
    buffer.truncate(size as usize / 2);
    Some(strings(&buffer))
}

/// The texts of a list: each one ends with a NUL, and the list with an empty text.
fn strings(buffer: &[u16]) -> Vec<String> {
    buffer
        .split(|&unit| unit == 0)
        .take_while(|text| !text.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

pub fn check(result: CONFIGRET) -> io::Result<()> {
    if result == CR_SUCCESS {
        return Ok(());
    }
    // SAFETY: converts a number to another.
    let code = unsafe { CM_MapCrToWin32Err(result, ERROR_INVALID_DATA) };
    Err(io::Error::from_raw_os_error(code as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_lists_windows_gives() {
        let list: Vec<u16> = "HID\\A\0HID_DEVICE\0\0".encode_utf16().collect();
        assert_eq!(strings(&list), ["HID\\A", "HID_DEVICE"]);
        assert_eq!(strings(&wide("one")), ["one"]);
        assert!(strings(&[0, 0]).is_empty());
        assert!(strings(&[]).is_empty());
    }

    /// Reads the database only: no device is opened. Any PC has the HID devices it has.
    #[test]
    fn every_collection_listed_is_in_the_tree() {
        for path in hid_paths().unwrap() {
            assert!(path.starts_with(r"\\?\"), "{path}");
            if let Some(node) = Node::of_path(&path) {
                let ids = node.hardware_ids();
                assert!(ids.iter().any(|id| id.starts_with("HID")), "{path}: {ids:?}");
                assert!(node.instance_id().is_some(), "{path}");
            }
        }
        assert!(Node::of_path(r"\\?\HID#RIGSAPP_TEST#0#{4d1e55b2-f16f-11cf-88cb-001111000030}").is_none());
    }
}
