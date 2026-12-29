//! Endgame Gear's 8K mice (OP1, XM2, EL1) and its 4K wireless ones. They keep one block of
//! settings, read whole; the 8K ones take it back whole, the 4K ones by parts.
//!
//! The oldest wireless mice (OP1we) are in [`super::compx`]: same receiver, another protocol.

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, role};
use super::compx::ENDGAME;
use super::field::{Field, Steps, degrees, flag};
use super::{Layout, Link, SmallMouse, silence, unknown_place};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

const CONFIG: u8 = 0xA0;
const COMMAND: u8 = 0xA1;
pub const REPORTS: &[u8] = &[CONFIG, COMMAND];
const CONFIG_LEN: usize = 1041;
const COMMAND_LEN: usize = 64;

const STORE: u8 = 0x11;
const LOAD: u8 = 0x12;
const WRITE_SENSOR: u8 = 0x14;
const WRITE_POWER: u8 = 0x15;
const WRITE_BUTTONS: u8 = 0x16;
const WHO: u8 = 0x0E;

const DONE: u8 = 1;
const BUSY: u8 = 3;
const UNREACHABLE: u8 = 8;

const RECEIVER: u16 = 0x1970;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lifts {
    /// 0.7, 1 and 2 mm.
    Three,
    /// 1 and 2 mm.
    Two,
    /// From 0.7 to 1.7 mm.
    Tenths,
    El1,
}

struct Model {
    product: u16,
    name: &'static str,
    lifts: Lifts,
    max_dpi: i32,
    /// Works on glass.
    glass: bool,
    /// Its sensor can be turned, and pushed to its limit.
    is_v2: bool,
    is_4k: bool,
}

const fn model(product: u16, name: &'static str, lifts: Lifts, max_dpi: i32, glass: bool, is_v2: bool) -> Model {
    Model {
        product,
        name,
        lifts,
        max_dpi,
        glass,
        is_v2,
        is_4k: false,
    }
}

const fn wireless(product: u16, name: &'static str, is_v2: bool) -> Model {
    Model {
        product,
        name,
        lifts: if is_v2 { Lifts::Tenths } else { Lifts::Two },
        max_dpi: if is_v2 { 30_000 } else { 26_000 },
        glass: is_v2,
        is_v2,
        is_4k: true,
    }
}

const MODELS: [Model; 10] = [
    model(0x1964, "OP1 8K", Lifts::Three, 26_000, false, false),
    model(0x1966, "XM2 8K", Lifts::Three, 26_000, false, false),
    model(0x1976, "OP1 8K Purple Frost", Lifts::Three, 30_000, true, false),
    model(0x1978, "OP1 8K v2", Lifts::Tenths, 30_000, true, true),
    model(0x1980, "XM2 8K v2", Lifts::Tenths, 30_000, true, true),
    model(0x1988, "EL1", Lifts::El1, 40_000, false, true),
    wireless(0x1972, "OP1w 4K", false),
    wireless(0x1968, "XM2w 4K", false),
    wireless(0x1984, "OP1w 4K v2", true),
    wireless(0x1982, "XM2w 4K v2", true),
];

fn find(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.product == product)
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == ENDGAME && (product == RECEIVER || find(product).is_some())
}

// Where each setting is in the block, its report's number included.
const SENSOR_ANGLE_4K: usize = 17;
const POWER_FIRST: usize = 19;
const RATE: usize = 21;
const FLAGS: usize = 22;
const LIFTED_LIGHT: usize = 24;
const LIFT: usize = 25;
const ANGLE_SNAPPING: usize = 26;
const RIPPLE: usize = 27;
const MOTION_SYNC: usize = 28;
const STEP_COUNT: usize = 30;
const FIRST_STEP: usize = 51;
/// What the left button does, then the others.
const LEFT_JOB: usize = 71;
const FIRST_CLICK: usize = 77;
const CLICK: usize = 7;
const GLASS: usize = 127;
const SENSOR_ANGLE: usize = 128;
const FULL_SPEED: usize = 129;
/// All that is known of the block.
const LEN: usize = 131;
const WHOLE: (u32, usize) = (0, LEN);

const SLAM: u8 = 0x01;
const JITTER: u8 = 0x10;
const FULL_SPEED_4K: u8 = 0x40;

