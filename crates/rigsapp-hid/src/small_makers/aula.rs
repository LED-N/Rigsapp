//! AULA's wireless mice whose protocol is known: the SC380 Pro, by its receiver, and the SC590
//! Pro. Two chips, two feature reports: the settings of the first are one block of 400 bytes, the
//! second has a command for each.

use std::thread::sleep;
use std::time::Duration;

use super::field::{Field, code_of, dpi_from, kind_of, value_of};
use super::{DPI_ACTIVE, DPI_STEP, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

pub const SC590: u16 = 0xB6A4;
const SC590_CABLE: u16 = 0x4000;
const SC590_RECEIVER: u16 = 0x4001;

/// The SC380 Pro: this usage tells it from other mice of the same vendor.
pub fn is_sc380(vendor: u16, product: u16, usage: (u16, u16)) -> bool {
    (vendor, product, usage) == (super::redragon_m690::SINOWEALTH, 0x0138, (0xFF02, 2))
}

pub fn is_sc590(vendor: u16, product: u16, usage: (u16, u16)) -> bool {
    vendor == SC590 && matches!(product, SC590_CABLE | SC590_RECEIVER) && usage == (0xFF01, 1)
}

fn battery(percent: u8) -> BatteryStatus {
    BatteryStatus {
        feature: 0,
        level: match percent {
            0..=100 => BatteryLevel::Percent(percent),
            _ => BatteryLevel::Unknown,
        },
        charging: Charging::Unknown(0),
        raw: [percent, 0, 0, 0],
    }
}

fn layout(name: &str, fields: Vec<Field>) -> Layout {
    Layout {
        maker: "AULA",
        name: name.to_owned(),
        fields,
        has_battery: true,
        ..Layout::default()
    }
}

/// `[9, sum, command, argument, 1, 0, length, data…]`.
pub const SC380_REPORT: u8 = 9;
const SC380_LEN: usize = 520;
const HEADER: usize = 8;
const WRITE: u8 = 0x04;
const IDENTITY: (u8, u8, usize) = (0x05, 1, 6);
const LINKED: (u8, u8, usize) = (0x07, 0, 1);
const BATTERY: (u8, u8, usize) = (0x09, 1, 1);
const SETTINGS: (u8, u8, usize) = (0x44, 0, 400);
/// The only place of its [`Link`].
const BLOCK: (u32, usize) = (0, SETTINGS.2);
const MODEL: [u8; 6] = [4, 0, 0, 0, 0, 0x2E];

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

pub struct Sc380Pro<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> Sc380Pro<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(30),
        }
    }

    fn send(&mut self, (command, argument, len): (u8, u8, usize), data: &[u8]) -> Result<(), Error> {
        let [low, high] = (len as u16).to_le_bytes();
        let mut report = vec![SC380_REPORT, 0, command, argument, 1, 0, low, high];
        report.extend(data);
        report[1] = sum(&report[2..]);
        report.resize(SC380_LEN, 0);
        self.transport.send_feature(&report)?;
        sleep(self.settle);
        Ok(())
    }

    fn ask(&mut self, what: (u8, u8, usize)) -> Result<Vec<u8>, Error> {
        self.send(what, &[])?;
        let (command, argument, len) = what;
        let [low, high] = (len as u16).to_le_bytes();
        let answer = self.transport.read_feature(SC380_REPORT)?;
        if answer.len() < HEADER + len || answer[2..HEADER] != [command, argument, 1, 0, low, high] {
            return Err(silence());
        }
        let whole = &answer[2..HEADER + len];
        if what == SETTINGS && sum(whole) != answer[1] {
            return Err(Error::Malformed("the settings have a wrong checksum"));
        }
        Ok(answer[HEADER..HEADER + len].to_vec())
    }

    fn wake(&mut self) -> Result<(), Error> {
        match self.ask(LINKED)?[0] {
            1 => Ok(()),
            _ => Err(silence()),
        }
    }

    fn settings(&mut self) -> Result<Vec<u8>, Error> {
        let settings = self.ask(SETTINGS)?;
        // Whose they are, then the sensor.
        if settings[0] != 0x64 || settings[1] & 0x1F != 0x18 {
            return Err(Error::Malformed("these are not the settings of an SC380 Pro"));
        }
        Ok(settings)
    }
}

