//! Paths and data common to the GUI and the per-user installer. Never resolve
//! filesystem paths supplied by a remote manifest: use canonical versions only.
use crate::storage;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MAINTENANCE: &str = "rigsapp-setup.exe";
pub const SERVICE: &str = "rigsapp-service.exe";
pub const GUI: &str = "Rigsapp.exe";
pub const CLI: &str = "rigsapp-cli.exe";
pub const PAD: &str = "rigsapp-pad.exe";

/// Where Rigsapp's own releases are: the files of the latest release on GitHub. Updates come from
/// there and nowhere else, which is why they are trusted. `scripts/publish.ps1` reads it too.
pub const RELEASES: &str = include_str!("releases.url");

/// Where they were before: this address may be in the settings of whoever tried a version of
/// then. When [`RELEASES`] changes, its old value joins them.
const FORMER_RELEASES: [&str; 1] = ["https://github.com/LED-N/Rigsapp-releases/releases/latest/download"];

pub fn version(name: &str) -> Result<semver::Version, String> {
    if name.len() > 32 || !name.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return Err("only stable versions are supported".into());
    }
    let v = semver::Version::parse(name).map_err(|e| e.to_string())?;
    if v.to_string() != name {
        return Err("invalid version".into());
    }
    Ok(v)
}

/// A version as people read it: "beta 0.1" for 0.1.0, "beta 0.1.2", then "1.0.0" and later as
/// they are. Files, folders, comparisons and logs keep the number.
pub fn label(name: &str) -> String {
    match version(name) {
        Ok(v) if v.major == 0 => {
            let beta = crate::language::pick("beta", "bêta");
            if v.patch == 0 {
                format!("{beta} 0.{}", v.minor)
            } else {
                format!("{beta} {name}")
            }
        }
        _ => name.to_owned(),
    }
}

fn local() -> io::Result<PathBuf> {
    crate::user_folders::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("missing LocalAppData"))
}
/// Where this account's Rigsapp is, or where a first installation proposes to put it.
pub fn root() -> io::Result<PathBuf> {
    let usual = local()?.join("Programs").join("Rigsapp");
    #[cfg(windows)]
    if let Some(root) = registered(LOCATION)
        .as_deref()
        .and_then(|folder| root_of(Path::new(folder)))
    {
        return Ok(root);
    }
    Ok(usual)
}

/// This account's entry in Windows' list of installed programs, written by the setup.
pub const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rigsapp.User";
pub const LOCATION: &str = "InstallLocation";
/// Set when the user asked for a shortcut on the desktop.
pub const DESKTOP: &str = "DesktopShortcut";

#[cfg(windows)]
pub fn registered(value: &str) -> Option<String> {
    crate::registry::read_user_string(UNINSTALL, value)
}

