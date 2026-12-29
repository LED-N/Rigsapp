//! Settings actions. Diagnostics use the displayed snapshot and a fixed field whitelist.
use crate::{AppWindow, Preferences, SetupCheck, with_controller};
use rigsapp_core::{distribution, language, language::Language, log};
use rigsapp_ipc::{ReplyBody, RequestBody};
use slint::ComponentHandle;

/// The guide beside the program is in French. The English one is inside the program, so that the
/// packages keep the files older versions expect; written each time it is read.
fn english_guide() -> Option<std::path::PathBuf> {
    if language::is_french() {
        return None;
    }
    let folder = std::path::PathBuf::from(rigsapp_core::user_folders::var("LOCALAPPDATA")?).join("Rigsapp");
    let path = folder.join("Guide.en.md");
    std::fs::write(&path, include_str!("../../../docs/guide.en.md")).ok()?;
    Some(path)
}

pub fn connect(window: &AppWindow) {
    let p = window.global::<Preferences>();
    p.set_credits(include_str!("../../rigsapp-controllers/NOTICES.txt").into());
    let demo = window.get_demo();
    let setup = window.global::<SetupCheck>();
    if !demo
        && let Ok(path) = std::env::current_exe().map(|p| p.with_file_name("Guide.md"))
        && path.is_file()
    {
        setup.set_guide(true);
        setup.on_read(move || {
            // Fixed reader, never execute file associations from a downloaded package.
            if let Some(root) = std::env::var_os("SystemRoot") {
                let reader = std::path::PathBuf::from(root).join("System32").join("notepad.exe");
                let guide = english_guide().unwrap_or_else(|| path.clone());
                let _ = std::process::Command::new(reader).arg(guide).spawn();
            }
        });
    }
    // The setup beside the window installs VB-CABLE: it asks Windows for the rights, and says
    // itself how it went.
    let maintenance = std::env::current_exe()
        .map(|path| path.with_file_name(rigsapp_core::distribution::MAINTENANCE))
        .ok()
        .filter(|path| !demo && path.is_file());
    setup.set_installer(demo || maintenance.is_some());
    let ui = window.as_weak();
    setup.on_install_cable(move || {
        let (Some(window), Some(program)) = (ui.upgrade(), maintenance.clone()) else {
            return;
        };
        let check = window.global::<SetupCheck>();
        if check.get_installing() {
            return;
        }
        check.set_installing(true);
        let ui = window.as_weak();
        let spawned = std::thread::Builder::new()
            .name("virtual cable setup".into())
            .spawn(move || {
                let _ = std::process::Command::new(program).arg("--install-cable").status();
                let _ = ui.upgrade_in_event_loop(|window| {
                    window.global::<SetupCheck>().set_installing(false);
                    // The service lists the cable by itself; asked in case it missed it.
                    with_controller(|c| c.studio(RequestBody::RefreshInventory));
                });
            });
        if spawned.is_err() {
            check.set_installing(false);
        }
    });
    let ui = window.as_weak();
    setup.on_scan(move || {
        let Some(window) = ui.upgrade() else { return };
        let check = window.global::<SetupCheck>();
        if check.get_busy() {
            return;
        }
        if demo {
            environment(&window, Some((true, false, false)));
            return;
        }
        check.set_busy(true);
        let ui = window.as_weak();
        if std::thread::Builder::new()
            .name("controller environment".into())
            .spawn(move || {
                let values = probe();
                let _ = ui.upgrade_in_event_loop(move |window| environment(&window, values));
            })
            .is_err()
        {
            environment(&window, None);
        }
    });
    let ui = window.as_weak();
    p.on_autostart(move |on| {
        let Some(window) = ui.upgrade() else { return };
        let preferences = window.global::<Preferences>();
        if demo {
            preferences.set_start(on);
            return;
        }
        preferences.set_changing(true);
        with_controller(|c| c.studio(RequestBody::SetAutostart { on }));
    });
    let ui = window.as_weak();
    p.on_taskbar(move |on| {
        let Some(window) = ui.upgrade() else { return };
        let preferences = window.global::<Preferences>();
        if demo {
            preferences.set_taskbar_battery(on);
            return;
        }
        preferences.set_changing(true);
        with_controller(|c| c.studio(RequestBody::SetTaskbarBattery { on }));
    });
    let ui = window.as_weak();
    p.on_speak(move |choice| {
        let Some(window) = ui.upgrade() else { return };
        let Some(chosen) = usize::try_from(choice).ok().and_then(|at| Language::ALL.get(at)) else {
            return;
        };
        let mut result = "";
        if demo {
            language::speak(*chosen);
        } else if let Err(error) = language::choose(*chosen) {
            log::line(format_args!("Language not saved: {error}"));
            result = "language";
        }
        window.global::<Preferences>().set_result(result.into());
        speak(&window);
        with_controller(|c| {
            c.language_changed(&window);
            // The menu near the clock, the notifications and the screens of the devices.
            if !demo {
                c.studio(RequestBody::LanguageChanged);
            }
        });
    });
    p.on_folder(move |which| {
        if demo {
            return;
        }
        match which.as_str() {
            "backups" => crate::open_backups_folder(),
            "diagnostics" => crate::open_folder("LOCALAPPDATA", &["Rigsapp", "Diagnostics"], "diagnostics"),
            // The report just made, read before it is sent. Its reader is fixed: never what the
            // PC associates with the file.
            "read-report" => {
                let folder = rigsapp_devices::diagnostics::folder();
                let name = with_report(|window| window.global::<Preferences>().get_file());
                if let (Ok(folder), Some(root), Some(name)) = (folder, std::env::var_os("SystemRoot"), name) {
                    let reader = std::path::PathBuf::from(root).join("System32").join("notepad.exe");
                    let _ = std::process::Command::new(reader)
                        .arg(folder.join(name.as_str()))
                        .spawn();
                }
            }
            "show-report" => {
                let folder = rigsapp_devices::diagnostics::folder();
                let name = with_report(|window| window.global::<Preferences>().get_file());
                if let (Ok(folder), Some(name)) = (folder, name) {
                    crate::show_file(&folder.join(name.as_str()));
                }
            }
            "config" => crate::open_folder("APPDATA", &["Rigsapp"], "config"),
            _ => {}
        }
    });
    p.on_diagnostic(move || {
        if demo {
            return;
        }
        with_controller(|c| {
            let Some(window) = c.window.upgrade() else { return };
            let p = window.global::<Preferences>();
            if p.get_exporting() {
                return;
            }
            let entries = c.home.inventory().to_vec();
            let health = crate::health_page::report(c.home.state());
            p.set_exporting(true);
            let ui = window.as_weak();
            if std::thread::Builder::new()
                .name("support report".into())
                .spawn(move || {
                    let filename = rigsapp_devices::diagnostics::export(&entries, &health)
                        .map_err(|error| log::line(format_args!("The report could not be made: {error}")))
                        .ok()
                        .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()));
                    let _ = ui.upgrade_in_event_loop(move |window| {
                        let p = window.global::<Preferences>();
                        p.set_exporting(false);
                        if let Some(name) = filename {
                            p.set_file(name.into());
                            p.set_result("saved".into())
                        } else {
                            p.set_result("failed".into())
                        }
                    });
                })
                .is_err()
            {
                p.set_exporting(false);
                p.set_result("failed".into());
            }
        })
    });
}

