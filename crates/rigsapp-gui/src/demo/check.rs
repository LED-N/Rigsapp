//! Made-up devices under test for `--demo`: a mouse whose right button clicks twice, a keyboard
//! with two dead keys, a controller whose left stick does not come back.

use rigsapp_core::raw_key::{Prefix, RawKey, usage};

use crate::check_input::Kind;
use crate::view::check::{Heard, What};

pub struct Script {
    events: Vec<Heard>,
    next: usize,
    start: Option<f64>,
}

impl Script {
    /// `keys`: the HID usages of the keyboard drawn.
    pub fn new(kind: Kind, keys: Vec<u8>) -> Self {
        Self {
            events: events(kind, &keys),
            next: 0,
            start: None,
        }
    }

    pub fn again(&mut self) {
        (self.next, self.start) = (0, None);
    }

    pub fn take(&mut self, now: f64) -> Vec<Heard> {
        let start = *self.start.get_or_insert(now);
        let due = self.events[self.next..]
            .iter()
            .take_while(|heard| heard.at + start <= now);
        let due: Vec<Heard> = due
            .map(|heard| Heard {
                at: heard.at + start,
                posted: heard.posted + start,
                ..heard.clone()
            })
            .collect();
        self.next += due.len();
        due
    }
}

pub fn events(kind: Kind, keys: &[u8]) -> Vec<Heard> {
    match kind {
        Kind::Mouse => mouse(),
        Kind::Keyboard => keyboard(keys),
        Kind::Controller => controller(),
    }
}

fn heard(at: f64, what: What) -> Heard {
    Heard {
        at,
        posted: at,
        ours: true,
        what,
    }
}

fn mouse() -> Vec<Heard> {
    let mut events = Vec::new();
    let mut click = |at: f64, bit: u8| {
        for (after, down) in [(0.0, true), (70.0, false)] {
            let (down, up) = if down { (bit, 0) } else { (0, bit) };
            let moved = false;
            events.push(heard(at + after, What::Mouse { moved, down, up }));
        }
    };
    for n in 0..20 {
        click(1000.0 + f64::from(n) * 260.0, 1);
    }
    for n in 0..14 {
        let at = 6800.0 + f64::from(n) * 300.0;
        click(at, 2);
        if [3, 8, 11].contains(&n) {
            click(at + 79.0, 2);
        }
    }
    // Then it is moved, faster and faster.
    let mut at = 11_500.0_f64;
    while at < 16_500.0 {
        let hurry = ((at - 11_500.0) / 1500.0).min(1.0);
        at += 3.0 - 2.0 * hurry;
        events.push(heard(
            at,
            What::Mouse {
                moved: true,
                down: 0,
                up: 0,
            },
        ));
    }
    events
}

/// The position of a key, as Windows numbers it.
fn raw(wanted: u8) -> Option<RawKey> {
    [Prefix::None, Prefix::E0].into_iter().find_map(|prefix| {
        (1..=0x5D)
            .map(|scan| RawKey {
                keyboard: 1,
                scan,
                prefix,
            })
            .find(|key| usage(*key) == Some(wanted))
    })
}

/// Dead in the demo: N, and the arrow down.
const DEAD: [u8; 2] = [0x11, 0x51];

fn keyboard(keys: &[u8]) -> Vec<Heard> {
    let pressed = keys
        .iter()
        .filter(|key| !DEAD.contains(key))
        .filter_map(|key| raw(*key));
    let mut events = Vec::new();
    for (place, key) in pressed.enumerate() {
        let at = 800.0 + place as f64 * 110.0;
        events.push(heard(at, What::Key { key, down: true }));
        events.push(heard(at + 90.0, What::Key { key, down: false }));
    }
    events
}

fn controller() -> Vec<Heard> {
    let mut events = Vec::new();
    for turn in 0..6_u32 {
        let (side, round) = (turn % 2, f64::from(turn / 2));
        let start = 1000.0 + f64::from(turn) * 1500.0;
        let angle = (round * 2.1 + f64::from(side)) as f32;
        // The left one is worn: it stays up and to the left.
        let rest = if side == 0 { (-0.17, 0.12) } else { (0.012, -0.015) };
        for step in 0..=60_u32 {
            let part = step as f32 / 60.0;
            // Out, held, then back in a tenth of a second.
            let out = if part < 0.7 {
                (part * 4.0).min(1.0)
            } else {
                (1.0 - (part - 0.7) * 6.0).max(0.0)
            };
            let pushed = (
                rest.0 + (angle.cos() - rest.0) * out,
                rest.1 + (angle.sin() - rest.1) * out,
            );
            let still = if turn == 0 && side == 1 {
                (0.0, 0.0)
            } else {
                (0.012, -0.015)
            };
            let (left, right) = if side == 0 {
                (pushed, still)
            } else {
                ((-0.17, 0.12), pushed)
            };
            events.push(heard(
                start + f64::from(step) * 14.0,
                What::Sticks {
                    left,
                    right: Some(right),
                },
            ));
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::check::{ControllerCheck, KeyboardCheck, MouseCheck, Session, Test, Tone, tally};

    fn played(kind: Kind, keys: &[u8], test: Test) -> Session {
        let mut script = Script::new(kind, keys.to_vec());
        let mut session = Session::new(test);
        for step in 0..700 {
            let now = 5000.0 + f64::from(step) * 33.0;
            script.take(now).iter().for_each(|heard| session.hear(heard));
            session.at(now);
        }
        session
    }

    #[test]
    fn each_invented_device_shows_its_fault() {
        let mouse = MouseCheck::new(Some(1000));
        let Test::Mouse(mouse) = played(Kind::Mouse, &[], Test::Mouse(Box::new(mouse))).test else {
            panic!()
        };
        assert_eq!((mouse.button(0).tone, mouse.button(1).tone), (Tone::Good, Tone::Bad));
        assert_eq!(
            (mouse.button(1).doubles, mouse.rate(), mouse.rate_tone()),
            (3, 1000, Tone::Good)
        );

        let keys: Vec<u8> = (4..=0x52).chain(0xE0..=0xE7).filter(|key| *key != 0x32).collect();
        let test = Test::Keyboard(KeyboardCheck::default());
        let Test::Keyboard(keyboard) = played(Kind::Keyboard, &keys, test).test else {
            panic!()
        };
        assert_eq!(tally(&keyboard, keys).missing, DEAD);

        let test = Test::Controller(ControllerCheck::default());
        let Test::Controller(controller) = played(Kind::Controller, &[], test).test else {
            panic!()
        };
        assert_eq!((controller.left.tone(), controller.left.off()), (Tone::Bad, 21));
        assert_eq!(controller.right.tone(), Tone::Good);
    }
}
