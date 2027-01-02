//! Shared foundation of Rigsapp: device model, declarative device database, detection of
//! vendor software that may conflict with Rigsapp, and small system helpers (console, folder
//! changes, start with Windows, the log of the programs without a console, one instance at a
//! time).

pub mod actions;
pub mod autostart;
pub mod camera_use;
pub mod catalog;
pub mod conflicts;
pub mod console;
pub mod cooling;
pub mod decks;
pub mod device_db;
pub mod device_pictures;
pub mod distribution;
pub mod dynamic_lighting;
pub mod folder_watch;
pub mod game_reports;
pub mod gamepad;
pub mod habits;
pub mod inventory;
pub mod keyboard_setup;
pub mod lamps;
pub mod language;
pub mod light_show;
pub mod light_sync;
pub mod local_time;
pub mod log;
pub mod macros;
pub mod matches;
pub mod mix_rules;
pub mod onboard_profile;
pub mod pointer;
pub mod process_list;
pub mod program_names;
pub mod raw_key;
#[cfg(windows)]
mod registry;
pub mod screen;
pub mod settings_copies;
pub mod setup_talk;
#[cfg(windows)]
pub mod single_instance;
pub mod soundboard;
pub mod steam;
pub mod storage;
pub mod taskbar_theme;
pub mod tray_memory;
pub mod trusted;
pub mod tuning;
pub mod user_folders;

/// UTF-16 with a terminating NUL, as Win32 `W` functions expect.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
