//! Copies of all the user's settings (`%APPDATA%\Rigsapp`), to go back to: one a week, one
//! before each update, one when they ask. Each is a plain folder of
//! `%LOCALAPPDATA%\Rigsapp\settings-copies`.
//!
//! The sounds of the soundboard are not copied: large, never changed once added.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::storage;

/// Copies kept of each kind Rigsapp makes by itself; those the user asked for are never deleted.
const KEPT: usize = 4;
const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);
/// A copy being made: never listed.
const UNFINISHED: &str = "unfinished-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Weekly,
    /// Before another version of Rigsapp takes over.
    Update,
    Asked,
    /// Before an older copy is put back.
    Restore,
}

impl Why {
    const ALL: [Self; 4] = [Self::Weekly, Self::Update, Self::Asked, Self::Restore];

    fn word(self) -> &'static str {
        match self {
            Self::Weekly => "weekly",
            Self::Update => "update",
            Self::Asked => "asked",
            Self::Restore => "restore",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    /// Its folder.
    pub name: String,
    pub why: Why,
    /// The version of Rigsapp whose settings these are.
    pub version: String,
    pub made: SystemTime,
}

pub struct Copies {
    settings: PathBuf,
    copies: PathBuf,
}

impl Copies {
    pub fn of_the_user() -> io::Result<Self> {
        let local = crate::user_folders::var("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))?;
        Ok(Self {
            settings: storage::folder()?,
            copies: local.join("Rigsapp").join("settings-copies"),
        })
    }

    /// The most recent first.
    pub fn list(&self) -> Vec<Copy> {
        let folders = fs::read_dir(&self.copies).into_iter().flatten().flatten();
        let mut copies: Vec<Copy> = folders
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| read_name(&entry.file_name().into_string().ok()?))
            .collect();
        copies.sort_by(|a, b| (b.made, &b.name).cmp(&(a.made, &a.name)));
        copies
    }

    /// Copies the settings `version` uses. `None`: there are none yet.
    pub fn make(&self, why: Why, version: &str) -> io::Result<Option<Copy>> {
        self.make_at(why, version, SystemTime::now())
    }

    fn make_at(&self, why: Why, version: &str, now: SystemTime) -> io::Result<Option<Copy>> {
        if !self.settings.is_dir() {
            return Ok(None);
        }
        fs::create_dir_all(&self.copies)?;
        let seconds = now.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let name = format!("{seconds}_{}_{version}", why.word());
        let folder = self.copies.join(&name);
        if folder.exists() {
            return Ok(read_name(&name));
        }
        // Whole, or not there.
        let unfinished = self.copies.join(format!("{UNFINISHED}{name}"));
        let copied = (|| {
            for file in files(&self.settings)? {
                let to = unfinished.join(&file);
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(self.settings.join(&file), to)?;
            }
            fs::create_dir_all(&unfinished)?;
            fs::rename(&unfinished, &folder)
        })();
        if let Err(error) = copied {
            let _ = fs::remove_dir_all(&unfinished);
            return Err(error);
        }
        self.forget_oldest();
        Ok(read_name(&name))
    }

    /// A copy a week, whatever else was copied meanwhile. `None`: not yet.
    pub fn make_weekly(&self, version: &str) -> io::Result<Option<Copy>> {
        let now = SystemTime::now();
        let recent = self.list().iter().any(|copy| {
            // A clock set back counts as recent: no copy at each start.
            copy.why == Why::Weekly && now.duration_since(copy.made).is_ok_and(|age| age < WEEK)
        });
        if recent {
            return Ok(None);
        }
        self.make_at(Why::Weekly, version, now)
    }

    /// Puts the copy `name` back, after a copy of what it replaces. No program of Rigsapp may be
    /// using the settings meanwhile.
    pub fn restore(&self, name: &str, version: &str) -> io::Result<()> {
        let from = read_name(name)
            .map(|copy| self.copies.join(copy.name))
            .filter(|folder| folder.is_dir())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "this copy is no longer there"))?;
        let wanted = files(&from)?;
        self.make(Why::Restore, version)?;
        for file in &wanted {
            storage::atomic(&self.settings.join(file), &fs::read(from.join(file))?)?;
        }
        for file in files(&self.settings)? {
            if !wanted.contains(&file) {
                fs::remove_file(self.settings.join(file))?;
            }
        }
        Ok(())
    }

    fn forget_oldest(&self) {
        let copies = self.list();
        for why in Why::ALL.into_iter().filter(|why| *why != Why::Asked) {
            for old in copies.iter().filter(|copy| copy.why == why).skip(KEPT) {
                let _ = fs::remove_dir_all(self.copies.join(&old.name));
            }
        }
    }
}

