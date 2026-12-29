use std::time::Duration;

use super::buttons::BUTTONS;
use super::models::{Link, MODELS, Sensor, model};
use super::*;
use crate::color::Rgb;
use crate::fake::SimulatedRival;
use crate::logitech_hidpp20::options::DeviceOption;
use crate::logitech_hidpp20::{Light, LightKind};
use crate::razer::{Remap, Special};

fn open(simulated: SimulatedRival, product_id: u16) -> Result<Mouse<SimulatedRival>, Error> {
    let (model, link) = model(product_id).unwrap();
    Mouse::with_pause(simulated, model, link, Duration::ZERO)
}

fn mouse(product_id: u16) -> Mouse<SimulatedRival> {
    open(SimulatedRival::new(product_id), product_id).unwrap()
}

/// What is sent when a setting changes on a new mouse.
fn sent(product_id: u16, id: &str, value: i32) -> Vec<u8> {
    let mut mouse = mouse(product_id);
    let mut options = mouse.factory_options();
    mouse.set_option(&mut options, id, value.into()).unwrap();
    assert_eq!(mouse.transport.told.len(), 1);
    mouse.transport.told.remove(0)
}

#[test]
fn sensors_write_their_dpi_as_documented() {
    let core = |dpi| Sensor::TrueMoveCore.code(dpi);
    assert_eq!(
        [core(200), core(800), core(1600), core(8500)],
        [Some(4), Some(0x12), Some(0x24), Some(0xC5)]
    );
    let air = |dpi| Sensor::TrueMoveAir.code(dpi);
    assert_eq!(
        [air(100), air(200), air(800), air(18_000)],
        [Some(0), Some(2), Some(9), Some(214)]
    );
    assert_eq!((core(100), air(150), air(18_100)), (None, None, None));
    assert_eq!(Sensor::Fifties.code(800), Some(16));
    // Every value a slider can reach has a code.
    for sensor in [Sensor::TrueMoveCore, Sensor::TrueMoveAir, Sensor::Fifties] {
        let (least, most, step) = sensor.range();
        assert!(
            (least..=most)
                .step_by(step as usize)
                .all(|dpi| sensor.code(dpi).is_some())
        );
    }
}

#[test]
fn dpi_steps_go_together_with_the_one_being_set() {
    // Aerox 3: counted from 1. Aerox 5: from 0.
    assert_eq!(sent(0x1836, "dpi-step-2", 800), [0x2D, 2, 2, 0x12, 0x12]);
    assert_eq!(sent(0x1850, "dpi-step-1", 800), [0x2D, 5, 0, 9, 9, 0x0D, 0x1B, 0x26]);
    assert_eq!(sent(0x1824, "dpi-steps", 1), [0x0B, 0, 1, 1, 0x12]);
    assert_eq!(sent(0x1870, "dpi-first", 2), [0x34, 2, 1, 0x12, 0x12, 0x24, 0x24]);
    assert_eq!(sent(0x1872, "dpi-first", 1), [0x2C, 2, 1, 9, 0x12, 0, 0, 0, 9, 0x12]);
    assert_eq!(sent(0x182E, "dpi-steps", 2), [0x61, 2, 0, 8, 0, 16]);
    let wide = sent(0x1892, "dpi-step-1", 26_000);
    assert_eq!(wide[..8], [0x2D, 5, 0, 0x90, 0x65, 0x90, 0x65, 0]);
}

#[test]
fn a_step_more_or_less_keeps_the_others() {
    let mut mouse = mouse(0x1836);
    let mut options = mouse.factory_options();
    let ids = |options: &[DeviceOption]| options.iter().map(|option| option.id.clone()).collect::<Vec<_>>();
    let before = ids(&options);
    assert_eq!(before[..4], ["dpi-steps", "dpi-step-1", "dpi-step-2", "dpi-first"]);
    mouse.set_option(&mut options, "dpi-first", 2.into()).unwrap();
    mouse.set_option(&mut options, "dpi-steps", 4.into()).unwrap();
    assert_eq!(options[4].value, 6400.into());
    mouse.set_option(&mut options, "dpi-steps", 1.into()).unwrap();
    assert_eq!(options[2].value, 1.into(), "it starts with a step that is there");
    mouse.set_option(&mut options, "dpi-steps", 2.into()).unwrap();
    assert_eq!(ids(&options), before);
}

