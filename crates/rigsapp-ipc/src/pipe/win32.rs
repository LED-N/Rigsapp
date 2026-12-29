//! Named pipes through the Win32 API, with overlapped I/O: an operation (wait for a client,
//! read, write) is started, then the thread sleeps in `WaitForMultipleObjects` on the events
//! of all the operations running, and reads their outcome when one fires.
//!
//! The rule that keeps this sound: while an operation runs, Windows writes into its
//! `OVERLAPPED` and its buffer. Both live in a `Box` (a fixed address, like a heap object in
//! C++ that nobody moves) and are freed only once the operation is over: [`Operation::cancel`]
//! cancels it and waits for its end, and `Drop for Pipe` calls it before anything is freed.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::io;
use std::ptr;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rigsapp_core::wide;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NO_DATA, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, FALSE, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree, TRUE,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT, SetNamedPipeHandleState,
    WaitNamedPipeW,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, INFINITE, OpenProcessToken, ResetEvent, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};

use super::{Audience, ClientId, FLUSH_TIME, MAX_CLIENTS, MAX_MESSAGE_BYTES, MAX_QUEUED, ServerEvent};

/// How long a client waits for its message to be taken.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// What a client may do with a service's pipe: read, write, and change its own read mode, but
/// not make another end of it (`FILE_CREATE_PIPE_INSTANCE` is left out).
const CLIENT_ACCESS: u32 = 0x0012_019B;

/// The Windows session this process runs in.
pub fn session_id() -> io::Result<u32> {
    let mut session = 0;
    // SAFETY: our own process ID; Windows writes one u32.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(session)
}

/// A kernel handle, closed on drop.
struct Handle(HANDLE);

// SAFETY: a kernel handle is a number valid in the whole process, usable from any thread;
// `Handle` owns it alone (not Clone) and closes it once.
unsafe impl Send for Handle {}
// SAFETY: through `&Handle`, only calls that Windows allows from several threads at once are
// made (waiting on an event, setting it).
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this program opened, closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

/// A new unnamed event: `manual_reset` stays set until reset, otherwise it wakes one wait and
/// resets itself.
fn event(manual_reset: bool) -> io::Result<Handle> {
    let manual_reset = if manual_reset { TRUE } else { FALSE };
    // SAFETY: no security attributes, no name: a new event, ours to close.
    let handle = unsafe { CreateEventW(ptr::null(), manual_reset, FALSE, ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(handle))
}

fn set_event(event: &Handle) {
    // SAFETY: a live event handle.
    unsafe { SetEvent(event.0) };
}

/// How an operation ended: the bytes transferred, or the Win32 error code.
type Outcome = Result<u32, u32>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    /// Windows works on it.
    Running,
    /// Over as soon as started (a client that connected before the server waited for one).
    Over,
}

/// One overlapped operation: always boxed (see the module's documentation).
struct Operation {
    overlapped: OVERLAPPED,
    /// Manual reset, set by Windows when the operation is over.
    event: Handle,
    buffer: Vec<u8>,
    state: State,
}

// SAFETY: the raw pointers inside (the event handle in `overlapped`, the buffer Windows may be
// writing to) belong to this operation alone, and an operation moves to another thread only
// while idle (a server's first pipe, created before its thread starts).
unsafe impl Send for Operation {}

impl Operation {
    fn new(buffer: Vec<u8>) -> io::Result<Box<Self>> {
        Ok(Box::new(Self {
            overlapped: OVERLAPPED::default(),
            event: event(true)?,
            buffer,
            state: State::Idle,
        }))
    }

    /// Ready for a new operation.
    fn arm(&mut self) {
        self.overlapped = OVERLAPPED {
            hEvent: self.event.0,
            ..Default::default()
        };
        // SAFETY: a live event handle (ReadFile and WriteFile reset it too; ConnectNamedPipe
        // is not documented to).
        unsafe { ResetEvent(self.event.0) };
    }

    /// After a call that starts the operation, given what it returned.
    fn started(&mut self, succeeded: bool) -> Result<(), u32> {
        if succeeded {
            // Over already; the event is set and `poll` reads the outcome as for the others.
            self.state = State::Running;
            return Ok(());
        }
        match last_error_code() {
            // ERROR_MORE_DATA: a read over at once, the message too big for the buffer.
            ERROR_IO_PENDING | ERROR_MORE_DATA => {
                self.state = State::Running;
                Ok(())
            }
            error => Err(error),
        }
    }