fn with_report<T>(read: impl FnOnce(&AppWindow) -> T) -> Option<T> {
    let mut found = None;
    with_controller(|c| found = c.window.upgrade().map(|window| read(&window)));
    found
}

/// The window speaks the language chosen, whatever Slint found by itself.
pub fn speak(window: &AppWindow) {
    translate();
    window.set_version(distribution::label(distribution::VERSION).into());
    let chosen = Language::ALL.iter().position(|known| *known == language::chosen());
    window
        .global::<Preferences>()
        .set_language(chosen.and_then(|at| i32::try_from(at).ok()).unwrap_or_default());
}

/// Every window of this program, once one was made.
pub fn translate() {
    // The texts are written in English: any other name than a translation's shows them as they are.
    let translation = if language::is_french() { "fr" } else { "" };
    if let Err(error) = slint::select_bundled_translation(translation) {
        log::line(format_args!("The language could not be changed: {error}"));
    }
}

pub fn autostart_result(window: &AppWindow, on: bool, reply: &ReplyBody) {
    let p = window.global::<Preferences>();
    p.set_changing(false);
    if matches!(reply, ReplyBody::Done { .. }) {
        p.set_start(on);
        p.set_result("".into());
    } else {
        p.set_result("startup".into());
    }
}

pub fn taskbar_result(window: &AppWindow, on: bool, reply: &ReplyBody) {
    let p = window.global::<Preferences>();
    p.set_changing(false);
    if matches!(reply, ReplyBody::Done { .. }) {
        p.set_taskbar_battery(on);
        p.set_result("".into());
    } else {
        p.set_result("taskbar".into());
    }
}

