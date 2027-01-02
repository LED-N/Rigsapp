// No console window. Tests keep the console subsystem, so that their output shows.
#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg_attr(not(windows), allow(dead_code))]
mod actions;
#[cfg_attr(not(windows), allow(dead_code))]
mod app;
#[cfg_attr(not(windows), allow(dead_code))]
mod battery;
#[cfg_attr(not(windows), allow(dead_code))]
mod battery_history;
#[cfg_attr(not(windows), allow(dead_code))]
mod cooling;
mod decks;
#[cfg_attr(not(windows), allow(dead_code))]
mod device_settings;
#[cfg_attr(not(windows), allow(dead_code))]
mod devices;
// Only starts on Windows.
#[cfg_attr(not(windows), allow(dead_code))]
mod equalizer;
#[cfg_attr(not(windows), allow(dead_code))]
mod felt;
#[cfg_attr(not(windows), allow(dead_code))]
mod game_screen;
#[cfg(windows)]
mod gamepads;
mod games;
#[cfg(windows)]
mod habits;
#[cfg(windows)]
mod hands;
#[cfg_attr(not(windows), allow(dead_code))]
mod headset;
#[cfg_attr(not(windows), allow(dead_code))]
mod icon;
#[cfg_attr(not(windows), allow(dead_code))]
mod ipc;
#[cfg_attr(not(windows), allow(dead_code))]
mod key_presses;
#[cfg_attr(not(windows), allow(dead_code))]
mod keyboard;
#[cfg_attr(not(windows), allow(dead_code))]
mod lamps;
mod light_player;
#[cfg_attr(not(windows), allow(dead_code))]
mod light_sync;
#[cfg_attr(not(windows), allow(dead_code))]
mod lights;
#[cfg_attr(not(windows), allow(dead_code))]
mod live_game;
#[cfg_attr(not(windows), allow(dead_code))]
mod logitech;
mod matches;
#[cfg_attr(not(windows), allow(dead_code))]
mod mix_rules;
#[cfg_attr(not(windows), allow(dead_code))]
mod mouse;
#[cfg_attr(not(windows), allow(dead_code))]
mod mute;
#[cfg_attr(not(windows), allow(dead_code))]
mod onboard;
#[cfg_attr(not(windows), allow(dead_code))]
mod own_voice;
#[cfg_attr(not(windows), allow(dead_code))]
mod pc_senses;
#[cfg_attr(not(windows), allow(dead_code))]
mod plugged;
mod presets;
#[cfg_attr(not(windows), allow(dead_code))]
mod profiles;
#[cfg_attr(not(windows), allow(dead_code))]
mod rongyuan;
mod room;
mod screen;
mod screen_pages;
#[cfg_attr(not(windows), allow(dead_code))]
mod settings_copy;
mod soundboard;
mod station_screens;
#[cfg_attr(not(windows), allow(dead_code))]
mod strokes;
#[cfg_attr(not(windows), allow(dead_code))]
mod taskbar;
#[cfg(windows)]
mod tray;
#[cfg(any(windows, test))]
mod tray_menu;
#[cfg_attr(not(windows), allow(dead_code))]
mod tuned;
#[cfg_attr(not(windows), allow(dead_code))]
mod tuned_worker;
#[cfg(windows)]
mod updates;
#[cfg(windows)]
mod webcams;
#[cfg_attr(not(windows), allow(dead_code))]
mod windows_key;
#[cfg_attr(not(windows), allow(dead_code))]
mod wireless_headset;
mod words;

use std::process::ExitCode;

/// `%LOCALAPPDATA%\Rigsapp\service.log` (shared with the interface's log: `rigsapp-core`).
use rigsapp_core::log;
#[cfg(windows)]
use rigsapp_core::single_instance;

/// One service per session.
#[cfg(windows)]
const INSTANCE_NAME: &str = r"Local\Rigsapp.Service";

/// The HID++ software ID of the service's requests (the CLI keeps 0x0A): a device answers each
/// program with its own, so that a CLI command and the service never take each other's replies.
#[cfg(windows)]
const HIDPP_SOFTWARE_ID: u8 = 0x0B;

#[cfg(windows)]
fn main() -> ExitCode {
    // Without a log there is nowhere to report anything: carry on regardless.
    let _ = log::open("service.log");
    log::log_panics();
    let log_it = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        log_it(panic);
        cooling::release_now();
        rigsapp_audio::give_back_now();
    }));
    let _instance = match single_instance::acquire(INSTANCE_NAME) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            log::line("Another Rigsapp service already runs in this session: this one stops.");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            log::line(format_args!("Cannot check for another Rigsapp service: {error}"));
            return ExitCode::FAILURE;
        }
    };
    log::line(format_args!(
        "Rigsapp service {} started (process {}).",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    ));
    let mut demo_batteries = false;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--demo-batteries" => demo_batteries = true,
            other => log::line(format_args!("Unknown argument ignored: {other}")),
        }
    }
    rigsapp_devices::set_default_software_id(HIDPP_SOFTWARE_ID);
    match tray::run(demo_batteries) {
        Ok(()) => {
            log::line("Rigsapp service stopped.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            log::line(format_args!("Rigsapp service stopped on an error: {error}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("rigsapp-service only runs on Windows.");
    ExitCode::FAILURE
}
