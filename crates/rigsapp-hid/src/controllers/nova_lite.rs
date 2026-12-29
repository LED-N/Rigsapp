//! GameSir's Nova 2 Lite, by cable or receiver: a message per setting, sealed by the sum of its
//! bytes. It has one profile, and says its battery with who it is.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{BUTTON, SIDES, byte_ends, curve, press, sum};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::field::{Field, code_of, value_of};
use crate::small_makers::{Layout, Link, SmallMouse, silence};
use crate::transport::Transport;

pub const USAGE_PAGE: u16 = 0xFF7A;

/// By cable, then by its receiver. The receiver alone has another number.
pub fn is_known(product: u16) -> bool {
    matches!(product, 0x100F | 0x1098)
}

const LEN: usize = 64;

const WHO: u8 = 1;
const ENDS: u8 = 7;
const HAIR: u8 = 0x21;
const SWITCHES: u8 = 0x23;
const VIBRATION: u8 = 0x25;
const STICK: u8 = 0xF0;
const BUTTON_JOB: u8 = 0xF1;

const fn place(command: u8, part: u8) -> u32 {
    u16::from_be_bytes([command, part]) as u32
}

pub struct NovaLite<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> NovaLite<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(20),
        }
    }

    /// The only messages ever sent; the sum goes after them.
    fn send(&mut self, message: &[u8]) -> Result<(), Error> {
        if !matches!(
            message,
            [WHO | ENDS | HAIR | SWITCHES | VIBRATION | STICK | BUTTON_JOB, ..]
        ) {
            return Err(Error::Refused(
                "this message is never sent to this controller".to_owned(),
            ));
        }
        let mut report = [0; 1 + LEN];
        report[1..=message.len()].copy_from_slice(message);
        report[1 + message.len()] = sum(message);
        Ok(self.transport.write(&report)?)
    }

    fn wait(&mut self, is_it: impl Fn(&[u8]) -> bool) -> Result<Option<Vec<u8>>, Error> {
        let sent = Instant::now();
        while let Some(left) = Duration::from_millis(300).checked_sub(sent.elapsed()) {
            match self.transport.read(left)? {
                Some(answer) if answer.len() >= 19 && is_it(&answer) => return Ok(Some(answer)),
                Some(_) => {}
                None => break,
            }
        }
        Ok(None)
    }

    fn ask(&mut self, message: &[u8], is_it: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        for _ in 0..3 {
            self.send(message)?;
            if let Some(answer) = self.wait(&is_it)? {
                return Ok(answer);
            }
        }
        Err(silence())
    }

    fn who(&mut self) -> Result<Vec<u8>, Error> {
        self.ask(&[WHO, 1], |answer| answer[0] == WHO && answer[1] != 0)
    }
}

/// The start of a message about a place, and where its value is in the answer.
fn header(command: u8, part: u8, writes: bool) -> Option<(Vec<u8>, usize)> {
    let writes = u8::from(writes);
    Some(match (command, part) {
        (VIBRATION, 1) => (vec![VIBRATION, 1, 13, writes], 4),
        (SWITCHES, 1 | 4 | 0x10 | 0x11) => (vec![SWITCHES, part, 6, writes], 4),
        (ENDS, 5..=8) => (vec![ENDS, part, 6, writes], 4),
        (HAIR, 0) => (vec![HAIR, writes], 2),
        (STICK, 1 | 2) => (vec![STICK, writes, 17, part], 4),
        (BUTTON_JOB, _) if BUTTONS.iter().any(|(_, code, _)| *code == part) => (vec![BUTTON_JOB, writes, 9, part], 4),
        _ => return None,
    })
}

