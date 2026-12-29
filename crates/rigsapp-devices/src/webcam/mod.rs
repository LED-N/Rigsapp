//! Webcams (Logitech Brio 300, and any other Windows drives by itself): exposure, white
//! balance, colours, sharpness, zoom… A webcam says which settings it has and their ranges;
//! nothing here is specific to a model.
//!
//! What a program sets is what every other one films with: Discord, OBS or a browser show the
//! picture as set here. But a webcam keeps its settings only while it has power, so Rigsapp
//! remembers those the user chose (`%APPDATA%\Rigsapp\webcams.json`, [`Saved`]) and the service
//! gives them back ([`restore`]) when the camera is plugged in and when the PC starts or wakes.
//! Nothing is written to a camera's permanent memory.
//!
//! [`Port`] is what a camera answers through: `CameraFile` on Windows, a made-up camera in the
//! tests and the demo.

pub mod background;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod frame;
mod ks;
pub mod presets;
#[cfg(windows)]
pub mod preview;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

pub use rigsapp_backdrop::{Adjust, Adjustment};
use rigsapp_core::storage;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
pub use rigsapp_hid::camera_file::CameraWatch;

const FILE: &str = "webcams.json";
const MAX_FILE: u64 = 64 * 1024;

/// A setting a webcam may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Control {
    /// How long each picture is exposed: 2 to the power of the value, in seconds.
    Exposure,
    /// How wide the lens opens.
    Iris,
    Gain,
    /// The camera may film fewer pictures a second to get more light.
    LowLight,
    /// 0 off, 1 = 50 Hz, 2 = 60 Hz, 3 = automatic: the mains' frequency, which lamps flicker at.
    AntiFlicker,
    Backlight,
    /// In kelvins.
    WhiteBalance,
    Brightness,
    Contrast,
    /// 0: black and white.
    Colour,
    Saturation,
    Hue,
    Gamma,
    Sharpness,
    Focus,
    Zoom,
    /// Beyond what the lens does.
    DigitalZoom,
    Pan,
    Tilt,
    Roll,
}

impl Control {
    /// In the order they are set: a gain or a colour set before the automatic mode it depends
    /// on is off would be changed again by the camera.
    pub const ALL: [Self; 20] = [
        Self::Exposure,
        Self::Iris,
        Self::Gain,
        Self::LowLight,
        Self::AntiFlicker,
        Self::Backlight,
        Self::WhiteBalance,
        Self::Brightness,
        Self::Contrast,
        Self::Colour,
        Self::Saturation,
        Self::Hue,
        Self::Gamma,
        Self::Sharpness,
        Self::Focus,
        Self::Zoom,
        Self::DigitalZoom,
        Self::Pan,
        Self::Tilt,
        Self::Roll,
    ];

    /// Its name for the CLI, the interface and the file.
    pub fn id(self) -> &'static str {
        match self {
            Self::Exposure => "exposure",
            Self::Iris => "iris",
            Self::Gain => "gain",
            Self::LowLight => "low-light",
            Self::AntiFlicker => "anti-flicker",
            Self::Backlight => "backlight",
            Self::WhiteBalance => "white-balance",
            Self::Brightness => "brightness",
            Self::Contrast => "contrast",
            Self::Colour => "colour",
            Self::Saturation => "saturation",
            Self::Hue => "hue",
            Self::Gamma => "gamma",
            Self::Sharpness => "sharpness",
            Self::Focus => "focus",
            Self::Zoom => "zoom",
            Self::DigitalZoom => "digital-zoom",
            Self::Pan => "pan",
            Self::Tilt => "tilt",
            Self::Roll => "roll",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|control| control.id() == id)
    }

    /// The range of a setting whose camera gives none: these are choices, the same for all.
    fn known_range(self) -> Option<Range> {
        let max = match self {
            Self::LowLight | Self::Colour => 1,
            Self::AntiFlicker => 2,
            _ => return None,
        };
        Some(Range {
            min: 0,
            max,
            step: 1,
            default: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub min: i32,
    pub max: i32,
    pub step: i32,
    /// As the camera leaves the factory; `None`: it does not say.
    pub default: Option<i32>,
}

impl Range {
    /// The nearest value the camera takes.
    fn nearest(self, value: i32) -> i32 {
        let (min, max, step) = (i64::from(self.min), i64::from(self.max), i64::from(self.step));
        let steps = (i64::from(value).clamp(min, max) - min + step / 2) / step;
        (min + steps * step).min(max) as i32
    }

    /// From -1 (the minimum) through 0 (the default) to 1 (the maximum).
    fn away_from_default(self, share: f32) -> Option<i32> {
        let default = self.default?;
        let room = if share < 0.0 {
            i64::from(default) - i64::from(self.min)
        } else {
            i64::from(self.max) - i64::from(default)
        };
        Some(self.nearest((i64::from(default) + (room as f32 * share).round() as i64) as i32))
    }
}

/// A setting as the camera has it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub control: Control,
    pub range: Range,
    pub value: i32,
    /// The camera chooses the value.
    pub auto: bool,
    pub can_auto: bool,
}

/// What to set: a value, or the camera's own choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub value: i32,
    #[serde(default)]
    pub auto: bool,
}