const MOST_STEPS: usize = 4;

pub struct Endgame<T: Transport> {
    transport: T,
    is_4k: bool,
    has_glass: bool,
    settle: Duration,
}

impl<T: Transport> Endgame<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            is_4k: product == RECEIVER || find(product).is_some_and(|model| model.is_4k),
            has_glass: false,
            settle: Duration::from_millis(50),
        }
    }

    /// `head` follows the command, `data` has its own place.
    fn command(&mut self, command: u8, head: &[u8], data: &[u8]) -> Result<(), Error> {
        let mut report = [0; COMMAND_LEN];
        report[..2].copy_from_slice(&[COMMAND, command]);
        report[2..2 + head.len()].copy_from_slice(head);
        report[16..16 + data.len()].copy_from_slice(data);
        Ok(self.transport.send_feature(&report)?)
    }

    fn report(&mut self, id: u8) -> Result<Vec<u8>, Error> {
        let mut report = self.transport.read_feature(id)?;
        if report.first() != Some(&id) {
            report.insert(0, id);
        }
        Ok(report)
    }

    /// Waits for the command to be over; what it says then.
    fn done(&mut self) -> Result<Vec<u8>, Error> {
        for attempt in 1..=8 {
            let report = self.report(COMMAND)?;
            match report.get(1) {
                Some(&DONE) => return Ok(report),
                Some(&UNREACHABLE) => return Err(silence()),
                Some(&BUSY) => {}
                _ if attempt > 2 => break,
                _ => {}
            }
            sleep(self.settle * attempt);
        }
        Err(Error::Refused("the mouse did not take the change".to_owned()))
    }

    fn load(&mut self) -> Result<Vec<u8>, Error> {
        for _ in 0..3 {
            self.command(LOAD, &[], &[])?;
            for attempt in 1..=6 {
                sleep(self.settle * attempt);
                let report = self.report(CONFIG)?;
                let is_right = report.len() >= LEN
                    && report[1] == DONE
                    && (1..=MOST_STEPS).contains(&usize::from(report[STEP_COUNT]))
                    && report[RATE] != 0;
                if is_right {
                    return Ok(report);
                }
            }
            if self.report(COMMAND)?.get(1) == Some(&UNREACHABLE) {
                break;
            }
        }
        Err(silence())
    }

    /// Who the receiver speaks for.
    fn paired(&mut self) -> Result<u16, Error> {
        for attempt in 1..=6 {
            self.command(WHO, &[], &[])?;
            sleep(self.settle * attempt);
            let report = self.report(COMMAND)?;
            // Another answer than this one may still be there.
            if let Some([a, b, c, d]) = report.get(16..20)
                && report[1] == DONE
                && u16::from_le_bytes([*a, *b]) == ENDGAME
            {
                return Ok(u16::from_le_bytes([*c, *d]));
            }
            if !matches!(report.get(1), Some(&(DONE | BUSY))) {
                break;
            }
        }
        Err(silence())
    }

    fn write_part(&mut self, command: u8, len: u8, part: u8, data: &[u8]) -> Result<(), Error> {
        const TO_THE_MOUSE: u8 = 0x0F;
        self.command(command, &[TO_THE_MOUSE, len, 0, 0, part], data)?;
        sleep(self.settle * 3);
        self.done().map(|_| ())
    }
}

/// The parts of the block that a 4K mouse takes: the sensor, the rest, the buttons.
fn parts(block: &[u8], has_glass: bool) -> [Vec<u8>; 3] {
    let at = |places: &[usize]| places.iter().map(|place| block[*place]).collect::<Vec<u8>>();
    let clicks = [0, 1, 2, 3, 4].map(|click| FIRST_CLICK + CLICK * click);
    let sensor = [
        23,
        LIFTED_LIGHT,
        LIFT,
        ANGLE_SNAPPING,
        RIPPLE,
        SENSOR_ANGLE_4K,
        STEP_COUNT,
        29,
    ];
    let power = [
        at(&[MOTION_SYNC, RATE, FLAGS, 20]),
        at(&clicks),
        at(&[POWER_FIRST]),
        at(if has_glass { &[GLASS] } else { &[] }),
    ];
    [
        [at(&sensor), block[FIRST_STEP..LEFT_JOB].to_vec()].concat(),
        power.concat(),
        block[LEFT_JOB..GLASS].to_vec(),
    ]
}

