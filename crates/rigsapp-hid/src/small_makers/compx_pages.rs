//! The newer protocol of CompX's chips, by numbered pages: WLMouse, the recent Lamzu ones, some
//! Attack Shark, Vancer, LunaFury, CRDRAKO, Unius, RAWM, Hitscan, and some of G-Wolves'.
//!
//! A 64-byte feature report, `[status, 0, target, length, page, command, …]`: a command reads
//! with its high bit set and writes without. What a page holds belongs to a profile, whose
//! number comes first. The mouse answers in the same report, once it is done.

mod models;

use std::thread::sleep;
use std::time::Duration;

pub(super) use models::is_known;
pub use models::{HITSCAN, LAMZU, ODM, WLMOUSE};
use models::{Kind, Model};

use super::buttons::{Button, Buttons, role};
use super::field::Field;
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, DPI_STEPS, Layout, Link, PROFILE, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

const FRAME: usize = 64;
/// With its number, 0.
pub const REPORT_LEN: usize = 1 + FRAME;
const HEADER: usize = 6;
const READS: u8 = 0x80;

mod status {
    pub const DONE: u8 = 0xA1;
    pub const UNKNOWN: u8 = 0xA2;
    /// The same as [`DONE`], from some receivers.
    pub const DONE_TOO: u8 = 0x02;
}

/// Who answers: the receiver for what it is paired with, or the mouse.
const PAIRING: u8 = 1;
const MOUSE: u8 = 2;

/// A place: the page, the command that writes, and the button.
const fn place(page: u8, command: u8) -> u32 {
    (page as u32) << 16 | (command as u32) << 8
}

const PROFILE_PLACE: u32 = place(0, 5);
const SLEEP: u32 = place(0, 7);
const DEBOUNCE: u32 = place(0, 8);
const WHEEL_JUMPS: u32 = place(0, 0x24);
const RATE: u32 = place(1, 0);
const STEPS: u32 = place(1, 1);
const ACTIVE_STEP: u32 = place(1, 2);
const ANGLE_SNAPPING: u32 = place(1, 4);
const LIFT: u32 = place(1, 8);
const MOTION_SYNC: u32 = place(1, 9);
const RIPPLE: u32 = place(1, 0x0A);
const HYPER: u32 = place(1, 0x0B);
const COMPETITIVE: u32 = place(1, 0x13);
const ANGLE: u32 = place(1, 0x14);
const SENSOR_PLACE: u32 = place(1, 0x15);
const COLOURS: u32 = place(2, 1);
const BUTTON: u32 = place(3, 0);
const SPDT: u32 = place(3, 3);

/// All that is ever written. Factory reset, the profiles' own reset, macros and the receiver's
/// screen are not among them.
const WRITTEN: [u32; 18] = [
    PROFILE_PLACE,
    SLEEP,
    DEBOUNCE,
    WHEEL_JUMPS,
    RATE,
    STEPS,
    ACTIVE_STEP,
    ANGLE_SNAPPING,
    LIFT,
    MOTION_SYNC,
    RIPPLE,
    HYPER,
    COMPETITIVE,
    ANGLE,
    SENSOR_PLACE,
    COLOURS,
    BUTTON,
    SPDT,
];

/// The most DPI steps, each with a DPI sideways and one up and down.
const MOST_STEPS: usize = 7;
/// But never more than these colours.
const COLOURED: usize = 6;
const STEPS_LEN: usize = 1 + 4 * MOST_STEPS;
/// `[button, 0, action, length, data (10)]`.
const BUTTON_LEN: usize = 14;

/// Four times of a click: before and after the press, before and after the release.
const TIMES: usize = 4;

pub struct Pages<T: Transport> {
    transport: T,
    target: u8,
    profile: u8,
    kind: Kind,
    settle: Duration,
}

