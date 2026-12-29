//! Glorious' wired mice that tell their settings: the Model O, O-, D, D- and O Eternal, which give
//! them all in one block, and the Model I, which gives a profile. The wireless ones only take
//! settings and never say what they have: they are left out.

use std::thread::sleep;
use std::time::Duration;

use super::field::{Field, fill};
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, DPI_STEPS, LIGHT, Layout, Link, PROFILE, SmallMouse, silence};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

const SINOWEALTH: u16 = 0x258A;
const ETERNAL: u16 = 0x3794;
const MODEL_I: u16 = 0x22D4;
pub const VENDORS: [u16; 3] = [SINOWEALTH, ETERNAL, MODEL_I];

pub fn is_known(vendor: u16, product: u16) -> bool {
    model_o(vendor, product).is_some()
}

pub fn is_model_i(vendor: u16, product: u16) -> bool {
    (vendor, product) == (MODEL_I, 0x1503)
}

fn model_o(vendor: u16, product: u16) -> Option<&'static str> {
    Some(match (vendor, product) {
        (SINOWEALTH, 0x0036) => "Model O",
        (SINOWEALTH, 0x0033) => "Model D",
        (ETERNAL, 0xA000) => "Model O Eternal",
        _ => return None,
    })
}

pub const USAGE_PAGE: u16 = 0xFF00;
const COMMAND: u8 = 5;
/// Which of the two, only the mouse tells.
const CONFIGS: [u8; 2] = [4, 6];
pub const REPORTS: &[u8] = &[COMMAND, CONFIGS[0], CONFIGS[1]];
const GET_CONFIG: u8 = 0x11;
const DEBOUNCE: u8 = 0x1A;

/// Known sizes of the block, and its size in a report that does not tell where it ends.
const SIZES: std::ops::RangeInclusive<usize> = 123..=167;
const USUAL_SIZE: usize = 131;

/// Places.
const CONFIG: u32 = 0;
const CLICKS: u32 = 1;

/// In the block.
const SENSOR: usize = 9;
const RATE: usize = 10;
const STEPS: usize = 11;
/// A bit per step that is not in use.
const UNUSED: usize = 12;
const DPI: usize = 13;
const COLOURS: usize = 29;
const EFFECT: usize = 0x35;
const RAINBOW: usize = 0x36;
const FIXED: usize = 0x38;
const BREATHING: usize = 0x7D;
/// X and Y have a value each.
const HAS_Y: u8 = 0x80;
const MOST_STEPS: usize = 6;

pub struct ModelO<T: Transport> {
    transport: T,
    /// The report its block comes in, and how long it is.
    config: Option<(u8, usize)>,
    pause: Duration,
}

impl<T: Transport> ModelO<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            config: None,
            pause: Duration::from_millis(60),
        }
    }

    fn command(&mut self, command: u8, value: u8) -> Result<(), Error> {
        self.transport.send_feature(&[COMMAND, command, value, 0, 0, 0])?;
        sleep(self.pause);
        Ok(())
    }

    fn block(&mut self) -> Result<Vec<u8>, Error> {
        let reports = match self.config {
            Some((report, _)) => vec![report],
            None => CONFIGS.to_vec(),
        };
        for _ in 0..3 {
            for &report in &reports {
                self.command(GET_CONFIG, 0)?;
                let Ok(mut block) = self.transport.read_feature(report) else {
                    continue;
                };
                if block.len() < *SIZES.start() || block[..2] != [report, GET_CONFIG] {
                    continue;
                }
                let size = if SIZES.contains(&block.len()) {
                    block.len()
                } else {
                    USUAL_SIZE
                };
                self.config = Some((report, size));
                block.truncate(size);
                return Ok(block);
            }
        }
        Err(silence())
    }

    fn debounce(&mut self) -> Result<u8, Error> {
        self.command(DEBOUNCE, 0)?;
        let answer = self.transport.read_feature(COMMAND)?;
        if answer.len() < 3 || answer[..2] != [COMMAND, DEBOUNCE] {
            return Err(silence());
        }
        Ok(answer[2])
    }
}

