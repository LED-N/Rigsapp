//! `rigsapp-fans`: the helper of Rigsapp that turns the fans only an administrator may (see the
//! library). A Windows service, started by Windows: launched by hand, it does nothing.

#![cfg_attr(not(test), windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    if rigsapp_fans::server::run().is_err() {
        std::process::exit(1);
    }
}
