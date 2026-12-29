//! Windows' own settings for every mouse and keyboard (`ui/pointer.slint`): read here, and
//! changed on a thread of its own, since Windows tells every open window of each change.

use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_core::log;
use rigsapp_core::pointer::{self, Keep, Pointer, WHOLE_PAGE};
use slint::ComponentHandle;

use crate::{AppWindow, Controller, PointerEditor, PointerSettings, with_controller};

pub struct PointerState {
    windows: Pointer,
    read: bool,
    refused: String,
    /// `None`: the demo, which changes nothing in Windows.
    changes: Option<Sender<Pointer>>,
}

impl PointerState {
    pub fn new(demo: bool) -> Self {
        let mut state = Self {
            windows: Pointer::default(),
            read: false,
            refused: String::new(),
            changes: None,
        };
        if demo {
            state.windows = example();
            state.read = true;
            return state;
        }
        let (changes, asked) = mpsc::channel();
        match std::thread::Builder::new()
            .name("pointer".to_owned())
            .spawn(move || write_each(&asked))
        {
            Ok(_) => state.changes = Some(changes),
            Err(error) => log::line(format_args!("Pointer settings: no thread to change them ({error}).")),
        }
        state
    }
}

/// As Windows has them at first.
fn example() -> Pointer {
    Pointer {
        speed: Some(10),
        acceleration: Some(true),
        wheel_lines: Some(3),
        wheel_characters: Some(3),
        double_click_ms: Some(500),
        swap_buttons: Some(false),
        repeat_delay: Some(1),
        repeat_speed: Some(31),
    }
}

fn write_each(asked: &Receiver<Pointer>) {
    while let Ok(mut wanted) = asked.recv() {
        // A slider dragged: only where it is now.
        for later in asked.try_iter() {
            wanted = later.over(&wanted);
        }
        let refused = pointer::write(&wanted, Keep::Always)
            .err()
            .map(|error| error.to_string());
        if let Some(error) = &refused {
            log::line(format_args!("Pointer settings: {error}"));
        }
        // Fails only once the window is closed.
        let _ = slint::invoke_from_event_loop(move || {
            with_controller(|c| c.pointer_written(refused.unwrap_or_default()));
        });
    }
}

/// The change the page asks for, by its name in `PointerEditor.set`.
fn change(name: &str, value: i32) -> Option<Pointer> {
    let small = u8::try_from(value).ok();
    let mut wanted = Pointer::default();
    match name {
        "speed" => wanted.speed = Some(small?),
        "acceleration" => wanted.acceleration = Some(value != 0),
        "wheel-lines" if value < 0 => wanted.wheel_lines = Some(WHOLE_PAGE),
        "wheel-lines" => wanted.wheel_lines = u16::try_from(value).ok(),
        "wheel-characters" => wanted.wheel_characters = Some(u16::try_from(value).ok()?),
        "double-click" => wanted.double_click_ms = Some(u16::try_from(value).ok()?),
        "swapped" => wanted.swap_buttons = Some(value != 0),
        "repeat-delay" => wanted.repeat_delay = Some(small?),
        "repeat-speed" => wanted.repeat_speed = Some(small?),
        _ => return None,
    }
    (!wanted.is_empty() && wanted.check().is_ok()).then_some(wanted)
}

fn card(windows: &Pointer, read: bool) -> PointerSettings {
    let number = |value: Option<u16>| i32::from(value.unwrap_or_default());
    let small = |value: Option<u8>| i32::from(value.unwrap_or_default());
    PointerSettings {
        read,
        speed: small(windows.speed),
        acceleration: windows.acceleration.unwrap_or_default(),
        wheel_lines: if windows.wheel_lines == Some(WHOLE_PAGE) {
            -1
        } else {
            number(windows.wheel_lines)
        },
        wheel_characters: number(windows.wheel_characters),
        double_click: number(windows.double_click_ms),
        swapped: windows.swap_buttons.unwrap_or_default(),
        repeat_delay: small(windows.repeat_delay),
        repeat_speed: small(windows.repeat_speed),
    }
}

impl Controller {
    /// A page that shows them opens, or the window is in front again: Windows' own settings
    /// may have changed them.
    pub(crate) fn read_pointer(&mut self) {
        if self.pointer.changes.is_some() {
            match pointer::read() {
                Ok(windows) => (self.pointer.windows, self.pointer.read) = (windows, true),
                Err(error) => log::line(format_args!("Pointer settings: not read ({error}).")),
            }
        }
        self.show_pointer();
    }

    fn set_pointer(&mut self, name: &str, value: i32) {
        let Some(wanted) = change(name, value) else {
            log::line(format_args!("Pointer settings: no \"{name}\" of {value}."));
            return;
        };
        self.pointer.windows = wanted.over(&self.pointer.windows);
        if let Some(changes) = &self.pointer.changes {
            // Fails only if its thread stopped (a panic, logged).
            let _ = changes.send(wanted);
        }
        self.show_pointer();
    }

    fn pointer_written(&mut self, refused: String) {
        let failed = !refused.is_empty();
        self.pointer.refused = refused;
        if failed {
            self.read_pointer();
        } else {
            self.show_pointer();
        }
    }

    fn show_pointer(&self) {
        if let Some(window) = self.window.upgrade() {
            let editor = window.global::<PointerEditor>();
            editor.set_windows(card(&self.pointer.windows, self.pointer.read));
            editor.set_refused(self.pointer.refused.as_str().into());
        }
    }
}

pub fn connect(window: &AppWindow) {
    window
        .global::<PointerEditor>()
        .on_set(|name, value| with_controller(|c| c.set_pointer(&name, value)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_control_changes_its_own_setting() {
        let mut windows = example();
        for (name, value) in [
            ("speed", 6),
            ("acceleration", 0),
            ("wheel-lines", -1),
            ("wheel-characters", 5),
            ("double-click", 300),
            ("swapped", 1),
            ("repeat-delay", 0),
            ("repeat-speed", 20),
        ] {
            windows = change(name, value).expect(name).over(&windows);
        }
        let shown = card(&windows, true);
        assert_eq!((shown.speed, shown.acceleration, shown.wheel_lines), (6, false, -1));
        assert_eq!(
            (shown.wheel_characters, shown.double_click, shown.swapped),
            (5, 300, true)
        );
        assert_eq!((shown.repeat_delay, shown.repeat_speed), (0, 20));
    }

    #[test]
    fn what_windows_does_not_take_is_not_asked() {
        for (name, value) in [("speed", 0), ("speed", 300), ("repeat-delay", 4), ("colour", 1)] {
            assert_eq!(change(name, value), None, "{name} {value}");
        }
    }
}
