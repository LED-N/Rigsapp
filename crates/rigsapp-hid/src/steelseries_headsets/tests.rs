use std::time::Duration;

use super::models::{MODELS, model};
use super::*;
use crate::fake::SimulatedArctis;

fn open(simulated: SimulatedArctis, product_id: u16) -> Arctis<SimulatedArctis> {
    Arctis::with_pause(simulated, model(product_id).unwrap(), Duration::ZERO)
}

type Shown = Vec<(String, i32)>;

fn read(headset: &mut Arctis<SimulatedArctis>) -> (Shown, Vec<String>) {
    let (mut options, mut untold) = headset.read_options().unwrap();
    // The bands have their own tests.
    options.retain(|option| !option.id.starts_with(EQUALIZER));
    untold.retain(|id| !id.starts_with(EQUALIZER));
    let shown = options.into_iter().map(|option| {
        let value = option.value.number().unwrap();
        assert!(option.accepts(value.into()), "{}", option.id);
        (option.id, value)
    });
    (shown.collect(), untold)
}

fn shown(all: &[(&str, i32)]) -> Shown {
    all.iter().map(|(id, value)| ((*id).to_owned(), *value)).collect()
}

/// What is sent for this value.
fn sent(headset: &mut Arctis<SimulatedArctis>, id: &str, value: i32) -> Vec<u8> {
    let option = headset.set_option(id, value.into()).unwrap();
    assert_eq!(option.value, value.into());
    headset.transport.told.pop().unwrap()
}

#[test]
fn a_dongle_tells_the_battery_and_the_settings() {
    let mut headset = open(SimulatedArctis::nova_7_gen_2(), 0x227E);
    let status = headset.battery().unwrap().unwrap();
    assert_eq!(
        (status.level, status.charging),
        (BatteryLevel::Percent(76), Charging::Discharging)
    );
    let expected = [
        ("sidetone", 2),
        ("microphone-volume", 5),
        ("microphone-light", 1),
        ("volume-limiter", 1),
        ("auto-off", 15),
        ("bluetooth-on", 1),
        ("bluetooth-call", 2),
    ];
    assert_eq!(read(&mut headset), (shown(&expected), vec![]));
    assert_eq!(sent(&mut headset, "auto-off", 90), [0xA3, 90]);
    assert_eq!(sent(&mut headset, "volume-limiter", 0), [0x3A, 0]);
}

#[test]
fn the_first_nova_7_tells_its_battery_only() {
    let mut headset = open(SimulatedArctis::nova_7(), 0x2202);
    assert_eq!(headset.battery().unwrap().unwrap().level, BatteryLevel::Percent(75));
    let (options, untold) = read(&mut headset);
    assert_eq!(options.len(), untold.len());
    assert!(headset.transport.told.is_empty());
}

#[test]
fn the_nova_5_numbers_some_things_its_own_way() {
    let mut headset = open(SimulatedArctis::nova_5(), 0x2232);
    assert_eq!(headset.battery().unwrap().unwrap().charging, Charging::Charging);
    let expected = [
        ("sidetone", 4),
        ("microphone-volume", 11),
        ("microphone-light", 2),
        ("volume-limiter", 0),
        ("auto-off", 0),
        ("long-range", 0),
    ];
    assert_eq!(read(&mut headset), (shown(&expected), vec![]));
    assert_eq!(sent(&mut headset, "microphone-light", 3), [0xAE, 10]);
    assert_eq!(sent(&mut headset, "long-range", 1), [0x35, 0]);
}

#[test]
fn a_wired_headset_answers_nothing() {
    let mut headset = open(SimulatedArctis::nova_3(), 0x12EC);
    assert_eq!(headset.battery().unwrap(), None);
    let (options, untold) = read(&mut headset);
    assert_eq!((options.len(), untold.len()), (3, 3));
    assert_eq!(sent(&mut headset, "sidetone", 3), [0x39, 3]);
}