impl<T: Transport + Send> Link for Sc380Pro<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != BLOCK {
            return Err(Error::Refused("this is not its block".to_owned()));
        }
        self.wake()?;
        self.settings()
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) != BLOCK {
            return Err(Error::Refused("this is not its block".to_owned()));
        }
        self.wake()?;
        self.send((WRITE, 0, bytes.len()), bytes)?;
        sleep(self.settle * 8);
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.wake()?;
        Ok(Some(battery(self.ask(BATTERY)?[0])))
    }
}

const RATE: usize = 2;
/// The step in use, from 1, then how many there are.
const STEPS: usize = 3;
const X: usize = 7;
const Y: usize = 27;
const RATES: [(u8, i32); 4] = [(1, 125), (2, 250), (3, 500), (4, 1000)];

pub fn connect_sc380<T: Transport + Send + 'static>(mut link: Sc380Pro<T>) -> Result<SmallMouse, Error> {
    if link.ask(IDENTITY)? != MODEL {
        return Err(Error::Refused("another mouse with the same receiver".to_owned()));
    }
    link.wake()?;
    let steps = link.settings()?[STEPS] & 0x0F;
    if !(1..=6).contains(&steps) {
        return Err(Error::Malformed("the mouse has too many DPI steps"));
    }
    Ok(SmallMouse::new(link, layout("SC380 Pro", sc380_fields(steps))))
}

fn sc380_fields(steps: u8) -> Vec<Field> {
    let numbers: Vec<(u8, i32)> = (1..=steps).map(|step| (step, step.into())).collect();
    let active = numbers.clone();
    let mut fields = vec![
        Field::new(
            "report-rate",
            kind_of(&RATES),
            BLOCK,
            |bytes| value_of(&RATES, bytes[RATE] & 0x0F),
            |bytes, rate| {
                bytes[RATE] = bytes[RATE] & 0xF0 | code_of(&RATES, rate)?;
                Some(())
            },
        ),
        Field::new(
            DPI_ACTIVE,
            kind_of(&numbers),
            BLOCK,
            move |bytes| value_of(&active, bytes[STEPS] >> 4),
            move |bytes, step| {
                bytes[STEPS] = bytes[STEPS] & 0x0F | code_of(&numbers, step)? << 4;
                Some(())
            },
        ),
    ];
    let table: Vec<(i32, u16)> = (0..120).map(|code| (100 * (i32::from(code) + 1), code)).collect();
    fields.extend((0..usize::from(steps)).map(|index| {
        let (x, y) = (X + 2 * index, Y + 2 * index);
        dpi_from(
            format!("{DPI_STEP}{}", index + 1),
            BLOCK,
            table.clone(),
            100,
            move |bytes| Some(u16::from_le_bytes([bytes[x], bytes[x + 1]])),
            move |bytes, code| {
                // Y goes with X.
                for at in [x, y] {
                    bytes[at..at + 2].copy_from_slice(&code.to_le_bytes());
                }
                Some(())
            },
        )
    }));
    fields
}

/// `[6, 0, 0, command, number, 0, 0, 0, length, data…]`: the answer starts the same.
pub const SC590_REPORT: u8 = 6;
const SC590_LEN: usize = 41;
const SC590_HEADER: usize = 9;
const READS: u8 = 0x80;
const STATUS: u32 = 1;
const SC590_RATE: u32 = 3;
const SC590_DPI: u32 = 6;
const DPI_LEN: usize = 20;
/// The sensor whose DPI codes are known.
const SENSOR: u8 = 8;

pub struct Sc590Pro<T: Transport> {
    transport: T,
    /// The receiver may answer late.
    tries: u8,
    number: u8,
    settle: Duration,
}

