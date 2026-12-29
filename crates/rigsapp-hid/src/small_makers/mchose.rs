//! MCHOSE's mice of the A7 V2 and L7 generation. All is read at once, but each kind of setting
//! has its own command to write it. Every byte is sent and answered inverted. The V3 generation
//! is in [`super::mchose_v3`].

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, role};
use super::field::{Field, degrees, fill, flag};
use super::{DPI_ACTIVE, DPI_STEP, DPI_STEPS, Layout, Link, PROFILE as PROFILE_ID, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const MCHOSE: u16 = 0x3837;
/// The same maker, with another chip.
pub const REALTEK: u16 = 0x5253;
pub const USAGE: (u16, u16) = (0xFF01, 1);

const SHORT: u8 = 0x11;
const LONG: u8 = 0x12;
pub const REPORTS: &[u8] = &[SHORT, LONG];
const REPORT_LEN: usize = 65;
/// How many bytes of a short report are inverted.
const SHORT_LEN: usize = 20;

const RECEIVERS: [(u16, u16); 2] = [(MCHOSE, 0x100B), (REALTEK, 0x1020)];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Model {
    product: u16,
    name: &'static str,
    max_dpi: i32,
    /// Its heights, in tenths of a millimetre, from this code.
    lifts: &'static [i32],
    first_lift: u8,
    /// Keeps the vertical DPI apart, and takes the DPI with a command of its own.
    has_y: bool,
}

const TWO: &[i32] = &[10, 20];
const THREE: &[i32] = &[7, 10, 20];

const fn pro(product: u16, name: &'static str, first_lift: u8) -> Model {
    Model {
        product,
        name,
        max_dpi: 26_000,
        lifts: TWO,
        first_lift,
        has_y: false,
    }
}

const fn ultra(product: u16, name: &'static str, has_y: bool) -> Model {
    Model {
        product,
        name,
        max_dpi: 42_000,
        lifts: THREE,
        first_lift: 0,
        has_y,
    }
}

const MODELS: [Model; 10] = [
    pro(0x4018, "A7 V2 Pro", 1),
    pro(0x4023, "A7 V2 Pro+", 0),
    ultra(0x4019, "A7 V2 Ultra", false),
    ultra(0x4021, "A7 V2 Ultra+", false),
    ultra(0x1011, "A7 Ultra", false),
    ultra(0x0011, "A7 Ultra", false),
    pro(0x00B0, "L7 Pro", 0),
    pro(0x4015, "L7 Pro+", 1),
    ultra(0x00B1, "L7 Ultra", true),
    ultra(0x4016, "L7 Ultra+", true),
];

fn find(product: u16) -> Option<Model> {
    MODELS.into_iter().find(|model| model.product == product)
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    match vendor {
        MCHOSE => RECEIVERS.contains(&(vendor, product)) || find(product).is_some(),
        REALTEK => RECEIVERS.contains(&(vendor, product)) || matches!(product, 0x0011 | 0x1011 | 0x00B1),
        _ => false,
    }
}

// The commands: these read…
const BATTERY: u8 = 0x06;
const CONFIG: u8 = 0x67;
// …and these write.
const SET_SLEEP: u8 = 0x0A;
const SET_DPI: u8 = 0x40;
const SET_SENSOR: u8 = 0x42;
const SET_BUTTON: u8 = 0x52;
const SET_CONFIG: u8 = 0x57;
const SET_PROFILE: u8 = 0x58;

// Where each is in what is read. The rate and the DPI step are kept by cable, then by radio.
const LINKS: [usize; 2] = [1, 2];
const FIRST_STEP: usize = 4;
const STEP_COUNT: usize = 16;
const SENSOR: usize = 17;
const DEBOUNCE: usize = 18;
const SLEEP: usize = 19;
const FIRST_BUTTON: usize = 20;
const ANGLE: usize = 49;
const FIRST_Y: usize = 51;
const LEN: usize = 63;

const WHOLE: (u32, usize) = (0, LEN);
const PROFILE: (u32, usize) = (1, 1);

const MOST_STEPS: usize = 6;
const RECORD: usize = 4;
/// In the mouse's order.
const BUTTONS: [u8; 6] = [
    role::LEFT,
    role::MIDDLE,
    role::RIGHT,
    role::FORWARD,
    role::BACK,
    role::DPI,
];

pub struct Mchose<T: Transport> {
    transport: T,
    has_y: bool,
    settle: Duration,
}

impl<T: Transport> Mchose<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            has_y: false,
            settle: Duration::from_millis(90),
        }
    }

    fn send(&mut self, id: u8, tokens: &[u8]) -> Result<(), Error> {
        let mut report = [0; REPORT_LEN];
        report[0] = id;
        let inverted = if id == SHORT { SHORT_LEN } else { REPORT_LEN - 1 };
        for (index, byte) in report[1..=inverted].iter_mut().enumerate() {
            *byte = !tokens.get(index).copied().unwrap_or(0);
        }
        Ok(self.transport.send_feature(&report)?)
    }

    /// The answer, once it `is_right` and is the same twice: it can come half filled.
    fn ask(&mut self, id: u8, command: u8, is_right: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        let mut before: Option<Vec<u8>> = None;
        for _ in 0..12 {
            self.send(id, &[command])?;
            sleep(self.settle);
            let answer = self.transport.read_feature(id)?;
            let answer = answer.strip_prefix(&[id]).unwrap_or(&answer);
            let answer: Vec<u8> = answer.iter().map(|byte| !byte).collect();
            // Another command's answer may still be there.
            if answer.first() != Some(&command) || !is_right(&answer[1..]) {
                continue;
            }
            if before.as_ref() == Some(&answer) {
                return Ok(answer[1..].to_vec());
            }
            before = Some(answer);
        }
        Err(silence())
    }

    fn config(&mut self) -> Result<Vec<u8>, Error> {
        self.ask(LONG, CONFIG, |config| {
            config.len() >= LEN
                && (50..=50_000).contains(&u16::from_le_bytes([config[FIRST_STEP], config[FIRST_STEP + 1]]))
        })
    }

    fn power(&mut self) -> Result<Vec<u8>, Error> {
        self.ask(SHORT, BATTERY, |power| {
            power.len() > 10 && power[9] <= 100 && u16::from_le_bytes([power[2], power[3]]) != 0
        })
    }

    /// Asks again until the mouse shows `wanted`: some changes take two seconds.
    fn wait_for(&mut self, wanted: &[u8]) -> Result<(), Error> {
        for _ in 0..12 {
            sleep(self.settle * 2);
            if plain(&self.config()?)[1..] == wanted[1..] {
                break;
            }
        }
        Ok(())
    }
}

