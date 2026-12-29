//! Zaunkoenig's mice, M2K and M3K: all their settings are in one number of 16 bits.

use super::field::{Field, code_of, kind_of, value_of};
use super::{DPI, Layout, Link, SmallMouse, unknown_place};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const ZAUNKOENIG: u16 = 0x0483;
const M3K: u16 = 0xA462;
const M2K: u16 = 0xA3CF;

const VERSION: u8 = 2;
const CONFIG: u8 = 3;
pub const REPORTS: &[u8] = &[VERSION, CONFIG];

/// What the first firmware with these settings says of itself.
const NEEDED: &str = "parawizard new v0.8";

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == ZAUNKOENIG && matches!(product, M2K | M3K)
}

pub struct Zaunkoenig<T: Transport>(pub T);

impl<T: Transport> Zaunkoenig<T> {
    fn report(&mut self, id: u8) -> Result<Vec<u8>, Error> {
        let report = self.0.read_feature(id)?;
        Ok(report.strip_prefix(&[id]).unwrap_or(&report).to_vec())
    }
}

impl<T: Transport + Send> Link for Zaunkoenig<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != WHOLE {
            return Err(unknown_place());
        }
        let mut report = self.report(CONFIG)?;
        if report.len() < len {
            return Err(Error::Malformed("a short answer"));
        }
        report.truncate(len);
        Ok(report)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) != WHOLE {
            return Err(unknown_place());
        }
        // The last two would reset the mouse: they stay at 0.
        Ok(self.0.send_feature(&[CONFIG, bytes[0], bytes[1], 0, 0])?)
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Zaunkoenig<T>, product: u16) -> Result<SmallMouse, Error> {
    let version = link.report(VERSION)?;
    if !String::from_utf8_lossy(&version).contains(NEEDED) {
        return Err(Error::Refused(
            "its firmware is too old to be set: Zaunkoenig's updater brings version 0.8".to_owned(),
        ));
    }
    let is_m2k = product == M2K;
    let layout = Layout {
        maker: "Zaunkoenig",
        name: if is_m2k { "M2K" } else { "M3K" }.to_owned(),
        fields: fields(is_m2k),
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const WHOLE: (u32, usize) = (0, 2);
const HIGH_SPEED: u16 = 0x2000;

/// `len` bits from `shift`.
fn bits(id: &str, shift: u16, len: u16, codes: &[(u8, i32)]) -> Field {
    let mask = (1 << len) - 1;
    let (codes, back) = (codes.to_vec(), codes.to_vec());
    Field::new(
        id,
        kind_of(&codes),
        WHOLE,
        move |bytes| value_of(&codes, (word(bytes) >> shift & mask) as u8),
        move |bytes, value| {
            let code = u16::from(code_of(&back, value)?);
            let word = word(bytes) & !(mask << shift) | code << shift;
            bytes.copy_from_slice(&word.to_le_bytes());
            Some(())
        },
    )
}

fn word(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn fields(is_m2k: bool) -> Vec<Field> {
    const DPI_BITS: u16 = 0x01FF;
    let (step, max) = if is_m2k { (100, 12_000) } else { (50, 20_000) };
    let heights: &[(u8, i32)] = if is_m2k {
        &[(2, 20), (3, 30)]
    } else {
        &[(0, 10), (1, 20), (2, 30)]
    };
    vec![
        Field::new(
            DPI,
            OptionKind::Range { min: step, max, step },
            WHOLE,
            move |bytes| Some((i32::from(word(bytes) & DPI_BITS) + 1) * step),
            move |bytes, dpi| {
                let word = word(bytes) & !DPI_BITS | u16::try_from(dpi / step - 1).ok()?;
                bytes.copy_from_slice(&word.to_le_bytes());
                Some(())
            },
        ),
        // Otherwise it is 1000 Hz, whatever is kept there.
        bits("report-rate", 11, 2, &[(3, 1000), (2, 2000), (1, 4000), (0, 8000)])
            .only_if(|bytes| word(bytes) & HIGH_SPEED != 0),
        bits("usb-high-speed", 13, 1, &[(0, 0), (1, 1)]),
        bits("lift-off-mm", 9, 2, heights),
        bits("angle-snapping", 14, 1, &[(0, 0), (1, 1)]),
        bits("left-handed", 15, 1, &[(0, 0), (1, 1)]),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use crate::transport::TransportError;

    /// Its version and its settings are read without being asked for.
    struct Mouse(Answering<[u8; 2]>);

    impl Transport for Mouse {
        fn can_write(&self, _: u8) -> bool {
            true
        }
        fn write(&mut self, _: &[u8]) -> Result<(), TransportError> {
            unreachable!()
        }
        fn read(&mut self, _: std::time::Duration) -> Result<Option<Vec<u8>>, TransportError> {
            unreachable!()
        }
        fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
            assert_eq!((report.len(), &report[3..]), (5, &[0, 0][..]));
            self.0.state().copy_from_slice(&report[1..3]);
            Ok(())
        }
        fn read_feature(&mut self, id: u8) -> Result<Vec<u8>, TransportError> {
            Ok(if id == VERSION {
                [&[VERSION], NEEDED.as_bytes(), &[0]].concat()
            } else {
                [&[CONFIG], &self.0.state()[..], &[0, 0]].concat()
            })
        }
    }

    #[test]
    fn one_number_holds_everything() {
        // 800 DPI, 2 mm, 2000 Hz at high speed.
        let word: u16 = 15 | 1 << 9 | 2 << 11 | HIGH_SPEED;
        let fake = Answering::new(word.to_le_bytes(), |_, _| None);
        let mut mouse = connect(Zaunkoenig(Mouse(fake.clone())), M3K).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi", 800),
            ("report-rate", 2000),
            ("lift-off-mm", 20),
            ("left-handed", 0),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi", 1600.into()).unwrap();
        mouse.set_option("report-rate", 8000.into()).unwrap();
        mouse.set_option("angle-snapping", 1.into()).unwrap();
        assert_eq!(u16::from_le_bytes(*fake.state()), 31 | 1 << 9 | HIGH_SPEED | 0x4000);
    }
}
