//! Foreground hardware controls. The lighting worker keeps its WinRT apartment and
//! lamp objects for the lifetime of the window. No device claim during discovery.
use crate::{AppWindow, Cooler, Hardware, Lamp, LightStyle, SmartMouse};
use rigsapp_devices::{
    adaptive, cooling,
    lighting::{self, Light, Paint, Scene},
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

mod openrgb;

/// How often the PC is read for this page, and for the two readings of the home page.
const READ: Duration = Duration::from_secs(2);
const GLANCE: Duration = Duration::from_secs(5);
/// With this page behind another window, on a second screen perhaps.
const BEHIND: Duration = Duration::from_secs(10);

enum Action {
    Watch(bool),
    Scan,
    Paint(String, Scene),
    Release(String),
    Dpi(String, u16),
}

#[derive(Default)]
struct View {
    mice: Vec<adaptive::Mouse>,
    lamps: Vec<Light>,
    coolers: Vec<cooling::Reading>,
    cooling_error: bool,
    light_error: bool,
    mouse_error: bool,
    message: &'static str,
}

pub(crate) fn update_list<T: 'static + Clone + PartialEq>(
    old: ModelRc<T>,
    items: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    if items.len() != old.row_count() {
        set(ModelRc::new(VecModel::from(items)))
    } else {
        for (i, t) in items.into_iter().enumerate() {
            if old.row_data(i).as_ref() != Some(&t) {
                old.set_row_data(i, t)
            }
        }
    }
}

fn display_cooling(window: &AppWindow, readings: Vec<cooling::Reading>, error: bool) {
    let h = window.global::<Hardware>();
    h.set_cooling_unavailable(error);
    let list = readings
        .into_iter()
        .map(|r| Cooler {
            temp: r.liquid_c,
            fan_a: r.rpm[0].into(),
            fan_b: r.rpm[1].into(),
            pump: r.rpm[2].into(),
            power_a: r.duty[0].into(),
            power_b: r.duty[1].into(),
            power_pump: r.duty[2].into(),
        })
        .collect();
    update_list(h.get_coolers(), list, |m| h.set_coolers(m));
}

fn show(window: &AppWindow, state: View) {
    let h = window.global::<Hardware>();
    h.set_result(state.message.into());
    h.set_ready(true);
    h.set_lighting_unavailable(state.light_error);
    h.set_mice_unavailable(state.mouse_error);
    let mice = state
        .mice
        .into_iter()
        .map(|m| SmartMouse {
            key: m.key.into(),
            name: m.name.into(),
            sensitivity: m.dpi.into(),
            options: m.available.into(),
            rate: m.rate.unwrap_or_default().into(),
            writable: m.writable,
            slot: m.slot.into(),
        })
        .collect();
    let lamps = state
        .lamps
        .into_iter()
        .map(|l| Lamp {
            key: l.key.into(),
            name: l.name.into(),
            active: l.active,
            style: l.scene.map(style).unwrap_or_default(),
            writable: true,
            ..Lamp::default()
        })
        .collect::<Vec<Lamp>>();
    let names = lamps
        .iter()
        .enumerate()
        .map(|(i, lamp)| format!("{} · {}", i + 1, lamp.name).into())
        .collect();
    update_list(h.get_lamp_names(), names, |m| h.set_lamp_names(m));
    FOUND.with_borrow_mut(|found| {
        let found = found.get_or_insert_with(|| lamps.clone());
        // One that came since is as it was found.
        for lamp in &lamps {
            if !found.iter().any(|known| known.key == lamp.key) {
                found.push(lamp.clone());
            }
        }
        h.set_can_undo(!changed(found, &lamps).is_empty());
    });
    update_list(h.get_mice(), mice, |m| h.set_mice(m));
    update_list(h.get_lamps(), lamps, |m| h.set_lamps(m));
    display_cooling(window, state.coolers, state.cooling_error);
    h.set_busy(false);
}

