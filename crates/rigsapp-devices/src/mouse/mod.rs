//! The settings of a HID++ mouse that live in its onboard profiles (DPI, report rate,
//! lighting, buttons): changing them, permanently or in RAM only, and putting a backup back.
//! Shared by the CLI and the service; nothing here prints.
//!
//! - [`edit`]: a change as the user asks it ([`Edit`]), checked against what the mouse
//!   accepts ([`Limits`]), made on a profile in memory;
//! - [`write`]: writing a changed profile, or a backup's sectors, through the
//!   [`Safeguards`](crate::safeguards::Safeguards);
//! - [`live`]: what the mouse uses now, and the changes that only last until a replug;
//! - [`read`]: everything the mouse page shows (profiles, limits, factory profiles);
//! - [`macros`]: the user's macros in the mouse's own memory;
//! - [`listen`]: what the mouse says by itself (its profile and DPI buttons).
//!
//! Every function takes a `Hidpp20Device<T>` for any transport `T` (like a C++ template
//! constrained by a concept): the programs pass the real one, the tests a simulated mouse.

pub mod edit;
pub mod listen;
pub mod live;
pub mod macros;
pub mod read;
pub mod settings;
pub mod write;

pub use edit::{AnalogPart, Edit, Layer, Limits, SlotEffects, keeps_a_left_click};
pub use listen::{MouseNotice, listen};
pub use live::{
    Live, LiveChange, SlotSelected, apply_live, dpi_slot_after, select_dpi_slot, set_live_dpi, set_live_lighting,
    set_live_report_interval, show_live,
};
pub use macros::{Button, KnownMacro, assign_macro, has_macro_memory};
pub use read::{MouseState, factory_profiles, open_mouse};
pub use settings::{order_buttons, profile_settings, setting_edit};
pub use write::{
    ProfileWritten, RestorePlan, Restored, SectorChange, describe_changes, plan_restore, restore, sector_label,
    write_profile, write_profile_from,
};

/// The sensor DPI changes apply to (the G502 has one).
const DPI_SENSOR: u8 = 0;

#[cfg(test)]
mod tests;
