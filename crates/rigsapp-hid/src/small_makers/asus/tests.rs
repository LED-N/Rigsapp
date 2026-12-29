use std::collections::BTreeMap;

use super::super::{is_silence, number_of};
use super::*;
use crate::fake::Answering;
use crate::logitech_hidpp20::options::OptionValue;

/// A mouse of four steps, unless `stages` says otherwise, that keeps its values where its
/// documentation puts them.
struct Mouse {
    report: u8,
    paired: Vec<(u16, u8)>,
    is_fast: bool,
    is_away: bool,
    /// Requests it does not know, by their first bytes.
    unknown: Vec<Vec<u8>>,
    stages: usize,
    /// The answers, by what is asked, from the first byte.
    pages: BTreeMap<Vec<u8>, Vec<u8>>,
    given: Vec<Vec<u8>>,
    kept: usize,
}

fn put(page: &mut [u8], at: usize, bytes: &[u8]) {
    page[at..at + bytes.len()].copy_from_slice(bytes);
}

fn page(ask: &[u8], values: &[(usize, &[u8])]) -> (Vec<u8>, Vec<u8>) {
    let mut page = vec![0; 63];
    put(&mut page, 0, ask);
    for (at, bytes) in values {
        put(&mut page, *at, bytes);
    }
    (ask.to_vec(), page)
}

