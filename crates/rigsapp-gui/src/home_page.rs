//! The devices of the menu, the one shown, and the time while it is seen: the clock wakes up once a
//! minute, and stops with the page.

use std::rc::Rc;
use std::time::Duration;

use rigsapp_core::local_time;
use slint::{ComponentHandle, FilterModel, Global, Model, ModelRc, Timer, VecModel};

use crate::view::desk;
use crate::{AppWindow, Decks, Desk, DockEntry, Gear, KeyboardEditor, LogitechEditor, sync_rows, with_controller};

/// The page's state, in the controller.
pub struct DeskState {
    /// The devices at the foot of the window.
    dock: Rc<VecModel<DockEntry>>,
    clock: Timer,
}

impl DeskState {
    pub fn new(window: &AppWindow) -> Self {
        let dock = Rc::new(VecModel::default());
        let desk = Desk::get(window);
        desk.set_dock(ModelRc::from(dock.clone()));
        // The first start opens no page.
        let plugged = FilterModel::new(ModelRc::from(dock.clone()), |entry: &DockEntry| !entry.key.is_empty());
        desk.set_plugged(ModelRc::new(plugged));
        Self {
            dock,
            clock: Timer::default(),
        }
    }

    /// Shows these devices.
    pub fn show(&self, window: &AppWindow, devices: Vec<Gear>, navigation: &[Gear]) {
        let entries = desk::dock(devices, navigation);
        let desk = Desk::get(window);
        let selected = desk.get_selected();
        if selected.is_empty() || !entries.iter().any(|entry| entry.key == selected) {
            desk.set_selected(desk::first(&entries).map(|entry| entry.key.clone()).unwrap_or_default());
        }
        sync_rows(&self.dock, entries);
    }

    /// A choice of the first start is under the pointer: its device is shown.
    pub fn show_about(&self, window: &AppWindow, what: &str) {
        let desk = Desk::get(window);
        let entries: Vec<_> = self.dock.iter().collect();
        let (shown, keyboard) = (desk.get_selected(), KeyboardEditor::get(window).get_keyboard().device);
        if let Some(entry) = desk::about(&entries, what, &shown, &keyboard)
            && entry.key != shown
        {
            desk.set_selected(entry.key.clone());
        }
    }

    /// The clock, while it is seen.
    fn run_clock(&self, window: &AppWindow, seen: bool) {
        if !seen {
            self.clock.stop();
            return;
        }
        let (now, ms) = local_time::now();
        let desk = Desk::get(window);
        desk.set_hour(now.hour.into());
        desk.set_minute(now.minute.into());
        desk.set_weekday(now.weekday.into());
        desk.set_day(now.day.into());
        desk.set_month(now.month.into());
        let left = 60_000 - u64::from(now.second.min(59)) * 1000 - u64::from(ms.min(999));
        let weak = window.as_weak();
        // Shortly after the minute: never before it.
        self.clock.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(left + 50),
            move || {
                if let Some(window) = weak.upgrade() {
                    crate::updates::offer(&window);
                    with_controller(|controller| controller.desk.run_clock(&window, true));
                }
            },
        );
    }

    /// Someone sees the page, or no longer.
    pub fn seen(&self, window: &AppWindow, seen: bool) {
        self.run_clock(window, seen);
        if seen {
            crate::updates::offer(window);
        }
    }
}

pub fn connect(window: &AppWindow) {
    let desk = Desk::get(window);
    let weak = window.as_weak();
    let main = window.as_weak();
    desk.on_one_word_a_line(|name| name.split_whitespace().collect::<Vec<_>>().join("\n").into());
    let landing = window.as_weak();
    desk.on_landing(move || {
        let Some(window) = landing.upgrade() else {
            return DockEntry::default();
        };
        let desk = Desk::get(&window);
        let entries: Vec<_> = desk.get_dock().iter().collect();
        let selected = desk.get_selected();
        let known = entries
            .iter()
            .find(|entry| entry.key == selected && entry.gear.page > 0);
        known
            .or_else(|| entries.iter().find(|entry| entry.gear.page > 0))
            .cloned()
            // Nothing that has a page: the hardware of this PC.
            .unwrap_or_else(|| DockEntry {
                gear: Gear {
                    page: crate::HARDWARE_PAGE,
                    ..Gear::default()
                },
                ..DockEntry::default()
            })
    });
    desk.on_open_one(move |page, gear| {
        let Some(window) = main.upgrade() else { return };
        if page == crate::gamepad_page::PAGE {
            let editor = window.global::<LogitechEditor>();
            if let Some(at) = place(editor.get_pad_tiles().iter(), |tile| tile.gear.device == gear.device) {
                editor.invoke_choose_tile(at);
            }
        } else if page == crate::decks_page::PAGE {
            let decks = window.global::<Decks>();
            if let Some(at) = place(decks.get_names().iter(), |name| *name == gear.device) {
                decks.invoke_choose_deck(at);
            }
        }
    });
    desk.on_select(move |key, unit| {
        if let Some(window) = weak.upgrade() {
            Desk::get(&window).set_selected(key);
            if !unit.is_empty() {
                with_controller(|controller| controller.choose_on_desk(&unit));
            }
        }
    });
}

/// Where the one asked for is in a list of the window.
fn place<T>(mut list: impl Iterator<Item = T>, wanted: impl Fn(&T) -> bool) -> Option<i32> {
    list.position(|item| wanted(&item))
        .and_then(|at| i32::try_from(at).ok())
}
