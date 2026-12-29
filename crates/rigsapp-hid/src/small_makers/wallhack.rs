//! WALLHACK's M-001, by cable or by its receiver: 63 bytes in the report 4, a memory read and
//! written by address, and its buttons apart.
//!
//! `00 00 command length address(LE) status`, then the data. Its application says that the
//! buttons came with one firmware and the acceleration with a later one: what an older mouse does
//! not answer to is left out.

use std::time::{Duration, Instant};

use super::buttons::{Button, Buttons, role};
use super::field::Field;
use super::{Layout, Link, SmallMouse, silence};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const WALLHACK: u16 = 0x3879;
const M_001: u16 = 0x1110;
pub const USAGE_PAGE: u16 = 0xFF1C;
pub const REPORT: u8 = 4;
const REPORT_LEN: usize = 64;
/// Where the data starts in a report, its number included.
const DATA: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(1);

const READ: u8 = 0xA4;
const WRITE: u8 = 0xA5;
const READ_KEYS: u8 = 0xA7;
const WRITE_KEYS: u8 = 0xA8;

/// The DPI in use: `on, 0, dpi(LE)`, then what is left as it is.
const DPI: (u32, usize) = (77, 9);
/// From the rate to the acceleration.
const SETTINGS: (u32, usize) = (104, 16);
/// Five points: `speed(LE) hundredths(LE)`.
const CURVE: (u32, usize) = (670, 20);
/// Above every address: the buttons, three bytes each.
const KEYS: u32 = 0x1_0000;
const KEYS_LEN: usize = 24;

const RATE: usize = 0;
const SLEEP: usize = 1;
const LIFT: usize = 6;
const ANGLE_SNAPPING: usize = 7;
const RIPPLE: usize = 8;
const MOTION_SYNC: usize = 9;
const NEVER_SLEEPS: usize = 10;
const ANGLE: usize = 11;
const GAME_MODE: usize = 12;
const ACCELERATES: usize = 13;
const ACCELERATION: usize = 14;

pub fn is_known(vendor: u16, product: u16) -> bool {
    (vendor, product) == (WALLHACK, M_001)
}

pub struct Wallhack<T: Transport> {
    transport: T,
}

impl<T: Transport> Wallhack<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    fn ask(&mut self, command: u8, address: u32, data: &[u8], len: usize) -> Result<Vec<u8>, Error> {
        let address = (address % KEYS) as u16;
        let mut report = [0; REPORT_LEN];
        report[0] = REPORT;
        report[3] = command;
        report[4] = len as u8;
        report[5..7].copy_from_slice(&address.to_le_bytes());
        report[DATA..DATA + data.len()].copy_from_slice(data);
        self.transport.write(&report)?;
        let end = Instant::now() + TIMEOUT;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some(answer) = self.transport.read(left)? else {
                break;
            };
            if answer.len() < DATA + len || answer[0] != REPORT || answer[3] != command {
                continue;
            }
            // The buttons' answer does not say where it starts.
            if command == READ && answer[5..7] != report[5..7] {
                continue;
            }
            if command == READ && answer[7] != 0 {
                return Err(Error::Refused(format!("the mouse refused (code {})", answer[7])));
            }
            return Ok(answer[DATA..DATA + len].to_vec());
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for Wallhack<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let command = if place < KEYS { READ } else { READ_KEYS };
        let read = self.ask(command, place, &[], len);
        match read {
            Err(Error::Timeout { .. }) if [KEYS, CURVE.0].contains(&place) => {
                Err(Error::Refused("this firmware does not have it".to_owned()))
            }
            read => read,
        }
    }

    /// Only what changes.
    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let before = self.read(place, bytes.len())?;
        let changed = |index: &usize| bytes[*index] != before[*index];
        let (Some(mut first), Some(mut last)) = ((0..bytes.len()).find(changed), (0..bytes.len()).rev().find(changed))
        else {
            return Ok(());
        };
        let command = if place < KEYS { WRITE } else { WRITE_KEYS };
        if place == KEYS {
            first -= first % 3;
            last += 2 - last % 3;
        } else if place == CURVE.0 {
            // It is checked as a whole.
            (first, last) = (0, bytes.len() - 1);
        }
        let data = &bytes[first..=last];
        let mut report = [0; REPORT_LEN];
        report[0] = REPORT;
        report[3] = command;
        report[4] = data.len() as u8;
        report[5..7].copy_from_slice(&(((place % KEYS) as u16) + first as u16).to_le_bytes());
        report[DATA..DATA + data.len()].copy_from_slice(data);
        // The one who asked reads it again: an answer to a write is not waited for.
        self.transport.write(&report)?;
        Ok(())
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Wallhack<T>) -> Result<SmallMouse, Error> {
    link.read(SETTINGS.0, SETTINGS.1)?;
    let layout = Layout {
        maker: "WALLHACK",
        name: "M-001".to_owned(),
        fields: fields(),
        buttons: Some(buttons()),
        probes: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn word(bytes: &[u8], at: usize) -> i32 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]]).into()
}

