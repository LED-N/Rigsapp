//! The settings, as a new mouse has them until the user chooses.

use super::models::{Brightness, DpiLayout, Rate, Sleep};
use super::{BRIGHTNESS, Mouse, SLEEP, WIDE_BRIGHTNESS};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::transport::Transport;

const STEPS: &str = "dpi-steps";
const STEP: &str = "dpi-step-";
/// The step a mouse starts with.
const FIRST: &str = "dpi-first";
const RATE: &str = "report-rate";
const RADIO_RATE: &str = "wireless-rate";
const CABLE_RATE: &str = "wired-rate";
const LIGHT: &str = "brightness";
const DIM: &str = "lights-dim-seconds";
const ASLEEP: &str = "auto-sleep";
const EFFECT: &str = "light-effect";

const MOST_STEPS: i32 = 5;
const PERCENT: (i32, i32, i32) = (0, 100, 5);
/// Seconds; 0: never.
const DIM_AFTER: (i32, i32, i32) = (0, 1200, 30);
const FACTORY_DIM: i32 = 30;
const SLEEP_AFTER: (i32, i32, i32) = (0, 1200, 60);
const LATER_SLEEP: (i32, i32, i32) = (60, 1200, 60);
const FACTORY_SLEEP: i32 = 300;
/// `(number of the effect in the window's list, code)`: still, then breathing.
const EFFECTS: [(i32, u8); 2] = [(1001, 1), (1002, 3)];
/// Off, then the three levels of the lights without a colour.
const FOUR: [(i32, u8); 4] = [(0, 1), (33, 2), (67, 3), (100, 4)];
/// Of a Rival 5: `(percent, code)`.
const LEVELS: [(i32, u8); 5] = [(0, 0), (25, 0x0C), (50, 0x19), (75, 0x32), (100, 0x64)];

/// What one command sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Dpi,
    Rate,
    Light,
    Effect,
    Sleep,
}

fn group(id: &str) -> Group {
    match id {
        RATE | RADIO_RATE | CABLE_RATE => Group::Rate,
        LIGHT | DIM => Group::Light,
        ASLEEP => Group::Sleep,
        EFFECT => Group::Effect,
        _ => Group::Dpi,
    }
}

/// Whether this setting is one of the DPI steps: they go together.
pub fn is_dpi(id: &str) -> bool {
    group(id) == Group::Dpi
}

fn step_id(step: i32) -> String {
    format!("{STEP}{step}")
}

fn step_of(id: &str) -> Option<i32> {
    id.strip_prefix(STEP)?.parse().ok()
}

fn number(options: &[DeviceOption], id: &str) -> Option<i32> {
    options.iter().find(|option| option.id == id)?.value.number()
}

fn code(codes: &[(i32, u8)], value: Option<i32>) -> Result<u8, Error> {
    let known = codes.iter().find(|(number, _)| Some(*number) == value);
    known
        .map(|(_, code)| *code)
        .ok_or_else(|| Error::Refused("the mouse does not have this value".to_owned()))
}

fn rates(codes: &[(i32, u8)]) -> Vec<i32> {
    codes.iter().map(|(hertz, _)| *hertz).collect()
}

/// The step the mouse starts with, among `steps`.
fn first_step(steps: i32, chosen: i32) -> DeviceOption {
    DeviceOption::choice(FIRST, (1..=steps).collect::<Vec<_>>(), chosen.clamp(1, steps))
}

/// Milliseconds, the low byte first: three bytes hold the longest time.
fn milliseconds(seconds: i32) -> [u8; 3] {
    let [a, b, c, _] = (seconds * 1000).to_le_bytes();
    [a, b, c]
}

impl<T: Transport> Mouse<T> {
    /// Everything that can be set, as a new mouse has it; the DPI steps as they are, when it says.
    pub fn factory_options(&self) -> Vec<DeviceOption> {
        let model = self.model;
        let (steps, first): (Vec<i32>, i32) = match &self.told {
            Some(told) => (
                told.steps[..told.count].iter().map(|step| step.0.into()).collect(),
                i32::try_from(told.chosen + 1).unwrap_or(1),
            ),
            None => (model.dpi.factory.to_vec(), 1),
        };
        let range = model.dpi.sensor.range();
        let count = i32::try_from(steps.len()).unwrap_or(1);
        let mut options = Vec::new();
        let apart = matches!(model.dpi.layout, DpiLayout::Apart(_));
        if !apart {
            options.push(DeviceOption::range(STEPS, (1, MOST_STEPS, 1), count));
        }
        options.extend((1..).zip(&steps).map(|(step, &dpi)| {
            // One that is not a round number is shown as the nearest.
            let dpi = ((dpi + range.2 / 2) / range.2 * range.2).clamp(range.0, range.1);
            model.dpi.sensor.option(step_id(step), dpi)
        }));
        if !apart {
            options.push(first_step(count, first));
        }
        match model.rate {
            Rate::One { codes, .. } => options.push(DeviceOption::choice(RATE, rates(codes), 1000)),
            Rate::Two { radio, cable, .. } => {
                options.push(DeviceOption::choice(RADIO_RATE, rates(radio), 1000));
                options.push(DeviceOption::choice(CABLE_RATE, rates(cable), 1000));
            }
        }
        match model.brightness {
            Brightness::None => {}
            Brightness::Percent | Brightness::Wide => options.push(DeviceOption::range(LIGHT, PERCENT, 100)),
            Brightness::Four(_) => options.push(DeviceOption::choice(LIGHT, rates(&FOUR), 100)),
            Brightness::Levels => options.push(DeviceOption::range(LIGHT, (0, 100, 25), 100)),
            Brightness::AndDim => {
                options.push(DeviceOption::range(LIGHT, PERCENT, 100));
                options.push(DeviceOption::range(DIM, DIM_AFTER, FACTORY_DIM));
            }
        }
        if model.plain_effect.is_some() {
            options.push(DeviceOption::choice(EFFECT, rates(&EFFECTS), 1002));
        }
        match model.sleep {
            Sleep::None => {}
            Sleep::Milliseconds => options.push(DeviceOption::range(ASLEEP, SLEEP_AFTER, FACTORY_SLEEP)),
            Sleep::Seconds(_) => options.push(DeviceOption::range(ASLEEP, LATER_SLEEP, FACTORY_SLEEP)),
        }
        options
    }