impl Mouse {
    fn new(report: u8, stages: usize) -> Self {
        let own: Vec<u8> = OWN_KEYS.iter().flat_map(|code| code.to_le_bytes()).collect();
        let side: Vec<u8> = OWN_SIDE_KEYS.iter().flat_map(|code| code.to_le_bytes()).collect();
        let xy: Vec<u8> = [7u16, 15, 31, 63]
            .iter()
            .flat_map(|code| [*code as u8, 0, *code as u8, 0])
            .collect();
        let x: Vec<u8> = [7u8, 15, 31, 63]
            .iter()
            .take(stages)
            .flat_map(|code| [*code, 0])
            .collect();
        let sensor = 4 + 2 * stages;
        let light = [0, 100, 9, 8, 7];
        let pages = [
            page(&[0x12, 0], &[(10, &[1, 2]), (18, &[4])]),
            page(&[0x12, 4, 0], &[(4, &x), (sensor, &[3, 0, 3, 0, 1, 0, 0xFB, 0xFF])]),
            page(&[0x12, 4, 1], &[(4, &[2]), (6, &[5])]),
            page(&[0x12, 4, 2], &[(4, &xy)]),
            page(&[0x12, 4, 3], &[(4, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])]),
            page(&[0x12, 4, 4], &[]),
            page(&[0x12, 5, 0], &[(4, &own)]),
            page(&[0x12, 5, 1], &[(4, &side)]),
            page(&[0x12, 6], &[(7, &[1])]),
            page(&[0x12, 7], &[(4, &[80, 1, 20, 0x10, 0x0F, 0, 1, 1])]),
            page(&[0x12, 3, 0], &[(4, &light)]),
            page(&[0x12, 3, 1], &[(4, &light)]),
            page(&[0x12, 3, 2], &[(4, &light)]),
            page(&[0x12, 0x14], &[(4, &[0, 5, 31, 0])]),
        ];
        Self {
            report,
            paired: Vec::new(),
            is_fast: false,
            is_away: false,
            unknown: Vec::new(),
            stages,
            pages: pages.into_iter().collect(),
            given: Vec::new(),
            kept: 0,
        }
    }

    fn page(&mut self, ask: &[u8]) -> &mut Vec<u8> {
        self.pages.get_mut(ask).unwrap()
    }

    fn set_value(&mut self, number: usize, value: &[u8]) {
        let stages = self.stages;
        match number {
            7 => self.page(&[0x12, 4, 1])[4] = value[0],
            8 => self.page(&[0x12, 4, 1])[6] = value[0],
            9 => self.page(&[0x12, 0])[11] = value[0],
            0x0A => {
                self.page(&[0x12, 0])[18] = value[0];
                // The others start again from nothing.
                self.page(&[0x12, 4, 2])[4..20].fill(0);
            }
            0x0B => put(self.page(&[0x12, 4, 0]), 10 + 2 * stages, &value[..2]),
            0x12 => self.page(&[0x12, 4, 4])[4] = value[0],
            step if step < stages => {
                put(self.page(&[0x12, 4, 0]), 4 + 2 * step, &value[..2]);
                put(
                    self.page(&[0x12, 4, 2]),
                    4 + 4 * step,
                    &[&value[..2], &value[..2]].concat(),
                );
                put(self.page(&[0x12, 4, 3]), 4 + 3 * step, &value[2..5]);
            }
            field => self.page(&[0x12, 4, 0])[4 + 2 * field] = value[0],
        }
    }

    fn take(&mut self, request: &[u8]) {
        let end = request.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
        self.given.push(request[..end].to_vec());
        match *request {
            [0x50, 2, profile, ..] => self.page(&[0x12, 0])[10] = profile,
            [0x50, 3, ..] => self.kept += 1,
            [0x51, 0x31, number, 0, ..] => self.set_value(number.into(), &request[4..]),
            [0x51, 0x35, 0xFF, 0, 0xFF, high, ..] | [0x51, 0x35, 0, 0, high, ..] => {
                self.page(&[0x12, 6])[7] = high;
            }
            [0x51, 0x37, 0, 0, sleep, 0, warning, kind, charged, ..] => {
                let page = self.page(&[0x12, 7]);
                put(page, 5, &[sleep, warning]);
                put(page, 10, &[kind, charged]);
            }
            [0x51, 0x42, 0, 0, 0, ..] => {}
            [0x51, 0x28, zone, 0, ..] => {
                let zones = if zone == 3 { vec![0, 1, 2] } else { vec![zone] };
                for zone in zones {
                    let page = self.page(&[0x12, 3, zone]);
                    put(page, 4, &request[4..9]);
                    put(page, 10, &request[9..12]);
                }
            }
            [0x51, 0x21, 0, 0, ..] => {
                let own = u16::from_le_bytes([request[4], request[5]]);
                let (group, index) = match OWN_KEYS.iter().position(|key| *key == own) {
                    Some(index) => (0, index),
                    None => (1, OWN_SIDE_KEYS.iter().position(|key| *key == own).unwrap()),
                };
                put(self.page(&[0x12, 5, group]), 4 + 2 * index, &request[6..8]);
            }
            [0x51, 0x44, 0, 0, ..] => put(self.page(&[0x12, 0x14]), 4, &request[4..8]),
            _ => panic!("a request that must never be sent: {request:02X?}"),
        }
    }
}

fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
    let len = if mouse.report == 0 { 65 } else { 64 };
    assert_eq!(report.len(), len);
    let (number, request) = (report[0], &report[1..]);
    let with_number = |mut answer: Vec<u8>| {
        answer.resize(len - 1, 0);
        if number != 0 {
            answer.insert(0, number);
        }
        Some(answer)
    };
    if number == 1 {
        assert_eq!(request[..2], [0xA0, 0]);
        let mut answer = vec![0xA0, 0, mouse.paired.len() as u8, 0];
        for (product, report) in &mouse.paired {
            answer.extend(product.to_le_bytes());
            answer.extend([*report, 0]);
        }
        return with_number(answer);
    }
    assert_eq!(number, mouse.report);
    if mouse.is_away || mouse.unknown.iter().any(|start| request.starts_with(start)) {
        return with_number(vec![0xFF, 0xAA]);
    }
    if request[0] == 0x7D {
        return with_number(vec![0x7D, 0x20, 2, 0, mouse.is_fast.into()]);
    }
    if request[0] == 0x12 {
        let known = mouse.pages.iter().filter(|(ask, _)| request.starts_with(ask));
        let (_, page) = known.max_by_key(|(ask, _)| ask.len()).unwrap();
        return with_number(page.clone());
    }
    mouse.take(request);
    with_number(request.to_vec())
}

