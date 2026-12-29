//! Ninjutso's mice. The recent ones (Sora V3, TEN) have a command to read each setting, and the
//! one before it to write it. The Sora V2 gives all its settings at once.

use std::thread::sleep;
use std::time::Duration;

use super::field::{Field, degrees};
use super::{DPI_ACTIVE, DPI_STEP, DPI_STEPS, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const PIXART: u16 = 0x093A;
pub const NORDIC: u16 = 0x1915;
pub const REPORTS: &[u8] = &[RECENT, CONTROL];
pub const V2_REPORTS: &[u8] = &[V2, V2_SETTINGS];

const RECENT: u8 = 6;
const CONTROL: u8 = 3;
const RECENT_LEN: usize = 16;

const SORA_V3: [u16; 2] = [0xE010, 0xEB02];
const TEN: [u16; 3] = [0xE020, 0xEA01, 0xEB01];
const RECEIVERS: [u16; 2] = [0xEB01, 0xEB02];

const V2_MICE: [u16; 6] = [0xAE11, 0xAE12, 0xAE13, 0xAE14, 0xAE15, 0xAE16];
/// Those with the newer sensor.
const V2_3950: [u16; 3] = [0xAE14, 0xAE15, 0xAE16];
const V2_RECEIVERS: [u16; 3] = [0xAE1C, 0xAE8C, 0xAE8A];
const V2_FAST_RECEIVERS: [u16; 2] = [0xAE8C, 0xAE8A];

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == PIXART && (SORA_V3.contains(&product) || TEN.contains(&product))
}

pub fn is_v2(vendor: u16, product: u16) -> bool {
    vendor == NORDIC && (V2_MICE.contains(&product) || V2_RECEIVERS.contains(&product))
}

// A place: the command that reads, then the DPI step.
const RATE: u32 = 6;
const LIFT: u32 = 8;
const DPI: u32 = 4;
const ANGLE: u32 = 10;
const SENSOR_MODE: u32 = 12;
const MOTION_SYNC: u32 = 14;
const PROFILE: u32 = 16;
const CHARGING: u32 = 17;
const PERCENT: u32 = 18;
const QUICK_CLICKS: u32 = 23;
const SLEEP: u32 = 25;
const ACTIVE_STEP: u32 = 28;
const STEP_COUNT: u32 = 30;
const LIGHT_MODE: u32 = 32;
const LIGHT_COLOUR: u32 = 34;
const LIGHT_ON: u32 = 38;
const LIGHT_PACE: u32 = 40;
const SLAM: u32 = 42;
const LIGHT_LEVEL: u32 = 48;
const BURST: u32 = 50;
const PAIRED: u32 = 167;

/// Read whole, as one: whether the receiver's light is on, and its effect.
const LIGHT: u32 = LIGHT_ON | 0x100;

/// All that is ever written, by the command that reads it.
const WRITTEN: [u32; 17] = [
    RATE,
    LIFT,
    DPI,
    ANGLE,
    SENSOR_MODE,
    MOTION_SYNC,
    QUICK_CLICKS,
    SLEEP,
    ACTIVE_STEP,
    STEP_COUNT,
    LIGHT_MODE,
    LIGHT_COLOUR,
    LIGHT_ON,
    LIGHT_PACE,
    SLAM,
    LIGHT_LEVEL,
    BURST,
];

const STEPS: u8 = 4;

pub struct Recent<T: Transport> {
    transport: T,
    profile: u8,
    settle: Duration,
}

