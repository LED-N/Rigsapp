//! Incott's mice (Ghero, G23, G24, Zero): a feature report per question. A setting is asked with
//! the number that writes it, and 0x80 more.

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, role};
use super::field::{Field, kind_of};
use super::{DPI_ACTIVE, DPI_STEP, DPI_STEPS, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const INCOTT: u16 = 0x093A;
pub const USAGE_PAGE: u16 = 0xFF05;
const RECEIVER: u16 = 0x522C;
const CABLE: u16 = 0x622C;

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == INCOTT && matches!(product, RECEIVER | CABLE)
}

pub const REPORT: u8 = 9;
const PAYLOAD: usize = 8;
const READS: u8 = 0x80;

const RATE: u8 = 1;
const STEP: u8 = 2;
const STEPS: u8 = 3;
const SENSOR: u8 = 4;
const CLICKS: u8 = 5;
const BUTTON: u8 = 6;
const RECEIVER_LIGHT: u8 = 8;
/// Only read.
const BATTERY: u8 = 0x0E;
const WHO: u8 = 0x0F;

const MOST_STEPS: usize = 6;

/// The command, then its part: 0 when it has none.
const fn place(command: u8, part: u8) -> u32 {
    u16::from_be_bytes([command, part]) as u32
}

pub struct Incott<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> Incott<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(10),
        }
    }

    fn send(&mut self, payload: &[u8]) -> Result<(), Error> {
        let mut report = [0; 1 + PAYLOAD];
        report[0] = REPORT;
        report[1..=payload.len()].copy_from_slice(payload);
        Ok(self.transport.send_feature(&report)?)
    }

    /// The answer, whole: its report's number, the command, then what it says.
    fn ask(&mut self, payload: &[u8], is_it: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        self.send(payload)?;
        for _ in 0..12 {
            sleep(self.settle);
            let answer = self.transport.read_feature(REPORT)?;
            if answer.len() >= 9 && answer[..2] == [REPORT, payload[0]] && is_it(&answer) {
                return Ok(answer);
            }
        }
        Err(silence())
    }
}

/// These say which part they are about.
fn has_parts(command: u8) -> bool {
    matches!(command, STEP | SENSOR | CLICKS | BUTTON | BATTERY)
}

