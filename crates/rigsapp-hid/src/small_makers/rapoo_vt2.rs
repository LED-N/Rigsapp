//! Rapoo's VT2: a question by an output report, its answer in a feature report. The settings are
//! at an address, 0x400 further for each profile.

use std::thread::sleep;
use std::time::Duration;

use super::field::{Field, Steps, degrees};
use super::{DPI_ACTIVE, Layout, Link, SmallMouse, silence};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const RAPOO: u16 = 0x24AE;
pub const USAGE: (u16, u16) = (0xFF00, 2);
const CABLE: u16 = 0x4622;
const RECEIVER: u16 = 0x1422;

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == RAPOO && matches!(product, CABLE | RECEIVER)
}

const ASKS: u8 = 6;
const ANSWERS: u8 = 8;
pub const REPORTS: &[u8] = &[ASKS, ANSWERS];
const READ: u8 = 0xA4;
const WRITE: u8 = 0xA5;

/// The profile in use, for them all.
const PROFILE: u32 = 0x10C;
const PROFILES: u8 = 8;
const PROFILE_LEN: u32 = 0x400;

const RATE: u32 = 0x880;
const MOTION_SYNC: u32 = 0x885;
/// Seven values, how many are in use less one, then the one in use two bytes further.
const DPI_X: u32 = 0x888;
const DPI_Y: u32 = 0x8C8;
/// Debounce, its release, minutes before sleep, switches, angle.
const TIMING: u32 = 0x8C0;

const MOST_STEPS: usize = 7;
/// The steps as [`Steps`] wants them: how many, the one in use, then X and Y for each.
const STEPS_LEN: usize = 2 + 4 * MOST_STEPS;

pub struct RapooVt2<T: Transport> {
    transport: T,
    link: u8,
    /// Where the profile in use starts.
    base: u32,
    pause: Duration,
}

impl<T: Transport> RapooVt2<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            link: if product == CABLE { 0xFF } else { 0xA5 },
            base: 0,
            pause: Duration::from_millis(if product == CABLE { 2 } else { 10 }),
        }
    }

    fn exchange(&mut self, command: u8, address: u32, len: usize, given: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = vec![ASKS, self.link, command, len as u8];
        report.extend(address.to_le_bytes());
        report.extend(given);
        self.transport.write(&report)?;
        let len = if command == READ { len } else { 0 };
        for attempt in 0..5 {
            sleep(if attempt == 0 { self.pause } else { self.pause * 10 });
            let Ok(answer) = self.transport.read_feature(ANSWERS) else {
                continue;
            };
            if answer.len() >= 5 + len && answer[..2] == [ANSWERS, 1] {
                return Ok(answer[5..5 + len].to_vec());
            }
        }
        Err(silence())
    }

    fn get(&mut self, address: u32, len: usize) -> Result<Vec<u8>, Error> {
        self.exchange(READ, address, len, &[])
    }

    /// Writes only the values, of `unit` bytes, that differ.
    fn put(&mut self, address: u32, bytes: &[u8], unit: usize) -> Result<(), Error> {
        let now = self.get(address, bytes.len())?;
        for (index, (wanted, now)) in bytes.chunks(unit).zip(now.chunks(unit)).enumerate() {
            if wanted != now {
                let at = address + (index * unit) as u32;
                self.exchange(WRITE, at, wanted.len(), wanted)?;
            }
        }
        Ok(())
    }
}

