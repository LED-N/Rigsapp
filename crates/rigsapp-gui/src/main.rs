// No console window. Tests keep the console subsystem, so that their output shows.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app_icon;
mod backdrop;
mod battery_page;
mod beams;
mod brands;
mod calibration;
mod callouts;
mod case_page;
mod check_input;
mod check_page;
mod clip_file;
mod clip_page;
mod comfort;
mod decks_page;
mod demo;
mod disguise_page;
mod drawings;
mod drivers_page;
mod effect_art;
mod effect_paint;
mod fans_page;
#[cfg(windows)]
mod file_dialog;
#[cfg(windows)]
mod foreground;
mod gamepad_page;
mod gif;
mod hardware_page;
mod headset_page;
mod headset_sound;
mod health_page;
mod home_page;
mod install;
#[cfg(windows)]
mod key_names;
mod key_walk;
mod keyboard_looks;
mod keyboard_page;
mod keys;
mod leaving;
mod library_page;
mod light_page;
mod light_stage;
mod lights_page;
mod lit_scene;
mod logitech_page;
mod match_page;
mod microphones;
mod mixer_page;
mod my_looks;
mod news;
mod onboard_page;
mod outline;
mod pad_places;
mod parts_page;
mod pictures;
mod plain_error;
mod pointer_page;
mod preferences;
#[cfg(all(test, feature = "renderer-software"))]
mod preview;
mod profiles_page;
mod rig;
mod room_page;
mod scene_art;
mod search;
mod service;
mod setup_page;
mod shapes;
mod share_art;
mod share_page;
mod sitter;
mod sound_cards;
mod sounds_page;
mod sprites;
#[cfg(test)]
mod translations;
mod updates;
mod view;
mod voice_art;
mod volumes_page;
mod waves;
mod webcam_page;
mod welcome;

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::Instant;

use rigsapp_core::log;
#[cfg(windows)]
use rigsapp_core::single_instance;
use rigsapp_ipc::{
    ButtonAction, EffectDetails, LightingEffect, Listening, MouseEdit, MouseSleep, PresetEdit, PresetInfo, SleepDelay,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use headset_page::{HEADSET_PAGE, HeadsetView};
use keyboard_page::KEYBOARD_PAGE;
use keys::{Capture, Captured, KeyNames};
use service::{Command, Update};
use view::keyboard::{Chosen, KeyboardView};
use view::mouse::MouseView;
use view::{Ballistics, Home, LevelsView, MicrophoneList, OutputList, PresetView, Wanted};

slint::include_modules!();

/// One window per session.
#[cfg(windows)]
const INSTANCE_NAME: &str = r"Local\Rigsapp.Gui";
/// The demo talks to no service and touches nothing: it may open beside the real window.
#[cfg(windows)]
const DEMO_INSTANCE_NAME: &str = r"Local\Rigsapp.Gui.Demo";

const MICROPHONE_PAGE: i32 = 1;
const MOUSE_PAGE: i32 = 2;
const MIXER_PAGE: i32 = 7;
const HARDWARE_PAGE: i32 = 8;

const RENDERER: &str = if cfg!(feature = "renderer-skia") {
    "skia"
} else if cfg!(feature = "renderer-femtovg") {
    "femtovg"
} else {
    "software"
};

thread_local! {
    /// The window's side of things, on the window's thread only (Slint's objects are not
    /// `Send`: they stay on the thread that made them, like Qt's widgets).
    static CONTROLLER: RefCell<Option<Controller>> = const { RefCell::new(None) };
}

fn main() -> ExitCode {
    let started = Instant::now();
    #[cfg(windows)]
    if let Some(code) = drivers_page::serve_installation() {
        // Windows' own code: more than the 8 bits of an `ExitCode`.
        std::process::exit(code.cast_signed());
    }
    let asked = |option: &str| std::env::args().skip(1).any(|argument| argument == option);
    if asked(rigsapp_core::setup_talk::WINDOW) {
        return install::run();
    }
    let demo = asked("--demo");
    // Before the log, a trace of an earlier start.
    let first = asked("--welcome") || (!demo && welcome::is_first_start());
    // Without a log there is nowhere to report anything: carry on regardless.
    let _ = log::open("gui.log");
    log::log_panics();

    #[cfg(windows)]
    let _instance = match take_place(
        if demo { DEMO_INSTANCE_NAME } else { INSTANCE_NAME },
        asked(health_page::REOPENED),
    ) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => {
            let program = std::env::current_exe()
                .ok()
                .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "Rigsapp.exe".to_owned());
            let shown = foreground::show_other_instance(&program);
            log::line(format_args!(
                "Rigsapp's window is already open{}: this one ends.",
                if shown { " (brought to the front)" } else { "" }
            ));
            return ExitCode::SUCCESS;
        }
        // Better two windows than none.
        Err(error) => {
            log::line(format_args!("Cannot check for another Rigsapp window: {error}"));
            None
        }
    };

    log::line(format_args!(
        "Rigsapp {} started (process {}, {RENDERER} renderer{}).",
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        if demo { ", demo" } else { "" }
    ));
    #[cfg(windows)]
    if let Err(error) = hear_every_close() {
        log::line(format_args!("Closing asked by other programs is not followed: {error}"));
    }
    match run(demo, first, started) {
        Ok(()) => {
            log::line("Rigsapp's window closed.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            log::line(format_args!("Rigsapp's window stopped on an error: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// Holds `name` for this window. `wait`: the window it replaces is closing.
#[cfg(windows)]
fn take_place(name: &str, wait: bool) -> std::io::Result<Option<single_instance::InstanceLock>> {
    let until = Instant::now() + 2 * LEAVING;
    loop {
        match single_instance::acquire(name) {
            Ok(None) if wait && Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(100)),
            taken => return taken,
        }
    }
}

/// The picture of the programs, 64 pixels wide.
fn brand() -> slint::Image {
    slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
        include_bytes!(concat!(env!("OUT_DIR"), "/brand.rgba")),
        64,
        64,
    ))
}

/// `first`: the first steps show at once.
fn run(demo: bool, first: bool, started: Instant) -> Result<(), slint::PlatformError> {
    let window = AppWindow::new()?;
    preferences::speak(&window);
    window.set_brand_icon(brand());
    window.set_demo(demo);
    if !demo {
        rigsapp_devices::set_default_software_id(0x0C);
    }

    let (commands, receiver) = mpsc::channel();
    let controller = Controller::new(&window, commands.clone());
    CONTROLLER.with(|cell| *cell.borrow_mut() = Some(controller));

    window.on_set_microphone_used(|used| with_controller(|controller| controller.set_microphone_used(used)));
    window.on_set_microphone_on(|on| with_controller(|controller| controller.set_microphone_on(on)));
    window.on_set_bypass(|on| with_controller(|controller| controller.set_bypass(on)));
    window.on_start_microphone(|index| with_controller(|controller| controller.start_microphone(index)));
    window.on_choose_microphone(|index| with_controller(|controller| controller.choose_microphone(index)));
    window.on_choose_preset(|name| with_controller(|controller| controller.choose_preset(&name)));
    window.on_listen(|to| {
        let to = match to.as_str() {
            "live" => Listening::Live,
            "take" => Listening::Take,
            _ => Listening::Off,
        };
        with_controller(|controller| controller.listen(to));
    });
    window.on_record_take(|on| with_controller(|controller| controller.send(Command::RecordTake(on))));
    window.on_set_microphone_muted(|on| with_controller(|controller| controller.set_microphone_muted(on)));
    window.on_set_own_voice(|on, volume| with_controller(|controller| controller.set_own_voice(on, volume)));
    window.on_set_headset_bypass(|on| with_controller(|controller| controller.set_headset_bypass(on)));
    window.on_read_outputs(|| with_controller(|controller| controller.send(Command::ReadOutputs)));
    window.on_choose_output(|index| with_controller(|controller| controller.choose_output(index)));
    window.on_undo_preset_changes(|| with_controller(|controller| controller.send(Command::UndoPresetChanges)));
    window.on_open_presets_folder(open_presets_folder);
    window.on_choose_unit(|id| {
        with_controller(|controller| {
            controller.home.select_device(&id);
            controller.show_gear();
        });
    });
    window.on_page_shown(|page| with_controller(|controller| controller.page_shown(page)));
    // A meter may report as Slint creates it, maybe while the controller is busy updating the
    // window: the report waits for the event loop's next turn rather than being dropped.
    window.global::<MeterWatch>().on_on_screen(|page, name, on_screen| {
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            with_controller(|controller| controller.meter_on_screen(page, &name, on_screen));
        });
    });
    connect_preset_editor(&window);
    connect_mouse_editor(&window);
    connect_mouse_tuning(&window);
    keyboard_page::connect_keyboard_editor(&window);
    light_page::connect(&window);
    match_page::connect(&window);
    with_controller(|controller| {
        setup_page::connect(&window, &controller.setup_lists);
        library_page::connect(&window, &controller.library);
        disguise_page::connect(&window);
        sounds_page::connect(&window, &controller.sounds);
        onboard_page::connect(&window, &controller.onboard);
        volumes_page::connect(&window, &controller.volumes);
        headset_sound::connect(&window, &controller.sound);
    });
    pointer_page::connect(&window);
    headset_page::connect(&window);
    fans_page::connect(&window);
    parts_page::connect(&window);
    lights_page::connect(&window);
    case_page::connect(&window);
    room_page::connect(&window);
    check_page::connect(&window);
    decks_page::connect(&window);
    backdrop::connect(&window);
    leaving::connect(&window);
    comfort::connect(&window);
    beams::connect(&window);
    waves::connect(&window);
    voice_art::connect(&window);
    sitter::connect(&window);
    callouts::connect(&window);
    home_page::connect(&window);
    microphones::connect(&window);
    logitech_page::connect(&window);
    calibration::connect(&window);
    mixer_page::connect(&window);
    {
        let weak = window.as_weak();
        window.global::<Habits>().on_changed(move || {
            let Some(window) = weak.upgrade() else { return };
            let chosen = window.global::<Habits>();
            let habits = rigsapp_core::habits::Habits {
                profiles_alone: chosen.get_profiles_alone(),
                battery_warnings: chosen.get_battery_warnings(),
                deck_swipe: chosen.get_deck_swipe(),
                lamps_off: chosen.get_lamps_off(),
                windows_key_held: chosen.get_windows_key_held(),
                screens_rest: chosen.get_screens_rest(),
            };
            with_controller(|c| c.studio(rigsapp_ipc::RequestBody::SetHabits { habits }));
        });
    }
    hardware_page::connect(&window);
    profiles_page::connect(&window);
    share_page::connect(&window);
    preferences::connect(&window);
    health_page::connect(&window);
    updates::connect(&window);
    drivers_page::connect(&window);
    let _webcam_page = webcam_page::connect(&window);
    gamepad_page::connect(&window);
    window.on_choose_profile(|name| with_controller(|controller| controller.choose_profile(&name)));
    window.on_restart_service(|| with_controller(Controller::restart_service));
    window.on_dismiss_notice(|| with_controller(Controller::dismiss_notice));

    // What the service threads learn reaches this thread through Slint's event loop.
    let post: service::Post = Arc::new(|update| {
        // Fails only once the window is closed: nothing left to show it in.
        let _ = slint::invoke_from_event_loop(move || with_controller(|controller| controller.update(update)));
    });
    if demo {
        demo::start(receiver, post);
    } else {
        service::start(receiver, post);
    }
    #[cfg(test)]
    demo::UNANSWERED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _ = commands.send(Command::Connect);
    with_controller(|controller| controller.glance());
    welcome::connect(&window, first);
    news::connect(&window, first);

    connect_frame(&window);
    window.show()?;
    dress_frame(window.window());
    follow_window_state(&window);
    log::line(format_args!(
        "Window shown {} ms after the start.",
        started.elapsed().as_millis()
    ));
    if let Err(error) = window.window().set_rendering_notifier(move |state, _| {
        if matches!(state, slint::RenderingState::AfterRendering) {
            log_first_frame(started);
        }
    }) {
        // The software renderer has no notifier: the window's first frame follows `show`.
        log::line(format_args!("No rendering notifier ({error:?})."));
    }
    slint::run_event_loop()?;
    log::line("The event loop ended.");
    // The threads end with the process: one waits in the pipe, which cannot be interrupted.
    drop(commands);
    Ok(())
}

