use super::*;
use crate::fake::SimulatedLamps;
use crate::listing::Collection;
use crate::logitech_hidpp20::LightKind;

const RED: Rgb = Rgb::new(255, 0, 0);
const BLUE: Rgb = Rgb::new(0, 0, 255);

fn model(name: &str) -> &'static Model {
    models::MODELS.iter().find(|model| model.name == name).unwrap()
}

/// What a device was sent to show red everywhere, but blue for the light of this number.
fn sent(model: &'static Model, blue: u8) -> Vec<Vec<u8>> {
    let fake = SimulatedLamps::lamps(matches!(model.dialect, Dialect::Recent { answers: true, .. }));
    let light = Light::Colours {
        everywhere: RED,
        keys: vec![(blue, BLUE)],
    };
    let mut painter = Painter::new(fake.clone(), model).without_pauses();
    painter.show(&picture(model, &light, 0)).unwrap();
    fake.state().sent.clone()
}

#[test]
fn every_model_shows_what_it_offers() {
    for model in &models::MODELS {
        let lights = lights(model).unwrap();
        assert!(lights.kinds().contains(&LightKind::Colours), "{}", model.name);
        for report in sent(model, 0) {
            assert!(is_allowed(model.dialect, &report), "{}: {report:02X?}", model.name);
        }
        for (vendor, product) in model.products {
            assert_eq!(models::of(*vendor, *product), Some(model), "one model per product");
        }
    }
}

#[test]
fn an_alloy_origins_takes_nine_packets_of_sixteen_colours() {
    let reports = sent(model("Alloy Origins"), number_of(0x04));
    assert_eq!(reports[0][..10], [0, 0x04, 0xF2, 0, 0, 0, 0, 0, 0, 9]);
    assert_eq!(reports.len(), 10);
    assert_eq!(reports[1][1..9], [0x81, 255, 0, 0, 0x81, 255, 0, 0]);
    // A is the tenth light.
    assert_eq!(reports[1][37..41], [0x81, 0, 0, 255]);
    let small = sent(model("Alloy Origins 60"), 0);
    assert_eq!((small.len(), small[0][9]), (6, 5));
    let small = sent(model("Alloy Origins 65"), 0);
    assert_eq!((small.len(), small[0][9]), (6, 5));
}

#[test]
fn an_alloy_origins_core_takes_its_colours_by_channel() {
    let reports = sent(model("Alloy Origins Core"), number_of(0x3A));
    let lengths: Vec<u8> = reports.iter().map(|report| report[4]).collect();
    assert_eq!(lengths, [60, 60, 60, 60, 60, 60, 20]);
    assert_eq!(reports[6][1..4], [0xA2, 6, 0]);
    let first = &reports[0][5..];
    // F1 is the second light: its green, its red, its blue.
    assert_eq!([first[1], first[17], first[33]], [0, 0, 255]);
    assert_eq!([first[8], first[24], first[40]], [0, 255, 0], "` starts the other half");
}

#[test]
fn the_recent_ones_number_their_packets() {
    let keyboard = sent(model("Origins 2 65"), number_of(0x29));
    assert_eq!(keyboard[0][..4], [0x44, 1, 4, 0]);
    let numbers: Vec<_> = keyboard[1..].iter().map(|report| report[..4].to_vec()).collect();
    assert_eq!(
        numbers,
        [[0x44, 2, 0, 0], [0x44, 2, 1, 0], [0x44, 2, 2, 0], [0x44, 2, 3, 0]]
    );
    assert_eq!(keyboard[1][4..10], [0, 0, 255, 255, 0, 0]);
    let zones = sent(model("Eve 1800"), FIRST_PLAIN_LIGHT + 9);
    assert_eq!((zones.len(), &zones[1][31..35]), (2, &[0, 0, 255, 0][..]));
}

#[test]
fn a_microphone_is_lit_ring_by_ring() {
    let microphone = sent(model("QuadCast S"), FIRST_PLAIN_LIGHT + 1);
    assert_eq!(microphone[0][..9], [0, 0x81, 255, 0, 0, 0x81, 0, 0, 255]);
    assert_eq!(microphone[1][..10], [0, 0x04, 0xF2, 0, 0, 0, 0, 0, 0, 1]);

    let recent = model("QuadCast 2 S");
    let reports = sent(recent, FIRST_PLAIN_LIGHT);
    assert_eq!((reports.len(), reports[0][2]), (7, 6));
    let light = Light::Colours {
        everywhere: RED,
        keys: vec![(FIRST_PLAIN_LIGHT, BLUE)],
    };
    let picture = picture(recent, &light, 0);
    let top: Vec<_> = (0..108).filter(|at| picture[*at] == BLUE).collect();
    assert_eq!(top, [8, 9, 26, 27, 44, 45, 62, 63, 80, 81, 98, 99]);
}

#[test]
fn a_microphone_that_says_nothing_is_an_error() {
    let model = model("QuadCast 2 S");
    let mut painter = Painter::new(SimulatedLamps::lamps(false), model);
    assert!(painter.show(&picture(model, &Light::Off, 0)).is_err());
}

#[test]
fn what_would_be_kept_is_refused() {
    let recent = Dialect::Recent {
        start: 6,
        answers: true,
    };
    for (dialect, start) in [
        (Dialect::Microphone, &[0, 0x04, 0x53][..]),
        (Dialect::Microphone, &[0, 0x04, 0x02]),
        (Dialect::Microphone, &[0, 0x04, 0x23, 0, 0, 0, 0, 0, 1]),
        (Dialect::Microphone, &[0, 0x08]),
        (recent, &[0x44, 3, 1, 6]),
        (recent, &[0x44, 4]),
        (recent, &[0x42, 2]),
        (recent, &[0x40, 1, 0, 0, 0xFF]),
        (Dialect::Core, &[0, 0xA7, 0, 0, 1, 0]),
    ] {
        assert!(!is_allowed(dialect, &report(start)), "{start:02X?}");
    }
}

#[test]
fn only_the_vendor_collection_of_the_right_interface_is_used() {
    let at = |interface, usages, path: &str| Collection::sample((0x0951, 0x16E5), usages, interface, "one", path);
    let list = HidList {
        collections: vec![
            at(0, (1, 6), "keyboard"),
            at(3, (0xFF91, 1), "second"),
            at(3, (0xFF90, 1), "lights"),
            at(3, (1, 2), "mouse"),
            at(1, (0xFF00, 1), "other"),
        ],
    };
    let found = find_endpoints(&list);
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].path.as_str(), found[0].model.name),
        ("lights", "Alloy Origins")
    );
    assert_eq!(found[0].others, ["second"]);
}

#[test]
fn the_collection_that_takes_the_pictures_whole_is_the_one_opened() {
    assert_eq!(best_of(&[1, 66]), Some(1), "the first takes no such report");
    assert_eq!(best_of(&[66, 66]), Some(0));
    assert_eq!(best_of(&[66, 1025]), Some(0));
    assert_eq!(best_of(&[0, 1]), Some(1), "the first did not open");
}
