//! The driver of every device plugged in, from the Plug and Play database: no device is opened.
use super::*;
use crate::driver_node::{DriverNode, InstalledDriver};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_PRESENT, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_Class, DEVPKEY_Device_CompatibleIds, DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_DriverDate,
    DEVPKEY_Device_DriverInfPath, DEVPKEY_Device_DriverProvider, DEVPKEY_Device_DriverVersion, DEVPROP_TYPE_FILETIME,
};
use windows_sys::Win32::Foundation::FILETIME;

/// From 1601-01-01, where a FILETIME starts, to 1970-01-01.
const DAYS_1601_TO_1970: i64 = 134_774;
/// A FILETIME counts tenths of microseconds.
const TICKS_PER_DAY: i64 = 864_000_000_000;

/// Every device there now.
pub fn nodes() -> io::Result<Vec<DriverNode>> {
    Ok(instances()?
        .into_iter()
        .filter_map(|instance| Node::of_id(&instance).map(|node| (instance, node)))
        .map(|(instance, node)| {
            let text = |key| {
                node.property(key, DEVPROP_TYPE_STRING)
                    .and_then(|mut texts| texts.pop())
                    .unwrap_or_default()
            };
            let mut ids = node.hardware_ids();
            ids.extend(
                node.property(&DEVPKEY_Device_CompatibleIds, DEVPROP_TYPE_STRING_LIST)
                    .unwrap_or_default(),
            );
            let inf = text(&DEVPKEY_Device_DriverInfPath);
            DriverNode {
                parent: node.parent().and_then(Node::instance_id),
                container: node.container(),
                class: text(&DEVPKEY_Device_Class),
                name: node.friendly_name().unwrap_or_else(|| text(&DEVPKEY_Device_DeviceDesc)),
                ids,
                driver: (!inf.is_empty()).then(|| InstalledDriver {
                    provider: text(&DEVPKEY_Device_DriverProvider),
                    version: text(&DEVPKEY_Device_DriverVersion),
                    date: driver_date(node),
                    inf,
                }),
                instance,
            }
        })
        .collect())
}

fn instances() -> io::Result<Vec<String>> {
    loop {
        let mut length = 0u32;
        // SAFETY: the out-pointer is a valid local; no filter text goes with this flag.
        let result = unsafe { CM_Get_Device_ID_List_SizeW(&raw mut length, ptr::null(), CM_GETIDLIST_FILTER_PRESENT) };
        check(result)?;
        let mut buffer = vec![0u16; length as usize];
        // SAFETY: `buffer` has room for `length` UTF-16 units, which the call never exceeds.
        let result =
            unsafe { CM_Get_Device_ID_ListW(ptr::null(), buffer.as_mut_ptr(), length, CM_GETIDLIST_FILTER_PRESENT) };
        // A device plugged in between the two calls makes the list longer: asked again.
        if result == CR_BUFFER_SMALL {
            continue;
        }
        check(result)?;
        return Ok(strings(&buffer));
    }
}

fn driver_date(node: Node) -> Option<i32> {
    let mut time = FILETIME::default();
    let mut size = size_of::<FILETIME>() as u32;
    let mut kind = 0;
    // SAFETY: the three out-pointers are valid locals; `time` holds exactly `size` bytes.
    let result = unsafe {
        CM_Get_DevNode_PropertyW(
            node.0,
            &DEVPKEY_Device_DriverDate,
            &raw mut kind,
            (&raw mut time).cast(),
            &raw mut size,
            0,
        )
    };
    if result != CR_SUCCESS || kind != DEVPROP_TYPE_FILETIME || size as usize != size_of::<FILETIME>() {
        return None;
    }
    let ticks = (i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime);
    i32::try_from(ticks / TICKS_PER_DAY - DAYS_1601_TO_1970).ok()
}