pub type Settings = BTreeMap<Control, Setting>;

/// Carries one request to a camera, and gives back its data as answered.
pub trait Port {
    fn property(&mut self, request: &[u8], data: &[u8]) -> io::Result<Vec<u8>>;
}

#[cfg(windows)]
impl Port for rigsapp_hid::camera_file::CameraFile {
    fn property(&mut self, request: &[u8], data: &[u8]) -> io::Result<Vec<u8>> {
        rigsapp_hid::camera_file::CameraFile::property(self, request, data)
    }
}

/// A webcam plugged in (not opened).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Camera {
    pub path: String,
    pub name: String,
    /// What its settings are kept under: its USB IDs, and its serial number if it has one.
    /// Without one, the same settings go to every camera of the model, whatever its port.
    pub key: String,
}

#[cfg(windows)]
pub fn list() -> io::Result<Vec<Camera>> {
    let cameras = rigsapp_hid::camera_file::cameras()?;
    Ok(cameras
        .into_iter()
        .map(|camera| Camera {
            key: key(camera.usb_device.as_deref(), &camera.path),
            name: camera.name.unwrap_or_else(|| "Webcam".to_owned()),
            path: camera.path,
        })
        .collect())
}

#[cfg(not(windows))]
pub fn list() -> io::Result<Vec<Camera>> {
    Ok(Vec::new())
}

#[cfg(windows)]
pub fn open(camera: &Camera) -> io::Result<impl Port + use<>> {
    rigsapp_hid::camera_file::CameraFile::open(&camera.path)
}

