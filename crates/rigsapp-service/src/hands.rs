//! What Windows does for the user's actions: tells when one of their keys is pressed, presses
//! keys, moves the wheel, opens programs. FFI module: one of the few places allowed to use
//! `unsafe` (principle 3).
//!
//! `RegisterHotKey` names one key to Windows, which then posts a message when it is pressed:
//! no other key is seen, and nothing is loaded into the other programs. `SendInput` marks what
//! it sends as coming from a program: a game may ignore it, or forbid it.

#![allow(unsafe_code)]

use std::io;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use rigsapp_audio::{Direction, default_device, list_devices, mixer, set_device_volume};
use rigsapp_core::actions::{FIRST_KEY, Trigger};
use rigsapp_core::{process_list, wide};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Media::Multimedia::mciSendStringW;
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MAPVK_VSC_TO_VK_EX, MOD_ALT,
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, MapVirtualKeyW, RegisterHotKey, SendInput, UnregisterHotKey,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, GetForegroundWindow, GetWindowThreadProcessId, MB_ICONASTERISK, SW_SHOWNORMAL,
    WHEEL_DELTA, XBUTTON1, XBUTTON2,
};

use crate::actions::Hands;
use crate::strokes::{self, Stroke};

/// The keys of Alt, Windows, Shift and Ctrl, left and right: virtual key, scan code, extended. Alt first:
/// let go alone, it would open the menu of the window in front.
const MODIFIERS: [(i32, u8, bool); 8] = [
    (0xA4, 0x38, false),
    (0xA5, 0x38, true),
    (0x5B, 0x5B, true),
    (0x5C, 0x5C, true),
    (0xA0, 0x2A, false),
    (0xA1, 0x36, false),
    (0xA2, 0x1D, false),
    (0xA3, 0x1D, true),
];

/// The service's window, to which Windows posts `WM_HOTKEY`.
pub struct WindowsHands {
    /// A number for Windows to look up, not memory: it may cross threads.
    window: isize,
}

impl WindowsHands {
    pub fn new(window: HWND) -> Self {
        Self {
            window: window as isize,
        }
    }
}

/// The number of `trigger`'s hotkey: what `WM_HOTKEY` brings back.
fn id_of(trigger: Trigger) -> i32 {
    i32::from(trigger.usage) << 8 | i32::from(trigger.modifiers)
}

/// The Windows virtual key of `trigger`'s key: where it is on the keyboard, not what is printed on
/// it, so that a shortcut follows the user's layout.
fn virtual_key(trigger: Trigger) -> Option<u32> {
    match trigger.usage {
        FIRST_KEY.. | 0x3A..=0x45 => Some(trigger.virtual_key().into()),
        // The number pad, whose scan codes also stand for the arrows: / * - +, 1 to 9, 0 and the point.
        0x54 => Some(0x6F),
        0x55 => Some(0x6A),
        0x56 => Some(0x6D),
        0x57 => Some(0x6B),
        usage @ 0x59..=0x61 => Some(u32::from(usage) - 0x59 + 0x61),
        0x62 => Some(0x60),
        0x63 => Some(0x6E),
        usage => {
            let scan = strokes::scan_code(usage)?;
            // SAFETY: two numbers in, one out.
            let key = unsafe { MapVirtualKeyW(scan.into(), MAPVK_VSC_TO_VK_EX) };
            (key != 0).then_some(key)
        }
    }
}

/// The trigger of a `WM_HOTKEY`, from its `wparam`.
pub fn trigger_of(id: usize) -> Option<Trigger> {
    let [modifiers, usage] = u16::try_from(id).ok()?.to_le_bytes();
    Some(Trigger { usage, modifiers })
}

/// What a program plays, by its name (empty: the one in front). One program may play through several
/// sessions, on several outputs: all of them.
fn channels_of(program: &str) -> Result<Vec<mixer::Channel>, String> {
    let snapshot = mixer::snapshot().map_err(|error| error.to_string())?;
    let mut process = 0;
    if program.is_empty() {
        // SAFETY: `process` is ours and lives until the end of the call; a window that is
        // gone, or none in front, leaves it at 0.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &raw mut process) };
    }
    let front = process_list::running_processes()
        .ok()
        .and_then(|all| all.into_iter().find(|one| one.id == process && process != 0));
    let wanted = front.map_or_else(|| program.to_owned(), |one| one.name);
    let wanted = wanted.to_lowercase();
    let wanted = wanted.trim_end_matches(".exe");
    let mut channels = snapshot.channels;
    channels.retain(|channel| !channel.system && channel.name.to_lowercase().trim_end_matches(".exe") == wanted);
    if wanted.is_empty() || channels.is_empty() {
        return Err(format!("{wanted} plays nothing"));
    }
    Ok(channels)
}

