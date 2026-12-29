//! Audio endpoints as Windows lists them, and how the user picks one.

use crate::Error;

/// A program with an audio stream open on a device: a session, in Windows' words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioSession {
    /// 0 for the Windows system sounds, and for a session shared by several processes.
    pub process_id: u32,
    pub system_sounds: bool,
    /// Playing at this moment; otherwise open and silent (paused, or done while the program
    /// still runs).
    pub playing: bool,
}

/// Which way the audio flows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// A microphone or any other input (Windows calls it a capture endpoint).
    Capture,
    /// Speakers, headphones or any other output (a render endpoint).
    Render,
}

/// Format the Windows audio engine mixes the device in (shared mode): what Rigsapp receives
/// or sends before any conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// One active audio endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Endpoint ID: stable across reboots and replugs into the same port.
    pub id: String,
    /// Name shown by Windows, e.g. "Microphone (Yeti Classic)".
    pub name: String,
    pub direction: Direction,
    /// Default device for most programs.
    pub default_console: bool,
    /// Default device for voice chat programs.
    pub default_communications: bool,
    /// `None` when Windows could not report it.
    pub mix_format: Option<MixFormat>,
}

impl DeviceInfo {
    /// The VB-Audio virtual cable (VB-CABLE), through which the processed voice reaches
    /// other programs: Rigsapp plays into "CABLE Input", programs record from "CABLE Output".
    pub fn is_virtual_cable(&self) -> bool {
        self.name.contains("VB-Audio Virtual Cable")
    }

    /// A bare description of a device known by its ID and name (from the settings), whether
    /// or not it is plugged in: enough to find it again ([`find_again`]).
    pub fn known(direction: Direction, id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            direction,
            default_console: false,
            default_communications: false,
            mix_format: None,
        }
    }
}

/// VB-CABLE's input, where the voice goes for other programs to record it.
pub fn virtual_cable_input(devices: &[DeviceInfo]) -> Option<&DeviceInfo> {
    devices.iter().find(|device| {
        device.direction == Direction::Render && device.is_virtual_cable() && device.name.starts_with("CABLE Input")
    })
}

/// VB-CABLE's other end, which programs record to hear the voice (sometimes named "CABLE Output
/// (Mic)" by Windows; those of the other cables of VB-Audio start otherwise).
pub fn virtual_cable_output(devices: &[DeviceInfo]) -> Option<&DeviceInfo> {
    devices
        .iter()
        .find(|device| device.direction == Direction::Capture && device.name.starts_with("CABLE Output"))
}

/// Whether recording `microphone` while playing into `output` would feed the voice back into
/// itself (CABLE Input → CABLE Output). Windows may show the cable's end as "CABLE Output
/// (Mic)": only the start of the name is looked at.
pub fn feeds_back(microphone: &DeviceInfo, output: &DeviceInfo) -> bool {
    microphone.name.starts_with("CABLE Output") && output.name.starts_with("CABLE Input")
}

/// Picks the device of `direction` that `query` names: its exact ID, its exact name (any
/// case), or a part of its name that only one device has (`yeti`).
pub fn find_device<'a>(devices: &'a [DeviceInfo], direction: Direction, query: &str) -> Result<&'a DeviceInfo, Error> {
    let candidates: Vec<&DeviceInfo> = devices.iter().filter(|device| device.direction == direction).collect();
    if let Some(device) = candidates.iter().find(|device| device.id == query) {
        return Ok(device);
    }
    if let Some(device) = candidates.iter().find(|device| device.name.eq_ignore_ascii_case(query)) {
        return Ok(device);
    }
    let lowered = query.to_lowercase();
    let matching: Vec<&DeviceInfo> = candidates
        .into_iter()
        .filter(|device| device.name.to_lowercase().contains(&lowered))
        .collect();
    let kind = match direction {
        Direction::Capture => "microphone",
        Direction::Render => "output",
    };
    match matching.as_slice() {
        [device] => Ok(device),
        [] => Err(Error::NoDevice(format!(
            "no {kind} matches \"{query}\" (see `rigsapp-cli audio devices`)"
        ))),
        several => {
            let names: Vec<&str> = several.iter().map(|device| device.name.as_str()).collect();
            Err(Error::NoDevice(format!(
                "several {kind}s match \"{query}\": {}; give more of the name",
                names.join(", ")
            )))
        }
    }
}

/// `known` again in a fresh list of devices: the same ID, or else the same name, for a device
/// plugged into another USB port (Windows gives it another ID there; two devices sharing that
/// name cannot be told apart, so neither is taken). `None` while it is unplugged or disabled.
/// Never another device: a microphone that went away is waited for, not replaced.
pub fn find_again<'a>(devices: &'a [DeviceInfo], known: &DeviceInfo) -> Option<&'a DeviceInfo> {
    let same_direction = || devices.iter().filter(|device| device.direction == known.direction);
    if let Some(device) = same_direction().find(|device| device.id == known.id) {
        return Some(device);
    }
    let mut same_name = same_direction().filter(|device| device.name == known.name);
    match (same_name.next(), same_name.next()) {
        (Some(device), None) => Some(device),
        _ => None,
    }
}

