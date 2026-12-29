//! Glorious's wireless mice: the frames of [`super::paged`]. The first ones (Model O and D
//! wireless, O2 and D2 Pro, Series One and 2 Pro) and the 4K/8K ones differ by a few commands.
//!
//! Nobody has seen one tell its settings, not even to its maker's program. The same frames do it
//! on other makers' mice, so it is asked once; when it refuses, what Rigsapp gave it stands for
//! what it holds, and the rest reads as on a new one ([`Link::given`]).

use std::collections::BTreeMap;
use std::thread::sleep;
use std::time::Duration;

use super::field::{Field, Steps, period_of, speed_of};
use super::paged::{DATA, Frames, READS, paged, split};
use super::{DPI_ACTIVE, DPI_COLOUR, Image, LIGHT, Layout, Link, PROFILE, SmallMouse, is_silence};
use crate::battery::BatteryStatus;
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::transport::Transport;

const SINOWEALTH: u16 = 0x258A;
pub const MODEL_O3: u16 = 0x3794;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Generation {
    First,
    /// 4000 Hz without a cable, 8000 with it.
    Fast,
    /// Only its lights, its debounce time and its battery are known.
    O3,
}

struct Model {
    vendor: u16,
    /// By its cable, then by its receiver.
    products: [u16; 2],
    name: &'static str,
    generation: Generation,
}

const fn model(products: [u16; 2], name: &'static str, generation: Generation) -> Model {
    Model {
        vendor: SINOWEALTH,
        products,
        name,
        generation,
    }
}

const MODELS: [Model; 12] = [
    model([0x2011, 0x2022], "Model O Wireless", Generation::First),
    model([0x2012, 0x2023], "Model D Wireless", Generation::First),
    model([0x2013, 0x2024], "Model O- Wireless", Generation::First),
    model([0x2014, 0x2025], "Model D- Wireless", Generation::First),
    model([0x2015, 0x2027], "Model O Pro", Generation::First),
    model([0x2018, 0x2031], "Series One Pro", Generation::First),
    model([0x2019, 0x2033], "Model O 2 Pro", Generation::First),
    model([0x201A, 0x2034], "Model D 2 Pro", Generation::First),
    model([0x201D, 0x2039], "Series 2 Pro", Generation::First),
    model([0x201B, 0x2035], "Model O 2 Pro 4K/8K", Generation::Fast),
    model([0x201C, 0x2036], "Model D 2 Pro 4K/8K", Generation::Fast),
    Model {
        vendor: MODEL_O3,
        products: [0xA312, 0xA300],
        name: "Model O 3 Wireless",
        generation: Generation::O3,
    },
];

fn known(vendor: u16, product: u16) -> Option<&'static Model> {
    MODELS
        .iter()
        .find(|model| model.vendor == vendor && model.products.contains(&product))
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    known(vendor, product).is_some()
}

const PROFILE_IN_USE: u32 = paged(0, 5);
const DEBOUNCE: u32 = paged(0, 8);
const RATE: u32 = paged(1, 0);
const STEPS: u32 = paged(1, 1);
const ACTIVE_STEP: u32 = paged(1, 2);
const LIFT: u32 = paged(1, 7);
const MOTION_SYNC: u32 = paged(1, 9);
const FAST_RATE: u32 = paged(1, 0x0A);
const LAMP: u32 = paged(2, 0);
const STEP_COLOURS: u32 = paged(2, 1);

const STEPS_LEN: usize = 1 + 4 * 6;
const COLOURS_LEN: usize = 3 * 6;
/// Always 0xFF, the effect, nothing, its speed, then seven colours.
const LAMP_LEN: usize = 4 + 3 * 7;

