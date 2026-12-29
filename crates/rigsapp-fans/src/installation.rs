//! Puts the helper among Windows' services, and takes it away. Needs an administrator: only the
//! setup calls this, after Windows' prompt.
//!
//! FFI module: one of the few places allowed to use `unsafe`.

#![allow(unsafe_code)]

use std::io;
use std::path::Path;
use std::ptr;
use std::time::{Duration, Instant};

use rigsapp_core::wide;
use windows_sys::Win32::Foundation::{ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW,
    OpenServiceW, QueryServiceStatus, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL,
    SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
    StartServiceW,
};

use crate::server::NAME;

const STOPS: Duration = Duration::from_secs(15);

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: a handle of the service manager this program opened, closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn opened(handle: SC_HANDLE) -> io::Result<Service> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(Service(handle))
}

fn manager(access: u32) -> io::Result<Service> {
    // SAFETY: this PC, its usual database.
    opened(unsafe { OpenSCManagerW(ptr::null(), ptr::null(), access) })
}

/// `None`: not installed.
fn service(access: u32) -> io::Result<Option<Service>> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    let name = wide(NAME);
    // SAFETY: a live manager and a NUL-terminated name.
    match opened(unsafe { OpenServiceW(manager.0, name.as_ptr(), access) }) {
        Ok(service) => Ok(Some(service)),
        Err(error) if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Any user may ask.
pub fn installed() -> bool {
    service(SERVICE_QUERY_STATUS).is_ok_and(|service| service.is_some())
}

/// Registers `program`, started with Windows and again when it fails, and starts it.
pub fn install(program: &Path) -> io::Result<()> {
    remove()?;
    let manager = manager(SC_MANAGER_CREATE_SERVICE)?;
    let (name, title) = (wide(NAME), wide("Rigsapp fan control"));
    // Quoted: "Program Files" has a space.
    let command = wide(&format!("\"{}\"", program.display()));
    // SAFETY: NUL-terminated texts; no group, no dependency, the system's own account.
    let service = opened(unsafe {
        CreateServiceW(
            manager.0,
            name.as_ptr(),
            title.as_ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            command.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
        )
    })?;
    let mut about = wide("Turns the PC's fans at the speeds chosen in Rigsapp.");
    let description = SERVICE_DESCRIPTIONW {
        lpDescription: about.as_mut_ptr(),
    };
    // It gives the fans back when it starts: soon, if it was killed.
    let mut actions = [SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: 1000,
    }; 3];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 3600,
        lpRebootMsg: ptr::null_mut(),
        lpCommand: ptr::null_mut(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    // SAFETY: the structures each level wants, alive during the calls.
    let configured = unsafe {
        ChangeServiceConfig2W(service.0, SERVICE_CONFIG_DESCRIPTION, (&raw const description).cast()) != 0
            && ChangeServiceConfig2W(service.0, SERVICE_CONFIG_FAILURE_ACTIONS, (&raw const failure).cast()) != 0
    };
    if !configured {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a live service, no argument.
    if unsafe { StartServiceW(service.0, 0, ptr::null()) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_SERVICE_ALREADY_RUNNING as i32) {
            return Err(error);
        }
    }
    Ok(())
}

/// Stops it (it gives the fans back first) and forgets it. Fine when it was not installed.
pub fn remove() -> io::Result<()> {
    let Some(service) = service(SERVICE_ALL_ACCESS)? else {
        return Ok(());
    };
    let mut status = SERVICE_STATUS::default();
    // SAFETY: a live service; Windows writes its status.
    unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &raw mut status) };
    let until = Instant::now() + STOPS;
    // SAFETY: as above.
    while unsafe { QueryServiceStatus(service.0, &raw mut status) } != 0 && status.dwCurrentState != SERVICE_STOPPED {
        if Instant::now() >= until {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the fans' helper does not stop",
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // SAFETY: as above.
    if unsafe { DeleteService(service.0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether the PawnIO driver is there, whoever put it there.
pub fn driver_installed() -> bool {
    let path = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO");
    let mut key = ptr::null_mut();
    // SAFETY: a NUL-terminated path; Windows writes one handle, closed below when it did.
    let opened = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &raw mut key) } == 0;
    if opened {
        // SAFETY: the handle just opened.
        unsafe { RegCloseKey(key) };
    }
    opened
}