    /// Changes a setting among `options`, which are all of them as they are, and tells the mouse.
    pub fn set_option(&mut self, options: &mut Vec<DeviceOption>, id: &str, value: OptionValue) -> Result<(), Error> {
        let mut new = options.clone();
        self.change(&mut new, id, value)?;
        self.tell_group(&new, group(id), step_of(id))?;
        *options = new;
        Ok(())
    }

    /// Gives `wanted` to a mouse that is as `options` say, each command once. Returns what it does
    /// not take, and why.
    pub fn give_options(
        &mut self,
        options: &mut Vec<DeviceOption>,
        wanted: &[(String, OptionValue)],
    ) -> Vec<(String, Error)> {
        let mut refused = Vec::new();
        // The number of steps makes the steps.
        let mut wanted: Vec<_> = wanted.iter().collect();
        wanted.sort_by_key(|(id, _)| id != STEPS);
        for now in [Group::Dpi, Group::Rate, Group::Light, Group::Effect, Group::Sleep] {
            let mut new = options.clone();
            let mut asked = Vec::new();
            for (id, value) in wanted.iter().filter(|(id, _)| group(id) == now) {
                match self.change(&mut new, id, *value) {
                    Ok(()) => asked.push(id),
                    Err(error) => refused.push((id.clone(), error)),
                }
            }
            if asked.is_empty() {
                continue;
            }
            match self.tell_group(&new, now, None) {
                Ok(()) => *options = new,
                Err(error) => refused.push((asked[0].clone(), error)),
            }
        }
        refused
    }

    fn change(&self, options: &mut Vec<DeviceOption>, id: &str, value: OptionValue) -> Result<(), Error> {
        let option = options.iter_mut().find(|option| option.id == id);
        let option = option.ok_or_else(|| Error::Refused(format!("this mouse has no \"{id}\"")))?;
        if !option.accepts(value) {
            return Err(Error::Refused(format!("the mouse does not take this for \"{id}\"")));
        }
        option.value = value;
        if let Some(steps) = value.number().filter(|_| id == STEPS) {
            self.resize_steps(options, steps);
        }
        Ok(())
    }

    fn resize_steps(&self, options: &mut Vec<DeviceOption>, steps: i32) {
        let old: Vec<i32> = (1..=MOST_STEPS)
            .map_while(|step| number(options, &step_id(step)))
            .collect();
        let first = number(options, FIRST).unwrap_or(1);
        let range = self.model.dpi.sensor.range();
        let factory = self.model.dpi.factory;
        options.retain(|option| step_of(&option.id).is_none() && option.id != FIRST);
        let mut new: Vec<i32> = Vec::new();
        for (place, step) in (1..=steps).enumerate() {
            let dpi = old.get(place).or(factory.get(place)).copied();
            // A step more: twice the one before.
            let dpi = dpi.unwrap_or_else(|| new.last().map_or(range.0, |last| (last * 2).min(range.1)));
            new.push(dpi);
            options.insert(place + 1, self.model.dpi.sensor.option(step_id(step), dpi));
        }
        options.insert(new.len() + 1, first_step(steps, first));
    }