impl<T: Transport> Recent<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            profile: 1,
            settle: Duration::from_millis(30),
        }
    }

    fn send(&mut self, command: u8, args: &[u8]) -> Result<(), Error> {
        let mut report = [0; RECENT_LEN];
        // Who the mouse is belongs to no profile.
        let profile = match u32::from(command) {
            PROFILE | CHARGING | PERCENT | PAIRED => 0,
            _ => self.profile,
        };
        report[..8].copy_from_slice(&[RECENT, command, 0, 0, 1, 0, args.len() as u8, profile]);
        report[8..8 + args.len()].copy_from_slice(args);
        Ok(self.transport.send_feature(&report)?)
    }

    /// `None`: no answer, or a command it does not have.
    fn try_ask(&mut self, command: u32, args: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        for attempt in 1..=4 {
            self.send(command as u8, args)?;
            sleep(self.settle * attempt.min(2));
            let answer = self.transport.read_feature(RECENT)?;
            let answer = answer.strip_prefix(&[RECENT]).unwrap_or(&answer);
            if answer.first().copied().map(u32::from) == Some(command) && answer.len() > 7 {
                return Ok(Some(answer[7..].to_vec()));
            }
        }
        Ok(None)
    }

    fn ask(&mut self, command: u32, args: &[u8]) -> Result<Vec<u8>, Error> {
        if let Some(answer) = self.try_ask(command, args)? {
            return Ok(answer);
        }
        // Asleep, or without this command?
        match self.try_ask(PROFILE, &[])? {
            Some(_) => Err(Error::Refused(format!("the mouse does not know command {command}"))),
            None => Err(silence()),
        }
    }

    /// Stops the mouse while its DPI changes, as its maker's program does.
    fn hold(&mut self, on: bool) -> Result<(), Error> {
        let mut report = [0; 64];
        let code: [u8; 2] = if on { [27, 26] } else { [28, 27] };
        report[..6].copy_from_slice(&[CONTROL, code[0], code[1], 0, 0, 1]);
        self.transport.send_feature(&report)?;
        sleep(self.settle);
        Ok(())
    }
}

impl<T: Transport + Send> Link for Recent<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if place == LIGHT {
            let on = self.ask(LIGHT_ON, &[])?[0];
            return Ok(vec![on, self.ask(LIGHT_MODE, &[])?[0]]);
        }
        let command = place & 0xFF;
        let step = [(place >> 8) as u8];
        let mut answer = self.ask(command, if command == DPI { &step } else { &[] })?;
        if answer.len() < len {
            return Err(Error::Malformed("a short answer"));
        }
        answer.truncate(len);
        Ok(answer)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if place == LIGHT {
            self.write(LIGHT_ON, &bytes[..1])?;
            return if bytes[0] == 0 {
                Ok(())
            } else {
                self.write(LIGHT_MODE, &bytes[1..])
            };
        }
        let command = place & 0xFF;
        if !WRITTEN.contains(&command) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        let writes = command as u8 - 1;
        if command != DPI {
            self.send(writes, bytes)?;
            sleep(self.settle);
            return Ok(());
        }
        self.hold(true)?;
        let step = (place >> 8) as u8;
        let sent = self.send(writes, &[&[step], bytes].concat());
        // Whatever happened: a mouse left there would not move.
        self.hold(false)?;
        sent
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let percent = self.ask(PERCENT, &[])?[0];
        let charging = self.ask(CHARGING, &[])?[0];
        Ok(Some(battery(percent, charging)))
    }
}

