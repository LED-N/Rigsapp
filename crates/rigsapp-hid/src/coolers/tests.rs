//! Simulated coolers and hubs: each answers as its documentation says.

use std::collections::VecDeque;

use super::*;
use crate::color::Rgb;
use crate::logitech_hidpp20::{Direction, Light};

type Reply = Box<dyn FnMut(&[u8]) -> Vec<Vec<u8>>>;

struct Simulated {
    reply: Reply,
    inbox: VecDeque<Vec<u8>>,
    written: Vec<Vec<u8>>,
    input: Vec<u8>,
    length: Option<usize>,
}

impl Transport for Simulated {
    fn can_write(&self, _: u8) -> bool {
        true
    }

    fn output_len(&self, _: u8) -> Option<usize> {
        self.length
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.written.push(report.to_vec());
        self.inbox.extend((self.reply)(report));
        Ok(())
    }

    fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.inbox.pop_front())
    }

    fn read_input(&mut self, _: u8) -> Result<Vec<u8>, TransportError> {
        Ok(self.input.clone())
    }
}

fn cooler(product_id: u16, reply: impl FnMut(&[u8]) -> Vec<Vec<u8>> + 'static) -> Cooler<Simulated> {
    let model = MODELS.iter().find(|model| model.product_id == product_id).unwrap();
    let io = Simulated {
        reply: Box::new(reply),
        inbox: VecDeque::new(),
        written: Vec::new(),
        input: Vec::new(),
        length: None,
    };
    Cooler::new(io, model)
}

fn frame(length: usize, parts: &[(usize, &[u8])]) -> Vec<u8> {
    let mut frame = vec![0; length];
    for (at, bytes) in parts {
        frame[*at..*at + bytes.len()].copy_from_slice(bytes);
    }
    frame
}

fn speeds(reading: &Reading) -> Vec<(u8, bool, Option<u16>, Option<u8>)> {
    reading
        .channels
        .iter()
        .map(|c| (c.id, c.pump, c.rpm, c.speed))
        .collect()
}

#[test]
fn a_curve_is_a_line_between_its_points() {
    let curve = Curve::new(&[(30, 20), (40, 60), (50, 100)]).unwrap();
    assert_eq!(
        [20.0, 30.0, 35.0, 45.0, 90.0].map(|t| curve.at(t)),
        [20.0, 20.0, 40.0, 80.0, 100.0]
    );
    assert!(Curve::new(&[]).is_none());
    assert!(Curve::new(&[(40, 50), (30, 60)]).is_none());
    assert!(Curve::new(&[(30, 50), (40, 40)]).is_none(), "warmer is never slower");
    assert_eq!(Curve::flat(5).liquid(30, FAN_FLOOR), FAN_FLOOR);
    assert_eq!(Curve::flat(5).liquid(59, FAN_FLOOR), 100);
}

#[test]
fn a_hydro_is_read_and_given_curves() {
    let mut h100i = cooler(0x0C18, |report| {
        assert_eq!(report.len(), 65);
        let mut answer = frame(
            64,
            &[
                (7, &[128, 31]),
                (14, &[128, 0x84, 0x03]),
                (21, &[128, 0x20, 0x03]),
                (28, &[255, 0x80, 0x09]),
            ],
        );
        let crc = (0..=255u8).find(|crc| {
            answer[63] = *crc;
            hydro_crc(&answer[1..]) == 0
        });
        assert!(crc.is_some());
        vec![answer]
    });
    let reading = h100i.read().unwrap();
    assert!((reading.liquid_c.unwrap() - 31.5).abs() < 0.01);
    assert_eq!(
        speeds(&reading),
        [
            (0, true, Some(2432), Some(100)),
            (1, false, Some(900), Some(50)),
            (2, false, Some(800), Some(50))
        ]
    );
    h100i.set(&[(1, Program::Speed(40)), (0, Program::Speed(100))]).unwrap();
    let sent = h100i.io.written.last().unwrap();
    assert_eq!((sent[2] & 7, sent[3]), (0, 0x14));
    assert_eq!(sent[4 + 20], 2, "extreme pump");
    assert_eq!(
        sent[4 + 27..4 + 41],
        [20, 102, 28, 102, 35, 102, 41, 102, 47, 102, 53, 102, 59, 255]
    );
    assert_eq!(sent[4 + 41 + 13], 255, "the other fan still cools");
    let before = h100i.io.written.len();
    h100i.release().unwrap();
    h100i.release().unwrap();
    assert_eq!(h100i.io.written.len(), before + 1, "released once");
}