/// The preset's effect cards ask for their changes through the `PresetEditor` global. Effects
/// and bands come as Slint's `int` (`i32`): never negative from the page.
fn connect_preset_editor(window: &AppWindow) {
    let editor = window.global::<PresetEditor>();
    let at = |index: i32| usize::try_from(index).unwrap_or(usize::MAX);
    let edit = |edit: PresetEdit| with_controller(|controller| controller.edit_preset(edit));
    editor.on_set_effect_on(move |effect, on| edit(PresetEdit::EffectOn { effect: at(effect), on }));
    editor.on_set_setting(move |effect, key, value| {
        edit(PresetEdit::Setting {
            effect: at(effect),
            key: key.into(),
            value,
        });
    });
    editor.on_reset_effect(move |effect| edit(PresetEdit::ResetEffect { effect: at(effect) }));
    editor.on_set_band_on(move |effect, band, on| {
        edit(PresetEdit::BandOn {
            effect: at(effect),
            band: at(band),
            on,
        });
    });
    editor.on_set_band_kind(move |effect, band, kind| {
        edit(PresetEdit::BandKind {
            effect: at(effect),
            band: at(band),
            kind: kind.into(),
        });
    });
    editor.on_set_band_setting(move |effect, band, key, value| {
        edit(PresetEdit::BandSetting {
            effect: at(effect),
            band: at(band),
            key: key.into(),
            value,
        });
    });
    editor.on_add_band(move |effect| edit(PresetEdit::AddBand { effect: at(effect) }));
    editor.on_remove_band(move |effect, band| {
        edit(PresetEdit::RemoveBand {
            effect: at(effect),
            band: at(band),
        });
    });
    editor.on_turn_dial(|kind, share| with_controller(|controller| controller.turn_dial(&kind, share)));
    editor.on_save_as(|name| with_controller(|controller| controller.save_preset_as(name.trim())));
    editor.on_delete_preset(|name| with_controller(|controller| controller.send(Command::DeletePreset(name.into()))));
    editor.on_restore_original(move || edit(PresetEdit::RestoreOriginal));
}

/// The mouse page asks for its changes through the `MouseEditor` global. Slots, DPI and
/// intervals come as Slint's `int` (`i32`): out of range, the change is not sent.
fn connect_mouse_editor(window: &AppWindow) {
    let editor = window.global::<MouseEditor>();
    let edit = |edit: MouseEdit| with_controller(|controller| controller.edit_mouse(edit));
    let slot = move |slot: i32, make: fn(u8) -> MouseEdit| {
        if let Ok(slot) = u8::try_from(slot) {
            edit(make(slot));
        }
    };
    editor.on_retry(|| with_controller(|controller| controller.open_mouse_page()));
    editor.on_show_profile(|number| with_controller(|controller| controller.show_mouse_profile(number)));
    editor.on_activate_profile(move || edit(MouseEdit::ActivateProfile));
    editor.on_set_profile_enabled(move |enabled| edit(MouseEdit::ProfileEnabled { enabled }));
    editor.on_set_ram(|on| with_controller(|controller| controller.set_mouse_ram(on)));
    editor.on_show_layer(|g_shift| with_controller(|controller| controller.show_mouse_layer(g_shift)));
    editor.on_set_dpi(move |slot, dpi| {
        if let (Ok(slot), Ok(dpi)) = (u8::try_from(slot), u16::try_from(dpi)) {
            edit(MouseEdit::Dpi { slot, dpi });
        }
    });
    editor.on_add_dpi_slot(|| with_controller(Controller::add_dpi_slot));
    editor.on_remove_dpi_slot(|slot| with_controller(|controller| controller.remove_dpi_slot(slot)));
    editor.on_set_default_slot(move |index| slot(index, |slot| MouseEdit::DefaultDpiSlot { slot }));
    editor.on_set_shift_slot(move |index| slot(index, |slot| MouseEdit::ShiftDpiSlot { slot }));
    editor.on_select_slot(move |index| slot(index, |slot| MouseEdit::SelectDpiSlot { slot }));
    editor.on_set_rate(|hertz| with_controller(|controller| controller.set_mouse_rate(hertz)));
    editor.on_set_slot_colour(|slot, colour| {
        with_controller(|controller| controller.set_slot_colour(slot, view::mouse::hex_of(colour)));
    });
    editor.on_set_slot_colour_text(|slot, text| {
        with_controller(|controller| {
            if let Some(color) = controller.typed_colour(&text) {
                controller.set_slot_colour(slot, color);
            }
        });
    });
    editor.on_set_lighting(|zone, kind, colour, period, brightness| {
        with_controller(|controller| controller.set_lighting(&zone, &kind, colour, period, brightness));
    });
    editor.on_set_colour_text(|zone, text| with_controller(|controller| controller.set_colour_text(&zone, &text)));
    editor.on_select(|button| with_controller(|controller| controller.select_button(&button)));
    editor.on_set_action(|kind, code, modifiers, name| {
        with_controller(|controller| controller.set_action(&kind, code, modifiers, &name));
    });
    editor.on_factory_action(|| with_controller(Controller::factory_action));
    editor.on_capture(|on| with_controller(|controller| controller.capture_key(on)));
    editor.on_undo(|| with_controller(Controller::undo_mouse));
    editor.on_open_backups(open_backups_folder);
    let more = window.global::<MouseMoreEditor>();
    more.on_set_name(move |name| {
        let name = name.trim().to_owned();
        edit(MouseEdit::ProfileName { name });
    });
    more.on_set_snapping(move |on| edit(MouseEdit::AngleSnapping { on }));
    more.on_set_sleep(move |save_power, switch_off| {
        if let (Ok(save_power_s), Ok(switch_off_s)) = (u16::try_from(save_power), u16::try_from(switch_off)) {
            edit(MouseEdit::Sleep(MouseSleep {
                save_power_s,
                switch_off_s,
            }));
        }
    });
}

/// What only some mice have, on the same page.
fn connect_mouse_tuning(window: &AppWindow) {
    let more = window.global::<MouseMoreEditor>();
    let edit = |edit: MouseEdit| with_controller(|controller| controller.edit_mouse(edit));
    more.on_set_debounce(move |ms| {
        if let Ok(ms) = u8::try_from(ms) {
            edit(MouseEdit::Debounce { ms });
        }
    });
    more.on_set_lift_off(|index| {
        with_controller(|controller| {
            let tuning = controller.mouse.details().and_then(|details| details.tuning.as_ref());
            let chosen = usize::try_from(index)
                .ok()
                .and_then(|index| tuning?.lift_offs_tenths.get(index).copied());
            if let Some(tenths) = chosen {
                controller.edit_mouse(MouseEdit::LiftOff { tenths });
            }
        });
    });
    more.on_set_ripple(move |on| edit(MouseEdit::RippleControl { on }));
    more.on_set_motion_sync(move |on| edit(MouseEdit::MotionSync { on }));
    more.on_set_delay(move |delay, seconds| {
        if let Ok(seconds) = u16::try_from(seconds) {
            edit(MouseEdit::SleepDelay(SleepDelay {
                delay: delay.into(),
                seconds,
            }));
        }
    });
}

/// Shows the folder of the user's presets in Explorer (`%APPDATA%\Rigsapp\audio\presets`,
/// created if needed: the service writes there). Nothing to do with a device: the window may.
fn open_presets_folder() {
    open_folder("APPDATA", &["Rigsapp", "audio", "presets"], "presets");
}

fn open_backups_folder() {
    open_folder("LOCALAPPDATA", &["Rigsapp", "backups"], "backups");
}

/// Shows `%variable%\parts…` in Explorer, created if needed; `what` names it in the log.
/// Shows `file` in Explorer, in its folder.
fn show_file(file: &std::path::Path) {
    let mut explorer = std::process::Command::new("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer has its own way with quotes: they go around the path alone.
        explorer.raw_arg(format!("/select,\"{}\"", file.display()));
    }
    #[cfg(not(windows))]
    explorer.arg(file);
    if let Err(error) = explorer.spawn() {
        log::line(format_args!("{} could not be shown: {error}", file.display()));
    }
}

fn open_folder(variable: &str, parts: &[&str], what: &str) {
    let opened = std::env::var_os(variable)
        .ok_or_else(|| format!("%{variable}% is not set"))
        .map(|dir| {
            parts
                .iter()
                .fold(std::path::PathBuf::from(dir), |folder, part| folder.join(part))
        })
        .and_then(|folder| {
            std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
            std::process::Command::new("explorer.exe")
                .arg(&folder)
                .spawn()
                .map(drop)
                .map_err(|error| format!("cannot start Explorer: {error}"))
        });
    if let Err(error) = opened {
        log::line(format_args!("The {what} folder could not be opened: {error}"));
    }
}

/// The buttons of the title bar, which the window draws itself (`ui/title-bar.slint`).
fn connect_frame(window: &AppWindow) {
    let frame = window.global::<Frame>();
    let weak = window.as_weak();
    frame.on_minimize(move || {
        if let Some(window) = weak.upgrade() {
            window.window().set_minimized(true);
        }
    });
    let weak = window.as_weak();
    frame.on_toggle(move || {
        if let Some(window) = weak.upgrade() {
            window.window().set_maximized(!window.window().is_maximized());
        }
    });
    let weak = window.as_weak();
    frame.on_close(move || {
        if let Some(window) = weak.upgrade()
            && let Err(error) = window.hide()
        {
            log::line(format_args!("The window could not be closed: {error}"));
        }
        leave();
    });
    // Asked by Windows: Alt+F4, the taskbar, even while minimized.
    window.window().on_close_requested(|| {
        leave();
        slint::CloseRequestResponse::HideWindow
    });
}

/// A program that closes Rigsapp's hidden window closes Rigsapp ([`foreground::closes_event_target`]).
#[cfg(windows)]
fn hear_every_close() -> Result<(), slint::PlatformError> {
    use slint::winit_030::winit::platform::windows::EventLoopBuilderExtWindows;
    use slint::winit_030::{SlintEvent, winit::event_loop::EventLoop};
    let mut events = EventLoop::<SlintEvent>::with_user_event();
    events.with_msg_hook(|message| {
        let closes = foreground::closes_event_target(message);
        if closes {
            // Once this message is dealt with: the hook runs between two events.
            let _ = slint::invoke_from_event_loop(|| {
                with_controller(|controller| {
                    if let Some(window) = controller.window.upgrade() {
                        let _ = window.hide();
                    }
                });
                leave();
            });
        }
        closes
    });
    slint::BackendSelector::new()
        .with_winit_event_loop_builder(events)
        .select()
}

/// How long the window's threads have to finish what they are writing.
const LEAVING: std::time::Duration = std::time::Duration::from_secs(6);

/// Ends the program. The last window hidden is enough for Slint, as long as its events still go
/// through: this does not wait for ever.
fn leave() {
    static ASKED: std::sync::Once = std::sync::Once::new();
    ASKED.call_once(|| {
        log::line("The window is closing.");
        let _ = std::thread::Builder::new().name("closing".into()).spawn(|| {
            std::thread::sleep(LEAVING);
            log::line(format_args!(
                "Still running {} s after closing: ended now.",
                LEAVING.as_secs()
            ));
            std::process::exit(0);
        });
    });
    if let Err(error) = slint::quit_event_loop() {
        log::line(format_args!("The event loop could not be ended: {error}"));
    }
}

/// What Windows still draws around a window without its title bar: the shadow, the rounded
/// corners (Windows 11) and a thin border, dark whatever Windows' own mode.
fn dress_frame(window: &slint::Window) {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::window::Theme;
    window.with_winit_window(|winit_window| {
        winit_window.set_theme(Some(Theme::Dark));
        #[cfg(windows)]
        {
            use slint::winit_030::winit::platform::windows::{Color, CornerPreference, WindowExtWindows};
            winit_window.set_undecorated_shadow(true);
            winit_window.set_corner_preference(CornerPreference::Round);
            // `Theme.line`.
            winit_window.set_border_color(Some(Color::from_rgb(0x33, 0x36, 0x38)));
        }
    });
}