impl<T: Transport + Send> Link for RapooVt2<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if place != DPI_X {
            return self.get(self.base + place, len);
        }
        let x = self.get(self.base + DPI_X, 17)?;
        let y = self.get(self.base + DPI_Y, 2 * MOST_STEPS)?;
        let mut steps = vec![x[14].saturating_add(1), x[16]];
        for (x, y) in x.chunks(2).zip(y.chunks(2)) {
            steps.extend(x);
            steps.extend(y);
        }
        steps.truncate(STEPS_LEN);
        Ok(steps)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let base = self.base;
        match place {
            RATE | MOTION_SYNC | TIMING => self.put(base + place, bytes, 1),
            DPI_X => {
                let count = bytes[0].checked_sub(1).filter(|last| usize::from(*last) < MOST_STEPS);
                let count = count.ok_or_else(|| Error::Refused("this number of steps is not possible".to_owned()))?;
                let axis = |at: usize| -> Vec<u8> {
                    let steps = bytes[2..].chunks(4);
                    steps.flat_map(|step| step[at..at + 2].to_vec()).collect()
                };
                self.put(base + DPI_X, &axis(0), 2)?;
                self.put(base + DPI_Y, &axis(2), 2)?;
                // The one in use is always one of them.
                if count >= self.get(base + DPI_X + 14, 1)?[0] {
                    self.put(base + DPI_X + 14, &[count], 1)?;
                    self.put(base + DPI_X + 16, &bytes[1..2], 1)
                } else {
                    self.put(base + DPI_X + 16, &bytes[1..2], 1)?;
                    self.put(base + DPI_X + 14, &[count], 1)
                }
            }
            _ => Err(Error::Refused("this place is never written on this mouse".to_owned())),
        }
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: RapooVt2<T>) -> Result<SmallMouse, Error> {
    let profile = link.get(PROFILE, 1)?[0];
    if profile >= PROFILES {
        return Err(Error::Malformed("the mouse's profile makes no sense"));
    }
    link.base = u32::from(profile) * PROFILE_LEN;
    let layout = Layout {
        maker: "Rapoo",
        name: "VT2".to_owned(),
        fields: fields(),
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields() -> Vec<Field> {
    let whole = (DPI_X, STEPS_LEN);
    let mut fields = Steps {
        whole,
        count: 0,
        first: 2,
        stride: 4,
        x: 0,
        has_y: true,
        is_big_endian: false,
        most: MOST_STEPS,
        range: (50, 26_000, 50),
    }
    .fields();
    let numbers: Vec<(u8, i32)> = (0..MOST_STEPS as u8)
        .map(|index| (index, i32::from(index) + 1))
        .collect();
    fields.push(Field::codes(DPI_ACTIVE, whole, 1, &numbers));
    let rates = [
        (8, 125),
        (4, 250),
        (2, 500),
        (1, 1000),
        (0x84, 2000),
        (0x82, 4000),
        (0x81, 8000),
    ];
    fields.push(Field::codes("report-rate", (RATE, 1), 0, &rates));
    fields.push(Field::switch("motion-sync", (MOTION_SYNC, 1), 0));
    let timing = (TIMING, 5);
    fields.push(Field::range("debounce", timing, 0, (0, 16, 1), 1));
    fields.push(Field::range("auto-sleep", timing, 2, (120, 7200, 60), 60));
    // A bit set switches them off.
    for (id, bit) in [("angle-snapping", 1), ("ripple-control", 2)] {
        fields.push(Field::new(
            id,
            OptionKind::Switch,
            timing,
            move |bytes| Some(i32::from(bytes[3] & bit == 0)),
            move |bytes, on| {
                bytes[3] = if on == 0 { bytes[3] | bit } else { bytes[3] & !bit };
                Some(())
            },
        ));
    }
    fields.push(degrees(timing, 4, 30));
    fields
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    #[allow(clippy::ptr_arg)] // `Answering` takes it as a pointer to exactly this signature
    fn answer(memory: &mut Vec<u8>, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(report[..2], [ASKS, 0xA5]);
        let at = u32::from_le_bytes(report[4..8].try_into().unwrap()) as usize;
        let len = usize::from(report[3]);
        let mut reply = vec![ANSWERS, 1, 0, 0, 0];
        if report[2] == WRITE {
            memory[at..at + len].copy_from_slice(&report[8..8 + len]);
        } else {
            reply.extend(&memory[at..at + len]);
        }
        reply.resize(32, 0);
        // The fake gives each answer again until the next question.
        Some(reply)
    }

    /// Answers one question, then the next: written as output reports, read as feature ones.
    struct Latest(Answering<Vec<u8>>);

    impl Transport for Latest {
        fn can_write(&self, _report_id: u8) -> bool {
            true
        }
        fn write(&mut self, report: &[u8]) -> Result<(), crate::transport::TransportError> {
            self.0.send_feature(report)
        }
        fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, crate::transport::TransportError> {
            self.0.read(timeout)
        }
        fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, crate::transport::TransportError> {
            self.0.read_feature(report_id)
        }
    }

    #[test]
    fn a_vt2_is_read_and_changed_in_its_profile() {
        let mut memory = vec![0; 0x2000];
        memory[PROFILE as usize] = 1;
        let base = 0x400;
        memory[base + 0x880] = 1;
        for step in 0..7 {
            let dpi = (400 * (step as u16 + 1)).to_le_bytes();
            memory[base + 0x888 + 2 * step..][..2].copy_from_slice(&dpi);
            memory[base + 0x8C8 + 2 * step..][..2].copy_from_slice(&dpi);
        }
        memory[base + 0x888 + 14] = 3;
        memory[base + 0x888 + 16] = 2;
        memory[base + 0x8C0..][..5].copy_from_slice(&[4, 4, 10, 1, 0xFB]);
        let fake = Answering::new(memory.clone(), answer);
        let mut link = RapooVt2::new(Latest(fake.clone()), RECEIVER);
        link.pause = Duration::ZERO;
        let mut mouse = connect(link).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", 4),
            (DPI_ACTIVE, 3),
            ("dpi-step-3", 1200),
            ("report-rate", 1000),
            ("debounce", 4),
            ("auto-sleep", 600),
            ("angle-snapping", 0),
            ("ripple-control", 1),
            ("rotation", -5),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi-step-3", 1600.into()).unwrap();
        mouse.set_option("dpi-steps", 2.into()).unwrap();
        mouse.set_option("ripple-control", 0.into()).unwrap();
        mouse.set_option("report-rate", 8000.into()).unwrap();
        let state = fake.state();
        let mut wanted = memory;
        wanted[base + 0x88C..][..2].copy_from_slice(&[0x40, 6]);
        wanted[base + 0x8CC..][..2].copy_from_slice(&[0x40, 6]);
        wanted[base + 0x888 + 14] = 1;
        wanted[base + 0x888 + 16] = 0;
        wanted[base + 0x8C3] = 3;
        wanted[base + 0x880] = 0x81;
        assert!(*state == wanted);
    }
}