thread_local! {
    /// The last minute of the temperatures in `Host.warmth`; -1: not read.
    static WARMTH: std::cell::RefCell<[[i32; 32]; 4]> = const { std::cell::RefCell::new([[-1; 32]; 4]) };
    /// The lights as the page found them: what undoing goes back to.
    static FOUND: std::cell::RefCell<Option<Vec<Lamp>>> = const { std::cell::RefCell::new(None) };
}

/// The lights that are no longer as they were found, as they were then.
fn changed(found: &[Lamp], now: &[Lamp]) -> Vec<Lamp> {
    let differs = |then: &&Lamp| {
        now.iter()
            .any(|lamp| lamp.key == then.key && (lamp.active != then.active || lamp.style != then.style))
    };
    found.iter().filter(differs).cloned().collect()
}

fn style(s: Scene) -> LightStyle {
    let hex = |[r, g, b]: [u8; 3]| slint::SharedString::from(format!("#{r:02X}{g:02X}{b:02X}"));
    LightStyle {
        first: hex(s.paint.from),
        last: hex(s.paint.to),
        level: i32::from(s.paint.brightness),
        effect: s.effect as i32,
        pace: Scene::PERIODS.iter().position(|t| *t == s.seconds).unwrap_or(2) as i32,
        reverse: s.reverse,
    }
}

fn scene(s: &LightStyle) -> Option<Scene> {
    let paint = Paint {
        from: lighting::rgb(&s.first)?,
        to: lighting::rgb(&s.last)?,
        brightness: s.level.try_into().ok()?,
    };
    Scene::from_controls(paint, s.effect, s.pace, s.reverse)
}

pub fn connect(window: &AppWindow) {
    let h = window.global::<Hardware>();
    let demo = window.get_demo();
    let (tx, rx) = mpsc::channel();
    let weak = window.as_weak();
    h.on_preview(|s| lighting::rgb(&s).map_or(slint::Color::default(), |[r, g, b]| slint::Color::from_rgb_u8(r, g, b)));
    h.on_lighting_settings(move || {
        if !demo {
            let _ = std::process::Command::new("explorer.exe")
                .arg("ms-settings:personalization-lighting")
                .spawn();
        }
    });
    let notify = weak.clone();
    let send = move |event| {
        let Some(window) = notify.upgrade() else { return };
        let h = window.global::<Hardware>();
        if !matches!(event, Action::Watch(false)) {
            if h.get_busy() && matches!(event, Action::Scan) {
                return;
            }
            h.set_busy(true);
        }
        if tx.send(event).is_err() {
            h.set_busy(false);
            h.set_result("error".into());
        }
    };
    let cmd = send.clone();
    let monitor = host_watch(window);
    let home = monitor.clone();
    let glancing = weak.clone();
    window.global::<crate::Host>().on_glance(move |seen| {
        let Some(window) = glancing.upgrade() else { return };
        // The hardware page starts and stops by itself, and is read more often.
        if window.get_page() != crate::HARDWARE_PAGE {
            let _ = home.send(seen.then_some(GLANCE));
        } else if window.global::<Hardware>().get_monitoring() {
            let _ = home.send(Some(if seen { READ } else { BEHIND }));
        }
    });
    openrgb::connect(window);
    let target = weak.clone();
    h.on_watch(move |visible| {
        if let Some(window) = target.upgrade() {
            window.global::<Hardware>().set_monitoring(visible);
            if visible {
                FOUND.set(None);
                openrgb::look(&window);
            }
        }
        // The pages of the lights only ask for those.
        let read = target
            .upgrade()
            .is_some_and(|window| visible && window.get_page() == crate::HARDWARE_PAGE);
        let _ = monitor.send(read.then_some(READ));
        cmd(Action::Watch(visible));
    });
    let cmd = send.clone();
    let target = weak.clone();
    h.on_scan(move || {
        if let Some(window) = target.upgrade() {
            openrgb::look(&window);
        }
        cmd(Action::Scan);
    });
    let cmd = send.clone();
    h.on_release(move |key| cmd(Action::Release(key.to_string())));
    let cmd = send.clone();
    let ui = weak.clone();
    h.on_hex(|colour| format!("#{:02X}{:02X}{:02X}", colour.red(), colour.green(), colour.blue()).into());
    let undo = send.clone();
    let target = weak.clone();
    h.on_undo(move || {
        let Some(window) = target.upgrade() else { return };
        let h = window.global::<Hardware>();
        let now: Vec<Lamp> = h.get_lamps().iter().collect();
        for lamp in FOUND.with_borrow(|found| changed(found.as_deref().unwrap_or_default(), &now)) {
            match scene(&lamp.style).filter(|_| lamp.active) {
                Some(scene) => undo(Action::Paint(lamp.key.into(), scene)),
                None => undo(Action::Release(lamp.key.into())),
            }
        }
        h.set_undone(h.get_undone().wrapping_add(1));
    });
    h.on_paint(move |key, style| {
        if let Some(s) = scene(&style) {
            cmd(Action::Paint(key.to_string(), s));
        } else if let Some(window) = ui.upgrade() {
            window.global::<Hardware>().set_result("hex".into());
        }
    });
    let ui = weak.clone();
    h.on_set_dpi(move |key, n| {
        if let Ok(dpi) = n.trim().parse::<u16>()
            && dpi > 0
        {
            send(Action::Dpi(key.to_string(), dpi))
        } else if let Some(window) = ui.upgrade() {
            window.global::<Hardware>().set_result("dpi".into());
        }
    });
    let _ = std::thread::Builder::new()
        .name("lighting and live sensors".into())
        .spawn(move || {
            if demo {
                demo_worker(rx, weak)
            } else {
                #[cfg(windows)]
                worker(rx, weak);
            }
        });
}

