//! Thread-affine, opaque handles. The only caller of the ABI is this worker.
//! The C++ layer never retains a pointer into Rust memory.
#![allow(unsafe_code)]
use std::ffi::c_void;
use std::ptr::NonNull;

use rigsapp_core::gamepad::{Family, MAX_METERS, Meter, Output, Profile, State, Status};
use rigsapp_hid::gamepad::Frame;
use rigsapp_hid::listing::Collection;

type Handle = *mut c_void;
unsafe extern "C" {
    fn rigs_bus() -> bool;
    fn rigs_start() -> Handle;
    fn rigs_stop(owner: Handle);
    fn rigs_reset_paths();
    fn rigs_path(pid: u16, path: *const u16) -> bool;
    fn rigs_configure(owner: Handle, words: *const u32, count: u32) -> bool;
    fn rigs_sync(owner: Handle, shared: bool) -> i32;
    fn rigs_meter(owner: Handle, out: *mut i32, capacity: u32) -> u32;
    fn rigs_other_start(owner: Handle) -> Handle;
    fn rigs_other_stop(target: Handle);
    fn rigs_other_reset(target: Handle);
    fn rigs_other_feed(
        owner: Handle,
        target: Handle,
        buttons: u16,
        axes: *const i16,
        extra: u8,
        sensors: *const i16,
        battery: i32,
    ) -> i32;
    fn rigs_wgi_start() -> Handle;
    fn rigs_wgi_stop(source: Handle);
    fn rigs_wgi_list(source: Handle, ids: *mut u64, capacity: u32) -> i32;
    fn rigs_wgi_read(source: Handle, id: u64, axes: *mut i16, battery: *mut i32) -> i32;
    #[cfg(test)]
    fn rigs_test_surface(owner: Handle) -> bool;
    fn rigs_wgi_vibrate(source: Handle, id: u64, motors: u16);
    #[cfg(test)]
    fn rigs_test_edges() -> u32;
    #[cfg(test)]
    fn rigs_test_motion(owner: Handle, axes: *const i16, pointer: *mut i32) -> u32;
    #[cfg(test)]
    fn rigs_test_pair() -> i32;
    #[cfg(test)]
    fn rigs_test(owner: Handle, buttons: u16, axes: *mut i16) -> u16;
}

pub fn foreground_pid() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    // SAFETY: the foreground handle is borrowed, the process ID output is writable.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &raw mut pid);
    }
    pid
}

pub fn driver_present() -> bool {
    // SAFETY: no arguments, passive bus interface enumeration only.
    unsafe { rigs_bus() }
}

pub struct Native(NonNull<c_void>);
impl Native {
    pub fn new() -> Result<Self, State> {
        // SAFETY: constructs an empty manager. No device is opened until sync.
        NonNull::new(unsafe { rigs_start() })
            .map(Self)
            .ok_or(State::WorkerError)
    }

    pub fn configure(&mut self, profile: &Profile) -> Result<(), State> {
        profile.validate().map_err(|_| State::InvalidSettings)?;
        let mut words = Vec::with_capacity(76);
        let packed = |b: rigsapp_core::gamepad::Binding| {
            if profile.output == Output::Desktop {
                b.desktop().0
            } else {
                b.0
            }
        };
        words.extend([
            match profile.output {
                Output::Xbox => 0,
                Output::DualShock => 1,
                Output::Desktop => 2,
            },
            u32::from(profile.rumble),
        ]);
        words.extend(profile.buttons.map(packed));
        words.extend(profile.back.map(packed));
        for pad in profile.pads {
            words.extend([
                u32::from(pad.mode),
                u32::from(pad.invert),
                u32::from(pad.speed),
                u32::from(pad.four_way),
                packed(pad.click),
                packed(pad.touch),
            ]);
            words.extend(pad.directions.map(packed));
        }
        for t in profile.triggers {
            words.extend([
                u32::from(t.dual),
                u32::from(t.press),
                u32::from(t.release),
                u32::from(t.haptic),
                packed(t.full),
            ]);
        }
        for s in profile.sticks {
            words.extend([u32::from(s.mode), u32::from(s.inner), u32::from(s.outer)]);
        }
        words.extend(profile.desktop.modes.map(u32::from));
        words.push(profile.desktop.speed.into());
        words.extend(profile.desktop.actions.map(packed));
        words.extend([
            profile.sony.touch.into(),
            profile.sony.speed.into(),
            packed(profile.sony.click),
            packed(profile.sony.mic),
            profile.sony.motion.into(),
        ]);
        // SAFETY: a live manager and count-checked array of u32 read synchronously.
        if unsafe { rigs_configure(self.0.as_ptr(), words.as_ptr(), words.len() as u32) } {
            Ok(())
        } else {
            Err(State::WorkerError)
        }
    }

