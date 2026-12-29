//! Redragon's Areson mice: the M719 RGB Pro, the M991 and the M913. The frames and the memory of
//! [`super::compx`], with another DPI table for each sensor.

use super::buttons::{Button, Buttons, role};
use super::compx::{self, Compx, codes, is_sealed, keys, range, seal, sealed};
use super::field::{Field, dpi_from, period_of, speed_of};
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, DPI_STEPS, LIGHT, Layout, Link, SmallMouse};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::razer::{Remap, Special};
use crate::transport::Transport;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Model {
    M719,
    M991,
    M913,
}

/// The M991 and the M913 have the same numbers: only the name on their USB plug tells.
fn model(vendor: u16, product: u16, usb_name: Option<&str>) -> Option<Model> {
    if vendor != compx::ARESON {
        return None;
    }
    let name = usb_name.unwrap_or_default().to_lowercase();
    match product {
        0xFAB0 | 0xFA7E => Some(Model::M719),
        0xFA08 | 0xFA07 if name.contains("m913") || name.contains("impact elite") => Some(Model::M913),
        0xFA08 | 0xFA07 => Some(Model::M991),
        _ => None,
    }
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    model(vendor, product, None).is_some()
}

const STEPS: u32 = 5;
const DPI: u32 = 0x0C;
const COLOURS: u32 = 0x2C;
const STEP_LIGHT: u32 = 0x4C;
const LAMP: u32 = 0xA0;

pub struct Areson<T: Transport>(Compx<T>);

impl<T: Transport> Areson<T> {
    pub fn new(link: Compx<T>) -> Self {
        Self(link)
    }
}

