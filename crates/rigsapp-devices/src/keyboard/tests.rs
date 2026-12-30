//! The keyboard's writes on a simulated K70 LUX RGB (`rigsapp_hid::fake::SimulatedKeyboard`),
//! with backups in a folder of the test's own and a write lock of the test's own.

use std::fs;
use std::time::Duration;

use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_hid::color::Rgb;
use rigsapp_hid::corsair_nxp::{CorsairNxpDevice, KeyColours, StoredBackup};
use rigsapp_hid::fake::{SimulatedKeyboard, SimulatedStreak};

use super::*;
use crate::Error;
use crate::keys::{self, Change};
use crate::safeguards::{BackupPolicy, Safeguards};
use crate::test_support::{TempDir, lock_name, no_vendor_app, safeguards};

const UNIT: Option<&str> = Some("0F00B01DAE3A");
const RED: Rgb = Rgb::new(0xFF, 0, 0);
const BLUE: Rgb = Rgb::new(0, 0, 0xFF);

fn icue_runs(_: u16) -> Result<Option<&'static str>, Error> {
    Ok(Some("iCUE"))
}

fn k70_spec() -> DeviceSpec {
    DeviceDb::builtin().unwrap().find_id("k70").unwrap().clone()
}

fn keyboard() -> CorsairNxpDevice<SimulatedKeyboard> {
    CorsairNxpDevice::without_pauses(SimulatedKeyboard::k70())
}

fn simulated(nxp: &mut CorsairNxpDevice<SimulatedKeyboard>) -> &mut SimulatedKeyboard {
    nxp.transport_mut()
}

fn zqsd(spec: &DeviceSpec, colour: Rgb) -> Change {
    keys::change_for_keys(spec, &["z", "q", "s", "d"], colour).unwrap()
}

#[test]
fn reads_what_the_page_shows() {
    let mut nxp = keyboard();
    let state = KeyboardState::read(&mut nxp).unwrap();
    assert_eq!(state.firmware, "3.08");
    assert_eq!(state.layout.unwrap().to_string(), "ISO");
    let kept = state.stored.unwrap();
    assert_eq!(kept.colours, KeyColours::default());
    assert_eq!(kept.profile_name_text(), "HwProfile1");
}

#[test]
fn stores_a_change_after_a_backup() {
    let dir = TempDir::new("keyboard-store");
    let spec = k70_spec();
    let mut nxp = keyboard();
    let mut safeguards = safeguards(&dir.0, "keyboard-store");

    let stored = store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[zqsd(&spec, RED)])
        .unwrap()
        .expect("a change");
    assert_eq!(stored.changed(), 4);
    assert!(stored.read_back && stored.backup.fresh);
    assert_eq!(stored.before, KeyColours::default());
    assert_eq!(stored.after.get(spec.key("z").unwrap().led), Some(RED));
    assert_eq!(simulated(&mut nxp).stored.colours, stored.after);
    assert_eq!(simulated(&mut nxp).stored_writes, 3);
    // Stored only: showing the colours now is the caller's.
    assert_eq!(simulated(&mut nxp).brightness, None);
    assert!(simulated(&mut nxp).unknown.is_empty());

    // The backup holds what the keyboard stored before the write.
    assert_eq!(dir.files().as_slice(), std::slice::from_ref(&stored.backup.path));
    let saved = StoredBackup::from_text(&fs::read_to_string(&stored.backup.path).unwrap()).unwrap();
    assert_eq!(saved.lighting.colours, KeyColours::default());
    assert_eq!(saved.identity.unit_id.as_deref(), UNIT);
    assert_eq!(saved.identity.firmware.as_deref(), Some("3.08"));
}

#[test]
fn stores_nothing_when_the_keyboard_has_the_colours() {
    let dir = TempDir::new("keyboard-same");
    let spec = k70_spec();
    let mut nxp = keyboard();
    let mut safeguards = safeguards(&dir.0, "keyboard-same");
    let black = zqsd(&spec, Rgb::BLACK);
    assert_eq!(
        store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[black]).unwrap(),
        None
    );
    assert_eq!(simulated(&mut nxp).stored_writes, 0);
    assert!(dir.files().is_empty(), "no backup without a write");
}

