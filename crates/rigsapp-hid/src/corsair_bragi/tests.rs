use std::collections::HashSet;

use super::keys::{BUTTONS, DIAL_RIGHT, KEYS, number_of};
use super::models::{Feature, MODELS, Parts, RECEIVERS, Role};
use super::*;
use crate::color::Rgb;
use crate::fake::SimulatedBragi;
use crate::listing::{Collection, HidList};
use crate::logitech_hidpp20::{Direction, Light};

const RED: Rgb = Rgb::new(255, 0, 0);
const BLUE: Rgb = Rgb::new(0, 0, 255);

fn named(name: &str) -> &'static Model {
    MODELS.iter().find(|model| model.name == name).unwrap()
}

fn plugged(name: &str) -> (Bragi<SimulatedBragi>, &'static Model) {
    let model = named(name);
    let device = Bragi::connect(SimulatedBragi::new(model), model.dialect, 0).unwrap();
    (device, model)
}

fn all_off() -> Light {
    Light::Colours {
        everywhere: Rgb::new(0, 0, 0),
        keys: vec![(1, RED), (lights::LOGO, BLUE)],
    }
}

#[test]
fn the_dangerous_commands_are_refused() {
    let refused: [&[u8]; 13] = [
        // Stored lighting and settings.
        &[0x0D, 0, 0x65, 0x6D],
        &[0x0D, 1, 0x22, 0x6D],
        &[0x0D, 0, 0x65],
        &[0x0D, 5, 0x22],
        // Battery, unknown properties, unknown modes, the firmware's number.
        &[0x01, 0x0F, 0, 1],
        &[0x01, 0x99, 0, 1],
        &[0x01, 0x03, 0, 4],
        &[0x01, 0x13, 0, 1],
        &[0x02, 0x99],
        // Flush to memory, firmware, reset, nothing.
        &[0x15, 1],
        &[0x0B],
        &[0x10, 0x01, 0x03],
        &[],
    ];
    for command in refused {
        assert!(!allowed(command), "{command:02X?}");
    }
    let (mut device, _) = plugged("M75");
    let error = device.ask(&[0x15, 1]).unwrap_err();
    assert!(matches!(error, Error::Blocked { feature_id: 0x15, .. }));
}

#[test]
fn every_model_makes_sense() {
    let mut ids = HashSet::new();
    let receivers = RECEIVERS.iter().flat_map(|receiver| receiver.product_ids);
    for id in MODELS.iter().flat_map(|model| model.product_ids).chain(receivers) {
        assert!(ids.insert(id), "{id} twice");
    }
    for model in MODELS.iter().filter(|model| !model.dialect.is_early()) {
        let controls = keys::controls(model);
        let unique: HashSet<&u16> = controls.iter().collect();
        assert_eq!(unique.len(), controls.len(), "{}", model.name);
        let mut device = Bragi::connect(SimulatedBragi::new(model), model.dialect, 0).unwrap();
        let options = device.read_options(model).unwrap();
        for option in &options {
            assert!(option.accepts(option.value), "{}: {option:?}", model.name);
            device
                .set_option(model, option, option.value)
                .unwrap_or_else(|error| panic!("{}, {}: {error}", model.name, option.id));
        }
        device.assign(model, &controls).unwrap();
        if let Some(lights) = lights::lights(model) {
            assert!(device.open_lights(model).unwrap());
            let keys = lights.keys.iter().map(|&key| (key, RED)).collect();
            let light = Light::Colours { everywhere: BLUE, keys };
            assert!(lights.accepts(&light), "{}", model.name);
            let picture = lights::picture(model, &light, 0);
            device.show(model, &picture).unwrap();
            let sent = &device.transport().places[0].resources;
            let sent = sent.get(&0x22).or_else(|| sent.get(&0x01)).unwrap();
            assert!(sent.ends_with(&picture), "{}", model.name);
        }
        let depths = keys::depths(model);
        assert_eq!(depths.is_empty(), !model.has(Feature::Depth));
        if !depths.is_empty() {
            device.set_depths(model, &depths).unwrap();
        }
    }
}

#[test]
fn a_mouse_is_set_and_tells_its_buttons() {
    let (mut mouse, model) = plugged("M75");
    let options = mouse.read_options(model).unwrap();
    let find = |id: &str| options.iter().find(|option| option.id == id).unwrap().clone();
    assert_eq!(find(DPI).value.number(), Some(1200));
    assert_eq!(find("lift-off").value.number(), Some(2));
    mouse.drive(false).unwrap();
    mouse.set_option(model, &find(DPI), 3200.into()).unwrap();
    mouse.set_option(model, &find("report-rate"), 8000.into()).unwrap();
    assert!(mouse.set_option(model, &find(DPI), 50.into()).is_err());
    let back = BUTTONS + Role::Back as u16;
    mouse.assign(model, &[back]).unwrap();
    let sent = mouse.transport();
    let expected: [(u8, &[u8]); 4] = [
        (0, &[1, 3, 0, 2]),
        (0, &[1, 0x21, 0, 0x80, 0x0C]),
        (0, &[1, 0x22, 0, 0x80, 0x0C]),
        (0, &[1, 1, 0, 7]),
    ];
    assert_eq!(
        sent.writes,
        expected.map(|(target, command)| (target, command.to_vec()))
    );
    assert_eq!(sent.places[0].resources[&2], [1, 1, 1, 0, 1, 1, 1, 1]);

    let heard = |report: &[u8]| Heard::decode(model, model.dialect, 0, report);
    assert_eq!(
        heard(&[0, 2, 0b1001, 0, 0, 0]),
        Some(Heard::Held(vec![BUTTONS + 1, back]))
    );
    assert_eq!(heard(&[0, 2, 0, 0, 0, 0]), Some(Heard::Held(Vec::new())));
    assert_eq!(heard(&[0, 9, 0, 0]), None);
}

