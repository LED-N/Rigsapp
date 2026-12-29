//! The EPOS H3PRO Hybrid, by its dongle or its cable: frames of 16-bit words, checked by a CRC.
//!
//! Written from the documentation of HeadsetControl (GPL): facts only, no code. Tried on a
//! simulated headset only.
//!
//! Left out: the slider of its noise cancelling, which only the headset moves, and what the EPOS
//! program does on the PC (equalizer, surround sound, smart button).

use std::time::{Duration, Instant};

use super::asus_headsets::status;
use super::field::Field;
use super::{Layout, Link, SmallMouse, silence};
use crate::battery::BatteryStatus;
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

pub const EPOS: u16 = 0x1395;
pub const USAGE: (u16, u16) = (0xFFFF, 1);
const DONGLE: u16 = 0x0303;
const CABLE: u16 = 0x0101;
const REPORT: u8 = 1;
pub const REPORTS: &[u8] = &[REPORT];
const REPORT_LEN: usize = 107;
const HEADER: usize = 13;

const REQUEST: u16 = 4;
const PLUGGED: u16 = 1;
const BEHIND: u16 = 5;

type Command = [u16; 2];
const CONNECTED: Command = [0x01, 0x09];
const BATTERY: Command = [0x12, 0x03];

/// A place is the command that reads it; the one before it writes.
const fn place([group, command]: Command) -> (u32, usize) {
    ((group as u32) << 8 | command as u32, 1)
}

const SIDETONE: (u32, usize) = place([0x0A, 0x0C]);
const NOISE: (u32, usize) = place([0x0A, 0x12]);
const SLEEP: (u32, usize) = place([0x01, 0x20]);

fn command(place: u32) -> Result<Command, Error> {
    if [SIDETONE, NOISE, SLEEP].iter().any(|(known, _)| *known == place) {
        return Ok([(place >> 8) as u16, (place & 0xFF) as u16]);
    }
    Err(Error::Refused("this command is never sent to this headset".to_owned()))
}

pub fn is_known(vendor: u16, product: u16, usage: (u16, u16)) -> bool {
    vendor == EPOS && usage == USAGE && [DONGLE, CABLE].contains(&product)
}

fn crc(bytes: &[u8]) -> u16 {
    let crc = bytes.iter().fold(0xFF_u8, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc, _| crc << 1 ^ if crc & 0x80 != 0 { 7 } else { 0 })
    });
    crc.into()
}

fn frame(target: u16, words: &[u16]) -> Vec<u8> {
    let payload: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut report = vec![REPORT, 0xEB, 0xFE];
    for word in [1, REQUEST, target, payload.len() as u16, crc(&payload)] {
        report.extend(word.to_le_bytes());
    }
    report.extend(payload);
    report.resize(REPORT_LEN, 0);
    report
}

/// Who it is from or for, then its words.
fn words(report: &[u8]) -> Option<(u16, Vec<u16>)> {
    let word = |at: usize| Some(u16::from_le_bytes([*report.get(at)?, *report.get(at + 1)?]));
    if !report.starts_with(&[REPORT, 0xEB, 0xFE]) || word(5)? != REQUEST {
        return None;
    }
    let payload = report.get(HEADER..HEADER + usize::from(word(9)?))?;
    if word(11)? != crc(payload) {
        return None;
    }
    let pairs = payload.chunks_exact(2);
    Some((
        word(7)?,
        pairs.map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect(),
    ))
}

struct H3Pro<T: Transport> {
    transport: T,
    is_dongle: bool,
}

impl<T: Transport> H3Pro<T> {
    /// The value it answers.
    fn ask(&mut self, target: u16, command: Command, value: Option<u16>) -> Result<u16, Error> {
        let mut request = command.to_vec();
        request.extend(value);
        self.transport.write(&frame(target, &request))?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(report) = self.transport.read(left)? else {
                break;
            };
            let Some((from, words)) = words(&report) else {
                continue;
            };
            if !words.starts_with(&command) {
                continue;
            }
            if from == target - 1 {
                return words.get(2).copied().ok_or(Error::Malformed("answer too short"));
            }
            if from == PLUGGED && target == BEHIND {
                // The dongle gives the request back: the headset is off.
                break;
            }
        }
        Err(silence())
    }

    fn headset(&self) -> u16 {
        if self.is_dongle { BEHIND } else { PLUGGED }
    }
}

