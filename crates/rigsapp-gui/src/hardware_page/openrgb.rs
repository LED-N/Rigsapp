//! Optional SDK, offered only when OpenRGB runs. No socket or background scan until a user
//! request.
use super::{AppWindow, Hardware, Lamp, Paint, lighting, update_list};
use lighting::openrgb::{Light, Session};
use slint::ComponentHandle;
use std::sync::mpsc;

enum Request {
    Scan,
    Change(String, Option<Paint>),
}

fn perform(sdk: &mut Session, action: Request) -> (&'static str, Vec<Light>) {
    match action {
        Request::Scan => {
            if sdk.scan().is_err() {
                return ("offline", vec![]);
            }
            let lights = sdk.lights();
            (if lights.is_empty() { "empty" } else { "ready" }, lights)
        }
        Request::Change(key, paint) => {
            if sdk.change(&key, paint).is_err() {
                return ("changed", vec![]);
            }
            ("done", sdk.lights())
        }
    }
}

fn mock(undo: &mut bool, action: Request) -> (&'static str, Vec<Light>) {
    let mut message = "ready";
    if let Request::Change(_, paint) = action {
        *undo = paint.is_some();
        message = "done";
    }
    (
        message,
        vec![
            Light {
                key: "memory".into(),
                name: "DDR5 · 2 × 16 Go".into(),
                leds: 24,
                direct: true,
                undo: *undo,
            },
            Light {
                key: "board".into(),
                name: "Aura RGB".into(),
                leds: 60,
                direct: false,
                undo: false,
            },
        ],
    )
}

/// Whether OpenRGB is among these programs.
fn runs<'a>(mut names: impl Iterator<Item = &'a str>) -> bool {
    names.any(|name| name.eq_ignore_ascii_case("OpenRGB.exe"))
}

/// Shows OpenRGB's block if it runs now, hides it otherwise. Looked at once, on a thread of
/// its own, when the page opens or is refreshed: nothing watches for it.
pub(super) fn look(window: &AppWindow) {
    if window.get_demo() {
        window.global::<Hardware>().set_sdk_present(crate::demo::whole());
        return;
    }
    let weak = window.as_weak();
    let _ = std::thread::Builder::new().name("OpenRGB look".into()).spawn(move || {
        let present = rigsapp_core::process_list::running_processes()
            .is_ok_and(|programs| runs(programs.iter().map(|program| program.name.as_str())));
        // Fails only when the window is closed.
        let _ = weak.upgrade_in_event_loop(move |window| window.global::<Hardware>().set_sdk_present(present));
    });
}

pub(super) fn connect(window: &AppWindow) {
    let h = window.global::<Hardware>();
    let (tx, rx) = mpsc::sync_channel(1);
    let weak = window.as_weak();
    let demo = window.get_demo();
    let dispatch = move |action| {
        let Some(w) = weak.upgrade() else { return };
        let h = w.global::<Hardware>();
        if h.get_sdk_busy() {
            return;
        }
        h.set_sdk_busy(true);
        if tx.try_send(action).is_err() {
            h.set_sdk_busy(false);
            h.set_sdk_message("offline".into());
        }
    };
    let send = dispatch.clone();
    h.on_sdk_scan(move || send(Request::Scan));
    let send = dispatch.clone();
    h.on_sdk_undo(move |key| send(Request::Change(key.to_string(), None)));
    let weak = window.as_weak();
    h.on_sdk_paint(move |key, a, b, v| {
        if let (Some(from), Some(to)) = (lighting::rgb(&a), lighting::rgb(&b))
            && (0..=100).contains(&v)
        {
            dispatch(Request::Change(
                key.to_string(),
                Some(Paint {
                    from,
                    to,
                    brightness: v as u8,
                }),
            ));
        } else if let Some(w) = weak.upgrade() {
            w.global::<Hardware>().set_sdk_message("hex".into());
        }
    });
    let weak = window.as_weak();
    let _ = std::thread::Builder::new()
        .name("optional OpenRGB client".into())
        .spawn(move || {
            let mut sdk = Session::default();
            let mut undo = false;
            for action in rx {
                let (message, lights) = if demo {
                    mock(&mut undo, action)
                } else {
                    perform(&mut sdk, action)
                };
                if weak
                    .upgrade_in_event_loop(move |w| {
                        let h = w.global::<Hardware>();
                        let items = lights
                            .into_iter()
                            .map(|l| Lamp {
                                name: l.name.into(),
                                key: l.key.into(),
                                writable: l.direct,
                                active: l.undo,
                                leds: l.leds as i32,
                                sdk: true,
                                ..Lamp::default()
                            })
                            .collect();
                        update_list(h.get_sdk_lights(), items, |m| h.set_sdk_lights(m));
                        h.set_sdk_message(message.into());
                        h.set_sdk_busy(false);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrgb_is_known_by_its_program() {
        assert!(runs(["explorer.exe", "openrgb.EXE"].into_iter()));
        assert!(!runs(["explorer.exe", "OpenRGB helper.exe"].into_iter()));
    }
}