impl<T: Transport> Pages<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            target: MOUSE,
            profile: 1,
            kind: Kind::Common,
            settle: Duration::from_millis(30),
        }
    }

    #[cfg(test)]
    fn without_waiting(mut self) -> Self {
        self.settle = Duration::ZERO;
        self
    }

    fn ask(&mut self, target: u8, (page, command): (u8, u8), len: usize, args: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = [0; REPORT_LEN];
        let frame = &mut report[1..];
        frame[2..HEADER].copy_from_slice(&[target, len as u8, page, command]);
        frame[HEADER..HEADER + args.len()].copy_from_slice(args);
        for attempt in 0..8 {
            self.transport.send_feature(&report)?;
            sleep(self.settle);
            let mut answer = self.transport.read_feature(0)?;
            // Some give the report's number too.
            if answer.get(4..6) != Some(&[page, command]) {
                if answer.get(5..7) != Some(&[page, command]) {
                    sleep(self.settle);
                    continue;
                }
                answer.remove(0);
            }
            match answer[0] {
                status::DONE | status::DONE_TOO => {
                    let end = (HEADER + usize::from(answer[3])).min(answer.len());
                    return Ok(answer[HEADER..end].to_vec());
                }
                status::UNKNOWN => {
                    return Err(Error::Refused(format!(
                        "the mouse does not know page {page} command 0x{command:02X}"
                    )));
                }
                // A mouse that wakes up takes longer.
                _ => sleep(self.settle * if attempt < 3 { 1 } else { 8 }),
            }
        }
        Err(silence())
    }

    /// What the receiver is paired with: its vendor and product.
    fn paired(&mut self) -> Option<(u16, u16)> {
        let answer = self.ask(PAIRING, (0, 0x8B), 6, &[2]).ok()?;
        let ids: [u8; 4] = answer.get(2..6)?.try_into().ok()?;
        let [a, b, c, d] = ids;
        Some((u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])))
    }

    /// How many DPI steps it is asked for.
    fn asked_steps(&self) -> u8 {
        if self.kind == Kind::GWolves { 7 } else { 6 }
    }

    fn profiles(&mut self) -> u8 {
        let answer = self.ask(self.target, (0, 0x86), 1, &[]);
        answer.ok().and_then(|answer| answer.first().copied()).unwrap_or(0)
    }
}

impl<T: Transport + Send> Link for Pages<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let [_, page, command, button] = place.to_be_bytes();
        let from = (page, command | READS);
        let profile = self.profile;
        if place == PROFILE_PLACE {
            let answer = self.ask(self.target, from, 1, &[])?;
            // 0: the only one it has.
            self.profile = answer.first().copied().unwrap_or(1).max(1);
            return Ok(vec![self.profile]);
        }
        let mut answer = match place & 0xFFFF00 {
            STEPS => self.ask(self.target, from, 10, &[profile, self.asked_steps()])?,
            BUTTON => self.ask(self.target, from, 15, &[profile, button, 0, 0xFF, 10])?,
            // The byte that ends them comes too.
            DEBOUNCE if self.kind == Kind::Hitscan => self.ask(self.target, from, len + 2, &[profile])?,
            _ => self.ask(self.target, from, len + 1, &[profile])?,
        };
        if answer.is_empty() {
            return Err(Error::Malformed("an answer with nothing in it"));
        }
        answer.remove(0);
        // Beyond what it counts, a list holds anything.
        match place & 0xFFFF00 {
            STEPS => answer.truncate(1 + 4 * usize::from(answer.first().copied().unwrap_or(0))),
            BUTTON if answer.first() == Some(&button) && answer.len() >= 4 => {
                answer.truncate(4 + usize::from(answer[3]));
            }
            BUTTON => return Err(Error::Refused("the mouse says nothing of this button".to_owned())),
            _ if answer.len() < len => return Err(Error::Malformed("a short answer")),
            _ => {}
        }
        answer.resize(len, 0);
        Ok(answer)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let kind = place & 0xFFFF00;
        if !WRITTEN.contains(&kind) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        let [_, page, command, _] = place.to_be_bytes();
        let len = match kind {
            STEPS => 1 + 4 * usize::from(bytes[0]),
            BUTTON => 4 + usize::from(bytes[3]),
            _ => bytes.len(),
        };
        let bytes = bytes.get(..len).ok_or(Error::Malformed("too long for this mouse"))?;
        let mut args = Vec::with_capacity(1 + len);
        if kind == PROFILE_PLACE {
            self.profile = bytes[0];
        } else {
            args.push(self.profile);
        }
        args.extend_from_slice(bytes);
        let len = match kind {
            // These say how long all their steps are, even when they have fewer.
            STEPS if matches!(self.kind, Kind::Hitscan | Kind::GWolves) => 2 + 4 * usize::from(self.asked_steps()),
            DEBOUNCE if self.kind == Kind::Hitscan => {
                args.push(3);
                args.len()
            }
            _ => args.len(),
        };
        self.ask(self.target, (page, command), len, &args)?;
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let answer = self.ask(self.target, (0, 0x83), 2, &[])?;
        let &[state, percent, ..] = answer.as_slice() else {
            return Err(Error::Malformed("a short battery answer"));
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level: if percent <= 100 {
                BatteryLevel::Percent(percent)
            } else {
                BatteryLevel::Unknown
            },
            charging: if state == 1 {
                Charging::Charging
            } else {
                Charging::Discharging
            },
            raw: [state, percent, 0, 0],
        }))
    }
}

