//! Update channel. No telemetry or unverified downloads; nothing is contacted before the user
//! asks, or turns the daily check on. The only redirects followed are GitHub's own, from a
//! release to its files. Automatic checks stage a verified installer. Replacing the running
//! application still requires an explicit confirmation because it carries live voice.
use crate::{
    Result, ensure,
    package::{self, MAX_PACKAGE, Package, Stamp},
};
use rigsapp_core::{
    catalog::{self, Catalog},
    distribution::{self, UpdateSettings, UpdateStatus, VERSION},
    storage,
    trusted::{self, MAX_DOCUMENT, Purpose},
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

pub const LATEST: &str = "update.json";
pub const MODELS: &str = "models.json";
/// What the versions before 0.1.2 ask for. They accept only what is signed, so every release
/// carries the files of the last signed one, which brings them to a version that reads the others.
pub const SIGNED_LATEST: &str = "latest.json";
pub const SIGNED_MODELS: &str = "catalog.json";

/// The source answers, but has nothing for this PC: no version is out yet, or its page is not
/// public. Not a failure of the connection: said differently.
#[derive(Debug)]
pub struct NothingPublished;
impl std::fmt::Display for NothingPublished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("nothing is published there yet")
    }
}
impl std::error::Error for NothingPublished {}
/// What `rigsapp-setup.exe --check` then ends with.
pub const NOTHING_PUBLISHED: u8 = 2;

/// The first file asked for: GitHub answers "not found" for a private repository too.
fn latest(root: &Url) -> Result<Channel> {
    match download(root, LATEST, MAX_DOCUMENT) {
        Ok(bytes) => Channel::parse(&bytes),
        Err(error) if matches!(error.downcast_ref(), Some(ureq::Error::StatusCode(404))) => {
            Err(NothingPublished.into())
        }
        Err(error) => Err(error),
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    pub version: String,
    pub package: Stamp,
    pub catalog_revision: u32,
    pub catalog: Stamp,
}

impl Channel {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let channel: Self = trusted::open(bytes, Purpose::Channel)?;
        distribution::version(&channel.version)?;
        ensure(
            channel.package.valid(MAX_PACKAGE) && channel.catalog_revision > 0 && channel.catalog.valid(MAX_DOCUMENT),
            "invalid release metadata",
        )?;
        Ok(channel)
    }
    pub fn check_package(&self, bytes: &[u8]) -> Result<()> {
        self.package.check(bytes)?;
        let pkg = Package::read(bytes)?;
        ensure(pkg.version() == self.version, "channel and package versions differ")?;
        pkg.inspect()
    }
    pub fn check_catalog(&self, bytes: &[u8]) -> Result<()> {
        self.catalog.check(bytes)?;
        ensure(
            Catalog::published(bytes)?.revision == self.catalog_revision,
            "catalog revision mismatch",
        )
    }
}

fn base(server: &str) -> Result<Url> {
    Ok(UpdateSettings::base(server)?)
}

const GITHUB: &str = "github.com";
/// The latest release, then its tag, then the file's own server: two redirects today.
const MAX_REDIRECTS: usize = 4;

/// Where a redirect may lead: from a source on GitHub, only to GitHub and its file servers;
/// from any other source, nowhere.
fn redirect(root: &Url, from: &Url, location: &str) -> Result<Url> {
    let next = from.join(location)?;
    let host = next.host_str().unwrap_or_default();
    ensure(
        root.host_str() == Some(GITHUB)
            && next.scheme() == "https"
            && next.port().is_none()
            && next.username().is_empty()
            && next.password().is_none()
            && (host == GITHUB || host.ends_with(".githubusercontent.com")),
        "unexpected redirect",
    )?;
    Ok(next)
}

fn download(root: &Url, name: &str, max: usize) -> Result<Vec<u8>> {
    let mut url = root.join(name)?;
    ensure(
        root.origin() == url.origin() && !name.contains(['/', ':', '\\']),
        "unexpected download location",
    )?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .https_only(true)
        .max_redirects(0)
        .user_agent("Rigsapp-Updater")
        .timeout_global(Some(Duration::from_secs(if max > MAX_DOCUMENT { 900 } else { 20 })))
        .build()
        .into();
    let mut response = agent.get(url.as_str()).call()?;
    for _ in 0..MAX_REDIRECTS {
        if !response.status().is_redirection() {
            break;
        }
        let location = response.headers().get("location").ok_or("redirect without address")?;
        url = redirect(root, &url, location.to_str()?)?;
        response = agent.get(url.as_str()).call()?;
    }
    ensure(response.status().as_u16() == 200, "unexpected response status")?;
    let body = response.body_mut().with_config().limit(max as u64).read_to_vec()?;
    ensure(!body.is_empty() && body.len() <= max, "invalid response length")?;
    Ok(body)
}

