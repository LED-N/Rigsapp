//! ROCCAT's Kone XP: a record of settings and one of buttons for each profile, in feature
//! reports. One is chosen first, then read or written whole; report 4 says when it is done.
//! The Kone Pro, Burst Core and Burst Pro keep the same record, shorter: only the lights of it
//! are documented.
//!
//! Report 9 is only a firmware number when read, but a factory reset when written: never sent.

use std::thread::sleep;
use std::time::Duration;

use super::buttons::{Button, Buttons, role};
use super::field::{Field, code_of, value_of};
use super::roccat::{DPI, ROCCAT, UNIT, effect};
use super::{DPI_ACTIVE, DPI_STEP, DPI_STEPS, Layout, Link, PROFILE, SmallMouse, silence};
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const USAGE: (u16, u16) = (0xFF01, 1);
pub const REPORTS: &[u8] = &[SELECT, ACTIVE_PROFILE, SETTINGS, BUTTONS, CONTROL];
const KONE_XP: u16 = 0x2C8B;

/// The ones with only lights: how long their record is, and where each lamp's colour is in it.
struct Lamps {
    product: u16,
    name: &'static str,
    len: usize,
    colours: &'static [usize],
}

const LAMPS: [Lamps; 3] = [
    Lamps {
        product: 0x2C88,
        name: "Kone Pro",
        len: 69,
        colours: &[0x26, 0x2B],
    },
    Lamps {
        product: 0x2DE6,
        name: "Burst Core",
        len: 63,
        colours: &[38],
    },
    Lamps {
        product: 0x2DE1,
        name: "Burst Pro",
        len: 63,
        colours: &[38, 48],
    },
];

pub fn is_known(vendor: u16, product: u16, usage: (u16, u16)) -> bool {
    vendor == ROCCAT && usage == USAGE && (product == KONE_XP || LAMPS.iter().any(|lamps| lamps.product == product))
}

const SELECT: u8 = 0x04;
const ACTIVE_PROFILE: u8 = 0x05;
const SETTINGS: u8 = 0x06;
const BUTTONS: u8 = 0x07;
/// Gives the lights back to the mouse.
const CONTROL: u8 = 0x0E;

const SETTINGS_LEN: usize = 174;
const BUTTONS_LEN: usize = 125;
const PROFILES: usize = 5;

pub struct Kone<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> Kone<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(150),
        }
    }

    fn wait(&mut self) -> Result<(), Error> {
        for _ in 0..10 {
            sleep(self.settle);
            match self.transport.read_feature(SELECT)?.get(1) {
                Some(1) => return Ok(()),
                Some(2) => return Err(Error::Refused("the mouse says no".to_owned())),
                _ => {}
            }
        }
        Err(silence())
    }

    fn active(&mut self) -> Result<u8, Error> {
        match self.transport.read_feature(ACTIVE_PROFILE)?.get(2) {
            Some(profile) if usize::from(*profile) < PROFILES => Ok(*profile),
            _ => Err(Error::Malformed("an unknown profile is in use")),
        }
    }

    fn record(&mut self, report: u8) -> Result<Vec<u8>, Error> {
        let (request, len) = match report {
            SETTINGS => (0x80, SETTINGS_LEN),
            _ => (0x90, BUTTONS_LEN),
        };
        let profile = self.active()?;
        self.transport.send_feature(&[SELECT, profile, request, 0])?;
        self.wait()?;
        let record = whole(&self.transport.read_feature(report)?, report, len)?;
        if record[2] != profile {
            return Err(Error::Malformed("the mouse answers for another profile"));
        }
        Ok(record)
    }
}

/// The record, when it is one: its length, then its sum at the end.
fn whole(answer: &[u8], report: u8, len: usize) -> Result<Vec<u8>, Error> {
    let mut record = answer
        .get(..len)
        .filter(|record| record[0] == report)
        .ok_or(Error::Malformed("a record of the mouse is too short"))?
        .to_vec();
    // Its length can be the one of the buffer it was read in.
    if usize::from(record[1]) != len && record[1] != answer.len() as u8 {
        return Err(Error::Malformed("a record of the mouse has another length"));
    }
    record[1] = len as u8;
    let sum = record[len - 2..].to_vec();
    seal(&mut record);
    if record[len - 2..] != sum {
        return Err(Error::Malformed("a record of the mouse has a wrong sum"));
    }
    Ok(record)
}

