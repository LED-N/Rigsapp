//! Loupedeck consoles and Razer Stream Controllers. They are serial ports that speak as a web
//! socket does: a greeting, then messages, each in a frame of its own.
//!
//! A message is its length (255 when longer), its command, a number that comes back in the
//! answer, and its data. Pictures (0x10) are written in the memory of a screen, 16 bits per
//! pixel, and shown together (0x0F).

use std::collections::BTreeMap;

use super::{Event, Held, Model};

pub(super) const GREETING: &[u8] =
    b"GET /index.html\nHTTP/1.1\nConnection: Upgrade\nUpgrade: websocket\nSec-WebSocket-Key: 123abc\n\n";
#[cfg(windows)]
pub(super) const GREETED: &[u8] = b"HTTP/1.1";
pub(super) const GOODBYE: &[u8] = &[0x88, 0x80, 0, 0, 0, 0];

const BUTTON: u8 = 0x00;
const DIAL: u8 = 0x01;
const COLOUR: u8 = 0x02;
const BRIGHTNESS: u8 = 0x09;
const SHOW: u8 = 0x0F;
const PICTURE: u8 = 0x10;
const TOUCH: u8 = 0x4D;
const TOUCH_END: u8 = 0x6D;

/// Starts a frame.
const FRAME: u8 = 0x82;
/// The screen of all but the first CT.
const SCREEN: [u8; 2] = *b"\0M";

/// The number of the first plain button, and of the first key of the Stream Controller X, whose
/// keys are real buttons.
const FIRST_BUTTON: u8 = 0x07;
const FIRST_KEY: u8 = 0x1B;

/// Whether this frame may be sent.
pub(super) fn may_write(report: &[u8]) -> bool {
    if report == GREETING || report == GOODBYE {
        return true;
    }
    let message = match report {
        [FRAME, 0xFF, ..] => report.get(14..),
        [FRAME, ..] => report.get(6..),
        _ => None,
    };
    message
        .and_then(|message| message.get(1))
        .is_some_and(|command| matches!(*command, COLOUR | BRIGHTNESS | SHOW | PICTURE))
}

/// `number`: never 0.
fn message(command: u8, number: u8, data: &[u8]) -> Vec<u8> {
    let length = data.len() + 3;
    let mut frame = vec![FRAME];
    if length > 0xFF {
        frame.extend([0xFF, 0, 0, 0, 0]);
        frame.extend((length as u32).to_be_bytes());
        frame.extend([0; 4]);
    } else {
        frame.push(0x80u8.wrapping_add(length as u8));
        frame.extend([0; 4]);
    }
    frame.extend([length.min(0xFF) as u8, command, number]);
    frame.extend(data);
    frame
}

pub(super) fn brightness(number: u8, percent: u8) -> Vec<u8> {
    message(BRIGHTNESS, number, &[(percent + 5) / 10])
}

pub(super) fn button_colour(number: u8, button: u8, [red, green, blue]: [u8; 3]) -> Vec<u8> {
    message(COLOUR, number, &[FIRST_BUTTON + button, red, green, blue])
}

/// Where the keys start on the screen, and their size.
fn keys(model: &Model) -> (u16, u16) {
    match (model.columns, model.key) {
        (4, _) => (60, 90),
        (_, Some(shape)) if shape.width == 96 => (0, 96),
        _ => (15, 90),
    }
}

/// The screen and the place of a key's picture; `three`: the first CT has a screen for each
/// side.
pub(super) fn key_place(model: &Model, key: u8, three: bool) -> ([u8; 2], u16, u16) {
    let (left, size) = keys(model);
    let (column, row) = (u16::from(key % model.columns), u16::from(key / model.columns));
    if three {
        (*b"\0A", column * size, row * size)
    } else {
        (SCREEN, left + column * size, row * size)
    }
}

/// The same for the picture beside a dial: three on the left, three on the right.
pub(super) fn dial_place(dial: u8, three: bool) -> ([u8; 2], u16, u16) {
    let y = u16::from(dial % 3) * 90;
    match (three, dial < 3) {
        (true, true) => (*b"\0L", 0, y),
        (true, false) => (*b"\0R", 0, y),
        (false, true) => (SCREEN, 0, y),
        (false, false) => (SCREEN, 420, y),
    }
}

