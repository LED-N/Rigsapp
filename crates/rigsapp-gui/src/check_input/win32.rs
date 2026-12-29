//! FFI module: Windows' Raw Input, on a thread and a hidden window of its own. No device is
//! opened and nothing is held back: Windows posts a copy of what the devices send, of the kind
//! asked for only, and stops when the test does.

#![allow(unsafe_code)]

use std::collections::HashMap;
use std::io;
use std::mem::{offset_of, size_of};
use std::ptr;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;

use rigsapp_core::raw_key::{Prefix, RawKey};
use rigsapp_hid::listing::usb_ids;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidP_GetUsageValue, HidP_GetValueCaps, HidP_Input,
};
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, HRAWINPUT, RAWHID, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTDEVICELIST, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE, RIDI_DEVICENAME, RIDI_PREPARSEDDATA,
    RIM_TYPEHID, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageTime, GetMessageW, HWND_MESSAGE, MSG, PostMessageW,
    WM_APP, WM_INPUT,
};
use windows_sys::w;

use super::{Kind, Ours, Wanted, now};
use crate::view::check::{Heard, Point, What, centred, sony_sticks};

/// The generic desktop, in HID terms, and what is on it.
const DESKTOP: u16 = 0x01;
const MOUSE: u16 = 0x02;
const JOYSTICK: u16 = 0x04;
const GAMEPAD: u16 = 0x05;
const KEYBOARD: u16 = 0x06;
const X: u16 = 0x30;
const Y: u16 = 0x31;
const Z: u16 = 0x32;
const RX: u16 = 0x33;
const RY: u16 = 0x34;
const RZ: u16 = 0x35;
/// Of `RAWKEYBOARD::Flags`.
const RELEASED: u16 = 1;
const AFTER_E0: u16 = 2;
const AFTER_E1: u16 = 4;
/// Longer than any report of a controller.
const LONGEST: usize = 4096;
/// Nobody took what was heard for this many events: the window is stuck.
const MOST_WAITING: usize = 100_000;

type Queue = Arc<Mutex<Vec<Heard>>>;

/// Listening, until dropped.
pub struct Ear {
    window: isize,
    thread: Option<JoinHandle<()>>,
    heard: Queue,
}

impl Ear {
    pub fn open(kind: Kind, wanted: Wanted) -> io::Result<Self> {
        let heard = Queue::default();
        let (tell, told) = mpsc::channel();
        let filled = heard.clone();
        let thread = std::thread::Builder::new().name("device test".into()).spawn(move || {
            match Ears::new(kind, wanted, filled) {
                Ok(mut ears) => {
                    let _ = tell.send(Ok(ears.window as isize));
                    ears.listen();
                }
                Err(error) => drop(tell.send(Err(error))),
            }
        })?;
        let window = told.recv().map_err(|_| io::Error::other("the thread stopped"))??;
        Ok(Self {
            window,
            thread: Some(thread),
            heard,
        })
    }

