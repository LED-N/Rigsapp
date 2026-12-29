//! DPAPI is scoped to the publisher's Windows account, without machine-wide access.
//! The private key stays outside the workspace and distribution directory.
use ed25519_dalek::SigningKey;
use rigsapp_core::{storage, trusted};
use std::{
    io,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

/// Never in Rigsapp's own folders: uninstalling can erase those, and the key with them.
const FOLDER: &str = "Rigsapp Publisher";
const FILE: &str = "signing-v1.dpapi";

fn folder(variable: &str) -> io::Result<PathBuf> {
    rigsapp_core::user_folders::var(variable)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing user folder"))
}

/// Where a key is put.
fn path() -> io::Result<PathBuf> {
    Ok(folder("APPDATA")?.join(FOLDER).join(FILE))
}

/// Where this account's key is: also where the first versions put it.
fn existing() -> io::Result<PathBuf> {
    let path = path()?;
    let before = folder("LOCALAPPDATA")?.join("Rigsapp").join("Publisher").join(FILE);
    Ok(if !path.try_exists()? && before.try_exists()? {
        before
    } else {
        path
    })
}

fn random() -> io::Result<Zeroizing<[u8; 32]>> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(bytes.as_mut()).map_err(|_| io::Error::other("Windows random source unavailable"))?;
    Ok(bytes)
}

/// Makes a second key, whose secret goes to `file` alone (a stick kept away from this PC):
/// Windows ties the first one to this account, so a copy of its file is worth nothing elsewhere.
pub fn spare(file: &Path) -> io::Result<SigningKey> {
    let seed = random()?;
    let text = Zeroizing::new(trusted::hex(seed.as_ref()));
    storage::atomic_new(file, text.as_bytes())?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Puts the spare key in this account, on the PC that publishes from now on.
pub fn restore(file: &Path) -> io::Result<SigningKey> {
    let text = Zeroizing::new(trusted::read_bounded(file, 256)?);
    let text = std::str::from_utf8(&text).map_err(|_| io::Error::other("not a spare key"))?;
    let seed = Zeroizing::new(seed(text.trim()).ok_or_else(|| io::Error::other("not a spare key"))?);
    let key = SigningKey::from_bytes(&seed);
    if !trusted::is_publisher(&trusted::hex(key.verifying_key().as_bytes())) {
        return Err(io::Error::other("this key is not one of publisher.pub"));
    }
    let mut bytes = Zeroizing::new(*seed);
    // Never over the key of a PC that still has one.
    storage::atomic_new(&path()?, &protected::convert(bytes.as_mut(), true)?)?;
    Ok(key)
}

fn seed(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut seed = [0; 32];
    for (at, byte) in seed.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(seed)
}

pub fn load(initialize: bool) -> io::Result<SigningKey> {
    let path = existing()?;
    if initialize && !path.try_exists()? {
        if trusted::has_publisher() {
            return Err(io::Error::other("no key for pinned publisher on this account"));
        }
        let mut bytes = random()?;
        let encrypted = protected::convert(bytes.as_mut(), true)?;
        storage::atomic_new(&path, &encrypted)?;
    }
    let raw = protected::convert(&mut trusted::read_bounded(&path, 16 * 1024)?, false)?;
    let seed: &[u8; 32] = raw
        .as_slice()
        .try_into()
        .map_err(|_| io::Error::other("invalid stored key length"))?;
    Ok(SigningKey::from_bytes(seed))
}

#[cfg(windows)]
mod protected {
    #![allow(unsafe_code)]
    use std::{io, ptr};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData},
    };
    use zeroize::{Zeroize, Zeroizing};

    pub fn convert(data: &mut [u8], protect: bool) -> io::Result<Zeroizing<Vec<u8>>> {
        let input = CRYPT_INTEGER_BLOB {
            pbData: data.as_mut_ptr(),
            cbData: data.len() as u32,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            pbData: ptr::null_mut(),
            cbData: 0,
        };
        // SAFETY: data lives through this synchronous call; optional parameters are
        // null. Windows allocates the result and never takes ownership of input.
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &input,
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: DPAPI returned cbData exclusive, writable bytes. Wipe them and free once.
        let result = unsafe {
            let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let result = Zeroizing::new(bytes.to_vec());
            bytes.zeroize();
            LocalFree(output.pbData.cast());
            result
        };
        Ok(result)
    }
}
#[cfg(not(windows))]
mod protected {
    pub fn convert(_: &mut [u8], _: bool) -> std::io::Result<zeroize::Zeroizing<Vec<u8>>> {
        Err(std::io::Error::other("publisher requires Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spare_key_is_read_back_from_its_file_alone() {
        let folder = std::env::temp_dir().join(format!("rigsapp-spare-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("spare.txt");
        let key = spare(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(seed(&text), Some(key.to_bytes()));
        // Never written over, and useless for an application that does not know it.
        assert!(spare(&file).is_err());
        assert!(restore(&file).is_err());
        assert_eq!(seed("not a key"), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
