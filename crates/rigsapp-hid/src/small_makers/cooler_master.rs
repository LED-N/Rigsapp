//! Cooler Master's cabled mice. A request is 64 bytes: read or write, then which block; the
//! answer repeats both. The speed, rate and clicks are only documented for the MM711, the lights
//! for all of them.

use std::time::Duration;

use super::field::{Field, degrees, fill, flag, period_of, speed_of};
use super::{DPI_ACTIVE, LIGHT, Layout, Link, SmallMouse, silence};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const COOLER_MASTER: u16 = 0x2516;
pub const USAGE: (u16, u16) = (0xFF00, 1);

/// A lamp and where its colour is in the zones' block.
type Zone = (&'static str, usize);

#[derive(Clone, Copy)]
struct Model {
    product: u16,
    name: &'static str,
    /// The block of its effects.
    effects: u8,
    zones: &'static [Zone],
    has_performance: bool,
}

const MODELS: [Model; 4] = [
    Model {
        product: 0x0101,
        name: "MM711",
        effects: 0x2B,
        zones: &[("wheel-light", 0), ("logo-light", 3)],
        has_performance: true,
    },
    Model {
        product: 0x0141,
        name: "MM720",
        effects: 0x2B,
        zones: &[("wheel-light", 0), ("logo-light", 3), ("buttons-light", 6)],
        has_performance: false,
    },
    Model {
        product: 0x0165,
        name: "MM730",
        effects: 0x2B,
        zones: &[("wheel-light", 0), ("logo-light", 3), ("buttons-light", 6)],
        has_performance: false,
    },
    Model {
        product: 0x0065,
        name: "MM530",
        effects: 0x2C,
        zones: &[("buttons-light", 0), ("logo-light", 3), ("wheel-light", 6)],
        has_performance: false,
    },
];

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == COOLER_MASTER && MODELS.iter().any(|model| model.product == product)
}

const REPORT_LEN: usize = 64;
const TIMEOUT: Duration = Duration::from_millis(500);

const READ: u8 = 0x52;
const WRITE: u8 = 0x51;
/// Lets the PC set it, then keeps what was set.
const HELLO: [u8; 2] = [0x41, 0x80];
const KEEP: [u8; 2] = [0x50, 0x55];

// The blocks.
const PERFORMANCE: u8 = 0x40;
const RATE: u8 = 0xF0;
const CLICKS: u8 = 0x10;
const MODE: u8 = 0x28;
const ZONES: u8 = 0xA8;
const BY_ZONE: u8 = 0x30;
/// Where what a block says starts.
const DATA: usize = 4;

const PERFORMANCE_BLOCK: (u32, usize) = (PERFORMANCE as u32, 27);
const RATE_BLOCK: (u32, usize) = (RATE as u32, 1);
const CLICKS_BLOCK: (u32, usize) = (CLICKS as u32, 13);
/// All the lights at once: the mode, its three effects, the colour of each zone.
const LIGHTS_BLOCK: (u32, usize) = (0x100, 1 + 3 * EFFECT_LEN + ZONES_LEN);
const EFFECT_LEN: usize = 9;
const ZONES_LEN: usize = 9;
const FIRST_ZONE: usize = 1 + 3 * EFFECT_LEN;

const STEADY: u8 = 0;
const BREATHING: u8 = 1;
const CYCLE: u8 = 2;
const CUSTOM: u8 = 0xB0;
const DARK: u8 = 0xFE;

pub struct CoolerMaster<T: Transport> {
    transport: T,
    model: Model,
    is_ready: bool,
}

impl<T: Transport> CoolerMaster<T> {
    pub fn new(transport: T, product: u16) -> Option<Self> {
        let model = *MODELS.iter().find(|model| model.product == product)?;
        Some(Self {
            transport,
            model,
            is_ready: false,
        })
    }

