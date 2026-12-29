//! The keyboards other than the Apex Pro TKL Gen 3: what each is sent.

use super::macros::{Event, Repeat};
use super::*;
use crate::backup_file::BackupIdentity;
use crate::fake::{SimulatedApex, SimulatedApexOther};

fn keyboard(product_id: u16) -> ApexDevice<SimulatedApexOther> {
    let board = Board::of(product_id).unwrap();
    let simulated = if board.is_wireless() {
        SimulatedApexOther::wireless()
    } else {
        SimulatedApexOther::wired()
    };
    ApexDevice::of(board, simulated).without_pauses()
}

fn told(apex: &mut ApexDevice<SimulatedApexOther>) -> Vec<(Kind, Vec<u8>)> {
    std::mem::take(&mut apex.transport_mut().told)
}

#[test]
fn each_generation_has_its_own_lighting() {
    use Kind::{Feature, Output};
    let red = KeyColours::uniform(Rgb::new(9, 0, 1));
    // The product, the command of the colours, how many, the size, and what gives them back.
    for (product_id, command, count, size, back) in [
        (0x1628, 0x40, 86, 644, 0x41),
        (0x161E, 0x40, 63, 512, 0x41),
        (0x1634, 0x40, 86, 512, 0x41),
        (0x1610, 0x3A, 107, 642, 0x3B),
        (0x1614, 0x3A, 86, 642, 0x3B),
        (0x1640, 0x3A, 107, 642, 0x3B),
        (0x1630, 0x61, 86, 641, 0x62),
        (0x1632, 0x21, 86, 641, 0x22),
        (0x1624, 0x61, 63, 641, 0x62),
    ] {
        let mut apex = keyboard(product_id);
        apex.show(&red, 3).unwrap();
        let [(Feature, report)] = &told(&mut apex)[..] else {
            panic!("{product_id:04X}: one report");
        };
        assert_eq!(report[..6], [command, count, 4, 9, 0, 1], "{product_id:04X}");
        assert_eq!(report.len(), 2 + 4 * usize::from(count));
        assert_eq!(apex.transport().sizes, [size]);
        apex.release().unwrap();
        assert_eq!(told(&mut apex), [(Output, vec![back])]);
    }
    // The other Gen 3 are told first that a program drives the lighting.
    let mut cyber = keyboard(0x1660);
    cyber.show(&red, 3).unwrap();
    assert_eq!(cyber.transport().commands(), [0x4B, 0x40]);
}

#[test]
fn the_apex_3_has_zones() {
    let mut colours = KeyColours::default();
    colours.set(1, Rgb::new(1, 2, 3));
    let mut tkl = keyboard(0x1622);
    tkl.show(&colours, 3).unwrap();
    tkl.release().unwrap();
    assert_eq!(
        told(&mut tkl),
        [
            (Kind::Output, vec![0x21, 0xFF, 0, 0, 0, 1, 2, 3]),
            (Kind::Output, vec![0x22, 0xFF])
        ]
    );
    let mut full = keyboard(0x161A);
    full.show(&colours, 3).unwrap();
    assert_eq!(
        told(&mut full),
        [
            (Kind::Output, vec![0x0A, 0, 100]),
            (Kind::Output, vec![0x0B, 0, 0, 0, 0, 1, 2, 3])
        ]
    );
    assert_eq!(full.transport().sizes, [32, 32]);
    assert!(matches!(full.release(), Err(Error::NotOnThisModel)));
    assert!(matches!(full.show_screen(&[1; SCREEN_LEN]), Err(Error::NotOnThisModel)));
}

