//! GameSir's Super Nova and Tarantula Pro, mostly by their receiver: they share its number, and
//! say themselves which one they are. A request names an object and what to do with it; a setting
//! is written with the whole of its object, then everything is saved.
//!
//! Left out: who the controller is (0x09 0x03), its pairing and its firmware (0x84), its
//! calibrations (0x0A 0x05 and 0x07), the reset (0x08 0x04), macros.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::gamesir::{colour_of, hue_of};
use super::{BUTTON, PERCENT, SIDES, TURBO, byte_ends, curve, press};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::field::{Field, code_of, value_of};
use crate::small_makers::{Layout, Link, SmallMouse, silence};
use crate::transport::Transport;

pub const USAGE_PAGE: u16 = 0xFFA0;
pub const REPORT: u8 = 7;
const ANSWER: u8 = 6;
const LEN: usize = 32;

/// Their receiver, then the Tarantula Pro by cable.
pub fn is_known(product: u16) -> bool {
    matches!(product, 0x103E | 0x1050)
}

/// What is read of each object, by what asks for it; one less writes it.
const STICK_CURVE: (u8, u8) = (2, 2);
const STICK: (u8, u8) = (2, 4);
const TRIGGER: (u8, u8) = (3, 2);
const MOTION: (u8, u8) = (4, 4);
const BUTTON_JOB: (u8, u8) = (5, 2);
const VIBRATION: (u8, u8) = (6, 2);
const LIGHT: (u8, u8) = (7, 2);
const COLOUR: (u8, u8) = (7, 4);
const DPAD: (u8, u8) = (9, 2);
/// Only read.
const WHO: (u8, u8) = (0x0A, 1);
/// Only sent.
const SAVE: (u8, u8) = (8, 3);

const OBJECTS: [(u8, u8); 9] = [
    STICK_CURVE,
    STICK,
    TRIGGER,
    MOTION,
    BUTTON_JOB,
    VIBRATION,
    LIGHT,
    COLOUR,
    DPAD,
];

const fn place((object, asks): (u8, u8), part: u8) -> u32 {
    u32::from_be_bytes([0, object, asks, part])
}

pub struct Nova<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> Nova<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(20),
        }
    }

    /// The only messages ever sent.
    fn ask(
        &mut self,
        (object, what): (u8, u8),
        payload: &[u8],
        is_it: impl Fn(&[u8]) -> bool,
    ) -> Result<Vec<u8>, Error> {
        let is_known = OBJECTS.contains(&(object, what)) || OBJECTS.contains(&(object, what.wrapping_add(1)));
        if !is_known && (object, what) != WHO && (object, what) != SAVE {
            return Err(Error::Refused(
                "this message is never sent to this controller".to_owned(),
            ));
        }
        let mut report = [0; LEN];
        report[..4].copy_from_slice(&[REPORT, payload.len() as u8 + 3, object, what]);
        report[4..4 + payload.len()].copy_from_slice(payload);
        for _ in 0..3 {
            self.transport.write(&report)?;
            let sent = Instant::now();
            while let Some(left) = Duration::from_millis(400).checked_sub(sent.elapsed()) {
                match self.transport.read(left)? {
                    Some(answer) if answer.len() > 4 && answer[0] == ANSWER && answer[2..4] == [object, what] => {
                        // Its length counts itself and the object.
                        let end = (1 + usize::from(answer[1])).clamp(4, answer.len());
                        if is_it(&answer[4..end]) {
                            return Ok(answer[4..end].to_vec());
                        }
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }
        Err(silence())
    }

    fn who(&mut self) -> Result<Vec<u8>, Error> {
        self.ask(WHO, &[], |who| who.len() > 9)
    }

    fn order(&mut self, what: (u8, u8), payload: &[u8]) -> Result<(), Error> {
        let status = self.ask(what, payload, |status| !status.is_empty())?[0];
        sleep(self.settle);
        if status == 0 {
            Ok(())
        } else {
            Err(Error::Refused(format!("the controller answers {status}")))
        }
    }
}

impl<T: Transport + Send> Link for Nova<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let [_, object, asks, part] = place.to_be_bytes();
        // What is asked for, and where the answer says it again.
        let (payload, says): (&[u8], Option<usize>) = match (object, asks) {
            STICK_CURVE => (&[part, 0], Some(0)),
            BUTTON_JOB => (&[0, part], Some(6)),
            STICK | TRIGGER | COLOUR => (&[part], Some(0)),
            _ => (&[], None),
        };
        let answer = self.ask((object, asks), payload, |answer| {
            answer.len() >= len && says.is_none_or(|at| answer[at] == part)
        })?;
        Ok(answer[..len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let [_, object, asks, _] = place.to_be_bytes();
        if !OBJECTS.contains(&(object, asks)) {
            return Err(Error::Refused("unknown place".to_owned()));
        }
        self.order((object, asks - 1), bytes)?;
        self.order(SAVE, &[])
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let raw = self.who()?[9];
        let (level, charging) = match raw {
            // It does not say how much while it charges.
            0xFF => (BatteryLevel::Unknown, Charging::Charging),
            0..=100 => (BatteryLevel::Percent(raw), Charging::Discharging),
            _ => return Ok(None),
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level,
            charging,
            raw: [raw, 0, 0, 0],
        }))
    }
}

