use super::keychron::Keychron;
use super::wooting::Wooting;
use super::*;
use crate::color::Rgb;
use crate::fake::{SimulatedKeychron, SimulatedWooting};
use crate::listing::{Collection, HidList};
use crate::logitech_hidpp20::Direction;
use crate::razer::keys::number_of;

fn eighty() -> (Wooting<SimulatedWooting>, SimulatedWooting) {
    let fake = SimulatedWooting::new();
    let keyboard = Wooting::connect(fake.clone(), 0x1402, None).unwrap().without_waiting();
    (keyboard, fake)
}

fn k2_he() -> (Keychron<SimulatedKeychron>, SimulatedKeychron) {
    let fake = SimulatedKeychron::hall_effect();
    let keyboard = Keychron::connect(fake.clone(), 0x0E20, Some("Keychron K2 HE"), None).unwrap();
    (keyboard, fake)
}

fn v1() -> (Keychron<SimulatedKeychron>, SimulatedKeychron) {
    let fake = SimulatedKeychron::with_knob(0x0313);
    let keyboard = Keychron::connect(fake.clone(), 0x0313, Some("Keychron V1"), None).unwrap();
    (keyboard, fake)
}

fn depth(shown: &Shown, usage: u8) -> (u8, u8) {
    let key = shown.depths.iter().find(|depth| depth.key == number_of(usage)).unwrap();
    (key.press, key.rapid)
}

fn set(usage: u8, press: u8, rapid: u8) -> KeyDepth {
    KeyDepth {
        key: number_of(usage),
        press,
        rapid,
    }
}

fn value(shown: &Shown, id: &str) -> Option<i32> {
    shown.options.iter().find(|option| option.id == id)?.value.number()
}

const A: u8 = 0x04;
const D: u8 = 0x07;
const W: u8 = 0x1A;

#[test]
fn only_the_makers_own_collection_is_used() {
    let collection = |vendor, product, page, usage| {
        Collection::sample(
            (vendor, product),
            (page, usage),
            1,
            "device",
            &format!("{page:X}:{usage:X}"),
        )
    };
    let list = HidList::from_collections(vec![
        collection(0x31E3, 0x1402, 1, 6),
        collection(0x31E3, 0x1402, 0xFF54, 1),
        collection(0x31E3, 0x1402, 0xFF55, 1),
        // An older one speaks another language.
        collection(0x31E3, 0x1220, 0xFF55, 1),
        collection(0x3434, 0x0E20, 1, 6),
        collection(0x3434, 0x0E20, 0xFF60, 0x61),
        // Their mice.
        collection(0x3434, 0xD028, 0xFFC1, 1),
    ]);
    let found = find_endpoints(&list);
    let found: Vec<(Family, &str)> = found.iter().map(|found| (found.family, found.path.as_str())).collect();
    assert_eq!(found, [(Family::Wooting, "FF55:1"), (Family::Keychron, "FF60:61")]);
}

#[test]
fn a_wooting_tells_its_settings() {
    let (mut keyboard, _) = eighty();
    assert_eq!((keyboard.name(), keyboard.firmware()), ("80HE", Some("2.13.0")));
    let shown = keyboard.read().unwrap();
    assert_eq!(value(&shown, PROFILE), Some(1));
    assert_eq!(value(&shown, "tachyon"), Some(0));
    assert_eq!(value(&shown, "opposite-left-right"), Some(0));
    assert_eq!(value(&shown, "lights-off-minutes"), Some(10));
    assert_eq!(value(&shown, BRIGHTNESS), Some(100));
    assert_eq!(shown.travel, 40);
    assert_eq!(depth(&shown, A), (15, 0));
    // American: no key between the left Shift and Z.
    assert!(!shown.depths.iter().any(|depth| depth.key == number_of(0x64)));
    assert_eq!(
        shown.light,
        Some(Light::Colours {
            everywhere: Rgb::new(255, 255, 255),
            keys: Vec::new()
        })
    );
}

#[test]
fn the_documentations_example_is_what_a_wooting_receives() {
    let (mut keyboard, fake) = eighty();
    keyboard.set_depths(Some(&[set(0x35, 3, 0), set(0x52, 3, 0)])).unwrap();
    // Keys 0x20 and 0x8F at 0.3 mm.
    let expected = [
        0x22, 0x0C, 0x08, 0xA0, 0x80, 0xB4, 0xA6, 0x04, 0x08, 0x8F, 0x81, 0xB4, 0xA6, 0x04,
    ];
    assert_eq!(fake.state().blocks[&(0, 0x31)], expected);
}

