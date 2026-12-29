//! What Windows knows of a device and of the driver it runs on (`pnp::drivers` reads it).

/// A device of Windows' tree: a USB device, one of its interfaces, a HID collection, a camera,
/// a microphone…
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DriverNode {
    /// Such as `USB\VID_046D&PID_0942&MI_00\7&1A2B3C&0&0000`.
    pub instance: String,
    /// What it hangs from.
    pub parent: Option<String>,
    /// The same for everything one physical device shows Windows; none for what is built in.
    pub container: Option<String>,
    /// "Mouse", "HIDClass", "Camera", "AudioEndpoint"…
    pub class: String,
    pub name: String,
    /// What a driver is chosen by: the hardware IDs, then the compatible ones.
    pub ids: Vec<String>,
    pub driver: Option<InstalledDriver>,
}

/// The driver a device runs on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct InstalledDriver {
    pub provider: String,
    pub version: String,
    /// In days since 1970-01-01.
    pub date: Option<i32>,
    /// Its file in `C:\Windows\INF`: `oem42.inf` for a driver that did not come with Windows.
    pub inf: String,
}
