//! HyperX's Pulsefire Haste 2 mice without a cable: `[command, what, data…]`, answered by
//! `[command + 1, what, data…]`. A write is acknowledged by a report of its own.
//!
//! What the mouse does is read from slot 0; slot 1 is its permanent memory, and writing there
//! changes both. The commands with a whole program of keys or macros are left alone.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::buttons::{Button, Buttons, role};
use super::field::{Field, code_of, degrees, fill, value_of};
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, DPI_STEPS, LIGHT, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const HP: u16 = 0x03F0;
pub const REPORTS: &[u8] = &[KEYS, DPI, SENSOR, BRIGHTNESS, LIGHTING, BATTERY, CONNECTION];

const KEYS: u8 = 0x20;
const DPI: u8 = 0x32;
const SENSOR: u8 = 0x36;
const BRIGHTNESS: u8 = 0x40;
const LIGHTING: u8 = 0x42;
const BATTERY: u8 = 0x50;
const CONNECTION: u8 = 0x52;
const ACKNOWLEDGED: u8 = 0xFF;

/// What is done with [`KEYS`].
const KEYS_HEAD: u8 = 1;
const KEYS_PAGE: u8 = 2;
const KEYS_COUNT: u8 = 3;
const KEYS_READ: u8 = 4;
const KEYS_RESET: u8 = 5;

const LIVE: u8 = 0;
const KEPT: [u8; 2] = [1, 0];
const BASE_LAYER: u8 = 1;

const REPORT_LEN: usize = 64;
const ANSWER: Duration = Duration::from_millis(500);
/// Not every mouse acknowledges: what is read afterwards tells.
const ACKNOWLEDGE: Duration = Duration::from_millis(150);
/// Between two commands.
const PAUSE: Duration = Duration::from_millis(15);
/// Before what was written can be read.
const SETTLE: Duration = Duration::from_millis(60);

const STEPS: usize = 5;
/// The first DPI step in what [`DPI`] says, and how long each is.
const STEP: (usize, usize) = (3, 5);
const DPI_PLACE: (u32, usize) = (DPI as u32, STEP.0 + STEPS * STEP.1);
const SENSOR_PLACE: (u32, usize) = (SENSOR as u32, 5);
const BRIGHTNESS_PLACE: (u32, usize) = (BRIGHTNESS as u32, 1);
const LIGHT_PLACE: (u32, usize) = (LIGHTING as u32, 22);
const ALERT_PLACE: (u32, usize) = (BATTERY as u32, 1);
const KEYS_PLACE: (u32, usize) = (KEYS as u32, KEYS_CODES.len() * 4);
const RATES: [(u8, i32); 4] = [(0x40, 125), (0x20, 250), (0x10, 500), (0x08, 1000)];

/// Its buttons, and what they do when nothing is said of them.
const KEYS_CODES: [(u8, u8, Remap); 6] = [
    (0x01, role::LEFT, Remap::Mouse(1)),
    (0x02, role::RIGHT, Remap::Mouse(2)),
    (0x04, role::MIDDLE, Remap::Mouse(3)),
    (0x08, role::BACK, Remap::Mouse(4)),
    (0x10, role::FORWARD, Remap::Mouse(5)),
    (0x20, role::DPI, Remap::Special(Special::DpiCycle)),
];

struct Product {
    id: u16,
    name: &'static str,
    usage: (u16, u16),
    /// Its receiver, which is there without the mouse.
    is_receiver: bool,
    has_motion_sync: bool,
}

const PRODUCTS: [Product; 4] = [
    Product {
        id: 0x0AB8,
        name: "Pulsefire Haste 2 S",
        usage: (0xFF90, 0xFF00),
        is_receiver: false,
        has_motion_sync: true,
    },
    Product {
        id: 0x0BB8,
        name: "Pulsefire Haste 2 S",
        usage: (0xFF90, 0xFF00),
        is_receiver: true,
        has_motion_sync: true,
    },
    Product {
        id: 0x0D97,
        name: "Pulsefire Haste 2 Wireless",
        usage: (0xFF00, 0x0001),
        is_receiver: false,
        has_motion_sync: false,
    },
    Product {
        id: 0x0F98,
        name: "Pulsefire Haste 2 Wireless",
        usage: (0xFF00, 0x0001),
        is_receiver: true,
        has_motion_sync: false,
    },
];