#[test]
fn wooting_depths_by_key_then_together() {
    let (mut keyboard, fake) = eighty();
    keyboard.set_depths(Some(&[set(A, 5, 2), set(D, 5, 3)])).unwrap();
    let shown = keyboard.read().unwrap();
    assert_eq!(
        (depth(&shown, A), depth(&shown, D), depth(&shown, W)),
        ((5, 2), (5, 3), (15, 0))
    );
    // Another profile is as it was.
    assert!(fake.state().blocks[&(1, 0x31)].is_empty());

    let all: Vec<KeyDepth> = shown
        .depths
        .iter()
        .map(|key| KeyDepth {
            press: 12,
            rapid: 1,
            ..*key
        })
        .collect();
    keyboard.set_depths(Some(&all)).unwrap();
    assert!(fake.state().blocks[&(0, 0x31)].is_empty() && fake.state().blocks[&(0, 0x3D)].is_empty());
    let shown = keyboard.read().unwrap();
    assert!(shown.depths.iter().all(|key| (key.press, key.rapid) == (12, 1)));

    keyboard.set_depths(Some(&[set(A, 5, 0)])).unwrap();
    assert_eq!(depth(&keyboard.read().unwrap(), A), (5, 0));
    keyboard.set_depths(None).unwrap();
    assert_eq!(depth(&keyboard.read().unwrap(), A), (12, 1));
}

#[test]
fn every_key_can_differ_on_a_wooting() {
    let (mut keyboard, _) = eighty();
    let shown = keyboard.read().unwrap();
    let some: Vec<KeyDepth> = (0u8..)
        .zip(&shown.depths)
        .map(|(at, key)| KeyDepth {
            press: 1 + at % 40,
            rapid: at % 3,
            ..*key
        })
        .collect();
    keyboard.set_depths(Some(&some)).unwrap();
    assert_eq!(keyboard.read().unwrap().depths, some);
}

#[test]
fn wooting_depths_that_make_no_sense_are_never_written() {
    // Absent, zero, less than 0.1 mm, on no known scale, and more than a whole press.
    for base in [
        vec![0x0A, 0x02, 0x18, 0x00],
        vec![0x0A, 0x02, 0x08, 0x00],
        vec![0x0A, 0x02, 0x08, 0x02],
        vec![0x0A, 0x03, 0x08, 0xDC, 0x0B],
        vec![0x0A, 0x04, 0x08, 0xFF, 0xFF, 0x03],
    ] {
        let (mut keyboard, fake) = eighty();
        fake.state().blocks.insert((0, 0x27), base);
        let shown = keyboard.read().unwrap();
        assert_eq!((shown.depths.len(), shown.travel), (0, 0));
        assert!(shown.trouble.unwrap().contains("27: 0A 0"));
        assert!(!shown.options.is_empty() && shown.light.is_some());
        assert!(keyboard.set_depths(Some(&[set(A, 15, 0)])).is_err());
        assert!(keyboard.set_depths(None).is_err());
        assert!(fake.state().written.is_empty());
    }
    assert!(eighty().0.read().unwrap().trouble.is_none());
}

fn older() -> (Wooting<SimulatedWooting>, SimulatedWooting) {
    let fake = SimulatedWooting::older();
    let keyboard = Wooting::connect(fake.clone(), 0x1312, None).unwrap().without_waiting();
    (keyboard, fake)
}

#[test]
fn an_older_wooting_counts_its_depths_in_bytes() {
    let (mut keyboard, _) = older();
    let shown = keyboard.read().unwrap();
    assert!(shown.trouble.is_none());
    for (usage, wanted) in [
        (0x29, (1, 2)),  // Escape: its own depth, the profile's Rapid Trigger
        (0x1E, (2, 12)), // 1: everything its own
        (0x27, (10, 0)), // 0
        (0x25, (15, 0)), // 8: like the profile
        (W, (1, 2)),
        (A, (2, 0)),
        (D, (2, 20)),
        (0x09, (12, 20)), // F
        (0x19, (8, 2)),   // V
        (0x2C, (1, 2)),   // Space
    ] {
        assert_eq!(depth(&shown, usage), wanted, "{usage:02X}");
    }
    assert_eq!(value(&shown, BRIGHTNESS), Some(70));
}

