//! VAXEE's mice: a feature report, `[A5, command, 1 to read or 2 to write, length, data…]`.

use std::thread::sleep;
use std::time::Duration;

use super::field::Field;
use super::{DPI_ACTIVE, DPI_STEP, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const VAXEE: u16 = 0x3057;
pub const REPORT: u8 = 0x0E;
/// The collection that listens.
pub const USAGE: (u16, u16) = (0xFF05, 1);
const LEN: usize = 63;
const MARK: u8 = 0xA5;

const READ: u8 = 1;
const WRITE: u8 = 2;

const ACTIVE_STEP: u32 = 0x02;
const DPI: u32 = 0x04;
const DEBOUNCE: u32 = 0x05;
const RATE: u32 = 0x07;
const TRACKING: u32 = 0x08;
const LIFT: u32 = 0x09;
const MODEL: u32 = 0x0A;
const BATTERY: u32 = 0x0B;
const CHARGING: u32 = 0x10;
const PATH: u32 = 0x13;

/// All that is ever written.
const WRITTEN: [u32; 7] = [ACTIVE_STEP, DPI, DEBOUNCE, RATE, TRACKING, LIFT, PATH];

const STEPS: u8 = 4;
/// The fastest rate without the sensor at full power.
const RATE_1000: u8 = 2;

const RECEIVERS: [u16; 5] = [0x0005, 0x1001, 0x1002, 0x2001, 0x2002];
const FAST_RECEIVERS: [u16; 3] = [0x1002, 0x2001, 0x2002];
/// They say full power and Motion Sync in a byte each; the others, together in one.
const TWO_BYTES: [u16; 3] = [0x2002, 0x1014, 0x1015];

const NAMES: [(u16, &str); 13] = [
    (0x1003, "XE"),
    (0x1004, "NP-01S"),
    (0x1005, "AX"),
    (0x1006, "NP-01"),
    (0x1007, "XE-S"),
    (0x1008, "XE-S-L"),
    (0x1009, "Sora"),
    (0x1010, "E1"),
    (0x1011, "NP-01S V2"),
    (0x1012, "XE V2"),
    (0x1013, "NP-01S Ergo"),
    (0x1014, "NP-01S V3"),
    (0x1015, "NP-01 Ergo"),
];

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == VAXEE && (RECEIVERS.contains(&product) || NAMES.iter().any(|(known, _)| *known == product))
}

pub struct Vaxee<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> Vaxee<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(100),
        }
    }

    fn send(&mut self, command: u32, way: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = [0; 1 + LEN];
        report[..5].copy_from_slice(&[REPORT, MARK, command as u8, way, data.len() as u8]);
        report[5..5 + data.len()].copy_from_slice(data);
        self.transport.send_feature(&report)?;
        sleep(self.settle);
        let answer = self.transport.read_feature(REPORT)?;
        Ok(answer.strip_prefix(&[REPORT]).unwrap_or(&answer).to_vec())
    }

    /// `data` fills what is asked for: a DPI is asked for by its step.
    fn ask(&mut self, command: u32, data: &[u8]) -> Result<Vec<u8>, Error> {
        for _ in 0..3 {
            // Another program's answer may be there instead.
            let answer = self.send(command, READ, data)?;
            if let [MARK, said, READ, len, rest @ ..] = answer.as_slice()
                && u32::from(*said) == command
                && usize::from(*len) >= data.len()
                && let Some(values) = rest.get(..usize::from(*len))
            {
                return Ok(values.to_vec());
            }
            sleep(self.settle);
        }
        Err(silence())
    }
}

/// The command, then the DPI step.
fn split(place: u32) -> (u32, u8) {
    (place & 0xFF, (place >> 8) as u8)
}