    /// `tried`: the step to use now, for the user to feel it.
    fn tell_group(&mut self, options: &[DeviceOption], group: Group, tried: Option<i32>) -> Result<(), Error> {
        let percent = || number(options, LIGHT).unwrap_or(100);
        let packet = match group {
            Group::Dpi if matches!(self.model.dpi.layout, DpiLayout::Apart(_)) => {
                return self.tell_apart(options, tried);
            }
            Group::Effect => {
                let command = self.model.plain_effect.unwrap_or_default();
                [command, &[code(&EFFECTS, number(options, EFFECT))?]].concat()
            }
            Group::Dpi => self.dpi_packet(options, tried)?,
            Group::Rate => match self.model.rate {
                Rate::One { command, codes } => [command, &[code(codes, number(options, RATE))?]].concat(),
                Rate::Two { command, radio, cable } => {
                    let radio = code(radio, number(options, RADIO_RATE))?;
                    let cable = code(cable, number(options, CABLE_RATE))?;
                    [command, &[radio, cable]].concat()
                }
            },
            Group::Light => match self.model.brightness {
                Brightness::None => return Ok(()),
                Brightness::Four(commands) => {
                    let level = code(&FOUR, Some(percent()))?;
                    for command in commands {
                        self.tell(&[*command, &[level]].concat())?;
                    }
                    return Ok(());
                }
                Brightness::Percent => vec![BRIGHTNESS, percent().clamp(0, 100) as u8],
                Brightness::Levels => vec![BRIGHTNESS, code(&LEVELS, Some(percent()))?],
                Brightness::Wide => {
                    let [low, high, ..] = (percent() * 256 / 100).to_le_bytes();
                    vec![WIDE_BRIGHTNESS, low, high]
                }
                Brightness::AndDim => {
                    let level = (percent() * 15 + 50) / 100;
                    let dim = milliseconds(number(options, DIM).unwrap_or(FACTORY_DIM));
                    [&[BRIGHTNESS, level as u8, 1, 0, 0], &dim[..]].concat()
                }
            },
            Group::Sleep => {
                let after = number(options, ASLEEP).unwrap_or(FACTORY_SLEEP);
                match self.model.sleep {
                    Sleep::Seconds(command) => [command, &after.to_le_bytes()[..2]].concat(),
                    _ => [&[SLEEP], &milliseconds(after)[..]].concat(),
                }
            }
        };
        self.tell(&packet)
    }

    /// `only`: the step that changed.
    fn tell_apart(&mut self, options: &[DeviceOption], only: Option<i32>) -> Result<(), Error> {
        let dpi = &self.model.dpi;
        let DpiLayout::Apart(suffix) = dpi.layout else {
            return Ok(());
        };
        for (step, place) in (1..=MOST_STEPS).zip(dpi.first..) {
            let Some(value) = number(options, &step_id(step)) else {
                break;
            };
            if only.is_some_and(|only| only != step) {
                continue;
            }
            let code = dpi.sensor.code(value);
            let code = code.ok_or(Error::Malformed("a DPI the sensor does not have"))?;
            // All the codes of these mice fit in a byte.
            self.tell(&[dpi.command, &[place, code.to_le_bytes()[0]], suffix].concat())?;
        }
        Ok(())
    }

    fn dpi_packet(&self, options: &[DeviceOption], tried: Option<i32>) -> Result<Vec<u8>, Error> {
        let dpi = &self.model.dpi;
        let codes: Vec<u16> = (1..=MOST_STEPS)
            .map_while(|step| number(options, &step_id(step)))
            .map(|value| dpi.sensor.code(value))
            .collect::<Option<_>>()
            .ok_or(Error::Malformed("a DPI the sensor does not have"))?;
        let chosen = tried.or_else(|| number(options, FIRST)).unwrap_or(1);
        let chosen = u8::try_from(chosen - 1).unwrap_or(0) + dpi.first;
        let mut packet = dpi.command.to_vec();
        let count = codes.len() as u8;
        packet.extend(match dpi.layout {
            DpiLayout::Flags => [(1 << count) - 1, chosen],
            _ => [count, chosen],
        });
        // A code that has a byte fits in it.
        let byte = |code: &u16| code.to_le_bytes()[0];
        match dpi.layout {
            DpiLayout::Bytes => packet.extend(codes.iter().map(byte)),
            // Told one at a time.
            DpiLayout::Apart(_) => {}
            DpiLayout::Words | DpiLayout::Flags => packet.extend(codes.iter().flat_map(|code| code.to_le_bytes())),
            DpiLayout::Pairs => packet.extend(codes.iter().flat_map(|code| [byte(code); 2])),
            DpiLayout::Columns => {
                let mut column: Vec<u8> = codes.iter().map(byte).collect();
                column.resize(MOST_STEPS as usize, 0);
                packet.extend(column.repeat(2));
            }
            DpiLayout::Full(lifting) => {
                for place in 0..MOST_STEPS as usize {
                    let known = self.told.as_ref().map(|told| told.steps[place]);
                    // The places that are not used keep what they have, or the last step.
                    let last = codes.last().copied().unwrap_or(0);
                    let unused = known.map(|(x, y, _)| [x, y]);
                    let (x, y) = match (codes.get(place), unused) {
                        (Some(&code), _) => (code, code),
                        (None, Some([x, y])) => (x, y),
                        (None, None) => (last, last),
                    };
                    packet.extend(x.to_le_bytes());
                    packet.extend(y.to_le_bytes());
                    // Nothing documents how high a new mouse is lifted: 0 is what other programs send.
                    packet.extend(&known.map_or([0, 0], |(_, _, lifted)| lifted)[..lifting]);
                }
            }
        }
        Ok(packet)
    }
}