#[test]
fn starts_from_the_colours_given() {
    let dir = TempDir::new("keyboard-base");
    let spec = k70_spec();
    let mut nxp = keyboard();
    simulated(&mut nxp).stored.colours = KeyColours::uniform(BLUE);
    let mut safeguards = safeguards(&dir.0, "keyboard-base");

    // On what is stored: the other keys stay blue.
    let stored = store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[zqsd(&spec, RED)])
        .unwrap()
        .unwrap();
    assert_eq!(stored.after.get(spec.key("a").unwrap().led), Some(BLUE));

    // On a base: a profile starts from every key off.
    let stored = store_colours(
        &mut nxp,
        &spec,
        UNIT,
        &mut safeguards,
        Some(&KeyColours::default()),
        &[zqsd(&spec, RED)],
    )
    .unwrap()
    .unwrap();
    assert_eq!(stored.after.get(spec.key("a").unwrap().led), Some(Rgb::BLACK));
    assert_eq!(stored.after.get(spec.key("z").unwrap().led), Some(RED));
    assert_eq!(simulated(&mut nxp).stored.colours, stored.after);
}

#[test]
fn refuses_while_the_vendor_s_software_runs() {
    let dir = TempDir::new("keyboard-vendor");
    let spec = k70_spec();
    let mut nxp = keyboard();
    let mut safeguards = Safeguards::new(dir.0.clone(), icue_runs, lock_name("keyboard-vendor"));
    let error = store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[zqsd(&spec, RED)]).unwrap_err();
    assert!(error.to_string().starts_with("iCUE is running"), "{error}");
    assert_eq!(simulated(&mut nxp).stored_writes, 0);
    assert!(dir.files().is_empty());
}

#[test]
fn reports_colours_the_keyboard_did_not_keep() {
    let dir = TempDir::new("keyboard-mismatch");
    let spec = k70_spec();
    let mut nxp = keyboard();
    simulated(&mut nxp).ignores_stored_writes = true;
    let mut safeguards = safeguards(&dir.0, "keyboard-mismatch");
    let error = store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[zqsd(&spec, RED)]).unwrap_err();
    assert!(matches!(error, Error::Nxp(_)), "{error}");
    // The backup was taken before the write.
    assert_eq!(dir.files().len(), 1);
}

#[test]
fn the_service_keeps_one_backup_per_unit() {
    let dir = TempDir::new("keyboard-once");
    let spec = k70_spec();
    let mut nxp = keyboard();
    let mut safeguards = safeguards(&dir.0, "keyboard-once").with_policy(BackupPolicy::OncePerUnit);
    let first = store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[zqsd(&spec, RED)])
        .unwrap()
        .unwrap();
    let second = store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[zqsd(&spec, BLUE)])
        .unwrap()
        .unwrap();
    assert!(first.backup.fresh && !second.backup.fresh);
    assert_eq!(first.backup.path, second.backup.path);
    assert_eq!(dir.files().len(), 1);

    // Another unit of the same model gets its own.
    let third = store_colours(
        &mut nxp,
        &spec,
        Some("ANOTHER"),
        &mut safeguards,
        None,
        &[zqsd(&spec, RED)],
    )
    .unwrap()
    .unwrap();
    assert!(third.backup.fresh);
    // A keyboard Windows knows no serial number of: one before each write.
    for colour in [BLUE, RED] {
        let stored = store_colours(&mut nxp, &spec, None, &mut safeguards, None, &[zqsd(&spec, colour)])
            .unwrap()
            .unwrap();
        assert!(stored.backup.fresh);
    }
    assert_eq!(dir.files().len(), 4);
}

#[cfg(windows)]
#[test]
fn waits_for_another_program_s_write() {
    use std::sync::mpsc;

    let dir = TempDir::new("keyboard-lock");
    let spec = k70_spec();
    let mut nxp = keyboard();
    let name = lock_name("keyboard-lock");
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
    let change = zqsd(&spec, RED);
    let error = store_colours(
        &mut nxp,
        &spec,
        UNIT,
        &mut safeguards,
        None,
        std::slice::from_ref(&change),
    )
    .unwrap_err();
    assert!(error.to_string().starts_with("another Rigsapp program"), "{error}");
    assert_eq!(simulated(&mut nxp).stored_writes, 0);

    release.send(()).unwrap();
    holder.join().unwrap();
    assert!(
        store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[change])
            .unwrap()
            .is_some()
    );
}

#[test]
fn shows_colours_without_storing_them() {
    let mut nxp = keyboard();
    let colours = KeyColours::uniform(RED);
    show(&mut nxp, &colours, 2).unwrap();
    let keyboard = simulated(&mut nxp);
    assert_eq!(keyboard.shown(), &colours);
    assert_eq!(keyboard.brightness, Some(2));
    assert_eq!((keyboard.frames_shown, keyboard.stored_writes), (1, 0));
    assert_eq!(keyboard.stored.colours, KeyColours::default());
    assert!(show(&mut nxp, &colours, 4).is_err());
}

