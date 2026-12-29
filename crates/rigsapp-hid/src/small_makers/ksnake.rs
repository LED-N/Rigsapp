//! K-snake's X11, Ajazz's AJ139 V2 MC and Noir's M2-NEX: one chip and one USB number. A request
//! and its answer are 64 bytes; the settings go together in one of each, the buttons in another.
//! The answers do not say what they answer: each is recognised by what it holds.

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, left, role};
use super::field::{Field, Steps};
use super::{DPI_ACTIVE, Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

/// The mouse by its cable, then its receiver.
pub const VENDORS: [u16; 2] = [0xA8A4, RECEIVER];
const RECEIVER: u16 = 0xA8A5;
const PRODUCT: u16 = 0x2255;
pub const USAGE: (u16, u16) = (0xFF01, 0x10);

pub fn is_known(vendor: u16, product: u16) -> bool {
    VENDORS.contains(&vendor) && product == PRODUCT
}

const REPORT_LEN: usize = 64;
const TIMEOUT: Duration = Duration::from_millis(800);

/// The only requests it is sent: how each starts.
const READ_BATTERY: &[u8] = &[0x55, 0x30, 0xA5, 0x0B, 0x2E, 1, 1];
const READ_SETTINGS: &[u8] = &[0x55, 0x0E, 0xA5, 0x0B, 0x2F, 1, 1];
const WRITE_SETTINGS: &[u8] = &[0x55, 0x0F, 0xAE, 0x0A, 0x2F, 1, 1];
const READ_BUTTONS: &[u8] = &[0x55, 0x08, 0xA5, 0x0B, 0x20];
const WRITE_BUTTONS: &[u8] = &[0x55, 0x09, 0xA5, 0x22, 0x20];
/// Shows an effect at once: the settings alone wait until the mouse wakes up.
const SHOW_LIGHT: &[u8] = &[0x55, 0x21, 0, 0, 3];
const SHOWN: usize = 10;

const SETTINGS: u32 = 0;
const SETTINGS_AT: usize = 9;
const SETTINGS_LEN: usize = 46;
const BUTTONS: u32 = 1;
const BUTTONS_AT: usize = 8;
const BUTTONS_LEN: usize = 32;

// In the settings.
const EFFECT: usize = 0;
const RATE: usize = 1;
const STEPS: usize = 2;
const ACTIVE: usize = 3;
const STEP: usize = 4;
const MOST_STEPS: usize = 6;
const WHEEL: usize = 39;
const LIFT_OFF: usize = 40;
const SLEEP: usize = 43;
/// Read one byte further than it is written.
const LAST: usize = SETTINGS_LEN - 1;

/// What a mouse that was never set starts from: its memory is then empty.
const NEW: [u8; STEP + 2 * MOST_STEPS] = [
    2, 4, 6, 3, 0x20, 3, 0xB0, 4, 0x40, 6, 0x80, 0x0C, 0x88, 0x13, 0xE0, 0x2E,
];
/// The same, from the direction of the wheel.
const NEW_END: [u8; 7] = [0, 1, 53, 2, 10, 0, 0x11];

pub struct Ksnake<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> Ksnake<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(250),
        }
    }

    fn send(&mut self, start: &[u8], at: usize, bytes: &[u8]) -> Result<(), Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let mut report = [0; 1 + REPORT_LEN];
        report[1..=start.len()].copy_from_slice(start);
        report[1 + at..1 + at + bytes.len()].copy_from_slice(bytes);
        Ok(self.transport.write(&report)?)
    }

    /// The first answer that `reads`. The receiver also sends reports nobody asked for.
    fn ask<A>(&mut self, request: &[u8], reads: impl Fn(&[u8]) -> Option<A>) -> Result<A, Error> {
        for _ in 0..2 {
            self.send(request, 0, &[])?;
            for _ in 0..8 {
                match self.transport.read(TIMEOUT)? {
                    Some(answer) => {
                        if let Some(answer) = reads(&answer) {
                            return Ok(answer);
                        }
                    }
                    None => break,
                }
            }
        }
        Err(silence())
    }
}

