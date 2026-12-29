use std::io;

#[cfg(windows)]
use crate::pnp::{self, Node};
#[cfg(not(windows))]
use crate::unsupported::pnp::{self, Node};

/// How far above a collection its USB device is looked for (2 for a USB interface, 3 for the
/// virtual collection of Windows' Dynamic Lighting).
const MAX_PARENTS: usize = 6;

/// Devices to list: one product, or every product of a vendor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub vendor_id: u16,
    /// `None`: every product of the vendor.
    pub product_id: Option<u16>,
}

impl Wanted {
    pub fn product(vendor_id: u16, product_id: u16) -> Self {
        Self {
            vendor_id,
            product_id: Some(product_id),
        }
    }

    pub fn vendor(vendor_id: u16) -> Self {
        Self {
            vendor_id,
            product_id: None,
        }
    }

    /// The device whose collection has this path.
    pub fn at_path(path: &str) -> Option<Self> {
        usb_ids(path).map(|(vendor_id, product_id)| Self::product(vendor_id, product_id))
    }

    fn covers(self, (vendor_id, product_id): (u16, u16)) -> bool {
        self.vendor_id == vendor_id && self.product_id.is_none_or(|product| product == product_id)
    }
}

/// One HID collection (Windows shows each one as a device of its own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// Its device interface path, to open it.
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    /// The USB interface it is on; -1 when it is not on one (Bluetooth, a virtual device).
    pub interface_number: i32,
    /// What its USB device calls itself.
    pub product: Option<String>,
    /// Its USB device's serial number, when it has one.
    pub serial: Option<String>,
    /// Its version as USB gives it (`bcdDevice`: 0x2703 is 27.03), which some makers number
    /// their firmware with.
    pub revision: Option<u16>,
    /// Its USB parent or (when unavailable) its Windows container: the same for all the collections of one device,
    /// and different for two identical devices, with or without a serial number.
    pub device: Option<String>,
}

impl Collection {
    pub fn instance(&self) -> &str {
        self.device.as_deref().unwrap_or(&self.path)
    }

    /// For the tests that look for a device's collections in a list.
    #[cfg(any(test, feature = "fake"))]
    pub fn sample(
        (vendor_id, product_id): (u16, u16),
        (usage_page, usage): (u16, u16),
        interface_number: i32,
        device: &str,
        path: &str,
    ) -> Self {
        Self {
            path: path.to_owned(),
            vendor_id,
            product_id,
            usage_page,
            usage,
            interface_number,
            product: Some("Sample".to_owned()),
            serial: None,
            revision: None,
            device: Some(device.to_owned()),
        }
    }
}

/// HID collections as they were when listed.
#[derive(Debug, Default)]
pub struct HidList {
    pub(crate) collections: Vec<Collection>,
}

impl HidList {
    /// For the tests: what would have been listed.
    #[cfg(any(test, feature = "fake"))]
    pub fn sample(collections: Vec<Collection>) -> Self {
        Self { collections }
    }

    /// The collections of the wanted devices plugged in.
    pub fn of(wanted: impl IntoIterator<Item = Wanted>) -> io::Result<Self> {
        let wanted: Vec<Wanted> = wanted.into_iter().collect();
        Self::where_ids(|ids| wanted.iter().any(|device| device.covers(ids)))
    }

    /// Every collection of the system.
    pub fn all() -> io::Result<Self> {
        Self::where_ids(|_| true)
    }

    fn where_ids(wanted: impl Fn((u16, u16)) -> bool) -> io::Result<Self> {
        let mut collections = Vec::new();
        // A test finds nothing plugged in, on every PC.
        #[cfg(windows)]
        if rigsapp_core::user_folders::in_tests() {
            return Ok(Self { collections });
        }
        for path in pnp::hid_paths()? {
            // Most paths hold the IDs: the others' are in their hardware IDs.
            if usb_ids(&path).is_some_and(|ids| !wanted(ids)) {
                continue;
            }
            // Gone in between, or not described as expected: skipped.
            let Some(node) = Node::of_path(&path) else { continue };
            let Some(mut collection) = describe(path, &node.hardware_ids()) else {
                continue;
            };
            if !wanted((collection.vendor_id, collection.product_id)) {
                continue;
            }
            let parents = std::iter::successors(node.parent(), |node| node.parent()).take(MAX_PARENTS);
            for (height, parent) in parents.enumerate() {
                let Some(id) = parent.instance_id() else { continue };
                if is_usb_device(&id, collection.vendor_id, collection.product_id) {
                    set_device(&mut collection, id, height, parent.reported_name());
                    break;
                }
            }
            if collection.device.is_none() {
                collection.device = node.container();
                collection.product = node.reported_name();
            }
            collections.push(collection);
        }
        Ok(Self { collections })
    }

