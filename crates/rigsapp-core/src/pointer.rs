//! Windows' own settings for every mouse and keyboard: pointer speed, "enhance pointer
//! precision", wheel, double click, buttons swapped, how a held key repeats. They work with any
//! device, whether Rigsapp knows it or not.
//!
//! [`Pointer`] is all of them as they are, or only those a profile sets. Windows is told as its
//! own settings window tells it; nothing listens to the mouse or the keyboard.

use serde::{Deserialize, Serialize};

/// Longest delays Windows takes, in ms.
const DOUBLE_CLICK: std::ops::RangeInclusive<u16> = 100..=900;
/// "One screen at a time", in Windows' settings.
pub const WHOLE_PAGE: u16 = u16::MAX;

/// `None`: not set here (a profile leaves it as it is).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Pointer {
    /// 1 to 20; 10 in the middle: the mouse's own counts, unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<u8>,
    /// "Enhance pointer precision": the pointer goes further when the mouse moves fast. Off is
    /// what most players want.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceleration: Option<bool>,
    /// Lines per notch of the wheel, 0 to 100, or [`WHOLE_PAGE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel_lines: Option<u16>,
    /// Characters per sideways notch, 0 to 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel_characters: Option<u16>,
    /// The longest time between the two clicks, in ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub double_click_ms: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_buttons: Option<bool>,
    /// How long a key is held before it repeats: 0 (about 250 ms) to 3 (about 1 s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_delay: Option<u8>,
    /// How fast it then repeats: 0 (about 2 a second) to 31 (about 30 a second).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_speed: Option<u8>,
}

impl Pointer {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn check(&self) -> Result<(), String> {
        if self.speed.is_some_and(|speed| !(1..=20).contains(&speed)) {
            return Err("the pointer's speed goes from 1 to 20".to_owned());
        }
        if self.wheel_lines.is_some_and(|lines| lines > 100 && lines != WHOLE_PAGE)
            || self.wheel_characters.is_some_and(|characters| characters > 100)
        {
            return Err("the wheel moves 100 lines at most".to_owned());
        }
        if self.double_click_ms.is_some_and(|ms| !DOUBLE_CLICK.contains(&ms)) {
            return Err(format!(
                "a double click takes {} to {} ms",
                DOUBLE_CLICK.start(),
                DOUBLE_CLICK.end()
            ));
        }
        if self.repeat_delay.is_some_and(|delay| delay > 3) || self.repeat_speed.is_some_and(|speed| speed > 31) {
            return Err("a key repeats after a delay of 0 to 3, at a speed of 0 to 31".to_owned());
        }
        Ok(())
    }

    /// Every setting of `self`, and those of `under` it does not set.
    pub fn over(&self, under: &Self) -> Self {
        Self {
            speed: self.speed.or(under.speed),
            acceleration: self.acceleration.or(under.acceleration),
            wheel_lines: self.wheel_lines.or(under.wheel_lines),
            wheel_characters: self.wheel_characters.or(under.wheel_characters),
            double_click_ms: self.double_click_ms.or(under.double_click_ms),
            swap_buttons: self.swap_buttons.or(under.swap_buttons),
            repeat_delay: self.repeat_delay.or(under.repeat_delay),
            repeat_speed: self.repeat_speed.or(under.repeat_speed),
        }
    }

    /// Of `self`, only what `other` sets: what to put back after `other`.
    pub fn only_set_in(&self, other: &Self) -> Self {
        fn keep<T, U>(mine: Option<T>, theirs: Option<U>) -> Option<T> {
            mine.filter(|_| theirs.is_some())
        }
        Self {
            speed: keep(self.speed, other.speed),
            acceleration: keep(self.acceleration, other.acceleration),
            wheel_lines: keep(self.wheel_lines, other.wheel_lines),
            wheel_characters: keep(self.wheel_characters, other.wheel_characters),
            double_click_ms: keep(self.double_click_ms, other.double_click_ms),
            swap_buttons: keep(self.swap_buttons, other.swap_buttons),
            repeat_delay: keep(self.repeat_delay, other.repeat_delay),
            repeat_speed: keep(self.repeat_speed, other.repeat_speed),
        }
    }
}

/// How long Windows keeps a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    Always,
    /// Until the user signs out: what a game's profile sets never outlives it, even if
    /// Rigsapp stops before putting it back.
    ThisSession,
}

