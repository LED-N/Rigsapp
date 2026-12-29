//! Redragon's M690 Pro and M910-KS, with a SinoWealth chip. A command goes in feature report 5,
//! and a block of the memory comes back in feature report 8: the settings, or the buttons. Both
//! are written together, whole, as the maker's program does.

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, left, role};
use super::field::{Field, code_of, dpi_from, kind_of, period_of, speed_of, value_of};
use super::{DPI_ACTIVE, DPI_COLOUR, DPI_STEP, LIGHT, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const SINOWEALTH: u16 = 0x258A;
pub const USAGE: (u16, u16) = (0xFF00, 1);
pub const REPORTS: &[u8] = &[COMMAND, BLOCK];
const CABLE: u16 = 0x002E;
const RECEIVER: u16 = 0x002F;

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == SINOWEALTH && matches!(product, CABLE | RECEIVER)
}

const COMMAND: u8 = 5;
const COMMAND_LEN: usize = 8;
const BLOCK: u8 = 8;
const BLOCK_LEN: usize = 520;

const IDENTITY: u8 = 0x01;
const LINKED: u8 = 0x80;
const STATUS: u8 = 0x90;

/// The two blocks: their command through the cable, to which the receiver adds [`FAR`].
const SETTINGS: u32 = 0x11;
const BUTTONS: u32 = 0x12;
const FAR: u8 = 0x10;
const SETTINGS_LEN: usize = 154;
const BUTTONS_LEN: usize = 88;
const HEADER: usize = 8;
/// Ends a block.
const END: u8 = 0xA5;
/// Where the settings say that they are these mice's: other makers use the same numbers.
const MODEL: usize = 9;
const M690: u8 = 0x13;

pub struct M690Pro<T: Transport> {
    transport: T,
    is_far: bool,
    settle: Duration,
}

impl<T: Transport> M690Pro<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            is_far: product == RECEIVER,
            settle: Duration::from_millis(60),
        }
    }

    fn command(&mut self, command: u8) -> Result<(), Error> {
        let mut frame = [0; COMMAND_LEN];
        frame[..2].copy_from_slice(&[COMMAND, command]);
        self.transport.send_feature(&frame)?;
        sleep(self.settle);
        Ok(())
    }

    fn ask(&mut self, command: u8) -> Result<Vec<u8>, Error> {
        self.command(command)?;
        let answer = self.transport.read_feature(COMMAND)?;
        if answer.len() < 6 || answer[..2] != [COMMAND, command] {
            return Err(silence());
        }
        Ok(answer)
    }

    /// The receiver answers for a mouse that sleeps, with what it last knew.
    fn wake(&mut self) -> Result<(), Error> {
        if self.is_far && self.ask(LINKED)?[2] != 1 {
            return Err(silence());
        }
        Ok(())
    }

    fn block(&mut self, place: u32) -> Result<Vec<u8>, Error> {
        let (command, len) = match place {
            SETTINGS => (0x11, SETTINGS_LEN),
            BUTTONS => (0x12, BUTTONS_LEN),
            _ => return Err(Error::Refused("this is not one of its blocks".to_owned())),
        };
        let command = if self.is_far { command + FAR } else { command };
        for attempt in 0..3 {
            if attempt > 0 {
                sleep(self.settle * 2);
            }
            self.command(command)?;
            let mut block = self.transport.read_feature(BLOCK)?;
            if block.len() < len || block[..2] != [BLOCK, command] {
                continue;
            }
            block.truncate(len);
            if place == SETTINGS && block[len - 2] != END {
                continue;
            }
            if place == SETTINGS && block[MODEL] != M690 {
                return Err(Error::Refused("another mouse with the same number".to_owned()));
            }
            return Ok(block);
        }
        Err(silence())
    }

    fn put(&mut self, block: &[u8]) -> Result<(), Error> {
        let mut report = block.to_vec();
        report[3] = (block.len() - HEADER) as u8;
        if block.len() == BUTTONS_LEN {
            report.push(END);
        }
        report.resize(BLOCK_LEN, 0);
        self.transport.send_feature(&report)?;
        sleep(self.settle * 4);
        Ok(())
    }
}

