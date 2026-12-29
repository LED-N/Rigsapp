//! The mouse's writes on a simulated G502 HERO (`rigsapp_hid::fake::SimulatedMouse`), with
//! backups in a folder of the test's own and a write lock of the test's own.

use std::fs;
use std::time::Duration;

use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::macros::{Macro, Step};
use rigsapp_hid::fake::{G502_BACKUP, SimulatedMouse};
use rigsapp_hid::logitech_hidpp20::Hidpp20Device;
use rigsapp_hid::logitech_hidpp20::onboard::{
    ButtonBinding, LedEffect, MouseButtons, OnboardBackup, Profile, Rgb, Sector, SleepDelays, SpecialAction,
};

use super::*;
use crate::Error;
use crate::onboard::{self, EnableOutcome, OnboardState};
use crate::safeguards::{BackupPolicy, Safeguards};
use crate::test_support::{TempDir, lock_name, no_vendor_app, safeguards};

const ACTIVE: u8 = 2;
const DISABLED: u8 = 3;

fn g_hub_runs(_: u16) -> Result<Option<&'static str>, Error> {
    Ok(Some("G HUB"))
}

fn g502_spec() -> DeviceSpec {
    DeviceDb::builtin().unwrap().find_id("g502").unwrap().clone()
}

fn mouse() -> Hidpp20Device<SimulatedMouse> {
    Hidpp20Device::new(SimulatedMouse::g502(), 0xFF)
}

fn simulated(hidpp: &mut Hidpp20Device<SimulatedMouse>) -> &mut SimulatedMouse {
    hidpp.transport_mut()
}

fn profile(hidpp: &mut Hidpp20Device<SimulatedMouse>, number: u8) -> Profile {
    Profile::parse(2, simulated(hidpp).sector(Sector::writable(number)).to_vec()).unwrap()
}

/// A DPI the slot does not have yet.
fn other_dpi(profile: &Profile, slot: usize) -> u16 {
    if profile.dpi_slots()[slot] == Some(800) {
        1200
    } else {
        800
    }
}

/// The wireless G502 X, through its receiver: another profile format, sectors of 255 bytes, no
/// lighting.
#[test]
fn a_g502x_is_read_and_written_through_its_receiver() {
    let dir = TempDir::new("mouse-g502x");
    let spec = DeviceDb::builtin().unwrap().find_id("g502x").unwrap().clone();
    let mut hidpp = Hidpp20Device::new(SimulatedMouse::g502x(), 1);
    let mut safeguards = safeguards(&dir.0, "mouse-g502x");

    let state = MouseState::read(&mut hidpp, &spec).unwrap();
    assert_eq!((state.onboard.active, state.profiles.len()), (Some(ACTIVE), 5));
    assert!(state.limits.lighting.is_empty());
    let before = state.profile(ACTIVE).unwrap().clone();
    let dpi = other_dpi(&before, 0);
    let written = write_profile(
        &mut hidpp,
        &spec,
        &mut safeguards,
        ACTIVE,
        &[
            Edit::Dpi { slot: 0, dpi },
            Edit::Button {
                slot: 3,
                layer: Layer::Normal,
                binding: ButtonBinding::Mouse(MouseButtons::MIDDLE),
            },
        ],
    )
    .unwrap()
    .expect("written");
    assert!(written.backup.fresh);
    assert_eq!(simulated(&mut hidpp).sectors_written(), [Sector::writable(ACTIVE)]);

    let after = MouseState::read(&mut hidpp, &spec).unwrap();
    let after = after.profile(ACTIVE).unwrap();
    assert!(after.crc_ok());
    assert_eq!(after.bytes().len(), 255);
    assert_eq!(after.dpi_slots()[0], Some(dpi));
    assert_eq!(after.binding(3), Some(ButtonBinding::Mouse(MouseButtons::MIDDLE)));
    // The rest is untouched, the bytes of this format Rigsapp does not know included.
    let changed = |index: &usize| before.bytes()[*index] != after.bytes()[*index];
    assert!(
        (0..253)
            .filter(changed)
            .all(|index| (3..5).contains(&index) || (44..48).contains(&index))
    );

    // Its backup brings the memory back.
    let text = fs::read_to_string(&written.backup.path).unwrap();
    let backup = OnboardBackup::from_text(&text).unwrap();
    assert_eq!(
        backup.identity.product_id, 0xC098,
        "the mouse's own, not the receiver's"
    );
    let plan = plan_restore(&mut hidpp, &spec, &backup).unwrap();
    restore(&mut hidpp, &spec, &mut safeguards, &plan).unwrap();
    assert_eq!(
        hidpp.read_sector(Sector::writable(ACTIVE), 255).unwrap(),
        before.bytes()
    );
}