#[cfg(not(windows))]
pub fn open(_: &Camera) -> io::Result<impl Port + use<>> {
    struct Nothing;
    impl Port for Nothing {
        fn property(&mut self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
    Err::<Nothing, _>(io::ErrorKind::Unsupported.into())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn key(usb_device: Option<&str>, path: &str) -> String {
    let Some(device) = usb_device else {
        return crate::inventory::instance("camera", path);
    };
    let device = device.to_ascii_uppercase();
    let mut parts = device.split('\\').skip(1);
    let id = parts.next().unwrap_or_default();
    match parts.next() {
        // With `&`, Windows made it up from the port: another port would be another camera.
        Some(serial) if !serial.is_empty() && !serial.contains('&') => crate::inventory::instance(id, serial),
        _ => id.to_owned(),
    }
}

/// Every setting the camera has.
pub fn read(port: &mut (impl Port + ?Sized)) -> io::Result<Vec<Reading>> {
    let mut readings = Vec::new();
    let mut failure = None;
    for control in Control::ALL {
        let answer = match port.property(&ks::get(control), &[0; ks::VALUE_LEN]) {
            Ok(answer) => answer,
            // Most often: the camera does not have this setting.
            Err(error) => {
                // One that hangs would hang on each of them.
                if error.kind() == io::ErrorKind::TimedOut {
                    return Err(error);
                }
                failure = Some(error);
                continue;
            }
        };
        let Some(answer) = ks::read_value(&answer) else {
            continue;
        };
        let range = port
            .property(&ks::describe(control), &[0; ks::DESCRIPTION_LEN])
            .ok()
            .and_then(|description| ks::read_range(&description))
            .or(control.known_range());
        if let Some(mut range) = range {
            if range.default.is_none() {
                range.default = port
                    .property(&ks::describe_default(control), &[0; ks::DESCRIPTION_LEN])
                    .ok()
                    .and_then(|answer| ks::read_default(&answer))
                    .filter(|value| (range.min..=range.max).contains(value));
            }
            // While it chooses, a Brio 300 answers values outside its own range (white balance
            // 0): taking over from there would start with a black or blue picture.
            let value = if (range.min..=range.max).contains(&answer.value) {
                answer.value
            } else {
                range.default.unwrap_or_else(|| range.nearest(answer.value))
            };
            readings.push(Reading {
                control,
                range,
                value,
                auto: answer.auto,
                can_auto: answer.can_auto,
            });
        }
    }
    match failure {
        Some(error) if readings.is_empty() => Err(error),
        _ => Ok(readings),
    }
}

/// Sets one of the camera's settings, brought to what it accepts, and returns what was set.
pub fn set(port: &mut (impl Port + ?Sized), reading: &Reading, setting: Setting) -> io::Result<Setting> {
    let setting = Setting {
        value: reading.range.nearest(setting.value),
        auto: setting.auto && reading.can_auto,
    };
    let request = ks::set(reading.control, setting.value, setting.auto);
    port.property(&request, &request)?;
    Ok(setting)
}

/// Sets those of `settings` the camera has and that differ from what it has now. One refused
/// does not stop the others: returned with why. Also returns how many were set.
pub fn apply(
    port: &mut (impl Port + ?Sized),
    readings: &[Reading],
    settings: &Settings,
) -> (usize, Vec<(Control, io::Error)>) {
    let mut done = 0;
    let mut refused = Vec::new();
    for control in Control::ALL {
        let (Some(reading), Some(&setting)) = (
            readings.iter().find(|reading| reading.control == control),
            settings.get(&control),
        ) else {
            continue;
        };
        if same(reading, setting) {
            continue;
        }
        match set(port, reading, setting) {
            Ok(_) => done += 1,
            Err(error) => refused.push((control, error)),
        }
    }
    (done, refused)
}

/// Whether the camera already has `setting`: what an automatic value is now does not count.
fn same(reading: &Reading, setting: Setting) -> bool {
    let auto = setting.auto && reading.can_auto;
    reading.auto == auto && (auto || reading.value == reading.range.nearest(setting.value))
}

/// Every setting as the camera leaves the factory, automatic when it can be. Those whose
/// default the camera does not say are left out.
pub fn defaults(readings: &[Reading]) -> Settings {
    readings
        .iter()
        .filter_map(|reading| {
            let value = match reading.range.default {
                Some(default) => default,
                None if reading.can_auto => reading.value,
                None => return None,
            };
            let auto = reading.can_auto;
            Some((reading.control, Setting { value, auto }))
        })
        .collect()
}

/// A look for the picture, in one click: like Logi Tune's filters, but made of the camera's own
/// settings, so every program gets it and nothing has to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Natural,
    Warm,
    Cool,
    Vivid,
    Soft,
    BlackAndWhite,
}

impl Look {
    pub const ALL: [Self; 6] = [
        Self::Natural,
        Self::Warm,
        Self::Cool,
        Self::Vivid,
        Self::Soft,
        Self::BlackAndWhite,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Natural => "natural",
            Self::Warm => "warm",
            Self::Cool => "cool",
            Self::Vivid => "vivid",
            Self::Soft => "soft",
            Self::BlackAndWhite => "black-and-white",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|look| look.id() == id)
    }

    /// Contrast, saturation and sharpness, from the default (0) to an end of the range (±1);
    /// the white balance in kelvins (a camera set for bluer light shows a warmer picture).
    fn recipe(self) -> ([f32; 3], Option<i32>) {
        match self {
            Self::Natural => ([0.0, 0.0, 0.0], None),
            Self::Warm => ([0.0, 0.08, 0.0], Some(5600)),
            Self::Cool => ([0.05, 0.0, 0.0], Some(3600)),
            Self::Vivid => ([0.15, 0.3, 0.1], None),
            Self::Soft => ([-0.2, -0.1, -0.5], None),
            Self::BlackAndWhite => ([0.1, -1.0, 0.0], None),
        }
    }

    /// What it sets on this camera; the settings it has nothing to say of are left alone.
    pub fn settings(self, readings: &[Reading]) -> Settings {
        let (shares, kelvins) = self.recipe();
        let mut settings = Settings::new();
        for reading in readings {
            let share = match reading.control {
                Control::Contrast => shares[0],
                Control::Saturation => shares[1],
                Control::Sharpness => shares[2],
                Control::WhiteBalance => {
                    let setting = match kelvins {
                        Some(kelvins) => Setting {
                            value: reading.range.nearest(kelvins),
                            auto: false,
                        },
                        None => Setting {
                            value: reading.range.default.unwrap_or(reading.value),
                            auto: reading.can_auto,
                        },
                    };
                    settings.insert(reading.control, setting);
                    continue;
                }
                _ => continue,
            };
            if let Some(value) = reading.range.away_from_default(share) {
                settings.insert(reading.control, Setting { value, auto: false });
            }
        }
        settings
    }

    /// The look the camera has now, if any.
    pub fn of(readings: &[Reading]) -> Option<Self> {
        Self::ALL.into_iter().find(|look| {
            let settings = look.settings(readings);
            // Without a saturation to change, every look would be about the same.
            settings.contains_key(&Control::Saturation)
                && readings.iter().all(|reading| {
                    settings
                        .get(&reading.control)
                        .is_none_or(|&setting| same(reading, setting))
                })
        })
    }
}

/// The settings the user chose, by camera ([`Camera::key`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    #[serde(default)]
    pub cameras: BTreeMap<String, Settings>,
}

