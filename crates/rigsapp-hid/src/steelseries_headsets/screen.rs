//! The small screen of the station that comes with some Arctis: 128 × 64 points, on or off.
//!
//! A picture goes in two feature reports, one per half: the place and size of the half, then its
//! columns, the top point of each byte in bit 0. The station forgets it: told to, or replugged, it
//! shows its own again. Nothing is kept there.
//!
//! Written from the documentation of ggoled (facts only), never tried on a real station.

use std::thread;
use std::time::Duration;

use crate::logitech_hidpp20::Error;
use crate::transport::{Transport, TransportError};

pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 64;
/// The stations whose screen is documented.
const PRODUCTS: [u16; 6] = [0x12CB, 0x12CD, 0x12E0, 0x12E5, 0x225D, 0x2244];

const DRAW: u8 = 0x93;
const OWN_AGAIN: u8 = 0x95;
const HALF: usize = 64;
const REPORT: usize = 1024;
/// The station refuses a picture while it is busy: it is sent again, a little later each time.
const TRIES: u64 = 5;

/// Whether the station with this USB number has one that Rigsapp can fill.
pub fn has_screen(product_id: u16) -> bool {
    PRODUCTS.contains(&product_id)
}

pub struct StationScreen<T: Transport> {
    transport: T,
    report_id: u8,
}

impl<T: Transport> StationScreen<T> {
    pub fn new(transport: T, report_id: u8) -> Self {
        Self { transport, report_id }
    }

    /// The transport underneath, for the tests that look at what was sent.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Shows a picture: whether each point (column, row) is lit.
    pub fn show(&mut self, lit: impl Fn(usize, usize) -> bool) -> Result<(), Error> {
        for left in (0..WIDTH).step_by(HALF) {
            let mut report = vec![0; REPORT];
            report[..6].copy_from_slice(&[self.report_id, DRAW, left as u8, 0, HALF as u8, HEIGHT as u8]);
            for x in 0..HALF {
                for y in (0..HEIGHT).filter(|&y| lit(left + x, y)) {
                    report[6 + x * HEIGHT / 8 + y / 8] |= 1 << (y % 8);
                }
            }
            self.draw(&report)?;
        }
        Ok(())
    }

    fn draw(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let mut tried = 1;
        while let Err(error) = self.transport.send_feature(report) {
            if tried == TRIES {
                return Err(error);
            }
            thread::sleep(Duration::from_millis(tried * tried));
            tried += 1;
        }
        Ok(())
    }

    /// The station shows its own screen again.
    pub fn release(&mut self) -> Result<(), Error> {
        self.transport.write(&[self.report_id, OWN_AGAIN])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::SimulatedArctis;

    #[test]
    fn a_picture_goes_in_two_halves_column_by_column() {
        let mut screen = StationScreen::new(SimulatedArctis::nova_pro(), 6);
        screen.show(|x, y| (x, y) == (1, 9) || (x, y) == (127, 63)).unwrap();
        let told = &screen.transport().told;
        assert_eq!(told.len(), 2);
        assert_eq!(told[0][..5], [0x93, 0, 0, 64, 64]);
        assert_eq!(told[1][..5], [0x93, 64, 0, 64, 64]);
        assert_eq!((told[0].len(), told[1].len()), (1023, 1023));
        let lit = |half: &[u8]| -> Vec<(usize, u8)> {
            let bytes = half[5..].iter().copied().enumerate();
            bytes.filter(|(_, byte)| *byte != 0).collect()
        };
        assert_eq!(lit(&told[0]), [(9, 2)]);
        assert_eq!(lit(&told[1]), [(511, 0x80)]);
    }
}
