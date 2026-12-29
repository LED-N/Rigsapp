//! RAWM's mice (Nordic's USB number, on their own page): they tell their settings as one JSON
//! text, cut in reports of 64 bytes, and take them back all at once as a binary record.
//!
//! What this record needs and the mouse did not tell is as RAWM HUB fills it; what decides how the
//! mouse feels is never invented: without it, nothing is written.

use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use super::field::{Field, degrees};
use super::{DPI, DPI_STEP, Layout, Link, SmallMouse, silence, unknown_place};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const USAGE: (u16, u16) = (0xFF00, 1);
const REPORT_LEN: usize = 65;
const TIMEOUT: Duration = Duration::from_millis(1500);
/// Between two reports of one record, then before it is read again.
const BETWEEN: Duration = Duration::from_millis(25);
const SETTLE: Duration = Duration::from_millis(100);

const MODELS: [(u16, &str); 14] = [
    (0x2328, "Blade 1"),
    (0x2329, "ML01"),
    (0x232C, "MH01"),
    (0x232D, "SL01"),
    (0x232E, "SH01"),
    (0x232F, "SH01"),
    (0x2330, "SH01 Pro"),
    (0x2331, "MH01 Pro"),
    (0x2332, "SH01 Pro"),
    (0x2333, "ES21"),
    (0x2334, "ES21 Pro"),
    (0x2337, "ES21M"),
    (0x2338, "ER21 Pro"),
    (0x2339, "ER21M"),
];
const RECEIVERS: [u16; 4] = [0x232A, 0x232B, 0x2335, 0x2336];

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == super::ninjutso::NORDIC && (name(product).is_some() || RECEIVERS.contains(&product))
}

fn name(product: u16) -> Option<&'static str> {
    MODELS.iter().find(|model| model.0 == product).map(|model| model.1)
}

/// The settings, one after the other: the only place there is.
const WHOLE: (u32, usize) = (0, 32);
const DPI_AT: usize = 0;
const RATE: usize = 2;
const LIFT: usize = 4;
const DEBOUNCE: usize = 5;
const MOTION_SYNC: usize = 6;
const ANGLE: usize = 7;
const ANGLE_SNAPPING: usize = 8;
const RIPPLE: usize = 9;
const POWER: usize = 10;
const SLEEP: usize = 12;
const STEPS: usize = 14;
const MOST_STEPS: usize = 8;

pub struct Rawm<T: Transport> {
    transport: T,
    by_receiver: bool,
    is_waiting: bool,
}

impl<T: Transport> Rawm<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            by_receiver: RECEIVERS.contains(&product),
            is_waiting: true,
        }
    }

    fn wait(&self, time: Duration) {
        if self.is_waiting {
            sleep(time);
        }
    }

    fn send(&mut self, message: &[u8]) -> Result<(), Error> {
        let most = if self.by_receiver { 62 } else { 63 };
        for (index, part) in message.chunks(most).enumerate() {
            if index > 0 {
                self.wait(BETWEEN);
            }
            let mut report = vec![0];
            if self.by_receiver {
                // The first mouse of the receiver.
                report.push(0xC0);
            }
            report.push(0x80 | part.len() as u8);
            report.extend(part);
            report.resize(REPORT_LEN, 0);
            self.transport.write(&report)?;
        }
        Ok(())
    }

    /// What this report carries for us.
    fn payload<'a>(&self, report: &'a [u8]) -> Option<&'a [u8]> {
        // Without a number, the 0 in front may be left out.
        let report = report.strip_prefix(&[0]).unwrap_or(report);
        let report = match report.first()? {
            0xC0 => &report[1..],
            0xC1..=0xFF => return None,
            _ => report,
        };
        let (&head, rest) = report.split_first()?;
        if head & 0xC0 != 0x80 {
            return None;
        }
        rest.get(..usize::from(head & 0x3F))
    }

    fn told(&mut self) -> Result<Map<String, Value>, Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut query = vec![1, 13, 3, 0, 0];
        query.extend(now.as_secs().to_le_bytes());
        self.send(&query)?;
        let end = Instant::now() + TIMEOUT;
        let mut stream = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some(report) = self.transport.read(left)? else {
                break;
            };
            if let Some(payload) = self.payload(&report) {
                stream.extend_from_slice(payload);
                if let Some(told) = answer(&stream) {
                    return Ok(told);
                }
            }
        }
        Err(silence())
    }
}