const BUTTONS: [(&str, u8, i32); 17] = [
    ("a", 1, press::A),
    ("b", 0, press::B),
    ("x", 3, press::X),
    ("y", 2, press::Y),
    ("lb", 4, press::LEFT_BUMPER),
    ("rb", 7, press::RIGHT_BUMPER),
    ("lt", 5, press::LEFT_TRIGGER),
    ("rt", 8, press::RIGHT_TRIGGER),
    ("ls", 6, press::LEFT_STICK),
    ("rs", 9, press::RIGHT_STICK),
    ("view", 10, press::VIEW),
    ("menu", 11, press::MENU),
    ("share", 45, press::SHARE),
    ("up", 14, press::UP),
    ("down", 15, press::DOWN),
    ("left", 12, press::LEFT),
    ("right", 13, press::RIGHT),
];
/// The buttons at the back, with what each does when it is new.
const BACK: [(&str, u8, u8); 2] = [("l4", 36, 36), ("r4", 37, 37)];
/// The other extra buttons of the Tarantula Pro.
const EXTRA: [(&str, u8, u8); 7] = [
    ("t1", 38, 38),
    ("t2", 39, 39),
    ("t3", 40, 45),
    ("c1", 41, 10),
    ("c2", 42, 10),
    ("c3", 43, 11),
    ("c4", 44, 11),
];

const JOB_LEN: usize = 16;
const JOB_TURBO: usize = 8;
const JOB_KIND: usize = 10;

fn job(name: &str, code: u8, own: u8) -> Field {
    let mut choices = vec![press::OWN];
    choices.extend(BUTTONS.iter().map(|&(_, _, job)| job));
    choices.push(press::NOTHING);
    let codes: Vec<(u8, i32)> = BUTTONS.iter().map(|&(_, code, job)| (code, job)).collect();
    let back = codes.clone();
    Field::new(
        format!("{BUTTON}{name}"),
        OptionKind::Choice(choices),
        (place(BUTTON_JOB, code), JOB_LEN),
        move |record| match *record.get(JOB_KIND..JOB_KIND + 3)? {
            // May also be a macro: it is then lost by another job only.
            [0, ..] => Some(press::NOTHING),
            [1, 0 | 1, target] if target == own => Some(press::OWN),
            [1, 1, target] => value_of(&codes, target),
            // A combination, or keys.
            _ => None,
        },
        move |record, job| {
            let (kind, count, target) = match job {
                press::NOTHING => (0, 0, 0),
                press::OWN => (1, 1, own),
                _ => (1, 1, code_of(&back, job)?),
            };
            // Without turbo it still counts one.
            if record[JOB_TURBO] == 0 {
                record[JOB_TURBO + 1] = 1;
            }
            record[JOB_KIND..].copy_from_slice(&[kind, count, target, 0, 0, 0]);
            Some(())
        },
    )
}

