use super::*;
use crate::color::Rgb;
use crate::fake::{DEVICE, SimulatedLogitech, SimulatedMouse};

fn device(simulated: SimulatedLogitech) -> Hidpp20Device<SimulatedLogitech> {
    Hidpp20Device::new(simulated, DEVICE)
}

fn values(options: &[DeviceOption]) -> Vec<(&str, i32)> {
    options
        .iter()
        .filter_map(|option| Some((option.id.as_str(), option.value.number()?)))
        .collect()
}

/// Sets each value, then checks that the device gives it back on a fresh read.
fn set_and_read(simulated: SimulatedLogitech, wanted: &[(&str, i32)]) -> SimulatedLogitech {
    let mut device = device(simulated);
    for &(id, value) in wanted {
        let shown = device
            .set_option(id, value.into())
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        assert_eq!(shown.value, value.into(), "{id}");
    }
    let options = device.read_options().unwrap();
    for wanted in wanted {
        assert!(values(&options).contains(wanted), "{wanted:?} in {options:?}");
    }
    device.transport().clone()
}

#[test]
fn an_mx_mouse_shows_what_it_has() {
    let options = device(SimulatedLogitech::mx_master_4()).read_options().unwrap();
    assert_eq!(
        values(&options),
        [
            ("dpi", 1000),
            ("wheel-mode", 2),
            ("wheel-release", 16),
            ("wheel-force", 40),
            ("wheel-high-resolution", 1),
            ("wheel-invert", 0),
            ("thumb-wheel-invert", 0),
            ("haptic", 60),
            ("haptic-battery-saving", 1),
            ("press-force-0", 0x1000),
            ("change-host", 0),
        ]
    );
    let dpi = &options[0];
    assert_eq!(
        dpi.kind,
        OptionKind::Range {
            min: 200,
            max: 8000,
            step: 50
        }
    );
    assert!(dpi.accepts(1650.into()) && !dpi.accepts(1625.into()) && !dpi.accepts(8050.into()));
}

#[test]
fn an_mx_mouse_takes_each_setting_and_keeps_the_others() {
    let mouse = set_and_read(
        SimulatedLogitech::mx_master_4(),
        &[
            ("dpi", 3200),
            ("wheel-release", 0),
            ("wheel-force", 75),
            ("wheel-mode", 1),
            ("wheel-invert", 1),
            ("thumb-wheel-invert", 1),
            ("haptic", 0),
            ("press-force-0", 0x0C00),
        ],
    );
    assert_eq!(mouse.answer_of(0x2111, 1), [1, 0xFF, 75], "the three go together");
    assert_eq!(mouse.answer_of(0x2121, 1), [0x06], "high resolution stays");
    assert_eq!(mouse.answer_of(0x19B0, 1), [0x02, 60], "the strength is kept");
}

#[test]
fn a_keyboard_takes_each_setting() {
    let keyboard = SimulatedLogitech::mx_keys();
    let options = device(keyboard.clone()).read_options().unwrap();
    assert_eq!(
        values(&options),
        [
            ("fn-lock", 0),
            ("backlight", 1),
            ("backlight-level", 4),
            ("backlight-hands-away", 30),
            ("backlight-hands-near", 5),
            ("backlight-plugged-in", 300),
            ("disable-caps-lock", 0),
            ("disable-num-lock", 0),
            ("disable-scroll-lock", 0),
            ("disable-insert", 0),
            ("disable-windows", 0),
            ("os", 0x0100),
            ("change-host", 1),
        ]
    );
    let keyboard = set_and_read(
        keyboard,
        &[
            ("fn-lock", 1),
            ("backlight-hands-away", 120),
            ("backlight-level", 7),
            ("disable-windows", 1),
            ("disable-insert", 1),
            ("os", 0x2000),
        ],
    );
    assert_eq!(keyboard.answer_of(0x4521, 1), [0x18]);
    assert_eq!(keyboard.answer_of(0x1982, 0)[1], 0x1F, "manual, the other options kept");
    let off = set_and_read(keyboard, &[("backlight", 0xFF)]);
    assert_eq!(off.answer_of(0x1982, 0)[0], 0);
}

