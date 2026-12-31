//! The lights of MSI's Z370 GAMING PRO CARBON (MS-7B45): a chip of their own, on the
//! motherboard's small bus (SMBus), and not the fans' chip as on the boards of
//! [`crate::super_io::msi_light`]. One colour for all: the board's own lights, the 12 V header
//! (JRGB1) and the 5 V ones (JRAINBOW1, JCORSAIR).
//!
//! The memory's own chips are on the same bus, and a write there could ruin them: [`Bus`] is only
//! ever the lights' chip, at the address [`ADDRESS`]. Nothing is stored: only the registers of
//! [`WRITTEN`] are written, and never 0xF4, with which MSI's program has the chip keep its light.
//! What the chip shows can't be read: given back, it shows MSI's rainbow, as from the factory,
//! and its own light once the PC was turned off.
//!
//! Written from what MSI's program says of this board, and from the documentation of
//! msi-x370-carbon-rgb, tried on a sister board (facts only, nothing copied). Seen working on a
//! real one: it took red, then green.

use std::io;
use std::time::Duration;

/// The chip's address, without the bit that says whether it is read or written.
pub const ADDRESS: u8 = 0x29;

/// MSI's number of the only motherboard.
const BOARD: &str = "(MS-7B45)";

/// Whether this motherboard's lights work this way, from its name as Windows has it.
pub fn is_known(board: &str) -> bool {
    board.ends_with(BOARD)
}

/// The lights' chip on its bus, and nothing else on it.
pub trait Bus {
    fn read(&mut self, register: u8) -> io::Result<u8>;
    fn write(&mut self, register: u8, value: u8) -> io::Result<()>;
    fn pause(&mut self, time: Duration);
}

/// Which lights the next order is for: four registers.
const ZONES: u8 = 0x80;
/// No light: the order is for the chip itself.
const NONE: [u8; 4] = [0; 4];
/// The board's own lights and the 12 V header.
const BOARD_ZONES: [u8; 4] = [0xFF, 0x07, 0x00, 0x00];
const ALL_ZONES: [u8; 4] = [0xFF; 4];
const RED: u8 = 0x88;
const GREEN: u8 = 0x89;
/// Applies the two others too.
const BLUE: u8 = 0x8A;
const RAINBOW: u8 = 0x95;
const RAINBOW_SPEED: u8 = 0xE1;
/// Nothing (0), then lit (2).
const LIT: u8 = 0x9F;
/// The chip's version. Never written.
const VERSION: [u8; 2] = [0xF2, 0xF3];

/// All that is ever written.
const WRITTEN: [u8; 19] = [
    ZONES,
    ZONES + 1,
    ZONES + 2,
    ZONES + 3,
    0x84,
    0x85,
    RED,
    GREEN,
    BLUE,
    0x8F,
    RAINBOW,
    0x9B,
    0x9D,
    LIT,
    0xA7,
    0xAF,
    0xC1,
    0xC3,
    RAINBOW_SPEED,
];

/// MSI's own steps before one colour for everything, for the chip itself: first it forgets what it
/// showed…
const FORGET: [(u8, u8); 5] = [(0x9D, 0x00), (0x9B, 0x00), (0x84, 0x3E), (0xC1, 0xA0), (0xAF, 0x00)];
/// …which takes it a while: MSI's program waits as long before the colour…
const FORGETS: Duration = Duration::from_millis(1200);
/// …then its headers follow the board.
const TOGETHER: [(u8, u8); 6] = [
    (0x84, 0xFE),
    (0x85, 0x00),
    (0xC1, 0xA0),
    (0xC3, 0x00),
    (0x9D, 0x01),
    (0x8F, 0xFF),
];
/// Each header on its own again, as when the PC was turned on. To come first: with the headers
/// still following the board, a rainbow asked for doesn't stop for a colour (seen on a real one).
const APART: (u8, u8) = (0x9D, 0x00);
/// Its rainbow for the headers.
const HEADERS_RAINBOW: [(u8, u8); 8] = [
    APART,
    (0x9B, 0x00),
    (0x84, 0xFE),
    (0x85, 0x00),
    (0xC1, 0xA0),
    (0xC3, 0x00),
    (0xAF, 0x00),
    (0xA7, 0x08),
];