#[test]
fn other_settings_have_a_command_each() {
    assert_eq!(sent(0x1836, "report-rate", 125), [0x2B, 4]);
    assert_eq!(sent(0x183A, "report-rate", 125), [0x2B, 3]);
    assert_eq!(sent(0x1830, "report-rate", 500), [0x17, 1]);
    assert_eq!(sent(0x1892, "wireless-rate", 4000), [0x2B, 0, 2]);
    assert_eq!(sent(0x1880, "report-rate", 4000), [0x2C, 0, 1]);
    assert_eq!(sent(0x1836, "brightness", 50), [0x23, 50]);
    assert_eq!(sent(0x183C, "brightness", 50), [0x23, 0x19]);
    assert_eq!(sent(0x182E, "brightness", 100), [0x5F, 0, 1]);
    assert_eq!(
        sent(0x183A, "lights-dim-seconds", 1200),
        [0x23, 15, 1, 0, 0, 0x80, 0x4F, 0x12]
    );
    assert_eq!(sent(0x183A, "auto-sleep", 60), [0x29, 0x60, 0xEA]);
}

#[test]
fn refused_values_send_nothing() {
    let mut mouse = mouse(0x1836);
    let mut options = mouse.factory_options();
    for (id, value) in [
        ("dpi-step-1", 9000),
        ("dpi-step-3", 800),
        ("report-rate", 8000),
        ("auto-sleep", 60),
    ] {
        assert!(mouse.set_option(&mut options, id, value.into()).is_err(), "{id}");
    }
    assert!(mouse.transport.told.is_empty());
    assert_eq!(options, mouse.factory_options());
}

#[test]
fn a_mouse_that_comes_back_gets_each_command_once() {
    let mut mouse = mouse(0x1838);
    let mut options = mouse.factory_options();
    let wanted = [
        ("dpi-step-6", 800),
        ("auto-sleep", 120),
        ("dpi-first", 1),
        ("dpi-step-2", 1000),
        ("brightness", 20),
        ("dpi-steps", 2),
    ]
    .map(|(id, value)| (id.to_owned(), value.into()));
    let refused = mouse.give_options(&mut options, &wanted);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].0, "dpi-step-6");
    let told = &mouse.transport.told;
    let commands: Vec<u8> = told.iter().map(|command| command[0]).collect();
    assert_eq!(commands, [0x2D, 0x23, 0x29]);
    assert_eq!(told[0], [0x2D, 2, 0, 4, 0x0B]);
}

const RED: Rgb = Rgb::new(255, 0, 0);
const PINK: Rgb = Rgb::new(9, 8, 7);

fn shown(product_id: u16, light: &Light) -> Vec<Vec<u8>> {
    let mut mouse = mouse(product_id);
    mouse.show_light(light).unwrap();
    mouse.transport.told
}

#[test]
fn lights_are_painted_the_way_of_each_mouse() {
    let light = |number| Light::Colours {
        everywhere: PINK,
        keys: vec![(number, RED)],
    };
    assert_eq!(
        shown(0x1836, &light(221)),
        [vec![0x26], vec![0x21, 7, 9, 8, 7, 255, 0, 0, 9, 8, 7]]
    );
    let five = shown(0x183C, &light(211));
    assert_eq!(five[1][..9], [0x21, 0xFF, 3, 255, 0, 0, 9, 8, 7]);
    assert_eq!(five[1].len(), 33);
    let three = shown(0x1824, &light(210));
    assert_eq!(
        (&three[0], &three[4]),
        (&vec![6, 0, 4], &vec![5, 0, 4, 255, 0, 0, 0x64])
    );
    assert_eq!(shown(0x1838, &light(222))[3], [0x21, 1, 2, 255]);
    let all = Light::Colours {
        everywhere: PINK,
        keys: Vec::new(),
    };
    let prime = shown(0x182E, &all);
    assert_eq!(
        (prime.len(), prime[0].len(), &prime[0][..5]),
        (1, 21, &[0x62, 1, 9, 8, 7][..])
    );
    assert_eq!(shown(0x184D, &all), [[0x21, 0, 9, 8, 7]]);
}