pub(super) fn picture(
    number: u8,
    (screen, x, y): ([u8; 2], u16, u16),
    (width, height): (u16, u16),
    pixels: &[u8],
) -> Vec<u8> {
    let mut data = screen.to_vec();
    for value in [x, y, width, height] {
        data.extend(value.to_be_bytes());
    }
    data.extend(pixels);
    message(PICTURE, number, &data)
}

pub(super) fn show(number: u8, screen: [u8; 2]) -> Vec<u8> {
    message(SHOW, number, &screen)
}

/// What comes in, put back together: a serial port cuts messages anywhere.
#[derive(Default)]
pub(super) struct Inbox {
    bytes: Vec<u8>,
    /// What each finger on the screen touches.
    fingers: BTreeMap<u8, (Target, u16)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Key(u8),
    Dial(u8),
    Nothing,
}

impl Inbox {
    pub fn take(&mut self, model: &Model, data: &[u8], held: &mut Held) -> Vec<Event> {
        self.bytes.extend(data);
        let mut events = Vec::new();
        loop {
            // The answer to the greeting is text: it has no such byte.
            let Some(start) = self.bytes.iter().position(|&byte| byte == FRAME) else {
                self.bytes.clear();
                return events;
            };
            self.bytes.drain(..start);
            let Some(&length) = self.bytes.get(1) else {
                return events;
            };
            let end = 2 + usize::from(length);
            if self.bytes.len() < end {
                return events;
            }
            let message: Vec<u8> = self.bytes.drain(..end).skip(2).collect();
            if let [_, command, _, data @ ..] = message.as_slice() {
                events.extend(self.read(model, *command, data, held));
            }
        }
    }

    fn read(&mut self, model: &Model, command: u8, data: &[u8], held: &mut Held) -> Option<Event> {
        match (command, data) {
            (BUTTON, &[id, state, ..]) => {
                let down = state == 0;
                match id {
                    // The CT's wheel is its last dial.
                    0 => (model.dials == 7).then(|| held.dial(6, down)).flatten(),
                    1..FIRST_BUTTON => dial(model, id).and_then(|dial| held.dial(dial, down)),
                    FIRST_KEY.. => {
                        let key = id - FIRST_KEY;
                        (key < model.keys && model.buttons == 0)
                            .then(|| held.key(key, down))
                            .flatten()
                    }
                    _ => {
                        let button = id - FIRST_BUTTON;
                        (button < model.buttons)
                            .then(|| held.key(model.keys + button, down))
                            .flatten()
                    }
                }
            }
            (DIAL, &[id, by, ..]) if by != 0 => {
                let dial = if id == 0 {
                    (model.dials == 7).then_some(6)
                } else {
                    dial(model, id)
                }?;
                Some(Event::Turn { dial, by: by as i8 })
            }
            (TOUCH, &[_, x, x_low, y, y_low, finger, ..]) => {
                let (x, y) = (u16::from_be_bytes([x, x_low]), u16::from_be_bytes([y, y_low]));
                if self.fingers.contains_key(&finger) {
                    return None;
                }
                let target = target(model, x, y);
                self.fingers.insert(finger, (target, y));
                match target {
                    Target::Key(key) => held.key(key, true),
                    _ => None,
                }
            }
            (TOUCH_END, &[_, _, _, y, y_low, finger, ..]) => {
                /// How far a finger goes along the side to turn the page.
                const DRAG: u16 = 70;
                let end = u16::from_be_bytes([y, y_low]);
                match self.fingers.remove(&finger)? {
                    (Target::Key(key), _) => held.key(key, false),
                    (Target::Dial(_), start) if end.abs_diff(start) > DRAG => {
                        Some(Event::Swipe { forward: end < start })
                    }
                    (Target::Dial(dial), _) => Some(Event::Tap { dial, long: false }),
                    (Target::Nothing, _) => None,
                }
            }
            _ => None,
        }
    }
}

/// Dials are numbered down the left side, then down the right one.
fn dial(model: &Model, id: u8) -> Option<u8> {
    (id <= model.dials).then(|| id - 1)
}

fn target(model: &Model, x: u16, y: u16) -> Target {
    let (left, size) = keys(model);
    let row = (y / size).min(2) as u8;
    let right = left + size * u16::from(model.columns);
    if (left..right).contains(&x) {
        Target::Key(row * model.columns + ((x - left) / size) as u8)
    } else if model.dial_screens == 0 {
        Target::Nothing
    } else {
        Target::Dial(if x < left { row } else { row + 3 })
    }
}
