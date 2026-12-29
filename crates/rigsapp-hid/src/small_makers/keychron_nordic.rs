//! Keychron's mice with a Nordic chip: the 4K ones, and the light 8K ones (G3 Air, LM7 Air). The
//! frames are those of [`super::darmoshark`]; the settings are laid out in two other ways.

use super::darmoshark::{
    BUTTON, Command, Darmoshark, NUMBERS, RECORD, SAVE, STATUS, button_index, mouse_buttons, step_colours, steps,
};
use super::field::{Field, degrees, flag, kind_of, value_of};
use super::keychron::KEYCHRON;
use super::{Layout, Link, PROFILE as PROFILE_ID, SmallMouse, unknown_place};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

/// By its cable, what its receiver calls it, and its name.
const MODELS_4K: [(u16, u16, &str); 6] = [
    (0xD040, 0x0621, "M4 4K"),
    (0xD046, 0x0624, "M6 4K"),
    (0xD03C, 0x07A0, "M3 4K"),
    (0xD037, 0x0620, "M3 Mini 4K"),
    (0xD041, 0x0622, "M3 Mini 4K"),
    (0xD045, 0x0623, "M2 4K"),
];
const MODELS_8K: [(u16, &str); 2] = [(0xD077, "G3 Air"), (0x2801, "LM7 Air")];
const RECEIVERS_8K: [u16; 2] = [0xD05B, 0xD078];
const LEMOKEY: u16 = 0x362D;

/// Any other number on this collection is a 4K receiver.
pub fn is_known(vendor: u16) -> bool {
    vendor == KEYCHRON
}

const VERSION: Command = [0, 0x81, 0];
const CHOOSE_PROFILE_4K: Command = [2, 0x82, 1];
const CHOOSE_PROFILE_8K: Command = [2, 0x82, 2];
const READ_BUTTONS: Command = [3, 0x81, 1];
const WRITE_BUTTON: Command = [3, 0x85, 4];
/// The sensor of the 8K ones, everything of the 4K ones.
const READ_SENSOR: Command = [4, 0x81, 1];
const WRITE_4K: Command = [4, 0xB5, 2];
const WRITE_SENSOR: Command = [4, 0xBC, 2];
const READ_SYSTEM: Command = [4, 0x83, 3];

const SETTINGS_4K: (u32, usize) = (1, 51);
const SENSOR: (u32, usize) = (2, 54);
const SYSTEM: u32 = 3;
const PROFILE: (u32, usize) = (4, 1);
/// What a frame says before its data.
const HEAD: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Generation {
    FourK,
    /// With the length of its system's settings: the recent ones keep a rate without cable apart.
    EightK(usize),
}

pub struct Nordic<T: Transport> {
    frames: Darmoshark<T>,
    generation: Generation,
    product: u16,
}

impl<T: Transport> Nordic<T> {
    pub fn new(transport: T, product: u16) -> Self {
        let is_8k = MODELS_8K.iter().any(|model| model.0 == product);
        let is_cable = is_8k || MODELS_4K.iter().any(|model| model.0 == product);
        Self {
            frames: Darmoshark::routed(transport, !is_cable),
            generation: if is_8k || RECEIVERS_8K.contains(&product) {
                Generation::EightK(SYSTEM_LEN)
            } else {
                Generation::FourK
            },
            product,
        }
    }

    fn ask(&mut self, command: Command, data: &[u8]) -> Result<Vec<u8>, Error> {
        self.frames.ask(command, self.frames.route, data)
    }

    /// What the settings say after the head, up to `len`.
    fn block(&mut self, command: Command, len: usize) -> Result<Vec<u8>, Error> {
        let answer = self.ask(command, &[])?;
        Ok(answer[HEAD..HEAD + len].to_vec())
    }

    /// Where the charge, the level and the profile are in its status.
    fn status(&mut self) -> Result<[u8; 3], Error> {
        let answer = self.ask(STATUS, &[])?;
        let first = if self.generation == Generation::FourK { 5 } else { 10 };
        Ok([answer[first], answer[first + 1], answer[first + 2]])
    }