#[test]
fn a_touchpad_takes_its_speed_and_its_ways_to_scroll() {
    let keyboard = SimulatedLogitech::k400_plus();
    let options = device(keyboard.clone()).read_options().unwrap();
    assert_eq!(
        values(&options),
        [
            ("touchpad-speed", 100),
            // In the order of the keyboard's own list.
            ("touchpad-vertical", 0),
            ("touchpad-horizontal", 1),
            ("wheel-invert", 0),
        ]
    );
    let keyboard = set_and_read(
        keyboard,
        &[("touchpad-speed", 200), ("wheel-invert", 1), ("touchpad-horizontal", 0)],
    );
    assert_eq!(keyboard.answer_of(0x6501, 7), [0x01, 0xFF]);
    assert_eq!(keyboard.answer_of(0x6501, 1), [0b0010_0101], "the other gestures stay");
}

#[test]
fn analog_keys_take_their_two_switches() {
    let keyboard = SimulatedLogitech::g515_rapid();
    let options = device(keyboard.clone()).read_options().unwrap();
    assert_eq!(values(&options), [("rapid-trigger", 1), ("key-priority", 0)]);
    set_and_read(keyboard, &[("rapid-trigger", 0), ("key-priority", 1)]);
}

#[test]
fn a_headset_takes_each_setting() {
    let headset = SimulatedLogitech::g733();
    let options = device(headset.clone()).read_options().unwrap();
    let band = options.iter().find(|option| option.id == "equalizer-2").unwrap();
    assert_eq!(band.detail, 750);
    assert_eq!(
        band.kind,
        OptionKind::Range {
            min: -12,
            max: 12,
            step: 1
        }
    );
    let headset = set_and_read(
        headset,
        &[
            ("sidetone", 0),
            ("auto-off", 30),
            ("equalizer-0", 5),
            ("equalizer-4", -3),
        ],
    );
    assert_eq!(headset.answer_of(0x8310, 2), [5, 0, 0, 0, 0xFD]);

    let mut device = device(headset);
    let red = LedEffect::Fixed {
        color: Rgb::new(0xFF, 0, 0),
    };
    device.set_option("light-1", OptionValue::Light(red)).unwrap();
    let (feature, function, params) = device.transport().writes.last().unwrap().clone();
    assert_eq!((feature, function, &params[..5]), (0x8070, 3, &[1, 1, 0xFF, 0, 0][..]));
    assert_eq!(params[12], 0, "shown, never stored");
}

#[test]
fn refuses_what_the_device_does_not_accept() {
    let mut device = device(SimulatedLogitech::mx_master_4());
    for (id, value) in [
        ("dpi", 100),
        ("dpi", 1625),
        ("wheel-mode", 3),
        ("wheel-force", 0),
        ("haptic", 101),
        ("change-host", 3),
        ("sidetone", 10),
    ] {
        let error = device.set_option(id, value.into()).unwrap_err();
        assert!(matches!(error, Error::Refused(_)), "{id} {value}: {error}");
    }
    assert!(device.transport().writes.is_empty(), "nothing was sent");
}

#[test]
fn changing_computer_is_never_done_again_by_itself() {
    let mut device = device(SimulatedLogitech::mx_master_4());
    device.set_option(CHANGE_HOST, 2.into()).unwrap();
    assert!(device.transport().gone);
    let options = Hidpp20Device::new(SimulatedLogitech::mx_master_4(), DEVICE)
        .read_options()
        .unwrap();
    let forgotten: Vec<&str> = options
        .iter()
        .filter(|option| !option.is_remembered())
        .map(|option| option.id.as_str())
        .collect();
    assert_eq!(forgotten, [CHANGE_HOST]);
}

#[test]
fn a_mouse_with_onboard_profiles_keeps_its_dpi_and_lights_there() {
    let options = Hidpp20Device::new(SimulatedMouse::g502(), DEVICE)
        .read_options()
        .unwrap();
    assert!(options.is_empty(), "{options:?}");
}
