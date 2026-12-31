use super::models::MODELS;
use super::*;
use crate::fake::Answering;
use crate::hid_usage::keyboard_name;
use crate::small_makers::is_silence;

const RED: Rgb = Rgb::new(255, 0, 0);
const BLUE: Rgb = Rgb::new(0, 0, 255);

struct Keyboard {
    paired: Vec<(u16, u8)>,
    is_away: bool,
    is_decoy: bool,
    profile: u8,
    effect: u8,
    layout: Option<u8>,
    given: Vec<Vec<u8>>,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            paired: Vec::new(),
            is_away: false,
            is_decoy: false,
            profile: 6,
            effect: STEADY,
            layout: Some(5),
            given: Vec::new(),
        }
    }
}

fn answer(keyboard: &mut Keyboard, sent: &[u8]) -> Option<Vec<u8>> {
    let (&report, request) = sent.split_first()?;
    let mut answer = vec![0; request.len()];
    if report == OMNI_REPORT_NUMBER {
        answer[0] = 0xA0;
        answer[2] = keyboard.paired.len() as u8;
        for (n, (product, report)) in keyboard.paired.iter().enumerate() {
            answer[4 + 4 * n..][..2].copy_from_slice(&product.to_le_bytes());
            answer[6 + 4 * n] = *report;
        }
        return Some([vec![report], answer].concat());
    }
    answer[..2].copy_from_slice(&request[..2]);
    let is_refused = match request[..2] {
        _ if keyboard.is_away => true,
        [READ, 0] => {
            answer[4] = if keyboard.is_decoy { NOT_HERE } else { 0 };
            answer[9] = keyboard.effect;
            answer[10] = keyboard.profile;
            false
        }
        [READ, 1] => {
            answer[5] = 80;
            answer[6] = 2;
            answer[8] = 1;
            answer[10] = 60;
            false
        }
        [READ, 0x12] => {
            answer[5] = keyboard.layout.unwrap_or_default();
            keyboard.layout.is_none()
        }
        [0x21, 0] => {
            answer[4] = 3;
            false
        }
        _ => {
            let end = request.iter().rposition(|byte| *byte != 0).map_or(0, |at| at + 1);
            keyboard.given.push(request[..end].to_vec());
            match request[..2] {
                [WRITE, 0] => keyboard.profile = if request[4] == 0 { 6 } else { request[4] },
                [WRITE, 0x2C] => keyboard.effect = request[2],
                [0xC0, 0x81] => keyboard.effect = BY_A_PROGRAM,
                _ => {}
            }
            false
        }
    };
    if is_refused {
        answer = vec![0xFF, 0xAA];
        answer.resize(request.len(), 0);
    }
    Some(match report {
        0 => answer,
        report => [vec![report], answer].concat(),
    })
}

const OMNI_REPORT_NUMBER: u8 = crate::asus::OMNI_REPORT;
type Device = Answering<Keyboard>;

fn open(keyboard: Keyboard, product: u16) -> (Device, Result<Asus<Device>, Error>) {
    let device = Answering::new(keyboard, answer);
    let channel = Channel::new(device.clone(), reports(product)[0], is_allowed).without_waiting();
    (device, Asus::open(channel, product))
}

fn azoth() -> (Device, Asus<Device>) {
    let (device, keyboard) = open(Keyboard::default(), 0x1A83);
    (device, keyboard.unwrap())
}

fn sent(device: &Device) -> Vec<Vec<u8>> {
    std::mem::take(&mut device.state().given)
}

fn number(keyboard: &mut Asus<Device>, id: &str) -> Option<i32> {
    let shown = keyboard.read().unwrap();
    let option = shown.options.into_iter().find(|option| option.id == id)?;
    match option.value {
        OptionValue::Number(number) => Some(number),
        OptionValue::Light(_) => Some(-1),
    }
}

fn set(keyboard: &mut Asus<Device>, id: &str, number: i32) {
    keyboard.set_option(id, OptionValue::Number(number)).unwrap();
}