    /// Its name; the receiver says which mouse it is for.
    fn meet(&mut self) -> Result<&'static str, Error> {
        let refused = || Error::Refused("an unknown model".to_owned());
        // For whoever is plugged in: only the 8K ones say a maker's number.
        let who = self.frames.ask(STATUS, 0, &[])?;
        let maker = u16::from_le_bytes([who[6], who[7]]);
        let says_maker = [KEYCHRON, LEMOKEY].contains(&maker);
        let version = self.ask(VERSION, &[])?;
        match self.generation {
            Generation::FourK if says_maker => Err(refused()),
            Generation::FourK => {
                let told = u16::from_le_bytes([version[4], version[5]]);
                MODELS_4K
                    .iter()
                    .find(|(product, id, _)| *product == self.product || *id == told)
                    .map(|model| model.2)
                    .ok_or_else(refused)
            }
            Generation::EightK(_) => {
                let product = if self.frames.route == 0 {
                    self.product
                } else if says_maker {
                    u16::from_le_bytes([who[8], who[9]])
                } else {
                    return Err(refused());
                };
                if (version[9], version[8]) >= (1, 0x60) {
                    self.generation = Generation::EightK(LONG_SYSTEM_LEN);
                }
                MODELS_8K
                    .iter()
                    .find(|model| model.0 == product)
                    .map(|model| model.1)
                    .ok_or_else(refused)
            }
        }
    }
}