/// Minimized or in the background, the window shows no level to the user: the service stops
/// measuring them. Windows tells a minimized window by a size of 0 × 0 (winit has no event of
/// its own for it), and the focus by `Focused`.
///
/// While the mouse page waits for a key to give a button, the keys typed in this window go to
/// it, not to Slint (Escape alone cancels). Only this window's keys, as any window gets them:
/// no keyboard hook, nothing typed elsewhere is seen.
fn follow_window_state(window: &AppWindow) {
    use slint::winit_030::winit::event::{ElementState, WindowEvent};
    use slint::winit_030::winit::keyboard::{Key, ModifiersState, PhysicalKey};
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    let focused = window
        .window()
        .with_winit_window(|winit_window| winit_window.has_focus())
        .unwrap_or(true);
    with_controller(|controller| controller.set_focused(focused));
    let weak = window.as_weak();
    let mut control = false;
    window.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::Resized(size) => {
                let minimized = size.width == 0 || size.height == 0;
                with_controller(|controller| controller.set_minimized(minimized));
            }
            WindowEvent::Focused(focused) => {
                let focused = *focused;
                with_controller(|controller| controller.set_focused(focused));
            }
            // Ctrl alone: AltGr counts as Ctrl and Alt.
            WindowEvent::ModifiersChanged(held) => control = held.state() == ModifiersState::CONTROL,
            WindowEvent::DroppedFile(path) => {
                with_controller(|controller| controller.file_dropped(path));
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let pressed = event.state == ElementState::Pressed;
                    let mut taken = false;
                    with_controller(|controller| taken = controller.key_for_capture(code, pressed, event.repeat));
                    if taken {
                        return EventResult::PreventDefault;
                    }
                }
                let back = matches!(&event.logical_key, Key::Character(typed) if typed.eq_ignore_ascii_case("z"));
                if back && control && event.state == ElementState::Pressed && !event.repeat {
                    // A field takes it first, for what was typed there.
                    if let Some(window) = weak.upgrade() {
                        window.global::<Typing>().set_taken(false);
                    }
                    let weak = weak.clone();
                    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                        if let Some(window) = weak.upgrade().filter(|window| !window.global::<Typing>().get_taken()) {
                            window.global::<Undoing>().invoke_go();
                        }
                    });
                }
                let find = matches!(&event.logical_key, Key::Character(typed) if typed.eq_ignore_ascii_case("f") || typed.eq_ignore_ascii_case("k"));
                if find && control && event.state == ElementState::Pressed && !event.repeat {
                    if let Some(window) = weak.upgrade() {
                        let search = window.global::<Search>();
                        search.set_open(!search.get_open());
                    }
                    return EventResult::PreventDefault;
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

fn log_first_frame(started: Instant) {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if !DONE.replace(true) {
        log::line(format_args!(
            "First frame drawn {} ms after the start.",
            started.elapsed().as_millis()
        ));
    }
}

/// Runs `action` on the controller. A call made while it is already busy (a callback raised
/// by the window while the controller updates it) is dropped and logged rather than panicking.
fn with_controller(action: impl FnOnce(&mut Controller)) {
    CONTROLLER.with(|cell| match cell.try_borrow_mut() {
        Ok(mut controller) => {
            if let Some(controller) = controller.as_mut() {
                action(controller);
            }
        }
        Err(_) => log::line("The window's controller was busy: a call was dropped."),
    });
}

/// The window's side: what the service said ([`Home`]), turned into the window's properties.
struct Controller {
    /// `Weak`: the window belongs to the event loop; the controller only refers to it.
    window: slint::Weak<AppWindow>,
    commands: Sender<Command>,
    home: Home,
    pads: gamepad_page::Page,
    calibration: calibration::Session,
    /// The switches the user just moved, until the service's state says how it went.
    wanted: Wanted,
    /// The voice the user just put on, or took off: shown at once, as `wanted`.
    disguise_wanted: Option<Option<rigsapp_ipc::Disguise>>,
    /// Whether the user can see a meter: the levels are asked for only then.
    levels_view: LevelsView,
    levels_watched: bool,
    /// The last reading was not drawn.
    levels_skipped: bool,
    input_meter: Ballistics,
    output_meter: Ballistics,
    /// What the others hear, in a word; the voices and the sliders of the microphone page.
    heard: view::voice::Heard,
    voices: Rc<VecModel<VoiceChoice>>,
    dials: Rc<VecModel<VoiceDial>>,
    /// The microphone page's list, to find the one chosen by its position.
    microphones: MicrophoneList,
    // Lists shown by the window. `Rc<VecModel>`: shared with the window, which redraws what
    // changes in them.
    devices: Rc<VecModel<DeviceCard>>,
    /// The devices plugged in: on the home page's desk, and in the navigation.
    gear: Rc<VecModel<Gear>>,
    desk: home_page::DeskState,
    navigation: Rc<VecModel<Gear>>,
    inventory: Rc<VecModel<InventoryRow>>,
    wireless: Rc<VecModel<WirelessCard>>,
    profiles: Choices,
    profile_names: Vec<String>,
    notice_lines: Rc<VecModel<SharedString>>,
    microphone_names: Choices,
    preset_names: Choices,
    /// The presets as the service last listed them, and the microphone's.
    presets: Vec<PresetInfo>,
    chosen_preset: Option<String>,
    /// The outputs the headset can play to.
    outputs: OutputList,
    output_names: Choices,
    /// The microphone's preset, and its effect cards.
    preset: PresetView,
    effects: Rc<VecModel<PresetEffect>>,
    /// The lists inside each effect card, kept from one answer of the service to the next while
    /// the preset keeps its shape: Slint keeps the sliders made from the same list (one being
    /// dragged keeps its hold), and only redraws the values that changed.
    effect_lists: Vec<EffectLists>,
    /// The effects and the name of the preset the cards show.
    shown_shape: Option<Vec<String>>,
    shown_name: Option<String>,
    /// The mouse page: what the service said of the mouse, with the user's changes ahead.
    mouse: MouseView,
    /// "RAM only": DPI and lighting tried, not written (never kept from one opening of the page
    /// to the next); `mouse_ram_dpi`: a DPI was tried (the profile's is shown again after).
    mouse_ram: bool,
    mouse_ram_dpi: bool,
    /// The profile the user asked to see (a click on its chip), until it is shown: answers
    /// about another profile, asked before, are not shown meanwhile.
    mouse_wanted: Option<u8>,
    /// The buttons show their G-shift actions.
    mouse_layer: bool,
    /// The button chosen (its id in the device base), and the wait for its key.
    mouse_selected: String,
    capture: Option<Capture>,
    /// The keys' names on the user's keyboard layout, read when the mouse page opens.
    key_names: KeyNames,
    key_lists_shown: bool,
    mouse_profiles: Rc<VecModel<ProfileChip>>,
    mouse_slots: Rc<VecModel<DpiSlot>>,
    mouse_rates: Rc<VecModel<RateChoice>>,
    /// The onboard profiles and the report rates, as the choices of the page.
    mouse_memories: Choices,
    mouse_step_names: Choices,
    /// The outlines of the buttons, on the drawing from above and on the side one.
    mouse_shapes: (Choices, Choices),
    mouse_rate_names: Choices,
    mouse_zones: Rc<VecModel<LightingZone>>,
    mouse_buttons: Rc<VecModel<MouseButtonRow>>,
    mouse_functions: Rc<VecModel<MouseAction>>,
    mouse_delays: Rc<VecModel<MouseDelay>>,

    keyboard: KeyboardView,
    /// The headset page (see `headset_page.rs`).
    headset_settings: HeadsetView,
    /// The battery of the device whose page shows (see `battery_page.rs`).
    battery: battery_page::BatteryView,
    /// The other Logitech devices' pages, and what the mouse page adds (see `logitech_page.rs`).
    logitech: logitech_page::LogitechPages,
    /// The fans page (see `fans_page.rs`).
    fans: fans_page::FansView,
    parts: parts_page::PartsView,
    /// The lights page (see `lights_page.rs`).
    lights: lights_page::LightsView,
    /// The test of a device.
    check: check_page::CheckView,
    /// The page of the lights inside the PC (see `case_page.rs`).
    case: case_page::CaseView,
    /// The connected lamps (see `room_page.rs`).
    room: room_page::RoomView,
    /// The page of the key decks (see `decks_page.rs`).
    decks: decks_page::DecksView,
    keyboard_ram: bool,
    /// Its effects, played on the drawing (see `light_page.rs`).
    light: light_page::LightState,
    keyboard_chosen: Chosen,
    keyboard_keys: Rc<VecModel<KeyCap>>,
    keyboard_groups: Rc<VecModel<KeyCapGroup>>,
    /// Its other tabs: depths, shortcuts, screen (see `setup_page.rs`).
    setup: view::setup::SetupView,
    setup_lists: setup_page::SetupLists,
    /// The animation in the lists.
    animation: Vec<rigsapp_core::screen::Frame>,
    /// The profiles in its own memory (see `onboard_page.rs`).
    onboard: onboard_page::OnboardState,
    /// The user's actions and macros (see `library_page.rs`), on the keyboard and mouse pages.
    library: library_page::LibraryState,
    /// Windows' own settings and volumes (see `pointer_page.rs`, `volumes_page.rs`).
    /// The user's sounds (see `sounds_page.rs`): on the microphone page, and for the actions.
    sounds: sounds_page::SoundsState,
    pointer: pointer_page::PointerState,
    volumes: volumes_page::VolumesState,
    /// Surround and equalizer (see `headset_sound.rs`).
    sound: headset_sound::SoundState,
    welcome: welcome::WelcomeState,
}

/// The lists of an effect card: its settings (main ones, the others), its bands, and each
/// band's settings.
struct EffectLists {
    main_settings: Rc<VecModel<PresetSetting>>,
    more_settings: Rc<VecModel<PresetSetting>>,
    bands: Rc<VecModel<PresetBand>>,
    band_settings: Vec<BandLists>,
}

struct BandLists {
    main: Rc<VecModel<PresetSetting>>,
    more: Rc<VecModel<PresetSetting>>,
}

impl BandLists {
    fn new(band: &rigsapp_ipc::Band) -> Self {
        let (main, more) = view::setting_rows(&band.settings);
        Self {
            main: Rc::new(VecModel::from(main)),
            more: Rc::new(VecModel::from(more)),
        }
    }

    fn update(&self, band: &rigsapp_ipc::Band) {
        let (main, more) = view::setting_rows(&band.settings);
        sync_rows(&self.main, main);
        sync_rows(&self.more, more);
    }

    fn row(&self, band: &rigsapp_ipc::Band) -> PresetBand {
        PresetBand {
            kind: band.kind.as_str().into(),
            on: band.on,
            frequency: view::band_frequency(band),
            main_settings: ModelRc::from(self.main.clone()),
            more_settings: ModelRc::from(self.more.clone()),
        }
    }
}

impl EffectLists {
    fn new(effect: &EffectDetails) -> Self {
        let band_settings: Vec<BandLists> = effect.bands.iter().map(BandLists::new).collect();
        let bands = effect
            .bands
            .iter()
            .zip(&band_settings)
            .map(|(band, lists)| lists.row(band))
            .collect::<Vec<_>>();
        let (main, more) = view::setting_rows(&effect.settings);
        Self {
            main_settings: Rc::new(VecModel::from(main)),
            more_settings: Rc::new(VecModel::from(more)),
            bands: Rc::new(VecModel::from(bands)),
            band_settings,
        }
    }

    /// Only what changed: the same rows as far as the old and the new bands go, bands added or
    /// removed at the end, a band's settings given again when its shape changed. The cards
    /// stay: a slider being dragged keeps its hold, and the page does not scroll.
    fn update(&mut self, effect: &EffectDetails) {
        let (main, more) = view::setting_rows(&effect.settings);
        sync_rows(&self.main_settings, main);
        sync_rows(&self.more_settings, more);
        for (index, band) in effect.bands.iter().enumerate() {
            if let Some(lists) = self.band_settings.get(index) {
                lists.update(band);
                update_row(&self.bands, index, lists.row(band));
            } else {
                let lists = BandLists::new(band);
                self.bands.push(lists.row(band));
                self.band_settings.push(lists);
            }
        }
        while self.band_settings.len() > effect.bands.len() {
            self.band_settings.pop();
            self.bands.remove(self.band_settings.len());
        }
    }

    fn effect_row(&self, effect: &EffectDetails) -> PresetEffect {
        PresetEffect {
            kind: effect.kind.as_str().into(),
            on: effect.on,
            main_settings: ModelRc::from(self.main_settings.clone()),
            more_settings: ModelRc::from(self.more_settings.clone()),
            bands: ModelRc::from(self.bands.clone()),
            more_count: view::more_count(effect),
            at_default: view::at_default(effect),
        }
    }
}

impl Controller {
    fn new(window: &AppWindow, commands: Sender<Command>) -> Self {
        let controller = Self {
            window: window.as_weak(),
            commands,
            home: Home::new(if window.get_demo() {
                microphones::Told::default()
            } else {
                microphones::Told::load()
            }),
            pads: gamepad_page::Page::default(),
            calibration: calibration::Session::default(),
            wanted: Wanted::default(),
            disguise_wanted: None,
            levels_view: LevelsView::default(),
            levels_watched: false,
            levels_skipped: false,
            input_meter: Ballistics::default(),
            output_meter: Ballistics::default(),
            heard: view::voice::Heard::default(),
            voices: Rc::new(VecModel::default()),
            dials: Rc::new(VecModel::default()),
            microphones: MicrophoneList::default(),
            devices: Rc::new(VecModel::default()),
            gear: Rc::new(VecModel::default()),
            desk: home_page::DeskState::new(window),
            navigation: Rc::new(VecModel::default()),
            inventory: Rc::new(VecModel::default()),
            wireless: Rc::new(VecModel::default()),
            profiles: Choices::default(),
            profile_names: Vec::new(),
            notice_lines: Rc::new(VecModel::default()),
            microphone_names: Choices::default(),
            preset_names: Choices::default(),
            presets: Vec::new(),
            chosen_preset: None,
            outputs: OutputList::default(),
            output_names: Choices::default(),
            preset: PresetView::default(),
            effects: Rc::new(VecModel::default()),
            effect_lists: Vec::new(),
            shown_shape: None,
            shown_name: None,
            mouse: MouseView::default(),
            mouse_ram: false,
            mouse_ram_dpi: false,
            mouse_wanted: None,
            mouse_layer: false,
            mouse_selected: String::new(),
            capture: None,
            key_names: KeyNames::english(),
            key_lists_shown: false,
            mouse_profiles: Rc::new(VecModel::default()),
            mouse_slots: Rc::new(VecModel::default()),
            mouse_rates: Rc::new(VecModel::default()),
            mouse_memories: Choices::default(),
            mouse_step_names: Choices::default(),
            mouse_shapes: Default::default(),
            mouse_rate_names: Choices::default(),
            mouse_zones: Rc::new(VecModel::default()),
            mouse_buttons: Rc::new(VecModel::default()),
            mouse_functions: Rc::new(VecModel::default()),
            mouse_delays: Rc::new(VecModel::default()),
            keyboard: KeyboardView::default(),
            headset_settings: HeadsetView::default(),
            battery: battery_page::BatteryView::default(),
            logitech: logitech_page::LogitechPages::default(),
            keyboard_ram: false,
            light: light_page::LightState::load(window.get_demo()),
            keyboard_chosen: Chosen::new(),
            keyboard_keys: Rc::new(VecModel::default()),
            keyboard_groups: Rc::new(VecModel::default()),
            setup: view::setup::SetupView::default(),
            setup_lists: setup_page::SetupLists::default(),
            animation: Vec::new(),
            onboard: onboard_page::OnboardState::default(),
            library: library_page::LibraryState::default(),
            fans: fans_page::FansView::default(),
            parts: parts_page::PartsView::default(),
            lights: lights_page::LightsView::new(window.get_demo()),
            check: check_page::CheckView::default(),
            case: case_page::CaseView::new(window.get_demo()),
            room: room_page::RoomView::default(),
            decks: decks_page::DecksView::default(),
            sounds: sounds_page::SoundsState::new(window.get_demo()),
            pointer: pointer_page::PointerState::new(window.get_demo()),
            volumes: volumes_page::VolumesState::new(window.get_demo()),
            sound: headset_sound::SoundState::new(window.get_demo()),
            welcome: welcome::WelcomeState::default(),
        };
        let editor = window.global::<PresetEditor>();
        editor.set_voices(ModelRc::from(controller.voices.clone()));
        editor.set_dials(ModelRc::from(controller.dials.clone()));
        window.set_devices(ModelRc::from(controller.devices.clone()));
        window.set_inventory(ModelRc::from(controller.inventory.clone()));
        window.set_gear(ModelRc::from(controller.gear.clone()));
        window.set_navigation(ModelRc::from(controller.navigation.clone()));
        window.set_wireless(ModelRc::from(controller.wireless.clone()));
        window.set_notice_lines(ModelRc::from(controller.notice_lines.clone()));
        window
            .global::<PresetEditor>()
            .set_effects(ModelRc::from(controller.effects.clone()));
        let mouse = window.global::<MouseEditor>();
        mouse.set_profiles(ModelRc::from(controller.mouse_profiles.clone()));
        mouse.set_slots(ModelRc::from(controller.mouse_slots.clone()));
        mouse.set_rates(ModelRc::from(controller.mouse_rates.clone()));
        mouse.set_zones(ModelRc::from(controller.mouse_zones.clone()));
        mouse.set_buttons(ModelRc::from(controller.mouse_buttons.clone()));
        mouse.set_functions(ModelRc::from(controller.mouse_functions.clone()));
        window.global::<Brands>().on_of(|device| {
            brands::of(&device).map_or_else(Brand::default, |logo| Brand {
                path: logo.path.into(),
                width: logo.width,
                height: logo.height,
            })
        });
        window.global::<Drawings>().on_of(|id| drawings::drawn(&id));
        window.global::<Drawings>().on_live(|id| drawings::live(&id));
        sprites::connect(window);
        pictures::connect(window);
        effect_art::connect(window);
        scene_art::connect(window);
        pad_places::connect(window);
        plain_error::connect(window);
        key_walk::connect(window);
        search::connect(window);
        window.global::<Shapes>().on_hit(|paths, x, y| {
            shapes::hit(paths.iter().map(String::from), x, y)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(-1)
        });
        let keyboard = window.global::<KeyboardEditor>();
        keyboard.set_keys(ModelRc::from(controller.keyboard_keys.clone()));
        keyboard.set_groups(ModelRc::from(controller.keyboard_groups.clone()));
        controller.light.bind(window);
        controller.logitech.bind(window);
        controller
    }

    fn send(&self, command: Command) {
        #[cfg(test)]
        demo::UNANSWERED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Fails only if the service thread could not start (logged then).
        let _ = self.commands.send(command);
    }

    fn update(&mut self, update: Update) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        match update {
            Update::Studio(request, reply) => match *request {
                rigsapp_ipc::RequestBody::RefreshInventory | rigsapp_ipc::RequestBody::LanguageChanged => {}
                rigsapp_ipc::RequestBody::SetAutostart { on } => preferences::autostart_result(&window, on, &reply),
                rigsapp_ipc::RequestBody::SetTaskbarBattery { on } => {
                    preferences::taskbar_result(&window, on, &reply);
                }
                request @ (rigsapp_ipc::RequestBody::HeadsetSettings
                | rigsapp_ipc::RequestBody::EditHeadsetSettings { .. }) => self.headset_answered(&request, *reply),
                request @ rigsapp_ipc::RequestBody::SetEqualizer { .. } => self.equalizer_answered(&request, &reply),
                rigsapp_ipc::RequestBody::BatteryHistory { .. } => self.battery_answered(*reply),
                request @ (rigsapp_ipc::RequestBody::Cooling
                | rigsapp_ipc::RequestBody::SetCooling { .. }
                | rigsapp_ipc::RequestBody::MarkCooling
                | rigsapp_ipc::RequestBody::UndoCoolingChanges) => self.fans_answered(&request, *reply),
                rigsapp_ipc::RequestBody::SetLightSync { sync } => self.lights_answered(&sync, &reply),
                rigsapp_ipc::RequestBody::SetOwnLights { lights } => self.case_answered(&lights, &reply),
                request @ (rigsapp_ipc::RequestBody::Lamps
                | rigsapp_ipc::RequestBody::SetLamps { .. }
                | rigsapp_ipc::RequestBody::FollowLamps { .. }
                | rigsapp_ipc::RequestBody::SearchLamps { .. }
                | rigsapp_ipc::RequestBody::LinkLamps { .. }
                | rigsapp_ipc::RequestBody::StopLinkingLamps
                | rigsapp_ipc::RequestBody::UnlinkLamps { .. }
                | rigsapp_ipc::RequestBody::PlayLampScene { .. }) => self.room_answered(&request, *reply),
                rigsapp_ipc::RequestBody::MarkDecks => {}
                request @ (rigsapp_ipc::RequestBody::Deck { .. }
                | rigsapp_ipc::RequestBody::EditDeck { .. }
                | rigsapp_ipc::RequestBody::UndoDeckChanges { .. }) => self.decks_answered(&request, *reply),
                request @ (rigsapp_ipc::RequestBody::Logitech { .. }
                | rigsapp_ipc::RequestBody::EditLogitech { .. }) => self.logitech_answered(&request, *reply),
                request @ (rigsapp_ipc::RequestBody::KeyboardSetup { .. }
                | rigsapp_ipc::RequestBody::EditKeyboardSetup { .. }) => self.setup_answered(&request, *reply),
                request @ (rigsapp_ipc::RequestBody::Onboard { .. }
                | rigsapp_ipc::RequestBody::StoreOnboard { .. }
                | rigsapp_ipc::RequestBody::RestoreOnboard { .. }
                | rigsapp_ipc::RequestBody::ChooseOnboard { .. }) => self.onboard_answered(&request, *reply),
                request @ (rigsapp_ipc::RequestBody::Library
                | rigsapp_ipc::RequestBody::Macro { .. }
                | rigsapp_ipc::RequestBody::EditLibrary { .. }) => self.library_answered(&request, *reply),
                request @ (rigsapp_ipc::RequestBody::Sounds
                | rigsapp_ipc::RequestBody::AddSound { .. }
                | rigsapp_ipc::RequestBody::EditSound { .. }
                | rigsapp_ipc::RequestBody::PlaySound { .. }
                | rigsapp_ipc::RequestBody::StopSounds) => self.sounds_answered(&request, *reply),
                rigsapp_ipc::RequestBody::ProfilesChanged => {}
                request => {
                    if self.pads.receive(&window, request, *reply) {
                        self.studio(rigsapp_ipc::RequestBody::Gamepads);
                    }
                }
            },
            Update::Connecting { starting } => window.set_connection(if starting {
                Connection::Starting
            } else {
                Connection::Connecting
            }),
            Update::Connected => {
                window.set_connection(Connection::Connected);
                if window.get_page() == gamepad_page::PAGE {
                    self.studio(rigsapp_ipc::RequestBody::Gamepads);
                }
                if has_buttons(window.get_page()) {
                    self.read_library();
                }
            }
            Update::State(state) => {
                if !window.get_demo() {
                    let preferences = window.global::<Preferences>();
                    preferences.set_start(state.autostart);
                    preferences.set_taskbar_battery(state.taskbar_battery);
                }
                let was_used = self.home.microphone_used();
                let inventory_changed = self.home.inventory_changed(&state);
                let overview = window.global::<Overview>();
                overview.set_mouse(state.devices.iter().any(|d| d.kind == "mouse"));
                overview.set_fans(state.cooling);
                let mixer = window.global::<Mixer>();
                mixer.set_talk_first(state.mix_rules.talk_first);
                mixer.set_even(state.mix_rules.even);
                let habits = window.global::<Habits>();
                habits.set_profiles_alone(state.habits.profiles_alone);
                habits.set_battery_warnings(state.habits.battery_warnings);
                habits.set_deck_swipe(state.habits.deck_swipe);
                habits.set_lamps_off(state.habits.lamps_off);
                habits.set_windows_key_held(state.habits.windows_key_held);
                habits.set_screens_rest(state.habits.screens_rest);
                self.lights_changed(state.lights.clone());
                self.case_changed(&state.lights);
                self.room_changed(state.lamps);
                let decks = state.decks.clone();
                overview.set_keyboard(state.devices.iter().any(|d| d.kind == "keyboard"));
                if inventory_changed {
                    preferences::audio(&window, &state.inventory);
                    use rigsapp_core::inventory::{Feature, Support};
                    let count = |kind: &str| state.inventory.iter().filter(|e| e.kind == kind).count() as i32;
                    overview.set_inputs(count("input"));
                    overview.set_outputs(count("output"));
                    overview.set_monitors(
                        state
                            .inventory
                            .iter()
                            .filter(|e| e.access(Feature::LampArray).is_some())
                            .count() as i32,
                    );
                    window.global::<PadEditor>().set_pad_hint(gamepad_page::suggested(
                        state
                            .inventory
                            .iter()
                            .find(|e| e.support == Support::Controller)
                            .and_then(|e| e.usb_id.as_deref()),
                    ));
                    overview.set_controller(
                        state
                            .inventory
                            .iter()
                            .find(|e| e.support == Support::Controller)
                            .map(|e| e.name.as_str())
                            .unwrap_or_default()
                            .into(),
                    );
                    overview.set_cooler(
                        state
                            .inventory
                            .iter()
                            .find(|e| e.kind == "cooler")
                            .map(|e| e.name.as_str())
                            .unwrap_or_default()
                            .into(),
                    );
                }
                let changes = self.home.set_state(state);
                overview.set_pad(self.home.has_controller());
                self.equalizer_told();
                self.follow_headset_sound();
                self.follow_volumes(changes.equalizer);
                if inventory_changed {
                    if window.get_page() == 8 && !self.levels_view.minimized {
                        window.global::<Hardware>().invoke_scan();
                    }
                    self.inventory
                        .set_vec(self.home.inventory_rows(window.global::<InventoryText>()));
                }
                self.wanted = Wanted::default();
                self.disguise_wanted = None;
                if changes.devices {
                    self.send(Command::ReadDevices);
                }
                if changes.profile {
                    self.send(Command::ReadProfiles);
                }
                if self.levels_view.page == HEADSET_PAGE && (changes.microphone || changes.preset) {
                    self.read_preset_if_changed();
                }
                if self.levels_view.page == MICROPHONE_PAGE {
                    if changes.microphone || inventory_changed {
                        self.read_microphone_lists();
                    }
                    if changes.microphone || changes.preset {
                        self.read_preset_if_changed();
                    }
                    if !was_used && self.home.microphone_used() {
                        // A microphone just used, on this page: as if the page opened.
                        self.send(Command::MarkPreset);
                        self.send(Command::ReadOutputs);
                    } else if changes.headset_output && self.home.headset().is_some() {
                        self.send(Command::ReadOutputs);
                    }
                }
                if self.welcome.is_open() && (changes.microphone || inventory_changed) {
                    self.send(Command::ReadMicrophones);
                }
                if self.levels_view.page == MOUSE_PAGE {
                    self.follow_the_mouse(changes.devices, changes.mouse);
                }
                if self.levels_view.page == KEYBOARD_PAGE {
                    self.follow_the_keyboard(changes.devices, changes.keyboard);
                    if changes.setup {
                        self.setup_changed();
                    }
                }
                if self.levels_view.page == 0 && (changes.devices || changes.keyboard) {
                    self.read_home_keyboard();
                }
                if self.levels_view.page == 0 && (changes.devices || changes.mouse) {
                    self.read_home_mouse();
                }
                if [MOUSE_PAGE, gamepad_page::PAGE].contains(&self.levels_view.page)
                    || self.levels_view.page >= logitech_page::FIRST_PAGE
                {
                    self.follow_logitech(changes.logitech);
                }
                self.follow_decks(&decks, changes.decks);
                self.follow_sounds();
                if self.levels_view.page == HEADSET_PAGE {
                    self.follow_the_headset(changes.headset_plugged, changes.headset);
                } else if changes.headset_plugged {
                    // The navigation and its card on the home page.
                    self.show_headset();
                }
                self.show_state(&window);
                self.follow_battery();
                // The microphone may have started or stopped.
                self.watch_levels_if_shown();
            }
            Update::Levels(levels) => {
                // A last reading may arrive after the meters left the screen.
                if self.levels_watched {
                    let now = Instant::now();
                    let output = self.output_meter.read(levels.output_dbfs, now);
                    if self.levels_view.page == MICROPHONE_PAGE {
                        window.set_input_level(self.input_meter.read(levels.input_dbfs, now));
                        window.set_output_level(output);
                        let heard = self.heard.read(levels.input_dbfs, levels.output_dbfs, now);
                        window.global::<PresetEditor>().set_heard(heard.into());
                    } else {
                        // Each move makes Slint look at the whole page: the small meter of the
                        // home page moves at every second reading.
                        self.levels_skipped = !self.levels_skipped;
                        if !self.levels_skipped {
                            window.set_output_level(output);
                        }
                    }
                }
            }
            Update::Microphones(microphones) => {
                let pointed = usize::try_from(window.get_microphone_index())
                    .ok()
                    .and_then(|index| self.microphones.ids.get(index).cloned());
                self.microphones = MicrophoneList::new(&microphones, &self.home.told);
                self.check_calibration_device();
                if let Some(names) = self.microphone_names.update(shared(&self.microphones.names)) {
                    window.set_microphones(names);
                }
                window.set_microphone_index(self.microphones.suggested(pointed.as_deref(), &self.home.told));
                window.set_microphone_unplugged(self.microphones.unplugged);
                microphones::show(&window, &self.home.told, &self.microphones.windows);
            }
            Update::Presets { presets, chosen } => {
                let names: Vec<String> = presets.iter().map(|preset| preset.name.clone()).collect();
                if let Some(names) = self.preset_names.update(shared(&names)) {
                    window.set_presets(names);
                }
                self.presets = presets;
                self.chosen_preset = chosen;
                self.show_preset_index(&window);
            }
            Update::Outputs(outputs) => {
                self.outputs = OutputList::new(&outputs);
                if let Some(names) = self.output_names.update(shared(&self.outputs.names)) {
                    window.set_outputs(names);
                }
                window.set_output_index(self.outputs.chosen);
                // Windows' default output is now known, until the headset has played.
                window.set_headset(self.headset_card());
            }
            Update::Preset(details) => {
                self.preset.set(details);
                self.show_preset(&window);
            }
            Update::PresetFailed(error) => {
                log::line(format_args!("The preset could not be changed: {error}"));
                // Asked just before the microphone was let go: asking again would fail the same way,
                // without end.
                if self.home.microphone_used() {
                    // The cards show what was asked: back to what is.
                    self.read_preset();
                    self.show_notice(&window, NoticeKind::PresetFailed, "", vec![error]);
                }
            }
            Update::HeadsetFailed(error) => {
                log::line(format_args!("The headset could not be changed: {error}"));
                // The buttons and the list show what was asked: back to what is.
                self.wanted.listening = None;
                self.wanted.headset_bypass = None;
                self.wanted.muted = None;
                self.wanted.own_voice = None;
                self.disguise_wanted = None;
                self.show_disguise(&window);
                window.set_microphone(self.home.microphone_card(self.wanted));
                window.set_headset(self.headset_card());
                window.set_output_index(self.outputs.chosen);
                self.show_notice(&window, NoticeKind::HeadsetFailed, "", vec![error]);
            }
            Update::Devices(details) => {
                self.home.set_details(details);
                set_if_changed(&self.devices, self.home.device_cards());
                self.show_gear();
            }
            Update::Profiles { names, active } => {
                if let Some(names) = self
                    .profiles
                    .update(names.iter().map(|name| name.as_str().into()).collect())
                {
                    window.set_profiles(names);
                }
                window.set_profile_index(view::profile_index(&names, active.as_deref()));
                self.profile_names = names;
                self.show_library();
            }
            Update::ProfileApplied { profile, parts } => {
                window.set_applying_profile(false);
                let (kind, lines) = view::profile_notice(&parts);
                self.show_notice(&window, kind, &profile, lines);
            }
            Update::SettingsRestored(result) => health_page::restored(&window, result),
            Update::ProfileFailed { profile, error } => {
                window.set_applying_profile(false);
                self.show_profile_index(&window);
                self.show_notice(&window, NoticeKind::ProfileFailed, &profile, vec![error]);
            }
            Update::MicrophoneFailed(error) => {
                log::line(format_args!("The microphone could not be set: {error}"));
                self.wanted = Wanted::default();
                self.disguise_wanted = None;
                window.set_microphone(self.home.microphone_card(self.wanted));
                // The lists show what was asked: back to what is.
                window.set_microphone_index(self.microphones.chosen);
                if self.levels_view.page == MICROPHONE_PAGE {
                    self.send(Command::ReadPresets);
                }
                self.show_notice(&window, NoticeKind::MicrophoneFailed, "", vec![error]);
            }
            Update::Mouse(details) => {
                // A read for a mouse since unplugged.
                if self.mouse_id().as_deref() != Some(details.device.as_str()) {
                    return;
                }
                match self.mouse_wanted {
                    // The answer to an earlier read or change: the profile asked for comes.
                    Some(wanted) if wanted != details.profile => return,
                    _ => self.mouse_wanted = None,
                }
                let before = self.mouse.profile();
                if self.mouse.has_failed() {
                    // It could not be marked either: "Undo my changes" starts from here.
                    self.send(Command::MarkMouse(details.device.clone()));
                }
                self.mouse.set(details);
                // The mouse uses another profile (its profile button): what was tried is gone.
                if self.mouse_ram && (before != self.mouse.profile() || !self.mouse.ram_possible()) {
                    self.mouse_ram = false;
                    self.mouse_ram_dpi = false;
                    self.mouse.leave_ram();
                    log::line("Mouse page: RAM only ends (the mouse uses another profile).");
                }
                self.show_mouse();
            }
            Update::MouseFailed { change, error } => {
                if !change || self.mouse.keeps_all() {
                    // The profile asked for could not be read: the page stays where it is.
                    self.mouse_wanted = None;
                }
                if change {
                    // The page shows what was asked: back to what is.
                    self.read_mouse();
                } else if self.levels_view.page != MOUSE_PAGE {
                    // Read for the home page only, which does without: a sleeping mouse is no error.
                    log::line(format_args!("The mouse was not read for the home page: {error}"));
                    return;
                } else if self.mouse.failed(&error) {
                    // The page itself says it, with a button to try again.
                    self.show_mouse();
                    return;
                }
                let kind = if change {
                    NoticeKind::MouseFailed
                } else {
                    NoticeKind::MouseUnread
                };
                self.show_notice(&window, kind, "", vec![error]);
            }
            Update::Keyboard(details) => self.keyboard_read(details),
            Update::KeyboardFailed { change, error } => self.keyboard_failed(change, error),
            Update::Lost => self.disconnected(&window, Connection::Lost),
            // Its version is in the log: the versions of a build in progress are all 0.1.0, only
            // the protocol tells them apart.
            Update::Outdated { .. } => self.disconnected(&window, Connection::Outdated),
            Update::Unreachable(error) => {
                window.set_connection_error(error.into());
                self.disconnected(&window, Connection::Unreachable);
            }
            // Quit in the service's menu, or the end of the session: the window goes with it.
            Update::Stopping => leave(),
        }
    }

    /// The user said which microphone it is.
    fn microphones_named(&mut self) {
        if let Some(window) = self.window.upgrade() {
            self.show_state(&window);
        }
        self.send(Command::ReadMicrophones);
    }

    fn show_state(&mut self, window: &AppWindow) {
        set_if_changed(&self.devices, self.home.device_cards());
        let wireless = self.home.wireless_cards();
        if !window.get_demo() {
            sprites::leave_for_menu(window, &wireless);
        }
        set_if_changed(&self.wireless, wireless);
        self.show_gear();
        window.set_microphone(self.home.microphone_card(self.wanted));
        window.set_headset(self.headset_card());
        self.show_disguise(window);
        let (before, now) = (
            window.get_active_profile(),
            self.home.active_profile().unwrap_or_default(),
        );
        window.set_active_profile(now.into());
        if !before.is_empty() && !now.is_empty() && before != now {
            self.light_again();
        }
        window.set_game_profile(self.home.game_profile().unwrap_or_default().into());
        if !window.get_applying_profile() {
            self.show_profile_index(window);
        }
    }

    /// The devices plugged in: the navigation and the home page.
    fn show_gear(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let gear = self.home.gear(&window.global::<Overview>().get_webcam());
        let navigation = self.home.navigation(&gear, window.get_page());
        self.desk
            .show(&window, view::gear::each_once(gear.clone()), &navigation);
        let microphone = gear.iter().find(|device| device.page == MICROPHONE_PAGE);
        window.set_microphone_name(microphone.map(|device| device.name.clone()).unwrap_or_default());
        sync_rows(&self.navigation, navigation);
        sync_rows(&self.gear, gear);
        self.show_welcome();
    }

    /// The keyboard drawn on the home page, in its colours: read when the page opens, and when
    /// they change.
    fn read_home_keyboard(&self) {
        if let Some(device) = self.home.keyboard() {
            self.send(Command::ReadKeyboard(device.id.clone()));
        }
    }

    /// The DPI steps the home page offers: those of the profile in use.
    fn read_home_mouse(&mut self) {
        self.mouse_wanted = None;
        if let Some(device) = self.mouse_id() {
            self.send(Command::ReadMouse { device, profile: None });
        }
    }

    /// The home page shows the volume of the programs that play and a few readings of the PC: read
    /// only while it is seen. Its clock and its music cost nothing between two changes.
    fn glance(&self) {
        if let Some(window) = self.window.upgrade() {
            let shown = self.levels_view.page == 0 && !self.levels_view.minimized;
            let seen = shown && self.levels_view.focused;
            // The volumes are in the menu, whatever the page.
            window
                .global::<Mixer>()
                .invoke_glance(self.levels_view.focused && !self.levels_view.minimized);
            let hardware = self.levels_view.page == HARDWARE_PAGE && self.levels_view.focused;
            window.global::<Host>().invoke_glance(seen || hardware);
            self.desk.seen(&window, shown);
        }
    }

    /// A device of the base chosen on the desk: its quick settings are those of the page.
    fn choose_on_desk(&mut self, unit: &str) {
        self.home.select_device(unit);
        self.show_gear();
        let is = |device: Option<&rigsapp_ipc::Device>| device.is_some_and(|device| device.id == unit);
        if is(self.home.keyboard()) {
            self.read_home_keyboard();
        } else if is(self.home.mouse()) {
            self.read_home_mouse();
        }
    }

    fn show_preset_index(&self, window: &AppWindow) {
        window.set_preset_index(view::preset_index(&self.presets, self.chosen_preset.as_deref()));
        let voices = view::voice::voices(&self.presets, self.chosen_preset.as_deref());
        let editor = window.global::<PresetEditor>();
        editor.set_voice(voices.iter().find(|voice| voice.chosen).cloned().unwrap_or_default());
        editor.set_places(voices.iter().map(|voice| voice.place + 1).max().unwrap_or(0));
        set_if_changed(&self.voices, voices);
    }

    /// The headset, with the buttons just pressed; until it has played, the output the list
    /// marks as chosen (Windows' default one).
    fn headset_card(&self) -> HeadsetCard {
        let default_output = usize::try_from(self.outputs.chosen)
            .ok()
            .and_then(|index| self.outputs.names.get(index))
            .map(String::as_str);
        self.home.headset_card(self.wanted, default_output)
    }

    fn show_profile_index(&self, window: &AppWindow) {
        window.set_profile_index(view::profile_index(&self.profile_names, self.home.active_profile()));
    }

    fn show_notice(&self, window: &AppWindow, kind: NoticeKind, subject: &str, lines: Vec<String>) {
        self.notice_lines
            .set_vec(lines.into_iter().map(SharedString::from).collect::<Vec<_>>());
        window.set_notice_subject(subject.into());
        window.set_notice(kind);
    }

    /// The preset's cards, from what the service last said and the user's changes since. While
    /// the preset keeps its shape, the lists are updated in place (see `effect_lists`).
    fn show_preset(&mut self, window: &AppWindow) {
        let editor = window.global::<PresetEditor>();
        editor.set_preset(view::preset_card(self.preset.details()));
        sync_rows(&self.dials, view::voice::dials(self.preset.details()));
        let Some(details) = self.preset.details() else {
            self.effects.set_vec(Vec::new());
            self.effect_lists.clear();
            self.shown_shape = None;
            self.shown_name = None;
            return;
        };
        // Another preset: its cards start with their main settings only.
        if self.shown_name.as_deref() != Some(details.name.as_str()) {
            editor.set_generation(editor.get_generation().wrapping_add(1));
            self.shown_name = Some(details.name.clone());
        }
        let shape = view::preset_shape(details);
        if self.shown_shape.as_ref() == Some(&shape) {
            for (index, (effect, lists)) in details.effects.iter().zip(&mut self.effect_lists).enumerate() {
                lists.update(effect);
                update_row(&self.effects, index, lists.effect_row(effect));
            }
        } else {
            self.effect_lists = details.effects.iter().map(EffectLists::new).collect();
            self.effects.set_vec(
                details
                    .effects
                    .iter()
                    .zip(&self.effect_lists)
                    .map(|(effect, lists)| lists.effect_row(effect))
                    .collect::<Vec<_>>(),
            );
            self.shown_shape = Some(shape);
        }
    }

    /// Reads the preset again if the service has a newer one than the cards show.
    fn read_preset_if_changed(&self) {
        if self.home.microphone_used() && self.home.preset_revision() != self.preset.revision() {
            self.read_preset();
        }
    }

    fn read_preset(&self) {
        self.send(Command::ReadPreset);
    }

    /// A change from an effect card: shown at once when it is a value or a switch, sent to the
    /// service, whose answer shows the preset as it then is. Heard at once, in the headset as by
    /// the others.
    fn edit_preset(&mut self, edit: PresetEdit) {
        if self.preset.show_ahead(&edit)
            && let Some(window) = self.window.upgrade()
        {
            self.show_preset(&window);
        }
        self.send(Command::EditPreset(edit));
    }

    /// A slider of the microphone page: the settings behind it change with it.
    fn turn_dial(&mut self, kind: &str, share: f32) {
        let edits = self
            .preset
            .details()
            .map(|details| view::voice::turn(details, kind, share))
            .unwrap_or_default();
        for edit in edits {
            self.edit_preset(edit);
        }
    }

    fn save_preset_as(&mut self, name: &str) {
        self.send(Command::SavePresetAs(name.to_owned()));
    }

    /// The service is gone, or not the right one: what it said no longer holds.
    fn disconnected(&mut self, window: &AppWindow, connection: Connection) {
        window.global::<Preferences>().set_changing(false);
        preferences::audio(window, &[]);
        self.microphones = view::MicrophoneList::default();
        window.set_microphone_index(-1);
        self.home.clear();
        self.inventory.set_vec(Vec::new());
        self.preset.clear();
        self.show_preset(window);
        self.mouse.clear();
        self.mouse_ram = false;
        self.mouse_ram_dpi = false;
        self.capture = None;
        self.pads.stop_listening(window);
        self.show_mouse();
        self.forget_keyboard();
        self.forget_headset();
        self.forget_sounds();
        self.forget_logitech();
        self.wanted = Wanted::default();
        self.disguise_wanted = None;
        self.show_state(window);
        self.follow_battery();
        if let Some(names) = self.profiles.update(Vec::new()) {
            window.set_profiles(names);
        }
        self.profile_names.clear();
        self.watch_levels_if_shown();
        window.set_applying_profile(false);
        window.set_connection(connection);
    }

    fn set_microphone_used(&mut self, used: bool) {
        self.send(Command::SetMicrophoneUsed(used));
    }

    fn set_microphone_on(&mut self, on: bool) {
        self.wanted.on = Some(on);
        self.show_wanted();
        self.send(Command::SetMicrophoneOn(on));
    }

    fn set_bypass(&mut self, on: bool) {
        self.wanted.bypass = Some(on);
        self.show_wanted();
        self.send(Command::SetBypass(on));
    }

    fn show_wanted(&self) {
        if let Some(window) = self.window.upgrade() {
            window.set_microphone(self.home.microphone_card(self.wanted));
            window.set_headset(self.headset_card());
        }
    }

    /// What the headset plays: nothing, the microphone live, or the take.
    fn listen(&mut self, to: Listening) {
        self.wanted.listening = Some(to);
        self.show_wanted();
        self.send(Command::Listen(to));
    }

    fn set_microphone_muted(&mut self, on: bool) {
        self.wanted.muted = Some(on);
        self.show_wanted();
        self.send(Command::SetMicrophoneMuted(on));
    }

    fn set_own_voice(&mut self, on: bool, volume: i32) {
        let volume = volume.clamp(0, 100) as u8;
        self.wanted.own_voice = Some((on, volume));
        self.show_wanted();
        self.send(Command::SetOwnVoice { on, volume });
    }

    fn set_headset_bypass(&mut self, on: bool) {
        self.wanted.headset_bypass = Some(on);
        self.show_wanted();
        self.send(Command::SetHeadsetBypass(on));
    }

    /// `index`: its position in the headset's list of outputs.
    fn choose_output(&mut self, index: i32) {
        let id = usize::try_from(index)
            .ok()
            .and_then(|index| self.outputs.ids.get(index));
        if let Some(id) = id
            && index != self.outputs.chosen
        {
            self.send(Command::ChooseHeadsetOutput(id.clone()));
        }
    }

    fn start_microphone(&self, index: i32) {
        if self.home.microphone_used() {
            return;
        }
        if let Some(id) = usize::try_from(index).ok().and_then(|i| self.microphones.ids.get(i)) {
            self.send(Command::StartMicrophone(id.clone()));
        }
    }

    /// `index`: its position in the microphone page's list.
    fn choose_microphone(&mut self, index: i32) {
        self.cancel_calibration();
        let id = usize::try_from(index)
            .ok()
            .and_then(|index| self.microphones.ids.get(index));
        if let Some(id) = id
            && index != self.microphones.chosen
        {
            self.send(Command::ChooseMicrophone(id.clone()));
        }
    }

    fn choose_preset(&mut self, name: &str) {
        self.send(Command::ChoosePreset(name.to_owned()));
    }

    fn studio(&self, request: rigsapp_ipc::RequestBody) {
        self.send(Command::Studio(Box::new(request)));
    }
    fn page_shown(&mut self, page: i32) {
        if let Some(window) = self.window.upgrade() {
            self.pads.stop_listening(&window);
        }
        if self.levels_view.page == gamepad_page::PAGE && page != gamepad_page::PAGE {
            self.settle_pads();
        }
        if page == gamepad_page::PAGE {
            self.pads.open();
            self.studio(rigsapp_ipc::RequestBody::Gamepads);
        }
        let left_the_microphone = self.levels_view.page == MICROPHONE_PAGE && page != MICROPHONE_PAGE;
        let left_the_mouse = self.levels_view.page == MOUSE_PAGE && page != MOUSE_PAGE;
        let left_the_keyboard = self.levels_view.page == KEYBOARD_PAGE && page != KEYBOARD_PAGE;
        let left_a_logitech = self.levels_view.page >= logitech_page::FIRST_PAGE && page != self.levels_view.page;
        let left_a_deck = self.levels_view.page == decks_page::PAGE && page != decks_page::PAGE;
        self.levels_view.page = page;
        self.watch_pads();
        if left_a_deck || left_the_mouse || left_the_keyboard || left_a_logitech {
            self.close_library();
        }
        if has_buttons(page) {
            self.read_library();
            self.studio(rigsapp_ipc::RequestBody::Sounds);
        }
        self.read_windows_settings();
        if left_the_keyboard {
            self.leave_keyboard_page();
        }
        self.show_gear();
        self.glance();
        if page == 0 {
            self.read_home_keyboard();
            self.read_home_mouse();
        }
        if page == KEYBOARD_PAGE {
            self.open_keyboard_page();
        }
        if page == fans_page::PAGE {
            self.open_fans_page();
        }
        if page == lights_page::PAGE {
            self.open_lights_page();
        } else {
            self.play_lights();
        }
        self.play_parts();
        if page == case_page::PAGE {
            self.open_case_page();
        }
        self.show_room_page(page);
        if left_a_deck {
            self.leave_decks_page();
        }
        if page == decks_page::PAGE {
            self.open_decks_page();
        }
        if page == HEADSET_PAGE {
            // "Isolate my voice" is there too.
            self.read_preset_if_changed();
            self.open_headset_page();
        }
        if left_the_mouse {
            // RAM only is never kept: the mouse shows its profile again.
            self.leave_mouse_ram();
            self.capture = None;
            self.show_mouse();
        }
        if page == MOUSE_PAGE {
            self.open_mouse_page();
            self.open_mouse_options();
        }
        if left_a_logitech {
            self.capture = None;
        }
        if page >= logitech_page::FIRST_PAGE {
            self.read_key_names();
            self.open_logitech_page(page);
        }
        if page == gamepad_page::PAGE {
            self.open_logitech_page(page);
        }
        self.open_headset_sound();
        self.follow_battery();
        // The user is done listening: the headset stops and the take is freed (it lives in
        // memory only, as long as the user needs it).
        if left_the_microphone {
            self.cancel_calibration();
            self.leave_sounds();
        }
        if left_the_microphone && let Some(headset) = self.home.headset() {
            if headset.listening != Listening::Off {
                log::line("Microphone page left: the headset stops.");
                self.wanted.listening = None;
                self.send(Command::Listen(Listening::Off));
            }
            if headset.take_ms.is_some() || headset.recording {
                log::line("Microphone page left: the take is freed.");
                self.send(Command::ForgetTake);
            }
        }
        if page == MICROPHONE_PAGE {
            self.open_sounds();
            self.read_microphone_lists();
            if self.home.microphone_used() {
                self.read_preset();
                // "Undo my changes" goes back to the preset as the page finds it.
                self.send(Command::MarkPreset);
                self.send(Command::ReadOutputs);
            }
        }
        self.watch_levels_if_shown();
    }

    /// What the page shows of Windows' own settings, which other programs change too.
    fn read_windows_settings(&mut self) {
        match self.levels_view.page {
            MOUSE_PAGE | KEYBOARD_PAGE | HARDWARE_PAGE => self.read_pointer(),
            0 => self.read_volumes(),
            MIXER_PAGE | HEADSET_PAGE => {
                self.read_volumes();
                self.read_headset_sound();
            }
            page if page >= logitech_page::FIRST_PAGE => {
                self.read_pointer();
                self.read_headset_sound();
            }
            _ => {}
        }
    }

    /// The tiles of the lighting effects move only in a window the user looks at.
    fn play_tiles(&self) {
        if let Some(window) = self.window.upgrade() {
            let awake = self.levels_view.focused
                && !self.levels_view.minimized
                && window.global::<Preferences>().get_animations();
            window.global::<EffectArt>().set_awake(awake);
        }
    }

    fn set_minimized(&mut self, minimized: bool) {
        self.levels_view.minimized = minimized;
        self.watch_pads();
        if minimized && let Some(window) = self.window.upgrade() {
            self.pads.stop_listening(&window);
        }
        if let Some(window) = self.window.upgrade()
            && [HARDWARE_PAGE, lights_page::PAGE, case_page::PAGE, room_page::PAGE].contains(&window.get_page())
        {
            window.global::<Hardware>().invoke_watch(!minimized);
        }
        if let Some(window) = self.window.upgrade()
            && window.get_page() == MIXER_PAGE
        {
            window
                .global::<Mixer>()
                .invoke_watch(!minimized && self.levels_view.focused);
        }
        if let Some(window) = self.window.upgrade()
            && window.get_page() == webcam_page::PAGE
        {
            window.global::<Webcam>().invoke_watch(!minimized);
        }
        self.glance();
        self.play_tiles();
        self.watch_levels_if_shown();
        self.play_light();
        self.play_lights();
        self.play_parts();
        self.play_room();
    }

    fn set_focused(&mut self, focused: bool) {
        if !focused && let Some(window) = self.window.upgrade() {
            self.pads.stop_listening(&window);
        }
        let regained = focused && !self.levels_view.focused;
        let changed = focused != self.levels_view.focused;
        self.levels_view.focused = focused;
        if changed
            && self.levels_view.page == MIXER_PAGE
            && let Some(window) = self.window.upgrade()
        {
            window
                .global::<Mixer>()
                .invoke_watch(focused && !self.levels_view.minimized);
        }
        if regained {
            self.read_windows_settings();
            if let Some(window) = self.window.upgrade() {
                backdrop::seen_again(&window);
            }
        }
        if !focused && self.library.view.is_recording() {
            self.change_macro(|view| view.record(false));
        }
        self.glance();
        self.play_tiles();
        self.watch_levels_if_shown();
        self.play_light();
        self.play_lights();
        self.play_parts();
        self.play_room();
        if self.levels_view.page == MOUSE_PAGE {
            if regained {
                // The mouse may have changed meanwhile (its buttons, G HUB).
                self.read_mouse();
            } else if !focused && self.capture.take().is_some() {
                // The keys now go to another window: no longer waiting for one.
                self.show_mouse();
            }
        }
        if regained && self.levels_view.page == HEADSET_PAGE {
            // Its microphone may have been plugged in meanwhile: nothing tells.
            self.read_headset();
        }
        if self.levels_view.page == KEYBOARD_PAGE && !focused && self.capture.take().is_some() {
            self.show_keyboard();
        }
        if self.levels_view.page >= logitech_page::FIRST_PAGE && !focused && self.capture.take().is_some() {
            self.show_logitech();
        }
        if self.levels_view.page == MICROPHONE_PAGE && !focused {
            self.stop_waiting_for_sound_key();
        }
        if self.levels_view.page == decks_page::PAGE && !focused && self.capture.take().is_some() {
            self.show_decks();
        }
        if self.levels_view.page == KEYBOARD_PAGE && regained {
            // Its own keys may have chosen another profile meanwhile.
            self.onboard_tab_shown();
        }
    }

    fn meter_on_screen(&mut self, page: i32, name: &str, on_screen: bool) {
        self.levels_view.meter_on_screen(page, name, on_screen);
        self.watch_levels_if_shown();
    }

    fn read_microphone_lists(&self) {
        self.send(Command::ReadMicrophones);
        self.send(Command::ReadPresets);
    }

    /// Asks for the levels while the user can see a meter, and only then (the service measures
    /// them for nothing otherwise).
    fn watch_levels_if_shown(&mut self) {
        let hidden = self.levels_view.why_hidden(self.home.microphone_runs());
        let shown = hidden.is_none();
        if shown == self.levels_watched {
            return;
        }
        self.levels_watched = shown;
        match hidden {
            None => log::line("Levels shown: asked for."),
            Some(why) => log::line(format_args!("Levels hidden ({why}): no longer asked for.")),
        }
        self.send(Command::WatchLevels(shown));
        if !shown && let Some(window) = self.window.upgrade() {
            self.clear_levels(&window);
        }
    }

    fn clear_levels(&mut self, window: &AppWindow) {
        window.set_input_level(self.input_meter.reset());
        window.set_output_level(self.output_meter.reset());
        self.heard = view::voice::Heard::default();
        window.global::<PresetEditor>().set_heard("silent".into());
    }

    fn choose_profile(&mut self, name: &str) {
        if self
            .home
            .active_profile()
            .is_some_and(|active| active.eq_ignore_ascii_case(name))
        {
            return;
        }
        if let Some(window) = self.window.upgrade() {
            window.set_applying_profile(true);
            window.set_notice(NoticeKind::None);
        }
        self.send(Command::ApplyProfile(name.to_owned()));
    }

    fn restart_service(&mut self) {
        if let Some(window) = self.window.upgrade() {
            window.set_connection(Connection::Starting);
        }
        self.send(Command::Restart);
    }

    pub(crate) fn dismiss_notice(&mut self) {
        if let Some(window) = self.window.upgrade() {
            window.set_notice(NoticeKind::None);
        }
    }

    /// The mouse of the device base that is plugged in (the page shows the first one).
    fn mouse_id(&self) -> Option<String> {
        self.home.mouse().map(|device| device.id.clone())
    }

    /// The page opens: the keys' names (the layout may have changed), the mouse read, and
    /// "Undo my changes" starting from here.
    fn open_mouse_page(&mut self) {
        self.read_key_names();
        self.mouse_layer = false;
        self.mouse_selected.clear();
        self.mouse.clear();
        self.mouse_wanted = None;
        if let Some(device) = self.mouse_id() {
            self.send(Command::ReadMouse {
                device: device.clone(),
                profile: None,
            });
            self.send(Command::MarkMouse(device));
        }
        self.show_mouse();
    }

    /// The keys' names, as the keyboard layout is now.
    fn read_key_names(&mut self) {
        let names = KeyNames::of_layout();
        if names != self.key_names || !self.key_lists_shown {
            self.key_names = names;
            self.show_key_lists();
        }
    }

    /// What this program words by itself is said again; the rest of the window follows by itself.
    /// The other pages write theirs as they open.
    fn language_changed(&mut self, window: &AppWindow) {
        self.key_lists_shown = false;
        self.read_key_names();
        gamepad_page::name_keys(window);
        if let Some(device) = self.keyboard_id() {
            self.send(Command::ReadKeyboard(device));
        }
        self.show_state(window);
        self.show_gear();
    }

    fn show_key_lists(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let editor = window.global::<MouseEditor>();
        let keys = view::mouse::key_choices(&self.key_names);
        let groups: Vec<KeyGroup> = view::mouse::key_groups(&keys)
            .into_iter()
            .map(|(group, keys)| KeyGroup {
                group: group.into(),
                keys: ModelRc::new(VecModel::from(keys)),
            })
            .collect();
        editor.set_keys(ModelRc::new(VecModel::from(keys)));
        editor.set_key_groups(ModelRc::new(VecModel::from(groups)));
        self.key_lists_shown = true;
    }

    /// The service's state changed while the page shows: a mouse plugged in or out, or the
    /// mouse changed (written, its profile or DPI buttons).
    fn follow_the_mouse(&mut self, plugged: bool, changed: bool) {
        let device = self.mouse_id();
        let shown = self.mouse.details().map(|details| details.device.clone());
        if plugged && device != shown {
            self.mouse_ram = false;
            self.mouse_ram_dpi = false;
            self.mouse_wanted = None;
            self.capture = None;
            self.mouse.clear();
            if let Some(device) = device {
                self.send(Command::ReadMouse {
                    device: device.clone(),
                    profile: None,
                });
                self.send(Command::MarkMouse(device));
            }
            self.show_mouse();
        } else if changed {
            self.read_mouse();
        }
    }

    /// Reads the mouse again: the profile shown, or the one in use if the page shows it (it
    /// follows the profile button).
    fn read_mouse(&self) {
        let Some(device) = self.mouse_id() else {
            return;
        };
        let shown = self
            .mouse
            .details()
            .filter(|details| details.device == device)
            .filter(|details| {
                !details
                    .profiles
                    .iter()
                    .any(|profile| profile.number == details.profile && profile.active)
            })
            .map(|details| details.profile);
        // A profile asked for and not shown yet: that one.
        let profile = self.mouse_wanted.or(shown);
        self.send(Command::ReadMouse { device, profile });
    }

    /// Everything the page shows of the mouse.
    fn show_mouse(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let editor = window.global::<MouseEditor>();
        let mut card = self.mouse.card(self.home.mouse().is_some(), self.mouse_ram);
        card.can_undo |= self.logitech.mouse_can_undo();
        set_if_changed(&self.mouse_profiles, self.mouse.profile_chips());
        sync_rows(&self.mouse_slots, self.mouse.slots(self.mouse_ram));
        set_if_changed(&self.mouse_rates, self.mouse.rates());
        sync_rows(&self.mouse_zones, self.mouse.zones(self.mouse_ram));
        let layer = self.mouse_layer && card.g_shift;
        let buttons = self.mouse.buttons(layer, &self.key_names);
        let selected = buttons
            .iter()
            .find(|row| row.button == self.mouse_selected.as_str())
            .cloned();
        if selected.is_none() {
            self.mouse_selected.clear();
        }
        if selected.is_none() || !card.profile_valid || card.ram {
            self.capture = None;
        }
        for (view, shown) in [("top", &mut self.mouse_shapes.0), ("left", &mut self.mouse_shapes.1)] {
            // One per button, in the same order; nothing for those of the other drawing.
            let paths = buttons
                .iter()
                .map(|row| if row.view == view { row.shape.clone() } else { "".into() });
            if let Some(paths) = shown.update(paths.collect()) {
                if view == "top" {
                    editor.set_top_shapes(paths);
                } else {
                    editor.set_left_shapes(paths);
                }
            }
        }
        sync_rows(&self.mouse_buttons, buttons);
        let index_of = |found: Option<usize>| found.and_then(|index| i32::try_from(index).ok()).unwrap_or(-1);
        let memories = self.mouse_profiles.iter().map(|chip| chip.number.to_string().into());
        if let Some(memories) = self.mouse_memories.update(memories.collect()) {
            editor.set_memories(memories);
        }
        editor.set_memory_in_use(index_of(self.mouse_profiles.iter().position(|chip| chip.active)));
        let rates = self.mouse_rates.iter().map(|rate| rate.hertz.to_string().into());
        if let Some(rates) = self.mouse_rate_names.update(rates.collect()) {
            editor.set_rate_names(rates);
        }
        editor.set_rate(index_of(self.mouse_rates.iter().position(|rate| rate.chosen)));
        let steps = self.mouse_slots.iter().map(|slot| slot.dpi.to_string().into());
        if let Some(steps) = self.mouse_step_names.update(steps.collect()) {
            editor.set_step_names(steps);
        }
        editor.set_step_in_use(index_of(self.mouse_slots.iter().position(|slot| slot.in_use)));
        editor.set_mouse(card);
        editor.set_g_shift_layer(layer);
        editor.set_selected(self.mouse_selected.as_str().into());
        editor.set_selected_row(selected.unwrap_or_default());
        editor.set_capturing(self.capture.is_some());
        set_if_changed(&self.mouse_functions, self.mouse.functions());
        sync_rows(&self.mouse_delays, self.mouse.delays());
        let more = window.global::<MouseMoreEditor>();
        more.set_more(self.mouse.more(self.mouse_ram));
        more.set_tuning(MouseTuning {
            delays: ModelRc::from(self.mouse_delays.clone()),
            ..self.mouse.tuning()
        });
        self.show_logitech();
    }

    /// Another of the mouse's profiles shown (`number` from 1). RAM only is for the profile in
    /// use: it ends.
    fn show_mouse_profile(&mut self, number: i32) {
        let (Some(device), Ok(number)) = (self.mouse_id(), u8::try_from(number)) else {
            return;
        };
        if self.mouse.profile() == Some(number) && self.mouse_wanted.is_none() {
            return;
        }
        self.leave_mouse_ram();
        self.capture = None;
        self.mouse_wanted = Some(number);
        if self.mouse.keeps_all() {
            // Only the profile in use can be shown: this one becomes it.
            self.send(Command::EditMouse {
                device,
                profile: Some(number),
                ram: false,
                edit: MouseEdit::ActivateProfile,
            });
            return;
        }
        self.send(Command::ReadMouse {
            device,
            profile: Some(number),
        });
    }

    /// A change of the page, to the profile shown: shown at once, then sent. In RAM only, the
    /// DPI and the lighting are tried on the mouse; nothing else is sent (it would be written).
    fn edit_mouse(&mut self, edit: MouseEdit) {
        let Some(device) = self.mouse_id() else {
            return;
        };
        let live = matches!(edit, MouseEdit::Dpi { .. } | MouseEdit::Lighting { .. });
        let ram = self.mouse_ram && live;
        if self.mouse_ram && !live && !matches!(edit, MouseEdit::SelectDpiSlot { .. }) {
            log::line(format_args!(
                "Mouse page, RAM only: {edit:?} not sent (it would be written)."
            ));
            return;
        }
        if ram && matches!(edit, MouseEdit::Dpi { .. }) {
            self.mouse_ram_dpi = true;
        }
        self.mouse.show_ahead(&edit, ram);
        self.show_mouse();
        let profile = self.mouse.profile();
        self.send(Command::EditMouse {
            device,
            profile,
            ram,
            edit,
        });
    }

    fn set_mouse_ram(&mut self, on: bool) {
        if on {
            if self.mouse_ram || !self.mouse.ram_possible() {
                return;
            }
            self.mouse_ram = true;
            self.capture = None;
            log::line("Mouse page: RAM only.");
        } else {
            self.leave_mouse_ram();
        }
        self.show_mouse();
    }

    /// Out of RAM only: the mouse shows its profile's DPI and lighting again, then is read.
    fn leave_mouse_ram(&mut self) {
        if !self.mouse_ram {
            return;
        }
        self.mouse_ram = false;
        let tried = self.mouse.leave_ram();
        let tried_dpi = std::mem::take(&mut self.mouse_ram_dpi);
        let Some(device) = self.mouse_id() else {
            return;
        };
        let profile = self.mouse.profile();
        let edit = |edit: MouseEdit| Command::EditMouse {
            device: device.clone(),
            profile,
            ram: true,
            edit,
        };
        for (zone, effect) in tried {
            // An effect Rigsapp does not know cannot be shown: the next profile change will.
            if effect != LightingEffect::Unknown {
                self.send(edit(MouseEdit::Lighting { zone, effect }));
            }
        }
        if tried_dpi
            && let Some(details) = self.mouse.details()
            && let Some(slot) = details.dpi_slot_in_use
            && let Some(Some(dpi)) = details.dpi_slots.get(usize::from(slot))
        {
            self.send(edit(MouseEdit::Dpi { slot, dpi: *dpi }));
        }
        log::line("Mouse page: RAM only left, the profile's DPI and lighting shown again.");
        self.send(Command::ReadMouse { device, profile });
    }

    fn show_mouse_layer(&mut self, g_shift: bool) {
        self.mouse_layer = g_shift;
        self.capture = None;
        self.show_mouse();
    }

    /// The slots in use, changed by `change` (given how many slots there are and the highest
    /// DPI); one slot at least.
    fn change_dpi_slots(&mut self, change: impl FnOnce(&mut Vec<u16>, usize, u16)) {
        let Some(details) = self.mouse.details() else {
            return;
        };
        let mut values: Vec<u16> = details.dpi_slots.iter().map_while(|dpi| *dpi).collect();
        let max = details
            .dpi_ranges
            .iter()
            .map(|range| range.max)
            .max()
            .unwrap_or(u16::MAX);
        change(&mut values, details.dpi_slots.len(), max);
        if !values.is_empty() {
            self.edit_mouse(MouseEdit::DpiSlots { values });
        }
    }

    /// A slot more, at twice the last one's DPI (as far as the sensor goes).
    fn add_dpi_slot(&mut self) {
        if self.mouse.keeps_all() {
            let Some(details) = self.mouse.details() else { return };
            let values: Vec<u16> = details.dpi_slots.iter().map_while(|dpi| *dpi).collect();
            let max = details
                .dpi_ranges
                .iter()
                .map(|range| range.max)
                .max()
                .unwrap_or(u16::MAX);
            if let (Ok(slot), Some(&last)) = (u8::try_from(values.len()), values.last()) {
                let dpi = last.saturating_mul(2).min(max);
                self.edit_mouse(MouseEdit::Dpi { slot, dpi });
            }
            return;
        }
        self.change_dpi_slots(|values, slots, max| {
            if let Some(&last) = values.last()
                && values.len() < slots
            {
                values.push(last.saturating_mul(2).min(max));
            }
        });
    }

    /// The slot goes; the default and "sniper" slots, and the one in use, keep their DPI
    /// (the service moves them with it).
    fn remove_dpi_slot(&mut self, slot: i32) {
        let Some(details) = self.mouse.details() else {
            return;
        };
        let used = details.dpi_slots.iter().take_while(|dpi| dpi.is_some()).count();
        if let Ok(slot) = u8::try_from(slot)
            && usize::from(slot) < used
            && used > 1
        {
            self.edit_mouse(MouseEdit::RemoveDpiSlot { slot });
        }
    }

    fn set_lighting(&mut self, zone: &str, kind: &str, colour: slint::Color, period: i32, brightness: i32) {
        if let Some(effect) = view::mouse::effect_of(kind, colour, period, brightness) {
            self.edit_mouse(MouseEdit::Lighting {
                zone: zone.to_owned(),
                effect,
            });
        }
    }

    /// Reports per second, as this mouse takes them.
    fn set_mouse_rate(&mut self, hertz: i32) {
        let Ok(hertz) = u16::try_from(hertz) else { return };
        if self.mouse.keeps_all() {
            self.edit_mouse(MouseEdit::ReportRateHz { hertz });
        } else if let Some(interval_ms) = 1000u16.checked_div(hertz).and_then(|ms| u8::try_from(ms).ok()) {
            self.edit_mouse(MouseEdit::ReportRate { interval_ms });
        }
    }

    fn set_slot_colour(&mut self, slot: i32, color: String) {
        if let Ok(slot) = u8::try_from(slot) {
            self.edit_mouse(MouseEdit::DpiColour { slot, color });
        }
    }

    /// A colour as typed ("RRGGBB" given back); the page says it is not one otherwise.
    fn typed_colour(&self, text: &str) -> Option<String> {
        let hex = view::mouse::parse_hex(text);
        if hex.is_none()
            && let Some(window) = self.window.upgrade()
        {
            let error = format!(
                "\u{201c}{}\u{201d} is not a colour: six hexadecimal digits, as FF8800",
                text.trim()
            );
            self.show_notice(&window, NoticeKind::MouseFailed, "", vec![error]);
        }
        hex
    }

    /// A colour typed for a zone: its effect keeps it (breathing), or it becomes fixed.
    fn set_colour_text(&mut self, zone: &str, text: &str) {
        let Some(hex) = self.typed_colour(text) else {
            return;
        };
        let Some(shown) = self
            .mouse
            .zones(self.mouse_ram)
            .into_iter()
            .find(|known| known.zone == zone)
        else {
            return;
        };
        let kind = if shown.effect == "breathing" {
            "breathing"
        } else {
            "fixed"
        };
        let colour = view::mouse::colour_of(&hex);
        self.set_lighting(zone, kind, colour, shown.period, shown.brightness);
    }

    fn select_button(&mut self, button: &str) {
        if self.mouse_selected != button {
            self.mouse_selected = button.to_owned();
            self.capture = None;
        }
        self.show_mouse();
    }

    /// An action for the chosen button, as the page names it (see `MouseAction`).
    fn set_action(&mut self, kind: &str, code: i32, modifiers: i32, name: &str) {
        match view::mouse::action_of(kind, code, modifiers, name) {
            Some(action) => self.set_button_action(action),
            None => log::line(format_args!(
                "Mouse page: no action \"{kind}\" ({code}, {modifiers}, {name})."
            )),
        }
    }

    fn set_button_action(&mut self, action: ButtonAction) {
        self.capture = None;
        if self.mouse_selected.is_empty() {
            self.show_mouse();
            return;
        }
        self.edit_mouse(MouseEdit::Button {
            button: self.mouse_selected.clone(),
            g_shift: self.mouse_layer,
            action,
        });
    }

    fn factory_action(&mut self) {
        if self.mouse_selected.is_empty() {
            return;
        }
        self.capture = None;
        self.edit_mouse(MouseEdit::ButtonFactory {
            button: self.mouse_selected.clone(),
            g_shift: self.mouse_layer,
        });
    }

    /// Waits (or no longer) for a key or a click for the chosen button.
    fn capture_key(&mut self, on: bool) {
        self.capture = (on && !self.mouse_selected.is_empty() && !self.mouse_ram).then(Capture::default);
        self.show_mouse();
    }

    /// A key in the window: `true` if it was taken for the chosen button (Slint must not see
    /// it). Held down, a key repeats: only its first press counts.
    fn key_for_capture(
        &mut self,
        code: slint::winit_030::winit::keyboard::KeyCode,
        pressed: bool,
        repeat: bool,
    ) -> bool {
        if self.check.takes_keys() {
            return true;
        }
        if self.levels_view.page == gamepad_page::PAGE
            && let Some(window) = self.window.upgrade()
        {
            return self.pads.key(&window, code, pressed, repeat);
        }
        if self.key_for_macro(keys::usage_of(code), pressed, repeat) {
            return true;
        }
        let Some(capture) = self.capture.as_mut() else {
            return false;
        };
        let Some(usage) = keys::usage_of(code) else {
            // A key no button can send (a media key…): ignored, still waiting.
            return true;
        };
        if repeat {
            return true;
        }
        let captured = if pressed {
            capture.press(usage)
        } else {
            capture.release(usage)
        };
        match captured {
            Some(captured) if self.levels_view.page == MICROPHONE_PAGE => self.key_for_sound(captured),
            Some(captured) if self.levels_view.page == KEYBOARD_PAGE => self.key_for_keys(captured),
            Some(captured) if self.levels_view.page == decks_page::PAGE => self.key_for_deck(captured),
            Some(captured) if self.levels_view.page >= logitech_page::FIRST_PAGE => self.key_for_control(captured),
            Some(Captured::Key { usage, modifiers }) => {
                self.set_button_action(ButtonAction::Key { usage, modifiers });
            }
            Some(Captured::Cancelled) => {
                self.capture = None;
                self.show_mouse();
            }
            None => {}
        }
        true
    }

    fn undo_mouse(&mut self) {
        let Some(device) = self.mouse_id() else {
            return;
        };
        self.leave_mouse_ram();
        self.capture = None;
        let profile = self.mouse.profile();
        self.send(Command::UndoMouseChanges { device, profile });
        self.undo_mouse_options();
    }
}

