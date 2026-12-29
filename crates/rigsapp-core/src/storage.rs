//! Small per-user JSON files. Reject oversized files before parsing. Replace
//! atomically so a crash cannot leave half a profile for the next launch.
use serde::{Serialize, de::DeserializeOwned};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub fn folder() -> io::Result<PathBuf> {
    crate::user_folders::var("APPDATA")
        .map(|app| PathBuf::from(app).join("Rigsapp"))
        .ok_or_else(|| io::Error::other("APPDATA is not set"))
}

pub fn load<T: DeserializeOwned>(path: &Path, max: u64) -> io::Result<T> {
    serde_json::from_slice(&read(path, max)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn read(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "oversize file"));
    }
    Ok(bytes)
}

pub fn save(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    atomic(path, &bytes)
}

pub fn atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish(path, bytes, true)
}

/// Publish in the same directory without overwriting a concurrently created file.
pub fn atomic_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish(path, bytes, false)
}

fn publish(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let Some(dir) = path.parent() else {
        return Err(io::Error::other("no parent folder"));
    };
    fs::create_dir_all(dir)?;
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".rigsapp-{}-{next}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if replace {
            fs::rename(&tmp, path)
        } else {
            publish_new(&tmp, path)
        }
    })();
    if (!cfg!(windows) && !replace) || result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// What was done about a file that could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mended {
    /// The last copy that could be read took its place.
    FromCopy,
    /// There was no copy: as if nothing had ever been chosen.
    Lost,
}

/// Reads a file only Rigsapp writes. Damaged, it is set aside (`….broken`) rather than
/// overwritten by the next change, and the last copy that could be read (`….bak`, made here)
/// takes its place. `None`: no file yet. An error: the file is there but Windows does not give
/// it (another program holds it): nothing is touched.
pub fn load_or_mend<T>(
    path: &Path,
    max: u64,
    parse: impl Fn(&[u8]) -> Result<T, String>,
) -> io::Result<(Option<T>, Option<Mended>)> {
    let bytes = match read(path, max) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((None, None)),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => Vec::new(),
        Err(error) => return Err(error),
    };
    let copy = beside(path, "bak");
    let error = match parse(&bytes) {
        Ok(value) => {
            // Compared first: it is read at each start, and seldom changes.
            if read(&copy, max).ok().as_deref() != Some(&bytes[..]) {
                let _ = atomic(&copy, &bytes);
            }
            return Ok((Some(value), None));
        }
        Err(error) => error,
    };
    fs::rename(path, beside(path, "broken"))?;
    let kept = read(&copy, max)
        .ok()
        .and_then(|bytes| Some((parse(&bytes).ok()?, bytes)));
    let (value, mended) = match kept {
        Some((value, bytes)) => {
            let _ = atomic(path, &bytes);
            (Some(value), Mended::FromCopy)
        }
        None => (None, Mended::Lost),
    };
    let done = match mended {
        Mended::FromCopy => "the last good copy is back",
        Mended::Lost => "no copy to put back",
    };
    crate::log::line(format_args!(
        "{} could not be read ({}): set aside, {done}.",
        path.display(),
        error.trim_end()
    ));
    Ok((value, Some(mended)))
}

/// [`load_or_mend`] for a JSON file, for those who only want the value.
pub fn load_mended<T: DeserializeOwned + Default>(path: &Path, max: u64) -> T {
    let parse = |bytes: &[u8]| serde_json::from_slice(bytes).map_err(|error| error.to_string());
    match load_or_mend(path, max, parse) {
        Ok((value, _)) => value.unwrap_or_default(),
        Err(error) => {
            crate::log::line(format_args!("{} could not be read ({error}).", path.display()));
            T::default()
        }
    }
}

/// The files of `folder` (and of the folders in it) set aside by [`load_or_mend`].
pub fn set_aside(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => found.extend(set_aside(&path)),
            Ok(kind) if kind.is_file() && path.extension().is_some_and(|end| end == "broken") => found.push(path),
            _ => {}
        }
    }
    found
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(end);
    name.into()
}

#[cfg(not(windows))]
fn publish_new(source: &Path, dest: &Path) -> io::Result<()> {
    fs::hard_link(source, dest)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn publish_new(source: &Path, dest: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let from = wide(source);
    let to = wide(dest);
    if from[..from.len() - 1].contains(&0) || to[..to.len() - 1].contains(&0) {
        return Err(io::Error::other("embedded NUL in filename"));
    }
    // SAFETY: NUL-terminated UTF-16 paths live for the duration of the call.
    // No REPLACE_EXISTING or cross-volume copying, including on exFAT.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_json_and_atomic_replacement() {
        let path = std::env::temp_dir().join(format!("rigsapp-storage-test-{}.json", std::process::id()));
        atomic_new(&path, b"[1,2,3]").unwrap();
        assert!(atomic_new(&path, b"[]").is_err());
        assert_eq!(load::<Vec<u8>>(&path, 64).unwrap(), [1, 2, 3]);
        assert!(load::<Vec<u8>>(&path, 2).is_err());
        save(&path, &vec![0]).unwrap();
        assert_eq!(load::<Vec<u8>>(&path, 64).unwrap(), [0]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_its_last_good_copy_comes_back() {
        let folder = std::env::temp_dir().join(format!("rigsapp-mend-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let path = folder.join("choices.json");
        let parse = |bytes: &[u8]| serde_json::from_slice::<Vec<u8>>(bytes).map_err(|error| error.to_string());
        assert_eq!(load_or_mend(&path, 64, parse).unwrap(), (None, None));
        save(&path, &vec![1, 2]).unwrap();
        assert_eq!(load_or_mend(&path, 64, parse).unwrap(), (Some(vec![1, 2]), None));
        // As a power cut leaves it.
        fs::write(&path, [0; 20]).unwrap();
        assert_eq!(
            load_or_mend(&path, 64, parse).unwrap(),
            (Some(vec![1, 2]), Some(Mended::FromCopy))
        );
        assert_eq!(load::<Vec<u8>>(&path, 64).unwrap(), [1, 2]);
        assert_eq!(set_aside(&folder), [folder.join("choices.json.broken")]);
        assert_eq!(fs::read(folder.join("choices.json.broken")).unwrap(), [0; 20]);
        // No good copy either.
        fs::write(&path, "{").unwrap();
        fs::write(folder.join("choices.json.bak"), "{").unwrap();
        assert_eq!(load_or_mend(&path, 64, parse).unwrap(), (None, Some(Mended::Lost)));
        assert!(!path.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
