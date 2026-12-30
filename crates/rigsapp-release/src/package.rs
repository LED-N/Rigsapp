//! Single Windows executable: setup stub + zlib members + JSON manifest + length + marker.
//! No archive filenames, paths, scripts or executable arguments come from the network.
use crate::{Result, ensure};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use rigsapp_core::{
    distribution::{self, CLI, GUI, MAINTENANCE, PAD, SERVICE, VERSION},
    storage,
    trusted::{self, MAX_DOCUMENT, Purpose, Sign},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MARKER: &[u8] = b"RIGSAPP.WIN64.V1";
pub const MAX_PACKAGE: usize = 160 * 1024 * 1024;
const MAX_MEMBER: usize = 80 * 1024 * 1024;
const MAX_TOTAL: usize = 240 * 1024 * 1024;
pub const FILES: [&str; 6] = [GUI, SERVICE, CLI, PAD, "NOTICES.txt", "Guide.md"];
pub const RECEIPT: &str = "release.json";

pub fn filename(version: &str) -> Result<String> {
    distribution::version(version)?;
    Ok(format!("Rigsapp-{version}-windows-x64.exe"))
}

/// The version in a name made by [`filename`].
pub fn file_version(name: &str) -> Option<semver::Version> {
    let version = name.strip_prefix("Rigsapp-")?.strip_suffix("-windows-x64.exe")?;
    distribution::version(version).ok()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    pub size: u64,
    pub sha256: String,
}
impl Stamp {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            size: bytes.len() as u64,
            sha256: trusted::digest(bytes),
        }
    }
    pub fn valid(&self, max: usize) -> bool {
        self.size > 0
            && self.size <= max as u64
            && self.sha256.len() == 64
            && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    }
    pub fn check(&self, bytes: &[u8]) -> Result<()> {
        ensure(
            self.size == bytes.len() as u64 && self.sha256 == trusted::digest(bytes),
            "file failed integrity check",
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    unpacked: Stamp,
    packed: Stamp,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    version: String,
    architecture: String,
    stub: Stamp,
    files: [Member; FILES.len()],
}
impl Recipe {
    fn validate(&self) -> Result<()> {
        distribution::version(&self.version)?;
        ensure(
            self.architecture == "windows-x64" && self.stub.valid(MAX_MEMBER),
            "wrong platform",
        )?;
        let mut total = self.stub.size;
        for f in &self.files {
            ensure(
                f.unpacked.valid(MAX_MEMBER) && f.packed.valid(MAX_PACKAGE),
                "invalid file size",
            )?;
            total += f.unpacked.size;
        }
        ensure(total <= MAX_TOTAL as u64, "unpacked release too large")
    }
    fn read(bytes: &[u8]) -> Result<Self> {
        let recipe: Self = trusted::open(bytes, Purpose::Setup)?;
        recipe.validate()?;
        Ok(recipe)
    }
}

/// Used only by the publisher. A clean input directory supplies precisely the listed files.
pub fn build(input: &Path, sign: Sign<'_>) -> Result<Vec<u8>> {
    let mut blob = trusted::read_bounded(&input.join(MAINTENANCE), MAX_MEMBER)?;
    ensure(
        blob.starts_with(b"MZ") && !blob.ends_with(MARKER),
        "expected the setup stub",
    )?;
    let stub = Stamp::from_bytes(&blob);
    let mut members = Vec::new();
    for file in FILES {
        let bytes = trusted::read_bounded(&input.join(file), MAX_MEMBER)?;
        ensure(
            !file.ends_with(".exe") || bytes.starts_with(b"MZ"),
            "invalid executable",
        )?;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&bytes)?;
        let packed = encoder.finish()?;
        members.push(Member {
            unpacked: Stamp::from_bytes(&bytes),
            packed: Stamp::from_bytes(&packed),
        });
        blob.extend_from_slice(&packed);
    }
    let recipe = Recipe {
        version: VERSION.into(),
        architecture: "windows-x64".into(),
        stub,
        files: members.try_into().map_err(|_| "incomplete release")?,
    };
    recipe.validate()?;
    let document = trusted::seal(Purpose::Setup, &recipe, sign)?;
    blob.extend_from_slice(&document);
    blob.extend_from_slice(&(document.len() as u32).to_le_bytes());
    blob.extend_from_slice(MARKER);
    ensure(blob.len() <= MAX_PACKAGE, "package too large")?;
    Ok(blob)
}

pub struct Package<'a> {
    blob: &'a [u8],
    receipt: &'a [u8],
    recipe: Recipe,
}
fn split(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    ensure(
        bytes.len() <= MAX_PACKAGE && bytes.len() > MARKER.len() + 4 && bytes.ends_with(MARKER),
        "not a Rigsapp package",
    )?;
    let len_at = bytes.len() - MARKER.len() - 4;
    let length = u32::from_le_bytes(bytes[len_at..len_at + 4].try_into()?) as usize;
    ensure(
        length > 0 && length <= MAX_DOCUMENT && length < len_at,
        "invalid footer",
    )?;
    Ok(bytes[..len_at].split_at(len_at - length))
}

