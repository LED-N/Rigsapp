//! HID transport and vendor protocol implementations for Rigsapp.
//!
//! Protocol modules only talk to the [`Transport`] trait, so they can be unit-tested
//! without hardware; [`hid_transport`] is the implementation used on real devices, and
//! [`listing`] finds them.

pub mod asus;
pub mod backup_file;
pub mod battery;
pub mod board_lights;
#[cfg(windows)]
pub mod camera_file;
#[cfg(windows)]
pub mod camera_module;
pub mod color;
pub mod controllers;
pub mod coolers;
pub mod corsair_bragi;
pub mod corsair_nxp;
pub mod decks;
pub mod drawn_lights;
pub mod driver_node;
mod exclusive;
pub mod fnatic_streak;
pub mod gamepad;
pub mod hid_transport;
pub mod hid_usage;
pub mod hyperx;
pub mod hyperx_haste;
pub mod hyperx_headsets;
pub mod hyperx_lights;
pub mod kept_keyboards;
pub mod key_colours;
pub mod keychron;
pub mod listing;
pub mod logitech_centurion;
pub mod logitech_hidpp20;
#[cfg(test)]
mod nonsense;
pub mod razer;
pub mod rongyuan_mouse;
pub mod small_makers;
pub mod steelseries_apex;
pub mod steelseries_headsets;
pub mod steelseries_mice;
pub mod transport;

#[cfg(windows)]
mod hid_file;
#[cfg(windows)]
mod pnp;
#[cfg(windows)]
pub use pnp::{bluetooth, drivers};
#[cfg(not(windows))]
mod unsupported;

/// Test doubles of a device: this crate's tests, and the `fake` feature of other crates' tests.
#[cfg(any(test, feature = "fake"))]
pub mod fake;

pub use transport::{Transport, TransportError};
