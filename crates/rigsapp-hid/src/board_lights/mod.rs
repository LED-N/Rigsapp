//! Motherboards whose lights are reached by USB: no driver, no administrator. One file per
//! maker, each written from the documentation of OpenRGB (GPL: facts only, nothing copied).
//! **Seen working on one real motherboard: a Gigabyte with the chip 0x5711.**
//!
//! - `asus`: Aura, since 2018. Pictures drawn by Rigsapp.
//! - `gigabyte`: RGB Fusion 2, since 2018. One colour at a time, or pictures on the 5 V headers,
//!   drawn by Rigsapp.
//! - `asrock`: Polychrome USB, since 2019. Its own effects, whose settings it tells: they are
//!   put back.
//!
//! **What may be sent** is a list per maker (`allowed`), checked before every write: what shows a
//! light until the PC loses its power. What would store it, or change the order of the colours, is
//! never sent; how many lights a header has, on Gigabyte's only, as long as a picture shows.
//!
//! Left out: MSI's (a wrong report once broke some motherboards for good, and nobody here can
//! try one), and every motherboard whose lights are on the bus of the memory modules.

mod asrock;
mod asus;
mod gigabyte;

use std::time::{Duration, Instant};

pub use crate::coolers::{Afterwards, Error, Pace};

use crate::coolers::discovery::is_the_documented_one;
use crate::coolers::turn;
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::{Collection, HidList, Wanted};
use crate::logitech_hidpp20::{Light, LightKind, Lights};
use crate::transport::{Transport, TransportError};

const REPLY: Duration = Duration::from_millis(500);
/// Reports looked at for the right one.
const LOOKED_AT: usize = 12;
/// Windows or another program may have set the lights since they were last told something: for a
/// new light they are taken back whole, which may show as a blink. Not for each step of a colour
/// being chosen.
const OURS_FOR: Duration = Duration::from_secs(2);
/// A light that stays is told again this often, for the same reason. Nothing shows of it.
const AGAIN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Asus,
    Gigabyte,
    Asrock,
}

const MODELS: &[(u16, u16, Family)] = &[
    (0x0B05, 0x18F3, Family::Asus),
    (0x0B05, 0x1939, Family::Asus),
    (0x0B05, 0x19AF, Family::Asus),
    (0x0B05, 0x1AA6, Family::Asus),
    (0x0B05, 0x1BED, Family::Asus),
    (0x048D, 0x8297, Family::Gigabyte),
    (0x048D, 0x8950, Family::Gigabyte),
    (0x048D, 0x5702, Family::Gigabyte),
    (0x048D, 0x5711, Family::Gigabyte),
    (0x26CE, 0x01A2, Family::Asrock),
];

impl Family {
    pub fn maker(self) -> &'static str {
        match self {
            Self::Asus => "ASUS",
            Self::Gigabyte => "Gigabyte",
            Self::Asrock => "ASRock",
        }
    }

    /// Of the maker, for its own program.
    pub fn vendor_id(self) -> u16 {
        MODELS.iter().find(|of| of.2 == self).map_or(0, |of| of.0)
    }

    pub fn pace(self) -> Pace {
        match self {
            Self::Asus | Self::Gigabyte => Pace::Drawn {
                moving: Duration::from_millis(100),
                still: Some(AGAIN),
            },
            Self::Asrock => Pace::Once,
        }
    }

    pub fn afterwards(self) -> Afterwards {
        match self {
            Self::Asrock => Afterwards::ItsOwn,
            Self::Asus | Self::Gigabyte => Afterwards::Stays,
        }
    }

    pub fn lights(self) -> Lights {
        const KINDS: [LightKind; 5] = [
            LightKind::Off,
            LightKind::Colours,
            LightKind::Breathing,
            LightKind::Cycle,
            LightKind::Wave,
        ];
        let lights = Lights::drawn(&KINDS, vec![1]);
        match self {
            Self::Asus | Self::Gigabyte => lights.painted(),
            Self::Asrock => lights,
        }
    }

    fn report_id(self) -> u8 {
        match self {
            Self::Asus => asus::REPORT,
            Self::Gigabyte => gigabyte::REPORT,
            Self::Asrock => 0,
        }
    }
}

