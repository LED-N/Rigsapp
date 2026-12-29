use super::*;
use crate::color::Rgb;
use crate::fake::SimulatedCenturion;
use crate::listing::{Collection, HidList};
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};

fn values(options: &[DeviceOption]) -> Vec<(&str, i32)> {
    options
        .iter()
        .filter_map(|option| Some((option.id.as_str(), option.value.number()?)))
        .collect()
}

/// What a simulated headset was sent: feature, function, parameters.
type Writes = Vec<(u16, u8, Vec<u8>)>;

/// What changing `id` sent, and the value the headset then gives.
fn set(headset: &mut Centurion<SimulatedCenturion>, id: &str, value: i32) -> (Writes, Option<i32>) {
    headset.transport.writes.clear();
    let option = headset.set_option(id, value.into()).unwrap();
    (headset.transport.writes.clone(), option.value.number())
}

#[test]
fn a_pro_x2_is_read_through_its_dongle() {
    let mut headset = Centurion::connect(SimulatedCenturion::pro_x2()).unwrap();
    assert!(headset.is_wireless());
    assert_eq!(headset.address, None);
    assert_eq!(headset.name().unwrap().as_deref(), Some("PRO X 2 LIGHTSPEED"));
    assert_eq!(headset.serial().unwrap().as_deref(), Some("2345AB"));
    let battery = headset.battery().unwrap().unwrap();
    assert_eq!(
        (battery.level, battery.charging),
        (BatteryLevel::Percent(73), Charging::Discharging)
    );
    assert_eq!(
        values(&headset.read_options().unwrap()),
        [("sidetone", 20), ("auto-off", 30)]
    );
    assert!(headset.transport().writes.is_empty());
    assert_eq!(
        set(&mut headset, "sidetone", 55),
        (vec![(0x0604, 1, vec![1, 55])], Some(55))
    );
    assert_eq!(set(&mut headset, "auto-off", 0), (vec![(0x0108, 1, vec![0])], Some(0)));
}

#[test]
fn a_g522_has_its_address_found_and_its_settings_read() {
    let mut fake = SimulatedCenturion::g522();
    fake.chatty = true;
    let mut headset = Centurion::connect(fake).unwrap();
    assert_eq!(headset.address, Some(0x23));
    let options = headset.read_options().unwrap();
    let numbers = values(&options);
    assert_eq!(
        numbers[..9],
        [
            ("sidetone", 50),
            ("mix", 128),
            ("auto-off", 15),
            ("microphone-gain", -2),
            ("microphone-snr", 0),
            ("microphone-noise", 1),
            ("microphone-noise-level", 2),
            ("eco", 0),
            ("do-not-disturb", 0),
        ]
    );
    assert_eq!(numbers.len(), 19, "ten bands follow");
    let band = options.iter().find(|option| option.id == "equalizer-5").unwrap();
    assert_eq!((band.value, band.detail), (0.into(), 1000));
    assert_eq!(
        band.kind,
        OptionKind::Range {
            min: -6,
            max: 6,
            step: 1
        }
    );
}

#[test]
fn a_change_keeps_what_goes_with_it() {
    let mut headset = Centurion::connect(SimulatedCenturion::g522()).unwrap();
    // The two other timers go back as they were.
    assert_eq!(
        set(&mut headset, "auto-off", 45),
        (vec![(0x0108, 1, vec![45, 5, 60])], Some(45))
    );
    // Eleven levels: the nearest.
    assert_eq!(
        set(&mut headset, "sidetone", 73),
        (vec![(0x0604, 1, vec![1, 0xFF, 7])], Some(70))
    );
    assert_eq!(
        set(&mut headset, "microphone-gain", -12),
        (vec![(0x0611, 2, vec![0xF4])], Some(-12))
    );
    let (writes, gain) = set(&mut headset, "equalizer-2", -3);
    assert_eq!(gain, Some(-3));
    let [(0x020D, 2, params)] = writes.as_slice() else {
        panic!("{writes:?}")
    };
    assert_eq!(params.len(), 53);
    // The preset in use, then the bands; the third at a quarter of the way.
    assert_eq!(params[..3], [0, 1, 0]);
    assert_eq!(params[8..18], [0, 62, 0x16, 0, 120, 0, 125, 0x16, 0, 60]);
    // The value it already has is not sent, a value it cannot have either.
    assert_eq!(set(&mut headset, "eco", 0), (Vec::new(), Some(0)));
    assert!(matches!(
        headset.set_option("microphone-gain", 13.into()),
        Err(Error::Refused(_))
    ));
    assert!(headset.transport().writes.is_empty());
}