impl<T: Transport + Send> Link for Endgame<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != WHOLE {
            return Err(unknown_place());
        }
        let mut block = self.load()?;
        block.truncate(len);
        Ok(block)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) != WHOLE {
            return Err(unknown_place());
        }
        let mut block = self.load()?;
        let before = parts(&block, self.has_glass);
        block[SENSOR_ANGLE_4K..LEN].copy_from_slice(&bytes[SENSOR_ANGLE_4K..LEN]);
        if !self.is_4k {
            block.resize(CONFIG_LEN, 0);
            block[1] = STORE;
            self.transport.send_feature(&block)?;
            sleep(self.settle * 6);
            return self.done().map(|_| ());
        }
        let after = parts(&block, self.has_glass);
        if before[0] != after[0] {
            self.write_part(WRITE_SENSOR, 28, 0, &after[0])?;
        }
        if before[1] != after[1] {
            self.write_part(WRITE_POWER, 10, 0, &after[1])?;
        }
        if before[2] != after[2] {
            let (first, second) = after[2].split_at(28);
            self.write_part(WRITE_BUTTONS, 28, 1, first)?;
            self.write_part(WRITE_BUTTONS, 28, 2, second)?;
        }
        Ok(())
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Endgame<T>, product: u16) -> Result<SmallMouse, Error> {
    let product = if product == RECEIVER { link.paired()? } else { product };
    let model = find(product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    link.has_glass = model.glass;
    link.load()?;
    let layout = Layout {
        maker: "Endgame Gear",
        name: model.name.to_owned(),
        fields: fields(model),
        buttons: Some(buttons()),
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// 8000 Hz, divided.
const RATES: [(u8, i32); 7] = [
    (64, 125),
    (32, 250),
    (16, 500),
    (8, 1000),
    (4, 2000),
    (2, 4000),
    (1, 8000),
];
/// 125 Hz is its "office mode". The last one saves power at the same rate: read only.
const RATES_4K: [(u8, i32); 5] = [(0x40, 125), (8, 1000), (4, 2000), (2, 4000), (0x80, 1000)];

const LIFTS_THREE: [(u8, i32); 3] = [(0, 7), (1, 10), (2, 20)];
const LIFTS_TWO: [(u8, i32); 2] = [(1, 10), (2, 20)];
const LIFTS_EL1: [(u8, i32); 5] = [(0xC2, 7), (0xC7, 10), (0xCE, 12), (0xD2, 15), (0xD9, 17)];

/// How a click is told by the two contacts of the switch; otherwise how long is waited.
const BY_CONTACTS: [(u8, i32); 2] = [(0xF0, 1), (0xF1, 2)];
const USUAL_FILTER: u8 = 8;
const LONGEST_FILTER: i32 = 25;

fn on_glass(bytes: &[u8]) -> bool {
    bytes.get(GLASS).is_some_and(|glass| *glass != 0)
}

fn fields(model: &'static Model) -> Vec<Field> {
    let is_el1 = model.lifts == Lifts::El1;
    let step = match (is_el1, model.is_v2) {
        (true, _) => 1,
        (_, true) => 10,
        _ => 50,
    };
    let steps = Steps {
        whole: WHOLE,
        count: STEP_COUNT,
        first: FIRST_STEP,
        stride: 5,
        x: 1,
        has_y: true,
        is_big_endian: false,
        most: MOST_STEPS,
        range: (step, model.max_dpi, step),
    };
    let mut fields = steps.fields();
    if step == 10 {
        // By 50 above 10,000 DPI.
        for (index, field) in fields.iter_mut().skip(1).enumerate() {
            let at = FIRST_STEP + 5 * index + 1;
            let plain = std::mem::replace(field, Field::switch("", WHOLE, 0));
            *field = plain.sealed(move |bytes| {
                for at in [at, at + 2] {
                    let dpi = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
                    if dpi > 10_000 {
                        bytes[at..at + 2].copy_from_slice(&(dpi / 50 * 50).to_le_bytes());
                    }
                }
            });
        }
    }

    let is_4k = model.is_4k;
    let rates = match (is_4k, model.is_v2) {
        (true, true) => &RATES_4K[..],
        (true, false) => &RATES_4K[1..4],
        _ => &RATES[..],
    };
    // The first 8K mice cannot do both.
    let one_or_the_other = !is_4k && !model.is_v2 && !model.glass;
    // On glass, the mouse chooses its rate alone.
    fields.push(
        Field::codes("report-rate", WHOLE, RATE, rates)
            .only_if(|bytes| !on_glass(bytes))
            .sealed(move |bytes| {
                if one_or_the_other && bytes[RATE] == 1 {
                    bytes[MOTION_SYNC] = 0;
                }
            }),
    );
    let tenths: Vec<(u8, i32)> = (0..=10).map(|code| (code, i32::from(code) + 7)).collect();
    let lifts = match model.lifts {
        Lifts::Three => &LIFTS_THREE[..],
        Lifts::Two => &LIFTS_TWO[..],
        Lifts::Tenths => &tenths[..],
        Lifts::El1 => &LIFTS_EL1[..],
    };
    fields.push(Field::codes("lift-off-mm", WHOLE, LIFT, lifts).only_if(|bytes| !on_glass(bytes)));
    if model.glass {
        let first = u8::from(is_4k);
        fields.push(Field::new(
            "glass-mode",
            OptionKind::Switch,
            WHOLE,
            |bytes| Some(on_glass(bytes).into()),
            move |bytes, on| {
                // The height is counted otherwise on glass: the nearest one.
                let lift = bytes[LIFT];
                bytes[LIFT] = match (is_4k, on != 0) {
                    (false, _) => 0,
                    (true, true) => {
                        if lift < 8 {
                            1
                        } else {
                            2
                        }
                    }
                    (true, false) => {
                        if lift == 1 {
                            3
                        } else {
                            10
                        }
                    }
                };
                bytes[GLASS] = on as u8;
                Some(())
            },
        ));
        let heights = [(first, 10), (first + 1, 20)];
        fields.push(Field::codes("glass-lift-off-mm", WHOLE, LIFT, &heights).only_if(on_glass));
    }
    fields.push(Field::switch("motion-sync", WHOLE, MOTION_SYNC).sealed(move |bytes| {
        if one_or_the_other && bytes[RATE] == 1 {
            bytes[MOTION_SYNC] = 0;
        }
    }));
    fields.push(Field::switch("angle-snapping", WHOLE, ANGLE_SNAPPING));
    if is_el1 {
        fields.push(bits("smoothing", RIPPLE, 0, &[(2, 0), (0, 1), (1, 2)]));
        fields.push(bits("low-power-sensor", RIPPLE, 2, &[(0, 0), (1, 1), (3, 2), (2, 3)]));
    } else {
        fields.push(Field::switch("ripple-control", WHOLE, RIPPLE));
    }
    if model.is_v2 {
        fields.push(degrees(WHOLE, if is_4k { SENSOR_ANGLE_4K } else { SENSOR_ANGLE }, 127));
        fields.push(if is_4k {
            flag("high-performance", WHOLE, FLAGS, FULL_SPEED_4K)
        } else {
            Field::switch("high-performance", WHOLE, FULL_SPEED)
        });
        fields.push(Field::switch("light-when-lifted", WHOLE, LIFTED_LIGHT));
    }
    fields.push(flag("slam-clicks", WHOLE, FLAGS, SLAM));
    if !is_el1 && !(is_4k && model.is_v2) {
        fields.push(flag("jitter-filter", WHOLE, FLAGS, JITTER));
    }
    for (index, id) in ["left-spdt", "right-spdt"].into_iter().enumerate() {
        let at = FIRST_CLICK + CLICK * index;
        fields.push(Field::new(
            id,
            OptionKind::Choice(vec![0, 1, 2]),
            WHOLE,
            move |bytes| {
                let known = BY_CONTACTS.iter().find(|(code, _)| *code == bytes[at]);
                Some(known.map_or(0, |(_, way)| *way))
            },
            move |bytes, way| {
                let known = BY_CONTACTS.iter().find(|(_, known)| *known == way);
                bytes[at] = known.map_or(USUAL_FILTER, |(code, _)| *code);
                Some(())
            },
        ));
    }
    let clicks = ["left", "right", "middle", "forward", "back"];
    for (index, click) in clicks.into_iter().enumerate() {
        fields.push(Field::range(
            format!("{click}-click-filter"),
            WHOLE,
            FIRST_CLICK + CLICK * index,
            (0, LONGEST_FILTER, 1),
            1,
        ));
    }
    fields
}

/// Two bits of a byte.
fn bits(id: &str, at: usize, shift: u8, codes: &'static [(u8, i32)]) -> Field {
    Field::new(
        id,
        super::field::kind_of(codes),
        WHOLE,
        move |bytes| super::field::value_of(codes, bytes[at] >> shift & 3),
        move |bytes, value| {
            bytes[at] = bytes[at] & !(3 << shift) | super::field::code_of(codes, value)? << shift;
            Some(())
        },
    )
}

const RECORD: usize = 6;
const MEDIA: [u8; 6] = [0xCD, 0xB5, 0xB6, 0xE2, 0xE9, 0xEA];

fn buttons() -> Buttons {
    let button = |(role, at)| Button {
        role,
        place: WHOLE.0,
        len: WHOLE.1,
        at,
        own: Remap::Mouse(role),
    };
    let after = |index| FIRST_CLICK + 1 + CLICK * index;
    Buttons {
        list: [
            (role::LEFT, LEFT_JOB),
            (role::RIGHT, after(0)),
            (role::MIDDLE, after(1)),
            (role::FORWARD, after(2)),
            (role::BACK, after(3)),
        ]
        .into_iter()
        .map(button)
        .collect(),
        decode,
        encode,
    }
}

fn decode(record: &[u8]) -> Option<Remap> {
    Some(match *record.get(..RECORD)? {
        [0, bit @ (1 | 2 | 4 | 8 | 16), ..] => Remap::Mouse(bit.trailing_zeros() as u8 + 1),
        [2, modifiers, usage, ..] => Remap::Key { usage, modifiers },
        [9, 0xF1, ..] => Remap::Special(Special::DpiCycle),
        [12, _, x1, x2, y1, y2] if (x1, x2) == (y1, y2) => {
            Remap::Special(Special::Sniper(u16::from_le_bytes([x1, x2])))
        }
        [0x20, usage, ..] if MEDIA.contains(&usage) => Remap::Media(usage.into()),
        [0xFF, ..] => Remap::Nothing,
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    let mut record = vec![0; RECORD];
    let start: &[u8] = match job {
        Remap::Mouse(button @ 1..=5) => &[0, 1 << (button - 1)],
        // It has one of each: left and right are the same.
        Remap::Key { usage, modifiers } => &[2, modifiers & 0x0F | modifiers >> 4, usage],
        Remap::Media(usage) => &[0x20, u8::try_from(usage).ok().filter(|usage| MEDIA.contains(usage))?],
        Remap::Special(Special::DpiCycle) => &[9, 0xF1],
        Remap::Special(Special::Sniper(dpi)) => {
            let [low, high] = dpi.to_le_bytes();
            &[12, 0, low, high, low, high]
        }
        Remap::Nothing => &[0xFF],
        _ => return None,
    };
    record[..start.len()].copy_from_slice(start);
    Some(record)
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        block: Vec<u8>,
        paired: u16,
        asleep: bool,
        written: Vec<u8>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        let mut done = vec![0; COMMAND_LEN];
        done[..2].copy_from_slice(&[COMMAND, DONE]);
        if mouse.asleep {
            done[1] = UNREACHABLE;
            return Some(done);
        }
        if report[0] == CONFIG {
            assert_eq!((report.len(), report[1]), (CONFIG_LEN, STORE));
            mouse.block.copy_from_slice(report);
            mouse.block[1] = DONE;
            mouse.written.push(STORE);
            return Some(done);
        }
        let data = &report[16..];
        match report[1] {
            LOAD => return Some(mouse.block.clone()),
            WHO => {
                done[16..18].copy_from_slice(&ENDGAME.to_le_bytes());
                done[18..20].copy_from_slice(&mouse.paired.to_le_bytes());
            }
            WRITE_SENSOR => {
                assert_eq!(report[2..7], [0x0F, 28, 0, 0, 0]);
                mouse.block[FIRST_STEP..LEFT_JOB].copy_from_slice(&data[8..28]);
                mouse.block[STEP_COUNT] = data[6];
                mouse.block[LIFT] = data[2];
            }
            WRITE_POWER => {
                assert_eq!(report[2..7], [0x0F, 10, 0, 0, 0]);
                mouse.block[RATE] = data[1];
                mouse.block[GLASS] = data[10];
            }
            WRITE_BUTTONS => {
                let at = LEFT_JOB + 28 * usize::from(report[6] - 1);
                mouse.block[at..at + 28].copy_from_slice(&data[..28]);
            }
            command => panic!("{command}"),
        }
        if report[1] != WHO {
            mouse.written.push(report[1]);
        }
        Some(done)
    }

    fn open(product: u16, paired: u16) -> (SmallMouse, Answering<Mouse>) {
        let mut block = vec![0; CONFIG_LEN];
        block[..2].copy_from_slice(&[CONFIG, DONE]);
        block[RATE] = 8;
        block[LIFT] = 1;
        block[MOTION_SYNC] = 1;
        block[STEP_COUNT] = 2;
        block[FIRST_STEP..][..10].copy_from_slice(&[0, 0x90, 1, 0x90, 1, 0, 0x20, 3, 0x20, 3]);
        block[LEFT_JOB + 1] = 1;
        for (index, bit) in [2, 4, 16, 8, 0].into_iter().enumerate() {
            let at = FIRST_CLICK + CLICK * index;
            block[at] = USUAL_FILTER;
            block[at + 2] = bit;
        }
        let mouse = Mouse {
            block,
            paired,
            asleep: false,
            written: Vec::new(),
        };
        let fake = Answering::new(mouse, answer);
        let mut link = Endgame::new(fake.clone(), product);
        link.settle = Duration::ZERO;
        (connect(link, product).unwrap(), fake)
    }

    #[test]
    fn an_8k_mouse_takes_its_block_whole() {
        let (mut mouse, fake) = open(0x1964, 0);
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", Some(2)),
            ("dpi-step-2", Some(800)),
            ("report-rate", Some(1000)),
            ("lift-off-mm", Some(10)),
            ("left-click-filter", Some(8)),
            ("left-spdt", Some(0)),
            ("glass-mode", None),
            ("rotation", None),
        ] {
            assert_eq!(number_of(&options, id), value, "{id}");
        }
        assert_eq!(mouse.jobs(&image)[3], (role::FORWARD, Some(Remap::Mouse(5))));
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("left-spdt", 2.into()).unwrap();
        // Not both.
        mouse.set_option("report-rate", 8000.into()).unwrap();
        assert_eq!(fake.state().block[MOTION_SYNC], 0);
        mouse
            .remap(
                role::BACK,
                Some(Remap::Key {
                    usage: 4,
                    modifiers: 0x10,
                }),
            )
            .unwrap();
        assert!(mouse.remap(role::LEFT, Some(Remap::Nothing)).is_err());
        let state = fake.state();
        assert_eq!(state.block[FIRST_STEP + 10..][..5], [0, 0x20, 3, 0x20, 3]);
        assert_eq!(state.block[FIRST_CLICK..][..2], [0xF1, 0]);
        assert_eq!(state.block[FIRST_CLICK + 1 + 3 * CLICK..][..3], [2, 1, 4]);
        assert_eq!(state.written, [STORE; 4]);
    }

    #[test]
    fn a_4k_mouse_is_known_by_its_receiver_and_takes_parts() {
        let (mut mouse, fake) = open(RECEIVER, 0x1984);
        assert_eq!(mouse.name(), "OP1w 4K v2");
        mouse.set_option("dpi-step-1", 12_340.into()).unwrap();
        mouse.set_option("glass-mode", 1.into()).unwrap();
        mouse.set_option("glass-lift-off-mm", 20.into()).unwrap();
        mouse
            .remap(role::MIDDLE, Some(Remap::Special(Special::DpiCycle)))
            .unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        assert_eq!(number_of(&options, "dpi-step-1"), Some(12_300));
        assert_eq!(number_of(&options, "report-rate"), None);
        let written = fake.state().written.clone();
        assert_eq!(
            written,
            [WRITE_SENSOR, WRITE_POWER, WRITE_SENSOR, WRITE_BUTTONS, WRITE_BUTTONS]
        );
        fake.state().asleep = true;
        assert!(super::super::is_silence(&mouse.read_image().unwrap_err()));
    }
}