/// After four FF: the kind 2 with the high part of the length, its low part, then the text.
fn answer(stream: &[u8]) -> Option<Map<String, Value>> {
    let marks = stream.windows(4).enumerate().filter(|(_, bytes)| *bytes == [0xFF; 4]);
    marks
        .filter_map(|(at, _)| {
            let start = &stream[at + 4..];
            let &[kind, low, ..] = start else { return None };
            let len = usize::from(kind >> 4) << 8 | usize::from(low);
            let text = start.get(2..len).filter(|_| kind & 0x0F == 2)?;
            let text = text.strip_suffix(&[0]).unwrap_or(text);
            serde_json::from_slice(text).ok()
        })
        .next()
}

fn number(told: &Map<String, Value>, key: &str) -> Option<i64> {
    told.get(key)?.as_i64()
}

fn numbers(told: &Map<String, Value>, key: &str) -> Option<Vec<i64>> {
    let list = told.get(key)?.as_array()?;
    Some(list.iter().filter_map(Value::as_i64).collect())
}

/// X alone: the high half is Y, when it differs.
fn word(value: i64) -> [u8; 2] {
    (value as u16).to_le_bytes()
}

/// `None`: the mouse does not tell all that Rigsapp needs.
fn settings(told: &Map<String, Value>) -> Option<Vec<u8>> {
    let byte = |key: &str| number(told, key).map(|value| value as u8);
    let mut bytes = vec![0; WHOLE.1];
    let steps = numbers(told, "cpi_l")?;
    let dpi = word(number(told, "cpi")?);
    let dpi = if dpi == [0, 0] { word(*steps.first()?) } else { dpi };
    bytes[DPI_AT..DPI_AT + 2].copy_from_slice(&dpi);
    bytes[RATE..RATE + 2].copy_from_slice(&word(number(told, "polling")?));
    bytes[LIFT] = byte("lod")?;
    bytes[DEBOUNCE] = *numbers(told, "kd")?.first()? as u8;
    for (at, key) in [
        (MOTION_SYNC, "ms"),
        (ANGLE, "at"),
        (ANGLE_SNAPPING, "as"),
        (RIPPLE, "rctrl"),
    ] {
        bytes[at] = byte(key)?;
    }
    bytes[POWER] = byte("pm").unwrap_or(2);
    bytes[SLEEP..SLEEP + 2].copy_from_slice(&word(number(told, "st").unwrap_or(0)));
    for (index, step) in steps.into_iter().take(MOST_STEPS).enumerate() {
        bytes[STEPS + 2 * index..][..2].copy_from_slice(&word(step));
    }
    Some(bytes)
}