impl<T: Transport> Sc590Pro<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            tries: if product == SC590_RECEIVER { 3 } else { 1 },
            number: 0,
            settle: Duration::from_millis(60),
        }
    }

    fn send(&mut self, command: u8, len: usize, data: &[u8]) -> Result<[u8; SC590_LEN], Error> {
        self.number = self.number.wrapping_add(1);
        let mut report = [0; SC590_LEN];
        report[0] = SC590_REPORT;
        report[3] = command;
        report[4] = self.number;
        report[8] = len as u8;
        report[SC590_HEADER..SC590_HEADER + data.len()].copy_from_slice(data);
        self.transport.send_feature(&report)?;
        Ok(report)
    }

    fn ask(&mut self, command: u32, len: usize) -> Result<Vec<u8>, Error> {
        for _ in 0..self.tries {
            let asked = self.send(command as u8 | READS, len, &[])?;
            sleep(self.settle * 3);
            let answer = self.transport.read_feature(SC590_REPORT)?;
            if answer.len() >= SC590_HEADER + len && answer[..SC590_HEADER] == asked[..SC590_HEADER] {
                return Ok(answer[SC590_HEADER..SC590_HEADER + len].to_vec());
            }
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for Sc590Pro<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        self.ask(place, len)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if !matches!((place, bytes.len()), (SC590_RATE, 1) | (SC590_DPI, DPI_LEN)) {
            return Err(Error::Refused("this is not one of its settings".to_owned()));
        }
        self.send(place as u8, bytes.len(), bytes)?;
        sleep(self.settle * 4);
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        Ok(Some(battery(self.ask(STATUS, 3)?[1] & 0x7F)))
    }
}

/// The sensor's number for 100 DPI, 200… up to 12000. The sixth step counts double.
#[rustfmt::skip]
const DPI: [u8; 120] = [
    0, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 14, 16, 17, 18, 19, 20, 22, 23, 24, 25, 26, 27, 29, 30, 31, 32, 33,
    35, 37, 38, 39, 40, 41, 42, 44, 45, 46, 47, 48, 50, 51, 52, 53, 54, 56, 57, 58, 59, 60, 62, 63, 64, 65, 66,
    68, 69, 70, 71, 72, 74, 75, 76, 77, 78, 80, 81, 82, 83, 84, 86, 87, 88, 89, 90, 92, 93, 94, 95, 96, 98, 99,
    100, 101, 102, 104, 105, 106, 107, 108, 110, 111, 112, 113, 114, 116, 117, 118, 119, 120, 122, 123, 124,
    125, 126, 128, 129, 130, 131, 132, 134, 135, 136, 137, 138, 140, 141, 142, 143,
];

pub fn connect_sc590<T: Transport + Send + 'static>(mut link: Sc590Pro<T>) -> Result<SmallMouse, Error> {
    let mut fields = vec![Field::codes(
        "report-rate",
        (SC590_RATE, 1),
        0,
        &[(8, 125), (4, 250), (2, 500), (1, 1000)],
    )];
    if link.ask(STATUS, 3)?[2] == SENSOR {
        let mask = link.ask(SC590_DPI, DPI_LEN)?[0];
        let steps = mask.trailing_ones();
        // Only the first ones, without a hole.
        if (1..=6).contains(&steps) && mask.count_ones() == steps {
            fields.extend(sc590_steps(steps as u8));
        }
    }
    Ok(SmallMouse::new(link, layout("SC590 Pro", fields)))
}

fn sc590_steps(steps: u8) -> Vec<Field> {
    let whole = (SC590_DPI, DPI_LEN);
    let numbers: Vec<(u8, i32)> = (1..=steps).map(|step| (step, step.into())).collect();
    let mut fields = vec![Field::codes(DPI_ACTIVE, whole, 1, &numbers)];
    fields.extend((0..usize::from(steps)).map(|index| {
        let step = if index == 5 { 200 } else { 100 };
        let at = 2 + 2 * index;
        dpi_from(
            format!("{DPI_STEP}{}", index + 1),
            whole,
            DPI.iter()
                .zip(1..)
                .map(|(code, count)| (step * count, u16::from(*code)))
                .collect(),
            step,
            move |bytes| Some(u16::from_le_bytes([bytes[at], bytes[at + 1]])),
            move |bytes, code| {
                bytes[at..at + 2].copy_from_slice(&code.to_le_bytes());
                Some(())
            },
        )
    }));
    fields
}

#[cfg(test)]
mod tests {
    use super::super::{is_silence, number_of};
    use super::*;
    use crate::fake::Answering;

    struct Sc380 {
        settings: Vec<u8>,
        is_awake: bool,
        writes: usize,
    }

