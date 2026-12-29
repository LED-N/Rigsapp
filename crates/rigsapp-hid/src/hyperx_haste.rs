//! The first HyperX Pulsefire Haste mice: DPI, polling rate, lift-off distance and battery.
//!
//! Reports of 64 bytes without a report ID: `[command, …]`, and an answer that starts with the
//! same command. A change is not acknowledged: it is read back. It holds until the mouse is
//! switched off; the command that keeps it in the mouse is never sent. The light is elsewhere
//! ([`crate::hyperx_lights`]).
//!
//! Written from the documentation of another project (OpenMouse), without the mouse: tried on
//! [`SimulatedHaste`](crate::fake::SimulatedHaste) only. What its buttons do is not documented.

use std::thread;
use std::time::{Duration, Instant};

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::small_makers::{DPI_ACTIVE, DPI_STEP, DPI_STEPS};
use crate::transport::{Transport, TransportError};

const LINK: u8 = 0x46;
const BATTERY: u8 = 0x51;
const DPI: u8 = 0x53;
const SET_RATE: u8 = 0xD0;
const SET_DPI: u8 = 0xD3;
/// What [`SET_DPI`] changes.
const CHOSEN: u8 = 0;
const ENABLED: u8 = 1;
const STEP: u8 = 2;
const LIFT_OFF: u8 = 5;

const RATE: &str = "report-rate";
const LIFT_OFF_MM: &str = "lift-off-mm";
/// Hertz, by the code that is sent.
const RATES: [i32; 4] = [125, 250, 500, 1000];
/// Tenths of a millimetre.
const HEIGHTS: [i32; 2] = [10, 20];
const STEPS: u8 = 5;
const DPI_RANGE: (i32, i32, i32) = (200, 16_000, 100);

const REPORT_LEN: usize = 64;
const ANSWER: Duration = Duration::from_millis(500);
/// Before what was written can be read.
const SETTLE: Duration = Duration::from_millis(60);

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    /// `(vendor, product, a receiver, which is there without the mouse)`.
    products: &'static [(u16, u16, bool)],
    pub has_battery: bool,
}

pub const MODELS: [Model; 2] = [
    Model {
        name: "Pulsefire Haste",
        products: &[(0x0951, 0x1727, false), (0x03F0, 0x0F8F, false)],
        has_battery: false,
    },
    Model {
        name: "Pulsefire Haste Wireless",
        products: &[(0x03F0, 0x048E, false), (0x03F0, 0x028E, true)],
        has_battery: true,
    },
];

#[derive(Debug, Clone)]
pub struct HasteEndpoint {
    pub model: &'static Model,
    pub is_receiver: bool,
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub instance: String,
}

pub fn of(vendor: u16, product: u16) -> Option<(&'static Model, bool)> {
    MODELS.iter().find_map(|model| {
        let known = model
            .products
            .iter()
            .find(|known| (known.0, known.1) == (vendor, product))?;
        Some((model, known.2))
    })
}

pub fn find_endpoints(list: &HidList) -> Vec<HasteEndpoint> {
    let ours = list
        .collections
        .iter()
        .filter(|info| (info.usage_page, info.usage) == (0xFF00, 1));
    ours.filter_map(|info| {
        let (model, is_receiver) = of(info.vendor_id, info.product_id)?;
        Some(HasteEndpoint {
            model,
            is_receiver,
            path: info.path.clone(),
            vendor_id: info.vendor_id,
            product_id: info.product_id,
            instance: info.instance().to_owned(),
        })
    })
    .collect()
}

impl HasteEndpoint {
    pub fn connect(&self) -> Result<Haste<HidTransport>, Error> {
        let spec = CollectionSpec {
            path: &self.path,
            output_report_ids: &[0],
        };
        let transport: Result<_, TransportError> = HidTransport::open(&[spec]);
        Haste::new(transport?, self.is_receiver)
    }
}

/// The receiver is there, but not its mouse.
pub fn is_silence(error: &Error) -> bool {
    matches!(error, Error::Timeout { .. })
}

fn silence() -> Error {
    Error::Timeout {
        feature_index: 0,
        function: 0,
    }
}