fn product(id: u16) -> Option<&'static Product> {
    PRODUCTS.iter().find(|product| product.id == id)
}

/// Whether such a mouse listens on this collection.
pub fn is_known(vendor: u16, id: u16, usage: (u16, u16)) -> bool {
    vendor == HP && product(id).is_some_and(|product| product.usage == usage)
}

pub struct Haste2<T: Transport> {
    transport: T,
    /// Changes of buttons that Rigsapp does not show, written back with the others.
    other_keys: Vec<[u8; 4]>,
    waits: bool,
}

impl<T: Transport> Haste2<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            other_keys: Vec::new(),
            waits: true,
        }
    }

    fn wait(&self, time: Duration) {
        if self.waits {
            sleep(time);
        }
    }

    fn send(&mut self, command: u8, what: u8, data: &[u8]) -> Result<(), Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.wait(PAUSE);
        let mut report = vec![command, what];
        report.extend(data);
        report.resize(REPORT_LEN, 0);
        Ok(self.transport.write(&report)?)
    }

    /// What follows `[command + 1, what]` in the answer.
    fn ask(&mut self, command: u8, what: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        self.send(command, what, data)?;
        let end = Instant::now() + ANSWER;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let report = self.transport.read(left)?.ok_or_else(silence)?;
            if let Some(answer) = report.strip_prefix(&[command + 1, what]) {
                return Ok(answer.to_vec());
            }
        }
    }

    fn give(&mut self, command: u8, what: u8, data: &[u8]) -> Result<(), Error> {
        self.send(command, what, data)?;
        let end = Instant::now() + ACKNOWLEDGE;
        while let Some(report) = self.transport.read(end.saturating_duration_since(Instant::now()))? {
            let is_ours = report.starts_with(&[ACKNOWLEDGED, 1])
                && report.get(14).is_some_and(|said| [command, command + 1].contains(said))
                && report.get(15) == Some(&what);
            if is_ours {
                return match report.get(16) {
                    Some(0) => Ok(()),
                    _ => Err(Error::Refused("the mouse refused this change".to_owned())),
                };
            }
        }
        Ok(())
    }

    /// The buttons that do something else than when the mouse is new.
    fn changed_keys(&mut self) -> Result<Vec<[u8; 4]>, Error> {
        let pages = self.ask(KEYS, KEYS_COUNT, &[LIVE, BASE_LAYER])?;
        let mut keys = Vec::new();
        for page in 0..*pages.first().unwrap_or(&0) {
            let answer = self.ask(KEYS, KEYS_READ, &[LIVE, page])?;
            let entries = answer.get(2..).unwrap_or_default().chunks_exact(4);
            let entries = entries.filter_map(|entry| <[u8; 4]>::try_from(entry).ok());
            keys.extend(entries.take_while(|entry| entry[0] != 0));
        }
        Ok(keys)
    }

    /// A record for each button, changed or not.
    fn read_keys(&mut self) -> Result<Vec<u8>, Error> {
        let changed = self.changed_keys()?;
        let is_shown = |key: &[u8; 4]| KEYS_CODES.iter().any(|(code, ..)| *code == key[1]);
        self.other_keys = changed.iter().filter(|key| !is_shown(key)).copied().collect();
        let record = |&(code, _, own): &(u8, u8, Remap)| {
            let key = changed.iter().find(|key| key[1] == code).copied();
            key.unwrap_or_else(|| {
                let own = encode(own).expect("its own work");
                [own[0], code, own[2], own[3]]
            })
        };
        Ok(KEYS_CODES.iter().flat_map(record).collect())
    }

    fn write_keys(&mut self, bytes: &[u8]) -> Result<(), Error> {
        // What others than Rigsapp changed is read just before: it is written back.
        self.read_keys()?;
        let mut keys = self.other_keys.clone();
        for (key, (code, _, own)) in bytes.chunks_exact(4).zip(KEYS_CODES) {
            if decode(key) != Some(own) {
                keys.push([key[0], code, key[2], key[3]]);
            }
        }
        self.give(KEYS, KEYS_RESET, &[KEPT[0], KEPT[1], 1])?;
        if keys.is_empty() {
            return self.give(KEYS, KEYS_RESET, &[LIVE, 0, 0]);
        }
        let pages: Vec<_> = keys.chunks(15).collect();
        let head = [KEPT[0], KEPT[1], pages.len() as u8, BASE_LAYER, keys.len() as u8];
        self.give(KEYS, KEYS_HEAD, &head)?;
        for (number, page) in pages.into_iter().enumerate() {
            let mut data = vec![number as u8, 0];
            data.extend(page.iter().flatten());
            self.give(KEYS, KEYS_PAGE, &data)?;
        }
        Ok(())
    }
}