    /// Running, or over but not read yet: its event will fire (or has).
    fn is_busy(&self) -> bool {
        self.state != State::Idle
    }

    /// The outcome once the operation is over (once); `None` while it runs or when idle.
    fn poll(&mut self, pipe: HANDLE) -> Option<Outcome> {
        match self.state {
            State::Idle => None,
            State::Over => {
                self.state = State::Idle;
                Some(Ok(0))
            }
            State::Running => {
                let mut bytes = 0;
                // SAFETY: `overlapped` belongs to an operation started on `pipe`; no waiting.
                let done = unsafe { GetOverlappedResult(pipe, &raw const self.overlapped, &raw mut bytes, FALSE) } != 0;
                if !done {
                    let error = last_error_code();
                    if error == ERROR_IO_INCOMPLETE {
                        return None;
                    }
                    self.state = State::Idle;
                    return Some(Err(error));
                }
                self.state = State::Idle;
                Some(Ok(bytes))
            }
        }
    }

    /// Cancels the operation if it runs, and waits until Windows is done with it.
    fn cancel(&mut self, pipe: HANDLE) {
        if self.state == State::Running {
            let mut bytes = 0;
            // SAFETY: cancels this operation only, then waits for it to end (bWait = TRUE):
            // afterwards Windows no longer touches `overlapped` or `buffer`.
            unsafe {
                CancelIoEx(pipe, &raw const self.overlapped);
                GetOverlappedResult(pipe, &raw const self.overlapped, &raw mut bytes, TRUE);
            }
        }
        self.state = State::Idle;
    }

    /// Waits at most `timeout` (`None`: as long as it takes) for the operation to end.
    fn finish(&mut self, pipe: HANDLE, timeout: Option<Duration>) -> Option<Outcome> {
        let milliseconds = timeout.map_or(INFINITE, millis);
        // SAFETY: a live event handle, owned by this operation.
        if unsafe { WaitForSingleObject(self.event.0, milliseconds) } == WAIT_TIMEOUT {
            return None;
        }
        self.poll(pipe)
    }
}

/// One end of a pipe, with its operations.
struct Pipe {
    handle: Handle,
    /// Waiting for a client (the server's end only).
    connect: Box<Operation>,
    read: Box<Operation>,
    write: Box<Operation>,
}

impl Pipe {
    fn new(handle: Handle) -> io::Result<Self> {
        Ok(Self {
            handle,
            connect: Operation::new(Vec::new())?,
            read: Operation::new(vec![0; MAX_MESSAGE_BYTES])?,
            write: Operation::new(Vec::new())?,
        })
    }

    fn raw(&self) -> HANDLE {
        self.handle.0
    }

    /// Waits for a client (server end). One that came and left before being seen is let go: the
    /// same instance waits for the next, so the pipe's name never disappears meanwhile.
    fn start_connect(&mut self) -> Result<(), u32> {
        loop {
            match self.try_connect() {
                // Each turn uses up one client: this ends.
                Err(ERROR_NO_DATA) => self.disconnect()?,
                outcome => return outcome,
            }
        }
    }

    /// Lets go of a client that left, to wait for another (server end, nothing running).
    fn disconnect(&mut self) -> Result<(), u32> {
        // SAFETY: a server end this pipe owns; none of its operations runs.
        if unsafe { DisconnectNamedPipe(self.handle.0) } == 0 {
            return Err(last_error_code());
        }
        Ok(())
    }

    fn try_connect(&mut self) -> Result<(), u32> {
        let operation = &mut self.connect;
        operation.arm();
        // SAFETY: a server end; `overlapped` is boxed and stays alive until the operation is
        // over or cancelled.
        let connected = unsafe { ConnectNamedPipe(self.handle.0, &raw mut operation.overlapped) } != 0;
        if connected {
            operation.state = State::Over;
            set_event(&operation.event);
            return Ok(());
        }
        match last_error_code() {
            ERROR_IO_PENDING => {
                operation.state = State::Running;
                Ok(())
            }
            // A client connected in between: no operation runs, the event is set by hand.
            ERROR_PIPE_CONNECTED => {
                operation.state = State::Over;
                set_event(&operation.event);
                Ok(())
            }
            error => Err(error),
        }
    }

