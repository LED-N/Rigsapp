//! MCHOSE's mice of the V3 generation (A5 V3, A7 V3, K5, K7 V2, R7…): framed commands, each
//! sealed by the exclusive or of its bytes.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::buttons::{Button, Buttons, role};
use super::field::{Field, Steps, degrees, flag};
use super::mchose::{MCHOSE, bits};
use super::{DPI_ACTIVE, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const REPORT: u8 = 0x4D;
const REPORT_LEN: usize = 64;
const TIMEOUT: Duration = Duration::from_millis(1500);

const RECEIVERS: [u16; 3] = [0x1014, 0x1016, 0x1018];

const TWO: &[i32] = &[10, 20];
const THREE: &[i32] = &[7, 10, 20];
/// These are kept with a command of their own.
const FIVE: &[i32] = &[7, 9, 12, 14, 17];

struct Model {
    product: u16,
    name: &'static str,
    max_dpi: i32,
    lifts: &'static [i32],
    max_rate: i32,
}

const fn model(product: u16, name: &'static str, max_dpi: i32, lifts: &'static [i32], max_rate: i32) -> Model {
    Model {
        product,
        name,
        max_dpi,
        lifts,
        max_rate,
    }
}

const MODELS: [Model; 14] = [
    model(0x4035, "A5 V3 Pro", 26_000, TWO, 8000),
    model(0x4026, "A5 V3 Ultra+", 42_000, THREE, 8000),
    model(0x4034, "A5 V3 Ultra+", 50_000, FIVE, 8000),
    model(0x4027, "K7 V2 Pro+", 42_000, THREE, 8000),
    model(0x4028, "K7 V2 Ultra+", 50_000, FIVE, 8000),
    model(0x4030, "A7 V3", 26_000, TWO, 8000),
    model(0x4031, "A7 V3 Pro", 42_000, THREE, 8000),
    model(0x4032, "A7 V3 Pro+", 42_000, THREE, 8000),
    model(0x4033, "A7 V3 Ultra+", 50_000, FIVE, 8000),
    model(0x4037, "K5 Pro", 26_000, TWO, 8000),
    model(0x4038, "K5 Ultra", 50_000, FIVE, 8000),
    model(0x4036, "R7 Ultra", 50_000, FIVE, 8000),
    model(0x402A, "V7", 26_000, TWO, 1000),
    model(0x4029, "G3 V3", 12_000, TWO, 1000),
];

fn find(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.product == product)
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == MCHOSE && (RECEIVERS.contains(&product) || find(product).is_some())
}

/// A place is what reads it; what writes it is 0x100 further.
const BUTTONS: u16 = 1;
const SETTINGS: u16 = 2;
const DPI: u16 = 3;
const LIFT: u16 = 9;
const WRITES: u16 = 0x100;
/// Only read.
const WHO: u16 = 0x0900;

const SETTINGS_LEN: usize = 9;
/// What its maker's program sends after them when it has nothing else.
const REST_LEN: usize = 10;
const MOST_STEPS: usize = 6;
const DPI_LEN: usize = 5 + 2 * MOST_STEPS;
/// The jobs are of different lengths: here, each has the longest's.
const RECORD: usize = 8;
const ORDER: [u8; 6] = [
    role::LEFT,
    role::RIGHT,
    role::MIDDLE,
    role::FORWARD,
    role::BACK,
    role::DPI,
];

pub struct MchoseV3<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> MchoseV3<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(30),
        }
    }

    fn send(&mut self, command: u16, data: &[u8]) -> Result<(), Error> {
        let [low, high] = command.to_le_bytes();
        let mut report = [0; REPORT_LEN];
        report[..6].copy_from_slice(&[REPORT, 1, 1, data.len() as u8, low, high]);
        let end = 8 + data.len();
        report[8..end].copy_from_slice(data);
        report[end] = seal(&report[2..end]);
        Ok(self.transport.write(&report)?)
    }

    fn ask(&mut self, command: u16, data: &[u8]) -> Result<Vec<u8>, Error> {
        for _ in 0..3 {
            self.send(command, data)?;
            let end = Instant::now() + TIMEOUT;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                let Some(answer) = self.transport.read(left)? else {
                    break;
                };
                match open_frame(&answer) {
                    // Its receiver cannot reach it.
                    Some((said, [0xFF])) if said == command => {
                        sleep(self.settle);
                        break;
                    }
                    Some((said, data)) if said == command => return Ok(data.to_vec()),
                    Some((0, [])) => {
                        return Err(Error::Refused(format!("the mouse does not know command {command:X}")));
                    }
                    _ => {}
                }
            }
        }
        Err(silence())
    }

    fn settings(&mut self) -> Result<Vec<u8>, Error> {
        let settings = self.ask(SETTINGS, &[])?;
        if settings.len() < SETTINGS_LEN {
            return Err(Error::Malformed("a short answer"));
        }
        Ok(settings)
    }

    fn profile(&mut self) -> Result<u8, Error> {
        Ok(self.settings()?[0])
    }
}