#[test]
fn effects_and_what_a_new_mouse_shows() {
    let cycle = Light::Cycle {
        period_ms: 1000,
        brightness: 100,
    };
    assert_eq!(shown(0x1836, &cycle), [vec![0x26], vec![0x22, 7]]);
    assert_eq!(shown(0x1824, &cycle), [[6]]);
    assert_eq!(
        shown(0x1850, &Light::Reactive { colour: PINK }),
        [[0x26, 1, 0, 9, 8, 7]]
    );
    let mut mouse = mouse(0x1824);
    assert!(mouse.show_light(&Light::Reactive { colour: PINK }).is_err());
    assert!(!mouse.lights().unwrap().kinds().contains(&LightKind::Reactive));
    mouse.show_factory_light().unwrap();
    assert_eq!(mouse.transport.told[1], [5, 0, 1, 255, 0, 0, 0x64]);
    assert!(self::mouse(0x1830).lights().is_none());
}

#[test]
fn buttons_are_told_all_together() {
    let mut mouse = mouse(0x1850);
    assert_eq!(mouse.remappable().len(), 9);
    let jobs = [
        (
            BUTTONS + 4,
            Remap::Key {
                usage: 0x68,
                modifiers: 0,
            },
        ),
        (BUTTONS + 6, Remap::Nothing),
        (BUTTONS + 19, Remap::Special(Special::DpiCycle)),
        (BUTTONS + 20, Remap::Media(0xCD)),
        (BUTTONS + 21, Remap::Key { usage: 0, modifiers: 2 }),
    ];
    mouse.set_jobs(&jobs).unwrap();
    let field = |at: usize| mouse.transport.told[0][1 + 5 * at..][..2].to_vec();
    assert_eq!((field(0), field(1)), (vec![1, 0], vec![2, 0]));
    assert_eq!((field(3), field(5)), (vec![0x51, 0x68], vec![0, 0]));
    assert_eq!(
        (field(6), field(7), field(8)),
        (vec![0x30, 0], vec![0x61, 0xCD], vec![0x51, 0xE1])
    );
    assert_eq!(field(9), [0x31, 0]);
    let both = Remap::Key { usage: 4, modifiers: 1 };
    assert!(mouse.set_jobs(&[(BUTTONS + 4, both)]).is_err());
    let mut old = self::mouse(0x1824);
    old.set_jobs(&[(BUTTONS + 5, Remap::Key { usage: 4, modifiers: 0 })])
        .unwrap();
    assert_eq!(
        old.transport.told[0],
        [7, 0, 1, 0, 2, 0, 3, 0, 4, 0, 0x33, 4, 0x30, 0, 0x31, 0, 0x32]
    );
}

#[test]
fn a_mouse_always_keeps_a_left_click() {
    let mut mouse = mouse(0x1836);
    assert!(mouse.set_jobs(&[(BUTTONS + 1, Remap::Mouse(2))]).is_err());
    assert!(mouse.transport.told.is_empty());
    let swapped = [(BUTTONS + 1, Remap::Mouse(2)), (BUTTONS + 2, Remap::Mouse(1))];
    mouse.set_jobs(&swapped).unwrap();
}

#[test]
fn batteries_are_read_and_a_mouse_away_is_silent() {
    for (product_id, percent) in [(0x1838, 80), (0x183A, 80), (0x1830, 80), (0x1890, 80)] {
        let status = mouse(product_id).battery().unwrap().unwrap();
        assert_eq!(status.level, BatteryLevel::Percent(percent), "{product_id:04X}");
    }
    let mut full = SimulatedRival::new(0x1838);
    (full.percent, full.charging) = (100, true);
    let status = open(full, 0x1838).unwrap().battery().unwrap().unwrap();
    assert_eq!(
        (status.level, status.charging),
        (BatteryLevel::Percent(100), Charging::Full)
    );
    for product_id in [0x1838, 0x1830] {
        let mut off = SimulatedRival::new(product_id);
        off.off = true;
        assert!(is_silence(&open(off, product_id).err().unwrap()));
    }
    assert_eq!(mouse(0x1836).battery().unwrap(), None);
}