    fn start_read(&mut self) -> Result<(), u32> {
        let operation = &mut self.read;
        operation.arm();
        let room = operation.buffer.len() as u32;
        // SAFETY: the buffer has `room` bytes, and it stays allocated and unmoved (boxed, never
        // resized) until the read is over or cancelled.
        let succeeded = unsafe {
            ReadFile(
                self.handle.0,
                operation.buffer.as_mut_ptr(),
                room,
                ptr::null_mut(),
                &raw mut operation.overlapped,
            )
        } != 0;
        operation.started(succeeded)
    }

    /// The bytes of the read that just ended with `bytes` transferred.
    fn received(&self, bytes: u32) -> Vec<u8> {
        self.read.buffer[..(bytes as usize).min(self.read.buffer.len())].to_vec()
    }

    /// Starts writing `bytes` (the previous write must be over).
    fn start_write(&mut self, bytes: Vec<u8>) -> Result<(), u32> {
        let operation = &mut self.write;
        operation.arm();
        operation.buffer = bytes;
        let length = operation.buffer.len() as u32;
        // SAFETY: the buffer stays allocated and unchanged until the write is over or
        // cancelled (it is only replaced by the next write, started after this one ended).
        let succeeded = unsafe {
            WriteFile(
                self.handle.0,
                operation.buffer.as_ptr(),
                length,
                ptr::null_mut(),
                &raw mut operation.overlapped,
            )
        } != 0;
        operation.started(succeeded)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // Before the handle is closed and the boxes freed (fields drop after this).
        let handle = self.handle.0;
        self.connect.cancel(handle);
        self.read.cancel(handle);
        self.write.cancel(handle);
    }
}

/// The current user's SID, inside the `TOKEN_USER` Windows wrote.
struct UserSid {
    /// `u64`s: aligned for `TOKEN_USER`.
    buffer: Vec<u64>,
}

impl UserSid {
    fn current() -> io::Result<Self> {
        let mut token = ptr::null_mut();
        // SAFETY: this process's pseudo-handle; `token` receives a handle closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Handle(token);
        let mut length = 0u32;
        // SAFETY: no buffer: only asks for the size needed.
        unsafe { GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &raw mut length) };
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
        // SAFETY: `buffer` has room for `length` bytes, aligned for TOKEN_USER.
        let filled = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast::<c_void>(),
                length,
                &raw mut length,
            )
        } != 0;
        if !filled {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { buffer })
    }

    fn sid(&self) -> PSID {
        // SAFETY: the buffer holds the TOKEN_USER that GetTokenInformation wrote; its SID points
        // into the same buffer, alive as long as `self`.
        unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// As text ("S-1-5-21-…"), for a security descriptor.
    fn text(&self) -> io::Result<String> {
        let mut text: *mut u16 = ptr::null_mut();
        // SAFETY: a valid SID; Windows allocates the string, freed below.
        if unsafe { ConvertSidToStringSidW(self.sid(), &raw mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated UTF-16 string from Windows, read before it is freed once.
        unsafe {
            let length = (0..).take_while(|&index| *text.add(index) != 0).count();
            let string = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast::<c_void>());
            Ok(string)
        }
    }
}

/// A security descriptor that lets only the current user in, and makes it the owner.
struct Security {
    descriptor: PSECURITY_DESCRIPTOR,
}

// SAFETY: the descriptor is a block of memory this type owns alone (freed once on drop) and
// only reads after creating it.
unsafe impl Send for Security {}

impl Security {
    fn current_user_only() -> io::Result<Self> {
        let user = UserSid::current()?.text()?;
        // O: owner; D:P a protected access list (nothing inherited) with one entry: Allow,
        // Generic All, to the user.
        Self::from_text(&format!("O:{user}D:P(A;;GA;;;{user})"))
    }

    /// For a service of the system: whoever is logged in at this PC may talk to it
    /// ([`CLIENT_ACCESS`]), and only the system may make the pipe or change it.
    fn system_for_everyone_here() -> io::Result<Self> {
        Self::from_text(&format!("O:SYD:P(A;;GA;;;SY)(A;;0x{CLIENT_ACCESS:x};;;IU)"))
    }

    fn from_text(sddl: &str) -> io::Result<Self> {
        let sddl = wide(sddl);
        let mut descriptor = ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated UTF-16; Windows allocates the descriptor, freed on
        // drop.
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                ptr::null_mut(),
            )
        } != 0;
        if !converted {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { descriptor })
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor,
            bInheritHandle: FALSE,
        }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW, freed once.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// Whether the server `audience` promises owns the object behind `handle`: the current user, or