fn seal(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum ^ byte)
}

/// The command and the data of a report, when it is whole.
fn open_frame(report: &[u8]) -> Option<(u16, &[u8])> {
    let frame = report.strip_prefix(&[REPORT]).unwrap_or(report);
    let [_, sealed, len, low, high, _, _, rest @ ..] = frame else {
        return None;
    };
    let len = usize::from(*len);
    let data = rest.get(..len)?;
    if *sealed == 1 && rest.get(len) != Some(&seal(&frame[1..7 + len])) {
        return None;
    }
    Some((u16::from_le_bytes([*low, *high]), data))
}

/// How many bytes follow a job's kind.
fn width(kind: u8) -> usize {
    match kind {
        0x01 | 0x22 => 3,
        0x23 | 0x24 => 7,
        _ => 2,
    }
}

fn unpack(mut table: &[u8]) -> Option<Vec<u8>> {
    let mut records = Vec::new();
    for role in ORDER {
        let len = 1 + width(*table.first()?);
        let mut record = [0; RECORD];
        record[..len].copy_from_slice(table.get(..len)?);
        // This one's own job is said by nothing at all.
        if role == role::DPI && record[..3] == [0; 3] {
            record[0] = 1;
        }
        records.extend(record);
        table = &table[len..];
    }
    Some(records)
}