fn environment(window: &AppWindow, values: Option<(bool, bool, bool)>) {
    let check = window.global::<SetupCheck>();
    let (bus, steam, mapper) = values.unwrap_or_default();
    check.set_checked(values.is_some());
    check.set_bus(bus);
    check.set_steam(steam);
    check.set_mapper(mapper);
    check.set_busy(false);
}

fn probe() -> Option<(bool, bool, bool)> {
    use std::process::{Command, Stdio};
    let path = std::env::current_exe().ok()?.with_file_name("rigsapp-pad.exe");
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut child = command
        .arg("--environment")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child.try_wait().ok()?.is_none() {
        if std::time::Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let result = child.wait_with_output().ok()?;
    if !result.status.success() {
        return None;
    }
    serde_json::from_slice(&result.stdout).ok()
}

// Use exactly the output detector from the service. In particular, CABLE-A
// cannot silently stand in for CABLE Input, even if it is the only one present.
fn audio_support<'a>(rows: impl Iterator<Item = (&'a str, &'a str)>) -> (bool, i32, i32) {
    use rigsapp_audio::{DeviceInfo, Direction, virtual_cable_input};
    let mut sources = 0;
    let mut outputs = 0;
    let mut cable = false;
    for (kind, name) in rows {
        if kind == "input" && !name.starts_with("CABLE Output") {
            sources += 1;
        } else if kind == "output" {
            let device = DeviceInfo::known(Direction::Render, "", name);
            if virtual_cable_input(std::slice::from_ref(&device)).is_some() {
                cable = true;
            } else {
                outputs += 1;
            }
        }
    }
    (cable, sources, outputs)
}

pub fn audio(window: &AppWindow, entries: &[rigsapp_core::inventory::Entry]) {
    let (cable, sources, outputs) = audio_support(entries.iter().map(|e| (e.kind.as_str(), e.name.as_str())));
    let check = window.global::<SetupCheck>();
    check.set_cable(cable);
    check.set_sources(sources);
    check.set_outputs(outputs);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readiness_keeps_separate_cables_and_ignores_loopback_as_a_first_mic() {
        let support = |rows: &[(&str, &str)]| audio_support(rows.iter().copied());
        assert_eq!(support(&[]), (false, 0, 0));
        assert_eq!(
            support(&[
                ("input", "CABLE Output (Mic)"),
                ("output", "CABLE-A Input (VB-Audio Virtual Cable A)"),
                ("mouse", "USB")
            ]),
            (false, 0, 1)
        );
        assert_eq!(
            support(&[
                ("output", "CABLE Input (VB-Audio Virtual Cable)"),
                ("input", "USB Mic"),
                ("output", "Headset")
            ]),
            (true, 1, 1)
        );
        assert_eq!(
            support(&[("output", "CABLE Input (Headphones)"), ("output", "CABLE Output")]),
            (false, 0, 2)
        );
    }
}