/// The whole record, with `bytes` in place of what the mouse told.
fn record(told: &Map<String, Value>, bytes: &[u8]) -> Option<Vec<u8>> {
    let before = settings(told)?;
    let list = |key: &str, or: &[i64]| numbers(told, key).unwrap_or_else(|| or.to_vec());
    let byte = |key: &str, or: i64| number(told, key).unwrap_or(or) as u8;
    let is_new = |at: usize| bytes[at..at + 2] != before[at..at + 2];
    // Y stays apart only when it is not what changes.
    let dpi = if is_new(DPI_AT) {
        u32::from(u16::from_le_bytes([bytes[DPI_AT], bytes[DPI_AT + 1]]))
    } else {
        number(told, "cpi")? as u32
    };
    let mut steps: Vec<u32> = numbers(told, "cpi_l")?.into_iter().map(|step| step as u32).collect();
    for (index, step) in steps.iter_mut().take(MOST_STEPS).enumerate() {
        let at = STEPS + 2 * index;
        if is_new(at) {
            *step = u16::from_le_bytes([bytes[at], bytes[at + 1]]).into();
        }
    }
    let colours = numbers(told, "cpi_l_c")?;
    let clicks = numbers(told, "kd")?;

    let mut out = vec![3, 0, 0x15];
    let is_wide = dpi > 0xFFFF;
    out.extend(if is_wide { [0, 0] } else { (dpi as u16).to_le_bytes() });
    out.extend(&bytes[RATE..RATE + 2]);
    out.push(byte("light", 0x30));
    let are_wide = steps.iter().any(|step| *step > 0xFFFF);
    if are_wide {
        out.push(0);
    } else {
        out.push(steps.len() as u8);
        out.extend(steps.iter().flat_map(|step| (*step as u16).to_le_bytes()));
    }
    out.extend([byte("ob", 0), bytes[POWER]]);
    out.extend(if is_wide { dpi.to_le_bytes() } else { [0; 4] });
    if are_wide {
        out.push(steps.len() as u8);
        out.extend(steps.iter().flat_map(|step| step.to_le_bytes()));
    } else {
        out.push(0);
    }
    out.extend([bytes[LIFT], clicks.len() as u8]);
    let has_new_delay = bytes[DEBOUNCE] != before[DEBOUNCE];
    out.extend(
        clicks
            .iter()
            .map(|delay| if has_new_delay { bytes[DEBOUNCE] } else { *delay as u8 }),
    );
    out.extend([bytes[MOTION_SYNC], bytes[ANGLE], bytes[ANGLE_SNAPPING], bytes[RIPPLE]]);
    out.push(colours.len() as u8);
    out.extend(colours.iter().map(|colour| *colour as u8 & 7));
    const LEVELS: [i64; 11] = [4100, 4000, 3950, 3900, 3850, 3800, 3750, 3700, 3500, 3300, 3100];
    let levels = list("bl", &LEVELS);
    out.extend([byte("top", 0xFF), levels.len() as u8]);
    out.extend(levels.iter().flat_map(|level| word(*level)));
    let onboard = list("ocs", &[0x84, 0x82, 0x83, 0x81]);
    out.extend([byte("atp", 1), onboard.len() as u8]);
    out.extend(onboard.iter().map(|state| *state as u8));
    // `[what glass, on]`, or a number alone when it is always on.
    out.push(match told.get("gm") {
        Some(Value::Array(glass)) => glass.get(1).and_then(Value::as_i64).unwrap_or(0) as u8,
        Some(_) => 1,
        None => 0,
    });
    Some(sealed(told, out))
}

/// With its length, and a sum around it for the mice that check one.
fn sealed(told: &Map<String, Value>, mut out: Vec<u8>) -> Vec<u8> {
    let set_length = |bytes: &mut [u8]| {
        let len = bytes.len();
        bytes[0] = (len >> 8 << 4) as u8 | bytes[0] & 0x0F;
        bytes[1] = len as u8;
    };
    set_length(&mut out);
    if number(told, "crc").unwrap_or(0) == 0 {
        return out;
    }
    let [low, high] = sum(&out).to_le_bytes();
    let mut whole = vec![3, 0, 0x24, low, high];
    whole.extend(out);
    set_length(&mut whole);
    whole
}

/// CRC-16/CCITT, from FFFF.
fn sum(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |mut sum: u16, byte| {
        sum ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            sum = if sum & 0x8000 != 0 { sum << 1 ^ 0x1021 } else { sum << 1 };
        }
        sum
    })
}