/// A PRO X2 SUPERSTRIKE, by its cable: a rate for each connection, a DPI for each direction,
/// buttons that measure how far they are pressed.
#[test]
fn a_superstrike_has_settings_of_its_own() {
    let dir = TempDir::new("mouse-superstrike");
    let spec = DeviceDb::builtin().unwrap().find_id("superstrike2").unwrap().clone();
    let mut hidpp = Hidpp20Device::new(SimulatedMouse::superstrike(), 0xFF);
    let mut safeguards = safeguards(&dir.0, "mouse-superstrike");

    let state = MouseState::read(&mut hidpp, &spec).unwrap();
    let before = state.profile(ACTIVE).unwrap().clone();
    let shown: Vec<_> = profile_settings(&before, &state.limits)
        .into_iter()
        .map(|setting| (setting.id, setting.value.number().unwrap()))
        .collect();
    let expected = [
        ("left-click-point", 5),
        ("left-rapid-trigger", 2),
        ("left-haptics", 3),
        ("right-click-point", 5),
        ("right-rapid-trigger", 0),
        ("right-haptics", 3),
        ("wireless-rate", 8000),
        ("wired-rate", 1000),
        ("lift-off", 2),
        ("dpi-vertical-1", 800),
        ("dpi-vertical-2", 1200),
        ("dpi-vertical-3", 1600),
        ("bunny-hop", 0),
    ];
    assert_eq!(shown, expected.map(|(id, value)| (id.to_owned(), value)));

    let changes = [
        ("left-click-point", 1),
        ("right-rapid-trigger", 4),
        ("wireless-rate", 4000),
        ("lift-off", 1),
        ("dpi-vertical-1", 1010),
        ("bunny-hop", 304),
    ];
    let edits: Vec<Edit> = changes
        .iter()
        .map(|(id, value)| setting_edit(&state.limits, id, *value).unwrap())
        .collect();
    let written = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &edits).unwrap();
    let written = written.expect("written");
    let after = |id: &str| {
        let settings = profile_settings(&written.after, &state.limits);
        settings.iter().find(|known| known.id == id).unwrap().value.number()
    };
    assert_eq!(
        changes.map(|(id, _)| after(id)),
        [Some(1), Some(4), Some(4000), Some(1), Some(1000), Some(300)]
    );
    assert_eq!(after("right-click-point"), Some(5), "the rest is as it was");

    // Shown before being written, as a slider moves: the slot in use, both directions.
    let mouse = simulated(&mut hidpp);
    (mouse.dpi_index, mouse.sensor_dpi, mouse.sensor_dpi_y, mouse.lift_off) = (0, 800, 800, 2);
    let live = show_live(&mut hidpp, &spec, ACTIVE, &before, &written.after, &[]).unwrap();
    let mouse = simulated(&mut hidpp);
    assert_eq!((mouse.sensor_dpi, mouse.sensor_dpi_y, mouse.lift_off), (800, 1000, 1));
    let Live::Active(live) = live else {
        panic!("the active profile")
    };
    assert!(live.contains(&LiveChange::ReportRateHz(Some(1000))), "{live:?}");

    for (id, value) in [
        ("wired-rate", 8000),
        ("left-click-point", 11),
        ("left-haptics", 6),
        ("lift-off", 1),
    ] {
        let edit = setting_edit(&state.limits, id, value).unwrap();
        let refused = edit.apply(&mut before.clone(), &state.limits).is_err();
        assert_eq!(refused, id != "lift-off", "{id}");
    }
    assert!(setting_edit(&state.limits, "wheel-mode", 1).is_err());
}

#[test]
fn an_untried_mouse_has_the_order_of_its_factory_profile() {
    let mut spec = DeviceDb::builtin().unwrap().find_id("gpx").unwrap().clone();
    let mut factory = Profile::parse(8, rigsapp_hid::fake::superstrike_profile()).unwrap();
    for (slot, does) in [MouseButtons::LEFT, MouseButtons::RIGHT, MouseButtons::MIDDLE]
        .into_iter()
        .chain([MouseButtons::FORWARD, MouseButtons::BACK])
        .enumerate()
    {
        factory.set_binding(slot, ButtonBinding::Mouse(does)).unwrap();
    }
    order_buttons(&mut spec, &factory);
    let order: Vec<_> = (0..5).map(|index| spec.button_at(index).unwrap().id.as_str()).collect();
    assert_eq!(order, ["left", "right", "middle", "g5", "g4"]);
}

#[test]
fn writes_a_change_after_a_backup() {
    let dir = TempDir::new("mouse-write");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let dpi = other_dpi(&profile(&mut hidpp, ACTIVE), 0);
    let mut safeguards = safeguards(&dir.0, "mouse-write");

    let written = write_profile(
        &mut hidpp,
        &spec,
        &mut safeguards,
        ACTIVE,
        &[Edit::Dpi { slot: 0, dpi }],
    )
    .unwrap()
    .expect("a change");
    assert_eq!(written.number, ACTIVE);
    assert_eq!(written.sector, Sector::writable(ACTIVE));
    assert!(written.read_back && written.backup.fresh);
    assert_eq!(written.after.dpi_slots()[0], Some(dpi));
    // The DPI of slot 0 (bytes 3-4) and the CRC.
    assert_eq!(written.changes(), "4 bytes changed (3-4, 254-255)");
    assert_eq!(profile(&mut hidpp, ACTIVE), written.after);
    assert_eq!(simulated(&mut hidpp).sectors_written(), [Sector::writable(ACTIVE)]);

    // The backup holds the memory as it was before the write.
    assert_eq!(dir.files().as_slice(), std::slice::from_ref(&written.backup.path));
    let saved = OnboardBackup::from_text(&fs::read_to_string(&written.backup.path).unwrap()).unwrap();
    assert_eq!(saved.memory, OnboardBackup::from_text(G502_BACKUP).unwrap().memory);
    assert_eq!(saved.identity.unit_id.as_deref(), Some("12345678"));
}