impl<T: Transport + Send> Link for Vaxee<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let (command, step) = split(place);
        let mut data = vec![0; len];
        if command == DPI {
            data[0] = step;
        }
        let mut answer = self.ask(command, &data)?;
        if command == DPI && answer[0] != step {
            return Err(Error::Malformed("another DPI step than the one asked for"));
        }
        answer.truncate(len);
        Ok(answer)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let (command, step) = split(place);
        if !WRITTEN.contains(&command) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        if command == RATE && bytes[0] > RATE_1000 {
            let tracking = self.ask(TRACKING, &[0])?;
            if !is_full_power(&tracking) {
                return Err(Error::Refused(
                    "above 1000 Hz, the sensor must be at full power first".to_owned(),
                ));
            }
        }
        if command == TRACKING && !is_full_power(bytes) && self.ask(RATE, &[0])?[0] > RATE_1000 {
            return Err(Error::Refused(
                "above 1000 Hz, the sensor stays at full power: lower the report rate first".to_owned(),
            ));
        }
        // Some do not acknowledge: what is read afterwards tells.
        self.send(command, WRITE, bytes)?;
        if command == DPI && self.ask(ACTIVE_STEP, &[0])?[0] == step {
            // The sensor takes the new value when its step is chosen again.
            self.send(ACTIVE_STEP, WRITE, &[step])?;
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let level = self.ask(BATTERY, &[0])?[0];
        let charging = self.ask(CHARGING, &[0])?[0];
        Ok(Some(BatteryStatus {
            feature: 0,
            level: match level {
                0..=20 => BatteryLevel::Percent(level * 5),
                _ => BatteryLevel::Unknown,
            },
            charging: if charging == 0 {
                Charging::Discharging
            } else {
                Charging::Charging
            },
            raw: [level, charging, 0, 0],
        }))
    }
}

/// One byte: 1 full power, 2 not, and two more with Motion Sync.
fn is_full_power(tracking: &[u8]) -> bool {
    match tracking {
        [both] => both % 2 == 1,
        [full, ..] => *full == 1,
        [] => false,
    }
}