/// The folder chosen at the first installation, from the one of the version in use
/// (`<root>\versions\<version>`), if it still holds an installation.
#[cfg_attr(not(windows), allow(dead_code))]
fn root_of(active: &Path) -> Option<PathBuf> {
    let versions = active.parent()?;
    let root = versions.parent()?;
    let ours = active.is_absolute()
        && version(active.file_name()?.to_str()?).is_ok()
        && versions.file_name()? == "versions"
        && Installation::path(root).is_file();
    ours.then(|| root.to_owned())
}
pub fn updates() -> io::Result<PathBuf> {
    Ok(local()?.join("Rigsapp").join("updates"))
}
pub fn directory(root: &Path, release: &str) -> io::Result<PathBuf> {
    version(release).map_err(io::Error::other)?;
    Ok(root.join("versions").join(release))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installation {
    pub current: String,
    pub previous: Option<String>,
}

impl Installation {
    pub fn path(root: &Path) -> PathBuf {
        root.join("installation.json")
    }
    pub fn load(root: &Path) -> io::Result<Option<Self>> {
        let path = Self::path(root);
        if !path.try_exists()? {
            return Ok(None);
        }
        let state: Self = storage::load(&path, 4096)?;
        for v in std::iter::once(&state.current).chain(state.previous.iter()) {
            version(v).map_err(io::Error::other)?;
        }
        Ok(Some(state))
    }
    pub fn save(&self, root: &Path) -> io::Result<()> {
        storage::save(&Self::path(root), self)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateSettings {
    /// [`RELEASES`]. Empty: offline, by the user's choice.
    pub server: String,
    pub automatic: bool,
}
impl UpdateSettings {
    /// Before the user chose anything: the address is known, and only their click (or the daily
    /// check, once they turn it on) contacts it.
    pub fn official() -> Self {
        Self {
            server: RELEASES.trim().to_owned(),
            automatic: false,
        }
    }

    pub fn load() -> io::Result<Self> {
        Self::load_from(&updates()?.join("source.json"))
    }

    fn load_from(path: &Path) -> io::Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::official());
        }
        let mut settings: Self = storage::load(path, 4096)?;
        settings.validate()?;
        let official = Self::official().server;
        let server = settings.server.trim_end_matches('/');
        if !server.is_empty() && server != official {
            // Versions before 0.1.2 let the user give another address. Accepting to be told every
            // day from there was not accepting it from here.
            settings.automatic &= FORMER_RELEASES.contains(&server);
            settings.server = official;
        }
        Ok(settings)
    }

    /// The editor and download worker must accept exactly the same base URL.
    pub fn base(server: &str) -> io::Result<url::Url> {
        let invalid = || io::Error::other("expected HTTPS directory");
        let authority = server.strip_prefix("https://").ok_or_else(invalid)?;
        if authority.is_empty()
            || authority.starts_with('/')
            || server.len() > 512
            || server
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || "@?#\\".contains(c))
        {
            return Err(invalid());
        }
        let url = url::Url::parse(&format!("{}/", server.trim_end_matches('/'))).map_err(|_| invalid())?;
        if !url.has_host()
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.cannot_be_a_base()
        {
            return Err(invalid());
        }
        Ok(url)
    }

    fn validate(&self) -> io::Result<()> {
        if self.server.is_empty() {
            if self.automatic {
                return Err(io::Error::other("no update server"));
            }
        } else {
            Self::base(&self.server)?;
        }
        Ok(())
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&updates()?.join("source.json"))
    }

    /// What Rigsapp does on its own is not written: a later version may know another address.
    fn save_to(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        if *self != Self::official() {
            return storage::save(path, self);
        }
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateStatus {
    /// Bind cached availability and the daily cooldown to the checked source.
    #[serde(default)]
    pub channel: String,
    pub last_check: u64,
    pub ready: Option<String>,
    pub failed: bool,
    pub catalog: u32,
}
impl UpdateStatus {
    pub fn for_server(server: &str) -> Self {
        Self {
            channel: crate::trusted::digest(server.trim_end_matches('/').as_bytes()),
            ..Self::default()
        }
    }

    fn scoped(self, server: &str) -> Self {
        let expected = Self::for_server(server);
        if server.is_empty() || self.channel != expected.channel {
            return expected;
        }
        self
    }

    pub fn due(&self, now: u64) -> bool {
        self.last_check == 0 || self.last_check > now || now - self.last_check >= 24 * 3600
    }

    pub fn load() -> io::Result<Self> {
        let path = updates()?.join("status.json");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let status: Self = storage::load(&path, 4096)?;
        if let Some(name) = &status.ready {
            version(name).map_err(io::Error::other)?;
        }
        Ok(status.scoped(&UpdateSettings::load()?.server))
    }
    pub fn save(&self) -> io::Result<()> {
        storage::save(&updates()?.join("status.json"), self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_is_due_once_per_day_and_recovers_after_a_clock_correction() {
        assert!(UpdateStatus::default().due(5));
        let status = UpdateStatus {
            last_check: 120,
            ..UpdateStatus::default()
        };
        assert!(!status.due(120));
        assert!(!status.due(120 + 86_399));
        assert!(status.due(120 + 86_400));
        assert!(status.due(0));
    }

    #[test]
    fn changing_the_source_clears_the_offer_and_the_daily_cooldown() {
        let url = "https://example.org/stable";
        let status = UpdateStatus {
            ready: Some("1.2.3".into()),
            last_check: 999,
            ..UpdateStatus::for_server(url)
        };
        assert!(status.clone().scoped(&format!("{url}/")).ready.is_some());
        let next = status.clone().scoped("https://example.org/preview");
        assert!(next.ready.is_none() && next.due(1000));
        assert!(status.scoped("").ready.is_none());
        for malformed in [
            "https://",
            "https:///site",
            "https://:443",
            "https://bad:port",
            "https://a@b",
            "https://x#",
        ] {
            assert!(UpdateSettings::base(malformed).is_err());
        }
        assert!(
            UpdateSettings {
                automatic: true,
                server: String::new()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn the_official_releases_are_a_valid_source_that_waits_for_the_user() {
        let official = UpdateSettings::official();
        assert!(official.validate().is_ok());
        assert!(!official.automatic);
        assert_eq!(
            UpdateSettings::base(&official.server).unwrap().host_str(),
            Some("github.com")
        );
    }

    #[test]
    fn only_what_the_user_chose_is_kept_and_a_former_address_is_the_official_one() {
        let folder = std::env::temp_dir().join(format!("rigsapp-source-{}", std::process::id()));
        let path = folder.join("source.json");
        let official = UpdateSettings::official();
        let chosen = |server: &str, automatic| UpdateSettings {
            server: server.into(),
            automatic,
        };
        official.save_to(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(UpdateSettings::load_from(&path).unwrap(), official);
        for former in FORMER_RELEASES {
            assert_ne!(former, official.server);
            for (server, automatic) in [(former.to_owned(), false), (format!("{former}/"), true)] {
                storage::save(&path, &chosen(&server, automatic)).unwrap();
                let read = UpdateSettings::load_from(&path).unwrap();
                assert_eq!(read, chosen(&official.server, automatic));
            }
        }
        for kept in [chosen(&official.server, true), chosen("", false)] {
            kept.save_to(&path).unwrap();
            assert_eq!(UpdateSettings::load_from(&path).unwrap(), kept);
        }
        // From nowhere else.
        for automatic in [true, false] {
            storage::save(&path, &chosen("https://example.org/rigsapp", automatic)).unwrap();
            assert_eq!(UpdateSettings::load_from(&path).unwrap(), official);
        }
        // Back to what Rigsapp does on its own: the file goes.
        official.save_to(&path).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_chosen_folder_is_found_again_from_the_version_in_use() {
        let base = std::env::temp_dir().join(format!("rigsapp-root-{}", std::process::id()));
        let active = base.join("versions").join("1.2.0");
        std::fs::create_dir_all(&active).unwrap();
        assert_eq!(root_of(&active), None);
        std::fs::write(Installation::path(&base), "{}").unwrap();
        assert_eq!(root_of(&active), Some(base.clone()));
        assert_eq!(root_of(&base.join("other").join("1.2.0")), None);
        assert_eq!(root_of(&base.join("versions").join("mine")), None);
        assert_eq!(root_of(Path::new("versions/1.2.0")), None);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_version_before_the_first_stable_one_reads_as_a_beta() {
        let beta = crate::language::pick("beta", "bêta");
        assert_eq!(label("0.1.0"), format!("{beta} 0.1"));
        assert_eq!(label("0.1.2"), format!("{beta} 0.1.2"));
        assert_eq!(label("0.10.0"), format!("{beta} 0.10"));
        for as_is in ["1.0.0", "1.2.3", "", "mine"] {
            assert_eq!(label(as_is), as_is);
        }
    }

    #[test]
    fn only_stable_versions_can_be_directories() {
        assert_eq!(version(VERSION).unwrap().to_string(), VERSION);
        for bad in [
            "..",
            "1",
            "1.2.3-beta",
            "1.2.3+custom",
            "1.2.3:bad",
            "2.1.0/..",
            "0.1.4\\abc",
            "01.4.0",
            "1.2.4.",
        ] {
            assert!(directory(Path::new("root"), bad).is_err());
        }
    }
}
