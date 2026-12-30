use super::*;
use crate::backup_file::BackupIdentity;
use crate::color::Rgb;
use crate::fake::SimulatedX3Pro;

fn every() -> Vec<(SimulatedX3Pro, Link)> {
    vec![
        (SimulatedX3Pro::older(), Link::Cable),
        (SimulatedX3Pro::older().behind_receiver(), Link::Receiver),
        (SimulatedX3Pro::newer(), Link::Cable),
        (SimulatedX3Pro::newer().behind_receiver(), Link::Receiver),
    ]
}

fn open(mouse: &SimulatedX3Pro, link: Link) -> BlockMouse<SimulatedX3Pro> {
    BlockMouse::new_without_pauses(mouse.clone(), link)
}

#[test]
fn the_checksum_is_that_of_the_documentation() {
    assert_eq!(request(&[0x08, 0x01], &[])[..9], [0x08, 1, 0, 0, 0, 0, 0, 0xF6, 0]);
    assert_eq!(request(&[0x8F], &[])[..9], [0x8F, 0, 0, 0, 0, 0, 0, 0x70, 0]);
}

#[test]
fn reads_every_version_by_cable_and_receiver() {
    for (mouse, link) in every() {
        let mut device = open(&mouse, link);
        assert_eq!(device.firmware().unwrap(), "3.00");
        let config = device.read().unwrap();
        assert_eq!(
            (config.rate(), config.debounce(), config.lift_off()),
            (Some(1000), 4, 10)
        );
        assert!(!config.snapping() && !config.ripple());
        assert_eq!(config.delay(Delay::Radio), Some(60));
        assert_eq!(config.active_stage(), 2);
        let stages = config.stages();
        assert_eq!(stages.len(), 6);
        assert_eq!(stages[1], Stage::new(1600, Rgb::new(0, 0, 255)));
        assert_eq!(config.actions()[3].mouse_button(), Some(3));
        assert_eq!(config.actions()[5], Action::DPI_CYCLE);
        assert_eq!(config.motion_sync().is_some(), config.dialect() == Dialect::Single);
        let state = mouse.state();
        assert!(state.unknown.is_empty(), "{:02X?}", state.unknown);
        assert!(state.stored.is_empty(), "reading stores nothing");
    }
}

#[test]
fn writes_what_changed_only_and_reads_it_back() {
    for (mouse, link) in every() {
        let mut device = open(&mouse, link);
        let backup = device.back_up().unwrap();
        let before = device.read().unwrap();
        assert_eq!(device.write(&before, &before, &backup).unwrap(), before);
        assert!(mouse.state().stored.is_empty(), "nothing differs, nothing is written");

        let mut after = before.clone();
        after.set_rate(8000).unwrap();
        after.set_debounce(2).unwrap();
        after.set_lift_off(20).unwrap();
        after.set_snapping(true);
        after.set_ripple(true);
        after.set_delay(Delay::Radio, 300).unwrap();
        after
            .set_stages(&[Stage::new(450, Rgb::new(1, 2, 3)), Stage::new(26_000, Rgb::BLACK)], 1)
            .unwrap();
        after.set_action(4, Action::key(0x06, 1)).unwrap();
        let read = device.write(&before, &after, &backup).unwrap();
        assert_eq!(after.check_kept(&read), Ok(()));
        let state = mouse.state();
        assert!(state.unknown.is_empty(), "{:02X?}", state.unknown);
        assert_eq!(
            state.keys[0][16..20],
            [0, 0, 0xE0, 0x06],
            "Ctrl+C as the maker writes it"
        );
        assert_eq!(state.dpi[1][3], 6, "the other profiles stay");
        if before.dialect() == Dialect::Block {
            assert_eq!(state.stored, [0x53, 0x54, 0x50]);
            assert_eq!(
                (state.options[30], state.options[12]),
                (0x5A, 0b1_0101),
                "the rest stays"
            );
        } else {
            assert_eq!(state.stored, [0x04, 0x06, 0x08, 0x11, 0x12, 0x13, 0x10, 0x00]);
        }
    }
}