/// Whether Rigsapp may send this: a documented question, or a setting that the mouse forgets.
fn is_allowed(report: &[u8]) -> bool {
    match *report {
        [LINK | BATTERY | DPI] => true,
        [SET_RATE, 0, 0, 1, rate] => usize::from(rate) < RATES.len(),
        [SET_DPI, CHOSEN, 0, 1, step] => step < STEPS,
        [SET_DPI, ENABLED, 0, 1, mask] => mask != 0 && mask >> STEPS == 0,
        [SET_DPI, STEP, step, 2, low, high] => {
            let dpi = i32::from(u16::from_le_bytes([low, high])) * DPI_RANGE.2;
            step < STEPS && (DPI_RANGE.0..=DPI_RANGE.1).contains(&dpi)
        }
        [SET_DPI, LIFT_OFF, 0, 1, x, y] => x == y && matches!(x, 1 | 2),
        _ => false,
    }
}

/// What the mouse says of its DPI.
struct Sensor {
    chosen: u8,
    enabled: u8,
    steps: [i32; STEPS as usize],
    lift_off: i32,
}

impl Sensor {
    /// Rigsapp shows the first ones in a row.
    fn steps_in_use(&self) -> i32 {
        self.enabled.trailing_ones().clamp(1, STEPS.into()) as i32
    }
}

pub struct Haste<T: Transport> {
    transport: T,
    /// Its polling rate cannot be read: as on a new mouse, then as it was set.
    rate: i32,
    waits: bool,
}

impl<T: Transport> Haste<T> {
    pub fn new(transport: T, is_receiver: bool) -> Result<Self, Error> {
        let mut haste = Self {
            transport,
            rate: 1000,
            waits: true,
        };
        if is_receiver && !matches!(haste.ask(LINK)?.get(3), Some(1 | 2)) {
            return Err(silence());
        }
        Ok(haste)
    }

    /// Without the pauses that only a real mouse needs.
    pub fn without_pauses(mut self) -> Self {
        self.waits = false;
        self
    }

    fn send(&mut self, report: &[u8]) -> Result<(), Error> {
        if !is_allowed(report) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let mut whole = vec![0];
        whole.extend(report);
        whole.resize(REPORT_LEN + 1, 0);
        Ok(self.transport.write(&whole)?)
    }

