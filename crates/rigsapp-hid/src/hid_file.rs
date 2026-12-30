//! One HID collection, open: reads and writes of raw reports through the Win32 API, with
//! overlapped I/O (an operation is started, then waited for on its event, with a limit).
//! No thread reads: Windows keeps the last reports of an open collection until they are asked
//! for ([`QUEUED_REPORTS`]), and a waiting thread sleeps in `WaitForMultipleObjects`.
//!
//! The rule that keeps this sound, as for the local channel's pipes: while an operation runs,
//! Windows uses its `OVERLAPPED` and its buffer. Both live in a `Box`, at a fixed address, and
//! are freed only once the operation is over: [`Operation::cancel`] cancels it and waits for
//! its end, and `Drop for HidFile` calls it first.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetPreparsedData,
    HidD_SetNumInputBuffers, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, FALSE, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, TRUE, WAIT_FAILED,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

/// Input reports Windows keeps for this program until it reads them (32 by default).
const QUEUED_REPORTS: u32 = 64;

/// A device takes a report within a few milliseconds; one that hangs never does, and Windows
/// would keep the program for 5 s.
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

/// SET_FEATURE (`HID_IN_CTL_CODE(100)` in the Windows headers): `HidD_SetFeature` without its
/// wait, so that it has a limit too.
const IOCTL_HID_SET_FEATURE: u32 = 0x000B_0191;
/// SET_OUTPUT_REPORT (`HID_IN_CTL_CODE(101)`), as `HidD_SetOutputReport` sends it.
const IOCTL_HID_SET_OUTPUT_REPORT: u32 = 0x000B_0195;
/// GET_FEATURE (`HID_OUT_CTL_CODE(100)`), as `HidD_GetFeature` asks for it.
const IOCTL_HID_GET_FEATURE: u32 = 0x000B_0192;
/// GET_INPUT_REPORT (`HID_OUT_CTL_CODE(104)`), as `HidD_GetInputReport` asks for it.
const IOCTL_HID_GET_INPUT_REPORT: u32 = 0x000B_01A2;

/// One overlapped operation: always boxed (see the module's documentation).
pub(crate) struct Operation {
    overlapped: OVERLAPPED,
    /// Manual reset, set by Windows when the operation is over.
    event: OwnedHandle,
    pub(crate) buffer: Vec<u8>,
    running: bool,
}

// SAFETY: the raw pointers inside (the event in `overlapped`, the buffer Windows may be using)
// belong to this operation alone; Windows lets any thread of the process wait for an
// overlapped operation, read its outcome or cancel it (`CancelIoEx`).
unsafe impl Send for Operation {}

