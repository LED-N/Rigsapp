//! The settings page's "Health" and "Copies": what RigsApp's own programs take
//! from the PC, what they do now, and going back to earlier settings.

use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Command as Process;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rigsapp_core::language::pick;
use rigsapp_core::process_list::{self, Usage};
use rigsapp_core::screen::date_text;
use rigsapp_core::settings_copies::{Copies, Copy, Why};
use rigsapp_core::{distribution, local_time, log, storage};
use rigsapp_ipc::{State, Status};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::service::Command;
use crate::{AppWindow, Health, HealthActive, HealthProgram, SettingsCopies, SettingsCopy, with_controller};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Given to the window that takes this one's place: it waits for it to end.
pub const REOPENED: &str = "--reopened";

/// RigsApp's programs, their icons and their names.
const PROGRAMS: [(&str, &str, (&str, &str)); 4] = [
    ("Rigsapp.exe", "app-window", ("Window", "Fenêtre")),
    ("rigsapp-service.exe", "gear", ("In the background", "En arrière-plan")),
    ("rigsapp-pad.exe", "game-controller", ("Controllers", "Manettes")),
    ("rigsapp-fans.exe", "fan", ("Fan helper", "Aide des ventilateurs")),
];

/// One of those that run, and what it used so far.
struct Running {
    id: u32,
    /// Its place in [`PROGRAMS`].
    program: usize,
    usage: Usage,
}

fn running() -> Vec<Running> {
    let mut found: Vec<Running> = process_list::running_processes()
        .unwrap_or_default()
        .iter()
        .filter_map(|process| {
            let program = PROGRAMS
                .iter()
                .position(|(name, ..)| name.eq_ignore_ascii_case(&process.name))?;
            // Windows tells nothing of one that runs with more rights.
            let usage = process_list::usage(process.id)?;
            Some(Running {
                id: process.id,
                program,
                usage,
            })
        })
        .collect();
    found.sort_by_key(|one| (one.program, one.id));
    found
}

fn megabytes(bytes: u64) -> i32 {
    i32::try_from(bytes.div_ceil(1024 * 1024)).unwrap_or(i32::MAX)
}

/// The part of the whole processor used between two looks, in percent.
fn share(before: Duration, now: Duration, between: Duration, cores: usize) -> f32 {
    let busy = now.saturating_sub(before).as_secs_f32();
    let whole = between.as_secs_f32() * cores.max(1) as f32;
    if whole > 0.0 {
        (100.0 * busy / whole).min(100.0)
    } else {
        0.0
    }
}

/// The time each program had used at the last look.
#[derive(Default)]
struct Looks {
    at: Option<Instant>,
    busy: HashMap<u32, Duration>,
}

impl Looks {
    fn look(&mut self) -> Vec<HealthProgram> {
        let (now, last) = (Instant::now(), self.at);
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let running = running();
        let rows = running
            .iter()
            .map(|one| {
                let (_, icon, (english, french)) = PROGRAMS[one.program];
                let before = last.zip(self.busy.get(&one.id));
                HealthProgram {
                    icon: icon.into(),
                    name: pick(english, french).into(),
                    memory: megabytes(one.usage.memory),
                    processor: before.map_or(-1.0, |(last, busy)| share(*busy, one.usage.busy, now - last, cores)),
                }
            })
            .collect();
        self.busy = running.iter().map(|one| (one.id, one.usage.busy)).collect();
        self.at = Some(now);
        rows
    }
}

/// What RigsApp does now, as its service tells it.
fn at_work(state: &State) -> Vec<HealthActive> {
    let mut all = Vec::new();
    let mut add = |icon: &str, name: &str, value: String| {
        all.push(HealthActive {
            icon: icon.into(),
            name: name.into(),
            value: value.into(),
        });
    };
    let count = |count: usize| count.to_string();
    if let Status::Running { input, .. } = &state.microphone.status {
        add("microphone", pick("Microphone", "Micro"), input.clone());
    }
    let devices = state.devices.len() + state.logitech.len();
    if devices > 0 {
        add("usb", pick("Your devices", "Tes périphériques"), count(devices));
    }
    let wireless = state.batteries.iter().filter(|battery| battery.connected).count();
    if wireless > 0 {
        add("battery-high", "Batteries", count(wireless));
    }
    if let Some(profile) = state.game_profile.as_ref().or(state.profile.as_ref()) {
        add("user-square", pick("Profile", "Profil"), profile.clone());
    }
    if state.lights.sync.on {
        add(
            "palette",
            pick("Lights in sync", "Lumières synchronisées"),
            String::new(),
        );
    }
    if state.cooling {
        add("fan", pick("Fans", "Ventilateurs"), String::new());
    }
    if !state.decks.is_empty() {
        add(
            "squares-four",
            pick("Key decks", "Boîtiers à touches"),
            count(state.decks.len()),
        );
    }
    all
}