impl Saved {
    pub fn path() -> io::Result<PathBuf> {
        Ok(storage::folder()?.join(FILE))
    }

    /// Nothing when there is no file yet.
    pub fn load(path: &Path) -> io::Result<Self> {
        match storage::load(path, MAX_FILE) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            other => other,
        }
    }

    /// Adds `changes` to what is kept for a camera. The file is read again first: the CLI or
    /// the window may have changed it.
    pub fn keep(path: &Path, camera: &str, changes: &Settings) -> io::Result<()> {
        let mut saved = Self::load(path)?;
        saved
            .cameras
            .entry(camera.to_owned())
            .or_default()
            .extend(changes.iter().map(|(&control, &setting)| (control, setting)));
        storage::save(path, &saved)
    }

    /// Nothing is kept for this camera any more.
    pub fn forget(path: &Path, camera: &str) -> io::Result<()> {
        let mut saved = Self::load(path)?;
        if saved.cameras.remove(camera).is_some() {
            storage::save(path, &saved)?;
        }
        Ok(())
    }
}

/// What became of a camera whose settings were given back.
#[derive(Debug)]
pub struct Restored {
    pub name: String,
    /// How many settings it had lost; or why it could not be set.
    pub result: io::Result<usize>,
}

/// Gives the webcams plugged in the settings the user chose. Those the user never touched are
/// not opened.
pub fn restore() -> io::Result<Vec<Restored>> {
    let saved = Saved::load(&Saved::path()?)?;
    if saved.cameras.is_empty() {
        return Ok(Vec::new());
    }
    let mut restored = Vec::new();
    for camera in list()? {
        let Some(settings) = saved.cameras.get(&camera.key) else {
            continue;
        };
        let result = open(&camera).and_then(|mut port| {
            let readings = read(&mut port)?;
            let (done, mut refused) = apply(&mut port, &readings, settings);
            match refused.pop() {
                Some((control, error)) => Err(io::Error::new(error.kind(), format!("{}: {error}", control.id()))),
                None => Ok(done),
            }
        });
        restored.push(Restored {
            name: camera.name,
            result,
        });
    }
    Ok(restored)
}

pub mod simulated {
    //! A made-up webcam, for the demo and the tests: it answers the same requests as a real one,
    //! with the settings read on a Brio 300.

    use super::*;

    pub struct Simulated {
        pub readings: Vec<Reading>,
    }