#[test]
fn its_light_is_shown_as_the_other_devices_show_theirs() {
    let mut headset = Centurion::connect(SimulatedCenturion::g522()).unwrap();
    let options = headset.read_options().unwrap();
    let light = options.iter().find(|option| option.id == "light-0").unwrap();
    assert_eq!(light.kind, OptionKind::Light(vec![0x00, 0x01, 0x03, 0x0A]));
    let brightness = Brightness::percent(80).unwrap();
    let cycle = LedEffect::Cycle {
        period_ms: 5000,
        brightness,
    };
    assert_eq!(light.value, OptionValue::Light(cycle));
    let color = Rgb::new(0x12, 0x34, 0x56);
    for effect in [
        LedEffect::Cycle {
            period_ms: 8000,
            brightness,
        },
        LedEffect::Fixed { color },
        LedEffect::Breathing {
            color,
            period_ms: 3000,
            brightness: Brightness::FULL,
        },
        LedEffect::Off,
    ] {
        let shown = headset.set_option("light-0", OptionValue::Light(effect)).unwrap();
        assert_eq!(shown.value, OptionValue::Light(effect));
    }
    let writes: Vec<&[u8]> = headset
        .transport()
        .writes
        .iter()
        .map(|(_, _, params)| params.as_slice())
        .collect();
    assert_eq!(
        writes,
        [
            // Zone 0, the cycle, 80 %, 8 s, the depth of its colours kept.
            [0, 0, 1, 80, 0x1F, 0x40, 200, 0, 0, 0],
            [0, 0, 0, 0x12, 0x34, 0x56, 0, 0, 0, 0],
            [0, 0, 3, 0x12, 0x34, 0x56, 100, 0x0B, 0xB8, 0],
            [0; 10],
        ]
    );
}

#[test]
fn by_its_cable_there_is_no_bridge() {
    let mut fake = SimulatedCenturion::pro_x2();
    fake.wired = true;
    let mut headset = Centurion::connect(fake).unwrap();
    assert!(!headset.is_wireless());
    assert_eq!(values(&headset.read_options().unwrap()).len(), 2);
}

#[test]
fn a_headset_switched_off_is_told_from_its_dongle() {
    let mut fake = SimulatedCenturion::pro_x2();
    fake.off = true;
    let Err(error) = Centurion::connect(fake) else {
        panic!("nobody is there")
    };
    assert!(is_silence(&error), "{error}");
}

#[test]
fn only_known_calls_leave() {
    let mut headset = Centurion::connect(SimulatedCenturion::pro_x2()).unwrap();
    for id in [0x0000_u16, 0x0003, 0x0100, 0x0104, 0x0601, 0x0604, 0x0636, 0x0900] {
        for function in 0..16 {
            if !is_allowed(id, function) {
                let result = headset.call(id, function, &[]);
                assert!(matches!(result, Err(Error::Blocked { .. })), "{id:04X} {function}");
            }
        }
    }
    // The equalizer it lists, and firmware or pairing by whatever number.
    assert!(!is_allowed(0x0636, 2) && !is_allowed(feature::BRIDGE, 1));
    assert!(headset.transport().writes.is_empty());
}

#[test]
fn frames_hold_the_length_of_what_they_carry() {
    let plain = wrap(None, &[1, 2, 3]).unwrap();
    assert_eq!((plain.len(), &plain[..7]), (64, [0x51, 4, 0, 1, 2, 3, 0].as_slice()));
    let addressed = wrap(Some(0x23), &[1, 2, 3]).unwrap();
    assert_eq!(addressed[..7], [0x50, 0x23, 4, 0, 1, 2, 3]);
    assert_eq!(unwrap(&addressed).unwrap(), (Some(0x23), [1, 2, 3].as_slice()));
    assert!(wrap(None, &[0; 62]).is_err() && wrap(Some(1), &[0; 60]).is_ok());
    // Cut over several frames, or shorter than it says.
    assert!(unwrap(&[0x51, 4, 1, 1, 2, 3]).is_err());
    assert!(unwrap(&[0x51, 9, 0, 1, 2, 3]).is_err());
}

#[test]
fn news_are_told_from_answers() {
    // An event of the dongle; the headset's own word.
    assert!(is_news(&[2, 0x00, 1, 0]));
    assert!(is_news(&[2, 0x10, 0, 4, 0xFF, 5, 0x00, 1]));
    // Answers to Rigsapp or to another program, and errors.
    assert!(!is_news(&[2, 0x10, 0, 4, 0, 5, 0x1B, 1]));
    assert!(!is_news(&[2, 0x1A]));
    assert!(!is_news(&[0xFF, 2, 0x10, 5]));
}

#[test]
fn only_the_collection_of_these_headsets_is_opened() {
    let list = HidList {
        collections: vec![
            Collection::sample((0x046D, 0x0AF7), (0xFFA0, 0x0001), 3, "dongle", "found"),
            Collection::sample((0x046D, 0x0AF7), (0x000C, 0x0001), 3, "dongle", "volume keys"),
            Collection::sample((0x046D, 0xC547), (0xFF00, 0x0001), 2, "receiver", "receiver"),
            Collection::sample((0x1234, 0x0AF7), (0xFFA0, 0x0001), 0, "other", "another maker"),
        ],
    };
    let paths: Vec<String> = find_endpoints(&list).into_iter().map(|found| found.path).collect();
    assert_eq!(paths, ["found"]);
}