impl<T: Transport + Send> Link for ModelO<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match place {
            CONFIG => {
                let block = self.block()?;
                if block.len() != len {
                    return Err(Error::Malformed("the mouse's settings changed size"));
                }
                Ok(block)
            }
            CLICKS => Ok(vec![self.debounce()?]),
            _ => Err(Error::Refused("this is never asked to this mouse".to_owned())),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        match (place, self.config) {
            (CONFIG, Some((report, size))) if bytes.len() == size && bytes[0] == report => {
                let mut frame = bytes.to_vec();
                frame[3] = (size - 8) as u8;
                self.transport.send_feature(&frame)?;
                sleep(self.pause * 5);
                Ok(())
            }
            (CLICKS, _) => self.command(DEBOUNCE, bytes[0]),
            _ => Err(Error::Refused("this place is never written on this mouse".to_owned())),
        }
    }
}

pub fn connect<T: Transport + Send + 'static>(
    mut link: ModelO<T>,
    vendor: u16,
    product: u16,
) -> Result<SmallMouse, Error> {
    let block = link.block()?;
    let mut fields = block_fields(&block);
    // Not all answer that one.
    if link.debounce().is_ok_and(|halves| (2..=8).contains(&halves)) {
        fields.push(Field::range("debounce", (CLICKS, 1), 0, (4, 16, 2), 2));
    }
    let layout = Layout {
        maker: "Glorious",
        name: model_o(vendor, product).unwrap_or("mouse").to_owned(),
        fields,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// The highest DPI, and the DPI that 0 means.
fn sensor(number: u8) -> Option<(i32, i32)> {
    Some(match number {
        0x06 => (12_000, 100),
        0x08 => (7_200, 0),
        0x0E => (10_200, 100),
        0x0F => (16_000, 0),
        _ => return None,
    })
}

fn block_fields(block: &[u8]) -> Vec<Field> {
    let whole = (CONFIG, block.len());
    let mut fields = Vec::new();
    let used = (!block[UNUSED]).trailing_ones() as usize;
    // The steps are kept in order: a hole among them is not something Rigsapp writes.
    let is_plain = block[UNUSED].count_zeros() as usize == used && (1..=MOST_STEPS).contains(&used);
    let stride = if block[RATE] & HAS_Y == 0 { 1 } else { 2 };
    if let (Some((max, zero)), true) = (sensor(block[SENSOR]), is_plain) {
        fields.push(Field::new(
            DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: MOST_STEPS as i32,
                step: 1,
            },
            whole,
            |bytes| Some((!bytes[UNUSED]).trailing_ones() as i32),
            move |bytes, steps| {
                let steps = usize::try_from(steps).ok()?;
                let before = ((!bytes[UNUSED]).trailing_ones() as usize).clamp(1, MOST_STEPS);
                fill(bytes, (DPI, stride), before, steps);
                bytes[UNUSED] = 0xFFu8 << steps;
                bytes[STEPS] = bytes[STEPS] & 0xF0 | steps as u8;
                Some(())
            },
        ));
        fields.push(Field::new(
            DPI_ACTIVE,
            OptionKind::Choice((1..=MOST_STEPS as i32).collect()),
            whole,
            |bytes| Some(i32::from(bytes[STEPS] >> 4)),
            |bytes, step| {
                bytes[STEPS] = bytes[STEPS] & 0x0F | (step as u8) << 4;
                Some(())
            },
        ));
        for index in 0..MOST_STEPS {
            let at = DPI + stride * index;
            fields.push(Field::new(
                format!("{DPI_STEP}{}", index + 1),
                OptionKind::Range {
                    min: 400,
                    max,
                    step: 100,
                },
                whole,
                move |bytes| Some(i32::from(bytes[at]) * 100 + zero),
                move |bytes, dpi| {
                    let value = u8::try_from((dpi - zero) / 100).ok()?;
                    if stride == 2 && bytes[at] == bytes[at + 1] {
                        bytes[at + 1] = value;
                    }
                    bytes[at] = value;
                    Some(())
                },
            ));
            let at = COLOURS + 3 * index;
            // Blue comes before green.
            fields.push(Field::colour_as(
                format!("{DPI_COLOUR}{}", index + 1),
                whole,
                [at, at + 2, at + 1],
            ));
        }
    }
    let rates = [(1, 125), (2, 250), (3, 500), (4, 1000)];
    fields.push(Field::new(
        "report-rate",
        OptionKind::Choice(rates.iter().map(|(_, rate)| *rate).collect()),
        whole,
        move |bytes| super::field::value_of(&rates, bytes[RATE] & 0x0F),
        move |bytes, rate| {
            bytes[RATE] = bytes[RATE] & 0xF0 | super::field::code_of(&rates, rate)?;
            Some(())
        },
    ));
    if block[EFFECT] != 0xFF && block.len() > BREATHING + 3 {
        fields.push(Field::light(LIGHT, &[0, 1, 3, 0x0A], whole, light, set_light));
    }
    fields
}

/// Three speeds, the slowest first.
const PERIODS: [u16; 3] = [9000, 5000, 2500];

fn rgb(bytes: &[u8], at: usize) -> Rgb {
    Rgb::new(bytes[at], bytes[at + 2], bytes[at + 1])
}

/// Brightness by quarters in the high half, speed in the low one.
fn pace(byte: u8) -> Option<(u16, Brightness)> {
    let period = PERIODS[usize::from(byte & 0x0F).clamp(1, 3) - 1];
    Some((period, Brightness::percent((byte >> 4).clamp(1, 4) * 25)?))
}

fn light(bytes: &[u8]) -> Option<LedEffect> {
    Some(match bytes[EFFECT] {
        0 => LedEffect::Off,
        1 => {
            let (period_ms, brightness) = pace(bytes[RAINBOW])?;
            LedEffect::Cycle { period_ms, brightness }
        }
        2 => LedEffect::Fixed {
            color: rgb(bytes, FIXED + 1),
        },
        0x0A => {
            let (period_ms, brightness) = pace(bytes[BREATHING])?;
            LedEffect::Breathing {
                color: rgb(bytes, BREATHING + 1),
                period_ms,
                brightness,
            }
        }
        // The maker's other effects.
        other => LedEffect::Unknown([other; 11]),
    })
}

fn set_light(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let byte = |period: u16, brightness: Brightness| {
        let speed = PERIODS.iter().rposition(|known| period <= *known).unwrap_or(0) as u8 + 1;
        brightness.value().div_ceil(25) << 4 | speed
    };
    let mut paint = |at: usize, color: Rgb| {
        let [red, green, blue] = color.to_bytes();
        bytes[at..at + 3].copy_from_slice(&[red, blue, green]);
    };
    match effect {
        LedEffect::Off => bytes[EFFECT] = 0,
        LedEffect::Fixed { color } => {
            paint(FIXED + 1, color);
            bytes[EFFECT] = 2;
            bytes[FIXED] = 0x40;
        }
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => {
            paint(BREATHING + 1, color);
            bytes[EFFECT] = 0x0A;
            bytes[BREATHING] = byte(period_ms, brightness);
        }
        LedEffect::Cycle { period_ms, brightness } => {
            bytes[EFFECT] = 1;
            bytes[RAINBOW] = byte(period_ms, brightness);
        }
        LedEffect::Unknown(_) => return None,
    }
    Some(())
}

/// The Model I.
pub const I_USAGE: (u16, u16) = (0xFF01, 2);
const I_COMMAND: u8 = 0xA1;
const I_COMMAND_LEN: usize = 64;
const I_BLOCK: u8 = 0xA0;
const I_BLOCK_LEN: usize = 1041;
pub const I_REPORTS: &[u8] = &[I_COMMAND, I_BLOCK];

/// Places: where they are in the block, besides the profile in use.
const I_PROFILE: u32 = 0;
const I_SPEED: u32 = 17;
const I_SPEED_LEN: usize = 49;
const I_LIGHT: u32 = 147;
const I_LIGHT_LEN: usize = 45;

/// In [`I_SPEED`].
const I_DPI: usize = 6;
const I_DPI_END: usize = I_DPI + 4 * MOST_STEPS;
const I_COLOURS: usize = 31;

pub struct ModelI<T: Transport> {
    transport: T,
    pause: Duration,
}

impl<T: Transport> ModelI<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            pause: Duration::from_millis(80),
        }
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), Error> {
        self.transport.send_feature(frame)?;
        sleep(self.pause);
        Ok(())
    }

    fn command(&mut self, group: u8, operation: u8, profile: u8) -> Result<(), Error> {
        let mut frame = [0; I_COMMAND_LEN];
        frame[..3].copy_from_slice(&[I_COMMAND, group, operation]);
        frame[5] = profile;
        self.send(&frame)
    }

    fn answer(&mut self, report: u8, len: usize) -> Result<Vec<u8>, Error> {
        for _ in 0..4 {
            let answer = self.transport.read_feature(report)?;
            if answer.len() >= len && matches!(answer[0], I_COMMAND | I_BLOCK) && answer[1] == 1 {
                return Ok(answer);
            }
            sleep(self.pause);
        }
        Err(silence())
    }

    fn profile(&mut self) -> Result<u8, Error> {
        self.command(0x0B, 3, 0)?;
        let profile = self.answer(I_COMMAND, I_COMMAND_LEN)?[16];
        if (1..=3).contains(&profile) {
            Ok(profile)
        } else {
            Err(Error::Malformed("the mouse's profile makes no sense"))
        }
    }

    fn block(&mut self) -> Result<Vec<u8>, Error> {
        let profile = self.profile()?;
        for _ in 0..4 {
            self.command(0x0B, 7, profile)?;
            let block = self.answer(I_BLOCK, I_BLOCK_LEN)?;
            // It may answer an empty block just after a change.
            if block[16] == profile && block[21] != 0 {
                return Ok(block);
            }
            sleep(self.pause * 3);
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for ModelI<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        Ok(self.read_all(&[(place, len)])?.remove(0))
    }

    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        if let [(I_PROFILE, _)] = places {
            return Ok(vec![vec![self.profile()?]]);
        }
        let block = self.block()?;
        let read = places.iter().map(|&(place, len)| match place {
            I_PROFILE => vec![block[16]],
            place => block[place as usize..][..len].to_vec(),
        });
        Ok(read.collect())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        match place {
            I_PROFILE => self.command(0x0B, 4, bytes[0])?,
            I_SPEED => {
                let mut frame = vec![0; I_BLOCK_LEN];
                frame[..3].copy_from_slice(&[I_BLOCK, 0x0D, 0x1F]);
                frame[5] = self.profile()?;
                frame[16..16 + I_DPI_END].copy_from_slice(&bytes[..I_DPI_END]);
                for step in 0..MOST_STEPS {
                    let colour = &bytes[I_COLOURS + 3 * step..][..3];
                    frame[50 + 5 * step..][..3].copy_from_slice(colour);
                    frame[53 + 5 * step..][..2].copy_from_slice(&[1, step as u8 + 1]);
                }
                self.send(&frame)?;
            }
            I_LIGHT => {
                let mut frame = [0; I_COMMAND_LEN];
                frame[..2].copy_from_slice(&[I_COMMAND, 0x0C]);
                frame[5] = self.profile()?;
                frame[16..16 + I_LIGHT_LEN].copy_from_slice(bytes);
                self.send(&frame)?;
            }
            _ => return Err(Error::Refused("this place is never written on this mouse".to_owned())),
        }
        sleep(self.pause * 3);
        Ok(())
    }
}