fn battery(percent: u8, charging: u8) -> BatteryStatus {
    BatteryStatus {
        feature: 0,
        level: if percent <= 100 {
            BatteryLevel::Percent(percent)
        } else {
            BatteryLevel::Unknown
        },
        charging: if charging == 0 {
            Charging::Discharging
        } else {
            Charging::Charging
        },
        raw: [percent, charging, 0, 0],
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Recent<T>, product: u16) -> Result<SmallMouse, Error> {
    link.profile = link.try_ask(PROFILE, &[])?.ok_or_else(silence)?[0].max(1);
    let is_receiver = RECEIVERS.contains(&product);
    let model = if is_receiver {
        let paired = link.ask(PAIRED, &[])?;
        u16::from_le_bytes([paired[0], paired[1]])
    } else {
        product
    };
    let is_v3 = SORA_V3.contains(&model);
    let layout = Layout {
        maker: "Ninjutso",
        name: if is_v3 { "Sora V3" } else { "TEN" }.to_owned(),
        fields: fields(is_v3, is_receiver),
        has_battery: true,
        probes: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const RATES: [(u8, i32); 4] = [(1, 1000), (2, 2000), (3, 4000), (4, 8000)];
const LIFTS: [(u8, i32); 3] = [(0, 1), (1, 2), (2, 3)];
const LEVELS: [(u8, i32); 3] = [(0, 1), (1, 2), (2, 3)];
const STEP_NUMBERS: [(u8, i32); 4] = [(0, 1), (1, 2), (2, 3), (3, 4)];

fn fields(is_v3: bool, is_receiver: bool) -> Vec<Field> {
    let mut fields = vec![
        Field::range(DPI_STEPS, (STEP_COUNT, 1), 0, (1, STEPS.into(), 1), 1),
        Field::codes(DPI_ACTIVE, (ACTIVE_STEP, 1), 0, &STEP_NUMBERS),
    ];
    for step in 0..STEPS {
        let by = if is_v3 { 1 } else { 50 };
        fields.push(Field::new(
            format!("{DPI_STEP}{}", step + 1),
            OptionKind::Range {
                min: 50,
                max: if is_v3 { 45_000 } else { 30_000 },
                step: by,
            },
            (DPI | u32::from(step) << 8, 3),
            move |bytes| {
                let count = i32::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                Some(if is_v3 { count } else { (count + 1) * 50 })
            },
            move |bytes, dpi| {
                let count = if is_v3 { dpi } else { dpi / 50 - 1 };
                bytes[..2].copy_from_slice(&u16::try_from(count).ok()?.to_le_bytes());
                // A tenth of a DPI.
                bytes[2] = 0;
                Some(())
            },
        ));
    }
    fields.push(Field::codes("report-rate", (RATE, 1), 0, &RATES));
    fields.push(Field::codes("lift-off", (LIFT, 1), 0, &LIFTS));
    fields.push(Field::switch("motion-sync", (MOTION_SYNC, 1), 0));
    fields.push(degrees((ANGLE, 1), 0, 30));
    let modes: &[(u8, i32)] = &[(0, 0), (1, 1), (2, 2)];
    fields.push(Field::codes(
        "sensor-mode",
        (SENSOR_MODE, 1),
        0,
        &modes[..if is_v3 { 3 } else { 2 }],
    ));
    if is_v3 {
        fields.push(Field::switch("burst", (BURST, 1), 0));
    }
    fields.push(Field::switch("quick-clicks", (QUICK_CLICKS, 1), 0));
    fields.push(Field::codes("slam-clicks", (SLAM, 1), 0, &LEVELS));
    let minutes: Vec<(u8, i32)> = (1..=15).map(|minutes| (minutes, i32::from(minutes) * 60)).collect();
    fields.push(Field::codes("auto-sleep", (SLEEP, 1), 0, &minutes));
    if is_receiver {
        receiver_light(is_v3, &mut fields);
    }
    fields
}

fn receiver_light(is_v3: bool, fields: &mut Vec<Field>) {
    let effects: &[i32] = if is_v3 { &[0, 1, 3] } else { &[0, 1, 2, 3] };
    fields.push(Field::new(
        "receiver-effect",
        OptionKind::Choice(effects.to_vec()),
        (LIGHT, 2),
        |bytes| Some(if bytes[0] == 0 { 0 } else { bytes[1].into() }),
        |bytes, effect| {
            bytes[0] = u8::from(effect != 0);
            if effect != 0 {
                bytes[1] = u8::try_from(effect).ok()?;
            }
            Some(())
        },
    ));
    fields.push(Field::colour("receiver-colour", (LIGHT_COLOUR, 3), 0, |_| ()));
    /// Stored as a delay: the fewer, the faster.
    const SLOWEST: i32 = 20;
    fields.push(Field::new(
        "receiver-pace",
        OptionKind::Range {
            min: 0,
            max: SLOWEST,
            step: 1,
        },
        (LIGHT_PACE, 1),
        |bytes| Some(SLOWEST - i32::from(bytes[0])).filter(|pace| *pace >= 0),
        |bytes, pace| {
            bytes[0] = u8::try_from(SLOWEST - pace).ok()?;
            Some(())
        },
    ));
    if is_v3 {
        fields.push(Field::range(
            "receiver-brightness",
            (LIGHT_LEVEL, 1),
            0,
            (25, 100, 25),
            25,
        ));
    }
}

const V2: u8 = 5;
const V2_LEN: usize = 32;
const V2_SETTINGS: u8 = 4;
const V2_ALL: u8 = 38;
const V2_PROFILE: u8 = 13;
const V2_PAIRED: u8 = 40;
/// Where the settings start in the answer, its report's number included.
const V2_HEADER: usize = 9;

/// The Sora V2: a place is where a setting is among the others.
pub struct SoraV2<T: Transport> {
    transport: T,
    profile: u8,
    /// The 8K model's own report is shorter: how long the settings are.
    settings_len: usize,
    settle: Duration,
}

mod v2 {
    pub const PERCENT: usize = 7;
    pub const CHARGING: usize = 8;
    /// How many DPI steps, then four of two bytes.
    pub const STEPS: u32 = 11;
    pub const ACTIVE_STEP: u32 = 20;
    pub const SENSOR_MODE: u32 = 21;
    pub const LIFT: u32 = 22;
    pub const MOTION_SYNC: u32 = 23;
    pub const RATE: u32 = 24;
    pub const SLAM: u32 = 25;
    pub const LEN: usize = 27;
}

impl<T: Transport> SoraV2<T> {
    pub fn new(transport: T, usb_name: Option<&str>) -> Self {
        let is_short = usb_name.is_some_and(|name| name.trim_end().ends_with("8K"));
        Self {
            transport,
            profile: 0,
            settings_len: if is_short { 73 } else { 703 },
            settle: Duration::from_millis(15),
        }
    }

    fn command(&mut self, command: u8, kind: u8, value: &[u8]) -> Result<(), Error> {
        let mut report = [0; V2_LEN];
        report[..8].copy_from_slice(&[V2, command, 0, 0, 1, 0, self.profile, kind]);
        report[9..9 + value.len()].copy_from_slice(value);
        self.transport.send_feature(&report)?;
        sleep(self.settle);
        Ok(())
    }

    /// The answer, with its report's number first.
    fn answer(&mut self, report: u8, command: u8) -> Result<Option<Vec<u8>>, Error> {
        let mut answer = self.transport.read_feature(report)?;
        if answer.first() == Some(&command) && answer.get(1) != Some(&command) {
            answer.insert(0, report);
        }
        Ok(Some(answer).filter(|answer| answer.get(1) == Some(&command) && answer.len() > V2_HEADER + 1))
    }

    fn read_profile(&mut self) -> Result<(), Error> {
        self.profile = 0;
        for _ in 0..3 {
            self.command(V2_PROFILE, 22, &[])?;
            if let Some(answer) = self.answer(V2, V2_PROFILE)?
                && answer[9] != 0
            {
                self.profile = answer[9];
                return Ok(());
            }
        }
        Err(silence())
    }

    fn settings(&mut self) -> Result<Vec<u8>, Error> {
        let mut request = vec![0; 1 + self.settings_len];
        request[..7].copy_from_slice(&[V2_SETTINGS, V2_ALL, 0, 0, 1, 0, self.profile]);
        self.transport.send_feature(&request)?;
        sleep(self.settle * 6);
        let answer = self.answer(V2_SETTINGS, V2_ALL)?.ok_or_else(silence)?;
        let end = self.settings_len - 1;
        let sum = answer.get(end..end + 2).map(|sum| u16::from_le_bytes([sum[0], sum[1]]));
        let found = answer
            .iter()
            .take(end - 1)
            .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
        if sum != Some(found) {
            return Err(Error::Malformed("the settings do not match their sum"));
        }
        Ok(answer[V2_HEADER..V2_HEADER + v2::LEN].to_vec())
    }
}

impl<T: Transport + Send> Link for SoraV2<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        Ok(self.read_all(&[(place, len)])?.remove(0))
    }

    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        let settings = self.settings()?;
        places
            .iter()
            .map(|&(place, len)| {
                let bytes = settings.get(place as usize..place as usize + len);
                bytes.map(<[u8]>::to_vec).ok_or(Error::Malformed("beyond the settings"))
            })
            .collect()
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let (command, kind) = match place {
            v2::STEPS => (5, 22),
            v2::MOTION_SYNC => (6, 22),
            v2::RATE => (10, 22),
            v2::LIFT => (11, 22),
            v2::ACTIVE_STEP => (14, 22),
            v2::SENSOR_MODE => (23, 22),
            v2::SLAM => (36, 1),
            _ => return Err(Error::Refused("this command is never sent to this mouse".to_owned())),
        };
        self.command(command, kind, bytes)
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let settings = self.settings()?;
        Ok(Some(battery(settings[v2::PERCENT], settings[v2::CHARGING])))
    }
}

