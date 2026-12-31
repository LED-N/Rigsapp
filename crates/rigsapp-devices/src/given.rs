//! What Rigsapp gave the devices that take their settings without ever telling them: a file for
//! each, which stands for what the device holds.

use std::fs;
use std::path::{Path, PathBuf};

use rigsapp_core::storage;
use rigsapp_hid::backup_file::BackupIdentity;
use rigsapp_hid::small_makers::{Image, MemoryBackup};

use crate::Error;
use crate::backups::{self, UtcTime};

/// The settings of a device that never tells them, those shown as on a new one: always one at
/// least, since what its maker's program gave it stays unknown.
pub(crate) fn unknown(mut guesses: Vec<String>, is_silent: bool) -> Vec<String> {
    if is_silent {
        guesses.push("untold".to_owned());
    }
    guesses
}

pub(crate) fn dir() -> Result<PathBuf, String> {
    Ok(backups::backup_dir()?.with_file_name("given"))
}

fn file_of(key: &str, dir: &Path) -> PathBuf {
    let name = key.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    dir.join(format!("{name}.toml"))
}

/// Without a file, or with one nobody can read: as on a new device, and the page says so.
pub(crate) fn read(key: &str, model: &str, dir: &Path) -> Option<Image> {
    let text = fs::read_to_string(file_of(key, dir)).ok()?;
    let (_, known) = MemoryBackup::from_text(&text).ok()?;
    (known.model == model).then_some(known.image)
}

pub(crate) fn forget(key: &str, dir: &Path) {
    // Without a file, there is nothing to forget.
    let _ = fs::remove_file(file_of(key, dir));
}

pub(crate) fn write(key: &str, mut identity: BackupIdentity, image: Image, dir: &Path) -> Result<(), Error> {
    identity.created = UtcTime::now().readable();
    let model = identity.device.clone();
    let text = MemoryBackup { model, image }.to_text(&identity);
    Ok(storage::atomic(&file_of(key, dir), text.as_bytes())?)
}