pub fn connect<T: Transport + Send + 'static>(link: Vaxee<T>, product: u16) -> Result<SmallMouse, Error> {
    let mut link = link;
    let model = link.ask(MODEL, &[0, 0])?;
    let model = u16::from_le_bytes([model[0], model[1]]);
    let name = NAMES.iter().find(|(known, _)| *known == model);
    let layout = Layout {
        maker: "VAXEE",
        name: name.map_or("Mouse", |(_, name)| name).to_owned(),
        fields: fields(product),
        has_battery: true,
        // The oldest do not have them all.
        probes: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(product: u16) -> Vec<Field> {
    let steps: Vec<(u8, i32)> = (1..=STEPS).map(|step| (step, i32::from(step))).collect();
    let mut fields = vec![Field::codes(DPI_ACTIVE, (ACTIVE_STEP, 1), 0, &steps)];
    for step in 1..=STEPS {
        fields.push(Field::new(
            format!("{DPI_STEP}{step}"),
            OptionKind::Range {
                min: 100,
                max: 26_000,
                step: 50,
            },
            (DPI | u32::from(step) << 8, 3),
            |bytes| Some(u16::from_le_bytes([bytes[1], bytes[2]]).into()),
            |bytes, dpi| {
                bytes[1..3].copy_from_slice(&u16::try_from(dpi).ok()?.to_le_bytes());
                Some(())
            },
        ));
    }
    let rates = [(1, 500), (2, 1000), (3, 2000), (4, 4000)];
    let rates = &rates[..if FAST_RECEIVERS.contains(&product) { 4 } else { 2 }];
    fields.push(Field::codes("report-rate", (RATE, 1), 0, rates));
    fields.push(Field::codes("lift-off", (LIFT, 1), 0, &[(1, 1), (2, 3)]));
    fields.push(Field::codes(
        "debounce",
        (DEBOUNCE, 1),
        0,
        &[(5, 0), (1, 2), (2, 3), (3, 4), (4, 8)],
    ));
    let has_two = TWO_BYTES.contains(&product);
    // By its cable, a mouse is always at full power.
    let has_choice = RECEIVERS.contains(&product);
    if has_two {
        fields.push(Field::switch("motion-sync", (TRACKING, 2), 1));
        if has_choice {
            fields.push(Field::switch("performance", (TRACKING, 2), 0));
        }
    } else {
        fields.push(Field::new(
            "motion-sync",
            OptionKind::Switch,
            (TRACKING, 1),
            |bytes| (1..=4).contains(&bytes[0]).then(|| i32::from(bytes[0] > 2)),
            |bytes, on| {
                bytes[0] = if is_full_power(bytes) { 1 } else { 2 } + if on == 0 { 0 } else { 2 };
                Some(())
            },
        ));
        if has_choice {
            fields.push(Field::new(
                "performance",
                OptionKind::Switch,
                (TRACKING, 1),
                |bytes| (1..=4).contains(&bytes[0]).then(|| i32::from(is_full_power(bytes))),
                |bytes, on| {
                    bytes[0] = if on == 0 { 2 } else { 1 } + if bytes[0] > 2 { 2 } else { 0 };
                    Some(())
                },
            ));
        }
    }
    fields.push(Field::switch("steady-path", (PATH, 1), 0));
    fields
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::{SmallMouse, number_of};
    use super::*;
    use crate::fake::Answering;

    #[derive(Default)]
    struct Mouse {
        held: BTreeMap<(u8, u8), Vec<u8>>,
        written: Vec<Vec<u8>>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        let &[REPORT, MARK, command, way, len, ..] = report else {
            panic!("{report:?}");
        };
        let data = &report[5..5 + usize::from(len)];
        let step = if command == 4 { data[0] } else { 0 };
        let mut reply = vec![REPORT, MARK, command];
        if way == WRITE {
            mouse.held.insert((command, step), data.to_vec());
            mouse.written.push(report[2..5 + data.len()].to_vec());
            reply.extend([3, 1, 1]);
        } else {
            let held = mouse.held.get(&(command, step))?;
            reply.extend([1, held.len() as u8]);
            reply.extend(held);
        }
        reply.resize(64, 0);
        Some(reply)
    }

    fn open(product: u16) -> (SmallMouse, Answering<Mouse>) {
        let mut mouse = Mouse::default();
        for (at, bytes) in [
            ((2, 0), vec![2]),
            ((4, 1), vec![1, 0x90, 1]),
            ((4, 2), vec![2, 0x20, 3]),
            ((4, 3), vec![3, 0x40, 6]),
            ((4, 4), vec![4, 0x80, 0x0C]),
            ((5, 0), vec![5]),
            ((7, 0), vec![2]),
            ((8, 0), vec![2]),
            ((9, 0), vec![1]),
            ((10, 0), vec![0x12, 0x10]),
            ((11, 0), vec![17]),
            ((16, 0), vec![0]),
            ((19, 0), vec![1]),
        ] {
            mouse.held.insert(at, bytes);
        }
        let fake = Answering::new(mouse, answer);
        let mut link = Vaxee::new(fake.clone());
        link.settle = Duration::ZERO;
        (connect(link, product).unwrap(), fake)
    }

    #[test]
    fn shows_what_it_has() {
        let (mut mouse, fake) = open(0x1002);
        assert_eq!((mouse.maker(), mouse.name()), ("VAXEE", "XE V2"));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-active", 2),
            ("dpi-step-2", 800),
            ("report-rate", 1000),
            ("debounce", 0),
            ("performance", 0),
            ("motion-sync", 0),
            ("steady-path", 1),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(85));
        assert!(fake.state().written.is_empty());
    }

    #[test]
    fn full_power_goes_with_the_fast_rates() {
        let (mut mouse, fake) = open(0x1002);
        mouse.set_option("motion-sync", 1.into()).unwrap();
        assert!(mouse.set_option("report-rate", 4000.into()).is_err());
        mouse.set_option("performance", 1.into()).unwrap();
        mouse.set_option("report-rate", 4000.into()).unwrap();
        assert!(mouse.set_option("performance", 0.into()).is_err());
        assert_eq!(fake.state().held[&(8, 0)], [3]);
    }

    #[test]
    fn a_new_dpi_in_use_is_chosen_again() {
        let (mut mouse, fake) = open(0x1012);
        mouse.set_option("dpi-step-2", 1000.into()).unwrap();
        mouse.set_option("dpi-step-1", 500.into()).unwrap();
        assert_eq!(
            fake.state().written,
            [vec![4, 2, 3, 2, 0xE8, 3], vec![2, 2, 1, 2], vec![4, 2, 3, 1, 0xF4, 1]]
        );
        assert!(mouse.set_option("performance", 0.into()).is_err(), "by its cable");
    }
}