#[test]
fn it_tells_its_profile_effect_and_sleep() {
    let (_, mut keyboard) = azoth();
    assert_eq!(keyboard.name(), "ROG Azoth");
    assert_eq!(number(&mut keyboard, PROFILE), Some(1));
    assert_eq!(number(&mut keyboard, LIGHT_EFFECT), Some(FIRST_EFFECT));
    assert_eq!(number(&mut keyboard, AUTO_SLEEP), Some(180));
    assert_eq!(number(&mut keyboard, SCREEN_ANIMATION), Some(4));
    let battery = keyboard.battery().unwrap().unwrap();
    assert_eq!(
        (battery.level, battery.charging),
        (BatteryLevel::Percent(80), Charging::Charging)
    );
    // A Falchion counts elsewhere; the wired ones have none.
    let (_, falchion) = open(Keyboard::default(), 0x193C);
    let battery = falchion.unwrap().battery().unwrap().unwrap();
    assert_eq!(battery.level, BatteryLevel::Percent(60));
    let (_, scope) = open(Keyboard::default(), 0x1AB3);
    let mut scope = scope.unwrap();
    assert!(scope.battery().unwrap().is_none());
    assert!(may_have_battery(0x1A83) && may_have_battery(OMNI) && !may_have_battery(0x1AB3));
    assert_eq!(number(&mut scope, SCREEN), None);
    assert_eq!(number(&mut scope, AUTO_SLEEP), None);
}

#[test]
fn every_change_is_one_the_keyboard_knows() {
    let (device, mut keyboard) = azoth();
    set(&mut keyboard, PROFILE, 3);
    assert_eq!(sent(&device), [vec![0x51, 0, 0, 0, 2]]);
    assert_eq!(number(&mut keyboard, PROFILE), Some(3));
    set(&mut keyboard, PROFILE, 1);
    assert_eq!(number(&mut keyboard, PROFILE), Some(1));
    sent(&device);
    set(&mut keyboard, AUTO_SLEEP, 0);
    set(&mut keyboard, LOW_BATTERY, 20);
    set(&mut keyboard, SCREEN_BRIGHTNESS, 75);
    set(&mut keyboard, SCREEN_ANIMATION, 6);
    let wanted = [
        vec![0x51, 0x38, 0, 0, 0xFF],
        vec![0x51, 0x37, 0, 0, 20],
        vec![0x68, 0, 0, 0, 75],
        vec![0x61, 0, 0, 0, 5],
    ];
    assert_eq!(sent(&device), wanted);
    assert_eq!(number(&mut keyboard, LOW_BATTERY), Some(20));
    assert!(keyboard.set_option(AUTO_SLEEP, OptionValue::Number(45)).is_err());
    assert!(keyboard.set_option(PROFILE, OptionValue::Number(7)).is_err());
    assert!(sent(&device).is_empty());
}

#[test]
fn effects_carry_their_colours_and_speed() {
    let (device, mut keyboard) = azoth();
    set(&mut keyboard, LIGHT_EFFECT, FIRST_EFFECT + i32::from(BREATHING));
    assert_eq!(
        sent(&device),
        [vec![0x51, 0x2C, 1, 0, 30, 100, 0, 0, 2, 255], KEEP.to_vec()]
    );
    let blue = OptionValue::Light(LedEffect::Fixed { color: BLUE });
    keyboard.set_option(COLOURS[1], blue).unwrap();
    set(&mut keyboard, SPEED, 100);
    let two = vec![0x51, 0x2C, 1, 0, 10, 100, 16, 0, 2, 255, 0, 0, 0, 0, 255];
    assert_eq!(sent(&device)[2], two);
    // A colour this effect has not is refused.
    assert!(keyboard.set_option(COLOURS[2], blue).is_err());
    let no_first = OptionValue::Light(LedEffect::Off);
    assert!(keyboard.set_option(COLOURS[0], no_first).is_err());
    // A wave is sent in three parts.
    set(&mut keyboard, LIGHT_EFFECT, FIRST_EFFECT + i32::from(WAVE));
    let wave = [
        vec![0x51, 0x2C, 4, 2, 10, 100, 1, 0, 2],
        vec![0x51, 0x2C, 4, 1],
        vec![0x51, 0x2C, 4],
        KEEP.to_vec(),
    ];
    assert_eq!(sent(&device), wave);
    // The keys of the keyboard changed it.
    device.state().effect = CYCLE;
    assert_eq!(
        number(&mut keyboard, LIGHT_EFFECT),
        Some(FIRST_EFFECT + i32::from(CYCLE))
    );
}

