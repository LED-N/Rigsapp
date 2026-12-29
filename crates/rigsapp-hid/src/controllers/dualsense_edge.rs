//! The profiles that Sony's DualSense Edge keeps, by its cable: one for each of Fn + square, cross
//! and circle. What Fn + triangle gives is the controller's own, never changed. It has no
//! collection of its own: its profiles go through feature reports of the gamepad one, which
//! RigsApp reads already.
//!
//! A profile is three reports, sealed together by a CRC-32: one that does not match is a format
//! Rigsapp does not know, and nothing is written.
//!
//! Left out: making or deleting a profile, names, the dead zones of the sticks and the strength of
//! the vibration (where they are kept is not documented), Bluetooth.

use std::sync::atomic::{AtomicU8, Ordering};

use super::{BUTTON, SIDES, byte_ends, curve, press, units};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::field::Field;
use crate::small_makers::{Layout, Link, PROFILE, SmallMouse};
use crate::transport::Transport;

pub const SONY: u16 = 0x054C;
pub const EDGE: u16 = 0x0DF2;

/// By the button pressed with Fn: the first of the three reports it is read from, and the only
/// one it is written to.
const PROFILES: [(u8, u8); 3] = [(0x73, 0x60), (0x76, 0x61), (0x79, 0x62)];
pub const REPORTS: &[u8] = &[0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x7B, 0x60, 0x61, 0x62];

const LEN: usize = 64;
/// How much of the profile each report has, from its third byte.
const PARTS: [usize; 3] = [58, 58, 54];
const WHOLE: (u32, usize) = (0, 170);
const SHOWN: (u32, usize) = (1, 1);
/// In place of its number, the first report of a profile that was never made.
const NOT_MADE: u8 = 16;

/// Which profile the page shows: the controller does not tell the one in use.
static IN_SIGHT: AtomicU8 = AtomicU8::new(0);

pub struct Edge<T: Transport> {
    transport: T,
    in_sight: &'static AtomicU8,
}

impl<T: Transport> Edge<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            in_sight: &IN_SIGHT,
        }
    }

    fn reports(&mut self, profile: usize) -> Result<[Vec<u8>; 3], Error> {
        let (first, _) = PROFILES[profile];
        let mut reports = [const { Vec::new() }; 3];
        for (id, report) in (first..).zip(&mut reports) {
            *report = self.transport.read_feature(id)?;
            if report.len() != LEN || report[0] != id {
                return Err(unknown());
            }
        }
        Ok(reports)
    }

    /// `None`: this profile was never made.
    fn profile(&mut self, profile: usize) -> Result<Option<Vec<u8>>, Error> {
        let reports = self.reports(profile)?;
        if reports[0][1] == NOT_MADE {
            return Ok(None);
        }
        let whole: Vec<u8> = reports
            .iter()
            .zip(PARTS)
            .flat_map(|(report, part)| &report[2..2 + part])
            .copied()
            .collect();
        if reports[2][56..60] != crc32fast::hash(&whole).to_le_bytes() {
            return Err(unknown());
        }
        Ok(Some(whole))
    }
}

fn unknown() -> Error {
    Error::Refused("the controller keeps its profiles in another format".to_owned())
}

impl<T: Transport + Send> Link for Edge<T> {
    fn read(&mut self, place: u32, _: usize) -> Result<Vec<u8>, Error> {
        let shown = self.in_sight.load(Ordering::Relaxed);
        if place == SHOWN.0 {
            return Ok(vec![shown]);
        }
        self.profile(shown.into())?.ok_or_else(unknown)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if place == SHOWN.0 {
            let made = usize::from(bytes[0]) < PROFILES.len() && self.profile(bytes[0].into())?.is_some();
            if !made {
                return Err(Error::Refused("this profile is not in the controller".to_owned()));
            }
            self.in_sight.store(bytes[0], Ordering::Relaxed);
            return Ok(());
        }
        if (place, bytes.len()) != WHOLE {
            return Err(Error::Refused("unknown place".to_owned()));
        }
        let profile = usize::from(self.in_sight.load(Ordering::Relaxed));
        // Never over a format that is not understood.
        self.profile(profile)?.ok_or_else(unknown)?;
        let mut from = 0;
        for (index, mut report) in self.reports(profile)?.into_iter().enumerate() {
            report[0] = PROFILES[profile].1;
            report[1] = index as u8;
            report[2..2 + PARTS[index]].copy_from_slice(&bytes[from..from + PARTS[index]]);
            from += PARTS[index];
            if index == 2 {
                report[56..60].copy_from_slice(&crc32fast::hash(bytes).to_le_bytes());
            }
            self.transport.send_feature(&report)?;
        }
        Ok(())
    }
}

