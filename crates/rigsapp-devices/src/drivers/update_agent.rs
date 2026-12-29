//! Windows Update, through its COM interface (the Windows Update Agent), and Windows'
//! administrator prompt.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).
#![allow(unsafe_code)]

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;

use rigsapp_core::log;
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::UpdateAgent::{
    IUpdate, IUpdateCollection, IUpdateInstaller2, IUpdateSession, IWindowsDriverUpdate, UpdateCollection,
    UpdateSession, orcSucceeded, orcSucceededWithErrors, ssWindowsUpdate, utDriver,
};
use windows::core::{BSTR, Interface};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::{DONE, DONE_RESTART, DriverId, INSTALL_ARGUMENT, NOT_OFFERED, Offer, Outcome, Problem};

/// E_FAIL: when Windows says that it failed, and not why.
const FAILED: u32 = 0x8000_4005;
/// From 1899-12-30, where a COM date starts, to 1970-01-01.
const DAYS_1899_TO_1970: f64 = 25_569.0;

/// COM, for this thread, as long as it is held.
struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);

impl Apartment {
    fn enter() -> Result<Self, Problem> {
        // SAFETY: no reserved argument; each success is matched by one CoUninitialize (Drop),
        // on the same thread since the type is not `Send`.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(problem)?;
        Ok(Self(std::marker::PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: follows this thread's successful CoInitializeEx.
        unsafe { CoUninitialize() }
    }
}

fn code(error: &windows::core::Error) -> u32 {
    error.code().0 as u32
}

#[allow(clippy::needless_pass_by_value)] // Given to `map_err`.
fn problem(error: windows::core::Error) -> Problem {
    Problem::from_code(code(&error))
}

/// `criteria`, among the updates Windows installs by itself and those it leaves to the user
/// (most drivers): a search that does not name the second kind leaves it out.
fn both(criteria: &str) -> BSTR {
    BSTR::from(format!(
        "({criteria}) or ({criteria} and DeploymentAction='OptionalInstallation')"
    ))
}

/// The drivers Windows Update has for this PC and that are not installed. Asks Microsoft's
/// servers: up to a minute or two. Nothing is downloaded.
pub fn search() -> Result<Vec<Offer>, Problem> {
    let _apartment = Apartment::enter()?;
    let mut offers = Vec::new();
    // SAFETY: COM calls on this thread's apartment, on interfaces the previous ones gave; they
    // are released before the apartment (declared after it).
    unsafe {
        let session = session()?;
        for update in found(&session, &both("IsInstalled=0 and IsHidden=0 and Type='Driver'"))? {
            match offer(&update) {
                Ok(Some(offer)) => {
                    log::line(format_args!(
                        "Windows Update offers \"{}\" ({}, {}) for {}: {}.",
                        offer.title, offer.provider, offer.class, offer.hardware_id, offer.id
                    ));
                    if !offers.iter().any(|other: &Offer| other.id == offer.id) {
                        offers.push(offer);
                    }
                }
                Ok(None) => {}
                Err(error) => log::line(format_args!("A driver of Windows Update was not read: {error}")),
            }
        }
    }
    Ok(offers)
}

/// SAFETY: this thread must be in a COM apartment that outlives the session.
unsafe fn session() -> Result<IUpdateSession, Problem> {
    // SAFETY: Windows' own class, in this process; the text is only read during the call.
    unsafe {
        let session: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER).map_err(problem)?;
        session
            .SetClientApplicationID(&BSTR::from("Rigsapp"))
            .map_err(problem)?;
        Ok(session)
    }
}

/// SAFETY: as `session`, on the same thread.
unsafe fn found(session: &IUpdateSession, criteria: &BSTR) -> Result<Vec<IUpdate>, Problem> {
    // SAFETY: a live session; indexes stay under the collection's count.
    unsafe {
        let searcher = session.CreateUpdateSearcher().map_err(problem)?;
        // Windows Update itself, not a company's server that may know no driver.
        searcher.SetServerSelection(ssWindowsUpdate).map_err(problem)?;
        let result = searcher.Search(criteria).map_err(problem)?;
        let ended = result.ResultCode().map_err(problem)?;
        if ended != orcSucceeded && ended != orcSucceededWithErrors {
            return Err(Problem::Other(FAILED));
        }
        let updates = result.Updates().map_err(problem)?;
        (0..updates.Count().map_err(problem)?)
            .map(|index| updates.get_Item(index).map_err(problem))
            .collect()
    }
}

/// SAFETY: as `session`, on the same thread.
unsafe fn offer(update: &IUpdate) -> windows::core::Result<Option<Offer>> {
    // SAFETY: a live update; each getter gives a value of our own.
    unsafe {
        if update.Type()? != utDriver {
            return Ok(None);
        }
        let Some(id) = id(update)? else { return Ok(None) };
        let driver: IWindowsDriverUpdate = update.cast()?;
        Ok(Some(Offer {
            id,
            title: update.Title()?.to_string(),
            provider: driver.DriverProvider()?.to_string(),
            hardware_id: driver.DriverHardwareID()?.to_string(),
            class: driver.DriverClass()?.to_string(),
            date: driver
                .DriverVerDate()
                .ok()
                .map(|date| (date - DAYS_1899_TO_1970).floor() as i32),
            licence: update.EulaAccepted()? == VARIANT_FALSE,
        }))
    }
}

/// SAFETY: as `session`, on the same thread.
unsafe fn id(update: &IUpdate) -> windows::core::Result<Option<DriverId>> {
    // SAFETY: a live update.
    unsafe {
        let identity = update.Identity()?;
        Ok(DriverId::new(
            &identity.UpdateID()?.to_string(),
            identity.RevisionNumber()?,
        ))
    }
}

/// Downloads and installs these drivers, now, without a window. The program must run as
/// administrator. Gives its exit code, which [`install`] reads.
pub fn install_now(drivers: &[DriverId]) -> u32 {
    match try_install(drivers) {
        Ok(true) => DONE_RESTART,
        Ok(false) => DONE,
        Err(code) => {
            log::line(format_args!("Drivers not installed: {}.", Problem::from_code(code)));
            code
        }
    }
}

/// Whether a restart is needed, or Windows' error code.
fn try_install(drivers: &[DriverId]) -> Result<bool, u32> {
    let code_of = |error: windows::core::Error| code(&error);
    let number = |problem: Problem| match problem {
        Problem::Other(code) => code,
        Problem::Gone => NOT_OFFERED,
        Problem::Offline => 0x8024_402C,
        Problem::Busy => 0x8024_0016,
        Problem::Disabled => 0x8024_002E,
    };
    let _apartment = Apartment::enter().map_err(number)?;
    // SAFETY: as in `search`.
    unsafe {
        let session = session().map_err(number)?;
        let chosen: IUpdateCollection =
            CoCreateInstance(&UpdateCollection, None, CLSCTX_INPROC_SERVER).map_err(code_of)?;
        for driver in drivers {
            // Asked again by its number: only a driver, still offered by Windows Update for this
            // PC, can be installed this way.
            let criteria = both(&format!(
                "IsInstalled=0 and UpdateID='{}' and RevisionNumber={}",
                driver.guid, driver.revision
            ));
            let update = found(&session, &criteria)
                .map_err(number)?
                .into_iter()
                .find(|update| {
                    update.Type().is_ok_and(|kind| kind == utDriver)
                        && id(update).is_ok_and(|id| id.as_ref() == Some(driver))
                        && update.EulaAccepted().is_ok_and(|accepted| accepted != VARIANT_FALSE)
                })
                .ok_or(NOT_OFFERED)?;
            log::line(format_args!(
                "To install: \"{}\" ({driver}).",
                update.Title().unwrap_or_default()
            ));
            chosen.Add(&update).map_err(code_of)?;
        }

        let downloader = session.CreateUpdateDownloader().map_err(code_of)?;
        downloader.SetUpdates(&chosen).map_err(code_of)?;
        let download = downloader.Download().map_err(code_of)?;
        if download.ResultCode().map_err(code_of)? != orcSucceeded {
            return Err(failure(download.HResult().map_err(code_of)?));
        }
        log::line("Downloaded.");

        let installer = session.CreateUpdateInstaller().map_err(code_of)?;
        installer.SetUpdates(&chosen).map_err(code_of)?;
        installer.SetAllowSourcePrompts(VARIANT_FALSE).map_err(code_of)?;
        installer
            .cast::<IUpdateInstaller2>()
            .and_then(|installer| installer.SetForceQuiet(VARIANT_TRUE))
            .map_err(code_of)?;
        let result = installer.Install().map_err(code_of)?;
        for (index, driver) in drivers.iter().enumerate() {
            let one = result.GetUpdateResult(index as i32).map_err(code_of)?;
            let (ended, error) = (one.ResultCode().map_err(code_of)?, one.HResult().map_err(code_of)?);
            log::line(format_args!("{driver}: result {}, 0x{error:08X}.", ended.0));
            if ended != orcSucceeded {
                return Err(failure(error));
            }
        }
        Ok(result.RebootRequired().map_err(code_of)? == VARIANT_TRUE)
    }
}

/// A result that is not a success must not read as one.
fn failure(result: i32) -> u32 {
    if result < 0 { result as u32 } else { FAILED }
}

/// Installs these drivers: Windows asks the user for the right, once, then this same program
/// does it without a window. Waits for its end (minutes, if the driver is big).
pub fn install(drivers: &[DriverId]) -> io::Result<Outcome> {
    let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain([0]).collect() };
    let program = std::env::current_exe()?;
    // Until it ends, no other program can change the file Windows is about to trust.
    let _held = std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&program)?;
    // GUIDs and numbers only (`DriverId`): nothing to quote.
    let mut arguments = INSTALL_ARGUMENT.to_owned();
    for driver in drivers {
        arguments.push_str(&format!(" {driver}"));
    }
    let (verb, file) = (wide("runas".as_ref()), wide(program.as_os_str()));
    let arguments = wide(arguments.as_ref());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: arguments.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: the structure has its size, and its NUL-terminated texts outlive the call.
    if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Ok(Outcome::Refused);
        }
        return Err(error);
    }
    if info.hProcess.is_null() {
        return Err(io::Error::other("the installation cannot be followed"));
    }
    let mut code = FAILED;
    // SAFETY: the process handle SEE_MASK_NOCLOSEPROCESS gave us, closed exactly once; `code`
    // is a valid local.
    let followed = unsafe {
        let ended = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &raw mut code) != 0;
        CloseHandle(info.hProcess);
        ended
    };
    if !followed {
        return Err(io::Error::other("the installation cannot be followed"));
    }
    Ok(Outcome::from_code(code))
}