impl<T: Transport + Send> Link for Areson<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        self.0.read(place, len)
    }

    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        self.0.read_all(places)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        self.0.write(place, bytes)
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let Some(status) = self.0.battery()? else {
            return Ok(None);
        };
        // By tens; its high bit, or what follows, says that it charges.
        let [tens, charging, ..] = status.raw;
        let level = match tens & 0x7F {
            tens @ 0..=10 => BatteryLevel::Percent(tens * 10),
            _ => BatteryLevel::Unknown,
        };
        let charging = if tens & 0x80 != 0 || charging != 0 {
            Charging::Charging
        } else {
            Charging::Discharging
        };
        Ok(Some(BatteryStatus {
            level,
            charging,
            ..status
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(
    mut link: Areson<T>,
    vendor: u16,
    product: u16,
    usb_name: Option<&str>,
) -> Result<SmallMouse, Error> {
    let model = model(vendor, product, usb_name).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    link.battery()?;
    let layout = Layout {
        maker: "Redragon",
        name: match model {
            Model::M719 => "M719 RGB Pro",
            Model::M991 => "M991",
            Model::M913 => "M913",
        }
        .to_owned(),
        fields: fields(model),
        buttons: Some(Buttons {
            list: buttons(model),
            decode: keys::decode,
            encode: keys::encode,
        }),
        has_battery: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// The sensor's number for 200 DPI, 300… up to 5000: a bit more than the half.
#[rustfmt::skip]
const M719_DPI: [u8; 49] = [
    0x04, 0x06, 0x08, 0x0B, 0x0D, 0x0F, 0x12, 0x14, 0x16, 0x19, 0x1B, 0x1D, 0x20, 0x22, 0x24, 0x27, 0x29,
    0x2B, 0x2E, 0x30, 0x32, 0x34, 0x37, 0x39, 0x3B, 0x3E, 0x40, 0x42, 0x45, 0x47, 0x49, 0x4C, 0x4E, 0x50,
    0x53, 0x55, 0x57, 0x5A, 0x5C, 0x5E, 0x61, 0x63, 0x65, 0x68, 0x6A, 0x6C, 0x6F, 0x71, 0x73,
];

#[rustfmt::skip]
const M913_DPI: [(i32, u16); 55] = [
    (100, 0x00), (200, 0x02), (300, 0x03), (400, 0x04), (500, 0x05), (600, 0x06), (700, 0x07), (800, 0x09),
    (900, 0x0A), (1000, 0x0B), (1100, 0x0C), (1200, 0x0D), (1300, 0x0E), (1400, 0x10), (1500, 0x11),
    (1600, 0x12), (1700, 0x13), (1800, 0x14), (1900, 0x16), (2000, 0x17), (2100, 0x18), (2200, 0x19),
    (2300, 0x1A), (2400, 0x1B), (2500, 0x1D), (2600, 0x1E), (2700, 0x1F), (2800, 0x20), (2900, 0x21),
    (3000, 0x23), (3200, 0x26), (3600, 0x2A), (4000, 0x2F), (4800, 0x39), (5000, 0x3B), (5500, 0x41),
    (6000, 0x47), (6400, 0x4C), (6600, 0x4F), (7000, 0x53), (7200, 0x56), (7300, 0x57), (7400, 0x58),
    (7500, 0x59), (8000, 0x5F), (8500, 0x65), (9000, 0x6B), (9600, 0x73), (10_000, 0x77), (11_000, 0x83), (12_000, 0x8F), (13_000, 0x9B),
    (14_000, 0xA7), (15_000, 0xB3), (16_000, 0xBD),
];

/// Each DPI, with its number and in the high byte whether that one counts double.
fn dpi_table(model: Model) -> Vec<(i32, u16)> {
    const DOUBLE: u16 = 0x100;
    match model {
        Model::M719 => {
            let low = M719_DPI
                .iter()
                .zip(2..)
                .map(|(code, dpi)| (dpi * 100, u16::from(*code)));
            // Up to 10000, by 200.
            let half = |dpi: i32| u16::from(M719_DPI[(dpi / 200 - 2) as usize]);
            low.chain((5200..=10_000).step_by(200).map(|dpi| (dpi, half(dpi) | DOUBLE)))
                .collect()
        }
        Model::M991 => (100..=10_000)
            .step_by(50)
            .map(|dpi| (dpi, (dpi / 50 - 1) as u16))
            .chain(
                (10_100..=19_000)
                    .step_by(100)
                    .map(|dpi| (dpi, (dpi / 100 - 1) as u16 | DOUBLE)),
            )
            .collect(),
        Model::M913 => M913_DPI
            .iter()
            .map(|&(dpi, code)| (dpi, if dpi > 5000 { code | DOUBLE } else { code }))
            .collect(),
    }
}

/// How bright, from 10 to 100 %, and how fast, from the slowest.
const BRIGHTNESS: [u8; 10] = [0x19, 0x32, 0x4B, 0x64, 0x7D, 0x96, 0xAF, 0xC8, 0xE1, 0xFF];
const BREATHING: [u8; 10] = [0xFF, 0xE6, 0xD2, 0xBE, 0xAA, 0x96, 0x82, 0x6E, 0x46, 0x28];
const CYCLE: [u8; 10] = [0x2D, 0x28, 0x23, 0x1E, 0x19, 0x13, 0x0F, 0x0A, 0x05, 0x03];

fn fields(model: Model) -> Vec<Field> {
    let table = dpi_table(model);
    let step = if model == Model::M991 { 50 } else { 100 };
    let mut fields = vec![
        codes("report-rate", 0, &[(8, 125), (4, 250), (2, 500), (1, 1000)]),
        range(DPI_STEPS, 2, (1, STEPS as i32, 1), 1),
        codes(DPI_ACTIVE, 4, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]),
    ];
    fields.extend((0..STEPS).map(|index| {
        sealed(dpi_from(
            format!("{DPI_STEP}{}", index + 1),
            (DPI + 4 * index, 4),
            table.clone(),
            step,
            |bytes| Some(u16::from_be_bytes([bytes[2], bytes[0]])),
            |bytes, code| {
                let [double, code] = code.to_be_bytes();
                // Y goes with X.
                bytes[..3].copy_from_slice(&[code, code, double]);
                Some(())
            },
        ))
    }));
    fields.extend((0..STEPS).map(|index| {
        let id = format!("{DPI_COLOUR}{}", index + 1);
        Field::colour(id, (COLOURS + 4 * index, 4), 0, seal).only_if(is_sealed)
    }));
    if model != Model::M913 {
        fields.push(codes("dpi-light", STEP_LIGHT, &[(0, 0), (1, 1), (2, 2)]));
    }
    fields.push(Field::light(LIGHT, &[0, 1, 3, 0x0A], (LAMP, 7), light, set_light).only_if(is_sealed));
    fields
}

fn light(bytes: &[u8]) -> Option<LedEffect> {
    let &[effect, red, green, blue, speed, bright, _] = bytes else {
        return None;
    };
    let color = Rgb::new(red, green, blue);
    // What another program wrote may be between two of these.
    let nearest = |table: &[u8; 10], byte: u8| {
        let place = |index: &usize| table[*index].abs_diff(byte);
        (0..10usize).min_by_key(place).unwrap_or_default()
    };
    let brightness = Brightness::percent(10 * (nearest(&BRIGHTNESS, bright) as u8 + 1))?;
    Some(match effect {
        0 => LedEffect::Cycle {
            period_ms: period_of(nearest(&CYCLE, speed), 10),
            brightness,
        },
        1 => LedEffect::Breathing {
            color,
            period_ms: period_of(nearest(&BREATHING, speed), 10),
            brightness,
        },
        2 => LedEffect::Fixed { color },
        4 => LedEffect::Off,
        other => LedEffect::Unknown([other; 11]),
    })
}

fn set_light(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let bright = |brightness: Brightness| BRIGHTNESS[usize::from(brightness.value().div_ceil(10).clamp(1, 10)) - 1];
    let mut paint = |color: Rgb| bytes[1..4].copy_from_slice(&color.to_bytes());
    let (number, speed, brightness) = match effect {
        LedEffect::Off => (4, 0, 0),
        LedEffect::Fixed { color } => {
            paint(color);
            (2, 0, 0xFF)
        }
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => {
            paint(color);
            (1, BREATHING[speed_of(period_ms, 10)], bright(brightness))
        }
        LedEffect::Cycle { period_ms, brightness } => (0, CYCLE[speed_of(period_ms, 10)], bright(brightness)),
        LedEffect::Unknown(_) => return None,
    };
    bytes[0] = number;
    bytes[4..6].copy_from_slice(&[speed, brightness]);
    seal(bytes);
    Some(())
}

/// The buttons whose own job Rigsapp can give back: not the one that clicks three times.
fn buttons(model: Model) -> Vec<Button> {
    const LEFT: Remap = Remap::Mouse(1);
    const RIGHT: Remap = Remap::Mouse(2);
    const MIDDLE: Remap = Remap::Mouse(3);
    let list: Vec<(u32, u8, Remap)> = if model == Model::M913 {
        let slots = [0, 1, 2, 3, 4, 5, 8, 9, 12, 13, 14, 15];
        // 1 to 0, then the two keys that follow.
        let keys = (0x1E..).map(|usage| Remap::Key { usage, modifiers: 0 });
        let sides = slots.into_iter().zip(role::SIDE..).zip(keys);
        [
            (7, role::LEFT, LEFT),
            (6, role::RIGHT, RIGHT),
            (10, role::MIDDLE, MIDDLE),
        ]
        .into_iter()
        .chain(sides.map(|((slot, role), own)| (slot, role, own)))
        .collect()
    } else {
        vec![
            (0, role::LEFT, LEFT),
            (1, role::RIGHT, RIGHT),
            (2, role::MIDDLE, MIDDLE),
            (3, role::BACK, Remap::Mouse(4)),
            (4, role::FORWARD, Remap::Mouse(5)),
            (10, role::DPI_UP, Remap::Special(Special::DpiUp)),
            (11, role::DPI_DOWN, Remap::Special(Special::DpiDown)),
        ]
    };
    list.into_iter()
        .map(|(slot, role, own)| Button {
            role,
            place: keys::BUTTON + slot,
            len: keys::BUTTON_LEN,
            at: 0,
            own,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Mouse {
        memory: Vec<u8>,
        battery: [u8; 2],
        written: Vec<u16>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert!(report.len() == 17 && is_sealed(report) && report[0] == 8);
        let at = usize::from(u16::from_be_bytes([report[3], report[4]]));
        let len = usize::from(report[5]);
        let mut reply = report.to_vec();
        reply[0] = 9;
        match report[1] {
            4 => reply[6..8].copy_from_slice(&mouse.battery),
            7 => {
                mouse.memory[at..at + len].copy_from_slice(&report[6..6 + len]);
                mouse.written.push(at as u16);
            }
            8 => reply[6..6 + len].copy_from_slice(&mouse.memory[at..at + len]),
            other => panic!("command {other} is never sent"),
        }
        Some(reply)
    }

    fn mouse(product: u16, name: &str) -> (SmallMouse, Answering<Mouse>) {
        let mut memory = vec![0xFF; 0x400];
        let mut put = |at: usize, bytes: &[u8]| {
            let mut bytes = [bytes, &[0]].concat();
            seal(&mut bytes);
            memory[at..at + bytes.len()].copy_from_slice(&bytes);
        };
        put(0, &[1]);
        put(2, &[2]);
        put(4, &[0]);
        for step in 0..5 {
            put(0x0C + 4 * step, &[0x0F, 0x0F, 0]);
            put(0x2C + 4 * step, &[0xFF, 0, step as u8]);
        }
        put(0x4C, &[1]);
        for (slot, record) in [[1, 1, 0], [1, 2, 0], [1, 4, 0], [1, 8, 0], [1, 16, 0]]
            .iter()
            .enumerate()
        {
            put(0x60 + 4 * slot, record);
        }
        for slot in 5..16 {
            put(0x60 + 4 * slot, &[0, 0, 0]);
        }
        put(0x60 + 4 * 7, &[1, 1, 0]);
        put(0xA0, &[2, 1, 2, 3, 0, 0xFF]);
        let fake = Answering::new(
            Mouse {
                memory,
                battery: [0x87, 0],
                written: Vec::new(),
            },
            answer,
        );
        let link = Areson::new(Compx::new(fake.clone(), true).without_waiting());
        let mouse = connect(link, compx::ARESON, product, Some(name)).unwrap();
        (mouse, fake)
    }

    #[test]
    fn a_mouse_is_read_and_changed() {
        let (mut mouse, fake) = mouse(0xFAB0, "");
        let status = mouse.battery().unwrap().unwrap();
        assert_eq!(
            (status.level, status.charging),
            (BatteryLevel::Percent(70), Charging::Charging)
        );
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("report-rate", 1000),
            ("dpi-steps", 2),
            ("dpi-step-1", 700),
            ("dpi-light", 1),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        // Between two of the sensor's.
        let option = mouse.set_option("dpi-step-2", 6300.into()).unwrap();
        assert!(matches!(option.value, OptionValue::Number(6200 | 6400)));
        assert_eq!(fake.state().memory[0x12], 1);
        assert_eq!(fake.state().written, [0x10]);
        let brightness = Brightness::percent(50).unwrap();
        let cycle = LedEffect::Cycle {
            period_ms: 1000,
            brightness,
        };
        mouse.set_option(LIGHT, OptionValue::Light(cycle)).unwrap();
        assert_eq!(fake.state().memory[0xA0..0xA6], [0, 1, 2, 3, 3, 0x7D]);
    }

    #[test]
    fn a_button_types_what_is_kept_apart() {
        let (mut mouse, fake) = mouse(0xFA08, "Redragon M913");
        assert_eq!(mouse.name(), "M913");
        let copy = Remap::Key {
            usage: 6,
            modifiers: 0x10,
        };
        mouse.remap(role::SIDE, Some(Remap::Nothing)).unwrap();
        mouse.remap(role::SIDE + 1, Some(copy)).unwrap();
        assert_eq!(
            fake.state().memory[0x120..0x12E],
            [4, 0x80, 1, 0, 0x81, 6, 0, 0x40, 1, 0, 0x41, 6, 0, 0xC1]
        );
        mouse.remap(role::SIDE + 2, Some(Remap::Media(0xE9))).unwrap();
        let image = mouse.read_image().unwrap();
        let jobs = mouse.jobs(&image);
        let job = |role: u8| jobs.iter().find(|(known, _)| *known == role).unwrap().1;
        assert_eq!(job(role::SIDE + 1), Some(Remap::Key { usage: 6, modifiers: 1 }));
        assert_eq!(job(role::SIDE + 2), Some(Remap::Media(0xE9)));
        assert_eq!(job(role::SIDE), Some(Remap::Nothing));
    }

    #[test]
    fn every_dpi_has_its_number() {
        for model in [Model::M719, Model::M991, Model::M913] {
            let table = dpi_table(model);
            assert!(table.is_sorted_by(|a, b| a.0 < b.0));
            for (index, (_, code)) in table.iter().enumerate() {
                assert!(
                    !table[..index].iter().any(|(_, known)| known == code),
                    "{model:?} {code:X}"
                );
            }
        }
    }
}