fn settings_of(answer: &[u8]) -> Option<Vec<u8>> {
    let mut settings = answer.get(SETTINGS_AT..SETTINGS_AT + SETTINGS_LEN)?.to_vec();
    let last = *answer.get(SETTINGS_AT + SETTINGS_LEN)?;
    settings[LAST] = last;
    // Nothing the maker's program knows of: it writes zeros there.
    settings[STEP + 2 * MOST_STEPS..WHEEL].fill(0);
    if [[0; 3], [0xFF; 3]].contains(&settings[STEP..STEP + 3].try_into().ok()?) {
        settings[..NEW.len()].copy_from_slice(&NEW);
        settings[WHEEL..].copy_from_slice(&NEW_END);
    }
    let steps = settings[STEPS];
    let is_right = (1..=4).contains(&settings[RATE])
        && (1..=MOST_STEPS as u8).contains(&steps)
        && (1..=steps).contains(&settings[ACTIVE]);
    is_right.then_some(settings)
}

fn buttons_of(answer: &[u8]) -> Option<Vec<u8>> {
    let buttons = answer.get(BUTTONS_AT..BUTTONS_AT + BUTTONS_LEN)?;
    buttons
        .chunks(4)
        .all(|record| !matches!(record[0], 0 | 0xFF))
        .then(|| buttons.to_vec())
}