#[test]
fn an_older_wooting_reads_as_in_wootility() {
    const DEPTHS: [(&[u8], &[u8]); 5] = [
        (
            &[
                0x29, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A,
            ],
            &[1, 2, 2, 2, 2, 2, 2, 2, 15, 15, 10, 15, 15, 1],
        ),
        (
            &[
                0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30,
            ],
            &[1, 1, 1, 1, 1, 2, 15, 15, 15, 15, 15, 15, 15],
        ),
        (
            &[
                0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x28,
            ],
            &[15, 2, 2, 2, 12, 12, 15, 15, 15, 15, 15, 15, 1],
        ),
        (
            &[0xE1, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5],
            &[15, 10, 15, 10, 8, 15, 15, 15, 15, 15, 15, 15],
        ),
        (&[0xE0, 0xE3, 0xE2, 0x2C, 0xE6, 0xE4], &[15, 15, 15, 1, 15, 15]),
    ];
    // Escape, Backspace, Tab, Q, W, E, R, Enter, left Shift, Z, C, V, Space, 5: 0.15 mm.
    const RAPID: [u8; 14] = [
        0x29, 0x2A, 0x2B, 0x14, 0x1A, 0x08, 0x15, 0x28, 0xE1, 0x1D, 0x06, 0x19, 0x2C, 0x22,
    ];
    let (mut keyboard, _) = older();
    let shown = keyboard.read().unwrap();
    let mut on = 0;
    for (usages, presses) in DEPTHS {
        assert_eq!(usages.len(), presses.len());
        for (&usage, &press) in usages.iter().zip(presses) {
            let rapid = match usage {
                0x1E..=0x20 => 12,
                0x21 => 4,
                0x07 | 0x09 => 20,
                _ if RAPID.contains(&usage) => 2,
                _ => 0,
            };
            on += u32::from(rapid > 0);
            assert_eq!(depth(&shown, usage), (press, rapid), "{usage:02X}");
        }
    }
    // "Active on 20 keys".
    assert_eq!(on, 20);
}

#[test]
fn an_older_wooting_is_written_in_its_own_way() {
    let (mut keyboard, fake) = older();
    let before = fake.state().blocks.clone();
    let shown = keyboard.read().unwrap().depths;
    keyboard.set_depths(Some(&[set(A, 5, 0)])).unwrap();
    // One number changed, in the same field and the same form: 0.2 mm (13) is now 0.5 (32).
    let mut wanted = before.clone();
    let depths = wanted.get_mut(&(0, 0x31)).unwrap();
    let at = depths.windows(2).position(|pair| pair == [0xE1, 0x1A]).unwrap();
    depths[at + 1] = 0x40;
    assert_eq!(fake.state().blocks, wanted);
    assert_eq!(fake.state().written, [0x15]);
    keyboard.set_depths(Some(&[set(A, 2, 0)])).unwrap();
    assert_eq!(fake.state().blocks, before);
    // Rapid Trigger of one more key: the profile's own switch stays off, the others as they were.
    keyboard.set_depths(Some(&[set(A, 2, 4)])).unwrap();
    assert_eq!(fake.state().blocks[&(0, 0x27)], before[&(0, 0x27)]);
    let now = keyboard.read().unwrap().depths;
    for (before, after) in shown.iter().zip(&now) {
        let rapid = if after.key == number_of(A) { 4 } else { before.rapid };
        assert_eq!((after.press, after.rapid), (before.press, rapid));
    }
    // The same for every key: the profile alone says it.
    let all: Vec<KeyDepth> = now
        .iter()
        .map(|key| KeyDepth {
            press: 1,
            rapid: 0,
            ..*key
        })
        .collect();
    keyboard.set_depths(Some(&all)).unwrap();
    assert_eq!(fake.state().blocks[&(0, 0x27)][2..4], [0x08, 7]);
    assert_eq!(keyboard.read().unwrap().depths, all);
}

fn updated() -> (Wooting<SimulatedWooting>, SimulatedWooting) {
    let fake = SimulatedWooting::updated();
    let keyboard = Wooting::connect(fake.clone(), 0x1312, None).unwrap().without_waiting();
    (keyboard, fake)
}