    /// A snapshot can be partitioned before looking for vendor endpoints. Never join
    /// unrelated paths solely because the USB model matches.
    pub fn groups(&self) -> Vec<Self> {
        let mut groups = std::collections::BTreeMap::<_, Self>::new();
        for c in &self.collections {
            let key = (c.vendor_id, c.product_id, c.instance());
            groups.entry(key).or_default().collections.push(c.clone());
        }
        groups.into_values().collect()
    }

    pub fn from_collections(collections: Vec<Collection>) -> Self {
        Self { collections }
    }

    /// Keeps only the collections `keep` accepts.
    pub fn retain(&mut self, keep: impl FnMut(&Collection) -> bool) {
        self.collections.retain(keep);
    }

    pub fn collections(&self) -> impl Iterator<Item = &Collection> {
        self.collections.iter()
    }
}

/// What the path and the hardware IDs of a collection say of it.
fn describe(path: String, hardware_ids: &[String]) -> Option<Collection> {
    let ids = |text: &String| usb_ids(text);
    let (vendor_id, product_id) = usb_ids(&path).or_else(|| hardware_ids.iter().find_map(ids))?;
    // Every collection has one such as `HID_DEVICE_UP:FF00_U:0002`.
    let (usage_page, usage) = hardware_ids.iter().find_map(|id| {
        let (page, usage) = id.strip_prefix("HID_DEVICE_UP:")?.split_once("_U:")?;
        Some((
            u16::from_str_radix(page, 16).ok()?,
            u16::from_str_radix(usage, 16).ok()?,
        ))
    })?;
    let interface_number = interface_number(&path).unwrap_or(-1);
    Some(Collection {
        path,
        vendor_id,
        product_id,
        usage_page,
        usage,
        interface_number,
        product: None,
        serial: None,
        revision: hardware_ids.iter().find_map(|id| revision(id)),
        device: None,
    })
}

/// `USB\VID_046D&PID_C08B\0A6A31493833`: the device itself, not one of its interfaces
/// (`USB\VID_046D&PID_C08B&MI_01\…`), nor the hub above.
fn is_usb_device(instance_id: &str, vendor_id: u16, product_id: u16) -> bool {
    let prefix = format!(r"USB\VID_{vendor_id:04X}&PID_{product_id:04X}\");
    instance_id
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(&prefix))
}

/// The USB device of `collection`, found `height` levels above its parent (0: the parent).
fn set_device(collection: &mut Collection, instance_id: String, height: usize, name: Option<String>) {
    // Windows makes up the last part (with `&`) when the device has no serial number.
    collection.serial = instance_id
        .rsplit('\\')
        .next()
        .filter(|serial| !serial.is_empty() && !serial.contains('&'))
        .map(str::to_owned);
    collection.product = name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
    if height == 0 && collection.interface_number < 0 {
        // A device with a single interface: its path does not number it.
        collection.interface_number = 0;
    }
    collection.device = Some(instance_id);
}

/// `…&MI_03&Col01#…` → 3 (hexadecimal, as the rest).
fn interface_number(path: &str) -> Option<i32> {
    let upper = path.to_ascii_uppercase();
    let start = upper.find("&MI_")? + 4;
    i32::from_str_radix(upper.get(start..start + 2)?, 16).ok()
}

/// `HID\VID_046D&PID_C08B&REV_2703&MI_01&Col05` → 0x2703.
fn revision(hardware_id: &str) -> Option<u16> {
    let start = hardware_id.find("&REV_")? + 5;
    u16::from_str_radix(hardware_id.get(start..start + 4)?, 16).ok()
}