    fn exchange(&mut self, start: [u8; 2], data: &[u8]) -> Result<Vec<u8>, Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let mut report = [0; 1 + REPORT_LEN];
        report[1..3].copy_from_slice(&start);
        report[1 + DATA..1 + DATA + data.len()].copy_from_slice(data);
        self.transport.write(&report)?;
        while let Some(answer) = self.transport.read(TIMEOUT)? {
            if answer.len() == REPORT_LEN && answer[1] == start[1] {
                return Ok(answer);
            }
        }
        Err(silence())
    }

    fn hello(&mut self) -> Result<(), Error> {
        if !self.is_ready {
            self.exchange(HELLO, &[])?;
            self.is_ready = true;
        }
        Ok(())
    }

    /// `which` matters for the effects only: each has its own block.
    fn block(&mut self, block: u8, which: u8, len: usize) -> Result<Vec<u8>, Error> {
        self.hello()?;
        let answer = self.exchange([READ, block], &[which])?;
        Ok(answer[DATA..DATA + len].to_vec())
    }

    fn lights(&mut self) -> Result<Vec<u8>, Error> {
        let mut lights = self.block(MODE, 0, 1)?;
        for effect in [STEADY, BREATHING, CYCLE] {
            let block = self.block(self.model.effects, effect, EFFECT_LEN)?;
            if block[0] != effect {
                return Err(Error::Malformed("the mouse answers for another effect"));
            }
            lights.extend(block);
        }
        lights.extend(self.block(ZONES, 0, ZONES_LEN)?);
        Ok(lights)
    }

    fn set_lights(&mut self, lights: &[u8]) -> Result<(), Error> {
        let mode = lights[0];
        self.exchange(
            if mode == CUSTOM {
                [WRITE, BY_ZONE]
            } else {
                [WRITE, MODE]
            },
            &[if mode == CUSTOM { 0 } else { mode }],
        )?;
        if let Some(effect) = lights[1..FIRST_ZONE].chunks(EFFECT_LEN).nth(mode.into()) {
            let mut data = effect.to_vec();
            if !self.model.has_performance {
                // The maker's program fills the rest so for these ones.
                data.resize(12, 0);
                data.resize(REPORT_LEN - DATA, 0xFF);
            }
            self.exchange([WRITE, self.model.effects], &data)?;
        }
        if matches!(mode, CUSTOM | STEADY) {
            self.exchange([WRITE, ZONES], &lights[FIRST_ZONE..])?;
        }
        self.exchange([WRITE, MODE], &[mode])?;
        Ok(())
    }
}