impl<'a> Package<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self> {
        let (blob, receipt) = split(bytes)?;
        let recipe = Recipe::read(receipt)?;
        let stub = blob.get(..recipe.stub.size as usize).ok_or("truncated stub")?;
        recipe.stub.check(stub)?;
        let mut offset = stub.len();
        for file in &recipe.files {
            let end = offset + file.packed.size as usize;
            file.packed.check(blob.get(offset..end).ok_or("truncated file")?)?;
            offset = end;
        }
        ensure(offset == blob.len(), "trailing package data")?;
        Ok(Self { blob, receipt, recipe })
    }

    /// Whether the versions before 0.1.2 accept it.
    pub fn is_signed(&self) -> bool {
        trusted::is_signed(self.receipt)
    }

    pub fn version(&self) -> &str {
        &self.recipe.version
    }

    /// Verify every expanded member too. No writes in inspection mode.
    fn extract(&self, folder: Option<&Path>) -> Result<()> {
        let mut offset = self.recipe.stub.size as usize;
        if let Some(dir) = folder {
            restore_absent(&dir.join(MAINTENANCE), &self.blob[..offset], &self.recipe.stub)?;
        }
        for (name, file) in FILES.into_iter().zip(&self.recipe.files) {
            let next = offset + file.packed.size as usize;
            let decoder = ZlibDecoder::new(&self.blob[offset..next]);
            let mut plain = Vec::with_capacity(file.unpacked.size as usize);
            decoder.take(file.unpacked.size + 1).read_to_end(&mut plain)?;
            file.unpacked.check(&plain)?;
            if let Some(dir) = folder {
                restore_absent(&dir.join(name), &plain, &file.unpacked)?;
            }
            offset = next;
        }
        if let Some(dir) = folder {
            restore_absent(&dir.join(RECEIPT), self.receipt, &Stamp::from_bytes(self.receipt))?;
        }
        Ok(())
    }
    /// The window of the version to install (`setup/window.rs`), written alone in `folder`.
    pub fn window(&self, folder: &Path) -> Result<PathBuf> {
        let mut offset = self.recipe.stub.size as usize;
        for (name, file) in FILES.into_iter().zip(&self.recipe.files) {
            let next = offset + file.packed.size as usize;
            if name == GUI {
                let mut plain = Vec::with_capacity(file.unpacked.size as usize);
                ZlibDecoder::new(&self.blob[offset..next])
                    .take(file.unpacked.size + 1)
                    .read_to_end(&mut plain)?;
                let path = folder.join(name);
                restore_absent(&path, &plain, &file.unpacked)?;
                return Ok(path);
            }
            offset = next;
        }
        Err("no window in this package".into())
    }
    pub fn inspect(&self) -> Result<()> {
        self.extract(None)
    }

    /// Never change a live installation in place. Publish a complete, verified
    /// directory on the same volume; a failed write leaves the active version intact.
    pub fn stage(&self, root: &Path) -> Result<PathBuf> {
        let final_dir = distribution::directory(root, self.version())?;
        let parent = final_dir.parent().ok_or("missing versions directory")?;
        // Check the application root before creating children under it. A
        // directory junction must never redirect staging into another tree.
        fs::create_dir_all(root)?;
        plain_dir(root)?;
        if !parent.try_exists()? {
            fs::create_dir(parent)?;
        }
        plain_dir(parent)?;
        if final_dir.try_exists()? {
            // A re-run can complete an interrupted removal or recover a missing
            // file. The receipt must be the one of this exact package.
            // A changed file, a junction or an unknown directory blocks repair.
            plain_dir(&final_dir)?;
            verify_file(&final_dir.join(RECEIPT), &Stamp::from_bytes(self.receipt))?;
            let mut missing = absent(&final_dir.join(MAINTENANCE), &self.recipe.stub)?;
            for (file, member) in FILES.into_iter().zip(&self.recipe.files) {
                missing |= absent(&final_dir.join(file), &member.unpacked)?;
            }
            if missing {
                self.extract(Some(&final_dir))?;
                verify_directory(&final_dir)?;
            }
            return Ok(final_dir);
        }
        let tmp = parent.join(format!(".stage-{}-{}", self.version(), std::process::id()));
        fs::create_dir(&tmp)?;
        let result = (|| -> Result<()> {
            plain_dir(&tmp)?;
            self.extract(Some(&tmp))?;
            verify_directory(&tmp)?;
            fs::rename(&tmp, &final_dir)?;
            Ok(())
        })();
        if result.is_err() {
            // Only our freshly created staging folder. Never recurse into an unknown directory.
            let _ = remove_files(&tmp);
        }
        result?;
        Ok(final_dir)
    }
}