    pub fn take(&self) -> Vec<Heard> {
        std::mem::take(&mut *self.heard.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: the window belongs to the thread, which is there until it gets this message;
        // a window that is gone is an error, nothing else.
        let posted = unsafe { PostMessageW(self.window as HWND, WM_APP, 0, 0) };
        if posted != 0
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

/// How Windows reads the reports of a controller, and where its sticks are in them.
struct Pad {
    /// In words, for the alignment.
    parsed: Vec<u64>,
    product: u16,
    left: [Axis; 2],
    right: Option<[Axis; 2]>,
}

#[derive(Clone, Copy)]
struct Axis {
    usage: u16,
    collection: u16,
    least: i64,
    most: i64,
}

struct Device {
    ours: bool,
    pad: Option<Pad>,
}

/// What the thread keeps.
struct Ears {
    window: HWND,
    kind: Kind,
    ours: Ours,
    /// By the number Windows gives each one.
    devices: HashMap<usize, Device>,
    heard: Queue,
    first: Option<i32>,
    buffer: Vec<u64>,
}

impl Ears {
    fn new(kind: Kind, wanted: Wanted, heard: Queue) -> io::Result<Self> {
        // SAFETY: a window class every program has, no parameter; the window belongs to this
        // thread, which destroys it (`Drop`).
        let window = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ears = Self {
            window,
            kind,
            ours: Ours::among(wanted, &plugged(kind)),
            devices: HashMap::new(),
            heard,
            first: None,
            buffer: vec![0; LONGEST / size_of::<u64>()],
        };
        register(kind, window, true)?;
        Ok(ears)
    }

    fn listen(&mut self) {
        let mut message = MSG::default();
        // SAFETY: `message` outlives the call; no window given: every message of this thread.
        while unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } > 0 {
            if message.message == WM_APP {
                break;
            }
            if message.message == WM_INPUT {
                self.hear(message.lParam);
            }
            // SAFETY: a message just received; the window's own procedure frees the input.
            unsafe { DispatchMessageW(&raw const message) };
        }
    }

    fn hear(&mut self, input: LPARAM) {
        let at = now();
        // SAFETY: no parameter; the time of the message just received.
        let time = unsafe { GetMessageTime() };
        let posted = f64::from(time.wrapping_sub(*self.first.get_or_insert(time)));
        let mut size = (self.buffer.len() * size_of::<u64>()) as u32;
        // SAFETY: the buffer has `size` bytes, aligned as RAWINPUT wants; a longer report, or a
        // handle that is not one, is an error (`u32::MAX`).
        let read = unsafe {
            GetRawInputData(
                input as HRAWINPUT,
                RID_INPUT,
                self.buffer.as_mut_ptr().cast(),
                &raw mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read == u32::MAX || (read as usize) < size_of::<RAWINPUTHEADER>() {
            return;
        }
        // SAFETY: the buffer is larger than a RAWINPUT, aligned for it, and all its bytes are
        // initialised; every bit pattern is valid for these structures.
        let raw = unsafe { *self.buffer.as_ptr().cast::<RAWINPUT>() };
        let handle = raw.header.hDevice as usize;
        // Made up by a program, or by a touchpad: not a device to test.
        if handle == 0 {
            return;
        }
        let (kind, ours) = (self.kind, self.ours);
        let device = self.devices.entry(handle).or_insert_with(|| {
            let path = path_of(handle).unwrap_or_default();
            Device {
                ours: ours.is(usb_ids(&path)),
                pad: (kind == Kind::Controller).then(|| Pad::of(handle, &path)).flatten(),
            }
        });
        let ours = device.ours;
        let push = |what| {
            let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
            if heard.len() < MOST_WAITING {
                heard.push(Heard { at, posted, ours, what });
            }
        };
        match (kind, raw.header.dwType) {
            (Kind::Mouse, RIM_TYPEMOUSE) => {
                // SAFETY: the header says that the union holds a mouse's part.
                let mouse = unsafe { raw.data.mouse };
                // SAFETY: both sides of this union are plain numbers of the same size.
                let flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
                // For each button, a bit when it goes down, then one when it comes up.
                let side =
                    |first: u16| (0..5).fold(0, |bits, n| bits | (u8::from(flags & (first << (2 * n)) != 0) << n));
                push(What::Mouse {
                    moved: mouse.lLastX != 0 || mouse.lLastY != 0,
                    down: side(1),
                    up: side(2),
                });
            }
            (Kind::Keyboard, RIM_TYPEKEYBOARD) => {
                // SAFETY: the header says that the union holds a keyboard's part.
                let key = unsafe { raw.data.keyboard };
                let prefix = match key.Flags {
                    flags if flags & AFTER_E0 != 0 => Prefix::E0,
                    flags if flags & AFTER_E1 != 0 => Prefix::E1,
                    _ => Prefix::None,
                };
                push(What::Key {
                    key: RawKey {
                        keyboard: handle,
                        scan: key.MakeCode,
                        prefix,
                    },
                    down: key.Flags & RELEASED == 0,
                });
            }
            (Kind::Controller, RIM_TYPEHID) => {
                let Some(pad) = &device.pad else { return };
                // SAFETY: the header says that the union holds a report's part.
                let hid = unsafe { raw.data.hid };
                let start = offset_of!(RAWINPUT, data) + offset_of!(RAWHID, bRawData);
                let bytes = self.buffer.as_ptr().cast::<u8>();
                // SAFETY: the buffer's own bytes, all initialised, for as long as it is
                // borrowed; nothing writes to it meanwhile.
                let bytes = unsafe { std::slice::from_raw_parts(bytes, read as usize) };
                let Some(reports) = bytes.get(start..) else { return };
                for report in reports
                    .chunks_exact((hid.dwSizeHid as usize).max(1))
                    .take(hid.dwCount as usize)
                {
                    if let Some((left, right)) = pad.sticks(report) {
                        push(What::Sticks { left, right });
                    }
                }
            }
            _ => {}
        }
    }
}

impl Drop for Ears {
    fn drop(&mut self) {
        let _ = register(self.kind, self.window, false);
        // SAFETY: created by this thread, destroyed once.
        unsafe { DestroyWindow(self.window) };
    }
}

fn usages(kind: Kind) -> &'static [u16] {
    match kind {
        Kind::Mouse => &[MOUSE],
        Kind::Keyboard => &[KEYBOARD],
        Kind::Controller => &[GAMEPAD, JOYSTICK],
    }
}

/// Has Windows post what these devices send to `window`, or no longer.
fn register(kind: Kind, window: HWND, on: bool) -> io::Result<()> {
    let devices: Vec<RAWINPUTDEVICE> = usages(kind)
        .iter()
        .map(|&usage| RAWINPUTDEVICE {
            usUsagePage: DESKTOP,
            usUsage: usage,
            dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
            // Windows wants none to stop.
            hwndTarget: if on { window } else { ptr::null_mut() },
        })
        .collect();
    // SAFETY: as many structures of the size given, which outlive the call; `window` is this
    // thread's own.
    let done = unsafe {
        RegisterRawInputDevices(
            devices.as_ptr(),
            devices.len() as u32,
            size_of::<RAWINPUTDEVICE>() as u32,
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The USB IDs of the devices of this kind that are there.
fn plugged(kind: Kind) -> Vec<(u16, u16)> {
    let mut list = vec![RAWINPUTDEVICELIST::default(); 256];
    let mut count = list.len() as u32;
    // SAFETY: `list` has room for `count` structures of the size given; more of them than that
    // is an error (`u32::MAX`), and nothing is then written.
    let written = unsafe {
        GetRawInputDeviceList(
            list.as_mut_ptr(),
            &raw mut count,
            size_of::<RAWINPUTDEVICELIST>() as u32,
        )
    };
    let wanted = match kind {
        Kind::Mouse => RIM_TYPEMOUSE,
        Kind::Keyboard => RIM_TYPEKEYBOARD,
        Kind::Controller => RIM_TYPEHID,
    };
    let there = list.get(..written as usize).unwrap_or_default().iter();
    there
        .filter(|device| device.dwType == wanted)
        .filter_map(|device| usb_ids(&path_of(device.hDevice as usize)?))
        .collect()
}

fn path_of(device: usize) -> Option<String> {
    let mut path = [0_u16; 512];
    let mut length = path.len() as u32;
    // SAFETY: `path` has room for `length` characters; an unknown device is an error.
    let written = unsafe {
        GetRawInputDeviceInfoW(
            device as HANDLE,
            RIDI_DEVICENAME,
            path.as_mut_ptr().cast(),
            &raw mut length,
        )
    };
    let path = path.get(..written as usize)?;
    let end = path.iter().position(|&unit| unit == 0).unwrap_or(path.len());
    Some(String::from_utf16_lossy(&path[..end]))
}

impl Pad {
    /// `None`: no stick, or one made up by a program (its real controller is there too).
    fn of(device: usize, path: &str) -> Option<Self> {
        if !rigsapp_hid::gamepad::physical(path) {
            return None;
        }
        let mut size = 0_u32;
        // SAFETY: no buffer: only the size is written.
        unsafe { GetRawInputDeviceInfoW(device as HANDLE, RIDI_PREPARSEDDATA, ptr::null_mut(), &raw mut size) };
        let mut parsed = vec![0_u64; (size as usize).div_ceil(size_of::<u64>())];
        // SAFETY: the buffer has at least `size` bytes.
        let written = unsafe {
            GetRawInputDeviceInfoW(
                device as HANDLE,
                RIDI_PREPARSEDDATA,
                parsed.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        if written == 0 || written == u32::MAX {
            return None;
        }
        let mut values = vec![HIDP_VALUE_CAPS::default(); 128];
        let mut count = values.len() as u16;
        // SAFETY: `values` has room for `count` structures; `parsed` is what Windows wrote for
        // this device.
        let status = unsafe {
            HidP_GetValueCaps(
                HidP_Input,
                values.as_mut_ptr(),
                &raw mut count,
                parsed.as_ptr() as isize,
            )
        };
        if status != HIDP_STATUS_SUCCESS {
            return None;
        }
        values.truncate(count.into());
        let axis = |usage: u16| {
            let value = values.iter().find(|value| {
                // SAFETY: both sides of this union are plain numbers; `IsRange` says which one
                // is meant, and a single usage is at the place of a range's first.
                let range = unsafe { value.Anonymous.Range };
                let last = if value.IsRange { range.UsageMax } else { range.UsageMin };
                value.UsagePage == DESKTOP && (range.UsageMin..=last).contains(&usage)
            })?;
            let (least, most) = (i64::from(value.LogicalMin), i64::from(value.LogicalMax));
            Some(Axis {
                usage,
                collection: value.LinkCollection,
                least,
                // 65535 in two bytes reads as -1.
                most: if most <= least {
                    (1 << value.BitSize.min(32)) - 1
                } else {
                    most
                },
            })
        };
        let pair = |across, up| Some([axis(across)?, axis(up)?]);
        // Windows describes an Xbox controller itself: its triggers are on Z.
        let xbox = path.to_ascii_uppercase().contains("IG_");
        Some(Self {
            product: usb_ids(path).map_or(0, |ids| ids.1),
            left: pair(X, Y)?,
            right: if xbox {
                pair(RX, RY)
            } else {
                pair(Z, RZ).or_else(|| pair(RX, RY))
            },
            parsed,
        })
    }

    fn sticks(&self, report: &[u8]) -> Option<(Point, Option<Point>)> {
        if let Some((left, right)) = sony_sticks(self.product, report) {
            return Some((left, Some(right)));
        }
        let stick = |[across, up]: &[Axis; 2]| Some((self.value(across, report)?, -self.value(up, report)?));
        Some((stick(&self.left)?, self.right.as_ref().and_then(stick)))
    }

    fn value(&self, axis: &Axis, report: &[u8]) -> Option<f32> {
        let mut value = 0_u32;
        // SAFETY: `parsed` is what Windows wrote for this device, `report` one of its reports,
        // with its length; a report without this value is an error.
        let status = unsafe {
            HidP_GetUsageValue(
                HidP_Input,
                DESKTOP,
                axis.collection,
                axis.usage,
                &raw mut value,
                self.parsed.as_ptr() as isize,
                report.as_ptr(),
                report.len() as u32,
            )
        };
        (status == HIDP_STATUS_SUCCESS).then(|| centred(value.into(), axis.least, axis.most))
    }
}
