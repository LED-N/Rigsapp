//! Where Windows keeps the user's files (`APPDATA`, `LOCALAPPDATA`), and never theirs in a test.
//!
//! Rigsapp is tested on the PCs that use it: a test that forgets to give its own folder must not
//! change real settings, nor a device plugged in there. The crates under test are built as for
//! real (`cfg(test)` says nothing in a dependency), so the program itself tells: Cargo gives a
//! test a name that ends with its fingerprint, in its own folder (`target`), and nothing that is
//! installed or started otherwise is named so.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The folder an environment variable of Windows names: in a test, one of its own instead,
/// empty at its start, in `target/test-folders` (or where `RIGSAPP_TEST_FOLDER` says,
/// then left as it is).
pub fn var(name: &str) -> Option<OsString> {
    match test_folder() {
        Some(folder) => Some(folder.join(name).into_os_string()),
        None => std::env::var_os(name),
    }
}

/// Whether this program is a test: it may not open a real device either.
pub fn in_tests() -> bool {
    test_folder().is_some()
}

fn test_folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = folder_of(&std::env::current_exe().ok()?)?;
            if let Some(chosen) = std::env::var_os("RIGSAPP_TEST_FOLDER") {
                return Some(chosen.into());
            }
            let _ = fs::remove_dir_all(&folder);
            Some(folder)
        })
        .as_deref()
}

/// `None`: `program` is not a test.
fn folder_of(program: &Path) -> Option<PathBuf> {
    let name = program.file_stem()?.to_str()?;
    let (_, fingerprint) = name.rsplit_once('-')?;
    if fingerprint.len() != 16 || !fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    // Cargo marks its folder with this file.
    let target = program
        .ancestors()
        .find(|folder| folder.join("CACHEDIR.TAG").is_file())?;
    Some(target.join("test-folders").join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_has_folders_of_its_own() {
        assert!(in_tests());
        let real = std::env::var_os("APPDATA");
        let given = var("APPDATA").unwrap();
        assert_ne!(Some(&given), real.as_ref());
        assert_ne!(Some(given), var("LOCALAPPDATA"));
        assert!(crate::storage::folder().unwrap().starts_with(test_folder().unwrap()));
    }

    #[test]
    fn a_program_in_use_keeps_the_users_folders() {
        let own = test_folder().unwrap();
        let target = own.ancestors().nth(2).unwrap();
        for name in [
            "rigsapp-service.exe",
            "rigsapp-cli",
            "Rigsapp.exe",
            "rigsapp-setup-0.3.0.exe",
        ] {
            assert_eq!(folder_of(&target.join("release").join(name)), None, "{name}");
        }
        let test = "rigsapp_core-8ad10c7e61693663";
        assert_eq!(
            folder_of(Path::new("/apps").join(test).as_path()),
            None,
            "not Cargo's folder"
        );
        let expected = target.join("test-folders").join(test);
        assert_eq!(
            folder_of(&target.join("debug/deps").join(format!("{test}.exe"))),
            Some(expected)
        );
    }
}
