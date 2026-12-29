//! What the tests of this crate share: a backup folder and a write lock of the test's own, so
//! that no test ever writes in the user's backup folder or waits for a real write.

use std::fs;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::safeguards::Safeguards;

pub(crate) fn no_vendor_app(_: u16) -> Result<Option<&'static str>, Error> {
    Ok(None)
}

/// A folder of the test's own, removed at the end even when the test fails.
pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rigsapp-test-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }

    pub(crate) fn files(&self) -> Vec<PathBuf> {
        fs::read_dir(&self.0)
            .map(|entries| entries.filter_map(|entry| Some(entry.ok()?.path())).collect())
            .unwrap_or_default()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn lock_name(tag: &str) -> String {
    format!(r"Local\Rigsapp.Test-{}-{tag}", std::process::id())
}

/// Safeguards that find no vendor software, with backups in `dir`.
pub(crate) fn safeguards(dir: &Path, tag: &str) -> Safeguards {
    Safeguards::new(dir.to_path_buf(), no_vendor_app, lock_name(tag))
}
