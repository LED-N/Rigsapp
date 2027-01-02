//! Exercise all pages against the demo service without opening a native window,
//! starting the real service or changing the user's settings. Set RIGSAPP_SNAPSHOTS=1
//! to keep the rendered frames under target/preview for visual review.
use super::{
    AppWindow, CONTROLLER, CaseLights, Connection, Hardware, LightSync, Mixer, PadEditor, Scenes, case_page,
    lights_page,
};
use rigsapp_ipc::FanHelper;
use slint::platform::{
    self, EventLoopProxy, Platform, WindowAdapter,
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
};
use slint::{ComponentHandle, EventLoopError, Model, PhysicalSize, PlatformError, platform::WindowEvent};
use std::{
    path::Path,
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

type Message = Box<dyn FnOnce() + Send>;
struct Proxy(Sender<Message>);
impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, event: Message) -> Result<(), EventLoopError> {
        self.0.send(event).map_err(|_| EventLoopError::EventLoopTerminated)
    }
}
struct Demo {
    window: Rc<MinimalSoftwareWindow>,
    // For the next window made, instead of the app's.
    other: std::cell::RefCell<Option<Rc<MinimalSoftwareWindow>>>,
    tx: Sender<Message>,
    rx: Receiver<Message>,
}
/// Kept to be looked at, when asked (RIGSAPP_SNAPSHOTS).
fn save(name: &str, frame: &slint::SharedPixelBuffer<slint::Rgba8Pixel>) {
    if std::env::var_os("RIGSAPP_SNAPSHOTS").is_none() {
        return;
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/preview");
    std::fs::create_dir_all(&folder).unwrap();
    let file = std::fs::File::create(folder.join(format!("page-{name}.png"))).unwrap();
    let mut encoder = png::Encoder::new(file, frame.width(), frame.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fastest);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(frame.as_bytes())
        .unwrap();
}
impl Demo {
    /// The drivers, the webcam, the other lights, the controllers and the microphone, used one after
    /// the other.
    fn last_checks(&self, window: &AppWindow) -> Result<(), PlatformError> {
        // The driver card: nothing newer for the keyboard, one for the mouse, then installed.
        let drivers = window.global::<super::Drivers>();
        // The card asks at the event loop's next turn.
        let settle = || (0..3).for_each(|_| self.pump(window));
        window.set_page(3);
        settle();
        window.global::<super::SetupEditor>().invoke_show_tab(6);
        // Drawn once, for the card to be there and ask.
        self.snapshot(window, 1181, 1700)?;
        settle();
        // Already checked, when the list of them was shown before.
        assert!(drivers.get_known() && drivers.get_generic());
        drivers.invoke_check();
        self.pump(window);
        assert!(drivers.get_checked() && drivers.get_offers().row_count() == 0);
        self.snapshot(window, 1181, 1700)?;
        window.set_page(2);
        settle();
        window.global::<super::Sections>().set_open(6);
        self.snapshot(window, 1182, 2100)?;
        settle();
        assert_eq!(
            (drivers.get_provider(), drivers.get_generic()),
            ("Logitech".into(), false)
        );
        assert_eq!(drivers.get_offers().row_count(), 1);
        drivers.invoke_install();
        self.pump(window);
        assert_eq!(drivers.get_offers().row_count(), 0);
        assert_eq!(drivers.get_result(), "installed");
        self.snapshot(window, 1183, 2100)?;
        // How it ended stays with its device.
        window.set_page(3);
        settle();
        window.global::<super::SetupEditor>().invoke_show_tab(6);
        self.snapshot(window, 1181, 1700)?;
        settle();
        assert_eq!(drivers.get_result(), "");
        window.set_page(10);
        self.pump(window);
        let webcam = window.global::<super::Webcam>();
        let exposure = webcam.get_light().row_data(0).unwrap();
        let gain = || webcam.get_light().iter().find(|row| row.id == "gain").unwrap();
        assert!(exposure.auto && !gain().enabled);
        webcam.invoke_set(exposure.id, exposure.value, false);
        webcam.invoke_set_look("warm".into());
        webcam.invoke_show_preview(true);
        self.pump(window);
        assert!(!webcam.get_light().row_data(0).unwrap().auto);
        assert!(gain().enabled);
        assert_eq!((webcam.get_look(), webcam.get_preview()), ("warm".into(), "on".into()));
        assert_eq!(webcam.get_backgrounds().row_count(), 8);
        webcam.invoke_set_background("sand".into());
        self.pump(window);
        assert_eq!(
            (webcam.get_background(), webcam.get_effects()),
            ("sand".into(), "present".into())
        );
        // What Rigsapp adjusts, kept in a preset and found again.
        webcam.invoke_set("mirror".into(), 0, false);
        webcam.invoke_set("vibrance".into(), 40, false);
        webcam.invoke_save_preset("Soirée jeu".into());
        self.pump(window);
        let evening = || {
            webcam
                .get_presets()
                .iter()
                .find(|preset| preset.name == "Soirée jeu")
                .unwrap()
        };
        assert!(webcam.get_adjusted() && evening().current);
        self.snapshot(window, 1190, 1650)?;
        webcam.invoke_reset();
        self.pump(window);
        assert!(!webcam.get_adjusted() && !evening().current);
        webcam.invoke_use_preset("Soirée jeu".into());
        self.pump(window);
        assert!(webcam.get_adjusted() && evening().current);
        webcam.invoke_delete_preset("Soirée jeu".into());
        self.pump(window);
        assert_eq!(webcam.get_presets().row_count(), 3);
        webcam.invoke_undo();
        self.pump(window);
        assert_eq!(
            (webcam.get_background(), webcam.get_look()),
            ("blur".into(), "natural".into())
        );
        assert!(!webcam.get_can_undo());
        webcam.invoke_set_blur(35);
        webcam.invoke_set_effects(true);
        self.pump(window);
        assert_eq!((webcam.get_background(), webcam.get_blur()), ("blur".into(), 35));
        assert_eq!(webcam.get_effects(), "present");
        self.snapshot(window, 770, 2500)?;
        window.set_page(9);
        self.pump(window);
        // The headset page: a change shows, and an answer keeps it.
        let headset = window.global::<super::HeadsetEditor>();
        assert!(headset.get_headset().read && headset.get_headset().on);
        assert!(!headset.get_can_undo());
        headset.invoke_set_auto_off(30);
        headset.invoke_set_muted(true);
        self.pump(window);
        assert_eq!((headset.get_headset().auto_off, headset.get_headset().muted), (30, 1));
        assert!(headset.get_can_undo());
        headset.invoke_undo();
        self.pump(window);
        assert_eq!((headset.get_headset().auto_off, headset.get_headset().muted), (20, 0));
        assert!(!headset.get_can_undo());
        self.keyboard_setup(window)?;
        // The other lights of the PC, among those of its case.
        window.set_page(14);
        self.pump(window);
        window.global::<super::Sections>().set_open(2);
        let hw = window.global::<super::Hardware>();
        assert_eq!(hw.get_sdk_lights().row_count(), 0);
        hw.invoke_sdk_scan();
        self.pump(window);
        assert_eq!(hw.get_sdk_lights().row_count(), 2);
        let first = hw.get_sdk_lights().row_data(0).unwrap();
        assert!(first.sdk && first.writable && !first.active);
        hw.invoke_sdk_paint(first.key.clone(), "#0f1234".into(), "#1122ef".into(), 50);
        self.pump(window);
        assert!(hw.get_sdk_lights().row_data(0).unwrap().active);
        self.snapshot(window, 880, 2050)?;
        hw.invoke_sdk_undo(first.key);
        self.pump(window);
        assert!(!hw.get_sdk_lights().row_data(0).unwrap().active);
        window.global::<super::Sections>().set_open(1);
        let lamp = hw.get_lamps().row_data(0).unwrap();
        let style = super::LightStyle {
            first: "#A58CFF".into(),
            last: "#34E0CC".into(),
            level: 83,
            effect: 3,
            pace: 2,
            reverse: true,
        };
        hw.invoke_paint(lamp.key.clone(), style.clone());
        self.pump(window);
        assert!(hw.get_lamps().row_data(0).unwrap().active);
        assert_eq!(hw.get_lamps().row_data(0).unwrap().style, style);
        window.set_page(4);
        self.pump(window);
        let _ = window.window().take_snapshot()?;
        window.set_page(8);
        self.pump(window);
        assert!(hw.get_monitoring());
        window.set_page(14);
        self.pump(window);
        window.global::<super::Sections>().set_open(1);
        self.snapshot(window, 785, 2080)?;
        assert_eq!(hw.get_lamps().row_data(0).unwrap().style, style);
        // Verify that the visible preview resumes, not just its backing data.
        let prior = window.window().take_snapshot()?;
        std::thread::sleep(Duration::from_millis(115));
        self.pump(window);
        let latest = window.window().take_snapshot()?;
        assert!(
            prior.as_bytes() != latest.as_bytes(),
            "lighting preview is not animating"
        );
        // Opened again with the light on: undoing leaves it so, whatever was tried since.
        assert!(!hw.get_can_undo());
        hw.invoke_release(lamp.key);
        self.pump(window);
        assert!(!hw.get_lamps().row_data(0).unwrap().active && hw.get_can_undo());
        hw.invoke_undo();
        self.pump(window);
        assert_eq!(hw.get_lamps().row_data(0).unwrap().style, style);
        assert!(!hw.get_can_undo());
        // Exercise the real bindings, new game selection, cancel and apply.
        super::with_controller(|c| c.pads.by_hand = true);
        window.set_page(6);
        self.pump(window);
        let sections = window.global::<super::Sections>();
        sections.set_open(2);
        let e = window.global::<PadEditor>();
        {
            use slint::winit_030::winit::keyboard::KeyCode;
            let input = |code, pressed, repeat| {
                let mut taken = false;
                super::with_controller(|c| taken = c.key_for_capture(code, pressed, repeat));
                taken
            };
            assert!(!input(KeyCode::F7, true, false));
            e.invoke_listen("back".into(), 0, "L4".into());
            self.snapshot(window, 786, 540)?;
            assert!(input(KeyCode::ControlLeft, true, false));
            assert!(input(KeyCode::ShiftRight, true, false));
            assert!(input(KeyCode::F7, true, true));
            assert_eq!(e.get_listening().as_str(), "L4");
            assert!(input(KeyCode::F7, true, false));
            assert!(e.get_listening().is_empty() && e.get_dirty());
            assert!(
                e.get_actions()
                    .iter()
                    .any(|label| label.as_str() == rigsapp_core::language::pick("Ctrl + Shift + F7", "Ctrl + Maj + F7"))
            );
            e.invoke_revert();
            e.invoke_listen("back".into(), 1, "L5".into());
            assert!(input(KeyCode::Escape, true, false));
            assert!(!e.get_dirty() && e.get_listening().is_empty());
            e.invoke_listen("back".into(), 1, "L5".into());
            assert!(input(KeyCode::ShiftLeft, true, false));
            assert!(input(KeyCode::ShiftLeft, false, false));
            assert!(
                e.get_actions()
                    .iter()
                    .any(|label| label.as_str() == rigsapp_core::language::pick("Shift", "Maj"))
            );
            e.invoke_revert();
            e.invoke_listen("back".into(), 2, "R4".into());
            super::with_controller(|c| c.set_focused(false));
            assert!(!input(KeyCode::F3, true, false));
            assert!(!e.get_dirty() && e.get_listening().is_empty());
            super::with_controller(|c| c.set_focused(true));
        }
        sections.set_open(5);
        e.set_adding(true);
        e.invoke_fetch(1);
        self.pump(window);
        assert_eq!(e.get_choices().row_count(), 1);
        e.invoke_search("unmatched".into());
        assert_eq!(e.get_choices().row_count(), 0);
        e.invoke_search("CIRCUIT".into());
        self.snapshot(window, 1024, 1130)?;
        e.invoke_pick();
        e.set_adding(false);
        assert!(e.get_dirty() && e.get_profile() > 0);
        e.invoke_edit("output".into(), 0, 2);
        e.invoke_edit("desktop-layout".into(), 0, 2);
        e.invoke_edit("priority".into(), 0, 2);
        sections.set_open(1);
        e.invoke_shortcut("buttons".into(), 0, 0, 3);
        assert!(e.get_actions().iter().any(|a| a.as_str() == "Ctrl + Alt + A"));
        self.snapshot(window, 980, 1430)?;
        assert_eq!(e.get_meters().row_count(), 3);
        e.invoke_select_meter(1);
        assert_eq!(e.get_live().source, 1);
        assert_eq!(e.get_live().battery, 56);
        assert_eq!(e.get_live().levels.row_data(4), Some(0));
        assert_eq!(e.get_live().pressed.row_data(1), Some(true));
        self.snapshot(window, 785, 720)?;
        e.invoke_select_meter(0);
        assert_eq!(e.get_live().battery, 79);
        e.invoke_select_meter(1);
        e.invoke_edit("family".into(), 0, 1);
        sections.set_open(2);
        e.invoke_edit("output".into(), 0, 1);
        e.invoke_edit("sony-touch".into(), 0, 1);
        e.invoke_edit("sony-speed".into(), 0, 132);
        e.invoke_edit("sony-vibration".into(), 0, 1);
        assert!(e.get_sony_vibration());
        e.invoke_edit("sony-click".into(), 0, 12);
        e.invoke_shortcut("sony-mic".into(), 0, 0, 1);
        assert!(e.get_sony_motion() && e.get_sony_mic() > 21);
        assert_eq!(e.get_sony_speed(), 132);
        assert_eq!(e.get_sony_click(), 12);
        self.snapshot(window, 850, 1470)?;
        e.invoke_select_meter(2);
        assert_eq!(e.get_live().battery, -1);
        assert_eq!(e.get_live().levels.row_data(4), Some(100));
        e.invoke_edit("family".into(), 0, 2);
        e.invoke_edit("back".into(), 3, 5);
        assert_eq!(e.get_back().row_data(3), Some(5));
        self.snapshot(window, 810, 1220)?;
        e.invoke_revert();
        e.invoke_edit("family".into(), 0, 5);
        assert!(e.get_valve() && !e.get_modern());
        e.invoke_save();
        self.pump(window);
        assert_eq!(e.get_meter(), 0);
        assert_eq!(e.get_pictured(), 5);
        self.snapshot(window, 825, 1220)?;
        e.invoke_edit("family".into(), 0, 3);
        e.invoke_save();
        self.pump(window);
        assert!(!e.get_dirty());
        assert_eq!(e.get_profile(), 0);
        e.invoke_edit("priority".into(), 0, 1);
        e.invoke_save();
        self.pump(window);
        assert_eq!(e.get_priority(), 1);
        assert!(!e.get_dirty());
        sections.set_open(3);
        e.invoke_edit("mode".into(), 0, 4);
        self.snapshot(window, 1080, 1360)?;
        e.invoke_revert();
        e.invoke_edit("family".into(), 0, 4);
        e.invoke_save();
        self.pump(window);
        let generic = window.global::<super::GenericPad>();
        assert_eq!(generic.get_devices().row_count(), 1);
        assert!(!generic.get_output());
        generic.invoke_edit("device".into(), 0, 0);
        e.invoke_save();
        self.pump(window);
        assert!(generic.get_online());
        assert_eq!(generic.get_last(), 3);
        generic.invoke_edit("button".into(), 0, 3);
        assert_eq!(generic.get_buttons().row_data(0), Some(3));
        self.snapshot(window, 920, 1120)?;
        generic.invoke_edit("output".into(), 0, 1);
        e.invoke_save();
        self.pump(window);
        assert!(generic.get_output());
        assert_eq!(e.get_live().count, 1);
        // A change from the tray is reflected immediately when idle. Preserve
        // a dirty draft and let Cancel restore the latest service configuration.
        {
            use rigsapp_core::gamepad::{Settings, Status};
            use rigsapp_ipc::{ReplyBody, RequestBody};
            e.invoke_edit("priority".into(), 0, 0);
            super::with_controller(|c| {
                let status = Status {
                    revision: 77,
                    ..Status::default()
                };
                assert!(c.pads.receive(
                    window,
                    RequestBody::GamepadStatus,
                    ReplyBody::GamepadStatus { status: status.clone() }
                ));
                assert!(!c.pads.receive(
                    window,
                    RequestBody::GamepadStatus,
                    ReplyBody::GamepadStatus { status: status.clone() }
                ));
                assert!(!c.pads.receive(
                    window,
                    RequestBody::Gamepads,
                    ReplyBody::Gamepads {
                        settings: Box::new(Settings::default()),
                        status
                    }
                ));
            });
            assert!(e.get_dirty() && e.get_concurrent());
            e.invoke_revert();
            assert!(!e.get_dirty() && !e.get_concurrent() && !e.get_enabled());
            let mut live = e.get_live();
            live.other_mapper = true;
            e.set_live(live);
            // Wait for the switch's 120ms animation to reach its final state.
            let _ = window.window().take_snapshot()?;
            std::thread::sleep(Duration::from_millis(140));
            self.snapshot(window, 770, 630)?;
            e.invoke_steamless();
            assert!(e.get_imported());
            e.invoke_revert();
        }
        // A PC on which Discord is already set to CABLE Output can start directly
        // with another selected input. No implicit capture while choosing.
        window.set_page(1);
        self.pump(window);
        window.invoke_set_microphone_used(false);
        self.pump(window);
        let setup = window.global::<super::SetupCheck>();
        assert!(setup.get_checked() && setup.get_bus());
        assert!(setup.get_cable());
        assert_eq!(window.get_microphone().status, "unused");
        assert_eq!(window.get_microphones().row_count(), 2);
        window.set_microphone_index(1);
        self.snapshot(window, 790, 580)?;
        assert_eq!(window.get_microphone().status, "unused");
        window.invoke_start_microphone(1);
        self.pump(window);
        assert_eq!(window.get_microphone_index(), 1);
        assert_eq!(window.get_microphone().status, "running");
        window.invoke_set_microphone_used(false);
        self.pump(window);
        super::preferences::audio(window, &[]);
        assert!(!setup.get_cable());
        self.snapshot(window, 800, 570)?;
        window.set_page(4);
        self.pump(window);
        setup.set_bus(false);
        setup.set_mapper(true);
        self.snapshot(window, 780, 1390)?;
        window.set_page(0);
        window.set_inventory(Default::default());
        window.set_devices(Default::default());
        window.set_wireless(Default::default());
        window.set_gear(Default::default());
        window.global::<super::Desk>().set_plugged(Default::default());
        window.set_navigation(Default::default());
        window.set_profiles(Default::default());
        window.set_active_profile(Default::default());
        let overview = window.global::<super::Overview>();
        overview.set_mouse(false);
        overview.set_keyboard(false);
        overview.set_inputs(0);
        overview.set_outputs(0);
        overview.set_monitors(0);
        assert!(overview.get_pad());
        overview.set_pad(false);
        overview.set_controller(Default::default());
        overview.set_cooler(Default::default());
        self.snapshot(window, 860, 680)?;
        every_drawing_becomes_a_picture(window);
        window.hide()?;
        Ok(())
    }

    /// No virtual cable, and a microphone whose name says nothing: it is listed all the same, and
    /// the user says which one it is.
    fn first_microphone(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let models = window.global::<super::MicrophoneModels>();
        let setup = window.global::<super::SetupCheck>();
        let installer = setup.get_installer();
        let plugged = |names: &[&str]| {
            let list = names.iter().map(|name| rigsapp_ipc::protocol::Microphone {
                id: (*name).into(),
                name: (*name).into(),
                chosen: false,
                plugged: true,
            });
            super::with_controller(|controller| controller.update(super::Update::Microphones(list.collect())));
        };
        let named = |place: usize| window.get_microphones().row_data(place).unwrap();
        window.set_page(1);
        window.invoke_set_microphone_used(false);
        self.pump(window);
        super::preferences::audio(window, &[]);
        setup.set_installer(true);
        const UNNAMED: &str = "Microphone (USB PnP Audio Device)";
        plugged(&[UNNAMED, "Microphone (USB Live camera)"]);
        assert_eq!(
            (window.get_microphones().row_count(), window.get_microphone_index()),
            (2, -1)
        );
        self.snapshot_as(window, "1-first", 1180, 800)?;
        self.snapshot_as(window, "1-first", 760, 620)?;
        // The only one: no need to point at it.
        plugged(&[UNNAMED]);
        assert_eq!(
            (named(0).as_str(), window.get_microphone_index()),
            ("USB PnP Audio Device", 0)
        );
        self.snapshot_as(window, "1-unnamed", 1180, 800)?;
        let place = models
            .get_titles()
            .iter()
            .position(|title| title == "FIFINE T669")
            .unwrap();
        models.invoke_tell(UNNAMED.into(), i32::try_from(place).unwrap());
        // The demo then lists its own.
        self.pump(window);
        plugged(&[UNNAMED, "Microphone (USB Live camera)"]);
        assert_eq!((named(0).as_str(), window.get_microphone_index()), ("FIFINE T669", 0));
        assert_eq!(models.get_rows().row_data(0).unwrap().model, "t669");
        self.snapshot_as(window, "1-told", 1180, 800)?;
        self.snapshot_as(window, "1-told", 760, 620)?;
        // A sound card says itself that it is one; the user says so of one without a name.
        const CARD: &str = "Mic 1/2 (EVO4)";
        plugged(&[CARD, UNNAMED]);
        window.set_microphone_index(0);
        let card = |place: usize| models.get_rows().row_data(place).unwrap().card;
        assert_eq!((card(0).place.as_str(), card(0).maker.as_str()), ("app", "EVO"));
        assert_eq!(card(1).place, "");
        self.snapshot_as(window, "1-card", 1180, 800)?;
        self.snapshot_as(window, "1-card", 760, 620)?;
        models.invoke_tell(UNNAMED.into(), -2);
        self.pump(window);
        plugged(&[CARD, UNNAMED]);
        assert_eq!(card(1).place, "unsure");
        window.invoke_set_microphone_used(true);
        self.pump(window);
        plugged(&[CARD, UNNAMED]);
        window.set_microphone_index(0);
        self.snapshot_as(window, "1-card-used", 1180, 800)?;
        self.snapshot_as(window, "1-card-used", 760, 620)?;
        window.global::<super::Sections>().set_open(4);
        self.snapshot_as(window, "1-card-own", 1180, 800)?;
        self.snapshot_as(window, "1-card-own", 760, 620)?;
        window.set_page(7);
        self.pump(window);
        let sections = window.global::<super::Sections>();
        super::with_controller(|c| c.volumes_read(super::volumes_page::example_with_cards()));
        for (open, name) in [(0, "7-card"), (2, "7-card-each")] {
            sections.set_open(open);
            self.snapshot_as(window, name, 1180, if open == 0 { 800 } else { 1300 })?;
            self.snapshot_as(window, name, 760, 620)?;
        }
        sections.set_open(0);
        window.set_page(1);
        window.invoke_set_microphone_used(false);
        self.pump(window);
        // Then as it was.
        models.invoke_tell(UNNAMED.into(), -1);
        setup.set_installer(installer);
        window.invoke_set_microphone_used(true);
        super::with_controller(|controller| {
            let entries = controller
                .home
                .state()
                .map(|state| state.inventory.clone())
                .unwrap_or_default();
            if let Some(window) = controller.window.upgrade() {
                super::preferences::audio(&window, &entries);
            }
        });
        self.pump(window);
        assert_eq!(window.get_microphone().name, "Yeti Classic");
        Ok(())
    }

    fn pump(&self, window: &AppWindow) {
        let max = Instant::now() + Duration::from_secs(30);
        loop {
            platform::update_timers_and_animations();
            while let Ok(event) = self.rx.try_recv() {
                event()
            }
            // The demo answers on its own thread: a busy machine may take its time.
            let answered = super::demo::UNANSWERED.load(std::sync::atomic::Ordering::SeqCst) == 0;
            let ready = answered
                && window.get_connection() == Connection::Connected
                && !window.global::<super::Backdrop>().get_drawing()
                && match window.get_page() {
                    4 => window.global::<Scenes>().get_rows().row_count() > 0,
                    6 => {
                        let e = window.global::<PadEditor>();
                        e.get_profiles().row_count() > 0 && !e.get_fetching() && !e.get_pending()
                    }
                    7 => window.global::<Mixer>().get_ready(),
                    8 => window.global::<Hardware>().get_ready(),
                    10 => window.global::<super::Webcam>().get_ready(),
                    11 => window.global::<super::Fans>().get_read(),
                    12 => window.global::<super::Decks>().get_card().read,
                    _ => true,
                };
            let event = self.rx.recv_timeout(Duration::from_millis(12));
            if let Ok(callback) = event {
                callback()
            } else if ready {
                break;
            }
            assert!(
                Instant::now() < max,
                "demo page {} did not become ready (drawing: {})",
                window.get_page(),
                window.global::<super::Backdrop>().get_drawing()
            );
        }
    }
    /// The setup's window.
    fn setup(&self) -> Result<(), PlatformError> {
        use rigsapp_core::setup_talk::{Offer, Said, Step};
        let offer = |replaces: Option<&str>| Offer {
            version: "1.1.0".into(),
            replaces: replaces.map(str::to_owned),
            cable: true,
            running: replaces.is_some(),
            startup: true,
            folder: r"C:\Users\Alex\AppData\Local\Programs\Rigsapp".into(),
        };
        let scale = if std::env::var("RIGSAPP_SCALE").is_ok_and(|scale| scale == "2") {
            2
        } else {
            1
        };
        for (name, offer, said) in [
            ("first", offer(None), None),
            ("cable", offer(None), Some(Said::Doing(Step::Cable))),
            ("update", offer(Some("1.0.0")), None),
            (
                "failed",
                offer(None),
                Some(Said::Failed("Access is denied. (os error 5)".into())),
            ),
        ] {
            let adapter = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            self.other.replace(Some(adapter.clone()));
            let window = super::install::open(&offer)?;
            // As it is now, until the user says otherwise.
            assert!(super::install::choices(&window).startup, "{name}");
            window.window().dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale as f32,
            });
            if let Some(said) = said {
                super::install::heard(&window, said);
            }
            window.show()?;
            for _ in 0..3 {
                let height = (window.get_wanted() * scale as f32).round() as u32;
                adapter.set_size(PhysicalSize::new(620 * scale, height));
                platform::update_timers_and_animations();
                std::thread::sleep(Duration::from_millis(60));
            }
            let frame = window.window().take_snapshot()?;
            assert_eq!(frame.width(), 620 * scale);
            assert!(
                (200 * scale..=620 * scale).contains(&frame.height()),
                "{name}: {} px",
                frame.height()
            );
            save(&format!("install-{name}"), &frame);
            // Enter installs, Escape gives up, but nothing stops what has started.
            let heard = Rc::new(std::cell::Cell::new((0, 0)));
            let count = Rc::clone(&heard);
            window.on_install(move || count.set((count.get().0 + 1, count.get().1)));
            let count = Rc::clone(&heard);
            window.on_leave(move || count.set((count.get().0, count.get().1 + 1)));
            window.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
            for key in [slint::platform::Key::Return, slint::platform::Key::Escape] {
                window
                    .window()
                    .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            }
            let expected = match name {
                "cable" => (0, 0),
                "failed" => (0, 1),
                _ => (1, 1),
            };
            assert_eq!(heard.get(), expected, "{name}");
            window.hide()?;
        }
        Ok(())
    }
    /// What is redrawn piece by piece as the mouse goes over a page is what a full drawing gives.
    fn partial(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use slint::platform::software_renderer::PremultipliedRgbaColor as Pixel;
        for scale in [1.25_f32, 1.5] {
            window
                .window()
                .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
            let (width, height) = ((1181.0 * scale) as u32, (823.0 * scale) as u32);
            self.window.set_size(PhysicalSize::new(width, height));
            for page in [5, 8] {
                window.set_page(page);
                let mut kept = vec![Pixel::default(); (width * height) as usize];
                self.window.request_redraw();
                self.window.draw_if_needed(|renderer| {
                    renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                    renderer.render(&mut kept, width as usize);
                    renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
                });
                for turn in 0..60_u32 {
                    let at = slint::LogicalPosition::new((230 + turn * 211 % 930) as f32, (60 + turn * 13) as f32);
                    window
                        .window()
                        .dispatch_event(WindowEvent::PointerMoved { position: at });
                    platform::update_timers_and_animations();
                    self.window.draw_if_needed(|renderer| {
                        renderer.render(&mut kept, width as usize);
                    });
                }
                std::thread::sleep(Duration::from_millis(400));
                self.pump(window);
                self.window.draw_if_needed(|renderer| {
                    renderer.render(&mut kept, width as usize);
                });
                let full = window.window().take_snapshot()?;
                let wrong = kept
                    .iter()
                    .zip(full.as_slice())
                    .filter(|(a, b)| a.red.abs_diff(b.r) > 8 || a.green.abs_diff(b.g) > 8 || a.blue.abs_diff(b.b) > 8);
                // Slint draws the soft edge of an icon twice where two of the pieces overlap.
                let wrong = wrong.count();
                assert!(wrong < 100, "page {page} at {scale}: {wrong} points");
            }
        }
        window
            .window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
        self.window.set_size(PhysicalSize::new(1180, 800));
        self.pump(window);
        Ok(())
    }
    fn snapshot(&self, window: &AppWindow, width: u32, height: u32) -> Result<(), PlatformError> {
        self.snapshot_as(window, &window.get_page().to_string(), width, height)
    }
    fn snapshot_as(&self, window: &AppWindow, name: &str, width: u32, height: u32) -> Result<(), PlatformError> {
        // Twice as sharp, for the README: RIGSAPP_SCALE=2.
        let scale = if std::env::var("RIGSAPP_SCALE").is_ok_and(|scale| scale == "2") {
            2
        } else {
            1
        };
        let (shown_width, shown_height) = (width * scale, height * scale);
        window.window().dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale as f32,
        });
        self.window.set_size(PhysicalSize::new(shown_width, shown_height));
        self.pump(window);
        if scale > 1 {
            // The scene of the lights is drawn again at its next picture, the background once the size settles.
            std::thread::sleep(Duration::from_millis(400));
            self.pump(window);
        }
        let frame = window.window().take_snapshot()?;
        assert_eq!((frame.width(), frame.height()), (shown_width, shown_height));
        if scale > 1 {
            // The clicks that follow are placed for the usual scale.
            window
                .window()
                .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
            self.window.set_size(PhysicalSize::new(width, height));
            self.pump(window);
        }
        assert!(frame.as_bytes().iter().any(|b| *b > 0 && *b < 255));
        save(&format!("{name}-{width}"), &frame);
        Ok(())
    }
}
impl Demo {
    /// The key decks: one key set from nothing, a folder, a dial, a game, the deck itself, and a
    /// deck never set.
    fn decks(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let decks = window.global::<super::Decks>();
        let shots = |name: &str| {
            self.pump(window);
            self.snapshot_as(window, &format!("12-{name}"), 1180, 900)?;
            self.snapshot_as(window, &format!("12-{name}"), 760, 1300)
        };
        shots("keys")?;
        decks.invoke_show_page(1);
        self.pump(window);
        assert_eq!(decks.get_strip().row_count(), 2);
        decks.invoke_select_key(5);
        shots("empty")?;
        decks.invoke_pick("open".into());
        decks.set_form_text("https://www.youtube.com".into());
        shots("form")?;
        decks.invoke_add();
        self.pump(window);
        let key = decks.get_keys().row_data(5).unwrap();
        assert_eq!((key.used, key.face.text.as_str()), (true, "youtube.com"));
        assert_eq!(
            (decks.get_steps().row_count(), decks.get_text().as_str()),
            (1, "youtube.com")
        );
        decks.invoke_set_ground(slint::Color::from_rgb_u8(200, 30, 40));
        shots("key")?;
        decks.invoke_swap(5, 7);
        self.pump(window);
        let used = |key| decks.get_keys().row_data(key).unwrap().used;
        assert!(used(7) && !used(5) && decks.get_card().chosen == 7);
        // A folder behind a key: the page shown stays.
        decks.invoke_select_key(6);
        decks.invoke_pick("folder".into());
        decks.set_form_text("Musique".into());
        decks.invoke_add();
        self.pump(window);
        assert_eq!(
            (decks.get_pages().row_count(), decks.get_card().error.as_str()),
            (3, "")
        );
        decks.invoke_show_page(0);
        decks.invoke_select_dial(0);
        shots("dial")?;
        window.global::<super::Sections>().set_open(1);
        shots("pages")?;
        window.global::<super::Sections>().set_open(2);
        decks.invoke_show_profile(1);
        shots("games")?;
        window.global::<super::Sections>().set_open(2);
        shots("deck")?;
        window.global::<super::Sections>().set_open(0);
        assert!(decks.get_card().can_undo);
        decks.invoke_show_profile(0);
        decks.invoke_undo();
        self.pump(window);
        assert_eq!((decks.get_pages().row_count(), decks.get_card().can_undo), (2, false));
        decks.invoke_choose_deck(1);
        shots("new")?;
        decks.invoke_start(true);
        shots("started")?;
        decks.invoke_undo();
        decks.invoke_choose_deck(0);
        self.pump(window);
        Ok(())
    }