fn hydro_crc(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for byte in bytes {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 0x80 == 0 { crc << 1 } else { (crc << 1) ^ 7 };
        }
    }
    crc
}

#[test]
fn a_three_fan_hydro_gets_two_packets() {
    let mut h150i = cooler(0x0C37, |_| {
        let mut answer = vec![0; 64];
        answer[2] = 1;
        answer[63] = (0..=255)
            .find(|crc| hydro_crc(&[&answer[1..63], &[*crc]].concat()) == 0)
            .unwrap();
        vec![answer]
    });
    h150i.set(&[(3, Program::Speed(70))]).unwrap();
    let kinds: Vec<_> = h150i.io.written.iter().map(|r| (r[2] & 7, r[3], r[4 + 20])).collect();
    assert_eq!(kinds, [(3, 0x14, 0xFF), (0, 0x14, 1)]);
}

#[test]
fn a_commander_pro_only_drives_the_fans_it_has() {
    let mut hub = cooler(0x0C10, |report| {
        vec![match report[1] {
            0x10 => frame(16, &[(1, &[1, 0, 0, 0])]),
            0x11 => frame(16, &[(1, &3125u16.to_be_bytes())]),
            0x20 => frame(16, &[(1, &[2, 0, 1, 0, 0, 0])]),
            0x21 => frame(16, &[(1, &1200u16.to_be_bytes())]),
            0x23 => vec![0; 16],
            other => panic!("{other:02X}"),
        }]
    });
    let reading = hub.read().unwrap();
    assert_eq!(reading.probes, [(0, 31.25)]);
    assert_eq!(
        speeds(&reading),
        [(0, false, Some(1200), None), (2, false, Some(1200), None)]
    );
    hub.set(&[(0, Program::Speed(5)), (1, Program::Speed(50))]).unwrap();
    assert_eq!(hub.io.written.last().unwrap()[1..4], [0x23, 0, FAN_FLOOR]);
    assert_eq!(hub.read().unwrap().channels[0].speed, Some(FAN_FLOOR));
    hub.release().unwrap();
    assert_eq!(hub.io.written.last().unwrap()[1..4], [0x23, 0, LEFT_AT]);
}