#[test]
fn colours_of_keys_are_given_again_when_they_are_gone() {
    let (device, mut keyboard) = azoth();
    let a = number_of(0x04);
    let light = Light::Colours {
        everywhere: RED,
        keys: vec![(a, BLUE)],
    };
    keyboard.set_light(&light).unwrap();
    let painted = sent(&device);
    let lights = keyboard.keys.len();
    assert_eq!(painted.len(), lights.div_ceil(PAINTED));
    assert!(painted.iter().all(|request| request.starts_with(&[0xC0, 0x81])));
    assert_eq!(keyboard.read().unwrap().light, Some(light.clone()));
    assert!(sent(&device).is_empty());
    set(&mut keyboard, BRIGHTNESS, 50);
    let all: Vec<u8> = sent(&device)
        .iter()
        .flat_map(|request| {
            let mut lights = request[4..].to_vec();
            lights.resize(4 * usize::from(request[2]), 0);
            lights
        })
        .collect();
    let (light_of_a, _) = *keyboard.keys.iter().find(|(_, usage)| *usage == 0x04).unwrap();
    assert!(all.as_chunks::<4>().0.contains(&[light_of_a, 0, 0, 127]));
    assert!(all.as_chunks::<4>().0.contains(&[0, 127, 0, 0]));
    // Unplugged, it is back to its own effect.
    device.state().effect = STEADY;
    assert_eq!(keyboard.read().unwrap().light, Some(light));
    assert!(!sent(&device).is_empty());
    // Another start of Rigsapp knows them.
    let given = keyboard.given().unwrap();
    let (_, mut again) = azoth();
    again.recall(given.clone());
    assert_eq!(again.given().unwrap(), given);
    assert!(!again.guesses().contains(&BRIGHTNESS.to_owned()));
}

#[test]
fn off_keeps_the_effect_and_light_comes_back_bright() {
    let (device, mut keyboard) = azoth();
    keyboard.set_light(&Light::Off).unwrap();
    assert_eq!(number(&mut keyboard, BRIGHTNESS), Some(0));
    assert_eq!(keyboard.read().unwrap().light, Some(Light::Off));
    sent(&device);
    keyboard.set_light(&Light::Reactive { colour: BLUE }).unwrap();
    assert_eq!(sent(&device)[0], [0x51, 0x2C, 3, 0, 30, 100, 0, 0, 2, 0, 0, 255]);
    assert_eq!(keyboard.read().unwrap().light, Some(Light::Reactive { colour: BLUE }));
}

