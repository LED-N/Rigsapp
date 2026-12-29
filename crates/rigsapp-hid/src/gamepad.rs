//! Gamepad sources. Raw Sony input is read-only. Optional vibration uses a separate
//! handle only for an explicitly enabled, validated motor report. Valve's vendor-specific
//! collections are passed to the controller worker only after its policy check.
use crate::listing::Collection;
#[cfg(any(windows, test))]
mod motors;

pub fn valve(c: &Collection) -> bool {
    matches!(
        (c.vendor_id, c.product_id, c.usage_page, c.usage),
        (0x28de, 0x1302..=0x1305, 0xff00, 1)
    )
}

/// Original USB controller or game receiver interfaces only. The first
/// collection of a 1142 receiver and all standard keyboard/mouse collections
/// must remain outside the controller engine.
pub fn classic(c: &Collection) -> bool {
    matches!(
        (c.vendor_id, c.product_id, c.usage_page, c.usage, c.interface_number),
        (0x28de, 0x1102, 0xff00, 1, 2) | (0x28de, 0x1142, 0xff00, 1, 1..=4)
    )
}

/// Metadata-only diagnostic. The caller cannot use this to read or claim a slot.
#[cfg(windows)]
pub fn valve_report_sizes(c: &Collection) -> Option<[u16; 3]> {
    if !valve(c) && !classic(c) {
        return None;
    }
    crate::hid_file::HidFile::report_sizes(&c.path, c.usage_page, c.usage).ok()
}

pub fn sony(c: &Collection) -> bool {
    matches!(
        (c.vendor_id, c.product_id, c.usage_page, c.usage),
        (0x054c, 0x05c4 | 0x09cc | 0x0ce6 | 0x0df2, 1, 5)
    )
}

/// Only a real USB hub or Bluetooth parent establishes physical origin.
/// The VID and PID alone cannot separate an original DS4 from a virtual one.
#[cfg(windows)]
pub fn physical(path: &str) -> bool {
    bus(path).is_some()
}

#[cfg(windows)]
fn bus(path: &str) -> Option<Bus> {
    use crate::pnp::Node;
    let node = Node::of_path(path)?;
    ancestry(
        std::iter::successors(node.parent(), |n| n.parent())
            .take(10)
            .filter_map(|n| n.instance_id()),
    )
}

/// Where a real Sony controller takes its settings, and whether that is by Bluetooth. One report of
/// its buttons tells how it speaks; it sends some all the time.
#[cfg(windows)]
pub(crate) fn outputs(
    c: &Collection,
) -> Result<(crate::hid_transport::HidTransport, bool), crate::logitech_hidpp20::Error> {
    use crate::hid_file::{HidFile, read_any};
    use crate::logitech_hidpp20::Error;
    let refused = |why: &str| Error::Refused(why.to_owned());
    let bus = bus(&c.path)
        .filter(|_| sony(c))
        .ok_or_else(|| refused("not a real controller"))?;
    let mut file = HidFile::read_only(&c.path).map_err(crate::TransportError::from)?;
    let heard = read_any(std::slice::from_mut(&mut file), std::time::Duration::from_millis(300))
        .map_err(crate::TransportError::from)?
        .ok_or_else(|| refused("the controller sends nothing"))?;
    let wire = motors::Wire::detect(bus, c.product_id, &heard)
        .ok_or_else(|| refused("by Bluetooth, it is in the mode that takes no settings"))?;
    let transport = crate::hid_transport::HidTransport::gamepad(
        &c.path,
        (c.vendor_id, c.product_id),
        &[32, 48, 63, 64, 78],
        &[wire.report_id()],
    )?;
    Ok((transport, bus == Bus::Bluetooth))
}

#[cfg(any(test, windows))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bus {
    Usb,
    Bluetooth,
}

#[cfg(any(test, windows))]
fn ancestry(ids: impl IntoIterator<Item = String>) -> Option<Bus> {
    for s in ids {
        let upper = s.to_ascii_uppercase();
        if upper.contains("VIGEM") || upper.starts_with("ROOT\\") || upper.starts_with("SWD\\") {
            return None;
        }
        if upper.starts_with("USB\\ROOT_HUB") {
            return Some(Bus::Usb);
        }
        if upper.starts_with("BTHENUM\\") || upper.starts_with("BTHLEDEVICE\\") || upper.starts_with("BTHLE\\") {
            return Some(Bus::Bluetooth);
        }
    }
    None
}

