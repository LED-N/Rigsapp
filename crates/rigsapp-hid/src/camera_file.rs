//! Webcams as Windows' camera driver (`usbvideo.sys`) shows them: which ones are plugged in,
//! their settings (kernel streaming properties, the ones the "Video Capture Filter" window of
//! older programs changes), and word of those that come and go.
//!
//! A camera's settings are asked for on a handle of their own: no video is started (its light
//! stays off), and a program that is filming keeps the camera. What the requests say is built
//! and read by `rigsapp_devices::webcam`; here they are only carried.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::ptr;
use std::time::Duration;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL,
    CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS,
    HCMNOTIFICATION,
};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::GUID;

use crate::hid_file::{HidFile, Operation};
use crate::pnp::{self, Node};

/// `KSCATEGORY_VIDEO_CAMERA`: cameras that film in colour (not the infrared one of Windows
/// Hello, nor a capture card's sound).
const VIDEO_CAMERA: GUID = GUID::from_u128(0xe5323777_f976_4f5b_9b55_b94699c46e44);

/// `IOCTL_KS_PROPERTY` in the Windows headers.
const IOCTL_KS_PROPERTY: u32 = 0x002F_0003;

/// A setting takes a few milliseconds; a camera that hangs never answers.
const LIMIT: Duration = Duration::from_secs(2);

/// A webcam plugged in, from what Windows already knows: it is not opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    pub path: String,
    pub name: Option<String>,
    /// The USB device it is part of (`USB\VID_046D&PID_0942\…`); `None`: not a USB camera.
    pub usb_device: Option<String>,
}

/// The webcams plugged in, USB ones first. Capture cards inside the PC, which Windows lists
/// with them (Elgato HD60 Pro), are left out: they film no one.
pub fn cameras() -> io::Result<Vec<CameraInfo>> {
    let cameras = pnp::interface_paths(&VIDEO_CAMERA)?.into_iter().filter_map(|path| {
        let node = Node::of_path(&path);
        if node.and_then(Node::instance_id).is_some_and(|id| is_card(&id)) {
            return None;
        }
        // The camera, then the USB device it is an interface of (which may be the same one).
        let usb = std::iter::successors(node, |node| node.parent())
            .take(3)
            .filter_map(|node| Some((node, node.instance_id()?)))
            .find(|(_, id)| {
                let id = id.to_ascii_uppercase();
                id.starts_with(r"USB\VID_") && !id.contains("&MI_")
            });
        Some(CameraInfo {
            name: node
                .and_then(Node::friendly_name)
                .or_else(|| usb.as_ref().and_then(|(device, _)| device.reported_name()))
                .or_else(|| pnp::interface_name(&path)),
            usb_device: usb.map(|(_, id)| id),
            path,
        })
    });
    let mut cameras: Vec<CameraInfo> = cameras.collect();
    cameras.sort_by_key(|camera| camera.usb_device.is_none());
    Ok(cameras)
}

/// Whether this device is itself a PCI card. A laptop's built-in camera that is not USB hangs
/// below one, under another name.
fn is_card(instance: &str) -> bool {
    instance.get(..4).is_some_and(|bus| bus.eq_ignore_ascii_case(r"PCI\"))
}

/// A camera's settings, open.
pub struct CameraFile {
    file: OwnedHandle,
    /// The answer's buffer.
    answer: Box<Operation>,
    /// Kept here while a request runs: Windows reads it where it is.
    request: Vec<u8>,
}

impl CameraFile {
    pub fn open(path: &str) -> io::Result<Self> {
        Ok(Self {
            file: HidFile::handle(path, GENERIC_READ | GENERIC_WRITE)?,
            answer: Operation::new(Vec::new())?,
            request: Vec::new(),
        })
    }

    /// Sends one property request with its data (what to set, or room for the answer), and
    /// returns the data as the driver leaves it.
    pub fn property(&mut self, request: &[u8], data: &[u8]) -> io::Result<Vec<u8>> {
        self.request = request.to_vec();
        self.answer.buffer = data.to_vec();
        let file = self.file.as_raw_handle();
        let request = &self.request;
        self.answer.start(|buffer, length, overlapped| {
            // SAFETY: the request and the buffer have the lengths given; both belong to `self`,
            // are not touched meanwhile, and stay until the operation is over or cancelled
            // (`finish`, below, before this function returns), as does the boxed `overlapped`.
            unsafe {
                DeviceIoControl(
                    file,
                    IOCTL_KS_PROPERTY,
                    request.as_ptr().cast(),
                    request.len() as u32,
                    buffer.cast(),
                    length,
                    ptr::null_mut(),
                    overlapped,
                ) != 0
            }
        })?;
        let written = self.answer.finish(file, LIMIT)?;
        let mut answer = std::mem::take(&mut self.answer.buffer);
        answer.truncate(written);
        Ok(answer)
    }
}

type Notify = Box<dyn Fn() + Send + Sync>;

/// Calls a function each time a webcam is plugged in or unplugged, until dropped. Windows wakes
/// it: nothing is polled.
pub struct CameraWatch {
    registration: HCMNOTIFICATION,
    /// What Windows gives back to [`changed`]: freed after the registration.
    notify: *mut Notify,
}

// SAFETY: the registration may be ended from any thread, and the function it calls is Send and
// Sync; this type owns both alone.
unsafe impl Send for CameraWatch {}

impl CameraWatch {
    /// `notify` is called on a thread of Windows': it must only pass the news on.
    pub fn start(notify: impl Fn() + Send + Sync + 'static) -> io::Result<Self> {
        let notify = Box::into_raw(Box::new(Box::new(notify) as Notify));
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            Flags: 0,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            Reserved: 0,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                    ClassGuid: VIDEO_CAMERA,
                },
            },
        };
        let mut registration: HCMNOTIFICATION = Default::default();
        // SAFETY: a filled filter and a valid out-pointer; `notify` lives until the registration
        // has ended (`drop`), or is freed below when there is none.
        let result = unsafe {
            CM_Register_Notification(
                &raw const filter,
                notify.cast_const().cast(),
                Some(changed),
                &raw mut registration,
            )
        };
        if result != CR_SUCCESS {
            // SAFETY: made by `Box::into_raw` above; without a registration nobody else has it.
            drop(unsafe { Box::from_raw(notify) });
            return Err(io::Error::other(format!("cannot watch the webcams (error {result})")));
        }
        Ok(Self { registration, notify })
    }
}

impl Drop for CameraWatch {
    fn drop(&mut self) {
        // SAFETY: our own registration, ended once. This waits for a call under way, so nobody
        // uses `notify` afterwards; it comes from `Box::into_raw` and is freed once.
        unsafe {
            CM_Unregister_Notification(self.registration);
            drop(Box::from_raw(self.notify));
        }
    }
}

unsafe extern "system" fn changed(
    _registration: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL {
        // SAFETY: the pointer given to CM_Register_Notification, alive until it is unregistered.
        let notify = unsafe { &*context.cast::<Notify>() };
        notify();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_card_is_no_webcam() {
        assert!(is_card(r"PCI\VEN_12AB&DEV_0380&SUBSYS_00061CFA\4&1"));
        assert!(!is_card(r"USB\VID_046D&PID_0942&MI_00\6&1"));
        assert!(!is_card("PC"));
    }

    /// Reads the database only: no camera is opened. Any PC has the cameras it has.
    #[test]
    fn every_camera_listed_has_a_path() {
        for camera in cameras().unwrap() {
            assert!(camera.path.starts_with(r"\\?\"), "{camera:?}");
        }
        drop(CameraWatch::start(|| {}).unwrap());
    }
}