/// Endpoints as the hub keeps them; `link` shifts everything by one byte.
fn corsair_hub(
    link: bool,
    software: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
) -> impl FnMut(&[u8]) -> Vec<Vec<u8>> {
    let mut open = 0;
    move |report| {
        let command = &report[if link { 3 } else { 2 }..];
        let shift = usize::from(link);
        let mut answer = vec![0; if link { 512 } else { 64 }];
        answer[1 + shift] = command[0];
        match command[0] {
            0x01 => software.borrow_mut().push(format!("mode {}", command[3])),
            0x0D => open = command[2],
            0x05 => {}
            0x08 => {
                assert_eq!(open, command[2]);
                let content: &[u8] = match (open, link) {
                    (0x1A, false) => &[7, 7, 7, 1, 2, 1, 1, 1],
                    (0x17, false) => &[7, 0x60, 0x09, 0xE8, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                    (0x20, false) => &[7, 2, 0, 29, 0, 2, 0, 8, 0, 0, 0, 0, 0, 2, 0, 2, 0],
                    (0x21, false) => &[2, 0, 0x36, 0x01, 1, 0, 0],
                    // A pump (type 7) with a two-letter serial number, an empty place, a fan.
                    (0x36, true) => &[
                        3, 0, 0, 7, 2, 0, 0, 0, 2, b'a', b'b', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, b'c',
                    ],
                    (0x17, true) => &[4, 1, 0, 0, 0, 0xD0, 0x07, 1, 0, 0, 0, 0x4C, 0x04],
                    (0x21, true) => &[4, 1, 0, 0, 0, 0x2C, 0x01, 1, 0, 0, 0, 0xFA, 0x00],
                    other => panic!("{other:?}"),
                };
                answer[5 + shift..5 + shift + content.len()].copy_from_slice(content);
            }
            0x06 | 0x07 if command[1] == 0 => {
                let first = if command[0] == 6 { 8 } else { 2 };
                let lit = command[first..].iter().filter(|&&byte| byte != 0).count();
                let length = u16::from_le_bytes([command[2], command[3]]);
                software.borrow_mut().push(match command[0] {
                    0x06 => format!("colours {length}, {lit} lit"),
                    _ => format!("more, {lit} lit"),
                });
            }
            0x06 => {
                assert_eq!(open, 0x18);
                let count = usize::from(command[8]);
                software.borrow_mut().push(format!("{:?}", &command[9..9 + 4 * count]));
            }
            other => panic!("{other:02X}"),
        }
        vec![answer]
    }
}

#[test]
fn a_commander_core_is_given_back_after_each_reading() {
    let log = std::rc::Rc::default();
    let mut core = cooler(0x0C1C, corsair_hub(false, std::rc::Rc::clone(&log)));
    let reading = core.read().unwrap();
    assert_eq!(reading.liquid_c, Some(31.0));
    assert_eq!(
        speeds(&reading),
        [
            (0, true, Some(2400), None),
            (1, false, Some(1000), None),
            (3, false, Some(0), None)
        ]
    );
    assert_eq!(*log.borrow(), ["mode 2", "mode 1"]);
    core.set(&[(1, Program::Speed(35)), (0, Program::Speed(20))]).unwrap();
    // The pump never under its floor; the fan nobody set still cools.
    assert_eq!(log.borrow()[2..], ["mode 2", "[0, 0, 50, 0, 1, 0, 35, 0, 3, 0, 60, 0]"]);
    core.read().unwrap();
    assert_eq!(log.borrow().len(), 4, "still driven");
    core.release().unwrap();
    assert_eq!(log.borrow().last().unwrap(), "mode 1");
}

#[test]
fn a_link_hub_names_what_is_on_its_chain() {
    let log = std::rc::Rc::default();
    let mut hub = cooler(0x0C3F, corsair_hub(true, std::rc::Rc::clone(&log)));
    let reading = hub.read().unwrap();
    assert_eq!(reading.liquid_c, Some(30.0));
    assert_eq!(reading.probes, [(3, 25.0)]);
    assert_eq!(
        speeds(&reading),
        [(1, true, Some(2000), None), (3, false, Some(1100), None)]
    );
    assert_eq!(reading.channels[1].name, Some("QX RGB"));
    hub.set(&[(3, Program::Speed(45))]).unwrap();
    assert_eq!(log.borrow().last().unwrap(), "[1, 0, 80, 0, 3, 0, 45, 0]");
}

#[test]
fn krakens_follow_their_liquid() {
    let mut z = cooler(0x3008, |report| match report[0] {
        0x74 => vec![frame(
            64,
            &[(0, &[0x75, 1]), (15, &[33, 4, 0xC4, 0x09, 70]), (23, &[0x20, 0x03, 40])],
        )],
        _ => Vec::new(),
    });
    let reading = z.read().unwrap();
    assert!((reading.liquid_c.unwrap() - 33.4).abs() < 0.01);
    assert_eq!(
        speeds(&reading),
        [(0, true, Some(2500), Some(70)), (1, false, Some(800), Some(40))]
    );
    let curve = Curve::new(&[(20, 20), (59, 98)]).unwrap();
    z.set(&[(0, Program::Speed(30)), (1, Program::Liquid(curve))]).unwrap();
    let [.., pump, fan] = z.io.written.as_slice() else {
        panic!()
    };
    assert_eq!((&pump[..5], pump[42], pump[43]), (&[0x72, 1, 0, 0, 50][..], 50, 100));
    assert_eq!((&fan[..6], fan[42], fan[43]), (&[0x72, 2, 0, 0, 20, 22][..], 96, 100));

    // The X2 generation: point by point.
    let status = || {
        frame(
            17,
            &[
                (0, &[4, 28, 5]),
                (3, &800u16.to_be_bytes()),
                (5, &2100u16.to_be_bytes()),
                (11, &[6]),
            ],
        )
    };
    let mut x62 = cooler(0x170E, move |_| vec![status()]);
    x62.io.inbox.push_back(status());
    assert_eq!(
        speeds(&x62.read().unwrap()),
        [(0, true, Some(2100), None), (1, false, Some(800), None)]
    );
    x62.io.inbox.push_back(status());
    x62.set(&[(1, Program::Speed(40))]).unwrap();
    assert_eq!(x62.io.written.len(), 36);
    assert_eq!(x62.io.written[0], [2, 0x4D, 0x80, 20, 40]);
    assert_eq!(x62.io.written[35], [2, 0x4D, 0xA3, 60, 100]);
}

#[test]
fn nzxt_hubs_hold_a_speed() {
    let status = || {
        frame(
            64,
            &[
                (0, &[0x67, 2]),
                (16, &[2, 0, 1]),
                (24, &[0xE8, 3, 0, 0, 0xF4, 1]),
                (40, &[50, 0, 30]),
            ],
        )
    };
    let mut hub = cooler(0x2009, move |_| vec![status()]);
    let reading = hub.read().unwrap();
    assert_eq!(
        speeds(&reading),
        [(0, false, Some(1000), Some(50)), (2, false, Some(500), Some(30))]
    );
    hub.set(&[(2, Program::Speed(45))]).unwrap();
    assert_eq!(hub.io.written.last().unwrap()[..], [0x62, 1, 4, 0, 0, 45, 0, 0]);
    hub.release().unwrap();
    assert_eq!(hub.io.written.last().unwrap()[..], [0x62, 1, 4, 0, 0, LEFT_AT, 0, 0]);

    let mut old = cooler(0x1714, |_| {
        [(0u8, 2u8), (1, 0), (2, 1)]
            .map(|(fan, mode)| frame(21, &[(0, &[4]), (3, &900u16.to_be_bytes()), (15, &[fan << 4 | mode])]))
            .to_vec()
    });
    assert_eq!(
        speeds(&old.read().unwrap()),
        [(0, false, Some(900), None), (2, false, Some(900), None)]
    );
    old.set(&[(2, Program::Speed(100))]).unwrap();
    assert_eq!(old.io.written.last().unwrap()[..], [2, 0x4D, 2, 0, 100]);
}

#[test]
fn a_lian_li_hub_goes_back_to_the_motherboard() {
    let mut hub = cooler(0xA102, |_| Vec::new());
    hub.io.input = frame(65, &[(0, &[0xE0]), (1, &[0x05, 0xDC, 0, 0])]);
    assert_eq!(speeds(&hub.read().unwrap()), [(0, false, Some(1500), None)]);
    hub.set(&[(1, Program::Speed(50))]).unwrap();
    assert_eq!(hub.io.written, [[0xE0, 0x10, 0x62, 0x20], [0xE0, 0x21, 0, 56]]);
    assert_eq!(hub.read().unwrap().channels[1].speed, Some(50));
    hub.release().unwrap();
    assert_eq!(hub.io.written.last().unwrap()[..], [0xE0, 0x10, 0x62, 0x22]);
}

const RED: Rgb = Rgb::new(255, 0, 0);

fn still(colour: Rgb) -> Light {
    Light::Colours {
        everywhere: colour,
        keys: Vec::new(),
    }
}

fn breathing(colour: Rgb) -> Light {
    Light::Breathing {
        colour,
        period_ms: 4000,
        brightness: 100,
    }
}

const WAVE: Light = Light::Wave {
    period_ms: 4000,
    brightness: 100,
    direction: Direction::Right,
};

const CYCLE: Light = Light::Cycle {
    period_ms: 1000,
    brightness: 50,
};

fn hydro_answer(_: &[u8]) -> Vec<Vec<u8>> {
    let mut answer = vec![0; 64];
    answer[2] = 1;
    answer[63] = (0..=255)
        .find(|crc| hydro_crc(&[&answer[1..63], &[*crc]].concat()) == 0)
        .unwrap();
    vec![answer]
}

#[test]
fn a_hydro_is_lit_between_two_speeds() {
    let mut cooler = cooler(0x0C18, hydro_answer);
    cooler.light(&still(Rgb::new(1, 2, 3)), 0).unwrap();
    let kinds = |from: usize, written: &[Vec<u8>]| -> Vec<u8> { written[from..].iter().map(|r| r[2] & 7).collect() };
    // How the pictures are laid out once, then 24 lights, blue first.
    assert_eq!(kinds(0, &cooler.io.written), [1, 2, 3, 4, 5]);
    assert_eq!(cooler.io.written[3][3..9], [3, 2, 1, 3, 2, 1]);
    assert_eq!(cooler.io.written[4][3 + 12..64], [0; 49]);
    cooler.set(&[(1, Program::Speed(40))]).unwrap();
    cooler.light(&WAVE, 100).unwrap();
    assert_eq!(kinds(5, &cooler.io.written), [0, 4, 5]);
    // It stops at full brightness, never in the dark; it is told everything again after a sleep.
    cooler.end_light(&breathing(RED), 0).unwrap();
    assert_eq!(cooler.io.written[8][3..6], [0, 0, 255]);
    cooler.forget_start();
    cooler.light(&WAVE, 0).unwrap();
    assert_eq!(kinds(10, &cooler.io.written), [1, 2, 3, 4, 5]);
}

#[test]
fn a_commander_pro_takes_its_own_light_back() {
    let mut hub = cooler(0x0C10, |_| vec![vec![0; 16]]);
    hub.light(&still(RED), 0).unwrap();
    let commands: Vec<_> = hub.io.written.iter().map(|r| r[1]).collect();
    assert_eq!(commands[..4], [0x20, 0x38, 0x38, 0x32]);
    assert_eq!(
        (commands.len(), commands[21]),
        (22, 0x33),
        "150 lights on two channels, then shown"
    );
    assert_eq!(hub.io.written[3][1..8], [0x32, 0, 0, 50, 0, 255, 255]);
    assert_eq!(hub.io.written[4][1..8], [0x32, 0, 0, 50, 1, 0, 0]);
    hub.end_light(&still(RED), 0).unwrap();
    assert_eq!(hub.io.written[22][1..4], [0x38, 0, 1]);
    assert_eq!(hub.io.written[23][1..4], [0x38, 1, 1]);
    hub.end_light(&still(RED), 0).unwrap();
    assert_eq!(hub.io.written.len(), 24, "once");
}

#[test]
fn a_corsair_hub_is_lit_only_while_its_fans_are_driven() {
    let log = std::rc::Rc::default();
    let mut core = cooler(0x0C1C, corsair_hub(false, std::rc::Rc::clone(&log)));
    core.light(&still(RED), 0).unwrap();
    assert!(core.io.written.is_empty() && !core.can_be_lit());
    core.set(&[(1, Program::Speed(35))]).unwrap();
    core.light(&still(RED), 0).unwrap();
    // 39 lights: 6 + 117 bytes, 61 at a time.
    assert_eq!(
        log.borrow()[2..],
        ["colours 119, 19 lit", "more, 20 lit", "more, 0 lit"]
    );
    core.light(&still(RED), 0).unwrap();
    assert_eq!(log.borrow().len(), 8, "its lights are counted once");
    core.release().unwrap();
    core.light(&still(RED), 0).unwrap();
    assert_eq!(log.borrow().last().unwrap(), "mode 1");

    let log = std::rc::Rc::default();
    let mut link = cooler(0x0C3F, corsair_hub(true, std::rc::Rc::clone(&log)));
    link.set(&[(3, Program::Speed(45))]).unwrap();
    link.light(&still(RED), 0).unwrap();
    assert_eq!(log.borrow().last().unwrap(), "colours 164, 54 lit", "a pump and a fan");
}

#[test]
fn nzxt_devices_play_their_own_effects() {
    let mut x3 = cooler(0x2007, |_| Vec::new());
    x3.light(&breathing(Rgb::new(1, 2, 3)), 0).unwrap();
    let [_, _, external, ring, logo] = x3.io.written.as_slice() else {
        panic!("{:?}", x3.io.written)
    };
    assert_eq!(external[..10], [0x2A, 4, 1, 1, 7, 0x0A, 0, 2, 1, 3]);
    assert_eq!(external[0x37..], [0, 1, 8, 40, 3, 0, 0, 0, 0]);
    assert_eq!((ring[2], ring[0x3A], logo[2], logo[0x3A]), (2, 8, 4, 1));

    let mut x2 = cooler(0x170E, |_| Vec::new());
    x2.light(&CYCLE, 0).unwrap();
    assert_eq!(x2.io.written.len(), 6);
    assert_eq!(
        x2.io.written[1][..11],
        [2, 0x4C, 0, 1, 4 | 1 << 5, 127, 127, 0, 127, 127, 0]
    );

    let mut plus = cooler(0x3014, |_| Vec::new());
    plus.light(&still(RED), 0).unwrap();
    assert_eq!(plus.io.written[2][..7], [0x26, 4, 1, 0, 0, 255, 0]);
    assert_eq!(plus.io.written[3][..3], [0x26, 6, 1]);

    let mut old = cooler(0x1714, |_| Vec::new());
    old.light(&still(RED), 0).unwrap();
    assert_eq!((old.io.written[2].len(), old.io.written[3].len()), (62, 64));

    let mut controller = cooler(0x2020, |_| Vec::new());
    controller.light(&WAVE, 0).unwrap();
    assert_eq!(controller.io.written.len(), 2 + 6);
    assert_eq!(controller.io.written[7], [0x28, 3, 0x20, 0, 2, 3, 0, 0, 0, 0]);

    let mut hub = cooler(0x2022, |_| Vec::new());
    hub.light(&breathing(RED), 0).unwrap();
    assert_eq!(hub.io.written[2][..13], [0x2A, 4, 1, 1, 1, 0x14, 0, 0, 255, 0, 0, 0, 0]);
    assert_eq!(hub.io.written[2][56..], [2, 8, 0x18, 3, 0, 0, 0, 0]);
    // Its short reports have no room for the colour of each light.
    let sent = |hub: &mut Cooler<Simulated>| {
        let before = hub.io.written.len();
        hub.light(&still(RED), 0).unwrap();
        hub.io.written.split_off(before)
    };
    assert_eq!(sent(&mut hub)[0][..2], [0x26, 4]);
    hub.io.length = Some(64);
    // From red to red: how fast does not show.
    assert_eq!(
        sent(&mut hub)[0][..13],
        [0x2A, 4, 1, 1, 1, 0x0A, 0, 0, 255, 0, 0, 255, 0]
    );
}

#[test]
fn lian_li_groups_play_their_own_effects() {
    let count = |product_id: u16, light: &Light| {
        let mut hub = cooler(product_id, |_| Vec::new());
        hub.light(light, 0).unwrap();
        hub.io.written
    };
    let sl = count(0xA100, &WAVE);
    assert_eq!(sl.len(), 5 + 4 * 2);
    assert_eq!(sl[6], [0xE0, 0x10, 5, 0xFF, 0, 0]);
    let al = count(0xA101, &still(Rgb::new(255, 255, 255)));
    assert_eq!(al.len(), 4 * 5);
    assert_eq!((al[1].len(), al[3].len()), (2 + 96, 2 + 144));
    assert_eq!(al[1][2], 153, "never full white");
    assert_eq!(count(0xA101, &WAVE).len(), 4 * 3);
    let infinity = count(0xA102, &breathing(Rgb::new(1, 2, 3)));
    assert_eq!(infinity.len(), 4 * 5);
    assert_eq!(infinity[1][..5], [0xE0, 0x30, 1, 3, 2]);
    let v2 = count(0xA103, &CYCLE);
    assert_eq!(v2[3], [0xE0, 0x10, 0x60, 0x16]);
    assert_eq!(v2[5], [0xE0, 0x11, 4, 0xFE, 0, 2]);
}
