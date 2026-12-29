//! Darmoshark's mice with a Nordic chip: 64-byte reports sealed by a sum. A receiver passes on
//! what is marked for the mouse.

use std::time::{Duration, Instant};

use super::buttons::{Button, Buttons, role};
use super::field::{Field, Steps, degrees, fill};
use super::ninjutso::NORDIC;
use super::{
    DPI_ACTIVE, DPI_COLOUR, DPI_STEPS, Layout, Link, PROFILE as PROFILE_ID, SmallMouse, silence, unknown_place,
};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::razer::{Remap, Special};
use crate::transport::Transport;

pub const USAGE: (u16, u16) = (0xFF0A, 1);

const FRAME: usize = 64;
const TO_THE_MOUSE: u8 = 0x40;
const SUM: u8 = 0xA1;
const TIMEOUT: Duration = Duration::from_secs(1);

const RECEIVERS: [u16; 2] = [0x0801, 0x0805];

/// Its number, its name and how many thousands of DPI it can do.
const MODELS: [(u16, &str, i32); 15] = [
    (0x0802, "M5 Air V2", 30),
    (0x0803, "M9", 30),
    (0x0806, "M2 SE", 30),
    (0x0807, "M3 Ultra", 30),
    (0x0808, "M5 V2", 30),
    (0x0809, "M3 Micro V2", 30),
    (0x080A, "M6", 30),
    (0x0811, "M4", 30),
    (0x0812, "M6 Ultra", 40),
    (0x0814, "AIR28", 40),
    (0x0815, "M5 V2S", 40),
    (0x0816, "M9 Pro", 40),
    (0x0817, "M5 Air V2S", 40),
    (0x0818, "M3 Micro V2S", 40),
    (0x0819, "M2 Ultra", 40),
];

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == NORDIC && (RECEIVERS.contains(&product) || MODELS.iter().any(|(known, ..)| *known == product))
}

/// A command: its family, what it says of its length, its number.
pub(super) type Command = [u8; 3];

pub(super) const STATUS: Command = [1, 0x81, 1];
const CHOOSE_PROFILE: Command = [2, 0x82, 2];
const READ_BUTTON: Command = [3, 0x82, 3];
const WRITE_BUTTON: Command = [3, 0x85, 4];
const READ_SENSOR: Command = [4, 0x81, 1];
const WRITE_SENSOR: Command = [4, 0xBC, 2];
const READ_SYSTEM: Command = [4, 0x83, 3];
const WRITE_SYSTEM: Command = [4, 0x90, 4];
pub(super) const SAVE: Command = [10, 0x81, 1];

// The places.
const SENSOR: (u32, usize) = (1, 54);
const SYSTEM: (u32, usize) = (2, 16);
const PROFILE: (u32, usize) = (3, 1);
/// Then the button's number.
pub(super) const BUTTON: u32 = 0x100;
pub(super) const RECORD: usize = 4;

pub struct Darmoshark<T: Transport> {
    transport: T,
    /// Marks what is for the mouse behind a receiver.
    pub(super) route: u8,
}

/// Who answers, from its status.
struct Status {
    product: u16,
    /// How many of the rates it can do.
    rates: usize,
    charging: u8,
    percent: u8,
    profile: u8,
}

impl<T: Transport> Darmoshark<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self::routed(transport, RECEIVERS.contains(&product))
    }

    pub(super) fn routed(transport: T, is_receiver: bool) -> Self {
        Self {
            transport,
            route: if is_receiver { TO_THE_MOUSE } else { 0 },
        }
    }

    pub(super) fn ask(&mut self, [family, len, command]: Command, route: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = [0; 1 + FRAME];
        let frame = &mut report[1..];
        frame[..4].copy_from_slice(&[family | route, 0, len, command]);
        frame[4..4 + data.len()].copy_from_slice(data);
        let sum = frame.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        frame[FRAME - 1] = SUM.wrapping_sub(sum);
        for _ in 0..if route == 0 { 1 } else { 3 } {
            self.transport.write(&report)?;
            let end = Instant::now() + TIMEOUT;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                let Some(answer) = self.transport.read(left)? else {
                    break;
                };
                if answer.len() < FRAME {
                    continue;
                }
                if answer[0] & !TO_THE_MOUSE == family && answer[3] == command {
                    return Ok(answer);
                }
                // Its receiver answers for it.
                if answer[..4] == [1, 0, 0x87, 3] && answer[4] == 0 {
                    return Err(silence());
                }
            }
        }
        Err(silence())
    }

    fn status(&mut self, route: u8) -> Result<Status, Error> {
        let answer = self.ask(STATUS, route, &[])?;
        Ok(Status {
            product: u16::from_le_bytes([answer[8], answer[9]]),
            rates: usize::from(answer[5]),
            charging: answer[10],
            percent: answer[11],
            profile: answer[12],
        })
    }
}

