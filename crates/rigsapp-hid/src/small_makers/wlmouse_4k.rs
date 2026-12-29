//! WLMouse's Beast X 4K, which speaks as none of its sisters: 63 bytes in the report 4, with a
//! sum in front. What it keeps is written between an opening and a closing.

use std::time::{Duration, Instant};

use super::compx_pages::WLMOUSE;
use super::field::{Field, Steps};
use super::{DPI_ACTIVE, DPI_COLOUR, Layout, Link, SmallMouse, silence, unknown_place};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const REPORT: u8 = 4;
const REPORT_LEN: usize = 64;
/// The sum is on what comes before this, itself excepted.
const SUMMED: std::ops::Range<usize> = 3..32;
/// Where the data starts in the report, and how much of it goes at once.
const DATA: usize = 8;
const CHUNK: usize = 24;
const TIMEOUT: Duration = Duration::from_secs(1);

const OPEN: u8 = 1;
const CLOSE: u8 = 2;
const READ: u8 = 5;
const WRITE: u8 = 6;
const REFUSED: u8 = 0xFE;

/// The settings of the profile in use.
const SETTINGS: (u32, usize) = (1, 0x75);
const MOST_PROFILES: u8 = 8;
const COUNT: usize = 0x09;
const HIGH_SPEED: usize = 0x0A;
const RATE: usize = 0x0B;
const ACTIVE: usize = 0x0C;
const LIFT: usize = 0x0D;
/// A step: in use, two axes apart, X, Y, its colour.
const STEPS: usize = 0x0E;
const STEP_LEN: usize = 9;
const MOST_STEPS: usize = 8;
const SLEEP: usize = 0x56;
const DEBOUNCE: usize = 0x5A;
const SLAM: usize = 0x5B;
const MOTION_SYNC: usize = 0x5C;

pub fn is_known(vendor: u16, product: u16) -> bool {
    (vendor, product) == (WLMOUSE, 0xA887)
}

/// The CRC-16 of Modbus.
fn sum(bytes: &[u8]) -> [u8; 2] {
    let mut sum = 0xFFFFu16;
    for byte in bytes {
        sum ^= u16::from(*byte);
        for _ in 0..8 {
            sum = if sum & 1 == 1 { sum >> 1 ^ 0xA001 } else { sum >> 1 };
        }
    }
    sum.to_le_bytes()
}

pub struct BeastX4k<T: Transport> {
    transport: T,
}

impl<T: Transport> BeastX4k<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    fn ask(&mut self, command: u8, address: u16, data: &[u8], len: usize) -> Result<Vec<u8>, Error> {
        let mut report = [0; REPORT_LEN];
        report[0] = REPORT;
        report[3] = command;
        report[4] = len as u8;
        report[5..7].copy_from_slice(&address.to_le_bytes());
        report[DATA..DATA + data.len()].copy_from_slice(data);
        let seal = sum(&report[SUMMED]);
        report[1..3].copy_from_slice(&seal);
        self.transport.write(&report)?;
        let end = Instant::now() + TIMEOUT;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some(answer) = self.transport.read(left)? else {
                break;
            };
            if answer.len() < DATA + CHUNK
                || answer[0] != REPORT
                || answer[3] != command
                || answer[5..7] != report[5..7]
            {
                continue;
            }
            if answer[7] >= REFUSED {
                return Err(Error::Refused("the mouse refused".to_owned()));
            }
            return Ok(answer[DATA..DATA + len].to_vec());
        }
        Err(silence())
    }

    /// Where the settings of the profile in use start.
    fn start(&mut self) -> Result<u16, Error> {
        let profile = self.ask(READ, 0, &[], 1)?[0];
        if profile >= MOST_PROFILES {
            return Err(Error::Malformed("an unknown profile"));
        }
        Ok(u16::from(profile) << 7)
    }
}

