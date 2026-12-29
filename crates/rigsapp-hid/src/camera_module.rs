//! Tells Windows to load a module (a "Device MFT", a COM library) between a webcam and the
//! programs that film with it: Microsoft's own mechanism for a camera's maker, with no driver.
//! Which module is only a name here: `rigsapp_backdrop::module` says ours.
//!
//! Three places of the registry, all written by an administrator and read by anyone:
//! - the module itself, a COM class of the PC (`HKLM\Software\Classes\CLSID`);
//! - the webcam's interfaces, where the camera service looks for the modules to load
//!   (`CameraDeviceMftCLSIDChain`: those already there are kept, ours comes after);
//! - the webcam itself, so that programs using DirectShow, the older way (OBS), go through the
//!   camera service too (`EnableDshowRedirection`).
//!
//! A webcam naming a module that is not there does not film any more: modules are named last
//! and removed first.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Open_DevNode_Key, CM_Open_Device_Interface_KeyW, CM_REGISTRY_HARDWARE, RegDisposition_OpenAlways,
    RegDisposition_OpenExisting,
};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_MULTI_SZ, REG_SZ, RRF_RT_REG_DWORD,
    RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteTreeW, RegDeleteValueW, RegGetValueW, RegSetKeyValueW,
    RegSetValueExW,
};
use windows_sys::core::GUID;

use crate::pnp::{self, Node};

/// The interface classes a webcam is found by; the service looks in the one it was opened by.
const INTERFACES: [GUID; 3] = [
    // KSCATEGORY_VIDEO_CAMERA, KSCATEGORY_VIDEO, KSCATEGORY_CAPTURE
    GUID::from_u128(0xe5323777_f976_4f5b_9b55_b94699c46e44),
    GUID::from_u128(0x6994ad05_93ef_11d0_a3cc_00a0c9223196),
    GUID::from_u128(0x65e8773d_8f56_11d0_a3b9_00a0c9223196),
];

const CHAIN: &str = "CameraDeviceMftCLSIDChain";
/// A single module, as older drivers name it: what comes with the camera itself.
const SINGLE: &str = "CameraDeviceMftClsid";
const REDIRECTION: &str = "EnableDshowRedirection";
/// Through the camera service (1), compressed pictures decoded (2) for the older programs.
const REDIRECTED: u32 = 3;
/// Says that the value above is ours to remove.
const REDIRECTION_OURS: &str = "RigsappDshowRedirection";

/// Where the module of this class is, for Windows.
pub fn installed(class: &str) -> Option<PathBuf> {
    let text = get(HKEY_LOCAL_MACHINE, Some(&class_key(class)), None, RRF_RT_REG_SZ).ok()??;
    texts(&text).into_iter().next().map(PathBuf::from)
}

/// Names the module to Windows, for every program of the PC. Needs an administrator.
pub fn install(class: &str, module: &Path) -> io::Result<()> {
    let key = class_key(class);
    let module = module
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the module's path is not text"))?;
    for (name, value) in [(None, module), (Some("ThreadingModel"), "Both")] {
        let (key, name, value) = (pnp::wide(&key), name.map(pnp::wide), pnp::wide(value));
        // SAFETY: NUL-terminated texts that outlive the call (a null name: the key's own
        // value), and the value's size in bytes. The key is made if needed.
        done(unsafe {
            RegSetKeyValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ref().map_or(ptr::null(), |name| name.as_ptr()),
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        })?;
    }
    Ok(())
}

/// Only once no webcam names it any more ([`detach`]).
pub fn uninstall(class: &str) -> io::Result<()> {
    let key = pnp::wide(&format!(r"Software\Classes\CLSID\{class}"));
    // SAFETY: a NUL-terminated name of our own class' key: nothing else is below it.
    absent_is_fine(unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, key.as_ptr()) })
}

fn class_key(class: &str) -> String {
    format!(r"Software\Classes\CLSID\{class}\InprocServer32")
}