/// Asks who is there: the mouse itself by its cable, or the one a receiver is paired with.
pub fn connect<T: Transport + Send + 'static>(
    mut link: Pages<T>,
    vendor: u16,
    product: u16,
) -> Result<super::SmallMouse, Error> {
    let direct = models::model(vendor, product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    link.target = direct.target;
    // One product number may stand for any mouse of the maker.
    let paired = link
        .paired()
        .and_then(|(vendor, product)| models::model(vendor, product));
    let model = match paired {
        // The receiver decides how fast it can go.
        Some(mouse) => Model {
            target: direct.target,
            rates: direct.rates,
            ..mouse
        },
        None => direct,
    };
    link.kind = model.kind;
    link.read(PROFILE_PLACE, 1)?;
    let profiles = link.profiles();
    let layout = layout(&model, profiles);
    Ok(super::SmallMouse::new(link, layout))
}

const RATES: [(u8, i32); 8] = [
    (0x08, 125),
    (0x04, 250),
    (0x02, 500),
    (0x01, 1000),
    // The same again, from the receivers that go faster.
    (0x10, 1000),
    (0x20, 2000),
    (0x40, 4000),
    (0x80, 8000),
];

fn layout(model: &Model, profiles: u8) -> Layout {
    let mut fields = Vec::new();
    if (2..=8).contains(&profiles) {
        let numbers: Vec<(u8, i32)> = (1..=profiles).map(|number| (number, i32::from(number))).collect();
        fields.push(Field::codes(PROFILE, (PROFILE_PLACE, 1), 0, &numbers));
    }
    steps(model, &mut fields);
    if matches!(model.kind, Kind::V2 | Kind::Hitscan) {
        for step in 0..COLOURED.min(model.steps.into()) {
            let id = format!("{DPI_COLOUR}{}", step + 1);
            fields.push(Field::colour(id, (COLOURS, 3 * COLOURED), 3 * step, |_| ()));
        }
    }
    let rates: Vec<(u8, i32)> = RATES
        .into_iter()
        .filter(|(_, rate)| model.rates.contains(rate))
        .collect();
    fields.push(Field::codes("report-rate", (RATE, 1), 0, &rates));
    fields.push(lift(model));
    clicks(model.kind, &mut fields);
    fields.push(Field::switch("motion-sync", (MOTION_SYNC, 1), 0));
    if model.kind != Kind::Hitscan {
        fields.push(Field::switch("angle-snapping", (ANGLE_SNAPPING, 1), 0));
    }
    // What a mouse's own program does not have is not asked: it might not even refuse.
    if matches!(model.kind, Kind::Common | Kind::V2) {
        fields.push(Field::switch("ripple-control", (RIPPLE, 1), 0));
    }
    if model.kind != Kind::GWolves {
        fields.push(signed("rotation", (ANGLE, 1), 0, 30));
        if model.has_hyper {
            fields.push(Field::switch("hyper-mode", (HYPER, 1), 0));
        }
        fields.push(Field::switch("performance", (COMPETITIVE, 1), 0));
    }
    fields.push(auto_sleep());
    if model.kind == Kind::V2 {
        fields.push(signed("sensor-forward", (SENSOR_PLACE, 2), 0, 5));
        fields.push(signed("sensor-side", (SENSOR_PLACE, 2), 1, 5));
        fields.push(wheel_jumps());
    }
    let own = [role::LEFT, role::RIGHT, role::MIDDLE, role::BACK, role::FORWARD];
    Layout {
        maker: model.maker,
        name: model.name.to_owned(),
        fields,
        buttons: Some(Buttons {
            list: own
                .into_iter()
                .map(|role| Button {
                    role,
                    place: BUTTON | u32::from(role),
                    len: BUTTON_LEN,
                    at: 2,
                    own: Remap::Mouse(role),
                })
                .collect(),
            decode: if model.kind == Kind::GWolves {
                decode_click
            } else {
                decode
            },
            encode: if model.kind == Kind::GWolves {
                encode_click
            } else {
                encode
            },
        }),
        has_battery: true,
        // No list says which model has which of these.
        probes: true,
        steps_together: true,
        ..Layout::default()
    }
}

/// How a click is told from a bounce, and the switches' two contacts.
fn clicks(kind: Kind, fields: &mut Vec<Field>) {
    const MOST: i32 = 50;
    match kind {
        Kind::Common | Kind::V2 => fields.push(Field::range("debounce", (DEBOUNCE, 1), 0, (0, 15, 1), 1)),
        // Its level first, which only its own program knows.
        Kind::GWolves => fields.push(Field::range("debounce", (DEBOUNCE, 4), 1, (0, MOST, 1), 1)),
        Kind::Hitscan => {
            for (at, id) in ["debounce", "debounce-release", "press-pause", "release-pause"]
                .into_iter()
                .enumerate()
            {
                fields.push(Field::range(id, (DEBOUNCE, TIMES), at, (0, MOST, 1), 1));
            }
            fields.push(Field::switch("left-spdt", (SPDT, 2), 0));
            fields.push(Field::switch("right-spdt", (SPDT, 2), 1));
        }
    }
}

fn steps(model: &Model, fields: &mut Vec<Field>) {
    let whole = (STEPS, STEPS_LEN);
    let most = model.steps;
    fields.push(Field::new(
        DPI_STEPS,
        OptionKind::Range {
            min: 1,
            max: i32::from(most),
            step: 1,
        },
        whole,
        |bytes| Some(i32::from(bytes[0])),
        |bytes, count| {
            let (before, count) = (usize::from(bytes[0]).max(1), usize::try_from(count).ok()?);
            // A new step starts as the last one.
            for step in before..count {
                bytes.copy_within(1 + 4 * (before - 1)..1 + 4 * before, 1 + 4 * step);
            }
            bytes[1 + 4 * count..].fill(0);
            bytes[0] = count as u8;
            Some(())
        },
    ));
    let numbers: Vec<(u8, i32)> = (1..=most).map(|step| (step, i32::from(step))).collect();
    fields.push(Field::codes(DPI_ACTIVE, (ACTIVE_STEP, 1), 0, &numbers));
    for step in 0..usize::from(most) {
        let at = 1 + 4 * step;
        let (min, max, by) = model.dpi;
        fields.push(Field::new(
            format!("{DPI_STEP}{}", step + 1),
            OptionKind::Range { min, max, step: by },
            whole,
            move |bytes| Some(u16::from_be_bytes([bytes[at], bytes[at + 1]]).into()).filter(|dpi| *dpi > 0),
            move |bytes, dpi| {
                let dpi = u16::try_from(dpi).ok()?.to_be_bytes();
                // Set apart in the maker's program, the other direction keeps its own.
                if bytes[at..at + 2] == bytes[at + 2..at + 4] {
                    bytes[at + 2..at + 4].copy_from_slice(&dpi);
                }
                bytes[at..at + 2].copy_from_slice(&dpi);
                Some(())
            },
        ));
    }
}

/// In tenths of a millimetre. The newest sensor has every tenth, and a byte for its accuracy.
fn lift(model: &Model) -> Field {
    const EVERY: [(u8, i32); 14] = [
        (0x87, 7),
        (0x88, 8),
        (0x89, 9),
        (0x01, 10),
        (0x11, 11),
        (0x12, 12),
        (0x13, 13),
        (0x14, 14),
        (0x15, 15),
        (0x16, 16),
        (0x17, 17),
        (0x18, 18),
        (0x19, 19),
        (0x02, 20),
    ];
    if model.kind == Kind::V2 {
        /// Of the sensor, which the tenths need.
        const STANDARD: u8 = 3;
        const PRECISE: u8 = 11;
        return Field::codes("lift-off-mm", (LIFT, 2), 0, &EVERY).sealed(|bytes| {
            bytes[1] = if matches!(bytes[0], 0x87 | 1 | 2) {
                STANDARD
            } else {
                PRECISE
            }
        });
    }
    let heights: Vec<(u8, i32)> = [(0x87, 7), (0x01, 10), (0x02, 20)]
        .into_iter()
        .filter(|(_, height)| *height >= model.lowest_lift)
        .collect();
    Field::codes("lift-off-mm", (LIFT, 1), 0, &heights)
}

fn signed(id: &str, whole: (u32, usize), at: usize, most: i32) -> Field {
    Field::new(
        id,
        OptionKind::Range {
            min: -most,
            max: most,
            step: 1,
        },
        whole,
        move |bytes| Some(i32::from(i8::from_ne_bytes([bytes[at]]))).filter(|value| value.abs() <= most),
        move |bytes, value| {
            bytes[at] = i8::try_from(value).ok()?.to_ne_bytes()[0];
            Some(())
        },
    )
}

/// In seconds; 0: never.
fn auto_sleep() -> Field {
    Field::new(
        "auto-sleep",
        OptionKind::Choice(vec![0, 10, 30, 60, 120, 180, 300, 600, 900, 1200, 1800]),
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
    )
}

/// The turns of the wheel spread out: which way (0: off, 1: both), 0, then the time.
fn wheel_jumps() -> Field {
    Field::new(
        "bunny-hop",
        OptionKind::Range {
            min: 0,
            max: 750,
            step: 10,
        },
        (WHEEL_JUMPS, 4),
        |bytes| {
            let time = u16::from_be_bytes([bytes[2], bytes[3]]);
            Some(if bytes[0] == 0 { 0 } else { time.into() })
        },
        |bytes, time| {
            if time == 0 {
                bytes[0] = 0;
                return Some(());
            }
            bytes[0] = bytes[0].max(1);
            bytes[2..4].copy_from_slice(&u16::try_from(time).ok()?.to_be_bytes());
            Some(())
        },
    )
}

/// `[action, length, data…]`.
fn encode(job: Remap) -> Option<Vec<u8>> {
    let (kind, data) = match job {
        Remap::Nothing => (0, vec![]),
        Remap::Mouse(button @ 1..=5) => (1, vec![button]),
        Remap::Key { usage, modifiers } => (4, vec![modifiers, usage]),
        Remap::Media(usage) => (5, usage.to_be_bytes().to_vec()),
        Remap::Special(Special::DpiUp) => (7, vec![1]),
        Remap::Special(Special::DpiDown) => (7, vec![2]),
        Remap::Special(Special::DpiCycle) => (7, vec![6]),
        _ => return None,
    };
    let mut record = vec![kind, data.len() as u8];
    record.extend(data);
    Some(record)
}

fn decode(record: &[u8]) -> Option<Remap> {
    let data = record.get(2..2 + usize::from(record[1]))?;
    Some(match (record[0], data) {
        (0, _) => Remap::Nothing,
        (1, &[button @ 1..=5]) => Remap::Mouse(button),
        (4, &[modifiers, usage]) => Remap::Key { usage, modifiers },
        (5, &[high, low]) => Remap::Media(u16::from_be_bytes([high, low])),
        (7, [1]) => Remap::Special(Special::DpiUp),
        (7, [2]) => Remap::Special(Special::DpiDown),
        (7, [6]) => Remap::Special(Special::DpiCycle),
        _ => return None,
    })
}

/// G-Wolves' clicks: one bit each. Its other jobs are not documented.
fn encode_click(job: Remap) -> Option<Vec<u8>> {
    match job {
        Remap::Mouse(button @ 1..=5) => Some(vec![1, 1, 1 << (button - 1)]),
        Remap::Nothing => Some(vec![0, 0]),
        _ => None,
    }
}

fn decode_click(record: &[u8]) -> Option<Remap> {
    match record {
        [0, ..] => Some(Remap::Nothing),
        [1, 1, bit, ..] if bit.is_power_of_two() && *bit <= 16 => Some(Remap::Mouse(bit.trailing_zeros() as u8 + 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::{SmallMouse, compx, number_of};
    use super::*;
    use crate::fake::Answering;

    /// What each command holds, for the only profile, and what was written.
    #[derive(Default)]
    struct Mouse {
        held: BTreeMap<(u8, u8, u8), Vec<u8>>,
        written: Vec<(u8, u8)>,
        paired: Option<[u8; 4]>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[1]), (65, 0));
        let frame = &report[1..];
        let (page, command, args) = (frame[4], frame[5], &frame[6..6 + usize::from(frame[3]).min(58)]);
        let mut reply = frame.to_vec();
        let (state, data) = match (frame[2], page, command) {
            (PAIRING, 0, 0x8B) => match mouse.paired {
                Some(ids) => (0xA1, [&[2, 0][..], &ids].concat()),
                None => (0xA2, vec![]),
            },
            (_, 0, 0x85) => (0xA1, vec![1]),
            (_, 0, 0x86) => (0xA1, vec![3]),
            (_, 0, 0x83) => (0xA1, vec![1, 64]),
            (_, _, 0x80..) => {
                let button = if page == 3 && command & 0x7F == 0 { args[1] } else { 0 };
                match mouse.held.get(&(page, command & 0x7F, button)) {
                    Some(bytes) => (0xA1, [&[1][..], bytes].concat()),
                    None => (0xA2, vec![]),
                }
            }
            _ => {
                assert_eq!(args[0], 1, "the profile in use");
                let button = if page == 3 && command & 0x7F == 0 { args[1] } else { 0 };
                mouse.written.push((page, command));
                mouse.held.insert((page, command, button), args[1..].to_vec());
                (0xA1, vec![1])
            }
        };
        reply[0] = state;
        reply[3] = data.len() as u8;
        reply[6..6 + data.len()].copy_from_slice(&data);
        Some(reply)
    }

    fn open(vendor: u16, product: u16, paired: Option<[u8; 4]>) -> (SmallMouse, Answering<Mouse>) {
        let mut mouse = Mouse {
            paired,
            ..Mouse::default()
        };
        for (at, bytes) in [
            ((0, 7, 0), vec![0, 60]),
            ((0, 8, 0), vec![4]),
            ((1, 0, 0), vec![0x10]),
            ((1, 1, 0), vec![2, 0x03, 0x20, 0x03, 0x20, 0x06, 0x40, 0x0C, 0x80]),
            ((1, 2, 0), vec![2]),
            ((1, 8, 0), vec![1, 3]),
            ((1, 9, 0), vec![1]),
            ((1, 0x14, 0), vec![0xFB]),
            ((3, 0, 4), vec![4, 0, 1, 1, 4, 9, 9]),
            ((3, 0, 1), vec![1, 0, 1, 1, 1]),
        ] {
            mouse.held.insert(at, bytes);
        }
        let fake = Answering::new(mouse, answer);
        let link = Pages::new(fake.clone()).without_waiting();
        (connect(link, vendor, product).unwrap(), fake)
    }

    fn number(mouse: &mut SmallMouse, id: &str) -> Option<i32> {
        let image = mouse.read_image().unwrap();
        number_of(&mouse.options(&image), id)
    }

    #[test]
    fn a_receiver_says_which_mouse_it_has() {
        let (mut mouse, fake) = open(LAMZU, 0x0001, Some([0x37, 0xB0, 0, 0x13]));
        assert_eq!((mouse.maker(), mouse.name()), ("Lamzu", "Maya"));
        for (id, value) in [
            (DPI_STEPS, Some(2)),
            (DPI_ACTIVE, Some(2)),
            ("dpi-step-1", Some(800)),
            ("dpi-step-3", None),
            ("report-rate", Some(1000)),
            ("rotation", Some(-5)),
            ("auto-sleep", Some(60)),
            // It does not know this command.
            ("angle-snapping", None),
        ] {
            assert_eq!(number(&mut mouse, id), value, "{id}");
        }
        assert!(fake.state().written.is_empty());
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(64));
    }

    #[test]
    fn steps_are_written_together() {
        let (mut mouse, fake) = open(WLMOUSE, 0xA857, None);
        assert_eq!((mouse.maker(), mouse.name()), ("WLMouse", "Beast X V2"));
        mouse.set_option(DPI_STEPS, 4.into()).unwrap();
        mouse.set_option("dpi-step-2", 1601.into()).unwrap();
        let steps = fake.state().held[&(1, 1, 0)].clone();
        // The second step's own vertical DPI is left alone.
        assert_eq!(steps[..9], [4, 0x03, 0x20, 0x03, 0x20, 0x06, 0x41, 0x0C, 0x80]);
        assert_eq!(steps.len(), 17);
        mouse.set_option(DPI_STEPS, 1.into()).unwrap();
        assert_eq!(number(&mut mouse, DPI_ACTIVE), Some(1));
        mouse.set_option("lift-off-mm", 14.into()).unwrap();
        assert_eq!(fake.state().held[&(1, 8, 0)], [0x14, 11]);
        mouse.set_option("auto-sleep", 0.into()).unwrap();
        assert_eq!(fake.state().held[&(0, 7, 0)], [0xFF, 0xFF]);
    }

    #[test]
    fn a_button_takes_a_key() {
        let (mut mouse, fake) = open(WLMOUSE, 0xA857, None);
        let image = mouse.read_image().unwrap();
        // The others say nothing.
        assert_eq!(
            mouse.jobs(&image),
            [(1, Some(Remap::Mouse(1))), (4, Some(Remap::Mouse(4)))]
        );
        let copy = Remap::Key { usage: 6, modifiers: 1 };
        mouse.remap(4, Some(copy)).unwrap();
        assert_eq!(fake.state().held[&(3, 0, 4)], [4, 0, 4, 2, 1, 6]);
        assert!(mouse.remap(1, Some(copy)).is_err(), "the last left click");
        assert_eq!(mouse.put_back(&image).unwrap(), 1);
        assert_eq!(fake.state().held[&(3, 0, 4)][..5], [4, 0, 1, 1, 4]);
        for job in [
            copy,
            Remap::Media(0xCD),
            Remap::Nothing,
            Remap::Special(Special::DpiCycle),
        ] {
            assert_eq!(decode(&encode(job).unwrap()), Some(job));
        }
    }
    #[test]
    fn a_hitscan_has_four_times_for_a_click() {
        let (mut mouse, fake) = open(HITSCAN, 0x0300, Some([0x37, 0x70, 1, 0x36]));
        assert_eq!((mouse.maker(), mouse.name()), ("Hitscan", "Hyperlight X"));
        fake.state().held.insert((0, 8, 0), vec![1, 2, 3, 4, 3]);
        fake.state().held.insert((3, 3, 0), vec![0, 1]);
        assert_eq!(number(&mut mouse, "press-pause"), Some(3));
        assert_eq!(number(&mut mouse, "ripple-control"), None);
        mouse.set_option("debounce-release", 50.into()).unwrap();
        assert_eq!(fake.state().held[&(0, 8, 0)], [1, 50, 3, 4, 3]);
        mouse.set_option("left-spdt", 1.into()).unwrap();
        assert_eq!(fake.state().held[&(3, 3, 0)], [1, 1]);
    }

    #[test]
    fn g_wolves_names_a_click_by_its_bit() {
        let (mut mouse, fake) = open(compx::G_WOLVES, 0x3817, None);
        fake.state().held.insert((0, 8, 0), vec![0, 4, 0, 0]);
        fake.state().held.insert((3, 0, 5), vec![5, 0, 1, 1, 16]);
        mouse.remap(5, Some(Remap::Mouse(3))).unwrap();
        assert_eq!(fake.state().held[&(3, 0, 5)], [5, 0, 1, 1, 4]);
        assert!(!mouse.can_do(Remap::Media(0xCD)));
    }
}
