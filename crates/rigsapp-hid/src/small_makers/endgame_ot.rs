//! Endgame Gear's first mice by cable: XM1r, OP1 and OP1 RGB. They keep a block of 118 bytes for
//! the profile in use, told and taken in six parts.
//!
//! Requests and answers are the feature report 0: the command, a number that stays 0, then its
//! arguments. An answer comes after an acknowledgement, or alone.

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, role};
use super::field::{Field, flag};
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, Layout, Link, SmallMouse, silence, unknown_place};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

const ENDGAME: u16 = 0x3367;
pub const USAGE: (u16, u16) = (0xFFA1, 0x00A5);
const MODELS: [(u16, &str, i32); 3] = [
    (0x1903, "XM1r", 19_000),
    (0x1905, "OP1 RGB", 26_000),
    (0x1906, "OP1", 26_000),
];

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == ENDGAME && MODELS.iter().any(|model| model.0 == product)
}

const REPORT_LEN: usize = 64;
/// Where the arguments start.
const ARGS: usize = 3;

const START: u8 = 19;
const ACKNOWLEDGED: u8 = 20;
const DONE: u8 = 21;
const LOAD: u8 = 51;
const STORE: u8 = 52;
/// What its own program says before anything else, the same for every mouse.
const GREETING: &[u8; 32] = b"GEGJGYIKDCGBE9DWDKB27EAA7K9Z5J1P";

const WHOLE: (u32, usize) = (0, 118);
/// The start of the block goes with every part.
const HEADER: usize = 4;
/// `(number, where it starts in the block, length)`, in the order they are stored: the first part
/// of the block closes.
const PARTS: [(u8, usize, usize); 6] = [
    (1, 50, 21),
    (2, 71, 32),
    (3, 103, 8),
    (4, 111, 1),
    (6, 112, 6),
    (0, 0, 50),
];

const STEPS: usize = 4;
const DPI_X: usize = 4;
const FLAGS: usize = 12;
const ACTIVE: usize = 16;
const RATE: usize = 17;
const LIFT: usize = 23;
const COLOURS: usize = 27;
const BUTTONS: usize = 39;
const DPI_Y: usize = 103;

/// Bits of the flags.
const ANGLE_SNAPPING: u8 = 1 << 3;
const SMOOTH: u8 = 1 << 5;
const RIPPLE: u8 = 1 << 6;
/// Of the second byte: the quicker motion sync, and the filter of the clicks of a mouse put down.
const RESPONSIVE: u8 = 1 << 6;
const SLAM: u8 = 1 << 7;

const TRIES: usize = 10;

pub struct EndgameOt<T: Transport> {
    transport: T,
    pause: Duration,
}