/// Between two writes of an order's last register, and after them.
const STEP: Duration = Duration::from_millis(30);
/// Busy with the last order, the chip refuses the next write for a moment.
const BUSY: Duration = Duration::from_millis(2);
const TRIES: u8 = 5;

pub struct Light<B> {
    bus: B,
    /// It took everything a colour needs first.
    ready: bool,
}

impl<B: Bus> Light<B> {
    /// Only reads: an error when nothing answers there.
    pub fn find(mut bus: B) -> io::Result<Self> {
        again(&mut bus, |bus| bus.read(VERSION[0]))?;
        Ok(Self { bus, ready: false })
    }

    /// The chip's version, and all that is ever written, to be looked at: some chips say 0xFF for
    /// all. Only reads.
    pub fn read(&mut self) -> io::Result<Vec<(u8, u8)>> {
        VERSION
            .into_iter()
            .chain(WRITTEN)
            .map(|register| Ok((register, again(&mut self.bus, |bus| bus.read(register))?)))
            .collect()
    }

    pub fn show(&mut self, [red, green, blue]: [u8; 3]) -> io::Result<()> {
        if !self.ready {
            self.set_up(&[APART])?;
            self.lit([0, 2])?;
            self.set_up(&FORGET)?;
            self.bus.pause(FORGETS);
            self.set_up(&TOGETHER)?;
            self.ready = true;
        }
        // Once is enough: it comes again with the next colour, or a few seconds later.
        self.zones(ALL_ZONES)?;
        [(RED, red), (GREEN, green), (BLUE, blue)]
            .into_iter()
            .try_for_each(|(register, value)| self.write(register, value))
    }

    /// Gives the lights their rainbow back.
    pub fn restore(&mut self) -> io::Result<()> {
        self.ready = false;
        self.set_up(&HEADERS_RAINBOW)?;
        self.lit([2, 0])?;
        self.order(BOARD_ZONES, &[(RAINBOW_SPEED, 3)], (RAINBOW, 0))
    }

    fn lit(&mut self, steps: [u8; 2]) -> io::Result<()> {
        steps
            .into_iter()
            .try_for_each(|lit| self.order(BOARD_ZONES, &[(RED, 0), (GREEN, 0), (BLUE, 0)], (LIT, lit)))
    }

    fn set_up(&mut self, orders: &[(u8, u8)]) -> io::Result<()> {
        orders.iter().try_for_each(|&last| self.order(NONE, &[], last))
    }

    fn zones(&mut self, zones: [u8; 4]) -> io::Result<()> {
        (ZONES..)
            .zip(zones)
            .try_for_each(|(register, value)| self.write(register, value))
    }

    /// The last register applies it all: written three times, as MSI's program does.
    fn order(&mut self, zones: [u8; 4], with: &[(u8, u8)], last: (u8, u8)) -> io::Result<()> {
        self.zones(zones)?;
        with.iter()
            .try_for_each(|&(register, value)| self.write(register, value))?;
        for _ in 0..3 {
            self.write(last.0, last.1)?;
            self.bus.pause(STEP);
        }
        Ok(())
    }

    fn write(&mut self, register: u8, value: u8) -> io::Result<()> {
        if !WRITTEN.contains(&register) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "never written there"));
        }
        again(&mut self.bus, |bus| bus.write(register, value))
    }
}