    /// The headset's page: the equalizer turned on, moved by hand, then undone; surround and the
    /// user's own voice.
    fn headset_sound(&self, window: &AppWindow) -> Result<(), slint::PlatformError> {
        let sound = window.global::<super::HeadsetSound>();
        let sections = window.global::<super::Sections>();
        sections.set_open(3);
        self.pump(window);
        assert!(sound.get_card().found && !sound.get_card().on);
        assert!(!window.global::<super::HeadsetEditor>().get_can_undo());
        sound.invoke_set_on(true);
        sound.invoke_set_preset(1);
        self.pump(window);
        assert_eq!((sound.get_card().on, sound.get_card().preset), (true, 1));
        self.snapshot_as(window, "9-equalizer", 1180, 900)?;
        self.snapshot_as(window, "9-equalizer", 760, 1300)?;
        sound.invoke_set_band(7, 5);
        sound.invoke_set_band(5, -4);
        self.pump(window);
        assert_eq!(sound.get_card().preset, -1);
        assert_eq!(sound.get_bands().row_data(7), Some(5));
        self.snapshot_as(window, "9-equalizer-own", 1180, 900)?;
        sections.set_open(0);
        self.pump(window);
        self.snapshot_as(window, "9-surround-equalizer", 1180, 900)?;
        window.global::<super::HeadsetEditor>().invoke_undo();
        sound.invoke_set_surround(0);
        self.pump(window);
        assert_eq!((sound.get_card().on, sound.get_card().surround), (false, 0));
        self.snapshot_as(window, "9-stereo", 1180, 900)?;
        window.global::<super::HeadsetEditor>().invoke_undo();
        self.pump(window);
        assert_eq!(sound.get_card().surround, 1);
        assert!(!window.global::<super::HeadsetEditor>().get_can_undo());
        sections.set_open(1);
        window.invoke_set_own_voice(true, 40);
        self.pump(window);
        self.snapshot_as(window, "9-own-voice", 1180, 900)?;
        window.invoke_set_own_voice(false, 40);
        self.pump(window);
        // Another brand's, without an equalizer of its own.
        let other = window
            .get_navigation()
            .iter()
            .find(|gear| gear.name.starts_with("Cloud III"));
        window.set_page(other.expect("in the navigation").page);
        for section in [4, 10] {
            sections.set_open(section);
            self.pump(window);
            self.snapshot_as(window, &format!("9-other-{section}"), 1180, 900)?;
        }
        Ok(())
    }

    /// The fans page: a curve of the user's own, a fixed speed on every fan of a hub, and the
    /// section that turns the motherboard's fans on.
    fn fans(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let fans = window.global::<super::Fans>();
        let settle = || {
            std::thread::sleep(Duration::from_millis(50));
            self.pump(window);
        };
        fans.invoke_set_mode(5);
        settle();
        fans.invoke_move_point(1, 38, 62);
        settle();
        let point = fans.get_points().row_data(1).unwrap();
        assert_eq!((point.celsius, point.speed), (38, 62));
        self.snapshot_as(window, "11-curve", 1180, 800)?;
        self.snapshot_as(window, "11-curve", 760, 1100)?;
        window.global::<super::Sections>().set_open(1);
        fans.invoke_select_unit(1);
        fans.invoke_set_mode(4);
        fans.invoke_set_fixed(55);
        fans.invoke_same_for_all();
        settle();
        assert!(fans.get_rows().iter().all(|fan| (fan.mode, fan.speed) == (4, 55)));
        self.snapshot_as(window, "11-fixed", 1180, 800)?;
        fans.invoke_undo();
        settle();
        assert!(!fans.get_can_undo() && fans.get_rows().iter().all(|fan| fan.mode == 0));
        window.global::<super::Sections>().set_open(2);
        fans.invoke_select_unit(2);
        fans.invoke_set_mode(1);
        settle();
        self.snapshot_as(window, "11-board", 1180, 800)?;
        window.global::<super::Sections>().set_open(7);
        for (state, helper) in [(FanHelper::Absent, "absent"), (FanHelper::Ready, "ready")] {
            *crate::demo::fans::HELPER.lock().unwrap() = state;
            fans.invoke_refresh();
            settle();
            assert_eq!(fans.get_helper(), helper);
            fans.set_anti_cheat("Vanguard (Valorant, League of Legends)".into());
            self.snapshot_as(window, &format!("11-{helper}"), 1180, 800)?;
        }
        // Turned on, and nothing turns; then the setup refused at Windows' prompt.
        fans.set_anti_cheat("".into());
        fans.set_board_turns(false);
        fans.set_still(slint::ModelRc::new(slint::VecModel::from_iter([
            "Thermaltake Riing Quad".into(),
        ])));
        self.snapshot_as(window, "11-nothing", 1180, 800)?;
        *crate::demo::fans::HELPER.lock().unwrap() = FanHelper::Absent;
        fans.invoke_refresh();
        settle();
        fans.set_setup_problem("refused".into());
        self.snapshot_as(window, "11-refused", 760, 1000)?;
        fans.invoke_undo();
        settle();
        Ok(())
    }