#[test]
fn writes_nothing_when_the_profile_has_the_change() {
    let dir = TempDir::new("mouse-same");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let current = profile(&mut hidpp, ACTIVE);
    let dpi = current.dpi_slots()[0].unwrap();
    let edits = [
        Edit::Dpi { slot: 0, dpi },
        Edit::ReportInterval(current.report_interval_ms()),
    ];
    let mut safeguards = safeguards(&dir.0, "mouse-same");
    assert_eq!(
        write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &edits).unwrap(),
        None
    );
    assert!(simulated(&mut hidpp).sectors_written().is_empty());
    assert!(dir.files().is_empty(), "no backup without a write");
}

#[test]
fn refuses_while_the_vendor_app_runs() {
    let dir = TempDir::new("mouse-vendor");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = Safeguards::new(dir.0.clone(), g_hub_runs, lock_name("mouse-vendor"));
    let error = write_profile(
        &mut hidpp,
        &spec,
        &mut safeguards,
        ACTIVE,
        &[Edit::Dpi { slot: 0, dpi: 400 }],
    )
    .unwrap_err();
    assert!(error.to_string().starts_with("G HUB is running"), "{error}");
    assert!(simulated(&mut hidpp).requests.is_empty(), "the mouse is not even read");
    assert!(dir.files().is_empty());
}

#[test]
fn refuses_what_the_mouse_does_not_accept() {
    let dir = TempDir::new("mouse-refused");
    let spec = g502_spec();
    let mut hidpp = mouse();
    // A G502 whose DPI indicator (zone 0, LED slot 1) only lists off and fixed.
    simulated(&mut hidpp).zones[0].effect_ids = vec![0x00, 0x01];
    let mut safeguards = safeguards(&dir.0, "mouse-refused");
    let good = Edit::Dpi { slot: 0, dpi: 400 };
    let refused = [
        // Outside 100-25600 DPI, or not a multiple of 50.
        Edit::Dpi { slot: 0, dpi: 30000 },
        Edit::Dpi { slot: 0, dpi: 425 },
        Edit::DpiSlots(vec![400, 0]),
        // 1, 2, 4 and 8 ms only.
        Edit::ReportInterval(3),
        // An effect the DPI indicator does not list.
        Edit::Lighting {
            slot: 1,
            effect: LedEffect::Cycle {
                period_ms: 8000,
                brightness: rigsapp_hid::logitech_hidpp20::onboard::Brightness::FULL,
            },
        },
        Edit::Lighting {
            slot: 2,
            effect: LedEffect::Off,
        },
        Edit::Lighting {
            slot: 0,
            effect: LedEffect::Unknown([0x7F; 11]),
        },
        // The mouse has 11 buttons.
        Edit::Button {
            slot: 11,
            layer: Layer::Normal,
            binding: ButtonBinding::Disabled,
        },
        // The only left click.
        Edit::Button {
            slot: 0,
            layer: Layer::Normal,
            binding: ButtonBinding::Disabled,
        },
        Edit::DefaultDpiSlot(7),
    ];
    for edit in refused {
        // With a good edit first: one refused edit refuses them all.
        let result = write_profile(
            &mut hidpp,
            &spec,
            &mut safeguards,
            ACTIVE,
            &[good.clone(), edit.clone()],
        );
        assert!(result.is_err(), "{edit:?} should be refused");
    }
    assert!(simulated(&mut hidpp).sectors_written().is_empty());
    assert!(dir.files().is_empty());
}

#[test]
fn makes_every_kind_of_edit() {
    let dir = TempDir::new("mouse-edits");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-edits");
    let red = LedEffect::Fixed {
        color: Rgb::new(0xFF, 0, 0),
    };
    let edits = [
        Edit::DpiSlots(vec![400, 800, 1600]),
        Edit::DefaultDpiSlot(1),
        Edit::ShiftDpiSlot(0),
        Edit::ReportInterval(2),
        Edit::Lighting { slot: 0, effect: red },
        Edit::Button {
            slot: 3,
            layer: Layer::Normal,
            binding: ButtonBinding::Special(SpecialAction::DpiShift),
        },
        Edit::Button {
            slot: 4,
            layer: Layer::GShift,
            binding: ButtonBinding::Mouse(MouseButtons::MIDDLE),
        },
    ];
    let written = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &edits)
        .unwrap()
        .unwrap();
    let after = profile(&mut hidpp, ACTIVE);
    assert_eq!(after, written.after);
    assert_eq!(after.dpi_slots(), [Some(400), Some(800), Some(1600), None, None]);
    assert_eq!((after.default_dpi_slot(), after.shift_dpi_slot()), (1, 0));
    assert_eq!(after.report_interval_ms(), 2);
    assert_eq!(after.led(0), Some(red));
    assert_eq!(after.binding(3), Some(ButtonBinding::Special(SpecialAction::DpiShift)));
    assert_eq!(after.shift_binding(4), Some(ButtonBinding::Mouse(MouseButtons::MIDDLE)));
    assert!(after.crc_ok());
    // One sector write for all the edits.
    assert_eq!(simulated(&mut hidpp).sectors_written().len(), 1);
}