impl<T: Transport> EndgameOt<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            pause: Duration::from_millis(2),
        }
    }

    /// The answer, or the acknowledgement of what has none.
    fn exchange(&mut self, command: u8, args: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = vec![0; REPORT_LEN];
        report[1] = command;
        report[ARGS..ARGS + args.len()].copy_from_slice(args);
        self.transport.send_feature(&report)?;
        for _ in 0..TRIES {
            sleep(self.pause);
            let answer = self.transport.read_feature(0)?;
            let Some(&kind) = answer.get(1) else { continue };
            let is_it = if command == LOAD {
                ![0, ACKNOWLEDGED, DONE].contains(&kind)
            } else {
                [ACKNOWLEDGED, DONE].contains(&kind)
            };
            if is_it {
                return Ok(answer);
            }
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for EndgameOt<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != WHOLE {
            return Err(unknown_place());
        }
        let mut block = vec![0; WHOLE.1];
        for (part, first, len) in PARTS {
            let answer = self.exchange(LOAD, &[part, 0])?;
            let skipped = if part == 0 { 0 } else { HEADER };
            let bytes = answer
                .get(ARGS + skipped..ARGS + skipped + len)
                .ok_or(Error::Malformed("a part of the profile is too short"))?;
            block[first..first + len].copy_from_slice(bytes);
        }
        Ok(block)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) != WHOLE {
            return Err(unknown_place());
        }
        for (part, first, len) in PARTS {
            let mut args = Vec::new();
            if part != 0 {
                args.extend(&bytes[..HEADER]);
                args[0] = part;
            }
            args.extend(&bytes[first..first + len]);
            self.exchange(STORE, &args)?;
        }
        Ok(())
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: EndgameOt<T>, product: u16) -> Result<SmallMouse, Error> {
    let &(_, name, max_dpi) = MODELS
        .iter()
        .find(|model| model.0 == product)
        .ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    // Some do not answer to it, and tell their settings all the same.
    let _ = link.exchange(START, GREETING);
    let layout = Layout {
        maker: "Endgame Gear",
        name: name.to_owned(),
        fields: fields(max_dpi),
        buttons: Some(buttons()),
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(max_dpi: i32) -> Vec<Field> {
    let mut fields = vec![Field::codes(
        DPI_ACTIVE,
        WHOLE,
        ACTIVE,
        &[(0, 1), (1, 2), (2, 3), (3, 4)],
    )];
    fields.extend((0..STEPS).map(|step| {
        let (x, y) = (DPI_X + 2 * step, DPI_Y + 2 * step);
        Field::new(
            format!("{DPI_STEP}{}", step + 1),
            OptionKind::Range {
                min: 50,
                max: max_dpi,
                step: 50,
            },
            WHOLE,
            move |bytes| Some(u16::from_le_bytes([bytes[x], bytes[x + 1]]).into()).filter(|dpi| *dpi > 0),
            move |bytes, dpi| {
                // Above 10 000 only the hundreds.
                let dpi = if dpi > 10_000 { dpi / 100 * 100 } else { dpi };
                let dpi = u16::try_from(dpi).ok()?.to_le_bytes();
                if bytes[x..x + 2] == bytes[y..y + 2] {
                    bytes[y..y + 2].copy_from_slice(&dpi);
                }
                bytes[x..x + 2].copy_from_slice(&dpi);
                Some(())
            },
        )
    }));
    fields.extend((0..STEPS).map(|step| {
        let at = COLOURS + step;
        Field::colour_as(format!("{DPI_COLOUR}{}", step + 1), WHOLE, [at, at + 4, at + 8])
    }));
    fields.extend([
        Field::codes("report-rate", WHOLE, RATE, &[(3, 125), (2, 250), (1, 500), (0, 1000)]),
        Field::codes("lift-off", WHOLE, LIFT, &[(1, 1), (2, 2)]),
        flag("angle-snapping", WHOLE, FLAGS, ANGLE_SNAPPING),
        flag("ripple-control", WHOLE, FLAGS, RIPPLE),
        flag("slam-clicks", WHOLE, FLAGS + 1, SLAM),
        Field::new(
            "motion-sync",
            OptionKind::Switch,
            WHOLE,
            |bytes| Some((bytes[FLAGS] & SMOOTH != 0 || bytes[FLAGS + 1] & RESPONSIVE != 0).into()),
            |bytes, on| {
                bytes[FLAGS] &= !SMOOTH;
                bytes[FLAGS + 1] &= !RESPONSIVE;
                if on == 1 {
                    bytes[FLAGS + 1] |= RESPONSIVE;
                }
                Some(())
            },
        ),
    ]);
    fields
}

/// `(code, job)`.
const JOBS: [(u8, Remap); 8] = [
    (0, Remap::Mouse(role::LEFT)),
    (1, Remap::Mouse(role::RIGHT)),
    (2, Remap::Mouse(role::MIDDLE)),
    (3, Remap::Mouse(role::BACK)),
    (4, Remap::Mouse(role::FORWARD)),
    (9, Remap::Special(Special::DpiCycle)),
    (10, Remap::Special(Special::DpiUp)),
    (11, Remap::Special(Special::DpiDown)),
];

fn buttons() -> Buttons {
    let order = [role::LEFT, role::RIGHT, role::MIDDLE, role::FORWARD, role::BACK];
    let button = |(at, role)| Button {
        role,
        place: WHOLE.0,
        len: WHOLE.1,
        at: BUTTONS + at,
        own: Remap::Mouse(role),
    };
    Buttons {
        list: (0..).zip(order).map(button).collect(),
        decode: |bytes| {
            let code = bytes.first()?;
            JOBS.iter().find(|(known, _)| known == code).map(|(_, job)| *job)
        },
        encode: |job| {
            JOBS.iter()
                .find(|(_, known)| *known == job)
                .map(|(code, _)| vec![*code])
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    fn answer(block: &mut [u8], report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0], report[2]), (REPORT_LEN, 0, 0));
        let mut answer = vec![0; REPORT_LEN];
        let part = PARTS.iter().find(|part| part.0 == report[3]);
        match report[1] {
            START => answer[1] = ACKNOWLEDGED,
            LOAD => {
                let &(number, first, len) = part.unwrap();
                answer[1] = LOAD;
                answer[3] = number;
                let skipped = if number == 0 { 0 } else { HEADER };
                answer[3 + skipped..][..len].copy_from_slice(&block[first..first + len]);
            }
            STORE => {
                let &(number, first, len) = part.unwrap();
                let skipped = if number == 0 { 0 } else { HEADER };
                block[first..first + len].copy_from_slice(&report[3 + skipped..][..len]);
                answer[1] = DONE;
            }
            other => panic!("{other} is never sent"),
        }
        Some(answer)
    }

    fn new_mouse() -> Vec<u8> {
        let mut block = vec![0; WHOLE.1];
        for step in 0..STEPS {
            let dpi = (400u16 << step).to_le_bytes();
            block[DPI_X + 2 * step..][..2].copy_from_slice(&dpi);
            block[DPI_Y + 2 * step..][..2].copy_from_slice(&dpi);
        }
        block[3] = 5;
        block[FLAGS] = SMOOTH;
        block[LIFT] = 1;
        block[BUTTONS..BUTTONS + 5].copy_from_slice(&[0, 1, 2, 4, 3]);
        block
    }

    #[test]
    fn a_mouse_is_read_and_changed() {
        let fake = Answering::new(new_mouse(), |block, report| answer(block, report));
        let mut link = EndgameOt::new(fake.clone());
        link.pause = Duration::ZERO;
        let mut mouse = connect(link, 0x1906).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        let value = |id: &str| super::super::number_of(&options, id);
        assert_eq!((value("dpi-step-2"), value("dpi-active")), (Some(800), Some(1)));
        assert_eq!((value("report-rate"), value("motion-sync")), (Some(1000), Some(1)));

        mouse.set_option("dpi-step-2", 12_050.into()).unwrap();
        mouse.set_option("slam-clicks", 1.into()).unwrap();
        mouse.set_option("motion-sync", 0.into()).unwrap();
        mouse
            .remap(role::BACK, Some(Remap::Special(Special::DpiCycle)))
            .unwrap();
        let mut wanted = new_mouse();
        wanted[DPI_X + 2..][..2].copy_from_slice(&12_000u16.to_le_bytes());
        wanted[DPI_Y + 2..][..2].copy_from_slice(&12_000u16.to_le_bytes());
        wanted[FLAGS] = 0;
        wanted[FLAGS + 1] = SLAM;
        wanted[BUTTONS + 4] = 9;
        assert_eq!(*fake.state(), wanted, "and nothing else");
        mouse.put_back(&image).unwrap();
        assert_eq!(*fake.state(), new_mouse());
    }
}