#[test]
fn a_mouse_that_forgets_is_told() {
    let mouse = SimulatedX3Pro::older();
    let mut device = open(&mouse, Link::Cable);
    let backup = device.back_up().unwrap();
    let before = device.read().unwrap();
    mouse.state().forgets = true;
    let mut after = before.clone();
    after.set_rate(4000).unwrap();
    let error = device.write(&before, &after, &backup).unwrap_err();
    assert!(matches!(error, Error::NotKept("the report rate")), "{error}");
    assert!(matches!(device.use_profile(1), Err(Error::NotKept(_))));
    // The profile button was pressed since the settings were read.
    mouse.state().profile = 1;
    assert!(matches!(device.write(&before, &after, &backup), Err(Error::Refused(_))));
}

#[test]
fn a_mouse_asleep_is_not_asked_anything() {
    let mouse = SimulatedX3Pro::older().behind_receiver();
    mouse.state().asleep = true;
    let mut device = open(&mouse, Link::Receiver);
    assert!(matches!(device.read(), Err(Error::Asleep)));
    let relay = device.relay().unwrap();
    assert_eq!((relay.online, relay.battery), (false, Some(73)));
    assert!(mouse.state().unknown.is_empty());
}

#[test]
fn another_model_gets_no_command_but_the_question() {
    let mouse = SimulatedX3Pro::older();
    mouse.state().id = 3486;
    let mut device = open(&mouse, Link::Cable);
    assert!(matches!(device.read(), Err(Error::UnknownModel(3486))));
    let report = request(&[0x53], &[]);
    assert!(matches!(device.send(&report, Access::Store), Err(Error::Blocked(0x53))));
    assert!(mouse.state().stored.is_empty());
}

#[test]
fn only_known_commands_are_allowed() {
    // Reset, wireless pairing, factory reset, firmware.
    for command in [0x01, 0x02, 0x09, 0x7F, 0xBA] {
        assert_eq!(access(Some(Dialect::Block), command), None, "{command:02X}");
    }
    for command in [0x01, 0x09, 0x0D, 0x0E, 0x1F, 0x7F, 0xBA] {
        assert_eq!(access(Some(Dialect::Single), command), None, "{command:02X}");
    }
    let count = |dialect, kind| (0..=0xFF).filter(|&c| access(dialect, c) == Some(kind)).count();
    assert_eq!(count(None, Access::Read), 4);
    assert_eq!(count(None, Access::Store), 0);
    assert_eq!(count(Some(Dialect::Block), Access::Store), 5);
    assert_eq!(count(Some(Dialect::Single), Access::Store), 12);
}

#[test]
fn a_macro_goes_in_and_out() {
    for (mouse, link) in every() {
        let mut device = open(&mouse, link);
        let backup = device.back_up().unwrap();
        // 54 bytes: its end is on the next page.
        let mut bytes = vec![1, 0];
        for _ in 0..13 {
            bytes.extend([0x04, 0x80, 0xE8, 0x03]);
        }
        device.write_macro(3, &bytes, &backup).unwrap();
        assert_eq!(device.read_macro(3).unwrap()[..bytes.len()], bytes);
        assert!(device.write_macro(3, &[1; 300], &backup).is_err());
        assert!(mouse.state().unknown.is_empty());
    }
}

#[test]
fn a_backup_survives_its_file() {
    let mouse = SimulatedX3Pro::older();
    mouse.state().keys[2][16..20].copy_from_slice(&[9, 0, 4, 0]);
    mouse.state().macros.insert(4, vec![1, 0, 0x04, 0x85, 0x04, 0x05]);
    let mut device = open(&mouse, Link::Cable);
    let backup = device.back_up().unwrap();
    assert_eq!(backup.macros().len(), 1, "a macro another profile plays is kept too");
    let identity = BackupIdentity {
        device: "Attack Shark X3 Pro".to_owned(),
        vendor_id: VENDOR,
        product_id: 0x402A,
        unit_id: None,
        firmware: Some("3.00".to_owned()),
        created: "2026-12-23 14:00:00 UTC".to_owned(),
    };
    let (read, same) = Backup::from_text(&backup.to_text(&identity)).unwrap();
    assert_eq!((read, &same), (identity, &backup));
    assert_eq!(same.config().unwrap(), device.read().unwrap());
}