/// Windows itself.
fn owned_as_promised(handle: HANDLE, audience: Audience) -> io::Result<bool> {
    let user = UserSid::current()?;
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: a live handle opened with READ_CONTROL (part of GENERIC_READ); Windows allocates
    // the descriptor that `owner` points into, freed below.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    // SAFETY: two valid SIDs: ours in `user`, the owner inside `descriptor`, still allocated.
    let same = unsafe {
        match audience {
            Audience::CurrentUser => EqualSid(owner, user.sid()) != 0,
            Audience::EveryoneHere => IsWellKnownSid(owner, WinLocalSystemSid) != 0,
        }
    };
    // SAFETY: allocated by GetSecurityInfo, freed once; `owner` is not used afterwards.
    unsafe { LocalFree(descriptor) };
    Ok(same)
}

/// A new instance of the server's pipe; `first`: refused if the name exists already.
fn create_instance(name: &[u16], security: &Security, first: bool) -> io::Result<Pipe> {
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let attributes = security.attributes();
    // One more instance than clients: a place is offered again before a client's is closed,
    // so the name is never free while the server runs.
    let instances = MAX_CLIENTS as u32 + 1;
    // SAFETY: `name` is NUL-terminated UTF-16; `attributes` points to a descriptor alive during
    // the call; the handle returned is ours (closed by `Pipe`).
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            instances,
            MAX_MESSAGE_BYTES as u32,
            MAX_MESSAGE_BYTES as u32,
            0,
            &raw const attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Pipe::new(Handle(handle))
}

enum Outgoing {
    Send(ClientId, Vec<u8>),
    Close(ClientId),
}

/// Hands messages to the server's thread, from any thread.
#[derive(Clone)]
pub struct Outbox {
    sender: Sender<Outgoing>,
    wake: Arc<Handle>,
}

impl Outbox {
    /// Queues `bytes` for `client`; nothing happens if it is gone.
    pub fn send(&self, client: ClientId, bytes: Vec<u8>) {
        if self.sender.send(Outgoing::Send(client, bytes)).is_ok() {
            set_event(&self.wake);
        }
    }

    /// Disconnects `client`, after what was queued before.
    pub fn close(&self, client: ClientId) {
        if self.sender.send(Outgoing::Close(client)).is_ok() {
            set_event(&self.wake);
        }
    }
}

/// The server end: its thread waits for clients and their messages until it is dropped.
pub struct PipeServer {
    stop: Arc<Handle>,
    outbox: Outbox,
    thread: Option<JoinHandle<()>>,
}

impl PipeServer {
    /// Opens the pipe `name` (refused if another program holds it) and starts serving it;
    /// `on_event` is called from the server's thread and must not block.
    pub fn start(name: &str, on_event: impl FnMut(ServerEvent) + Send + 'static) -> io::Result<Self> {
        Self::start_for(name, Audience::CurrentUser, on_event)
    }