impl<T: Transport + Send> Link for MchoseV3<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let mut answer = match place as u16 {
            SETTINGS => self.settings()?,
            BUTTONS => {
                let profile = self.profile()?;
                let table = self.ask(BUTTONS, &[profile, 0, ORDER.len() as u8])?;
                unpack(&table).ok_or(Error::Malformed("a short list of buttons"))?
            }
            command => {
                let profile = self.profile()?;
                self.ask(command, &[profile, 0][..if command == DPI { 2 } else { 1 }])?
            }
        };
        if answer.len() < len {
            return Err(Error::Malformed("a short answer"));
        }
        answer.truncate(len);
        Ok(answer)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let command = place as u16;
        let before = self.settings()?;
        let profile = before[0];
        let data = match command {
            SETTINGS => {
                let rest = if before.len() > SETTINGS_LEN {
                    before[SETTINGS_LEN..].to_vec()
                } else {
                    vec![0; REST_LEN]
                };
                [&[profile], &bytes[1..], &rest].concat()
            }
            // Not in the order in which it is read.
            DPI => [&[profile, bytes[1], bytes[4], bytes[2], bytes[3]], &bytes[5..]].concat(),
            LIFT => vec![profile, bytes[0]],
            BUTTONS => {
                let mut data = vec![profile, 0, ORDER.len() as u8];
                for record in bytes.chunks(RECORD) {
                    data.extend(&record[..=width(record[0])]);
                }
                data
            }
            _ => return Err(Error::Refused("this command is never sent to this mouse".to_owned())),
        };
        self.send(command + WRITES, &data)?;
        sleep(self.settle * 13);
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let who = self.ask(WHO, &[])?;
        let Some([charging, percent]) = who.get(11..13) else {
            return Ok(None);
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent.min(&100).to_owned()),
            charging: if *charging == 0 {
                Charging::Discharging
            } else {
                Charging::Charging
            },
            raw: [*charging, *percent, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: MchoseV3<T>, product: u16) -> Result<SmallMouse, Error> {
    let is_receiver = RECEIVERS.contains(&product);
    let product = if is_receiver {
        let who = link.ask(WHO, &[])?;
        match who.get(2..4) {
            Some([low, high]) => u16::from_le_bytes([*low, *high]),
            _ => return Err(Error::Malformed("a short answer")),
        }
    } else {
        product
    };
    let model = find(product).ok_or_else(|| Error::Refused(format!("an unknown MCHOSE model, {product:04X}")))?;
    link.settings()?;
    let layout = Layout {
        maker: "MCHOSE",
        name: model.name.to_owned(),
        fields: fields(model, if is_receiver { 2 } else { 1 }),
        buttons: Some(buttons()),
        has_battery: true,
        steps_together: true,
        probes: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const RATES: [(u8, i32); 6] = [(0, 125), (2, 500), (3, 1000), (4, 2000), (5, 4000), (6, 8000)];

/// `link`: where the rate of this connection is.
fn fields(model: &Model, link: usize) -> Vec<Field> {
    const SLEEP: usize = 3;
    const NEVER: usize = 4;
    const SENSOR: usize = 5;
    const ANGLE: usize = 6;
    const DEBOUNCE: usize = 7;
    let settings = (SETTINGS.into(), SETTINGS_LEN);
    let steps = Steps {
        whole: (DPI.into(), DPI_LEN),
        count: 2,
        first: 5,
        stride: 2,
        x: 0,
        has_y: false,
        is_big_endian: false,
        most: MOST_STEPS,
        range: (200, model.max_dpi, 50),
    };
    let mut fields = steps.fields();
    let numbers = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6)];
    fields.push(Field::codes(DPI_ACTIVE, (DPI.into(), DPI_LEN), 3, &numbers));
    let rates: Vec<(u8, i32)> = RATES.into_iter().filter(|(_, rate)| *rate <= model.max_rate).collect();
    fields.push(bits("report-rate", settings, link, (0xF0, 4), &rates));
    let lifts: Vec<(u8, i32)> = (0..).zip(model.lifts.iter().copied()).collect();
    fields.push(if model.lifts.len() == FIVE.len() {
        Field::codes("lift-off-mm", (LIFT.into(), 1), 0, &lifts)
    } else {
        bits("lift-off-mm", settings, SENSOR, (0x60, 5), &lifts)
    });
    fields.push(bits(
        "sensor-mode",
        settings,
        SENSOR,
        (0x03, 0),
        &[(0, 0), (1, 1), (2, 2)],
    ));
    fields.push(flag("motion-sync", settings, SENSOR, 0x10));
    fields.push(flag("angle-snapping", settings, SENSOR, 0x08));
    fields.push(flag("ripple-control", settings, SENSOR, 0x04));
    fields.push(flag("glass-mode", settings, SENSOR, 0x80));
    fields.push(degrees(settings, ANGLE, 30));
    // Its maker's program sets both clicks alike.
    fields.push(
        Field::range("debounce", settings, DEBOUNCE, (0, 20, 1), 1)
            .sealed(|bytes| bytes[DEBOUNCE + 1] = bytes[DEBOUNCE]),
    );
    fields.push(Field::new(
        "auto-sleep",
        OptionKind::Choice(vec![0, 60, 120, 180, 300, 600, 1800]),
        settings,
        |bytes| Some(i32::from(bytes[SLEEP]) * 60),
        |bytes, seconds| {
            bytes[SLEEP] = u8::try_from(seconds / 60).ok()?;
            bytes[NEVER] = u8::from(seconds == 0);
            Some(())
        },
    ));
    fields
}

