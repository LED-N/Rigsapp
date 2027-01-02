//! The fans plugged into the motherboard, and those of NVIDIA graphics cards.
//!
//! Windows lets only an administrator turn them, so a small Windows service does it
//! (`rigsapp-fans.exe`), installed by the setup for who turns this on, never otherwise.
//! Rigsapp's own service, an ordinary program, decides the speeds and asks for them on a pipe
//! ([`Helper`]).
//!
//! **Cooling never stays too low** ([`keeper`]): a fan is never asked for less than its floor;
//! every fan goes back to the motherboard or to the card's driver as soon as Rigsapp stops
//! asking (a few seconds), when the PC goes to sleep, when the helper stops, and, had the helper
//! been killed, when Windows starts it again; everything runs at full speed when the processor
//! is too hot; a fan that stops turning is given back.
//!
//! On the MSI motherboards of [`super_io::msi_light`], it also shows a colour on the lights plugged
//! into the motherboard, given back in the same way. On the one of [`smbus_light`] too, through
//! another chip.
//!
//! The motherboard's chip is reached through PawnIO, a signed driver that only runs signed
//! scripts (`third_party/pawnio`), and [`super_io`] writes to nothing but the registers of the
//! fans and of those lights. Written from the documentation of LibreHardwareMonitor and Linux's
//! drivers (facts only, nothing copied). The fans were tried on one motherboard (NCT6795D), and
//! so were the lights of [`smbus_light`]; those of [`super_io::msi_light`] on none yet.

#[cfg(windows)]
pub mod installation;
pub mod keeper;
#[cfg(windows)]
mod machine;
pub mod memory;
mod messages;
#[cfg(windows)]
mod nvml;
#[cfg(windows)]
mod pawnio;
#[cfg(windows)]
pub mod server;
pub mod smbus_light;
pub mod super_io;

#[cfg(windows)]
pub use machine::{board_maker, board_name};
/// Only Windows is asked.
#[cfg(not(windows))]
pub fn board_name() -> String {
    String::new()
}
/// Only Windows is asked.
#[cfg(not(windows))]
pub fn board_maker() -> String {
    String::new()
}

/// Whether the helper can show a colour on this motherboard's lights, from its name as Windows has
/// it: "Z370 GAMING PRO CARBON (MS-7B45)".
pub fn has_known_light(board: &str) -> bool {
    super_io::msi_light::is_known(board) || smbus_light::is_known(board)
}

pub use messages::{BoardLight, Fan, Helper, Kind, PIPE, REFUSED, Reply, Request, VERSION};