pub use system::{read, write};

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use std::ffi::c_void;
    use std::{io, ptr};

    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_SWAPBUTTON, SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED, SPI_GETMOUSE, SPI_GETMOUSESPEED,
        SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES, SPI_SETDOUBLECLICKTIME, SPI_SETKEYBOARDDELAY,
        SPI_SETKEYBOARDSPEED, SPI_SETMOUSE, SPI_SETMOUSEBUTTONSWAP, SPI_SETMOUSESPEED, SPI_SETWHEELSCROLLCHARS,
        SPI_SETWHEELSCROLLLINES, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
    };

    use super::{Keep, Pointer, WHOLE_PAGE};

    /// Windows' two thresholds and its switch, as its settings window writes them.
    const ACCELERATION_ON: [i32; 3] = [6, 10, 1];
    const ACCELERATION_OFF: [i32; 3] = [0, 0, 0];
    const WHEEL_PAGE: u32 = u32::MAX;

    /// Every setting, as it is now.
    pub fn read() -> io::Result<Pointer> {
        let mut mouse = [0i32; 3];
        // SAFETY: SPI_GETMOUSE fills three integers, which `mouse` is.
        checked(unsafe { SystemParametersInfoW(SPI_GETMOUSE, 0, mouse.as_mut_ptr().cast(), 0) })?;
        let lines = number(SPI_GETWHEELSCROLLLINES)?;
        // SAFETY: no pointer in either call.
        let (double_click, swapped) = unsafe { (GetDoubleClickTime(), GetSystemMetrics(SM_SWAPBUTTON) != 0) };
        let small = |value: u32| u8::try_from(value).unwrap_or(u8::MAX);
        let short = |value: u32| u16::try_from(value).unwrap_or(u16::MAX);
        Ok(Pointer {
            speed: Some(small(number(SPI_GETMOUSESPEED)?)),
            acceleration: Some(mouse[2] != 0),
            wheel_lines: Some(if lines == WHEEL_PAGE { WHOLE_PAGE } else { short(lines) }),
            wheel_characters: Some(short(number(SPI_GETWHEELSCROLLCHARS)?)),
            double_click_ms: Some(short(double_click)),
            swap_buttons: Some(swapped),
            repeat_delay: Some(small(number(SPI_GETKEYBOARDDELAY)?)),
            repeat_speed: Some(small(number(SPI_GETKEYBOARDSPEED)?)),
        })
    }

    /// Changes what `wanted` sets, and nothing else.
    pub fn write(wanted: &Pointer, keep: Keep) -> io::Result<()> {
        wanted.check().map_err(io::Error::other)?;
        let flags = match keep {
            Keep::Always => SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
            Keep::ThisSession => SPIF_SENDCHANGE,
        };
        if let Some(speed) = wanted.speed {
            // The speed itself is passed where the others take a pointer.
            let value = ptr::without_provenance_mut::<c_void>(usize::from(speed));
            // SAFETY: for SPI_SETMOUSESPEED the last pointer is a number, never read through.
            checked(unsafe { SystemParametersInfoW(SPI_SETMOUSESPEED, 0, value, flags) })?;
        }
        if let Some(on) = wanted.acceleration {
            let mut mouse = if on { ACCELERATION_ON } else { ACCELERATION_OFF };
            // SAFETY: SPI_SETMOUSE reads three integers, which `mouse` is.
            checked(unsafe { SystemParametersInfoW(SPI_SETMOUSE, 0, mouse.as_mut_ptr().cast(), flags) })?;
        }
        let numbers = [
            (
                SPI_SETWHEELSCROLLLINES,
                wanted.wheel_lines.map(|lines| {
                    if lines == WHOLE_PAGE {
                        WHEEL_PAGE
                    } else {
                        u32::from(lines)
                    }
                }),
            ),
            (SPI_SETWHEELSCROLLCHARS, wanted.wheel_characters.map(u32::from)),
            (SPI_SETDOUBLECLICKTIME, wanted.double_click_ms.map(u32::from)),
            (SPI_SETMOUSEBUTTONSWAP, wanted.swap_buttons.map(u32::from)),
            (SPI_SETKEYBOARDDELAY, wanted.repeat_delay.map(u32::from)),
            (SPI_SETKEYBOARDSPEED, wanted.repeat_speed.map(u32::from)),
        ];
        for (action, value) in numbers {
            if let Some(value) = value {
                // SAFETY: these actions take a number and no pointer.
                checked(unsafe { SystemParametersInfoW(action, value, ptr::null_mut(), flags) })?;
            }
        }
        Ok(())
    }

    fn number(action: u32) -> io::Result<u32> {
        let mut value = 0u32;
        // SAFETY: each action used here fills one 32-bit number, which `value` is.
        checked(unsafe { SystemParametersInfoW(action, 0, (&raw mut value).cast(), 0) })?;
        Ok(value)
    }

    fn checked(done: i32) -> io::Result<()> {
        if done == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod system {
    use std::io;

    use super::{Keep, Pointer};

    pub fn read() -> io::Result<Pointer> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn write(_: &Pointer, _: Keep) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_windows_does_not_take() {
        assert_eq!(Pointer::default().check(), Ok(()));
        let page = Pointer {
            wheel_lines: Some(WHOLE_PAGE),
            ..Pointer::default()
        };
        assert_eq!(page.check(), Ok(()));
        for text in [
            r#"{"speed":0}"#,
            r#"{"speed":21}"#,
            r#"{"wheel-lines":101}"#,
            r#"{"double-click-ms":50}"#,
            r#"{"repeat-delay":4}"#,
            r#"{"repeat-speed":32}"#,
        ] {
            assert!(
                serde_json::from_str::<Pointer>(text).unwrap().check().is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn puts_back_only_what_was_changed() {
        let now = Pointer {
            speed: Some(10),
            acceleration: Some(true),
            repeat_speed: Some(31),
            ..Pointer::default()
        };
        let game = Pointer {
            acceleration: Some(false),
            ..Pointer::default()
        };
        assert_eq!(
            now.only_set_in(&game),
            Pointer {
                acceleration: Some(true),
                ..Pointer::default()
            }
        );
    }

    /// Reads only: a test never changes the user's settings.
    #[cfg(windows)]
    #[test]
    fn reads_the_settings_of_this_pc() {
        let now = read().unwrap();
        assert!(now.speed.is_some_and(|speed| (1..=20).contains(&speed)), "{now:?}");
        assert!(now.double_click_ms.is_some());
    }
}