#[test]
fn restores_a_backup() {
    let dir = TempDir::new("keyboard-restore");
    let spec = k70_spec();
    let mut nxp = keyboard();
    let mut safeguards = safeguards(&dir.0, "keyboard-restore");
    let written = store_colours(&mut nxp, &spec, UNIT, &mut safeguards, None, &[zqsd(&spec, RED)])
        .unwrap()
        .unwrap();
    let saved = StoredBackup::from_text(&fs::read_to_string(&written.backup.path).unwrap()).unwrap();

    // The same unit, whatever the case Windows writes its serial number in.
    let plan = plan_restore(&mut nxp, &spec, Some("0f00b01dae3a"), &saved).unwrap();
    assert_eq!(
        (plan.changed, plan.other_unit.as_deref(), plan.names_differ),
        (4, None, false)
    );
    let restored = restore(&mut nxp, &spec, UNIT, &mut safeguards, &plan).unwrap().unwrap();
    assert_eq!(restored.after, KeyColours::default());
    assert_eq!(simulated(&mut nxp).stored.colours, KeyColours::default());
    // What the keyboard stored before the restore was saved too.
    assert_eq!(dir.files().len(), 2);

    // Nothing left to restore: nothing written, no backup.
    let plan = plan_restore(&mut nxp, &spec, UNIT, &saved).unwrap();
    assert_eq!(plan.changed, 0);
    assert_eq!(restore(&mut nxp, &spec, UNIT, &mut safeguards, &plan).unwrap(), None);
    assert_eq!(dir.files().len(), 2);
}

#[test]
fn tells_a_backup_of_another_unit_and_refuses_another_model() {
    let dir = TempDir::new("keyboard-other");
    let spec = k70_spec();
    let mut nxp = keyboard();
    let (_, mut saved) = crate::backups::take_keyboard_backup(&mut nxp, &spec, Some("OTHER"), &dir.0).unwrap();
    simulated(&mut nxp).stored.profile_name[0] = b'X';
    let plan = plan_restore(&mut nxp, &spec, UNIT, &saved).unwrap();
    assert_eq!(plan.other_unit.as_deref(), Some("OTHER"));
    assert!(plan.names_differ);
    assert_eq!(plan.changed, 0);

    saved.identity.product_id = 0x1B36;
    let error = plan_restore(&mut nxp, &spec, UNIT, &saved).unwrap_err();
    assert!(error.to_string().starts_with("this backup comes from a"), "{error}");
}

/// A miniSTREAK: colours shown for now, its profiles left alone; given back by sending nothing.
#[test]
fn a_streak_shows_colours_and_stores_none() {
    let spec = DeviceDb::builtin().unwrap().find_id("ministreak").unwrap().clone();
    let mut streak = StreakDevice::new(SimulatedStreak::mini());
    let state = streak.state().unwrap();
    assert_eq!((state.firmware.as_str(), state.stored), ("1.4.7", None));
    Board::show(&mut streak, &KeyColours::uniform(RED), 3).unwrap();
    Board::keep_alive(&mut streak).unwrap();
    assert_eq!(streak.transport().shown.as_ref().unwrap()[1], RED);
    let packets = streak.transport().packets;
    streak.release().unwrap();
    assert_eq!((streak.transport().packets, streak.transport().stored), (packets, 0));
    assert_eq!(
        stage::key_of_usage(&spec, 0x14).map(|key| spec.keys[key].id.as_str()),
        Some("a")
    );
    assert!(streak.onboard().is_some() && keyboard().onboard().is_none());

    let mut quiet = SimulatedStreak::mini();
    quiet.silent = true;
    let mut quiet = StreakDevice::new(quiet);
    assert_eq!(quiet.state().unwrap().firmware, "");
    Board::show(&mut quiet, &KeyColours::uniform(RED), 3).unwrap();
    assert!(quiet.transport().shown.is_some());
}