fn put_word(bytes: &mut [u8], at: usize, value: i32) -> Option<()> {
    bytes[at..at + 2].copy_from_slice(&u16::try_from(value).ok()?.to_le_bytes());
    Some(())
}

fn fields() -> Vec<Field> {
    // By 500 from 1000 Hz up.
    let rates: Vec<(u8, i32)> = [(0, 125), (1, 250), (2, 500)]
        .into_iter()
        .chain((3..18).map(|code| (code, (i32::from(code) - 1) * 500)))
        .collect();
    let mut fields = vec![
        Field::new(
            super::DPI,
            OptionKind::Range {
                min: 100,
                max: 30_000,
                step: 10,
            },
            DPI,
            |bytes| Some(word(bytes, 2)),
            |bytes, dpi| put_word(bytes, 2, dpi),
        ),
        Field::codes("report-rate", SETTINGS, RATE, &rates),
        Field::codes("lift-off-mm", SETTINGS, LIFT, &[(0, 7), (1, 10), (2, 20)]),
        Field::switch("angle-snapping", SETTINGS, ANGLE_SNAPPING),
        Field::switch("ripple-control", SETTINGS, RIPPLE),
        Field::switch("motion-sync", SETTINGS, MOTION_SYNC),
        Field::switch("high-performance", SETTINGS, GAME_MODE),
        Field::new(
            "auto-sleep",
            OptionKind::Choice([0, 1, 2, 3, 5, 10, 15, 30].map(|minutes| minutes * 60).to_vec()),
            SETTINGS,
            |bytes| {
                Some(if bytes[NEVER_SLEEPS] == 1 {
                    0
                } else {
                    word(bytes, SLEEP)
                })
            },
            |bytes, seconds| {
                bytes[NEVER_SLEEPS] = u8::from(seconds == 0);
                if seconds > 0 {
                    put_word(bytes, SLEEP, seconds)?;
                }
                Some(())
            },
        ),
        Field::new(
            "rotation",
            OptionKind::Range {
                min: -30,
                max: 30,
                step: 1,
            },
            SETTINGS,
            |bytes| Some(i32::from(bytes[ANGLE]) - 30).filter(|degrees| *degrees <= 30),
            |bytes, degrees| {
                bytes[ANGLE] = u8::try_from(degrees + 30).ok()?;
                Some(())
            },
        ),
        // The three ready-made curves, then the user's own.
        Field::new(
            "dynamic-sensitivity",
            OptionKind::Choice((0..=4).collect()),
            SETTINGS,
            |bytes| {
                Some(if bytes[ACCELERATES] == 0 {
                    0
                } else {
                    i32::from(bytes[ACCELERATION]) + 1
                })
            },
            |bytes, curve| {
                bytes[ACCELERATES] = u8::from(curve > 0);
                if curve > 0 {
                    bytes[ACCELERATION] = u8::try_from(curve - 1).ok()?;
                }
                Some(())
            },
        ),
    ];
    fields.extend((0..5).map(|point| {
        let at = 4 * point + 2;
        Field::new(
            format!("speed-curve-{}", point + 1),
            OptionKind::Range {
                min: 10,
                max: 600,
                step: 5,
            },
            CURVE,
            move |bytes| Some(word(bytes, at)).filter(|percent| (10..=600).contains(percent)),
            move |bytes, percent| put_word(bytes, at, percent),
        )
    }));
    fields
}

fn buttons() -> Buttons {
    let order = [role::LEFT, role::RIGHT, role::MIDDLE, role::BACK, role::FORWARD];
    Buttons {
        list: order
            .into_iter()
            .enumerate()
            .map(|(index, role)| Button {
                role,
                place: KEYS,
                len: KEYS_LEN,
                at: 3 * index,
                own: Remap::Mouse(role),
            })
            .collect(),
        decode,
        encode,
    }
}