#[test]
fn tells_what_the_mouse_uses_after_a_write() {
    let dir = TempDir::new("mouse-live");
    let spec = g502_spec();
    let mut safeguards = safeguards(&dir.0, "mouse-live");
    let red = LedEffect::Fixed {
        color: Rgb::new(0xFF, 0, 0),
    };
    let edits = [
        Edit::Lighting { slot: 0, effect: red },
        Edit::ReportInterval(2),
        Edit::Button {
            slot: 3,
            layer: Layer::Normal,
            binding: ButtonBinding::Disabled,
        },
    ];

    // The G502 HERO loads the active profile again after a write: all is in use already.
    let mut hidpp = mouse();
    let written = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &edits)
        .unwrap()
        .unwrap();
    let live = apply_live(&mut hidpp, &spec, ACTIVE, &written.before, &written.after).unwrap();
    assert_eq!(
        live,
        Live::Active(vec![
            LiveChange::Lighting {
                zone: "logo".to_owned(),
                applied: false
            },
            LiveChange::ReportRate {
                interval: 2,
                in_use: true
            },
            LiveChange::Buttons,
        ])
    );

    // A mouse that does not: Rigsapp shows the lighting; the rate waits for a replug.
    let mut hidpp = mouse();
    simulated(&mut hidpp).reloads_after_write = false;
    let written = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &edits)
        .unwrap()
        .unwrap();
    let live = apply_live(&mut hidpp, &spec, ACTIVE, &written.before, &written.after).unwrap();
    assert_eq!(
        live,
        Live::Active(vec![
            LiveChange::Lighting {
                zone: "logo".to_owned(),
                applied: true
            },
            LiveChange::ReportRate {
                interval: 2,
                in_use: false
            },
            LiveChange::Buttons,
        ])
    );
    assert_eq!(hidpp.led_zone_effect(1).unwrap(), red);
}

#[test]
fn shows_a_dpi_change_of_the_slot_in_use() {
    let dir = TempDir::new("mouse-live-dpi");
    let spec = g502_spec();
    let mut safeguards = safeguards(&dir.0, "mouse-live-dpi");
    let mut hidpp = mouse();
    simulated(&mut hidpp).reloads_after_write = false;
    let slot = usize::from(simulated(&mut hidpp).dpi_index);
    let dpi = other_dpi(&profile(&mut hidpp, ACTIVE), slot);
    let written = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[Edit::Dpi { slot, dpi }])
        .unwrap()
        .unwrap();
    let live = apply_live(&mut hidpp, &spec, ACTIVE, &written.before, &written.after).unwrap();
    assert_eq!(
        live,
        Live::Active(vec![LiveChange::Dpi {
            slot,
            dpi,
            applied: true
        }])
    );
    assert_eq!(simulated(&mut hidpp).sensor_dpi, dpi);
}

#[test]
fn removing_a_dpi_slot_keeps_the_values_in_use() {
    let spec = g502_spec();
    let mut hidpp = mouse();
    let limits = Limits::read(&mut hidpp, &spec).unwrap();
    let before = profile(&mut hidpp, ACTIVE); // 4 slots, default slot index 2, shift slot index 0
    let values: Vec<u16> = before.dpi_slots().iter().flatten().copied().collect();

    // The changes that remove slot 1: made twice, they give the same profile.
    let edits = Edit::removing_dpi_slot(&before, &limits, 1).unwrap();
    let mut after = before.clone();
    for edit in edits.iter().chain(&edits) {
        edit.apply(&mut after, &limits).unwrap();
    }
    assert_eq!(
        after.dpi_slots()[..3],
        [Some(values[0]), Some(values[2]), Some(values[3])]
    );
    assert_eq!((after.default_dpi_slot(), after.shift_dpi_slot()), (1, 0));
    assert!(Edit::removing_dpi_slot(&before, &limits, 4).is_err(), "an unused slot");

    // The mouse is on slot 2: shown before it is written, it stays on that slot's DPI (one
    // slot lower, where the mouse first loads the DPI its memory still has there).
    simulated(&mut hidpp).dpi_index = 2;
    simulated(&mut hidpp).sensor_dpi = values[2];
    let live = show_live(&mut hidpp, &spec, ACTIVE, &before, &after, &[1]).unwrap();
    assert_eq!(
        live,
        Live::Active(vec![LiveChange::Dpi {
            slot: 1,
            dpi: values[2],
            applied: true
        }])
    );
    assert_eq!(
        (simulated(&mut hidpp).dpi_index, simulated(&mut hidpp).sensor_dpi),
        (1, values[2])
    );

    // The slot in use itself is removed: the next value takes its place.
    let edits = Edit::removing_dpi_slot(&after, &limits, 1).unwrap();
    let mut last = after.clone();
    for edit in &edits {
        edit.apply(&mut last, &limits).unwrap();
    }
    show_live(&mut hidpp, &spec, ACTIVE, &after, &last, &[1]).unwrap();
    assert_eq!(
        (simulated(&mut hidpp).dpi_index, simulated(&mut hidpp).sensor_dpi),
        (1, values[3])
    );
}