fn bytes(hex: &str) -> Vec<u8> {
    hex.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

const WOOTILITY_DEPTHS: &str = "22 A2 01 08 A0 80 88 8E 04 08 A1 80 8C 9A 04 08 A2 80 8C 9A 04 08 A3 80 8C 9A 04 08 A4 80 8C 9A 04 \
    08 A5 80 8C 9A 04 08 A6 80 8C 9A 04 08 A7 80 8C 9A 04 08 AA 80 C0 80 05 08 AD 80 88 8E 04 08 C0 80 \
    88 8E 04 08 C1 80 88 8E 04 08 C2 80 88 8E 04 08 C3 80 88 8E 04 08 C4 80 88 8E 04 08 C5 80 8C 9A 04 \
    08 E1 80 8C 9A 04 08 E2 80 8C 9A 04 08 E3 80 8C 9A 04 08 E4 80 CC 9A 05 08 E5 80 CC 9A 05 08 EA 80 \
    E4 CC 05 08 ED 80 88 8E 04 08 82 81 C0 80 05 08 84 81 C0 80 05 08 85 81 B4 E6 04 08 A6 81 88 8E 04";

#[test]
fn an_updated_wooting_is_written_as_by_wootility() {
    let (mut keyboard, fake) = updated();
    let shown = keyboard.read().unwrap().depths;
    assert_eq!(shown, older().0.read().unwrap().depths);
    // The key right of L: 1.5 to 1.6 mm.
    keyboard.set_depths(Some(&[set(0x33, 16, 0)])).unwrap();
    assert_eq!(fake.state().blocks_written, [(0x1D, 1), (0x11, 1), (0x15, 1)]);
    let base = bytes("0A 14 08 98 B0 01 10 01 18 00 20 82 85 01 28 01 30 02 38 01 48 01");
    assert_eq!(fake.state().blocks[&(0, 0x27)], base);
    let depths = bytes(WOOTILITY_DEPTHS);
    assert_eq!(fake.state().blocks[&(0, 0x31)], depths);
    let rapid = fake.state().blocks[&(0, 0x3D)].clone();
    for part in [
        "12 04 08 D3 A6 01",                   // 77
        "12 04 08 A0 C0 01",                   // 128
        "12 0A 08 D3 A6 01 10 C9 91 01 18 01", // 77 and 35
        "12 0A 08 C6 8C 01 10 C9 91 01 18 01", // 25 and 35
    ] {
        let part = bytes(part);
        assert!(rapid.windows(part.len()).any(|some| some == part), "{part:02X?}");
    }
    let mut wanted = shown.clone();
    wanted.iter_mut().find(|key| key.key == number_of(0x33)).unwrap().press = 16;
    assert_eq!(keyboard.read().unwrap().depths, wanted);
    // From then on, only what changes is written.
    fake.state().blocks_written.clear();
    keyboard.set_depths(Some(&[set(0x33, 15, 0)])).unwrap();
    assert_eq!(fake.state().blocks_written, [(0x15, 1)]);
    assert_eq!(keyboard.read().unwrap().depths, shown);
}

/// The other settings kept in the block of the general depth.
#[test]
fn an_updated_wooting_never_mixes_two_ways_to_count() {
    let (mut keyboard, fake) = updated();
    let shown = keyboard.read().unwrap().depths;
    keyboard.set_option("tachyon", 0.into()).unwrap();
    assert_eq!(fake.state().written, [0x1D, 0x11, 0x15]);
    assert_eq!(keyboard.read().unwrap().depths, shown);
    let (mut keyboard, fake) = updated();
    keyboard.set_depths(None).unwrap();
    assert_eq!(fake.state().written, [0x1D, 0x11, 0x15]);
    assert!(keyboard.read().unwrap().depths.iter().all(|key| key.press == 15));
}

#[test]
fn a_backup_from_before_an_update_is_put_back_the_new_way() {
    let (mut before, _) = older();
    let shown = before.read().unwrap();
    let image = before.read_image().unwrap();
    let (mut keyboard, fake) = updated();
    keyboard.set_depths(Some(&[set(0x33, 5, 2)])).unwrap();
    keyboard.set_option(BRIGHTNESS, 20.into()).unwrap();
    assert!(keyboard.put_back(&image).unwrap() > 0);
    let now = keyboard.read().unwrap();
    assert_eq!(
        (now.depths, now.options, now.light),
        (shown.depths, shown.options, shown.light)
    );
    assert_eq!(fake.state().blocks[&(0, 0x31)][0], 0x22);
    assert_eq!(keyboard.put_back(&image).unwrap(), 0);
}

#[test]
fn a_light_goes_with_its_colours_and_is_then_kept() {
    let (mut keyboard, fake) = updated();
    keyboard.set_option(BRIGHTNESS, 49.into()).unwrap();
    // 0x7C or 0x7D, as when it was turned down in Wootility.
    assert_eq!(fake.state().blocks_written, [(0x16, 0), (0x0E, 0), (0x0F, 0)]);
    let requests = fake.state().requests.clone();
    assert_eq!(requests.iter().filter(|request| **request == 0x08).count(), 1);
}

#[test]
fn a_light_told_only_once_kept_is_a_success() {
    let (mut keyboard, fake) = older();
    keyboard.set_option(BRIGHTNESS, OptionValue::Number(50)).unwrap();
    assert_eq!(value(&keyboard.read().unwrap(), BRIGHTNESS), Some(50));
    // A light that never comes: what was sent and what is told are both said.
    fake.state().forgets = true;
    let error = keyboard
        .set_option(BRIGHTNESS, OptionValue::Number(20))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("did not keep what was written (32): sent 0A 12 08 33") && error.contains("told 0A 13 08 80"),
        "{error}"
    );
}

