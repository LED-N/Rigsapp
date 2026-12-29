//! Angry Miao's Infinity .97 and .100R2: frames of Airoha's RACE protocol, cut in feature reports.
//! Read in the maker's web application by the only source there is, which never tried them.
//! Through the receiver, the mouse only answers once the receiver was asked who is there.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::buttons::{Button, Buttons, role};
use super::field::{Field, Steps};
use super::{DPI_ACTIVE, Layout, Link, SmallMouse, silence, unknown_place};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

/// MediaTek's number, which is on many other things: only with these products.
pub const MEDIATEK: u16 = 0x0E8D;
pub const ANGRY_MIAO: u16 = 0x35A1;

const FEATURE: u8 = 0x14;
const OUTPUT: u8 = 6;
pub const REPORTS: &[u8] = &[FEATURE, OUTPUT];
const REPORT_LEN: usize = 62;
const CHUNK: usize = 59;
const TIMEOUT: Duration = Duration::from_millis(1200);
const RECEIVER_TIMEOUT: Duration = Duration::from_secs(3);
/// Between two looks at the feature report.
const LOOK_EVERY: Duration = Duration::from_millis(8);
/// Before what has no answer is read again.
const SETTLE: Duration = Duration::from_millis(60);

/// What is plugged in, then the mouse of a receiver.
const PLUGGED_IN: u8 = 0;
const FAR: u8 = 0x80;

/// Every command that may be sent: never the firmware, a reset, the pairing nor the raw memory.
mod command {
    pub const RECEIVER_MODE: u16 = 0x2C83;
    pub const LINK_TYPE: u16 = 0x2CB2;
    pub const PRESENT: u16 = 0x2C94;
    pub const PAIRED: u16 = 0x2C96;
    pub const SET_RECEIVER_LIGHT: u16 = 0x300D;
    pub const RECEIVER_LIGHT: u16 = 0x300E;
    pub const SET_RATE: u16 = 0x3010;
    pub const RATE: u16 = 0x3011;
    pub const SET_SLEEP: u16 = 0x3012;
    pub const SLEEP: u16 = 0x3013;
    pub const SET_BUTTON: u16 = 0x30C2;
    pub const BUTTON: u16 = 0x30C3;
    pub const SET_STEP: u16 = 0x30C4;
    pub const STEPS: u16 = 0x30C5;
    pub const SET_STEP_COUNT: u16 = 0x30C6;
    pub const SET_STEP_IN_USE: u16 = 0x30C7;
    pub const BATTERY: u16 = 0x30CF;
    pub const SET_DEBOUNCE: u16 = 0x30E8;
    pub const DEBOUNCE: u16 = 0x30E9;
    /// The settings of one byte: how each is read. It is written by the command before.
    pub const LIFT: u16 = 0x30CD;
    pub const MOTION_SYNC: u16 = 0x30D3;
    pub const ANGLE_SNAPPING: u16 = 0x30D5;
    pub const RIPPLE: u16 = 0x30D7;
    pub const BLAST: u16 = 0x30DF;
    pub const BYTES: [u16; 5] = [LIFT, MOTION_SYNC, ANGLE_SNAPPING, RIPPLE, BLAST];
}

const fn place(command: u16, len: usize) -> (u32, usize) {
    (command as u32, len)
}

/// The rate, then the debounce of the cable, of the receiver and of Bluetooth: they go together.
const SPEED: (u32, usize) = place(command::RATE, 5);
/// Three parts for the receiver, 0, three parts for Bluetooth, 0: two bytes each.
const SLEEP: (u32, usize) = place(command::SLEEP, 16);
/// How many steps, the one in use, then X and Y of each.
const STEPS: (u32, usize) = place(command::STEPS, 2 + 4 * MOST_STEPS);
const MOST_STEPS: usize = 8;
const RECEIVER_LIGHT: (u32, usize) = place(command::RECEIVER_LIGHT, 13);
/// What follows a button's number: its job and up to four more bytes. The number is on top of
/// the place.
const JOB_LEN: usize = 5;

/// What ends the sleep times, as the maker's application writes them.
const SLEEP_END: [u8; 8] = [60, 0, 30, 0, 60, 0, 30, 0];
const NEVER: u16 = 0xFFFF;