#[test]
fn shows_again_what_a_tried_change_replaced() {
    let spec = g502_spec();
    let mut hidpp = mouse();
    let stored = profile(&mut hidpp, ACTIVE);
    let slot = usize::from(simulated(&mut hidpp).dpi_index);
    let limits = Limits::read(&mut hidpp, &spec).unwrap();
    let mut tried = stored.clone();
    Edit::Dpi {
        slot,
        dpi: other_dpi(&stored, slot),
    }
    .apply(&mut tried, &limits)
    .unwrap();
    Edit::Lighting {
        slot: 0,
        effect: LedEffect::Fixed {
            color: Rgb::new(0xFF, 0, 0),
        },
    }
    .apply(&mut tried, &limits)
    .unwrap();

    show_live(&mut hidpp, &spec, ACTIVE, &stored, &tried, &[]).unwrap();
    assert_eq!(simulated(&mut hidpp).sensor_dpi, tried.dpi_slots()[slot].unwrap());
    // Back to the profile, from what the mouse was made to show: both come back.
    let back = show_live(&mut hidpp, &spec, ACTIVE, &tried, &stored, &[]).unwrap();
    let Live::Active(changes) = back else {
        panic!("the profile is the active one")
    };
    assert_eq!(changes.len(), 2);
    assert_eq!(simulated(&mut hidpp).sensor_dpi, stored.dpi_slots()[slot].unwrap());
    assert_eq!(hidpp.led_zone_effect(1).ok(), stored.led(0));
}

#[test]
fn refuses_a_backup_that_disables_the_profile_in_use() {
    let dir = TempDir::new("mouse-restore-active");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-restore-active");
    let original = OnboardBackup::from_text(G502_BACKUP).unwrap();
    onboard::set_profile_enabled(&mut hidpp, &spec, &mut safeguards, DISABLED, true).unwrap();
    onboard::switch_to(&mut hidpp, DISABLED).unwrap();

    let error = plan_restore(&mut hidpp, &spec, &original).unwrap_err().to_string();
    assert!(error.contains("disables profile 3"), "{error}");
    // Back on a profile the backup keeps enabled: it can be put back.
    onboard::switch_to(&mut hidpp, ACTIVE).unwrap();
    assert!(plan_restore(&mut hidpp, &spec, &original).is_ok());
}

#[test]
fn a_profile_not_active_waits() {
    let dir = TempDir::new("mouse-inactive");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-inactive");
    let written = write_profile(&mut hidpp, &spec, &mut safeguards, DISABLED, &[Edit::ReportInterval(8)])
        .unwrap()
        .unwrap();
    assert_eq!(
        apply_live(&mut hidpp, &spec, DISABLED, &written.before, &written.after).unwrap(),
        Live::NotActive
    );
    assert_eq!(simulated(&mut hidpp).sectors_written(), [Sector::writable(DISABLED)]);
}

#[test]
fn the_service_keeps_one_backup_per_unit() {
    let dir = TempDir::new("mouse-once");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-once").with_policy(BackupPolicy::OncePerUnit);
    let first = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[Edit::ReportInterval(2)])
        .unwrap()
        .unwrap();
    let second = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[Edit::ReportInterval(4)])
        .unwrap()
        .unwrap();
    assert!(first.backup.fresh && !second.backup.fresh);
    assert_eq!(first.backup.path, second.backup.path);
    assert_eq!(dir.files().len(), 1);

    // The CLI takes one before each write.
    let mut safeguards = self::safeguards(&dir.0, "mouse-once");
    write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[Edit::ReportInterval(8)])
        .unwrap()
        .unwrap();
    assert_eq!(dir.files().len(), 2);
}

#[cfg(windows)]
#[test]
fn waits_for_another_program_s_write() {
    use std::sync::mpsc;

    let dir = TempDir::new("mouse-lock");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let name = lock_name("mouse-lock");
    let (taken, wait_taken) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let holder = {
        let name = name.clone();
        std::thread::spawn(move || {
            let lock = rigsapp_core::single_instance::wait(&name, Duration::from_secs(1)).unwrap();
            taken.send(()).unwrap();
            let _ = wait_release.recv();
            drop(lock);
        })
    };
    wait_taken.recv().unwrap();
    let mut safeguards = Safeguards::new(dir.0.clone(), no_vendor_app, name).with_lock_wait(Duration::from_millis(30));
    let error = write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[Edit::ReportInterval(2)]).unwrap_err();
    assert!(error.to_string().starts_with("another Rigsapp program"), "{error}");
    assert!(simulated(&mut hidpp).sectors_written().is_empty());

    release.send(()).unwrap();
    holder.join().unwrap();
    assert!(
        write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[Edit::ReportInterval(2)])
            .unwrap()
            .is_some()
    );
}

