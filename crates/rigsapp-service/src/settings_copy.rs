//! A copy of all the user's settings each week, made quietly in the background.

use std::thread;
use std::time::Duration;

use rigsapp_core::settings_copies::Copies;

use crate::log;

/// Once the PC has settled: at sign-in, everything starts at once.
const SETTLED: Duration = Duration::from_secs(90);

/// To call when the service starts and when the PC wakes up: does nothing if the last copy is
/// recent.
pub fn when_due() {
    let started = thread::Builder::new().name("settings copy".to_owned()).spawn(|| {
        thread::sleep(SETTLED);
        match Copies::of_the_user().and_then(|copies| copies.make_weekly(env!("CARGO_PKG_VERSION"))) {
            Ok(Some(copy)) => log::line(format_args!("Weekly copy of the settings: {}.", copy.name)),
            Ok(None) => {}
            Err(error) => log::line(format_args!("The settings were not copied: {error}.")),
        }
    });
    if let Err(error) = started {
        log::line(format_args!("No thread to copy the settings: {error}."));
    }
}