fn fetch(server: &str) -> Result<UpdateStatus> {
    let root = base(server)?;
    let dir = distribution::updates()?;
    let channel = latest(&root)?;
    let mut status = UpdateStatus::for_server(server);
    let current = catalog::current().unwrap_or_else(|_| Catalog::builtin());
    status.catalog = current.revision;
    if channel.catalog_revision > current.revision {
        let bytes = download(&root, MODELS, channel.catalog.size as usize)?;
        channel.check_catalog(&bytes)?;
        status.catalog = catalog::install(&bytes)?;
    }
    if distribution::version(&channel.version)? > distribution::version(VERSION)? {
        let name = package::filename(&channel.version)?;
        let path = dir.join(name.as_str());
        if !trusted::read_bounded(&path, MAX_PACKAGE).is_ok_and(|bytes| channel.check_package(&bytes).is_ok()) {
            let bytes = download(&root, &name, channel.package.size as usize)?;
            channel.check_package(&bytes)?;
            storage::atomic(&path, &bytes)?;
        }
        status.ready = Some(channel.version);
    }
    Ok(status)
}

pub fn check(automatic: bool) -> Result<()> {
    let settings = UpdateSettings::load()?;
    if automatic && (!settings.automatic || settings.server.is_empty()) {
        return Ok(());
    }
    #[cfg(windows)]
    let _guard =
        rigsapp_core::single_instance::acquire(r"Local\Rigsapp.Channel")?.ok_or("already checking for updates")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let mut status = UpdateStatus::load().unwrap_or_else(|_| UpdateStatus::for_server(&settings.server));
    if automatic && !status.due(now) {
        return Ok(());
    }
    match fetch(&settings.server) {
        Ok(mut latest) => {
            latest.last_check = now;
            latest.save()?;
            Ok(())
        }
        Err(e) => {
            status.channel = UpdateStatus::for_server(&settings.server).channel;
            status.last_check = now;
            status.failed = !e.is::<NothingPublished>();
            status.save()?;
            Err(e)
        }
    }
}

/// Once a version is installed, its cached installer is of no more use. Only the names Rigsapp
/// gives them, up to that version.
pub fn forget_installers(installed: &str) -> Result<()> {
    let installed = distribution::version(installed)?;
    for entry in std::fs::read_dir(distribution::updates()?)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .and_then(package::file_version)
            .is_some_and(|v| v <= installed)
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Never launch a file just because the local status says there is an update.
/// The running, trusted stub reads and stages the verified contents itself.
pub fn pending() -> Result<Vec<u8>> {
    let version = UpdateStatus::load()?.ready.ok_or("no cached update")?;
    ensure(
        distribution::version(&version)? > distribution::version(VERSION)?,
        "obsolete package",
    )?;
    let bytes = trusted::read_bounded(
        &distribution::updates()?.join(package::filename(&version)?),
        MAX_PACKAGE,
    )?;
    let pkg = Package::read(&bytes)?;
    ensure(pkg.version() == version, "unexpected package")?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_github_may_redirect_and_only_to_its_own_servers() {
        let github = base("https://github.com/owner/project/releases/latest/download").unwrap();
        let from = github.join(LATEST).unwrap();
        let tagged = redirect(&github, &from, "/owner/project/releases/download/v1.0.0/latest.json").unwrap();
        assert_eq!(
            tagged.as_str(),
            "https://github.com/owner/project/releases/download/v1.0.0/latest.json"
        );
        assert!(redirect(&github, &tagged, "https://release-assets.githubusercontent.com/a?sig=b").is_ok());
        for refused in [
            "http://github.com/a",
            "https://example.org/a",
            "https://githubusercontent.com.example.org/a",
            "https://evilgithubusercontent.com/a",
            "https://github.com:8443/a",
            "https://name:secret@github.com/a",
            "file:///tmp/a",
        ] {
            assert!(redirect(&github, &tagged, refused).is_err(), "{refused}");
        }
        let other = base("https://example.org/windows").unwrap();
        assert!(redirect(&other, &other, "https://example.org/elsewhere").is_err());
        assert!(redirect(&other, &other, "https://github.com/a").is_err());
    }

    #[test]
    fn updates_are_opt_in_and_require_an_https_directory() {
        assert!(!UpdateSettings::default().automatic);
        for s in [
            "",
            "http://host",
            "file:///tmp/file",
            "https://name:secret@host",
            "https://a.example/abc?x=y",
            "https://a.example/path#x",
            "https://host/\\folder",
            "https://host/abc def",
        ] {
            assert!(base(s).is_err(), "{s}");
        }
        assert_eq!(
            base("https://example.org/windows")
                .unwrap()
                .join(LATEST)
                .unwrap()
                .as_str(),
            "https://example.org/windows/update.json"
        );
        assert!(Channel::parse(br#"{"version":"9.9.9"}"#).is_err());
    }

    #[test]
    fn an_update_without_signature_is_checked_against_its_hashes() {
        let stamp = Stamp::from_bytes(b"setup");
        let release = Channel {
            version: "9.9.9".into(),
            package: stamp.clone(),
            catalog_revision: 1,
            catalog: stamp,
        };
        let bytes = trusted::seal(Purpose::Channel, &release, None).unwrap();
        let read = Channel::parse(&bytes).unwrap();
        assert_eq!(read.version, "9.9.9");
        assert!(read.package.check(b"setup").is_ok());
        assert!(read.check_package(b"other").is_err());
        assert!(read.check_catalog(b"other").is_err());
    }
}