fn again<B: Bus, R>(bus: &mut B, mut with: impl FnMut(&mut B) -> io::Result<R>) -> io::Result<R> {
    for _ in 1..TRIES {
        if let Ok(done) = with(bus) {
            return Ok(done);
        }
        bus.pause(BUSY);
    }
    with(bus)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[derive(Default)]
    struct State {
        writes: Vec<(u8, u8)>,
        /// Refuses this many of the next ones.
        busy: u8,
        absent: bool,
    }

    #[derive(Clone, Default)]
    struct Simulated(Rc<RefCell<State>>);

    impl Simulated {
        fn answer(&self) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            if state.absent || state.busy > 0 {
                state.busy = state.busy.saturating_sub(1);
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(())
        }

        fn written(&self) -> Vec<(u8, u8)> {
            std::mem::take(&mut self.0.borrow_mut().writes)
        }
    }

    impl Bus for Simulated {
        fn read(&mut self, _: u8) -> io::Result<u8> {
            self.answer().map(|()| 0xFF)
        }

        fn write(&mut self, register: u8, value: u8) -> io::Result<()> {
            self.answer()?;
            self.0.borrow_mut().writes.push((register, value));
            Ok(())
        }

        fn pause(&mut self, _: Duration) {}
    }

    const RED_EVERYWHERE: [(u8, u8); 7] = [
        (0x80, 0xFF),
        (0x81, 0xFF),
        (0x82, 0xFF),
        (0x83, 0xFF),
        (0x88, 0xFF),
        (0x89, 0x00),
        (0x8A, 0x20),
    ];

    #[test]
    fn a_colour_goes_everywhere_and_the_rainbow_comes_back() {
        let chip = Simulated::default();
        let mut light = Light::find(chip.clone()).unwrap();
        light.read().unwrap();
        assert!(chip.written().is_empty(), "looking changes nothing");

        light.show([0xFF, 0x00, 0x20]).unwrap();
        let first = chip.written();
        // MSI's steps, once the headers no longer follow the board.
        let (apart, steps) = first.split_at(7);
        assert_eq!(apart[4..], [(0x9D, 0); 3]);
        assert!(steps.starts_with(&[(0x80, 0xFF), (0x81, 0x07), (0x82, 0), (0x83, 0)]));
        assert!(first.ends_with(&RED_EVERYWHERE));
        // Two orders of 10 writes, twelve of 7, and the colour.
        assert_eq!(first.len(), 2 * 10 + 12 * 7 + 7);
        light.show([0xFF, 0x00, 0x20]).unwrap();
        assert_eq!(chip.written(), RED_EVERYWHERE, "only the colour from then on");

        light.restore().unwrap();
        let back = chip.written();
        assert!(back.ends_with(&[(0x83, 0), (0xE1, 3), (0x95, 0), (0x95, 0), (0x95, 0)]));
        let together = back.iter().rfind(|(register, _)| *register == 0x9D);
        assert_eq!(together, Some(&(0x9D, 0)), "as when the PC was turned on");
        light.show([0xFF, 0x00, 0x20]).unwrap();
        assert_eq!(chip.written(), first, "all of it again");

        for (register, _) in first.into_iter().chain(back) {
            assert!(WRITTEN.contains(&register), "0x{register:02X}");
        }
        assert!(light.write(0xF4, 0).is_err() && light.write(0xF2, 0).is_err());
        assert!(chip.written().is_empty(), "MSI's way to keep a light is never used");
    }

    #[test]
    fn a_busy_chip_is_asked_again_and_an_absent_one_is_not_there() {
        let chip = Simulated::default();
        let mut light = Light::find(chip.clone()).unwrap();
        light.show([1, 2, 3]).unwrap();
        chip.written();
        chip.0.borrow_mut().busy = 3;
        light.show([0xFF, 0x00, 0x20]).unwrap();
        assert_eq!(chip.written(), RED_EVERYWHERE, "none is lost");
        chip.0.borrow_mut().absent = true;
        assert!(light.show([1, 2, 3]).is_err());
        assert!(Light::find(chip).is_err());
    }

    #[test]
    fn never_the_address_of_a_memory_chip() {
        assert!(!(0x30..=0x37).contains(&ADDRESS) && !(0x50..=0x57).contains(&ADDRESS));
        assert!(is_known("Z370 GAMING PRO CARBON (MS-7B45)"));
        for other in ["Z370-A PRO (MS-7B48)", "Z370 GAMING PRO CARBON", ""] {
            assert!(!is_known(other), "{other}");
        }
    }
}