/// The settings files that could not be read: their places in the settings folder.
fn damaged() -> Vec<String> {
    let Ok(folder) = storage::folder() else {
        return Vec::new();
    };
    storage::set_aside(&folder)
        .iter()
        .map(|file| file.strip_prefix(&folder).unwrap_or(file).display().to_string())
        .collect()
}

/// The same in the report the user sends: in English, for whoever reads it.
pub fn report(state: Option<&State>) -> Vec<String> {
    let mut lines: Vec<String> = running()
        .iter()
        .map(|one| {
            let name = PROGRAMS[one.program].0;
            let busy = one.usage.busy.as_secs();
            format!(
                "{name}: {} MB, {busy} s of processor since it started",
                megabytes(one.usage.memory)
            )
        })
        .collect();
    if let Some(state) = state {
        lines.push(format!("Microphone: {:?}", state.microphone.status));
        lines.push(format!(
            "Devices: {} with a sheet, {} without, {} batteries, {} decks; fans: {}; lights in sync: {}",
            state.devices.len(),
            state.logitech.len(),
            state.batteries.len(),
            state.decks.len(),
            state.cooling,
            state.lights.sync.on
        ));
    }
    lines.extend(
        damaged()
            .iter()
            .map(|file| format!("Damaged settings, set aside: {file}")),
    );
    lines
}

fn list<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

fn copy_row(copy: Copy) -> SettingsCopy {
    let (icon, why) = match copy.why {
        Why::Weekly => ("clock", pick("Copied every week", "Copie de la semaine")),
        Why::Update => ("cloud-arrow-down", pick("Before an update", "Avant une mise à jour")),
        Why::Asked => ("floppy-disk", pick("Copied by you", "Faite par toi")),
        Why::Restore => (
            "arrow-counter-clockwise",
            pick("Before going back", "Avant un retour en arrière"),
        ),
    };
    let date = local_time::at(copy.made).map_or_else(String::new, |now| {
        let day = date_text(now, rigsapp_core::language::is_french());
        let mut letters = day.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        let day: String = first.chain(letters).collect();
        format!("{day}, {:02}:{:02}", now.hour, now.minute)
    });
    SettingsCopy {
        key: copy.name.into(),
        icon: icon.into(),
        date: date.into(),
        why: format!("{why} · RigsApp {}", distribution::label(&copy.version)).into(),
    }
}

fn show_copies(window: &AppWindow) {
    let copies = Copies::of_the_user().map(|copies| copies.list()).unwrap_or_default();
    let rows = copies.into_iter().map(copy_row).collect();
    window.global::<SettingsCopies>().set_copies(list(rows));
}

thread_local! {
    static LOOKS: RefCell<Looks> = RefCell::default();
}

pub fn connect(window: &AppWindow) {
    if window.get_demo() {
        show_demo(window);
        return;
    }
    let health = window.global::<Health>();
    let ui = window.as_weak();
    health.on_look(move || {
        let Some(window) = ui.upgrade() else { return };
        let health = window.global::<Health>();
        health.set_programs(list(LOOKS.with_borrow_mut(Looks::look)));
        with_controller(|c| health.set_active(list(c.home.state().map(at_work).unwrap_or_default())));
        health.set_damaged(list(damaged().into_iter().map(SharedString::from).collect()));
    });
    health.on_open_damaged(|| {
        let folder = storage::folder().map(|folder| storage::set_aside(&folder));
        if let Some(file) = folder.ok().and_then(|files| files.into_iter().next()) {
            crate::show_file(&file);
        }
    });
    let copies = window.global::<SettingsCopies>();
    let ui = window.as_weak();
    copies.on_reload(move || {
        if let Some(window) = ui.upgrade() {
            show_copies(&window);
        }
    });
    let ui = window.as_weak();
    copies.on_copy(move || {
        let Some(window) = ui.upgrade() else { return };
        window.global::<SettingsCopies>().set_busy(true);
        let ui = window.as_weak();
        let copying = std::thread::Builder::new().name("settings copy".into()).spawn(move || {
            let made = Copies::of_the_user().and_then(|copies| copies.make(Why::Asked, VERSION));
            if let Err(error) = &made {
                log::line(format_args!("The settings could not be copied: {error}"));
            }
            let result = if made.is_ok() { "copied" } else { "copy-failed" };
            let _ = ui.upgrade_in_event_loop(move |window| {
                copied(&window, result);
            });
        });
        if copying.is_err() {
            copied(&window, "copy-failed");
        }
    });
    let ui = window.as_weak();
    copies.on_restore(move |key| {
        let Some(window) = ui.upgrade() else { return };
        window.global::<SettingsCopies>().set_busy(true);
        with_controller(|c| c.send(Command::RestoreSettings(key.to_string())));
    });
}

