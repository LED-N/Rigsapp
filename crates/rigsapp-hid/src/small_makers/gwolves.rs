//! G-Wolves' mice from before their recent ones (which are in [`super::compx`] and
//! [`super::compx_pages`]): a 64-byte feature report with two ways to ask, `[0, 0, 2, length,
//! page, command, …]` for some settings and `[0, length, command, by receiver, …]` for the
//! others. A command reads with its high bit set.

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, role};
use super::compx::G_WOLVES;
use super::field::{Field, Steps};
use super::{DPI_ACTIVE, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

const FRAME: usize = 64;
const READS: u8 = 0x80;
const DONE: u8 = 0xA1;
const PROFILE: u8 = 1;

struct Model {
    name: &'static str,
    /// Its number by its cable, then by its receivers.
    cable: u16,
    receivers: &'static [u16],
    /// Can be lifted by 0.7 mm only.
    is_low: bool,
}

const fn model(name: &'static str, cable: u16, receivers: &'static [u16], is_low: bool) -> Model {
    Model {
        name,
        cable,
        receivers,
        is_low,
    }
}

const MODELS: [Model; 19] = [
    model("VUK", 0x3908, &[0x3917], true),
    model("HT-S2", 0x7904, &[0x7913], false),
    model("HT-S2 Pro", 0x7908, &[0x7917], true),
    model("Fenrir Max", 0x3708, &[0x3717], true),
    model("Fenrir", 0x3508, &[0x3517], true),
    model("HTS Ultra", 0x5308, &[0x5317], true),
    model("HTR", 0x7704, &[0x7713], false),
    model("HTR Pro", 0x7708, &[0x7717], false),
    model("HSK Pro", 0x5808, &[0x5817, 0x5807], false),
    model("HSK Lite", 0x7204, &[0x7203], false),
    model("HSK Plus", 0x5908, &[0x5917, 0x5907], false),
    model("HTX Mini", 0x2708, &[0x2717], false),
    model("HTS Plus", 0x5408, &[0x5417, 0x5407], false),
    model("HTX", 0x5708, &[0x5717, 0x5707], false),
    model("HSK Pro ACE", 0x5804, &[0x5803], false),
    model("HTS Plus ACE", 0x5404, &[0x5403], false),
    model("HTX ACE", 0x5704, &[0x5703], false),
    model("HSK Plus ACE", 0x5904, &[0x5903], false),
    model("HT-S ACE", 0x001A, &[0x00AA], false),
];

fn find(product: u16) -> Option<&'static Model> {
    MODELS
        .iter()
        .find(|model| model.cable == product || model.receivers.contains(&product))
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == G_WOLVES && find(product).is_some()
}

/// The fastest through this cable or receiver.
fn fastest(product: u16) -> i32 {
    match (
        find(product).is_some_and(|model| model.cable == product),
        product & 0xFF,
    ) {
        (true, _) | (_, 0x03 | 0xAA) => 1000,
        (_, 0x07) => 4000,
        _ => 8000,
    }
}

/// A place: the page and the command that writes, for the first way to ask.
const fn paged(page: u8, command: u8) -> u32 {
    0x10000 | (page as u32) << 8 | command as u32
}

const SLEEP: u32 = paged(0, 7);
const STEPS: u32 = paged(1, 1);
const ACTIVE_STEP: u32 = paged(1, 2);
const RATE: u32 = 0x02;
const BUTTONS: u32 = 0x04;
const DEBOUNCE: u32 = 0x05;
const LIFT: u32 = 0x06;
const ANGLE_SNAPPING: u32 = 0x07;
const MOTION_SYNC: u32 = 0x11;
/// Only read.
const BATTERY: u8 = 0x8F;

const MOST_STEPS: usize = 7;
const STEPS_LEN: usize = 1 + 4 * MOST_STEPS;
/// Six buttons, `[action, 1, …]` each.
const RECORD: usize = 6;
const BUTTONS_LEN: usize = 6 * RECORD;

/// How long each says it is, when it is not what is written.
fn said_len(place: u32) -> Option<u8> {
    match place {
        SLEEP => Some(3),
        RATE | ACTIVE_STEP => Some(2),
        DEBOUNCE => Some(5),
        STEPS => Some(30),
        BUTTONS => Some(BUTTONS_LEN as u8),
        LIFT | ANGLE_SNAPPING | MOTION_SYNC => Some(1),
        _ => None,
    }
}

pub struct GWolves<T: Transport> {
    transport: T,
    by_receiver: bool,
    settle: Duration,
}