/// A motherboard's lights, as Windows lists them.
#[derive(Debug, Clone)]
pub struct Found {
    pub family: Family,
    /// The same from one start of the PC to the next.
    pub key: String,
    product: u16,
    collections: Vec<Collection>,
}

/// None is opened.
pub fn find() -> std::io::Result<Vec<Found>> {
    let list = HidList::of(
        MODELS
            .iter()
            .map(|&(vendor, product, _)| Wanted::product(vendor, product)),
    )?;
    Ok(among(&list))
}

fn among(list: &HidList) -> Vec<Found> {
    let mut found: Vec<Found> = list
        .groups()
        .iter()
        .filter_map(|group| {
            let first = group.collections().next()?;
            let ids = (first.vendor_id, first.product_id);
            let &(.., family) = MODELS.iter().find(|of| (of.0, of.1) == ids)?;
            // Only what the maker keeps for itself.
            let mut collections: Vec<_> = group
                .collections()
                .filter(|c| match family {
                    Family::Gigabyte => gigabyte::is_its_own(c),
                    Family::Asus | Family::Asrock => c.usage_page >= 0xFF00,
                })
                .cloned()
                .collect();
            collections.sort_by_key(|c| !is_the_documented_one(c));
            (!collections.is_empty()).then(|| Found {
                family,
                key: first.instance().to_owned(),
                product: ids.1,
                collections,
            })
        })
        .collect();
    found.sort_by(|a, b| a.key.cmp(&b.key));
    found
}

impl Found {
    /// The one opened refused the first command, or never answered: [`Self::open`] starts with the
    /// next one. Windows may list first a collection that takes nothing.
    pub fn try_the_next(&mut self) {
        self.collections.rotate_left(1);
    }

