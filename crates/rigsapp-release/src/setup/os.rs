//! Windows shell integration for one user. Only our own Start menu entry and
//! uninstall registry subkey are touched. Only this program runs elevated, after Windows' own
//! prompt: for VB-Audio's setup (`cable.rs`), the webcam's effects (`camera.rs`) and the PC's
//! fans (`fans.rs`), all of which it puts where only an administrator writes.
#![allow(unsafe_code)]
use crate::{Result, ensure};
use rigsapp_core::distribution::{DESKTOP, GUI, LOCATION, MAINTENANCE, UNINSTALL, label, registered};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicIsize, Ordering},
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            CoUninitialize, IPersistFile,
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_ProgramFiles, FOLDERID_Programs, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
            FileOpenDialog, IFileOpenDialog, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
            ShellLink,
        },
    },
    core::{GUID, HRESULT, Interface, PCWSTR},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, WAIT_OBJECT_0},
    Storage::FileSystem::FILE_SHARE_READ,
    System::{
        Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyW, RegSetKeyValueW},
        Threading::{
            GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            WaitForSingleObject,
        },
    },
    UI::{
        Shell::{
            SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT,
            SHCNF_IDLIST, SHCNF_PATHW, SHChangeNotify, SHELLEXECUTEINFOW, ShellExecuteExW,
        },
        WindowsAndMessaging::{
            IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_YESNO, MessageBoxW,
            SW_SHOWNORMAL,
        },
    },
};

/// The setup's window, which what Windows asks goes over; 0: none.
static OWNER: AtomicIsize = AtomicIsize::new(0);
pub fn over(window: isize) {
    OWNER.store(window, Ordering::Relaxed);
}
fn owner() -> HWND {
    OWNER.load(Ordering::Relaxed) as HWND
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}
fn message(text: &str, flags: u32) -> i32 {
    // SAFETY: the owner is null or our window (one closed meanwhile makes the call fail), both UTF-16 strings live for the modal call and are NUL terminated.
    unsafe { MessageBoxW(owner(), wide(text).as_ptr(), wide("RigsApp").as_ptr(), flags) }
}
pub fn ask(text: &str) -> bool {
    message(text, MB_ICONINFORMATION | MB_YESNO) == IDYES
}
pub fn confirm(text: &str) -> bool {
    message(text, MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2) == IDYES
}
pub fn info(text: &str) {
    message(text, MB_ICONINFORMATION);
}
pub fn error(text: &str) {
    message(text, MB_ICONERROR);
}

/// Runs a program as administrator, waits for its end and gives its exit code. `None`: the user
/// refused Windows' prompt.
///
/// Until it ends, nobody can change or replace its file, which any program of the user could do
/// while Windows' prompt shows.
pub fn run_elevated(program: &Path, arguments: &str) -> Result<Option<u32>> {
    let _held = File::options().read(true).share_mode(FILE_SHARE_READ).open(program)?;
    let verb = wide("runas");
    let file = wide(program);
    let arguments = wide(arguments);
    let folder = wide(program.parent().ok_or("missing program folder")?);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: owner(),
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: arguments.as_ptr(),
        lpDirectory: folder.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: the structure has its size, and its NUL-terminated strings outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let failure = io::Error::last_os_error();
        if failure.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Ok(None);
        }
        return Err(failure.into());
    }
    ensure(!info.hProcess.is_null(), "the elevated program cannot be followed")?;
    // SAFETY: a process handle given to us by SEE_MASK_NOCLOSEPROCESS, closed exactly once.
    let (ended, code) = unsafe {
        let mut code = 0;
        let ended = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &raw mut code) != 0;
        CloseHandle(info.hProcess);
        (ended, code)
    };
    ensure(ended, "the elevated program cannot be followed")?;
    Ok(Some(code))
}

pub fn process_file(id: u32) -> Result<PathBuf> {
    // SAFETY: only limited query rights are needed for the name of the service on the pipe.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if handle.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    // SAFETY: live handle, writable buffer of size UTF-16 units. Close exactly once.
    let status = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) };
    let failure = io::Error::last_os_error();
    // SAFETY: process handle successfully opened above.
    unsafe {
        CloseHandle(handle);
    }
    if status == 0 {
        return Err(failure.into());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..size as usize])))
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    // SAFETY: documented known folder, current user, no token. The result belongs to us.
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: NUL terminated shell result valid until freed with the COM allocator.
    Ok(unsafe {
        let text = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        PathBuf::from(text)
    })
}

/// Asked of Windows, not of a variable the user may change.
pub fn program_files() -> Result<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles)
}

fn shortcut() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_Programs)?.join("Rigsapp").join("Rigsapp.lnk"))
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: matches a successful CoInitializeEx in link(), on this thread.
        unsafe { CoUninitialize() }
    }
}
impl Apartment {
    fn enter() -> Result<Self> {
        // SAFETY: this installer thread uses the shell STA, no reserved argument.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        Ok(Self)
    }
}