#[test]
fn a_wooting_keeps_its_finer_depths() {
    let (mut keyboard, fake) = eighty();
    // 0.15 mm everywhere, Rapid Trigger off: what changes is only the latter.
    let base = [0x0A, 0x08, 0x08, 0xE6, 0x84, 0x01, 0x20, 0x9A, 0x83, 0x01];
    fake.state().blocks.insert((0, 0x27), base.to_vec());
    let all: Vec<KeyDepth> = keyboard.read().unwrap().depths;
    let all: Vec<KeyDepth> = all.into_iter().map(|key| KeyDepth { rapid: 2, ..key }).collect();
    keyboard.set_depths(Some(&all)).unwrap();
    assert_eq!(fake.state().blocks[&(0, 0x27)][2..6], [0x08, 0xE6, 0x84, 0x01]);
    assert_eq!(depth(&keyboard.read().unwrap(), A), (all[0].press, 2));
}

#[test]
fn an_old_wooting_has_one_rapid_trigger() {
    let (_, fake) = eighty();
    fake.state().blocks.retain(|(_, request), _| *request != 0x3D);
    let mut keyboard = Wooting::connect(fake, 0x1310, None).unwrap();
    assert!(keyboard.set_depths(Some(&[set(A, 15, 2)])).is_err());
    keyboard.set_depths(Some(&[set(A, 5, 0)])).unwrap();
    let all: Vec<KeyDepth> = keyboard.read().unwrap().depths;
    let all: Vec<KeyDepth> = all.into_iter().map(|key| KeyDepth { rapid: 2, ..key }).collect();
    keyboard.set_depths(Some(&all)).unwrap();
    assert_eq!(depth(&keyboard.read().unwrap(), A), (5, 2));
}

#[test]
fn a_wooting_keeps_its_lights() {
    let (mut keyboard, fake) = eighty();
    let red = Rgb::new(255, 0, 0);
    let light = Light::Colours {
        everywhere: Rgb::BLACK,
        keys: vec![(number_of(A), red), (number_of(0x4F), red)],
    };
    for light in [
        light,
        Light::Breathing {
            colour: red,
            period_ms: 4000,
            brightness: 100,
        },
        Light::Cycle {
            period_ms: 4000,
            brightness: 100,
        },
        Light::Wave {
            period_ms: 4000,
            brightness: 100,
            direction: Direction::Right,
        },
        Light::Off,
    ] {
        fake.state().requests.clear();
        keyboard.set_light(&light).unwrap();
        assert!(fake.state().requests.contains(&0x08), "not kept");
        assert_eq!(keyboard.read().unwrap().light, Some(light));
    }
    // Lit again, as bright as it goes.
    keyboard
        .set_light(&Light::Cycle {
            period_ms: 4000,
            brightness: 100,
        })
        .unwrap();
    assert_eq!(value(&keyboard.read().unwrap(), BRIGHTNESS), Some(100));
}

#[test]
fn wooting_options_are_written_and_read_again() {
    let (mut keyboard, fake) = eighty();
    for (id, wanted) in [
        ("tachyon", 1),
        ("invert-num-lock", 1),
        ("debounce-filter", 0),
        ("lights-off-minutes", 30),
        ("lights-sleep", 0),
        (BRIGHTNESS, 40),
        ("opposite-left-right", 1),
        ("opposite-up-down", 3),
        ("opposite-left-right", 0),
        (PROFILE, 3),
    ] {
        keyboard.set_option(id, wanted.into()).unwrap();
        assert_eq!(value(&keyboard.read().unwrap(), id), Some(wanted), "{id}");
    }
    assert_eq!(
        value(&keyboard.read().unwrap(), "tachyon"),
        Some(0),
        "of profile 1 only"
    );
    assert!(keyboard.set_option("lights-off-minutes", 0.into()).is_err());
    assert!(keyboard.set_option("nothing", 1.into()).is_err());
    fake.state().forgets = true;
    assert!(keyboard.set_option("tachyon", 1.into()).is_err());
}

#[test]
fn other_advanced_keys_are_left_alone() {
    let (mut keyboard, fake) = eighty();
    // Eleven keys with several actions (more than one part), the last on W.
    let item = |key: u8| vec![0x0A, 8, 0x0A, 2, 0x08, 7, 0x40, key, 0x48, 0];
    let items: Vec<u8> = (0..10).chain([2 << 5 | 2]).flat_map(item).collect();
    fake.state().blocks.insert((0, 0x34), items.clone());
    let shown = keyboard.read().unwrap();
    assert_eq!(value(&shown, "opposite-up-down"), None);
    keyboard.set_option("opposite-left-right", 4.into()).unwrap();
    assert!(fake.state().blocks[&(0, 0x34)].starts_with(&items));
    keyboard.set_option("opposite-left-right", 0.into()).unwrap();
    assert_eq!(fake.state().blocks[&(0, 0x34)], items);
}