/// The number of the button at this place.
pub(super) fn button_index(place: u32) -> Result<u8, Error> {
    let index = place.checked_sub(BUTTON).ok_or_else(unknown_place)?;
    u8::try_from(index).map_err(|_| unknown_place())
}

impl<T: Transport + Send> Link for Darmoshark<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let (command, data, start) = match place {
            place if place == SENSOR.0 => (READ_SENSOR, vec![], 4),
            place if place == SYSTEM.0 => (READ_SYSTEM, vec![], 4),
            place if place == PROFILE.0 => return Ok(vec![self.status(self.route)?.profile]),
            _ => (READ_BUTTON, vec![button_index(place)?], 5),
        };
        let answer = self.ask(command, self.route, &data)?;
        if data.first().is_some_and(|button| answer[4] != *button) {
            return Err(Error::Malformed("another button than the one asked for"));
        }
        Ok(answer[start..start + len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let (command, data) = match place {
            place if place == SENSOR.0 => (WRITE_SENSOR, bytes.to_vec()),
            place if place == SYSTEM.0 => (WRITE_SYSTEM, bytes.to_vec()),
            place if place == PROFILE.0 => (CHOOSE_PROFILE, bytes.to_vec()),
            _ => (WRITE_BUTTON, [&[button_index(place)?], bytes].concat()),
        };
        self.ask(command, self.route, &data)?;
        self.ask(SAVE, self.route, &[]).map(|_| ())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let status = self.status(self.route)?;
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(status.percent.min(100)),
            charging: match status.charging {
                1 => Charging::Charging,
                2 => Charging::Full,
                _ => Charging::Discharging,
            },
            raw: [status.charging, status.percent, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Darmoshark<T>, product: u16) -> Result<SmallMouse, Error> {
    let status = link.status(0)?;
    let product = if link.route == 0 { product } else { status.product };
    if link.route != 0 {
        // Its receiver answered: does the mouse?
        link.status(link.route)?;
    }
    let known = MODELS.iter().find(|(known, ..)| *known == product);
    let (_, name, thousands) = known.ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    let layout = Layout {
        maker: "Darmoshark",
        name: (*name).to_owned(),
        fields: fields(thousands * 1000, status.rates),
        buttons: Some(mouse_buttons(BUTTON)),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

const RATES: [(u8, i32); 6] = [(0, 125), (2, 500), (3, 1000), (4, 2000), (5, 4000), (6, 8000)];
const MOST_STEPS: usize = 5;
pub(super) const NUMBERS: [(u8, i32); MOST_STEPS] = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)];

fn fields(max_dpi: i32, rates: usize) -> Vec<Field> {
    // Where each is in what the sensor's command gives.
    const ACTIVE: usize = 9;
    const USED: usize = 10;
    const FIRST: usize = 11;
    const COLOURS: usize = 39;
    let mut fields = vec![Field::codes(PROFILE_ID, PROFILE, 0, &NUMBERS)];
    fields.extend(steps(SENSOR, [USED, ACTIVE, FIRST], max_dpi));
    fields.extend(step_colours(SENSOR, COLOURS));
    let rates = &RATES[..rates.clamp(1, RATES.len())];
    fields.push(Field::codes("report-rate", SYSTEM, 4, rates));
    fields.push(Field::codes("lift-off", SENSOR, 7, &[(0, 1), (1, 2), (2, 3)]));
    // Two bytes: the "esports" mode, and the one that goes beyond.
    fields.push(Field::new(
        "sensor-mode",
        OptionKind::Choice(vec![0, 1, 2]),
        SENSOR,
        |bytes| Some(if bytes[4] != 0 { 2 } else { i32::from(bytes[3] != 0) }),
        |bytes, mode| {
            bytes[3..5].copy_from_slice(&[u8::from(mode == 1), u8::from(mode == 2)]);
            Some(())
        },
    ));
    fields.push(Field::switch("motion-sync", SENSOR, 2));
    fields.push(Field::switch("angle-snapping", SENSOR, 0));
    fields.push(Field::switch("ripple-control", SENSOR, 1));
    fields.push(degrees(SENSOR, 8, 30));
    fields.push(Field::range("debounce", SYSTEM, 5, (0, 20, 1), 1));
    let minutes = [1, 3, 5, 10, 15, 20, 25, 30, 35, 40, 60, 120, 240];
    fields.push(Field::new(
        "auto-sleep",
        OptionKind::Choice(minutes.map(|minutes| minutes * 60).to_vec()),
        SYSTEM,
        |bytes| Some(u16::from_le_bytes([bytes[0], bytes[1]]).into()),
        |bytes, seconds| {
            // By its receiver, then by Bluetooth.
            let seconds = u16::try_from(seconds).ok()?.to_le_bytes();
            bytes[..2].copy_from_slice(&seconds);
            bytes[2..4].copy_from_slice(&seconds);
            Some(())
        },
    ));
    fields
}

/// The DPI steps, with a bit for each one in use: where those bits are, the step in use, the first.
pub(super) fn steps(whole: (u32, usize), [used, active, first]: [usize; 3], max_dpi: i32) -> Vec<Field> {
    let steps = Steps {
        whole,
        count: used,
        first,
        stride: 4,
        x: 0,
        has_y: true,
        is_big_endian: false,
        most: MOST_STEPS,
        range: (50, max_dpi, 50),
    };
    let most = MOST_STEPS as i32;
    let mut fields = vec![
        Field::new(
            DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: most,
                step: 1,
            },
            whole,
            move |bytes| Some(bytes[used].count_ones() as i32).filter(|steps| (1..=most).contains(steps)),
            move |bytes, steps| {
                let before = (bytes[used].count_ones() as usize).clamp(1, MOST_STEPS);
                let steps = usize::try_from(steps).ok()?;
                fill(bytes, (first, 4), before, steps);
                bytes[used] = (1 << steps) - 1;
                Some(())
            },
        ),
        Field::codes(DPI_ACTIVE, whole, active, &NUMBERS),
    ];
    fields.extend(steps.values());
    fields
}

pub(super) fn step_colours(whole: (u32, usize), first: usize) -> impl Iterator<Item = Field> {
    (0..MOST_STEPS).map(move |step| {
        let id = format!("{DPI_COLOUR}{}", step + 1);
        Field::colour(id, whole, first + 3 * step, |_| ())
    })
}

/// The five buttons, a record each from `first` on.
pub(super) fn mouse_buttons(first: u32) -> Buttons {
    let own = [role::LEFT, role::RIGHT, role::MIDDLE, role::FORWARD, role::BACK];
    Buttons {
        list: (first..)
            .zip(own)
            .map(|(place, role)| Button {
                role,
                place,
                len: RECORD,
                at: 0,
                own: Remap::Mouse(role),
            })
            .collect(),
        decode: |record| {
            Some(match *record.get(..RECORD)? {
                [1, 0, button @ 0xF0..=0xF4, 0] => Remap::Mouse(button - 0xF0 + 1),
                [7, 0, 1, 0] => Remap::Special(Special::DpiUp),
                [7, 0, 2, 0] => Remap::Special(Special::DpiDown),
                [7, 0, 3, 0] => Remap::Special(Special::DpiCycle),
                [0, 0, 0, 0] => Remap::Nothing,
                _ => return None,
            })
        },
        encode: |job| {
            Some(match job {
                Remap::Mouse(button @ 1..=5) => vec![1, 0, 0xF0 + button - 1, 0],
                Remap::Special(Special::DpiUp) => vec![7, 0, 1, 0],
                Remap::Special(Special::DpiDown) => vec![7, 0, 2, 0],
                Remap::Special(Special::DpiCycle) => vec![7, 0, 3, 0],
                Remap::Nothing => vec![0; RECORD],
                _ => return None,
            })
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;

    struct Mouse {
        sensor: Vec<u8>,
        system: Vec<u8>,
        buttons: Vec<[u8; 4]>,
        profile: u8,
        asleep: bool,
        unsaved: bool,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(report.len(), 65);
        let frame = &report[1..];
        assert_eq!(frame.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)), SUM);
        let mut reply = vec![0; FRAME];
        if mouse.asleep && frame[0] & TO_THE_MOUSE != 0 {
            reply[..4].copy_from_slice(&[1, 0, 0x87, 3]);
            return Some(reply);
        }
        reply[..5].copy_from_slice(&frame[..5]);
        let data = &frame[4..];
        match [frame[0] & !TO_THE_MOUSE, frame[2], frame[3]] {
            STATUS => reply[4..13].copy_from_slice(&[1, 5, 0x15, 0x19, 0x16, 8, 0, 66, mouse.profile]),
            CHOOSE_PROFILE => mouse.profile = data[0],
            READ_SENSOR => reply[4..58].copy_from_slice(&mouse.sensor),
            WRITE_SENSOR => mouse.sensor.copy_from_slice(&data[..54]),
            READ_SYSTEM => reply[4..20].copy_from_slice(&mouse.system),
            WRITE_SYSTEM => mouse.system.copy_from_slice(&data[..16]),
            READ_BUTTON => reply[5..9].copy_from_slice(&mouse.buttons[usize::from(data[0])]),
            WRITE_BUTTON => mouse.buttons[usize::from(data[0])].copy_from_slice(&data[1..5]),
            SAVE => mouse.unsaved = false,
            command => panic!("{command:?}"),
        }
        if frame[2] != 0x81 && ![3].contains(&frame[3]) {
            mouse.unsaved = true;
        }
        Some(reply)
    }

    #[test]
    fn a_mouse_behind_its_receiver_is_read_and_changed() {
        let mut sensor = vec![0; 54];
        sensor[7] = 1;
        sensor[8] = 0xFB;
        sensor[10] = 3;
        sensor[11..19].copy_from_slice(&[0x90, 1, 0x90, 1, 0x20, 3, 0x20, 3]);
        let mut system = vec![0; 16];
        system[..6].copy_from_slice(&[0x2C, 1, 0x2C, 1, 4, 2]);
        let mouse = Mouse {
            sensor,
            system,
            buttons: [0, 1, 2, 4, 3].map(|button| [1, 0, 0xF0 + button, 0]).to_vec(),
            profile: 0,
            asleep: false,
            unsaved: false,
        };
        let fake = Answering::new(mouse, answer);
        let mut mouse = connect(Darmoshark::new(fake.clone(), 0x0801), 0x0801).unwrap();
        assert_eq!(mouse.name(), "M9 Pro");
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi-steps", Some(2)),
            ("dpi-step-2", Some(800)),
            ("report-rate", Some(2000)),
            ("rotation", Some(-5)),
            ("auto-sleep", Some(300)),
            ("lift-off", Some(2)),
        ] {
            assert_eq!(number_of(&options, id), value, "{id}");
        }
        mouse.set_option("dpi-steps", 3.into()).unwrap();
        mouse.set_option("sensor-mode", 2.into()).unwrap();
        mouse.set_option("profile", 4.into()).unwrap();
        assert!(mouse.set_option("report-rate", 8000.into()).is_err());
        mouse.remap(role::BACK, Some(Remap::Special(Special::DpiUp))).unwrap();
        {
            let state = fake.state();
            assert_eq!((state.sensor[10], state.sensor[19]), (7, 0x20));
            assert_eq!((state.sensor[3], state.sensor[4], state.profile), (0, 1, 3));
            assert_eq!(state.buttons[4], [7, 0, 1, 0]);
            assert!(!state.unsaved);
        }
        fake.state().asleep = true;
        assert!(super::super::is_silence(&mouse.read_image().unwrap_err()));
    }
}