impl Hands for WindowsHands {
    fn listen(&self, trigger: Trigger) -> Result<(), String> {
        let modifiers = [(0x01, MOD_CONTROL), (0x02, MOD_SHIFT), (0x04, MOD_ALT), (0x08, MOD_WIN)]
            .into_iter()
            .filter(|(bit, _)| trigger.modifiers & bit != 0)
            .fold(MOD_NOREPEAT, |all: HOT_KEY_MODIFIERS, (_, one)| all | one);
        let key = virtual_key(trigger).ok_or("this keyboard layout has no such key")?;
        // SAFETY: no pointer but our own window, alive while it has actions.
        let done = unsafe { RegisterHotKey(self.window as HWND, id_of(trigger), modifiers, key) };
        if done == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(())
    }

    fn forget(&self, trigger: Trigger) {
        // SAFETY: as in `listen`; a hotkey that is not there is refused, nothing more.
        unsafe { UnregisterHotKey(self.window as HWND, id_of(trigger)) };
    }

    fn is_held(&self, trigger: Trigger) -> bool {
        is_down(trigger.virtual_key().into())
    }

    fn free_modifiers(&self) {
        let held: Vec<Stroke> = MODIFIERS
            .into_iter()
            .filter(|&(key, ..)| is_down(key))
            .map(|(_, scan, extended)| Stroke::Key {
                scan,
                extended,
                down: false,
            })
            .collect();
        // Refused only while the lock screen is there: what follows says it.
        let _ = self.send(&held);
    }

    fn send(&self, strokes: &[Stroke]) -> Result<(), String> {
        if strokes.is_empty() {
            return Ok(());
        }
        let inputs: Vec<INPUT> = strokes.iter().map(|stroke| input(*stroke)).collect();
        let count = u32::try_from(inputs.len()).map_err(|_| "too much at once")?;
        // SAFETY: `inputs` has `count` filled INPUTs that live until the end of the call, each
        // with the union's field its type names.
        let sent = unsafe { SendInput(count, inputs.as_ptr(), size_of::<INPUT>() as i32) };
        if sent == count {
            return Ok(());
        }
        // The window in front runs as administrator, or the PC is locked.
        Err("Windows refuses keys from a program for the window in front".to_owned())
    }

