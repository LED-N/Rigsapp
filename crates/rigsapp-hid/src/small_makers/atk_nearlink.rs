//! ATK's and VXE's mice with a NearLink chip (A9, X1, F1 V3, Zero, Phantom, V3, R1...): a sealed
//! frame per question. The settings are read together, and written one command each.

use std::thread::sleep;
use std::time::{Duration, Instant};

use Sensor::{Basic, Best, Core, Dm, Light, Plus, Se, Ultra};

use super::field::Field;
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, Layout, Link, SmallMouse, compx, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const USAGE: (u16, u16) = (0xFF05, 1);
pub const REPORT: u8 = 8;

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == compx::ATK && (CABLES.contains(&product) || RECEIVERS.contains(&product))
}

const FRAME: usize = 63;
const HEAD: u8 = 0x72;
const FAILED: u8 = 0xFF;

/// A command, how long its parameters are, and how long they are to the mouse.
type Command = (u8, u8, u8);

const SET_RATE: Command = (1, 3, 1);
const SET_STEP: Command = (2, 12, 10);
const SET_LIFT: Command = (3, 4, 2);
const BATTERY: Command = (7, 2, 1);
const CONFIG: Command = (9, 19, 17);
const SET_SNAPPING: Command = (11, 3, 1);
const SET_RIPPLE: Command = (12, 3, 1);
const SET_MOTION_SYNC: Command = (13, 3, 1);
const CHARGING: Command = (15, 2, 1);
const SET_SLEEP: Command = (21, 5, 2);
const SET_DEBOUNCE: Command = (22, 3, 1);
const MEMORY: Command = (23, 10, 13);
const SET_LONG_RANGE: Command = (27, 3, 1);
const SET_SENSOR_MODE: Command = (31, 3, 1);
const WHO: Command = (74, 8, 6);
/// The receiver says who its mouse is.
const WHO_BEHIND: Command = (137, 8, 6);

/// Which place of the settings read together each of these commands changes, and how many bytes.
const IN_CONFIG: [(Command, usize, usize); 7] = [
    (SET_RATE, 2, 1),
    (SET_LIFT, 5, 1),
    (SET_MOTION_SYNC, 6, 1),
    (SET_SNAPPING, 7, 1),
    (SET_RIPPLE, 8, 1),
    (SET_SLEEP, 9, 2),
    (SET_DEBOUNCE, 11, 1),
];
/// The same, for what is only found in the memory.
const IN_MEMORY: [(Command, u16); 2] = [(SET_SENSOR_MODE, 74), (SET_LONG_RANGE, 75)];

/// The steps in the memory: the one in use, their number, then eight records.
const STEPS_AT: u16 = 1;
const STEP_LEN: usize = 8;
const MOST_STEPS: usize = 8;
const CHUNK: usize = 10;

const fn place(command: Command) -> u32 {
    command.0 as u32
}
/// The step in use.
const ACTIVE: u32 = 0x100;
/// The first step.
const STEPS: u32 = 0x200;

pub struct AtkNearlink<T: Transport> {
    transport: T,
    is_receiver: bool,
    timeout: Duration,
    settle: Duration,
}