    pub fn start_for(
        name: &str,
        audience: Audience,
        on_event: impl FnMut(ServerEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let name = wide(name);
        let security = match audience {
            Audience::CurrentUser => Security::current_user_only()?,
            Audience::EveryoneHere => Security::system_for_everyone_here()?,
        };
        // Here rather than in the thread: a name in use is reported to the caller.
        let first = create_instance(&name, &security, true)?;
        let stop = Arc::new(event(true)?);
        let wake = Arc::new(event(false)?);
        let (sender, outgoing) = mpsc::channel();
        let server = Server {
            name,
            security,
            listener: Some(first),
            connections: Vec::new(),
            next_id: 1,
            outgoing,
            on_event: Box::new(on_event),
            stopping: false,
        };
        let thread = thread::Builder::new().name("rigsapp-pipe".to_owned()).spawn({
            let stop = Arc::clone(&stop);
            let wake = Arc::clone(&wake);
            move || server.run(&stop, &wake)
        })?;
        Ok(Self {
            stop,
            outbox: Outbox { sender, wake },
            thread: Some(thread),
        })
    }

    pub fn outbox(&self) -> Outbox {
        self.outbox.clone()
    }
}

impl Drop for PipeServer {
    /// Sends what is queued (at most [`FLUSH_TIME`]), disconnects everyone, closes the pipe.
    fn drop(&mut self) {
        set_event(&self.stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Connection {
    id: ClientId,
    pipe: Pipe,
    queue: VecDeque<Vec<u8>>,
}

impl Connection {
    /// Reads the message that came in, if one did, and writes the next one queued.
    fn exchange(&mut self, on_event: &mut dyn FnMut(ServerEvent)) -> Result<(), &'static str> {
        let handle = self.pipe.raw();
        if let Some(outcome) = self.pipe.read.poll(handle) {
            match outcome {
                Ok(bytes) => {
                    on_event(ServerEvent::Message {
                        client: self.id,
                        bytes: self.pipe.received(bytes),
                    });
                    self.pipe.start_read().map_err(|_| "closed")?;
                }
                Err(ERROR_MORE_DATA) => return Err("message too big"),
                Err(_) => return Err("closed"),
            }
        }
        self.write_next()
    }

    fn write_next(&mut self) -> Result<(), &'static str> {
        let handle = self.pipe.raw();
        if let Some(Err(_)) = self.pipe.write.poll(handle) {
            return Err("closed");
        }
        if self.pipe.write.is_busy() {
            return Ok(());
        }
        if let Some(bytes) = self.queue.pop_front() {
            self.pipe.start_write(bytes).map_err(|_| "closed")?;
        }
        Ok(())
    }
}

/// What the server's thread owns.
struct Server {
    name: Vec<u16>,
    security: Security,
    /// The instance waiting for the next client; none while all the places are taken.
    listener: Option<Pipe>,
    connections: Vec<Connection>,
    next_id: u64,
    outgoing: Receiver<Outgoing>,
    on_event: Box<dyn FnMut(ServerEvent) + Send>,
    stopping: bool,
}

impl Server {
    fn run(mut self, stop: &Handle, wake: &Handle) {
        let started = self.listener.as_mut().map(Pipe::start_connect);
        if let Some(Err(error)) = started {
            self.listener = None;
            self.cannot_listen(error);
        }
        self.listen();
        loop {
            // Everything that can wake this thread: at most 2 + 1 + 2 × MAX_CLIENTS events,
            // under Windows' limit of 64.
            let mut events = vec![stop.0, wake.0];
            if let Some(listener) = self.listener.as_ref().filter(|listener| listener.connect.is_busy()) {
                events.push(listener.connect.event.0);
            }
            for connection in &self.connections {
                for operation in [&connection.pipe.read, &connection.pipe.write] {
                    if operation.is_busy() {
                        events.push(operation.event.0);
                    }
                }
            }
            // SAFETY: every handle is a live event, owned by this thread or shared with the
            // `PipeServer`, which outlives the thread; none is closed during the wait.
            let woken = unsafe { WaitForMultipleObjects(events.len() as u32, events.as_ptr(), FALSE, INFINITE) };
            if woken == WAIT_OBJECT_0 {
                self.flush();
                return;
            }
            if woken == WAIT_FAILED {
                let error = io::Error::last_os_error();
                (self.on_event)(ServerEvent::Failed(format!("cannot wait: {error}")));
                return;
            }
            // Whichever fired, everything is looked at: cheap, and fair to every client.
            self.take_outgoing();
            self.accept();
            self.exchange();
        }
    }