#[test]
fn a_keyboard_shows_each_key() {
    let (mut keyboard, model) = plugged("K70 PRO TKL");
    // Key 1 is A (usage 4), whose light is at 4 × 3.
    keyboard.open_lights(model).unwrap();
    keyboard.show(model, &lights::picture(model, &all_off(), 0)).unwrap();
    let sent = &keyboard.transport().places[0].resources[&0x22];
    assert_eq!(
        (sent.len(), &sent[..2], &sent[14..17]),
        (395, &[0x12, 0][..], &[255, 0, 0][..])
    );
    assert_eq!(sent.iter().filter(|byte| **byte == 255).count(), 1);

    // Every red first.
    let model = named("K60 RGB PRO");
    let picture = lights::picture(model, &all_off(), 0);
    assert_eq!((picture.len(), picture[4], picture[4 + 137]), (411, 255, 0));

    let a = KEYS + 1;
    keyboard.assign(named("K70 PRO TKL"), &[a, KEYS + 104]).unwrap();
    let table = &keyboard.transport().places[0].resources[&2];
    assert_eq!(
        (table.len(), table[4], table[5], table[0x69], table[0x6A]),
        (125, 0x38, 0x39, 0x3E, 0x3F)
    );
}

#[test]
fn a_key_tells_its_press_and_its_depth() {
    let model = named("VANGUARD PRO 96");
    let mut report = [0u8; 24];
    report[3] = 2;
    report[4] = 1 << 4;
    report[4 + 0x83 / 8] = 1 << (0x83 % 8);
    assert_eq!(
        Heard::decode(model, model.dialect, 0, &report),
        Some(Heard::Held(vec![KEYS + 1, KEYS + u16::from(keys::FIRST_G)]))
    );
    assert_eq!(
        Heard::decode(model, model.dialect, 0, &[0, 0, 0, 5, 0, 0, 1, 0]),
        Some(Heard::Turned(DIAL_RIGHT))
    );

    let (mut keyboard, model) = plugged("K70 MAX");
    let mut depths = keys::depths(model);
    (depths[0].press, depths[0].rapid) = (10, 3);
    keyboard.set_depths(model, &depths).unwrap();
    let sent = &keyboard.transport().places[0].resources;
    assert_eq!(sent[&0x32][..9], [0x30, 0, depths.len() as u8, 4, 1, 10, 5, 1, 20]);
    assert_eq!(sent[&0x38][3..9], [4, 1, 7, 5, 0, 19]);
    assert_eq!(sent[&0x33][3..6], [4, 0, 25]);
    depths[0].press = 41;
    assert!(keyboard.set_depths(model, &depths).is_err());
}

#[test]
fn a_receiver_names_its_devices() {
    let (mouse, keyboard) = (named("M75 WIRELESS"), named("K100 AIR WIRELESS"));
    let older = (Dialect::Older, Dialect::Older);
    let devices = [(7153, mouse, 1), (7083, keyboard, 2)];
    let mut receiver = Bragi::new(SimulatedBragi::behind(older, &devices), Dialect::Older, 0);
    let paired = receiver.paired(false).unwrap();
    let found: Vec<(u16, u8)> = paired.iter().map(|one| (one.product_id, one.target)).collect();
    assert_eq!(found, [(7153, 1), (7083, 2)]);
    assert_eq!(paired[0].serial, "SN71");

    let mut simulated = receiver.transport().clone();
    let mut second = Bragi::connect(simulated.clone(), Dialect::Older, 2).unwrap();
    second.drive(true).unwrap();
    assert_eq!(second.transport().writes, [(2, vec![1, 3, 0, 6])]);
    let battery = second.battery().unwrap().unwrap();
    assert_eq!(
        (battery.level, battery.charging),
        (BatteryLevel::Percent(80), Charging::Discharging)
    );
    simulated.places[1].asleep = true;
    let error = Bragi::connect(simulated, Dialect::Older, 1).err().unwrap();
    assert!(is_silence(&error));

    let presence = [1, 1, 0x36, 0, 0, 0, 0, 0, 0, 0, 0xF1, 0x1B];
    assert_eq!(
        Heard::decode(mouse, Dialect::Older, 1, &presence),
        Some(Heard::Presence {
            on: false,
            product_id: Some(7153)
        })
    );
    // The keyboard's keys are not the mouse's buttons.
    assert_eq!(Heard::decode(mouse, Dialect::Older, 1, &[2, 2, 1, 0]), None);

    // The newer ones, and the short list of the K65 PLUS.
    let sabre = named("SABRE v3 PRO");
    let newer = (Dialect::NewerReceiver, Dialect::Newer);
    let fake = SimulatedBragi::behind(newer, &[(11075, sabre, 3)]);
    let mut receiver = Bragi::new(fake.clone(), newer.0, 0);
    assert_eq!(receiver.paired(false).unwrap()[0].target, 1);
    assert!(Bragi::connect(fake, newer.1, 1).is_ok());
    let list = [0, 0, 1, 0x1C, 0x1B, 0x10, 0x2B, 4, 0, 0, 0, 0];
    let short = decode_paired(&list, Dialect::Older, true);
    assert_eq!((short.len(), short[0].product_id, short[0].target), (1, 11024, 1));
}