impl Operation {
    pub(crate) fn new(buffer: Vec<u8>) -> io::Result<Box<Self>> {
        // SAFETY: no security attributes, no name: a new event, ours to close.
        let event = unsafe { CreateEventW(ptr::null(), TRUE, FALSE, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Box::new(Self {
            overlapped: OVERLAPPED::default(),
            // SAFETY: the event was just created and nothing else owns it.
            event: unsafe { OwnedHandle::from_raw_handle(event) },
            buffer,
            running: false,
        }))
    }

    /// Starts the operation `call` makes, which gets the buffer (pointer and length) and the
    /// `OVERLAPPED`, and says whether it succeeded at once.
    pub(crate) fn start(&mut self, call: impl FnOnce(*mut u8, u32, *mut OVERLAPPED) -> bool) -> io::Result<()> {
        debug_assert!(!self.running);
        self.overlapped = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..Default::default()
        };
        // SAFETY: a live event handle.
        unsafe { ResetEvent(self.event.as_raw_handle()) };
        let length = self.buffer.len() as u32;
        if !call(self.buffer.as_mut_ptr(), length, &raw mut self.overlapped) {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        // Over already or not, its event and `outcome` say how it went.
        self.running = true;
        Ok(())
    }

    /// How the operation ended: the bytes transferred. Its event must be set.
    fn outcome(&mut self, file: HANDLE) -> io::Result<usize> {
        let mut bytes = 0;
        // SAFETY: `overlapped` belongs to an operation started on `file`; its event is set, so
        // this does not wait for long, and afterwards Windows no longer uses it.
        let succeeded = unsafe { GetOverlappedResult(file, &raw const self.overlapped, &raw mut bytes, TRUE) } != 0;
        self.running = false;
        if succeeded {
            Ok(bytes as usize)
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Cancels the operation if it runs, and waits until Windows is done with it.
    fn cancel(&mut self, file: HANDLE) {
        if !self.running {
            return;
        }
        let mut bytes = 0;
        // SAFETY: cancels this operation only, then waits for its end (bWait = TRUE).
        unsafe {
            CancelIoEx(file, &raw const self.overlapped);
            GetOverlappedResult(file, &raw const self.overlapped, &raw mut bytes, TRUE);
        }
        self.running = false;
    }

    /// The outcome, waited for at most `limit`; then the operation is cancelled.
    pub(crate) fn finish(&mut self, file: HANDLE, limit: Duration) -> io::Result<usize> {
        // SAFETY: a live event handle, owned by this operation.
        let wait = unsafe { WaitForSingleObject(self.event.as_raw_handle(), millis(limit)) };
        if wait == WAIT_OBJECT_0 {
            return self.outcome(file);
        }
        let error = match wait {
            WAIT_TIMEOUT => io::Error::new(io::ErrorKind::TimedOut, "the device did not answer in time"),
            _ => io::Error::last_os_error(),
        };
        self.cancel(file);
        Err(error)
    }
}

/// An open HID collection.
pub struct HidFile {
    file: OwnedHandle,
    /// Left running between two reads: a report that comes meanwhile is the next one read.
    read: Box<Operation>,
    write: Box<Operation>,
    /// Sizes of its reports, report ID included; 0: it has none of that kind.
    input_len: usize,
    output_len: usize,
    feature_len: usize,
}

impl HidFile {
    pub fn open(path: &str) -> io::Result<Self> {
        Self::open_access(path, GENERIC_READ | GENERIC_WRITE)
    }

    /// How long its output reports are, report ID included; 0: it takes none.
    pub fn output_len(&self) -> usize {
        self.output_len
    }

    /// The same for its feature reports.
    pub fn feature_len(&self) -> usize {
        self.feature_len
    }

    pub(crate) fn read_only(path: &str) -> io::Result<Self> {
        Self::open_access(path, GENERIC_READ)
    }

    /// Dedicated gamepad output handle. Revalidate the actual open interface
    /// after enumeration, including the report length.
    pub(crate) fn gamepad_output(path: &str, product: (u16, u16), sizes: &[u16]) -> io::Result<(Self, usize)> {
        let handle = Self::handle(path, GENERIC_WRITE)?;
        let mut attributes = HIDD_ATTRIBUTES {
            Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: the live device handle and correctly sized output structure
        // both outlive this synchronous call.
        if !unsafe { HidD_GetAttributes(handle.as_raw_handle(), &mut attributes) }
            || (attributes.VendorID, attributes.ProductID) != product
        {
            return Err(io::Error::other("unexpected gamepad identity"));
        }
        let caps = capabilities(&handle)?;
        if (caps.UsagePage, caps.Usage) != (1, 5) || !sizes.contains(&caps.OutputReportByteLength) {
            return Err(io::Error::other("unexpected gamepad output layout"));
        }
        let output_len = usize::from(caps.OutputReportByteLength);
        Ok((
            Self {
                file: handle,
                read: Operation::new(Vec::new())?,
                write: Operation::new(Vec::new())?,
                input_len: 0,
                output_len,
                feature_len: usize::from(caps.FeatureReportByteLength),
            },
            output_len,
        ))
    }

    /// Every device Rigsapp opens goes through here: none in a test, which may run on a PC where
    /// the real one is plugged in.
    pub(crate) fn handle(path: &str, access: u32) -> io::Result<OwnedHandle> {
        if rigsapp_core::user_folders::in_tests() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no real device in a test"));
        }
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated path; a plain handle to an existing device, which other
        // programs may have open too.
        let file = unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if file == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the handle was just opened and nothing else owns it.
        Ok(unsafe { OwnedHandle::from_raw_handle(file) })
    }

    /// Verify the actual handle after opening. Some receivers implement multiple
    /// unrelated protocols under one PID. A product name alone is insufficient.
    pub(crate) fn has_vendor_pair(&self, product: (u16, u16), usage: (u16, u16), ids: (u8, u8), bytes: u16) -> bool {
        use windows_sys::Win32::Devices::HumanInterfaceDevice::{
            HIDP_VALUE_CAPS, HidP_GetValueCaps, HidP_Input, HidP_Output,
        };
        let mut attrs = HIDD_ATTRIBUTES {
            Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: the live device handle and correctly sized output structure
        // both outlive this synchronous call.
        if !unsafe { HidD_GetAttributes(self.file.as_raw_handle(), &mut attrs) }
            || (attrs.VendorID, attrs.ProductID) != product
            || usage.0 < 0xff00
        {
            return false;
        }
        let Ok(caps) = capabilities(&self.file) else {
            return false;
        };
        if (caps.UsagePage, caps.Usage) != usage
            || caps.InputReportByteLength != bytes
            || caps.OutputReportByteLength != bytes
        {
            return false;
        }
        let mut desc = 0;
        // SAFETY: live handle, valid output pointer. Freed once on success below.
        if !unsafe { HidD_GetPreparsedData(self.file.as_raw_handle(), &raw mut desc) } {
            return false;
        }
        let has_id = |kind, mut n: u16, report| {
            if !(1..=512).contains(&n) {
                return false;
            }
            let mut list = vec![HIDP_VALUE_CAPS::default(); usize::from(n)];
            // SAFETY: n is the element count of list, from the same descriptor.
            // The description remains allocated for the duration of both lookups.
            let status = unsafe { HidP_GetValueCaps(kind, list.as_mut_ptr(), &raw mut n, desc) };
            status == HIDP_STATUS_SUCCESS && list.iter().take(usize::from(n)).any(|entry| entry.ReportID == report)
        };
        let found = has_id(HidP_Input, caps.NumberInputValueCaps, ids.0)
            && has_id(HidP_Output, caps.NumberOutputValueCaps, ids.1);
        // SAFETY: this is exactly the descriptor returned by HidD_GetPreparsedData.
        unsafe { HidD_FreePreparsedData(desc) };
        found
    }

    /// Descriptor access only: no read/write rights or change to the HID queue.
    pub(crate) fn report_sizes(path: &str, page: u16, usage: u16) -> io::Result<[u16; 3]> {
        let handle = Self::handle(path, 0)?;
        let caps = capabilities(&handle)?;
        if caps.UsagePage != page || caps.Usage != usage {
            return Err(io::Error::other("unexpected HID collection"));
        }
        Ok([
            caps.InputReportByteLength,
            caps.OutputReportByteLength,
            caps.FeatureReportByteLength,
        ])
    }

    /// For feature reports of `length` bytes (their ID included), and nothing else: opened with
    /// neither the right to read nor to write, so that Windows gives none of what is typed or
    /// clicked, and refuses [`read_any`] and [`HidFile::write`] here. The two feature requests
    /// need no right.
    pub fn settings_only(path: &str, length: usize) -> io::Result<Self> {
        let file = Self::handle(path, 0)?;
        let feature_len = usize::from(capabilities(&file)?.FeatureReportByteLength);
        if feature_len != length {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("its feature reports have {feature_len} bytes, not {length}"),
            ));
        }
        Ok(Self {
            file,
            read: Operation::new(Vec::new())?,
            write: Operation::new(Vec::new())?,
            input_len: 0,
            output_len: 0,
            feature_len,
        })
    }

    fn open_access(path: &str, access: u32) -> io::Result<Self> {
        let file = Self::handle(path, access)?;
        let caps = capabilities(&file)?;
        // SAFETY: a live HID handle; at worst the default number stays.
        unsafe { HidD_SetNumInputBuffers(file.as_raw_handle(), QUEUED_REPORTS) };
        let input_len = usize::from(caps.InputReportByteLength);
        Ok(Self {
            file,
            read: Operation::new(vec![0; input_len])?,
            write: Operation::new(Vec::new())?,
            input_len,
            output_len: usize::from(caps.OutputReportByteLength),
            feature_len: usize::from(caps.FeatureReportByteLength),
        })
    }

    /// Sends an output report (its ID first, 0 when the collection has none).
    pub fn write(&mut self, report: &[u8]) -> io::Result<()> {
        self.write_with_timeout(report, WRITE_TIMEOUT)
    }

    pub(crate) fn write_with_timeout(&mut self, report: &[u8], limit: Duration) -> io::Result<()> {
        self.write.buffer = padded(report, self.output_len, "output")?;
        let file = self.file.as_raw_handle();
        self.write.start(|buffer, length, overlapped| {
            // SAFETY: the buffer has `length` bytes; it and `overlapped` are boxed, and stay
            // until the write is over or cancelled (`finish`).
            unsafe { WriteFile(file, buffer, length, ptr::null_mut(), overlapped) != 0 }
        })?;
        self.write.finish(file, limit).map(|_| ())
    }

    /// Sends a feature report (its ID first, 0 when the collection has none).
    pub fn send_feature(&mut self, report: &[u8]) -> io::Result<()> {
        self.set_report(report, self.feature_len, "feature", IOCTL_HID_SET_FEATURE)
    }

    /// Sends an output report through the device's control channel. Windows gives those of
    /// [`HidFile::write`] to the device's own channel for them, when it has one: a device can let
    /// that one hang and still answer on this one.
    pub fn write_by_control(&mut self, report: &[u8]) -> io::Result<()> {
        self.set_report(report, self.output_len, "output", IOCTL_HID_SET_OUTPUT_REPORT)
    }

    fn set_report(&mut self, report: &[u8], length: usize, kind: &str, code: u32) -> io::Result<()> {
        self.write.buffer = padded(report, length, kind)?;
        let file = self.file.as_raw_handle();
        self.write.start(|buffer, length, overlapped| {
            // SAFETY: as for `write`; this request takes the report as its input buffer and
            // gives nothing back.
            unsafe {
                DeviceIoControl(
                    file,
                    code,
                    buffer.cast(),
                    length,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    overlapped,
                ) != 0
            }
        })?;
        self.write.finish(file, WRITE_TIMEOUT).map(|_| ())
    }

    /// Reads the feature report `report_id` (0 when the collection has none: left out).
    pub fn read_feature(&mut self, report_id: u8) -> io::Result<Vec<u8>> {
        let report = self.ask_report(report_id, self.feature_len, "feature", IOCTL_HID_GET_FEATURE)?;
        Ok(report.strip_prefix(&[0]).unwrap_or(&report).to_vec())
    }

    /// Asks the device for its input report `report_id`, instead of waiting for it to send one.
    pub fn read_input(&mut self, report_id: u8) -> io::Result<Vec<u8>> {
        self.ask_report(report_id, self.input_len, "input", IOCTL_HID_GET_INPUT_REPORT)
    }

    fn ask_report(&mut self, report_id: u8, length: usize, kind: &str, code: u32) -> io::Result<Vec<u8>> {
        self.write.buffer = padded(&[report_id], length, kind)?;
        let file = self.file.as_raw_handle();
        self.write.start(|buffer, length, overlapped| {
            // SAFETY: as for `write`; the same buffer names the report and takes it, as
            // `HidD_GetFeature` and `HidD_GetInputReport` do.
            unsafe {
                DeviceIoControl(
                    file,
                    code,
                    buffer.cast(),
                    length,
                    buffer.cast(),
                    length,
                    ptr::null_mut(),
                    overlapped,
                ) != 0
            }
        })?;
        let length = self.write.finish(file, WRITE_TIMEOUT)?;
        Ok(self.write.buffer[..length.min(self.write.buffer.len())].to_vec())
    }

    /// Asks Windows for the next input report, unless that is already done.
    fn ask(&mut self) -> io::Result<()> {
        if self.read.running {
            return Ok(());
        }
        let file = self.file.as_raw_handle();
        self.read.start(|buffer, length, overlapped| {
            // SAFETY: the buffer has `length` bytes, the collection's input report size; it and
            // `overlapped` are boxed, never resized, and stay until the read is over
            // (`outcome`) or cancelled (`Drop`).
            unsafe { ReadFile(file, buffer, length, ptr::null_mut(), overlapped) != 0 }
        })
    }

    /// The report that came. Without report IDs, Windows still puts a 0 first: left out.
    fn take(&mut self) -> io::Result<Vec<u8>> {
        let length = self.read.outcome(self.file.as_raw_handle())?;
        let report = &self.read.buffer[..length.min(self.read.buffer.len())];
        Ok(report.strip_prefix(&[0]).unwrap_or(report).to_vec())
    }
}

impl Drop for HidFile {
    fn drop(&mut self) {
        // Before the handle is closed and the boxes freed (fields drop after this).
        let file = self.file.as_raw_handle();
        self.read.cancel(file);
        self.write.cancel(file);
    }
}

/// The next input report of any of `files`, waited for at most `timeout`; `None` when none
/// came. A zero timeout only returns a report already there.
pub fn read_any(files: &mut [HidFile], timeout: Duration) -> io::Result<Option<Vec<u8>>> {
    // `None`: no deadline (`Duration::MAX` would overflow an `Instant`).
    let deadline = Instant::now().checked_add(timeout);
    loop {
        let mut events = Vec::with_capacity(files.len());
        let mut readable = Vec::with_capacity(files.len());
        for (index, file) in files.iter_mut().enumerate() {
            if file.input_len > 0 {
                file.ask()?;
                events.push(file.read.event.as_raw_handle());
                readable.push(index);
            }
        }
        if events.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no HID collection to read from",
            ));
        }
        let remaining = deadline.map_or(INFINITE, |deadline| {
            millis(deadline.saturating_duration_since(Instant::now()))
        });
        // SAFETY: live event handles, owned by `files` for the whole call.
        let wait = unsafe { WaitForMultipleObjects(events.len() as u32, events.as_ptr(), FALSE, remaining) };
        match wait {
            WAIT_TIMEOUT => return Ok(None),
            WAIT_FAILED => return Err(io::Error::last_os_error()),
            _ => {}
        }
        let report = files[readable[(wait - WAIT_OBJECT_0) as usize]].take()?;
        if !report.is_empty() {
            return Ok(Some(report));
        }
    }
}