    /// Offers a place to the next client, if there is one and none is offered.
    fn listen(&mut self) {
        if self.stopping || self.listener.is_some() || self.connections.len() >= MAX_CLIENTS {
            return;
        }
        match create_instance(&self.name, &self.security, false) {
            Ok(mut pipe) => match pipe.start_connect() {
                Ok(()) => self.listener = Some(pipe),
                Err(error) => self.cannot_listen(error),
            },
            Err(error) => (self.on_event)(ServerEvent::Failed(format!("cannot wait for clients: {error}"))),
        }
    }

    fn cannot_listen(&mut self, error: u32) {
        let error = io::Error::from_raw_os_error(error as i32);
        (self.on_event)(ServerEvent::Failed(format!("cannot wait for clients: {error}")));
    }

    /// Turns the listener into a connection once a client came.
    fn accept(&mut self) {
        loop {
            let Some(listener) = &mut self.listener else {
                return;
            };
            let handle = listener.raw();
            let Some(outcome) = listener.connect.poll(handle) else {
                return;
            };
            let Some(mut pipe) = self.listener.take() else {
                return;
            };
            if outcome.is_err() || pipe.start_read().is_err() {
                // Gone already: the same instance waits for the next client. Closing it first
                // would free the name for a moment, and a client would find no service.
                match pipe.disconnect().and_then(|()| pipe.start_connect()) {
                    Ok(()) => self.listener = Some(pipe),
                    Err(error) => {
                        self.cannot_listen(error);
                        drop(pipe);
                        self.listen();
                    }
                }
                continue;
            }
            let id = ClientId(self.next_id);
            self.next_id += 1;
            let mut process_id = 0;
            // SAFETY: the server end of a connected pipe; Windows writes one u32.
            let known = unsafe { GetNamedPipeClientProcessId(pipe.raw(), &raw mut process_id) } != 0;
            self.connections.push(Connection {
                id,
                pipe,
                queue: VecDeque::new(),
            });
            (self.on_event)(ServerEvent::Connected {
                client: id,
                process_id: known.then_some(process_id),
            });
            // A place may have been offered only now (all were taken).
            self.listen();
        }
    }

    fn exchange(&mut self) {
        let mut gone = Vec::new();
        for connection in &mut self.connections {
            if let Err(reason) = connection.exchange(&mut *self.on_event) {
                gone.push((connection.id, reason));
            }
        }
        for (id, reason) in gone {
            self.close(id, reason);
        }
    }

    fn take_outgoing(&mut self) {
        let mut gone = Vec::new();
        while let Ok(outgoing) = self.outgoing.try_recv() {
            match outgoing {
                Outgoing::Send(id, bytes) => {
                    if let Some(connection) = self.connections.iter_mut().find(|connection| connection.id == id) {
                        if connection.queue.len() >= MAX_QUEUED {
                            gone.push((id, "not reading"));
                        } else {
                            connection.queue.push_back(bytes);
                        }
                    }
                }
                Outgoing::Close(id) => gone.push((id, "closed by the service")),
            }
        }
        for (id, reason) in gone {
            self.close(id, reason);
        }
    }

    fn close(&mut self, id: ClientId, reason: &'static str) {
        let Some(index) = self.connections.iter().position(|connection| connection.id == id) else {
            return;
        };
        let connection = self.connections.remove(index);
        // A place is offered again before this one is closed: the name never becomes free.
        self.listen();
        drop(connection);
        (self.on_event)(ServerEvent::Disconnected { client: id, reason });
    }

    /// Writes what is still queued, for at most [`FLUSH_TIME`].
    fn flush(&mut self) {
        self.stopping = true;
        let deadline = Instant::now() + FLUSH_TIME;
        self.take_outgoing();
        loop {
            let mut gone = Vec::new();
            for connection in &mut self.connections {
                if let Err(reason) = connection.write_next() {
                    gone.push((connection.id, reason));
                }
            }
            for (id, reason) in gone {
                self.close(id, reason);
            }
            let writing: Vec<HANDLE> = self
                .connections
                .iter()
                .filter(|connection| connection.pipe.write.is_busy())
                .map(|connection| connection.pipe.write.event.0)
                .collect();
            let left = deadline.saturating_duration_since(Instant::now());
            if writing.is_empty() || left.is_zero() {
                return;
            }
            // SAFETY: live events owned by this thread's connections, none closed meanwhile.
            let woken = unsafe { WaitForMultipleObjects(writing.len() as u32, writing.as_ptr(), FALSE, millis(left)) };
            if woken == WAIT_TIMEOUT || woken == WAIT_FAILED {
                return;
            }
        }
    }
}

/// The client end.
pub struct PipeClient {
    pipe: Pipe,
}

impl PipeClient {
    /// Opens the pipe `name`, waiting at most `timeout` for a free place. `NotFound`: no server.
    pub fn connect(name: &str, timeout: Duration) -> io::Result<Self> {
        Self::connect_to(name, Audience::CurrentUser, timeout)
    }

