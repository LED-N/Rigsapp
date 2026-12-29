use super::models::{MODELS, of};
use super::*;
use crate::fake::SimulatedCloud;
use crate::listing::{Collection, HidList};

fn open(simulated: &SimulatedCloud, product: (u16, u16)) -> Cloud<SimulatedCloud> {
    Cloud::with_pause(simulated.clone(), of(product.0, product.1).unwrap(), Duration::ZERO)
}

fn read(headset: &mut Cloud<SimulatedCloud>) -> (Vec<(String, i32)>, Vec<&'static str>) {
    let (options, untold) = headset.read_options().unwrap();
    let shown = options.into_iter().map(|option| {
        let value = option.value.number().unwrap();
        assert!(option.accepts(value.into()), "{}", option.id);
        (option.id, value)
    });
    (shown.collect(), untold)
}

fn shown(all: &[(&str, i32)]) -> Vec<(String, i32)> {
    all.iter().map(|(id, value)| ((*id).to_owned(), *value)).collect()
}

const CORE: (u16, u16) = (0x03F0, 0x0995);

#[test]
fn a_cloud_ii_core_tells_all_and_keeps_what_it_is_given() {
    let fake = SimulatedCloud::cloud_3();
    let mut headset = open(&fake, CORE);
    let status = headset.battery().unwrap();
    assert_eq!(
        (status.level, status.charging),
        (BatteryLevel::Percent(64), Charging::Charging)
    );
    let expected = [
        ("sidetone", 1),
        ("sidetone-volume", -2),
        ("microphone-muted", 0),
        ("microphone-noise", 1),
        ("playback-muted", 0),
        ("auto-off", 20),
    ];
    assert_eq!(read(&mut headset), (shown(&expected), vec![]));
    headset.set_option("sidetone-volume", (-5).into()).unwrap();
    let off = headset.set_option("auto-off", 60.into()).unwrap();
    assert_eq!(off.value, 60.into());
    assert_eq!(fake.state().told, [vec![0x05, 0xFB], vec![0x02, 60]]);
    assert!(headset.set_option("sidetone-volume", 6.into()).is_err());
    assert!(headset.set_option("auto-off", 7.into()).is_err());
    assert_eq!(fake.state().told.len(), 2);
}

#[test]
fn a_cloud_iii_s_counts_in_seconds() {
    let fake = SimulatedCloud::cloud_3_s();
    let mut headset = open(&fake, (0x03F0, 0x06BE));
    assert_eq!(headset.battery().unwrap().level, BatteryLevel::Percent(80));
    let expected = [
        ("sidetone", 0),
        ("microphone-muted", 0),
        ("voice-prompts", 0),
        ("auto-off", 30),
    ];
    assert_eq!(read(&mut headset), (shown(&expected), vec!["voice-prompts"]));
    headset.set_option("auto-off", 10.into()).unwrap();
    headset.set_option("sidetone", 1.into()).unwrap();
    assert_eq!(fake.state().told, [vec![0x4A, 0x02, 0x58], vec![0x0D, 1]]);
}

#[test]
fn a_cloud_ii_does_not_tell_its_sidetone() {
    let fake = SimulatedCloud::cloud_2();
    let mut headset = open(&fake, (0x0951, 0x1718));
    assert_eq!(headset.battery().unwrap().level, BatteryLevel::Percent(55));
    let expected = [("sidetone", 0), ("auto-off", 10)];
    assert_eq!(read(&mut headset), (shown(&expected), vec!["sidetone"]));
    assert_eq!(headset.set_option("sidetone", 1.into()).unwrap().value, 1.into());
}

#[test]
fn a_cloud_flight_tells_its_voltage() {
    let fake = SimulatedCloud::cloud_flight();
    let mut headset = open(&fake, (0x0951, 0x16C4));
    let status = headset.battery().unwrap();
    assert_eq!(
        status.level,
        BatteryLevel::Estimated {
            millivolts: 3650,
            percent: 52
        }
    );
    fake.state().answers.insert(5, vec![0x10, 0x20]);
    assert_eq!(headset.battery().unwrap().charging, Charging::Charging);
    assert_eq!(read(&mut headset), (vec![], vec![]));
}

#[test]
fn a_headset_that_is_off_is_silent() {
    let fake = SimulatedCloud::cloud_3();
    fake.state().answers.insert(0x82, vec![0]);
    assert!(is_silence(&open(&fake, CORE).battery().unwrap_err()));
    let gone = SimulatedCloud::cloud_2();
    gone.state().is_off = true;
    let error = open(&gone, (0x0951, 0x1718)).battery().unwrap_err();
    assert!(is_silence(&error));
    let empty = SimulatedCloud::cloud_2();
    empty.state().answers.insert(2, vec![0; 4]);
    assert!(is_silence(&open(&empty, (0x0951, 0x1718)).battery().unwrap_err()));
}

#[test]
fn only_known_commands_leave() {
    for model in &MODELS {
        let dialect = &model.dialect;
        let mut taken = Vec::new();
        for command in 0..=u8::MAX {
            for value in [&[][..], &[1], &[0, 0], &[1, 1, 1]] {
                for head in [dialect.ask, dialect.set] {
                    if model.takes(&[head, &[command], value].concat()) {
                        taken.push(command);
                    }
                }
            }
        }
        let known = |command: &u8| {
            model.questions().any(|known| known == *command)
                || model.settings.iter().any(|setting| setting.set == *command)
        };
        assert!(taken.iter().all(known), "{}", model.name);
        // What changes something by being asked, or belongs to the pairing.
        let never: &[u8] = match dialect.ask[0] {
            0x66 => &[0x1E, 0x81, 0x83],
            0x0C => &[0x5F],
            _ => &[0x01],
        };
        assert!(never.iter().all(|command| !taken.contains(command)), "{}", model.name);
    }
}

#[test]
fn only_the_vendor_collections_of_a_dongle_are_used() {
    let collection = |usages, interface, path| Collection::sample(CORE, usages, interface, "dongle", path);
    let list = HidList {
        collections: vec![
            collection((0xFF90, 1), 3, "second"),
            collection((0x000C, 1), 3, "volume keys"),
            collection((0xFF00, 1), 0, "first"),
        ],
    };
    let found = find_endpoints(&list);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].paths, ["first", "second"]);
}

#[test]
fn a_dongle_belongs_to_one_model() {
    let mut all: Vec<_> = MODELS.iter().flat_map(|model| model.products).collect();
    let count = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), count);
}