/// With one decimal, after a comma in French.
fn decimal(value: f64) -> slint::SharedString {
    let text = format!("{value:.1}");
    rigsapp_core::language::pick(text.clone(), text.replace('.', ",")).into()
}

/// The last minute of what the page draws, in percent; -1: not read.
#[derive(Clone, Copy)]
struct Course {
    processor: [i32; 32],
    graphics: [i32; 32],
}

impl Course {
    #[cfg(windows)]
    const NONE: Self = Self {
        processor: [-1; 32],
        graphics: [-1; 32],
    };

    #[cfg(windows)]
    fn add(&mut self, now: &rigsapp_devices::sensors::Snapshot) {
        let busiest = now.graphics.iter().filter_map(|card| card.load).max();
        for (past, now) in [(&mut self.processor, now.cpu_load), (&mut self.graphics, busiest)] {
            past.rotate_left(1);
            past[31] = now.map_or(-1, |load| load as i32);
        }
    }
}

/// A smooth line through them, from right to left, in a drawing 320 wide and 100 tall: the last
/// one at its right, and before the first one the same as it.
fn outline(past: &[i32]) -> String {
    use std::fmt::Write;
    let Some(first) = past.iter().position(|load| *load >= 0) else {
        return String::new();
    };
    if past.len() - first < 2 {
        return String::new();
    }
    let step = 320.0 / (past.len() - 1) as f32;
    let height = |at: usize| 98.0 - 0.96 * past[at].clamp(0, 100) as f32;
    let mut path = format!("M 0 {:.1}", height(first));
    for at in first.max(1)..past.len() {
        let (x, middle) = (at as f32 * step, (at as f32 - 0.5) * step);
        let before = height((at - 1).max(first));
        let _ = write!(
            path,
            " C {middle:.1} {before:.1} {middle:.1} {0:.1} {x:.1} {0:.1}",
            height(at)
        );
    }
    path
}