fn seal(record: &mut [u8]) {
    let end = record.len() - 2;
    let sum = record[..end]
        .iter()
        .fold(0u16, |sum, byte| sum.wrapping_add((*byte).into()));
    record[end..].copy_from_slice(&sum.to_le_bytes());
}

impl<T: Transport + Send> Link for Kone<T> {
    fn read(&mut self, place: u32, _len: usize) -> Result<Vec<u8>, Error> {
        match place as u8 {
            ACTIVE_PROFILE => Ok(vec![self.active()?]),
            report => self.record(report),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let profile = self.active()?;
        match (place as u8, bytes) {
            (ACTIVE_PROFILE, [wanted]) if usize::from(*wanted) < PROFILES => {
                let mut report = self.transport.read_feature(ACTIVE_PROFILE)?;
                report.truncate(4);
                if report.len() != 4 {
                    return Err(Error::Malformed("the profile's report is too short"));
                }
                report[..3].copy_from_slice(&[ACTIVE_PROFILE, 4, *wanted]);
                self.transport.send_feature(&report)?;
            }
            (report @ SETTINGS, record) | (report @ BUTTONS, record)
                if matches!(record.len(), SETTINGS_LEN | BUTTONS_LEN)
                    && record[0] == report
                    && usize::from(record[1]) == record.len()
                    && record[2] == profile =>
            {
                let mut record = record.to_vec();
                seal(&mut record);
                self.transport.send_feature(&record)?;
            }
            _ => return Err(Error::Refused("this is not a record of the profile in use".to_owned())),
        }
        self.wait()
    }
}

/// The lights of the shorter record, in the profile in use.
struct Lit<T: Transport> {
    transport: T,
    lamps: &'static Lamps,
    settle: Duration,
}

impl<T: Transport + Send> Link for Lit<T> {
    fn read(&mut self, _place: u32, _len: usize) -> Result<Vec<u8>, Error> {
        whole(&self.transport.read_feature(SETTINGS)?, SETTINGS, self.lamps.len)
    }