    /// A click anywhere on the line of sections, from one end to the other: each one opens, from
    /// each of the others. What a page draws around a device must not take its clicks.
    fn tabs(&self, window: &AppWindow) {
        let sections = window.global::<super::Sections>();
        let setup = window.global::<super::SetupEditor>();
        self.window.set_size(PhysicalSize::new(1180, 800));
        for (page, count) in [(3, 6), (2, 6), (9, 4), (1, 6), (10, 5), (8, 5), (13, 3), (4, 2), (7, 5)] {
            window.set_page(page);
            (0..3).for_each(|_| self.pump(window));
            let mut opened = Vec::new();
            // Up to what the line ends with: the test of a mouse or a keyboard. In English the
            // sections of a microphone go further, and nothing follows them.
            let end = if page == 1 { 960 } else { 880 };
            for x in (210..end).step_by(20).chain((210..end).step_by(20).rev()) {
                let position = slint::LogicalPosition::new(x as f32, 88.0);
                window.window().dispatch_event(WindowEvent::PointerMoved { position });
                self.press(window, x as f32, 88.0, slint::platform::PointerEventButton::Left);
                let shown = (window.get_page(), sections.get_open(), setup.get_tab());
                if opened.last() != Some(&shown) {
                    opened.push(shown);
                }
            }
            assert_eq!(opened.len(), 2 * count - 1, "page {page}: {opened:?}");
        }
        window.window().dispatch_event(WindowEvent::PointerExited);
        window.set_page(0);
        self.pump(window);
    }

    /// The desk with a few sets of devices, small and large; a click on one chooses it.
    /// The test of each kind of device, with made-up ones, at a few moments.
    fn check(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use crate::check_input::Kind;
        let page = window.global::<super::Check>();
        for (number, kind, name, moments) in [
            (2, Kind::Mouse, "mouse", &[0.0, 4500.0, 9900.0, 15_500.0][..]),
            (3, Kind::Keyboard, "keyboard", &[0.0, 4500.0, 60_000.0][..]),
            (6, Kind::Controller, "controller", &[0.0, 4200.0, 60_000.0][..]),
        ] {
            window.set_page(number);
            (0..3).for_each(|_| self.pump(window));
            self.snapshot_as(window, &format!("check-{name}-button"), 1180, 800)?;
            assert!(!page.get_open());
            page.invoke_start(name.into());
            assert!(page.get_open(), "{name}");
            let keys: Vec<u8> = (4..=0x64).chain(0xE0..=0xE7).collect();
            let events = crate::demo::check::events(kind, &keys);
            for (step, &moment) in moments.iter().enumerate() {
                let since = step.checked_sub(1).map_or(-1.0, |step| moments[step]);
                let heard: Vec<_> = events
                    .iter()
                    .filter(|heard| heard.at > since && heard.at <= moment)
                    .cloned()
                    .collect();
                super::with_controller(|controller| controller.check_hears(&heard, moment));
                self.pump(window);
                for width in [1180, 760] {
                    self.snapshot_as(window, &format!("check-{name}-{step}"), width, 800)?;
                }
            }
            if kind == Kind::Keyboard {
                page.invoke_all_pressed();
                assert_eq!(page.get_missing_count(), 2);
                self.snapshot_as(window, "check-keyboard-end", 1180, 800)?;
            }
            if kind == Kind::Controller {
                self.fix_stick(window, &page)?;
            }
            window.set_page(0);
            self.pump(window);
            assert!(!page.get_open(), "left with its page");
        }
        Ok(())
    }

    /// The stick that drifts is given what it needs, the other one keeps its setting, and it can
    /// be undone.
    fn fix_stick(&self, window: &AppWindow, page: &super::Check<'_>) -> Result<(), PlatformError> {
        assert_eq!(page.get_fix(), super::CheckFix::Offered);
        let zone = page.get_left().zone;
        assert!(zone > page.get_left().off && page.get_right().zone == 0);
        page.invoke_fix_sticks();
        self.pump(window);
        assert_eq!(page.get_fix(), super::CheckFix::Done);
        assert!(page.get_can_undo());
        assert_eq!(page.get_left().zone, zone, "not worked out again");
        for width in [1180, 760] {
            self.snapshot_as(window, "check-controller-fixed", width, 800)?;
        }
        page.invoke_undo_fix();
        self.pump(window);
        assert_eq!(page.get_fix(), super::CheckFix::Offered);
        assert_eq!(page.get_left().zone, zone);
        Ok(())
    }

    /// The devices at the foot of the window: a usual set of devices, every state one can be in, more of them
    /// than there is room for, and the narrow window.
    fn navigation(&self, window: &AppWindow) -> Result<(), PlatformError> {
        window.set_page(2);
        (0..3).for_each(|_| self.pump(window));
        let desk = window.global::<super::Desk>();
        let shown = desk.get_dock();
        let plugged: Vec<super::DockEntry> = shown.iter().collect();
        let own = ["G502 X", "Apex", "Cloud Alpha", "Brio", "Yeti"];
        let find = |name: &&str| plugged.iter().find(|entry| entry.gear.device.contains(name)).cloned();
        let all: Vec<super::DockEntry> = own.iter().filter_map(find).collect();
        assert_eq!(all.len(), own.len());
        let set = |devices: Vec<super::DockEntry>| {
            desk.set_dock(slint::ModelRc::new(slint::VecModel::from(devices)));
        };
        let with = |kind: &str, change: fn(&mut super::Gear)| -> Vec<super::DockEntry> {
            let mut devices = all.clone();
            let of_kind = devices.iter_mut().filter(|entry| entry.gear.kind == kind);
            of_kind.for_each(|entry| change(&mut entry.gear));
            devices
        };
        set(all.clone());
        self.snapshot_as(window, "nav", 1180, 800)?;
        self.snapshot_as(window, "nav", 760, 520)?;
        set(with("mouse", |gear| (gear.percent, gear.low) = (9, true)));
        self.snapshot_as(window, "nav-low", 1180, 800)?;
        set(with("mouse", |gear| gear.charging = true));
        self.snapshot_as(window, "nav-charging", 1180, 800)?;
        set(with("headset", |gear| gear.asleep = true));
        self.snapshot_as(window, "nav-asleep", 1180, 800)?;
        // Too many for the window: the page shown stays in sight.
        assert!(plugged.len() > 10);
        set(plugged);
        window.set_page(10);
        self.snapshot_as(window, "nav-many", 1180, 700)?;
        desk.set_dock(shown);
        window.set_page(0);
        self.search(window)
    }
    /// A setting found by its name, from the keyboard alone.
    fn search(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use slint::platform::Key;
        let search = window.global::<super::Search>();
        let press = |text: slint::SharedString| {
            window
                .window()
                .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.window().dispatch_event(WindowEvent::KeyReleased { text });
            self.pump(window);
        };
        search.set_open(true);
        self.pump(window);
        self.snapshot_as(window, "nav-search-empty", 1180, 800)?;
        for letter in "bri".chars() {
            press(letter.into());
        }
        press(Key::DownArrow.into());
        self.snapshot_as(window, "nav-search", 1180, 800)?;
        self.snapshot_as(window, "nav-search", 760, 800)?;
        let hits = search.get_hits();
        assert!(hits.row_count() > 1);
        let aimed = hits.row_data(1).unwrap();
        press(Key::Return.into());
        assert!(!search.get_open());
        assert_eq!(window.get_page(), aimed.page);
        assert_eq!(window.global::<super::Sections>().get_open(), aimed.section);
        search.set_open(true);
        self.pump(window);
        press(Key::Escape.into());
        assert!(!search.get_open());
        window.set_page(0);
        self.pump(window);
        Ok(())
    }
    /// A new version offered on the home page, put off, then what it brings, closed with a key.
    fn update(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let delivery = window.global::<super::Delivery>();
        let news = window.global::<super::WhatsNew>();
        assert!(!news.get_open(), "the demo does not start with them");
        window.set_page(0);
        delivery.set_supported(true);
        delivery.set_server("https://example.org/windows".into());
        delivery.set_ready(rigsapp_core::distribution::label("0.1.3").into());
        self.snapshot_as(window, "0-update", 1180, 800)?;
        self.snapshot_as(window, "0-update", 760, 520)?;
        delivery.set_issue("install".into());
        self.snapshot_as(window, "0-update-failed", 1180, 800)?;
        delivery.set_issue("".into());
        delivery.set_busy(true);
        self.snapshot_as(window, "0-update-busy", 1180, 800)?;
        delivery.set_busy(false);
        delivery.set_postponed(delivery.get_ready());
        self.snapshot_as(window, "0-update-later", 1180, 800)?;
        delivery.set_postponed("".into());
        delivery.set_ready("".into());
        delivery.set_server("".into());
        delivery.set_supported(false);

        super::news::show_sample(window);
        self.snapshot_as(window, "news", 1180, 800)?;
        self.snapshot_as(window, "news", 760, 520)?;
        self.key(window, slint::platform::Key::Escape);
        self.pump(window);
        assert!(!news.get_open());
        news.invoke_show();
        assert_eq!(news.get_known(), news.get_versions().row_count() == 1);
        news.invoke_close();
        self.pump(window);
        Ok(())
    }
    /// A device unplugged, one that does not answer, one asleep, none at all, and the service stopped.
    fn away(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let settle = || {
            for _ in 0..25 {
                std::thread::sleep(Duration::from_millis(60));
                self.pump(window);
            }
        };
        // Before the demo says again how things are.
        let at_once = |name: &str| -> Result<(), PlatformError> {
            platform::update_timers_and_animations();
            save(name, &window.window().take_snapshot()?);
            Ok(())
        };
        let mouse = window.global::<super::MouseEditor>();
        let card = mouse.get_mouse();
        self.window.set_size(PhysicalSize::new(1180, 800));
        window.set_page(2);
        settle();
        mouse.set_mouse(super::MouseCard {
            present: false,
            read: false,
            ..card.clone()
        });
        at_once("away-gone-1180")?;
        mouse.set_mouse(super::MouseCard {
            read: false,
            error: "The device is busy".into(),
            ..card.clone()
        });
        at_once("away-silent-1180")?;
        self.window.set_size(PhysicalSize::new(760, 520));
        at_once("away-silent-760")?;
        self.window.set_size(PhysicalSize::new(1180, 800));
        mouse.set_mouse(card);
        let other = window.global::<super::LogitechEditor>();
        window.set_page(22);
        settle();
        let card = other.get_card();
        other.set_card(super::LogitechCard {
            read: false,
            connected: false,
            ..card.clone()
        });
        at_once("away-asleep-1180")?;
        other.set_card(card);
        let connection = window.get_connection();
        window.set_connection(super::Connection::Lost);
        at_once("away-stopped-1180")?;
        window.set_connection(connection);
        let desk = window.global::<super::Desk>();
        let dock = desk.get_dock();
        desk.set_dock(slint::ModelRc::default());
        window.set_page(0);
        settle();
        self.snapshot_as(window, "away-nothing", 1180, 800)?;
        desk.set_dock(dock);
        Ok(())
    }
    fn desks(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let desk = window.global::<super::Desk>();
        let all: Vec<super::Gear> = window.get_gear().iter().collect();
        let few = |names: &[&str]| -> Vec<super::Gear> {
            let find = |name: &&str| all.iter().find(|gear| gear.device.contains(name)).cloned();
            names.iter().filter_map(find).collect()
        };
        let show = |gear: Vec<super::Gear>| {
            super::with_controller(|controller| controller.desk.show(window, gear, &[]));
        };
        let own = few(&["G502 X", "Apex", "Cloud Alpha", "Brio", "Yeti"]);
        for (name, width, height, gear) in [
            ("0-own", 1180, 800, own.clone()),
            ("0-own", 1920, 1080, own.clone()),
            ("0-own", 760, 1100, own.clone()),
            ("0-two", 1180, 800, few(&["G502 X", "Apex"])),
            ("0-none", 1180, 800, Vec::new()),
        ] {
            self.window.set_size(PhysicalSize::new(width, height));
            // The page tells its new room first.
            (0..3).for_each(|_| self.pump(window));
            show(gear);
            self.snapshot_as(window, name, width, height)?;
        }
        self.window.set_size(PhysicalSize::new(1180, 800));
        (0..3).for_each(|_| self.pump(window));
        // Each device in turn: a click on it in the menu opens its page.
        show(own.clone());
        self.pump(window);
        let menu: Vec<_> = desk.get_dock().iter().collect();
        for (at, entry) in menu.into_iter().enumerate() {
            window.set_page(4);
            // A choice reads the demo's devices again.
            (0..3).for_each(|_| self.pump(window));
            show(own.clone());
            let y = 125.0 + at as f32 * 52.0;
            self.press(window, 90.0, y, slint::platform::PointerEventButton::Left);
            assert_eq!(desk.get_selected(), entry.key);
            assert_eq!(window.get_page(), entry.gear.page);
            self.snapshot_as(window, &format!("0-{}", entry.gear.kind), 1180, 800)?;
        }
        show(own);
        window.set_page(0);
        self.pump(window);
        // The other backgrounds: colours that never change, a plain one, the wallpaper.
        let backdrop = window.global::<super::Backdrop>();
        backdrop.invoke_choose_kind("plain".into());
        self.snapshot_as(window, "0-plain", 1180, 800)?;
        backdrop.invoke_choose_kind("wallpaper".into());
        self.snapshot_as(window, "0-wallpaper", 1180, 800)?;
        backdrop.invoke_choose_kind("mountains".into());
        backdrop.invoke_follow(false);
        backdrop.invoke_choose(-1, 5);
        self.pump(window);
        assert!(!backdrop.get_follows() && backdrop.get_colours() == 5);
        self.snapshot_as(window, "0-rose", 1180, 800)?;
        backdrop.invoke_follow(true);
        backdrop.invoke_choose_kind("device".into());
        self.pump(window);
        Ok(())
    }

    /// The home page with each kind of device in large, in a small window and a large one.
    fn each_at_home(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let look = std::env::var("RIGSAPP_LOOK").unwrap_or_else(|_| "black".into());
        window.global::<super::Backdrop>().invoke_choose_kind(look.into());
        window.set_page(0);
        self.pump(window);
        let desk = window.global::<super::Desk>();
        let plugged: Vec<super::DockEntry> = desk.get_dock().iter().collect();
        let dock: Vec<super::DockEntry> = ["G502 X", "Apex", "Cloud Alpha", "Yeti", "Brio"]
            .iter()
            .filter_map(|name| plugged.iter().find(|entry| entry.gear.device.contains(name)).cloned())
            .collect();
        for entry in &dock {
            if !entry.gear.unit.is_empty() {
                window.invoke_choose_unit(entry.gear.unit.clone());
            }
            self.pump(window);
            desk.set_dock(slint::ModelRc::new(slint::VecModel::from(dock.clone())));
            desk.set_selected(entry.key.clone());
            for (width, height) in [(1137, 780), (1911, 1035)] {
                self.snapshot_as(window, &format!("home-{}", entry.gear.kind), width, height)?;
            }
        }
        Ok(())
    }

