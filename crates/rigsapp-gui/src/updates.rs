//! The installer handles the network and all activation. The main window
//! stays responsive and never starts a downloaded file by path.
use crate::{AppWindow, Delivery, with_controller};
use rigsapp_core::{
    catalog::{self, Catalog},
    distribution::{self, Installation, MAINTENANCE, UpdateSettings, UpdateStatus, VERSION},
};
use slint::ComponentHandle;

/// `rigsapp_release::channel::NOTHING_PUBLISHED`: that crate is not part of the window.
const NOTHING_PUBLISHED: i32 = 2;

fn show(window: &AppWindow) {
    let d = window.global::<Delivery>();
    d.set_installed(distribution::label(VERSION).into());
    let catalog = if window.get_demo() {
        Catalog::builtin()
    } else {
        catalog::current().unwrap_or_else(|_| Catalog::builtin())
    };
    d.set_catalog(catalog.revision.min(i32::MAX as u32) as i32);
    d.set_count(catalog.models.len() as i32);
    if window.get_demo() {
        return;
    }
    let Some(program) = std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name(MAINTENANCE))
        .filter(|p| p.is_file())
    else {
        return;
    };
    d.set_supported(true);
    let config = UpdateSettings::load().unwrap_or_default();
    d.set_server(config.server.into());
    d.set_automatic(config.automatic);
    let previous = distribution::root().ok().and_then(|root| {
        let state = Installation::load(&root).ok()??;
        if distribution::directory(&root, &state.current).ok()?.join(MAINTENANCE) != program {
            return None;
        }
        state.previous
    });
    d.set_previous(distribution::label(&previous.unwrap_or_default()).into());
    let status = UpdateStatus::load().unwrap_or_default();
    if status.failed && !d.get_server().is_empty() {
        d.set_issue("failed".into());
    } else if d.get_issue() == "failed" {
        // Another check went well since.
        d.set_issue("".into());
    }
    offer(window);
}

/// The version the service found and made ready, on the home page too: one small local file.
pub fn offer(window: &AppWindow) {
    let d = window.global::<Delivery>();
    if window.get_demo() || !d.get_supported() || d.get_busy() {
        return;
    }
    let ready = UpdateStatus::load().unwrap_or_default().ready;
    d.set_ready(
        ready
            .filter(|v| distribution::version(v).ok() > distribution::version(VERSION).ok())
            .map(|v| distribution::label(&v))
            .unwrap_or_default()
            .into(),
    );
}

pub fn connect(window: &AppWindow) {
    let d = window.global::<Delivery>();
    let ui = window.as_weak();
    d.on_reload(move || {
        if let Some(window) = ui.upgrade() {
            show(&window)
        }
    });
    let ui = window.as_weak();
    d.on_save(move |server, automatic| {
        let Some(window) = ui.upgrade().filter(|w| !w.get_demo()) else {
            return;
        };
        let d = window.global::<Delivery>();
        // From Rigsapp's own releases, or never.
        let config = if server.is_empty() {
            UpdateSettings::default()
        } else {
            UpdateSettings {
                automatic,
                ..UpdateSettings::official()
            }
        };
        if config.save().is_ok() {
            d.set_issue("".into());
            show(&window);
        } else {
            d.set_issue("install".into())
        }
    });
    let ui = window.as_weak();
    d.on_action(move |action| {
        let Some(window) = ui.upgrade().filter(|w| !w.get_demo()) else {
            return;
        };
        let d = window.global::<Delivery>();
        if d.get_busy() {
            return;
        }
        let option = match action.as_str() {
            "check" => "--check",
            "apply" => "--apply",
            "rollback" => "--rollback",
            _ => return,
        };
        d.set_busy(true);
        d.set_issue("".into());
        let target = ui.clone();
        if std::thread::Builder::new()
            .name("verified updates".into())
            .spawn(move || {
                let code = std::env::current_exe()
                    .and_then(|p| {
                        std::process::Command::new(p.with_file_name(MAINTENANCE))
                            .arg(option)
                            .status()
                    })
                    .ok()
                    .and_then(|s| s.code());
                let ok = code == Some(0);
                let _ = target.upgrade_in_event_loop(move |window| {
                    let d = window.global::<Delivery>();
                    let prior = d.get_catalog();
                    d.set_busy(false);
                    show(&window);
                    if d.get_catalog() != prior {
                        with_controller(|c| c.studio(rigsapp_ipc::RequestBody::RefreshInventory))
                    }
                    d.set_issue(
                        if option == "--check" && code == Some(NOTHING_PUBLISHED) {
                            "none"
                        } else if !ok && option == "--check" {
                            "failed"
                        } else if !ok {
                            "install"
                        } else if option == "--check" {
                            "ok"
                        } else {
                            ""
                        }
                        .into(),
                    );
                });
            })
            .is_err()
        {
            d.set_busy(false);
            d.set_issue("failed".into());
        }
    });
    // The home page offers it from the start.
    show(window);
}