#[test]
fn a_headset_has_its_own_reports() {
    let (mut headset, model) = plugged("VOID WIRELESS v2");
    let options = headset.read_options(model).unwrap();
    let ids: Vec<(&str, i32)> = (options.iter())
        .map(|option| (option.id.as_str(), option.value.number().unwrap()))
        .collect();
    assert_eq!(
        ids,
        [
            ("sidetone", 30),
            ("noise-cancelling", 0),
            ("brightness", 100),
            ("auto-off", 10)
        ]
    );
    headset.set_option(model, &options[0], 0.into()).unwrap();
    headset.set_option(model, &options[3], 0.into()).unwrap();
    let sent = &headset.transport().writes;
    assert_eq!(*sent, [(0, vec![1, 0x46, 0, 1]), (0, vec![1, 0x0D, 0])]);
    let heard = |report: &[u8]| Heard::decode(model, Dialect::Headset, 1, report);
    assert_eq!(heard(&[3, 1, 1, 0x0F, 0, 1, 2]), Some(Heard::Battery));
    let presence = |on| Some(Heard::Presence { on, product_id: None });
    assert_eq!(heard(&[3, 0, 1, 0x36, 0, 0]), presence(false));
    assert_eq!(heard(&[3, 0, 1, 0x36, 0, 2]), presence(true));
}

#[test]
fn a_long_picture_fits_its_reports() {
    let model = named("K100 RGB");
    for len in [65, 129, 1025] {
        let mut fake = SimulatedBragi::new(model);
        fake.len = len;
        let mut keyboard = Bragi::connect(fake, model.dialect, 0).unwrap();
        keyboard.open_lights(model).unwrap();
        let picture = lights::picture(model, &lights::first_light(), 0);
        keyboard.show(model, &picture).unwrap();
        assert_eq!(keyboard.transport().places[0].resources[&0x22][2..], picture);
    }
}

#[test]
fn the_effects_move() {
    let model = named("K70 CORE");
    let shown = |light: &Light, ms| lights::picture(model, light, ms);
    let breathing = Light::Breathing {
        colour: RED,
        period_ms: 2000,
        brightness: 50,
    };
    assert!(shown(&breathing, 0).iter().all(|part| *part == 0));
    assert_eq!(shown(&breathing, 1000)[4 * 3], 128);
    let wave = Light::Wave {
        period_ms: 2000,
        brightness: 100,
        direction: Direction::Right,
    };
    assert_ne!(shown(&wave, 0), shown(&wave, 500));
    assert_eq!(shown(&wave, 0), shown(&wave, 2000));
    assert!(lights::moves(&wave) && !lights::moves(&all_off()));
    // A key's own colour.
    assert_eq!(number_of(4), Some(1));
}

#[test]
fn only_the_two_collections_of_a_known_device_are_opened() {
    let sample =
        |product, usages, device: &str, path: &str| Collection::sample((VENDOR_ID, product), usages, 0, device, path);
    let list = HidList {
        collections: vec![
            sample(7165, (0x0001, 0x0006), "core", "core keyboard"),
            sample(7165, (0xFF42, 0x0001), "core", "core requests"),
            sample(7165, (0xFF42, 0x0002), "core", "core events"),
            sample(7132, (0xFF42, 0x0001), "receiver", "receiver requests"),
            sample(0x1B33, (0xFFC2, 0x0004), "old", "old"),
            sample(0x1111, (0xFF42, 0x0001), "unknown", "unknown"),
        ],
    };
    let found = find_endpoints(&list);
    let paths: Vec<_> = found
        .iter()
        .map(|one| (one.path.as_str(), one.events.as_deref()))
        .collect();
    assert_eq!(
        paths,
        [("core requests", Some("core events")), ("receiver requests", None)]
    );
    assert!(matches!(found[0].model.unwrap().parts, Parts::Keyboard { .. }) && found[1].receiver.is_some());
    let others: Vec<u16> = unknown(&list).into_iter().map(|(id, _)| id).collect();
    assert_eq!(others, [0x1111, 0x1B33]);
}