impl<T: Transport> GWolves<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            by_receiver: find(product).is_some_and(|model| model.cable != product),
            settle: Duration::from_millis(20),
        }
    }

    /// The answer, whole: its data is where the request had its own.
    fn ask(&mut self, frame: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = [0; 1 + FRAME];
        report[1..=frame.len()].copy_from_slice(frame);
        let echo = if frame[1] == 0 { 5 } else { 2 };
        for attempt in 0..6 {
            self.transport.send_feature(&report)?;
            for _ in 0..if attempt < 3 { 3 } else { 10 } {
                sleep(self.settle);
                let mut answer = self.transport.read_feature(0)?;
                if answer.len() > FRAME {
                    answer.remove(0);
                }
                if answer.len() == FRAME && answer[0] == DONE && answer[echo] == frame[echo] {
                    return Ok(answer);
                }
            }
        }
        Err(silence())
    }

    fn ask_place(&mut self, place: u32, reads: bool, data: &[u8]) -> Result<Vec<u8>, Error> {
        let len =
            said_len(place).ok_or_else(|| Error::Refused("this command is never sent to this mouse".to_owned()))?;
        let [_, is_paged, page, command] = place.to_be_bytes();
        let command = if reads { command | READS } else { command };
        let head = if is_paged == 1 {
            vec![0, 0, 2, len, page, command]
        } else {
            vec![0, len, command, u8::from(self.by_receiver)]
        };
        let start = head.len();
        let mut answer = self.ask(&[head.as_slice(), data].concat())?;
        Ok(answer.split_off(start))
    }
}