fn open_with(mouse: Mouse, product: u16) -> (Result<SmallMouse, Error>, Answering<Mouse>) {
    let fake = Answering::new(mouse, answer);
    let channel = Channel::new(fake.clone(), reports(product)[0], is_allowed).without_waiting();
    (open(channel, product, None), fake)
}

fn plugged(product: u16, stages: usize) -> (SmallMouse, Answering<Mouse>) {
    let (mouse, fake) = open_with(Mouse::new(0, stages), product);
    (mouse.unwrap(), fake)
}

fn number(mouse: &mut SmallMouse, id: &str) -> Option<i32> {
    let image = mouse.read_image().unwrap();
    number_of(&mouse.options(&image), id)
}

fn effect(mouse: &mut SmallMouse, id: &str) -> Option<LedEffect> {
    let image = mouse.read_image().unwrap();
    let option = mouse.options(&image).into_iter().find(|option| option.id == id);
    match option?.value {
        OptionValue::Light(effect) => Some(effect),
        OptionValue::Number(_) => panic!("not a light"),
    }
}

fn fixed(red: u8, green: u8, blue: u8) -> OptionValue {
    OptionValue::Light(LedEffect::Fixed {
        color: Rgb::new(red, green, blue),
    })
}

#[test]
fn every_model_has_its_own_number() {
    let mut seen = Vec::new();
    for product in 0..=u16::MAX {
        if let Some(model) = model(product, None) {
            seen.push(product);
            assert!(!model.name.is_empty());
            assert!(model.zones.is_empty() || model.most_bright > 0);
        }
    }
    let listed = models::MODELS.iter().map(|model| model.products.len());
    assert_eq!(listed.sum::<usize>(), seen.len());
    assert!(is_known(ASUS, 0x1A92, (0xFF01, 1)));
    assert!(is_known(ASUS, OMNI, (0xFF01, 7)));
    assert!(!is_known(ASUS, 0x1A92, (1, 2)));
    assert!(!is_known(ASUS, 0x19AF, (0xFF01, 1)));
}

#[test]
fn shows_what_it_has() {
    let (mut mouse, fake) = plugged(0x1B63, 4);
    assert_eq!(mouse.name(), "ROG Harpe Ace Mini");
    let image = mouse.read_image().unwrap();
    let options = mouse.options(&image);
    for (id, value) in [
        ("profile", 2),
        ("dpi-steps", 4),
        ("dpi-active", 2),
        ("dpi-step-1", 400),
        ("dpi-step-4", 3200),
        ("report-rate", 1000),
        ("lift-off", 3),
        ("angle-snapping", 1),
        ("rotation", -5),
        ("auto-sleep", 120),
        ("low-battery", 20),
        ("light-when-charged", 1),
        ("brightness", 100),
        ("light-effect", OWN_COLOURS),
    ] {
        assert_eq!(number_of(&options, id), Some(value), "{id}");
    }
    for id in ["debounce", "acceleration", "motion-sync", "zone-mode", "light-speed"] {
        assert_eq!(number_of(&options, id), None, "{id}");
    }
    assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(80));
    assert!(
        mouse
            .jobs(&image)
            .iter()
            .all(|(role, job)| *job == mouse.own_job(*role))
    );
    assert!(fake.state().given.is_empty());
}