pub fn connect_i<T: Transport + Send + 'static>(mut link: ModelI<T>) -> Result<SmallMouse, Error> {
    link.profile()?;
    let speed = (I_SPEED, I_SPEED_LEN);
    let mut fields = vec![Field::codes(PROFILE, (I_PROFILE, 1), 0, &[(1, 1), (2, 2), (3, 3)])];
    fields.extend(
        super::field::Steps {
            whole: speed,
            count: 4,
            first: I_DPI,
            stride: 4,
            x: 0,
            has_y: true,
            is_big_endian: false,
            most: MOST_STEPS,
            range: (100, 19_000, 50),
        }
        .fields(),
    );
    let numbers: Vec<(u8, i32)> = (1..=MOST_STEPS as u8).map(|step| (step, step.into())).collect();
    fields.push(Field::codes(DPI_ACTIVE, speed, 5, &numbers));
    for step in 0..MOST_STEPS {
        let at = I_COLOURS + 3 * step;
        fields.push(Field::colour_as(
            format!("{DPI_COLOUR}{}", step + 1),
            speed,
            [at, at + 1, at + 2],
        ));
    }
    fields.push(Field::codes(
        "report-rate",
        speed,
        0,
        &[(8, 125), (4, 250), (2, 500), (1, 1000)],
    ));
    fields.push(Field::range("debounce", speed, 1, (0, 16, 2), 1));
    fields.push(Field::switch("angle-snapping", speed, 2));
    fields.push(Field::codes("lift-off-mm", speed, 3, &[(0, 10), (1, 20)]));
    fields.push(
        Field::light(LIGHT, &[0, 1, 3, 0x0A], (I_LIGHT, I_LIGHT_LEN), light_i, set_light_i)
            // Another layout than the known one.
            .only_if(|bytes| bytes[41] == 0 && bytes[40] <= 100 && bytes[42] <= 100),
    );
    let layout = Layout {
        maker: "Glorious",
        name: "Model I".to_owned(),
        fields,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// The speed goes from 0 to 100.
const I_SLOWEST: i32 = 10_000;
const I_FASTEST: i32 = 1_000;

fn light_i(bytes: &[u8]) -> Option<LedEffect> {
    let color = Rgb::new(bytes[1], bytes[2], bytes[3]);
    let brightness = Brightness::percent(bytes[40].max(1))?;
    let period_ms = (I_SLOWEST - i32::from(bytes[42]) * (I_SLOWEST - I_FASTEST) / 100) as u16;
    Some(match bytes[0] {
        0 => LedEffect::Off,
        1 => LedEffect::Fixed { color },
        4 => LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        },
        16 => LedEffect::Cycle { period_ms, brightness },
        other => LedEffect::Unknown([other; 11]),
    })
}