impl<T: Transport> AtkNearlink<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            is_receiver: RECEIVERS.contains(&product),
            timeout: Duration::from_millis(500),
            settle: Duration::from_millis(120),
        }
    }

    /// `to`: 0 for what is plugged in, 1 for the mouse behind the receiver.
    fn ask_to(&mut self, to: u8, (command, parameters, len): Command, payload: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = [0; 1 + FRAME];
        report[0] = REPORT;
        let frame = &mut report[1..];
        frame[1..7].copy_from_slice(&[HEAD, parameters, 0, to, command, len]);
        frame[7..7 + payload.len()].copy_from_slice(payload);
        frame[0] = frame[1..].iter().fold(0, |sum: u8, byte| sum.wrapping_add(*byte));
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.transport.write(&report)?;
        let end = Instant::now() + self.timeout;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some(answer) = self.transport.read(left)? else {
                break;
            };
            if answer.len() < 8 || answer[..2] != [REPORT, HEAD] || answer[5] != command {
                continue;
            }
            if answer[2] == FAILED {
                return Err(Error::Refused(format!("the mouse refuses command {command}")));
            }
            let end = answer.len().min(7 + usize::from(answer[6]));
            return Ok(answer[7..end].to_vec());
        }
        Err(silence())
    }

    fn ask(&mut self, command: Command, payload: &[u8], len: usize) -> Result<Vec<u8>, Error> {
        let answer = self.ask_to(u8::from(self.is_receiver), command, payload)?;
        if answer.len() < len {
            return Err(Error::Malformed("the mouse's answer is too short"));
        }
        Ok(answer)
    }

    fn config(&mut self) -> Result<Vec<u8>, Error> {
        self.ask(CONFIG, &[], 12)
    }

    fn memory(&mut self, at: u16, len: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        while bytes.len() < len {
            let next = (len - bytes.len()).min(CHUNK);
            let [low, high] = (at + bytes.len() as u16).to_le_bytes();
            let answer = self.ask(MEMORY, &[low, high, next as u8], 3 + next)?;
            bytes.extend(&answer[3..3 + next]);
        }
        Ok(bytes)
    }

    fn set_step(&mut self, index: u8, step: &[u8], is_active: bool) -> Result<(), Error> {
        let mut payload = [0; 10];
        payload[0] = index;
        payload[1..=7].copy_from_slice(&step[..7]);
        payload[9] = is_active.into();
        self.ask(SET_STEP, &payload, 0).map(drop)
    }

    /// The maker's numbers of the mouse; a receiver knows them even when it sleeps.
    fn who(&mut self) -> Result<(u8, u32), Error> {
        let answer = match self.ask(WHO, &[0], 6) {
            Err(_) if self.is_receiver => self.ask_to(0, WHO_BEHIND, &[0])?,
            answer => answer?,
        };
        let number: [u8; 4] = answer
            .get(2..6)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(Error::Malformed("the mouse's number is too short"))?;
        Ok((answer[1], u32::from_le_bytes(number)))
    }
}

fn step_index(place: u32) -> Option<u16> {
    let index = place.checked_sub(STEPS)?;
    (index < MOST_STEPS as u32).then_some(index as u16)
}