#[test]
fn a_key_types_another_or_several_together() {
    let (device, mut keyboard) = azoth();
    let caps = number_of(0x39);
    let job = |keyboard: &mut Asus<Device>| {
        let jobs = keyboard.read().unwrap().jobs;
        jobs.into_iter().find(|job| job.key == caps).unwrap().job
    };
    assert_eq!(job(&mut keyboard), Job::Own);
    let control = Remap::Key {
        usage: 0xE0,
        modifiers: 1,
    };
    keyboard.remap(Layer::Alone, caps, Some(control)).unwrap();
    assert_eq!(sent(&device), [vec![0x51, 0x20, 0x1E, 0, 0x3A], KEEP.to_vec()]);
    assert_eq!(job(&mut keyboard), Job::Other(control));
    let copy = Remap::Key {
        usage: 0x06,
        modifiers: 1,
    };
    keyboard.remap(Layer::Alone, caps, Some(copy)).unwrap();
    let steps = [
        vec![0x51, 0x18, 2, 0, 0x1E],
        vec![0x53, 0x1E, 4, 0, 0x3A, 2, 0, 0, 0x30, 2, 0, 0, 0x30, 1, 0, 0, 0x3A, 1],
        vec![0x53, 0x1E, 1, 1, 0xFF],
        KEEP.to_vec(),
    ];
    assert_eq!(sent(&device), steps);
    keyboard.remap(Layer::Alone, caps, Some(Remap::Media(0xE9))).unwrap();
    assert_eq!(sent(&device)[0], [0x51, 0x20, 0x1E, 0, 0xBB]);
    // Another profile has its own.
    device.state().profile = 2;
    assert_eq!(job(&mut keyboard), Job::Own);
    device.state().profile = 6;
    keyboard.remap(Layer::Alone, caps, None).unwrap();
    assert_eq!(sent(&device)[0], [0x51, 0x20, 0x1E, 0, 0x1E]);
    assert_eq!(job(&mut keyboard), Job::Own);
    for impossible in [
        Remap::Nothing,
        Remap::Key {
            usage: 0x68,
            modifiers: 0,
        },
        Remap::Key {
            usage: 0x68,
            modifiers: 7,
        },
    ] {
        assert!(keyboard.remap(Layer::Alone, caps, Some(impossible)).is_err());
    }
    assert!(keyboard.remap(Layer::WithFn, caps, None).is_err());
    assert!(sent(&device).is_empty());
}

#[test]
fn a_keyboard_of_zones_has_no_colour_by_key() {
    let (device, keyboard) = open(Keyboard::default(), 0x1945);
    let mut keyboard = keyboard.unwrap();
    let light = Light::Colours {
        everywhere: RED,
        keys: vec![(number_of(4), BLUE)],
    };
    assert!(keyboard.set_light(&light).is_err());
    keyboard
        .set_light(&Light::Breathing {
            colour: BLUE,
            period_ms: 4000,
            brightness: 100,
        })
        .unwrap();
    assert_eq!(sent(&device)[0], [0x51, 0x2C, 1, 0, 1, 100, 0, 0, 0, 0, 255]);
    let wave = keyboard.lights().kinds().contains(&LightKind::Wave);
    assert!(wave);
    set(&mut keyboard, LIGHT_EFFECT, FIRST_EFFECT + i32::from(WAVE));
    let requests = sent(&device);
    assert_eq!(requests.len(), 3);
    assert!(requests[..2].iter().all(|request| request[2] == ZONES_WAVE));
    assert_eq!(
        number(&mut keyboard, LIGHT_EFFECT),
        Some(FIRST_EFFECT + i32::from(WAVE))
    );
}

#[test]
fn behind_the_omni_receiver_it_is_the_keyboard_that_answers() {
    let paired = Keyboard {
        paired: vec![(0x1A72, 3), (0x1B42, OMNI_KEYBOARD)],
        ..Keyboard::default()
    };
    let (_, keyboard) = open(paired, OMNI);
    assert_eq!(keyboard.unwrap().name(), "ROG Azoth Extreme");
    let alone = Keyboard {
        paired: vec![(0x1A72, 3)],
        ..Keyboard::default()
    };
    assert!(is_silence(&open(alone, OMNI).1.err().unwrap()));
    let away = Keyboard {
        is_away: true,
        ..Keyboard::default()
    };
    assert!(is_silence(&open(away, 0x1A85).1.err().unwrap()));
    let decoy = Keyboard {
        is_decoy: true,
        ..Keyboard::default()
    };
    assert!(open(decoy, 0x1AB3).1.is_err());
}