/// What a button does when it says "as new".
fn own(role: u8) -> [u8; RECORD] {
    if role == role::DPI {
        [5, 1, 0, 0]
    } else {
        [1, 1 << (role - 1), 0, 0]
    }
}

/// The same settings, with every button's job said in full and without its number.
fn plain(config: &[u8]) -> Vec<u8> {
    let mut config = config[..LEN].to_vec();
    for (record, role) in config[FIRST_BUTTON..].chunks_mut(RECORD).zip(BUTTONS) {
        record[0] &= 0x0F;
        if record[0] == 0 {
            record.copy_from_slice(&own(role));
        }
    }
    config
}

fn differ(before: &[u8], after: &[u8], places: impl IntoIterator<Item = usize>) -> bool {
    places.into_iter().any(|at| before[at] != after[at])
}

impl<T: Transport + Send> Link for Mchose<T> {
    fn read(&mut self, place: u32, _len: usize) -> Result<Vec<u8>, Error> {
        let config = self.config()?;
        Ok(if place == PROFILE.0 {
            vec![config[0]]
        } else {
            plain(&config)
        })
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if place == PROFILE.0 {
            self.send(SHORT, &[SET_PROFILE, bytes[0]])?;
            sleep(self.settle * 7);
            return Ok(());
        }
        let mut config = self.config()?;
        let before = plain(&config);
        // The kinds of settings, each by its own command.
        let steps = FIRST_STEP..=STEP_COUNT;
        if self.has_y
            && differ(
                &before,
                bytes,
                LINKS.into_iter().chain(steps.clone()).chain(FIRST_Y..LEN),
            )
        {
            let [wired, wireless] = LINKS.map(|link| bytes[link] & 0x0F);
            let head = [SET_DPI, wired, wireless, config[3]];
            let table = [&head[..], &bytes[steps.clone()], &[0xFF], &bytes[FIRST_Y..LEN]].concat();
            self.send(LONG, &table)?;
            sleep(self.settle * 4);
            config = self.config()?;
        }
        if differ(
            &plain(&config),
            bytes,
            LINKS.into_iter().chain(steps.clone()).chain([DEBOUNCE]),
        ) {
            for at in LINKS.into_iter().chain(steps).chain([DEBOUNCE]) {
                config[at] = bytes[at];
            }
            self.send(LONG, &[&[SET_CONFIG], &config[..LEN]].concat())?;
            sleep(self.settle * 4);
        }
        if differ(&before, bytes, [SENSOR, ANGLE]) {
            let sensor = bytes[SENSOR];
            let on = |bit: u8| if sensor & bit != 0 { 1 } else { 2 };
            let mode = (sensor >> 6).max(1);
            self.send(
                SHORT,
                &[
                    SET_SENSOR,
                    sensor & LIFT_BITS,
                    on(RIPPLE),
                    on(SNAPPING),
                    on(SYNC),
                    0,
                    0,
                    mode,
                    1,
                    bytes[ANGLE],
                ],
            )?;
        }
        if differ(&before, bytes, [SLEEP]) {
            self.send(SHORT, &[SET_SLEEP, u8::from(bytes[SLEEP] > 0), bytes[SLEEP]])?;
        }
        for index in 0..BUTTONS.len() {
            let at = FIRST_BUTTON + RECORD * index;
            if differ(&before, bytes, at..at + RECORD) {
                self.send(LONG, &[&[SET_BUTTON, index as u8, 0], &bytes[at..at + RECORD]].concat())?;
                sleep(self.settle * 4);
            }
        }
        self.wait_for(bytes)
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let power = self.power()?;
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(power[9]),
            charging: if power[10] == 0 {
                Charging::Discharging
            } else {
                Charging::Charging
            },
            raw: [power[9], power[10], power[8], 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(
    mut link: Mchose<T>,
    vendor: u16,
    product: u16,
) -> Result<SmallMouse, Error> {
    let is_receiver = RECEIVERS.contains(&(vendor, product));
    let product = if is_receiver {
        let power = link.power()?;
        u16::from_le_bytes([power[2], power[3]])
    } else {
        product
    };
    let model = find(product).ok_or_else(|| Error::Refused(format!("an unknown MCHOSE model, {product:04X}")))?;
    link.has_y = model.has_y;
    link.config()?;
    let layout = Layout {
        maker: "MCHOSE",
        name: model.name.to_owned(),
        fields: fields(model, LINKS[usize::from(is_receiver)]),
        buttons: Some(buttons()),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const LIFT_BITS: u8 = 0x03;
const RIPPLE: u8 = 0x04;
const SNAPPING: u8 = 0x08;
const SYNC: u8 = 0x10;

const RATES: [i32; 6] = [125, 500, 1000, 2000, 4000, 8000];
const SLEEPS: [(u8, i32); 7] = [(0, 0), (1, 60), (2, 120), (3, 180), (5, 300), (10, 600), (30, 1800)];

/// Some bits of the byte at `at`.
pub(super) fn bits(id: &str, whole: (u32, usize), at: usize, (mask, shift): (u8, u8), codes: &[(u8, i32)]) -> Field {
    let (codes, back) = (codes.to_vec(), codes.to_vec());
    Field::new(
        id,
        super::field::kind_of(&codes),
        whole,
        move |bytes| super::field::value_of(&codes, (bytes[at] & mask) >> shift),
        move |bytes, value| {
            bytes[at] = bytes[at] & !mask | super::field::code_of(&back, value)? << shift;
            Some(())
        },
    )
}

fn fields(model: Model, link: usize) -> Vec<Field> {
    let numbered = |values: &[i32], first: u8| -> Vec<(u8, i32)> { (first..).zip(values.iter().copied()).collect() };
    let has_y = model.has_y;
    let most = MOST_STEPS as i32;
    let mut fields = vec![
        Field::codes(PROFILE_ID, PROFILE, 0, &numbered(&[1, 2, 3], 0)),
        Field::new(
            DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: most,
                step: 1,
            },
            WHOLE,
            move |bytes| Some(bytes[STEP_COUNT].into()).filter(|steps| (1..=most).contains(steps)),
            move |bytes, steps| {
                let (before, steps) = (
                    usize::from(bytes[STEP_COUNT]).clamp(1, MOST_STEPS),
                    usize::try_from(steps).ok()?,
                );
                fill(bytes, (FIRST_STEP, 2), before, steps);
                if has_y {
                    fill(bytes, (FIRST_Y, 2), before, steps);
                }
                bytes[STEP_COUNT] = steps as u8;
                for link in LINKS {
                    let active = (bytes[link] & 0x0F).min(steps as u8 - 1);
                    bytes[link] = bytes[link] & 0xF0 | active;
                }
                Some(())
            },
        ),
        bits(DPI_ACTIVE, WHOLE, link, (0x0F, 0), &numbered(&[1, 2, 3, 4, 5, 6], 0)),
    ];
    for step in 0..MOST_STEPS {
        let (at, y) = (FIRST_STEP + 2 * step, FIRST_Y + 2 * step);
        fields.push(Field::new(
            format!("{DPI_STEP}{}", step + 1),
            OptionKind::Range {
                min: 50,
                max: model.max_dpi,
                step: 50,
            },
            WHOLE,
            move |bytes| Some(u16::from_le_bytes([bytes[at], bytes[at + 1]]).into()),
            move |bytes, dpi| {
                let dpi = u16::try_from(dpi).ok()?.to_le_bytes();
                if has_y && bytes[at..at + 2] == bytes[y..y + 2] {
                    bytes[y..y + 2].copy_from_slice(&dpi);
                }
                bytes[at..at + 2].copy_from_slice(&dpi);
                Some(())
            },
        ));
    }
    fields.push(bits("report-rate", WHOLE, link, (0xF0, 4), &numbered(&RATES, 0)));
    fields.push(bits(
        "lift-off-mm",
        WHOLE,
        SENSOR,
        (LIFT_BITS, 0),
        &numbered(model.lifts, model.first_lift),
    ));
    fields.push(bits(
        "sensor-mode",
        WHOLE,
        SENSOR,
        (0xC0, 6),
        &[(1, 0), (2, 1), (3, 2), (0, 0)],
    ));
    fields.push(flag("motion-sync", WHOLE, SENSOR, SYNC));
    fields.push(flag("angle-snapping", WHOLE, SENSOR, SNAPPING));
    fields.push(flag("ripple-control", WHOLE, SENSOR, RIPPLE));
    fields.push(degrees(WHOLE, ANGLE, 30));
    fields.push(Field::range("debounce", WHOLE, DEBOUNCE, (0, 20, 1), 1));
    fields.push(Field::codes("auto-sleep", WHOLE, SLEEP, &SLEEPS));
    fields
}

const MEDIA: [u8; 7] = [0xCD, 0xB5, 0xB6, 0xB7, 0xE2, 0xE9, 0xEA];

fn buttons() -> Buttons {
    Buttons {
        list: BUTTONS
            .into_iter()
            .enumerate()
            .map(|(index, role)| Button {
                role,
                place: WHOLE.0,
                len: WHOLE.1,
                at: FIRST_BUTTON + RECORD * index,
                own: if role == role::DPI {
                    Remap::Special(Special::DpiCycle)
                } else {
                    Remap::Mouse(role)
                },
            })
            .collect(),
        decode: |record| {
            Some(match *record.get(..RECORD)? {
                [1, bit @ (1 | 2 | 4 | 8 | 16), 0, 0] => Remap::Mouse(bit.trailing_zeros() as u8 + 1),
                [2, modifiers, usage, 0] => Remap::Key { usage, modifiers },
                [3, usage, 0, 0] if MEDIA.contains(&usage) => Remap::Media(usage.into()),
                [5, 1, 0, 0] => Remap::Special(Special::DpiCycle),
                [5, 2, 0, 0] => Remap::Special(Special::DpiUp),
                [5, 3, 0, 0] => Remap::Special(Special::DpiDown),
                [9, ..] => Remap::Nothing,
                _ => return None,
            })
        },
        encode: |job| {
            Some(match job {
                Remap::Mouse(button @ 1..=5) => vec![1, 1 << (button - 1), 0, 0],
                Remap::Key { usage, modifiers } => vec![2, modifiers, usage, 0],
                Remap::Media(usage) => {
                    let usage = u8::try_from(usage).ok().filter(|usage| MEDIA.contains(usage))?;
                    vec![3, usage, 0, 0]
                }
                Remap::Special(Special::DpiCycle) => vec![5, 1, 0, 0],
                Remap::Special(Special::DpiUp) => vec![5, 2, 0, 0],
                Remap::Special(Special::DpiDown) => vec![5, 3, 0, 0],
                Remap::Nothing => vec![9, 0xFF, 0xFF, 0xFF],
                _ => return None,
            })
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        config: Vec<u8>,
        product: u16,
        written: Vec<u8>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(report.len(), REPORT_LEN);
        let tokens: Vec<u8> = report[1..].iter().map(|byte| !byte).collect();
        let data = &tokens[1..];
        let config = &mut mouse.config;
        let mut reply = vec![tokens[0]];
        match tokens[0] {
            BATTERY => {
                let [low, high] = mouse.product.to_le_bytes();
                reply.extend([0x37, 0x38, low, high, 0, 0, 0, 0, 0, 72, 1]);
            }
            CONFIG => reply.extend(&*config),
            SET_CONFIG => config[..LEN].copy_from_slice(&data[..LEN]),
            SET_DPI => {
                for link in LINKS {
                    config[link] = config[link] & 0xF0 | data[link - 1];
                }
                config[FIRST_STEP..=STEP_COUNT].copy_from_slice(&data[3..16]);
                assert_eq!(data[16], 0xFF);
                config[FIRST_Y..LEN].copy_from_slice(&data[17..29]);
            }
            SET_SENSOR => {
                let on = |value: u8, bit: u8| if value == 1 { bit } else { 0 };
                config[SENSOR] =
                    data[0] | on(data[1], RIPPLE) | on(data[2], SNAPPING) | on(data[3], SYNC) | data[6] << 6;
                assert_eq!(data[7], 1);
                config[ANGLE] = data[8];
            }
            SET_SLEEP => config[SLEEP] = data[1],
            SET_PROFILE => config[0] = data[0],
            SET_BUTTON => {
                let index = usize::from(data[0]);
                let at = FIRST_BUTTON + RECORD * index;
                config[at..at + RECORD].copy_from_slice(&data[2..6]);
                config[at] |= (index as u8) << 4;
            }
            command => panic!("{command}"),
        }
        if !matches!(tokens[0], BATTERY | CONFIG) {
            mouse.written.push(tokens[0]);
        }
        reply.resize(REPORT_LEN - 1, 0);
        let inverted = reply.iter().map(|byte| !byte);
        Some([report[0]].into_iter().chain(inverted).collect())
    }

    fn open(product: u16, seen_as: (u16, u16)) -> (SmallMouse, Answering<Mouse>) {
        let mut config = vec![0; LEN];
        config[1..3].copy_from_slice(&[0x21, 0x31]);
        for (step, dpi) in [400u16, 800, 1600].into_iter().enumerate() {
            for first in [FIRST_STEP, FIRST_Y] {
                config[first + 2 * step..][..2].copy_from_slice(&dpi.to_le_bytes());
            }
        }
        config[STEP_COUNT] = 2;
        config[SENSOR] = 1 | SYNC;
        config[DEBOUNCE] = 4;
        config[SLEEP] = 2;
        for index in 0..6 {
            config[FIRST_BUTTON + RECORD * index] = (index as u8) << 4;
        }
        let mouse = Mouse {
            config,
            product,
            written: Vec::new(),
        };
        let fake = Answering::new(mouse, answer);
        let mut link = Mchose::new(fake.clone());
        link.settle = Duration::ZERO;
        (connect(link, seen_as.0, seen_as.1).unwrap(), fake)
    }

    #[test]
    fn each_kind_of_setting_has_its_command() {
        let (mut mouse, fake) = open(0x4019, RECEIVERS[0]);
        assert_eq!(mouse.name(), "A7 V2 Ultra");
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", 1),
            ("dpi-active", 2),
            ("dpi-step-2", 800),
            ("report-rate", 2000),
            ("lift-off-mm", 10),
            ("sensor-mode", 0),
            ("motion-sync", 1),
            ("auto-sleep", 120),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert_eq!(mouse.jobs(&image)[1], (role::MIDDLE, Some(Remap::Mouse(3))));
        mouse.set_option("report-rate", 8000.into()).unwrap();
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("sensor-mode", 2.into()).unwrap();
        mouse.set_option("rotation", (-3).into()).unwrap();
        mouse.set_option("auto-sleep", 0.into()).unwrap();
        mouse.remap(role::DPI, Some(Remap::Media(0xCD))).unwrap();
        let state = fake.state();
        assert_eq!(
            state.written,
            [SET_CONFIG, SET_CONFIG, SET_SENSOR, SET_SENSOR, SET_SLEEP, SET_BUTTON]
        );
        assert_eq!((state.config[2], state.config[SENSOR]), (0x51, 1 | SYNC | 0xC0));
        assert_eq!(state.config[FIRST_STEP + 4..][..2], 800u16.to_le_bytes());
    }

    #[test]
    fn the_l7_ultra_keeps_both_axes() {
        let (mut mouse, fake) = open(0x00B1, (REALTEK, 0x00B1));
        mouse.set_option("dpi-step-1", 450.into()).unwrap();
        mouse.set_option("debounce", 2.into()).unwrap();
        let state = fake.state();
        assert_eq!(state.written, [SET_DPI, SET_CONFIG]);
        assert_eq!(state.config[FIRST_Y..][..2], 450u16.to_le_bytes());
    }
}
