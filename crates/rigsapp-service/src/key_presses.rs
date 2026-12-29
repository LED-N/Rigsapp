#[cfg(windows)]
mod win32;

#[cfg(windows)]
pub use win32::{keyboard_ids, read, watch};

pub use rigsapp_core::raw_key::{Held, usage};
#[cfg(windows)]
use rigsapp_core::raw_key::{Prefix, RawKey};