impl<T: Transport + Send> Link for GWolves<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let mut answer = match place {
            STEPS => self.ask_place(place, true, &[PROFILE, MOST_STEPS as u8])?.split_off(1),
            ACTIVE_STEP => self.ask_place(place, true, &[PROFILE])?.split_off(1),
            _ => self.ask_place(place, true, &[])?,
        };
        answer.truncate(len);
        Ok(answer)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let data = match place {
            STEPS => [&[PROFILE], &bytes[..1 + 4 * usize::from(bytes[0]).min(MOST_STEPS)]].concat(),
            ACTIVE_STEP => vec![PROFILE, bytes[0]],
            _ => bytes.to_vec(),
        };
        self.ask_place(place, false, &data).map(|_| ())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let answer = self.ask(&[0, 2, BATTERY, u8::from(self.by_receiver)])?;
        let (charging, percent) = (answer[4], answer[5]);
        Ok(Some(BatteryStatus {
            feature: 0,
            level: if percent <= 100 {
                BatteryLevel::Percent(percent)
            } else {
                BatteryLevel::Unknown
            },
            charging: if charging == 1 {
                Charging::Charging
            } else {
                Charging::Discharging
            },
            raw: [charging, percent, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: GWolves<T>, product: u16) -> Result<SmallMouse, Error> {
    let model = find(product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    link.battery()?;
    let layout = Layout {
        maker: "G-Wolves",
        name: model.name.to_owned(),
        fields: fields(model, fastest(product)),
        buttons: Some(buttons()),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const RATES: [(u8, i32); 7] = [
    (0x08, 125),
    (0x04, 250),
    (0x02, 500),
    (0x01, 1000),
    (0x20, 2000),
    (0x40, 4000),
    (0x80, 8000),
];

fn fields(model: &Model, fastest: i32) -> Vec<Field> {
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
    let mut fields = steps.fields();
    let numbers: Vec<(u8, i32)> = (1..=MOST_STEPS as u8).map(|step| (step, step.into())).collect();
    fields.push(Field::codes(DPI_ACTIVE, (ACTIVE_STEP, 1), 0, &numbers));
    let rates: Vec<(u8, i32)> = RATES.into_iter().filter(|(_, rate)| *rate <= fastest).collect();
    fields.push(Field::codes("report-rate", (RATE, 1), 0, &rates));
    let heights = [(7, 7), (1, 10), (2, 20)];
    let heights = &heights[usize::from(!model.is_low)..];
    fields.push(Field::codes("lift-off-mm", (LIFT, 1), 0, heights));
    for (at, id) in ["debounce", "debounce-release", "press-pause", "release-pause"]
        .into_iter()
        .enumerate()
    {
        fields.push(Field::range(id, (DEBOUNCE, 4), at, (0, 80, 1), 1));
    }
    fields.push(Field::switch("motion-sync", (MOTION_SYNC, 1), 0));
    fields.push(Field::switch("angle-snapping", (ANGLE_SNAPPING, 1), 0));
    fields.push(Field::new(
        "auto-sleep",
        OptionKind::Choice(vec![0, 30, 60, 120, 180, 300, 600]),
        (SLEEP, 2),
        |bytes| {
            let seconds = u16::from_be_bytes([bytes[0], bytes[1]]);
            Some(if seconds >= 0xFF00 { 0 } else { seconds.into() })
        },
        |bytes, seconds| {
            let seconds = if seconds == 0 {
                u16::MAX
            } else {
                u16::try_from(seconds).ok()?
            };
            bytes.copy_from_slice(&seconds.to_be_bytes());
            Some(())
        },
    ));
    fields
}

const JOBS: [(u8, Remap); 9] = [
    (1, Remap::Mouse(1)),
    (2, Remap::Mouse(2)),
    (3, Remap::Mouse(3)),
    (4, Remap::Mouse(4)),
    (5, Remap::Mouse(5)),
    (8, Remap::Nothing),
    (9, Remap::Special(Special::DpiUp)),
    (10, Remap::Special(Special::DpiDown)),
    (11, Remap::Special(Special::DpiCycle)),
];

fn buttons() -> Buttons {
    let own = [role::LEFT, role::RIGHT, role::MIDDLE, role::BACK, role::FORWARD];
    Buttons {
        list: own
            .into_iter()
            .enumerate()
            .map(|(index, role)| Button {
                role,
                place: BUTTONS,
                len: BUTTONS_LEN,
                at: RECORD * index,
                own: Remap::Mouse(role),
            })
            .collect(),
        // A key or a macro is of another kind than 1; some say 0 for 1.
        decode: |record| {
            let job = JOBS.iter().find(|(code, _)| *code == record[0])?;
            (record[1] <= 1).then_some(job.1)
        },
        encode: |job| {
            let (code, _) = JOBS.iter().find(|(_, known)| *known == job)?;
            Some(vec![*code, 1, 0, 0, 0, 0])
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    /// What each command holds.
    type Held = BTreeMap<(u8, u8), Vec<u8>>;

    fn answer(held: &mut Held, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0], report[1]), (65, 0, 0));
        let frame = &report[1..];
        let is_paged = frame[1] == 0;
        let (key, start) = if is_paged {
            ((frame[4] + 1, frame[5]), 6)
        } else {
            ((0, frame[2]), 4)
        };
        // The profile stays in front.
        let start = if matches!(key, (2, _)) { start + 1 } else { start };
        let mut reply = frame.to_vec();
        reply[0] = DONE;
        if key.1 & READS == 0 {
            let len = held[&key].len();
            held.insert(key, frame[start..start + len].to_vec());
        } else {
            let bytes = &held[&(key.0, key.1 & 0x7F)];
            reply[start..start + bytes.len()].copy_from_slice(bytes);
        }
        Some(reply)
    }

    fn open(product: u16) -> (SmallMouse, Answering<Held>) {
        let mut steps = vec![2, 0x03, 0x20, 0x03, 0x20, 0x06, 0x40, 0x06, 0x40];
        steps.resize(STEPS_LEN, 0);
        let mut records = vec![0; BUTTONS_LEN];
        for (index, code) in [1, 2, 3, 4, 5].into_iter().enumerate() {
            records[RECORD * index] = code;
        }
        let held = Held::from([
            ((2, 1), steps),
            ((2, 2), vec![2]),
            ((1, 7), vec![0, 60]),
            ((0, 2), vec![0x40]),
            ((0, 4), records),
            ((0, 5), vec![4, 0, 0, 0]),
            ((0, 6), vec![1]),
            ((0, 7), vec![0]),
            ((0, 0x11), vec![1]),
            ((0, 0x0F), vec![0, 70]),
        ]);
        let fake = Answering::new(held, answer);
        let mut link = GWolves::new(fake.clone(), product);
        link.settle = Duration::ZERO;
        (connect(link, product).unwrap(), fake)
    }

    #[test]
    fn a_mouse_is_read_and_changed() {
        let (mut mouse, fake) = open(0x5807);
        assert_eq!(mouse.name(), "HSK Pro");
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            (DPI_ACTIVE, Some(2)),
            ("dpi-step-2", Some(1600)),
            ("dpi-step-3", None),
            ("report-rate", Some(4000)),
            ("lift-off-mm", Some(10)),
            ("debounce", Some(4)),
            ("auto-sleep", Some(60)),
        ] {
            assert_eq!(number_of(&options, id), value, "{id}");
        }
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("dpi-step-3", 400.into()).unwrap();
        assert_eq!(fake.state()[&(2, 1)][9..13], [1, 0x90, 1, 0x90]);
        mouse.set_option("report-rate", 2000.into()).unwrap();
        assert!(mouse.set_option("report-rate", 8000.into()).is_err());
        mouse.remap(4, Some(Remap::Special(Special::DpiCycle))).unwrap();
        assert_eq!(fake.state()[&(0, 4)][18..20], [11, 1]);
        assert_eq!(fake.state()[&(0, 4)][24], 5);
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(70));
    }
}