#[test]
fn stations_have_noise_cancelling() {
    let mut pro = open(SimulatedArctis::nova_pro(), 0x12E0);
    assert_eq!(pro.battery().unwrap().unwrap().level, BatteryLevel::Percent(75));
    let expected = [
        ("noise-mode", 2),
        ("transparency", 4),
        ("sidetone", 1),
        ("microphone-volume", 9),
        ("microphone-light", 7),
        ("high-gain", 1),
        ("auto-off", 60),
        ("long-range", 1),
        ("bluetooth-on", 1),
        ("bluetooth-call", 2),
        ("line-out", 1),
        ("stream-pc", 100),
        ("stream-aux", 40),
        ("stream-microphone", 0),
        ("station-brightness", 8),
        ("station-simple", 0),
    ];
    assert_eq!(read(&mut pro), (shown(&expected), vec![]));
    assert_eq!(sent(&mut pro, "auto-off", 30), [0xC1, 5]);

    let mut omni = open(SimulatedArctis::omni(), 0x2290);
    assert_eq!(omni.battery().unwrap().unwrap().level, BatteryLevel::Percent(55));
    let expected = [
        ("noise-mode", 1),
        ("noise-strength", 2),
        ("transparency", 3),
        ("sidetone", 6),
        ("microphone-volume", 8),
        ("microphone-noise-level", 2),
        ("microphone-light", 10),
        ("volume-limiter", 1),
        ("auto-off", 0),
        ("bluetooth-on", 0),
        ("bluetooth-call", 1),
        ("line-out", 2),
        ("stream-pc", 90),
        ("stream-aux", 80),
        ("stream-microphone", 70),
        ("station-brightness", 9),
        ("station-screen-off", 15),
        ("station-dims", 1),
        ("station-simple", 1),
        ("station-shows", 2),
        ("microphone-tone", 6),
        ("bluetooth-tone", 3),
    ];
    assert_eq!(read(&mut omni), (shown(&expected), vec![]));
    assert_eq!(sent(&mut omni, "sidetone", 0), [0x38, 0, 1]);
    assert_eq!(sent(&mut omni, "sidetone", 7), [0x38, 1, 7]);
    assert_eq!(sent(&mut omni, "microphone-noise-level", 3), [0x3C, 1, 3, 1]);
    // The volumes of a stream go together; a ready-made curve goes whole.
    assert_eq!(sent(&mut omni, "stream-aux", 10), [0x47, 90, 90, 10, 70]);
    assert_eq!(sent(&mut omni, "stream-pc", 50), [0x47, 50, 50, 10, 70]);
    let tone = sent(&mut omni, "microphone-tone", 1);
    assert_eq!((tone.len(), &tone[..5]), (79, &b"\x1D\x01BAL"[..]));
    assert_eq!(tone[69..], [0x88, 0, 0, 0xE2, 0xEC, 0, 20, 30, 10, 0]);
    omni.transport.answers.remove(&0x20);
    assert_eq!(read(&mut omni).1.len(), 10);
}

#[test]
fn earbuds_count_the_first_to_run_out_and_keep_the_other_gestures() {
    let mut buds = open(SimulatedArctis::gamebuds(), 0x230A);
    assert_eq!(buds.battery().unwrap().unwrap().level, BatteryLevel::Percent(44));
    let (options, untold) = read(&mut buds);
    assert!(untold.is_empty());
    assert_eq!(options.len(), 14);
    assert_eq!(options[3], ("sidetone".to_owned(), 2));
    assert_eq!(options[13], ("tap-right-2".to_owned(), 0xB5));
    let told = sent(&mut buds, "tap-right-2", 0xE9);
    assert_eq!(told.len(), 27);
    assert_eq!(told[..10], [0xC9, 0xCD, 0xCD, 0x50, 0xE9, 0xE9, 0x52, 7, 8, 9]);
    // One in its case does not count; both, and they are away.
    buds.transport.say(0xB0, 4, &[2]);
    assert_eq!(buds.battery().unwrap().unwrap().level, BatteryLevel::Percent(60));
    // Without the gestures, none is offered: the others would be lost.
    buds.transport.say(0xB0, 14, &[0; 26]);
    assert_eq!(read(&mut buds).0.len(), 10);
    assert!(buds.set_option("tap-right-2", 0xE9.into()).is_err());
    assert!(buds.transport.told.is_empty());
}

