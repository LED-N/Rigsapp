//! Cooler Master's MM712, by its cable or its receiver, which take reports of different lengths.
//! The settings and the buttons are read and written page by page; what was changed goes in the
//! profile in use once the mouse is told to keep it.

use std::time::Duration;

use super::buttons::{Button, Buttons, role};
use super::cooler_master::COOLER_MASTER;
use super::field::{Field, flag, period_of, speed_of};
use super::{DPI_ACTIVE, DPI_STEP, DPI_STEPS, LIGHT, Layout, Link, PROFILE, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const USAGE: (u16, u16) = (0xFF0A, 1);
const CABLE: u16 = 0x0169;
const RECEIVER: u16 = 0x01B7;

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == COOLER_MASTER && matches!(product, CABLE | RECEIVER)
}

const TIMEOUT: Duration = Duration::from_millis(600);
/// A request in a single page.
const SINGLE: u8 = 0x81;

/// What it is asked, and the only kinds of each: any other is refused.
const PROFILES: u8 = 0x44;
const STATUS: u8 = 0x46;
const BUTTONS: u8 = 0x48;
const SETTINGS: u8 = 0x4A;
const LIGHTING: u8 = 0x4C;
const KEEP: u8 = 0x54;
const DEBOUNCE: u8 = 0x5C;
const ALLOWED: [(u8, u8); 14] = [
    (PROFILES, 1),
    (PROFILES, 2),
    (STATUS, 0),
    (BUTTONS, 1),
    (BUTTONS, 4),
    (SETTINGS, 1),
    (SETTINGS, 2),
    (LIGHTING, 3),
    (LIGHTING, 4),
    (LIGHTING, 7),
    (LIGHTING, 8),
    (KEEP, 1),
    (DEBOUNCE, 1),
    (DEBOUNCE, 2),
];

const SETTINGS_BLOCK: (u32, usize) = (SETTINGS as u32, 76);
const BUTTONS_BLOCK: (u32, usize) = (BUTTONS as u32, 33);
const PROFILE_BLOCK: (u32, usize) = (PROFILES as u32, 1);
const DEBOUNCE_BLOCK: (u32, usize) = (DEBOUNCE as u32, 1);
/// The effect in use, then the three of them: how bright, how fast, red, green, blue.
const LIGHTS_BLOCK: (u32, usize) = (LIGHTING as u32, 1 + 3 * EFFECT_LEN);
const EFFECT_LEN: usize = 5;

pub struct Mm712<T: Transport> {
    transport: T,
    is_far: bool,
}

impl<T: Transport> Mm712<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            is_far: product == RECEIVER,
        }
    }

    fn report_len(&self) -> usize {
        if self.is_far { 32 } else { 64 }
    }

    /// What of a block one report holds.
    fn page_len(&self) -> usize {
        if self.is_far { 19 } else { 61 }
    }

    /// Sends one report and returns its answer, which has the next command's number.
    fn exchange(&mut self, [command, page, kind]: [u8; 3], data: &[u8]) -> Result<Vec<u8>, Error> {
        if !ALLOWED.contains(&(command, kind)) {
            return Err(Error::Refused("Rigsapp never asks the mouse for that".to_owned()));
        }
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let len = self.report_len();
        let mut report = vec![0; 1 + len];
        report[1..4].copy_from_slice(&[command, page, kind]);
        report[4..4 + data.len()].copy_from_slice(data);
        for _ in 0..2 {
            self.transport.write(&report)?;
            while let Some(answer) = self.transport.read(TIMEOUT)? {
                let is_right = |answer: &[u8]| {
                    let is_page = match (command, kind) {
                        (STATUS, _) => return answer[1] == SINGLE,
                        (BUTTONS | SETTINGS, 1) if data[0] == 0 => answer[1] & 0x80 != 0,
                        (BUTTONS | SETTINGS, 1) => answer[1] == data[0],
                        _ => answer[1] == page,
                    };
                    is_page && answer[2] == kind
                };
                if answer.len() >= len && answer[0] == command + 1 && is_right(&answer) {
                    return Ok(answer);
                }
            }
        }
        Err(silence())
    }

    fn ask(&mut self, command: u8, kind: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        self.exchange([command, SINGLE, kind], data)
    }

    fn block(&mut self, (place, len): (u32, usize)) -> Result<Vec<u8>, Error> {
        let mut block = Vec::new();
        for page in 0..len.div_ceil(self.page_len()) as u8 {
            let answer = self.ask(place as u8, 1, &[page])?;
            block.extend(&answer[3..3 + self.page_len()]);
        }
        block.truncate(len);
        Ok(block)
    }

    fn lights(&mut self) -> Result<Vec<u8>, Error> {
        let mut lights = vec![self.ask(LIGHTING, 7, &[])?[3]];
        for effect in 0..3 {
            let answer = self.ask(LIGHTING, 3, &[effect])?;
            lights.extend(&answer[4..4 + EFFECT_LEN]);
        }
        Ok(lights)
    }
}

