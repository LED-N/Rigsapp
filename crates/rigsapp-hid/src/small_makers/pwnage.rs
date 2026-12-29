//! Pwnage's recent mice (StormBreaker, Trinity CF): the frames of [`super::paged`], where every
//! setting comes after a profile.

use std::time::Duration;

use super::field::{Field, Steps};
use super::paged::{DATA, Frames, READS, paged, split};
use super::{DPI_ACTIVE, Layout, Link, SmallMouse};
use crate::battery::BatteryStatus;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const PWNAGE: u16 = 0x3662;

const PROFILE: u8 = 1;

/// Their number by cable, then by their receiver.
const MODELS: [(u16, u16, &str); 3] = [
    (0x2001, 0x2002, "StormBreaker V2"),
    (0x2003, 0x2004, "StormBreaker Max CF"),
    (0x2005, 0x2006, "Trinity CF"),
];

fn name(product: u16) -> Option<&'static str> {
    MODELS
        .iter()
        .find(|(cable, receiver, _)| [*cable, *receiver].contains(&product))
        .map(|(.., name)| *name)
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == PWNAGE && name(product).is_some()
}

const SLEEP: u32 = paged(0, 7);
const DEBOUNCE: u32 = paged(0, 8);
const RATE: u32 = paged(1, 0);
const STEPS: u32 = paged(1, 1);
const ACTIVE_STEP: u32 = paged(1, 2);
const ANGLE_SNAPPING: u32 = paged(1, 4);
const LIFT: u32 = paged(1, 8);
const MOTION_SYNC: u32 = paged(1, 9);
const RIPPLE: u32 = paged(1, 10);
/// All that is ever written.
const WRITTEN: [u32; 9] = [
    SLEEP,
    DEBOUNCE,
    RATE,
    STEPS,
    ACTIVE_STEP,
    ANGLE_SNAPPING,
    LIFT,
    MOTION_SYNC,
    RIPPLE,
];

const MOST_STEPS: usize = 6;
const STEPS_LEN: usize = 1 + 4 * MOST_STEPS;

pub struct Pwnage<T: Transport>(Frames<T>);

impl<T: Transport> Pwnage<T> {
    pub fn new(transport: T) -> Self {
        Self(Frames::new(transport, Duration::from_millis(20)))
    }
}

/// The page and the command of a place, and how long it says its data is.
fn said(place: u32) -> (u8, u8, u8) {
    let (page, command) = split(place);
    (page, command, if place == SLEEP { 3 } else { 2 })
}

impl<T: Transport + Send> Link for Pwnage<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let (page, command, said) = said(place);
        let answer = self.0.ask(page, command | READS, said, &[PROFILE])?;
        // After the profile.
        Ok(answer[DATA + 1..DATA + 1 + len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if !WRITTEN.contains(&place) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        let (page, command, said) = said(place);
        let (said, bytes) = match place {
            STEPS => {
                let len = 4 * usize::from(bytes[0]).min(MOST_STEPS);
                (2 + len as u8, &bytes[..=len])
            }
            DEBOUNCE => (3, bytes),
            _ => (said, bytes),
        };
        self.0
            .ask(page, command, said, &[&[PROFILE], bytes].concat())
            .map(|_| ())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.0.battery().map(Some)
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Pwnage<T>, product: u16) -> Result<SmallMouse, Error> {
    let name = name(product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    link.battery()?;
    let layout = Layout {
        maker: "Pwnage",
        name: name.to_owned(),
        fields: fields(),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const RATES: [(u8, i32); 8] = [
    (0x08, 125),
    (0x04, 250),
    (0x02, 500),
    (0x01, 1000),
    (0x20, 2000),
    (0x40, 4000),
    (0x80, 8000),
    // Read from some.
    (0x10, 1000),
];

fn fields() -> Vec<Field> {
    let steps = Steps {
        whole: (STEPS, STEPS_LEN),
        count: 0,
        first: 1,
        stride: 4,
        x: 0,
        has_y: true,
        is_big_endian: true,
        most: MOST_STEPS,
        range: (50, 30_000, 50),
    };
    let mut fields = steps.fields();
    fields.extend([
        Field::codes(
            DPI_ACTIVE,
            (ACTIVE_STEP, 1),
            0,
            &[(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)],
        ),
        Field::codes("report-rate", (RATE, 1), 0, &RATES),
        Field::codes("lift-off", (LIFT, 1), 0, &[(0, 1), (1, 2), (2, 3)]),
        Field::range("debounce", (DEBOUNCE, 1), 0, (0, 30, 1), 1),
        Field::switch("motion-sync", (MOTION_SYNC, 1), 0),
        Field::switch("angle-snapping", (ANGLE_SNAPPING, 1), 0),
        Field::switch("ripple-control", (RIPPLE, 1), 0),
        Field::new(
            "auto-sleep",
            OptionKind::Choice(vec![30, 60, 120, 180, 300, 600]),
            (SLEEP, 2),
            |bytes| Some(u16::from_be_bytes([bytes[0], bytes[1]]).into()),
            |bytes, seconds| {
                bytes.copy_from_slice(&u16::try_from(seconds).ok()?.to_be_bytes());
                Some(())
            },
        ),
    ]);
    fields
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::number_of;
    use super::super::paged::held::{Held, answer};
    use super::*;
    use crate::battery::{BatteryLevel, Charging};
    use crate::fake::Answering;

    #[test]
    fn a_mouse_is_read_and_changed() {
        let mut steps = vec![2, 0x03, 0x20, 0x03, 0x20, 0x06, 0x40, 0x06, 0x40];
        steps.resize(STEPS_LEN, 0);
        let places = BTreeMap::from([
            ((0, 3), vec![1, 80]),
            ((0, 7), vec![0, 60]),
            ((0, 8), vec![2]),
            ((1, 0), vec![0x40]),
            ((1, 1), steps),
            ((1, 2), vec![2]),
            ((1, 4), vec![0]),
            ((1, 8), vec![1]),
            ((1, 9), vec![1]),
            ((1, 10), vec![0]),
        ]);
        let held = Held {
            places,
            bare: vec![(0, 3)],
            ..Held::default()
        };
        let fake = Answering::new(held, answer);
        let mut link = Pwnage::new(fake.clone());
        link.0.settle = Duration::ZERO;
        let mut mouse = connect(link, 0x2006).unwrap();
        assert_eq!(mouse.name(), "Trinity CF");
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-active", 2),
            ("dpi-step-2", 1600),
            ("report-rate", 4000),
            ("auto-sleep", 60),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi-steps", 1.into()).unwrap();
        assert_eq!(fake.state().places[&(1, 2)], [1]);
        mouse.set_option("dpi-steps", 2.into()).unwrap();
        mouse.set_option("debounce", 6.into()).unwrap();
        assert_eq!(
            fake.state().places[&(1, 1)][..9],
            [2, 3, 0x20, 3, 0x20, 3, 0x20, 3, 0x20]
        );
        assert_eq!(fake.state().places[&(0, 8)], [6]);
        let battery = mouse.battery().unwrap().unwrap();
        assert_eq!(
            (battery.level, battery.charging),
            (BatteryLevel::Percent(80), Charging::Charging)
        );
    }
}