#[test]
fn a_wooting_gets_its_backup_back() {
    let (mut keyboard, fake) = eighty();
    let before = fake.state().blocks.clone();
    let image = keyboard.read_image().unwrap();
    assert_eq!(image.pieces.len(), 4 * 7 + 1);
    keyboard.set_depths(Some(&[set(A, 5, 2)])).unwrap();
    keyboard.set_light(&Light::Off).unwrap();
    keyboard.set_option("opposite-left-right", 1.into()).unwrap();
    // The general depths too: a key with Rapid Trigger turns it on there.
    assert_eq!(keyboard.put_back(&image).unwrap(), 5);
    assert_eq!(fake.state().blocks, before);
    assert_eq!(keyboard.put_back(&image).unwrap(), 0);
}

#[test]
fn a_keyboard_that_sleeps_says_nothing() {
    let (mut keyboard, fake) = eighty();
    fake.state().asleep = true;
    assert!(crate::small_makers::is_silence(&keyboard.read().unwrap_err()));
    let (mut keyboard, fake) = k2_he();
    fake.state().asleep = true;
    assert!(crate::small_makers::is_silence(&keyboard.read().unwrap_err()));
}

#[test]
fn a_keychron_he_tells_its_settings() {
    let (mut keyboard, _) = k2_he();
    assert_eq!((keyboard.name(), keyboard.firmware()), ("K2 HE", Some("v1.0.1")));
    let shown = keyboard.read().unwrap();
    assert_eq!(value(&shown, PROFILE), Some(1));
    assert_eq!(value(&shown, "light-effect"), Some(10));
    assert_eq!(value(&shown, "light-speed"), Some(50));
    assert_eq!((depth(&shown, A), shown.light), ((20, 0), None));
    // Every key but Fn, each once, where a PC has it.
    assert_eq!(shown.depths.len(), 82);
    assert!(shown.jobs.iter().all(|job| job.job == Job::Own));
}

#[test]
fn keychron_depths_are_by_key_and_by_profile() {
    let (mut keyboard, fake) = k2_he();
    let before = fake.state().depths.clone();
    let image = keyboard.read_image().unwrap();
    keyboard.set_depths(Some(&[set(A, 5, 2), set(D, 1, 0)])).unwrap();
    let shown = keyboard.read().unwrap();
    // No less than the shortest press of this model.
    assert_eq!(
        (depth(&shown, A), depth(&shown, D), depth(&shown, W)),
        ((5, 2), (2, 0), (20, 0))
    );
    assert_eq!(fake.state().depths[1], before[1]);
    assert!(
        fake.state()
            .requests
            .iter()
            .any(|request| request[..3] == [0xA9, 0x1F, 0])
    );
    keyboard.set_option(PROFILE, 2.into()).unwrap();
    assert_eq!(depth(&keyboard.read().unwrap(), A), (20, 0));
    assert_eq!(keyboard.put_back(&image).unwrap(), 1);
    keyboard.set_option(PROFILE, 1.into()).unwrap();
    assert_eq!(depth(&keyboard.read().unwrap(), A), (20, 0));
    keyboard.set_depths(Some(&[set(A, 5, 2)])).unwrap();
    keyboard.set_depths(None).unwrap();
    assert_eq!(depth(&keyboard.read().unwrap(), A), (20, 0));
}

#[test]
fn a_keychrons_wiring_is_found() {
    let (mut keyboard, _) = v1();
    let shown = keyboard.read().unwrap();
    assert!(shown.depths.is_empty());
    let alone = shown.jobs.iter().filter(|job| job.layer == Layer::Alone);
    // 82 keys and the two ways of the knob.
    assert_eq!(alone.count(), 84);
}

#[test]
fn a_keychron_whose_wiring_is_unsure_is_left_alone() {
    let fake = SimulatedKeychron::with_knob(0x0399);
    for layer in &mut fake.state().layers {
        layer.fill(0);
    }
    assert!(Keychron::connect(fake, 0x0399, None, None).is_err());
}

#[test]
fn keychron_keys_change_for_windows_only() {
    let (mut keyboard, fake) = v1();
    let before = fake.state().layers.clone();
    let image = keyboard.read_image().unwrap();
    keyboard.remember(image.clone());
    let job = |keyboard: &mut Keychron<SimulatedKeychron>, layer, key| {
        let shown = keyboard.read().unwrap();
        shown
            .jobs
            .iter()
            .find(|job| (job.layer, job.key) == (layer, key))
            .map(|job| job.job)
    };
    let (caps, one) = (number_of(0x39), number_of(0x1E));
    let copy = Remap::Key {
        usage: 0x06,
        modifiers: 1,
    };
    let right = Remap::Key {
        usage: 0xE4,
        modifiers: 0x10,
    };
    let louder = Remap::Media(0xE9);
    for (layer, key, to) in [
        (Layer::Alone, caps, copy),
        (Layer::Alone, caps, right),
        (Layer::WithFn, one, louder),
        (Layer::WithFn, KNOB_LEFT, Remap::Nothing),
    ] {
        keyboard.remap(layer, key, Some(to)).unwrap();
        assert_eq!(job(&mut keyboard, layer, key), Some(Job::Other(to)));
    }
    assert_eq!(fake.state().layers[..2], before[..2]);
    keyboard.remap(Layer::WithFn, one, None).unwrap();
    assert_eq!(fake.state().layers[3], before[3]);
    keyboard.put_back(&image).unwrap();
    assert_eq!(fake.state().layers, before);
    assert!(keyboard.remap(Layer::Alone, caps, Some(Remap::Mouse(1))).is_err());
}