#[cfg(test)]
fn physical_ancestry(ids: impl IntoIterator<Item = String>) -> bool {
    ancestry(ids).is_some()
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub axes: [i16; 6],
    pub buttons: u16,
    pub battery: Option<u8>,
    /// Four paddles, then Sony microphone button. Bit 15 of buttons is the touchpad click.
    pub extra: u8,
    /// DS4 timebase, gyro, accelerometer and two contacts [x, y, tracking ID].
    /// None for simple reports. An inactive finger has tracking ID -1.
    pub sensors: Option<[i16; 13]>,
}

impl Frame {
    pub fn levels(&self) -> [i16; 6] {
        self.axes
            .map(|v| ((i32::from(v) * 100) / 32767).clamp(-100, 100) as i16)
    }
}

/// Sony full-state packets use little-endian motion samples and 12-bit contacts.
/// Normalise DualSense timestamps (1/3 microsecond) to the DS4's 16/3 microseconds.
fn samples(s: &[u8], dualsense: bool) -> Option<[i16; 13]> {
    let mut out = [0_i16; 13];
    let (gyro, fingers, max_y) = if dualsense {
        out[0] = (u32::from_le_bytes(s.get(27..31)?.try_into().ok()?) >> 4) as i16;
        (15, 32, 1069)
    } else {
        out[0] = i16::from_le_bytes(s.get(9..11)?.try_into().ok()?);
        (12, 34, 942)
    };
    for (dst, raw) in out[1..7].iter_mut().zip(s.get(gyro..gyro + 12)?.chunks_exact(2)) {
        *dst = i16::from_le_bytes([raw[0], raw[1]]);
    }
    for (i, dst) in out[7..].chunks_exact_mut(3).enumerate() {
        dst[2] = -1;
        if !dualsense && *s.get(32)? == 0 {
            continue;
        }
        let offset = fingers + 4 * i;
        let finger = s.get(offset..offset + 4)?;
        if finger[0] & 128 != 0 {
            continue;
        }
        let x = u32::from(finger[1]) | (u32::from(finger[2] & 15) << 8);
        let y = u32::from(finger[2] >> 4) | (u32::from(finger[3]) << 4);
        if x >= 1920 || y > max_y + 16 {
            continue;
        }
        dst[0] = x as i16;
        dst[1] = (y.min(max_y) * 942 / max_y) as i16;
        dst[2] = i16::from(finger[0]);
    }
    Some(out)
}

/// Public HID layouts cross-checked against SDL's PS4 and PS5 HIDAPI drivers.
/// Full and simplified Bluetooth reports have different offsets.
pub fn sony_frame(pid: u16, data: &[u8]) -> Option<Frame> {
    let (offset, full) = match (pid, *data.first()?, data.len()) {
        (0x05c4 | 0x09cc, 1, 10 | 64 | 78) => (1, false),
        (0x05c4 | 0x09cc, 0x11..=0x19, 78) => (3, false),
        (0x0ce6 | 0x0df2, 1, 10 | 78) => (1, false),
        (0x0ce6 | 0x0df2, 1, 64) => (1, true),
        (0x0ce6 | 0x0df2, 0x31, 78) => (2, true),
        _ => return None,
    };
    let s = &data[offset..];
    let (btn, lt, rt) = if full {
        (&s[7..], s[4], s[5])
    } else {
        (&s[4..], s[7], s[8])
    };
    let hat = btn[0] & 15;
    let hat_bits = match hat {
        0 => 1,
        1 => 9,
        2 => 8,
        3 => 10,
        4 => 2,
        5 => 6,
        6 => 4,
        7 => 5,
        8 => 0,
        _ => return None,
    };
    let pressed = [
        btn[0] & 32 != 0,
        btn[0] & 64 != 0,
        btn[0] & 16 != 0,
        btn[0] & 128 != 0,
        btn[1] & 1 != 0,
        btn[1] & 2 != 0,
        hat_bits & 1 != 0,
        hat_bits & 2 != 0,
        hat_bits & 4 != 0,
        hat_bits & 8 != 0,
        btn[1] & 32 != 0,
        btn[1] & 16 != 0,
        btn[1] & 64 != 0,
        btn[1] & 128 != 0,
        btn[2] & 1 != 0,
        btn[2] & 2 != 0,
    ];
    let buttons = pressed.into_iter().rev().fold(0u16, |n, b| (n << 1) | u16::from(b));
    let axis = |v: u8| (i32::from(v) * 257 - 32768) as i16;
    let trigger = |v: u8, mask| {
        if v == 0 && btn[1] & mask != 0 {
            32767
        } else {
            (i32::from(v) * 32767 / 255) as i16
        }
    };
    let battery = match (pid, full) {
        (_, true) => s.get(52),
        (0x05c4 | 0x09cc, false) if data.len() == 64 || offset == 3 => s.get(29),
        _ => None,
    }
    .and_then(|b| {
        let v = b & 15;
        (v <= 10).then_some(v * 10)
    });
    let mut extra = u8::from(full && btn[2] & 4 != 0) << 4;
    if pid == 0x0df2 && full {
        // Edge rear paddles and Fn buttons are independent of touch and microphone.
        for (i, mask) in [0x40, 0x10, 0x80, 0x20].into_iter().enumerate() {
            if btn[2] & mask != 0 {
                extra |= 1 << i;
            }
        }
    }
    let sensors = if full || (matches!(pid, 0x05c4 | 0x09cc) && (offset == 3 || data.len() == 64)) {
        samples(s, full)
    } else {
        None
    };
    Some(Frame {
        extra,
        sensors,
        axes: [
            axis(s[0]),
            axis(!s[1]),
            axis(s[2]),
            axis(!s[3]),
            trigger(lt, 4u8),
            trigger(rt, 8u8),
        ],
        buttons,
        battery,
    })
}