impl<T: Transport + Send> Link for Ksnake<T> {
    fn read(&mut self, place: u32, _len: usize) -> Result<Vec<u8>, Error> {
        match place {
            SETTINGS => self.ask(READ_SETTINGS, settings_of),
            _ => self.ask(READ_BUTTONS, buttons_of),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let (start, at, len) = match place {
            SETTINGS => (WRITE_SETTINGS, SETTINGS_AT, SETTINGS_LEN),
            _ => (WRITE_BUTTONS, BUTTONS_AT, BUTTONS_LEN),
        };
        if bytes.len() != len {
            return Err(Error::Refused("this is not one of its blocks".to_owned()));
        }
        self.send(start, at, bytes)?;
        self.transport.read(TIMEOUT)?;
        sleep(self.settle);
        if place == SETTINGS {
            self.send(SHOW_LIGHT, SHOWN, &bytes[EFFECT..=EFFECT])?;
            self.transport.read(TIMEOUT)?;
            sleep(self.settle);
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let (percent, charging) = self.ask(READ_BATTERY, |answer| {
            let percent = *answer.get(8).filter(|percent| **percent <= 100)?;
            Some((percent, *answer.get(9)?))
        })?;
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            charging: match charging {
                0 => Charging::Discharging,
                1 if percent == 100 => Charging::Full,
                1 => Charging::Charging,
                other => Charging::Unknown(other),
            },
            raw: [percent, charging, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(
    mut link: Ksnake<T>,
    vendor: u16,
    usb_name: Option<&str>,
) -> Result<SmallMouse, Error> {
    link.read(SETTINGS, SETTINGS_LEN)?;
    let (maker, name) = model(usb_name.unwrap_or_default());
    let layout = Layout {
        maker,
        name: name.to_owned(),
        fields: fields(),
        buttons: Some(Buttons {
            list: buttons(),
            decode,
            encode,
        }),
        has_battery: vendor == RECEIVER || maker == "Ajazz",
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// Its USB name is all that tells the makers apart.
fn model(usb_name: &str) -> (&'static str, &'static str) {
    let name: String = usb_name.chars().filter(char::is_ascii_alphanumeric).collect();
    match name.to_lowercase().as_str() {
        "ajazzaj139v2mc" | "aj139v2mc" => ("Ajazz", "AJ139 V2 MC"),
        "m2nex" | "noirm2nex" => ("Noir", "M2-NEX"),
        _ => ("K-snake", "X11"),
    }
}

const WHOLE: (u32, usize) = (SETTINGS, SETTINGS_LEN);
/// How the page counts its effects.
const FIRST_EFFECT: i32 = 940;
const EFFECTS: i32 = 7;
/// Minutes, then seconds.
const SLEEPS: [(u8, i32); 7] = [
    (1, 60),
    (3, 180),
    (5, 300),
    (10, 600),
    (20, 1200),
    (30, 1800),
    (60, 3600),
];

fn fields() -> Vec<Field> {
    let steps = Steps {
        whole: WHOLE,
        count: STEPS,
        first: STEP,
        stride: 2,
        x: 0,
        has_y: false,
        is_big_endian: false,
        most: MOST_STEPS,
        range: (200, 12000, 100),
    };
    let numbers: Vec<(u8, i32)> = (1..=MOST_STEPS as u8).map(|step| (step, step.into())).collect();
    let mut fields = steps.fields();
    fields.extend([
        Field::codes(DPI_ACTIVE, WHOLE, ACTIVE, &numbers),
        Field::codes("report-rate", WHOLE, RATE, &[(1, 125), (2, 250), (3, 500), (4, 1000)]),
        // Low and high, as the page counts them.
        Field::codes("lift-off", WHOLE, LIFT_OFF, &[(1, 1), (2, 3)]),
        Field::switch("wheel-invert", WHOLE, WHEEL),
        Field::codes("auto-sleep", WHOLE, SLEEP, &SLEEPS),
        Field::new(
            "light-effect",
            OptionKind::Choice((0..EFFECTS).map(|effect| FIRST_EFFECT + effect).collect()),
            WHOLE,
            |bytes| Some(FIRST_EFFECT + i32::from(bytes[EFFECT])),
            |bytes, effect| {
                bytes[EFFECT] = u8::try_from(effect - FIRST_EFFECT).ok()?;
                Some(())
            },
        ),
    ]);
    fields
}

/// Not the turns of the wheel, which are records like the others.
fn buttons() -> Vec<Button> {
    [
        (role::LEFT, Remap::Mouse(1)),
        (role::RIGHT, Remap::Mouse(2)),
        (role::MIDDLE, Remap::Mouse(3)),
        (role::BACK, Remap::Mouse(4)),
        (role::FORWARD, Remap::Mouse(5)),
        (role::DPI, Remap::Special(Special::DpiCycle)),
    ]
    .into_iter()
    .enumerate()
    .map(|(slot, (role, own))| Button {
        role,
        place: BUTTONS,
        len: BUTTONS_LEN,
        at: 4 * slot,
        own,
    })
    .collect()
}

const KEY: u8 = 16;
const MOUSE: u8 = 32;
const SPECIAL: u8 = 33;
const MEDIA: u8 = 48;
const CONTROL: u8 = 240;
const DPI_LOOP: u8 = 85;

fn decode(bytes: &[u8]) -> Option<Remap> {
    Some(match *bytes.get(..4)? {
        [MOUSE, 0, ..] => Remap::Nothing,
        [MOUSE, click, ..] if click.is_power_of_two() && click <= 16 => Remap::Mouse(click.trailing_zeros() as u8 + 1),
        [KEY, modifiers, usage, _] => Remap::Key { usage, modifiers },
        [MEDIA, low, high, _] => Remap::Media(u16::from_le_bytes([low, high])),
        [SPECIAL, DPI_LOOP, ..] => Remap::Special(Special::DpiCycle),
        [CONTROL, 1, 1, _] => Remap::Special(Special::DpiUp),
        [CONTROL, 1, 2, _] => Remap::Special(Special::DpiDown),
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    Some(match job {
        Remap::Nothing => vec![MOUSE, 0, 0, 0],
        Remap::Mouse(button @ 1..=5) => vec![MOUSE, 1 << (button - 1), 0, 0],
        Remap::Key { usage, modifiers } => vec![KEY, left(modifiers), usage, 0],
        Remap::Media(usage) => {
            let [low, high] = usage.to_le_bytes();
            vec![MEDIA, low, high, 0]
        }
        Remap::Special(Special::DpiCycle) => vec![SPECIAL, DPI_LOOP, 0, 0],
        Remap::Special(Special::DpiUp) => vec![CONTROL, 1, 1, 0],
        Remap::Special(Special::DpiDown) => vec![CONTROL, 1, 2, 0],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{is_silence, number_of};
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        settings: [u8; SETTINGS_LEN],
        buttons: [u8; BUTTONS_LEN],
        shown: Option<u8>,
        is_awake: bool,
        writes: usize,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (1 + REPORT_LEN, 0));
        let request = &report[1..];
        if !mouse.is_awake {
            return Vec::new();
        }
        let mut answer = vec![0; REPORT_LEN];
        if request.starts_with(READ_SETTINGS) {
            answer[SETTINGS_AT..][..SETTINGS_LEN].copy_from_slice(&mouse.settings);
            answer[SETTINGS_AT + LAST] = 0;
            answer[SETTINGS_AT + SETTINGS_LEN] = mouse.settings[LAST];
        } else if request.starts_with(READ_BUTTONS) {
            answer[BUTTONS_AT..][..BUTTONS_LEN].copy_from_slice(&mouse.buttons);
        } else if request.starts_with(READ_BATTERY) {
            answer[8..10].copy_from_slice(&[64, 1]);
        } else if request.starts_with(WRITE_SETTINGS) {
            mouse.settings.copy_from_slice(&request[SETTINGS_AT..][..SETTINGS_LEN]);
            mouse.writes += 1;
        } else if request.starts_with(WRITE_BUTTONS) {
            mouse.buttons.copy_from_slice(&request[BUTTONS_AT..][..BUTTONS_LEN]);
            mouse.writes += 1;
        } else {
            assert!(request.starts_with(SHOW_LIGHT), "{request:?} is never sent");
            mouse.shown = Some(request[SHOWN]);
        }
        // One nobody asked for comes first.
        vec![vec![0xEE; 12], answer]
    }

    fn mouse() -> Answering<Mouse> {
        let mut settings = [0; SETTINGS_LEN];
        settings[..NEW.len()].copy_from_slice(&NEW);
        settings[WHEEL..].copy_from_slice(&NEW_END);
        let mut keys = [0; BUTTONS_LEN];
        for (record, button) in keys.chunks_mut(4).zip(buttons()) {
            record.copy_from_slice(&encode(button.own).unwrap());
        }
        keys[24..].copy_from_slice(&[33, 56, 1, 0, 33, 56, 255, 0]);
        Answering::with_many(
            Mouse {
                settings,
                buttons: keys,
                shown: None,
                is_awake: true,
                writes: 0,
            },
            answer,
        )
    }

    fn open(fake: &Answering<Mouse>, usb_name: &str) -> Result<SmallMouse, Error> {
        let mut link = Ksnake::new(fake.clone());
        link.settle = Duration::ZERO;
        connect(link, RECEIVER, Some(usb_name))
    }

    #[test]
    fn the_mouse_is_read_and_changed() {
        let fake = mouse();
        let mut mouse = open(&fake, "AJAZZ AJ139 V2 MC").unwrap();
        assert_eq!((mouse.maker(), mouse.name()), ("Ajazz", "AJ139 V2 MC"));
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(64));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", 6),
            ("dpi-active", 3),
            ("dpi-step-3", 1600),
            ("report-rate", 1000),
            ("lift-off", 1),
            ("auto-sleep", 600),
            ("light-effect", 942),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        for (button, job) in buttons().iter().zip(mouse.jobs(&image)) {
            assert_eq!(job, (button.role, Some(button.own)));
        }

        mouse.set_option("dpi-steps", 2.into()).unwrap();
        mouse.set_option("light-effect", 946.into()).unwrap();
        mouse.remap(role::BACK, Some(Remap::Media(0xE9))).unwrap();
        let state = fake.state();
        assert_eq!(state.settings[..STEP], [6, 4, 2, 1]);
        assert_eq!((state.shown, state.writes), (Some(6), 4));
        assert_eq!(state.settings[WHEEL..], NEW_END);
        assert_eq!(state.buttons[12..16], [MEDIA, 0xE9, 0, 0]);
    }

    #[test]
    fn a_new_mouse_has_the_settings_of_a_new_one() {
        let fake = mouse();
        fake.state().settings = [0xFF; SETTINGS_LEN];
        let mut mouse = open(&fake, "2.4G Dongle").unwrap();
        assert_eq!((mouse.maker(), mouse.name()), ("K-snake", "X11"));
        let image = mouse.read_image().unwrap();
        assert_eq!(number_of(&mouse.options(&image), "dpi-step-1"), Some(800));
    }

    #[test]
    fn a_mouse_asleep_is_a_silence() {
        let fake = mouse();
        fake.state().is_awake = false;
        assert!(is_silence(&open(&fake, "").err().unwrap()));
    }

    #[test]
    fn a_job_goes_back_and_forth() {
        for job in [
            Remap::Nothing,
            Remap::Mouse(5),
            Remap::Special(Special::DpiDown),
            Remap::Special(Special::DpiCycle),
            Remap::Media(0x192),
            Remap::Key { usage: 4, modifiers: 3 },
        ] {
            assert_eq!(decode(&encode(job).unwrap()), Some(job));
        }
        assert_eq!(decode(&[112, 1, 0, 0]), None);
    }
}