fn set_light_i(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let (number, colour, pace) = match effect {
        LedEffect::Off => (0, None, None),
        LedEffect::Fixed { color } => (1, Some(color), None),
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => (4, Some(color), Some((period_ms, brightness))),
        LedEffect::Cycle { period_ms, brightness } => (16, None, Some((period_ms, brightness))),
        LedEffect::Unknown(_) => return None,
    };
    bytes[0] = number;
    if let Some(colour) = colour {
        bytes[1..4].copy_from_slice(&colour.to_bytes());
    }
    if let Some((period, brightness)) = pace {
        bytes[40] = brightness.value();
        let period = i32::from(period).clamp(I_FASTEST, I_SLOWEST);
        bytes[42] = ((I_SLOWEST - period) * 100 / (I_SLOWEST - I_FASTEST)) as u8;
    } else if number == 1 && bytes[40] == 0 {
        bytes[40] = 100;
    }
    if number == 16 {
        bytes[44] = bytes[44].clamp(1, 7);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    fn answer_o((block, debounce): &mut (Vec<u8>, u8), report: &[u8]) -> Option<Vec<u8>> {
        match report[..3] {
            [COMMAND, GET_CONFIG, _] => {
                let mut answer = block.clone();
                answer.resize(520, 0);
                Some(answer)
            }
            [COMMAND, DEBOUNCE, 0] => Some(vec![COMMAND, DEBOUNCE, *debounce, 0, 0, 0]),
            [COMMAND, DEBOUNCE, value] => {
                *debounce = value;
                None
            }
            [4, ..] => {
                assert_eq!((report.len(), report[3]), (131, 123));
                block[SENSOR..].copy_from_slice(&report[SENSOR..]);
                None
            }
            _ => panic!("{report:02X?}"),
        }
    }

    #[test]
    fn a_model_o_is_read_and_changed() {
        let mut block = vec![0; 131];
        block[..2].copy_from_slice(&[4, GET_CONFIG]);
        block[SENSOR..DPI].copy_from_slice(&[6, 4, 0x24, 0xF0]);
        block[DPI..DPI + 4].copy_from_slice(&[3, 7, 15, 31]);
        block[EFFECT] = 1;
        block[RAINBOW] = 0x42;
        let fake = Answering::new((block.clone(), 5), answer_o);
        let mut link = ModelO::new(fake.clone());
        link.pause = Duration::ZERO;
        let mut mouse = connect(link, SINOWEALTH, 0x36).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            (DPI_STEPS, 4),
            (DPI_ACTIVE, 2),
            ("dpi-step-1", 400),
            ("dpi-step-4", 3200),
            ("report-rate", 1000),
            ("debounce", 10),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert!(matches!(
            options.iter().find(|option| option.id == LIGHT).unwrap().value,
            OptionValue::Light(LedEffect::Cycle { period_ms: 5000, .. })
        ));
        for (id, value) in [
            (DPI_STEPS, 5),
            ("dpi-step-5", 12_000),
            ("report-rate", 500),
            ("debounce", 4),
        ] {
            mouse.set_option(id, value.into()).unwrap();
        }
        let color = Rgb::new(1, 2, 3);
        mouse
            .set_option(LIGHT, OptionValue::Light(LedEffect::Fixed { color }))
            .unwrap();
        let state = fake.state();
        block[STEPS] = 0x25;
        block[UNUSED] = 0xE0;
        block[DPI + 4] = 119;
        block[RATE] = 3;
        block[EFFECT] = 2;
        block[FIXED..FIXED + 4].copy_from_slice(&[0x40, 1, 3, 2]);
        assert_eq!(*state, (block, 2));
    }

    struct Three {
        profile: u8,
        block: Vec<u8>,
    }

    fn answer_i(mouse: &mut Three, report: &[u8]) -> Option<Vec<u8>> {
        let mut reply = vec![0; 64];
        reply[..2].copy_from_slice(&[I_COMMAND, 1]);
        match report[..3] {
            [I_COMMAND, 0x0B, 3] => reply[16] = mouse.profile,
            [I_COMMAND, 0x0B, 4] => mouse.profile = report[5],
            [I_COMMAND, 0x0B, 7] => {
                reply = mouse.block.clone();
                reply[16] = report[5];
            }
            [I_COMMAND, 0x0C, 0] => mouse.block[147..192].copy_from_slice(&report[16..61]),
            [I_BLOCK, 0x0D, 0x1F] => {
                assert_eq!(report[5], mouse.profile);
                mouse.block[17..47].copy_from_slice(&report[16..46]);
                for step in 0..6 {
                    assert_eq!(report[53 + 5 * step..][..2], [1, step as u8 + 1]);
                    mouse.block[48 + 3 * step..][..3].copy_from_slice(&report[50 + 5 * step..][..3]);
                }
            }
            _ => panic!("{:02X?}", &report[..8]),
        }
        Some(reply)
    }

    #[test]
    fn a_model_i_is_read_and_changed() {
        let mut block = vec![0; I_BLOCK_LEN];
        block[..2].copy_from_slice(&[I_BLOCK, 1]);
        block[17..23].copy_from_slice(&[1, 10, 0, 0, 2, 1]);
        for step in 0..2 {
            block[23 + 4 * step..][..4].copy_from_slice(&[0x20, 3, 0x20, 3]);
        }
        block[147] = 16;
        block[187] = 80;
        let fake = Answering::new(Three { profile: 2, block }, answer_i);
        let mut link = ModelI::new(fake.clone());
        link.pause = Duration::ZERO;
        let mut mouse = connect_i(link).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            (PROFILE, 2),
            (DPI_STEPS, 2),
            (DPI_ACTIVE, 1),
            ("dpi-step-2", 800),
            ("debounce", 10),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        for (id, value) in [("dpi-step-2", 1600), (DPI_ACTIVE, 2), ("lift-off-mm", 20), (PROFILE, 3)] {
            mouse.set_option(id, value.into()).unwrap();
        }
        let color = Rgb::new(1, 2, 3);
        let effect = LedEffect::Fixed { color };
        mouse.set_option("dpi-colour-2", OptionValue::Light(effect)).unwrap();
        mouse.set_option(LIGHT, OptionValue::Light(effect)).unwrap();
        let state = fake.state();
        assert_eq!(state.profile, 3);
        assert_eq!(
            state.block[17..31],
            [1, 10, 0, 1, 2, 2, 0x20, 3, 0x20, 3, 0x40, 6, 0x40, 6]
        );
        assert_eq!(
            (&state.block[51..54], &state.block[147..151]),
            (&[1, 2, 3][..], &[1, 1, 2, 3][..])
        );
    }
}