    /// The same for a server started for `audience`: refused if it is not who it should be.
    pub fn connect_to(name: &str, audience: Audience, timeout: Duration) -> io::Result<Self> {
        let access = match audience {
            Audience::CurrentUser => GENERIC_READ | GENERIC_WRITE,
            Audience::EveryoneHere => CLIENT_ACCESS,
        };
        let wide_name = wide(name);
        let deadline = Instant::now() + timeout;
        let handle = loop {
            // SAFETY: a NUL-terminated name, no security attributes nor template; the handle
            // returned is ours (closed by `Pipe`). SECURITY_IDENTIFICATION: the server may learn
            // who we are, never act as us.
            let handle = unsafe {
                CreateFileW(
                    wide_name.as_ptr(),
                    access,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                break Handle(handle);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) {
                return Err(error);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "no free place: the service has as many clients as it takes",
                ));
            }
            // SAFETY: a NUL-terminated name; waits until a place is offered or the time is up.
            unsafe { WaitNamedPipeW(wide_name.as_ptr(), millis(left)) };
        };
        let mode = PIPE_READMODE_MESSAGE;
        // SAFETY: our client end; only its read mode changes.
        if unsafe { SetNamedPipeHandleState(handle.0, &raw const mode, ptr::null(), ptr::null()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if !owned_as_promised(handle.0, audience)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the pipe belongs to another user",
            ));
        }
        Ok(Self {
            pipe: Pipe::new(handle)?,
        })
    }

    /// The server's process, when Windows tells.
    pub fn server_process_id(&self) -> Option<u32> {
        let mut process_id = 0;
        // SAFETY: a connected client end; Windows writes one u32.
        let known = unsafe { GetNamedPipeServerProcessId(self.pipe.raw(), &raw mut process_id) } != 0;
        known.then_some(process_id)
    }

    /// Sends one message, whole.
    pub fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("message too big ({} bytes, at most {MAX_MESSAGE_BYTES})", bytes.len()),
            ));
        }
        self.write(bytes)
    }

    /// `send` without the size check, to test the server's.
    #[cfg(test)]
    pub(crate) fn send_unchecked(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write(bytes)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let handle = self.pipe.raw();
        self.pipe.start_write(bytes.to_vec()).map_err(os_error)?;
        match self.pipe.write.finish(handle, Some(SEND_TIMEOUT)) {
            Some(Ok(_)) => Ok(()),
            Some(Err(error)) => Err(os_error(error)),
            None => {
                self.pipe.write.cancel(handle);
                Err(io::Error::new(io::ErrorKind::TimedOut, "the server does not read"))
            }
        }
    }

    /// The next message, waiting at most `timeout` (`None`: as long as it takes); `Ok(None)`
    /// when none came in time (the same read then goes on with the next call). `BrokenPipe`:
    /// the server closed the pipe.
    pub fn receive(&mut self, timeout: Option<Duration>) -> io::Result<Option<Vec<u8>>> {
        let handle = self.pipe.raw();
        if !self.pipe.read.is_busy() {
            self.pipe.start_read().map_err(os_error)?;
        }
        match self.pipe.read.finish(handle, timeout) {
            None => Ok(None),
            Some(Ok(bytes)) => Ok(Some(self.pipe.received(bytes))),
            Some(Err(ERROR_MORE_DATA)) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("message from the server larger than {MAX_MESSAGE_BYTES} bytes"),
            )),
            Some(Err(error)) => Err(os_error(error)),
        }
    }
}

fn os_error(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

fn last_error_code() -> u32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32
}

fn millis(duration: Duration) -> u32 {
    duration.as_millis().min(u128::from(INFINITE - 1)) as u32
}