/// The sizes of a collection's reports: Windows has its description already, the device is not
/// asked.
fn capabilities(file: &OwnedHandle) -> io::Result<HIDP_CAPS> {
    let mut description = Default::default();
    // SAFETY: a live HID handle; the out-pointer is a valid local.
    if !unsafe { HidD_GetPreparsedData(file.as_raw_handle(), &raw mut description) } {
        return Err(io::Error::last_os_error());
    }
    let mut caps = HIDP_CAPS::default();
    // SAFETY: `description` was given by the call above and is freed once, right after its use.
    let status = unsafe {
        let status = HidP_GetCaps(description, &raw mut caps);
        HidD_FreePreparsedData(description);
        status
    };
    if status == HIDP_STATUS_SUCCESS {
        Ok(caps)
    } else {
        Err(io::Error::other("Windows cannot read the collection's description"))
    }
}

/// `report` completed with zeros to the size Windows wants.
fn padded(report: &[u8], length: usize, kind: &str) -> io::Result<Vec<u8>> {
    // Zeros too many: a command written for a newer sister of the device.
    let too_long = report
        .get(length..)
        .is_some_and(|rest| rest.iter().any(|byte| *byte != 0));
    if too_long || length == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "a report of {} bytes, while the collection takes {kind} reports of {length}",
                report.len()
            ),
        ));
    }
    let mut padded = report.to_vec();
    padded.resize(length, 0);
    Ok(padded)
}