    /// The pages in the new look, with a usual set of devices: RIGSAPP_PAGE=new, those of
    /// RIGSAPP_PAGES (3 when it says none).
    fn new_look(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let desk = window.global::<super::Desk>();
        self.pump(window);
        let plugged: Vec<super::DockEntry> = desk.get_dock().iter().collect();
        // Others, by a part of their names, when RIGSAPP_DEVICES says so: "Wooting,Viper".
        let named = std::env::var("RIGSAPP_DEVICES").unwrap_or_else(|_| "Apex,G502 X,Cloud Alpha,Yeti,Brio".into());
        let usual: Vec<super::DockEntry> = named
            .split(',')
            .filter_map(|name| plugged.iter().find(|entry| entry.gear.device.contains(name)).cloned())
            // The only one of its kind.
            .map(|mut entry| {
                entry.gear.several = false;
                entry
            })
            .collect();
        for entry in usual.iter().filter(|entry| !entry.gear.unit.is_empty()) {
            window.invoke_choose_unit(entry.gear.unit.clone());
        }
        window
            .global::<super::LightEditor>()
            .invoke_use_preset("rainbow".into());
        // A keyboard somebody has set.
        window.set_page(3);
        self.pump(window);
        let (keys, setup) = (
            window.global::<super::KeyboardEditor>(),
            window.global::<super::SetupEditor>(),
        );
        keys.invoke_toggle_group("wasd".into());
        setup.invoke_set_feel(0.4, 0.2);
        setup.invoke_show_tab(2);
        for (key, kind, code, action) in [
            ("f9", "media", 226, ""),
            ("f10", "pc", 0, "Discord"),
            ("capslock", "key", 224, ""),
            ("b", "pc", 0, "GG"),
        ] {
            keys.invoke_choose_none();
            keys.invoke_toggle_key(key.into());
            self.pump(window);
            setup.invoke_set_action(kind.into(), code, 0, action.into());
            self.pump(window);
        }
        keys.invoke_choose_none();
        setup.invoke_show_tab(3);
        for kind in ["clock", "music", "batteries"] {
            setup.invoke_set_kind(kind.into(), true);
        }
        setup.invoke_show_page(0);
        setup.invoke_show_tab(0);
        self.pump(window);
        let pages = std::env::var("RIGSAPP_PAGES").unwrap_or_else(|_| "3".into());
        let steps = std::env::var("RIGSAPP_STEPS").unwrap_or_default();
        let number = |name: &str, usual: u32| {
            let given = std::env::var(name).ok().and_then(|number| number.parse().ok());
            given.unwrap_or(usual)
        };
        let (width, height) = (number("RIGSAPP_WIDTH", 1180), number("RIGSAPP_HEIGHT", 800));
        // The background settles, the animations end.
        let settle = || {
            for _ in 0..number("RIGSAPP_SETTLE", 48) {
                std::thread::sleep(Duration::from_millis(60));
                self.pump(window);
            }
        };
        for page in pages.split(',').filter_map(|page| page.parse().ok()) {
            desk.set_dock(slint::ModelRc::new(slint::VecModel::from(usual.clone())));
            window.set_page(page);
            self.window.set_size(PhysicalSize::new(width, height));
            self.pump(window);
            settle();
            if std::env::var_os("RIGSAPP_COST").is_some() {
                let editor = window.global::<super::LightEditor>();
                let second = Duration::from_secs(1);
                let run =
                    |name: &str, length, script: &[(u64, f32, f32, bool)]| self.run_for(window, name, length, script);
                // The first picture is a whole one.
                run("(first)", second / 2, &[])?;
                run("the light moves", 3 * second, &[])?;
                editor.invoke_set_still(slint::Color::from_rgb_u8(255, 106, 0));
                run("(settling)", second / 2, &[])?;
                run("nothing moves", 2 * second, &[])?;
                run("a tile moves", 2 * second, &[(0, 380.0, 590.0, false)])?;
                run("a sheet opens", second, &[(0, 1083.0, 518.0, true)])?;
                run("a sheet closes", second, &[(0, 100.0, 700.0, true)])?;
                run("another page", second, &[(0, 90.0, 177.0, true)])?;
                run("back to this one", second, &[(0, 90.0, 125.0, true)])?;
                window.global::<super::EffectArt>().set_awake(false);
                return Ok(());
            }
            if let Ok(script) = std::env::var("RIGSAPP_SCRIPT") {
                // "ms,x,y,pressed" one after the other.
                let script: Vec<_> = script
                    .split(';')
                    .filter_map(|step| {
                        let step: Vec<f32> = step.split(',').filter_map(|number| number.parse().ok()).collect();
                        let [at, x, y, pressed] = step[..] else { return None };
                        Some((at as u64, x, y, pressed > 0.0))
                    })
                    .collect();
                let length = Duration::from_millis(number("RIGSAPP_LENGTH", 5_000).into());
                return self.run_for(window, "film", length, &script);
            }
            self.snapshot_as(window, &format!("new-{page}"), width, height)?;
            // What is pressed in turn, "x,y", or only pointed at, "x,y?": a picture after each.
            for (at, step) in steps.split(';').filter(|step| !step.is_empty()).enumerate() {
                let (place, pointed) = step.strip_suffix('?').map_or((step, false), |place| (place, true));
                let Some((x, y)) = place.split_once(',') else { continue };
                let (x, y) = (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                // A mouse gets somewhere before it presses.
                let position = slint::LogicalPosition::new(x, y);
                window.window().dispatch_event(WindowEvent::PointerMoved { position });
                self.pump(window);
                if !pointed {
                    self.press(window, x, y, slint::platform::PointerEventButton::Left);
                }
                settle();
                self.snapshot_as(window, &format!("new-{page}-{}", at + 1), width, height)?;
            }
        }
        Ok(())
    }

    /// What the window draws while it moves, at its own pace: what each picture costs, and the
    /// pictures themselves when RIGSAPP_FILM names a file (raw, 8 bits a channel). `script`: at
    /// these milliseconds, the pointer is there, pressed or not.
    fn run_for(
        &self,
        window: &AppWindow,
        name: &str,
        length: Duration,
        script: &[(u64, f32, f32, bool)],
    ) -> Result<(), PlatformError> {
        use std::io::Write;
        let size = window.window().size();
        let mut buffer = vec![slint::Rgb8Pixel::default(); (size.width * size.height) as usize];
        let mut film = std::env::var("RIGSAPP_FILM").ok().map(|file| {
            std::io::BufWriter::new(std::fs::File::options().create(true).append(true).open(file).unwrap())
        });
        let step = Duration::from_micros(if film.is_some() { 33_333 } else { 16_667 });
        let began = Instant::now();
        let (mut drawn, mut busy, mut worst) = (0_u32, Duration::ZERO, Duration::ZERO);
        let mut told = script.iter().peekable();
        let mut turn = 0;
        let steady = std::env::var_os("RIGSAPP_STEADY").map(|_| BEGAN.elapsed());
        let now = |turn: u32| steady.map_or_else(|| began.elapsed(), |_| step * turn);
        while now(turn) < length {
            let start = Instant::now();
            if let Some(from) = steady {
                let shown = u64::try_from((from + step * turn).as_micros()).unwrap();
                STEADY.store(shown, std::sync::atomic::Ordering::Relaxed);
            }
            while let Some((_, x, y, pressed)) = told.next_if(|(at, ..)| now(turn) >= Duration::from_millis(*at)) {
                let position = slint::LogicalPosition::new(*x, *y);
                window.window().dispatch_event(WindowEvent::PointerMoved { position });
                if *pressed {
                    let button = slint::platform::PointerEventButton::Left;
                    window
                        .window()
                        .dispatch_event(WindowEvent::PointerPressed { position, button });
                    window
                        .window()
                        .dispatch_event(WindowEvent::PointerReleased { position, button });
                }
            }
            platform::update_timers_and_animations();
            while let Ok(event) = self.rx.try_recv() {
                event();
            }
            let drew = self.window.draw_if_needed(|renderer| {
                renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
                renderer.render(&mut buffer, size.width as usize);
            });
            let took = start.elapsed();
            busy += took;
            if drew {
                drawn += 1;
                worst = worst.max(took);
            }
            if let Some(film) = &mut film {
                let bytes: Vec<u8> = buffer.iter().flat_map(|pixel| [pixel.r, pixel.g, pixel.b]).collect();
                film.write_all(&bytes).unwrap();
            }
            turn += 1;
            if steady.is_none()
                && let Some(rest) = (step * turn).checked_sub(began.elapsed())
            {
                std::thread::sleep(rest);
            }
        }
        STEADY.store(0, std::sync::atomic::Ordering::Relaxed);
        println!(
            "cost {name:<22} {:>5.1} pictures a second, {:>6.2} ms each, {:>6.2} ms at worst, {:>5.1} % of a core",
            f64::from(drawn) / length.as_secs_f64(),
            busy.as_secs_f64() * 1000.0 / f64::from(drawn.max(1)),
            worst.as_secs_f64() * 1000.0,
            busy.as_secs_f64() * 100.0 / length.as_secs_f64(),
        );
        Ok(())
    }

    /// Every page and section in a window that is not full screen, with a usual set of devices: how
    /// much of each one is out of sight, and the whole of it as a picture (RIGSAPP_PAGE=audit).
    fn audit(&self, window: &AppWindow) -> Result<(), PlatformError> {
        const WIDTH: u32 = 1170;
        const HEIGHT: u32 = 780;
        let look = std::env::var("RIGSAPP_LOOK").unwrap_or_else(|_| "mountains".into());
        window.global::<super::Backdrop>().invoke_choose_kind(look.into());
        window.set_page(0);
        self.pump(window);
        let desk = window.global::<super::Desk>();
        let own = ["G502 X", "Apex", "Cloud Alpha", "Brio", "Yeti"];
        let plugged: Vec<super::DockEntry> = desk.get_dock().iter().collect();
        let dock: Vec<super::DockEntry> = own
            .iter()
            .filter_map(|name| plugged.iter().find(|entry| entry.gear.device.contains(name)).cloned())
            .collect();
        for entry in dock.iter().filter(|entry| !entry.gear.unit.is_empty()) {
            window.invoke_choose_unit(entry.gear.unit.clone());
        }
        let navigation = window.get_navigation();
        let others = navigation
            .iter()
            .filter(|gear| {
                ["MX Master 4", "G915", "G733", "K70 MAX", "80HE"]
                    .iter()
                    .any(|name| gear.name.contains(name))
            })
            .map(|gear| gear.page);
        let sections = window.global::<super::Sections>();
        for page in [0, 1, 2, 3, 9, 10, 6, 12, 7, 8, 11, 13, 14, 15, 4, 5]
            .into_iter()
            .chain(others)
        {
            window.set_page(page);
            let mut before = Vec::new();
            for section in 0..11 {
                self.window.set_size(PhysicalSize::new(WIDTH, HEIGHT));
                sections.set_open(section);
                if page == 3 {
                    window.global::<super::SetupEditor>().invoke_show_tab(section);
                }
                desk.set_dock(slint::ModelRc::new(slint::VecModel::from(dock.clone())));
                (0..2).for_each(|_| self.pump(window));
                std::thread::sleep(Duration::from_millis(60));
                self.pump(window);
                let frame = window.window().take_snapshot()?;
                let hidden = window.get_hidden() as u32;
                let differs = |before: &[u8]| {
                    let changed = frame
                        .as_bytes()
                        .iter()
                        .zip(before)
                        .filter(|(a, b)| a.abs_diff(**b) > 40);
                    before.is_empty() || changed.count() > 9000
                };
                if !differs(&before) {
                    continue;
                }
                before = frame.as_bytes().to_vec();
                println!("audit {page:>3} section {section:>2}: {hidden:>5} px out of sight");
                save(&format!("audit-{page}-{section}"), &frame);
                if hidden > 0 {
                    self.window
                        .set_size(PhysicalSize::new(WIDTH, HEIGHT + hidden.min(2400)));
                    (0..2).for_each(|_| self.pump(window));
                    save(
                        &format!("audit-{page}-{section}-whole"),
                        &window.window().take_snapshot()?,
                    );
                }
            }
        }
        Ok(())
    }

    fn press(&self, window: &AppWindow, x: f32, y: f32, button: slint::platform::PointerEventButton) {
        let position = slint::LogicalPosition::new(x, y);
        for event in [
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerPressed { position, button },
            WindowEvent::PointerReleased { position, button },
        ] {
            window.window().dispatch_event(event);
        }
        self.pump(window);
    }
    fn key(&self, window: &AppWindow, text: impl Into<slint::SharedString>) {
        let text = text.into();
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.window().dispatch_event(WindowEvent::KeyReleased { text });
        self.pump(window);
    }
    /// The part of the window where a menu opens: the levels move elsewhere.
    fn under(&self, window: &AppWindow, x: u32, y: u32) -> Result<Vec<u8>, PlatformError> {
        let frame = window.window().take_snapshot()?;
        let row = frame.width() as usize * 4;
        Ok(frame
            .as_bytes()
            .chunks(row)
            .skip(y as usize)
            .take(60)
            .flat_map(|line| &line[x as usize * 4..][..200 * 4])
            .copied()
            .collect())
    }

    /// The first steps: each choice does what it says and is undone; then only the settings
    /// page shows them again.
    fn welcome(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let welcome = window.global::<super::Welcome>();
        // The device chosen stays.
        welcome.set_tour(0);
        let settle = || {
            // What changed is made when it is drawn.
            let _ = window.window().take_snapshot();
            for _ in 0..16 {
                std::thread::sleep(Duration::from_millis(60));
                self.pump(window);
            }
        };
        let keyboard = || window.global::<super::KeyboardEditor>().get_keyboard();
        assert!(!welcome.get_open(), "the demo does not start with them");
        window.invoke_choose_unit("apex".into());
        window.set_page(4);
        self.pump(window);
        welcome.invoke_start();
        (0..3).for_each(|_| self.pump(window));
        assert!(welcome.get_open() && window.get_page() == 0);
        assert!(welcome.get_mouse() && welcome.get_battery());
        let desk = window.global::<super::Desk>();
        assert!(keyboard().read && desk.get_plugged().row_count() > 5);
        // Whatever was shown before: the keyboard first.
        let apex = desk.get_plugged().iter().find(|entry| entry.gear.unit == "apex");
        desk.set_selected(apex.unwrap().key);
        self.window.set_size(PhysicalSize::new(1180, 800));
        window.window().take_snapshot()?;
        (0..3).for_each(|_| self.pump(window));
        settle();
        self.snapshot_as(window, "welcome", 1180, 800)?;
        self.snapshot_as(window, "welcome", 760, 520)?;
        // Another device, from the list: it stays there.
        self.window.set_size(PhysicalSize::new(1180, 800));
        let shown = desk.get_selected();
        let plugged = desk.get_plugged();
        let two = ["apex", "g502x"].map(|unit| plugged.iter().find(|entry| entry.gear.unit == unit).unwrap());
        desk.set_plugged(slint::ModelRc::from(two));
        self.pump(window);
        settle();
        self.snapshot_as(window, "welcome-two", 1180, 800)?;
        // On the second of the list, in French or under the shorter title in English.
        self.press(window, 250.0, 460.0, slint::platform::PointerEventButton::Left);
        self.pump(window);
        assert!(desk.get_selected() != shown && welcome.get_open() && window.get_page() == 0);
        desk.set_plugged(plugged);
        desk.set_selected(shown.clone());
        // Continue: the color of the device is chosen until the user says otherwise.
        let go_on = || self.press(window, 1080.0, 751.0, slint::platform::PointerEventButton::Left);
        go_on();
        self.pump(window);
        let backdrop = window.global::<super::Backdrop>();
        assert_eq!((welcome.get_step(), backdrop.get_kind().as_str()), (1, "device"));
        self.pump(window);
        settle();
        self.snapshot_as(window, "welcome-background", 1180, 800)?;
        self.snapshot_as(window, "welcome-background", 760, 520)?;
        self.window.set_size(PhysicalSize::new(1180, 800));
        backdrop.invoke_choose_kind("black".into());
        self.pump(window);
        settle();
        self.snapshot_as(window, "welcome-black", 1180, 800)?;
        backdrop.invoke_choose_kind("device".into());
        self.pump(window);
        go_on();
        assert_eq!(welcome.get_step(), 2);
        let chosen = || welcome.get_lights().iter().position(|light| light.chosen);
        assert!(!welcome.get_keyboard().is_empty() && !welcome.get_lit());
        assert_eq!(welcome.get_lights().row_count(), 3);
        let before = chosen();
        welcome.invoke_light("ice".into());
        self.pump(window);
        assert!(welcome.get_lit() && chosen() == Some(1));
        settle();
        self.snapshot_as(window, "welcome-settings", 1180, 800)?;
        self.snapshot_as(window, "welcome-settings", 760, 520)?;
        welcome.invoke_light("".into());
        self.pump(window);
        assert!(!welcome.get_lit() && chosen() == before);
        // The choice under the pointer shows its device.
        welcome.invoke_point("mouse".into());
        self.pump(window);
        assert_ne!(desk.get_selected(), shown);
        settle();
        self.snapshot_as(window, "welcome-about", 1180, 800)?;
        welcome.invoke_point("computer".into());
        welcome.invoke_point("keyboard".into());
        self.pump(window);
        assert_eq!(desk.get_selected(), shown);
        // Nothing plugged in.
        let plugged = desk.get_plugged();
        desk.set_plugged(Default::default());
        welcome.set_step(0);
        settle();
        self.snapshot_as(window, "welcome-none", 1180, 800)?;
        desk.set_plugged(plugged);
        welcome.invoke_leave();
        self.pump(window);
        assert!(!welcome.get_open());
        Ok(())
    }

    /// The title bar's buttons, a menu under a link, chosen with the pointer then the keyboard.
    fn frame_and_menus(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use slint::platform::{Key, PointerEventButton::Left};
        let frame = window.global::<super::Frame>();
        let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let note = |what: &'static str| {
            let asked = asked.clone();
            move || asked.borrow_mut().push(what)
        };
        frame.on_minimize(note("minimize"));
        frame.on_toggle(note("toggle"));
        frame.on_close(note("close"));
        self.snapshot(window, 1180, 800)?;
        // The page has arrived.
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(60));
            self.pump(window);
        }
        window.window().take_snapshot()?;
        for x in [1084.0, 1119.0, 1154.0] {
            self.press(window, x, 21.0, Left);
        }
        assert_eq!(*asked.borrow(), ["minimize", "toggle", "close"]);

        let chosen = window.get_microphone_index();
        // Away from the menu, without a click: what is there depends on the computer's fonts.
        let away = || {
            let position = slint::LogicalPosition::new(1000.0, 700.0);
            window.window().dispatch_event(WindowEvent::PointerMoved { position });
            self.pump(window);
        };
        // Its section has the menu of the microphones.
        window.global::<super::Sections>().set_open(4);
        away();
        std::thread::sleep(Duration::from_millis(400));
        self.pump(window);
        let closed = self.under(window, 970, 457)?;
        self.press(window, 1100.0, 394.0, Left);
        self.pump(window);
        // It comes in softly.
        std::thread::sleep(Duration::from_millis(250));
        self.snapshot_as(window, "1-menu", 1180, 800)?;
        // The levels move, and the words beside them: a menu covers most of what is there.
        let covered = || -> Result<bool, PlatformError> {
            let now = self.under(window, 970, 457)?;
            let changed = now.iter().zip(&closed).filter(|(now, before)| now != before).count();
            Ok(changed > now.len() / 20)
        };
        assert!(covered()?, "the menu is open");
        self.key(window, Key::Escape);
        away();
        assert!(!covered()?, "Escape closes it");
        // The next row, by the keyboard; then the first one, by the pointer.
        self.press(window, 1100.0, 394.0, Left);
        self.key(window, Key::DownArrow);
        self.key(window, Key::Return);
        assert_eq!(window.get_microphone_index(), chosen + 1);
        self.press(window, 1100.0, 394.0, Left);
        self.press(window, 1100.0, 429.0, Left);
        assert_eq!(window.get_microphone_index(), chosen);
        window.global::<super::Sections>().set_open(0);
        Ok(())
    }

    /// An action and a macro are made, given to the chosen keys, changed and removed.
    /// The microphone page: a slider in plain words moves the effect behind it, what the page
    /// shows of the voice follows, and every setting is in one of its sections.
    fn voice(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let editor = window.global::<super::PresetEditor>();
        let dial = |kind: &str| {
            editor
                .get_dials()
                .iter()
                .find(|dial| dial.kind == kind)
                .map(|dial| dial.value)
        };
        assert_eq!(editor.get_voice().kind, "natural");
        let before = dial("bass").unwrap();
        editor.invoke_turn_dial("bass".into(), 90.0);
        self.pump(window);
        assert!(dial("bass").unwrap() > before + 10.0);
        assert!(editor.get_preset().replaces_builtin && window.get_microphone().can_undo);
        window.invoke_undo_preset_changes();
        self.pump(window);
        assert_eq!(dial("bass"), Some(before));
        let sections = window.global::<super::Sections>();
        for section in [0, 1, 2, 3, 5] {
            sections.set_open(section);
            self.pump(window);
            self.snapshot_as(window, &format!("1-{section}"), 1180, 900)?;
            self.snapshot_as(window, &format!("1-{section}"), 760, 1300)?;
        }
        sections.set_open(3);
        // Without any effect: no slider, nothing to list.
        window.invoke_choose_preset("raw".into());
        self.pump(window);
        assert_eq!((editor.get_voice().kind.as_str(), dial("bass")), ("raw", None));
        window.invoke_choose_preset("voice-clean".into());
        self.pump(window);
        sections.set_open(1);

        // The voice changer: put on, moved, taken off by a second click.
        let disguise = window.global::<super::DisguiseEditor>();
        let voices = disguise.get_voices();
        assert!(voices.iter().all(|voice| !disguise.invoke_name(voice).is_empty()));
        window.invoke_set_bypass(true);
        disguise.invoke_wear("robot".into());
        self.pump(window);
        assert_eq!(disguise.get_worn(), "robot");
        assert!(!window.get_microphone().bypass, "a voice put on is heard");
        disguise.invoke_adjust(4, -2, 130);
        self.pump(window);
        assert_eq!(
            (disguise.get_pitch(), disguise.get_timbre(), disguise.get_strength()),
            (4, -2, 130)
        );
        self.snapshot_as(window, "1-robot", 1180, 1100)?;
        self.snapshot_as(window, "1-robot", 760, 1500)?;
        disguise.invoke_wear("cave".into());
        self.pump(window);
        assert_eq!((disguise.get_pitch(), disguise.get_strength()), (0, 100), "as made");
        disguise.invoke_wear("".into());
        self.pump(window);
        assert_eq!(disguise.get_worn(), "");
        self.sounds(window)?;
        sections.set_open(0);
        Ok(())
    }

    /// The soundboard: a sound played, set, given a shortcut, moved and removed; a file dropped.
    fn sounds(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use slint::winit_030::winit::keyboard::KeyCode;
        let editor = window.global::<super::SoundsEditor>();
        window.global::<super::Sections>().set_open(editor.get_section());
        self.pump(window);
        let row = |at: usize| editor.get_sounds().row_data(at).unwrap();
        let count = editor.get_sounds().row_count();
        let (first, second) = (row(0), row(1));
        editor.invoke_play(first.id.clone(), true, false);
        self.pump(window);
        assert!(row(0).playing && editor.get_playing() && !row(1).playing);

        editor.invoke_choose(first.id.clone());
        editor.invoke_set_volume(first.id.clone(), 140);
        editor.invoke_rename(first.id.clone(), "Corne de brume".into());
        editor.invoke_set_loop(first.id.clone(), true);
        editor.invoke_set_icon(first.id.clone(), "bell".into());
        self.pump(window);
        let chosen = editor.get_chosen();
        assert_eq!(
            (chosen.name.as_str(), chosen.volume, chosen.looped),
            ("Corne de brume", 140, true)
        );
        assert_eq!(chosen.icon, "bell");
        std::thread::sleep(Duration::from_millis(500));
        super::with_controller(|controller| controller.levels_view.focused = true);
        editor.invoke_tick();
        assert!(row(0).progress > 0.0 && row(1).progress == 0.0);
        self.snapshot_as(window, "1-sound", 1180, 1000)?;
        self.snapshot_as(window, "1-sound", 760, 1300)?;

        // A letter alone is for typing; the 9 of the number pad is free.
        let type_key = |code| {
            editor.invoke_capture(1);
            assert_eq!(editor.get_waiting(), 1);
            super::with_controller(|controller| {
                assert!(controller.key_for_capture(code, true, false));
                controller.key_for_capture(code, false, false);
            });
            self.pump(window);
            assert_eq!(editor.get_waiting(), 0);
        };
        type_key(KeyCode::KeyC);
        assert_eq!(editor.get_refused(), "needs-ctrl-or-alt");
        assert_eq!(row(0).shortcut, first.shortcut);
        self.snapshot_as(window, "1-sound-refused", 1180, 1000)?;
        type_key(KeyCode::Numpad9);
        assert_eq!(editor.get_refused(), "");
        assert_ne!(row(0).shortcut, first.shortcut);
        editor.invoke_forget_shortcut(false);
        self.pump(window);
        assert_eq!(row(0).shortcut, "");

        editor.invoke_move(first.id.clone(), 1);
        self.pump(window);
        assert_eq!((row(0).id, row(1).id), (second.id, first.id.clone()));
        editor.invoke_remove(first.id);
        self.pump(window);
        assert_eq!(editor.get_sounds().row_count(), count - 1);
        assert!(!editor.get_playing() && editor.get_chosen().id.is_empty());

        super::with_controller(|controller| controller.file_dropped(std::path::Path::new("/tmp/Bruit_de porte.mp3")));
        self.pump(window);
        assert_eq!(row(count - 1).name, "Bruit de porte");
        assert_eq!(editor.get_chosen().id, row(count - 1).id);
        editor.invoke_choose("".into());
        for sound in editor.get_sounds().iter().collect::<Vec<_>>() {
            editor.invoke_remove(sound.id);
        }
        self.pump(window);
        self.snapshot_as(window, "1-sounds-none", 1180, 900)?;
        Ok(())
    }

    fn library(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use slint::winit_030::winit::keyboard::KeyCode;
        let library = window.global::<super::LibraryEditor>();
        let editor = window.global::<super::SetupEditor>();
        let action = |row: usize| library.get_actions().row_data(row).unwrap();
        assert_eq!(
            (library.get_actions().row_count(), action(0).name.as_str()),
            (3, "Discord")
        );
        editor.invoke_set_action("pc".into(), 0, 0, "GG".into());
        self.pump(window);
        let given = editor.get_setup().action;
        assert_eq!((given.kind.as_str(), given.name.as_str()), ("pc", "GG"));

        editor.invoke_show_tab(2);
        library.set_open(true);
        library.invoke_edit_action("GG".into());
        assert_eq!(
            (library.get_form_kind(), library.get_form_text().as_str()),
            (1, "Bien joué !")
        );
        library.set_form_name("Discord".into());
        library.invoke_save_action();
        self.pump(window);
        assert!(
            library.get_form_open() && !library.get_refused().is_empty(),
            "the name is taken"
        );
        library.set_form_name("Bravo".into());
        library.invoke_save_action();
        self.pump(window);
        assert!(!library.get_form_open() && library.get_refused().is_empty());
        assert_eq!(action(2).name, "Bravo");
        assert_eq!(editor.get_setup().action.name, "Bravo", "the keys follow");

        library.invoke_new_macro();
        library.set_macro_name("Copier".into());
        library.invoke_record(true);
        for (code, pressed) in [
            (KeyCode::ControlLeft, true),
            (KeyCode::KeyC, true),
            (KeyCode::KeyC, false),
        ] {
            let mut taken = false;
            super::with_controller(|c| taken = c.key_for_capture(code, pressed, false));
            assert!(taken);
            std::thread::sleep(Duration::from_millis(3));
        }
        library.invoke_record(false);
        library.invoke_add_step("button".into(), 1);
        library.invoke_choose_step(1);
        library.invoke_new_action();
        self.snapshot_as(window, "3-actions", 1180, 2300)?;
        self.snapshot_as(window, "3-actions", 760, 3000)?;
        library.invoke_save_macro();
        self.pump(window);
        assert_eq!((library.get_macros().row_count(), library.get_draft().open), (2, false));
        library.invoke_edit_macro("Copier".into());
        self.pump(window);
        assert!(library.get_draft().known && library.get_steps().row_count() >= 7);
        library.invoke_close_macro();
        library.invoke_remove_macro("Copier".into());
        self.pump(window);
        assert_eq!(library.get_macros().row_count(), 1);
        library.set_form_open(false);
        library.set_open(false);
        Ok(())
    }

    /// The keyboard's own profiles: each part drawn, changed, saved and put back.
    fn onboard(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use slint::winit_030::winit::keyboard::KeyCode;
        let shot = |name: &str| {
            self.pump(window);
            self.snapshot_as(window, name, 1180, 1300)?;
            self.snapshot_as(window, name, 760, 1900)
        };
        window.invoke_choose_unit("ministreak".into());
        window.set_page(4);
        self.pump(window);
        window.set_page(3);
        self.pump(window);
        let editor = window.global::<super::OnboardEditor>();
        let keys = window.global::<super::KeyboardEditor>();
        assert!(keys.get_keyboard().effects && editor.get_card().profiles == 4);
        // It plays its effects by itself: only those it has are offered.
        let light = window.global::<super::LightEditor>();
        light.invoke_use_preset("rainbow".into());
        self.pump(window);
        let presets = light.get_presets();
        let offered = |id: &str| presets.iter().any(|preset| preset.preset == id);
        assert!(keys.get_keyboard().plays_alone && offered("rainbow"));
        assert!(!offered("drain") && !offered("spectrum") && !offered("mirror"));
        shot("3-streak-colours")?;
        light.invoke_show_layer(1);
        light.invoke_set_echo("ripple".into());
        shot("3-streak-press")?;
        light.invoke_set_echo("none".into());
        light.invoke_show_layer(0);
        window.global::<super::SetupEditor>().invoke_show_tab(4);
        self.pump(window);
        assert!(editor.get_card().read && editor.get_card().profile == 1);
        shot("3-streak-still")?;
        editor.invoke_set_effect("gradient".into());
        editor.invoke_add_stop(50.0);
        editor.invoke_set_colour(slint::Color::from_rgb_u8(176, 60, 255));
        shot("3-streak-gradient")?;
        assert!(editor.get_card().changed && editor.get_stops().row_count() == 3);
        editor.invoke_set_effect("wave".into());
        shot("3-streak-wave")?;

        editor.invoke_show_part(1);
        keys.invoke_toggle_key("capslock".into());
        editor.invoke_capture(true);
        let mut taken = false;
        super::with_controller(|c| taken = c.key_for_capture(KeyCode::Escape, true, false));
        assert!(taken && !editor.get_card().capturing);
        assert_eq!(editor.get_changed_keys().row_count(), 0, "Escape gives up");
        editor.invoke_pick(true);
        let place = |id: &str| {
            let list = keys.get_keys();
            let key = list.iter().find(|key| key.key == id).unwrap();
            (key.x + 0.5, key.y + 0.5)
        };
        let (x, y) = place("esc");
        keys.invoke_click_at(x, y, false);
        assert_eq!(editor.get_card().action.kind, "key");
        keys.invoke_choose_none();
        keys.invoke_toggle_key("f5".into());
        editor.invoke_give_action("Discord".into());
        assert_eq!(editor.get_card().action.name, "Discord");
        let first = window.global::<super::LibraryEditor>().get_macros().row_data(0);
        editor.invoke_give_macro(first.unwrap().name);
        self.pump(window);
        assert_eq!(editor.get_changed_keys().row_count(), 2);
        shot("3-streak-keys")?;

        editor.invoke_show_part(2);
        editor.invoke_set_off(true);
        shot("3-streak-competition")?;
        editor.invoke_store();
        self.pump(window);
        let card = editor.get_card();
        assert_eq!(
            (card.changed, card.done.as_str(), card.restorable),
            (false, "stored", true)
        );
        editor.invoke_show_profile(2);
        self.pump(window);
        editor.invoke_choose();
        self.pump(window);
        assert_eq!((editor.get_card().profile, editor.get_card().active), (2, 2));
        editor.invoke_show_profile(1);
        self.pump(window);
        assert_eq!(editor.get_card().effect, "wave");
        editor.invoke_restore();
        self.pump(window);
        assert_eq!(
            (editor.get_card().effect.as_str(), editor.get_card().done.as_str()),
            ("still", "restored")
        );
        Ok(())
    }

    /// Every section of the mouse page.
    /// The “Battery” section: well known, low, charging, worn, still learning.
    fn batteries(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let editor = window.global::<super::BatteryEditor>();
        let sections = window.global::<super::Sections>();
        let cases = [
            ("known", "G502 X LIGHTSPEED", 4),
            ("low", "Basilisk V3 Pro", 7),
            ("learning", "MX Master 4", 7),
            ("worn", "G733 Gaming Headset", 7),
            ("charging", "Cloud Alpha Wireless", 2),
        ];
        window.set_page(4);
        self.pump(window);
        for (name, device, section) in cases {
            let navigation = window.get_navigation();
            let names: Vec<_> = navigation
                .iter()
                .map(|gear| (gear.name.to_string(), gear.page))
                .collect();
            let place = names.iter().find(|(listed, _)| listed == device);
            let (_, page) = place.unwrap_or_else(|| panic!("{device} is not in {names:?}"));
            window.set_page(*page);
            self.pump(window);
            sections.set_open(section);
            self.pump(window);
            let story = editor.get_story();
            assert!(story.drawn && story.percent > 0, "{name}: {story:?}");
            assert_eq!(story.charging, name == "charging");
            assert_eq!(story.use_left < 0, name == "learning");
            assert_eq!(story.full_use_before > 0, name == "worn");
            assert!(!editor.invoke_line("level".into(), 0, 600, 130).is_empty());
            self.snapshot_as(window, &format!("battery-{name}"), 1180, 900)?;
            self.snapshot_as(window, &format!("battery-{name}"), 760, 1100)?;
        }
        sections.set_open(0);
        window.set_page(4);
        self.pump(window);
        assert_eq!(editor.get_story().percent, -1, "no page of a device");
        Ok(())
    }

    fn mouse_sections(&self, window: &AppWindow, name: &str) -> Result<(), PlatformError> {
        let sections = window.global::<super::Sections>();
        for section in 0..7 {
            sections.set_open(section);
            self.pump(window);
            self.snapshot_as(window, &format!("{name}-{section}"), 1180, 900)?;
            self.snapshot_as(window, &format!("{name}-{section}"), 760, 1300)?;
        }
        sections.set_open(0);
        self.pump(window);
        Ok(())
    }

    /// Each section the page of such a device has.
    fn device_sections(&self, window: &AppWindow, name: &str) -> Result<(), PlatformError> {
        let editor = window.global::<super::LogitechEditor>();
        let sections = window.global::<super::Sections>();
        for place in 0..10 {
            let rows = editor.get_sections().row_data(place);
            let there = match place {
                0 => editor.get_controls().row_count() > 0 || editor.get_board().changes,
                1 => editor.get_board().travel > 0,
                4 => editor.get_equalizer().row_count() > 0,
                6 => editor.get_light().present,
                9 => true,
                _ => false,
            };
            if there || rows.is_some_and(|rows| rows.row_count() > 0) {
                sections.set_open(place as i32);
                self.pump(window);
                self.snapshot_as(window, &format!("{name}-{place}"), 1180, 1000)?;
                self.snapshot_as(window, &format!("{name}-{place}"), 760, 1400)?;
            }
        }
        sections.set_open(0);
        self.pump(window);
        Ok(())
    }

    /// The keyboard page's tabs for a keyboard with magnetic switches and a screen: every
    /// tab is drawn, and what a change does comes back.
    /// A mouse or a keyboard that does not answer: its page says so instead of reading for ever,
    /// and "Try again" reads it.
    fn unread(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let editor = window.global::<super::MouseEditor>();
        let error = "the mouse did not answer request 0x9F".to_owned();
        super::with_controller(|c| {
            c.mouse.clear();
            c.update(super::Update::MouseFailed { change: false, error });
        });
        assert!(!editor.get_mouse().read && editor.get_mouse().error.contains("0x9F"));
        assert!(window.get_notice() == super::NoticeKind::None, "the page says it once");
        self.snapshot_as(window, "2-unread", 1180, 500)?;
        editor.invoke_retry();
        assert_eq!(editor.get_mouse().error, "");
        self.pump(window);
        assert!(editor.get_mouse().read);

        let editor = window.global::<super::KeyboardEditor>();
        window.set_page(3);
        self.pump(window);
        let error = "the keyboard did not answer".to_owned();
        super::with_controller(|c| {
            c.keyboard.clear();
            c.update(super::Update::KeyboardFailed { change: false, error });
        });
        assert!(!editor.get_keyboard().read && !editor.get_keyboard().error.is_empty());
        self.snapshot_as(window, "3-unread", 1180, 500)?;
        editor.invoke_retry();
        self.pump(window);
        assert!(editor.get_keyboard().read && editor.get_keyboard().error.is_empty());
        window.set_page(2);
        self.pump(window);
        Ok(())
    }

    /// A mouse that has settings of its own: what the page asks for, and shows.
    fn tuned_mouse(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let editor = window.global::<super::MouseEditor>();
        let more = window.global::<super::MouseMoreEditor>();
        window.set_page(4);
        self.pump(window);
        window.invoke_choose_unit("x3pro".into());
        window.set_page(2);
        self.pump(window);
        assert!(editor.get_mouse().tuned && editor.get_mouse().device == "x3pro");
        self.unread(window)?;
        editor.invoke_set_rate(8000);
        editor.invoke_select("forward".into());
        editor.invoke_remove_dpi_slot(5);
        editor.invoke_add_dpi_slot();
        editor.invoke_set_slot_colour_text(1, "#ff8800".into());
        more.invoke_set_lift_off(1);
        more.invoke_set_delay("radio".into(), 0);
        self.pump(window);
        assert_eq!(editor.get_rate(), 6);
        assert_eq!(editor.get_slots().row_data(5).unwrap().dpi, 10_000);
        assert_eq!(
            editor.get_slots().row_data(1).unwrap().colour,
            slint::Color::from_rgb_u8(255, 136, 0)
        );
        assert_eq!(editor.get_functions().row_count(), 3);
        let tuning = more.get_tuning();
        assert_eq!((tuning.lift_off, tuning.delays.row_data(0).unwrap().seconds), (1, 0));
        // Another profile shown is put in use.
        editor.invoke_show_profile(4);
        self.pump(window);
        assert_eq!((editor.get_mouse().profile, editor.get_memory_in_use()), (4, 3));
        self.mouse_sections(window, "x3pro")?;
        window.set_page(4);
        self.pump(window);
        window.invoke_choose_unit("g502x".into());
        window.set_page(2);
        self.pump(window);
        assert!(!editor.get_mouse().tuned && editor.get_functions().row_count() == 11);
        Ok(())
    }
    /// What the controllers keep themselves.
    fn own_pads(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let editor = window.global::<super::LogitechEditor>();
        window.set_page(super::gamepad_page::PAGE);
        self.pump(window);
        let names: Vec<_> = editor.get_pads().iter().map(|pad| (pad.name, pad.part)).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        for (pad, sections) in [(0, &[0, 10, 11, 12, 13, 6, 8][..]), (1, &[0, 10, 8]), (2, &[11, 12, 6])] {
            editor.invoke_choose_pad(pad);
            self.pump(window);
            assert!(editor.get_card().read && editor.get_pad() == pad);
            for section in sections {
                window.global::<super::Sections>().set_open(*section);
                self.pump(window);
                self.snapshot_as(window, &format!("6-own{pad}-{section}"), 1180, 1100)?;
            }
            window.global::<super::Sections>().set_open(0);
            self.snapshot_as(window, &format!("6-own{pad}"), 760, 1500)?;
        }
        editor.invoke_choose_pad(0);
        self.pump(window);
        assert_eq!(editor.get_card().changed, 2);
        editor.invoke_set("device".into(), "button-l4".into(), 99);
        self.pump(window);
        let paddle = |row: super::DeviceSettingRow| row.setting == "button-l4" && row.value == 99;
        assert!(editor.get_pad_buttons().iter().any(paddle) && editor.get_card().can_undo);
        editor.invoke_undo();
        self.pump(window);
        assert!(!editor.get_card().can_undo);
        // Every controller has its tile, the Edge only one; the games mode stays from one to another.
        let tiles: Vec<_> = editor
            .get_pad_tiles()
            .iter()
            .map(|tile| (tile.own, tile.forgets))
            .collect();
        assert_eq!(tiles, [(0, -1), (1, 2), (-1, -1)]);
        editor.invoke_choose_tile(2);
        self.pump(window);
        assert_eq!((editor.get_pad(), editor.get_pad_tile()), (-1, 2));
        editor.invoke_choose_tile(1);
        self.pump(window);
        assert_eq!((editor.get_pad(), editor.get_pad_tile()), (1, 1));
        editor.invoke_choose_pad(-1);
        self.pump(window);
        assert_eq!((editor.get_pad(), editor.get_pad_tile()), (-1, 1));
        editor.invoke_choose_tile(0);
        self.pump(window);
        assert_eq!((editor.get_pad(), editor.get_pad_tile()), (-1, 0));
        Ok(())
    }

    /// A mouse whose profiles have the newer settings, then the Logitech devices without a page
    /// of their kind: their settings, their buttons.
    fn logitech(&self, window: &AppWindow) -> Result<(), PlatformError> {
        use slint::winit_030::winit::keyboard::KeyCode;
        let editor = window.global::<super::LogitechEditor>();
        window.set_page(4);
        self.pump(window);
        window.invoke_choose_unit("superstrike2".into());
        window.set_page(2);
        self.pump(window);
        let lists = [
            editor.get_mouse_speed().row_count(),
            editor.get_mouse_clicks().row_count(),
            editor.get_mouse_lights().row_count(),
            editor.get_mouse_battery().row_count(),
            editor.get_mouse_memory().row_count(),
        ];
        assert!(lists[0] > 0 && lists[1] >= 6, "{lists:?}");
        editor.invoke_set("profile".into(), "left-click-point".into(), 7);
        self.pump(window);
        let clicks = editor.get_mouse_clicks();
        assert!(
            clicks
                .iter()
                .any(|row| row.setting == "left-click-point" && row.value == 7)
        );
        assert!(window.global::<super::MouseEditor>().get_mouse().can_undo);
        self.mouse_sections(window, "superstrike")?;
        window.set_page(4);
        self.pump(window);
        window.invoke_choose_unit("g502x".into());

        let entry = |name: &str| window.get_navigation().iter().find(|gear| gear.name == name);
        let setting = |id: &str| {
            let lists = editor.get_sections();
            let mut rows = lists.iter().flat_map(|list| list.iter().collect::<Vec<_>>());
            rows.find(|row| row.setting == id)
        };
        // The settings of a section, and those folded in it.
        let counts = |place: usize| {
            let count = |lists: slint::ModelRc<slint::ModelRc<super::DeviceSettingRow>>| {
                lists.row_data(place).unwrap().row_count()
            };
            (count(editor.get_sections()), count(editor.get_rest()))
        };
        let shot = |name: &str| self.device_sections(window, name);
        let master = entry("MX Master 4").expect("in the navigation");
        assert_eq!((master.page >= 20, master.percent), (true, 70));
        window.set_page(master.page);
        self.pump(window);
        assert_eq!(editor.get_controls().row_count(), 7);
        assert_eq!(editor.get_controls().row_data(2).unwrap().job, "copy");
        editor.invoke_choose_control(0xC3);
        editor.invoke_set_job("desktops".into());
        self.pump(window);
        let card = editor.get_card();
        assert_eq!(
            (card.job.as_str(), card.way.as_str(), card.can_undo),
            ("task-view", "press", true)
        );
        shot("mx-master")?;
        editor.invoke_choose_way("left".into());
        editor.invoke_capture(true);
        let mut taken = false;
        super::with_controller(|c| {
            taken = c.key_for_capture(KeyCode::F5, true, false);
        });
        self.pump(window);
        assert!(taken && editor.get_card().action.text == "F5");
        editor.invoke_set_pc_action("Discord".into());
        self.pump(window);
        assert_eq!(editor.get_card().action.name, "Discord");
        editor.invoke_undo();
        self.pump(window);
        assert_eq!(
            (editor.get_card().job.as_str(), editor.get_card().can_undo),
            ("own", false)
        );

        window.set_page(entry("MX Keys S").unwrap().page);
        self.pump(window);
        editor.invoke_set("device".into(), "fn-lock".into(), 1);
        self.pump(window);
        assert!(setting("fn-lock").unwrap().on);
        shot("mx-keys")?;
        window.set_page(entry("G915 LIGHTSPEED").unwrap().page);
        self.pump(window);
        let light = editor.get_light();
        assert_eq!((light.effect.as_str(), light.keys, light.chosen), ("fixed", true, 0));
        editor.invoke_toggle_group("game".into());
        editor.invoke_colour_keys(slint::Color::from_rgb_u8(0, 255, 0));
        self.pump(window);
        let green = || editor.get_keys().iter().filter(|key| key.colour.green() == 255).count();
        assert_eq!((green(), editor.get_light().chosen), (5, 5));
        // Only the keys of M1; one has a job: the others do nothing.
        assert_eq!((editor.get_controls().row_count(), editor.get_card().key_sets), (6, 3));
        editor.invoke_choose_control(0x1002);
        editor.invoke_set_job("copy".into());
        self.pump(window);
        assert_eq!(editor.get_controls().row_data(0).unwrap().job, "nothing");
        shot("g915")?;
        editor.invoke_choose_key_set(2);
        assert_eq!(editor.get_card().control, 0x2002);
        // Another effect, then the colours again: they were kept.
        let white = slint::Color::from_rgb_u8(255, 255, 255);
        editor.invoke_show_light("wave".into(), white, 4000, 80, "up".into());
        self.pump(window);
        assert_eq!(editor.get_light().direction, "up");
        self.snapshot_as(window, "g915-wave", 1180, 1300)?;
        editor.invoke_show_light("fixed".into(), white, 4000, 80, "up".into());
        self.pump(window);
        assert_eq!(green(), 5);
        editor.invoke_undo();
        self.pump(window);
        assert!(!editor.get_card().can_undo);
        window.set_page(entry("G733 Gaming Headset").unwrap().page);
        self.pump(window);
        assert_eq!(
            (counts(5), counts(7), editor.get_equalizer().row_count()),
            ((1, 0), (1, 0), 5)
        );
        editor.invoke_type_colour("device".into(), "light-0".into(), "ff8800".into());
        self.pump(window);
        assert_eq!(
            setting("light-0").unwrap().colour,
            slint::Color::from_rgb_u8(255, 136, 0)
        );
        shot("g733")?;
        window.set_page(entry("Basilisk V3 Pro").unwrap().page);
        self.pump(window);
        // Two layers of the same buttons.
        assert_eq!((editor.get_controls().row_count(), editor.get_card().key_sets), (10, 2));
        editor.invoke_choose_control(0x500F);
        editor.invoke_set_job("hypershift".into());
        self.pump(window);
        assert_eq!(editor.get_card().job, "hypershift");
        shot("basilisk")?;
        editor.invoke_choose_key_set(2);
        assert_eq!(editor.get_card().control, 0x600F);
        window.set_page(entry("Huntsman V3 Pro TKL").unwrap().page);
        self.pump(window);
        assert_eq!(editor.get_controls().row_count(), 0);
        editor.invoke_board_toggle_group("arrows".into());
        editor.invoke_set_depth(5, 1);
        self.pump(window);
        let quick = || {
            editor
                .get_board_keys()
                .iter()
                .filter(|key| key.note.ends_with(" R"))
                .count()
        };
        assert_eq!((quick(), editor.get_board().chosen), (4, 4));
        editor.invoke_board_toggle_group("arrows".into());
        editor.invoke_board_toggle_key("54".into());
        editor.invoke_set_job("mute".into());
        self.pump(window);
        assert_eq!(
            (editor.get_card().control, editor.get_card().job.as_str()),
            (0x7036, "mute")
        );
        assert!(!editor.get_board().mixed && editor.get_board().press == 20);
        shot("huntsman")?;
        editor.invoke_undo();
        self.pump(window);
        assert_eq!((quick(), editor.get_card().can_undo), (0, false));
        window.set_page(entry("Maya X").unwrap().page);
        self.pump(window);
        editor.invoke_choose_control(0xA005);
        editor.invoke_set_job("dpi-cycle".into());
        self.pump(window);
        let card = editor.get_card();
        assert_eq!(
            (card.job.as_str(), card.keeps, card.clicks_only),
            ("dpi-cycle", true, true)
        );
        assert_eq!((editor.get_own_jobs().row_count(), counts(2)), (8, (5, 7)));
        shot("maya-x")?;
        editor.invoke_undo();
        window.set_page(entry("BlackShark V2 HyperSpeed").unwrap().page);
        self.pump(window);
        assert_eq!((counts(5), counts(7)), ((1, 0), (1, 0)));
        shot("blackshark")?;
        window.set_page(entry("SCIMITAR ELITE WIRELESS").unwrap().page);
        self.pump(window);
        assert_eq!((editor.get_controls().row_count(), editor.get_card().key_sets), (16, 0));
        editor.invoke_choose_control(0x8013);
        editor.invoke_set_job("dpi-shift".into());
        self.pump(window);
        assert_eq!(editor.get_card().job, "dpi-shift");
        shot("scimitar")?;
        window.set_page(entry("K70 MAX").unwrap().page);
        self.pump(window);
        // The dial is a line of its own; the keys are on their drawing.
        assert_eq!(editor.get_controls().row_count(), 2);
        editor.invoke_board_toggle_key("1".into());
        editor.invoke_set_job("mute".into());
        self.pump(window);
        assert_eq!((editor.get_card().control, editor.get_card().of_key), (0x9001, true));
        assert_eq!(editor.get_card().job, "mute");
        shot("k70max")?;
        self.kept_keyboards(window, &entry)?;
        // What went wrong there leaves with its page, and never hides the home page's clock.
        window.set_notice(super::NoticeKind::DeviceFailed);
        self.pump(window);
        window.set_page(4);
        self.pump(window);
        assert_eq!(window.get_notice(), super::NoticeKind::None);
        window.set_notice(super::NoticeKind::DeviceFailed);
        self.snapshot_as(window, "home-banner", 1180, 800)?;
        window.set_notice(super::NoticeKind::None);
        self.steelseries(window, &entry)?;
        self.hyperx(window, &entry)?;
        window.set_page(4);
        self.pump(window);
        Ok(())
    }

    /// The keyboards that keep everything they are given.
    fn kept_keyboards(
        &self,
        window: &AppWindow,
        entry: &dyn Fn(&str) -> Option<super::Gear>,
    ) -> Result<(), PlatformError> {
        let editor = window.global::<super::LogitechEditor>();
        let shot = |name: &str| self.device_sections(window, name);
        window.set_page(entry("80HE").unwrap().page);
        self.pump(window);
        let (card, light) = (editor.get_card(), editor.get_light());
        assert_eq!((card.keeps, light.effect.as_str(), light.keys), (true, "fixed", true));
        assert_eq!((editor.get_board().travel, editor.get_board().changes), (40, false));
        // Its first section, in the order of the keyboard page.
        self.snapshot_as(window, "wooting-first", 1180, 1000)?;
        shot("wooting")?;
        // Its depths do not make sense: none is shown.
        let known = editor.get_board();
        editor.set_board(super::DeviceKeysCard {
            travel: 0,
            ..known.clone()
        });
        window.global::<super::Sections>().set_open(1);
        self.pump(window);
        self.snapshot_as(window, "wooting-unread", 1180, 1000)?;
        editor.set_board(known);
        window.set_page(entry("K2 HE").unwrap().page);
        self.pump(window);
        assert_eq!(editor.get_light().effect, "unknown");
        assert_eq!((editor.get_card().key_sets, editor.get_controls().row_count()), (2, 0));
        editor.invoke_choose_key_set(2);
        editor.invoke_board_toggle_key("1".into());
        editor.invoke_set_job("mute".into());
        self.pump(window);
        assert_eq!(
            (editor.get_card().control, editor.get_card().job.as_str()),
            (0xB101, "mute")
        );
        editor.invoke_choose_key_set(1);
        self.pump(window);
        assert_eq!(
            (editor.get_card().control, editor.get_card().job.as_str()),
            (0xB001, "own")
        );
        editor.invoke_choose_key_set(2);
        self.pump(window);
        shot("keychron")?;
        Ok(())
    }

    /// HyperX: settings, then lights drawn while the service runs.
    fn hyperx(&self, window: &AppWindow, entry: &dyn Fn(&str) -> Option<super::Gear>) -> Result<(), PlatformError> {
        for (name, picture) in [
            ("Cloud III S Wireless", "cloud3s"),
            ("Pulsefire Haste 2 Wireless", "haste2"),
            ("Alloy Origins Core", "alloycore"),
            ("QuadCast S", "quadcast"),
            ("ROG Harpe II Ace", "harpe"),
            ("ROG Azoth", "azoth"),
            ("ROG Delta II", "delta2"),
            ("INZONE H9 II", "inzone"),
            ("MOD007B-HE", "akko"),
            ("Kone XP", "konexp"),
            ("Vigor GK30", "vigor"),
        ] {
            window.set_page(entry(name).unwrap().page);
            self.pump(window);
            self.device_sections(window, picture)?;
        }
        Ok(())
    }

    /// SteelSeries: a mouse, a headset, and a keyboard with less than the Apex Pro TKL Gen 3.
    fn steelseries(
        &self,
        window: &AppWindow,
        entry: &dyn Fn(&str) -> Option<super::Gear>,
    ) -> Result<(), PlatformError> {
        let shot = |name: &str| {
            self.snapshot_as(window, name, 1180, 1700)?;
            self.snapshot_as(window, name, 760, 2300)
        };
        for (name, picture) in [("Aerox 5 Wireless", "aerox5"), ("Arctis Nova Pro Wireless", "arctis")] {
            window.set_page(entry(name).unwrap().page);
            self.pump(window);
            self.device_sections(window, picture)?;
        }
        window.invoke_choose_unit("apexpromini".into());
        window.set_page(3);
        self.pump(window);
        let keyboard = window.global::<super::KeyboardEditor>().get_keyboard();
        assert!(keyboard.untested && keyboard.has_actions && !keyboard.has_depth && !keyboard.has_screen);
        shot("3-mini-colours")?;
        window.global::<super::SetupEditor>().invoke_show_tab(2);
        self.pump(window);
        shot("3-mini-keys")
    }

    /// Matches on the keys: every game, then what can be chosen of one.
    fn matches(
        &self,
        window: &AppWindow,
        tab: &dyn Fn(i32, &str) -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let editor = window.global::<super::MatchEditor>();
        window.global::<super::LightEditor>().invoke_show_layer(3);
        self.pump(window);
        assert!(editor.get_shown().there && !editor.get_shown().on);
        tab(0, "3-games")?;
        for (index, name) in [
            (0, "3-league"),
            (1, "3-counter-strike"),
            (2, "3-dota"),
            (3, "3-rocket-league"),
            (4, "3-fortnite"),
            (5, "3-warzone"),
            (6, "3-apex"),
            (7, "3-overwatch"),
            (8, "3-minecraft"),
        ] {
            editor.invoke_choose_game(index);
            editor.invoke_turn(true);
            self.pump(window);
            assert!(editor.get_shown().on && editor.get_shown().game == index);
            tab(0, name)?;
        }
        assert_eq!(editor.get_shown().playing, 9);
        // The dragon in another colour, no mana, and back.
        editor.invoke_choose_game(0);
        editor.invoke_choose(6);
        editor.invoke_set_colour(slint::Color::from_rgb_u8(255, 46, 182));
        editor.invoke_show(1, false);
        self.pump(window);
        let card = editor.get_shown();
        assert!(card.changed && card.has_colour && card.part == 6);
        tab(0, "3-league-colour")?;
        editor.invoke_usual_colour();
        editor.invoke_show(1, true);
        self.pump(window);
        assert!(!editor.get_shown().changed);
        for index in 0..9 {
            editor.invoke_choose_game(index);
            editor.invoke_turn(false);
        }
        self.pump(window);
        Ok(())
    }

    /// A GIF on every key, then a photo: read, cut elsewhere, slowed down, kept.
    fn keyboard_clip(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let light = window.global::<super::LightEditor>();
        let keys = window.global::<super::KeyboardEditor>();
        let folder = std::env::temp_dir().join("Rigsapp-demo-clips");
        let _ = std::fs::remove_dir_all(&folder);
        // The demo's own folder, whatever was shown before.
        super::decks_page::set_demo();
        super::with_controller(|c| c.light.clip.leave());
        // The file is read on another thread, for as long as Windows takes.
        let read = || {
            let until = Instant::now() + Duration::from_secs(60);
            loop {
                self.pump(window);
                let mut busy = false;
                super::with_controller(|c| busy = c.light.clip.is_reading());
                if !busy {
                    break self.pump(window);
                }
                assert!(Instant::now() < until, "the file is still being read");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        keys.invoke_choose_none();
        self.pump(window);
        let file = |name: &str| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src")
                .join("testdata")
                .join(name)
        };
        self.snapshot_as(window, "3-clip-none", 1180, 1500)?;
        super::with_controller(|c| c.read_clip(file("sunset.gif")));
        read();
        let clip = light.get_clip();
        assert_eq!(
            (clip.name.as_str(), clip.playing, clip.speed),
            ("sunset.gif", true, 1.0)
        );
        assert!(clip.cut && (2.9..3.1).contains(&clip.latest_start), "{clip:?}");
        self.snapshot_as(window, "3-clip", 1180, 1500)?;
        self.snapshot_as(window, "3-clip", 760, 2200)?;
        light.invoke_set_clip_start(2.0);
        self.pump(window);
        assert_eq!(light.get_clip().start, 2.0, "at once, before the file is read");
        let id = |light: &super::LightEditor| light.get_clip().start;
        read();
        assert_eq!(id(&light), 2.0);
        light.invoke_set_clip_speed(2.0);
        light.invoke_set_clip_whole(true);
        self.pump(window);
        let clip = light.get_clip();
        assert_eq!((clip.speed, clip.whole, clip.vivid, clip.start), (2.0, true, true, 2.0));
        // Another effect, then the same clip in one click.
        light.invoke_use_preset("rainbow".into());
        self.pump(window);
        assert!(!light.get_clip().playing && light.get_clip().name == "sunset.gif");
        light.invoke_play_last_clip();
        self.pump(window);
        assert!(light.get_clip().playing);
        super::with_controller(|c| c.read_clip(file("beach.jpg")));
        read();
        let clip = light.get_clip();
        assert_eq!(
            (clip.name.as_str(), clip.playing, clip.still),
            ("beach.jpg", true, true)
        );
        self.snapshot_as(window, "3-photo", 1180, 1500)?;
        self.snapshot_as(window, "3-photo", 760, 2200)?;
        super::with_controller(|c| c.read_clip(file("sunset.gif")));
        read();
        assert!(!light.get_clip().still);
        // Not a picture: said, and what played goes on.
        super::with_controller(|c| c.read_clip(file("../preview.rs")));
        read();
        let clip = light.get_clip();
        assert!(!clip.problem.is_empty() && clip.playing, "{clip:?}");
        self.snapshot_as(window, "3-clip-refused", 1180, 1500)
    }

    fn keyboard_setup(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let tab = |number: i32, name: &str| {
            window.global::<super::SetupEditor>().invoke_show_tab(number);
            self.pump(window);
            self.snapshot_as(window, name, 1180, 1500)?;
            self.snapshot_as(window, name, 760, 2200)
        };
        window.invoke_choose_unit("apex".into());
        window.set_page(3);
        self.pump(window);
        let editor = window.global::<super::SetupEditor>();
        let keys = window.global::<super::KeyboardEditor>();
        assert!(editor.get_setup().tuned && editor.get_setup().read);
        tab(0, "3-colours")?;
        let light = window.global::<super::LightEditor>();
        let shown = || light.get_light();
        light.invoke_use_preset("rainbow".into());
        self.pump(window);
        assert_eq!((shown().motion.as_str(), light.get_stops().row_count()), ("wave", 6));
        light.invoke_add_stop(40.0);
        light.invoke_set_period(3.0);
        self.pump(window);
        assert_eq!(
            (light.get_stops().row_count(), shown().stop, shown().period),
            (7, 3, 3.0)
        );
        for key in ["z", "q", "s", "d"] {
            keys.invoke_toggle_key(key.into());
        }
        light.invoke_use_preset("alarm".into());
        self.pump(window);
        assert_eq!(shown().motion, "breathing");
        tab(0, "3-effect")?;
        // The drawing plays it.
        let colours = || {
            let list = keys.get_keys();
            list.iter().map(|key| key.colour).collect::<Vec<_>>()
        };
        super::with_controller(|c| c.set_focused(true));
        let before = colours();
        std::thread::sleep(Duration::from_millis(150));
        self.pump(window);
        assert_ne!(before, colours());

        light.invoke_show_layer(1);
        light.invoke_set_echo("ripple".into());
        light.invoke_set_colour(slint::Color::from_rgb_u8(0, 210, 255));
        self.pump(window);
        assert_eq!(shown().echo, "ripple");
        tab(0, "3-presses")?;
        light.invoke_show_layer(2);
        light.invoke_set_idle("effect".into());
        light.invoke_use_preset("ice".into());
        light.invoke_set_after(5400.0);
        self.pump(window);
        assert_eq!((shown().idle.as_str(), shown().after), ("effect", 5400.0));
        tab(0, "3-away")?;
        self.matches(window, &tab)?;
        light.invoke_show_layer(0);
        assert_eq!(shown().motion, "breathing");
        keys.invoke_undo();
        self.pump(window);
        assert_eq!(shown().motion, "still");
        self.keyboard_clip(window)?;
        keys.invoke_undo();
        self.pump(window);
        assert_eq!(shown().motion, "still");
        keys.invoke_choose_none();
        // Two lightings kept, the first one shown again, then forgotten.
        for (preset, name) in [("rainbow", "Every evening"), ("ice", "Winter")] {
            light.invoke_use_preset(preset.into());
            light.invoke_keep(name.into());
        }
        self.pump(window);
        assert_eq!((light.get_kept().row_count(), light.get_kept_on()), (2, 1));
        light.invoke_use_kept(0);
        self.pump(window);
        assert_eq!(
            (shown().motion.as_str(), light.get_kept_name().as_str()),
            ("wave", "Every evening")
        );
        tab(0, "3-kept")?;
        light.invoke_delete_kept(0);
        self.pump(window);
        assert_eq!((light.get_kept().row_count(), light.get_kept_on()), (1, -1));
        keys.invoke_undo();
        self.pump(window);

        editor.invoke_show_tab(1);
        for key in ["q", "d"] {
            keys.invoke_toggle_key(key.into());
        }
        assert_eq!(editor.get_setup().deep, 2);
        editor.invoke_set_press(0.8);
        editor.invoke_set_rapid(0.3);
        editor.invoke_set_second(true, 0.0);
        assert!(!editor.get_setup().new_pair.is_empty());
        editor.invoke_add_pair();
        self.pump(window);
        let setup = editor.get_setup();
        assert_eq!((setup.press, setup.rapid, setup.tap), (0.8, 0.3, true));
        assert!(setup.second > setup.press && setup.can_undo);
        assert_eq!(editor.get_stored().row_count(), 5);
        editor.invoke_import_stored(3);
        self.pump(window);
        assert_eq!(editor.get_setup().rapid, 0.3);
        editor.invoke_store(5, "".into());
        self.pump(window);
        assert_eq!(editor.get_stored().row_data(4).unwrap(), "Rigsapp");
        assert_eq!(editor.get_setup().last_write, "stored");
        tab(1, "3-depth")?;
        // What becomes of the keys that ask the PC for something, once stored.
        let library = window.global::<super::LibraryEditor>();
        library.invoke_new_action();
        library.set_form_name("Emote".into());
        library.set_form_kind(2);
        library.set_form_macro("Emote".into());
        library.invoke_save_action();
        self.pump(window);
        editor.invoke_show_tab(2);
        for (key, name) in [("f9", "GG"), ("f10", "Emote"), ("f11", "Discord")] {
            keys.invoke_choose_none();
            keys.invoke_toggle_key(key.into());
            editor.invoke_set_action("pc".into(), 0, 0, name.into());
        }
        self.pump(window);
        let kept: Vec<_> = editor.get_kept_keys().iter().collect();
        let kept: Vec<_> = kept
            .iter()
            .map(|one| (one.action.as_str(), one.needs.as_str()))
            .collect();
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert_eq!(kept[0], ("Emote", ""));
        assert!(kept[1..].iter().all(|(_, needs)| *needs == "pc"), "{kept:?}");
        editor.invoke_show_tab(5);
        tab(5, "3-memory")?;
        editor.invoke_show_tab(2);
        for key in ["f9", "f10", "f11"] {
            editor.invoke_clear_key(key.into());
        }
        library.invoke_remove_action("Emote".into());
        keys.invoke_choose_none();
        for key in ["q", "d"] {
            keys.invoke_toggle_key(key.into());
        }
        self.pump(window);
        tab(6, "3-windows")?;
        editor.invoke_show_tab(1);
        editor.invoke_set_feel(0.4, 0.2);

        editor.invoke_set_action("media".into(), 205, 0, "".into());
        self.pump(window);
        assert_eq!(editor.get_shortcuts().row_count(), 2);
        self.library(window)?;
        editor.invoke_show_tab(2);
        keys.invoke_choose_none();
        keys.invoke_toggle_key("f10".into());
        editor.invoke_set_action("media".into(), 226, 0, "".into());
        tab(2, "3-shortcuts")?;

        editor.invoke_show_tab(3);
        for kind in ["clock", "music", "batteries"] {
            editor.invoke_set_kind(kind.into(), true);
        }
        editor.invoke_show_page(0);
        tab(3, "3-screen-pages")?;
        for kind in ["clock", "music", "batteries"] {
            editor.invoke_set_kind(kind.into(), false);
        }
        for page in ["clock", "text", "system", "music", "batteries", "game", "picture"] {
            editor.invoke_add_page(page.into());
        }
        editor.invoke_paint(10.0, 10.0, 118.0, 30.0, true);
        self.pump(window);
        assert_eq!((editor.get_pages().row_count(), editor.get_setup().page), (7, 6));
        tab(3, "3-screen")?;
        editor.invoke_undo();
        self.pump(window);
        assert!(!editor.get_setup().can_undo);
        assert_eq!(editor.get_pages().row_count(), 0);

        editor.invoke_add_game("cs2".into());
        self.pump(window);
        assert_eq!(editor.get_setup().program.as_str(), "cs2.exe");
        editor.invoke_add_page("game".into());
        tab(3, "3-game")?;
        editor.invoke_show_tab(0);
        assert!(shown().in_game && !shown().own);
        light.invoke_use_preset("spectrum".into());
        self.pump(window);
        assert!(shown().own && editor.get_setup().can_undo);
        tab(0, "3-game-colours")?;
        light.invoke_as_every_day();
        self.pump(window);
        assert!(!shown().own);
        editor.invoke_show_setup_of("".into());
        self.pump(window);
        assert_eq!(shown().motion, "still");
        window.invoke_choose_unit("k70".into());
        window.set_page(4);
        self.pump(window);
        window.set_page(3);
        self.pump(window);
        assert!(!keys.get_keyboard().effects);
        tab(0, "3-k70")?;
        self.onboard(window)?;
        Ok(())
    }
}
impl Demo {
    /// Waits for the thread that shares settings, then draws what it did.
    fn shared(&self, window: &super::AppWindow, done: impl Fn(&super::Share) -> bool) {
        for _ in 0..1500 {
            std::thread::sleep(Duration::from_millis(20));
            self.pump(window);
            let share = window.global::<super::Share>();
            if share.get_busy().is_empty() && done(&share) {
                return;
            }
        }
        panic!("the settings shared are not shown");
    }