#[test]
fn a_headset_off_is_silent() {
    for (mut simulated, product_id) in [
        (SimulatedArctis::nova_7(), 0x2202),
        (SimulatedArctis::nova_5(), 0x2232),
        (SimulatedArctis::nova_pro(), 0x12E0),
        (SimulatedArctis::omni(), 0x2290),
        (SimulatedArctis::gamebuds(), 0x230A),
        (SimulatedArctis::first(), 0x12B3),
        (SimulatedArctis::arctis_9(), 0x12C2),
        (SimulatedArctis::arctis_pro(), 0x1290),
    ] {
        simulated.turn_off();
        let mut headset = open(simulated, product_id);
        assert!(is_silence(&headset.battery().unwrap_err()), "{product_id:04X}");
        assert!(is_silence(&headset.read_options().unwrap_err()));
    }
}

#[test]
fn nothing_else_can_be_sent() {
    let numbers: Vec<u16> = MODELS.iter().flat_map(|model| model.products).copied().collect();
    let mut once = numbers.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), numbers.len());
    for model in MODELS {
        let mut headset = Arctis::with_pause(SimulatedArctis::nova_7(), model, Duration::ZERO);
        // Keep for good, light, serial number, sound source, reset, firmware.
        for command in [0x01, 0x02, 0x08, 0x09, 0x49, 0x8D, 0x90, 0xAA] {
            for values in [&[][..], &[0], &[1], &[1, 1]] {
                let packet = [&[command], values].concat();
                assert!(headset.send(&packet).is_err(), "{} takes {packet:02X?}", model.name);
            }
        }
        // Half a curve, another slot, bands out of reach.
        for packet in [
            &[0x33, 20][..],
            &[0x33, 20, 20, 20, 20, 20, 20, 20, 20, 20, 90],
            &[0x2E, 1],
            &[0x1B, 0],
            &[0x1D, 0],
            &[0xA5, 0, 1, b'x'],
            &[0xA7, 0, 1],
        ] {
            assert!(headset.send(packet).is_err(), "{} takes {packet:02X?}", model.name);
        }
        assert!(headset.set_option("equalizer-0", 40.into()).is_err());
        assert!(headset.set_option("equalizer-10", 0.into()).is_err());
        for setting in model.settings {
            assert!(headset.send(&[setting.command, 0xFE]).is_err(), "{}", setting.id);
            assert!(setting.values.sent(setting.factory).is_some(), "{}", setting.id);
            assert!(headset.set_option(setting.id, 9999.into()).is_err());
        }
        assert!(headset.transport.told.is_empty());
    }
}

fn bands(headset: &mut Arctis<SimulatedArctis>) -> Vec<i32> {
    let (options, _) = headset.read_options().unwrap();
    let bands = options.iter().filter(|option| option.id.starts_with(EQUALIZER));
    bands.map(|option| option.value.number().unwrap()).collect()
}

/// Changes the first and the last band, and gives back what was sent.
fn curve(headset: &mut Arctis<SimulatedArctis>) -> Vec<Vec<u8>> {
    let bands = [("equalizer-0", 6), ("equalizer-9", -5)].map(|(id, gain)| (id.to_owned(), gain.into()));
    assert_eq!(headset.set_bands(&bands).unwrap().len(), 2);
    std::mem::take(&mut headset.transport.told)
}

#[test]
fn a_curve_of_gains_is_sent_whole() {
    let mut old = open(SimulatedArctis::nova_7(), 0x2202);
    assert_eq!(curve(&mut old), [[0x33, 32, 20, 20, 20, 20, 20, 20, 20, 20, 10]]);
    // The bands already given stay.
    old.set_option("equalizer-1", 1.into()).unwrap();
    assert_eq!(old.transport.told[0][..4], [0x33, 32, 22, 20]);

    let mut pro = open(SimulatedArctis::nova_pro(), 0x12E0);
    pro.transport.say(0x20, 5, &[4, 24, 20, 20, 20, 20, 20, 20, 20, 20, 0]);
    assert_eq!(bands(&mut pro), [2, 0, 0, 0, 0, 0, 0, 0, 0, -10]);
    assert_eq!(curve(&mut pro)[1], [0x2E, 4]);
    pro.transport.say(0x20, 5, &[1]);
    assert_eq!(bands(&mut pro), [0; 10]);
    assert!(pro.read_options().unwrap().1.contains(&"equalizer-0".to_owned()));
}