impl<T: Transport + Send> Link for NovaLite<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let [.., command, part] = place.to_be_bytes();
        let unknown = || Error::Refused("unknown place".to_owned());
        let (mut message, at) = header(command, part, false).ok_or_else(unknown)?;
        let start = message.clone();
        message.resize(at + len, 0);
        let answer = self.ask(&message, |answer| {
            answer[0] == start[0]
                && match command {
                    // Which stick or button; the length it says is not relied on.
                    STICK | BUTTON_JOB => answer[1] == 0 && answer[3] == part,
                    HAIR => answer[1] == 0,
                    _ => answer[1] == part && answer[3] == 0,
                }
        })?;
        Ok(answer[at..at + len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let [.., command, part] = place.to_be_bytes();
        let unknown = || Error::Refused("unknown place".to_owned());
        let (mut message, _) = header(command, part, true).ok_or_else(unknown)?;
        if command == BUTTON_JOB && bytes[0] == 0 {
            // Its own job back.
            message[1] = 2;
        }
        message.extend(bytes);
        self.send(&message)?;
        // It says that it took it; reading it again tells if it did.
        self.wait(|answer| answer[0] == command)?;
        sleep(self.settle);
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let raw = self.who()?[18];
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

/// Its buttons, and the paddles, which cannot be given to another.
const BUTTONS: [(&str, u8, i32); 19] = [
    ("up", 0xB0, press::UP),
    ("down", 0xB1, press::DOWN),
    ("left", 0xB2, press::LEFT),
    ("right", 0xB3, press::RIGHT),
    ("a", 0xB4, press::A),
    ("b", 0xB5, press::B),
    ("x", 0xB7, press::X),
    ("y", 0xB8, press::Y),
    ("lb", 0xBA, press::LEFT_BUMPER),
    ("rb", 0xBB, press::RIGHT_BUMPER),
    ("view", 0xBC, press::VIEW),
    ("menu", 0xBD, press::MENU),
    ("lt", 0xBE, press::LEFT_TRIGGER),
    ("rt", 0xBF, press::RIGHT_TRIGGER),
    ("ls", 0xC0, press::LEFT_STICK),
    ("rs", 0xC1, press::RIGHT_STICK),
    ("share", 0xD4, press::SHARE),
    ("l4", 0xCB, press::OWN),
    ("r4", 0xCD, press::OWN),
];
const VACANT: u8 = 0xD2;

fn job(name: &str, code: u8) -> Field {
    let mut codes: Vec<(u8, i32)> = vec![(0, press::OWN)];
    codes.extend(
        BUTTONS
            .iter()
            .filter(|(_, _, job)| *job != press::OWN)
            .map(|&(_, code, job)| (code, job)),
    );
    codes.push((VACANT, press::NOTHING));
    let back = codes.clone();
    Field::new(
        format!("{BUTTON}{name}"),
        OptionKind::Choice(codes.iter().map(|&(_, job)| job).collect()),
        (place(BUTTON_JOB, code), 4),
        move |record| match *record {
            [0, ..] | [_, 0, ..] => Some(press::OWN),
            [_, target, ..] if target == code => Some(press::OWN),
            [1, target, ..] => value_of(&codes, target),
            _ => None,
        },
        move |record, job| {
            let target = code_of(&back, job)?;
            let count = u8::from(target != 0 && target != code);
            record.copy_from_slice(&[count, if count == 0 { 0 } else { target }, 0, 0]);
            Some(())
        },
    )
}

/// The points of each shape, in percent.
const SHAPES: [(i32, u8, [u8; 6]); 3] = [
    (curve::STRAIGHT, 0, [16, 16, 50, 50, 84, 84]),
    (curve::PRECISE, 1, [37, 9, 69, 31, 91, 63]),
    (curve::S, 2, [16, 30, 50, 50, 84, 70]),
];

fn fields() -> Vec<Field> {
    let vibration = (place(VIBRATION, 1), 8);
    // It rounds down to a quarter.
    let strength = |name: &str, at: usize| {
        Field::range(name, vibration, at, (0, 100, 25), 1).sealed(|bytes| {
            for unit in bytes.chunks_exact_mut(4) {
                unit[1..].copy_from_slice(&[3, 0, 0]);
            }
        })
    };
    let mut fields = vec![
        strength("vibration-left", 0),
        strength("vibration-right", 4),
        Field::switch("dpad-no-diagonal", (place(SWITCHES, 1), 1), 0),
        Field::switch("swap-stick-dpad", (place(SWITCHES, 4), 1), 0),
    ];
    for (side, name) in SIDES.into_iter().enumerate() {
        let part = side as u8;
        fields.push(Field::codes(
            format!("{name}-trigger-hair"),
            (place(HAIR, 0), 2),
            side,
            &[(2, 0), (1, 1)],
        ));
        // Each end is a message of its own.
        for (end, first, range) in [("start", 5, (0, 45, 1)), ("end", 7, (55, 100, 1))] {
            let place = place(ENDS, first + part);
            fields.push(Field::range(format!("{name}-trigger-{end}"), (place, 1), 0, range, 1));
        }
        let prefix = format!("{name}-stick");
        fields.push(Field::switch(
            format!("{prefix}-square"),
            (place(SWITCHES, 0x10 + part), 1),
            0,
        ));
        // Start, given at the start, three points, end, given at the end, shape, strength.
        let whole = (place(STICK, 1 + part), 12);
        fields.extend(byte_ends(&prefix, whole, 100, [0, 8]));
        fields.extend(byte_ends(&format!("{prefix}-given"), whole, 100, [1, 9]));
        fields.push(Field::new(
            format!("{prefix}-curve"),
            OptionKind::Choice(vec![curve::STRAIGHT, curve::PRECISE, curve::S, curve::OWN]),
            whole,
            |bytes| match bytes[10] {
                3 => Some(curve::OWN),
                code => SHAPES.iter().find(|shape| shape.1 == code).map(|shape| shape.0),
            },
            |bytes, value| {
                if value == curve::OWN {
                    bytes[10] = 3;
                    return Some(());
                }
                let (_, code, points) = SHAPES.iter().find(|shape| shape.0 == value)?;
                bytes[2..8].copy_from_slice(points);
                bytes[10..12].copy_from_slice(&[*code, 100]);
                Some(())
            },
        ));
    }
    fields.extend(BUTTONS.iter().map(|&(name, code, _)| job(name, code)));
    fields
}

pub fn connect<T: Transport + Send + 'static>(mut link: NovaLite<T>) -> Result<SmallMouse, Error> {
    link.who()?;
    let layout = Layout {
        maker: "GameSir",
        name: "Nova 2 Lite".to_owned(),
        fields: fields(),
        has_battery: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::fake::Answering;

    type Pad = HashMap<(u8, u8), Vec<u8>>;

    fn answer(pad: &mut Pad, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (1 + LEN, 0));
        let sent = &report[1..];
        let mut reply = vec![0; LEN];
        reply[0] = sent[0];
        let (part, writes, at, len) = match sent[0] {
            WHO => {
                assert_eq!(sent[2], 2);
                reply[1] = 1;
                reply[18] = 73;
                return Some(reply);
            }
            STICK => (sent[3], sent[1], 4, 12),
            BUTTON_JOB => (sent[3], sent[1], 4, 4),
            HAIR => (0, sent[1], 2, 2),
            VIBRATION => (sent[1], sent[3], 4, 8),
            _ => (sent[1], sent[3], 4, 1),
        };
        // The sum is right after the message.
        assert_eq!(sent[at + len], sum(&sent[..at + len]));
        reply[..at].copy_from_slice(&sent[..at]);
        let kept = pad.entry((sent[0], part)).or_insert_with(|| {
            if sent[0] == STICK {
                vec![5, 0, 25, 25, 50, 50, 75, 75, 100, 100, 0, 100]
            } else {
                vec![0; len]
            }
        });
        if writes == 0 {
            reply[at..at + len].copy_from_slice(kept);
        } else {
            kept.copy_from_slice(&sent[at..at + len]);
        }
        Some(reply)
    }

    fn pad() -> SmallMouse {
        let mut link = NovaLite::new(Answering::new(Pad::new(), answer));
        link.settle = Duration::ZERO;
        connect(link).unwrap()
    }

    fn number(pad: &mut SmallMouse, id: &str) -> Option<i32> {
        let image = pad.read_image().unwrap();
        let options = pad.options(&image);
        options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn settings_read_as_they_were_written() {
        let mut pad = pad();
        for (id, value) in [
            ("vibration-right", 75),
            ("dpad-no-diagonal", 1),
            ("right-trigger-hair", 1),
            ("left-trigger-end", 90),
            ("left-stick-start", 9),
            ("right-stick-curve", curve::PRECISE),
            ("button-l4", press::B),
            ("button-a", press::NOTHING),
        ] {
            pad.set_option(id, value.into()).unwrap();
            assert_eq!(number(&mut pad, id), Some(value), "{id}");
        }
        pad.set_option("button-l4", press::OWN.into()).unwrap();
        assert_eq!(number(&mut pad, "button-l4"), Some(press::OWN));
        assert_eq!(number(&mut pad, "vibration-left"), Some(0));
        assert_eq!(pad.battery().unwrap().unwrap().level, BatteryLevel::Percent(73));
    }

    #[test]
    fn nothing_else_is_sent() {
        let mut link = NovaLite::new(Answering::new((), |(), _: &[u8]| None));
        for command in 0..=0xFF {
            let is_allowed = [WHO, ENDS, HAIR, SWITCHES, VIBRATION, STICK, BUTTON_JOB].contains(&command);
            assert_eq!(link.send(&[command, 0]).is_ok(), is_allowed);
            assert!(header(command, 0xFF, true).is_none());
        }
    }
}