impl<T: Transport + Send> Link for M690Pro<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        self.wake()?;
        self.block(place).map(|mut block| {
            block.truncate(len);
            block
        })
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        self.wake()?;
        let mut settings = self.block(SETTINGS)?;
        let mut buttons = self.block(BUTTONS)?;
        let block = match place {
            SETTINGS => &mut settings,
            _ => &mut buttons,
        };
        if block.len() != bytes.len() || block[..HEADER] != bytes[..HEADER] {
            return Err(Error::Refused("this is not one of its blocks".to_owned()));
        }
        block.copy_from_slice(bytes);
        self.put(&settings)?;
        self.put(&buttons)
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.wake()?;
        let answer = self.ask(STATUS)?;
        let (state, value) = (answer[2], answer[3]);
        let (level, charging) = match (state & 1 != 0, value) {
            (true, 0..=100) => (BatteryLevel::Percent(value), Charging::Discharging),
            (false, 1) => (BatteryLevel::Unknown, Charging::Charging),
            (false, 2) => (BatteryLevel::Percent(100), Charging::Full),
            _ => (BatteryLevel::Unknown, Charging::Unknown(value)),
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level,
            charging,
            raw: [state, value, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: M690Pro<T>) -> Result<SmallMouse, Error> {
    link.wake()?;
    let settings = link.block(SETTINGS)?;
    let is_m910 = link.ask(IDENTITY).is_ok_and(|answer| answer[2..6] == *b"2876");
    let steps = usize::from(settings[STEPS] & 0x0F).clamp(1, 6);
    let layout = Layout {
        maker: "Redragon",
        name: if is_m910 { "M910-KS" } else { "M690 Pro" }.to_owned(),
        fields: fields(is_m910, steps),
        buttons: Some(Buttons {
            list: buttons(),
            decode,
            encode,
        }),
        has_battery: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// In the order of their numbers, from 1.
#[rustfmt::skip]
const DPI: [i32; 24] = [
    250, 500, 800, 1000, 1200, 1500, 1750, 2000, 2250, 2400, 2750, 3000, 3200, 3500, 3750, 4000, 4500, 5000,
    5500, 6000, 6500, 7000, 7500, 8000,
];

fn dpi_table(is_m910: bool) -> Vec<(i32, u16)> {
    let known = |dpi| match dpi {
        800 if is_m910 => 750,
        3200 if is_m910 => 3250,
        dpi => dpi,
    };
    DPI.into_iter().map(known).zip(1..).collect()
}

const RATE: usize = 0x0A;
/// The step in use, from 1, then how many there are.
const STEPS: usize = 0x0B;
const STEP: usize = 0x0D;
const STEP_COLOUR: usize = 0x2D;
const EFFECT: usize = 0x45;
/// How bright each effect is, then its speed or the number of its colour.
const CYCLE: usize = 0x46;
const STEADY: usize = 0x48;
const COLOURS: usize = 0x66;
const COLOUR_COUNT: usize = 7;

const RATES: [(u8, i32); 4] = [(1, 125), (2, 250), (3, 500), (4, 1000)];
const WHOLE: (u32, usize) = (SETTINGS, SETTINGS_LEN);

fn fields(is_m910: bool, steps: usize) -> Vec<Field> {
    let numbers: Vec<(u8, i32)> = (1..=steps as u8).map(|step| (step, step.into())).collect();
    let active = numbers.clone();
    let mut fields = vec![
        Field::new(
            "report-rate",
            kind_of(&RATES),
            WHOLE,
            |bytes| value_of(&RATES, bytes[RATE] & 0x0F),
            |bytes, rate| {
                bytes[RATE] = bytes[RATE] & 0xF0 | code_of(&RATES, rate)?;
                Some(())
            },
        ),
        Field::new(
            DPI_ACTIVE,
            kind_of(&numbers),
            WHOLE,
            move |bytes| value_of(&active, bytes[STEPS] >> 4),
            move |bytes, step| {
                bytes[STEPS] = bytes[STEPS] & 0x0F | code_of(&numbers, step)? << 4;
                Some(())
            },
        ),
    ];
    let table = dpi_table(is_m910);
    fields.extend((0..steps).map(|index| {
        let at = STEP + 2 * index;
        dpi_from(
            format!("{DPI_STEP}{}", index + 1),
            WHOLE,
            table.clone(),
            50,
            move |bytes| Some(bytes[at].into()),
            move |bytes, code| {
                bytes[at] = code as u8;
                Some(())
            },
        )
    }));
    fields.extend((0..steps).map(|index| {
        let at = STEP_COLOUR + 3 * index;
        Field::colour_as(format!("{DPI_COLOUR}{}", index + 1), WHOLE, [at, at + 1, at + 2])
    }));
    fields.push(Field::light(LIGHT, &[0, 1, 3], WHOLE, light, set_light));
    fields
}

/// Four levels and five speeds.
fn level_of(brightness: Brightness) -> u8 {
    brightness.value().div_ceil(25).clamp(1, 4)
}

fn light(bytes: &[u8]) -> Option<LedEffect> {
    let split = |at: usize| (bytes[at] >> 4, usize::from(bytes[at] & 0x0F));
    Some(match bytes[EFFECT] {
        1 => {
            let (level, speed) = split(CYCLE);
            LedEffect::Cycle {
                period_ms: period_of(speed, 5),
                brightness: Brightness::percent(25 * level.clamp(1, 4))?,
            }
        }
        2 => {
            let (level, colour) = split(STEADY);
            if level == 0 {
                return Some(LedEffect::Off);
            }
            let at = COLOURS + 3 * colour.min(COLOUR_COUNT - 1);
            LedEffect::Fixed {
                color: Rgb::new(bytes[at], bytes[at + 1], bytes[at + 2]),
            }
        }
        // 3 breathes in colours of its own.
        other => LedEffect::Unknown([other; 11]),
    })
}

fn set_light(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let (number, at, byte) = match effect {
        LedEffect::Off => (2, STEADY, bytes[STEADY] & 0x0F),
        LedEffect::Fixed { color } => {
            let colour = usize::from(bytes[STEADY] & 0x0F).min(COLOUR_COUNT - 1);
            let at = COLOURS + 3 * colour;
            bytes[at..at + 3].copy_from_slice(&color.to_bytes());
            // As bright as it was, unless it was dark.
            let level = match bytes[STEADY] >> 4 {
                level @ 1..=4 => level,
                _ => 4,
            };
            (2, STEADY, level << 4 | colour as u8)
        }
        LedEffect::Cycle { period_ms, brightness } => {
            (1, CYCLE, level_of(brightness) << 4 | speed_of(period_ms, 5) as u8)
        }
        _ => return None,
    };
    bytes[EFFECT] = number;
    bytes[at] = byte;
    Some(())
}

/// Not the one that clicks three times: Rigsapp could not give it back.
fn buttons() -> Vec<Button> {
    [
        (1, role::LEFT, Remap::Mouse(1)),
        (2, role::RIGHT, Remap::Mouse(2)),
        (3, role::MIDDLE, Remap::Mouse(3)),
        (4, role::BACK, Remap::Mouse(4)),
        (5, role::FORWARD, Remap::Mouse(5)),
        (6, role::DPI_UP, Remap::Special(Special::DpiUp)),
        (7, role::DPI_DOWN, Remap::Special(Special::DpiDown)),
    ]
    .into_iter()
    .map(|(slot, role, own)| Button {
        role,
        place: BUTTONS,
        len: BUTTONS_LEN,
        at: HEADER + 4 * (slot - 1),
        own,
    })
    .collect()
}

const CLICKS: [(u8, i32); 5] = [(1, 1), (2, 2), (4, 3), (8, 4), (0x10, 5)];

/// The media keys it knows: one bit each, in three bytes.
const MEDIA: [(u16, usize, u8); 18] = [
    (0xB5, 0, 0),
    (0xB6, 0, 1),
    (0xB7, 0, 2),
    (0xCD, 0, 3),
    (0xE2, 0, 4),
    (0xE9, 0, 6),
    (0xEA, 0, 7),
    (0x183, 1, 0),
    (0x194, 1, 1),
    (0x18A, 1, 4),
    (0x192, 1, 5),
    (0x221, 2, 0),
    (0x223, 2, 1),
    (0x224, 2, 2),
    (0x225, 2, 3),
    (0x226, 2, 4),
    (0x227, 2, 5),
    (0x22A, 2, 6),
];

fn decode(bytes: &[u8]) -> Option<Remap> {
    Some(match *bytes.get(..4)? {
        [0x11, click, 0, 0] => Remap::Mouse(value_of(&CLICKS, click)? as u8),
        [0x41, 1, 0, 0] => Remap::Special(Special::DpiUp),
        [0x41, 2, 0, 0] => Remap::Special(Special::DpiDown),
        [0x50, 1, 0, 0] => Remap::Nothing,
        [0x21, modifiers, usage, 0] => Remap::Key { usage, modifiers },
        [0x22, ..] => {
            let is_it = |&&(usage, ..): &&(u16, usize, u8)| encode(Remap::Media(usage)).as_deref() == Some(&bytes[..4]);
            Remap::Media(MEDIA.iter().find(is_it)?.0)
        }
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    Some(match job {
        Remap::Mouse(button) => vec![0x11, code_of(&CLICKS, button.into())?, 0, 0],
        Remap::Special(Special::DpiUp) => vec![0x41, 1, 0, 0],
        Remap::Special(Special::DpiDown) => vec![0x41, 2, 0, 0],
        Remap::Special(_) => return None,
        Remap::Nothing => vec![0x50, 1, 0, 0],
        Remap::Key { usage, modifiers } => vec![0x21, left(modifiers), usage, 0],
        Remap::Media(usage) => {
            let (_, byte, bit) = MEDIA.iter().find(|(known, ..)| *known == usage)?;
            let mut record = vec![0x22, 0, 0, 0];
            record[1 + byte] = 1 << bit;
            record
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::{is_silence, number_of};
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Mouse {
        settings: Vec<u8>,
        buttons: Vec<u8>,
        is_awake: bool,
        /// Which blocks were written.
        written: Vec<u8>,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        if report[0] == BLOCK {
            assert_eq!(report.len(), BLOCK_LEN);
            let block = if report[1] == 0x21 {
                &mut mouse.settings
            } else {
                assert_eq!(report[BUTTONS_LEN], END);
                &mut mouse.buttons
            };
            assert_eq!(usize::from(report[3]), block.len() - HEADER);
            let header = block[..HEADER].to_vec();
            let len = block.len();
            block.copy_from_slice(&report[..len]);
            block[..HEADER].copy_from_slice(&header);
            mouse.written.push(report[1]);
            return None;
        }
        assert_eq!((report[0], report.len()), (COMMAND, COMMAND_LEN));
        Some(match report[1] {
            IDENTITY => b"\x05\x012945\0\0".to_vec(),
            LINKED => vec![5, LINKED, mouse.is_awake.into(), 1, 0, 0, 0, 0],
            STATUS => vec![5, STATUS, 0x11, 77, 0, 0, 0, 0],
            0x21 => mouse.settings.clone(),
            0x22 => mouse.buttons.clone(),
            other => panic!("command {other:X} is never sent"),
        })
    }

    fn mouse() -> Answering<Mouse> {
        let mut settings = vec![0; SETTINGS_LEN];
        settings[..2].copy_from_slice(&[BLOCK, 0x21]);
        settings[MODEL] = M690;
        settings[RATE] = 0x13;
        settings[STEPS] = 0x25;
        for step in 0..6 {
            settings[STEP + 2 * step] = step as u8 + 1;
        }
        settings[EFFECT] = 2;
        settings[STEADY] = 0x21;
        settings[COLOURS + 3..COLOURS + 6].copy_from_slice(&[1, 2, 3]);
        settings[SETTINGS_LEN - 2] = END;
        let mut buttons = vec![0; BUTTONS_LEN];
        buttons[..2].copy_from_slice(&[BLOCK, 0x22]);
        for (slot, bit) in [1, 2, 4, 8, 16].into_iter().enumerate() {
            buttons[HEADER + 4 * slot..][..2].copy_from_slice(&[0x11, bit]);
        }
        Answering::new(
            Mouse {
                settings,
                buttons,
                is_awake: true,
                written: Vec::new(),
            },
            answer,
        )
    }

    fn link(fake: &Answering<Mouse>) -> M690Pro<Answering<Mouse>> {
        let mut link = M690Pro::new(fake.clone(), RECEIVER);
        link.settle = Duration::ZERO;
        link
    }

    #[test]
    fn the_mouse_is_read_and_changed() {
        let fake = mouse();
        let mut mouse = connect(link(&fake)).unwrap();
        assert_eq!(mouse.name(), "M690 Pro");
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(77));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        let expected = [("report-rate", 500), ("dpi-active", 2), ("dpi-step-5", 1200)];
        for (id, value) in expected {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert!(number_of(&options, "dpi-step-6").is_none());
        let light = options.iter().find(|option| option.id == LIGHT).unwrap().value;
        let color = Rgb::new(1, 2, 3);
        assert_eq!(light, OptionValue::Light(LedEffect::Fixed { color }));

        mouse.set_option("dpi-active", 5.into()).unwrap();
        mouse.set_option("report-rate", 1000.into()).unwrap();
        mouse.set_option(LIGHT, OptionValue::Light(LedEffect::Off)).unwrap();
        mouse.remap(role::BACK, Some(Remap::Media(0xE9))).unwrap();
        let state = fake.state();
        assert_eq!(state.written, [0x21, 0x22].repeat(4));
        assert_eq!(state.settings[RATE..=STEPS], [0x14, 0x55]);
        assert_eq!(state.settings[STEADY], 1);
        assert_eq!(state.buttons[20..24], [0x22, 0x40, 0, 0]);
    }

    #[test]
    fn a_mouse_asleep_or_another_one_is_left_alone() {
        let fake = mouse();
        let mut mouse = connect(link(&fake)).unwrap();
        fake.state().is_awake = false;
        let refused = mouse.set_option("report-rate", 125.into()).unwrap_err();
        assert!(is_silence(&refused) && fake.state().written.is_empty());
        fake.state().is_awake = true;
        fake.state().settings[MODEL] = 0x10;
        assert!(matches!(connect(link(&fake)), Err(Error::Refused(_))));
    }

    #[test]
    fn a_job_goes_back_and_forth() {
        for job in [
            Remap::Nothing,
            Remap::Mouse(5),
            Remap::Special(Special::DpiDown),
            Remap::Media(0x192),
            Remap::Key { usage: 4, modifiers: 3 },
        ] {
            assert_eq!(decode(&encode(job).unwrap()), Some(job));
        }
        assert_eq!(decode(&[0x31, 1, 0x32, 3]), None);
    }
}