    pub fn sync<'a>(
        &mut self,
        devices: impl Iterator<Item = &'a Collection>,
        shared: bool,
        classic: bool,
    ) -> Result<(), State> {
        // SAFETY: path cache is thread local. One instance on the worker thread.
        unsafe {
            rigs_reset_paths();
        }
        use rigsapp_hid::gamepad;
        for device in devices.filter(|d| {
            if classic {
                gamepad::classic(d) && gamepad::physical(&d.path)
            } else {
                gamepad::valve(d)
            }
        }) {
            let path: Vec<_> = device.path.encode_utf16().chain([0]).collect();
            // SAFETY: NUL terminated UTF-16, copied before returning.
            if !unsafe { rigs_path(device.product_id, path.as_ptr()) } {
                return Err(State::WorkerError);
            }
        }
        // SAFETY: exclusive use of a valid manager. Responds with GameModeOutcome.
        match unsafe { rigs_sync(self.0.as_ptr(), shared) } {
            0 | 1 => Ok(()),
            2 => Err(State::Blocked),
            3 => Err(State::NoDriver),
            _ => Err(State::WorkerError),
        }
    }

    pub fn meter(&self, status: &mut Status, classic: bool) {
        let mut rows = [[0_i32; 9]; MAX_METERS];
        // SAFETY: the manager writes nine i32s for at most MAX_METERS rows
        // synchronously and never keeps the pointer. The arrays are contiguous.
        let count = unsafe { rigs_meter(self.0.as_ptr(), rows.as_mut_ptr().cast(), MAX_METERS as u32) };
        status.count = count.min(u16::MAX as u32) as u16;
        for data in rows.into_iter().take(count as usize) {
            if data[8] != 0 {
                status.state = State::Shared;
            } else if status.state != State::Shared {
                status.state = State::Active;
            }
            status.push_meter(Meter {
                family: if classic { Family::Classic } else { Family::Steam },
                buttons: data[7] as u16,
                battery: u8::try_from(data[6]).ok().filter(|v| *v <= 100),
                levels: std::array::from_fn(|i| ((data[i].clamp(-32768, 32767) * 100) / 32767) as i16),
            });
        }
    }

    pub fn target(&self) -> Result<Target, State> {
        // SAFETY: constructs an independently owned virtual target, copying the platform.
        NonNull::new(unsafe { rigs_other_start(self.0.as_ptr()) })
            .map(Target)
            .ok_or(State::Blocked)
    }

    pub fn feed(&self, target: &mut Target, frame: &Frame) -> Result<u16, State> {
        let samples = frame.sensors.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        // SAFETY: both handles are live. The call borrows six axes and, only if
        // non-null, a thirteen-element motion/contact sample for its duration.
        let result = unsafe {
            rigs_other_feed(
                self.0.as_ptr(),
                target.0.as_ptr(),
                frame.buttons,
                frame.axes.as_ptr(),
                frame.extra,
                samples,
                frame.battery.map_or(-1, i32::from),
            )
        };
        result.try_into().map_err(|_| State::WorkerError)
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: sole owner. Synchronously joins readers and restores desktop behaviour.
        unsafe {
            rigs_stop(self.0.as_ptr());
        }
    }
}
pub struct Target(NonNull<c_void>);
impl Target {
    pub fn reset(&mut self) {
        // SAFETY: this worker owns the live object until Drop.
        unsafe { rigs_other_reset(self.0.as_ptr()) }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        // SAFETY: uniquely owned virtual controller.
        unsafe {
            rigs_other_stop(self.0.as_ptr());
        }
    }
}