/// The buttons, in their order in the profile.
const BUTTONS: [&str; 16] = [
    "up",
    "left",
    "down",
    "right",
    "circle",
    "cross",
    "square",
    "triangle",
    "rb",
    "rt",
    "rs",
    "lb",
    "lt",
    "ls",
    "paddle-left",
    "paddle-right",
];
const BUTTONS_AT: usize = 124;

const JOBS: [(u8, i32); 16] = [
    (5, press::CROSS),
    (4, press::CIRCLE),
    (6, press::SQUARE),
    (7, press::TRIANGLE),
    (0x0B, press::LEFT_BUMPER),
    (8, press::RIGHT_BUMPER),
    (0x0C, press::LEFT_TRIGGER),
    (9, press::RIGHT_TRIGGER),
    (0x0D, press::LEFT_STICK),
    (0x0A, press::RIGHT_STICK),
    (0x10, press::OPTIONS),
    (0x11, press::TOUCHPAD),
    (0, press::UP),
    (2, press::DOWN),
    (1, press::LEFT),
    (3, press::RIGHT),
];

fn button(index: usize) -> Field {
    let own = index as u8;
    let at = BUTTONS_AT + index;
    let choices = [press::OWN].into_iter().chain(JOBS.iter().map(|job| job.1));
    Field::new(
        format!("{BUTTON}{}", BUTTONS[index]),
        OptionKind::Choice(choices.collect()),
        WHOLE,
        move |bytes| match bytes[at] {
            code if code == own => Some(press::OWN),
            code => JOBS.iter().find(|job| job.0 == code).map(|job| job.1),
        },
        move |bytes, value| {
            bytes[at] = if value == press::OWN {
                own
            } else {
                JOBS.iter().find(|job| job.1 == value)?.0
            };
            Some(())
        },
    )
}

/// A curve of the sticks: its three points, and by how much each moves at every other step.
struct Shape {
    curve: i32,
    kind: u8,
    points: [(i16, [i16; 2]); 6],
}

const NO: [i16; 2] = [0, 0];

/// By their number in the profile.
const SHAPES: [Shape; 6] = [
    Shape {
        curve: curve::STRAIGHT,
        kind: 3,
        points: [(128, NO), (128, NO), (196, NO), (196, NO), (225, NO), (225, NO)],
    },
    Shape {
        curve: curve::QUICK,
        kind: 3,
        points: [(38, NO), (38, NO), (122, [-3, -3]), (139, [6, 5]), (255, NO), (255, NO)],
    },
    Shape {
        curve: curve::PRECISE,
        kind: 4,
        points: [
            (70, [3, 3]),
            (57, [-3, -4]),
            (134, [3, 3]),
            (115, [-6, -7]),
            (196, [2, 2]),
            (177, [-7, -8]),
        ],
    },
    Shape {
        curve: curve::STEADY,
        kind: 4,
        points: [
            (62, [-1, -1]),
            (62, [-1, -1]),
            (120, [-4, -4]),
            (129, [0, -1]),
            (197, [3, 2]),
            (179, [-5, -6]),
        ],
    },
    Shape {
        curve: curve::DIGITAL,
        kind: 3,
        points: [(38, NO), (38, NO), (38, NO), (75, [18, 18]), (255, NO), (255, NO)],
    },
    Shape {
        curve: curve::DYNAMIC,
        kind: 3,
        points: [
            (69, [3, 2]),
            (57, [-3, -4]),
            (183, [-4, -5]),
            (198, [3, 3]),
            (255, NO),
            (255, NO),
        ],
    },
];

const STEPS: i32 = 10;

