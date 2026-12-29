//! The helper itself: a Windows service that answers on its pipe, and sleeps unless a fan is
//! driven.
//!
//! FFI module: one of the few places allowed to use `unsafe`.

#![allow(unsafe_code)]

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::io;
use std::ptr;
use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use rigsapp_core::wide;
use rigsapp_ipc::pipe::{Audience, PipeServer, ServerEvent};
use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_POWEREVENT, SERVICE_ACCEPT_PRESHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_POWEREVENT, SERVICE_CONTROL_PRESHUTDOWN, SERVICE_CONTROL_STOP,
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING,
    SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};

use crate::keeper::{Keeper, TICK};
use crate::machine::Pc;
use crate::messages::{PIPE, Reply, Request, VERSION};

/// The service's name for Windows.
pub const NAME: &str = "RigsappFans";
/// Beside the program: only an administrator writes there.
pub const KEPT: &str = "fans-before.json";

/// `PBT_APMSUSPEND` and `PBT_APMRESUMEAUTOMATIC` of winuser.h.
const SUSPENDS: u32 = 0x0004;
const RESUMED: u32 = 0x0012;

enum News {
    Pipe(ServerEvent),
    /// The sender is dropped once done: Windows waits before it sleeps.
    Suspends(Sender<()>),
    Resumed,
    Stop,
}

static NEWS: OnceLock<Sender<News>> = OnceLock::new();

/// Called by Windows only: gives the thread to its service manager.
pub fn run() -> io::Result<()> {
    let mut name = wide(NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: a table ended by an empty entry, alive until the call returns (when the service
    // has stopped).
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let (sender, news) = mpsc::channel();
    let _ = NEWS.set(sender.clone());
    let name = wide(NAME);
    // SAFETY: a NUL-terminated name, and a handler that lives as long as the program.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), ptr::null()) };
    if handle.is_null() {
        return;
    }
    report(handle, SERVICE_START_PENDING);
    let outcome = serve(
        &sender,
        &news,
        || report(handle, SERVICE_RUNNING),
        || report(handle, SERVICE_STOP_PENDING),
    );
    if outcome.is_err() {
        // Left without `SERVICE_STOPPED`, Windows starts it again.
        std::process::exit(1);
    }
    report(handle, SERVICE_STOPPED);
}

fn report(handle: SERVICE_STATUS_HANDLE, state: u32) {
    let waits = matches!(state, SERVICE_START_PENDING | SERVICE_STOP_PENDING);
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN | SERVICE_ACCEPT_POWEREVENT
        } else {
            0
        },
        dwWaitHint: if waits { 10_000 } else { 0 },
        ..Default::default()
    };
    // SAFETY: the handle Windows gave for this service, and a status read during the call.
    unsafe { SetServiceStatus(handle, &raw const status) };
}

unsafe extern "system" fn control(code: u32, event: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    let Some(news) = NEWS.get() else { return NO_ERROR };
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_PRESHUTDOWN => {
            let _ = news.send(News::Stop);
        }
        SERVICE_CONTROL_POWEREVENT if event == SUSPENDS => {
            let (done, wait) = mpsc::channel();
            let _ = news.send(News::Suspends(done));
            let _ = wait.recv_timeout(TICK);
        }
        SERVICE_CONTROL_POWEREVENT if event == RESUMED => {
            let _ = news.send(News::Resumed);
        }
        SERVICE_CONTROL_POWEREVENT | SERVICE_CONTROL_INTERROGATE => {}
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    }
    NO_ERROR
}

fn serve(
    sender: &Sender<News>,
    news: &mpsc::Receiver<News>,
    ready: impl FnOnce(),
    stopping: impl FnOnce(),
) -> io::Result<()> {
    let file = std::env::current_exe()?.with_file_name(KEPT);
    let mut keeper = Keeper::new(Pc::open(file), Instant::now());
    let events = sender.clone();
    let server = PipeServer::start_for(PIPE, Audience::EveryoneHere, move |event| {
        let _ = events.send(News::Pipe(event));
    })?;
    let outbox = server.outbox();
    ready();
    // Those that asked for speeds or lights: gone, everything is given back at once.
    let mut drivers = BTreeSet::new();
    loop {
        let next = if keeper.idle() {
            news.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            news.recv_timeout(TICK)
        };
        match next {
            Ok(News::Pipe(ServerEvent::Message { client, bytes })) => {
                let reply = match serde_json::from_slice::<Request>(&bytes) {
                    Ok(request) => {
                        if matches!(request, Request::Set { .. } | Request::Light { .. }) {
                            drivers.insert(client);
                        }
                        keeper.answer(&request, Instant::now())
                    }
                    Err(_) => Reply {
                        version: VERSION,
                        problem: Some("unknown request".to_owned()),
                        ..Default::default()
                    },
                };
                if let Ok(bytes) = serde_json::to_vec(&reply) {
                    outbox.send(client, bytes);
                }
            }
            Ok(News::Pipe(ServerEvent::Disconnected { client, .. })) => {
                if drivers.remove(&client) && drivers.is_empty() {
                    keeper.release_all();
                }
            }
            Ok(News::Pipe(ServerEvent::Failed(problem))) => {
                keeper.release_all();
                return Err(io::Error::other(problem));
            }
            Ok(News::Pipe(ServerEvent::Connected { .. })) => {}
            Ok(News::Suspends(done)) => {
                keeper.release_all();
                drop(done);
            }
            Ok(News::Resumed) => keeper.machine().woke_up(),
            Ok(News::Stop) | Err(RecvTimeoutError::Disconnected) => {
                stopping();
                // Another program may be reading the sensors at this very moment.
                for _ in 0..5 {
                    keeper.release_all();
                    if keeper.idle() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                return Ok(());
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        keeper.tick(Instant::now());
    }
}