impl<T: Transport + Send> Link for Mm712<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match (place, len) {
            PROFILE_BLOCK => Ok(vec![self.ask(PROFILES, 2, &[])?[3]]),
            DEBOUNCE_BLOCK => Ok(vec![self.ask(DEBOUNCE, 1, &[])?[3]]),
            LIGHTS_BLOCK => self.lights(),
            SETTINGS_BLOCK | BUTTONS_BLOCK => {
                let block = self.block((place, len))?;
                let is_odd = place == u32::from(SETTINGS) && (!(1..=4).contains(&block[RATE]) || block[ACTIVE] >= 7);
                if is_odd {
                    return Err(Error::Malformed("the mouse's settings are not laid out as expected"));
                }
                Ok(block)
            }
            _ => Err(Error::Refused("this is not one of its blocks".to_owned())),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        match (place, bytes.len()) {
            PROFILE_BLOCK if bytes[0] < COUNT => {
                // What the profile holds is what the mouse now does: nothing to keep.
                self.ask(PROFILES, 1, bytes)?;
                return Ok(());
            }
            DEBOUNCE_BLOCK => {
                self.ask(DEBOUNCE, 2, bytes)?;
            }
            LIGHTS_BLOCK => {
                let mode = bytes[0];
                if let Some(effect) = bytes[1..].chunks(EFFECT_LEN).nth(mode.into()) {
                    let [level, pace, red, green, blue] = *effect else {
                        return Err(Error::Malformed("an effect is too short"));
                    };
                    self.ask(LIGHTING, 4, &[mode, OWN_COLOUR, level, pace, red, green, blue, 0xFF])?;
                }
                self.ask(LIGHTING, 8, &[mode])?;
            }
            BUTTONS_BLOCK => {
                let now = self.block(BUTTONS_BLOCK)?;
                let changed = (0..6).filter(|index| bytes[1 + 2 * index..][..2] != now[1 + 2 * index..][..2]);
                for index in changed {
                    if index == 0 {
                        return Err(Error::Refused("its left button cannot change".to_owned()));
                    }
                    let [kind, value] = [bytes[1 + 2 * index], bytes[2 + 2 * index]];
                    self.ask(BUTTONS, 4, &[index as u8, kind, value])?;
                }
            }
            SETTINGS_BLOCK => {
                let len = self.page_len();
                let pages = bytes.len().div_ceil(len) as u8;
                for (page, data) in (0..).zip(bytes.chunks(len)) {
                    let head = if page == 0 { 0x80 | pages } else { page };
                    self.exchange([SETTINGS, head, 2], data)?;
                }
            }
            _ => return Err(Error::Refused("this is not one of its blocks".to_owned())),
        }
        self.ask(KEEP, 1, &[])?;
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let status = self.ask(STATUS, 0, &[])?;
        let (percent, charging) = (status[10], status[11]);
        Ok(Some(BatteryStatus {
            feature: 0,
            level: match percent {
                0..=100 => BatteryLevel::Percent(percent),
                _ => BatteryLevel::Unknown,
            },
            charging: match (charging, percent) {
                (1, 100) => Charging::Full,
                (1, _) => Charging::Charging,
                (0, _) => Charging::Discharging,
                (other, _) => Charging::Unknown(other),
            },
            raw: [percent, charging, status[12], status[13]],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Mm712<T>) -> Result<SmallMouse, Error> {
    link.read(SETTINGS_BLOCK.0, SETTINGS_BLOCK.1)?;
    let layout = Layout {
        maker: "Cooler Master",
        name: "MM712".to_owned(),
        fields: fields(),
        buttons: Some(Buttons {
            list: buttons(),
            decode,
            encode,
        }),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

// In the settings.
const FLAGS: usize = 0;
const ACTIVE: usize = 1;
const RATE: usize = 7;
const SLEEP: usize = 12;
/// A bit for each step in use.
const STEPS: usize = 15;
const STEP: usize = 16;
const MOST: usize = 7;
/// Profiles.
const COUNT: u8 = 5;
/// How long it waits when it never sleeps.
const NEVER: u16 = 0x5C10;
/// The colour is the one that follows, not one of the maker's.
const OWN_COLOUR: u8 = 0xFF;

fn step(bytes: &[u8], index: usize) -> i32 {
    let at = STEP + 4 * index;
    u16::from_le_bytes([bytes[at], bytes[at + 1]]).into()
}

/// Y goes with X.
fn set_step(bytes: &mut [u8], index: usize, dpi: i32) -> Option<()> {
    let dpi = u16::try_from(dpi).ok()?.to_le_bytes();
    bytes[STEP + 4 * index..][..4].copy_from_slice(&[dpi, dpi].concat());
    Some(())
}

/// How many are in use, when they are the first ones: the maker's program can also leave holes.
fn steps(bytes: &[u8]) -> Option<usize> {
    let mask = bytes[STEPS] & 0x7F;
    let count = mask.trailing_ones() as usize;
    (count > 0 && mask.count_ones() as usize == count).then_some(count)
}

fn fields() -> Vec<Field> {
    let whole = SETTINGS_BLOCK;
    let profiles: Vec<(u8, i32)> = (0..COUNT).map(|index| (index, i32::from(index) + 1)).collect();
    let mut fields = vec![
        Field::codes(PROFILE, PROFILE_BLOCK, 0, &profiles),
        Field::new(
            DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: MOST as i32,
                step: 1,
            },
            whole,
            |bytes| steps(bytes).map(|count| count as i32),
            |bytes, wanted| {
                let before = steps(bytes)?;
                let last = step(bytes, before - 1);
                for index in before..usize::try_from(wanted).ok()? {
                    if !(100..=38000).contains(&step(bytes, index)) {
                        set_step(bytes, index, last)?;
                    }
                }
                bytes[STEPS] = bytes[STEPS] & 0x80 | ((1u16 << wanted) - 1) as u8;
                Some(())
            },
        ),
        Field::new(
            DPI_ACTIVE,
            OptionKind::Choice((1..=MOST as i32).collect()),
            whole,
            |bytes| Some(i32::from(bytes[ACTIVE]) + 1),
            |bytes, active| {
                let index = active - 1;
                bytes[ACTIVE] = (bytes[STEPS] >> index & 1 != 0).then_some(index as u8)?;
                Some(())
            },
        ),
    ];
    fields.extend((0..MOST).map(|index| {
        Field::new(
            format!("{DPI_STEP}{}", index + 1),
            OptionKind::Range {
                min: 100,
                max: 38000,
                step: 50,
            },
            whole,
            move |bytes| Some(step(bytes, index)).filter(|dpi| (100..=38000).contains(dpi)),
            move |bytes, dpi| set_step(bytes, index, dpi),
        )
    }));
    const SLEEPS: [i32; 7] = [60, 120, 180, 300, 600, 900, 0];
    fields.extend([
        Field::codes("report-rate", whole, RATE, &[(1, 125), (2, 250), (3, 500), (4, 1000)]),
        flag("angle-snapping", whole, FLAGS, 1),
        Field::new(
            "lift-off",
            OptionKind::Choice(vec![1, 3]),
            whole,
            |bytes| Some(if bytes[FLAGS] & 2 != 0 { 3 } else { 1 }),
            |bytes, height| {
                bytes[FLAGS] = bytes[FLAGS] & !2 | if height == 3 { 2 } else { 0 };
                Some(())
            },
        ),
        Field::range("key-debounce", DEBOUNCE_BLOCK, 0, (1, 6, 1), 1),
        Field::new(
            "auto-sleep",
            OptionKind::Choice(SLEEPS.to_vec()),
            whole,
            |bytes| match u16::from_le_bytes([bytes[SLEEP], bytes[SLEEP + 1]]) {
                NEVER => Some(0),
                seconds => Some(seconds.into()),
            },
            |bytes, seconds| {
                let seconds = if seconds == 0 {
                    NEVER
                } else {
                    u16::try_from(seconds).ok()?
                };
                bytes[SLEEP..SLEEP + 2].copy_from_slice(&seconds.to_le_bytes());
                Some(())
            },
        ),
        Field::light(LIGHT, &[0, 1, 3, 0x0A], LIGHTS_BLOCK, light, set_light),
    ]);
    fields
}

const PACES: usize = 5;
const DARK: u8 = 3;

fn light(bytes: &[u8]) -> Option<LedEffect> {
    let mode = bytes[0];
    if mode >= DARK {
        return Some(if mode == DARK {
            LedEffect::Off
        } else {
            LedEffect::Unknown([mode; 11])
        });
    }
    let [level, pace, red, green, blue] = *bytes[1..].chunks(EFFECT_LEN).nth(mode.into())? else {
        return None;
    };
    let color = Rgb::new(red, green, blue);
    let period_ms = period_of(pace.into(), PACES);
    let brightness = Brightness::percent(((u32::from(level) * 100 + 127) / 255).max(1) as u8)?;
    Some(match mode {
        0 => LedEffect::Fixed { color },
        1 => LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        },
        _ => LedEffect::Cycle { period_ms, brightness },
    })
}

fn set_light(bytes: &mut [u8], effect: LedEffect) -> Option<()> {
    let (mode, change, color) = match effect {
        LedEffect::Off => {
            bytes[0] = DARK;
            return Some(());
        }
        LedEffect::Fixed { color } => (0, None, Some(color)),
        LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => (1, Some((brightness, period_ms)), Some(color)),
        LedEffect::Cycle { period_ms, brightness } => (2, Some((brightness, period_ms)), None),
        LedEffect::Unknown(_) => return None,
    };
    bytes[0] = mode;
    let effect = bytes[1..].chunks_mut(EFFECT_LEN).nth(mode.into())?;
    match change {
        Some((brightness, period)) => {
            effect[0] = (u32::from(brightness.value()) * 255 / 100).max(1) as u8;
            effect[1] = speed_of(period, PACES) as u8;
        }
        // As bright as it was, unless it was dark.
        None if effect[0] == 0 => effect[0] = 0xFF,
        None => {}
    }
    if let Some(color) = color {
        effect[2..].copy_from_slice(&color.to_bytes());
    }
    Some(())
}

fn buttons() -> Vec<Button> {
    [
        (role::LEFT, Remap::Mouse(1)),
        (role::RIGHT, Remap::Mouse(2)),
        (role::MIDDLE, Remap::Mouse(3)),
        (role::BACK, Remap::Mouse(4)),
        (role::FORWARD, Remap::Mouse(5)),
        // Underneath.
        (role::DPI, Remap::Special(Special::DpiCycle)),
    ]
    .into_iter()
    .enumerate()
    .map(|(slot, (role, own))| Button {
        role,
        place: BUTTONS_BLOCK.0,
        len: BUTTONS_BLOCK.1,
        at: 1 + 2 * slot,
        own,
    })
    .collect()
}

const JOBS: [([u8; 2], Remap); 20] = [
    ([0xA5, 0], Remap::Mouse(1)),
    ([0xA6, 0], Remap::Mouse(2)),
    ([0xA7, 0], Remap::Mouse(3)),
    ([0xA9, 0], Remap::Mouse(4)),
    ([0xAA, 0], Remap::Mouse(5)),
    ([0xFD, 0x15], Remap::Special(Special::DpiCycle)),
    ([0xFD, 0x2C], Remap::Special(Special::DpiUp)),
    ([0xFD, 0x2D], Remap::Special(Special::DpiDown)),
    ([0, 0], Remap::Nothing),
    ([0xE8, 0], Remap::Media(0xE9)),
    ([0xE9, 0], Remap::Media(0xEA)),
    ([0xEA, 0], Remap::Media(0xE2)),
    ([0xEC, 0], Remap::Media(0xCD)),
    ([0xEB, 0], Remap::Media(0xB7)),
    ([0xED, 0], Remap::Media(0xB5)),
    ([0xEE, 0], Remap::Media(0xB6)),
    ([0xF5, 0], Remap::Media(0x223)),
    ([0xF6, 0], Remap::Media(0x18A)),
    ([0xF9, 0], Remap::Media(0x192)),
    ([0xF7, 0], Remap::Media(0x183)),
];

/// Further on, the button that changes what the others do while it is held.
const HELD: usize = 16;

fn decode(bytes: &[u8]) -> Option<Remap> {
    if bytes.get(HELD) == Some(&0xFE) {
        return None;
    }
    let record = bytes.get(..2)?;
    JOBS.iter().find(|(known, _)| known == record).map(|(_, job)| *job)
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    JOBS.iter()
        .find(|(_, known)| *known == job)
        .map(|(record, _)| record.to_vec())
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
        lights: [[u8; 6]; 3],
        mode: u8,
        profile: u8,
        debounce: u8,
        page: usize,
        kept: usize,
        is_awake: bool,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Vec<Vec<u8>> {
        let len = report.len() - 1;
        let size = if len == 32 { 19 } else { 61 };
        let [_, command, page, kind, ref data @ ..] = *report else {
            panic!("too short");
        };
        // It tells its state by itself now and then.
        let mut status = vec![0; len];
        status[..3].copy_from_slice(&[0x47, SINGLE, 0]);
        status[10..14].copy_from_slice(&[66, 0, 1, 0]);
        if command == STATUS || !mouse.is_awake {
            return if mouse.is_awake { vec![status] } else { Vec::new() };
        }
        let mut answer = vec![0; len];
        answer[..3].copy_from_slice(&[command + 1, page, kind]);
        match (command, kind) {
            (PROFILES, 2) => answer[3] = mouse.profile,
            (PROFILES, 1) => mouse.profile = data[0],
            (DEBOUNCE, 1) => answer[3] = mouse.debounce,
            (DEBOUNCE, 2) => mouse.debounce = data[0],
            (LIGHTING, 7) => answer[3] = mouse.mode,
            (LIGHTING, 8) => mouse.mode = data[0],
            (LIGHTING, 3) => answer[3..9].copy_from_slice(&mouse.lights[usize::from(data[0])]),
            (LIGHTING, 4) => {
                assert_eq!(data[7], 0xFF);
                mouse.lights[usize::from(data[0])].copy_from_slice(&data[1..7]);
            }
            (BUTTONS | SETTINGS, 1) => {
                let block = if command == BUTTONS {
                    &mouse.buttons
                } else {
                    &mouse.settings
                };
                let pages = block.len().div_ceil(size) as u8;
                answer[1] = if data[0] == 0 { 0x80 | pages } else { data[0] };
                let part = block.chunks(size).nth(data[0].into()).unwrap();
                answer[3..3 + part.len()].copy_from_slice(part);
            }
            (BUTTONS, 4) => mouse.buttons[1 + 2 * usize::from(data[0])..][..2].copy_from_slice(&data[1..3]),
            (SETTINGS, 2) => {
                mouse.page = if page & 0x80 != 0 { 0 } else { page.into() };
                let at = mouse.page * size;
                let end = (at + size).min(mouse.settings.len());
                mouse.settings[at..end].copy_from_slice(&data[..end - at]);
            }
            (KEEP, 1) => mouse.kept += 1,
            other => panic!("{other:?} is never sent"),
        }
        vec![status, answer]
    }

    fn mouse() -> Answering<Mouse> {
        let mut settings = vec![0; 76];
        settings[..2].copy_from_slice(&[1, 1]);
        settings[RATE] = 4;
        settings[SLEEP..SLEEP + 2].copy_from_slice(&NEVER.to_le_bytes());
        settings[STEPS] = 0b11;
        set_step(&mut settings, 0, 800).unwrap();
        set_step(&mut settings, 1, 1600).unwrap();
        settings[75] = 0xEE;
        let mut keys = vec![0; 33];
        for button in buttons() {
            keys[button.at..][..2].copy_from_slice(&encode(button.own).unwrap());
        }
        let state = Mouse {
            settings,
            buttons: keys,
            lights: [[0xFF, 0xFF, 2, 1, 2, 3]; 3],
            mode: 0,
            profile: 0,
            debounce: 4,
            page: 0,
            kept: 0,
            is_awake: true,
        };
        Answering::with_many(state, answer)
    }

    fn open(fake: &Answering<Mouse>, product: u16) -> Result<SmallMouse, Error> {
        connect(Mm712::new(fake.clone(), product))
    }

    #[test]
    fn the_mouse_is_read_and_changed_by_cable_and_from_afar() {
        for product in [CABLE, RECEIVER] {
            let fake = mouse();
            let mut mouse = open(&fake, product).unwrap();
            assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(66));
            let image = mouse.read_image().unwrap();
            let options = mouse.options(&image);
            for (id, value) in [
                ("profile", 1),
                ("dpi-steps", 2),
                ("dpi-active", 2),
                ("dpi-step-2", 1600),
                ("report-rate", 1000),
                ("angle-snapping", 1),
                ("lift-off", 1),
                ("key-debounce", 4),
                ("auto-sleep", 0),
            ] {
                assert_eq!(number_of(&options, id), Some(value), "{id}");
            }
            mouse.set_option("dpi-steps", 3.into()).unwrap();
            mouse.set_option("dpi-step-3", 38000.into()).unwrap();
            mouse.set_option("auto-sleep", 900.into()).unwrap();
            mouse.set_option("key-debounce", 6.into()).unwrap();
            mouse.remap(role::BACK, Some(Remap::Media(0xE9))).unwrap();
            assert!(mouse.remap(role::LEFT, Some(Remap::Nothing)).is_err());
            assert!(
                mouse
                    .remap(role::BACK, Some(Remap::Key { usage: 4, modifiers: 0 }))
                    .is_err()
            );
            let cycle = OptionValue::Light(LedEffect::Cycle {
                period_ms: 1000,
                brightness: Brightness::percent(100).unwrap(),
            });
            assert_eq!(mouse.set_option(LIGHT, cycle).unwrap().value, cycle);
            let state = fake.state();
            assert_eq!(state.settings[STEPS], 0b111);
            assert_eq!(state.settings[24..28], [0x70, 0x94, 0x70, 0x94]);
            assert_eq!((state.settings[75], state.debounce, state.kept), (0xEE, 6, 6));
            assert_eq!(state.buttons[7..9], [0xE8, 0]);
            assert_eq!((state.mode, state.lights[2]), (2, [0xFF, 0xFF, 4, 1, 2, 3]));
        }
    }

    #[test]
    fn a_mouse_asleep_is_a_silence() {
        let fake = mouse();
        fake.state().is_awake = false;
        assert!(is_silence(&open(&fake, RECEIVER).err().unwrap()));
    }
}