/// In milliseconds, rounded up (so as not to wake up just before a deadline, again and again).
fn millis(duration: Duration) -> u32 {
    u32::try_from(duration.as_nanos().div_ceil(1_000_000))
        .unwrap_or(INFINITE - 1)
        .min(INFINITE - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_reports_and_refuses_longer_ones() {
        assert_eq!(padded(&[0x10, 0xFF], 4, "output").unwrap(), [0x10, 0xFF, 0, 0]);
        assert_eq!(padded(&[1, 2], 2, "output").unwrap(), [1, 2]);
        assert_eq!(padded(&[1, 2, 0, 0], 3, "output").unwrap(), [1, 2, 0]);
        let refused = padded(&[1, 2, 3], 2, "feature").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidInput);
        // A collection without reports of that kind takes none.
        assert!(padded(&[1], 0, "output").is_err());
    }

    #[test]
    fn waits_are_rounded_up() {
        assert_eq!(millis(Duration::ZERO), 0);
        assert_eq!(millis(Duration::from_micros(1)), 1);
        assert_eq!(millis(Duration::from_millis(1000)), 1000);
        assert_eq!(millis(Duration::MAX), INFINITE - 1);
    }

    #[test]
    fn a_device_that_is_not_there_is_an_error() {
        let path = r"\\?\HID#RIGSAPP_TEST#0#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert!(HidFile::open(path).is_err());
        assert!(HidFile::settings_only(path, 91).is_err());
    }
}
