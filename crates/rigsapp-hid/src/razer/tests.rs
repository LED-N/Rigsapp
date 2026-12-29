use super::buttons::{BUTTONS, HYPERSHIFT, KEYS};
use super::keys::Layout;
use super::*;
use crate::color::Rgb;
use crate::fake::SimulatedRazer;
use crate::logitech_hidpp20::options::{DeviceOption, OptionKind};
use crate::logitech_hidpp20::{Direction, Light};

const BASILISK_V3: u16 = 0x0099;
const BASILISK_V4_PRO: u16 = 0x00E3;
const VIPER_V3_PRO: u16 = 0x00C1;
const HUNTSMAN: u16 = 0x02A6;
const RED: Rgb = Rgb::new(0xFF, 0, 0);
const BLUE: Rgb = Rgb::new(0, 0, 0xFF);

fn connect(device: SimulatedRazer, product_id: u16) -> Result<Razer<SimulatedRazer>, Error> {
    Razer::with_wait(device, models::model(product_id).unwrap(), Duration::ZERO)
}

fn device(product_id: u16) -> Razer<SimulatedRazer> {
    connect(SimulatedRazer::new(models::model(product_id).unwrap()), product_id).unwrap()
}

fn option(options: &[DeviceOption], id: &str) -> DeviceOption {
    let found = options.iter().find(|option| option.id == id);
    found.unwrap_or_else(|| panic!("no {id}: {options:?}")).clone()
}

#[test]
fn nothing_permanent_is_ever_sent() {
    for class in 0..=u8::MAX {
        for command in 0..=u8::MAX {
            // In a permanent profile; and with no argument at all.
            for args in [&[1, 1, 1, 1][..], &[]] {
                let without_place = [(0, 0x05), (0, 0x40), (7, 0x01), (7, 0x03)];
                if let Some(access) = access(class, command, args) {
                    assert!(
                        (access == Access::Read) == (command & READ != 0)
                            && (access == Access::Read || without_place.contains(&(class, command))),
                        "{class:02X}/{command:02X} {args:?}"
                    );
                }
            }
        }
    }
    // The mode that hands the keys to a program, a reset, the pairing of a receiver.
    for (class, command) in [
        (0x00, 0x04),
        (0x00, 0x00),
        (0x00, 0x41),
        (0x00, 0x46),
        (0x05, 0x02),
        (0x05, 0x04),
    ] {
        assert_eq!(access(class, command, &[0, 0, 0]), None);
    }
    // Depths: the first byte is their format, the profile comes next.
    assert_eq!(access(0x02, 0x19, &[0, 1]), None);
}

#[test]
fn finds_the_id_it_answers_to_and_waits_while_it_is_busy() {
    // The transaction id of a DeathAdder Essential, told by a model that has another.
    let mut simulated = SimulatedRazer::new(models::model(0x006E).unwrap());
    simulated.busy = 3;
    let mut found = connect(simulated, VIPER_V3_PRO).unwrap();
    assert_eq!(found.firmware().unwrap(), Some((1, 4)));
    assert_eq!(found.serial().unwrap().as_deref(), Some("PM2345H01234567"));
}

#[test]
fn a_mouse_asleep_is_silent() {
    let mut simulated = SimulatedRazer::new(models::model(VIPER_V3_PRO).unwrap());
    simulated.asleep = true;
    assert!(is_silence(&connect(simulated, VIPER_V3_PRO).err().unwrap()));
}

#[test]
fn every_setting_of_every_model_is_read_changed_and_read_back() {
    for model in models::MODELS {
        let mut device = device(model.product_id);
        let options = device.read_options().unwrap();
        assert!(!options.is_empty(), "{}", model.name);
        for wanted in &options {
            // Its neighbours may have changed what it accepts.
            let now = option(&device.read_options().unwrap(), &wanted.id);
            let value = match &now.kind {
                OptionKind::Switch => 1 - now.value.number().unwrap(),
                OptionKind::Choice(values) => values[values.len() - 1],
                OptionKind::Range { min, max, step } => {
                    let number = now.value.number().unwrap();
                    if number + step <= *max { number + step } else { *min }
                }
                OptionKind::Light(_) => panic!("no such setting"),
            };
            let new = device.set_option(&now, value.into());
            assert_eq!(
                new.unwrap_or_else(|error| panic!("{} {}: {error}", model.name, now.id))
                    .value,
                value.into()
            );
        }
        // Nothing went anywhere else than the working memory.
        for (class, command, args) in &device.transport().writes {
            assert!(!matches!(access(*class, *command, args), None | Some(Access::Read)));
        }
    }
}