pub fn connect_v2<T: Transport + Send + 'static>(mut link: SoraV2<T>, product: u16) -> Result<SmallMouse, Error> {
    link.read_profile()?;
    let model = if V2_RECEIVERS.contains(&product) {
        link.command(V2_PAIRED, 2, &[])?;
        let answer = link.answer(V2, V2_PAIRED)?.ok_or_else(silence)?;
        u16::from_le_bytes([answer[9], answer[10]])
    } else {
        product
    };
    let whole = (v2::STEPS, 9);
    let mut fields = vec![
        Field::range(DPI_STEPS, whole, 0, (1, STEPS.into(), 1), 1),
        Field::codes(DPI_ACTIVE, (v2::ACTIVE_STEP, 1), 0, &STEP_NUMBERS),
    ];
    for step in 0..usize::from(STEPS) {
        let at = 1 + 2 * step;
        fields.push(Field::new(
            format!("{DPI_STEP}{}", step + 1),
            OptionKind::Range {
                min: 50,
                max: 30_000,
                step: 50,
            },
            whole,
            move |bytes| Some((i32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]])) + 1) * 50),
            move |bytes, dpi| {
                bytes[at..at + 2].copy_from_slice(&u16::try_from(dpi / 50 - 1).ok()?.to_le_bytes());
                Some(())
            },
        ));
    }
    if V2_FAST_RECEIVERS.contains(&product) {
        let rates = [(0, 1000), (1, 2000), (2, 4000), (3, 8000)];
        fields.push(Field::codes("report-rate", (v2::RATE, 1), 0, &rates));
    }
    let lifts = if V2_3950.contains(&model) {
        &LIFTS[..]
    } else {
        &LIFTS[1..]
    };
    fields.push(Field::codes("lift-off", (v2::LIFT, 1), 0, lifts));
    fields.push(Field::switch("motion-sync", (v2::MOTION_SYNC, 1), 0));
    fields.push(Field::codes("sensor-mode", (v2::SENSOR_MODE, 1), 0, &[(1, 0), (2, 1)]));
    fields.push(Field::codes("slam-clicks", (v2::SLAM, 1), 0, &LEVELS));
    let layout = Layout {
        maker: "Ninjutso",
        name: "Sora V2".to_owned(),
        fields,
        has_battery: V2_RECEIVERS.contains(&product),
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    #[derive(Default)]
    struct Mouse {
        held: BTreeMap<(u8, u8), Vec<u8>>,
        written: Vec<u8>,
        is_held: bool,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        if report[0] == CONTROL {
            mouse.is_held = report[1] == 27;
            return None;
        }
        assert_eq!((report.len(), report[0]), (16, RECENT));
        let (command, args) = (report[1], &report[8..8 + usize::from(report[6])]);
        let is_dpi = matches!(command, 3 | 4);
        let step = if is_dpi { args[0] } else { 0 };
        let mut reply = vec![RECENT, 0, 0, 0, 0, 0, 0, 0];
        if let Some(bytes) = mouse.held.get(&(command, step)) {
            reply[1] = command;
            reply.extend(bytes);
        } else if mouse.held.contains_key(&(command + 1, step)) {
            assert_eq!(mouse.is_held, is_dpi);
            mouse.written.push(command);
            let args = if is_dpi { &args[1..] } else { args };
            mouse.held.insert((command + 1, step), args.to_vec());
        }
        reply.resize(16, 0);
        Some(reply)
    }

    fn open(product: u16) -> (SmallMouse, Answering<Mouse>) {
        let mut mouse = Mouse::default();
        for (command, bytes) in [
            (6, vec![1]),
            (8, vec![1]),
            (10, vec![0xFE]),
            (12, vec![2]),
            (14, vec![1]),
            (16, vec![1]),
            (17, vec![0]),
            (18, vec![55]),
            (25, vec![5]),
            (28, vec![0]),
            (30, vec![2]),
            (32, vec![3]),
            (34, vec![1, 2, 3]),
            (38, vec![1]),
            (40, vec![5]),
            (42, vec![1]),
            (48, vec![2]),
            (50, vec![0]),
            (167, vec![0x10, 0xE0]),
        ] {
            mouse.held.insert((command, 0), bytes);
        }
        for step in 0..4 {
            mouse.held.insert((4, step), vec![0x90, 1 + step, 0]);
        }
        let fake = Answering::new(mouse, answer);
        let mut link = Recent::new(fake.clone());
        link.settle = Duration::ZERO;
        (connect(link, product).unwrap(), fake)
    }

    #[test]
    fn a_receiver_shows_its_mouse_and_its_light() {
        let (mut mouse, fake) = open(0xEB02);
        assert_eq!(mouse.name(), "Sora V3");
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", Some(2)),
            ("dpi-step-1", Some(400)),
            ("dpi-step-3", None),
            ("rotation", Some(-2)),
            ("sensor-mode", Some(2)),
            ("auto-sleep", Some(300)),
            ("receiver-effect", Some(3)),
            ("receiver-pace", Some(15)),
            ("receiver-brightness", Some(50)),
            // It says nothing of this one.
            ("quick-clicks", None),
        ] {
            assert_eq!(number_of(&options, id), value, "{id}");
        }
        assert!(fake.state().written.is_empty());
        mouse.set_option("dpi-step-1", 801.into()).unwrap();
        mouse.set_option("receiver-effect", 0.into()).unwrap();
        let state = fake.state();
        assert_eq!((state.is_held, state.held[&(4, 0)].clone()), (false, vec![0x21, 3, 0]));
        assert_eq!(state.written, [3, 37]);
    }

    /// The settings of a Sora V2, from byte 0 of the answer.
    #[allow(clippy::ptr_arg)] // `Answering` takes it as a pointer to exactly this signature
    fn answer_v2(settings: &mut Vec<u8>, report: &[u8]) -> Option<Vec<u8>> {
        let at = |place: u32| V2_HEADER + place as usize;
        let mut reply = report.to_vec();
        match report[1] {
            V2_ALL => {
                assert_eq!((report.len(), report[6]), (704, 1));
                let sum: u16 = settings[..701].iter().map(|byte| u16::from(*byte)).sum();
                settings[702..704].copy_from_slice(&sum.to_le_bytes());
                return Some(settings.clone());
            }
            V2_PROFILE => reply[9] = 1,
            V2_PAIRED => reply[9..11].copy_from_slice(&[0x14, 0xAE]),
            5 => settings[at(v2::STEPS)..][..9].copy_from_slice(&report[9..18]),
            11 => settings[at(v2::LIFT)] = report[9],
            36 => {
                assert_eq!(report[7], 1);
                settings[at(v2::SLAM)] = report[9];
            }
            command => panic!("{command}"),
        }
        Some(reply)
    }

    #[test]
    fn a_sora_v2_gives_all_at_once() {
        let mut settings = vec![0; 704];
        settings[..2].copy_from_slice(&[V2_SETTINGS, V2_ALL]);
        settings[V2_HEADER + 7] = 90;
        settings[V2_HEADER + 11..][..5].copy_from_slice(&[2, 7, 0, 15, 0]);
        settings[V2_HEADER + 20..][..6].copy_from_slice(&[1, 1, 1, 1, 0, 1]);
        let fake = Answering::new(settings, answer_v2);
        let mut link = SoraV2::new(fake.clone(), None);
        link.settle = Duration::ZERO;
        let mut mouse = connect_v2(link, 0xAE8C).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        assert_eq!(number_of(&options, "dpi-step-2"), Some(800));
        assert_eq!(number_of(&options, "dpi-active"), Some(2));
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("dpi-step-3", 1600.into()).unwrap();
        mouse.set_option("lift-off", 1.into()).unwrap();
        mouse.set_option("slam-clicks", 3.into()).unwrap();
        assert_eq!(fake.state()[V2_HEADER + 11..][..7], [3, 7, 0, 15, 0, 31, 0]);
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(90));
    }
}