impl<T: Transport + Send> Link for BeastX4k<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != SETTINGS {
            return Err(unknown_place());
        }
        let start = self.start()?;
        let mut settings = Vec::with_capacity(len);
        while settings.len() < len {
            let now = CHUNK.min(len - settings.len());
            settings.extend(self.ask(READ, start + settings.len() as u16, &[], now)?);
        }
        Ok(settings)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let before = self.read(place, bytes.len())?;
        let start = self.start()?;
        self.ask(OPEN, 0, &[], 0)?;
        let mut written = Ok(());
        for (index, (new, old)) in bytes.chunks(CHUNK).zip(before.chunks(CHUNK)).enumerate() {
            if written.is_ok() && new != old {
                let address = start + (index * CHUNK) as u16;
                written = self.ask(WRITE, address, new, new.len()).map(|_| ());
            }
        }
        // Whatever happened, it is not left open.
        let closed = self.ask(CLOSE, 0, &[], 0).map(|_| ());
        written.and(closed)
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: BeastX4k<T>) -> Result<SmallMouse, Error> {
    link.start()?;
    let layout = Layout {
        maker: "WLMouse",
        name: "Beast X 4K".to_owned(),
        fields: fields(),
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields() -> Vec<Field> {
    let numbers: Vec<(u8, i32)> = (0..MOST_STEPS as u8).map(|step| (step, i32::from(step) + 1)).collect();
    let mut fields = Steps {
        whole: SETTINGS,
        count: COUNT,
        first: STEPS,
        stride: STEP_LEN,
        x: 2,
        has_y: true,
        is_big_endian: false,
        most: MOST_STEPS,
        range: (50, 26_000, 50),
    }
    .fields();
    fields.push(Field::codes(DPI_ACTIVE, SETTINGS, ACTIVE, &numbers));
    fields.extend((0..MOST_STEPS).map(|step| {
        let at = STEPS + STEP_LEN * step + 6;
        Field::colour(format!("{DPI_COLOUR}{}", step + 1), SETTINGS, at, |_| ())
    }));
    fields.extend([
        Field::codes(
            "report-rate",
            SETTINGS,
            RATE,
            &[(0, 125), (1, 250), (2, 500), (3, 1000), (4, 2000), (5, 4000)],
        )
        .sealed(|bytes| {
            // The sensor's high speed stops at 1000 Hz.
            if bytes[RATE] > 3 {
                bytes[HIGH_SPEED] = 0;
            }
        }),
        Field::codes("lift-off", SETTINGS, LIFT, &[(0, 1), (1, 2)]),
        Field::switch("hyper-mode", SETTINGS, HIGH_SPEED).only_if(|bytes| bytes[RATE] <= 3),
        Field::switch("motion-sync", SETTINGS, MOTION_SYNC),
        Field::switch("slam-clicks", SETTINGS, SLAM),
        Field::range("debounce", SETTINGS, DEBOUNCE, (0, 12, 1), 1),
        Field::new(
            "auto-sleep",
            OptionKind::Choice(vec![30, 60, 300]),
            SETTINGS,
            |bytes| Some(u16::from_le_bytes([bytes[SLEEP], bytes[SLEEP + 1]]).into()),
            |bytes, seconds| {
                bytes[SLEEP..SLEEP + 2].copy_from_slice(&u16::try_from(seconds).ok()?.to_le_bytes());
                Some(())
            },
        ),
    ]);
    fields
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        memory: Vec<u8>,
        is_open: bool,
        writes: usize,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (REPORT_LEN, REPORT));
        assert_eq!(report[1..3], sum(&report[SUMMED]));
        let at = usize::from(u16::from_le_bytes([report[5], report[6]]));
        let len = usize::from(report[4]);
        let mut answer = report.to_vec();
        match report[3] {
            OPEN => mouse.is_open = true,
            CLOSE => mouse.is_open = false,
            READ => answer[DATA..DATA + len].copy_from_slice(&mouse.memory[at..at + len]),
            WRITE => {
                assert!(mouse.is_open);
                mouse.writes += 1;
                mouse.memory[at..at + len].copy_from_slice(&report[DATA..DATA + len]);
            }
            other => panic!("{other} is never sent"),
        }
        Some(answer)
    }

    #[test]
    fn the_sum_is_the_one_of_modbus() {
        assert_eq!(sum(b"123456789"), 0x4B37u16.to_le_bytes());
    }

    #[test]
    fn only_what_changes_is_written_to_the_profile_in_use() {
        let mut memory = vec![0; 1024];
        memory[0] = 2;
        let settings = &mut memory[0x100..];
        settings[COUNT] = 1;
        settings[HIGH_SPEED] = 1;
        settings[RATE] = 3;
        settings[STEPS..STEPS + STEP_LEN].copy_from_slice(&[1, 0, 0x20, 3, 0x20, 3, 255, 0, 0]);
        settings[SLEEP] = 60;
        let fake = Answering::new(
            Mouse {
                memory,
                is_open: false,
                writes: 0,
            },
            answer,
        );
        let mut mouse = connect(BeastX4k::new(fake.clone())).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-step-1", 800),
            ("report-rate", 1000),
            ("hyper-mode", 1),
            ("auto-sleep", 60),
            ("lift-off", 1),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("report-rate", 4000.into()).unwrap();
        let state = fake.state();
        assert_eq!((state.writes, state.is_open), (1, false));
        assert_eq!(state.memory[0x100 + HIGH_SPEED..][..2], [0, 5]);
    }
}