#[test]
fn a_keychron_keeps_its_lights() {
    let (mut keyboard, fake) = v1();
    let red = Rgb::new(255, 0, 0);
    let light = Light::Reactive { colour: red };
    keyboard.set_light(&light).unwrap();
    assert_eq!(keyboard.read().unwrap().light, Some(light));
    assert!(fake.state().requests.iter().any(|request| request[..2] == [0x09, 3]));
    keyboard.set_option("light-effect", 7.into()).unwrap();
    assert_eq!(keyboard.read().unwrap().light, None);
    keyboard.set_light(&Light::Off).unwrap();
    assert_eq!(keyboard.read().unwrap().light, Some(Light::Off));
}

#[test]
fn behind_a_receiver_the_keyboard_says_who_it_is() {
    let fake = SimulatedKeychron::hall_effect();
    let mut keyboard = Keychron::connect(fake, 0xD030, Some("Keychron Link "), None).unwrap();
    assert_eq!(keyboard.name(), "Keyboard 0E20");
    assert_eq!(keyboard.read().unwrap().travel, 33);
}

#[test]
fn another_maker_s_keyboard_is_set_as_via_does() {
    let fake = SimulatedKeychron::via();
    let mut keyboard = Keychron::connect_via(fake.clone(), (0xFFFE, 0x0005), None, None).unwrap();
    assert_eq!((keyboard.maker(), keyboard.name()), ("MonsGeek", "M1"));
    let before = fake.state().layers.clone();
    let image = keyboard.read_image().unwrap();
    keyboard.remember(image.clone());
    let (a, copy) = (
        number_of(0x04),
        Remap::Key {
            usage: 0x06,
            modifiers: 1,
        },
    );
    for (layer, number) in [(Layer::Alone, 0), (Layer::WithFn, 1)] {
        keyboard.remap(layer, a, Some(copy)).unwrap();
        assert_eq!(fake.state().layers[number][49], 0x0106);
    }
    // Opened again, it still knows which key it was.
    let mut again = Keychron::connect_via(fake.clone(), (0xFFFE, 0x0005), None, None).unwrap();
    again.remember(image.clone());
    again.remap(Layer::Alone, a, None).unwrap();
    assert_eq!(fake.state().layers[0], before[0]);
    keyboard.set_option(BRIGHTNESS, 77.into()).unwrap();
    // It comes back a little lower.
    assert_eq!(keyboard.read().unwrap().options[0].value.number(), Some(76));
    let wave = Light::Wave {
        period_ms: 4000,
        brightness: 100,
        direction: Direction::Right,
    };
    keyboard.set_light(&wave).unwrap();
    assert_eq!(keyboard.read().unwrap().light, Some(wave));
    // The fourth of this model.
    assert_eq!(fake.state().lights[1][0], 4);
    keyboard.set_option("light-effect", 412.into()).unwrap();
    assert_eq!(fake.state().lights[1][0], 3);
    keyboard.put_back(&image).unwrap();
    assert_eq!(fake.state().layers, before);
}

#[test]
fn a_nuphy_uses_the_layers_of_windows() {
    let fake = SimulatedKeychron::with_knob(0x3246);
    // Option then Command, then for Windows the other way round.
    fake.state().layers[0][81..83].copy_from_slice(&[0xE2, 0xE3]);
    let name = Some("NuPhy Air75 V2");
    let mut keyboard = Keychron::connect_via(fake.clone(), (0x19F5, 0x3246), name, None).unwrap();
    assert_eq!((keyboard.maker(), keyboard.name()), ("NuPhy", "Air75 V2"));
    let shown = keyboard.read().unwrap();
    assert!(!shown.options.iter().any(|option| option.id == "light-effect"));
    keyboard
        .remap(Layer::Alone, number_of(0x04), Some(Remap::Nothing))
        .unwrap();
    assert_eq!(fake.state().layers[2][49], 0);
}

#[test]
fn only_the_recent_firmware_of_a_wooting_is_changed() {
    assert!(eighty().0.can_change() && updated().0.can_change());
    assert!(!older().0.can_change());
}