    pub fn open(&self) -> Result<Board<HidTransport>, TransportError> {
        let ids = &[self.family.report_id()];
        let mut failure = TransportError::NoOutputFor(ids[0]);
        for collection in &self.collections {
            let opened = HidTransport::open(&[CollectionSpec {
                path: &collection.path,
                output_report_ids: ids,
            }]);
            match opened {
                // Gigabyte's takes feature reports only.
                Ok(io) if self.family == Family::Gigabyte || io.output_len(ids[0]) == Some(65) => {
                    return Ok(Board::new(io, self.family, self.product));
                }
                Ok(_) => {}
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }
}

/// The open lights of a motherboard.
pub struct Board<T> {
    io: T,
    family: Family,
    product: u16,
    said: Option<String>,
    /// Set once Rigsapp shows something, until it forgets it.
    ready: Option<Ready>,
    /// The last light shown, and when; when the lights were last taken.
    shown: Option<(Light, Instant)>,
    taken: Option<Instant>,
    /// Gigabyte: the headers wait for pictures.
    paints: bool,
    /// Gigabyte: the lengths of the headers, to put back after the pictures.
    lengths: Option<[u8; 3]>,
}

enum Ready {
    Asus(asus::Layout),
    Gigabyte(gigabyte::Chip),
    /// What each zone showed.
    Asrock(Vec<asrock::Zone>),
}

impl<T: Transport> Board<T> {
    pub fn new(io: T, family: Family, product: u16) -> Self {
        Self {
            io,
            family,
            product,
            said: None,
            ready: None,
            shown: None,
            taken: None,
            paints: false,
            lengths: None,
        }
    }

    pub fn family(&self) -> Family {
        self.family
    }

    /// What it said of itself since the last time, for the log.
    pub fn take_said(&mut self) -> Option<String> {
        self.said.take()
    }

    /// Shows `light` as it is `ms` milliseconds after the clock of the lights started.
    pub fn light(&mut self, light: &Light, ms: u64) -> Result<(), Error> {
        let _turn = turn()?;
        let ready = match self.ready.take() {
            Some(ready) => ready,
            None => match self.family {
                Family::Asus => Ready::Asus(asus::start(self)?),
                Family::Gigabyte => Ready::Gigabyte(gigabyte::start(self)?),
                Family::Asrock => Ready::Asrock(asrock::read(self)?),
            },
        };
        let shown = self.show(&ready, light, ms);
        // Kept even when it failed: what the zones showed before Rigsapp is only there.
        self.ready = Some(ready);
        self.shown = shown.is_ok().then(|| (light.clone(), Instant::now()));
        shown
    }

    fn show(&mut self, ready: &Ready, light: &Light, ms: u64) -> Result<(), Error> {
        let anew = match &self.shown {
            Some((shown, at)) => shown != light && at.elapsed() >= OURS_FOR,
            None => true,
        };
        let again = anew || self.taken.is_none_or(|taken| taken.elapsed() >= AGAIN);
        match ready {
            Ready::Asus(layout) if anew => asus::take(self, layout)?,
            Ready::Gigabyte(chip) if again => gigabyte::take(self, chip, anew)?,
            _ => {}
        }
        if again {
            self.taken = Some(Instant::now());
        }
        match ready {
            Ready::Asus(layout) => asus::light(self, layout, light, ms),
            Ready::Gigabyte(chip) => gigabyte::light(self, chip, light, ms),
            Ready::Asrock(zones) => asrock::light(self, zones, light),
        }
    }

    /// Rigsapp no longer shows `last` ([`Family::afterwards`]).
    pub fn end_light(&mut self, last: &Light, ms: u64) -> Result<(), Error> {
        match &self.ready {
            Some(Ready::Asrock(zones)) => {
                let _turn = turn()?;
                let zones = zones.clone();
                asrock::give_back(self, &zones)?;
                self.ready = None;
                Ok(())
            }
            Some(Ready::Gigabyte(chip)) if chip.paints(last) => {
                let _turn = turn()?;
                self.shown = None;
                gigabyte::end_picture(self, last, ms)
            }
            Some(_) if crate::coolers::moves(last) => {
                // A breath stops where it is brightest, never in the dark.
                let ms = match last {
                    Light::Breathing { period_ms, .. } => u64::from(*period_ms) / 2,
                    _ => ms,
                };
                self.light(last, ms)
            }
            _ => Ok(()),
        }
    }

    /// After the PC slept: it must be told everything again.
    pub fn forget_start(&mut self) {
        self.shown = None;
        // ASRock's own settings are not read twice: Rigsapp's could be there.
        if !matches!(self.ready, Some(Ready::Asrock(_))) {
            self.ready = None;
        }
    }

    /// Sends one report of the maker's list, zeros after `start`.
    fn send(&mut self, start: &[u8], allowed: fn(&[u8]) -> bool) -> Result<(), Error> {
        if !allowed(start) {
            return Err(Error::Blocked(start.to_vec()));
        }
        while self.io.read(Duration::ZERO)?.is_some() {}
        let mut report = [0; 65];
        report[..start.len()].copy_from_slice(start);
        self.io.write(&report)?;
        Ok(())
    }

    fn receive(&mut self, accepts: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        for _ in 0..LOOKED_AT {
            let report = self.io.read(REPLY)?.ok_or(Error::Silent)?;
            if accepts(&report) {
                return Ok(report);
            }
        }
        Err(Error::Unexpected("other reports only"))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::color::Rgb;
    use crate::logitech_hidpp20::Direction;

    /// Answers as a motherboard of each maker would.
    #[derive(Default)]
    struct Simulated {
        written: Vec<Vec<u8>>,
        answers: VecDeque<Vec<u8>>,
        /// ASRock: number, effect, two colours in its order, blue, speed.
        zones: Vec<[u8; 6]>,
        asked: u8,
        /// Gigabyte: what it says of itself.
        chip: Vec<u8>,
        /// Then the orders of its other headers.
        others: Vec<u8>,
    }

    impl Transport for &mut Simulated {
        fn can_write(&self, _: u8) -> bool {
            true
        }

        fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
            assert_eq!(report.len(), 65);
            let mut answer = vec![0; 65];
            match *report {
                [0xEC, 0xB0, ..] => {
                    answer[..2].copy_from_slice(&[0xEC, 0x30]);
                    // Two headers for strips, three lights of its own.
                    (answer[4 + 0x02], answer[4 + 0x1B]) = (2, 3);
                }
                [0xEC, 0x31, channel, ..] => {
                    self.asked = channel;
                    return Ok(());
                }
                [0xEC, 0xB1, ..] => {
                    let kind = [0x10, 0x20, 0x21].get(usize::from(self.asked)).copied();
                    answer[..4].copy_from_slice(&[0xEC, 0x31, self.asked, kind.unwrap_or(0)]);
                }
                [0, 0x14, 0, 2, ..] => {
                    answer = vec![0; 64];
                    answer[3..11].copy_from_slice(&[1, 0x1E, 60, 60, 9, 0x1E, 0x1E, 0x1E]);
                }
                [0, 0x14, 0, 1, ..] => {
                    answer = vec![0; 64];
                    answer[3] = 0b1_0101;
                }
                [0, 0x14, 0, 3, ..] => {
                    answer = vec![0; 64];
                    answer[3] = 0b1_0000;
                }
                [0, 0x11, 0, zone, ..] => {
                    answer = vec![0; 64];
                    let of = self.zones.iter().find(|of| of[0] == zone).unwrap();
                    answer[2..8].copy_from_slice(of);
                }
                [0, 0x10, 0, zone, ..] => {
                    answer = vec![0; 64];
                    let of = self.zones.iter_mut().find(|of| of[0] == zone).unwrap();
                    of.copy_from_slice(&report[3..9]);
                    self.written.push(report.to_vec());
                }
                _ => {
                    self.written.push(report.to_vec());
                    return Ok(());
                }
            }
            self.answers.push_back(answer);
            Ok(())
        }

        fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            Ok(self.answers.pop_front())
        }

        fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
            assert_eq!(report.len(), 64);
            self.asked = report[1];
            self.written.push(report.to_vec());
            Ok(())
        }

        fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
            assert_eq!(report_id, 0xCC);
            Ok(if self.asked == 0x61 { &self.others } else { &self.chip }.clone())
        }
    }

    /// The start of what a chip of Gigabyte's says of itself.
    fn chip(flags: u8) -> Vec<u8> {
        let mut chip = vec![0; 64];
        chip[..12].copy_from_slice(&[0xCC, 1, 0, 7, 3, 5, 15, 0, 0, 0, 0, flags]);
        chip[12..36].copy_from_slice(b"IT5701-GIGABYTE V3.5.15.");
        chip
    }

    fn still(r: u8, g: u8, b: u8) -> Light {
        Light::Colours {
            everywhere: Rgb::new(r, g, b),
            keys: Vec::new(),
        }
    }

    const BREATH: Light = Light::Breathing {
        colour: Rgb::new(200, 100, 0),
        period_ms: 4000,
        brightness: 50,
    };

    #[test]
    fn asus_shows_pictures_and_stores_nothing() {
        let mut io = Simulated::default();
        let mut board = Board::new(&mut io, Family::Asus, 0x19AF);
        board.light(&still(1, 2, 3), 0).unwrap();
        board.light(&still(4, 5, 6), 0).unwrap();
        drop(board);
        let starts: Vec<_> = io.written.iter().map(|report| report[..8].to_vec()).collect();
        assert_eq!(starts[0], [0xEC, 0x35, 0, 0, 0, 0xFF, 0, 0]);
        assert_eq!(starts[2], [0xEC, 0x35, 2, 0, 0, 0xFF, 0, 0]);
        assert_eq!(
            starts[3],
            [0xEC, 0x40, 0x84, 0, 3, 0, 1, 3],
            "its own lights, shown at once"
        );
        assert_eq!(starts[4], [0xEC, 0x40, 0x00, 0, 20, 0, 1, 3], "then a strip, in pieces");
        assert_eq!(starts[9], [0xEC, 0x40, 0x80, 100, 20, 0, 1, 3]);
        assert_eq!(starts.len(), 3 + 2 * 13, "started once");
    }

    #[test]
    fn gigabyte_shows_one_colour_on_each_group() {
        let mut io = Simulated {
            chip: chip(0),
            ..Simulated::default()
        };
        let mut board = Board::new(&mut io, Family::Gigabyte, 0x5702);
        board.light(&still(1, 2, 3), 0).unwrap();
        let said = board.take_said().unwrap();
        assert!(said.starts_with("IT5701-GIGABYTE V3.5.15., ") && board.take_said().is_none());
        board.light(&BREATH, 0).unwrap();
        board.end_light(&BREATH, 0).unwrap();
        drop(board);
        let starts: Vec<_> = io.written.iter().map(|report| report[..4].to_vec()).collect();
        assert_eq!(
            starts[..3],
            [[0xCC, 0x60, 0, 0], [0xCC, 0x31, 0, 0], [0xCC, 0x32, 0, 0]]
        );
        assert_eq!(starts[3], [0xCC, 0x20, 0, 0], "every group is emptied");
        assert_eq!(starts[10..12], [[0xCC, 0x27, 0, 0], [0xCC, 0x28, 0xFF, 0]]);
        assert_eq!(starts.len(), 12 + 3 * 9, "taken once");
        for picture in starts[12..].chunks(9) {
            for (number, start) in picture[..8].iter().enumerate() {
                assert_eq!(*start, [0xCC, 0x20 + number as u8, 1 << number, 0]);
            }
            assert_eq!(picture[8], [0xCC, 0x28, 0xFF, 0]);
        }
        let colour = |of: usize| {
            let effect = &io.written[12 + of];
            assert_eq!((effect[11], effect[12]), (1, 255));
            [effect[16], effect[15], effect[14]]
        };
        assert_eq!((colour(0), colour(7)), ([0, 1, 3], [0, 1, 3]));
        assert_eq!(colour(9), [0, 0, 0]);
        assert_eq!(colour(18), [100, 22, 0], "left lit");
    }

    const WAVE: Light = Light::Wave {
        period_ms: 5000,
        brightness: 100,
        direction: Direction::Right,
    };

    #[test]
    fn gigabyte_shows_pictures_on_its_headers() {
        let mut chip = chip(3);
        // Two headers for strips, the second with a longer one; then a third, blue first.
        chip[8] = 0x20;
        chip[44..52].copy_from_slice(&[2, 0, 1, 0, 2, 1, 0, 0]);
        let mut others = vec![0; 64];
        (others[0], others[6]) = (0xCC, 2);
        others[5] = 1;
        let mut io = Simulated {
            chip,
            others,
            ..Simulated::default()
        };
        let mut board = Board::new(&mut io, Family::Gigabyte, 0x5711);
        let mut written = Vec::new();
        for step in 0..6 {
            let before = board.io.written.len();
            match step {
                0 | 1 => board.light(&WAVE, step * 100).unwrap(),
                2 => board.light(&still(255, 0, 0), 0).unwrap(),
                3 => board.light(&WAVE, 0).unwrap(),
                4 => {
                    board.forget_start();
                    board.light(&WAVE, 0).unwrap();
                }
                _ => board.end_light(&WAVE, 0).unwrap(),
            }
            written.push(board.io.written[before..].to_vec());
        }
        let starts = |step: usize| -> Vec<[u8; 5]> {
            written[step]
                .iter()
                .map(|report| report[..5].try_into().unwrap())
                .collect()
        };
        let picture = [
            [0xCC, 0x58, 0, 0, 57],
            [0xCC, 0x58, 57, 0, 57],
            [0xCC, 0x58, 114, 0, 57],
            [0xCC, 0x59, 0, 0, 57],
            [0xCC, 0x59, 57, 0, 57],
            [0xCC, 0x59, 114, 0, 57],
            [0xCC, 0x59, 171, 0, 57],
            [0xCC, 0x59, 228, 0, 57],
            [0xCC, 0x59, 29, 1, 57],
            [0xCC, 0x62, 0, 0, 57],
            [0xCC, 0x62, 57, 0, 57],
            [0xCC, 0x62, 114, 0, 57],
        ];
        // Its other groups, one colour each, and "show them".
        let others = 11 - 3 + 1;
        let first = starts(0);
        let taken = 2 + 3 + 11 + 1;
        assert_eq!(
            first[taken],
            [0xCC, 0x34, 0x21, 0x01, 0],
            "longer where it was the shortest"
        );
        assert_eq!(first[taken + 1], [0xCC, 0x32, 0x0B, 0, 0]);
        assert_eq!(first[taken + 2..].len(), others + picture.len());
        assert_eq!(first[first.len() - picture.len()..], picture);
        assert_eq!(starts(1).len(), others + picture.len(), "only the picture afterwards");
        // The first light is red, the seventh, across the ring, is the opposite.
        let light = |report: usize, number: usize| {
            let report = &written[0][first.len() - picture.len() + report];
            <[u8; 3]>::try_from(&report[5 + number * 3..][..3]).unwrap()
        };
        assert_eq!((light(0, 0), light(0, 6)), ([0, 255, 0], [255, 0, 255]), "green first");
        assert_eq!((light(3, 0), light(9, 0)), ([255, 0, 0], [0, 0, 255]), "each its order");
        assert_eq!(light(0, 0), light(0, 12), "each fan has the whole rainbow");

        let back = [[0xCC, 0x32, 0, 0, 0], [0xCC, 0x34, 0x20, 0, 0]];
        assert_eq!(starts(2)[..2], back, "the lengths it had");
        assert_eq!(starts(2).len(), 2 + 11 + 1);
        assert_eq!(starts(3)[..2], first[taken..taken + 2]);
        assert!(starts(4).contains(&back[1]), "even after the PC slept");
        assert_eq!(starts(5)[..2], back);
        assert_eq!(starts(5).len(), 2 + 11 + 1, "one colour stays");
    }

    #[test]
    fn gigabyte_takes_its_newest_chips_back_from_windows() {
        let mut io = Simulated {
            chip: chip(3),
            ..Simulated::default()
        };
        let mut board = Board::new(&mut io, Family::Gigabyte, 0x5711);
        board.light(&still(1, 2, 3), 0).unwrap();
        drop(board);
        let mut starts: Vec<_> = io.written.iter().map(|report| report[..4].to_vec()).collect();
        assert_eq!(starts.remove(1), [0xCC, 0x61, 0, 0]);
        assert_eq!(starts[1], [0xCC, 0x48, 0, 0]);
        assert_eq!(starts[4 + 8], [0xCC, 0x90, 0, 0]);
        assert_eq!(starts[4 + 10], [0xCC, 0x92, 0, 0]);
        let show = [0xCC, 0x28, 0xFF, 7];
        assert_eq!(
            (&starts[15][..], &starts[27][..], starts.len()),
            (&show[..], &show[..], 28)
        );
        assert_eq!(starts[16 + 8], [0xCC, 0x90, 0, 1]);
        assert_eq!(starts[16 + 10], [0xCC, 0x92, 0, 4]);

        // One that says nothing is lit all the same.
        let mut io = Simulated::default();
        let mut board = Board::new(&mut io, Family::Gigabyte, 0x8297);
        board.light(&still(1, 2, 3), 0).unwrap();
        assert!(board.take_said().unwrap().starts_with("it says nothing"));
        drop(board);
        assert_eq!(io.written.len(), 3 + 9 + 9);
    }

    #[test]
    fn lights_taken_by_another_program_are_taken_back() {
        for (family, product, start, take, light) in [
            // Its groups are emptied for a new light only.
            (Family::Gigabyte, 0x5711, 2, [3, 3 + 11 + 1], 11 + 1),
            (Family::Asus, 0x19AF, 0, [0, 3], 13),
        ] {
            let mut io = Simulated {
                chip: chip(3),
                ..Simulated::default()
            };
            let mut board = Board::new(&mut io, family, product);
            let mut written = Vec::new();
            for (light, seconds) in [(1, 0), (2, 0), (2, 5), (2, 10), (3, 5)] {
                let earlier = |at: Instant| at.checked_sub(Duration::from_secs(seconds)).unwrap();
                board.shown = board.shown.take().map(|(light, at)| (light, earlier(at)));
                board.taken = board.taken.map(earlier);
                let before = board.io.written.len();
                board.light(&still(light, 0, 0), 0).unwrap();
                written.push(board.io.written.len() - before);
            }
            let [again, anew] = take;
            let expected = [start + anew, 0, 0, again, anew].map(|taking| taking + light);
            assert_eq!(written, expected, "{family:?}");
        }
    }

    #[test]
    fn asrock_gets_its_own_light_back() {
        let own = vec![[0, 1, 9, 8, 7, 0x20], [2, 4, 0, 0, 0, 0xE0], [4, 14, 1, 1, 1, 0]];
        let mut io = Simulated {
            zones: own.clone(),
            ..Simulated::default()
        };
        let mut board = Board::new(&mut io, Family::Asrock, 0x01A2);
        board.light(&still(1, 2, 3), 0).unwrap();
        board.light(&BREATH, 0).unwrap();
        board.forget_start();
        assert_eq!(board.io.zones[0][1..5], [2, 22, 100, 0], "green first");
        assert_eq!(
            board.io.zones[2][1..5],
            [2, 100, 22, 0],
            "but where red and green are swapped"
        );
        board.end_light(&BREATH, 0).unwrap();
        drop(board);
        assert_eq!(io.zones, own);
        assert_eq!(io.written.len(), 9);
    }

    #[test]
    fn what_would_be_stored_is_never_sent() {
        for start in [
            [0xEC, 0x3F, 0x55, 0, 0],
            [0xEC, 0x35, 0, 0, 1],
            [0xEC, 0x52, 0x53, 0, 1],
        ] {
            assert!(!asus::allowed(&start), "{start:X?}");
        }
        for command in 0..=0xFF {
            let group = matches!(command, 0x20..=0x27 | 0x90..=0x92);
            let short = group || [0x31, 0x32, 0x48, 0x60, 0x61].contains(&command);
            assert_eq!(gigabyte::allowed(&[0xCC, command, 0]), short, "{command:X}");
            assert_eq!(gigabyte::allowed(&[0xCC, command, 1]), command == 0x32, "{command:X}");
            assert!(!gigabyte::allowed(&[0xCC, command, 0, 0]), "{command:X}");
            let mut effect = [0; 17];
            (effect[0], effect[1], effect[2], effect[11]) = (0xCC, command, 1, 1);
            assert_eq!(gigabyte::allowed(&effect), command == 0x20, "{command:X}");
            let picture = [0xCC, command, 0, 0, 3, 1, 2, 3];
            let header = matches!(command, 0x58 | 0x59 | 0x62..=0x65);
            assert_eq!(gigabyte::allowed(&picture), header, "{command:X}");
            let lengths = [0xCC, command, 0x11, 0x44, 0];
            assert_eq!(gigabyte::allowed(&lengths), command == 0x34, "{command:X}");
        }
        assert!(!gigabyte::allowed(&[0xCC, 0x34, 0x15, 0, 0]), "no such length");
        assert!(!gigabyte::allowed(&[0xCC, 0x32, 0x04]), "no such header");
        assert!(
            !gigabyte::allowed(&[0xCC, 0x58, 0x56, 1, 3, 1, 2, 3]),
            "beyond the last one"
        );
        assert!(!gigabyte::allowed(&[0xCC, 0x58, 0, 0, 6, 1, 2, 3]), "not what it says");
        for command in (0..=0xFF).filter(|command| ![0x10, 0x11, 0x14].contains(command)) {
            assert!(!asrock::allowed(&[0, command, 0, 1]), "{command:X}");
        }
    }

    #[test]
    fn only_the_makers_own_collection_is_opened() {
        let found = among(&HidList::from_collections(vec![
            Collection::sample((0x0B05, 0x19AF), (0xFF72, 0xA1), 2, "aura", "a"),
            Collection::sample((0x0B05, 0x19AF), (0x0059, 1), 2, "aura", "b"),
            Collection::sample((0x26CE, 0x01A2), (0x0001, 6), 0, "other", "c"),
            Collection::sample((0x048D, 0x5702), (0xFF89, 0x10), 0, "fusion", "e"),
            Collection::sample((0x048D, 0x5702), (0xFF89, 0xCC), 0, "fusion", "f"),
            Collection::sample((0x048D, 0x1234), (0xFF89, 0xCC), 0, "unknown", "d"),
        ]));
        let opened: Vec<_> = (found.iter())
            .map(|of| (of.family, of.collections.iter().map(|c| &*c.path).collect::<Vec<_>>()))
            .collect();
        assert_eq!(
            opened,
            [(Family::Asus, vec!["a"]), (Family::Gigabyte, vec!["f"])],
            "of Gigabyte's two, the one that takes the light"
        );
        for family in [Family::Asus, Family::Gigabyte, Family::Asrock] {
            assert!(family.lights().accepts(&WAVE));
        }
    }
}