impl<T: Transport + Send> Link for Incott<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let [.., command, part] = place.to_be_bytes();
        // The steps are read sideways: they are written for both axes.
        let axis = u8::from(command == STEP);
        let answer = self.ask(&[command | READS, part, axis], |answer| {
            (!has_parts(command) || answer[2] == part) && (axis == 0 || answer[8] == axis)
        })?;
        let from = if has_parts(command) { 3 } else { 2 };
        Ok(answer[from..from + len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let [.., command, part] = place.to_be_bytes();
        if !matches!(command, RATE | STEP | STEPS | SENSOR | CLICKS | BUTTON | RECEIVER_LIGHT) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        let mut payload = vec![command];
        if has_parts(command) {
            payload.push(part);
        }
        payload.extend(bytes);
        self.send(&payload)?;
        sleep(self.settle * 3);
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let percent = self.ask(&[BATTERY | READS, 1], |answer| answer[2] == 1)?[6];
        Ok((percent <= 100).then_some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            // It does not say more.
            charging: Charging::Discharging,
            raw: [percent, 0, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Incott<T>, product: u16) -> Result<SmallMouse, Error> {
    let who = link.ask(&[WHO | READS], |_| true)?;
    let name = match who[3] {
        1 => "Ghero",
        2 => "G23",
        3 => "G24",
        6 => "Zero 29",
        8 | 0x0E => "G23 V2",
        9 => "Zero 39",
        // Its receiver is alone.
        0 => return Err(silence()),
        _ => "Incott",
    };
    let is_best = who[5] == 0xF1 || who[6] == 0xF1;
    let is_wired = product == CABLE;
    let max_rate = if is_wired || who[4] != 2 { 1000 } else { 8000 };
    let layout = Layout {
        maker: "Incott",
        name: if is_best {
            format!("{name} Pro")
        } else {
            name.to_owned()
        },
        fields: fields(is_best, is_wired, max_rate),
        buttons: Some(buttons()),
        has_battery: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(is_best: bool, is_wired: bool, max_rate: i32) -> Vec<Field> {
    let steps = (place(STEPS, 0), 2);
    let numbers: Vec<(u8, i32)> = (0..MOST_STEPS as u8)
        .map(|index| (index, i32::from(index) + 1))
        .collect();
    let mut fields = vec![
        Field::range(DPI_STEPS, steps, 0, (1, MOST_STEPS as i32, 1), 1),
        Field::codes(DPI_ACTIVE, steps, 1, &numbers),
    ];
    fields.extend((0..MOST_STEPS as u8).map(|index| {
        Field::new(
            format!("{DPI_STEP}{}", index + 1),
            OptionKind::Range {
                min: 50,
                max: if is_best { 45_000 } else { 32_000 },
                step: 50,
            },
            (place(STEP, index), 2),
            |bytes| Some((i32::from(u16::from_le_bytes([bytes[0], bytes[1]])) + 1) * 50),
            |bytes, dpi| {
                let count = u16::try_from(dpi / 50 - 1).ok()?;
                bytes[..2].copy_from_slice(&count.to_le_bytes());
                Some(())
            },
        )
    }));
    let rates = [(3, 125), (2, 250), (1, 500), (0, 1000), (6, 2000), (5, 4000), (4, 8000)];
    let rates: Vec<(u8, i32)> = rates.into_iter().filter(|(_, rate)| *rate <= max_rate).collect();
    fields.push(Field::codes("report-rate", (place(RATE, 0), 1), 0, &rates));
    let lifts: &[(u8, i32)] = if is_best {
        &[(2, 7), (0, 10), (1, 20)]
    } else {
        &[(0, 10), (1, 20)]
    };
    fields.push(Field::codes("lift-off-mm", (place(SENSOR, 1), 1), 0, lifts));
    fields.push(Field::codes(
        "sensor-mode",
        (place(SENSOR, 5), 1),
        0,
        &[(0, 0), (2, 1), (1, 2)],
    ));
    for (id, part) in [("ripple-control", 2), ("angle-snapping", 3), ("motion-sync", 4)] {
        fields.push(Field::switch(id, (place(SENSOR, part), 1), 0));
    }
    fields.push(Field::range("debounce", (place(CLICKS, 1), 1), 0, (0, 30, 1), 1));
    fields.push(Field::new(
        "auto-sleep",
        OptionKind::Range {
            min: 10,
            max: 900,
            step: 10,
        },
        (place(CLICKS, 3), 2),
        |bytes| Some(i32::from(u16::from_le_bytes([bytes[0], bytes[1]]))),
        |bytes, seconds| {
            bytes[..2].copy_from_slice(&u16::try_from(seconds).ok()?.to_le_bytes());
            Some(())
        },
    ));
    if !is_wired {
        let shows = [(0, 0), (1, 1), (2, 2)];
        let mut light = Field::codes("receiver-shows", (place(RECEIVER_LIGHT, 0), 1), 0, &shows);
        light.kind = kind_of(&shows);
        fields.push(light);
    }
    fields
}

fn buttons() -> Buttons {
    let list = [
        (role::LEFT, Remap::Mouse(1)),
        (role::RIGHT, Remap::Mouse(2)),
        (role::MIDDLE, Remap::Mouse(3)),
        (role::BACK, Remap::Mouse(4)),
        (role::FORWARD, Remap::Mouse(5)),
        (role::DPI, Remap::Special(Special::DpiCycle)),
    ];
    Buttons {
        list: (0..)
            .zip(list)
            .map(|(index, (role, own))| Button {
                role,
                place: place(BUTTON, index),
                len: 4,
                at: 0,
                own,
            })
            .collect(),
        decode: |record| {
            Some(match *record.get(..4)? {
                [1, 0, 0xF0, 0] => Remap::Mouse(1),
                [1, 0, 0xF1, 0] => Remap::Mouse(2),
                [1, 0, 0xF2, 0] => Remap::Mouse(3),
                [1, 0, 0xF3, 0] => Remap::Mouse(4),
                [1, 0, 0xF4, 0] => Remap::Mouse(5),
                [7, 0, 3, 0] => Remap::Special(Special::DpiCycle),
                [7, 0, 1, 0] => Remap::Special(Special::DpiUp),
                [7, 0, 2, 0] => Remap::Special(Special::DpiDown),
                [3, 0, low, high] => Remap::Media(u16::from_le_bytes([low, high])),
                [0x80, usage, 0, 0] => Remap::Key { usage, modifiers: 0 },
                [0, 0, 0, 0] => Remap::Nothing,
                [0, modifiers, usage, 0] => Remap::Key { usage, modifiers },
                _ => return None,
            })
        },
        encode: |job| {
            Some(match job {
                Remap::Mouse(button @ 1..=5) => vec![1, 0, 0xEF + button, 0],
                Remap::Special(Special::DpiCycle) => vec![7, 0, 3, 0],
                Remap::Special(Special::DpiUp) => vec![7, 0, 1, 0],
                Remap::Special(Special::DpiDown) => vec![7, 0, 2, 0],
                Remap::Media(usage) => {
                    let [low, high] = usage.to_le_bytes();
                    vec![3, 0, low, high]
                }
                Remap::Key { usage, modifiers: 0 } => vec![0x80, usage, 0, 0],
                Remap::Key { usage, modifiers } => vec![0, modifiers, usage, 0],
                Remap::Nothing => vec![0; 4],
                _ => return None,
            })
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use std::collections::HashMap;

    type Mouse = HashMap<(u8, u8), Vec<u8>>;

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (9, REPORT));
        let command = report[1] & !READS;
        let part = if has_parts(command) { report[2] } else { 0 };
        let first = if has_parts(command) { 3 } else { 2 };
        let value = mouse.get_mut(&(command, part)).expect("a known command");
        if report[1] & READS == 0 {
            assert!(!matches!(command, BATTERY | WHO));
            let len = value.len();
            value.copy_from_slice(&report[first..first + len]);
            return None;
        }
        let mut reply = vec![0; 64];
        reply[..first].copy_from_slice(&report[..first]);
        reply[first..first + value.len()].copy_from_slice(value);
        if command == STEP {
            reply[8] = report[3];
        }
        Some(reply)
    }

    #[test]
    fn an_incott_is_read_and_changed() {
        let mut state: Mouse = HashMap::from([
            ((WHO, 0), vec![1, 8, 2, 0xF1, 0]),
            ((BATTERY, 1), vec![0, 0, 0, 58]),
            ((RATE, 0), vec![0]),
            ((STEPS, 0), vec![2, 1]),
            ((SENSOR, 1), vec![2]),
            ((SENSOR, 2), vec![0]),
            ((SENSOR, 3), vec![0]),
            ((SENSOR, 4), vec![1]),
            ((SENSOR, 5), vec![2]),
            ((CLICKS, 1), vec![3]),
            ((CLICKS, 3), vec![60, 0]),
            ((RECEIVER_LIGHT, 0), vec![1]),
        ]);
        for index in 0..6 {
            state.insert((STEP, index), (u16::from(index) * 8 + 7).to_le_bytes().to_vec());
            state.insert((BUTTON, index), vec![1, 0, 0xF0 + index, 0]);
        }
        state.insert((BUTTON, 5), vec![7, 0, 3, 0]);
        let fake = Answering::new(state, answer);
        let mut link = Incott::new(fake.clone());
        link.settle = Duration::ZERO;
        let mut mouse = connect(link, RECEIVER).unwrap();
        assert_eq!(mouse.name(), "G23 V2 Pro");
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(58));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-active", 2),
            ("dpi-step-2", 800),
            ("report-rate", 1000),
            ("lift-off-mm", 7),
            ("sensor-mode", 1),
            ("auto-sleep", 60),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("dpi-step-3", 45_000.into()).unwrap();
        mouse.set_option("report-rate", 8000.into()).unwrap();
        mouse.set_option("auto-sleep", 600.into()).unwrap();
        mouse
            .remap(role::DPI, Some(Remap::Key { usage: 6, modifiers: 1 }))
            .unwrap();
        let state = fake.state();
        assert_eq!((state[&(STEPS, 0)][0], state[&(RATE, 0)][0]), (3, 4));
        assert_eq!(
            (state[&(STEP, 2)].as_slice(), state[&(CLICKS, 3)].as_slice()),
            (&[131, 3][..], &[88, 2][..])
        );
        assert_eq!(state[&(BUTTON, 5)], [0, 1, 6, 0]);
    }
}