/// What is under that line, fading downwards.
fn area(past: &[i32], colour: [u8; 3]) -> slint::Image {
    const SIZE: (u32, u32) = (640, 210);
    let Some(first) = past.iter().position(|load| *load >= 0) else {
        return slint::Image::default();
    };
    if past.len() - first < 2 {
        return slint::Image::default();
    }
    let height = |at: usize| (98.0 - 0.96 * past[at.max(first)].clamp(0, 100) as f32) * SIZE.1 as f32 / 100.0;
    let tops: Vec<f32> = (0..SIZE.0)
        .map(|x| {
            let at = x as f32 / (SIZE.0 - 1) as f32 * (past.len() - 1) as f32;
            let before = (at as usize).min(past.len() - 2);
            // Where the curve is at this point across: 1.5 t (1 - t) + t³.
            let (along, mut low, mut high) = (at - before as f32, 0.0, 1.0);
            for _ in 0..10 {
                let t: f32 = (low + high) / 2.0;
                if 1.5 * t * (1.0 - t) + t.powi(3) < along {
                    low = t;
                } else {
                    high = t;
                }
            }
            let share = low * low * (3.0 - 2.0 * low);
            height(before) + (height(before + 1) - height(before)) * share
        })
        .collect();
    let highest = tops.iter().copied().fold(f32::MAX, f32::min);
    let mut picture = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(SIZE.0, SIZE.1);
    for (at, pixel) in picture.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (at % SIZE.0 as usize, (at / SIZE.0 as usize) as f32);
        let inside = (y + 0.5 - tops[x]).clamp(0.0, 1.0);
        let fade = 1.0 - (y - highest) / (SIZE.1 as f32 - highest).max(1.0);
        let [red, green, blue] = colour;
        *pixel = slint::Rgba8Pixel::new(red, green, blue, (inside * fade.clamp(0.0, 1.0) * 92.0) as u8);
    }
    slint::Image::from_rgba8(picture)
}

fn display_host(window: &AppWindow, state: rigsapp_devices::sensors::Snapshot, past: Course) {
    use crate::{Host, SensorValue, VideoAdapter};
    let h = window.global::<Host>();
    h.set_cpu(state.cpu.into());
    h.set_load(state.cpu_load.map_or(-1, |v| v as i32));
    let gib = |mib: u64| mib as f64 / 1024.;
    if state.total_mib > 0 {
        h.set_used(gib(state.used_mib) as f32);
        h.set_total(gib(state.total_mib) as f32);
        h.set_memory(((100 * state.used_mib + state.total_mib / 2) / state.total_mib) as i32);
    } else {
        h.set_total(0.0);
        h.set_memory(-1);
    }
    h.set_disk(state.disk_gib.0 as i32);
    h.set_disk_free(state.disk_gib.1 as i32);
    h.set_disk_warm(state.disk_c.unwrap_or(-1));
    h.set_pace(state.cpu_mhz.map_or(0.0, |mhz| mhz as f32 / 1000.0));
    h.set_memory_speed(state.memory_speed.map_or(0, |speed| speed as i32));
    h.set_board(state.board.into());
    let liquid = window.global::<Hardware>().get_coolers().row_data(0);
    let liquid = liquid.map_or(-1, |cooler| cooler.temp.round() as i32);
    WARMTH.with_borrow_mut(|past| {
        for (past, now) in past
            .iter_mut()
            .zip([h.get_memory_warm(), liquid, h.get_disk_warm(), h.get_board_warm()])
        {
            past.rotate_left(1);
            past[31] = now;
        }
        let lines: Vec<slint::SharedString> = past.iter().map(|past| outline(past).into()).collect();
        h.set_warmth(ModelRc::new(VecModel::from(lines)));
    });
    h.set_area(area(&past.processor, [142, 197, 255]));
    h.set_card_area(area(&past.graphics, [255, 178, 107]));
    h.set_course(outline(&past.processor).into());
    h.set_card_course(outline(&past.graphics).into());
    h.set_graphics(state.graphics.iter().filter_map(|g| g.temperature).max().unwrap_or(-1));
    let cards = state
        .graphics
        .into_iter()
        .map(|g| VideoAdapter {
            name: g.name.into(),
            capacity: if g.dedicated_mib > 0 {
                decimal(gib(g.dedicated_mib))
            } else {
                Default::default()
            },
            load: g.load.map_or(-1, |v| v as i32),
            temp: g.temperature.unwrap_or(-1),
            fan: g.fan_target.map_or(-1, |v| v as i32),
            mhz: g.mhz.map_or(0, |mhz| mhz as i32),
            power: g.watts.map(|w| format!("{w:.0}").into()).unwrap_or_default(),
        })
        .collect();
    update_list(h.get_cards(), cards, |m| h.set_cards(m));
    let extras = state
        .extra
        .into_iter()
        .map(|item| {
            let fan = item.kind == rigsapp_devices::sensors::Kind::Fan;
            SensorValue {
                name: item.name.into(),
                fan,
                value: if fan {
                    format!("{:.0}", item.value).into()
                } else {
                    decimal(item.value)
                },
            }
        })
        .collect();
    update_list(h.get_extra(), extras, |m| h.set_extra(m));
}