#[test]
fn keys_keep_their_modifiers() {
    for (usage, modifiers) in [
        (0x04, 0),
        (0x04, 1),
        (0x68, 0b111),
        (0xE1, 2),
        (0x3A, 0x80),
        (0xE0, 0b11),
    ] {
        assert_eq!(
            Action::key(usage, modifiers).as_key(),
            Some((usage, modifiers)),
            "{usage:02X}"
        );
    }
    assert_eq!(
        Action([0, 2, 0, 0x14]).as_key(),
        None,
        "the maker's odd \"DPI -\" is no key"
    );
    assert_eq!(Action::DISABLED.as_key(), None);
    assert_eq!(Action::media(0xE9).0, [3, 0, 0xE9, 0]);
}

#[test]
fn finds_the_control_collection_of_mice_and_receivers() {
    let collection =
        |product, usages, interface, path| Collection::sample((VENDOR, product), usages, interface, "device", path);
    let list = HidList {
        collections: vec![
            collection(0x402D, (1, 2), 0, "mouse"),
            collection(0x402D, (USAGE_PAGE, USAGE), 2, "receiver"),
            collection(0x503A, (USAGE_PAGE, USAGE), 2, "cable"),
            // As a user's report lists one: only the last is the control collection.
            collection(0x503D, (1, 2), 0, "8K mouse"),
            collection(0x503D, (1, 6), 1, "8K keys"),
            collection(0x503D, (0x0C, 1), 1, "8K media"),
            collection(0x503D, (1, 0x80), 1, "8K system"),
            collection(0x503D, (USAGE_PAGE, 1), 1, "8K events"),
            collection(0x503D, (USAGE_PAGE, USAGE), 2, "8K receiver"),
            collection(0x4015, (USAGE_PAGE, USAGE), 2, "a keyboard"),
        ],
    };
    let found: Vec<_> = find_endpoints(&list).into_iter().map(|e| (e.path, e.link)).collect();
    assert_eq!(
        found,
        [
            ("receiver".to_owned(), Link::Receiver),
            ("cable".to_owned(), Link::Cable),
            ("8K receiver".to_owned(), Link::Receiver)
        ]
    );
}

/// Ajazz's AJ159 Apex: always six stages, those not in use at 0; three lift-off heights.
#[test]
fn a_mouse_with_a_fixed_number_of_stages_leaves_the_others_at_zero() {
    let mouse = SimulatedX3Pro::older().behind_receiver();
    {
        let mut state = mouse.state();
        state.id = 1755;
        for at in [8 + 2, 24 + 2] {
            state.dpi[0][at..at + 2].fill(0);
        }
    }
    let mut device = open(&mouse, Link::Receiver);
    let backup = device.back_up().unwrap();
    let before = device.read().unwrap();
    assert_eq!((before.stages().len(), before.active_stage()), (5, 1));
    assert_eq!((before.lift_off(), before.lift_offs()), (7, &[7_u8, 10, 20][..]));

    let mut after = before.clone();
    let colour = Rgb::new(1, 2, 3);
    after
        .set_stages(&[Stage::new(400, colour), Stage::new(42_000, colour)], 0)
        .unwrap();
    after.set_lift_off(20).unwrap();
    assert!(after.set_lift_off(15).is_err());
    let read = device.write(&before, &after, &backup).unwrap();
    assert_eq!(read.stages().len(), 2);
    assert_eq!(read.lift_off(), 20);
    let state = mouse.state();
    assert_eq!(state.dpi[0][3], 6, "their number stays");
    assert_eq!(state.dpi[0][12..20], [0; 8]);

    let identity = BackupIdentity {
        device: "Ajazz AJ159 Apex".to_owned(),
        vendor_id: 0x3151,
        product_id: 0x4026,
        unit_id: None,
        firmware: None,
        created: String::new(),
    };
    let kept = Backup::from_text(&backup.to_text(&identity)).unwrap().1;
    assert_eq!((kept.model().id, kept), (1755, backup));
}