impl<T: Transport + Send> Link for Haste2<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = match place as u8 {
            KEYS => self.read_keys()?,
            DPI => self.ask(DPI, 2, &[LIVE])?,
            SENSOR => self.ask(SENSOR, 2, &[LIVE])?,
            BRIGHTNESS => self.ask(BRIGHTNESS, 2, &[LIVE])?,
            LIGHTING => self.ask(LIGHTING, 3, &[LIVE])?,
            BATTERY => self.ask(BATTERY, 2, &[])?.split_off(8),
            _ => return Err(Error::Refused("this mouse has nothing there".to_owned())),
        };
        if bytes.len() < len {
            return Err(Error::Malformed("answer too short"));
        }
        bytes.truncate(len);
        Ok(bytes)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let kept = [&KEPT, bytes].concat();
        match place as u8 {
            KEYS => self.write_keys(bytes)?,
            DPI => self.give(DPI, 1, &kept)?,
            SENSOR => self.give(SENSOR, 1, &kept)?,
            BRIGHTNESS => self.give(BRIGHTNESS, 1, &kept)?,
            LIGHTING => self.give(LIGHTING, 2, &kept)?,
            BATTERY => self.give(BATTERY, 1, &[bytes[0], 1])?,
            _ => return Err(Error::Refused("this command is never sent to this mouse".to_owned())),
        }
        self.wait(SETTLE);
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let answer = self.ask(BATTERY, 2, &[])?;
        let &[percent, charge, ..] = answer.as_slice() else {
            return Err(Error::Malformed("answer too short"));
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level: match percent {
                0..=100 => BatteryLevel::Percent(percent),
                _ => BatteryLevel::Unknown,
            },
            charging: match charge {
                0 => Charging::Discharging,
                1 => Charging::Charging,
                2 => Charging::Full,
                other => Charging::Unknown(other),
            },
            raw: [percent, charge, 0, 0],
        }))
    }
}

/// `[kind, button, a, b]`; the button is not looked at.
fn decode(key: &[u8]) -> Option<Remap> {
    Some(match *key {
        [1, _, button, 1, ..] => KEYS_CODES.iter().find(|(code, ..)| *code == button)?.2,
        [3, _, low, high, ..] => Remap::Media(u16::from_le_bytes([low, high])),
        [4, _, 0, 0, ..] => Remap::Nothing,
        [4, _, 1, 0, ..] => Remap::Special(Special::DpiUp),
        [4, _, 2, 0, ..] => Remap::Special(Special::DpiDown),
        _ => return None,
    })
}

/// The button's own number is put back by [`Haste2::write_keys`].
fn encode(job: Remap) -> Option<Vec<u8>> {
    let [kind, a, b] = match job {
        Remap::Nothing => [4, 0, 0],
        Remap::Special(Special::DpiUp) => [4, 1, 0],
        Remap::Special(Special::DpiDown) => [4, 2, 0],
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            [3, low, high]
        }
        job => {
            let (code, ..) = KEYS_CODES.iter().find(|(_, _, own)| *own == job)?;
            [1, *code, 1]
        }
    };
    Some(vec![kind, 0, a, b])
}