    /// Settings given, a friend's taken, and taken off.
    fn share(&self, window: &super::AppWindow) -> Result<(), PlatformError> {
        let share = window.global::<super::Share>();
        share.invoke_send();
        self.shared(window, |share| share.get_view() == "send");
        self.snapshot_as(window, "4-share-send", 1180, 1700)?;
        let sent = share.get_rows();
        let (count, all) = (
            share.get_count(),
            (sent.row_count() + share.get_acts().row_count()) as i32,
        );
        assert!(
            count > 0 && count < all,
            "the macros wait to be chosen: {count} of {all}"
        );
        assert!(
            !share.get_kept().is_empty(),
            "an action that opens a program stays here"
        );
        share.invoke_accept();
        self.shared(window, |share| share.get_done() == "written");

        share.invoke_receive();
        self.shared(window, |share| share.get_view() == "receive");
        self.snapshot_as(window, "4-share-receive", 1180, 2100)?;
        self.snapshot_as(window, "4-share-receive-narrow", 760, 800)?;
        let refused = share.get_acts().iter().find(|row| row.title == "Outil").unwrap();
        assert!(!refused.can && !refused.chosen && !refused.state.is_empty());
        let count = share.get_count();
        let site = share.get_acts().iter().find(|row| row.title == "Son clan").unwrap();
        share.invoke_toggle(site.id, true);
        self.shared(window, |share| share.get_count() == count + 1);
        share.invoke_accept();
        self.shared(window, |share| share.get_done() == "taken");
        assert_eq!((share.get_view().as_str(), share.get_failed().as_str()), ("", ""));
        assert_eq!((share.get_done_count(), share.get_can_undo()), (count + 1, count + 1));
        self.snapshot_as(window, "4-share-taken", 1180, 1400)?;
        share.invoke_undo();
        self.shared(window, |share| share.get_done() == "undone");
        assert_eq!((share.get_can_undo(), share.get_failed().as_str()), (0, ""));
        // What is there now is as before: all of it can be taken again.
        share.invoke_receive();
        self.shared(window, |share| share.get_view() == "receive");
        assert_eq!(share.get_count(), count);
        share.invoke_close();
        self.shared(window, |share| share.get_view().is_empty());
        Ok(())
    }
}