/// Angry Miao's Infinity .100: some settings elsewhere, a click delay counted in reports.
#[test]
fn the_infinity_keeps_some_settings_its_own_way() {
    let mouse = SimulatedX3Pro::older();
    {
        let mut state = mouse.state();
        state.id = 2222;
        state.options[44..46].fill(0xFF);
        state.options[17] = 0x21;
    }
    let mut device = open(&mouse, Link::Cable);
    let backup = device.back_up().unwrap();
    let before = device.read().unwrap();
    assert!(before.ripple() && before.motion_sync() == Some(false));
    assert_eq!(
        (before.delay(Delay::Radio), before.delay(Delay::RadioOff)),
        (Some(0), None)
    );
    let mut after = before.clone();
    after.set_debounce(10).unwrap();
    for (rate, reports) in [(2000, 20), (4000, 39), (8000, 79)] {
        after.set_rate(rate).unwrap();
        assert_eq!((after.options()[10], after.debounce()), (reports, 10), "{rate} Hz");
    }
    after.set_ripple(false);
    after.set_motion_sync(true).unwrap();
    after.set_delay(Delay::Bluetooth, 0).unwrap();
    device.write(&before, &after, &backup).unwrap();
    {
        let state = mouse.state();
        assert_eq!(state.options[12], 0b1_0000, "the other flags stay");
        assert_eq!(state.options[61..], [79, 10, 1]);
        assert_eq!((&state.options[40..42], state.options[17]), (&[0xFF, 0xFF][..], 0x21));
    }
    assert!(device.write_macro(0, &[1, 2, 3, 4], &backup).is_err());
    device.use_profile(1).unwrap();
    assert!(device.use_profile(2).is_err());
}

/// What another mouse of the "single" dialect (Xinmeng M3) really answered, by its receiver:
/// its first profile, eight stages of which one is in use, its buttons without a header.
#[test]
fn reads_what_a_real_mouse_of_the_newer_circuit_answered() {
    fn block(hex: &str) -> [u8; REPORT_LEN] {
        let mut bytes = [0; REPORT_LEN];
        for (byte, digits) in bytes.iter_mut().zip(hex.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(digits).unwrap(), 16).unwrap();
        }
        bytes
    }
    for link in [Link::Cable, Link::Receiver] {
        let mut mouse = SimulatedX3Pro::newer();
        if link == Link::Receiver {
            mouse = mouse.behind_receiver();
        }
        {
            let mut state = mouse.state();
            state.options = block("9f000000000000600006031e001e000100000001010101010101010100");
            state.dpi[0] = block(
                "900000080000006f20030000000000000000000000000000200300000000000000000000\
                 00000000ff000000ff000000ffffff0000ffffff00ffff80ffffffff",
            );
            state.keys[0] = block(
                "0100f0000100f1000100f2000100f4000100f300140000000a0500000000000000000000\
                 0000000000000000000000000100f9010100f9ff0100f5010100f5ff",
            );
        }
        let mut device = open(&mouse, link);
        assert_eq!(device.profile().unwrap(), 0);
        let backup = device.back_up().unwrap();
        let before = device.read().unwrap();
        assert_eq!((before.rate(), before.debounce()), (Some(1000), 6));
        assert_eq!(before.delay(Delay::Radio), Some(30));
        assert_eq!(before.stages(), [Stage::new(800, Rgb::new(255, 0, 0))]);
        assert_eq!(before.actions()[0].mouse_button(), Some(0));
        assert_eq!(before.actions()[3].mouse_button(), Some(4));
        assert_eq!(before.actions()[14], Action([1, 0, 0xF5, 1]));

        let mut after = before.clone();
        let colour = Rgb::new(1, 2, 3);
        after
            .set_stages(&[Stage::new(800, colour), Stage::new(1600, colour)], 1)
            .unwrap();
        assert_eq!(device.write(&before, &after, &backup).unwrap().stages().len(), 2);
        assert_eq!(mouse.state().dpi[0][3], 8, "their number stays");
        assert!(mouse.state().unknown.is_empty());
    }
}

#[test]
fn a_question_the_receiver_loses_is_asked_again() {
    let mouse = SimulatedX3Pro::newer().behind_receiver();
    let mut device = open(&mouse, Link::Receiver);
    mouse.state().loses = 2;
    assert_eq!(device.identify().unwrap().id, 3015);
    mouse.state().loses = usize::MAX;
    let error = device.read().unwrap_err();
    assert!(matches!(error, Error::NoAnswer(0x9F, None)), "{error}");
}

/// By its own command, the first profile in use is answered by the very question.
#[test]
fn another_profile_in_use_is_read_too() {
    for (mouse, link) in every() {
        let mut device = open(&mouse, link);
        assert_eq!(device.profile().unwrap(), 0);
        mouse.state().profile = 3;
        assert_eq!(device.profile().unwrap(), 3);
        assert_eq!(device.read().unwrap().profile(), 3);
    }
}
