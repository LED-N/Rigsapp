//! Audeze's Maxwell and Maxwell 2, by their dongle or their cable. Asked in output reports, they
//! leave their answer in an input report that has to be fetched.
//!
//! Written from the documentation of HeadsetControl (GPL): facts only, no code. Tried on simulated
//! headsets only.
//!
//! Left out: the equalizer, and the balance between the game and the voices, which only the wheel
//! of the headset sets.

use std::thread::sleep;
use std::time::Duration;

use super::asus_headsets::status;
use super::field::Field;
use super::{Image, Layout, Link, SmallMouse, silence};
use crate::battery::BatteryStatus;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const AUDEZE: u16 = 0x3329;
pub const USAGE: (u16, u16) = (0xFF13, 1);
const REPORT: u8 = 6;
const ANSWERS: u8 = 7;
/// Both are the same collection's: the second is only read.
pub const REPORTS: &[u8] = &[REPORT, ANSWERS];
const REPORT_LEN: usize = 62;

const MAXWELL: [u16; 3] = [0x4B19, 0x4B18, 0x4B1E];
const MAXWELL_2: [u16; 3] = [0x4B29, 0x4B28, 0x4BA9];

/// A value kept under a number, or one of the parameters of its chip.
const VALUE: u32 = 0x100;
const PARAMETER: u32 = 0x200;
const PROMPTS: (u32, usize) = (VALUE | 0x20, 1);
const NOISE: (u32, usize) = (VALUE | 0x24, 1);
const LIMITER: (u32, usize) = (VALUE | 0x28, 1);
const SIDETONE_LEVEL: (u32, usize) = (VALUE | 0x2C, 1);
/// Whether it goes off by itself, a zero, then after how many seconds.
const AUTO_OFF: (u32, usize) = (PARAMETER | 0x01, 4);
/// A quarter of an hour: shown while it is on and nobody knows more.
const NEW_AUTO_OFF: [u8; 4] = [1, 0, 0x84, 0x03];
/// Writing it turns it over, whatever is written.
const SIDETONE: (u32, usize) = (PARAMETER | 0x07, 1);

const PLACES: [(u32, usize); 6] = [PROMPTS, NOISE, LIMITER, SIDETONE_LEVEL, AUTO_OFF, SIDETONE];

pub fn is_known(vendor: u16, product: u16, usage: (u16, u16)) -> bool {
    vendor == AUDEZE && usage == USAGE && (MAXWELL.contains(&product) || MAXWELL_2.contains(&product))
}

struct Maxwell<T: Transport> {
    transport: T,
    waits: bool,
    /// It only says that it goes off by itself, not when.
    hides_auto_off: bool,
    given_auto_off: Option<Vec<u8>>,
}

impl<T: Transport> Maxwell<T> {
    fn send(&mut self, body: &[u8]) -> Result<(), Error> {
        let mut message = vec![5, 0x5A, body.len() as u8, 0];
        message.extend(body);
        let mut report = vec![REPORT, message.len() as u8, 0x80];
        report.extend(message);
        report.resize(REPORT_LEN, 0);
        Ok(self.transport.write(&report)?)
    }

    /// The body of the answer that starts so.
    fn answer(&mut self, kind: u8, start: &[u8]) -> Result<Vec<u8>, Error> {
        // It is ready after about a tenth of a second.
        for _ in 0..25 {
            if self.waits {
                sleep(Duration::from_millis(50));
            }
            let report = self.transport.read_input(ANSWERS)?;
            let [ANSWERS, len, _, message @ ..] = report.as_slice() else {
                continue;
            };
            if let Some([5, told, size, 0, body @ ..]) = message.get(..usize::from(*len).min(message.len()))
                && *told == kind
                && body.len() >= usize::from(*size)
                && body.starts_with(start)
            {
                return Ok(body[..usize::from(*size)].to_vec());
            }
        }
        Err(silence())
    }