impl<T: Transport + Send> Link for CoolerMaster<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match u8::try_from(place) {
            Ok(block) => self.block(block, 0, len),
            Err(_) => self.lights(),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        self.hello()?;
        let whole = (place, bytes.len());
        if whole == LIGHTS_BLOCK {
            self.set_lights(bytes)?;
        } else if [PERFORMANCE_BLOCK, RATE_BLOCK, CLICKS_BLOCK].contains(&whole) {
            let block = place as u8;
            // What follows, which has no known meaning, stays.
            let mut data = self.exchange([READ, block], &[])?[DATA..].to_vec();
            data[..bytes.len()].copy_from_slice(bytes);
            self.exchange([WRITE, block], &data)?;
        } else {
            return Err(Error::Refused("this is not one of its blocks".to_owned()));
        }
        self.exchange(KEEP, &[])?;
        Ok(())
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: CoolerMaster<T>) -> Result<SmallMouse, Error> {
    link.block(MODE, 0, 1)?;
    let model = link.model;
    let mut fields = Vec::new();
    if model.has_performance {
        fields.extend(performance());
    }
    fields.push(Field::light(
        LIGHT,
        &[0, 1, 3, 0x0A],
        LIGHTS_BLOCK,
        light,
        move |bytes, effect| set_light(bytes, effect, model.zones),
    ));
    fields.extend(model.zones.iter().map(|zone| zone_light(*zone, model.zones)));
    let layout = Layout {
        maker: "Cooler Master",
        name: model.name.to_owned(),
        fields,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

// In the block of the sensor.
const ACTIVE: usize = 0;
const COUNT: usize = 1;
const DPI_X: usize = 2;
const MOST: usize = 7;
const DPI_Y: usize = DPI_X + MOST;
const ANGLE: usize = 23;
const FLAGS: usize = 24;
/// In the block of the clicks: pressed, then released.
const PRESSED: usize = 8;
const RELEASED: usize = 12;

fn performance() -> Vec<Field> {
    let whole = PERFORMANCE_BLOCK;
    let numbers: Vec<(u8, i32)> = (0..MOST as u8).map(|index| (index, i32::from(index) + 1)).collect();
    // X and Y are each a row of bytes: the new steps start as the last one.
    let count = Field::new(
        super::DPI_STEPS,
        OptionKind::Range {
            min: 1,
            max: MOST as i32,
            step: 1,
        },
        whole,
        |bytes| Some(i32::from(bytes[COUNT])).filter(|count| (1..=MOST as i32).contains(count)),
        |bytes, wanted| {
            let before = usize::from(bytes[COUNT]).clamp(1, MOST);
            for row in [DPI_X, DPI_Y] {
                fill(bytes, (row, 1), before, usize::try_from(wanted).ok()?);
            }
            bytes[COUNT] = wanted as u8;
            Some(())
        },
    );
    let mut fields = vec![count, Field::codes(DPI_ACTIVE, whole, ACTIVE, &numbers)];
    fields.extend((0..MOST).map(|index| {
        Field::new(
            format!("{}{}", super::DPI_STEP, index + 1),
            OptionKind::Range {
                min: 100,
                max: 16000,
                step: 100,
            },
            whole,
            move |bytes| Some(100 * (i32::from(bytes[DPI_X + index]) + 1)).filter(|dpi| *dpi <= 16000),
            move |bytes, dpi| {
                let code = u8::try_from(dpi / 100 - 1).ok()?;
                // They move together as long as they are the same.
                if bytes[DPI_X + index] == bytes[DPI_Y + index] {
                    bytes[DPI_Y + index] = code;
                }
                bytes[DPI_X + index] = code;
                Some(())
            },
        )
    }));
    fields.extend([
        Field::codes("report-rate", RATE_BLOCK, 0, &[(8, 125), (4, 250), (2, 500), (1, 1000)]),
        degrees(whole, ANGLE, 30),
        flag("angle-snapping", whole, FLAGS, 1),
        Field::new(
            "lift-off",
            OptionKind::Choice(vec![1, 3]),
            whole,
            |bytes| Some(if bytes[FLAGS] & 6 == 6 { 3 } else { 1 }),
            |bytes, height| {
                bytes[FLAGS] = bytes[FLAGS] & !6 | if height == 3 { 6 } else { 2 };
                Some(())
            },
        ),
        Field::new(
            "key-debounce",
            OptionKind::Range {
                min: 4,
                max: 32,
                step: 1,
            },
            CLICKS_BLOCK,
            |bytes| Some(bytes[PRESSED].into()).filter(|ms| (4..=32).contains(ms)),
            |bytes, ms| {
                bytes[PRESSED] = ms as u8;
                bytes[RELEASED] = ms as u8;
                Some(())
            },
        ),
    ]);
    fields
}

// In the block of an effect.
const PACE: usize = 1;
const BRIGHTNESS: usize = 5;
const COLOUR: usize = 6;

/// From the slowest.
const BREATHS: [u8; 5] = [0x3C, 0x37, 0x31, 0x2C, 0x26];
const CYCLES: [u8; 5] = [50, 45, 40, 35, 30];
/// The brightest cycle.
const FULL_CYCLE: u32 = 127;

fn effect_at(mode: u8) -> usize {
    1 + EFFECT_LEN * usize::from(mode)
}

fn period(pace: u8, paces: &[u8]) -> u16 {
    let nearest = (0..paces.len()).min_by_key(|index| paces[*index].abs_diff(pace));
    period_of(nearest.unwrap_or_default(), paces.len())
}

fn light(bytes: &[u8]) -> Option<LedEffect> {
    let mode = bytes[0];
    if mode > CYCLE {
        return Some(match mode {
            DARK => LedEffect::Off,
            // Stars, an indicator, a colour for each zone.
            other => LedEffect::Unknown([other; 11]),
        });
    }
    let effect = &bytes[effect_at(mode)..][..EFFECT_LEN];
    let color = Rgb::from_bytes(effect[COLOUR..COLOUR + 3].try_into().ok()?);
    let percent = |full: u32| {
        let level = u32::from(effect[BRIGHTNESS]).min(full);
        Brightness::percent(((level * 100 + full / 2) / full).max(1) as u8)
    };
    Some(match mode {
        STEADY => LedEffect::Fixed { color },
        BREATHING => LedEffect::Breathing {
            color,
            period_ms: period(effect[PACE], &BREATHS),
            brightness: percent(255)?,
        },
        _ => LedEffect::Cycle {
            period_ms: period(effect[PACE], &CYCLES),
            brightness: percent(FULL_CYCLE)?,
        },
    })
}

fn set_light(bytes: &mut [u8], effect: LedEffect, zones: &[Zone]) -> Option<()> {
    let (mode, pace, level, color) = match effect {
        LedEffect::Off => {
            bytes[0] = DARK;
            return Some(());
        }
        LedEffect::Fixed { color } => (STEADY, 0, None, Some(color)),
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => (
            BREATHING,
            BREATHS[speed_of(period_ms, BREATHS.len())],
            Some(u32::from(brightness.value()) * 255 / 100),
            Some(color),
        ),
        LedEffect::Cycle { period_ms, brightness } => (
            CYCLE,
            CYCLES[speed_of(period_ms, CYCLES.len())],
            Some(u32::from(brightness.value()) * FULL_CYCLE / 100),
            None,
        ),
        LedEffect::Unknown(_) => return None,
    };
    bytes[0] = mode;
    let block = &mut bytes[effect_at(mode)..][..EFFECT_LEN];
    // As bright as it was, unless it was dark.
    let level = level.map_or(block[BRIGHTNESS], |level| level.max(1) as u8);
    let level = if level == 0 { 0xFF } else { level };
    let kind = if mode == BREATHING { 0x20 } else { 0 };
    block[..=BRIGHTNESS].copy_from_slice(&[mode, pace, kind, 0xFF, 0xFF, level]);
    if let Some(color) = color {
        block[COLOUR..COLOUR + 3].copy_from_slice(&color.to_bytes());
        if mode == STEADY {
            for (_, at) in zones {
                bytes[FIRST_ZONE + at..][..3].copy_from_slice(&color.to_bytes());
            }
        }
    }
    Some(())
}

/// The colour of one lamp: the others keep the one they have.
fn zone_light((id, at): Zone, zones: &'static [Zone]) -> Field {
    Field::light(
        id,
        &[1],
        LIGHTS_BLOCK,
        move |bytes| {
            let from = match bytes[0] {
                STEADY => effect_at(STEADY) + COLOUR,
                CUSTOM => FIRST_ZONE + at,
                _ => return None,
            };
            Some(LedEffect::Fixed {
                color: Rgb::from_bytes(bytes[from..from + 3].try_into().ok()?),
            })
        },
        move |bytes, effect| {
            let LedEffect::Fixed { color } = effect else {
                return None;
            };
            if bytes[0] != CUSTOM {
                let steady: [u8; 3] = bytes[effect_at(STEADY) + COLOUR..][..3].try_into().ok()?;
                for (_, at) in zones {
                    bytes[FIRST_ZONE + at..][..3].copy_from_slice(&steady);
                }
                bytes[0] = CUSTOM;
            }
            bytes[FIRST_ZONE + at..][..3].copy_from_slice(&color.to_bytes());
            Some(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::super::{is_silence, number_of};
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Mouse {
        /// By block, and by effect for theirs.
        blocks: BTreeMap<(u8, u8), Vec<u8>>,
        kept: usize,
        written: Vec<u8>,
        is_gone: bool,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (1 + REPORT_LEN, 0));
        if mouse.is_gone {
            return None;
        }
        let request = &report[1..];
        let which = if matches!(request[1], 0x2B | 0x2C) {
            request[DATA]
        } else {
            0
        };
        let mut answer = request.to_vec();
        match [request[0], request[1]] {
            HELLO => {}
            KEEP => mouse.kept += 1,
            [READ, block] => {
                let data = &mouse.blocks[&(block, which)];
                answer[DATA..DATA + data.len()].copy_from_slice(data);
            }
            [WRITE, block] => {
                mouse.written.push(block);
                mouse.blocks.insert((block, which), request[DATA..].to_vec());
            }
            other => panic!("{other:?} is never sent"),
        }
        Some(answer)
    }

    fn mouse(effects: u8) -> Answering<Mouse> {
        let mut sensor = vec![0; 60];
        sensor[..9].copy_from_slice(&[1, 4, 3, 7, 11, 15, 0, 0, 0]);
        sensor[DPI_Y..DPI_Y + 4].copy_from_slice(&[3, 7, 11, 15]);
        sensor[ANGLE] = 0xFB;
        sensor[FLAGS] = 2;
        sensor[40] = 0xEE;
        let mut clicks = vec![0; 13];
        clicks[PRESSED] = 12;
        let blocks = [
            ((PERFORMANCE, 0), sensor),
            ((RATE, 0), vec![1]),
            ((CLICKS, 0), clicks),
            ((MODE, 0), vec![CYCLE]),
            ((effects, 0), vec![0, 0, 0, 0xFF, 0xFF, 0xFF, 1, 2, 3]),
            ((effects, 1), vec![1, 0x31, 0x20, 0xFF, 0xFF, 0xFF, 4, 5, 6]),
            ((effects, 2), vec![2, 40, 0, 0xFF, 0xFF, 127, 0, 0, 0]),
            ((ZONES, 0), vec![9; 9]),
        ];
        let state = Mouse {
            blocks: blocks.into(),
            ..Mouse::default()
        };
        Answering::new(state, answer)
    }

    fn open(fake: &Answering<Mouse>, product: u16) -> Result<SmallMouse, Error> {
        connect(CoolerMaster::new(fake.clone(), product).unwrap())
    }

    fn fixed(red: u8, green: u8, blue: u8) -> OptionValue {
        let color = Rgb::new(red, green, blue);
        OptionValue::Light(LedEffect::Fixed { color })
    }

    #[test]
    fn the_mm711_is_read_and_changed() {
        let fake = mouse(0x2B);
        let mut mouse = open(&fake, 0x0101).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", 4),
            ("dpi-active", 2),
            ("dpi-step-2", 800),
            ("report-rate", 1000),
            ("rotation", -5),
            ("angle-snapping", 0),
            ("lift-off", 1),
            ("key-debounce", 12),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi-steps", 5.into()).unwrap();
        mouse.set_option("dpi-step-5", 16000.into()).unwrap();
        mouse.set_option("lift-off", 3.into()).unwrap();
        mouse.set_option("key-debounce", 4.into()).unwrap();
        let state = fake.state();
        let sensor = &state.blocks[&(PERFORMANCE, 0)];
        assert_eq!(sensor[..7], [1, 5, 3, 7, 11, 15, 159]);
        assert_eq!((sensor[DPI_Y + 4], sensor[FLAGS], sensor[40]), (159, 6, 0xEE));
        assert_eq!(state.blocks[&(CLICKS, 0)][RELEASED], 4);
        assert_eq!(state.kept, 4);
    }

    #[test]
    fn a_zone_gets_its_own_colour_and_the_others_keep_theirs() {
        let fake = mouse(0x2C);
        let mut mouse = open(&fake, 0x0065).unwrap();
        let image = mouse.read_image().unwrap();
        // Only the lights are known for this one, and it cycles.
        assert_eq!(mouse.options(&image).len(), 1);
        mouse.set_option(LIGHT, fixed(1, 2, 3)).unwrap();
        mouse.set_option("logo-light", fixed(7, 8, 9)).unwrap();
        {
            let state = fake.state();
            assert_eq!(state.blocks[&(ZONES, 0)][..9], [1, 2, 3, 7, 8, 9, 1, 2, 3]);
            assert_eq!(state.blocks[&(MODE, 0)][0], CUSTOM);
            assert_eq!(state.written, [MODE, 0x2C, ZONES, MODE, BY_ZONE, ZONES, MODE]);
        }
        mouse.set_option(LIGHT, OptionValue::Light(LedEffect::Off)).unwrap();
        assert_eq!(fake.state().blocks[&(MODE, 0)][0], DARK);
        let breathing = LedEffect::Breathing {
            color: Rgb::new(1, 1, 1),
            period_ms: 1000,
            brightness: Brightness::percent(100).unwrap(),
        };
        let kept = mouse.set_option(LIGHT, OptionValue::Light(breathing)).unwrap();
        assert_eq!(kept.value, OptionValue::Light(breathing));
        let state = fake.state();
        assert_eq!(
            state.blocks[&(0x2C, 1)][..12],
            [1, 0x26, 0x20, 0xFF, 0xFF, 0xFF, 1, 1, 1, 0, 0, 0]
        );
    }

    #[test]
    fn a_mouse_that_says_nothing_is_a_silence() {
        let fake = mouse(0x2B);
        fake.state().is_gone = true;
        assert!(is_silence(&open(&fake, 0x0101).err().unwrap()));
    }
}