pub fn connect<T: Transport + Send + 'static>(mut link: Haste2<T>, id: u16) -> Result<SmallMouse, Error> {
    let product = product(id).ok_or(Error::Malformed("not one of these mice"))?;
    if product.is_receiver && link.ask(CONNECTION, 1, &[])?.first() != Some(&1) {
        return Err(silence());
    }
    let buttons = KEYS_CODES.iter().enumerate().map(|(index, &(_, role, own))| Button {
        role,
        place: KEYS_PLACE.0,
        len: KEYS_PLACE.1,
        at: 4 * index,
        own,
    });
    let layout = Layout {
        maker: "HyperX",
        name: product.name.to_owned(),
        fields: fields(product),
        buttons: Some(Buttons {
            list: buttons.collect(),
            decode,
            encode,
        }),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(product: &Product) -> Vec<Field> {
    let mut fields = vec![
        Field::new(
            DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: STEPS as i32,
                step: 1,
            },
            DPI_PLACE,
            |bytes| steps_in_use(bytes[1]),
            |bytes, steps| {
                let steps = usize::try_from(steps).ok()?;
                let before = steps_in_use(bytes[1])? as usize;
                fill(bytes, STEP, before, steps);
                bytes[1] = (1 << steps) - 1;
                Some(())
            },
        ),
        Field::new(
            DPI_ACTIVE,
            OptionKind::Choice((1..=STEPS as i32).collect()),
            DPI_PLACE,
            |bytes| Some(i32::from(bytes[2]) + 1),
            |bytes, step| {
                let step = u8::try_from(step - 1).ok()?;
                bytes[2] = (bytes[1] >> step & 1 == 1).then_some(step)?;
                Some(())
            },
        ),
    ];
    for step in 0..STEPS {
        let at = STEP.0 + STEP.1 * step;
        fields.push(Field::new(
            format!("{DPI_STEP}{}", step + 1),
            OptionKind::Range {
                min: 50,
                max: 26_000,
                step: 50,
            },
            DPI_PLACE,
            move |bytes| Some((i32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]])) + 1) * 50),
            move |bytes, dpi| {
                let code = u16::try_from(dpi / 50 - 1).ok()?;
                bytes[at..at + 2].copy_from_slice(&code.to_le_bytes());
                Some(())
            },
        ));
    }
    for step in 0..STEPS {
        let at = STEP.0 + STEP.1 * step + 2;
        let id = format!("{DPI_COLOUR}{}", step + 1);
        fields.push(Field::colour_as(id, DPI_PLACE, [at, at + 1, at + 2]));
    }
    fields.push(Field::new(
        "report-rate",
        OptionKind::Choice(RATES.iter().map(|(_, rate)| *rate).collect()),
        DPI_PLACE,
        |bytes| value_of(&RATES, bytes[0]),
        |bytes, rate| {
            bytes[0] = code_of(&RATES, rate)?;
            Some(())
        },
    ));
    fields.push(Field::codes("lift-off-mm", SENSOR_PLACE, 3, &[(0, 10), (2, 20)]));
    fields.push(Field::switch("angle-snapping", SENSOR_PLACE, 0));
    // Turned at all, its switch is on.
    fields.push(
        degrees(SENSOR_PLACE, 1, 30)
            .only_if(|bytes| bytes[2] == 1 || bytes[1] == 0)
            .sealed(|bytes| bytes[2] = u8::from(bytes[1] != 0)),
    );
    if product.has_motion_sync {
        fields.push(Field::switch("motion-sync", SENSOR_PLACE, 4));
    }
    fields.push(Field::light(LIGHT, &[0, 1, 3, 0x0A], LIGHT_PLACE, light, set_light));
    fields.push(Field::light(
        "reactive-light",
        &[0, 1],
        LIGHT_PLACE,
        reactive_light,
        set_reactive_light,
    ));
    fields.push(Field::new(
        "brightness",
        OptionKind::Range {
            min: 0,
            max: 100,
            step: 5,
        },
        BRIGHTNESS_PLACE,
        // To the nearest step.
        |bytes| Some((i32::from(bytes[0]) * 20 + 127) / 255 * 5),
        |bytes, percent| {
            bytes[0] = u8::try_from((percent * 255 + 50) / 100).ok()?;
            Some(())
        },
    ));
    fields.push(Field::range("low-battery", ALERT_PLACE, 0, (5, 25, 1), 1));
    fields
}