impl<T: Transport + Send> Link for Rawm<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != WHOLE {
            return Err(unknown_place());
        }
        settings(&self.told()?).ok_or(Error::Malformed("the mouse does not tell all its settings"))
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) != WHOLE {
            return Err(unknown_place());
        }
        let told = self.told()?;
        let before = settings(&told).ok_or(Error::Malformed("the mouse does not tell all its settings"))?;
        let sleep = SLEEP..SLEEP + 2;
        if before[sleep.clone()] != bytes[sleep.clone()] {
            let command = vec![3, 0, 0x21, bytes[sleep.start], bytes[sleep.start + 1]];
            self.send(&sealed(&told, command))?;
            self.wait(SETTLE);
        }
        let mut others = before.clone();
        others[sleep.clone()].copy_from_slice(&bytes[sleep]);
        if others != bytes {
            let record = record(&told, bytes).ok_or(Error::Malformed("the mouse does not tell all its settings"))?;
            self.send(&record)?;
            self.wait(SETTLE);
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let told = self.told()?;
        let Some(percent) = number(&told, "battery").filter(|percent| (0..=100).contains(percent)) else {
            return Ok(None);
        };
        let is_charging = number(&told, "chr").unwrap_or(0) != 0;
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent as u8),
            charging: if is_charging {
                Charging::Charging
            } else {
                Charging::Discharging
            },
            raw: [percent as u8, is_charging.into(), 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Rawm<T>, product: u16) -> Result<SmallMouse, Error> {
    let told = link.told()?;
    let named = told.get("dn").and_then(Value::as_str).filter(|name| !name.is_empty());
    let known = number(&told, "pi").and_then(|product| name(product as u16));
    let layout = Layout {
        maker: "RAWM",
        name: name(product).or(known).or(named).unwrap_or("mouse").to_owned(),
        fields: fields(numbers(&told, "cpi_l").unwrap_or_default().len()),
        has_battery: number(&told, "battery").is_some(),
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(steps: usize) -> Vec<Field> {
    let dpi = |id: String, at: usize| {
        Field::new(
            id,
            OptionKind::Range {
                min: 50,
                max: 42_000,
                step: 50,
            },
            WHOLE,
            move |bytes| Some(u16::from_le_bytes([bytes[at], bytes[at + 1]]).into()).filter(|dpi| *dpi > 0),
            move |bytes, dpi| {
                bytes[at..at + 2].copy_from_slice(&u16::try_from(dpi).ok()?.to_le_bytes());
                Some(())
            },
        )
    };
    let mut fields = vec![dpi(DPI.to_owned(), DPI_AT)];
    fields.extend((0..steps.min(MOST_STEPS)).map(|step| dpi(format!("{DPI_STEP}{}", step + 1), STEPS + 2 * step)));
    fields.extend([
        Field::new(
            "report-rate",
            OptionKind::Choice(vec![125, 250, 500, 1000, 2000, 4000, 8000]),
            WHOLE,
            |bytes| Some(u16::from_le_bytes([bytes[RATE], bytes[RATE + 1]]).into()),
            |bytes, rate| {
                bytes[RATE..RATE + 2].copy_from_slice(&u16::try_from(rate).ok()?.to_le_bytes());
                Some(())
            },
        ),
        Field::codes("lift-off", WHOLE, LIFT, &[(1, 1), (0, 1), (2, 2)]),
        Field::range("debounce", WHOLE, DEBOUNCE, (0, 30, 1), 1),
        Field::switch("motion-sync", WHOLE, MOTION_SYNC),
        Field::switch("angle-snapping", WHOLE, ANGLE_SNAPPING),
        Field::switch("ripple-control", WHOLE, RIPPLE),
        Field::codes("high-performance", WHOLE, POWER, &[(1, 0), (0, 0), (2, 1), (3, 1)]),
        degrees(WHOLE, ANGLE, 30),
        Field::new(
            "auto-sleep",
            OptionKind::Choice([1, 2, 5, 10, 15, 30, 60].map(|minutes| minutes * 60).to_vec()),
            WHOLE,
            |bytes| Some(u16::from_le_bytes([bytes[SLEEP], bytes[SLEEP + 1]]).into()),
            |bytes, seconds| {
                bytes[SLEEP..SLEEP + 2].copy_from_slice(&u16::try_from(seconds).ok()?.to_le_bytes());
                Some(())
            },
        ),
    ]);
    fields
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    const TOLD: &str = r#"{"r":"1.2","battery":64,"chr":0,"cpi":800,"polling":1000,"cpi_l":[400,800,1600],
        "pm":2,"dn":"SH01","pi":9008,"lod":1,"kd":[4,4,2],"ms":1,"at":-3,"as":0,"rctrl":0,"st":300,
        "light":48,"cpi_l_c":[1,2,3],"ob":0,"crc":1}"#;

    struct Mouse {
        told: Map<String, Value>,
        stream: Vec<u8>,
    }

    /// The text again, in pieces, behind a noise that looks like its start.
    fn answer(mouse: &mut Mouse, report: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!((report.len(), report[0], report[1]), (REPORT_LEN, 0, 0xC0));
        let len = usize::from(report[2] & 0x3F);
        mouse.stream.extend(&report[3..3 + len]);
        let whole = usize::from(mouse.stream[0] >> 4) << 8 | usize::from(mouse.stream[1]);
        if mouse.stream.len() < whole {
            return Vec::new();
        }
        let message = std::mem::take(&mut mouse.stream);
        if message[..3] == [1, 13, 3] {
            let text = Value::Object(mouse.told.clone()).to_string();
            let len = text.len() + 2;
            let mut out = vec![0xFF, 0xFF, 0xFF, 0xFF, 0x05, 0xFF, 0xFF, 0xFF, 0xFF];
            out.extend([(len >> 8 << 4) as u8 | 2, len as u8]);
            out.extend(text.bytes());
            let part = |part: &[u8]| [&[0xC0, 0x80 | part.len() as u8], part].concat();
            return out.chunks(62).map(part).collect();
        }
        assert_eq!((message[0] & 0x0F, message[2]), (3, 0x24));
        let inner = &message[5..];
        assert_eq!(sum(inner).to_le_bytes(), message[3..5]);
        match inner[2] {
            0x21 => {
                let seconds = u16::from_le_bytes([inner[3], inner[4]]);
                mouse.told.insert("st".to_owned(), seconds.into());
            }
            0x15 => {
                let word = |at: usize| Value::from(u16::from_le_bytes([inner[at], inner[at + 1]]));
                mouse.told.insert("cpi".to_owned(), word(3));
                mouse.told.insert("polling".to_owned(), word(5));
                assert_eq!(inner[8], 3);
                mouse
                    .told
                    .insert("cpi_l".to_owned(), vec![word(9), word(11), word(13)].into());
                // After the number of the profile: power, the wide ones, the lift.
                assert_eq!(inner[15..22], [0, 2, 0, 0, 0, 0, 0]);
                mouse.told.insert("lod".to_owned(), inner[22].into());
                assert_eq!(inner[23], 3);
                mouse.told.insert("kd".to_owned(), inner[24..27].to_vec().into());
                mouse.told.insert("ms".to_owned(), inner[27].into());
                mouse.told.insert("at".to_owned(), inner[28].into());
                assert_eq!(inner[31..35], [3, 1, 2, 3]);
                assert_eq!(inner.len(), 35 + 2 + 22 + 2 + 4 + 1);
            }
            other => panic!("{other:02X} is never sent"),
        }
        Vec::new()
    }

    #[test]
    fn a_mouse_is_read_and_changed() {
        let state = Mouse {
            told: serde_json::from_str(TOLD).unwrap(),
            stream: Vec::new(),
        };
        let fake = Answering::with_many(state, answer);
        let mut link = Rawm::new(fake.clone(), 0x232B);
        link.is_waiting = false;
        let mut mouse = connect(link, 0x232B).unwrap();
        assert_eq!(mouse.name(), "SH01 Pro");
        let battery = mouse.battery().unwrap().unwrap();
        assert_eq!(battery.level, BatteryLevel::Percent(64));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi", 800),
            ("dpi-step-3", 1600),
            ("report-rate", 1000),
            ("rotation", -3),
            ("debounce", 4),
            ("auto-sleep", 300),
            ("high-performance", 1),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi-step-3", 3200.into()).unwrap();
        mouse.set_option("report-rate", 4000.into()).unwrap();
        mouse.set_option("lift-off", 2.into()).unwrap();
        {
            let told = &fake.state().told;
            assert_eq!(told["cpi_l"].to_string(), "[400,800,3200]");
            assert_eq!(told["kd"].to_string(), "[4,4,2]", "each button keeps its own");
        }
        mouse.set_option("debounce", 6.into()).unwrap();
        mouse.set_option("auto-sleep", 600.into()).unwrap();
        assert_eq!(fake.state().told["kd"].to_string(), "[6,6,6]");
        assert_eq!(fake.state().told["st"], 600);
    }
}
