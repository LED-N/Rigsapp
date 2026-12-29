//! Microsoft's Pro IntelliMouse. The Classic one listens on its media keys' collection only,
//! which Rigsapp never opens.

use std::thread::sleep;
use std::time::Duration;

use super::field::Field;
use super::{DPI, Layout, Link, SmallMouse, silence};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const MICROSOFT: u16 = 0x045E;
const PRO: u16 = 0x082A;
pub const USAGE: (u16, u16) = (0xFF07, 0x0212);

const ASK: u8 = 0x24;
const ANSWER: u8 = 0x27;
pub const REPORTS: &[u8] = &[ASK];
const LEN: usize = 73;

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == MICROSOFT && product == PRO
}

/// A place: what reads it, then what writes it.
const fn property(reads: u8, writes: u8) -> u32 {
    (reads as u32) << 8 | writes as u32
}

const SPEED: u32 = property(0x97, 0x96);
const COLOUR: u32 = property(0xB3, 0xB2);
const RATE: u32 = property(0x84, 0x83);
const LIFT: u32 = property(0xB6, 0xB8);
const KNOWN: [u32; 4] = [SPEED, COLOUR, RATE, LIFT];

pub struct IntelliMouse<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> IntelliMouse<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(50),
        }
    }

    fn send(&mut self, property: u8, len: u8, data: &[u8]) -> Result<(), Error> {
        let mut report = [0; LEN];
        report[..3].copy_from_slice(&[ASK, property, len]);
        report[3..3 + data.len()].copy_from_slice(data);
        Ok(self.transport.send_feature(&report)?)
    }
}

impl<T: Transport + Send> Link for IntelliMouse<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let [.., reads, _] = place.to_be_bytes();
        self.send(reads, 1, &[])?;
        for _ in 0..10 {
            sleep(self.settle);
            let answer = self.transport.read_feature(ANSWER)?;
            let answer = answer.strip_prefix(&[ANSWER]).unwrap_or(&answer);
            if answer.first() == Some(&reads)
                && let Some(data) = answer.get(3..3 + len)
            {
                return Ok(data.to_vec());
            }
        }
        Err(silence())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if !KNOWN.contains(&place) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        let [.., writes] = place.to_be_bytes();
        self.send(writes, bytes.len() as u8, bytes)?;
        sleep(self.settle * 5);
        Ok(())
    }
}

pub fn connect<T: Transport + Send + 'static>(link: IntelliMouse<T>) -> SmallMouse {
    let layout = Layout {
        maker: "Microsoft",
        name: "Pro IntelliMouse".to_owned(),
        fields: vec![
            Field::new(
                DPI,
                OptionKind::Range {
                    min: 200,
                    max: 16_000,
                    step: 50,
                },
                (SPEED, 2),
                |bytes| Some(u16::from_le_bytes([bytes[0], bytes[1]]).into()),
                |bytes, dpi| {
                    bytes.copy_from_slice(&u16::try_from(dpi).ok()?.to_le_bytes());
                    Some(())
                },
            ),
            Field::codes("report-rate", (RATE, 1), 0, &[(2, 125), (1, 500), (0, 1000)]),
            Field::codes("lift-off-mm", (LIFT, 1), 0, &[(0, 20), (1, 30)]),
            Field::colour("tail-light", (COLOUR, 3), 0, |_| ()),
        ],
        ..Layout::default()
    };
    SmallMouse::new(link, layout)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    #[test]
    fn a_pro_intellimouse_is_read_and_changed() {
        let held = BTreeMap::from([
            (0x97, vec![0x40, 6]),
            (0xB3, vec![1, 2, 3]),
            (0x84, vec![0]),
            (0xB6, vec![0]),
        ]);
        let fake = Answering::new(held, |held: &mut BTreeMap<u8, Vec<u8>>, report| {
            assert_eq!((report.len(), report[0]), (LEN, ASK));
            let read = match report[1] {
                0x96 => 0x97,
                0xB2 => 0xB3,
                0x83 => 0x84,
                0xB8 => 0xB6,
                property => {
                    let data = &held[&property];
                    return Some([&[ANSWER, property, 0, data.len() as u8], data.as_slice()].concat());
                }
            };
            held.insert(read, report[3..3 + usize::from(report[2])].to_vec());
            None
        });
        let mut link = IntelliMouse::new(fake.clone());
        link.settle = Duration::ZERO;
        let mut mouse = connect(link);
        let image = mouse.read_image().unwrap();
        assert_eq!(number_of(&mouse.options(&image), "dpi"), Some(1600));
        mouse.set_option("dpi", 850.into()).unwrap();
        mouse.set_option("report-rate", 500.into()).unwrap();
        mouse.set_option("lift-off-mm", 30.into()).unwrap();
        let held = fake.state();
        assert_eq!(
            (held[&0x97].clone(), held[&0x84][0], held[&0xB6][0]),
            (vec![0x52, 3], 1, 1)
        );
    }
}
