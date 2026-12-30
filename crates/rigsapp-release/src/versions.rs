//! The versions beside each other in Rigsapp's folder (`<root>\versions\<version>`): which one
//! may take the place of which, and which ones go. A downloaded setup replaces what it finds;
//! only a release can be returned to.
use crate::{
    Result, ensure,
    package::{self, Origin},
};
use rigsapp_core::distribution::{self, Installation};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The numbers of the copies handed out before the first release, each signed with a key thrown
/// away since. They are older than every release, whatever their number says.
const TRIALS: [&str; 2] = ["0.2.0", "0.3.0"];

/// Whether a trial had this number. Their signature tells them from a release. No release takes these
/// numbers all the same: the setup of 0.1.1 would take it for a trial.
pub fn is_trial(version: &str) -> bool {
    TRIALS.contains(&version)
}

/// A release, all its files as published.
pub fn installed(root: &Path, version: &str) -> Result<PathBuf> {
    package::plain_dir(root)?;
    package::plain_dir(&root.join("versions"))?;
    let path = distribution::directory(root, version)?;
    ensure(
        package::verify_directory(&path)? == version,
        "installed version is inconsistent",
    )?;
    Ok(path)
}

pub fn plan(current: Option<&Installation>, target: &str, rollback: bool) -> Result<Installation> {
    let new = distribution::version(target)?;
    if rollback {
        ensure(
            current.and_then(|c| c.previous.as_deref()) == Some(target),
            "no previous release",
        )?;
    } else if let Some(old) = current {
        ensure(
            new >= distribution::version(&old.current)?,
            "use rollback to return to the last release",
        )?;
        if old.current == target {
            return Ok(old.clone());
        }
    }
    Ok(Installation {
        current: target.into(),
        previous: current.map(|c| c.current.clone()),
    })
}

/// What the setup of `target`, opened by the user, makes of the installation `old`. `None`: it
/// must not take its place, a newer version being there.
///
/// A trial, or a release with a damaged file, is replaced without a way back to it: nothing of it
/// is trusted, nor ever started again once the new version runs.
pub fn replace(root: &Path, old: &Installation, target: &str) -> Option<Installation> {
    if installed(root, &old.current).is_ok() {
        return plan(Some(old), target, false).ok();
    }
    let folder = distribution::directory(root, &old.current).ok()?;
    let origin = package::origin(&folder).ok()?;
    let trial = origin == Origin::Unknown && is_trial(&old.current);
    if old.current == target {
        // Its folder has the name the new files need.
        return (origin != Origin::Unknown).then(|| old.clone());
    }
    (trial || plan(Some(old), target, false).is_ok()).then(|| Installation {
        current: target.into(),
        previous: None,
    })
}

/// Removes the versions neither in use nor kept to go back to: the files of a release and
/// nothing else in their folders, trials included.
pub fn forget(root: &Path, state: &Installation) -> Result<()> {
    let versions = root.join("versions");
    package::plain_dir(&versions)?;
    for entry in fs::read_dir(&versions)? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else { continue };
        let path = versions.join(name);
        if superseded(name, state)
            && (installed(root, name).is_ok() || package::origin(&path).is_ok_and(|origin| origin == Origin::Unknown))
        {
            // One still in use does not keep the others.
            let _ = package::remove_files(&path);
        }
    }
    Ok(())
}

fn superseded(name: &str, state: &Installation) -> bool {
    distribution::version(name).is_ok() && name != state.current && state.previous.as_deref() != Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::RECEIPT;
    use rigsapp_core::distribution::GUI;

    fn state(current: &str) -> Installation {
        Installation {
            current: current.into(),
            previous: None,
        }
    }

    /// A folder of Rigsapp with `versions`, whose signature no publisher made.
    struct Folder(PathBuf);
    impl Folder {
        fn new(tag: &str, versions: &[&str]) -> Self {
            let root = std::env::temp_dir().join(format!("rigsapp-versions-{tag}-{}", std::process::id()));
            for version in versions {
                let folder = root.join("versions").join(version);
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join(RECEIPT), b"{}").unwrap();
                fs::write(folder.join(GUI), b"MZ").unwrap();
            }
            Self(root)
        }
        fn has(&self, version: &str) -> bool {
            self.0.join("versions").join(version).exists()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_trial_is_replaced_whatever_its_number_and_never_returned_to() {
        let there = Folder::new("trial", &["0.1.0", "0.2.0", "0.3.0", "0.4.0"]);
        for trial in TRIALS {
            let next = replace(&there.0, &state(trial), "0.1.1").unwrap();
            assert_eq!((next.current.as_str(), next.previous), ("0.1.1", None));
        }
        // Older by its number, but nothing says who made it: no way back either.
        assert_eq!(replace(&there.0, &state("0.1.0"), "0.1.1").unwrap().previous, None);
        // A higher number that is no trial may be a release of later.
        assert!(replace(&there.0, &state("0.4.0"), "0.1.1").is_none());
        // Same folder as the one to write.
        assert!(replace(&there.0, &state("0.3.0"), "0.3.0").is_none());
    }

    #[test]
    fn missing_files_never_turn_a_newer_release_into_a_trial() {
        let nowhere = Folder::new("nowhere", &[]);
        for newer in ["0.3.0", "0.2.0", "1.0.0"] {
            assert!(replace(&nowhere.0, &state(newer), "0.1.1").is_none(), "{newer}");
        }
        assert!(replace(&nowhere.0, &state("0.1.0"), "0.1.1").is_some());
        assert_eq!(replace(&nowhere.0, &state("0.1.1"), "0.1.1").unwrap().current, "0.1.1");
    }

    #[test]
    fn a_replaced_trial_goes_without_what_the_user_put_there() {
        let there = Folder::new("forget", &["0.1.1", "0.2.0", "0.3.0"]);
        let own = there.0.join("versions").join("0.2.0").join("notes.txt");
        fs::write(&own, b"mine").unwrap();
        fs::create_dir(there.0.join("versions").join("mine")).unwrap();
        forget(&there.0, &state("0.1.1")).unwrap();
        assert!(there.has("0.1.1") && there.has("mine") && !there.has("0.3.0"));
        assert_eq!(fs::read(&own).unwrap(), b"mine");
        assert!(!own.with_file_name(GUI).exists());
    }

    #[test]
    fn an_update_keeps_the_version_in_use_and_the_one_before() {
        let state = Installation {
            current: "0.4.0".into(),
            previous: Some("0.3.0".into()),
        };
        assert!(superseded("0.2.0", &state));
        for kept in ["0.4.0", "0.3.0", ".stage-0.5.0-12", "notes"] {
            assert!(!superseded(kept, &state), "{kept}");
        }
    }

    #[test]
    fn only_a_known_rollback_can_downgrade_and_reinstall_preserves_history() {
        let one = plan(None, "0.2.0", false).unwrap();
        let two = plan(Some(&one), "0.3.0", false).unwrap();
        assert_eq!(two.previous.as_deref(), Some("0.2.0"));
        let again = plan(Some(&two), "0.3.0", false).unwrap();
        assert_eq!(again.previous, two.previous);
        assert!(plan(Some(&two), "0.2.0", false).is_err());
        assert!(plan(Some(&two), "0.1.0", true).is_err());
        assert_eq!(
            plan(Some(&two), "0.2.0", true).unwrap().previous.as_deref(),
            Some("0.3.0")
        );
    }
}