    impl Default for Simulated {
        fn default() -> Self {
            let reading = |control, (min, max, step), default, can_auto| Reading {
                control,
                range: Range {
                    min,
                    max,
                    step,
                    default: Some(default),
                },
                value: default,
                auto: can_auto,
                can_auto,
            };
            Self {
                readings: vec![
                    reading(Control::Exposure, (-11, -2, 1), -6, true),
                    reading(Control::Gain, (0, 255, 1), 0, false),
                    reading(Control::LowLight, (0, 1, 1), 1, false),
                    reading(Control::AntiFlicker, (0, 2, 1), 2, false),
                    reading(Control::Backlight, (0, 1, 1), 1, false),
                    reading(Control::WhiteBalance, (2800, 7500, 10), 4000, true),
                    reading(Control::Brightness, (0, 255, 1), 128, false),
                    reading(Control::Contrast, (0, 255, 1), 128, false),
                    reading(Control::Saturation, (0, 255, 1), 128, false),
                    reading(Control::Sharpness, (0, 255, 1), 128, false),
                ],
            }
        }
    }

    impl Port for Simulated {
        fn property(&mut self, request: &[u8], data: &[u8]) -> io::Result<Vec<u8>> {
            let reading = self
                .readings
                .iter_mut()
                .find(|reading| request[..20] == ks::get(reading.control)[..20])
                .ok_or(io::ErrorKind::NotFound)?;
            // The four requests differ by their flags.
            let is = |other: Vec<u8>| request[20..24] == other[20..24];
            if is(ks::describe(reading.control)) {
                return Ok(ks::description(reading.range));
            }
            if is(ks::describe_default(reading.control)) {
                let default = reading.range.default.ok_or(io::ErrorKind::NotFound)?;
                return Ok(ks::default_description(default));
            }
            if is(ks::set(reading.control, 0, false)) {
                let asked = ks::read_value(data).ok_or(io::ErrorKind::InvalidInput)?;
                if !(reading.range.min..=reading.range.max).contains(&asked.value) {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                reading.auto = asked.auto;
                if !asked.auto {
                    reading.value = asked.value;
                }
                return Ok(data.to_vec());
            }
            Ok(ks::answer(reading))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::simulated::Simulated;
    use super::*;

    fn value(readings: &[Reading], control: Control) -> (i32, bool) {
        let reading = readings.iter().find(|reading| reading.control == control).unwrap();
        (reading.value, reading.auto)
    }

    fn manual(value: i32) -> Setting {
        Setting { value, auto: false }
    }

    #[test]
    fn reads_only_the_settings_the_camera_has() {
        let mut camera = Simulated::default();
        let readings = read(&mut camera).unwrap();
        assert_eq!(readings, camera.readings);
        assert!(!readings.iter().any(|reading| reading.control == Control::Focus));
        // An automatic value outside the range: what taking over would start from is shown.
        camera.readings[0].value = -14;
        let read_again = read(&mut camera).unwrap();
        assert_eq!(value(&read_again, Control::Exposure), (-6, true));
        camera.readings.clear();
        assert!(read(&mut camera).is_err());
    }

    #[test]
    fn a_camera_that_hangs_is_asked_once() {
        struct Hung(u32);
        impl Port for Hung {
            fn property(&mut self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
                self.0 += 1;
                Err(io::ErrorKind::TimedOut.into())
            }
        }
        let mut camera = Hung(0);
        assert!(read(&mut camera).is_err());
        assert_eq!(camera.0, 1);
    }

    #[test]
    fn sets_what_the_camera_accepts() {
        let mut camera = Simulated::default();
        let readings = read(&mut camera).unwrap();
        let brightness = readings.iter().find(|r| r.control == Control::Brightness).unwrap();
        // Beyond the end, and an automatic mode it does not have.
        let asked = Setting { value: 900, auto: true };
        assert_eq!(set(&mut camera, brightness, asked).unwrap(), manual(255));
        assert_eq!(value(&camera.readings, Control::Brightness), (255, false));
        let stepped = Range {
            min: 10,
            max: 55,
            step: 10,
            default: None,
        };
        assert_eq!(
            [4, 14, 15, 54, 55, i32::MAX].map(|v| stepped.nearest(v)),
            [10, 10, 20, 50, 55, 55]
        );
        let widest = Range {
            min: i32::MIN,
            max: i32::MAX,
            step: 1,
            default: Some(0),
        };
        assert_eq!(widest.nearest(i32::MIN), i32::MIN);
    }

    #[test]
    fn gives_back_only_what_was_lost() {
        let mut camera = Simulated::default();
        let wanted = Settings::from([
            (Control::Exposure, manual(-7)),
            (Control::Gain, manual(40)),
            (Control::Contrast, manual(128)),
            // This camera has no focus.
            (Control::Focus, manual(3)),
        ]);
        let readings = read(&mut camera).unwrap();
        let (done, refused) = apply(&mut camera, &readings, &wanted);
        assert_eq!((done, refused.len()), (2, 0));
        let readings = read(&mut camera).unwrap();
        assert_eq!(value(&readings, Control::Exposure), (-7, false));
        assert_eq!(value(&readings, Control::Gain), (40, false));
        assert_eq!(apply(&mut camera, &readings, &wanted).0, 0);
        apply(&mut camera, &readings, &defaults(&readings));
        let readings = read(&mut camera).unwrap();
        assert!(value(&readings, Control::Exposure).1);
        assert_eq!(value(&readings, Control::Gain), (0, false));
    }

    #[test]
    fn each_look_is_recognised_and_natural_is_the_factorys() {
        let mut camera = Simulated::default();
        assert_eq!(Look::of(&camera.readings), Some(Look::Natural));
        for look in Look::ALL {
            let readings = camera.readings.clone();
            apply(&mut camera, &readings, &look.settings(&readings));
            assert_eq!(Look::of(&camera.readings), Some(look));
            assert_eq!(Look::from_id(look.id()), Some(look));
        }
        assert_eq!(value(&camera.readings, Control::Saturation), (0, false));
        let readings = camera.readings.clone();
        apply(
            &mut camera,
            &readings,
            &Settings::from([(Control::Contrast, manual(3))]),
        );
        assert_eq!(Look::of(&camera.readings), None);
        assert_eq!(Look::of(&[]), None);
    }

    #[test]
    fn a_camera_keeps_its_key_on_another_port() {
        let key = |id| key(Some(id), "path");
        assert_eq!(key(r"USB\VID_046D&PID_0942\6&1a2b&0&3"), "VID_046D&PID_0942");
        assert_eq!(key(r"USB\VID_046D&PID_0942\6&1a2b&0&4"), "VID_046D&PID_0942");
        let serial = key(r"USB\VID_046D&PID_0942\2229SC123");
        assert!(
            serial.starts_with("VID_046D&PID_0942-") && !serial.contains("2229SC"),
            "{serial}"
        );
        assert_eq!(serial, key(r"USB\vid_046d&pid_0942\2229sc123"));
    }

    #[test]
    fn keeps_the_users_settings_by_camera() {
        let path = std::env::temp_dir().join(format!("rigsapp-webcams-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert_eq!(Saved::load(&path).unwrap(), Saved::default());
        let zoom = Settings::from([(Control::Zoom, manual(150))]);
        let white = Settings::from([(
            Control::WhiteBalance,
            Setting {
                value: 4000,
                auto: true,
            },
        )]);
        Saved::keep(&path, "one", &zoom).unwrap();
        Saved::keep(&path, "one", &white).unwrap();
        Saved::keep(&path, "two", &zoom).unwrap();
        let saved = Saved::load(&path).unwrap();
        assert_eq!(saved.cameras["one"].len(), 2);
        Saved::forget(&path, "one").unwrap();
        assert_eq!(Saved::load(&path).unwrap().cameras.keys().collect::<Vec<_>>(), ["two"]);
        // A file someone broke is an error, not a reason to start over.
        std::fs::write(&path, "{").unwrap();
        assert!(Saved::keep(&path, "one", &zoom).is_err());
        std::fs::remove_file(&path).unwrap();
        for control in Control::ALL {
            assert_eq!(Control::from_id(control.id()), Some(control));
            assert_eq!(serde_json::to_value(control).unwrap(), control.id());
        }
    }
}