/// Each place written, what it holds on a new mouse, and whether each profile has its own.
fn new_one(generation: Generation, place: u32) -> Option<(Vec<u8>, bool)> {
    let steps = || {
        let mut steps = vec![4];
        for dpi in [400u16, 800, 1600, 3200, 3200, 3200] {
            steps.extend([dpi.to_be_bytes(), dpi.to_be_bytes()].concat());
        }
        steps
    };
    let is_fast = generation == Generation::Fast;
    let has_dpi = generation != Generation::O3;
    Some(match place {
        PROFILE_IN_USE if is_fast => (vec![1], false),
        DEBOUNCE if is_fast => (vec![10, 0, 0, 0, 0, 0], true),
        DEBOUNCE => (vec![10], true),
        STEPS if has_dpi => (steps(), true),
        ACTIVE_STEP if has_dpi => (vec![if is_fast { 3 } else { 1 }], true),
        FAST_RATE if is_fast => (vec![1, 1], true),
        MOTION_SYNC if is_fast => (vec![1], true),
        STEP_COLOURS if is_fast => {
            let colours = [0xFF_A40Du32, 0x26_B4FF, 0xFF_2626, 0x18_B30A, 0x55_00FF, 0x00_FFFF];
            let bytes = colours.iter().flat_map(|colour| colour.to_be_bytes()[1..].to_vec());
            (bytes.collect(), true)
        }
        RATE if generation == Generation::First => (vec![1], false),
        LIFT if generation == Generation::First => (vec![0], false),
        LAMP if !is_fast => {
            let mut lamp = vec![0xFF, 1, 0, 11];
            lamp.resize(LAMP_LEN, 0);
            (lamp, true)
        }
        _ => return None,
    })
}

/// What a frame says of its data's length, which is not always its length.
fn said(generation: Generation, place: u32, data: &[u8]) -> u8 {
    match place {
        STEPS if generation == Generation::First => 0x12,
        DEBOUNCE if generation != Generation::Fast => 1,
        LAMP => match data[2] {
            SOLID | PULSE_ONE => 8,
            PULSE => 5 + 3 * 6,
            RAVE => 5 + 3 * 2,
            _ => 5,
        },
        _ => data.len() as u8,
    }
}

pub struct Wireless<T: Transport> {
    frames: Frames<T>,
    generation: Generation,
    /// It answered when it was asked how it is set.
    tells: bool,
    /// By profile and place.
    given: BTreeMap<(u8, u32), Vec<u8>>,
    /// The mouse was put on the profile shown.
    is_on_profile: bool,
}

impl<T: Transport> Wireless<T> {
    /// `None`: not one of these.
    pub fn new(transport: T, vendor: u16, product: u16) -> Option<Self> {
        Some(Self {
            frames: Frames::new(transport, Duration::from_millis(30)),
            generation: known(vendor, product)?.generation,
            tells: false,
            given: BTreeMap::new(),
            is_on_profile: false,
        })
    }

    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn without_waiting(mut self) -> Self {
        self.frames.settle = Duration::ZERO;
        self
    }

    fn profile(&mut self) -> Result<u8, Error> {
        let (page, command) = split(PROFILE_IN_USE);
        if self.tells && self.generation == Generation::Fast {
            return Ok(self.frames.ask(page, command | READS, 1, &[])?[DATA].clamp(1, 3));
        }
        Ok(self.shown_profile())
    }

    /// The one Rigsapp chose, or the first.
    fn shown_profile(&self) -> u8 {
        self.given.get(&(0, PROFILE_IN_USE)).map_or(1, |bytes| bytes[0])
    }

    fn new_one(&self, place: u32) -> Result<(Vec<u8>, bool), Error> {
        new_one(self.generation, place)
            .ok_or_else(|| Error::Refused("this command is never sent to this mouse".to_owned()))
    }

    fn key(&self, place: u32) -> (u8, u32) {
        let by_profile = new_one(self.generation, place).is_some_and(|(_, by_profile)| by_profile);
        (if by_profile { self.shown_profile() } else { 0 }, place)
    }

    /// Whether the DPI steps come back as such.
    fn asks_once(&mut self) -> Result<bool, Error> {
        let (page, command) = split(STEPS);
        let answer = match self.frames.ask_once(page, command | READS, 0x12, &[1, 6]) {
            Ok(Some(answer)) => answer,
            Ok(None) => return Ok(false),
            Err(error) if is_silence(&error) => return Ok(false),
            Err(error) => return Err(error),
        };
        let steps = &answer[DATA + 1..];
        let count = usize::from(steps[0]);
        let dpi = |step: usize| u16::from_be_bytes([steps[1 + 4 * step], steps[2 + 4 * step]]);
        Ok((1..=6).contains(&count)
            && (0..count).all(|step| (100..=26_000).contains(&dpi(step)) && dpi(step) % 50 == 0))
    }

