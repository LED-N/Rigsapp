//! DPAPI is scoped to the publisher's Windows account, without machine-wide access.
//! The private key stays outside the workspace and distribution directory.
use ed25519_dalek::SigningKey;
use rigsapp_core::trusted;
use std::{io, path::PathBuf};

/// Never in Rigsapp's own folders: uninstalling can erase those, and the key with them.
const FOLDER: &str = "Rigsapp Publisher";
const FILE: &str = "signing-v1.dpapi";

fn folder(variable: &str) -> io::Result<PathBuf> {
    rigsapp_core::user_folders::var(variable)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing user folder"))
}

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

pub fn load() -> io::Result<SigningKey> {
    let raw = protected::unprotect(&mut trusted::read_bounded(&existing()?, 16 * 1024)?)?;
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
        Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData},
    };
    use zeroize::{Zeroize, Zeroizing};

    pub fn unprotect(data: &mut [u8]) -> io::Result<Zeroizing<Vec<u8>>> {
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
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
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
    pub fn unprotect(_: &mut [u8]) -> std::io::Result<zeroize::Zeroizing<Vec<u8>>> {
        Err(std::io::Error::other("publisher requires Windows"))
    }
}