    fn play_sound(&self, path: &str, stop: &AtomicBool) -> Result<(), String> {
        /// Between two looks at whether it is over.
        const LOOK: Duration = Duration::from_millis(100);
        /// Looks without any progress after which it is taken for over.
        const STILL: u32 = 10;
        static NEXT: AtomicU32 = AtomicU32::new(1);
        // A quotation mark would end the path in the command below.
        if path.contains('"') {
            return Err(format!("{path} is not a file"));
        }
        // Windows' player answers only the thread that opened the file: this one.
        let name = format!("rigsapp{}", NEXT.fetch_add(1, Ordering::Relaxed));
        player(&format!("open \"{path}\" type mpegvideo alias {name}"))
            .map_err(|error| format!("{path} does not play: {error}"))?;
        let mut played = player(&format!("play {name}")).map(drop);
        // Its place, not its mode: Windows gives the mode in the user's language.
        let length = player(&format!("status {name} length")).unwrap_or_default();
        let (mut place, mut still) = (String::new(), 0);
        while played.is_ok() && still < STILL && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(LOOK);
            match player(&format!("status {name} position")) {
                Ok(now) if now == length => break,
                Ok(now) => {
                    still = if now == place { still + 1 } else { 0 };
                    place = now;
                }
                Err(error) => played = Err(error),
            }
        }
        let _ = player(&format!("close {name}"));
        played
    }

    fn app_volume(&self, program: &str, by: i8) -> Result<(), String> {
        let channels = channels_of(program)?;
        // Together, whatever each was before.
        let muted = channels.iter().all(|channel| channel.mute);
        for channel in channels {
            let change = match by {
                0 => mixer::Change::Mute(!muted),
                by => mixer::Change::Volume((i16::from(channel.volume) + i16::from(by)).clamp(0, 100) as u8),
            };
            mixer::change(&channel.key, change).map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn volume_to(&self, program: Option<&str>, percent: u8) -> Result<(), String> {
        let Some(program) = program else {
            let devices = list_devices().map_err(|error| error.to_string())?;
            let output = default_device(&devices, Direction::Render).map_err(|error| error.to_string())?;
            return set_device_volume(&output.id, percent).map_err(|error| error.to_string());
        };
        for channel in channels_of(program)? {
            mixer::change(&channel.key, mixer::Change::Volume(percent)).map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn file_of(&self, program: &str) -> String {
        let running = process_list::running_processes().unwrap_or_default();
        let named = running.iter().find(|one| one.name.eq_ignore_ascii_case(program));
        let file = named.and_then(|one| process_list::program_file(one.id));
        file.map_or_else(|| program.to_owned(), |file| file.to_string_lossy().into_owned())
    }

    fn ring(&self) {
        // SAFETY: a number, no pointer.
        unsafe { MessageBeep(MB_ICONASTERISK) };
    }

    fn open(&self, target: &str, arguments: &str) -> Result<(), String> {
        let file = wide(target);
        let arguments = wide(arguments);
        // A program looks for its files in its own folder.
        let folder = Path::new(target)
            .is_file()
            .then(|| Path::new(target).parent())
            .flatten()
            .map(|folder| wide(&folder.to_string_lossy()));
        let mode = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: no pointer; undone below on this same thread if it succeeded. The shell needs
        // it for some files; without it the others still open.
        let com = unsafe { CoInitializeEx(ptr::null(), mode) } >= 0;
        // SAFETY: the strings are NUL-terminated UTF-16 buffers that live until the end of the
        // call; no window, the default verb. The constant lets the program opened come to the
        // front.
        let result = unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            ShellExecuteW(
                ptr::null_mut(),
                ptr::null(),
                file.as_ptr(),
                arguments.as_ptr(),
                folder.as_ref().map_or(ptr::null(), |folder| folder.as_ptr()),
                SW_SHOWNORMAL,
            )
        };
        let error = io::Error::last_os_error();
        if com {
            // SAFETY: matches the successful initialization above.
            unsafe { CoUninitialize() };
        }
        // Above 32: done (the value means nothing else).
        if result as isize > 32 {
            Ok(())
        } else {
            Err(error.to_string())
        }
    }
}

/// Gives Windows' sound player (MCI) a command; returns its answer.
fn player(command: &str) -> Result<String, String> {
    let command = wide(command);
    let mut answer = [0u16; 128];
    // SAFETY: the command is NUL-terminated and lives until the end of the call; the answer's
    // length is given; no window to notify.
    let error = unsafe {
        mciSendStringW(
            command.as_ptr(),
            answer.as_mut_ptr(),
            answer.len() as u32,
            ptr::null_mut(),
        )
    };
    if error != 0 {
        return Err(format!("Windows' player says {error}"));
    }
    let end = answer.iter().position(|&unit| unit == 0).unwrap_or(answer.len());
    Ok(String::from_utf16_lossy(&answer[..end]))
}

fn is_down(key: i32) -> bool {
    // SAFETY: no pointer. The high bit: down now.
    unsafe { GetAsyncKeyState(key) < 0 }
}

fn input(stroke: Stroke) -> INPUT {
    let up = |down: bool| if down { 0 } else { KEYEVENTF_KEYUP };
    match stroke {
        Stroke::Key { scan, extended, down } => {
            let extended = if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
            key(0, scan.into(), KEYEVENTF_SCANCODE | extended | up(down))
        }
        Stroke::Virtual { key: virtual_key, down } => {
            // The media and browser keys (0xA6 to 0xB7) are extended ones on a keyboard.
            let extended = if (0xA6..=0xB7).contains(&virtual_key) {
                KEYEVENTF_EXTENDEDKEY
            } else {
                0
            };
            key(virtual_key.into(), 0, extended | up(down))
        }
        Stroke::Character { unit, down } => key(0, unit, KEYEVENTF_UNICODE | up(down)),
        Stroke::Button { button, down } => {
            let (flags, data) = match (button, down) {
                (1, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                (1, false) => (MOUSEEVENTF_LEFTUP, 0),
                (2, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                (2, false) => (MOUSEEVENTF_RIGHTUP, 0),
                (3, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (3, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                (_, down) => (
                    if down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP },
                    u32::from(if button == 4 { XBUTTON1 } else { XBUTTON2 }),
                ),
            };
            mouse(flags, data)
        }
        // A distance down is a negative number in an unsigned field.
        Stroke::Wheel { by } => mouse(MOUSEEVENTF_WHEEL, (i32::from(by) * WHEEL_DELTA as i32) as u32),
    }
}

fn key(virtual_key: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: virtual_key,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse(flags: u32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hotkey_brings_its_trigger_back() {
        for (usage, modifiers) in [(0x73, 0), (0x73, 0x07), (0x59, 0), (0x04, 0x06)] {
            let trigger = Trigger { usage, modifiers };
            let id = id_of(trigger);
            assert!(id <= 0xBFFF, "the highest a program may use");
            assert_eq!(trigger_of(id as usize), Some(trigger));
        }
    }

    #[test]
    fn a_key_of_the_number_pad_is_no_arrow() {
        let key = |usage| virtual_key(Trigger { usage, modifiers: 0 });
        assert_eq!(key(0x59), Some(0x61));
        assert_eq!(key(0x62), Some(0x60));
        assert_eq!(key(0x3A), Some(0x70));
        assert_eq!(key(0x73), Some(0x87));
        // The arrows and the home keys are keys of their own.
        assert_eq!(key(0x52), Some(0x26));
        assert_eq!(key(0x4A), Some(0x24));
    }
}