impl Demo {
    /// A ready-made look chosen, changed, kept under a name, renamed, deleted.
    fn looks(&self, window: &AppWindow, page: &LightSync, light_up: &dyn Fn()) -> Result<(), PlatformError> {
        page.invoke_choose_look("red-night".into());
        light_up();
        assert!(page.get_on() && page.get_types());
        assert_eq!(
            (page.get_look_id().as_str(), page.get_look_changed()),
            ("red-night", false)
        );
        assert_eq!((page.get_tints().row_count(), page.get_press()), (4, 1));
        self.snapshot_as(window, "13-look", 1180, 1100)?;
        for name in ["aurora", "embers", "ready"] {
            page.invoke_choose_look(name.into());
            light_up();
            self.snapshot_as(window, &format!("13-look-{name}"), 1180, 780)?;
        }
        let blue = slint::Color::from_rgb_u8(0, 90, 255);
        page.invoke_choose_look("red-night".into());
        page.invoke_set_tint(3, blue);
        page.invoke_set_press(2);
        page.invoke_set_tint(4, blue);
        assert!(page.get_look_changed() && page.get_press_colour() == blue);
        assert_eq!((page.get_tints().row_data(3), page.get_press()), (Some(blue), 2));
        page.invoke_save_look("Ma nuit".into());
        assert_eq!((page.get_look_open(), page.get_look_name().as_str()), (0, "Ma nuit"));
        assert!(!page.get_look_changed());
        light_up();
        self.snapshot_as(window, "13-mine", 1180, 1100)?;
        page.invoke_rename_look("Nuit bleue".into());
        page.invoke_choose_look("galaxy".into());
        assert_eq!(page.get_look_open(), -1);
        page.invoke_choose_mine(0);
        assert_eq!((page.get_look_open(), page.get_look_name().as_str()), (0, "Nuit bleue"));
        page.invoke_set_press(0);
        assert!(page.get_look_changed() && page.get_look_open() == 0);
        page.invoke_restore_look();
        assert!(!page.get_look_changed() && page.get_press() == 2);
        page.invoke_delete_look();
        assert_eq!((page.get_mine().row_count(), page.get_look_open()), (0, -1));
        assert_eq!(page.get_look_id(), "red-night", "the light stays");
        light_up();
        Ok(())
    }