/// The default device of `direction` for most programs.
pub fn default_device(devices: &[DeviceInfo], direction: Direction) -> Result<&DeviceInfo, Error> {
    devices
        .iter()
        .find(|device| device.direction == direction && device.default_console)
        .ok_or_else(|| {
            Error::NoDevice(match direction {
                Direction::Capture => "Windows has no default microphone".to_owned(),
                Direction::Render => "Windows has no default output".to_owned(),
            })
        })
}

/// The volume of a whole microphone or output, 0 to 100 on the scale Windows shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    pub level: u8,
    pub muted: bool,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn device(id: &str, name: &str, direction: Direction) -> DeviceInfo {
        DeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            direction,
            default_console: false,
            default_communications: false,
            mix_format: Some(MixFormat {
                sample_rate: 48_000,
                channels: 2,
            }),
        }
    }

    pub(crate) fn devices() -> Vec<DeviceInfo> {
        let mut yeti = device("{0.0.1.00000000}.{a}", "Microphone (Yeti Classic)", Direction::Capture);
        yeti.default_console = true;
        vec![
            yeti,
            device(
                "{0.0.1.00000000}.{b}",
                "CABLE Output (VB-Audio Virtual Cable)",
                Direction::Capture,
            ),
            device("{0.0.0.00000000}.{c}", "Speakers (Yeti Classic)", Direction::Render),
            device(
                "{0.0.0.00000000}.{d}",
                "CABLE Input (VB-Audio Virtual Cable)",
                Direction::Render,
            ),
            device(
                "{0.0.0.00000000}.{e}",
                "CABLE In 16ch (VB-Audio Virtual Cable)",
                Direction::Render,
            ),
        ]
    }

    #[test]
    fn finds_devices_by_id_name_or_unique_part() {
        let devices = devices();
        let find = |direction, query| find_device(&devices, direction, query).map(|device| device.id.as_str());
        assert_eq!(find(Direction::Capture, "yeti").ok(), Some("{0.0.1.00000000}.{a}"));
        assert_eq!(find(Direction::Render, "yeti").ok(), Some("{0.0.0.00000000}.{c}"));
        assert_eq!(
            find(Direction::Capture, "{0.0.1.00000000}.{b}").ok(),
            Some("{0.0.1.00000000}.{b}")
        );
        assert_eq!(
            find(Direction::Render, "cable input (vb-audio virtual cable)").ok(),
            Some("{0.0.0.00000000}.{d}")
        );
        // "CABLE In" is part of two output names: ambiguous.
        assert!(matches!(find(Direction::Render, "cable in"), Err(Error::NoDevice(_))));
        assert!(matches!(find(Direction::Capture, "hyperx"), Err(Error::NoDevice(_))));
        // An output ID does not select a microphone.
        assert!(find(Direction::Capture, "{0.0.0.00000000}.{c}").is_err());
    }

    #[test]
    fn finds_the_default_device_and_the_cable() {
        let devices = devices();
        assert_eq!(
            default_device(&devices, Direction::Capture).unwrap().name,
            "Microphone (Yeti Classic)"
        );
        assert!(default_device(&devices, Direction::Render).is_err());
        let cables: Vec<&str> = devices
            .iter()
            .filter(|device| device.is_virtual_cable())
            .map(|device| device.name.as_str())
            .collect();
        assert_eq!(cables.len(), 3);
        assert_eq!(
            virtual_cable_output(&devices).unwrap().name,
            "CABLE Output (VB-Audio Virtual Cable)"
        );
    }

    #[test]
    fn finds_a_device_again_by_id_then_by_name() {
        let devices = devices();
        let yeti = devices[0].clone();
        assert_eq!(find_again(&devices, &yeti), Some(&devices[0]));
        // Unplugged: not there, and never replaced by another microphone.
        let unplugged: Vec<DeviceInfo> = devices[1..].to_vec();
        assert_eq!(find_again(&unplugged, &yeti), None);
        // Plugged into another port: a new ID, the same name.
        let mut moved = devices.clone();
        moved[0].id = "{0.0.1.00000000}.{z}".to_owned();
        moved[0].default_console = false;
        assert_eq!(
            find_again(&moved, &yeti).map(|device| device.id.as_str()),
            Some("{0.0.1.00000000}.{z}")
        );
        // Two microphones of that name, neither with the ID: cannot tell which.
        let mut twins = moved.clone();
        let mut twin = moved[0].clone();
        twin.id = "{0.0.1.00000000}.{y}".to_owned();
        twins.push(twin);
        assert_eq!(find_again(&twins, &yeti), None);
        // An output of the same name is not the microphone.
        let mut speakers = devices[1..].to_vec();
        speakers.push(DeviceInfo {
            direction: Direction::Render,
            ..yeti.clone()
        });
        assert_eq!(find_again(&speakers, &yeti), None);
    }
}