#[test]
fn each_screen_is_shown_and_given_back() {
    use Kind::{Feature, Output};
    let mut screen = [0; SCREEN_LEN];
    // The second point of the first line.
    screen[1] = 1;
    for (product_id, start, picture, back) in [
        (0x1628, &[0x1F, 0x81][..], 0x40, (Output, vec![0x1F, 0x82])),
        (0x1612, &[0x61], 0x40, (Output, vec![0x69])),
        (0x1630, &[0x4A], 0x40, (Feature, vec![0x4B])),
        (0x1632, &[0x0A], 0x40, (Feature, vec![0x0B])),
        (0x1640, &[0x61, 0], 1, (Output, vec![0x69])),
        (0x1646, &[0x0A, 0], 1, (Feature, vec![0x0B])),
    ] {
        let mut apex = keyboard(product_id);
        apex.show_screen(&screen).unwrap();
        apex.release_screen().unwrap();
        let shown = [start, &[picture]].concat();
        assert_eq!(told(&mut apex), [(Feature, shown), back], "{product_id:04X}");
    }
    assert!(keyboard(0x161E).show_screen(&screen).is_err());
}

#[test]
fn a_wireless_keyboard_is_tuned_without_its_lighting_which_comes_back() {
    let mut apex = keyboard(0x1644);
    let mut tuning = apex.own_tuning().unwrap().unwrap();
    assert_eq!((tuning.key(0x04).press, tuning.key(0x1A).rapid), (15, Some(3)));
    assert_eq!(told(&mut apex).len(), 24);

    apex.show(&KeyColours::uniform(Rgb::new(1, 1, 1)), 3).unwrap();
    tuning.tap = true;
    apex.tune(&tuning).unwrap();
    assert_eq!(
        apex.transport().commands(),
        [0x61, 0x62, 0x6F, 0x76, 0x77, 0x58, 0x57, 0x61]
    );
    apex.transport_mut().refuses = Some(0x76);
    assert!(matches!(apex.tune(&tuning), Err(Error::Refused(0x76))));
    assert_eq!(
        apex.transport().commands().last(),
        Some(&0x61),
        "lit again all the same"
    );
    apex.release().unwrap();
    assert_eq!(apex.battery().unwrap(), Some((75, true)));

    // By its cable: no Rapid Tap.
    let mut cable = keyboard(0x1646);
    cable.tune(&tuning).unwrap();
    assert_eq!(cable.transport().commands(), [0x22, 0x2F, 0x36, 0x37]);
    assert_eq!(cable.battery().unwrap(), Some((75, true)));
    assert_eq!(keyboard(0x1628).battery().unwrap(), None);
}

#[test]
fn keys_do_something_else_where_it_is_documented() {
    let action = Action::Media(0xCD);
    for (product_id, reports) in [(0x161E, 1), (0x1634, 2), (0x1628, 1)] {
        let mut apex = keyboard(product_id);
        let mut actions = apex.actions(Layer::Fn).unwrap();
        actions.insert(0x04, action);
        told(&mut apex);
        apex.set_actions(Layer::Fn, &actions).unwrap();
        let told = told(&mut apex);
        assert_eq!(told.len(), reports);
        assert!(told.iter().all(|(_, report)| report[..2] == [0x36, 1]));
    }
    // The first generation keeps that in its memory only: nothing is asked nor sent.
    let mut first = keyboard(0x1610);
    assert!(first.actions(Layer::Normal).unwrap().is_empty());
    first.set_actions(Layer::Normal, &[(0x04, action)].into()).unwrap();
    assert!(first.transport().told.is_empty());
    assert_eq!(first.firmware().unwrap().as_deref(), Some("4.8.1"));
    assert!(matches!(first.tune(&Tuning::default()), Err(Error::NotOnThisModel)));
}

