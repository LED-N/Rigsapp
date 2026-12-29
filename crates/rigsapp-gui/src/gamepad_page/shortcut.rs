//! Single, explicit key assignment in the focused editor. A draft can be
//! changed only while the prompt is visible. No system-wide listener.
use super::{AppWindow, Binding, ComponentHandle, PadEditor, Page, with_controller};
use crate::keys::{Capture, Captured, modifier_bit, usage_of};
use slint::winit_030::winit::keyboard::KeyCode;
use std::time::{Duration, Instant};

pub(super) struct Listening {
    field: String,
    index: usize,
    input: Capture,
    since: Instant,
}

fn modifiers(bits: u8) -> u8 {
    // HID orders Shift before Alt. Steamless packs Ctrl, Alt, Shift, Win.
    let b = (bits | (bits >> 4)) & 15;
    (b & 9) | ((b & 2) << 1) | ((b & 4) >> 1)
}

fn virtual_key(code: KeyCode, usage: u8) -> Option<u8> {
    // Keep NumLock from turning the numpad into navigation keys. Numpad Enter
    // and main Enter use the same VK in the portable binding format.
    match usage {
        0xe0..=0xe7 => return Some([162, 160, 164, 91, 163, 161, 165, 92][(usage - 0xe0) as usize]),
        0x54..=0x63 => {
            return Some(
                [
                    111, 106, 109, 107, 13, 97, 98, 99, 100, 101, 102, 103, 104, 105, 96, 110,
                ][(usage - 0x54) as usize],
            );
        }
        0x3a..=0x45 => return Some(112 + usage - 0x3a),
        0x68..=0x73 => return Some(124 + usage - 0x68),
        0x46 => return Some(44),
        _ => {}
    }
    #[cfg(windows)]
    {
        use slint::winit_030::winit::platform::scancode::PhysicalKeyExtScancode;
        crate::key_names::virtual_key(code.to_scancode()?)
    }
    #[cfg(not(windows))]
    {
        let _ = code;
        None
    }
}

impl Page {
    pub(crate) fn stop_listening(&mut self, w: &AppWindow) {
        if self.shortcut.take().is_some() {
            w.global::<PadEditor>().set_listening("".into());
        }
    }

    pub(super) fn expire(&mut self, w: &AppWindow) {
        if self
            .shortcut
            .as_ref()
            .is_some_and(|s| s.since.elapsed() >= Duration::from_secs(15))
        {
            self.stop_listening(w);
        }
    }

    pub(crate) fn key(&mut self, w: &AppWindow, code: KeyCode, pressed: bool, repeat: bool) -> bool {
        self.expire(w);
        let Some(s) = &mut self.shortcut else { return false };
        if repeat {
            return true;
        }
        let Some(usage) = usage_of(code) else { return true };
        let captured = if pressed {
            s.input.press(usage)
        } else {
            s.input.release(usage)
        };
        let Some(captured) = captured else { return true };
        if let Captured::Key { usage, modifiers: mask } = captured {
            let Some(vk) = virtual_key(code, usage) else {
                return true;
            };
            let mods = if modifier_bit(usage).is_some() {
                0
            } else {
                modifiers(mask)
            };
            let field = s.field.clone();
            let index = s.index;
            self.binding(&field, index, Binding::key(vk, mods));
            let e = w.global::<PadEditor>();
            self.show(&e);
            self.settle(&e);
        }
        self.stop_listening(w);
        true
    }
}

pub(super) fn connect(window: &AppWindow) {
    let editor = window.global::<PadEditor>();
    editor.on_listen(|field, index, label| {
        with_controller(|c| {
            let Some(w) = c.window.upgrade() else { return };
            let e = w.global::<PadEditor>();
            if w.get_page() == super::PAGE && c.pads.loaded && !label.is_empty() {
                c.pads.shortcut = Some(Listening {
                    field: field.to_string(),
                    index: index as usize,
                    input: Capture::default(),
                    since: Instant::now(),
                });
                e.set_listening(label);
            }
        });
    });
    editor.on_end_listening(|| {
        with_controller(|c| {
            if let Some(w) = c.window.upgrade() {
                c.pads.stop_listening(&w);
            }
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_and_long_sides_map_once_and_shift_and_alt_keep_their_meaning() {
        for (i, flag) in [1, 4, 2, 8].into_iter().enumerate() {
            assert_eq!(modifiers(1 << i), flag);
            assert_eq!(modifiers(0x10 << i), flag);
            assert_eq!(modifiers(0x11 << i), flag);
        }
        assert_eq!(modifiers(0xff), 15);
        assert_eq!(virtual_key(KeyCode::ShiftRight, 0xe5), Some(161));
        assert_eq!(virtual_key(KeyCode::Numpad0, 0x62), Some(96));
        assert_eq!(virtual_key(KeyCode::Numpad1, 0x59), Some(97));
        assert_eq!(virtual_key(KeyCode::F24, 0x73), Some(135));
    }
}