impl Shape {
    fn at(&self, step: i32) -> [u8; 6] {
        self.points.map(|(start, [even, odd])| {
            let moved = (0..step).map(|step| if step % 2 == 0 { even } else { odd });
            u8::try_from(start + moved.sum::<i16>()).unwrap_or(255)
        })
    }
}

/// Where each stick has the kind of its curve, its points and the number of the shape.
const CURVES: [[usize; 3]; 2] = [[100, 103, 144], [109, 112, 146]];

fn stick(side: usize) -> [Field; 2] {
    let [kind_at, points_at, shape_at] = CURVES[side];
    let shape = move |bytes: &[u8]| SHAPES.get(usize::from(bytes[shape_at]));
    let draw = move |bytes: &mut [u8], shape: &Shape, step: i32| {
        bytes[kind_at] = shape.kind;
        bytes[points_at..points_at + 6].copy_from_slice(&shape.at(step));
    };
    let prefix = format!("{}-stick-curve", SIDES[side]);
    [
        Field::new(
            prefix.clone(),
            OptionKind::Choice(SHAPES.iter().map(|shape| shape.curve).collect()),
            WHOLE,
            move |bytes| shape(bytes).map(|shape| shape.curve),
            move |bytes, value| {
                let index = SHAPES.iter().position(|shape| shape.curve == value)?;
                bytes[shape_at] = index as u8;
                draw(bytes, &SHAPES[index], STEPS / 2);
                Some(())
            },
        ),
        Field::new(
            format!("{prefix}-strength"),
            OptionKind::Range {
                min: 0,
                max: 100,
                step: 100 / STEPS,
            },
            WHOLE,
            move |bytes| {
                let shape = shape(bytes)?;
                let step = (0..=STEPS).find(|step| shape.at(*step) == bytes[points_at..points_at + 6])?;
                Some(step * 100 / STEPS)
            },
            move |bytes, value| {
                let shape = shape(bytes)?;
                draw(bytes, shape, units(value, STEPS));
                Some(())
            },
        )
        .only_if(move |bytes| bytes[shape_at] != 0),
    ]
}