    /// One light for every device: switched on, its look changed, a device left out, then undone.
    fn lights(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let page = window.global::<LightSync>();
        let settle = || {
            self.pump(window);
            std::thread::sleep(Duration::from_millis(50));
            self.pump(window);
        };
        assert!(page.get_offered() && !page.get_on() && !page.get_can_undo());
        settle();
        self.snapshot_as(window, "13-off", 1180, 800)?;
        page.invoke_set_on(true);
        settle();
        assert!(page.get_on() && page.get_can_undo());
        // The lights come on one after the other.
        let light_up = || {
            let end = Instant::now() + Duration::from_millis(1600);
            while Instant::now() < end {
                settle();
            }
        };
        light_up();
        self.snapshot_as(window, "13-on", 1180, 800)?;
        for (pattern, name) in [(2, "13-cycle"), (0, "13-steady")] {
            page.invoke_set_pattern(pattern);
            light_up();
            self.snapshot_as(window, name, 1180, 800)?;
        }
        self.looks(window, &page, &light_up)?;
        let first = page.get_devices().row_data(0).unwrap();
        assert!(first.follows);
        page.invoke_set_pattern(1);
        page.invoke_set_follows(first.id.clone(), false);
        settle();
        assert!(!page.invoke_follows(first.id, page.get_revision()));
        // Twice: the scene is painted again for its new width.
        self.snapshot_as(window, "13-narrow", 760, 800)?;
        light_up();
        self.snapshot_as(window, "13-narrow", 760, 800)?;
        // On a finer screen, the scene has as many more points.
        let points = |window: &AppWindow| window.global::<super::LightSync>().get_scene().size().width;
        let usual = points(window);
        for (scale, wanted) in [(2.0, usual * 2), (1.0, usual)] {
            (window.window()).dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
            self.window
                .set_size(PhysicalSize::new(760 * scale as u32, 800 * scale as u32));
            settle();
            settle();
            assert!(points(window).abs_diff(wanted) <= 1);
        }
        window.set_page(super::KEYBOARD_PAGE);
        self.pump(window);
        window.set_page(lights_page::PAGE);
        self.pump(window);
        assert!(page.get_on() && !page.get_can_undo(), "the page was just opened");
        page.invoke_set_on(false);
        settle();
        assert!(!page.get_on());
        page.invoke_undo();
        settle();
        assert!(page.get_on());
        page.invoke_set_on(false);
        settle();
        Ok(())
    }
}