    fn send(&mut self, place: u32, profile: Option<u8>, bytes: &[u8]) -> Result<(), Error> {
        let mut data: Vec<u8> = profile.into_iter().collect();
        data.extend_from_slice(match place {
            STEPS => &bytes[..=4 * usize::from(bytes[0]).min(6)],
            _ => bytes,
        });
        let (page, command) = split(place);
        let length = said(self.generation, place, &data);
        self.frames.ask(page, command, length, &data)?;
        // It takes its time with this one.
        sleep(self.frames.settle * if place == ACTIVE_STEP { 4 } else { 1 });
        Ok(())
    }
}

impl<T: Transport + Send> Link for Wireless<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let (new_one, by_profile) = self.new_one(place)?;
        if !self.tells {
            return Ok(self.given.get(&self.key(place)).cloned().unwrap_or(new_one));
        }
        let profile = if by_profile { vec![self.profile()?] } else { Vec::new() };
        let (page, command) = split(place);
        let length = (profile.len() + len) as u8;
        let answer = self.frames.ask(page, command | READS, length, &profile)?;
        let start = DATA + profile.len();
        Ok(answer[start..start + len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let (_, by_profile) = self.new_one(place)?;
        let is_fast = self.generation == Generation::Fast;
        if place != PROFILE_IN_USE && is_fast && !self.tells && !self.is_on_profile {
            // It may be on another one, where the change would not show.
            let shown = self.shown_profile();
            self.send(PROFILE_IN_USE, None, &[shown])?;
            self.is_on_profile = true;
        }
        let profile = by_profile.then(|| self.profile()).transpose()?;
        self.send(place, profile, bytes)?;
        if !self.tells {
            self.given.insert(self.key(place), bytes.to_vec());
        }
        if place == STEPS {
            // The new steps are used only once one of them is chosen.
            let active = self.read(ACTIVE_STEP, 1)?;
            self.send(ACTIVE_STEP, profile, &[active[0].clamp(1, bytes[0])])?;
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.frames.battery().map(Some)
    }

    fn given(&self) -> Option<Image> {
        let place = |(profile, place): (u8, u32)| u32::from(profile) << 24 | place;
        let pieces = self.given.iter().map(|(key, bytes)| (place(*key), bytes.clone()));
        (!self.tells).then(|| Image {
            pieces: pieces.collect(),
        })
    }

    fn recall(&mut self, given: Image) {
        for (at, bytes) in given.pieces {
            let (profile, place) = ((at >> 24) as u8, at & 0xFF_FFFF);
            // What another version kept may have another length.
            if new_one(self.generation, place).is_some_and(|(new_one, _)| new_one.len() == bytes.len()) {
                self.given.insert((profile, place), bytes);
            }
        }
    }

    fn is_guess(&self, place: u32) -> bool {
        !self.tells && !self.given.contains_key(&self.key(place))
    }
}

pub fn connect<T: Transport + Send + 'static>(
    mut link: Wireless<T>,
    vendor: u16,
    product: u16,
) -> Result<SmallMouse, Error> {
    let model = known(vendor, product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    // The receiver answers for a mouse that sleeps too: only this one tells.
    link.battery()?;
    link.tells = model.generation != Generation::O3 && link.asks_once()?;
    let layout = Layout {
        maker: "Glorious",
        name: model.name.to_owned(),
        fields: fields(model.generation, product == model.products[0]),
        has_battery: true,
        probes: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

fn fields(generation: Generation, by_cable: bool) -> Vec<Field> {
    let mut fields = Vec::new();
    if generation == Generation::Fast {
        fields.push(Field::codes(PROFILE, (PROFILE_IN_USE, 1), 0, &[(1, 1), (2, 2), (3, 3)]));
    }
    if generation != Generation::O3 {
        let is_fast = generation == Generation::Fast;
        let most = if is_fast { 6 } else { 4 };
        let steps = Steps {
            whole: (STEPS, STEPS_LEN),
            count: 0,
            first: 1,
            stride: 4,
            x: 0,
            has_y: true,
            is_big_endian: true,
            most,
            range: (100, if is_fast { 26_000 } else { 19_000 }, 50),
        };
        fields.extend(steps.fields());
        let numbers: Vec<(u8, i32)> = (1..=most as u8).map(|step| (step, step.into())).collect();
        fields.push(Field::codes(DPI_ACTIVE, (ACTIVE_STEP, 1), 0, &numbers));
    }
    match generation {
        Generation::First => fields.extend([
            Field::codes("report-rate", (RATE, 1), 0, &[(8, 125), (4, 250), (2, 500), (1, 1000)]),
            Field::codes("lift-off", (LIFT, 1), 0, &[(0, 1), (1, 2)]),
        ]),
        Generation::Fast => {
            fields.push(fast_rate(by_cable));
            fields.push(Field::switch("motion-sync", (MOTION_SYNC, 1), 0));
            fields.extend((0..6).map(|step| {
                let id = format!("{DPI_COLOUR}{}", step + 1);
                Field::colour(id, (STEP_COLOURS, COLOURS_LEN), 3 * step, |_| {})
            }));
        }
        Generation::O3 => {}
    }
    let debounce_len = if generation == Generation::Fast { 6 } else { 1 };
    let least = if generation == Generation::Fast { 4 } else { 0 };
    fields.push(
        Field::range("debounce", (DEBOUNCE, debounce_len), 0, (least, 16, 2), 1).sealed(|bytes| {
            // One time for everything, instead of one for each case.
            bytes[1..].fill(0);
        }),
    );
    if generation != Generation::Fast {
        fields.push(Field::light(
            LIGHT,
            &[0, 1, 3, 0x0A],
            (LAMP, LAMP_LEN),
            light,
            set_light,
        ));
    }
    fields
}

const RATES: [(u8, i32); 7] = [
    (8, 125),
    (4, 250),
    (2, 500),
    (1, 1000),
    (0x20, 2000),
    (0x40, 4000),
    (0x80, 8000),
];

/// One for the cable, one for the receiver, which stops at 4000.
fn fast_rate(by_cable: bool) -> Field {
    let rates = if by_cable { &RATES[..] } else { &RATES[..6] };
    let at = usize::from(!by_cable);
    Field::codes("report-rate", (FAST_RATE, 2), at, rates)
}

const RAINBOW: u8 = 1;
const SMOOTH_CYCLE: u8 = 2;
const PULSE: u8 = 3;
const SOLID: u8 = 4;
const PULSE_ONE: u8 = 5;
const RAVE: u8 = 7;

/// Its speed goes from 21, the slowest, to 1.
const SPEEDS: usize = 21;

fn period(speed: u8) -> u16 {
    period_of(SPEEDS - usize::from(speed.clamp(1, 21)), SPEEDS)
}

fn speed(period: u16) -> u8 {
    (SPEEDS - speed_of(period, SPEEDS)) as u8
}

fn light(bytes: &[u8]) -> Option<LedEffect> {
    let color = Rgb::from_bytes(bytes[4..7].try_into().ok()?);
    let period_ms = period(bytes[3]);
    // It has no brightness of its own.
    let brightness = Brightness::percent(100)?;
    Some(match bytes[1] {
        0 => LedEffect::Off,
        SOLID => LedEffect::Fixed { color },
        PULSE_ONE => LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        },
        RAINBOW | SMOOTH_CYCLE => LedEffect::Cycle { period_ms, brightness },
        other => LedEffect::Unknown([other; 11]),
    })
}

fn set_light(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let (number, period_ms, color) = match effect {
        LedEffect::Off => (0, None, None),
        LedEffect::Fixed { color } => (SOLID, None, Some(color)),
        LedEffect::Breathing { color, period_ms, .. } => (PULSE_ONE, Some(period_ms), Some(color)),
        LedEffect::Cycle { period_ms, .. } => (SMOOTH_CYCLE, Some(period_ms), None),
        LedEffect::Unknown(_) => return None,
    };
    bytes[0] = 0xFF;
    bytes[1] = number;
    bytes[2] = 0;
    bytes[3] = period_ms.map_or(0, speed);
    bytes[4..].fill(0);
    if number == SMOOTH_CYCLE {
        bytes[4] = 0xFF;
    }
    if let Some(color) = color {
        bytes[4..7].copy_from_slice(&color.to_bytes());
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::super::paged::held::{Held, answer};
    use super::*;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    type Fake = Answering<Held>;

    /// It takes everything, and only tells its battery.
    fn silent(held: &mut Held, report: &[u8]) -> Option<Vec<u8>> {
        let key = (report[5], report[6]);
        let mut reply = report[1..].to_vec();
        reply[0] = 0xA1;
        match key {
            (0, 0x83) => reply[6..8].copy_from_slice(&[0, 55]),
            (_, command) if command & READS != 0 => reply[0] = 0xA2,
            _ => held.written.push(report[4..15].to_vec()),
        }
        Some(reply)
    }

    fn open(fake: &Fake, product: u16) -> SmallMouse {
        let link = Wireless::new(fake.clone(), SINOWEALTH, product).unwrap();
        connect(link.without_waiting(), SINOWEALTH, product).unwrap()
    }

    #[test]
    fn a_silent_mouse_reads_as_what_it_was_given() {
        let fake = Answering::new(Held::default(), silent);
        let mut mouse = open(&fake, 0x2035);
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        assert_eq!(number_of(&options, "dpi-steps"), Some(4));
        assert!(mouse.guesses().contains(&"dpi-step-1".to_owned()));
        assert!(fake.state().written.is_empty());
        // Even what it already shows is sent: nobody knows what the mouse has.
        mouse.set_option("dpi-step-2", 800.into()).unwrap();
        mouse.set_option("report-rate", 4000.into()).unwrap();
        assert_eq!(
            fake.state().written,
            [
                [1, 0, 5, 1, 0, 0, 0, 0, 0, 0, 0],
                [18, 1, 1, 1, 4, 1, 0x90, 1, 0x90, 3, 0x20],
                [2, 1, 2, 1, 3, 0, 0, 0, 0, 0, 0],
                [3, 1, 0x0A, 1, 1, 0x40, 0, 0, 0, 0, 0],
            ]
        );
        assert!(!mouse.guesses().contains(&"dpi-step-1".to_owned()));
        // Another profile is still unknown.
        mouse.set_option("profile", 2.into()).unwrap();
        assert!(mouse.guesses().contains(&"dpi-step-1".to_owned()));
        let given = mouse.given().unwrap();
        let mut mouse = open(&fake, 0x2035);
        mouse.recall(given);
        let image = mouse.read_image().unwrap();
        assert_eq!(number_of(&mouse.options(&image), "profile"), Some(2));
        mouse.set_option("profile", 1.into()).unwrap();
        let image = mouse.read_image().unwrap();
        assert_eq!(number_of(&mouse.options(&image), "report-rate"), Some(4000));
    }

    #[test]
    fn the_first_ones_have_a_light() {
        let fake = Answering::new(Held::default(), silent);
        let mut mouse = open(&fake, 0x2025);
        let color = Rgb::new(1, 2, 3);
        mouse
            .set_option(LIGHT, OptionValue::Light(LedEffect::Fixed { color }))
            .unwrap();
        mouse.set_option("lift-off", 2.into()).unwrap();
        mouse.set_option("debounce", 6.into()).unwrap();
        assert_eq!(
            fake.state().written,
            [
                [8, 2, 0, 1, 0xFF, 4, 0, 0, 1, 2, 3],
                [1, 1, 7, 1, 0, 0, 0, 0, 0, 0, 0],
                [1, 0, 8, 1, 6, 0, 0, 0, 0, 0, 0],
            ]
        );
        assert!(mouse.set_option("dpi-steps", 5.into()).is_err());
    }

    #[test]
    fn one_that_tells_is_believed() {
        let places = BTreeMap::from([
            ((0, 3), vec![0, 80]),
            ((0, 5), vec![2]),
            ((0, 8), vec![8, 0, 0, 0, 0, 0]),
            ((1, 1), [vec![1, 3, 0x20, 3, 0x20], vec![0; STEPS_LEN - 5]].concat()),
            ((1, 2), vec![1]),
            ((1, 0x0A), vec![1, 0x20]),
            ((2, 1), vec![0; COLOURS_LEN]),
        ]);
        let held = Held {
            places,
            bare: vec![(0, 3), (0, 5)],
            ..Held::default()
        };
        let mut mouse = open(&Answering::new(held, answer), 0x2036);
        assert!(mouse.given().is_none() && mouse.guesses().is_empty());
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", 2),
            ("report-rate", 2000),
            ("dpi-step-1", 800),
            ("debounce", 8),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        // It did not say this one.
        assert_eq!(number_of(&options, "motion-sync"), None);
    }

    #[test]
    fn a_speed_goes_back_and_forth() {
        for byte in 1..=21 {
            assert_eq!(speed(period(byte)), byte);
        }
    }
}