    fn ask(&mut self, body: &[u8], kind: u8, start: &[u8]) -> Result<Vec<u8>, Error> {
        for _ in 0..2 {
            self.send(body)?;
            match self.answer(kind, start) {
                Err(Error::Timeout { .. }) => {}
                answer => return answer,
            }
        }
        Err(silence())
    }

    fn percent(&mut self) -> Result<u8, Error> {
        let told = self.ask(&[0xD6, 0x0C, 0], 0x5D, &[0xD6, 0x0C])?;
        told.get(4).copied().ok_or(Error::Malformed("answer too short"))
    }
}

/// The number of a place Rigsapp may write; never the equalizer (`00`).
fn number(place: u32) -> Result<u8, Error> {
    if PLACES.iter().any(|(known, _)| *known == place) {
        return Ok(place as u8);
    }
    Err(Error::Refused("this command is never sent to this headset".to_owned()))
}

impl<T: Transport + Send> Link for Maxwell<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let number = number(place)?;
        let (told, state) = if place & PARAMETER == 0 {
            let told = self.ask(&[1, 9, number, 0], 0x5B, &[1, 9, number, 0])?;
            (told.get(5..).map(<[u8]>::to_vec), told.get(4).copied())
        } else {
            let told = self.ask(&[0x83, 0x2C, number, 0], 0x5B, &[0x83, 0x2C])?;
            if told.get(3) != Some(&number) {
                return Err(Error::Malformed("the answer is about something else"));
            }
            (told.get(5..).map(<[u8]>::to_vec), told.get(2).copied())
        };
        if state != Some(0) {
            return Err(Error::Refused("this headset does not have it".to_owned()));
        }
        let mut told = told.ok_or(Error::Malformed("answer too short"))?;
        if place == AUTO_OFF.0 && told.len() < len {
            self.hides_auto_off = true;
            if told.first() != Some(&0) {
                return Ok(self.given_auto_off.clone().unwrap_or(NEW_AUTO_OFF.to_vec()));
            }
        }
        told.resize(len, 0);
        Ok(told)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let number = number(place)?;
        let mut body = if place & PARAMETER == 0 {
            vec![0, 9, number, 0]
        } else {
            vec![0x82, 0x2C, number, 0]
        };
        body.extend(bytes);
        if place == AUTO_OFF.0 {
            // Its two clocks: without music, and without the PC.
            body.extend(bytes);
        }
        // Sent once: a second time would turn one's own voice over again.
        self.send(&body)?;
        let answer = self.answer(0x5B, &body[..2])?;
        if place == AUTO_OFF.0 {
            self.given_auto_off = Some(bytes.to_vec());
        }
        if place & PARAMETER != 0 && answer.get(2) != Some(&0) {
            return Err(Error::Refused("the headset refused this value".to_owned()));
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let percent = self.percent()?;
        status(percent, false, [percent, 0, 0, 0]).map(Some)
    }

    fn given(&self) -> Option<Image> {
        self.hides_auto_off.then(|| Image {
            pieces: self
                .given_auto_off
                .iter()
                .map(|bytes| (AUTO_OFF.0, bytes.clone()))
                .collect(),
        })
    }

    fn recall(&mut self, given: Image) {
        let mut pieces = given.pieces.into_iter();
        self.given_auto_off = pieces
            .find(|(place, bytes)| *place == AUTO_OFF.0 && bytes.len() == AUTO_OFF.1 && bytes[0] == 1)
            .map(|(_, bytes)| bytes);
    }

    fn is_guess(&self, place: u32) -> bool {
        place == AUTO_OFF.0 && self.hides_auto_off && self.given_auto_off.is_none()
    }
}

pub fn connect<T: Transport + Send + 'static>(transport: T, product: u16) -> Result<SmallMouse, Error> {
    open(transport, product, true)
}