const RATES: [i32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];
/// The debounce in milliseconds, then what it is for the mouse at up to 1000, 2000, 4000 and
/// 8000 Hz.
const DELAYS: [(i32, [u8; 4]); 7] = [
    (30, [10, 20, 39, 79]),
    (25, [8, 16, 31, 63]),
    (20, [6, 12, 23, 47]),
    (15, [4, 8, 15, 31]),
    (10, [3, 4, 7, 15]),
    (5, [2, 2, 3, 7]),
    (0, [0, 0, 0, 0]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Model {
    Infinity97,
    Infinity100R2,
}

impl Model {
    fn of(vendor: u16, product: u16) -> Option<Self> {
        match (vendor, product) {
            (MEDIATEK, 0x0880 | 0x0703) | (ANGRY_MIAO, 0x0035) => Some(Self::Infinity97),
            (MEDIATEK, 0x0881 | 0x0704) => Some(Self::Infinity100R2),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Infinity97 => "Infinity .97",
            Self::Infinity100R2 => "Infinity .100R2",
        }
    }

    /// The number of its left button.
    fn first_button(self) -> u8 {
        match self {
            Self::Infinity97 => 1,
            Self::Infinity100R2 => 0xF0,
        }
    }
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    Model::of(vendor, product).is_some()
}

/// Some numbers are the mouse's and its receiver's: only the name tells.
fn is_receiver(vendor: u16, product: u16, usb_name: Option<&str>) -> bool {
    let is_named_so = || {
        let name = usb_name.unwrap_or_default().to_lowercase();
        ["dongle", "receiver", "2.4"].iter().any(|word| name.contains(word))
    };
    match (vendor, product) {
        (MEDIATEK, 0x0703 | 0x0704) => true,
        (MEDIATEK, 0x0880) | (ANGRY_MIAO, _) => is_named_so(),
        _ => false,
    }
}

pub struct Infinity<T: Transport> {
    transport: T,
    model: Model,
    is_receiver: bool,
    /// The mouse, as the frames name it.
    mouse: u8,
    by_feature: bool,
    is_waiting: bool,
}

impl<T: Transport + Send> Infinity<T> {
    pub fn new(transport: T, vendor: u16, product: u16, usb_name: Option<&str>) -> Option<Self> {
        Some(Self {
            transport,
            model: Model::of(vendor, product)?,
            is_receiver: is_receiver(vendor, product, usb_name),
            mouse: PLUGGED_IN,
            by_feature: true,
            is_waiting: true,
        })
    }

    fn wait(&self, time: Duration) {
        if self.is_waiting {
            sleep(time);
        }
    }

    fn send(&mut self, device: u8, command: u16, data: &[u8]) -> Result<(), Error> {
        let mut frame = vec![0x05, 0x5A];
        frame.extend((data.len() as u16 + 2).to_le_bytes());
        frame.extend(command.to_le_bytes());
        frame.extend(data);
        for part in frame.chunks(CHUNK) {
            let mut report = vec![FEATURE, part.len() as u8, device];
            report.extend(part);
            report.resize(REPORT_LEN, 0);
            if self.by_feature {
                if self.transport.send_feature(&report).is_ok() {
                    continue;
                }
                // Some only have the plain reports.
                self.by_feature = false;
            }
            report[0] = OUTPUT;
            self.transport.write(&report)?;
        }
        Ok(())
    }

    /// One more part of what the mouse says, if it says something.
    fn listen(&mut self, left: Duration) -> Result<Option<Vec<u8>>, Error> {
        let report = if self.by_feature {
            Some(self.transport.read_feature(FEATURE)?)
        } else {
            self.transport.read(left)?
        };
        let part = report.as_deref().and_then(|report| {
            let &[_, len, _, ref part @ ..] = report else {
                return None;
            };
            part.get(..usize::from(len)).filter(|part| !part.is_empty())
        });
        Ok(part.map(<[u8]>::to_vec))
    }

    fn ask(&mut self, device: u8, command: u16, data: &[u8]) -> Result<Vec<u8>, Error> {
        if !self.by_feature {
            while self.transport.read(Duration::ZERO)?.is_some() {}
        }
        self.send(device, command, data)?;
        let timeout = if self.is_receiver { RECEIVER_TIMEOUT } else { TIMEOUT };
        let end = Instant::now() + timeout;
        let mut said: Vec<u8> = Vec::new();
        let mut last = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let part = self.listen(left)?;
            let is_first = |part: &[u8]| matches!(part, [0x05 | 0x15, 0x5A..=0x5D, ..]);
            // Looked at too early, it still says the part before.
            let part = part.filter(|part| *part != last && (is_first(part) || !said.is_empty()));
            let Some(part) = part else {
                if !self.is_waiting {
                    break;
                }
                if self.by_feature {
                    self.wait(LOOK_EVERY);
                }
                continue;
            };
            if is_first(&part) {
                said.clear();
            }
            said.extend(&part);
            last = part;
            while let Some((heard, answer, len)) = frame(&said) {
                if heard == command {
                    return Ok(answer);
                }
                said.drain(..len);
            }
            if self.by_feature {
                self.wait(LOOK_EVERY);
            }
        }
        Err(silence())
    }

    /// What follows the "done" of an answer.
    fn read_setting(&mut self, command: u16, data: &[u8]) -> Result<Vec<u8>, Error> {
        let answer = self.ask(self.mouse, command, data)?;
        match answer.split_first() {
            Some((0, rest)) => Ok(rest.to_vec()),
            _ => Err(Error::Refused("the mouse refused".to_owned())),
        }
    }

    fn change(&mut self, command: u16, data: &[u8]) -> Result<(), Error> {
        self.read_setting(command, data).map(|_| ())
    }

    /// The maker's application opens the receiver this way, each time.
    fn reach(&mut self) -> Result<(), Error> {
        if !self.is_receiver {
            return Ok(());
        }
        self.ask(PLUGGED_IN, command::RECEIVER_MODE, &[0x12, 0])?;
        if !self.by_feature {
            return Ok(());
        }
        self.ask(PLUGGED_IN, command::LINK_TYPE, &[6])?;
        let mut is_there = false;
        for list in [command::PRESENT, command::PAIRED] {
            // A record of ten bytes for each mouse.
            let list = self.ask(PLUGGED_IN, list, &[])?;
            is_there |= list.first() == Some(&0) && list.len() > 10;
        }
        if !is_there {
            return Err(silence());
        }
        self.mouse = FAR;
        Ok(())
    }

    fn write_steps(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let (at, len) = STEPS;
        let before = self.read(at, len)?;
        let mut again = before[1] != bytes[1];
        for step in 0..MOST_STEPS {
            let record = 2 + 4 * step..6 + 4 * step;
            if before[record.clone()] != bytes[record.clone()] {
                let mut data = vec![step as u8];
                data.extend(&bytes[record]);
                self.change(command::SET_STEP, &data)?;
                again |= step == usize::from(bytes[1]);
            }
        }
        if before[0] != bytes[0] {
            self.change(command::SET_STEP_COUNT, &bytes[..1])?;
            again = true;
        }
        // The step in use is only taken into account when it is chosen again.
        if again {
            let last = bytes[0].saturating_sub(1);
            self.change(command::SET_STEP_IN_USE, &[bytes[1].min(last)])?;
        }
        Ok(())
    }
}

/// The first whole frame: its command, what follows, and how long it all is.
fn frame(bytes: &[u8]) -> Option<(u16, Vec<u8>, usize)> {
    let &[_, _, low, high, command_low, command_high, ..] = bytes else {
        return None;
    };
    let len = usize::from(u16::from_le_bytes([low, high])) + 4;
    let data = bytes.get(6..len)?.to_vec();
    Some((u16::from_le_bytes([command_low, command_high]), data, len))
}

/// The number of a button on top of its place.
fn button_of(place: u32) -> Option<u8> {
    (place as u16 == command::BUTTON).then_some((place >> 16) as u8)
}

/// How many bytes follow a job this program knows.
fn details(job: u8) -> Option<usize> {
    match job {
        0..=5 | 12 | 13 => Some(0),
        11 => Some(3),
        6 => Some(4),
        _ => None,
    }
}

impl<T: Transport + Send> Link for Infinity<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let short = Error::Malformed("the mouse says less than it should");
        if let Some(button) = button_of(place) {
            let mut job = self.read_setting(command::BUTTON, &[button])?;
            if job.len() < 2 || job[0] != button {
                return Err(short);
            }
            job.remove(0);
            job.resize(len, 0);
            return Ok(job);
        }
        match (place, len) {
            SPEED => {
                let rate = self.read_setting(command::RATE, &[])?;
                let delays = self.read_setting(command::DEBOUNCE, &[])?;
                match (rate.get(..2), delays.get(..3)) {
                    (Some(rate), Some(delays)) => Ok([rate, delays].concat()),
                    _ => Err(short),
                }
            }
            SLEEP => {
                // With or without its "done".
                let said = self.ask(self.mouse, command::SLEEP, &[])?;
                let times = &said[said.len() % 2..];
                if times.len() < 14 {
                    return Err(short);
                }
                let mut times = times[..times.len().min(len)].to_vec();
                times.resize(len, 0);
                Ok(times)
            }
            STEPS => {
                let said = self.read_setting(command::STEPS, &[])?;
                let &[count, _, ref axes @ ..] = &said[..] else {
                    return Err(short);
                };
                // Every X, then every Y; the colours after them are not changed here.
                let told = if axes.len() >= 4 * MOST_STEPS {
                    MOST_STEPS
                } else {
                    usize::from(count)
                };
                if told > MOST_STEPS || axes.len() < 4 * told {
                    return Err(short);
                }
                let mut bytes = said[..2].to_vec();
                for step in 0..told {
                    bytes.extend(&axes[2 * step..][..2]);
                    bytes.extend(&axes[2 * (told + step)..][..2]);
                }
                bytes.resize(len, 0);
                Ok(bytes)
            }
            RECEIVER_LIGHT => {
                let mut light = self.ask(PLUGGED_IN, command::RECEIVER_LIGHT, &[])?;
                if light.len() < len {
                    return Err(short);
                }
                light.truncate(len);
                Ok(light)
            }
            (place, 1) if command::BYTES.contains(&(place as u16)) => {
                let command = place as u16;
                let said = self.ask(self.mouse, command, &[])?;
                match said[..] {
                    [0, value, ..] => Ok(vec![value]),
                    [value] if command == command::BLAST => Ok(vec![value]),
                    _ => Err(short),
                }
            }
            _ => Err(unknown_place()),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if let Some(button) = button_of(place) {
            let Some(len) = bytes.first().and_then(|job| details(*job)) else {
                return Err(Error::Refused("only its maker's program knows this job".to_owned()));
            };
            let before = self.read(place, JOB_LEN)?;
            if details(before[0]).is_none() {
                // A key or a macro: it could not be given back.
                return Err(Error::Refused(
                    "its maker's program gave this button a job only it can undo".to_owned(),
                ));
            }
            let mut data = vec![button];
            data.extend(&bytes[..=len]);
            return self.change(command::SET_BUTTON, &data);
        }
        match (place, bytes.len()) {
            SPEED => {
                let before = self.read(place, bytes.len())?;
                if before[..2] != bytes[..2] {
                    self.change(command::SET_RATE, &bytes[..2])?;
                }
                if before[..2] != bytes[..2] || before[2..] != bytes[2..] {
                    self.change(command::SET_DEBOUNCE, &bytes[2..])?;
                }
                Ok(())
            }
            SLEEP => self.change(command::SET_SLEEP, &[bytes, &SLEEP_END].concat()),
            STEPS => self.write_steps(bytes),
            RECEIVER_LIGHT => {
                // No answer to this one.
                self.send(PLUGGED_IN, command::SET_RECEIVER_LIGHT, bytes)?;
                self.wait(SETTLE);
                Ok(())
            }
            (place, 1) if command::BYTES.contains(&(place as u16)) => self.change(place as u16 - 1, bytes),
            _ => Err(unknown_place()),
        }
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let said = self.read_setting(command::BATTERY, &[])?;
        let is_charging = said.len() >= 4 && said[0] != 0;
        // A short answer only has the level.
        let percent = if said.len() >= 6 { said.get(1) } else { said.first() };
        let Some(percent) = percent.copied().filter(|percent| *percent <= 100) else {
            return Ok(None);
        };
        Ok(Some(BatteryStatus {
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

pub fn connect<T: Transport + Send + 'static>(mut link: Infinity<T>) -> Result<SmallMouse, Error> {
    link.reach()?;
    // A receiver alone says nothing of its mouse.
    link.read(STEPS.0, STEPS.1)?;
    let layout = Layout {
        maker: "Angry Miao",
        name: link.model.name().to_owned(),
        fields: fields(link.is_receiver),
        buttons: Some(buttons(link.model)),
        has_battery: true,
        probes: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn rate_of(bytes: &[u8]) -> i32 {
    u16::from_le_bytes([bytes[0], bytes[1]]).into()
}

/// The place of this rate in [`DELAYS`].
fn delays_at(rate: i32) -> usize {
    match rate {
        2000 => 1,
        4000 => 2,
        8000 => 3,
        _ => 0,
    }
}

fn delay(bytes: &[u8]) -> i32 {
    let at = delays_at(rate_of(bytes));
    let nearest = DELAYS.iter().min_by_key(|(_, codes)| codes[at].abs_diff(bytes[2]));
    nearest.map_or(0, |(delay, _)| *delay)
}

fn put_delay(bytes: &mut [u8], delay: i32) -> Option<()> {
    let at = delays_at(rate_of(bytes));
    let (_, codes) = DELAYS.iter().find(|(known, _)| *known == delay)?;
    bytes[2..5].copy_from_slice(&[codes[at], codes[at], codes[0]]);
    Some(())
}

/// One of the two sleep times, from `at`: three parts that add up.
fn sleep_time(id: &str, at: usize) -> Field {
    Field::new(
        id,
        OptionKind::Choice(vec![15, 30, 60, 600, 1800, 3600, 0]),
        SLEEP,
        move |bytes| {
            let parts = bytes.get(at..at + 6)?.chunks(2);
            let whole: i32 = parts
                .map(|part| i32::from(u16::from_le_bytes([part[0], part[1]])))
                .sum();
            Some(if whole == i32::from(NEVER) { 0 } else { whole })
        },
        move |bytes, seconds| {
            let whole = if seconds == 0 {
                NEVER
            } else {
                u16::try_from(seconds).ok()?
            };
            let third = whole / 3;
            for (index, part) in [third, third, whole - 2 * third].into_iter().enumerate() {
                bytes[at + 2 * index..][..2].copy_from_slice(&part.to_le_bytes());
            }
            Some(())
        },
    )
}

fn fields(is_receiver: bool) -> Vec<Field> {
    let numbers: Vec<(u8, i32)> = (0..MOST_STEPS as u8).map(|step| (step, i32::from(step) + 1)).collect();
    let byte = |command| place(command, 1);
    let mut fields = Steps {
        whole: STEPS,
        count: 0,
        first: 2,
        stride: 4,
        x: 0,
        has_y: true,
        is_big_endian: false,
        most: MOST_STEPS,
        range: (50, 30_000, 50),
    }
    .fields();
    fields.extend([
        Field::codes(DPI_ACTIVE, STEPS, 1, &numbers),
        Field::new(
            "report-rate",
            OptionKind::Choice(RATES.to_vec()),
            SPEED,
            |bytes| Some(rate_of(bytes)),
            |bytes, rate| {
                // The same debounce has another number at another rate.
                let delay = delay(bytes);
                bytes[..2].copy_from_slice(&u16::try_from(rate).ok()?.to_le_bytes());
                put_delay(bytes, delay)
            },
        ),
        Field::new(
            "debounce",
            OptionKind::Choice(DELAYS.iter().rev().map(|(delay, _)| *delay).collect()),
            SPEED,
            |bytes| Some(delay(bytes)),
            put_delay,
        ),
        Field::codes("lift-off", byte(command::LIFT), 0, &[(0, 1), (1, 2), (2, 3)]),
        Field::switch("motion-sync", byte(command::MOTION_SYNC), 0),
        Field::switch("angle-snapping", byte(command::ANGLE_SNAPPING), 0),
        Field::switch("ripple-control", byte(command::RIPPLE), 0),
        // Its maker says "Blast Mode".
        Field::switch("high-performance", byte(command::BLAST), 0),
        sleep_time("auto-sleep", 0),
        sleep_time("auto-sleep-bluetooth", 8),
    ]);
    if is_receiver {
        fields.extend(receiver_light());
    }
    fields
}

fn receiver_light() -> [Field; 4] {
    [
        Field::new(
            "receiver-effect",
            // Off, steady, breathing, flow, mosaic, aurora, night city, arc.
            OptionKind::Choice(vec![0, 1, 10, 11, 12, 13, 14, 15]),
            RECEIVER_LIGHT,
            |bytes| match bytes {
                [0, ..] => Some(0),
                [_, 1, ..] => Some(1),
                [_, effect @ 2..=7, ..] => Some(i32::from(*effect) + 8),
                _ => None,
            },
            |bytes, effect| {
                bytes[0] = u8::from(effect != 0);
                match effect {
                    0 => {}
                    1 => bytes[1] = 1,
                    _ => bytes[1] = u8::try_from(effect - 8).ok()?,
                }
                Some(())
            },
        ),
        Field::light(
            "receiver-colour",
            &[1],
            RECEIVER_LIGHT,
            |bytes| Some(LedEffect::Fixed { color: colour(bytes) }),
            |bytes, effect| {
                let LedEffect::Fixed { color } = effect else {
                    return None;
                };
                put_colour(bytes, color);
                Some(())
            },
        ),
        Field::new(
            "receiver-pace",
            OptionKind::Range {
                min: 1,
                max: 20,
                step: 1,
            },
            RECEIVER_LIGHT,
            |bytes| Some((i32::from(bytes[11]) - 80).abs().clamp(1, 20)),
            |bytes, pace| {
                bytes[11] = u8::try_from(pace + 80).ok()?;
                Some(())
            },
        ),
        Field::range("receiver-brightness", RECEIVER_LIGHT, 12, (1, 255, 1), 1),
    ]
}

/// The whole colour wheel, for this receiver: six ramps.
const HUES: i32 = 1530;

/// The first of its three colours.
fn colour(bytes: &[u8]) -> Rgb {
    let hue = i32::from(u16::from_be_bytes([bytes[2], bytes[3]])) % HUES;
    let up = hue % 255;
    let pure = match hue / 255 {
        0 => [255, up, 0],
        1 => [255 - up, 255, 0],
        2 => [0, 255, up],
        3 => [0, 255 - up, 255],
        4 => [up, 0, 255],
        _ => [255, 0, 255 - up],
    };
    // Its brightness is another setting.
    let strength = i32::from(bytes[4].min(100));
    Rgb::from_bytes(pure.map(|part| (255 - (255 - part) * strength / 100) as u8))
}

/// The two others, of the moving effects, stay as far from it on the wheel as they were.
fn put_colour(bytes: &mut [u8], color: Rgb) {
    let [red, green, blue] = color.to_bytes().map(i32::from);
    let most = red.max(green).max(blue);
    let span = most - red.min(green).min(blue);
    let from = i32::from(u16::from_be_bytes([bytes[2], bytes[3]]));
    let to = if span == 0 {
        from
    } else if most == red {
        (green - blue) * 255 / span
    } else if most == green {
        510 + (blue - red) * 255 / span
    } else {
        1020 + (red - green) * 255 / span
    };
    let strength = if most == 0 { 0 } else { span * 100 / most };
    for at in [2, 5, 8] {
        let hue = i32::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
        let hue = (hue - from + to).rem_euclid(HUES) as u16;
        bytes[at..at + 2].copy_from_slice(&hue.to_be_bytes());
        // 0 is not a strength it takes.
        bytes[at + 2] = strength.clamp(1, 100) as u8;
    }
}

fn buttons(model: Model) -> Buttons {
    let click = Remap::Mouse;
    let own = [
        (role::LEFT, click(1)),
        (role::RIGHT, click(2)),
        (role::MIDDLE, click(3)),
        (role::FORWARD, click(5)),
        (role::BACK, click(4)),
    ];
    // Six and seven are the wheel, or the two buttons that scroll on the .100R2: this program has
    // no name for scrolling, so they stay as they are.
    let list = own
        .into_iter()
        .zip(model.first_button()..)
        .map(|((role, own), number)| Button {
            role,
            place: u32::from(number) << 16 | u32::from(command::BUTTON),
            len: JOB_LEN,
            at: 0,
            own,
        });
    Buttons {
        list: list.collect(),
        decode,
        encode,
    }
}

fn decode(job: &[u8]) -> Option<Remap> {
    let &[kind, first, second, ..] = job else { return None };
    Some(match kind {
        0 => Remap::Nothing,
        1..=3 => Remap::Mouse(kind),
        // Forward comes first here.
        4 => Remap::Mouse(5),
        5 => Remap::Mouse(4),
        6 => Remap::Media(u16::from_le_bytes([first, second])),
        11 => Remap::Special(match first {
            0 => Special::DpiUp,
            1 => Special::DpiDown,
            3 => Special::DpiCycle,
            _ => return None,
        }),
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    Some(match job {
        Remap::Nothing => vec![0; JOB_LEN],
        Remap::Mouse(button @ 1..=3) => vec![button, 0, 0, 0, 0],
        Remap::Mouse(4) => vec![5, 0, 0, 0, 0],
        Remap::Mouse(5) => vec![4, 0, 0, 0, 0],
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            vec![6, low, high, 0, 0]
        }
        Remap::Special(Special::DpiUp) => vec![11, 0, 0, 0, 0],
        Remap::Special(Special::DpiDown) => vec![11, 1, 0, 0, 0],
        Remap::Special(Special::DpiCycle) => vec![11, 3, 0, 0, 0],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::super::number_of;
    use super::*;
    use crate::logitech_hidpp20::options::OptionValue;
    use crate::transport::TransportError;

    /// What the mouse holds is under the command that reads it, its "done" left out.
    #[derive(Default)]
    struct State {
        held: HashMap<u16, Vec<u8>>,
        buttons: HashMap<u8, Vec<u8>>,
        sent: Vec<(u8, u16, Vec<u8>)>,
        has_feature: bool,
        is_mouse_there: bool,
        parts: VecDeque<Vec<u8>>,
    }

    #[derive(Clone)]
    struct Fake(Arc<Mutex<State>>);

    impl Fake {
        fn new(has_feature: bool) -> Self {
            let mut steps = vec![2, 1];
            for axis in [[800u16, 1600], [800, 1600]] {
                steps.extend(axis.iter().flat_map(|dpi| dpi.to_le_bytes()));
                steps.extend([0; 12]);
            }
            // Their colours.
            steps.extend([7; 24]);
            let sleep: Vec<u8> = [20u16, 20, 20, 0, 0x5555, 0x5555, 0x5555, 0]
                .iter()
                .flat_map(|part| part.to_le_bytes())
                .collect();
            let held = [
                (command::RATE, vec![0xE8, 3]),
                (command::DEBOUNCE, vec![3, 3, 3]),
                (command::LIFT, vec![2]),
                (command::MOTION_SYNC, vec![1]),
                (command::ANGLE_SNAPPING, vec![0]),
                (command::RIPPLE, vec![0]),
                (command::BLAST, vec![0]),
                (command::STEPS, steps),
                (command::SLEEP, sleep),
                (command::BATTERY, vec![0, 77, 0, 0, 0, 0]),
                (
                    command::RECEIVER_LIGHT,
                    vec![1, 2, 0, 0, 100, 0, 255, 100, 1, 254, 100, 90, 200],
                ),
            ];
            Self(Arc::new(Mutex::new(State {
                held: held.into(),
                has_feature,
                is_mouse_there: true,
                ..State::default()
            })))
        }

        fn state(&self) -> MutexGuard<'_, State> {
            self.0.lock().unwrap()
        }

        fn take(&self, report: &[u8]) {
            let mut state = self.state();
            assert_eq!(report.len(), REPORT_LEN);
            let (heard, data, _) = frame(&report[3..]).unwrap();
            let device = report[2];
            state.sent.push((device, heard, data.clone()));
            let is_remapped = |button: &u8| (0xF0..=0xF6).contains(button);
            let mut answer = vec![0];
            match heard {
                command::PRESENT | command::PAIRED => {
                    if state.is_mouse_there {
                        answer.extend([1; 10]);
                    }
                }
                command::RECEIVER_MODE | command::LINK_TYPE => {}
                command::SET_RECEIVER_LIGHT => {
                    state.held.insert(command::RECEIVER_LIGHT, data);
                    return;
                }
                command::RECEIVER_LIGHT => answer = state.held[&heard].clone(),
                command::BUTTON => {
                    let button = data[0];
                    let job = if is_remapped(&button) { button - 0xEF } else { button };
                    answer.push(button);
                    answer.extend(state.buttons.get(&button).cloned().unwrap_or_else(|| vec![job]));
                }
                command::SET_BUTTON => {
                    state.buttons.insert(data[0], data[1..].to_vec());
                }
                command::SET_STEP => {
                    let steps = state.held.get_mut(&command::STEPS).unwrap();
                    let at = 2 + 2 * usize::from(data[0]);
                    steps[at..at + 2].copy_from_slice(&data[1..3]);
                    steps[at + 16..at + 18].copy_from_slice(&data[3..5]);
                }
                command::SET_STEP_COUNT => state.held.get_mut(&command::STEPS).unwrap()[0] = data[0],
                command::SET_STEP_IN_USE => state.held.get_mut(&command::STEPS).unwrap()[1] = data[0],
                command::SET_SLEEP => {
                    assert_eq!(data[16..], SLEEP_END);
                    state.held.insert(command::SLEEP, data[..16].to_vec());
                }
                command::SET_RATE | command::SET_DEBOUNCE => {
                    state.held.insert(heard + 1, data);
                }
                _ if state.held.contains_key(&heard) => answer.extend(&state.held[&heard]),
                _ if command::BYTES.contains(&(heard + 1)) => {
                    state.held.insert(heard + 1, data);
                }
                other => panic!("{other:04X} is never sent"),
            }
            let mut whole = vec![5, 0x5B];
            whole.extend((answer.len() as u16 + 2).to_le_bytes());
            whole.extend(heard.to_le_bytes());
            whole.extend(answer);
            for part in whole.chunks(CHUNK) {
                let mut report = vec![if report[0] == FEATURE { FEATURE } else { 7 }, part.len() as u8, device];
                report.extend(part);
                report.resize(REPORT_LEN, 0);
                state.parts.push_back(report);
            }
        }
    }

    impl Transport for Fake {
        fn can_write(&self, _report_id: u8) -> bool {
            true
        }

        fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
            assert_eq!(report[0], OUTPUT);
            self.take(report);
            Ok(())
        }

        fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            Ok(self.state().parts.pop_front())
        }

        fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
            if !self.state().has_feature {
                return Err(TransportError::NoFeatureReports);
            }
            self.take(report);
            Ok(())
        }

        fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
            let part = self.state().parts.pop_front();
            Ok(part.unwrap_or_else(|| {
                let mut nothing = vec![0; REPORT_LEN];
                nothing[0] = report_id;
                nothing
            }))
        }
    }

    fn mouse(fake: &Fake, product: u16) -> Result<SmallMouse, Error> {
        let mut link = Infinity::new(fake.clone(), MEDIATEK, product, None).unwrap();
        link.is_waiting = false;
        connect(link)
    }

    #[test]
    fn its_settings_are_read_and_changed() {
        let fake = Fake::new(true);
        let mut mouse = mouse(&fake, 0x0880).unwrap();
        assert_eq!(mouse.name(), "Infinity .97");
        let image = mouse.read_image().unwrap();
        // Reading changes nothing.
        let reads = [
            command::RATE,
            command::DEBOUNCE,
            command::SLEEP,
            command::STEPS,
            command::BUTTON,
        ];
        for (device, sent, _) in &fake.state().sent {
            assert_eq!(*device, PLUGGED_IN);
            assert!(reads.contains(sent) || command::BYTES.contains(sent), "{sent:04X}");
        }
        let options = mouse.options(&image);
        for (id, value) in [
            ("report-rate", 1000),
            ("debounce", 10),
            ("lift-off", 3),
            ("motion-sync", 1),
            ("auto-sleep", 60),
            ("auto-sleep-bluetooth", 0),
            ("dpi-steps", 2),
            ("dpi-active", 2),
            ("dpi-step-2", 1600),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert_eq!(number_of(&options, "receiver-pace"), None);
        mouse.set_option("report-rate", 8000.into()).unwrap();
        assert_eq!(fake.state().held[&command::DEBOUNCE], [15, 15, 3]);
        mouse.set_option("auto-sleep", 0.into()).unwrap();
        mouse.set_option("high-performance", 1.into()).unwrap();
        mouse.set_option("dpi-step-2", 3200.into()).unwrap();
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("debounce", 10),
            ("auto-sleep", 0),
            ("auto-sleep-bluetooth", 0),
            ("high-performance", 1),
            ("dpi-step-1", 800),
            ("dpi-step-3", 3200),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        let battery = mouse.battery().unwrap().unwrap();
        assert_eq!(battery.level, BatteryLevel::Percent(77));
    }

    #[test]
    fn a_receiver_is_asked_who_is_there_first() {
        let fake = Fake::new(true);
        let mut mouse = mouse(&fake, 0x0704).unwrap();
        assert_eq!(mouse.name(), "Infinity .100R2");
        assert_eq!(fake.state().sent[1], (PLUGGED_IN, command::LINK_TYPE, vec![6]));
        let image = mouse.read_image().unwrap();
        assert_eq!(fake.state().sent.last().unwrap().0, FAR);
        let jobs = mouse.jobs(&image);
        assert_eq!(jobs[3], (role::FORWARD, Some(Remap::Mouse(5))));
        let volume = Remap::Media(0xE9);
        mouse.remap(role::BACK, Some(volume)).unwrap();
        assert_eq!(fake.state().buttons[&0xF4], [6, 0xE9, 0, 0, 0]);

        let blue = LedEffect::Fixed {
            color: Rgb::new(0, 0, 255),
        };
        mouse.set_option("receiver-colour", OptionValue::Light(blue)).unwrap();
        // The others turned with it.
        assert_eq!(
            fake.state().held[&command::RECEIVER_LIGHT][2..11],
            [0x03, 0xFC, 100, 0x04, 0xFB, 100, 0, 0, 100]
        );
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        assert_eq!(number_of(&options, "receiver-effect"), Some(10));
        assert_eq!(number_of(&options, "receiver-pace"), Some(10));
        mouse.set_option("receiver-effect", 0.into()).unwrap();
        assert_eq!(fake.state().held[&command::RECEIVER_LIGHT][..2], [0, 2]);
    }

    #[test]
    fn a_receiver_alone_is_silent_and_never_given_what_is_for_its_mouse() {
        let fake = Fake::new(true);
        fake.state().is_mouse_there = false;
        let error = mouse(&fake, 0x0703).err().unwrap();
        assert!(super::super::is_silence(&error));
        assert!(fake.state().sent.iter().all(|(_, sent, _)| *sent < 0x3000));
    }

    #[test]
    fn plain_reports_do_when_there_is_no_other() {
        let fake = Fake::new(false);
        let mut mouse = mouse(&fake, 0x0881).unwrap();
        let image = mouse.read_image().unwrap();
        assert_eq!(number_of(&mouse.options(&image), "report-rate"), Some(1000));
    }

    #[test]
    fn a_macro_of_its_maker_is_not_lost() {
        let fake = Fake::new(true);
        fake.state().buttons.insert(5, vec![9, 1, 2, 3]);
        let mut mouse = mouse(&fake, 0x0880).unwrap();
        assert!(mouse.remap(role::BACK, Some(Remap::Nothing)).is_err());
        assert_eq!(fake.state().buttons[&5], [9, 1, 2, 3]);
    }

    #[test]
    fn its_colours_go_there_and_back() {
        let mut bytes = [0; 13];
        for color in [[255, 0, 0], [0, 255, 128], [255, 0, 127], [255, 128, 128]] {
            put_colour(&mut bytes, Rgb::from_bytes(color));
            let back = colour(&bytes).to_bytes();
            for (was, is) in color.into_iter().zip(back) {
                assert!(u8::abs_diff(was, is) <= 3, "{color:?} {back:?}");
            }
        }
    }
}
