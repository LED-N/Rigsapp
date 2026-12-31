//! Rigsapp's devices above their protocols, shared by the CLI and the service:
//!
//! - [`open`]: the supported devices plugged in, and opening one;
//! - [`paired`]: the supported devices behind a Logitech receiver;
//! - [`battery`]: the battery of wireless devices, known to the database or not;
//! - [`headset`]: a wireless headset's own settings (sidetone, automatic switch-off…);
//! - [`backups`]: saving what a device stores before any write to it;
//! - [`safeguards`]: what every permanent write goes through (vendor's software, one writer
//!   at a time, backups);
//! - [`onboard`]: the profiles in a mouse's internal memory (switching, enabling);
//! - [`onboard_keyboard`]: the profiles in a keyboard's memory (lighting, keys, competition mode);
//! - [`mouse`]: a mouse's settings in those profiles (DPI, rate, lighting, buttons), written or
//!   in RAM, and restoring a backup;
//! - [`rongyuan`]: the same for a mouse of the RongYuan platform (Attack Shark X3 Pro);
//! - [`keys`]: keyboard key lists (`z,q,s,d`, `letters`, `all`) and their colours;
//! - [`keyboard`]: a keyboard's lighting, shown now or stored in its memory, and restoring a
//!   backup;
//! - [`profiles`] and [`apply`]: Rigsapp's profiles, what to set on each device, applied
//!   together;
//! - [`shared`]: the user's settings in a file for a friend, and a friend's taken here;
//! - [`webcam`]: a webcam's picture (exposure, colours, zoom…), kept for it by Rigsapp;
//! - [`lamps`]: the connected lamps of the room, on the home network;
//! - [`drivers`]: the Windows driver of each device, and newer ones from Windows Update;
//! - [`summary`]: the devices plugged in, and what each one says now (the interface's home).
//!
//! Nothing here prints: functions return what happened, and the programs say it.

pub mod adaptive;
pub mod apply;
pub mod backups;
pub mod battery;
pub mod cooling;
pub mod corsair;
pub mod diagnostics;
pub mod drivers;
mod error;
pub mod friend_test;
mod given;
pub mod headset;
pub mod hyperx;
pub mod inventory;
pub mod kept_keyboards;
pub mod kept_macros;
pub mod keyboard;
pub mod keys;
pub mod lamps;
pub mod league;
pub mod light_sync;
pub mod lighting;
pub mod logitech;
#[cfg(windows)]
mod media;
pub mod mouse;
pub mod now_playing;
pub mod onboard;
pub mod onboard_keyboard;
pub mod open;
pub mod pads;
pub mod painters;
pub mod paired;
#[cfg(windows)]
pub mod photo_file;
pub mod profiles;
pub mod razer;
mod restore_plan;
pub mod rongyuan;
pub mod safeguards;
pub mod sensors;
pub mod shared;
pub mod small_makers;
pub mod steelseries;
pub mod stored;
pub mod streak_report;
pub mod summary;
#[cfg(test)]
mod test_support;
pub mod tuned;
pub mod vendor;
#[cfg(windows)]
pub mod video_file;
pub mod wallpaper;
pub mod webcam;

pub use error::Error;
pub use restore_plan::RestorePlan;
/// The HID++ software ID of the devices opened from now on: the service sets its own.
pub use rigsapp_hid::logitech_hidpp20::set_default_software_id;