/// One bit each; `None`: with a hole, that Rigsapp would not show right.
fn steps_in_use(mask: u8) -> Option<i32> {
    (1..=STEPS as i32).find(|steps| mask == (1 << steps) - 1)
}

/// How long each of the five paces lasts, the slowest first, as the mouse counts, and about how
/// long that is.
const PACES: [(u8, u16); 5] = [(160, 8000), (100, 5000), (50, 2500), (20, 1000), (10, 500)];

fn period(pace: u8) -> u16 {
    let nearest = PACES.iter().min_by_key(|(known, _)| known.abs_diff(pace));
    nearest.map_or(1000, |(_, period)| *period)
}

fn pace(period_ms: u16) -> u8 {
    let nearest = PACES.iter().min_by_key(|(_, known)| known.abs_diff(period_ms));
    nearest.map_or(20, |(pace, _)| *pace)
}

const MODE: usize = 0;
const PACE: usize = 1;
const COLOURS: usize = 4;
const COLOUR: usize = 5;
/// The light that answers a click, over the other.
const TRIGGER: usize = 14;
const FADE: u8 = 0x80;
const ONE_COLOUR: u8 = 1;
const ALL_COLOURS: u8 = 0xFE;

fn rgb(bytes: &[u8], at: usize) -> Rgb {
    Rgb::new(bytes[at], bytes[at + 1], bytes[at + 2])
}

fn light(bytes: &[u8]) -> Option<LedEffect> {
    let brightness = Brightness::FULL;
    let period_ms = period(bytes[PACE]);
    let color = rgb(bytes, COLOUR);
    Some(match bytes[MODE] {
        0 => LedEffect::Off,
        1 => LedEffect::Fixed { color },
        2 => LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        },
        // Its other ways to change colour are shown as this one, and kept until another is chosen.
        _ => LedEffect::Cycle { period_ms, brightness },
    })
}

fn set_light(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    bytes.fill(0);
    match effect {
        LedEffect::Off => {}
        LedEffect::Fixed { color } => {
            bytes[MODE] = 1;
            bytes[COLOURS] = ONE_COLOUR;
            bytes[COLOUR..COLOUR + 3].copy_from_slice(&color.to_bytes());
        }
        LedEffect::Breathing { color, period_ms, .. } => {
            bytes[MODE] = 2;
            bytes[PACE] = pace(period_ms);
            bytes[COLOURS] = ONE_COLOUR;
            bytes[COLOUR..COLOUR + 3].copy_from_slice(&color.to_bytes());
        }
        LedEffect::Cycle { period_ms, .. } => {
            bytes[MODE] = 4;
            bytes[PACE] = pace(period_ms);
            bytes[COLOURS] = ALL_COLOURS;
        }
        LedEffect::Unknown(_) => return None,
    }
    Some(())
}

fn reactive_light(bytes: &[u8]) -> Option<LedEffect> {
    Some(if bytes[MODE] == 0 && bytes[TRIGGER] >= FADE {
        LedEffect::Fixed {
            color: rgb(bytes, TRIGGER + 5),
        }
    } else {
        LedEffect::Off
    })
}