impl<T: Transport + Send> Link for H3Pro<T> {
    fn read(&mut self, place: u32, _: usize) -> Result<Vec<u8>, Error> {
        let value = self.ask(self.headset(), command(place)?, None)?;
        let value = u8::try_from(value).map_err(|_| Error::Malformed("a value too big"))?;
        Ok(vec![value])
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let [group, read] = command(place)?;
        let &[value] = bytes else {
            return Err(Error::Malformed("one byte at a time"));
        };
        match self.ask(self.headset(), [group, read - 1], Some(value.into()))? {
            0 => Ok(()),
            _ => Err(Error::Refused("the headset refused this value".to_owned())),
        }
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if self.is_dongle && self.ask(PLUGGED, CONNECTED, None)? == 0 {
            return Err(silence());
        }
        let percent = self.ask(self.headset(), BATTERY, None)?;
        let percent = u8::try_from(percent).unwrap_or(u8::MAX);
        status(percent, false, [percent, 0, 0, 0]).map(Some)
    }
}

pub fn connect<T: Transport + Send + 'static>(transport: T, product: u16) -> Result<SmallMouse, Error> {
    let mut link = H3Pro {
        transport,
        is_dongle: product == DONGLE,
    };
    link.battery()?;
    Ok(SmallMouse::new(
        link,
        Layout {
            maker: "EPOS",
            name: "H3PRO Hybrid".to_owned(),
            fields: vec![
                Field::range("sidetone-volume", SIDETONE, 0, (0, 255, 1), 1),
                Field::switch("microphone-noise", NOISE, 0),
                Field::switch("quick-sleep", SLEEP, 0),
            ],
            has_battery: true,
            ..Layout::default()
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::super::is_silence;
    use super::*;
    use crate::battery::BatteryLevel;
    use crate::fake::Answering;

    struct Fake {
        target: u16,
        is_off: bool,
        voice: u16,
        noise: u16,
        sleep: u16,
    }

    fn answer(headset: &mut Fake, sent: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(sent.len(), REPORT_LEN);
        let (target, asked) = words(sent).unwrap();
        if headset.is_off && target == BEHIND {
            return Some(frame(PLUGGED, &asked));
        }
        let mut told = asked[..2].to_vec();
        told.push(match asked[..] {
            [0x01, 0x09] => u16::from(!headset.is_off),
            [0x12, 0x03] => 60,
            _ if target != headset.target => panic!("{asked:X?} is for the headset"),
            [0x0A, 0x0C] => headset.voice,
            [0x0A, 0x12] => headset.noise,
            [0x01, 0x20] => headset.sleep,
            [0x0A, 0x0B, value] => {
                headset.voice = value;
                0
            }
            [0x0A, 0x11, value] => {
                headset.noise = value;
                0
            }
            [0x01, 0x1F, value] => {
                headset.sleep = value;
                0
            }
            _ => panic!("unexpected {asked:X?}"),
        });
        Some(frame(target - 1, &told))
    }

    fn fake(product: u16, is_off: bool) -> Answering<Fake> {
        let state = Fake {
            target: if product == DONGLE { BEHIND } else { PLUGGED },
            is_off,
            voice: 128,
            noise: 0,
            sleep: 1,
        };
        Answering::new(state, answer)
    }

    #[test]
    fn it_is_set_by_its_dongle_and_by_its_cable() {
        for product in [DONGLE, CABLE] {
            let device = fake(product, false);
            let mut headset = connect(device.clone(), product).unwrap();
            let battery = headset.battery().unwrap().unwrap();
            assert_eq!(battery.level, BatteryLevel::Percent(60));
            headset.set_option("sidetone-volume", 255.into()).unwrap();
            headset.set_option("microphone-noise", 1.into()).unwrap();
            headset.set_option("quick-sleep", 0.into()).unwrap();
            let state = device.state();
            assert_eq!((state.voice, state.noise, state.sleep), (255, 1, 0));
        }
    }

    #[test]
    fn one_that_is_off_is_silent() {
        let off = connect(fake(DONGLE, true), DONGLE);
        assert!(off.is_err_and(|error| is_silence(&error)));
        assert!(command(0x0A0B).is_err());
    }

    #[test]
    fn a_damaged_frame_is_left_out() {
        let mut report = frame(BEHIND, &[0x12, 0x03]);
        assert_eq!(words(&report), Some((BEHIND, vec![0x12, 0x03])));
        report[13] ^= 1;
        assert_eq!(words(&report), None);
    }
}