    fn sc380(mouse: &mut Sc380, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(report.len(), SC380_LEN);
        let len = usize::from(u16::from_le_bytes([report[6], report[7]]));
        assert_eq!(report[1], sum(&report[2..]));
        let data = match (report[2], report[3], len) {
            IDENTITY => MODEL.to_vec(),
            LINKED => vec![mouse.is_awake.into()],
            BATTERY => vec![64],
            SETTINGS => mouse.settings.clone(),
            (WRITE, 0, 400) => {
                mouse.settings = report[HEADER..HEADER + len].to_vec();
                mouse.writes += 1;
                return None;
            }
            other => panic!("{other:?} is never sent"),
        };
        let mut answer = report[..HEADER].to_vec();
        answer.extend(data);
        answer[1] = sum(&answer[2..]);
        answer.resize(SC380_LEN, 0);
        Some(answer)
    }

    #[test]
    fn an_sc380_is_read_and_changed() {
        let mut settings = vec![0; 400];
        settings[..4].copy_from_slice(&[0x64, 0x38, 0x14, 0x24]);
        settings[X + 2] = 15;
        settings[Y + 2] = 15;
        let fake = Answering::new(
            Sc380 {
                settings,
                is_awake: true,
                writes: 0,
            },
            sc380,
        );
        let mut link = Sc380Pro::new(fake.clone());
        link.settle = Duration::ZERO;
        let mut mouse = connect_sc380(link).unwrap();
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(64));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [("report-rate", 1000), ("dpi-active", 2), ("dpi-step-2", 1600)] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert!(number_of(&options, "dpi-step-5").is_none());
        mouse.set_option("dpi-step-1", 12_000.into()).unwrap();
        mouse.set_option("report-rate", 500.into()).unwrap();
        mouse.set_option("dpi-active", 1.into()).unwrap();
        {
            let state = fake.state();
            assert_eq!((state.settings[X], state.settings[Y], state.writes), (119, 119, 3));
            assert_eq!(state.settings[..4], [0x64, 0x38, 0x13, 0x14]);
        }
        fake.state().is_awake = false;
        assert!(is_silence(&mouse.set_option("dpi-active", 2.into()).unwrap_err()));
        assert_eq!(fake.state().writes, 3);
    }

    struct Sc590Mouse {
        rate: u8,
        dpi: Vec<u8>,
        sensor: u8,
    }

    fn sc590(mouse: &mut Sc590Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (SC590_LEN, SC590_REPORT));
        let len = usize::from(report[8]);
        let data = &report[SC590_HEADER..SC590_HEADER + len];
        let says = match report[3] {
            0x81 => vec![0, 0x80 | 55, mouse.sensor],
            0x83 => vec![mouse.rate],
            0x86 => mouse.dpi.clone(),
            3 => {
                mouse.rate = data[0];
                return None;
            }
            6 => {
                mouse.dpi = data.to_vec();
                return None;
            }
            other => panic!("command {other:X} is never sent"),
        };
        assert_eq!(says.len(), len);
        let mut answer = report[..SC590_HEADER].to_vec();
        answer.extend(says);
        answer.resize(SC590_LEN, 0);
        Some(answer)
    }

    fn sc590_mouse(sensor: u8) -> (SmallMouse, Answering<Sc590Mouse>) {
        let mut dpi = vec![0x3F, 2];
        dpi.extend([7, 0, 18, 0, 0, 0, 0, 0, 0, 0, 7, 0]);
        dpi.resize(DPI_LEN, 9);
        let fake = Answering::new(Sc590Mouse { rate: 1, dpi, sensor }, sc590);
        let mut link = Sc590Pro::new(fake.clone(), SC590_RECEIVER);
        link.settle = Duration::ZERO;
        (connect_sc590(link).unwrap(), fake)
    }

    #[test]
    fn an_sc590_is_read_and_changed() {
        let (mut mouse, fake) = sc590_mouse(SENSOR);
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(55));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        let expected = [
            ("report-rate", 1000),
            ("dpi-active", 2),
            ("dpi-step-1", 700),
            ("dpi-step-2", 1600),
            ("dpi-step-6", 1400),
        ];
        for (id, value) in expected {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi-step-6", 20_000.into()).unwrap();
        mouse.set_option("report-rate", 125.into()).unwrap();
        assert_eq!(fake.state().dpi[12..], [119, 0, 9, 9, 9, 9, 9, 9]);
        assert_eq!(fake.state().rate, 8);
    }

    #[test]
    fn another_sensor_keeps_its_dpi() {
        let (mut mouse, _) = sc590_mouse(3);
        assert!(mouse.set_option("dpi-step-1", 800.into()).is_err());
        mouse.set_option("report-rate", 250.into()).unwrap();
    }
}
