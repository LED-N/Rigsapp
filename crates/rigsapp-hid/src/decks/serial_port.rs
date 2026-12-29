//! Serial ports, for the decks that are one (Loupedeck, Razer Stream Controller) and for
//! the dongle of two Sony headsets.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3). Reads and writes
//! are overlapped, by the same [`Operation`] as the HID collections.

#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::Communication::{
    COMMTIMEOUTS, DCB, GetCommState, NOPARITY, ONESTOPBIT, SetCommState, SetCommTimeouts,
};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::core::GUID;

use super::loupedeck::{GOODBYE, GREETED, GREETING};
use crate::hid_file::{HidFile, Operation};
use crate::pnp;
use crate::transport::{Transport, TransportError};

/// The class of every serial port (`GUID_DEVINTERFACE_COMPORT`).
const PORTS: GUID = GUID::from_u128(0x86e0d1e0_8089_11d0_9ce4_08003e301f73);

/// A picture of 16 KB goes in a few milliseconds.
const WRITE: Duration = Duration::from_secs(2);
const GREET: Duration = Duration::from_secs(1);

pub fn paths() -> io::Result<Vec<String>> {
    pnp::interface_paths(&PORTS)
}

pub struct Port {
    file: OwnedHandle,
    read: Box<Operation>,
    write: Box<Operation>,
    /// Read while waiting for the greeting.
    early: Vec<u8>,
}

/// The two sides of a port, once the deck has answered.
pub fn open(path: &str) -> Result<(Port, Port), TransportError> {
    let file = HidFile::handle(path, GENERIC_READ | GENERIC_WRITE)?;
    set_up(&file, 256_000)?;
    let mut read = Port::new(file)?;
    let mut write = Port::new(read.file.try_clone()?)?;
    if !read.greet(&mut write)? {
        // Left in the middle of a conversation by a program that stopped: ended first.
        write.send(GOODBYE)?;
        if !read.greet(&mut write)? {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the deck did not answer").into());
        }
    }
    Ok((write, read))
}

/// A port nobody has to be greeted on.
pub(crate) fn open_at(path: &str, baud: u32) -> Result<Port, TransportError> {
    let file = HidFile::handle(path, GENERIC_READ | GENERIC_WRITE)?;
    set_up(&file, baud)?;
    Ok(Port::new(file)?)
}

fn set_up(file: &OwnedHandle, baud: u32) -> io::Result<()> {
    let mut state = DCB {
        DCBlength: size_of::<DCB>() as u32,
        ..Default::default()
    };
    // SAFETY: a live handle and a local of the size it says.
    if unsafe { GetCommState(file.as_raw_handle(), &raw mut state) } == 0 {
        return Err(io::Error::last_os_error());
    }
    state.BaudRate = baud;
    state.ByteSize = 8;
    state.Parity = NOPARITY;
    state.StopBits = ONESTOPBIT;
    // Binary, the "ready" lines on, no flow control.
    const BINARY: u32 = 1;
    const DTR: u32 = 1 << 4;
    const RTS: u32 = 1 << 12;
    state._bitfield = BINARY | DTR | RTS;
    // A read ends as soon as something came, a write when all is gone.
    let timeouts = COMMTIMEOUTS {
        ReadIntervalTimeout: u32::MAX,
        ReadTotalTimeoutMultiplier: u32::MAX,
        ReadTotalTimeoutConstant: u32::MAX - 1,
        WriteTotalTimeoutMultiplier: 0,
        WriteTotalTimeoutConstant: 0,
    };
    // SAFETY: a live handle, and two locals that outlive the calls.
    let set = unsafe {
        SetCommState(file.as_raw_handle(), &raw const state) != 0
            && SetCommTimeouts(file.as_raw_handle(), &raw const timeouts) != 0
    };
    if set { Ok(()) } else { Err(io::Error::last_os_error()) }
}

impl Port {
    fn new(file: OwnedHandle) -> io::Result<Self> {
        Ok(Self {
            file,
            read: Operation::new(Vec::new())?,
            write: Operation::new(Vec::new())?,
            early: Vec::new(),
        })
    }

    /// Whether the deck answers the greeting.
    fn greet(&mut self, write: &mut Self) -> io::Result<bool> {
        write.send(GREETING)?;
        let deadline = Instant::now() + GREET;
        let mut answer = Vec::new();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(more) = self.take(left)? else { break };
            answer.extend(more);
            if let Some(at) = answer.windows(GREETED.len()).position(|text| text == GREETED) {
                self.early = answer.split_off(at);
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        let file = self.file.as_raw_handle();
        self.write.buffer = data.to_vec();
        self.write.start(|buffer, length, overlapped| {
            // SAFETY: the buffer has `length` bytes; it and `overlapped` are boxed, and stay
            // until the write is over or cancelled (`finish`).
            unsafe { WriteFile(file, buffer, length, ptr::null_mut(), overlapped) != 0 }
        })?;
        self.write.finish(file, WRITE).map(|_| ())
    }

    /// What comes next, waited for at most `timeout`.
    fn take(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let file = self.file.as_raw_handle();
        self.read.buffer = vec![0; 256];
        self.read.start(|buffer, length, overlapped| {
            // SAFETY: as for `send`; the read is over or cancelled when `finish` returns.
            unsafe { ReadFile(file, buffer, length, ptr::null_mut(), overlapped) != 0 }
        })?;
        match self.read.finish(file, timeout) {
            Ok(0) => Ok(None),
            Ok(length) => Ok(Some(self.read.buffer[..length].to_vec())),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Transport for Port {
    fn can_write(&self, _: u8) -> bool {
        true
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        Ok(self.send(report)?)
    }

    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        if !self.early.is_empty() {
            return Ok(Some(std::mem::take(&mut self.early)));
        }
        self.take(timeout)
            .map_err(|error| TransportError::Disconnected(error.to_string()))
    }
}