#[test]
fn enables_and_disables_a_profile() {
    let dir = TempDir::new("mouse-enable");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-enable");
    assert!(matches!(
        onboard::set_profile_enabled(&mut hidpp, &spec, &mut safeguards, DISABLED, true).unwrap(),
        EnableOutcome::Written { .. }
    ));
    assert!(OnboardState::read(&mut hidpp).unwrap().is_enabled(DISABLED));
    assert_eq!(
        onboard::set_profile_enabled(&mut hidpp, &spec, &mut safeguards, DISABLED, true).unwrap(),
        EnableOutcome::Unchanged
    );
    // Not the active one.
    assert!(onboard::set_profile_enabled(&mut hidpp, &spec, &mut safeguards, ACTIVE, false).is_err());
    onboard::set_profile_enabled(&mut hidpp, &spec, &mut safeguards, DISABLED, false).unwrap();
    assert!(!OnboardState::read(&mut hidpp).unwrap().is_enabled(DISABLED));
    assert_eq!(
        simulated(&mut hidpp).sectors_written(),
        [Sector::DIRECTORY, Sector::DIRECTORY]
    );
    assert_eq!(dir.files().len(), 2, "a backup before each write");
}

#[test]
fn puts_a_backup_back_with_the_directory_last() {
    let dir = TempDir::new("mouse-restore");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-restore");
    let original = OnboardBackup::from_text(G502_BACKUP).unwrap();
    onboard::set_profile_enabled(&mut hidpp, &spec, &mut safeguards, DISABLED, true).unwrap();
    write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[Edit::ReportInterval(8)])
        .unwrap()
        .unwrap();
    simulated(&mut hidpp).clear_requests();

    let plan = plan_restore(&mut hidpp, &spec, &original).unwrap();
    assert!(!plan.other_unit);
    assert!(plan.skipped.is_empty());
    let sectors: Vec<Sector> = plan.changes.iter().map(|change| change.sector).collect();
    assert_eq!(sectors, [Sector::writable(ACTIVE), Sector::DIRECTORY]);
    assert!(
        simulated(&mut hidpp).sectors_written().is_empty(),
        "planning writes nothing"
    );

    let restored = restore(&mut hidpp, &spec, &mut safeguards, &plan).unwrap();
    assert_eq!(restored.written, sectors);
    assert_eq!(simulated(&mut hidpp).sectors_written(), sectors);
    let (number, before, after) = restored.active.unwrap();
    assert_eq!((number, before.report_interval_ms()), (ACTIVE, 8));
    assert_eq!(
        after.report_interval_ms(),
        profile(&mut hidpp, ACTIVE).report_interval_ms()
    );
    assert_eq!(simulated(&mut hidpp).memory, original.memory, "identical byte for byte");
    assert!(restored.backup.fresh);
    assert_eq!(dir.files().len(), 3);
}

#[test]
fn refuses_a_backup_of_another_model() {
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut other = OnboardBackup::from_text(G502_BACKUP).unwrap();
    other.identity.product_id = 0xC08D;
    assert!(plan_restore(&mut hidpp, &spec, &other).is_err());
    let mut unit = OnboardBackup::from_text(G502_BACKUP).unwrap();
    unit.identity.unit_id = Some("CAFEBABE".to_owned());
    assert!(plan_restore(&mut hidpp, &spec, &unit).unwrap().other_unit);
}

#[test]
fn changes_in_ram_only() {
    let mut hidpp = mouse();
    assert_eq!(set_live_dpi(&mut hidpp, 800).unwrap(), 800);
    assert!(set_live_dpi(&mut hidpp, 425).is_err());
    let error = set_live_report_interval(&mut hidpp, 2).unwrap_err();
    assert!(error.to_string().contains("onboard mode"), "{error}");

    let used: Vec<usize> = (0..5)
        .filter(|&slot| profile(&mut hidpp, ACTIVE).dpi_slots()[slot].is_some())
        .collect();
    let slot = used[0];
    let selected = select_dpi_slot(&mut hidpp, slot).unwrap();
    assert_eq!((selected.profile, selected.slot), (ACTIVE, slot));
    assert_eq!(Some(selected.dpi), profile(&mut hidpp, ACTIVE).dpi_slots()[slot]);
    if let Some(unused) = (0..5).find(|slot| !used.contains(slot)) {
        assert!(select_dpi_slot(&mut hidpp, unused).is_err());
    }

    let logo = spec_zone("logo");
    let shown = set_live_lighting(&mut hidpp, &[logo], &LedEffect::Off).unwrap();
    assert_eq!(shown, [Some(LedEffect::Off)]);
    assert!(simulated(&mut hidpp).sectors_written().is_empty());
}

fn spec_zone(id: &str) -> rigsapp_core::device_db::LedZoneSpec {
    g502_spec().led(id).unwrap().clone()
}

#[test]
fn describes_changed_bytes() {
    let before = [0u8; 8];
    let mut after = before;
    after[1] = 1;
    after[2] = 1;
    after[6] = 1;
    assert_eq!(describe_changes(&before, &after), "3 bytes changed (1-2, 6)");
    after = before;
    after[7] = 9;
    assert_eq!(describe_changes(&before, &after), "1 byte changed (7)");
}