/// Nothing but what `boards` lists, on any of them. Only those with documented profiles take a
/// write to their memory.
#[test]
fn only_listed_commands_are_allowed() {
    let allowed = |board: &Board, kind| -> Vec<u8> {
        (0..=u8::MAX)
            .filter(|&command| {
                (0..=u8::MAX).any(|second| {
                    let mut report = vec![0; 1 + length(board, kind)];
                    if report.len() < 4 {
                        return false;
                    }
                    report[1] = command;
                    report[2] = second;
                    let found = access(board, kind, &report);
                    assert_ne!(found, Some(Access::Flash), "{:04X}", board.product_id);
                    found.is_some()
                })
            })
            .collect()
    };
    for (product_id, outputs, features) in [
        (0x1610, &[0x3B, 0x69, 0x90][..], &[0x3A, 0x61][..]),
        (0x1622, &[0x21, 0x22], &[]),
        (0x161A, &[0x0A, 0x0B], &[]),
        (0x1644, &[0x57, 0x58, 0x62, 0xD2], &[0x4A, 0x4B, 0x61, 0x76, 0x77]),
        (0x1646, &[0x22, 0x92], &[0x0A, 0x0B, 0x21, 0x36, 0x37]),
        (0x1624, &[0x62, 0xD2], &[0x61]),
        (0x161E, &[0x35, 0x41, 0x90], &[0x40]),
    ] {
        let board = Board::of(product_id).unwrap();
        assert_eq!(allowed(board, Kind::Output), outputs, "{product_id:04X}");
        assert_eq!(allowed(board, Kind::Feature), features, "{product_id:04X}");
    }
    let wired = Board::of(0x1628).unwrap();
    for start in [
        &[0x02, 0x01, 0x85][..],
        &[0x02, 0x02, 0x80],
        &[0xB1, 5],
        &[0x32, 1],
        &[0x75, 6],
        &[0xF5],
    ] {
        let mut report = vec![0; 65];
        report[1..=start.len()].copy_from_slice(start);
        assert_eq!(access(wired, Kind::Output, &report), None, "{start:02X?}");
    }
}

/// The three keyboards whose profiles are laid out as those of the one tried.
#[test]
fn a_profile_is_written_the_way_each_model_reads_it() {
    let picture = {
        let mut picture = [0; onboard::SCREEN_LEN];
        // The second pixel of the first row.
        picture[1] = 1;
        picture
    };
    let deep = KeyDepth {
        press: 10,
        ..KeyDepth::default()
    };
    let typed = KeyMacro {
        events: vec![
            Event::Key {
                usage: 0x04,
                down: true,
            },
            Event::Key {
                usage: 0x04,
                down: false,
            },
        ],
        repeat: Repeat::Once,
        pause: 0,
    };
    for (product_id, thresholds, screen) in [
        (0x1628, Some((21, 18)), [0x40, 0]),
        (0x1660, None, [0, 1]),
        (0x1662, None, [0, 1]),
    ] {
        let board = Board::of(product_id).unwrap();
        let mut apex = ApexDevice::of(board, SimulatedApex::tkl_gen3()).without_pauses();
        let kept = MemoryBackup {
            identity: BackupIdentity {
                device: "Apex".to_owned(),
                vendor_id: 0x1038,
                product_id,
                unit_id: None,
                firmware: None,
                created: "2026-12-28 10:00:00 UTC".to_owned(),
            },
            memory: apex.read_memory().unwrap(),
        };
        let before = apex.read_profile(4).unwrap();
        let mut image = before.clone();
        let mut tuning = image.tuning(board);
        tuning.keys.insert(0x04, deep);
        image.set_tuning(board, &tuning);
        image.set_screen(board, &picture);
        image.set_macros(&[(0x3E, typed.clone())].into()).unwrap();
        assert!(apex.write_profile(4, &image, &kept).unwrap());

        let stored = apex.read_profile(4).unwrap();
        assert_eq!(stored.macros().unwrap(), [(0x3E, typed.clone())].into());
        assert_eq!(stored.screen(board), picture);
        let bytes = stored.as_bytes();
        assert_eq!(bytes[2010..2012], screen, "{product_id:04X}");
        // A: the thirtieth key.
        let of_a = |image: &ProfileImage| (image.as_bytes()[1084 + 29], image.as_bytes()[1154 + 29]);
        assert_eq!(of_a(&stored), thresholds.unwrap_or(of_a(&before)), "{product_id:04X}");
        if thresholds.is_none() {
            // Nobody knows its switches: not one byte about them changes.
            assert_eq!(bytes[1080..2010], before.as_bytes()[1080..2010]);
            assert_eq!(bytes[2650..2704], before.as_bytes()[2650..2704]);
        }
        assert!(apex.restore_profile(4, &kept).unwrap());
        assert_eq!(apex.read_memory().unwrap(), kept.memory);
        assert!(apex.transport().unknown.is_empty());
    }
}