/// `1700000000_weekly_0.4.0`.
fn read_name(name: &str) -> Option<Copy> {
    let mut parts = name.splitn(3, '_');
    let (seconds, word, version) = (parts.next()?, parts.next()?, parts.next()?);
    let plain = version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
    let seconds: u64 = seconds.parse().ok()?;
    Some(Copy {
        name: name.to_owned(),
        why: Why::ALL.into_iter().find(|why| why.word() == word)?,
        version: plain.then(|| version.to_owned())?,
        made: SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))?,
    })
}

/// The files of `folder` and of the folders in it, from it; without the sounds, nor what a
/// write or a repair left behind.
fn files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(inner) = folders.pop() {
        for entry in fs::read_dir(folder.join(&inner))? {
            let entry = entry?;
            let path = inner.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() && path != Path::new("sounds") {
                folders.push(path);
            } else if kind.is_file() && !path.extension().is_some_and(|end| end == "tmp" || end == "broken") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bench {
        copies: Copies,
        folder: PathBuf,
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("rigsapp-copies-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            let copies = Copies {
                settings: folder.join("settings"),
                copies: folder.join("copies"),
            };
            Self { copies, folder }
        }

        fn write(&self, file: &str, text: &str) {
            let path = self.copies.settings.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, file: &str) -> Option<String> {
            fs::read_to_string(self.copies.settings.join(file)).ok()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn a_copy_put_back_undoes_everything_since_and_can_be_undone() {
        let bench = Bench::new("back");
        assert_eq!(bench.copies.make(Why::Asked, "0.4.0").unwrap(), None, "nothing yet");
        bench.write("audio/settings.toml", "volume = 1");
        bench.write("desk.json", "{}");
        bench.write("sounds/horn.wav", "wav");
        let copy = bench.copies.make(Why::Asked, "0.4.0").unwrap().unwrap();
        assert_eq!((copy.why, copy.version.as_str()), (Why::Asked, "0.4.0"));
        assert_eq!(bench.copies.list(), std::slice::from_ref(&copy));

        bench.write("audio/settings.toml", "volume = 2");
        bench.write("profiles/new.toml", "x");
        fs::remove_file(bench.copies.settings.join("desk.json")).unwrap();
        bench.copies.restore(&copy.name, "0.5.0").unwrap();
        assert_eq!(bench.read("audio/settings.toml").unwrap(), "volume = 1");
        assert_eq!(bench.read("desk.json").unwrap(), "{}");
        assert_eq!(bench.read("profiles/new.toml"), None);
        assert_eq!(bench.read("sounds/horn.wav").unwrap(), "wav");

        let before = bench.copies.list();
        let before = before.iter().find(|copy| copy.why == Why::Restore).unwrap();
        bench.copies.restore(&before.name, "0.5.0").unwrap();
        assert_eq!(bench.read("audio/settings.toml").unwrap(), "volume = 2");
        assert_eq!(bench.read("profiles/new.toml").unwrap(), "x");
        assert!(bench.copies.restore("../settings", "0.5.0").is_err());
    }

    #[test]
    fn a_few_automatic_copies_are_kept_all_the_users_own_and_one_is_made_a_week() {
        let bench = Bench::new("kept");
        bench.write("desk.json", "{}");
        let day = |day: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(24 * 3600 * day);
        for at in 1..=6 {
            bench.copies.make_at(Why::Asked, "0.4.0", day(at)).unwrap();
            bench.copies.make_at(Why::Update, "0.4.0", day(at)).unwrap();
        }
        bench.copies.make_at(Why::Weekly, "0.4.0", day(1)).unwrap();
        let list = bench.copies.list();
        assert_eq!(list.iter().filter(|copy| copy.why == Why::Update).count(), KEPT);
        assert_eq!(list.iter().filter(|copy| copy.why == Why::Asked).count(), 6);
        assert_eq!(list[0].made, day(6));
        assert!(bench.copies.make_weekly("0.4.0").unwrap().is_some());
        assert_eq!(bench.copies.make_weekly("0.4.0").unwrap(), None);
    }
}
