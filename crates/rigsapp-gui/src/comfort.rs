//! What the user chose for the window itself: whether it moves, the volumes under the menu, and
//! whether it looks for drivers by itself.
//! Kept by the window, in `%APPDATA%\Rigsapp\window.json`.

use std::cell::RefCell;
use std::path::PathBuf;

use rigsapp_core::{log, storage};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Global};

use crate::{AppWindow, Preferences};

const FILE: &str = "window.json";
const MAX_FILE: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Comfort {
    animations: bool,
    volumes: bool,
    /// Newer drivers are looked for when their tab opens.
    drivers: bool,
}

impl Default for Comfort {
    fn default() -> Self {
        Self {
            animations: true,
            volumes: true,
            drivers: true,
        }
    }
}

pub fn connect(window: &AppWindow) {
    let file: Option<PathBuf> = if window.get_demo() {
        None
    } else {
        storage::folder().map(|folder| folder.join(FILE)).ok()
    };
    let chosen: Comfort = file
        .as_ref()
        .map(|file| storage::load_mended(file, MAX_FILE))
        .unwrap_or_default();
    let page = Preferences::get(window);
    page.set_animations(chosen.animations);
    page.set_menu_volumes(chosen.volumes);
    page.set_seek_drivers(chosen.drivers);
    let state = RefCell::new(chosen);
    let weak = window.as_weak();
    page.on_set_comfort(move |what, on| {
        let mut chosen = state.borrow_mut();
        match what.as_str() {
            "animations" => chosen.animations = on,
            "drivers" => chosen.drivers = on,
            _ => chosen.volumes = on,
        }
        if let Some(window) = weak.upgrade() {
            let page = Preferences::get(&window);
            page.set_animations(chosen.animations);
            page.set_menu_volumes(chosen.volumes);
            page.set_seek_drivers(chosen.drivers);
        }
        if let Some(Err(error)) = file.as_ref().map(|file| storage::save(file, &*chosen)) {
            log::line(format_args!("{FILE} not written: {error}"));
        }
        // Once this call is over: the controller may be the one that made it.
        slint::Timer::single_shot(std::time::Duration::ZERO, || {
            crate::with_controller(|controller| controller.play_tiles());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_all_the_choices_keeps_the_usual_ones() {
        let read: Comfort = serde_json::from_str(r#"{"animations":false}"#).unwrap();
        assert_eq!((read.animations, read.volumes), (false, true));
    }
}