#[cfg(windows)]
pub struct Sony {
    path: String,
    bus: Bus,
    wire: Option<motors::Wire>,
    motors: Option<motors::Motors>,
    failure: bool,
    file: crate::hid_file::HidFile,
    pid: u16,
}

#[cfg(windows)]
impl Sony {
    pub fn open(c: &Collection) -> std::io::Result<Self> {
        if !sony(c) {
            return Err(std::io::Error::other("not a physical Sony gamepad"));
        }
        Ok(Self {
            path: c.path.clone(),
            bus: bus(&c.path).ok_or_else(|| std::io::Error::other("not a physical Sony gamepad"))?,
            wire: None,
            motors: None,
            failure: false,
            file: crate::hid_file::HidFile::read_only(&c.path)?,
            pid: c.product_id,
        })
    }

    /// Called only for a game effect, after the profile's explicit opt-in.
    /// No access if the bus, PID or full input report has not been verified.
    pub fn vibrate(&mut self, value: u16) {
        if self.motors.as_ref().is_some_and(motors::Motors::stopped) {
            self.failure = true;
            self.motors = None;
        }
        if self.motors.is_none() && value != 0 && !self.failure {
            if let Some(wire) = self.wire {
                self.motors = motors::Motors::start(&self.path, self.pid, wire).ok();
                self.failure = self.motors.is_none();
            }
        }
        if let Some(motors) = &mut self.motors {
            motors.update(value)
        }
    }

    pub fn release_motors(&mut self) {
        self.motors = None;
        self.failure = false;
    }

    pub fn vibration_unavailable(&self) -> bool {
        self.wire.is_none() || self.failure
    }

