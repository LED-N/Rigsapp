//! Windows 11 Dynamic Lighting ("Éclairage dynamique"), which can drive the lighting of some
//! devices through a virtual LampArray collection (HID usage page 0x0059).
//!
//! When it is on for a device, Windows may override the lighting Rigsapp sets. Rigsapp only
//! reads the user's choice, from `HKCU\Software\Microsoft\Lighting`, and never changes it.
//! Microsoft does not document these keys (layout observed on Windows 11 in 2026): a missing
//! value means "unknown", not "off".

/// HID usage page of LampArray collections.
pub const LAMPARRAY_USAGE_PAGE: u16 = 0x0059;

const LIGHTING_KEY: &str = r"Software\Microsoft\Lighting";
const ENABLED_VALUE: &str = "AmbientLightingEnabled";

/// What the registry says; `None` = not found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicLighting {
    /// "Use Dynamic Lighting on my devices".
    pub enabled_globally: Option<bool>,
    /// The device's own switch.
    pub enabled_for_device: Option<bool>,
}

impl DynamicLighting {
    /// Whether Windows may drive the device's lighting: `Some(false)` when it is switched off
    /// globally or for the device, `Some(true)` when both switches are on, `None` otherwise.
    pub fn may_control(&self) -> Option<bool> {
        match (self.enabled_globally, self.enabled_for_device) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        }
    }
}

/// Reads the Dynamic Lighting switches. `lamparray_path` is the path of the device's
/// LampArray collection (e.g. `\\?\HID#HID_DEVICE_SYSTEM_VHF#...#{4d1e55b2-...}`): Windows
/// names the device's registry key after it.
pub fn read_state(lamparray_path: Option<&str>) -> DynamicLighting {
    let device_key = lamparray_path.map(|path| {
        let name = path.strip_prefix(r"\\?\").unwrap_or(path);
        format!(r"{LIGHTING_KEY}\Devices\{name}")
    });
    DynamicLighting {
        enabled_globally: read_flag(LIGHTING_KEY),
        enabled_for_device: device_key.as_deref().and_then(read_flag),
    }
}

#[cfg(windows)]
fn read_flag(key: &str) -> Option<bool> {
    crate::registry::read_user_dword(key, ENABLED_VALUE).map(|value| value != 0)
}

/// Dynamic Lighting only exists on Windows.
#[cfg(not(windows))]
fn read_flag(_key: &str) -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decides_whether_windows_may_drive_the_lighting() {
        let state = |global, device| DynamicLighting {
            enabled_globally: global,
            enabled_for_device: device,
        };
        assert_eq!(state(Some(false), Some(true)).may_control(), Some(false));
        assert_eq!(state(Some(true), Some(false)).may_control(), Some(false));
        assert_eq!(state(None, Some(false)).may_control(), Some(false));
        assert_eq!(state(Some(true), Some(true)).may_control(), Some(true));
        assert_eq!(state(Some(true), None).may_control(), None);
        assert_eq!(state(None, None).may_control(), None);
    }

    #[test]
    fn reading_a_missing_device_key_is_harmless() {
        let state = read_state(Some(r"\\?\HID#RIGSAPP_TEST_NO_SUCH_DEVICE#0"));
        assert_eq!(state.enabled_for_device, None);
    }
}