/// The effects it knows are left to it; the others are sent picture by picture.
#[test]
fn a_streak_plays_the_effects_it_knows() {
    use rigsapp_core::light_show::{Colour, Echo, Idle, Layer, Motion, Reaction, Show, usual};
    use rigsapp_hid::fnatic_streak::{Direction, Effect, Style};

    let db = DeviceDb::builtin().unwrap();
    let spec = db.find_id("ministreak").unwrap();
    let on = |spec: &DeviceSpec, effect| Show {
        layers: vec![Layer {
            keys: spec.keys.iter().map(|key| key.id.clone()).collect(),
            effect,
        }],
        ..Show::default()
    };
    let own = |effect, brightness| stage::own_effect(spec, &on(spec, effect), false, brightness);
    let mut streak = StreakDevice::new(SimulatedStreak::second());

    let mut wave = usual(Motion::Wave, None);
    wave.angle = 180;
    wave.period_ms /= 2;
    Board::play(&mut streak, &own(wave.clone(), 3).unwrap()).unwrap();
    let expected = Effect::Wave {
        style: Style::Rainbow,
        speed: 75,
        direction: Direction::Left,
    };
    assert_eq!(streak.transport().plays, Some(expected));

    // Dimmed through its colours.
    Board::play(&mut streak, &own(usual(Motion::Breathing, None), 1).unwrap()).unwrap();
    let Some(Effect::Pulse {
        style: Style::One(colour),
        speed: 50,
    }) = streak.transport().plays
    else {
        panic!("{:?}", streak.transport().plays);
    };
    assert!(colour != Rgb::BLACK && colour.blue < 0x40, "{colour:?}");
    Board::play(&mut streak, &own(usual(Motion::Fade, None), 3).unwrap()).unwrap();
    assert!(matches!(streak.transport().plays, Some(Effect::Fade { .. })));
    assert!(streak.transport().unknown.is_empty() && streak.transport().stored == 0);

    // Presses are answered by the keyboard. Only firmware 2 has to be left alone.
    let mut pressed = on(spec, wave.clone());
    pressed.reaction = Some(Reaction {
        echo: Echo::Line,
        colour: Colour([0xFF; 3]),
        lasts_ms: 600,
    });
    Board::play(&mut streak, &stage::own_effect(spec, &pressed, false, 3).unwrap()).unwrap();
    assert!(matches!(streak.transport().plays, Some(Effect::Ripple { .. })));
    assert!(streak.plays_alone().unwrap());
    assert!(!StreakDevice::new(SimulatedStreak::mini()).plays_alone().unwrap());

    // On some keys only, or off: a picture.
    assert_eq!(own(wave.clone(), 0), None);
    let mut some_keys = on(spec, wave.clone());
    some_keys.layers[0].keys.pop();
    assert_eq!(stage::own_effect(spec, &some_keys, false, 3), None);
    some_keys.idle = Some(Idle {
        after_s: 60,
        effect: Some(wave),
    });
    assert!(stage::own_effect(spec, &some_keys, true, 3).is_some());
}

/// The keyboard has the colour of each key of a look, lit ones and dark ones.
#[test]
fn a_streak_shows_the_keys_of_a_look_each_in_its_colour() {
    use rigsapp_core::light_show::{Painted, SCENES};

    let db = DeviceDb::builtin().unwrap();
    let spec = db.find_id("ministreak").unwrap();
    for scene in SCENES {
        let keys = spec.keys.iter().map(|key| (key.id.as_str(), key.group.as_deref()));
        let show = Painted::new(scene).show(keys, scene.ground().period_ms, |colour| colour);
        let show = stage::without_presses(&show);
        if stage::own_effect(spec, &show, false, 3).is_some() {
            continue;
        }
        let wanted = stage::first_picture(spec, &KeyColours::default(), &show);
        let mut streak = StreakDevice::new(SimulatedStreak::second());
        Board::show(&mut streak, &wanted, 3).unwrap();
        assert!(streak.transport().unknown.is_empty() && streak.transport().plays.is_none());
        let shown = streak.transport().shown.as_ref().unwrap();
        let brightest = |colour: Rgb| colour.to_bytes().into_iter().max().unwrap();
        let (mut darkest, mut lightest) = (u8::MAX, 0);
        for key in &spec.keys {
            let (near, exact) = (shown[usize::from(key.led)], wanted.get(key.led).unwrap());
            let apart = near.to_bytes().into_iter().zip(exact.to_bytes());
            let apart = apart.map(|(near, exact)| near.abs_diff(exact)).max().unwrap();
            assert!(apart < 0x40, "{}, {}: {near:?} for {exact:?}", scene.id, key.id);
            darkest = darkest.min(brightest(near));
            lightest = lightest.max(brightest(near));
        }
        assert!(lightest > 0x60, "{}: {darkest} to {lightest}", scene.id);
        println!("{}: {darkest} to {lightest}", scene.id);
    }
}

#[test]
fn every_older_corsair_keyboard_of_the_base_is_known() {
    use rigsapp_hid::corsair_nxp::live;

    use crate::open::Family;
    let db = DeviceDb::builtin().unwrap();
    let mut found = 0;
    for spec in db.devices() {
        if Family::of(spec.protocol) != Family::CorsairLive {
            continue;
        }
        assert!(live::Board::of(spec.product_id).is_some(), "{}", spec.name);
        assert!(spec.untested && !spec.keys.is_empty(), "{}", spec.name);
        found += 1;
    }
    assert_eq!(found, live::Board::all().len());
}