/// It needs the other light off: choosing one leaves the other.
fn set_reactive_light(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    match effect {
        LedEffect::Off => bytes[TRIGGER..].fill(0),
        LedEffect::Fixed { color } => {
            bytes.fill(0);
            bytes[TRIGGER] = FADE;
            bytes[TRIGGER + 1] = pace(1000);
            bytes[TRIGGER + 4] = ONE_COLOUR;
            bytes[TRIGGER + 5..TRIGGER + 8].copy_from_slice(&color.to_bytes());
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::{SmallMouse, is_silence, number_of};
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Mouse {
        /// By command, as it says them from the byte after what was asked.
        held: BTreeMap<u8, Vec<u8>>,
        keys: Vec<[u8; 4]>,
        given: Vec<(u8, u8)>,
        is_away: bool,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(report.len(), REPORT_LEN);
        let (command, what) = (report[0], report[1]);
        let read = |values: &[u8]| {
            let mut answer = vec![command + 1, what];
            answer.extend(values);
            answer.resize(REPORT_LEN, 0);
            Some(answer)
        };
        match (command, what) {
            (CONNECTION, 1) => return read(&[u8::from(!mouse.is_away)]),
            (KEYS, KEYS_COUNT) => return read(&[u8::from(!mouse.keys.is_empty())]),
            (KEYS, KEYS_READ) => return read(&[&[0, 0], mouse.keys.as_flattened()].concat()),
            (KEYS, KEYS_RESET) => mouse.keys.clear(),
            (KEYS, KEYS_HEAD) => {}
            (KEYS, KEYS_PAGE) => {
                let (keys, _) = report[4..].as_chunks::<4>();
                mouse.keys.extend(keys.iter().take_while(|key| key[0] != 0));
            }
            (LIGHTING, 3) | (DPI | SENSOR | BRIGHTNESS | BATTERY, 2) => return read(&mouse.held[&command]),
            (BATTERY, 1) => mouse.held.get_mut(&BATTERY)?[8] = report[2],
            _ => {
                assert_eq!(report[2..4], KEPT);
                let held = mouse.held.get_mut(&command)?;
                let len = held.len();
                held.copy_from_slice(&report[4..4 + len]);
            }
        }
        mouse.given.push((command, what));
        let mut answer = vec![0; REPORT_LEN];
        answer[..2].copy_from_slice(&[ACKNOWLEDGED, 1]);
        answer[14..16].copy_from_slice(&[command, what]);
        Some(answer)
    }

    fn open(id: u16) -> (SmallMouse, Answering<Mouse>) {
        // 1000 Hz, three steps of 400, 800 and 1600 DPI, the second in use.
        let mut dpi = vec![0x08, 0b111, 1];
        for code in [7u8, 15, 31, 63, 127] {
            dpi.extend([code, 0, 255, code, 0]);
        }
        let mut light = vec![0; 22];
        light[..8].copy_from_slice(&[3, 20, 0, 1, 0xFE, 0, 0, 0]);
        let held = [
            (DPI, dpi),
            (SENSOR, vec![0, 0xFB, 1, 2, 1]),
            (BRIGHTNESS, vec![128]),
            (LIGHTING, light),
            (BATTERY, vec![81, 0, 0, 0, 0, 0, 0, 0, 10]),
        ];
        let mouse = Mouse {
            held: held.into_iter().collect(),
            keys: vec![[3, 0x08, 205, 0], [7, 0x40, 9, 9]],
            given: Vec::new(),
            is_away: false,
        };
        let fake = Answering::new(mouse, answer);
        let mut link = Haste2::new(fake.clone());
        link.waits = false;
        (connect(link, id).unwrap(), fake)
    }

    fn effect(mouse: &mut SmallMouse, id: &str) -> LedEffect {
        let image = mouse.read_image().unwrap();
        let option = mouse.options(&image).into_iter().find(|option| option.id == id);
        match option.unwrap().value {
            OptionValue::Light(effect) => effect,
            OptionValue::Number(_) => panic!("not a light"),
        }
    }

    #[test]
    fn shows_what_it_has() {
        let (mut mouse, fake) = open(0x0BB8);
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", 3),
            ("dpi-active", 2),
            ("dpi-step-1", 400),
            ("dpi-step-3", 1600),
            ("report-rate", 1000),
            ("lift-off-mm", 20),
            ("rotation", -5),
            ("motion-sync", 1),
            ("brightness", 50),
            ("low-battery", 10),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert!(!options.iter().any(|option| option.id == "dpi-step-4"));
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(81));
        assert_eq!(mouse.jobs(&image)[3], (role::BACK, Some(Remap::Media(205))));
        assert!(fake.state().given.is_empty());
        let (mut other, _) = open(0x0D97);
        let image = other.read_image().unwrap();
        assert_eq!(number_of(&other.options(&image), "motion-sync"), None);
    }

    #[test]
    fn a_change_leaves_the_rest_as_it_was() {
        let (mut mouse, fake) = open(0x0AB8);
        mouse.set_option("dpi-step-2", 26_000.into()).unwrap();
        mouse.set_option("dpi-steps", 4.into()).unwrap();
        mouse.set_option("rotation", 0.into()).unwrap();
        mouse.set_option("brightness", 100.into()).unwrap();
        mouse.set_option("low-battery", 25.into()).unwrap();
        {
            let state = fake.state();
            assert_eq!(state.held[&DPI][..3], [0x08, 0b1111, 1]);
            assert_eq!(state.held[&DPI][8..13], [0x07, 0x02, 255, 15, 0]);
            // The fourth one starts as the third.
            assert_eq!(state.held[&DPI][18..23], state.held[&DPI][13..18]);
            assert_eq!(state.held[&SENSOR], [0, 0, 0, 2, 1]);
            assert_eq!(state.held[&BRIGHTNESS], [255]);
        }
        mouse.set_option("dpi-active", 4.into()).unwrap();
        mouse.set_option("dpi-steps", 2.into()).unwrap();
        assert_eq!(fake.state().held[&DPI][..3], [0x08, 0b11, 0]);
        assert!(mouse.set_option("dpi-active", 3.into()).is_err());
    }

    #[test]
    fn one_light_at_a_time() {
        let (mut mouse, fake) = open(0x0AB8);
        assert!(matches!(
            effect(&mut mouse, LIGHT),
            LedEffect::Cycle { period_ms: 1000, .. }
        ));
        let color = Rgb::new(1, 2, 3);
        let fixed = OptionValue::Light(LedEffect::Fixed { color });
        mouse.set_option("reactive-light", fixed).unwrap();
        assert_eq!(effect(&mut mouse, LIGHT), LedEffect::Off);
        assert_eq!(fake.state().held[&LIGHTING][14..], [0x80, 20, 0, 0, 1, 1, 2, 3]);
        let breathing = LedEffect::Breathing {
            color,
            period_ms: 2500,
            brightness: Brightness::FULL,
        };
        mouse.set_option(LIGHT, OptionValue::Light(breathing)).unwrap();
        assert_eq!(effect(&mut mouse, "reactive-light"), LedEffect::Off);
        assert_eq!(fake.state().held[&LIGHTING][..8], [2, 50, 0, 0, 1, 1, 2, 3]);
    }

    #[test]
    fn a_button_takes_a_job_and_the_unknown_ones_stay() {
        let (mut mouse, fake) = open(0x0AB8);
        mouse.remap(role::DPI, Some(Remap::Nothing)).unwrap();
        let macro_key = [7, 0x40, 9, 9];
        assert_eq!(fake.state().keys, [macro_key, [3, 0x08, 205, 0], [4, 0x20, 0, 0]]);
        mouse.remap(role::BACK, None).unwrap();
        mouse.remap(role::DPI, None).unwrap();
        assert_eq!(fake.state().keys, [macro_key]);
        assert!(mouse.remap(role::LEFT, Some(Remap::Mouse(2))).is_err());
        assert!(!mouse.can_do(Remap::Key { usage: 4, modifiers: 0 }));
    }

    #[test]
    fn a_backup_puts_everything_back() {
        let (mut mouse, fake) = open(0x0AB8);
        let image = mouse.read_image().unwrap();
        let kept = |fake: &Answering<Mouse>| {
            let state = fake.state();
            let mut keys = state.keys.clone();
            keys.sort_unstable();
            (state.held.clone(), keys)
        };
        let before = kept(&fake);
        mouse.set_option("report-rate", 125.into()).unwrap();
        mouse.remap(role::BACK, Some(Remap::Mouse(3))).unwrap();
        assert_eq!(mouse.put_back(&image).unwrap(), 2);
        assert_eq!(kept(&fake), before);
    }

    #[test]
    fn a_receiver_alone_is_silent() {
        let (_, fake) = open(0x0F98);
        fake.state().is_away = true;
        let error = connect(Haste2::new(fake.clone()), 0x0F98).map(|_| ()).unwrap_err();
        assert!(is_silence(&error));
    }
}