    fn ask(&mut self, command: u8) -> Result<Vec<u8>, Error> {
        self.send(&[command])?;
        let end = Instant::now() + ANSWER;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let answer = self.transport.read(left)?.ok_or_else(silence)?;
            if answer.first() == Some(&command) {
                return Ok(answer);
            }
        }
    }

    pub fn battery(&mut self) -> Result<BatteryStatus, Error> {
        let answer = self.ask(BATTERY)?;
        let &[_, _, _, _, percent, charge, ..] = answer.as_slice() else {
            return Err(Error::Malformed("battery answer too short"));
        };
        Ok(BatteryStatus {
            feature: 0,
            level: match percent {
                1..=100 => BatteryLevel::Percent(percent),
                _ => BatteryLevel::Unknown,
            },
            charging: match charge {
                0 => Charging::Discharging,
                1 => Charging::Charging,
                2 => Charging::Full,
                other => Charging::Unknown(other),
            },
            raw: [percent, charge, 0, 0],
        })
    }

    fn sensor(&mut self) -> Result<Sensor, Error> {
        let answer = self.ask(DPI)?;
        if answer.len() < 38 {
            return Err(Error::Malformed("DPI answer too short"));
        }
        let step = |at: usize| {
            let at = 12 + 2 * at;
            i32::from(u16::from_le_bytes([answer[at], answer[at + 1]])) * DPI_RANGE.2
        };
        Ok(Sensor {
            chosen: answer[4],
            enabled: answer[5],
            steps: std::array::from_fn(step),
            lift_off: i32::from(answer[37]) * 10,
        })
    }

    /// Its settings, and those it does not tell.
    pub fn read_options(&mut self) -> Result<(Vec<DeviceOption>, Vec<&'static str>), Error> {
        let sensor = self.sensor()?;
        let in_use = sensor.steps_in_use();
        let mut options = vec![
            DeviceOption::range(DPI_STEPS, (1, STEPS.into(), 1), in_use),
            DeviceOption::choice(
                DPI_ACTIVE,
                (1..=in_use).collect::<Vec<_>>(),
                i32::from(sensor.chosen) + 1,
            ),
        ];
        for (number, dpi) in (1..=in_use).zip(sensor.steps) {
            options.push(DeviceOption::range(format!("{DPI_STEP}{number}"), DPI_RANGE, dpi));
        }
        options.push(DeviceOption::choice(RATE, RATES, self.rate));
        if HEIGHTS.contains(&sensor.lift_off) {
            options.push(DeviceOption::choice(LIFT_OFF_MM, HEIGHTS, sensor.lift_off));
        }
        Ok((options, vec![RATE]))
    }

    /// Every setting as it is afterwards: changing how many DPI steps there are changes the others.
    pub fn set_option(&mut self, id: &str, value: OptionValue) -> Result<Vec<DeviceOption>, Error> {
        let (options, _) = self.read_options()?;
        let option = options.iter().find(|option| option.id == id);
        let known = option.ok_or_else(|| Error::Refused("this mouse does not have this setting".to_owned()))?;
        let number = value.number().filter(|_| known.accepts(value));
        let number = number.ok_or_else(|| Error::Refused("this mouse does not take this value".to_owned()))?;
        match id {
            DPI_STEPS => {
                let active = options.iter().find(|option| option.id == DPI_ACTIVE);
                if active.and_then(|active| active.value.number()) > Some(number) {
                    self.send(&[SET_DPI, CHOSEN, 0, 1, 0])?;
                }
                self.send(&[SET_DPI, ENABLED, 0, 1, (1 << number) - 1])?;
            }
            DPI_ACTIVE => self.send(&[SET_DPI, CHOSEN, 0, 1, number as u8 - 1])?,
            RATE => {
                let code = RATES.iter().position(|rate| *rate == number);
                self.send(&[SET_RATE, 0, 0, 1, code.unwrap_or_default() as u8])?;
                self.rate = number;
            }
            LIFT_OFF_MM => {
                let height = (number / 10) as u8;
                self.send(&[SET_DPI, LIFT_OFF, 0, 1, height, height])?;
            }
            step => {
                let step = step.strip_prefix(DPI_STEP).and_then(|step| step.parse::<u8>().ok());
                let step = step.ok_or(Error::Malformed("not a DPI step"))?;
                let [low, high] = ((number / DPI_RANGE.2) as u16).to_le_bytes();
                self.send(&[SET_DPI, STEP, step - 1, 2, low, high])?;
            }
        }
        if self.waits {
            thread::sleep(SETTLE);
        }
        let (after, _) = self.read_options()?;
        match after.iter().find(|option| option.id == id) {
            Some(option) if option.value == value => Ok(after),
            _ => Err(Error::Refused("the mouse did not take this value".to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::SimulatedHaste;

    fn haste(fake: &SimulatedHaste) -> Haste<SimulatedHaste> {
        Haste::new(fake.clone(), false).unwrap().without_pauses()
    }

    fn value(options: &[DeviceOption], id: &str) -> Option<i32> {
        options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn what_the_mouse_says_is_read() {
        let fake = SimulatedHaste::new_mouse();
        let mut haste = haste(&fake);
        let (options, untold) = haste.read_options().unwrap();
        assert_eq!(value(&options, DPI_STEPS), Some(3));
        assert_eq!(value(&options, DPI_ACTIVE), Some(2));
        assert_eq!(value(&options, "dpi-step-1"), Some(400));
        assert_eq!(value(&options, "dpi-step-4"), None);
        assert_eq!(value(&options, LIFT_OFF_MM), Some(20));
        assert_eq!(untold, [RATE]);
        assert_eq!(haste.battery().unwrap().level, BatteryLevel::Percent(72));
    }

    #[test]
    fn each_setting_is_changed_then_read_back() {
        let fake = SimulatedHaste::new_mouse();
        let mut haste = haste(&fake);
        for (id, wanted) in [
            ("dpi-step-2", 1700),
            (DPI_ACTIVE, 3),
            (DPI_STEPS, 2),
            (LIFT_OFF_MM, 10),
            (RATE, 500),
        ] {
            let after = haste.set_option(id, wanted.into()).unwrap();
            assert_eq!(value(&after, id), Some(wanted), "{id}");
        }
        let (options, _) = haste.read_options().unwrap();
        assert_eq!(value(&options, DPI_ACTIVE), Some(1), "the third step is gone");
        for (id, wrong) in [
            ("dpi-step-1", 16_100),
            ("dpi-step-1", 450),
            (DPI_ACTIVE, 3),
            (RATE, 2000),
        ] {
            assert!(haste.set_option(id, wrong.into()).is_err(), "{id} {wrong}");
        }
    }

    #[test]
    fn nothing_else_is_ever_sent() {
        for report in [
            &[0xDE, 0xFF][..],
            &[0xDE, 3],
            &[0xD4, 0, 0, 1, 0],
            &[SET_DPI, 3, 0, 3, 0, 0, 0],
        ] {
            assert!(!is_allowed(report), "{report:02X?}");
        }
    }

    #[test]
    fn a_receiver_without_its_mouse_is_a_silence() {
        let fake = SimulatedHaste::new_mouse();
        fake.state().is_away = true;
        let error = Haste::new(fake, true).err().unwrap();
        assert!(is_silence(&error));
    }
}
