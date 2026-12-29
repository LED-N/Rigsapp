//! The BlackShark V2 HyperSpeed, through its dongle: another protocol than the mice's.
//!
//! Reports of 64 bytes, both ways, on a vendor-defined collection:
//!
//! ```text
//! 02 | 0 seq 0 0 0 length 0 who register status count | up to 49 bytes | checksum 0
//! ```
//!
//! `who` is the headset or its dongle; an answer has 80 before it. A register is written at its
//! number with bit 7 set.
//!
//! Its equalizer is the headset's own: four curves it does not tell, and one of the user's, ten
//! gains in dB, told as they are but written five higher. The bands are there only while the
//! user's curve plays.
//!
//! Written from the documentation of razer-headset; the recent BlackSharks speak something else
//! nobody has described. Never tried on a real one.

use std::time::{Duration, Instant};

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::exclusive::Exclusive;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::transport::Transport;

pub const NAME: &str = "BlackShark V2 HyperSpeed";
pub const PRODUCTS: [u16; 2] = [0x0565, 0x056E];
pub const USAGE_PAGE: u16 = 0xFF14;

pub(crate) const REPORT_ID: u8 = 0x02;
pub(crate) const REPORT_LEN: usize = 64;
pub(crate) const HEADSET: u8 = 0x80;
pub(crate) const DONGLE: u8 = 0x00;
pub(crate) const CHECKSUM: usize = 62;
pub(crate) const PARAMS: usize = 13;
const IS_ANSWER: u8 = 0x80;
const DONE: u8 = 1;
pub(crate) const WRITE: u8 = 0x80;

const SERIAL: u8 = 0x00;
const LINK: u8 = 0x20;
const BATTERY: u8 = 0x21;
const CHARGING: u8 = 0x2A;
const SIDETONE_ON: u8 = 0x18;
const SIDETONE: u8 = 0x19;
const MAX_SIDETONE: u8 = 15;
const EQ_ON: u8 = 0x1E;
const EQ_PRESET: u8 = 0x13;
const EQ_BANDS: u8 = 0x15;
/// As sound, for games, for music, for films, then the user's.
const EQ_PRESETS: [u8; 5] = [0x00, 0x07, 0x08, 0x09, OWN_CURVE];
const OWN_CURVE: u8 = 0xFF;
/// What the headset takes off a gain it is given.
const EQ_OFFSET: i8 = 5;
const EQ_LIMITS: (i32, i32, i32) = (-9, 6, 1);
const EQ_FREQUENCIES: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
const PRESET: &str = "equalizer-preset";
const BAND: &str = "equalizer-";

const TIMEOUT: Duration = Duration::from_millis(500);
const EQ_SETTLE: Duration = Duration::from_millis(40);
/// As for the feature reports of the others: one at a time.
const EXCHANGE_NAME: &str = super::EXCHANGE_NAME;

/// `(id, who, register, kind)`.
const SETTINGS: [(&str, u8, u8, Kind); 5] = [
    ("sidetone", HEADSET, SIDETONE, Kind::Sidetone),
    ("bass-boost", HEADSET, 0x1D, Kind::Switch),
    ("auto-off", HEADSET, 0x2C, Kind::Minutes),
    ("do-not-disturb", HEADSET, 0x27, Kind::Switch),
    ("dongle-light", DONGLE, 0x66, Kind::Choice(4)),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Switch,
    Minutes,
    /// 0 to this many, excluded.
    Choice(i32),
    /// In percent here, 0 to 15 there, with a switch of its own.
    Sidetone,
}

/// The registers Rigsapp asks for or changes; the rest is refused before it is sent.
fn is_allowed(who: u8, register: u8) -> bool {
    let known = |register| {
        SETTINGS.iter().any(|setting| (setting.1, setting.2) == (who, register))
            || (who == HEADSET && [SIDETONE_ON, EQ_ON, EQ_PRESET, EQ_BANDS].contains(&register))
    };
    if register & WRITE != 0 {
        return known(register & !WRITE);
    }
    known(register)
        || (who == DONGLE && register == LINK)
        || (who == HEADSET && [SERIAL, BATTERY, CHARGING].contains(&register))
}

pub(crate) fn checksum(report: &[u8]) -> u8 {
    report[..CHECKSUM].iter().fold(0, |sum, byte| sum ^ byte)
}

pub struct BlackShark<T: Transport> {
    transport: T,
    sequence: u8,
}

impl<T: Transport> BlackShark<T> {
    pub fn new(transport: T) -> Self {
        Self { transport, sequence: 0 }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Whether the dongle hears the headset.
    pub fn is_on(&mut self) -> Result<bool, Error> {
        Ok(self.byte(DONGLE, LINK)? != 0)
    }

    pub fn serial(&mut self) -> Result<String, Error> {
        let answer = self.request(HEADSET, SERIAL, &[])?;
        let end = answer.iter().position(|&byte| byte == 0).unwrap_or(answer.len());
        Ok(String::from_utf8_lossy(&answer[..end]).trim().to_owned())
    }

    pub fn battery(&mut self) -> Result<BatteryStatus, Error> {
        let percent = self.byte(HEADSET, BATTERY)?.min(100);
        let charging = self.byte(HEADSET, CHARGING)?;
        Ok(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            charging: match charging {
                0 => Charging::Discharging,
                _ if percent == 100 => Charging::Full,
                _ => Charging::Charging,
            },
            raw: [percent, charging, 0, 0],
        })
    }

