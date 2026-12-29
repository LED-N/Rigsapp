//! The batteries written in the taskbar, left of the notification area ("🖱 87 %  🎧 64 %"):
//! an option (off by default) that replaces the icon per device. Here, without Win32: what is
//! written for each device, its colours, where it goes, and the user's choice
//! (`%APPDATA%\Rigsapp\tray.json`). The window itself is in `taskbar/win32.rs`.
//!
//! Windows has no documented way to write in its taskbar: the window is a child of it, as other
//! programs do. When it cannot be placed (a vertical taskbar, no taskbar found, no room), the
//! icons come back by themselves.

use std::io;
use std::path::Path;

use rigsapp_core::storage;
use serde::{Deserialize, Serialize};

use crate::icon::Tone;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::Taskbar;

const FILE: &str = "tray.json";
const FILE_MAX: u64 = 4096;

/// What `tray.json` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    taskbar_battery: bool,
}

/// The user's choice; off when it was never made.
pub fn load() -> io::Result<bool> {
    load_from(&storage::folder()?)
}

pub fn save(on: bool) -> io::Result<()> {
    save_to(&storage::folder()?, on)
}

fn load_from(folder: &Path) -> io::Result<bool> {
    match storage::load::<Settings>(&folder.join(FILE), FILE_MAX) {
        Ok(settings) => Ok(settings.taskbar_battery),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn save_to(folder: &Path, on: bool) -> io::Result<()> {
    storage::save(&folder.join(FILE), &Settings { taskbar_battery: on })
}

/// One device in the taskbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Characters of Windows' icon font: the kind of device, and its level when it only tells a
    /// rough one, or that it charges.
    pub icons: String,
    /// "87 %"; empty for a rough level.
    pub text: String,
    pub tone: Tone,
    /// Its line in the tooltip.
    pub tooltip: String,
}

/// Characters of "Segoe Fluent Icons" (Windows 11) and "Segoe MDL2 Assets" (Windows 10), the
/// same in both.
pub mod glyph {
    pub const MOUSE: char = '\u{E962}';
    pub const KEYBOARD: char = '\u{E765}';
    pub const HEADSET: char = '\u{E7F6}';
    pub const GAMEPAD: char = '\u{E7FC}';
    pub const BLUETOOTH: char = '\u{E702}';
    pub const OTHER: char = '\u{E772}';
    pub const CHARGING: char = '\u{E945}';
    /// Batteries with 1, 3, 7 and 10 bars out of 10.
    pub const LEVELS: [char; 4] = ['\u{E851}', '\u{E853}', '\u{E857}', '\u{E83F}'];
}

/// The kind of a device Windows only gives a name for (Bluetooth), guessed from that name.
pub fn glyph_for_name(name: &str) -> Option<char> {
    const WORDS: [(char, &[&str]); 4] = [
        (
            glyph::GAMEPAD,
            &["controller", "gamepad", "manette", "dualsense", "dualshock", "joy-con"],
        ),
        (
            glyph::HEADSET,
            &[
                "headset",
                "headphone",
                "casque",
                "buds",
                "airpods",
                "earphone",
                "écouteur",
                "wh-1000",
                "wf-1000",
            ],
        ),
        (glyph::KEYBOARD, &["keyboard", "clavier", "keys"]),
        (glyph::MOUSE, &["mouse", "souris"]),
    ];
    let name = name.to_lowercase();
    WORDS
        .iter()
        .find(|(_, words)| words.iter().any(|word| name.contains(word)))
        .map(|&(glyph, _)| glyph)
}

/// A colour and its opacity: `[r, g, b, a]`, not premultiplied.
pub type Colour = [u8; 4];

/// The colour of a device's text on a light or dark taskbar.
pub fn colour(tone: Tone, light: bool) -> Colour {
    match (tone, light) {
        (Tone::Normal, false) => [0xFF, 0xFF, 0xFF, 0xFF],
        (Tone::Normal, true) => [0x1B, 0x1B, 0x1B, 0xFF],
        (Tone::Low, false) => [0xFF, 0xB4, 0x54, 0xFF],
        (Tone::Low, true) => [0xA8, 0x4B, 0x00, 0xFF],
        (Tone::Critical, false) => [0xFF, 0x7B, 0x70, 0xFF],
        (Tone::Critical, true) => [0xC4, 0x2B, 0x1C, 0xFF],
        (Tone::Charging, false) => [0x6C, 0xCB, 0x5F, 0xFF],
        (Tone::Charging, true) => [0x0F, 0x7B, 0x0F, 0xFF],
        (Tone::Asleep, false) => [0xFF, 0xFF, 0xFF, 0x80],
        (Tone::Asleep, true) => [0x1B, 0x1B, 0x1B, 0x80],
    }
}

/// White text drawn on black (32 bits per pixel, `width` pixels per row) becomes coloured text on
/// nothing: how white a pixel is says how much the text covers it. `spans`: the columns of each
/// device and its colour. The result is premultiplied BGRA, as Windows takes it; no pixel is
/// quite transparent (1/255), or a click between two letters would go through to the taskbar.
pub fn tint(pixels: &mut [u8], width: usize, spans: &[(std::ops::Range<usize>, Colour)]) {
    for (at, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let column = at % width.max(1);
        let coverage = pixel[0].max(pixel[1]).max(pixel[2]);
        let [r, g, b, opacity] = spans
            .iter()
            .find(|(columns, _)| columns.contains(&column))
            .map_or([0; 4], |&(_, colour)| colour);
        // Products of two bytes over 255 fit in a byte.
        let times = |a: u8, b: u8| ((u32::from(a) * u32::from(b) + 127) / 255) as u8;
        let alpha = times(coverage, opacity);
        pixel.copy_from_slice(&[times(b, alpha), times(g, alpha), times(r, alpha), alpha.max(1)]);
    }
}

/// A rectangle on the screen, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}

/// Where a window `width` pixels wide goes in the taskbar: its left edge, from the taskbar's
/// own. It takes the taskbar's whole height, against the notification area. `None`: a vertical
/// taskbar, or no room.
pub fn place(taskbar: Area, notifications: Area, width: i32) -> Option<i32> {
    if taskbar.width() <= taskbar.height() || notifications.width() <= 0 || width <= 0 {
        return None;
    }
    // Right-to-left Windows: the notification area is on the left.
    let mirrored = notifications.left + notifications.right < taskbar.left + taskbar.right;
    let left = if mirrored {
        notifications.right
    } else {
        notifications.left - width
    } - taskbar.left;
    (left >= 0 && left + width <= taskbar.width()).then_some(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASKBAR: Area = Area {
        left: 0,
        top: 1032,
        right: 1920,
        bottom: 1080,
    };

    fn area(left: i32, right: i32) -> Area {
        Area { left, right, ..TASKBAR }
    }

    #[test]
    fn stands_against_the_notification_area() {
        assert_eq!(place(TASKBAR, area(1700, 1920), 120), Some(1580));
        assert_eq!(place(TASKBAR, area(0, 220), 120), Some(220), "right to left");
        // A second screen on the left: the taskbar's own coordinates.
        let left_screen = area(-1920, 0);
        assert_eq!(place(left_screen, area(-200, 0), 120), Some(1600));
    }

    #[test]
    fn gives_up_when_it_cannot_fit() {
        let vertical = Area {
            left: 0,
            top: 0,
            right: 62,
            bottom: 1080,
        };
        assert_eq!(place(vertical, vertical, 50), None);
        assert_eq!(place(TASKBAR, area(1700, 1700), 120), None, "no notification area");
        assert_eq!(place(TASKBAR, area(1700, 1920), 1701), None, "too wide");
        assert_eq!(place(TASKBAR, area(1700, 1920), 0), None, "nothing to show");
    }

    #[test]
    fn colours_the_text_and_catches_the_clicks() {
        // Two pixels per row: a device, then the margin.
        let mut pixels = [255, 255, 255, 0, 0, 0, 0, 0, 128, 128, 128, 0, 0, 0, 0, 0];
        tint(&mut pixels, 2, &[(0..1, [0xFF, 0x80, 0x00, 0xFF])]);
        assert_eq!(pixels[..4], [0x00, 0x80, 0xFF, 0xFF], "BGRA");
        assert_eq!(pixels[8..12], [0, 64, 128, 128], "premultiplied");
        for pixel in pixels.chunks_exact(4) {
            assert!(pixel[3] > 0, "clickable");
            assert!(pixel[..3].iter().all(|&channel| channel <= pixel[3]));
        }
    }

    #[test]
    fn guesses_bluetooth_devices_by_name() {
        assert_eq!(glyph_for_name("Xbox Wireless Controller"), Some(glyph::GAMEPAD));
        assert_eq!(glyph_for_name("Galaxy Buds2 Pro"), Some(glyph::HEADSET));
        assert_eq!(glyph_for_name("Souris Bluetooth"), Some(glyph::MOUSE));
        assert_eq!(glyph_for_name("MX Keys Mini"), Some(glyph::KEYBOARD));
        assert_eq!(glyph_for_name("Pixel 9"), None);
    }

    #[test]
    fn remembers_the_choice() {
        let folder = std::env::temp_dir().join(format!("rigsapp-taskbar-{}", std::process::id()));
        assert!(!load_from(&folder).unwrap(), "off until chosen");
        save_to(&folder, true).unwrap();
        assert!(load_from(&folder).unwrap());
        save_to(&folder, false).unwrap();
        assert!(!load_from(&folder).unwrap());
        std::fs::write(folder.join(FILE), "{").unwrap();
        assert!(load_from(&folder).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