/// Reads the PC as often as asked; `None`: nobody sees it.
fn host_watch(window: &AppWindow) -> mpsc::Sender<Option<Duration>> {
    let (tx, rx) = mpsc::channel::<Option<Duration>>();
    let weak = window.as_weak();
    if window.get_demo() {
        use rigsapp_devices::sensors::{Graphics, Snapshot};
        let host = window.global::<crate::Host>();
        host.set_memory_warm(41);
        host.set_board_warm(38);
        WARMTH.with_borrow_mut(|past| {
            let wave = |at: usize| ((at as f32 * 0.45).sin() * 1.6 + (at as f32 * 0.17).cos() * 1.4).round() as i32;
            for (past, usual) in past.iter_mut().zip([41, 33, 36, 38]) {
                *past = std::array::from_fn(|at| usual + wave(at + usual as usize));
            }
        });
        display_host(
            window,
            Snapshot {
                cpu: "AMD Ryzen 7 9800X3D".into(),
                cpu_load: Some(29),
                total_mib: 32768,
                used_mib: 14100,
                disk_gib: (953, 612),
                disk_c: Some(36),
                cpu_mhz: Some(4640),
                board: "B850 GAMING WIFI6".into(),
                memory_speed: Some(6000),
                graphics: vec![Graphics {
                    name: "NVIDIA GeForce RTX 4070".into(),
                    load: Some(44),
                    dedicated_mib: 12288,
                    temperature: Some(54),
                    fan_target: Some(39),
                    watts: Some(139.),
                    mhz: Some(1830),
                }],
                extra: vec![],
            },
            Course {
                processor: [
                    7, 12, 16, 24, 17, 14, 11, 10, 16, 23, 27, 34, 41, 33, 28, 12, 24, 26, 47, 51, 39, 29, 25, 24, 26,
                    38, 53, 52, 36, 22, 25, 29,
                ],
                graphics: [
                    61, 64, 63, 60, 58, 62, 66, 65, 61, 57, 52, 49, 50, 54, 53, 47, 44, 48, 51, 50, 46, 43, 45, 52, 58,
                    60, 57, 51, 47, 45, 43, 44,
                ],
            },
        );
    } else {
        #[cfg(windows)]
        let _ = std::thread::Builder::new().name("host sensors".into()).spawn(move || {
            // Keep driver and COM lifetimes confined to this thread and the
            // visible page. GPU/WMI discovery cannot block HID or voice.
            // Opened once: the graphics card's library takes a while.
            let mut monitor = None;
            while let Ok(asked) = rx.recv() {
                let Some(mut every) = asked else { continue };
                // The load is what happened since the last reading: the second one comes soon.
                let mut wait = Duration::from_secs(1);
                let monitor = monitor.get_or_insert_with(rigsapp_devices::sensors::Monitor::default);
                let mut past = Course::NONE;
                loop {
                    let snapshot = monitor.sample();
                    past.add(&snapshot);
                    if weak
                        .upgrade_in_event_loop(move |window| {
                            if [0, crate::HARDWARE_PAGE].contains(&window.get_page()) {
                                display_host(&window, snapshot, past)
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                    match rx.recv_timeout(wait) {
                        Ok(None) => break,
                        Ok(Some(asked)) => every = asked,
                        Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    wait = every;
                }
            }
        });
    }
    tx
}

fn demo_worker(rx: Receiver<Action>, weak: slint::Weak<AppWindow>) {
    let mut current = None;
    let mut dpi = 1200;
    for action in rx {
        let mut message = "done";
        match action {
            Action::Watch(false) => continue,
            Action::Paint(_, scene) => current = Some(scene),
            Action::Release(_) => current = None,
            Action::Dpi(_, v) if (100..=25600).contains(&v) && v % 50 == 0 => dpi = v,
            Action::Dpi(_, _) => message = "dpi",
            _ => message = "",
        }
        let state = View {
            mice: vec![adaptive::Mouse {
                key: "M".into(),
                name: "Logitech LIGHTSPEED".into(),
                dpi,
                slot: 1,
                rate: Some(1000),
                available: "100 – 25600 · 50".into(),
                writable: true,
            }],
            lamps: (crate::demo::whole().then(|| Light {
                key: "L".into(),
                name: "RGB Keyboard".into(),
                active: current.is_some(),
                scene: current,
            }))
            .into_iter()
            .collect(),
            coolers: vec![cooling::Reading {
                liquid_c: 33.2,
                rpm: [1540, 1520, 2240],
                duty: [62, 61, 83],
            }],
            message,
            ..View::default()
        };
        if weak.upgrade_in_event_loop(move |w| show(&w, state)).is_err() {
            break;
        }
    }
}

#[cfg(windows)]
fn worker(rx: Receiver<Action>, weak: slint::Weak<AppWindow>) {
    let mut desk = None;
    let mut visible = false;
    let mut poll = false;
    loop {
        let action = if visible && poll {
            match rx.recv_timeout(Duration::from_secs(4)) {
                Ok(action) => action,
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let result = cooling::read();
                    let error = result.is_err();
                    let readings = result.unwrap_or_default();
                    poll = !readings.is_empty();
                    if weak
                        .upgrade_in_event_loop(move |w| display_cooling(&w, readings, error))
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }
            }
        } else {
            let Ok(action) = rx.recv() else { break };
            action
        };
        if let Action::Watch(show) = action {
            visible = show;
            if !show {
                continue;
            }
        }
        if desk.is_none() {
            desk = lighting::Desk::new().ok();
        }
        let message = match action {
            Action::Paint(key, scene) => {
                if desk.as_mut().is_some_and(|d| d.play(&key, scene).is_ok()) {
                    "done"
                } else {
                    "light"
                }
            }
            Action::Release(key) => {
                if let Some(d) = desk.as_mut() {
                    d.release(&key)
                }
                ""
            }
            Action::Dpi(key, n) => {
                if adaptive::set_dpi(&key, n).is_ok() {
                    "done"
                } else {
                    "dpi"
                }
            }
            _ => "",
        };
        let mut state = View {
            message,
            ..View::default()
        };
        if let Some(lamps) = desk.as_mut().and_then(|d| d.list().ok()) {
            state.lamps = lamps;
        } else {
            state.light_error = true
        }
        match cooling::read() {
            Ok(readings) => state.coolers = readings,
            Err(_) => state.cooling_error = true,
        }
        poll = !state.coolers.is_empty();
        match adaptive::scan() {
            Ok(mice) => state.mice = mice,
            Err(_) => state.mouse_error = true,
        }
        if weak.upgrade_in_event_loop(move |w| show(&w, state)).is_err() {
            break;
        }
    }
}