#[test]
fn a_rival_pro_keeps_what_goes_with_its_steps() {
    let step = |dpi: u16, lift: u8| {
        let [low, high] = dpi.to_le_bytes();
        [low, high, low, high, lift, lift + 1]
    };
    let mut simulated = SimulatedRival::new(0x1880);
    simulated.steps = [3, 1].to_vec();
    for dpi in [400, 850, 1600, 0, 0] {
        simulated.steps.extend(step(dpi, 5));
    }
    let mut mouse = open(simulated, 0x1880).unwrap();
    let mut options = mouse.factory_options();
    assert_eq!(
        (options[0].value, options[2].value, options[4].value),
        (3.into(), 850.into(), 2.into())
    );
    mouse.set_option(&mut options, "dpi-step-1", 500.into()).unwrap();
    let told = &mouse.transport.told[0];
    assert_eq!(told[..3], [0x34, 3, 0]);
    assert_eq!((&told[3..9], &told[9..15]), (&step(500, 5)[..], &step(850, 5)[..]));
    // One that says nothing of the kind is shown as new.
    let silent = self::mouse(0x1880);
    assert_eq!(silent.factory_options()[0].value, 5.into());
}

#[test]
fn nothing_permanent_can_be_sent() {
    for model in MODELS {
        for &(product_id, _) in model.products {
            let mut mouse = mouse(product_id);
            // Keep for good, light when plugged in, firmware, reset, pairing…
            for command in [
                0x01, 0x08, 0x09, 0x10, 0x11, 0x27, 0x41, 0x49, 0x51, 0x59, 0x67, 0x90, 0xC1,
            ] {
                // The colours of a Rival 300: its command to keep them is another one.
                if command == 0x08 && model.name == "Rival 300" {
                    continue;
                }
                let refused = mouse.send(&[command, 0]);
                assert!(refused.is_err(), "{} takes {command:02X}", model.name);
                assert!(mouse.tell_feature(&[command, 0]).is_err());
            }
            assert!(mouse.transport.told.is_empty());
        }
    }
}

#[test]
fn each_number_is_one_mouse() {
    let mut numbers: Vec<u16> = MODELS
        .iter()
        .flat_map(|model| model.products)
        .map(|(id, _)| *id)
        .collect();
    let count = numbers.len();
    numbers.sort_unstable();
    numbers.dedup();
    assert_eq!(numbers.len(), count);
    for model in MODELS {
        // A receiver is told apart by the bit it wants, that a command must not already have.
        let by_radio = model.products.iter().any(|(_, link)| *link == Link::Receiver);
        assert!(!by_radio || model.dpi.command[0] & RADIO == 0, "{}", model.name);
    }
}

#[test]
fn older_mice_have_two_speeds_told_apart() {
    assert_eq!(sent(0x1702, "dpi-step-2", 4000), [3, 2, 1]);
    assert_eq!(sent(0x1729, "dpi-step-1", 800), [3, 1, 0x12]);
    assert_eq!(sent(0x1710, "dpi-step-1", 800), [3, 1, 16]);
    assert_eq!(sent(0x1720, "dpi-step-2", 12_000), [0x53, 0, 2, 0x77, 0, 0x42]);
    assert_eq!(sent(0x1724, "dpi-step-1", 800), [3, 0, 1, 7, 0, 0x42]);
    assert_eq!(sent(0x1726, "dpi-step-1", 800), [0x15, 1, 7]);
    assert_eq!(sent(0x1369, "dpi-step-1", 5670), [3, 1, 63]);
    // Three speeds: a bit each, starting with the second.
    let mut ten = mouse(0x1832);
    let mut options = ten.factory_options();
    ten.set_option(&mut options, "dpi-steps", 3.into()).unwrap();
    ten.set_option(&mut options, "dpi-first", 2.into()).unwrap();
    assert_eq!(ten.transport.told[1], [0x55, 0, 7, 2, 8, 0, 16, 0, 24]);
    let mut old = mouse(0x1702);
    let mut options = old.factory_options();
    assert!(old.set_option(&mut options, "dpi-step-1", 800.into()).is_err());
    assert!(old.set_option(&mut options, "dpi-steps", 3.into()).is_err());
    // Both speeds when it comes back.
    let wanted = [("dpi-step-1".to_owned(), 500.into())];
    assert!(old.give_options(&mut options, &wanted).is_empty());
    assert_eq!(old.transport.told, [[3, 1, 7], [3, 2, 2]]);
}