    pub fn read_options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        for (id, who, register, kind) in SETTINGS {
            let value = match self.byte(who, register) {
                Ok(value) => i32::from(value),
                // This one lacks it.
                Err(Error::Refused(_)) => continue,
                Err(error) => return Err(error),
            };
            options.push(match kind {
                Kind::Switch => DeviceOption::switch(id, value != 0),
                Kind::Minutes => DeviceOption::range(id, (0, 255, 1), value),
                Kind::Choice(count) => DeviceOption::choice(id, (0..count).collect::<Vec<i32>>(), value),
                Kind::Sidetone => {
                    let on = self.byte(HEADSET, SIDETONE_ON)? != 0;
                    let level = if on { value.min(MAX_SIDETONE.into()) } else { 0 };
                    DeviceOption::range(id, (0, MAX_SIDETONE.into(), 1), level)
                }
            });
        }
        let preset = match self.byte(HEADSET, EQ_PRESET) {
            Ok(preset) => preset,
            Err(Error::Refused(_)) => return Ok(options),
            Err(error) => return Err(error),
        };
        let presets: Vec<i32> = EQ_PRESETS.map(i32::from).to_vec();
        options.push(DeviceOption::choice(PRESET, presets, preset.into()));
        if preset == OWN_CURVE {
            let gains = self.gains()?;
            options.extend(
                gains
                    .iter()
                    .zip(EQ_FREQUENCIES)
                    .enumerate()
                    .map(|(band, (&gain, frequency))| {
                        DeviceOption::range(format!("{BAND}{band}"), EQ_LIMITS, gain.into()).with_detail(frequency)
                    }),
            );
        }
        Ok(options)
    }

    fn gains(&mut self) -> Result<[i8; EQ_FREQUENCIES.len()], Error> {
        let told = self.request(HEADSET, EQ_BANDS, &[])?;
        let gains = told.first_chunk().ok_or(Error::Malformed("an equalizer cut short"))?;
        Ok(gains.map(|gain| i8::from_ne_bytes([gain]).clamp(EQ_LIMITS.0 as i8, EQ_LIMITS.1 as i8)))
    }

    /// Plays one of its curves.
    fn play_curve(&mut self, preset: u8) -> Result<(), Error> {
        self.request(HEADSET, EQ_PRESET | WRITE, &[preset])?;
        self.request(HEADSET, EQ_ON | WRITE, &[1])?;
        Ok(())
    }

    fn set_gain(&mut self, band: usize, gain: i32) -> Result<(), Error> {
        let mut gains = self.gains()?;
        let known = gains.get_mut(band).ok_or(Error::Malformed("no such band"))?;
        *known = i8::try_from(gain).map_err(|_| Error::Malformed("a gain too large"))?;
        let sent = gains.map(|gain| u8::from_ne_bytes((gain + EQ_OFFSET).to_ne_bytes()));
        self.request(HEADSET, EQ_BANDS | WRITE, &sent)?;
        // It plays the new gains once its curve is chosen again.
        std::thread::sleep(EQ_SETTLE);
        self.play_curve(OWN_CURVE)
    }

    pub fn set_option(&mut self, option: &DeviceOption, value: OptionValue) -> Result<DeviceOption, Error> {
        let id = option.id.as_str();
        let refused = || Error::Refused(format!("the headset does not take {value:?} for \"{id}\""));
        let number = value.number().filter(|_| option.accepts(value)).ok_or_else(refused)?;
        let level = u8::try_from(number);
        if id == PRESET {
            self.play_curve(level.map_err(|_| refused())?)?;
        } else if let Some(band) = id.strip_prefix(BAND) {
            self.set_gain(band.parse().map_err(|_| refused())?, number)?;
        } else {
            let setting = SETTINGS.iter().find(|setting| setting.0 == id);
            let &(_, who, register, kind) = setting.ok_or_else(refused)?;
            let level = level.map_err(|_| refused())?;
            if kind != Kind::Sidetone || level > 0 {
                self.request(who, register | WRITE, &[level])?;
            }
            if kind == Kind::Sidetone {
                self.request(HEADSET, SIDETONE_ON | WRITE, &[u8::from(level > 0)])?;
            }
        }
        let now = self.read_options()?.into_iter().find(|now| now.id == id);
        let now = now.ok_or(Error::Malformed("a setting that is gone"))?;
        if now.value != value {
            return Err(Error::Refused(format!("the headset kept \"{id}\" as it was")));
        }
        Ok(now)
    }

    fn byte(&mut self, who: u8, register: u8) -> Result<u8, Error> {
        let answer = self.request(who, register, &[])?;
        answer.first().copied().ok_or(Error::Malformed("an empty answer"))
    }

    fn request(&mut self, who: u8, register: u8, params: &[u8]) -> Result<Vec<u8>, Error> {
        if !is_allowed(who, register) {
            return Err(Error::Blocked {
                feature_id: who.into(),
                function: register,
            });
        }
        let _turn = Exclusive::take(&super::EXCHANGE, EXCHANGE_NAME, super::EXCHANGE_WAIT)
            .map_err(|error| Error::Refused(format!("the headset is busy: {error}")))?;
        self.sequence = (self.sequence + 1) & 0x1F;
        let count = params.len() as u8;
        let mut report = [0; REPORT_LEN];
        report[0] = REPORT_ID;
        (report[2], report[6]) = (0x60 | self.sequence, 4 + count);
        (report[9], report[10], report[12]) = (who, register, count);
        report[PARAMS..PARAMS + params.len()].copy_from_slice(params);
        report[CHECKSUM] = checksum(&report);
        // What is waiting was not asked for by this request.
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.transport.write(&report)?;
        let end = Instant::now() + TIMEOUT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let Some(answer) = self.transport.read(left)? else {
                return Err(super::silent(who, register));
            };
            let ours = answer.len() >= REPORT_LEN
                && answer[0] == REPORT_ID
                && answer[8] == IS_ANSWER
                && answer[10] == register
                && answer[2] & 0x1F == self.sequence;
            if !ours {
                if left.is_zero() {
                    return Err(super::silent(who, register));
                }
                continue;
            }
            // With or without the report ID, depending on who sends.
            let sum = checksum(&answer);
            if answer[CHECKSUM] != sum && answer[CHECKSUM] != sum ^ REPORT_ID {
                return Err(Error::Malformed("a wrong checksum"));
            }
            if answer[11] != DONE {
                return Err(Error::Refused("the headset does not take this setting".to_owned()));
            }
            let count = usize::from(answer[12]);
            let params = answer
                .get(PARAMS..PARAMS + count)
                .filter(|_| PARAMS + count <= CHECKSUM);
            return Ok(params.ok_or(Error::Malformed("an answer cut short"))?.to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::SimulatedBlackShark;

    #[test]
    fn reads_and_changes_its_settings() {
        let mut headset = BlackShark::new(SimulatedBlackShark::new());
        assert!(headset.is_on().unwrap());
        assert_eq!(headset.battery().unwrap().level, BatteryLevel::Percent(64));
        let options = headset.read_options().unwrap();
        let ids: Vec<&str> = options.iter().map(|option| option.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "sidetone",
                "bass-boost",
                "auto-off",
                "do-not-disturb",
                "dongle-light",
                PRESET
            ]
        );
        for (option, value) in options.iter().zip([7, 1, 45, 1, 3, 8]) {
            let now = headset.set_option(option, value.into()).unwrap();
            assert_eq!(now.value.number(), Some(value), "{}", option.id);
        }
        let off = headset.set_option(&options[0], 0.into()).unwrap();
        assert_eq!(off.value.number(), Some(0));
        assert!(headset.set_option(&options[0], 16.into()).is_err());
    }

    #[test]
    fn its_equalizer_has_bands_when_the_curve_is_the_users() {
        let mut headset = BlackShark::new(SimulatedBlackShark::new());
        let find = |options: &[DeviceOption], id: &str| options.iter().find(|option| option.id == id).cloned();
        let options = headset.read_options().unwrap();
        assert!(find(&options, "equalizer-0").is_none());
        let preset = find(&options, PRESET).unwrap();
        assert!(headset.set_option(&preset, 3.into()).is_err());
        headset.set_option(&preset, i32::from(OWN_CURVE).into()).unwrap();
        let options = headset.read_options().unwrap();
        let first = find(&options, "equalizer-0").unwrap();
        assert_eq!((first.value.number(), first.detail), (Some(2), 31));
        let last = find(&options, "equalizer-9").unwrap();
        assert!(headset.set_option(&last, 7.into()).is_err());
        assert_eq!(headset.set_option(&last, (-9).into()).unwrap().value.number(), Some(-9));
        // Only this band changed, and the curve was chosen again after it.
        let writes = &headset.transport().writes;
        assert_eq!(
            writes[writes.len() - 3..],
            [
                (HEADSET, 0x95, vec![7, 5, 5, 5, 5, 5, 5, 5, 5, 0xFC]),
                (HEADSET, 0x93, vec![0xFF]),
                (HEADSET, 0x9E, vec![1]),
            ]
        );
    }

    #[test]
    fn only_known_registers_are_sent() {
        let mut headset = BlackShark::new(SimulatedBlackShark::new());
        // The firmware, a write to what only reads, what nobody has described.
        for register in [0x82, 0xA1, 0x40] {
            assert!(matches!(
                headset.request(HEADSET, register, &[0]),
                Err(Error::Blocked { .. })
            ));
        }
        assert!(headset.transport().writes.is_empty());
    }

    #[test]
    fn a_headset_that_is_off_is_told_by_its_dongle() {
        let mut device = SimulatedBlackShark::new();
        device.off = true;
        let mut headset = BlackShark::new(device);
        assert!(!headset.is_on().unwrap());
        assert!(super::super::is_silence(&headset.battery().unwrap_err()));
    }
}