fn turbo(name: &str, code: u8) -> Field {
    Field::new(
        format!("{TURBO}{name}"),
        OptionKind::Switch,
        (place(BUTTON_JOB, code), JOB_LEN),
        |record| Some(i32::from(record[JOB_TURBO] != 0)),
        |record, on| {
            // Its slowest gear, ten times a second.
            let gear: [u8; 2] = if on == 0 { [0, 1] } else { [1, 10] };
            record[JOB_TURBO..JOB_TURBO + 2].copy_from_slice(&gear);
            Some(())
        },
    )
}

/// The shape and its strength, which the controller draws by itself.
fn curves(prefix: &str, whole: (u32, usize), at: usize) -> [Field; 2] {
    [
        Field::codes(
            format!("{prefix}-curve"),
            whole,
            at,
            &[
                (0, curve::STRAIGHT),
                (1, curve::PRECISE),
                (2, curve::S),
                (3, curve::OWN),
            ],
        ),
        Field::new(
            format!("{prefix}-curve-strength"),
            PERCENT,
            whole,
            move |bytes| (matches!(bytes[at], 1 | 2) && bytes[at + 1] <= 100).then_some(i32::from(bytes[at + 1])),
            move |bytes, strength| {
                bytes[at + 1] = u8::try_from(strength).ok()?;
                Some(())
            },
        ),
    ]
}

fn colour(id: &str, name: u8) -> Field {
    const LEDS: usize = 4;
    Field::light(
        id,
        &[1],
        (place(COLOUR, name), 1 + LEDS * 3),
        |bytes| {
            let hue = u16::from(bytes[1]) * 360 / 255;
            Some(LedEffect::Fixed {
                color: colour_of(hue, bytes[2], bytes[3]),
            })
        },
        |bytes, effect| {
            let LedEffect::Fixed { color } = effect else {
                return None;
            };
            let (hue, saturation, value) = hue_of(color);
            let hue = (hue * 17).div_ceil(24) as u8;
            for led in bytes[1..].chunks_exact_mut(3) {
                led.copy_from_slice(&[hue, saturation, value]);
            }
            Some(())
        },
    )
}