#[test]
fn only_its_own_collection_is_opened() {
    assert!(is_known(ASUS, 0x1A83, (0xFF00, 1), 1));
    assert!(!is_known(ASUS, 0x1A83, (0xFF00, 1), 2));
    assert!(!is_known(ASUS, 0x1A83, (0x0001, 6), 1));
    assert!(!is_known(ASUS, 0x19AF, (0xFF72, 0xA1), 2));
    assert!(is_known(ASUS, OMNI, (0xFF00, 1), 2));
    for page in [0x0001, 0x000C, 0xFF01, OMNI_PAGE] {
        assert!(!is_known(ASUS, OMNI, (page, 1), 2));
    }
    assert!(!is_known(0x046D, 0x1A83, (0xFF00, 1), 1));
}

#[test]
fn nothing_else_is_ever_sent() {
    for forbidden in [
        &[0x50, 0x40][..],
        &[0x51, 0x22, 0, 0],
        &[0x53, 1, 5, 0],
        &[0xC0, 0x82, 1, 0],
        &[0x60, 0, 0, 0, 1],
        &[0xA0, 0],
    ] {
        assert!(!is_allowed(forbidden));
    }
}

/// Each light is once, and each key has a name, a number and ASUS' own number.
#[test]
fn every_model_has_right_keys() {
    let mut products: Vec<u16> = Vec::new();
    for model in MODELS {
        products.extend(model.products);
        for is_iso in [false, true] {
            let keys = models::keys(model.size, is_iso);
            let mut lights: Vec<u8> = keys.iter().map(|(light, _)| *light).collect();
            lights.sort_unstable();
            lights.dedup();
            assert_eq!(lights.len(), keys.len(), "{}", model.name);
            for (_, usage) in keys.into_iter().filter(|(_, usage)| *usage != 0) {
                assert!(
                    (usage == 0x32 || keyboard_name(usage).is_some()) && code_of(usage).is_some(),
                    "{} {usage:02X}",
                    model.name
                );
            }
        }
    }
    let count = products.len();
    products.sort_unstable();
    products.dedup();
    assert_eq!(products.len(), count);
}

#[test]
fn it_is_lit_for_a_moment_without_keeping_it() {
    let (device, mut keyboard) = azoth();
    keyboard
        .set_light(&Light::Breathing {
            colour: Rgb::new(1, 2, 3),
            period_ms: 4000,
            brightness: 100,
        })
        .unwrap();
    let kept = sent(&device);
    assert_eq!(kept.last().unwrap()[..2], KEEP);
    let live = keyboard.live().unwrap();
    assert!(live.may_stay && live.hides_own && !live.by_itself);
    let own = keyboard.own_light().unwrap();
    keyboard.lend().unwrap();
    let light = Light::Colours {
        everywhere: Rgb::new(9, 8, 7),
        keys: Vec::new(),
    };
    let picture = crate::drawn_lights::on_keys(&live.lights.keys, &light, 0);
    keyboard.show_live(&light, &picture, &[]).unwrap();
    let shown = sent(&device);
    assert!(shown.len() > 4 && shown.iter().all(|request| request[..2] == [0xC0, 0x81]));
    keyboard.show_live(&light, &picture, &picture).unwrap();
    assert!(sent(&device).is_empty());
    // The same as before, but for the request that keeps it.
    keyboard.take_back(&own).unwrap();
    assert_eq!(sent(&device), kept[..kept.len() - 1]);
}

#[test]
fn by_radio_it_plays_its_own_effects() {
    let (device, keyboard) = open(Keyboard::default(), 0x1A85);
    let mut keyboard = keyboard.unwrap();
    let live = keyboard.live().unwrap();
    assert!(live.by_itself);
    let stars = Light::Starlight {
        colour: Rgb::new(9, 8, 7),
    };
    let own = keyboard.own_light().unwrap();
    keyboard.lend().unwrap();
    keyboard.show_live(&stars, &[], &[]).unwrap();
    keyboard.take_back(&own).unwrap();
    let sent = sent(&device);
    assert_eq!(sent[0][..3], [WRITE, 0x2C, STARS]);
    assert_eq!(sent[1][..3], [WRITE, 0x2C, STEADY]);
    assert!(sent.iter().all(|request| request[..2] != KEEP));
}