fn picture(live: &Live, light: &Light, ms: u64) -> Vec<(u8, Rgb)> {
    crate::drawn_lights::on_keys(&live.lights.keys, light, ms)
}

const RED: Light = Light::Colours {
    everywhere: Rgb::new(255, 0, 0),
    keys: Vec::new(),
};

fn scene() -> Light {
    Light::Painted {
        scene: rigsapp_core::light_show::Painted::new(rigsapp_core::light_show::scene("code").unwrap()),
        period_ms: 3000,
        brightness: 100,
    }
}

#[test]
fn a_wooting_shows_the_colours_of_a_program_and_keeps_nothing() {
    let (mut keyboard, fake) = eighty();
    let live = keyboard.live().unwrap();
    assert!(live.lights.accepts(&scene()) && !live.by_itself);
    let before = fake.state().blocks.clone();
    let own = keyboard.own_light().unwrap();
    keyboard.lend().unwrap();
    let (first, second) = (picture(&live, &RED, 0), picture(&live, &scene(), 900));
    keyboard.show_live(&RED, &first, &[]).unwrap();
    let colours = fake.state().live.clone().unwrap();
    // Red as Wooting counts it, on A: the fourth row, the second column.
    assert_eq!(colours[2 * (3 * 21 + 1)..][..2], [0x00, 0xF8]);
    keyboard.show_live(&scene(), &second, &first).unwrap();
    let state = fake.state().clone();
    assert_ne!(state.live, Some(colours));
    assert_eq!((state.blocks, state.written), (before, Vec::new()));
    keyboard.take_back(&own).unwrap();
    assert_eq!(fake.state().live, None);
    // An older firmware is only read.
    assert!(older().0.live().is_none());
}

/// Nothing that writes in the memory of a Keychron or VIA keyboard.
fn keeps_nothing(fake: &SimulatedKeychron) {
    for request in &fake.state().requests {
        assert!(
            !matches!(request[..2], [0x05 | 0x09 | 0x13 | 0x15, _] | [0xA8, 0x02]),
            "{request:02X?}"
        );
    }
}

#[test]
fn a_keychron_shows_colours_key_by_key_and_keeps_nothing() {
    let fake = SimulatedKeychron::with_key_colours(0x0313);
    fake.state().lights = [[90, 0], [10, 0], [127, 0], [33, 200]];
    let before = fake.state().clone();
    let mut keyboard = Keychron::connect(fake.clone(), 0x0313, Some("Keychron V1"), None).unwrap();
    let live = keyboard.live().unwrap();
    assert!(live.lights.accepts(&scene()) && !live.by_itself);
    let own = keyboard.own_light().unwrap();
    keyboard.lend().unwrap();
    // The colours of its keys: the last but one of its effects.
    assert_eq!(fake.state().lights[..2], [[255, 0], [24, 0]]);
    assert_eq!(fake.state().colours_way, 0);
    let first = picture(&live, &RED, 0);
    keyboard.show_live(&RED, &first, &[]).unwrap();
    // A: the fourth row, the second column.
    assert_eq!(fake.state().key_colours[49], [0, 255, 255]);
    // Only what changes is sent.
    fake.state().requests.clear();
    keyboard.show_live(&RED, &first, &first).unwrap();
    assert!(fake.state().requests.is_empty());
    keyboard.take_back(&own).unwrap();
    let after = fake.state().clone();
    assert_eq!(
        (after.lights, after.key_colours, after.colours_way),
        (before.lights, before.key_colours, before.colours_way)
    );
    keeps_nothing(&fake);
    // Behind its receiver, no picture.
    let radio = SimulatedKeychron::with_key_colours(0xD030);
    if let Ok(keyboard) = Keychron::connect(radio, 0xD030, Some("Keychron V1"), None) {
        assert!(keyboard.live().is_none_or(|live| live.by_itself));
    }
}

#[test]
fn an_older_keychron_lends_its_own_effects() {
    let (mut keyboard, fake) = v1();
    let before = fake.state().lights;
    let live = keyboard.live().unwrap();
    assert!(live.by_itself && live.hides_own && !live.lights.accepts(&scene()));
    let own = keyboard.own_light().unwrap();
    keyboard.lend().unwrap();
    let breathing = Light::Breathing {
        colour: Rgb::new(255, 0, 0),
        period_ms: 4000,
        brightness: 100,
    };
    assert!(live.lights.accepts(&breathing));
    keyboard.show_live(&breathing, &[], &[]).unwrap();
    assert_eq!(keyboard.read().unwrap().light, Some(breathing));
    keyboard.take_back(&own).unwrap();
    assert_eq!(fake.state().lights, before);
    keeps_nothing(&fake);
}