impl Demo {
    /// The lights inside the PC: all at once, one alone, dark, undone; then the helper missing.
    /// The connected lamps: each its light, one alone, all like the devices, then linking them.
    fn room(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let page = window.global::<super::Room>();
        let wait = |ms| {
            let end = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < end {
                self.pump(window);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait(1200);
        assert_eq!((page.get_linked(), page.get_lit(), page.get_count()), (1, 3, 4));
        assert!(!page.get_can_undo());
        self.snapshot_as(window, "15-lamps", 1180, 900)?;
        let bedside = page.get_lamps().row_data(3).unwrap().id;
        page.invoke_choose(bedside.clone());
        page.invoke_set_tile(1);
        page.invoke_type_colour("FF6020".into());
        wait(1200);
        assert_eq!((page.get_tile(), page.get_only().is_empty()), (1, false));
        self.snapshot_as(window, "15-one", 1180, 900)?;
        page.invoke_choose(bedside.clone());
        page.invoke_set_follow(true);
        wait(300);
        page.invoke_choose(bedside);
        wait(1500);
        assert!(page.get_follow() && page.get_settable() && page.get_can_undo());
        self.snapshot_as(window, "15-same", 1180, 900)?;
        page.invoke_undo();
        wait(1200);
        assert!(!page.get_follow() && !page.get_can_undo());
        self.snapshot_as(window, "15-narrow", 760, 1100)?;
        wait(300);
        self.snapshot_as(window, "15-narrow", 760, 1100)?;

        // Linked by an earlier Rigsapp: once more, its lamps staying as they are.
        crate::demo::lamps::EARLIER.store(true, std::sync::atomic::Ordering::Relaxed);
        wait(3500);
        assert!(page.get_links().row_data(0).unwrap().smoother_again);
        self.snapshot_as(window, "15-again", 1180, 900)?;
        page.invoke_link_again("hue-demo".into());
        wait(500);
        assert!(page.get_adding() && page.get_linking() == "hue");
        self.snapshot_as(window, "15-link-again", 1180, 800)?;
        wait(8000);
        assert_eq!((page.get_adding(), page.get_count()), (false, 4));

        page.invoke_unlink(page.get_links().row_data(0).unwrap().id);
        wait(400);
        self.snapshot_as(window, "15-none", 1180, 800)?;
        page.invoke_search();
        wait(2500);
        assert_eq!(page.get_linking(), "hue");
        self.snapshot_as(window, "15-link", 1180, 800)?;
        self.snapshot_as(window, "15-link-narrow", 760, 1000)?;
        page.invoke_stop_linking();
        wait(300);
        self.snapshot_as(window, "15-found", 1180, 1000)?;
        page.invoke_link("govee-demo".into());
        wait(300);
        assert_eq!(page.get_linked(), 1);
        page.invoke_done();
        wait(1200);
        self.snapshot_as(window, "15-govee", 1180, 800)
    }

    fn case(&self, window: &AppWindow) -> Result<(), PlatformError> {
        let page = window.global::<CaseLights>();
        let light_up = || {
            let end = Instant::now() + Duration::from_millis(1200);
            while Instant::now() < end {
                self.pump(window);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        assert!(page.get_offered() && page.get_settable() && !page.get_can_undo());
        assert_eq!(page.get_look().pattern, -1);
        page.invoke_set_pattern(0);
        page.invoke_type_colour("00D2FF".into());
        light_up();
        self.snapshot_as(window, "14-steady", 1180, 800)?;
        let kraken = page.get_parts().row_data(1).unwrap().id;
        page.invoke_choose(kraken.clone());
        page.invoke_set_pattern(3);
        light_up();
        assert_eq!(page.get_look().pattern, 3);
        self.snapshot_as(window, "14-one", 1180, 800)?;
        page.invoke_set_pattern(4);
        page.invoke_choose("".into());
        light_up();
        assert_eq!(page.get_look().pattern, -1, "one is dark");
        self.snapshot_as(window, "14-narrow", 760, 1000)?;
        light_up();
        self.snapshot_as(window, "14-narrow", 760, 1000)?;
        page.invoke_undo();
        light_up();
        assert!(!page.get_can_undo() && !page.get_changed_here());
        // What a motherboard asks for first, alone in its PC.
        let board = |needs| rigsapp_core::light_sync::LitPart {
            id: "board-lights".to_owned(),
            name: "MSI Z370 GAMING PRO CARBON".to_owned(),
            kind: "motherboard".to_owned(),
            shows: rigsapp_core::light_sync::Pattern::ALL[..3].to_vec(),
            needs,
            problem: None,
            keeps_last: false,
        };
        let state = rigsapp_ipc::protocol::LightsState {
            parts: vec![board(Some(rigsapp_core::light_sync::PartNeeds::Helper))],
            ..Default::default()
        };
        crate::with_controller(|controller| controller.case_changed(&state));
        light_up();
        assert!(page.get_needs_helper() && !page.get_settable());
        self.snapshot_as(window, "14-helper", 1180, 800)?;
        // A motherboard that nothing changes.
        let state = rigsapp_ipc::protocol::LightsState {
            parts: vec![board(Some(rigsapp_core::light_sync::PartNeeds::NoWay))],
            ..Default::default()
        };
        crate::with_controller(|controller| controller.case_changed(&state));
        light_up();
        assert!(page.get_all_stuck() && !page.get_needs_helper() && !page.get_settable());
        self.snapshot_as(window, "14-stuck", 1180, 800)?;
        // The demo would answer a change with its own parts.
        crate::with_controller(|controller| {
            let look = rigsapp_core::light_sync::Look {
                pattern: rigsapp_core::light_sync::Pattern::Breathing,
                colour: "FF6A00".parse().unwrap(),
                ..Default::default()
            };
            let own = rigsapp_core::light_sync::OwnLight::Look(look);
            let state = rigsapp_ipc::protocol::LightsState {
                own: [("board-lights".to_owned(), own)].into(),
                parts: vec![board(None)],
                ..Default::default()
            };
            controller.case_changed(&state);
        });
        light_up();
        self.snapshot_as(window, "14-alone", 1180, 800)?;
        // A motherboard with sockets only: is anything plugged into them?
        let sockets = |problem| {
            let own = rigsapp_core::light_sync::OwnLight::Look(rigsapp_core::light_sync::Look {
                pattern: rigsapp_core::light_sync::Pattern::Fixed,
                colour: "00D2FF".parse().unwrap(),
                ..Default::default()
            });
            let mut part = board(None);
            part.name = "Gigabyte A620M GAMING X".to_owned();
            part.problem = problem;
            rigsapp_ipc::protocol::LightsState {
                own: [("board-lights".to_owned(), own)].into(),
                parts: vec![part],
                ..Default::default()
            }
        };
        let refused = Some(rigsapp_core::light_sync::LightProblem::Refused);
        crate::with_controller(|controller| controller.case_changed(&sockets(refused)));
        light_up();
        self.snapshot_as(window, "14-refused", 1180, 800)?;
        crate::with_controller(|controller| controller.case_changed(&sockets(None)));
        light_up();
        self.snapshot_as(window, "14-asks", 1180, 800)?;
        page.invoke_answer("board-lights".into(), false);
        light_up();
        // The demo answered with its own parts.
        crate::with_controller(|controller| controller.case_changed(&sockets(None)));
        light_up();
        assert!(page.get_all_stuck() && !page.get_settable());
        self.snapshot_as(window, "14-unmoved", 1180, 800)?;
        // Nothing that can be lit.
        window.global::<super::Hardware>().set_lamps(slint::ModelRc::default());
        crate::with_controller(|controller| {
            controller.case_changed(&rigsapp_ipc::protocol::LightsState::default());
            controller.saw_inside(&rigsapp_devices::cooling::Inside {
                motherboard: "MSI B650 GAMING PLUS WIFI".to_owned(),
                unlit: vec!["Cooler Master ARGB Controller"],
                still: Vec::new(),
            });
        });
        light_up();
        assert!(!page.get_offered());
        self.snapshot_as(window, "14-none", 1180, 800)?;
        self.snapshot_as(window, "14-none-narrow", 760, 900)
    }
}

/// What the animations see of the time while a slow build draws a film, a picture at a time
/// (RIGSAPP_STEADY): in microseconds, 0 for the real one.
static STEADY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BEGAN: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

impl Platform for Demo {
    fn duration_since_start(&self) -> Duration {
        match STEADY.load(std::sync::atomic::Ordering::Relaxed) {
            0 => BEGAN.elapsed(),
            steady => Duration::from_micros(steady),
        }
    }
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.other.take().unwrap_or_else(|| self.window.clone()))
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.tx.clone())))
    }
    fn run_event_loop(&self) -> Result<(), PlatformError> {
        let window = CONTROLLER.with_borrow(|cell| cell.as_ref().unwrap().window.upgrade().unwrap());
        crate::preferences::speak(&window);
        // What the window leaves for the tray menu.
        let left = |kind: &str, name: &str| super::sprites::for_menu(&window, kind, name);
        for (kind, name) in [
            ("mouse", "G502 X LIGHTSPEED"),
            ("headset", "HyperX Cloud Alpha Wireless"),
        ] {
            let picture = left(kind, name).unwrap();
            assert!((150..=170).contains(&picture.width.max(picture.height)), "{name}");
            let drawn = picture
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[3] > 200)
                .count();
            assert!(drawn > 3000, "{name}: {drawn} pixels");
            if std::env::var_os("RIGSAPP_SNAPSHOTS").is_some() {
                // To the folder RIGSAPP_TEST_FOLDER names, for a trial of the menu.
                let _ = rigsapp_core::device_pictures::save(name, &picture);
            }
        }
        assert_eq!(left("keyboard", "Logitech G915 X TKL"), None);
        assert_eq!(left("mouse", "Nobody's mouse"), None);
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "audit") {
            self.pump(&window);
            self.audit(&window)?;
            return window.hide();
        }
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "new") {
            self.new_look(&window)?;
            return window.hide();
        }
        // Each device in large on the home page only: RIGSAPP_PAGE=home.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "home") {
            self.pump(&window);
            self.each_at_home(&window)?;
            return window.hide();
        }
        // What is redrawn by pieces, with the settings open, only: RIGSAPP_PAGE=partial.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "partial") {
            window.global::<super::Preferences>().set_shown(true);
            self.pump(&window);
            self.partial(&window)?;
            return window.hide();
        }
        // The last checks only: RIGSAPP_PAGE=last.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "last") {
            self.pump(&window);
            return self.last_checks(&window);
        }
        // The key decks only: RIGSAPP_PAGE=deck.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "deck") {
            window.set_page(12);
            self.decks(&window)?;
            return window.hide();
        }
        self.pump(&window);
        // Every section opened with the mouse only: RIGSAPP_PAGE=tabs.
        let only = std::env::var("RIGSAPP_PAGE").ok();
        if only.as_ref().is_none_or(|only| only == "tabs") {
            self.tabs(&window);
        }
        if only.is_some_and(|only| only == "tabs") {
            return window.hide();
        }
        // The offer of a new version, then its news, only: RIGSAPP_PAGE=update.
        self.update(&window)?;
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "update") {
            return window.hide();
        }
        self.setup()?;
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "install") {
            return window.hide();
        }
        // What is shown instead of a device that cannot be set: RIGSAPP_PAGE=away.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "away") {
            self.away(&window)?;
            return window.hide();
        }
        // The first steps alone: RIGSAPP_PAGE=first.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "first") {
            self.welcome(&window)?;
            return window.hide();
        }
        // The batteries only: RIGSAPP_PAGE=battery.
        self.batteries(&window)?;
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "battery") {
            return window.hide();
        }
        // The devices at the foot of the window only: RIGSAPP_PAGE=nav.
        self.navigation(&window)?;
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "nav") {
            return window.hide();
        }
        // A microphone not set up yet only: RIGSAPP_PAGE=mic.
        self.first_microphone(&window)?;
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "mic") {
            return window.hide();
        }
        // The test of a device only: RIGSAPP_PAGE=check.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "check") {
            self.check(&window)?;
            return window.hide();
        }
        for page in [0, 6, 7, 8, 11, 12, 13, 14, 15, 4, 5, 1, 2, 3, 9, 10] {
            // One page only, to look at it while drawing it: RIGSAPP_SNAPSHOTS=pages RIGSAPP_PAGE=1, or several: 0,1.
            if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| !only.split(',').any(|only| only == page.to_string())) {
                continue;
            }
            window.set_page(page);
            if page == 4 {
                let scenes = window.global::<Scenes>();
                scenes.invoke_add_program("Travail".into(), "cs2".into());
                self.pump(&window);
                std::thread::sleep(Duration::from_millis(50));
                self.pump(&window);
                assert_eq!(scenes.get_result(), "taken");
                scenes.invoke_add_program("Travail".into(), "dota2".into());
                std::thread::sleep(Duration::from_millis(50));
                self.pump(&window);
                scenes.invoke_keep_windows("Travail".into(), true);
                std::thread::sleep(Duration::from_millis(50));
                self.pump(&window);
                let row = scenes.get_rows().row_data(1).unwrap();
                assert_eq!((row.programs.row_count(), row.windows), (1, true));
                self.snapshot_as(&window, "4-games", 760, 800)?;
                self.share(&window)?;
            }
            if page == 4 {
                self.snapshot_as(&window, "4-whole", 1180, 2600)?;
            }
            if page == 5 {
                // A small window over the page shown.
                let preferences = window.global::<super::Preferences>();
                window.set_page(4);
                preferences.set_shown(true);
                for (open, name) in ["health", "copies", "files", "background", "about", "help"]
                    .into_iter()
                    .enumerate()
                {
                    preferences.set_open(i32::try_from(open).unwrap_or(-1));
                    self.pump(&window);
                    self.snapshot_as(&window, &format!("5-{name}"), 1180, 1300)?;
                    self.snapshot_as(&window, &format!("5-{name}"), 760, 1700)?;
                }
                assert_eq!(window.global::<super::Health>().get_programs().row_count(), 2);
                assert_eq!(window.global::<super::SettingsCopies>().get_copies().row_count(), 3);
                preferences.set_open(-1);
            }
            if page == 2 {
                self.pump(&window);
                window.global::<super::MouseEditor>().invoke_select("g6".into());
            }
            self.snapshot(&window, 1180, 800)?;
            if page == lights_page::PAGE {
                self.lights(&window)?;
            }
            if page == case_page::PAGE {
                self.case(&window)?;
            }
            if page == crate::room_page::PAGE {
                self.room(&window)?;
            }
            if page == 2 {
                // The whole button answers on the drawing, far from its point too.
                let editor = window.global::<super::MouseEditor>();
                let position = slint::LogicalPosition::new(405.0, 250.0);
                let button = slint::platform::PointerEventButton::Left;
                let events = [
                    WindowEvent::PointerMoved { position },
                    WindowEvent::PointerPressed { position, button },
                    WindowEvent::PointerReleased { position, button },
                    WindowEvent::PointerMoved {
                        position: slint::LogicalPosition::new(600.0, 560.0),
                    },
                ];
                for event in events {
                    window.window().dispatch_event(event);
                }
                self.pump(&window);
                assert_eq!(editor.get_selected(), "left");
                self.snapshot_as(&window, "2-click", 1180, 800)?;
                editor.invoke_select("g6".into());
                let more = window.global::<super::MouseMoreEditor>();
                more.invoke_set_name("Bureau".into());
                window
                    .global::<super::MouseEditor>()
                    .invoke_set_action("macro".into(), 0, 0, "Emote".into());
                window.global::<super::PointerEditor>().invoke_set("speed".into(), 6);
                self.pump(&window);
                assert_eq!(more.get_more().name, "Bureau");
                assert_eq!(window.global::<super::PointerEditor>().get_windows().speed, 6);
                window.global::<super::MouseEditor>().invoke_select("g4".into());
                window
                    .global::<super::MouseEditor>()
                    .invoke_set_action("pc".into(), 0, 0, "Discord".into());
                window.global::<super::MouseEditor>().invoke_select("g6".into());
                window.global::<super::LibraryEditor>().set_open(true);
                self.pump(&window);
                self.snapshot_as(&window, "2-more", 1180, 1700)?;
                window.global::<super::LibraryEditor>().set_open(false);
                self.mouse_sections(&window, "2")?;
            }
            if page == 5 {
                // A version to install, and one to go back to.
                let delivery = window.global::<super::Delivery>();
                let label = rigsapp_core::distribution::label;
                assert_eq!(delivery.get_installed(), label(rigsapp_core::distribution::VERSION));
                delivery.set_supported(true);
                delivery.set_server("https://example.org/windows".into());
                delivery.set_ready(label("0.2.0").into());
                delivery.set_previous(label("0.1.0").into());
                window.global::<super::Preferences>().set_open(2);
                self.pump(&window);
                self.snapshot_as(&window, "5-update", 1180, 1700)?;
                self.snapshot_as(&window, "5-update", 760, 2000)?;
                delivery.set_ready("".into());
                delivery.set_issue("ok".into());
                self.pump(&window);
                self.snapshot_as(&window, "5-latest", 1180, 1700)?;
                self.snapshot_as(&window, "5-latest", 760, 2000)?;
                window.global::<super::Preferences>().set_shown(false);
                window.global::<super::Preferences>().set_open(-1);
            }
            if std::env::var_os("RIGSAPP_SNAPSHOTS").is_some() {
                self.snapshot(&window, 760, 1100)?;
            }
            if page == 6 {
                self.own_pads(&window)?;
            }
            // The sections of the controllers', the headset's and the webcam's pages.
            let count = match page {
                6 => 6,
                7 => 7,
                8 => 5,
                14 => 3,
                9 => 4,
                10 => 5,
                _ => 0,
            };
            for section in 0..count {
                window.global::<super::Sections>().set_open(section);
                self.pump(&window);
                self.snapshot_as(&window, &format!("{page}-{section}"), 1180, 900)?;
                self.snapshot_as(&window, &format!("{page}-{section}"), 760, 1300)?;
            }
            window.global::<super::Sections>().set_open(0);
            if page == 9 {
                self.headset_sound(&window)?;
            }
            if page == 12 {
                self.decks(&window)?;
            }
            if page == 11 {
                self.fans(&window)?;
            }
            if page == 0 {
                self.desks(&window)?;
            }
            if page == 1 {
                self.frame_and_menus(&window)?;
                self.voice(&window)?;
            }
            // With every page, it comes later: it leaves another keyboard shown.
            if page == 3 && std::env::var_os("RIGSAPP_PAGE").is_some() {
                self.keyboard_setup(&window)?;
            }
        }
        // The keyboard that plays its effects by itself only: RIGSAPP_PAGE=streak.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "streak") {
            self.onboard(&window)?;
            return window.hide();
        }
        // Nothing more is drawn of these pages below.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| (7..16).chain([4, 5]).any(|page| only == page.to_string())) {
            return window.hide();
        }
        self.tuned_mouse(&window)?;
        self.welcome(&window)?;
        // The first steps only: RIGSAPP_PAGE=welcome.
        if std::env::var("RIGSAPP_PAGE").is_ok_and(|only| only == "welcome") {
            return window.hide();
        }
        self.logitech(&window)?;
        // Only the pages, to look at a change of their drawing.
        if std::env::var("RIGSAPP_SNAPSHOTS").is_ok_and(|what| what == "pages") {
            return window.hide();
        }
        self.partial(&window)?;
        self.last_checks(&window)
    }
}
/// A drawing that the window cannot turn into a picture would leave its device invisible.
fn every_drawing_becomes_a_picture(window: &AppWindow) {
    let drawings = window.global::<crate::Drawings>();
    let light = slint::Color::from_rgb_u8(255, 255, 255);
    for model in crate::drawings::all() {
        let picture = drawings.invoke_picture(model.id.into(), 48, light);
        let pixels = picture.to_rgba8_premultiplied().expect(model.id);
        assert_eq!(pixels.width(), 48, "{}", model.id);
        let seen = pixels.as_slice().iter().filter(|pixel| pixel.a > 0).count();
        assert!(seen * 20 > pixels.as_slice().len(), "{} is nearly empty", model.id);
    }
}
#[test]
fn all_pages_render_with_demo_inputs() {
    let (tx, rx) = mpsc::channel();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    platform::set_platform(Box::new(Demo {
        window,
        other: Default::default(),
        tx,
        rx,
    }))
    .unwrap();
    // In French, or in English: RIGSAPP_LANG=en.
    let english = std::env::var("RIGSAPP_LANG").is_ok_and(|language| language == "en");
    rigsapp_core::language::speak(if english {
        rigsapp_core::language::Language::English
    } else {
        rigsapp_core::language::Language::French
    });
    super::run(true, false, Instant::now()).unwrap();
    CONTROLLER.with_borrow_mut(|controller| *controller = None);
}