impl<T: Transport + Send> Link for Nordic<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match place {
            place if (place, len) == PROFILE => Ok(vec![self.status()?[2]]),
            place if (place, len) == SETTINGS_4K || (place, len) == SENSOR => self.block(READ_SENSOR, len),
            SYSTEM => self.block(READ_SYSTEM, len),
            _ => {
                let at = HEAD + RECORD * usize::from(button_index(place)?);
                let answer = self.ask(READ_BUTTONS, &[])?;
                Ok(answer.get(at..at + len).ok_or_else(unknown_place)?.to_vec())
            }
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let (command, data) = match place {
            place if place == PROFILE.0 => {
                let command = if self.generation == Generation::FourK {
                    CHOOSE_PROFILE_4K
                } else {
                    CHOOSE_PROFILE_8K
                };
                // The mouse keeps it by itself.
                return self.ask(command, bytes).map(|_| ());
            }
            place if place == SETTINGS_4K.0 => (WRITE_4K, only_known(bytes)),
            place if place == SENSOR.0 => (WRITE_SENSOR, bytes.to_vec()),
            SYSTEM => ([4, 0x80 | bytes.len() as u8, 4], bytes.to_vec()),
            _ => (WRITE_BUTTON, [&[button_index(place)?], bytes].concat()),
        };
        self.ask(command, &data)?;
        self.ask(SAVE, &[]).map(|_| ())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let [charge, percent, _] = self.status()?;
        let is_4k = self.generation == Generation::FourK;
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent.min(100)),
            charging: match charge {
                1 => Charging::Charging,
                3 if is_4k => Charging::Charging,
                2 => Charging::Full,
                _ => Charging::Discharging,
            },
            raw: [charge, percent, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Nordic<T>) -> Result<SmallMouse, Error> {
    let name = link.meet()?;
    let is_wireless = link.frames.route != 0;
    let (mut fields, buttons) = match link.generation {
        Generation::FourK => (fields_4k(), None),
        Generation::EightK(len) => (fields_8k(len, is_wireless), Some(mouse_buttons(BUTTON))),
    };
    fields.insert(0, Field::codes(PROFILE_ID, PROFILE, 0, &NUMBERS));
    let layout = Layout {
        maker: "Keychron",
        name: name.to_owned(),
        fields,
        buttons,
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// Flags of the 4K ones.
const ANGLE_SNAPPING: u8 = 0x01;
const RIPPLE: u8 = 0x10;
const MOTION_SYNC: u8 = 0x20;
const WHEEL_BACKWARDS: u8 = 0x80;
const FLAGS: u8 = ANGLE_SNAPPING | RIPPLE | MOTION_SYNC | WHEEL_BACKWARDS;
/// Their places.
const DPI_END: usize = 24;
const LIFT: usize = 39;
const SLEEP: usize = 46;
const DEBOUNCE: usize = 50;

/// Keychron's own page sends only this, and nothing where it knows nothing.
fn only_known(bytes: &[u8]) -> Vec<u8> {
    let mut sent = vec![0; bytes.len()];
    sent[..DPI_END].copy_from_slice(&bytes[..DPI_END]);
    sent[0] &= FLAGS;
    sent[LIFT] = bytes[LIFT];
    sent[SLEEP..].copy_from_slice(&bytes[SLEEP..]);
    // The time before it sleeps goes twice, and is told in the second place.
    sent.copy_within(SLEEP + 2..SLEEP + 4, SLEEP);
    sent
}

fn fields_4k() -> Vec<Field> {
    let whole = SETTINGS_4K;
    let mut fields = steps(whole, [2, 3, 4], 26_000);
    fields.extend([
        Field::codes(
            "report-rate",
            whole,
            1,
            &[(0, 125), (2, 500), (3, 1000), (4, 2000), (5, 4000)],
        ),
        Field::codes("lift-off", whole, LIFT, &[(1, 1), (2, 2)]),
        flag("motion-sync", whole, 0, MOTION_SYNC),
        flag("angle-snapping", whole, 0, ANGLE_SNAPPING),
        flag("ripple-control", whole, 0, RIPPLE),
        flag("wheel-invert", whole, 0, WHEEL_BACKWARDS),
        Field::range("debounce", whole, DEBOUNCE, (0, 20, 1), 1),
        sleep(whole, [SLEEP + 2, SLEEP]),
    ]);
    fields
}

const MINUTES: [i32; 9] = [1, 3, 5, 10, 15, 30, 60, 120, 240];

/// Told at the first place, and given to both.
fn sleep(whole: (u32, usize), [told, other]: [usize; 2]) -> Field {
    Field::new(
        "auto-sleep",
        OptionKind::Choice(MINUTES.map(|minutes| minutes * 60).to_vec()),
        whole,
        move |bytes| Some(u16::from_le_bytes([bytes[told], bytes[told + 1]]).into()),
        move |bytes, seconds| {
            let seconds = u16::try_from(seconds).ok()?.to_le_bytes();
            bytes[told..told + 2].copy_from_slice(&seconds);
            bytes[other..other + 2].copy_from_slice(&seconds);
            Some(())
        },
    )
}

const SYSTEM_LEN: usize = 24;
const LONG_SYSTEM_LEN: usize = 32;
const GEARS: usize = 6;
const RATES: [(u8, i32); GEARS] = [(0, 125), (2, 500), (3, 1000), (4, 2000), (5, 4000), (6, 8000)];

fn fields_8k(system_len: usize, is_wireless: bool) -> Vec<Field> {
    let system = (SYSTEM, system_len);
    let mut fields = steps(SENSOR, [10, 9, 11], 30_000);
    // Where the gear in use, the gears there are, and their rates are kept.
    let rate = if is_wireless && system_len == LONG_SYSTEM_LEN {
        [24, 25, 26]
    } else {
        [4, 16, 17]
    };
    fields.extend(step_colours(SENSOR, 39));
    fields.extend([
        gears(system, rate),
        Field::codes("lift-off-mm", SENSOR, 7, &[(0, 7), (1, 10), (2, 20)]),
        Field::switch("high-performance", SENSOR, 4),
        Field::switch("motion-sync", SENSOR, 2),
        Field::switch("angle-snapping", SENSOR, 0),
        Field::switch("ripple-control", SENSOR, 1),
        degrees(SENSOR, 8, 90),
        Field::range("debounce", system, 5, (0, 20, 1), 1),
        sleep(system, [0, 2]),
    ]);
    fields
}

/// A rate that no gear has takes the place of the one in use.
fn gears(whole: (u32, usize), [active, used, table]: [usize; 3]) -> Field {
    Field::new(
        "report-rate",
        kind_of(&RATES),
        whole,
        move |bytes| value_of(&RATES, bytes[table + usize::from(bytes[active]).min(GEARS - 1)]),
        move |bytes, wanted| {
            let (code, _) = RATES.iter().find(|(_, rate)| *rate == wanted)?;
            let count = (bytes[used].count_ones() as usize).clamp(1, GEARS);
            let in_use = usize::from(bytes[active]).min(count - 1);
            match bytes[table..table + count].iter().position(|known| known == code) {
                Some(gear) => bytes[active] = gear as u8,
                None => bytes[table + in_use] = *code,
            }
            Some(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use crate::razer::{Remap, Special};

    struct Mouse {
        /// Behind which receiver.
        receiver: bool,
        is_8k: bool,
        settings: Vec<u8>,
        system: Vec<u8>,
        buttons: Vec<u8>,
        profile: u8,
        unsaved: bool,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(report.len(), 65);
        let frame = &report[1..];
        let sum = frame.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        assert_eq!(sum, 0xA1);
        let mut reply = vec![0; 64];
        reply[..4].copy_from_slice(&frame[..4]);
        let command = [frame[0] & !0x40, frame[2], frame[3]];
        match (command, mouse.is_8k) {
            (STATUS, true) => {
                reply[6..10].copy_from_slice(&[0x34, 0x34, 0x77, 0xD0]);
                reply[10..13].copy_from_slice(&[0, 64, mouse.profile]);
            }
            (STATUS, false) => reply[5..8].copy_from_slice(&[3, 80, mouse.profile]),
            (_, _) if mouse.receiver && frame[0] & 0x40 == 0 => return None,
            (VERSION, true) => reply[8..10].copy_from_slice(&[0x61, 1]),
            (VERSION, false) => reply[4..6].copy_from_slice(&0x07A0u16.to_le_bytes()),
            (CHOOSE_PROFILE_8K, true) | (CHOOSE_PROFILE_4K, false) => mouse.profile = frame[4],
            (READ_SENSOR, _) => reply[4..4 + mouse.settings.len()].copy_from_slice(&mouse.settings),
            (WRITE_SENSOR, true) | (WRITE_4K, false) => {
                let len = mouse.settings.len();
                mouse.settings.copy_from_slice(&frame[4..4 + len]);
                mouse.unsaved = true;
            }
            (READ_SYSTEM, true) => reply[4..36].copy_from_slice(&mouse.system),
            ([4, 0xA0, 4], true) => {
                mouse.system.copy_from_slice(&frame[4..36]);
                mouse.unsaved = true;
            }
            (READ_BUTTONS, true) => reply[4..24].copy_from_slice(&mouse.buttons),
            (WRITE_BUTTON, true) => {
                let at = 4 * usize::from(frame[4]);
                mouse.buttons[at..at + 4].copy_from_slice(&frame[5..9]);
                mouse.unsaved = true;
            }
            (SAVE, _) => mouse.unsaved = false,
            other => panic!("{other:?} is never sent"),
        }
        Some(reply)
    }

    #[test]
    fn a_4k_mouse_is_known_by_its_receiver() {
        let mut settings = vec![0; SETTINGS_4K.1];
        settings[..4].copy_from_slice(&[MOTION_SYNC, 3, 0b11, 1]);
        settings[4..12].copy_from_slice(&[0x20, 3, 0x20, 3, 0x40, 6, 0x40, 6]);
        settings[LIFT] = 1;
        settings[SLEEP + 2..].copy_from_slice(&[0x2C, 1, 8]);
        let fake = Answering::new(
            Mouse {
                receiver: true,
                is_8k: false,
                settings,
                system: Vec::new(),
                buttons: Vec::new(),
                profile: 0,
                unsaved: false,
            },
            answer,
        );
        let mut mouse = connect(Nordic::new(fake.clone(), 0xD030)).unwrap();
        assert_eq!((mouse.maker(), mouse.name()), ("Keychron", "M3 4K"));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", 2),
            ("dpi-active", 2),
            ("dpi-step-2", 1600),
            ("report-rate", 1000),
            ("auto-sleep", 300),
            ("motion-sync", 1),
            ("debounce", 8),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        for (id, value) in [
            ("dpi-step-1", 400),
            ("auto-sleep", 60),
            ("wheel-invert", 1),
            ("profile", 3),
        ] {
            mouse.set_option(id, value.into()).unwrap();
        }
        let state = fake.state();
        assert!(!state.unsaved);
        assert_eq!((state.settings[0], state.profile), (MOTION_SYNC | WHEEL_BACKWARDS, 2));
        assert_eq!(state.settings[4..8], [0x90, 1, 0x90, 1]);
        assert_eq!(state.settings[SLEEP..SLEEP + 4], [60, 0, 60, 0]);
    }

    #[test]
    fn an_8k_mouse_has_a_rate_without_its_cable() {
        let mut settings = vec![0; SENSOR.1];
        settings[7] = 1;
        settings[8] = 0xF6;
        settings[10] = 1;
        settings[11..15].copy_from_slice(&[0x20, 3, 0x20, 3]);
        let mut system = vec![0; LONG_SYSTEM_LEN];
        system[..4].copy_from_slice(&[60, 0, 60, 0]);
        system[16] = 0b11;
        system[17..19].copy_from_slice(&[3, 6]);
        system[25] = 0b11;
        system[26..28].copy_from_slice(&[3, 5]);
        let buttons = [0xF0, 0xF1, 0xF2, 0xF4, 0xF3].map(|code| [1, 0, code, 0]).concat();
        let fake = Answering::new(
            Mouse {
                receiver: true,
                is_8k: true,
                settings,
                system,
                buttons,
                profile: 0,
                unsaved: false,
            },
            answer,
        );
        let mut mouse = connect(Nordic::new(fake.clone(), 0xD05B)).unwrap();
        assert_eq!(mouse.name(), "G3 Air");
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        assert_eq!(number_of(&options, "rotation"), Some(-10));
        assert_eq!(number_of(&options, "lift-off-mm"), Some(10));
        mouse.set_option("report-rate", 4000.into()).unwrap();
        mouse.set_option("report-rate", 8000.into()).unwrap();
        let job = Remap::Special(Special::DpiCycle);
        mouse.remap(super::super::buttons::role::BACK, Some(job)).unwrap();
        let state = fake.state();
        assert!(!state.unsaved);
        assert_eq!(state.system[24..28], [1, 0b11, 3, 6], "the gear in use takes it");
        assert_eq!(state.system[4], 0, "by its cable, nothing changes");
        assert_eq!(state.buttons[16..], [7, 0, 3, 0]);
    }
}