pub fn connect<T: Transport + Send + 'static>(mut link: Edge<T>) -> Result<SmallMouse, Error> {
    let mut made = Vec::new();
    for profile in 0..PROFILES.len() {
        if link.profile(profile)?.is_some() {
            made.push((profile as u8, profile as i32 + 1));
        }
    }
    let shown = link.in_sight.load(Ordering::Relaxed);
    let mut fields = Vec::new();
    if let Some(first) = made.first() {
        if !made.iter().any(|profile| profile.0 == shown) {
            link.in_sight.store(first.0, Ordering::Relaxed);
        }
        fields.push(Field::codes(PROFILE, SHOWN, 0, &made));
        // Says how to use it.
        fields.push(Field::codes("profile-fn", SHOWN, 0, &made));
        fields.extend((0..BUTTONS.len()).map(button));
        fields.extend((0..2).flat_map(stick));
        for (side, name) in SIDES.into_iter().enumerate() {
            let at = 118 + 2 * side;
            fields.extend(byte_ends(&format!("{name}-trigger"), WHOLE, 255, [at, at + 1]));
        }
    } else {
        // Says to make one first.
        fields.push(Field::codes("profile-to-make", SHOWN, 0, &[(shown, 1)]));
    }
    let layout = Layout {
        maker: "PlayStation",
        name: "DualSense Edge".to_owned(),
        fields,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::TransportError;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    type Stored = [Option<[Vec<u8>; 3]>; 3];

    #[derive(Clone)]
    struct Pad(Arc<Mutex<Stored>>);

    impl Transport for Pad {
        fn can_write(&self, id: u8) -> bool {
            REPORTS.contains(&id)
        }

        fn write(&mut self, _: &[u8]) -> Result<(), TransportError> {
            panic!("no output report")
        }

        fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            panic!("the buttons are not read")
        }

        fn read_feature(&mut self, id: u8) -> Result<Vec<u8>, TransportError> {
            let index = usize::from(id - 0x73);
            let mut report = vec![0; LEN];
            match &self.0.lock().unwrap()[index / 3] {
                Some(profile) => report.clone_from(&profile[index % 3]),
                None => report[1] = NOT_MADE,
            }
            report[0] = id;
            Ok(report)
        }

        fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
            assert!((0x60..=0x62).contains(&report[0]));
            let profile = usize::from(report[0] - 0x60);
            let mut all = self.0.lock().unwrap();
            all[profile].as_mut().unwrap()[usize::from(report[1])] = report.to_vec();
            Ok(())
        }
    }

    fn new_profile() -> [Vec<u8>; 3] {
        let mut whole = vec![0; WHOLE.1];
        (whole[0], whole[4], whole[142]) = (1, b'A', 0xC0);
        for at in [103, 112] {
            whole[at..at + 6].copy_from_slice(&SHAPES[0].at(0));
        }
        (whole[100], whole[109], whole[119], whole[121]) = (3, 3, 255, 255);
        for index in 0..16 {
            whole[BUTTONS_AT + index] = index as u8;
        }
        let mut reports = [vec![0; LEN], vec![0; LEN], vec![0; LEN]];
        for (index, report) in reports.iter_mut().enumerate() {
            report[2..2 + PARTS[index]].copy_from_slice(&whole[58 * index..58 * index + PARTS[index]]);
        }
        reports[2][56..60].copy_from_slice(&crc32fast::hash(&whole).to_le_bytes());
        reports
    }

    fn pad(profiles: [Option<[Vec<u8>; 3]>; 3]) -> (Result<SmallMouse, Error>, Pad) {
        let pad = Pad(Arc::new(Mutex::new(profiles)));
        let link = Edge {
            transport: pad.clone(),
            in_sight: Box::leak(Box::default()),
        };
        (connect(link), pad)
    }

    #[test]
    fn a_profile_is_changed_and_the_rest_kept() {
        let (mouse, state) = pad([None, Some(new_profile()), Some(new_profile())]);
        let mut mouse = mouse.unwrap();
        let before = mouse.read_image().unwrap();
        for (id, value) in [
            ("button-paddle-left", press::CROSS),
            ("button-cross", press::TOUCHPAD),
            ("left-stick-curve", curve::PRECISE),
            ("left-stick-curve-strength", 70),
            ("right-stick-curve", curve::DIGITAL),
            ("right-trigger-end", 60),
            ("left-trigger-start", 10),
        ] {
            assert_eq!(mouse.set_option(id, value.into()).unwrap().value, value.into(), "{id}");
        }
        {
            let all = state.0.lock().unwrap();
            assert_eq!(all[2], Some(new_profile()));
            let [first, second, third] = all[1].as_ref().unwrap();
            assert_eq!((first[6], third[28], third[24]), (b'A', 0xC0, 5));
            assert_eq!(second[44..53], [4, 0, 0, 91, 33, 155, 70, 210, 125]);
            assert_eq!(third[4..8], [26, 255, 0, 153]);
        }
        mouse.put_back(&before).unwrap();
        assert_eq!(
            state.0.lock().unwrap()[1].as_ref().unwrap()[2][2..60],
            new_profile()[2][2..60]
        );
        mouse.set_option(PROFILE, 3.into()).unwrap();
        mouse.set_option("button-up", press::DOWN.into()).unwrap();
        assert_eq!(state.0.lock().unwrap()[2].as_ref().unwrap()[2][10], 2);
        assert!(mouse.set_option(PROFILE, 1.into()).is_err());
    }

    #[test]
    fn nothing_is_written_when_the_format_is_not_known() {
        let mut other = new_profile();
        other[1][20] ^= 1;
        assert!(pad([None, None, Some(other)]).0.is_err());
        let mut mouse = pad([None, None, None]).0.unwrap();
        let image = mouse.read_image().unwrap();
        assert_eq!(mouse.options(&image).len(), 1);
    }

    #[test]
    fn the_curves_stay_in_range() {
        for shape in &SHAPES {
            for step in 0..=STEPS {
                assert!(shape.at(step).iter().all(|point| *point >= 1));
            }
        }
        assert_eq!(SHAPES[2].at(5)[1], 57 - 17);
    }
}