pub struct WindowsInput(NonNull<c_void>);
impl WindowsInput {
    pub fn new() -> Result<Self, State> {
        // SAFETY: owned WinRT apartment on this thread, balanced in Drop.
        NonNull::new(unsafe { rigs_wgi_start() })
            .map(Self)
            .ok_or(State::WorkerError)
    }
    pub fn list(&mut self) -> Result<Vec<u64>, State> {
        let mut ids = [0u64; 16];
        // SAFETY: the capacity matches the length of the array.
        let len = unsafe { rigs_wgi_list(self.0.as_ptr(), ids.as_mut_ptr(), ids.len() as u32) };
        ids.get(..len as usize)
            .map(|ids| ids.to_vec())
            .ok_or(State::WorkerError)
    }
    pub fn read(&mut self, id: u64) -> Option<Frame> {
        let mut axes = [0; 6];
        let mut battery = -1;
        // SAFETY: checked slot ID. Six signed axes and a battery value are writable.
        let bits = unsafe { rigs_wgi_read(self.0.as_ptr(), id, axes.as_mut_ptr(), &raw mut battery) };
        let bits = u32::try_from(bits).ok()?;
        Some(Frame {
            axes,
            buttons: bits as u16,
            extra: ((bits >> 16) & 15) as u8,
            battery: u8::try_from(battery).ok().filter(|v| *v <= 100),
            sensors: None,
        })
    }
    pub fn vibrate(&mut self, id: u64, motors: u16) {
        // SAFETY: checked slot lookup and two packed motor levels.
        unsafe {
            rigs_wgi_vibrate(self.0.as_ptr(), id, motors);
        }
    }
}
impl Drop for WindowsInput {
    fn drop(&mut self) {
        // SAFETY: this opaque owner cannot be sent to a different thread.
        unsafe {
            rigs_wgi_stop(self.0.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn driverless_desktop_axes_convert_to_directions_clicks_and_pointer_motion() {
        let profile = Profile {
            output: Output::Desktop,
            ..Profile::default()
        };
        let mut controller = Native::new().unwrap();
        controller.configure(&profile).unwrap();
        let target = controller.target().unwrap();
        let mut pointer = [0; 2];
        let axes = [0_i16, 32767, 32767, 0, 0, 32767];
        // SAFETY: six readable axes, two writable pointer offsets, no OS events.
        let buttons = unsafe { rigs_test_motion(controller.0.as_ptr(), axes.as_ptr(), pointer.as_mut_ptr()) };
        assert_eq!(buttons, 1 | (1 << 9));
        assert_eq!(pointer, [9, 0]);
        drop(target);
    }

    #[test]
    fn sony_surface_handles_lift_new_contacts_speed_and_scroll_without_injection() {
        let mut controller = Native::new().unwrap();
        let mut profile = Profile::default();
        profile.sony.touch = 1;
        profile.sony.speed = 200;
        controller.configure(&profile).unwrap();
        // SAFETY: native test uses this live handle and a local fake contact.
        assert!(unsafe { rigs_test_surface(controller.0.as_ptr()) });
    }

    #[test]
    fn a_controller_is_read_through_xinput_only_when_there_is_no_doubt() {
        // SAFETY: works on local lists only.
        assert_eq!(unsafe { rigs_test_pair() }, 0);
    }

    #[test]
    fn held_bindings_release_on_remap_and_handoff() {
        // SAFETY: exercises a local fake sink with no system input or device calls.
        assert_eq!(unsafe { rigs_test_edges() }, 123412);
    }

    #[test]
    fn native_profile_swaps_buttons_preserves_chords_and_applies_deadzone() {
        let mut controller = Native::new().unwrap();
        let mut profile = Profile::default();
        profile.buttons.swap(0, 1);
        profile.buttons[3] = rigsapp_core::gamepad::Binding::OFF;
        profile.sticks[0].mode = 1;
        profile.sticks[0].inner = 40;
        controller.configure(&profile).unwrap();
        let mut xy = [10_000, 0, -32768, 0];
        // SAFETY: test-only function operates on an in-memory frame and four axes.
        let buttons = unsafe { rigs_test(controller.0.as_ptr(), 0b1101, xy.as_mut_ptr()) };
        assert_eq!(buttons, 0b0110);
        assert_eq!(xy[0], 0);
        assert!(xy[2] < -32000);
        let mut status = Status::default();
        controller.meter(&mut status, false);
        assert_eq!(status.count, 0);
    }
}