#[test]
fn older_mice_sleep_and_light_up_their_own_way() {
    assert_eq!(sent(0x172B, "auto-sleep", 600), [0x2B, 1, 1, 0, 0, 0, 0x58, 2]);
    assert_eq!(sent(0x1369, "brightness", 67), [5, 1, 3]);
    assert_eq!(sent(0x1369, "light-effect", 1001), [7, 1, 1]);
    let breathing = Light::Breathing {
        colour: PINK,
        period_ms: 4000,
        brightness: 100,
    };
    assert_eq!(
        shown(0x1702, &breathing),
        [vec![7, 0, 1], vec![5, 0, 9, 8, 7], vec![7, 0, 3]]
    );
    assert_eq!(
        shown(0x1710, &Light::Off),
        [vec![7, 1, 1], vec![7, 2, 1], vec![8, 1], vec![8, 2]]
    );
}

#[test]
fn gradients_go_through_their_colours() {
    let all = Light::Colours {
        everywhere: PINK,
        keys: vec![(210, RED)],
    };
    let still = shown(0x1720, &all);
    assert_eq!((still.len(), still[0].len()), (2, 2 + 26 + 7));
    assert_eq!(
        (&still[0][..5], still[0][19], still[0][27]),
        (&[0x5B, 0, 0, 0xE8, 3][..], 1, 1)
    );
    assert_eq!(still[0][28..], [255, 0, 0, 255, 0, 0, 0]);
    let breathing = Light::Breathing {
        colour: RED,
        period_ms: 3000,
        brightness: 100,
    };
    let long = shown(0x1724, &breathing);
    assert_eq!((long.len(), long[7][2], long[7][7]), (8, 7, 7));
    assert_eq!(long[0][30..], [0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 127, 0, 0, 0, 128]);
    let stages = shown(0x1700, &breathing);
    assert_eq!(stages[1][..11], [5, 0, 1, 0x1D, 1, 2, 0x31, 0x51, 0xFF, 0xC8, 0]);
    // 255 more in 1500 ms, then as much less.
    assert_eq!(
        stages[1][11..27],
        [0, 0, 3, 0, 0, 0, 0xDC, 5, 1, 0, 0xFD, 0, 0, 0, 0xDC, 5]
    );
    assert_eq!(stages[1].len(), 2 + 139 + 6 + 2 + 4 + 6 + 4);
    assert_eq!(stages[1][159..], [2, 0, 0xB8, 0x0B]);
    assert!(mouse(0x1700).lights().unwrap().is_paced());
}

#[test]
fn older_buttons_keep_the_keys_they_type() {
    let job = [(BUTTONS + 5, Remap::Key { usage: 4, modifiers: 0 })];
    let mut raw = mouse(0x1369);
    raw.set_jobs(&job).unwrap();
    assert_eq!(
        raw.transport.told[0][14..],
        [0x10, 4, 0, 0x10, 0x4B, 0, 0x10, 0x4E, 0, 0x30]
    );
    let mut old = mouse(0x170E);
    old.set_jobs(&job).unwrap();
    let told = &old.transport.told[0];
    assert_eq!((told.len(), &told[..2]), (2 + 15 * 5, &[0x31, 0][..]));
    assert_eq!((told[2 + 0x14], told[2 + 0x37], told[2 + 0x46]), (0x51, 0x33, 8));
}