#[test]
fn a_curve_of_filters_has_a_name_first() {
    for (simulated, product_id, name, bands_at, low, high) in [
        (SimulatedArctis::nova_5(), 0x2232, &[0xA5, 0, 1][..], 1, 32, 10),
        (SimulatedArctis::nova_7_gen_2(), 0x227E, &[0xA7, 0, 1], 2, 60, 0xCE),
        (SimulatedArctis::gamebuds(), 0x230A, &[0x19, 0, 1], 1, 60, 0xCE),
    ] {
        let mut headset = open(simulated, product_id);
        let sent = curve(&mut headset);
        assert_eq!(sent[0], [name, b"RigsApp"].concat(), "{product_id:04X}");
        let filters = &sent[1][bands_at..];
        assert_eq!(filters.len(), 60);
        assert_eq!(filters[..6], [32, 0, 4, low, 0x86, 0x05]);
        assert_eq!(filters[54..], [0x80, 0x3E, 5, high, 0x86, 0x05]);
        // Told back as it was sent.
        let question = if product_id == 0x227E { 0x32 } else { 0x20 };
        headset.transport.say(question, bands_at, filters);
        assert_eq!(bands(&mut headset), [6, 0, 0, 0, 0, 0, 0, 0, 0, -5]);
    }
    let mut gen_2 = open(SimulatedArctis::nova_7_gen_2(), 0x227E);
    assert_eq!(curve(&mut gen_2)[2], [0x27]);
}

#[test]
fn the_newest_stations_take_a_curve_in_one_report() {
    let mut omni = open(SimulatedArctis::omni(), 0x2290);
    let sent = curve(&mut omni);
    assert_eq!((sent.len(), sent[0].len()), (1, 129));
    assert_eq!(sent[0][..11], *b"\x1B\x04RigsApRig");
    assert_eq!(sent[0][69..75], [32, 0, 4, 60, 0x86, 0x05]);
    omni.transport.say(0x20, 61, &sent[0][69..]);
    assert_eq!(bands(&mut omni)[0], 6);
}

#[test]
fn the_older_ones_have_their_own_words() {
    let mut first = open(SimulatedArctis::first(), 0x12B3);
    assert_eq!(first.battery().unwrap().unwrap().level, BatteryLevel::Percent(64));
    let expected = [("sidetone", 9), ("microphone-volume", 80), ("auto-off", 30)];
    assert_eq!(read(&mut first), (shown(&expected), vec!["auto-off".to_owned()]));
    assert_eq!(sent(&mut first, "sidetone", 0), [0x35, 0, 0, 0]);
    assert_eq!(sent(&mut first, "sidetone", 18), [0x35, 1, 0, 18]);
    assert_eq!(sent(&mut first, "microphone-volume", 50), [0x33, 0, 50]);

    let mut nine = open(SimulatedArctis::arctis_9(), 0x12C2);
    assert_eq!(nine.battery().unwrap().unwrap().level, BatteryLevel::Percent(50));
    assert_eq!(read(&mut nine).0, shown(&[("sidetone", 1), ("auto-off", 30)]));
    assert_eq!(sent(&mut nine, "auto-off", 10), [0x04, 0, 0x02, 0x58]);
    assert_eq!(sent(&mut nine, "sidetone", 3), [0x06, 0, 0xFD]);

    let mut pro = open(SimulatedArctis::arctis_pro(), 0x1290);
    assert_eq!(pro.battery().unwrap().unwrap().level, BatteryLevel::Percent(75));
    assert_eq!(sent(&mut pro, "auto-off", 90), [0x3C, 0xAA, 9]);
    assert_eq!(sent(&mut pro, "station-idle-after", 120), [0x60, 0xAA, 12]);

    let mut four = open(SimulatedArctis::nova_7(), 0x12F2);
    assert_eq!(sent(&mut four, "microphone-light", 2), [0xAE, 2, 1, 20]);
    assert_eq!(curve(&mut four)[0][1], 36);
    let mut seven = open(SimulatedArctis::first(), 0x1260);
    assert_eq!(sent(&mut seven, "dongle-lamp", 0), [0x55, 1, 0]);
}