fn open<T: Transport + Send + 'static>(transport: T, product: u16, waits: bool) -> Result<SmallMouse, Error> {
    let mut link = Maxwell {
        transport,
        waits,
        hides_auto_off: false,
        given_auto_off: None,
    };
    // Off, only its dongle is there.
    link.percent()?;
    match link.read(AUTO_OFF.0, AUTO_OFF.1) {
        Ok(_) | Err(Error::Refused(_)) => {}
        Err(error) => return Err(error),
    }
    let is_first = MAXWELL.contains(&product);
    Ok(SmallMouse::new(
        link,
        Layout {
            maker: "Audeze",
            name: if is_first { "Maxwell" } else { "Maxwell 2" }.to_owned(),
            fields: fields(is_first),
            has_battery: true,
            probes: true,
            ..Layout::default()
        },
    ))
}

fn fields(is_first: bool) -> Vec<Field> {
    let mut fields = vec![
        Field::switch("sidetone", SIDETONE, 0),
        Field::range("sidetone-volume", SIDETONE_LEVEL, 0, (0, 31, 1), 1),
        Field::codes("microphone-noise-level", NOISE, 0, &[(0, 0), (1, 1), (2, 3)]),
        Field::range("prompt-volume", PROMPTS, 0, (0, 15, 1), 1),
    ];
    if is_first {
        fields.push(Field::codes("volume-limiter", LIMITER, 0, &[(0x8E, 0), (0x88, 1)]));
    }
    let minutes = vec![5, 10, 15, 30, 45, 60, 90, 120, 240, 360, 0];
    fields.push(Field::new(
        "auto-off",
        OptionKind::Choice(minutes),
        AUTO_OFF,
        |bytes| {
            let seconds = u16::from_le_bytes([*bytes.get(2)?, *bytes.get(3)?]);
            Some(if bytes[0] == 0 { 0 } else { i32::from(seconds) / 60 })
        },
        |bytes, minutes| {
            let seconds = u16::try_from(minutes * 60).ok()?.to_le_bytes();
            bytes.copy_from_slice(&[u8::from(minutes > 0), 0, seconds[0], seconds[1]]);
            Some(())
        },
    ));
    fields
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::is_silence;
    use super::*;
    use crate::battery::BatteryLevel;
    use crate::fake::Answering;

    #[derive(Default)]
    struct Fake {
        is_off: bool,
        tells_when: bool,
        values: BTreeMap<u8, u8>,
        parameters: BTreeMap<u8, Vec<u8>>,
        writes: usize,
    }

    fn answer(headset: &mut Fake, sent: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!((sent.len(), sent[0], sent[2]), (REPORT_LEN, REPORT, 0x80));
        let message = &sent[3..3 + usize::from(sent[1])];
        assert_eq!(&message[..2], [5, 0x5A]);
        let body = &message[4..];
        assert_eq!(body.len(), usize::from(message[2]));
        let told = |kind: u8, body: &[u8]| {
            let mut report = vec![ANSWERS, body.len() as u8 + 4, 0x80, 5, kind, body.len() as u8, 0];
            report.extend(body);
            report.resize(REPORT_LEN, 0);
            report
        };
        if headset.is_off {
            return Vec::new();
        }
        let answer = match *body {
            [0xD6, 0x0C, 0] => {
                return vec![
                    vec![ANSWERS, 0, 0],
                    told(0x5B, &[0xD6, 0x0C, 0]),
                    told(0x5D, &[0xD6, 0x0C, 0, 0, 64]),
                ];
            }
            [1, 9, key, 0] => match headset.values.get(&key) {
                Some(value) => vec![1, 9, key, 0, 0, *value],
                None => vec![1, 9, key, 0, 1, 0],
            },
            [0, 9, key, 0, value] => {
                headset.values.insert(key, value);
                headset.writes += 1;
                vec![0, 9, key, 0, 0]
            }
            [0x83, 0x2C, parameter, 0] => {
                let value = &headset.parameters[&parameter];
                let len = if headset.tells_when { value.len() } else { 1 };
                [&[0x83, 0x2C, 0, parameter, 0], &value[..len]].concat()
            }
            [0x82, 0x2C, 7, 0, _] => {
                let voice = headset.parameters.get_mut(&7).unwrap();
                voice[0] = 1 - voice[0];
                headset.writes += 1;
                vec![0x82, 0x2C, 0, 7, 0]
            }
            [0x82, 0x2C, parameter, 0, ref value @ ..] => {
                headset.parameters.insert(parameter, value.to_vec());
                headset.writes += 1;
                vec![0x82, 0x2C, 0, parameter, 0]
            }
            _ => panic!("unexpected {body:02X?}"),
        };
        vec![told(0x5B, &answer)]
    }

    fn fake(tells_when: bool) -> Answering<Fake> {
        let state = Fake {
            tells_when,
            values: [(0x20, 7), (0x24, 1), (0x28, 0x88), (0x2C, 12)].into(),
            parameters: [(7, vec![0]), (1, vec![1, 0, 0x08, 0x07, 1, 0, 0x08, 0x07])].into(),
            ..Fake::default()
        };
        Answering::with_many(state, answer)
    }

    fn values(headset: &mut SmallMouse) -> Vec<(String, i32)> {
        let image = headset.read_image().unwrap();
        let options = headset.options(&image).into_iter();
        options
            .map(|option| (option.id, option.value.number().unwrap()))
            .collect()
    }

    #[test]
    fn it_tells_its_settings_and_its_battery() {
        let device = fake(true);
        let mut maxwell = open(device.clone(), 0x4B19, false).unwrap();
        assert_eq!(
            values(&mut maxwell),
            [
                ("sidetone", 0),
                ("sidetone-volume", 12),
                ("microphone-noise-level", 1),
                ("prompt-volume", 7),
                ("volume-limiter", 1),
                ("auto-off", 30),
            ]
            .map(|(id, value)| (id.to_owned(), value))
        );
        assert!(maxwell.guesses().is_empty() && maxwell.given().is_none());
        let battery = maxwell.battery().unwrap().unwrap();
        assert_eq!(battery.level, BatteryLevel::Percent(64));
        let mut second = open(device, 0x4B29, false).unwrap();
        assert!(values(&mut second).iter().all(|(id, _)| id != "volume-limiter"));
    }

    #[test]
    fn ones_own_voice_is_turned_over_once_and_only_when_it_differs() {
        let device = fake(true);
        let mut maxwell = open(device.clone(), 0x4B29, false).unwrap();
        maxwell.set_option("sidetone", 1.into()).unwrap();
        maxwell.set_option("sidetone", 1.into()).unwrap();
        assert_eq!(device.state().parameters[&7][0], 1);
        assert_eq!(device.state().writes, 1);
        maxwell.set_option("auto-off", 360.into()).unwrap();
        assert_eq!(device.state().parameters[&1], [1, 0, 0x60, 0x54, 1, 0, 0x60, 0x54]);
        maxwell.set_option("auto-off", 0.into()).unwrap();
        assert_eq!(device.state().parameters[&1][0], 0);
    }

    #[test]
    fn one_that_hides_when_it_goes_off_is_shown_what_it_was_given() {
        let device = fake(false);
        let mut maxwell = open(device.clone(), 0x4B19, false).unwrap();
        assert_eq!(maxwell.guesses(), ["auto-off"]);
        maxwell.set_option("auto-off", 60.into()).unwrap();
        assert!(maxwell.guesses().is_empty());
        let given = maxwell.given().unwrap();
        let mut again = open(device, 0x4B19, false).unwrap();
        again.recall(given);
        assert!(values(&mut again).contains(&("auto-off".to_owned(), 60)));
    }

    #[test]
    fn one_that_is_off_is_silent_and_the_equalizer_is_out_of_reach() {
        let device = fake(true);
        device.state().is_off = true;
        assert!(open(device, 0x4B19, false).is_err_and(|error| is_silence(&error)));
        assert!(number(VALUE).is_err() && number(PARAMETER | 0x0B).is_err());
    }
}