#[test]
fn only_what_changes_is_sent_then_kept() {
    let (mut mouse, fake) = plugged(0x1A92, 4);
    for (id, value, sent) in [
        ("profile", 4, &[0x50, 2, 3][..]),
        ("dpi-active", 3, &[0x51, 0x31, 9, 0, 3]),
        ("dpi-step-2", 36_000, &[0x51, 0x31, 1, 0, 0xCF, 0x02, 4, 5, 6]),
        ("report-rate", 500, &[0x51, 0x31, 4, 0, 2]),
        ("debounce", 32, &[0x51, 0x31, 5, 0, 7]),
        ("angle-snapping", 0, &[0x51, 0x31, 6]),
        ("rotation", 30, &[0x51, 0x31, 0x0B, 0, 30]),
        ("acceleration", 9, &[0x51, 0x31, 7, 0, 9]),
        ("deceleration", 1, &[0x51, 0x31, 8, 0, 1]),
        ("lift-off", 1, &[0x51, 0x35, 0xFF, 0, 0xFF]),
        ("auto-sleep", 0, &[0x51, 0x37, 0, 0, 0xFF, 0, 20]),
        ("low-battery", 50, &[0x51, 0x37, 0, 0, 0xFF, 0, 50]),
    ] {
        fake.state().given.clear();
        mouse.set_option(id, value.into()).unwrap();
        assert_eq!(fake.state().given, [sent, &KEEP], "{id}");
        assert_eq!(number(&mut mouse, id), Some(value));
    }
    assert!(mouse.set_option("dpi-step-1", 36_050.into()).is_err());
}

#[test]
fn a_colour_goes_with_its_step() {
    let (mut mouse, fake) = plugged(0x1A92, 4);
    mouse.set_option("dpi-colour-3", fixed(255, 0, 1)).unwrap();
    assert_eq!(fake.state().given[0], [0x51, 0x31, 2, 0, 31, 0, 255, 0, 1]);
}

#[test]
fn fewer_steps_keep_their_speed() {
    let (mut mouse, _) = plugged(0x1B63, 4);
    mouse.set_option("dpi-active", 4.into()).unwrap();
    mouse.set_option("dpi-steps", 2.into()).unwrap();
    assert_eq!(number(&mut mouse, "dpi-active"), Some(1));
    assert_eq!(number(&mut mouse, "dpi-step-2"), Some(800));
    assert_eq!(number(&mut mouse, "dpi-step-3"), None);
    mouse.set_option("dpi-steps", 3.into()).unwrap();
    assert_eq!(number(&mut mouse, "dpi-step-3"), Some(1600));
}

#[test]
fn an_older_mouse_counts_otherwise() {
    let (mut mouse, fake) = plugged(0x1898, 2);
    fake.state().page(&[0x12, 3, 0])[5] = 4;
    assert_eq!(number(&mut mouse, "brightness"), Some(100));
    mouse.set_option("report-rate", 125.into()).unwrap();
    mouse.set_option("debounce", 12.into()).unwrap();
    mouse.set_option("dpi-step-2", 6200.into()).unwrap();
    mouse.set_option("brightness", 50.into()).unwrap();
    let given = fake.state().given.clone();
    assert_eq!(given[0], [0x51, 0x31, 2]);
    assert_eq!(given[2], [0x51, 0x31, 3, 0, 2]);
    assert_eq!(given[4], [0x51, 0x31, 1, 0, 61]);
    assert_eq!(given[6], [0x51, 0x28, 0, 0, 0, 2, 9, 8, 7]);
    // Its effect at each click is numbered as the others' rainbow.
    mouse.set_option("light-effect", 304.into()).unwrap();
    assert_eq!(fake.state().given[8][..6], [0x51, 0x28, 0, 0, 3, 2]);
    assert!(mouse.set_option("light-effect", 303.into()).is_err());
}

#[test]
fn a_mouse_that_counts_its_steps_from_nothing() {
    let mut held = Mouse::new(0, 4);
    // It has only one profile.
    held.page(&[0x12, 0])[10] = 0;
    let (mouse, fake) = open_with(held, 0x1A9B);
    let mut mouse = mouse.unwrap();
    assert_eq!(number(&mut mouse, "dpi-active"), Some(3));
    mouse.set_option("dpi-active", 1.into()).unwrap();
    assert_eq!(fake.state().given[0], [0x51, 0x31, 9]);
}