#[test]
fn reads_what_the_mouse_page_shows() {
    let spec = g502_spec();
    let mut hidpp = mouse();
    let state = MouseState::read(&mut hidpp, &spec).unwrap();
    assert!(state.onboard_mode);
    assert_eq!(state.onboard.active, Some(ACTIVE));
    assert_eq!(state.profiles.len(), 5);
    assert_eq!(state.profile(ACTIVE), Some(&profile(&mut hidpp, ACTIVE)));
    assert_eq!(state.profile(6), None);

    assert_eq!((state.dpi_slot, state.dpi), (Some(2), Some(1600)));
    assert_eq!(state.limits.description.button_count, 11);

    select_dpi_slot(&mut hidpp, 1).unwrap();
    let mut live = state.clone();
    live.read_live(&mut hidpp).unwrap();
    assert_eq!(live.dpi_slot, Some(1));
    assert_eq!(live.dpi, live.profile(ACTIVE).unwrap().dpi_slots()[1]);
    assert_eq!(live.profiles, state.profiles, "only what the mouse uses is read again");
}

#[test]
fn reads_the_factory_profiles_from_the_rom() {
    let mut hidpp = mouse();
    let description = hidpp.onboard_description().unwrap();
    let factory = factory_profiles(&mut hidpp, &description, 5);
    assert_eq!(factory.len(), 5);
    for (index, profile) in factory.iter().enumerate() {
        let profile = profile.as_ref().expect("a valid ROM profile");
        let page = u8::try_from(index + 1).unwrap();
        assert_eq!(profile.bytes(), simulated(&mut hidpp).sector(Sector::rom(page)));
    }
    assert_eq!(
        factory[0].as_ref().unwrap().binding(0),
        Some(ButtonBinding::Mouse(MouseButtons::LEFT))
    );
    // Nothing was written to read them.
    assert!(simulated(&mut hidpp).sectors_written().is_empty());
}

#[test]
fn puts_a_profile_back_as_it_was() {
    let dir = TempDir::new("mouse-undo");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-undo");
    let original = profile(&mut hidpp, ACTIVE);
    let dpi = other_dpi(&original, 0);
    write_profile(
        &mut hidpp,
        &spec,
        &mut safeguards,
        ACTIVE,
        &[Edit::Dpi { slot: 0, dpi }],
    )
    .unwrap()
    .expect("a change");

    // From `base`, with an edit made on top of it.
    let edits = [Edit::ReportInterval(2)];
    let written = write_profile_from(&mut hidpp, &spec, &mut safeguards, ACTIVE, Some(&original), &edits)
        .unwrap()
        .expect("a change");
    assert_eq!(written.after.dpi_slots(), original.dpi_slots());
    assert_eq!(written.after.report_interval_ms(), 2);
    assert_eq!(profile(&mut hidpp, ACTIVE), written.after);

    // Back to the original: then nothing more to write.
    write_profile_from(&mut hidpp, &spec, &mut safeguards, ACTIVE, Some(&original), &[])
        .unwrap()
        .expect("a change");
    assert_eq!(profile(&mut hidpp, ACTIVE), original);
    assert_eq!(
        write_profile_from(&mut hidpp, &spec, &mut safeguards, ACTIVE, Some(&original), &[]).unwrap(),
        None
    );

    // A base that is not a valid profile is refused before anything is written.
    let mut damaged = original.bytes().to_vec();
    damaged[10] ^= 0xFF;
    let damaged = Profile::parse(original.format(), damaged).unwrap();
    let before = simulated(&mut hidpp).sectors_written().len();
    assert!(write_profile_from(&mut hidpp, &spec, &mut safeguards, ACTIVE, Some(&damaged), &[]).is_err());
    assert_eq!(simulated(&mut hidpp).sectors_written().len(), before);
}

fn combo(name: &str, key: u8) -> Macro {
    Macro {
        name: name.to_owned(),
        steps: vec![
            Step::Key {
                usage: 0xE0,
                down: true,
            },
            Step::Key { usage: key, down: true },
            Step::Wait { ms: 30 },
            Step::Key {
                usage: key,
                down: false,
            },
            Step::Key {
                usage: 0xE0,
                down: false,
            },
        ],
        ..Macro::default()
    }
}

