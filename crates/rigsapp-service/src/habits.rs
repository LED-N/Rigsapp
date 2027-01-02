//! What the user lets Rigsapp do by itself ([`Habits`]), kept from one start to the next.

use std::io;

use rigsapp_core::habits::Habits;
use rigsapp_core::storage;

const FILE: &str = "habits.json";
const MAX_FILE: u64 = 4 * 1024;

pub fn load() -> Habits {
    storage::folder().map_or_else(
        |_| Habits::default(),
        |folder| storage::load_mended(&folder.join(FILE), MAX_FILE),
    )
}

pub fn save(habits: Habits) -> io::Result<()> {
    storage::save(&storage::folder()?.join(FILE), &habits)
}