fn decode(bytes: &[u8]) -> Option<Remap> {
    let &[kind, low, high, ..] = bytes else { return None };
    Some(match (kind, low, high) {
        (0, 0, 0) => Remap::Nothing,
        (0x10, bit, 0) if bit.is_power_of_two() && bit <= 0x10 => Remap::Mouse(bit.trailing_zeros() as u8 + 1),
        // As a new mouse writes them, in another order.
        (1, number @ 1..=5, _) => Remap::Mouse([1, 3, 2, 4, 5][usize::from(number) - 1]),
        (0x20 | 7, modifiers, usage) => Remap::Key { usage, modifiers },
        (0x13 | 4, 1, _) => Remap::Special(Special::DpiUp),
        (0x13 | 4, 2, _) => Remap::Special(Special::DpiDown),
        (0x13 | 4, 3, _) => Remap::Special(Special::DpiCycle),
        (0x30, usage, 0) => Remap::Media(usage.into()),
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    Some(match job {
        Remap::Nothing => vec![0, 0, 0],
        Remap::Mouse(button @ 1..=5) => vec![0x10, 1 << (button - 1), 0],
        Remap::Key { usage, modifiers } => vec![0x20, modifiers, usage],
        Remap::Special(Special::DpiUp) => vec![0x13, 1, 0],
        Remap::Special(Special::DpiDown) => vec![0x13, 2, 0],
        Remap::Special(Special::DpiCycle) => vec![0x13, 3, 0],
        // The ones its application knows.
        Remap::Media(usage @ (0xB5 | 0xB6 | 0xB7 | 0xCD | 0xE2 | 0xE9 | 0xEA)) => vec![0x30, usage as u8, 0],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        memory: Vec<u8>,
        keys: Vec<u8>,
        /// An older firmware refuses the curves.
        is_old: bool,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (REPORT_LEN, REPORT));
        let len = usize::from(report[4]);
        let at = usize::from(u16::from_le_bytes([report[5], report[6]]));
        let mut answer = report.to_vec();
        match report[3] {
            READ if mouse.is_old && at >= 640 => answer[7] = 1,
            READ => answer[DATA..DATA + len].copy_from_slice(&mouse.memory[at..at + len]),
            WRITE => mouse.memory[at..at + len].copy_from_slice(&report[DATA..DATA + len]),
            READ_KEYS => answer[DATA..DATA + len].copy_from_slice(&mouse.keys[at..at + len]),
            WRITE_KEYS => mouse.keys[at..at + len].copy_from_slice(&report[DATA..DATA + len]),
            other => panic!("{other:02X} is never sent"),
        }
        Some(answer)
    }

    fn new_mouse(is_old: bool) -> Mouse {
        let mut memory = vec![0; 700];
        memory[77..86].copy_from_slice(&[1, 0, 0x20, 3, 0x90, 1, 0xFF, 0xFF, 0]);
        memory[104..107].copy_from_slice(&[3, 0x2C, 1]);
        memory[115] = 30;
        for point in 0..5u16 {
            let at = 670 + 4 * usize::from(point);
            memory[at..at + 2].copy_from_slice(&(70 * point).to_le_bytes());
            memory[at + 2] = 100;
        }
        let mut keys = vec![0; KEYS_LEN];
        for (index, bit) in [1, 2, 4, 8, 16].into_iter().enumerate() {
            keys[3 * index..3 * index + 2].copy_from_slice(&[0x10, bit]);
        }
        Mouse { memory, keys, is_old }
    }

    #[test]
    fn a_mouse_is_read_and_changed() {
        let fake = Answering::new(new_mouse(false), answer);
        let mut mouse = connect(Wallhack::new(fake.clone())).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi", 800),
            ("report-rate", 1000),
            ("auto-sleep", 300),
            ("rotation", 0),
            ("dynamic-sensitivity", 0),
            ("speed-curve-5", 100),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        for (id, value) in [
            ("dpi", 1600),
            ("report-rate", 8000),
            ("auto-sleep", 0),
            ("rotation", -5),
            ("dynamic-sensitivity", 4),
            ("speed-curve-5", 250),
        ] {
            mouse.set_option(id, value.into()).unwrap();
        }
        let copy = Remap::Key { usage: 6, modifiers: 1 };
        mouse.remap(role::BACK, Some(copy)).unwrap();
        {
            let state = fake.state();
            assert_eq!(state.memory[77..86], [1, 0, 0x40, 6, 0x90, 1, 0xFF, 0xFF, 0]);
            assert_eq!((state.memory[104], state.memory[114], state.memory[115]), (17, 1, 25));
            assert_eq!(state.memory[117..119], [1, 3]);
            assert_eq!(state.memory[686..690], [24, 1, 250, 0]);
            assert_eq!(state.keys[9..12], [0x20, 1, 6]);
        }
        mouse.put_back(&image).unwrap();
        assert_eq!(fake.state().memory, new_mouse(false).memory);
        assert_eq!(fake.state().keys, new_mouse(false).keys);
    }

    #[test]
    fn an_older_firmware_has_no_curve() {
        let mut mouse = connect(Wallhack::new(Answering::new(new_mouse(true), answer))).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        assert_eq!(number_of(&options, "speed-curve-1"), None);
        assert_eq!(number_of(&options, "report-rate"), Some(1000));
    }
}