#[test]
fn a_mouse_has_the_settings_of_its_model() {
    let ids = |product_id| -> Vec<String> {
        let options = device(product_id).read_options().unwrap();
        options.into_iter().map(|option| option.id).collect()
    };
    assert_eq!(
        ids(BASILISK_V3),
        [
            "dpi",
            "dpi-vertical",
            "dpi-steps",
            "dpi-step-1",
            "dpi-step-2",
            "dpi-step-3",
            "report-rate",
            "wheel-mode",
            "wheel-acceleration",
            "smart-reel",
            "brightness"
        ]
    );
    let viper = ids(VIPER_V3_PRO);
    for id in [
        "lift-off",
        "lift-height",
        "landing-height",
        "rotation",
        "dynamic-sensitivity",
        "auto-sleep",
        "low-battery",
    ] {
        assert!(viper.iter().any(|known| known == id), "{id}");
    }
    assert!(!viper.iter().any(|id| id == "brightness" || id == "wheel-mode"));
}

#[test]
fn a_mouse_that_keeps_its_value_is_told() {
    let mut simulated = SimulatedRazer::new(models::model(BASILISK_V3).unwrap());
    simulated.stubborn = true;
    let mut device = connect(simulated, BASILISK_V3).unwrap();
    let dpi = option(&device.read_options().unwrap(), "dpi");
    assert!(matches!(device.set_option(&dpi, 800.into()), Err(Error::Refused(_))));
    // Outside its bounds: not even sent.
    let sent = device.transport().writes.len();
    assert!(device.set_option(&dpi, 26050.into()).is_err());
    assert_eq!(device.transport().writes.len(), sent);
}

#[test]
fn the_dpi_of_a_v4_goes_through_its_steps() {
    let mut device = device(BASILISK_V4_PRO);
    let dpi = option(&device.read_options().unwrap(), "dpi");
    device.set_option(&dpi, 50000.into()).unwrap();
    let steps = device.transport().now(0x04, 0x06, &[0]).unwrap();
    // The second of three, on both axes.
    assert_eq!(steps[..3], [0, 2, 3]);
    assert_eq!(steps[10..17], [2, 0xC3, 0x50, 0xC3, 0x50, 0, 0]);
    assert_eq!(steps.len(), 3 + 3 * 7);
}

#[test]
fn a_button_gets_a_job_and_its_own_back() {
    for product_id in [BASILISK_V3, VIPER_V3_PRO] {
        let mut device = device(product_id);
        let controls = device.remappable().unwrap();
        assert!(controls.contains(&(BUTTONS + 4)) && controls.contains(&(HYPERSHIFT + 4)));
        let copy = Remap::Key {
            usage: 0x06,
            modifiers: 1,
        };
        device.remap(BUTTONS + 4, copy).unwrap();
        let now =
            |device: &Razer<SimulatedRazer>| device.transport().now(0x02, 0x0C, &[0, 4, 0]).unwrap()[3..7].to_vec();
        assert_eq!(now(&device), [2, 2, 1, 6]);
        device.remap_back(BUTTONS + 4).unwrap();
        assert_eq!(now(&device)[..3], [1, 1, 4]);
        // Its permanent profile never changed.
        assert_eq!(device.transport().now(0x02, 0x0C, &[1, 4, 0]).unwrap()[3..6], [1, 1, 4]);
        // The left click stays, and a mouse without this button says so.
        assert!(device.remap(BUTTONS + 1, copy).is_err());
        assert!(device.remap(BUTTONS + 0x4B, copy).is_err());
    }
    // A plain wheel has no other mode.
    let to = Remap::Special(Special::WheelMode);
    assert!(device(VIPER_V3_PRO).remap(BUTTONS + 4, to).is_err());
    device(BASILISK_V3).remap(BUTTONS + 4, to).unwrap();
}

#[test]
fn a_key_gets_a_job() {
    let mut device = device(HUNTSMAN);
    let caps = KEYS + u16::from(keys::number_of(0x39));
    assert!(device.remappable().unwrap().contains(&caps));
    device.remap(caps, Remap::Media(0x00CD)).unwrap();
    assert_eq!(
        device.transport().now(0x02, 0x0D, &[0, 30, 0]).unwrap()[3..7],
        [0x0A, 2, 0, 0xCD]
    );
}