fn fields(has_extra: bool) -> Vec<Field> {
    let (vibration, dpad, light) = ((place(VIBRATION, 0), 6), (place(DPAD, 0), 6), (place(LIGHT, 0), 3));
    let mut fields = vec![
        Field::range("vibration-left", vibration, 0, (0, 100, 25), 1),
        Field::range("vibration-right", vibration, 1, (0, 100, 25), 1),
        Field::switch("dpad-no-diagonal", dpad, 0),
        Field::codes("swap-sticks", dpad, 1, &[(0, 0), (1, 1), (2, 2), (3, 3)]),
        Field::codes("swap-abxy", dpad, 2, &[(1, 0), (2, 1)]),
        Field::codes("dock-on-off", dpad, 3, &[(1, 0), (0, 1)]),
        Field::codes("trigger-calibration", dpad, 4, &[(1, 0), (0, 1)]),
    ];
    for &(name, code, _) in &BUTTONS {
        fields.push(job(name, code, code));
    }
    let extra: &[_] = if has_extra { &EXTRA } else { &[] };
    for &(name, code, own) in BACK.iter().chain(extra) {
        fields.push(job(name, code, own));
    }
    for &(name, code, _) in &BUTTONS[..8] {
        fields.push(turbo(name, code));
    }
    for (side, name) in SIDES.into_iter().enumerate() {
        let side = side as u8;
        let prefix = format!("{name}-trigger");
        let whole = (place(TRIGGER, side), 16);
        fields.push(Field::codes(
            format!("{prefix}-hair"),
            whole,
            1,
            &[(0, 0), (1, 1), (2, 2)],
        ));
        fields.extend(byte_ends(&prefix, whole, 100, [4, 12]));
        fields.extend(byte_ends(&format!("{prefix}-given"), whole, 100, [5, 13]));
        fields.extend(curves(&prefix, whole, 14));

        let prefix = format!("{name}-stick");
        let whole = (place(STICK_CURVE, side), 21);
        fields.push(Field::codes(format!("{prefix}-square"), whole, 7, &[(1, 0), (0, 1)]));
        fields.extend(byte_ends(&prefix, whole, 100, [9, 17]));
        fields.extend(byte_ends(&format!("{prefix}-given"), whole, 100, [10, 18]));
        fields.extend(curves(&prefix, whole, 19));
        let whole = (place(STICK, side), 12);
        for (at, axis) in ["x", "y"].into_iter().enumerate() {
            // The same for the mouse the stick may move.
            let flip = Field::switch(format!("{prefix}-invert-{axis}"), whole, 4 + at);
            fields.push(flip.sealed(move |bytes| bytes[10 + at] = bytes[4 + at]));
        }
        fields.push(Field::codes(
            format!("{prefix}-output"),
            whole,
            6,
            &[(0, 0), (3, 3), (1, 1)],
        ));
    }
    let motion = (place(MOTION, 0), 11);
    let held: Vec<(u8, i32)> = BUTTONS.iter().map(|&(_, code, job)| (code, job)).collect();
    fields.extend([
        Field::codes("motion", motion, 6, &[(0, 0), (2, 1), (1, 2), (3, 3)]),
        Field::codes("motion-output", motion, 2, &[(0, 0), (1, 1), (2, 2), (4, 4)]),
        Field::codes("motion-button", motion, 5, &held),
        Field::range("motion-sensitivity", motion, 7, (0, 100, 1), 1).sealed(|bytes| bytes[8] = bytes[7]),
        Field::switch("motion-invert-x", motion, 9),
        Field::switch("motion-invert-y", motion, 10),
        Field::codes(
            "light-mode",
            light,
            2,
            &[(0, 0), (1, 1), (2, 2), (3, 3), (4, 4), (5, 5)],
        ),
        Field::range("light-brightness", light, 0, (0, 100, 1), 1),
        Field::range("light-speed", light, 1, (0, 100, 1), 1),
        colour("light-home", 0),
        colour("light-panel", 4),
        colour("light-buttons", 5),
    ]);
    fields
}