pub fn plain_dir(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure(m.is_dir() && !link(&m), "unexpected folder link")
}
fn link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}
fn absent(path: &Path, stamp: &Stamp) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            verify_file(path, stamp)?;
            Ok(false)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn restore_absent(path: &Path, bytes: &[u8], stamp: &Stamp) -> Result<()> {
    if absent(path, stamp)? {
        stamp.check(bytes)?;
        storage::atomic_new(path, bytes)?;
    }
    Ok(())
}

pub(crate) fn verify_file(path: &Path, stamp: &Stamp) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure(m.is_file() && !link(&m), "unexpected file link")?;
    stamp.check(&trusted::read_bounded(path, MAX_MEMBER)?)
}

/// Who made the version in a folder. This says nothing of its files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A release: signed by a known key up to 0.1.2, not signed since.
    Publisher,
    /// Signed by none of the keys this program knows.
    Unknown,
    /// No version there, or without its receipt.
    Missing,
}

/// An error: the receipt is there and cannot be read now, so nothing can be said.
pub fn origin(folder: &Path) -> Result<Origin> {
    let receipt = folder.join(RECEIPT);
    let meta = match fs::symlink_metadata(&receipt) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Origin::Missing),
        meta => meta?,
    };
    plain_dir(folder)?;
    ensure(meta.is_file() && !link(&meta), "unexpected receipt link")?;
    let bytes = trusted::read_bounded(&receipt, MAX_DOCUMENT)?;
    // Whatever a later version writes in it.
    let known = trusted::open::<serde_json::Value>(&bytes, Purpose::Setup).is_ok();
    Ok(if known { Origin::Publisher } else { Origin::Unknown })
}

pub fn verify_directory(folder: &Path) -> Result<String> {
    plain_dir(folder)?;
    let receipt = folder.join(RECEIPT);
    let meta = fs::symlink_metadata(&receipt)?;
    ensure(meta.is_file() && !link(&meta), "unexpected receipt link")?;
    let bytes = trusted::read_bounded(&receipt, MAX_DOCUMENT)?;
    let recipe = Recipe::read(&bytes)?;
    verify_file(&folder.join(MAINTENANCE), &recipe.stub)?;
    for (name, member) in FILES.into_iter().zip(&recipe.files) {
        verify_file(&folder.join(name), &member.unpacked)?;
    }
    Ok(recipe.version)
}

pub(crate) fn remove_files(folder: &Path) -> Result<()> {
    plain_dir(folder)?;
    for name in FILES.into_iter().chain([MAINTENANCE, RECEIPT]) {
        let file = folder.join(name);
        if file.try_exists()? {
            fs::remove_file(file)?
        }
    }
    match fs::remove_dir(folder) {
        Ok(()) => Ok(()),
        // A user-created file must survive uninstall, without making the rest
        // of the now unregistered installation impossible to clean up.
        Err(err) if err.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_unknown_and_out_of_bounds_footers() {
        for n in [0u32, 1, 100, u32::MAX] {
            let mut blob = n.to_le_bytes().to_vec();
            blob.extend_from_slice(MARKER);
            assert!(Package::read(&blob).is_err());
            blob.insert(0, 0);
            assert!(Package::read(&blob).is_err());
        }
        assert!(Package::read(b"not an executable").is_err());
        assert!(filename("1.2.3/evil").is_err());
        let name = filename("1.2.3").unwrap();
        assert_eq!(file_version(&name), Some(semver::Version::new(1, 2, 3)));
        for other in [
            "status.json",
            "Rigsapp-1.2-windows-x64.exe",
            "Rigsapp-1.2.3-windows-x64.exe.bak",
        ] {
            assert_eq!(file_version(other), None);
        }
    }
    #[test]
    fn uninstall_keeps_unknown_user_files() {
        let root = std::env::temp_dir().join(format!("rigsapp-removal-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let private = root.join("my-profile.json");
        fs::write(&private, b"user data").unwrap();
        fs::write(root.join(GUI), b"temporary fixture").unwrap();
        remove_files(&root).unwrap();
        assert_eq!(fs::read(&private).unwrap(), b"user data");
        assert!(!root.join(GUI).exists());
        fs::remove_file(private).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn repair_is_idempotent_and_never_replaces_files() {
        let root = std::env::temp_dir().join(format!("rigsapp-repair-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("manual.txt");
        let bytes = b"original";
        let stamp = Stamp::from_bytes(bytes);
        assert!(restore_absent(&file, b"wrong", &stamp).is_err());
        assert!(!file.exists());
        restore_absent(&file, bytes, &stamp).unwrap();
        restore_absent(&file, bytes, &stamp).unwrap();
        fs::write(&file, b"local edit").unwrap();
        assert!(restore_absent(&file, bytes, &stamp).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"local edit");
        fs::remove_file(file).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn stamps_match_the_exact_bytes() {
        let stamp = Stamp::from_bytes(b"Rig");
        assert!(stamp.check(b"Rig").is_ok());
        assert!(stamp.check(b"RIG").is_err());
        assert!(stamp.check(b"Rig0").is_err());
        assert!(!stamp.valid(2));
    }
}