#[test]
fn the_depth_of_some_keys_changes() {
    let mut device = device(HUNTSMAN);
    let before = device.depths().unwrap();
    assert_eq!(before.len(), Layout::Full.keys().count());
    assert!(before.iter().all(|depth| (depth.press, depth.rapid) == (12, 0)));
    let w = keys::number_of(0x1A);
    let wanted = KeyDepth {
        key: w,
        press: 3,
        rapid: 2,
    };
    let after = device.set_depths(&[wanted]).unwrap();
    for depth in after {
        let expected = if depth.key == w { (3, 2) } else { (12, 0) };
        assert_eq!((depth.press, depth.rapid), expected);
    }
    for (press, rapid) in [(0, 0), (41, 0), (10, 11)] {
        assert!(device.set_depths(&[KeyDepth { key: w, press, rapid }]).is_err());
    }
    // One depth for every key of this one.
    assert!(self::device(0x0287).depths().unwrap().is_empty());
}

#[test]
fn shows_effects_and_colours() {
    let mut device = device(HUNTSMAN);
    let wave = Light::Wave {
        period_ms: 4000,
        brightness: 100,
        direction: Direction::Left,
    };
    device.show_light(&wave).unwrap();
    let last = |device: &Razer<SimulatedRazer>| device.transport().writes.last().unwrap().clone();
    assert_eq!(last(&device), (0x0F, 0x02, vec![0, 5, 4, 2, 0x28, 0]));
    device.show_light(&Light::Reactive { colour: RED }).unwrap();
    assert_eq!(last(&device).2, [0, 5, 5, 0, 2, 1, 0xFF, 0, 0]);
    let before = device.transport().writes.len();
    let a = keys::number_of(0x04);
    device
        .show_light(&Light::Colours {
            everywhere: BLUE,
            keys: vec![(a, RED)],
        })
        .unwrap();
    let sent = &device.transport().writes[before..];
    // Six rows, then the effect that shows them.
    assert_eq!(sent.len(), 7);
    assert_eq!(sent[3].2[..5], [0, 0, 3, 0, 20]);
    // Nothing, Caps Lock, A.
    assert_eq!(sent[3].2[5..14], [0, 0, 0, 0, 0, 0xFF, 0xFF, 0, 0]);
    assert_eq!(sent[6], (0x0F, 0x02, [&[0, 0, 8][..], &[0; 9]].concat()));
    device.show_own_light().unwrap();
    assert_eq!(last(&device).2[..3], [0, 5, 3]);
}

#[test]
fn every_model_shows_each_of_its_lights() {
    for model in models::MODELS {
        let mut device = device(model.product_id);
        let Some(lights) = device.lights() else {
            assert!(model.leds.zones.is_empty());
            continue;
        };
        for &key in &lights.keys {
            let light = Light::Colours {
                everywhere: BLUE,
                keys: vec![(key, RED)],
            };
            device.show_light(&light).unwrap();
        }
    }
}

#[test]
fn reads_the_battery() {
    let status = device(VIPER_V3_PRO).battery().unwrap().unwrap();
    assert_eq!(status.level, BatteryLevel::Percent(80));
    assert_eq!(status.charging, Charging::Charging);
    assert!(device(BASILISK_V3).battery().unwrap().is_none());
}

#[test]
fn the_user_draws_the_acceleration() {
    let mut device = device(VIPER_V3_PRO);
    let options = device.read_options().unwrap();
    let shown: Vec<_> = (1..=5)
        .map(|point| option(&options, &format!("speed-curve-{point}")).value)
        .collect();
    assert_eq!(
        shown,
        [100, 110, 120, 135, 150].map(Into::into),
        "none yet: the usual one"
    );

    let curves = |device: &Razer<SimulatedRazer>| {
        let writes = &device.transport().writes;
        writes
            .iter()
            .filter(|(class, command, _)| (*class, *command) == (0x0B, 0x13))
            .count()
    };
    device
        .set_option(&option(&options, "speed-curve-3"), 80.into())
        .unwrap();
    assert_eq!(curves(&device), 32, "the whole of it once");
    device
        .set_option(&option(&options, "speed-curve-5"), 100.into())
        .unwrap();
    assert!(curves(&device) < 60, "then what changed");
    let on = device
        .set_option(&option(&options, "dynamic-sensitivity"), 4.into())
        .unwrap();
    assert_eq!(on.value, 4.into());
    let part = device.transport().now(0x0B, 0x13, &[0, 3, 250, 32]).unwrap();
    assert_eq!(part[5 + 7 * 4..][..4], 0.8f32.to_le_bytes(), "at 40");
}