fn buttons() -> Buttons {
    Buttons {
        list: ORDER
            .into_iter()
            .enumerate()
            .map(|(index, role)| Button {
                role,
                place: BUTTONS.into(),
                len: RECORD * ORDER.len(),
                at: RECORD * index,
                own: if role == role::DPI {
                    Remap::Special(Special::DpiCycle)
                } else {
                    Remap::Mouse(role)
                },
            })
            .collect(),
        decode: |record| {
            Some(match *record.get(..4)? {
                [0, bit @ (1 | 2 | 4 | 8 | 16), 0, _] => Remap::Mouse(bit.trailing_zeros() as u8 + 1),
                [1, 0, 0, 0] => Remap::Special(Special::DpiCycle),
                [1, 2, 0, 0] => Remap::Special(Special::DpiUp),
                [1, 3, 0, 0] => Remap::Special(Special::DpiDown),
                [0x11, usage, 0, _] => Remap::Key { usage, modifiers: 0 },
                [0x13, modifiers, usage, _] => Remap::Key { usage, modifiers },
                [0x14, low, high, _] => Remap::Media(u16::from_le_bytes([low, high])),
                [0xFE | 0xFF, ..] => Remap::Nothing,
                _ => return None,
            })
        },
        encode: |job| {
            let start: [u8; 4] = match job {
                Remap::Mouse(button @ 1..=5) => [0, 1 << (button - 1), 0, 0],
                Remap::Special(Special::DpiCycle) => [1, 0, 0, 0],
                Remap::Special(Special::DpiUp) => [1, 2, 0, 0],
                Remap::Special(Special::DpiDown) => [1, 3, 0, 0],
                Remap::Key { usage, modifiers: 0 } => [0x11, usage, 0, 0],
                Remap::Key { usage, modifiers } => [0x13, modifiers, usage, 0],
                Remap::Media(usage) => {
                    let [low, high] = usage.to_le_bytes();
                    [0x14, low, high, 0]
                }
                Remap::Nothing => [0xFE, 0, 0, 0],
                _ => return None,
            };
            let mut record = start.to_vec();
            record.resize(RECORD, 0);
            Some(record)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        settings: Vec<u8>,
        dpi: Vec<u8>,
        lift: u8,
        buttons: Vec<u8>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (REPORT_LEN, REPORT));
        let (command, data) = open_frame(report).expect("a sealed frame");
        let reply = match command {
            WHO => vec![0x37, 0x38, 0x33, 0x40, 3, 0, 0, 0, 0, 0, 1, 0, 81, 0],
            SETTINGS => mouse.settings.clone(),
            DPI => mouse.dpi.clone(),
            LIFT => vec![mouse.lift],
            BUTTONS => mouse.buttons.clone(),
            0x0102 => {
                mouse.settings.copy_from_slice(data);
                return None;
            }
            0x0103 => {
                let [profile, axis, has_y, count, active, steps @ ..] = data else {
                    panic!()
                };
                mouse.dpi = [&[*profile, *axis, *count, *active, *has_y], steps].concat();
                return None;
            }
            0x0109 => {
                mouse.lift = data[1];
                return None;
            }
            0x0101 => {
                assert_eq!(data[..3], [1, 0, 6]);
                mouse.buttons = data[3..].to_vec();
                return None;
            }
            command => panic!("{command:X}"),
        };
        let mut frame = [
            &[REPORT, 1, 1, reply.len() as u8, report[4], report[5], 0, 0],
            reply.as_slice(),
        ]
        .concat();
        frame.push(seal(&frame[2..]));
        frame.resize(REPORT_LEN, 0);
        Some(frame)
    }

    #[test]
    fn a_v3_mouse_is_read_and_changed() {
        let mut dpi = vec![1, 0, 2, 1, 0];
        for step in [400u16, 800, 0, 0, 0, 0] {
            dpi.extend(step.to_le_bytes());
        }
        let mouse = Mouse {
            settings: vec![1, 0x31, 0x41, 5, 0, 0x91, 2, 3, 3, 9, 9],
            dpi,
            lift: 2,
            buttons: vec![0, 1, 0, 0, 2, 0, 0, 4, 0, 0, 16, 0, 0, 8, 0, 0, 0, 0],
        };
        let fake = Answering::new(mouse, answer);
        let mut link = MchoseV3::new(fake.clone());
        link.settle = Duration::ZERO;
        let mut mouse = connect(link, 0x1018).unwrap();
        assert_eq!(mouse.name(), "A7 V3 Ultra+");
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-active", 2),
            ("report-rate", 2000),
            ("lift-off-mm", 12),
            ("sensor-mode", 1),
            ("glass-mode", 1),
            ("auto-sleep", 300),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("report-rate", 125.into()).unwrap();
        mouse.set_option("lift-off-mm", 7.into()).unwrap();
        mouse.set_option("debounce", 1.into()).unwrap();
        mouse
            .remap(role::DPI, Some(Remap::Key { usage: 4, modifiers: 1 }))
            .unwrap();
        mouse.remap(role::BACK, Some(Remap::Special(Special::DpiUp))).unwrap();
        let state = fake.state();
        assert_eq!(state.settings, [1, 0x31, 0x01, 5, 0, 0x91, 2, 1, 1, 9, 9]);
        assert_eq!(
            (state.dpi[2], state.lift, state.dpi[9..11].to_vec()),
            (3, 0, vec![0x20, 3])
        );
        assert_eq!(state.buttons[12..], [1, 2, 0, 0, 0x13, 1, 4]);
    }
}