/// The USB IDs in a device interface path or a hardware ID: `\\?\HID#VID_1B1C&PID_1B33&MI_00#…`
/// → (0x1B1C, 0x1B33). Bluetooth writes `VID&02046D_PID&B023` (the first digits say who gave
/// the vendor ID). The case varies with the driver.
pub fn usb_ids(text: &str) -> Option<(u16, u16)> {
    let upper = text.to_ascii_uppercase();
    let hex_after = |tag: &str| {
        let rest = &upper[upper.find(tag)? + tag.len()..];
        if let Some(rest) = rest.strip_prefix('_') {
            return u16::from_str_radix(rest.get(..4)?, 16).ok();
        }
        let rest = rest.strip_prefix('&')?;
        let end = rest.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(rest.len());
        u16::from_str_radix(rest.get(end.checked_sub(4)?..end)?, 16).ok()
    };
    Some((hex_after("VID")?, hex_after("PID")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g502_long() -> Collection {
        let path = r"\\?\HID#VID_046D&PID_C08B&MI_01&Col05#8&3b22963&0&0004#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let ids = [
            r"HID\VID_046D&PID_C08B&REV_2703&MI_01&Col05",
            r"HID\VID_046D&PID_C08B&MI_01&Col05",
            r"HID\VID_046D&UP:FF00_U:0002",
            "HID_DEVICE_UP:FF00_U:0002",
            "HID_DEVICE_UPR:FF00-FFFF",
            "HID_DEVICE",
        ];
        describe(path.to_owned(), &ids.map(str::to_owned)).unwrap()
    }

    #[test]
    fn describes_a_collection_without_asking_the_device() {
        let mut collection = g502_long();
        assert_eq!((collection.vendor_id, collection.product_id), (0x046D, 0xC08B));
        assert_eq!((collection.usage_page, collection.usage), (0xFF00, 0x0002));
        assert_eq!(collection.interface_number, 1);
        assert_eq!(collection.revision, Some(0x2703));
        assert!(!is_usb_device(
            r"USB\VID_046D&PID_C08B&MI_01\7&4f6d163&0&0001",
            0x046D,
            0xC08B
        ));
        assert!(!is_usb_device(r"USB\VID_05E3&PID_0608\5&cc3f949&0&11", 0x046D, 0xC08B));
        let device = r"USB\VID_046D&PID_C08B\0A6A31493833";
        assert!(is_usb_device(device, 0x046D, 0xC08B));
        set_device(
            &mut collection,
            device.to_owned(),
            1,
            Some("G502 HERO Gaming Mouse ".to_owned()),
        );
        assert_eq!(collection.serial.as_deref(), Some("0A6A31493833"));
        assert_eq!(collection.product.as_deref(), Some("G502 HERO Gaming Mouse"));
        assert_eq!(collection.device.as_deref(), Some(device));
    }

    #[test]
    fn a_device_with_one_interface_and_no_serial_number() {
        let path = r"\\?\HID#VID_1B1C&PID_0C18#7&2e2c887&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let ids = ["HID_DEVICE_UP:FF00_U:0001".to_owned()];
        let mut collection = describe(path.to_owned(), &ids).unwrap();
        assert_eq!(collection.interface_number, -1);
        set_device(
            &mut collection,
            r"USB\VID_1B1C&PID_0C18\6&3b004e1b&0&3".to_owned(),
            0,
            None,
        );
        assert_eq!(collection.interface_number, 0);
        assert_eq!((collection.serial, collection.product), (None, None));
    }

    #[test]
    fn the_virtual_collection_of_dynamic_lighting_is_found_by_its_hardware_ids() {
        let path = r"\\?\HID#HID_DEVICE_SYSTEM_VHF#8&267ad924&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let ids = [
            r"HID\HID_DEVICE_SYSTEM_VHF",
            r"HID\VID_046D&PID_C08B",
            r"HID\VID_046D&UP:0059_U:0001",
            "HID_DEVICE_UP:0059_U:0001",
            "HID_DEVICE",
        ];
        assert_eq!(usb_ids(path), None);
        let collection = describe(path.to_owned(), &ids.map(str::to_owned)).unwrap();
        assert_eq!((collection.vendor_id, collection.product_id), (0x046D, 0xC08B));
        assert_eq!((collection.usage_page, collection.usage), (0x0059, 0x0001));
        assert_eq!(collection.interface_number, -1);
    }

    #[test]
    fn lists_the_wanted_devices_only() {
        let g502 = Wanted::product(0x046D, 0xC08B);
        assert!(g502.covers((0x046D, 0xC08B)));
        assert!(!g502.covers((0x046D, 0xC547)));
        assert!(Wanted::vendor(0x046D).covers((0x046D, 0xC547)));
        assert!(!Wanted::vendor(0x046D).covers((0xB58E, 0x9E84)));
    }

    /// Reads Windows' database only: no device is opened.
    #[test]
    fn a_vendor_nobody_has_gives_an_empty_list() {
        let list = HidList::of([Wanted::vendor(0xFFFF)]).unwrap();
        assert_eq!(list.collections().count(), 0);
        assert_eq!(HidList::of([]).unwrap().collections().count(), 0);
    }

    #[test]
    fn finds_the_usb_ids_in_a_device_path() {
        assert_eq!(
            usb_ids(r"\\?\HID#VID_1B1C&PID_1B33&MI_00&Col02#7&2b8a1c4e&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}"),
            Some((0x1B1C, 0x1B33))
        );
        assert_eq!(
            Wanted::at_path(
                r"\\?\hid#vid_046d&pid_c08b&mi_01&col05#8&1d2d&0&0004#{4d1e55b2-f16f-11cf-88cb-001111000030}"
            ),
            Some(Wanted::product(0x046D, 0xC08B))
        );
        // Bluetooth.
        assert_eq!(
            usb_ids(r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&02046d_PID&b023_REV&0007_c1&Col01#9&1"),
            Some((0x046D, 0xB023))
        );
        for bad in [
            r"\\?\HID#VID_1B1C#x",
            r"\\?\HID#VID_ZZZZ&PID_1B33",
            "VID&6D_PID&B023",
            "",
            "PID_1B33&VID_1",
        ] {
            assert_eq!(usb_ids(bad), None, "{bad}");
        }
    }
}