pub fn connect<T: Transport + Send + 'static>(mut link: Nova<T>) -> Result<SmallMouse, Error> {
    let is_super_nova = link.who()?[0] == 3;
    let layout = Layout {
        maker: "GameSir",
        name: if is_super_nova { "Super Nova" } else { "Tarantula Pro" }.to_owned(),
        fields: fields(!is_super_nova),
        has_battery: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::color::Rgb;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    /// The objects, and what is written but not saved.
    #[derive(Default)]
    struct Pad {
        objects: HashMap<(u8, u8, u8), Vec<u8>>,
        unsaved: usize,
    }

    fn answer(pad: &mut Pad, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (LEN, REPORT));
        let payload = &report[4..1 + usize::from(report[1])];
        let what = (report[2], report[3]);
        let body = match what {
            WHO => vec![2, 2, 6, 0, 0, 0, 0, 0, 0, 64, 0],
            SAVE => {
                pad.unsaved = 0;
                vec![0]
            }
            _ if OBJECTS.contains(&what) => {
                let part = payload.last().copied().unwrap_or_default();
                let part = if what == STICK_CURVE { payload[0] } else { part };
                let new = || {
                    let mut bytes = match what {
                        STICK_CURVE => vec![
                            part, 0, 0, 0, 0, 0, 0, 1, 50, 5, 0, 20, 16, 53, 50, 85, 84, 100, 100, 0, 50,
                        ],
                        STICK => vec![part, 40, 40, 80, 0, 0, 0, 1, 50, 50, 0, 0],
                        TRIGGER => vec![part, 0, 10, 20, 5, 0, 19, 16, 50, 50, 81, 84, 95, 100, 0, 50],
                        MOTION => vec![40, 40, 0, 0, 0, 0, 0, 50, 50, 0, 0],
                        VIBRATION => vec![75, 75, 0, 0, 75, 75],
                        LIGHT => vec![42, 50, 1],
                        COLOUR => vec![part; 13],
                        DPAD => vec![0, 0, 1, 0, 0, 0],
                        _ => vec![0; 16],
                    };
                    if what == BUTTON_JOB {
                        bytes[6] = part;
                        bytes[10..13].copy_from_slice(&[1, 1, part]);
                    }
                    bytes
                };
                pad.objects.entry((what.0, what.1, part)).or_insert_with(new).clone()
            }
            (object, op) => {
                let part = match (object, op + 1) {
                    BUTTON_JOB => payload[6],
                    STICK_CURVE | STICK | TRIGGER | COLOUR => payload[0],
                    _ => 0,
                };
                let kept = pad.objects.get_mut(&(object, op + 1, part)).unwrap();
                assert_eq!(kept.len(), payload.len());
                kept.copy_from_slice(payload);
                pad.unsaved += 1;
                vec![0]
            }
        };
        let mut reply = vec![ANSWER, body.len() as u8 + 3, what.0, what.1];
        reply.extend(body);
        reply.resize(64, 0);
        Some(reply)
    }

    #[test]
    fn each_setting_is_kept_and_saved() {
        let fake = Answering::new(Pad::default(), answer);
        let mut link = Nova::new(fake.clone());
        link.settle = Duration::ZERO;
        let mut pad = connect(link).unwrap();
        assert_eq!(pad.name(), "Tarantula Pro");
        for (id, value) in [
            ("vibration-left", 50),
            ("swap-abxy", 1),
            ("button-c1", press::A),
            ("button-c1", press::OWN),
            ("button-l4", press::NOTHING),
            ("turbo-a", 1),
            ("left-stick-start", 8),
            ("right-stick-curve", curve::PRECISE),
            ("right-stick-curve-strength", 80),
            ("right-stick-invert-y", 1),
            ("left-trigger-hair", 2),
            ("motion", 1),
            ("motion-output", 2),
            ("light-brightness", 70),
        ] {
            let now = pad.set_option(id, value.into()).unwrap();
            assert_eq!(now.value, value.into(), "{id}");
            assert_eq!(fake.state().unsaved, 0);
        }
        for bytes in [[255, 0, 0], [255, 230, 0], [0, 0, 255], [255, 255, 255]] {
            let wanted = OptionValue::Light(LedEffect::Fixed {
                color: Rgb::from_bytes(bytes),
            });
            // The nearest hue it has.
            let OptionValue::Light(LedEffect::Fixed { color }) = pad.set_option("light-home", wanted).unwrap().value
            else {
                panic!("not a colour");
            };
            for (a, b) in bytes.into_iter().zip(color.to_bytes()) {
                assert!(a.abs_diff(b) <= 6, "{bytes:?} became {color}");
            }
        }
        assert_eq!(pad.battery().unwrap().unwrap().level, BatteryLevel::Percent(64));
    }

    #[test]
    fn nothing_else_is_sent() {
        let mut link = Nova::new(Answering::new((), |(), _: &[u8]| None));
        for object in 0..=0xFF {
            for what in 0..=0x20 {
                let refused = matches!(link.ask((object, what), &[], |_| true), Err(Error::Refused(_)));
                let is_allowed = matches!(
                    (object, what),
                    (2 | 7, 1..=4) | (3 | 5 | 6 | 9, 1 | 2) | (4, 3 | 4) | (8, 3) | (0x0A, 1)
                );
                assert_eq!(!refused, is_allowed, "{object:#04X} {what:#04X}");
            }
        }
    }
}