    pub fn poll(&mut self) -> std::io::Result<Option<Frame>> {
        let mut last = None;
        // Bound catch-up so an active source never starves Steam handoff.
        for _ in 0..16 {
            let Some(data) =
                crate::hid_file::read_any(std::slice::from_mut(&mut self.file), std::time::Duration::ZERO)?
            else {
                break;
            };
            if let Some(frame) = sony_frame(self.pid, &data) {
                let wire = motors::Wire::detect(self.bus, self.pid, &data);
                if self.wire != wire {
                    self.motors = None;
                    self.wire = wire;
                }
                last = Some(frame)
            }
        }
        Ok(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_valve_controller_collections() {
        for (page, usage, result) in [(1, 6, false), (1, 2, false), (0xff00, 2, false), (0xff00, 1, true)] {
            let c = Collection::sample((0x28de, 0x1304), (page, usage), 2, "puck", "path");
            assert_eq!(valve(&c), result);
        }
    }
    #[test]
    fn classic_usb_whitelist_never_claims_other_interfaces() {
        for (pid, itf, expected) in [
            (0x1102, 2, true),
            (0x1102, 1, false),
            (0x1142, 0, false),
            (0x1142, 1, true),
            (0x1142, 4, true),
            (0x1142, 5, false),
            (0x1106, 2, false),
        ] {
            let device = |page, usage| Collection::sample((0x28de, pid), (page, usage), itf, "classic", "path");
            assert_eq!(classic(&device(0xff00, 1)), expected);
            assert!(!valve(&device(0xff00, 1)));
            assert!(!classic(&device(1, 2)));
            assert!(!classic(&device(1, 6)));
            assert!(!classic(&device(0xff00, 2)));
        }
    }

    #[test]
    fn virtual_duplicates_and_unknown_buses_are_not_sources() {
        assert!(!physical_ancestry(
            [r"USB\VID_054C&PID_05C4", r"ROOT\SYSTEM\0001"].map(String::from)
        ));
        assert!(!physical_ancestry(
            [r"ROOT\VIGEMBUS\0001", r"USB\ROOT_HUB30"].map(String::from)
        ));
        assert!(physical_ancestry(
            [r"USB\VID_054C&PID_05C4", r"USB\ROOT_HUB30"].map(String::from)
        ));
        assert!(physical_ancestry([r"BTHENUM\DEV"].map(String::from)));
    }
    #[test]
    fn sony_motion_contacts_and_edge_buttons_require_a_full_report() {
        let mut packet = [0_u8; 64];
        packet[0] = 1;
        packet[10] = 0x54; // Left paddle, left Fn, microphone
        packet[16..18].copy_from_slice(&(-300_i16).to_le_bytes());
        packet[22..24].copy_from_slice(&999_i16.to_le_bytes());
        packet[28..32].copy_from_slice(&1600_u32.to_le_bytes());
        packet[33..38].copy_from_slice(&[4, 0x7f, 0xd7, 0x42, 0x80]);
        let frame = sony_frame(0x0df2, &packet).unwrap();
        assert_eq!(frame.extra, 0b10011);
        assert_eq!(
            frame.sensors,
            Some([100, -300, 0, 0, 999, 0, 0, 1919, 942, 4, 0, 0, -1])
        );
        assert_eq!(sony_frame(0x0ce6, &packet).unwrap().extra, 0b10000);
        assert_eq!(sony_frame(0x0df2, &packet[..10]).unwrap().sensors, None);
        packet[33] = 1;
        packet[35..40].copy_from_slice(&[42, 0x00, 0x04, 0x03, 0xff]);
        let ps4 = sony_frame(0x05c4, &packet).unwrap();
        assert_eq!(&ps4.sensors.unwrap()[7..], &[1024, 48, 42, 0, 0, -1]);
        assert_eq!(ps4.extra, 0);
        packet[35] = 0x80;
        assert_eq!(sony_frame(0x09cc, &packet).unwrap().sensors.unwrap()[9], -1);
    }

    #[test]
    fn dualsense_and_dualshock_agree_on_usb_and_bluetooth() {
        let ds4 = [1, 255, 255, 0, 0, 0x21, 0x41, 0x02, 255, 0];
        let expected = sony_frame(0x05c4, &ds4).unwrap();
        assert_eq!(expected.levels(), [100, -100, -100, 100, 100, 0]);
        assert_eq!(expected.buttons, 1 | 16 | 64 | 512 | 4096 | 32768);
        assert_eq!(sony_frame(0x0ce6, &ds4), Some(expected));
        let mut wireless = [0; 78];
        wireless[0] = 0x11;
        wireless[3..12].copy_from_slice(&ds4[1..]);
        let usb = Frame {
            battery: Some(0),
            ..expected
        };
        let mut old = sony_frame(0x09cc, &wireless).unwrap();
        assert_eq!(old.sensors.take().unwrap()[9], -1);
        assert_eq!(old, usb);
        let mut wired = [0; 64];
        wired[..11].copy_from_slice(&[1, 255, 255, 0, 0, 255, 0, 0, 0x21, 0x41, 2]);
        let mut ps5 = sony_frame(0x0ce6, &wired).unwrap();
        assert_eq!(ps5.sensors.take(), Some([0; 13]));
        assert_eq!(ps5, usb);
        wireless[0] = 0x31;
        wireless[2..65].copy_from_slice(&wired[1..]);
        assert_eq!(sony_frame(0x0df2, &wireless), sony_frame(0x0ce6, &wired));
        for n in 0..78 {
            assert!(sony_frame(0x0ce6, &wireless[..n]).is_none());
        }
        assert!(sony_frame(0x9999, &wired).is_none());
    }
}