impl<T: Transport + Send> Link for AtkNearlink<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        Ok(self.read_all(&[(place, len)])?.remove(0))
    }

    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        let mut config = None;
        let mut read = Vec::new();
        for &(at, len) in places {
            read.push(if let Some(index) = step_index(at) {
                self.memory(STEPS_AT + 2 + index * STEP_LEN as u16, len)?
            } else if at == ACTIVE {
                self.memory(STEPS_AT, len)?
            } else if let Some((_, memory)) = IN_MEMORY.iter().find(|(command, _)| place(*command) == at) {
                self.memory(*memory, len)?
            } else if let Some(&(_, from, _)) = IN_CONFIG.iter().find(|(command, ..)| place(*command) == at) {
                if config.is_none() {
                    config = Some(self.config()?);
                }
                config
                    .as_ref()
                    .map(|config: &Vec<u8>| config[from..from + len].to_vec())
                    .unwrap_or_default()
            } else {
                return Err(Error::Refused("this is never asked to this mouse".to_owned()));
            });
        }
        Ok(read)
    }

    fn write(&mut self, at: u32, bytes: &[u8]) -> Result<(), Error> {
        if let Some(index) = step_index(at) {
            let is_active = u16::from(self.memory(STEPS_AT, 1)?[0]) == index;
            self.set_step(index as u8, bytes, is_active)?;
        } else if at == ACTIVE {
            // The step is given again as it is, and becomes the one in use.
            let step = self.memory(STEPS_AT + 2 + u16::from(bytes[0]) * STEP_LEN as u16, STEP_LEN)?;
            self.set_step(bytes[0], &step, true)?;
        } else {
            let command = IN_CONFIG
                .iter()
                .map(|(command, ..)| *command)
                .chain(IN_MEMORY.iter().map(|(command, _)| *command))
                .find(|command| place(*command) == at)
                .ok_or_else(|| Error::Refused("this command is never sent to this mouse".to_owned()))?;
            let mut payload = Vec::new();
            if command == SET_LIFT {
                // The other way to lift, which it does not use.
                payload.push(0);
            }
            payload.extend(bytes);
            self.ask(command, &payload, 0)?;
        }
        sleep(self.settle);
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let percent = self.ask(BATTERY, &[], 1)?[0];
        let is_charging = self.ask(CHARGING, &[], 1).is_ok_and(|answer| answer[0] == 1);
        Ok((percent <= 100).then_some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            charging: if is_charging {
                Charging::Charging
            } else {
                Charging::Discharging
            },
            raw: [percent, is_charging.into(), 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: AtkNearlink<T>) -> Result<SmallMouse, Error> {
    let who = link.who()?;
    let Some((_, name, sensor)) = MODELS.iter().find(|(model, ..)| *model == who) else {
        return Err(Error::Refused(format!("this model {who:?} is not one Rigsapp knows")));
    };
    let (maker, name) = match name.split_once(' ') {
        Some(("VXE", name)) => ("VXE", name.to_owned()),
        Some((_, name)) => ("ATK", name.to_owned()),
        None => ("ATK", format!("mouse {}-{}", who.0, who.1)),
    };
    // Only the steps it has: their number cannot be changed.
    let steps = link.memory(STEPS_AT, 2 + MOST_STEPS * STEP_LEN)?;
    let count = match usize::from(steps[1]) {
        0 => MOST_STEPS,
        count => count.min(MOST_STEPS),
    };
    let count = steps[2..]
        .chunks(STEP_LEN)
        .take(count)
        .take_while(|step| step[..2] != [0, 0])
        .count();
    let slow = who == A9_PLUS_2;
    let layout = Layout {
        maker,
        name,
        fields: fields(*sensor, count as u8, if slow { 1000 } else { 8000 }),
        has_battery: true,
        probes: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(sensor: Sensor, count: u8, max_rate: i32) -> Vec<Field> {
    let numbers: Vec<(u8, i32)> = (0..count).map(|index| (index, i32::from(index) + 1)).collect();
    let mut fields = vec![Field::codes(DPI_ACTIVE, (ACTIVE, 1), 0, &numbers)];
    let (min, max, step, coarse_from) = sensor.dpi();
    for index in 0..count {
        let at = (STEPS + u32::from(index), STEP_LEN);
        fields.push(Field::new(
            format!("{DPI_STEP}{}", index + 1),
            OptionKind::Range { min, max, step },
            at,
            |bytes| Some(i32::from(u16::from_le_bytes([bytes[0], bytes[1]]))),
            move |bytes, dpi| {
                // The fast values go by the hundred.
                let dpi = if dpi > coarse_from { dpi / 100 * 100 } else { dpi };
                let dpi = u16::try_from(dpi).ok()?.to_le_bytes();
                if bytes[..2] == bytes[2..4] {
                    bytes[2..4].copy_from_slice(&dpi);
                }
                bytes[..2].copy_from_slice(&dpi);
                Some(())
            },
        ));
        // Blue first.
        fields.push(Field::colour_as(format!("{DPI_COLOUR}{}", index + 1), at, [6, 5, 4]));
    }
    let rates = [(3, 125), (2, 250), (1, 500), (0, 1000), (6, 2000), (5, 4000), (4, 8000)];
    let rates: Vec<(u8, i32)> = rates.into_iter().filter(|(_, rate)| *rate <= max_rate).collect();
    fields.push(Field::codes("report-rate", (place(SET_RATE), 1), 0, &rates));
    fields.push(Field::new(
        "lift-off-mm",
        OptionKind::Range {
            min: 7,
            max: 17,
            step: 1,
        },
        (place(SET_LIFT), 1),
        |bytes| Some(i32::from(bytes[0]) + 7).filter(|tenths| *tenths <= 17),
        |bytes, tenths| {
            bytes[0] = u8::try_from(tenths - 7).ok()?;
            Some(())
        },
    ));
    let mut modes = vec![(0, 0), (4, 1)];
    if matches!(sensor, Best | Ultra | Dm | Plus) {
        modes.push((5, 2));
    }
    fields.push(Field::codes("sensor-mode", (place(SET_SENSOR_MODE), 1), 0, &modes));
    for (id, command) in [
        ("motion-sync", SET_MOTION_SYNC),
        ("angle-snapping", SET_SNAPPING),
        ("ripple-control", SET_RIPPLE),
        ("long-range", SET_LONG_RANGE),
    ] {
        fields.push(Field::switch(id, (place(command), 1), 0));
    }
    fields.push(Field::range("debounce", (place(SET_DEBOUNCE), 1), 0, (0, 15, 1), 1));
    fields.push(Field::new(
        "auto-sleep",
        OptionKind::Range {
            min: 30,
            max: 3600,
            step: 10,
        },
        (place(SET_SLEEP), 2),
        |bytes| Some(i32::from(u16::from_le_bytes([bytes[0], bytes[1]]))).filter(|seconds| *seconds > 0),
        |bytes, seconds| {
            bytes[..2].copy_from_slice(&u16::try_from(seconds).ok()?.to_le_bytes());
            Some(())
        },
    ));
    fields
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sensor {
    /// PAW3955 Master.
    Best,
    /// PAW3950 Ultra.
    Ultra,
    /// PAW3950DM.
    Dm,
    /// PAW3395 Ultra.
    Plus,
    /// CORE 26K.
    Core,
    /// PAW3395SE.
    Se,
    /// PAW3315.
    Basic,
    /// PAW3311.
    Light,
}

impl Sensor {
    /// Smallest, biggest, step, and from where it goes by the hundred.
    const fn dpi(self) -> (i32, i32, i32, i32) {
        match self {
            Best => (50, 50_000, 50, 40_000),
            Ultra => (50, 42_000, 50, 30_000),
            Dm => (50, 36_000, 50, 36_000),
            Plus => (100, 30_000, 50, 30_000),
            Core => (50, 26_000, 50, 10_000),
            Se => (200, 18_000, 50, 18_000),
            Basic => (200, 16_000, 100, 16_000),
            Light => (200, 15_000, 100, 15_000),
        }
    }
}

/// Its connection stops at 1000 Hz.
const A9_PLUS_2: (u8, u32) = (2, 13);

/// By their cable.
const CABLES: [u16; 81] = [
    0x1154, 0x11DB, 0x1211, 0x1213, 0x1214, 0x1215, 0x1222, 0x1223, 0x1224, 0x123A, 0x124D, 0x1251, 0x1263, 0x1264,
    0x1268, 0x127B, 0x1287, 0x1288, 0x128F, 0x1299, 0x129A, 0x129E, 0x12A3, 0x12B1, 0x12CE, 0x12D0, 0x12D2, 0x12D8,
    0x12D9, 0x12DC, 0x12DE, 0x12E1, 0x12E3, 0x12EC, 0x12F1, 0x1300, 0x1301, 0x1304, 0x1305, 0x1306, 0x1307, 0x1308,
    0x130B, 0x130E, 0x130F, 0x1310, 0x1311, 0x1312, 0x1314, 0x1324, 0x1325, 0x1326, 0x1331, 0x1337, 0x1338, 0x133C,
    0x133D, 0x1343, 0x1344, 0x1345, 0x134C, 0x134D, 0x134E, 0x134F, 0x1350, 0x1357, 0x135A, 0x135B, 0x135C, 0x135D,
    0x135E, 0x1366, 0x1367, 0x1368, 0x1369, 0x1371, 0x1372, 0x1374, 0x1376, 0x137E, 0x1385,
];

/// Their receivers.
const RECEIVERS: [u16; 20] = [
    0x1155, 0x11DC, 0x1216, 0x124F, 0x1290, 0x1291, 0x12AF, 0x12CD, 0x12D1, 0x12EA, 0x1302, 0x1315, 0x1332, 0x133E,
    0x133F, 0x1346, 0x1347, 0x1348, 0x134B, 0x1375,
];

/// The maker's two numbers for a model, its name when it is known, its sensor.
const MODELS: [((u8, u32), &str, Sensor); 81] = [
    ((1, 1), "ATK Zero", Ultra),
    ((1, 2), "ATK A9 Ultimate 3.0", Ultra),
    ((1, 3), "ATK Ghost Ultimate", Ultra),
    ((1, 4), "ATK A9 Mini +", Best),
    ((1, 6), "ATK A9 Air +", Best),
    ((1, 7), "ATK A9 Ultra Max 2.0 +", Ultra),
    ((1, 8), "ATK Zero +", Best),
    ((1, 9), "ATK A9 Ultimate +", Best),
    ((1, 10), "ATK Phantom Ultimate", Best),
    ((1, 11), "", Best),
    ((1, 12), "ATK X1 Ultimate 2.0 +", Best),
    ((1, 13), "ATK X1 Ultra Max 2.0 + Tri-Mode", Best),
    ((1, 14), "ATK X1 Air +", Best),
    ((1, 15), "ATK A9 Ultimate +", Best),
    ((1, 16), "ATK A9 Mini", Ultra),
    ((1, 17), "ATK F1 V3 Ultimate +", Best),
    ((1, 18), "ATK F1 V3 Ultimate +", Best),
    ((1, 19), "ATK F1 V3 Ultra Max", Ultra),
    ((1, 20), "", Best),
    ((1, 21), "ATK Phantom Ultimate", Best),
    ((1, 22), "ATK A9 Ultimate", Ultra),
    ((1, 23), "", Best),
    ((1, 24), "ATK Zero + Gengar", Best),
    ((1, 25), "", Ultra),
    ((1, 26), "ATK A9 Air", Ultra),
    ((1, 27), "ATK F1 V3 Ultimate", Ultra),
    ((1, 28), "ATK F1 V3 Ultimate +", Best),
    ((1, 29), "", Ultra),
    ((1, 30), "", Best),
    ((1, 31), "", Best),
    ((1, 33), "", Best),
    ((1, 34), "", Best),
    ((1, 35), "", Best),
    ((1, 36), "ATK Phantom Ultimate", Best),
    ((1, 38), "", Best),
    ((2, 1), "ATK A9 Pro Max 2.0", Plus),
    ((2, 2), "ATK A9 SE", Light),
    ((2, 3), "ATK A9 2.0", Se),
    ((2, 4), "ATK A9 Plus", Plus),
    ((2, 5), "VXE V3", Light),
    ((2, 6), "VXE V3 Pro", Se),
    ((2, 7), "VXE V3 Plus", Plus),
    ((2, 9), "VXE R1 S", Light),
    ((2, 13), "ATK A9 Plus 2.0", Ultra),
    ((2, 14), "ATK A9 Pro Max 2.0", Ultra),
    ((2, 15), "VXE V3 Pro Max", Core),
    ((2, 16), "ATK X1 SE", Se),
    ((2, 17), "VXE R1 Pro Max 2.0", Ultra),
    ((2, 18), "", Ultra),
    ((2, 19), "VXE R2 SE", Basic),
    ((2, 20), "ATK A9 NB Ultra", Ultra),
    ((2, 21), "VXE V3", Basic),
    ((2, 22), "VXE R1 SE +", Core),
    ((2, 23), "", Ultra),
    ((2, 25), "ATK U2 Plus", Ultra),
    ((2, 26), "ATK A9 Plus", Dm),
    ((2, 27), "ATK A9 Pro Max 2.0", Dm),
    ((2, 28), "VXE R1", Core),
    ((2, 29), "ATK A9 3.0", Core),
    ((2, 30), "VXE V3 Pro", Core),
    ((2, 31), "VXE R1 S", Basic),
    ((2, 32), "ATK A9 SE 3.0", Basic),
    ((2, 33), "ATK X1 SE", Core),
    ((2, 34), "ATK A9 Plus 3.0", Ultra),
    ((2, 35), "ATK A9 Pro Max 3.0", Ultra),
    ((2, 36), "", Ultra),
    ((2, 37), "", Ultra),
    ((2, 38), "ATK A9 3.0", Core),
    ((2, 39), "ATK A9 SE 3.0", Basic),
    ((2, 40), "ATK A9 Plus 3.0", Ultra),
    ((2, 41), "ATK A9 Pro Max 3.0", Ultra),
    ((2, 42), "VXE R1 SE +", Core),
    ((2, 43), "VXE R1", Core),
    ((2, 44), "VXE R1 S", Basic),
    ((2, 45), "VXE V3", Basic),
    ((2, 46), "", Core),
    ((2, 47), "", Core),
    ((2, 48), "VXE V3 Silent", Basic),
    ((2, 49), "VXE V3 Pro Silent", Core),
    ((2, 50), "ATK X1 V3 SE", Core),
    ((5, 3), "", Best),
];

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::color::Rgb;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::onboard::LedEffect;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Mouse {
        config: [u8; 12],
        memory: [u8; 80],
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        let frame = &report[1..];
        assert_eq!((report[0], report.len()), (REPORT, 64));
        assert_eq!(
            frame[0],
            frame[1..].iter().fold(0, |sum: u8, byte| sum.wrapping_add(*byte))
        );
        assert_eq!(frame[4], 1, "asked to the mouse, not to its receiver");
        let given = &frame[7..];
        let mut payload = vec![0];
        match frame[5] {
            7 => payload = vec![64],
            9 => payload = mouse.config.to_vec(),
            15 => payload = vec![1],
            74 => payload = vec![0, 1, 9, 0, 0, 0],
            23 => {
                payload = given[..3].to_vec();
                payload.extend(&mouse.memory[usize::from(given[0])..][..usize::from(given[2])]);
            }
            2 => {
                let at = 3 + 8 * usize::from(given[0]);
                mouse.memory[at..at + 7].copy_from_slice(&given[1..8]);
                if given[9] == 1 {
                    mouse.memory[1] = given[0];
                }
            }
            31 => mouse.memory[74] = given[0],
            27 => mouse.memory[75] = given[0],
            3 => {
                assert_eq!(given[0], 0);
                mouse.config[5] = given[1];
            }
            command => {
                let (_, at, len) = IN_CONFIG.into_iter().find(|(known, ..)| known.0 == command).unwrap();
                mouse.config[at..at + len].copy_from_slice(&given[..len]);
            }
        }
        let mut reply = vec![REPORT, HEAD, 0, 0, frame[4], frame[5], payload.len() as u8];
        reply.extend(payload);
        reply.resize(64, 0);
        Some(reply)
    }

    #[test]
    fn an_atk_with_nearlink_is_read_and_changed() {
        let mut memory = [0; 80];
        memory[1..3].copy_from_slice(&[1, 4]);
        for (index, dpi) in [400u16, 800, 1600, 3200].into_iter().enumerate() {
            let [low, high] = dpi.to_le_bytes();
            memory[3 + 8 * index..][..8].copy_from_slice(&[low, high, low, high, 1, 2, 3, 0]);
        }
        memory[74] = 4;
        let config = [0, 0, 0, 0, 0, 3, 1, 0, 0, 60, 0, 4];
        let fake = Answering::new(Mouse { config, memory }, answer);
        let mut link = AtkNearlink::new(fake.clone(), 0x124F);
        link.settle = Duration::ZERO;
        let mut mouse = connect(link).unwrap();
        assert_eq!((mouse.maker(), mouse.name()), ("ATK", "A9 Ultimate +"));
        let battery = mouse.battery().unwrap().unwrap();
        assert_eq!(
            (battery.level, battery.charging),
            (BatteryLevel::Percent(64), Charging::Charging)
        );
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            (DPI_ACTIVE, 2),
            ("dpi-step-4", 3200),
            ("report-rate", 1000),
            ("lift-off-mm", 10),
            ("sensor-mode", 1),
            ("motion-sync", 1),
            ("auto-sleep", 60),
            ("debounce", 4),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert_eq!(number_of(&options, "dpi-step-5"), None);
        let violet = LedEffect::Fixed {
            color: Rgb::new(9, 8, 7),
        };
        mouse.set_option("dpi-colour-3", OptionValue::Light(violet)).unwrap();
        for (id, value) in [
            ("dpi-step-3", 45_050),
            (DPI_ACTIVE, 3),
            ("report-rate", 8000),
            ("lift-off-mm", 7),
            ("sensor-mode", 2),
            ("long-range", 1),
            ("auto-sleep", 300),
        ] {
            mouse.set_option(id, value.into()).unwrap();
        }
        let state = fake.state();
        assert_eq!((state.memory[1], state.memory[74], state.memory[75]), (2, 5, 1));
        // 45000: it goes by the hundred there.
        assert_eq!(state.memory[19..27], [0xC8, 0xAF, 0xC8, 0xAF, 7, 8, 9, 0]);
        assert_eq!(state.config, [0, 0, 4, 0, 0, 0, 1, 0, 0, 44, 1, 4]);
    }
}
