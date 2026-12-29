//! The icons near the clock that Windows remembers: one key each, kept for ever, which Settings
//! lists even when the icon has been gone for months. Rigsapp takes its own old ones away.
//!
//! Microsoft documents neither these keys nor a way to forget an icon. Hence the care: only a
//! key that names Rigsapp's own service, whole, and says which icon it was; anything missing or
//! written another way is left alone. Losing one only loses "show or hide this icon".

use std::path::{Path, PathBuf};

/// One key per icon and per program, below it.
#[cfg(windows)]
const REMEMBERED: &str = r"Control Panel\NotifyIconSettings";

/// An icon Windows remembers.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Icon {
    program: PathBuf,
    /// The number its program gave it.
    number: u32,
    /// The user chose to keep it in sight.
    in_sight: bool,
}

/// Forgets the icons of `program` that `old` recognises by their number, but those the user
/// chose to keep in sight. Returns how many.
#[cfg(windows)]
pub fn forget(program: &Path, old: impl Fn(u32) -> bool) -> usize {
    forget_in(REMEMBERED, |icon| {
        same(&icon.program, program) && old(icon.number) && !icon.in_sight
    })
}

/// Forgets the icons of the other versions of `program`, installed as
/// `<root>\versions\<version>\<program>`: Windows takes each version for another program.
#[cfg(windows)]
pub fn forget_other_versions(program: &Path) -> usize {
    forget_in(REMEMBERED, |icon| is_other_version(&icon.program, program))
}

#[cfg(windows)]
fn forget_in(key: &str, old: impl Fn(&Icon) -> bool) -> usize {
    use crate::registry;
    // A test never touches what Windows remembers for the user.
    if key == REMEMBERED && crate::user_folders::in_tests() {
        return 0;
    }
    registry::user_subkeys(key)
        .into_iter()
        .map(|name| format!(r"{key}\{name}"))
        .filter(|key| {
            let (Some(program), Some(number)) = (
                registry::read_user_string(key, "ExecutablePath"),
                registry::read_user_dword(key, "UID"),
            ) else {
                return false;
            };
            old(&Icon {
                program: program.into(),
                number,
                in_sight: registry::read_user_dword(key, "IsPromoted") == Some(1),
            })
        })
        .filter(|key| registry::delete_user_key(key).is_ok())
        .count()
}

/// Windows' paths ignore case.
fn same(one: &Path, other: &Path) -> bool {
    one.as_os_str().to_string_lossy().to_lowercase() == other.as_os_str().to_string_lossy().to_lowercase()
}

/// `path` is `program` in another version's folder.
fn is_other_version(path: &Path, program: &Path) -> bool {
    fn parts(path: &Path) -> Option<(&Path, &str, &std::ffi::OsStr)> {
        let folder = path.parent()?;
        let versions = folder.parent()?;
        let version = folder.file_name()?.to_str()?;
        let ours =
            path.is_absolute() && versions.file_name()? == "versions" && crate::distribution::version(version).is_ok();
        ours.then_some((versions, version, path.file_name()?))
    }
    let (Some((versions, version, file)), Some((own_versions, own_version, own_file))) = (parts(path), parts(program))
    else {
        return false;
    };
    same(versions, own_versions) && version != own_version && same(Path::new(file), Path::new(own_file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_other_versions_are_recognised() {
        let root = std::env::temp_dir().join("Rigsapp");
        let program = |version: &str| root.join("versions").join(version).join("rigsapp-service.exe");
        let own = program("1.3.0");
        assert!(is_other_version(&program("1.2.0"), &own));
        assert!(!is_other_version(&own, &own), "the one in use");
        assert!(!is_other_version(&program("mine"), &own), "not a version");
        assert!(!is_other_version(&program("1.2.0").with_file_name("other.exe"), &own));
        let elsewhere = std::env::temp_dir().join("Other/versions/1.2.0/rigsapp-service.exe");
        assert!(!is_other_version(&elsewhere, &own), "another folder");
        assert!(!is_other_version(Path::new("versions/1.2.0/rigsapp-service.exe"), &own));
        let copied = root.join("rigsapp-service.exe");
        assert!(
            !is_other_version(&program("1.2.0"), &copied),
            "not installed by the setup"
        );
    }

    #[test]
    fn paths_ignore_case() {
        assert!(same(Path::new(r"C:\Apps\A.exe"), Path::new(r"c:\apps\a.EXE")));
        assert!(!same(Path::new(r"C:\Apps\A.exe"), Path::new(r"C:\Apps\B.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn forgets_only_the_keys_it_is_told_to() {
        use crate::registry::{TestKey, delete_user_key, read_user_string, write_user_dword, write_user_string};
        let below = TestKey::new("tray");
        let own = r"C:\Apps\rigsapp-service.exe";
        let icons = [
            ("1", own, Some(0x4000), 0),
            ("2", own, Some(1), 0),
            ("3", own, Some(0x4001), 1),
            ("4", r"C:\Apps\other.exe", Some(0x4000), 0),
            ("5", own, None, 0),
        ];
        let key = |name: &str| format!(r"{}\{name}", below.0);
        for (name, program, number, in_sight) in icons {
            write_user_string(&key(name), "ExecutablePath", program).unwrap();
            if let Some(number) = number {
                write_user_dword(&key(name), "UID", number).unwrap();
            }
            write_user_dword(&key(name), "IsPromoted", in_sight).unwrap();
        }
        let forgotten = forget_in(&below.0, |icon| {
            same(&icon.program, Path::new(own)) && icon.number >= 0x100 && !icon.in_sight
        });
        let left: Vec<&str> = icons
            .iter()
            .map(|icon| icon.0)
            .filter(|name| read_user_string(&key(name), "ExecutablePath").is_some())
            .collect();
        for name in &left {
            delete_user_key(&key(name)).unwrap();
        }
        assert_eq!((forgotten, left), (1, vec!["2", "3", "4", "5"]));
    }
}