#[test]
fn lights_by_zone_then_all_at_once() {
    let (mut mouse, fake) = plugged(0x1A70, 4);
    mouse.set_option("wheel-light", fixed(1, 2, 3)).unwrap();
    assert_eq!(fake.state().given[0], [0x51, 0x28, 1, 0, 0, 100, 1, 2, 3]);
    let breathing = LedEffect::Breathing {
        color: Rgb::new(4, 5, 6),
        period_ms: 5000,
        brightness: Brightness::percent(40).unwrap(),
    };
    mouse.set_option("under-light", OptionValue::Light(breathing)).unwrap();
    assert_eq!(fake.state().given[2], [0x51, 0x28, 2, 0, 1, 40, 4, 5, 6]);
    mouse
        .set_option("logo-light", OptionValue::Light(LedEffect::Off))
        .unwrap();
    assert_eq!(effect(&mut mouse, "logo-light"), Some(LedEffect::Off));

    fake.state().given.clear();
    mouse.set_option("light-effect", 303.into()).unwrap();
    assert_eq!(fake.state().given[0], [0x51, 0x28, 3, 0, 3, 1, 9, 8, 7, 0, 0, 7]);
    assert_eq!(effect(&mut mouse, "logo-light"), None);
    mouse.set_option("light-speed", 100.into()).unwrap();
    mouse.set_option("light-backwards", 1.into()).unwrap();
    mouse.set_option("brightness", 80.into()).unwrap();
    assert_eq!(fake.state().given[6], [0x51, 0x28, 3, 0, 3, 80, 9, 8, 7, 1, 0, 5]);
    mouse.set_option("light-effect", 305.into()).unwrap();
    mouse.set_option("effect-colour", fixed(7, 7, 7)).unwrap();
    assert_eq!(number(&mut mouse, "light-speed"), None);
    mouse.set_option("light-effect", OWN_COLOURS.into()).unwrap();
    assert!(
        matches!(effect(&mut mouse, "wheel-light"), Some(LedEffect::Fixed { color }) if color == Rgb::new(7, 7, 7))
    );
}

#[test]
fn a_light_off_is_the_mouse_s_own_off_when_it_has_one() {
    let (mut mouse, fake) = plugged(0x1B63, 4);
    mouse.set_option(LIGHT, OptionValue::Light(LedEffect::Off)).unwrap();
    let given = fake.state().given.clone();
    assert_eq!(given[0], [0x51, 0x42]);
    assert_eq!(given[1][..5], [0x51, 0x28, 1, 0, 0xF0]);
    assert_eq!(effect(&mut mouse, LIGHT), Some(LedEffect::Off));
}

#[test]
fn a_button_takes_a_job() {
    let (mut mouse, fake) = plugged(0x1979, 4);
    let copy = Remap::Key {
        usage: 0x06,
        modifiers: CTRL,
    };
    mouse.remap(role::BACK, Some(copy)).unwrap();
    mouse.remap(role::SIDE + 5, Some(Remap::Media(0xCD))).unwrap();
    let given = fake.state().given.clone();
    assert_eq!(given[0], [0x51, 0x21, 0, 0, 0xE4, 1, 0x6F]);
    assert_eq!(given[2], [0x51, 0x21, 0, 0, 0xEF, 1, 0xF0]);
    let image = mouse.read_image().unwrap();
    assert!(mouse.jobs(&image).contains(&(role::BACK, Some(copy))));
    mouse.remap(role::SIDE + 5, None).unwrap();
    assert_eq!(fake.state().given[4], [0x51, 0x21, 0, 0, 0xEF, 1, 0xEF, 1]);
    assert!(mouse.remap(role::LEFT, Some(Remap::Nothing)).is_err());
    // F13 would open another window.
    assert!(!mouse.can_do(Remap::Key {
        usage: 0x68,
        modifiers: 0
    }));
    assert!(!mouse.can_do(Remap::Key {
        usage: 0x04,
        modifiers: CTRL
    }));
    for (code, ..) in TOGETHER {
        assert_eq!(
            encode(decode(&code.to_le_bytes()).unwrap()).unwrap(),
            code.to_le_bytes()
        );
    }
}