fn copied(window: &AppWindow, result: &str) {
    let copies = window.global::<SettingsCopies>();
    copies.set_busy(false);
    copies.set_result(result.into());
    show_copies(window);
}

/// A copy was put back, or not. This window still shows the settings of before: another takes
/// its place.
pub fn restored(window: &AppWindow, result: Result<(), String>) {
    let reopened = result.and_then(|()| {
        log::line("An earlier copy of the settings is back: the window opens again.");
        std::env::current_exe()
            .and_then(|program| Process::new(program).arg(REOPENED).spawn())
            .map(drop)
            .map_err(|error| format!("the window could not open again: {error}"))
    });
    match reopened {
        Ok(()) => crate::leave(),
        Err(error) => {
            log::line(format_args!("Settings not put back: {error}"));
            copied(window, "restore-failed");
        }
    }
}

/// Made-up programs and copies.
fn show_demo(window: &AppWindow) {
    let program = |at: usize, memory, processor| {
        let (_, icon, (english, french)) = PROGRAMS[at];
        HealthProgram {
            icon: icon.into(),
            name: pick(english, french).into(),
            memory,
            processor,
        }
    };
    let active = |icon: &str, name: &str, value: &str| HealthActive {
        icon: icon.into(),
        name: name.into(),
        value: value.into(),
    };
    let ui = window.as_weak();
    window.global::<Health>().on_look(move || {
        let Some(window) = ui.upgrade() else { return };
        let health = window.global::<Health>();
        health.set_programs(list(vec![program(0, 34, 0.4), program(1, 41, 0.3)]));
        health.set_active(list(vec![
            active("microphone", pick("Microphone", "Micro"), "Yeti"),
            active("usb", pick("Your devices", "Tes périphériques"), "4"),
            active("battery-high", "Batteries", "3"),
            active("palette", pick("Lights in sync", "Lumières synchronisées"), ""),
        ]));
    });
    let ui = window.as_weak();
    window.global::<SettingsCopies>().on_reload(move || {
        let Some(window) = ui.upgrade() else { return };
        let row = |icon: &str, date: &str, why: &str| SettingsCopy {
            key: date.into(),
            icon: icon.into(),
            date: date.into(),
            why: format!("{why} · RigsApp {}", distribution::label(VERSION)).into(),
        };
        window.global::<SettingsCopies>().set_copies(list(vec![
            row(
                "clock",
                pick("Sunday 27 Dec, 18:02", "Dimanche 27 décembre, 18:02"),
                pick("Copied every week", "Copie de la semaine"),
            ),
            row(
                "cloud-arrow-down",
                pick("Friday 25 Dec, 21:40", "Vendredi 25 décembre, 21:40"),
                pick("Before an update", "Avant une mise à jour"),
            ),
            row(
                "floppy-disk",
                pick("Tuesday 22 Dec, 15:12", "Mardi 22 décembre, 15:12"),
                pick("Copied by you", "Faite par toi"),
            ),
        ]));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_is_told_as_a_part_of_all_its_cores() {
        let ms = Duration::from_millis;
        assert_eq!(share(ms(100), ms(300), ms(2000), 1), 10.0);
        assert_eq!(share(ms(100), ms(300), ms(2000), 10), 1.0);
        // Another program took its number.
        assert_eq!(share(ms(300), ms(100), ms(2000), 1), 0.0);
        assert_eq!(share(ms(0), ms(100), ms(0), 1), 0.0);
        assert_eq!(megabytes(1), 1);
        assert_eq!(megabytes(41 * 1024 * 1024), 41);
    }
}