/// Its device has buttons or keys, which the user's own actions can be given to.
fn has_buttons(page: i32) -> bool {
    [MOUSE_PAGE, KEYBOARD_PAGE, decks_page::PAGE].contains(&page) || page >= logitech_page::FIRST_PAGE
}

fn shared(texts: &[String]) -> Vec<SharedString> {
    texts.iter().map(|text| text.as_str().into()).collect()
}

/// The names of a drop-down list. Slint's `ComboBox` updates the name it shows when it gets
/// another list (`changed model`), not when the rows of its list change: a list changed in
/// place would keep showing a name no longer in it (a deleted preset). So a list that changes
/// is given as a new one.
#[derive(Default)]
struct Choices(Vec<SharedString>);

impl Choices {
    /// The new list for the window, if it changed.
    fn update(&mut self, names: Vec<SharedString>) -> Option<ModelRc<SharedString>> {
        (self.0 != names).then(|| {
            self.0.clone_from(&names);
            ModelRc::new(VecModel::from(names))
        })
    }
}

/// Sets the rows that changed; another number of rows: all of them.
fn sync_rows<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    if model.row_count() == items.len() {
        for (index, item) in items.into_iter().enumerate() {
            update_row(model, index, item);
        }
    } else {
        model.set_vec(items);
    }
}

fn update_row<T: Clone + PartialEq + 'static>(model: &VecModel<T>, index: usize, item: T) {
    if model.row_data(index).as_ref() != Some(&item) {
        model.set_row_data(index, item);
    }
}

/// Replaces the list only when it changed: the window then keeps what it drew.
fn set_if_changed<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    if !model.iter().eq(items.iter().cloned()) {
        model.set_vec(items);
    }
}