    fn write(&mut self, _place: u32, bytes: &[u8]) -> Result<(), Error> {
        let now = self.read(SETTINGS.into(), self.lamps.len)?;
        // The same profile, and nothing but its lights.
        if bytes.len() != now.len() || bytes[..MODE] != now[..MODE] {
            return Err(Error::Refused("this is not a record of the profile in use".to_owned()));
        }
        let mut record = bytes.to_vec();
        seal(&mut record);
        self.transport.send_feature(&record)?;
        sleep(self.settle);
        self.transport.send_feature(&[CONTROL, 6, 1, 0, 0, 0xFF])?;
        sleep(self.settle);
        Ok(())
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Kone<T>, product: u16) -> Result<SmallMouse, Error> {
    if let Some(lamps) = LAMPS.iter().find(|lamps| lamps.product == product) {
        let mut link = Lit {
            transport: link.transport,
            lamps,
            settle: link.settle,
        };
        link.read(SETTINGS.into(), lamps.len)?;
        let block = (SETTINGS.into(), lamps.len);
        let mut fields = lights(block, false);
        let names: &[&str] = match lamps.colours {
            [_] => &["effect-colour"],
            _ => &["left-light", "right-light"],
        };
        for (name, at) in names.iter().zip(lamps.colours) {
            fields.push(lamp(name, block, at - 2, &[0], 0));
        }
        let layout = Layout {
            maker: "ROCCAT",
            name: lamps.name.to_owned(),
            fields,
            ..Layout::default()
        };
        return Ok(SmallMouse::new(link, layout));
    }
    link.record(SETTINGS)?;
    let layout = Layout {
        maker: "ROCCAT",
        name: "Kone XP".to_owned(),
        fields: fields(),
        buttons: Some(Buttons {
            list: buttons(),
            decode,
            encode,
        }),
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

// In the record of settings.
/// A bit for each step in use.
const STEPS: usize = 5;
const ACTIVE: usize = 6;
const DPI_X: usize = 7;
const DPI_Y: usize = 0x11;
const COUNT: usize = 5;
const SNAPPING: usize = 0x1B;
const RATE: usize = 0x1D;
const MODE: usize = 0x1E;
const PACE: usize = 0x1F;
const BRIGHTNESS: usize = 0x20;
/// Six bytes for each lamp: 14, how strong, red, green, blue, 64.
const LAMP: usize = 0x24;
const LAMP_LEN: usize = 6;
/// Its highest bit: the lights follow one of the maker's themes.
const THEME: usize = 0xA3;

const WHOLE: (u32, usize) = (SETTINGS as u32, SETTINGS_LEN);

fn step(bytes: &[u8], from: usize, index: usize) -> i32 {
    let at = from + 2 * index;
    UNIT * i32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

/// Y goes with X.
fn set_step(bytes: &mut [u8], index: usize, dpi: i32) -> Option<()> {
    let dpi = u16::try_from(dpi / UNIT).ok()?.to_le_bytes();
    for from in [DPI_X, DPI_Y] {
        bytes[from + 2 * index..][..2].copy_from_slice(&dpi);
    }
    Some(())
}

/// How many are in use, when they are the first ones: the maker's program can also leave holes.
fn steps(bytes: &[u8]) -> Option<usize> {
    let count = bytes[STEPS].trailing_ones() as usize;
    ((1..=COUNT).contains(&count) && bytes[STEPS].count_ones() as usize == count).then_some(count)
}

fn fields() -> Vec<Field> {
    let profiles: Vec<(u8, i32)> = (0..PROFILES as u8).map(|index| (index, i32::from(index) + 1)).collect();
    let mut fields = vec![
        Field::codes(PROFILE, (ACTIVE_PROFILE.into(), 1), 0, &profiles),
        Field::new(
            DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: COUNT as i32,
                step: 1,
            },
            WHOLE,
            |bytes| steps(bytes).map(|count| count as i32),
            |bytes, wanted| {
                let before = steps(bytes)?;
                let last = step(bytes, DPI_X, before - 1);
                for index in before..usize::try_from(wanted).ok()? {
                    if step(bytes, DPI_X, index) == 0 {
                        set_step(bytes, index, last)?;
                    }
                }
                bytes[STEPS] = (1 << wanted) - 1;
                Some(())
            },
        ),
        Field::new(
            DPI_ACTIVE,
            OptionKind::Choice((1..=COUNT as i32).collect()),
            WHOLE,
            |bytes| Some(i32::from(bytes[ACTIVE]) + 1),
            |bytes, active| {
                let index = active - 1;
                bytes[ACTIVE] = (bytes[STEPS] >> index & 1 != 0).then_some(index as u8)?;
                Some(())
            },
        ),
    ];
    fields.extend((0..COUNT).map(|index| {
        Field::new(
            format!("{DPI_STEP}{}", index + 1),
            DPI,
            WHOLE,
            move |bytes| Some(step(bytes, DPI_X, index)).filter(|dpi| *dpi > 0),
            move |bytes, dpi| set_step(bytes, index, dpi),
        )
    }));
    fields.extend([
        Field::codes("report-rate", WHOLE, RATE, &[(0, 125), (1, 250), (2, 500), (3, 1000)]),
        super::field::flag("angle-snapping", WHOLE, SNAPPING, 1),
    ]);
    fields.extend(lights(WHOLE, true));
    const LEFT: [usize; 9] = [0, 1, 2, 3, 4, 5, 6, 7, 8];
    const RIGHT: [usize; 9] = [9, 10, 11, 12, 13, 14, 15, 16, 17];
    fields.extend([
        lamp("left-light", WHOLE, LAMP, &LEFT, 0x64),
        lamp("right-light", WHOLE, LAMP, &RIGHT, 0x64),
        lamp("wheel-light", WHOLE, LAMP, &[18], 0x64),
        lamp("dpi-button-light", WHOLE, LAMP, &[19], 0x64),
    ]);
    fields
}

const EFFECTS: [(u8, i32); 7] = [
    (0, effect::OFF),
    (1, effect::STEADY),
    (3, effect::BREATHING),
    (2, effect::BLINKING),
    (4, effect::HEARTBEAT),
    (0x0A, effect::WAVE),
    (9, effect::AIMO),
];

fn shows(effects: &'static [u8]) -> impl Fn(&[u8]) -> bool {
    move |bytes| effects.contains(&bytes[MODE])
}

fn lights(block: (u32, usize), has_aimo: bool) -> Vec<Field> {
    let mut effects: Vec<i32> = EFFECTS.iter().map(|(_, effect)| *effect).collect();
    if !has_aimo {
        // Neither its own effect, nor darkness, is documented for the short record.
        effects.retain(|effect| !matches!(*effect, effect::AIMO | effect::OFF));
    }
    vec![
        Field::new(
            "light-effect",
            OptionKind::Choice(effects),
            block,
            |bytes| value_of(&EFFECTS, bytes[MODE]),
            |bytes, effect| {
                bytes[MODE] = code_of(&EFFECTS, effect)?;
                if !(1..=11).contains(&bytes[PACE]) {
                    bytes[PACE] = 6;
                }
                if bytes[BRIGHTNESS] == 0 && !matches!(effect, effect::OFF | effect::AIMO) {
                    bytes[BRIGHTNESS] = 0xFF;
                }
                Some(())
            },
        ),
        Field::new(
            "brightness",
            OptionKind::Range {
                min: 0,
                max: 100,
                step: 5,
            },
            block,
            // Rounded to the nearest five.
            |bytes| Some((i32::from(bytes[BRIGHTNESS]) * 20 + 127) / 255 * 5),
            |bytes, percent| {
                bytes[BRIGHTNESS] = ((percent * 255 + 50) / 100) as u8;
                Some(())
            },
        )
        .only_if(shows(&[1, 2, 3, 4, 0x0A])),
        // From 11, the slowest, to 1.
        Field::new(
            "light-speed",
            OptionKind::Range {
                min: 0,
                max: 100,
                step: 10,
            },
            block,
            |bytes| {
                (1..=11)
                    .contains(&bytes[PACE])
                    .then(|| 10 * (11 - i32::from(bytes[PACE])))
            },
            |bytes, percent| {
                bytes[PACE] = (11 - percent / 10) as u8;
                Some(())
            },
        )
        .only_if(shows(&[2, 3, 4, 0x0A])),
    ]
}

/// The colour of lamps that go together; the first one tells it.
fn lamp(id: &str, block: (u32, usize), first: usize, lamps: &'static [usize], end: u8) -> Field {
    Field::light(
        id,
        &[1],
        block,
        move |bytes| {
            let at = first + LAMP_LEN * lamps.first()? + 2;
            Some(LedEffect::Fixed {
                color: Rgb::from_bytes(bytes.get(at..at + 3)?.try_into().ok()?),
            })
        },
        move |bytes, effect| {
            let LedEffect::Fixed { color } = effect else {
                return None;
            };
            for lamp in lamps {
                let at = first + LAMP_LEN * lamp;
                bytes[at..at + 2].copy_from_slice(&[0x14, 0xFF]);
                bytes[at + 2..at + 5].copy_from_slice(&color.to_bytes());
                if end != 0 {
                    bytes[at + 5] = end;
                }
            }
            if bytes.len() == SETTINGS_LEN {
                bytes[THEME] &= 0x7F;
            }
            Some(())
        },
    )
    .only_if(shows(&[1, 2, 3, 4]))
}

/// Not the turns of the wheel, nor what each does while Easy-Shift is held. What the thumb
/// buttons do on a new mouse is not documented: they cannot go back to it.
fn buttons() -> Vec<Button> {
    const NOT_KNOWN: Remap = Remap::Special(Special::WheelMode);
    [
        (0, role::LEFT, Remap::Mouse(1)),
        (1, role::RIGHT, Remap::Mouse(2)),
        (2, role::MIDDLE, Remap::Mouse(3)),
        (3, role::TILT_LEFT, Remap::Special(Special::TiltLeft)),
        (4, role::TILT_RIGHT, Remap::Special(Special::TiltRight)),
        (7, role::FORWARD, Remap::Mouse(5)),
        (8, role::BACK, Remap::Mouse(4)),
        (9, role::SIDE, NOT_KNOWN),
        (10, role::SIDE + 1, NOT_KNOWN),
        (11, role::SIDE + 2, NOT_KNOWN),
        (12, role::SIDE + 3, NOT_KNOWN),
    ]
    .into_iter()
    .map(|(slot, role, own)| Button {
        role,
        place: BUTTONS.into(),
        len: BUTTONS_LEN,
        at: 3 + 4 * slot,
        own,
    })
    .collect()
}

fn decode(bytes: &[u8]) -> Option<Remap> {
    Some(match *bytes.get(..4)? {
        [0, 0, 0, 0] => Remap::Nothing,
        [0, 0, click @ 1..=3, 1] => Remap::Mouse(click),
        [0, 0, 5, 1] => Remap::Mouse(5),
        [0, 0, 6, 1] => Remap::Mouse(4),
        [0, 0, 7, 1] => Remap::Special(Special::TiltLeft),
        [0, 0, 8, 1] => Remap::Special(Special::TiltRight),
        [0, 0, 1, 2] => Remap::Special(Special::DpiCycle),
        [0, 0, 2, 2] => Remap::Special(Special::DpiUp),
        [0, 0, 3, 2] => Remap::Special(Special::DpiDown),
        [0, 0, 1, 0x0A] => Remap::Special(Special::Hypershift),
        _ => return None,
    })
}

fn encode(job: Remap) -> Option<Vec<u8>> {
    let (value, kind) = match job {
        Remap::Nothing => (0, 0),
        Remap::Mouse(click @ 1..=3) => (click, 1),
        Remap::Mouse(4) => (6, 1),
        Remap::Mouse(5) => (5, 1),
        Remap::Special(special) => match special {
            Special::TiltLeft => (7, 1),
            Special::TiltRight => (8, 1),
            Special::DpiCycle => (1, 2),
            Special::DpiUp => (2, 2),
            Special::DpiDown => (3, 2),
            _ => return None,
        },
        _ => return None,
    };
    Some(vec![0, 0, value, kind])
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::logitech_hidpp20::options::OptionValue;
    use crate::transport::TransportError;
    use std::sync::{Arc, Mutex, MutexGuard};

    struct Mouse {
        active: u8,
        /// The report chosen, and for which profile.
        chosen: (u8, u8),
        settings: Vec<Vec<u8>>,
        buttons: Vec<Vec<u8>>,
        writes: Vec<u8>,
    }

    /// Each report is read by its number.
    #[derive(Clone)]
    struct Fake(Arc<Mutex<Mouse>>);

    impl Fake {
        fn state(&self) -> MutexGuard<'_, Mouse> {
            self.0.lock().unwrap()
        }
    }

    impl Transport for Fake {
        fn can_write(&self, _report_id: u8) -> bool {
            true
        }

        fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
            panic!("{report:?} is never sent")
        }

        fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            Ok(None)
        }

        fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
            take(&mut self.state(), report);
            Ok(())
        }

        fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
            Ok(answer(&self.state(), report_id))
        }
    }

    fn sealed(mut record: Vec<u8>) -> Vec<u8> {
        record[1] = record.len() as u8;
        seal(&mut record);
        record
    }

    fn settings(profile: u8, len: usize) -> Vec<u8> {
        let mut record = vec![0; len];
        record[0] = SETTINGS;
        record[2] = profile;
        record[STEPS..STEPS + 6].copy_from_slice(&[0b11, 1, 8, 0, 16, 0]);
        record[DPI_Y..DPI_Y + 4].copy_from_slice(&[8, 0, 16, 0]);
        record[RATE] = 3;
        record[MODE..=BRIGHTNESS].copy_from_slice(&[9, 0xFF, 0]);
        sealed(record)
    }

    fn mouse(len: usize) -> Fake {
        let keys = |profile| {
            let mut record = vec![0; BUTTONS_LEN];
            record[0] = BUTTONS;
            record[2] = profile;
            record[3..11].copy_from_slice(&[0, 0, 1, 1, 0, 0, 2, 1]);
            sealed(record)
        };
        Fake(Arc::new(Mutex::new(Mouse {
            active: 0,
            chosen: (0, 0),
            settings: (0..5).map(|profile| settings(profile, len)).collect(),
            buttons: (0..5).map(keys).collect(),
            writes: Vec::new(),
        })))
    }

    fn answer(mouse: &Mouse, report: u8) -> Vec<u8> {
        let profile = usize::from(mouse.chosen.0);
        match report {
            SELECT => vec![SELECT, 1, 0, 0],
            ACTIVE_PROFILE => vec![ACTIVE_PROFILE, 4, mouse.active, 0],
            SETTINGS => mouse.settings[profile].clone(),
            BUTTONS => {
                assert_eq!(mouse.chosen.1, 0x90);
                mouse.buttons[profile].clone()
            }
            _ => panic!("report {report} is never read"),
        }
    }

    fn take(mouse: &mut Mouse, report: &[u8]) {
        match *report {
            [SELECT, profile, what, 0] => {
                mouse.chosen = (profile, what);
                return;
            }
            [ACTIVE_PROFILE, 4, profile, 0] => mouse.active = profile,
            [CONTROL, 6, 1, 0, 0, 0xFF] => {}
            [SETTINGS, ..] => mouse.settings[usize::from(report[2])] = report.to_vec(),
            [BUTTONS, ..] => mouse.buttons[usize::from(report[2])] = report.to_vec(),
            _ => panic!("{report:?} is never sent"),
        }
        mouse.writes.push(report[0]);
    }

    fn open(fake: &Fake, product: u16) -> Result<SmallMouse, Error> {
        let mut link = Kone::new(fake.clone());
        link.settle = Duration::ZERO;
        connect(link, product)
    }

    #[test]
    fn the_kone_xp_is_read_and_changed() {
        let fake = mouse(SETTINGS_LEN);
        let mut mouse = open(&fake, KONE_XP).unwrap();
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", 1),
            ("dpi-steps", 2),
            ("dpi-active", 2),
            ("dpi-step-2", 800),
            ("report-rate", 1000),
            ("light-effect", effect::AIMO),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }

        mouse.set_option("profile", 3.into()).unwrap();
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("dpi-step-3", 1600.into()).unwrap();
        mouse.set_option("light-effect", effect::BREATHING.into()).unwrap();
        mouse.set_option("light-speed", 100.into()).unwrap();
        let color = Rgb::new(1, 2, 3);
        mouse
            .set_option("right-light", OptionValue::Light(LedEffect::Fixed { color }))
            .unwrap();
        mouse.remap(role::SIDE, Some(Remap::Mouse(3))).unwrap();
        assert!(mouse.remap(role::SIDE, None).is_err());
        let state = fake.state();
        assert_eq!(state.settings[0], settings(0, SETTINGS_LEN));
        let record = &state.settings[2];
        assert_eq!(record[STEPS..=ACTIVE], [0b111, 1]);
        assert_eq!((record[DPI_X + 4], record[DPI_Y + 4]), (32, 32));
        assert_eq!(record[MODE..=BRIGHTNESS], [3, 1, 0xFF]);
        let last = LAMP + 17 * LAMP_LEN;
        assert_eq!(record[last..last + 6], [0x14, 0xFF, 1, 2, 3, 0x64]);
        assert_eq!(record[last + 6], 0);
        assert!(whole(record, SETTINGS, SETTINGS_LEN).is_ok());
        assert_eq!(state.buttons[2][39..43], [0, 0, 3, 1]);
        assert_eq!(state.writes.len(), 7);
    }

    #[test]
    fn the_lights_of_the_burst_pro_are_changed_alone() {
        let fake = mouse(63);
        let mut mouse = open(&fake, 0x2DE1).unwrap();
        mouse.set_option("light-effect", effect::STEADY.into()).unwrap();
        let color = Rgb::new(9, 8, 7);
        mouse
            .set_option("right-light", OptionValue::Light(LedEffect::Fixed { color }))
            .unwrap();
        let state = fake.state();
        let (before, after) = (settings(0, 63), &state.settings[0]);
        assert_eq!(after[..MODE], before[..MODE]);
        assert_eq!(after[46..51], [0x14, 0xFF, 9, 8, 7]);
        assert_eq!(state.writes, [SETTINGS, CONTROL].repeat(2));
        // A record that does not add up is left alone.
        drop(state);
        fake.state().settings[0][40] ^= 1;
        assert!(open(&fake, 0x2DE1).is_err());
    }
}