/// The folder the user chose with Windows' own dialog; `None`: none.
pub fn choose_folder() -> Result<Option<PathBuf>> {
    let _apartment = Apartment::enter()?;
    // SAFETY: initialized COM STA; the dialog and its result are COM objects released on drop,
    // the owner is null or our window, and the path is a NUL-terminated string that belongs to
    // us, read then freed with the COM allocator.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        match dialog.Show(Some(windows::Win32::Foundation::HWND(owner()))) {
            Err(refusal) if refusal.code() == HRESULT::from_win32(ERROR_CANCELLED) => return Ok(None),
            shown => shown?,
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(PathBuf::from(text)))
    }
}

/// The shortcut on the desktop, when the user asked for one.
fn on_the_desktop() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_Desktop)?.join("RigsApp.lnk"))
}

fn link(folder: &Path, path: &Path) -> Result<()> {
    let _apartment = Apartment::enter()?;
    let parent = path.parent().ok_or("missing Programs folder")?;
    fs::create_dir_all(parent)?;
    crate::package::plain_dir(parent)?;
    if path.try_exists()? {
        ensure(fs::symlink_metadata(path)?.is_file(), "unexpected shortcut link")?;
    }
    let app = wide(folder.join(GUI));
    let dir = wide(folder);
    let temp = path.with_file_name(format!("Rigsapp-{}.lnk", std::process::id()));
    ensure(!temp.try_exists()?, "temporary shortcut already exists")?;
    let file = wide(&temp);
    // SAFETY: initialized COM STA. The link is a shell COM object, and the paths
    // are NUL terminated, live and point to our validated version directory.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(app.as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(dir.as_ptr()))?;
        link.SetIconLocation(PCWSTR(app.as_ptr()), 0)?;
        let persisted: IPersistFile = link.cast()?;
        persisted.Save(PCWSTR(file.as_ptr()), true)?;
    }
    fs::rename(&temp, path)?;
    Ok(())
}

/// `desktop`: the user has just asked for a shortcut there too. An earlier one follows the
/// version, unless they removed it since.
pub fn register(folder: &Path, version: &str, desktop: bool) -> Result<()> {
    link(folder, &shortcut()?)?;
    let there = on_the_desktop()?;
    let desktop = desktop || (registered(DESKTOP).is_some() && there.is_file());
    if desktop {
        link(folder, &there)?;
    }
    for (name, value) in [
        ("DisplayName", "RigsApp".to_owned()),
        ("DisplayVersion", label(version)),
        ("Publisher", "Rigsapp".to_owned()),
        ("DisplayIcon", folder.join(GUI).display().to_string()),
        (LOCATION, folder.display().to_string()),
        (
            "UninstallString",
            format!("\"{}\" --uninstall", folder.join(MAINTENANCE).display()),
        ),
    ]
    .into_iter()
    .chain(desktop.then(|| (DESKTOP, there.display().to_string())))
    {
        let text = wide(value);
        // SAFETY: all strings live and are NUL terminated. Only one fixed HKCU key.
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(UNINSTALL).as_ptr(),
                wide(name).as_ptr(),
                REG_SZ,
                text.as_ptr().cast(),
                (text.len() * 2) as u32,
            )
        };
        if code != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(code as i32).into());
        }
    }
    refresh_icons(&folder.join(GUI), &shortcut()?);
    Ok(())
}

/// Windows keeps the icons it has already drawn: without this, the taskbar and the Start menu
/// go on showing the icon of the version before. Both files are named, then everything is read
/// again: tried on a PC, where `ie4uinit -show` changed nothing. There is nothing to
/// check: Windows gives no answer, and an old icon is no reason to fail.
fn refresh_icons(program: &Path, shortcut: &Path) {
    for file in [program, shortcut] {
        let file = wide(file);
        // SAFETY: SHCNF_PATHW takes one NUL-terminated UTF-16 path, copied during the call.
        unsafe { SHChangeNotify(SHCNE_UPDATEITEM as i32, SHCNF_PATHW, file.as_ptr().cast(), ptr::null()) };
    }
    // SAFETY: this event takes no item: both pointers must be null.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
            ptr::null(),
            ptr::null(),
        )
    };
}

pub fn unregister() -> Result<()> {
    let path = shortcut()?;
    if let Some(parent) = path.parent()
        && parent.try_exists()?
    {
        crate::package::plain_dir(parent)?;
        if path.try_exists()? {
            fs::remove_file(&path)?;
        }
        let _ = fs::remove_dir(parent);
    }
    if registered(DESKTOP).is_some() {
        let there = on_the_desktop()?;
        if there.is_file() {
            fs::remove_file(there)?;
        }
    }
    // SAFETY: our single fixed, NUL-terminated HKCU key. RegDeleteKeyW is non-recursive.
    let code = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(UNINSTALL).as_ptr()) };
    if code != ERROR_SUCCESS && code != ERROR_FILE_NOT_FOUND {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    Ok(())
}