#[test]
fn a_backup_puts_everything_back() {
    let (mut mouse, fake) = plugged(0x1A92, 4);
    let image = mouse.read_image().unwrap();
    let before = fake.state().pages.clone();
    mouse.set_option("dpi-step-1", 50.into()).unwrap();
    mouse.set_option("rotation", 4.into()).unwrap();
    mouse.set_option(LIGHT, fixed(3, 3, 3)).unwrap();
    mouse.remap(role::DPI, Some(Remap::Nothing)).unwrap();
    // It is not in the backup.
    fake.state().page(&[0x12, 7])[4] = 3;
    assert_eq!(mouse.put_back(&image).unwrap(), 4);
    fake.state().page(&[0x12, 7])[4] = 80;
    assert_eq!(fake.state().pages, before);
}

#[test]
fn behind_the_omni_receiver() {
    let mut held = Mouse::new(OMNI_MOUSE, 4);
    held.paired = vec![(0x1A85, 2), (0x1A94, 3)];
    held.is_fast = true;
    let (mouse, fake) = open_with(held, OMNI);
    let mut mouse = mouse.unwrap();
    assert_eq!(mouse.name(), "ROG Harpe Ace Aim Lab Edition");
    mouse.set_option("report-rate", 8000.into()).unwrap();
    assert_eq!(fake.state().given[0], [0x51, 0x31, 4, 0, 6]);
    // A keyboard alone, or a mouse that sleeps: nothing to show, nothing to complain of.
    fake.state().is_away = true;
    assert!(is_silence(&mouse.read_image().unwrap_err()));
    let (mouse, _) = open_with(Mouse::new(OMNI_MOUSE, 4), OMNI);
    assert!(is_silence(&mouse.map(|_| ()).unwrap_err()));
}

#[test]
fn a_setting_the_mouse_refuses_is_not_shown() {
    let mut held = Mouse::new(0, 4);
    held.unknown = vec![vec![0x12, 6]];
    let (mouse, _) = open_with(held, 0x1A92);
    let mut mouse = mouse.unwrap();
    assert_eq!(number(&mut mouse, "lift-off"), None);
    assert_eq!(number(&mut mouse, "report-rate"), Some(1000));
}

#[test]
fn the_harpe_ii_by_its_own_receiver() {
    let fake = Answering::new(Mouse::new(OMNI_MOUSE, 4), answer);
    let channel = Channel::new(fake.clone(), OMNI_MOUSE, is_allowed).without_waiting();
    let mut mouse = open(channel, HARPE_II_RECEIVER, None).unwrap();
    assert_eq!(number(&mut mouse, "zone-dpi"), Some(1600));
    assert_eq!(number(&mut mouse, "zone-rate"), Some(4000));
    mouse.set_option("zone-mode", 1.into()).unwrap();
    mouse.set_option("motion-sync", 1.into()).unwrap();
    let given = fake.state().given.clone();
    assert_eq!(given[0], [0x51, 0x44, 0, 0, 1, 5, 31]);
    assert_eq!(given[2], [0x51, 0x31, 0x12, 0, 1]);
    let extreme = model(HARPE_II_RECEIVER, Some("ROG HARPE II EXTREME EDITION 20")).unwrap();
    assert_eq!(extreme.dpi, (100, 65_000, 1));
}

#[test]
fn nothing_dangerous_is_ever_sent() {
    for request in [
        &[0x50, 4][..],
        &[0x51, 0x36, 0, 0, 1],
        &[0x51, 0x35, 1, 0, 0xFF],
        &[0xA2, 0, 0, 0, 1],
        &[0xB0, 0],
        &[0x51, 0x22],
    ] {
        assert!(!is_allowed(request), "{request:02X?}");
    }
}