/// Whether the webcam at `path` (`CameraInfo::path`) goes through the module.
pub fn attached(path: &str, class: &str) -> io::Result<bool> {
    for path in same(path, &pnp::interface_paths(&INTERFACES[0])?) {
        let Some(key) = Key::interface(&path, KEY_QUERY_VALUE, false)? else {
            continue;
        };
        if contains(&key.texts(CHAIN)?, class) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a webcam still goes through the module, plugged in or not.
pub fn used(class: &str) -> io::Result<bool> {
    for interface in &INTERFACES {
        for path in pnp::known_interface_paths(interface)? {
            if let Some(key) = Key::interface(&path, KEY_QUERY_VALUE, false)?
                && contains(&key.texts(CHAIN)?, class)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Makes the webcam at `path` go through the module. All or nothing. Needs an administrator,
/// then the camera service to start again.
pub fn attach(path: &str, class: &str) -> io::Result<()> {
    let mut count = 0;
    let outcome = (|| {
        for interface in &INTERFACES {
            for path in same(path, &pnp::interface_paths(interface)?) {
                let key = Key::interface(&path, KEY_QUERY_VALUE | KEY_SET_VALUE, true)?
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                if key.has(SINGLE)? {
                    // The service takes one or the other: the maker's would be lost.
                    return Err(io::Error::other("this webcam already has its maker's own module"));
                }
                let chain = key.texts(CHAIN)?;
                if !contains(&chain, class) {
                    key.set_texts(CHAIN, &with(chain, class))?;
                }
                count += 1;
            }
        }
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "this webcam is not plugged in any more",
            ));
        }
        if let Some(key) = Key::device(path)?
            && !key.has(REDIRECTION)?
        {
            key.set_number(REDIRECTION_OURS, 1)?;
            key.set_number(REDIRECTION, REDIRECTED)?;
        }
        Ok(())
    })();
    outcome.inspect_err(|_| {
        let _ = detach(Some(path), class);
    })
}

/// Takes the module off this webcam, or off every one the PC has known: one left behind would
/// not film any more on that port. Tries them all, and says the first failure.
pub fn detach(path: Option<&str>, class: &str) -> io::Result<()> {
    let mut outcome = Ok(());
    let mut note = |result: io::Result<()>| {
        if outcome.is_ok() {
            outcome = result;
        }
    };
    for interface in &INTERFACES {
        let known = match pnp::known_interface_paths(interface) {
            Ok(known) => known,
            Err(error) => {
                note(Err(error));
                continue;
            }
        };
        let paths = path.map_or_else(|| known.clone(), |path| same(path, &known));
        for path in paths {
            note(detach_interface(&path, class));
            note(detach_device(&path));
        }
    }
    outcome
}

fn detach_interface(path: &str, class: &str) -> io::Result<()> {
    // Read first: most cameras' keys have nothing of ours, and are not ours to open for writing.
    let Some(key) = Key::interface(path, KEY_QUERY_VALUE, false)? else {
        return Ok(());
    };
    let chain = key.texts(CHAIN)?;
    if !contains(&chain, class) {
        return Ok(());
    }
    let Some(key) = Key::interface(path, KEY_QUERY_VALUE | KEY_SET_VALUE, false)? else {
        return Ok(());
    };
    let left = without(chain, class);
    if left.is_empty() {
        key.remove(CHAIN)
    } else {
        key.set_texts(CHAIN, &left)
    }
}

fn detach_device(path: &str) -> io::Result<()> {
    if let Some(key) = Key::device(path)?
        && key.has(REDIRECTION_OURS)?
    {
        key.remove(REDIRECTION)?;
        key.remove(REDIRECTION_OURS)?;
    }
    Ok(())
}

fn same(path: &str, among: &[String]) -> Vec<String> {
    let device = |path: &str| path.rfind("#{").map(|end| path[..end].to_ascii_lowercase());
    let wanted = device(path);
    among
        .iter()
        .filter(|other| wanted.is_some() && device(other) == wanted)
        .cloned()
        .collect()
}

fn contains(chain: &[String], class: &str) -> bool {
    chain.iter().any(|other| other.eq_ignore_ascii_case(class))
}

fn with(mut chain: Vec<String>, class: &str) -> Vec<String> {
    chain.push(class.to_owned());
    chain
}

fn without(mut chain: Vec<String>, class: &str) -> Vec<String> {
    chain.retain(|other| !other.eq_ignore_ascii_case(class));
    chain
}

/// An open registry key, closed when dropped.
struct Key(HKEY);

impl Key {
    /// The settings of a webcam's interface; `None`: it has none, and `make` was not asked.
    fn interface(path: &str, rights: u32, make: bool) -> io::Result<Option<Self>> {
        let path = pnp::wide(path);
        let mut key = ptr::null_mut();
        let open = if make {
            RegDisposition_OpenAlways
        } else {
            RegDisposition_OpenExisting
        };
        // SAFETY: a NUL-terminated path and a valid out-pointer.
        let result = unsafe { CM_Open_Device_Interface_KeyW(path.as_ptr(), rights, open, &raw mut key, 0) };
        Self::opened(result, key)
    }

    /// The settings of the webcam behind this interface; `None`: it is not plugged in, or has
    /// none.
    fn device(path: &str) -> io::Result<Option<Self>> {
        let Some(node) = Node::of_path(path) else {
            return Ok(None);
        };
        let mut key = ptr::null_mut();
        // SAFETY: a device of the tree and a valid out-pointer.
        let result = unsafe {
            CM_Open_DevNode_Key(
                node.number(),
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                0,
                RegDisposition_OpenAlways,
                &raw mut key,
                CM_REGISTRY_HARDWARE,
            )
        };
        Self::opened(result, key)
    }

    fn opened(result: u32, key: HKEY) -> io::Result<Option<Self>> {
        match pnp::check(result) {
            Ok(()) => Ok(Some(Self(key))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn has(&self, name: &str) -> io::Result<bool> {
        let kinds = RRF_RT_REG_DWORD | RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ;
        Ok(get(self.0, None, Some(name), kinds)?.is_some())
    }

    fn texts(&self, name: &str) -> io::Result<Vec<String>> {
        let kinds = RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ;
        Ok(get(self.0, None, Some(name), kinds)?.map_or_else(Vec::new, |units| texts(&units)))
    }

    fn set_texts(&self, name: &str, texts: &[String]) -> io::Result<()> {
        let units: Vec<u16> = texts.iter().flat_map(|text| pnp::wide(text)).chain([0]).collect();
        self.set(name, REG_MULTI_SZ, units.as_ptr().cast(), units.len() * 2)
    }

    fn set_number(&self, name: &str, value: u32) -> io::Result<()> {
        self.set(name, REG_DWORD, (&raw const value).cast(), size_of::<u32>())
    }

    fn set(&self, name: &str, kind: u32, data: *const u8, size: usize) -> io::Result<()> {
        let name = pnp::wide(name);
        // SAFETY: our own open key and a NUL-terminated name; the callers above give a live
        // value and its size in bytes.
        done(unsafe { RegSetValueExW(self.0, name.as_ptr(), 0, kind, data, size as u32) })
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        let name = pnp::wide(name);
        // SAFETY: our own open key and a NUL-terminated name.
        absent_is_fine(unsafe { RegDeleteValueW(self.0, name.as_ptr()) })
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by this type, closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

/// A value of the kinds asked for, in UTF-16 units; `None`: there is none.
fn get(key: HKEY, below: Option<&str>, name: Option<&str>, kinds: u32) -> io::Result<Option<Vec<u16>>> {
    let (below, name) = (below.map(pnp::wide), name.map(pnp::wide));
    // Longer than any value read here.
    let mut units = vec![0u16; 4096];
    let mut size = (units.len() * 2) as u32;
    // SAFETY: an open key, NUL-terminated names or null, and a buffer with its size in bytes.
    let result = unsafe {
        RegGetValueW(
            key,
            below.as_ref().map_or(ptr::null(), |below| below.as_ptr()),
            name.as_ref().map_or(ptr::null(), |name| name.as_ptr()),
            kinds,
            ptr::null_mut(),
            units.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    match result {
        ERROR_SUCCESS => {
            units.truncate((size as usize).div_ceil(2));
            Ok(Some(units))
        }
        ERROR_FILE_NOT_FOUND => Ok(None),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

fn texts(units: &[u16]) -> Vec<String> {
    units
        .split(|&unit| unit == 0)
        .filter(|text| !text.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn done(result: WIN32_ERROR) -> io::Result<()> {
    match result {
        ERROR_SUCCESS => Ok(()),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

fn absent_is_fine(result: WIN32_ERROR) -> io::Result<()> {
    match result {
        ERROR_FILE_NOT_FOUND => Ok(()),
        result => done(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_modules_are_kept() {
        let maker = "{11111111-0000-0000-0000-000000000000}".to_owned();
        let ours = "{A2B077A3-6903-41B7-84C9-0CCF8228540B}";
        let chain = with(vec![maker.clone()], ours);
        assert_eq!(chain, [maker.clone(), ours.to_owned()]);
        assert!(contains(&chain, &ours.to_ascii_lowercase()));
        assert_eq!(without(chain, &ours.to_ascii_lowercase()), [maker]);
    }

    #[test]
    fn a_camera_is_found_under_its_other_classes() {
        let camera = r"\\?\usb#vid_046d&pid_0942&mi_00#7&1&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global";
        let video = r"\\?\USB#VID_046D&PID_0942&MI_00#7&1&0&0000#{6994ad05-93ef-11d0-a3cc-00a0c9223196}\global";
        let other = r"\\?\usb#vid_046d&pid_0942&mi_00#7&2&0&0000#{6994ad05-93ef-11d0-a3cc-00a0c9223196}\global";
        assert_eq!(same(camera, &[video.to_owned(), other.to_owned()]), [video]);
        assert!(same("nothing", &["nothing".to_owned()]).is_empty());
    }

    /// Only reads: a made-up class is installed nowhere, on no camera.
    #[test]
    fn an_unknown_module_is_nowhere() {
        let class = "{00000000-1111-2222-3333-444444444444}";
        assert_eq!(installed(class), None);
        for path in pnp::interface_paths(&INTERFACES[0]).unwrap() {
            assert!(!attached(&path, class).unwrap());
        }
    }
}
