//! The first MCHOSE A5 Pro Max: the frames of [`super::paged`], where only the DPI and the
//! debounce time belong to a profile.

use std::time::Duration;

use super::field::{Field, Steps};
use super::paged::{DATA, Frames, READS, paged, split};
use super::{DPI_ACTIVE, Layout, Link, PROFILE, SmallMouse};
use crate::battery::BatteryStatus;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const VENDOR: u16 = 0x2023;
const CABLE: u16 = 0xF019;
/// The usual receiver, and the faster one.
const RECEIVERS: [u16; 2] = [0xF013, 0xF015];
pub const USAGE_PAGE: u16 = 0xFFFF;

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == VENDOR && (product == CABLE || RECEIVERS.contains(&product))
}

const PROFILE_IN_USE: u32 = paged(0, 5);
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
const WRITTEN: [u32; 10] = [
    PROFILE_IN_USE,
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

/// Each profile has its own.
fn is_by_profile(place: u32) -> bool {
    matches!(place, STEPS | ACTIVE_STEP | DEBOUNCE)
}

pub struct MchoseA5<T: Transport>(Frames<T>);

impl<T: Transport> MchoseA5<T> {
    pub fn new(transport: T) -> Self {
        Self(Frames::new(transport, Duration::from_millis(30)))
    }

    fn profile(&mut self) -> Result<u8, Error> {
        let (page, command) = split(PROFILE_IN_USE);
        // A new one says 0 for the first.
        Ok(self.0.ask(page, command | READS, 1, &[])?[DATA].max(1))
    }
}

impl<T: Transport + Send> Link for MchoseA5<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let (page, command) = split(place);
        if place == PROFILE_IN_USE {
            return Ok(vec![self.profile()?]);
        }
        if !is_by_profile(place) {
            let answer = self.0.ask(page, command | READS, len as u8, &[])?;
            return Ok(answer[DATA..DATA + len].to_vec());
        }
        let profile = self.profile()?;
        let answer = if place == STEPS {
            self.0.ask(page, command | READS, 10, &[profile, MOST_STEPS as u8])?
        } else {
            self.0.ask(page, command | READS, 2, &[profile])?
        };
        Ok(answer[DATA + 1..DATA + 1 + len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if !WRITTEN.contains(&place) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        let mut data = Vec::new();
        if is_by_profile(place) {
            data.push(self.profile()?);
        }
        data.extend_from_slice(if place == STEPS {
            &bytes[..=4 * usize::from(bytes[0]).min(MOST_STEPS)]
        } else {
            bytes
        });
        let (page, command) = split(place);
        self.0.ask(page, command, data.len() as u8, &data).map(|_| ())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.0.battery().map(Some)
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: MchoseA5<T>, product: u16) -> Result<SmallMouse, Error> {
    link.0.battery()?;
    let layout = Layout {
        maker: "MCHOSE",
        name: "A5 Pro Max".to_owned(),
        fields: fields(product == CABLE),
        has_battery: true,
        probes: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(by_cable: bool) -> Vec<Field> {
    let steps = Steps {
        whole: (STEPS, STEPS_LEN),
        count: 0,
        first: 1,
        stride: 4,
        x: 0,
        has_y: true,
        is_big_endian: true,
        most: MOST_STEPS,
        range: (50, 26_000, 50),
    };
    // By cable, it does not take the third.
    let rates: Vec<(u8, i32)> = [(8, 125), (4, 250), (2, 500), (1, 1000)]
        .into_iter()
        .filter(|(_, rate)| !by_cable || *rate != 250)
        .collect();
    let mut fields = vec![Field::codes(PROFILE, (PROFILE_IN_USE, 1), 0, &[(1, 1), (2, 2), (3, 3)])];
    fields.extend(steps.fields());
    fields.extend([
        Field::codes(
            DPI_ACTIVE,
            (ACTIVE_STEP, 1),
            0,
            &[(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)],
        ),
        Field::codes("report-rate", (RATE, 1), 0, &rates),
        Field::codes("lift-off", (LIFT, 1), 0, &[(1, 1), (2, 3)]),
        Field::range("debounce", (DEBOUNCE, 1), 0, (0, 15, 1), 1),
        Field::switch("motion-sync", (MOTION_SYNC, 1), 0),
        Field::switch("angle-snapping", (ANGLE_SNAPPING, 1), 0),
        Field::switch("ripple-control", (RIPPLE, 1), 0),
        Field::new(
            "auto-sleep",
            OptionKind::Choice(vec![0, 60, 120, 300, 600, 900, 1800]),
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
    use crate::fake::Answering;

    #[test]
    fn a_mouse_is_read_and_changed() {
        let mut steps = vec![2, 0x03, 0x20, 0x03, 0x20, 0x06, 0x40, 0x06, 0x40];
        steps.resize(STEPS_LEN, 0);
        let places = BTreeMap::from([
            ((0, 3), vec![0, 80]),
            ((0, 5), vec![0]),
            ((0, 7), vec![1, 0x2C]),
            ((0, 8), vec![2]),
            ((1, 0), vec![1]),
            ((1, 1), steps),
            ((1, 2), vec![2]),
            ((1, 4), vec![0]),
            ((1, 8), vec![1]),
            ((1, 9), vec![1]),
            ((1, 10), vec![0]),
        ]);
        let bare = places
            .keys()
            .copied()
            .filter(|&(page, command)| !is_by_profile(paged(page, command)))
            .collect();
        let fake = Answering::new(
            Held {
                places,
                bare,
                ..Held::default()
            },
            answer,
        );
        let mut link = MchoseA5::new(fake.clone());
        link.0.settle = Duration::ZERO;
        let mut mouse = connect(link, 0xF013).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", 1),
            ("dpi-active", 2),
            ("dpi-step-2", 1600),
            ("report-rate", 1000),
            ("auto-sleep", 300),
            ("lift-off", 1),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("report-rate", 500.into()).unwrap();
        mouse.set_option("dpi-step-2", 3200.into()).unwrap();
        mouse.set_option("profile", 2.into()).unwrap();
        mouse.set_option("debounce", 6.into()).unwrap();
        assert_eq!(
            fake.state().written,
            [
                [1, 1, 0, 2, 0, 0, 0, 0, 0],
                [10, 1, 1, 1, 2, 3, 0x20, 3, 0x20],
                [1, 0, 5, 2, 0, 0, 0, 0, 0],
                [2, 0, 8, 2, 6, 0, 0, 0, 0],
            ]
        );
    }
}