/// Both sector sizes: 256 bytes (the wired G502), 255 (the wireless one).
#[test]
fn a_macro_goes_in_the_mouse_and_leaves_the_others_alone() {
    for (id, simulated_mouse, index) in [
        ("g502", SimulatedMouse::g502(), 0xFF),
        ("g502x", SimulatedMouse::g502x(), 1),
    ] {
        let dir = TempDir::new(&format!("mouse-macro-{id}"));
        let spec = DeviceDb::builtin().unwrap().find_id(id).unwrap().clone();
        let mut hidpp = Hidpp20Device::new(simulated_mouse, index);
        let mut safeguards = safeguards(&dir.0, &format!("mouse-macro-{id}"));
        assert!(MouseState::read(&mut hidpp, &spec).unwrap().macros.is_empty());

        let button = |slot, layer| Button {
            profile: ACTIVE,
            slot,
            layer,
        };
        let copy = combo("Copy", 0x06);
        let written = assign_macro(&mut hidpp, &spec, &mut safeguards, button(3, Layer::Normal), &copy, &[])
            .unwrap()
            .expect("written");
        // The macro first: the profile never leads to a page not written yet.
        let page = Sector::writable(6);
        assert_eq!(
            simulated(&mut hidpp).sectors_written(),
            [page, Sector::writable(ACTIVE)]
        );
        assert!(written.backup.fresh);
        let place = ButtonBinding::Macro {
            sector: page,
            offset: 0,
        };
        assert_eq!(written.after.binding(3), Some(place));
        let state = MouseState::read(&mut hidpp, &spec).unwrap();
        assert!(state.macros[0].content.as_ref().unwrap().plays_like(&copy));

        // The same on another button: nothing more in the macro pages.
        let same = assign_macro(&mut hidpp, &spec, &mut safeguards, button(4, Layer::GShift), &copy, &[]).unwrap();
        assert_eq!(same.unwrap().after.shift_binding(4), Some(place));
        assert_eq!(simulated(&mut hidpp).sectors_written().len(), 3);
        let again = assign_macro(&mut hidpp, &spec, &mut safeguards, button(3, Layer::Normal), &copy, &[]);
        assert_eq!(again.unwrap(), None);

        // Another macro on the first button: "Copy" stays, a button plays it.
        let paste = combo("Paste", 0x19);
        assign_macro(
            &mut hidpp,
            &spec,
            &mut safeguards,
            button(3, Layer::Normal),
            &paste,
            &[],
        )
        .unwrap()
        .expect("written");
        let state = MouseState::read(&mut hidpp, &spec).unwrap();
        let contents: Vec<Macro> = state.macros.into_iter().map(|one| one.content.unwrap()).collect();
        assert!(contents.iter().any(|one| one.plays_like(&copy)));
        assert!(contents.iter().any(|one| one.plays_like(&paste)));

        // The profile as it was: its backup, or "undo my changes".
        let undone = write_profile_from(&mut hidpp, &spec, &mut safeguards, ACTIVE, Some(&written.before), &[]);
        assert_eq!(undone.unwrap().unwrap().after, written.before);
        assert!(MouseState::read(&mut hidpp, &spec).unwrap().macros.is_empty());
    }
}

#[test]
fn a_macro_kept_for_undo_is_not_written_over() {
    let dir = TempDir::new("mouse-macro-undo");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-macro-undo");
    let button = Button {
        profile: ACTIVE,
        slot: 3,
        layer: Layer::Normal,
    };
    // Fills every page but little: ten pages, a macro of about 230 bytes each time.
    let long = |ms| Macro {
        name: "Long".to_owned(),
        steps: vec![Step::Wait { ms }; 80],
        ..Macro::default()
    };
    let first = assign_macro(&mut hidpp, &spec, &mut safeguards, button, &long(1), &[])
        .unwrap()
        .unwrap();
    let mark = first.after.clone();
    for ms in 2..20 {
        assign_macro(
            &mut hidpp,
            &spec,
            &mut safeguards,
            button,
            &long(ms),
            std::slice::from_ref(&mark),
        )
        .unwrap()
        .unwrap();
    }
    write_profile_from(&mut hidpp, &spec, &mut safeguards, ACTIVE, Some(&mark), &[]).unwrap();
    let state = MouseState::read(&mut hidpp, &spec).unwrap();
    assert!(state.macros[0].content.as_ref().unwrap().plays_like(&long(1)));
}

#[test]
fn a_macro_is_refused_before_anything_is_written() {
    let dir = TempDir::new("mouse-macro-refused");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-macro-refused");
    let button = |slot| Button {
        profile: ACTIVE,
        slot,
        layer: Layer::Normal,
    };
    let empty = Macro {
        steps: Vec::new(),
        ..combo("Empty", 4)
    };
    assert!(assign_macro(&mut hidpp, &spec, &mut safeguards, button(3), &empty, &[]).is_err());
    // No such button.
    assert!(assign_macro(&mut hidpp, &spec, &mut safeguards, button(14), &combo("Copy", 6), &[]).is_err());
    assert!(simulated(&mut hidpp).sectors_written().is_empty());
    assert!(dir.files().is_empty());
}

#[test]
fn a_profile_gets_a_name() {
    let dir = TempDir::new("mouse-name");
    let spec = g502_spec();
    let mut hidpp = mouse();
    let mut safeguards = safeguards(&dir.0, "mouse-name");
    let name = |name: &str| [Edit::Name(name.to_owned())];
    write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &name("Fortnite")).unwrap();
    assert_eq!(profile(&mut hidpp, ACTIVE).name().as_deref(), Some("Fortnite"));
    assert!(write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &name(&"x".repeat(25))).is_err());
    // What this mouse does not have is not written.
    for edit in [
        Edit::AngleSnapping(true),
        Edit::Sleep(SleepDelays {
            save_power: 60,
            switch_off: 300,
        }),
    ] {
        assert!(write_profile(&mut hidpp, &spec, &mut safeguards, ACTIVE, &[edit]).is_err());
    }
}
