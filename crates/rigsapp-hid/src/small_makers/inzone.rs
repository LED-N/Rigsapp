//! Sony's INZONE headsets and earbuds, by their dongle. All speak the same packets: as reports of
//! the dongle's own HID collection, or, for the H9 and the H7, by its serial port.
//!
//! A headset leaves a question about a setting it does not have unanswered.
//!
//! Written from the documentation of OpenInzone and HeadsetControl (GPL): facts only, no code.
//! Tried on simulated headsets only.
//!
//! Left out: the equalizer and the spatial sound, which Sony's program computes on the PC, what a
//! touch of the earbuds does, and the firmware.

use std::time::{Duration, Instant};

use super::asus_headsets::status;
use super::field::Field;
use super::{Layout, Link, SmallMouse, silence};
use crate::battery::BatteryStatus;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const SONY: u16 = 0x054C;
/// The dongle of the H9 and of the H7, which has a serial port instead of a collection.
pub const SERIAL: u16 = 0x0E53;
#[cfg(windows)]
pub const BAUD: u32 = 460_800;

const REPORT: u8 = 2;
pub const REPORTS: &[u8] = &[REPORT];
const REPORT_LEN: usize = 64;

/// The headset behind the dongle, seen from the PC.
const HEADSET: u8 = 0x41;
const GET: u8 = 1;
const SET: u8 = 2;
const TOLD: u8 = 0x10;
const CHANGED: u8 = 0x20;
const KEY: [u8; 2] = [0x96, 0xC3];

const MODEL: u8 = 0x02;
const BATTERY: u8 = 0x04;
/// Muted, how loud (0 to 30), then a byte given back as it came.
const VOLUME: (u32, usize) = (0x21, 3);
/// 0: the game only, 100: the voices only.
const BALANCE: (u32, usize) = (0x22, 1);
const SIDETONE: (u32, usize) = (0x23, 2);
/// Muted, how loud.
const MICROPHONE: (u32, usize) = (0x24, 3);
/// Off, cancelled or let in; how much is let in (1 to 20); a byte given back; the voices first.
const AROUND: (u32, usize) = (0x41, 4);
/// What the button of the headset goes through: off, cancelled, let in.
const BUTTON: (u32, usize) = (0x42, 3);
const AT_START: (u32, usize) = (0x43, 1);
const BLUETOOTH: (u32, usize) = (0x63, 1);
const AUTO_OFF: (u32, usize) = (0x81, 1);
const LANGUAGE: (u32, usize) = (0x83, 1);
const PROMPTS: (u32, usize) = (0x84, 1);
const BLUETOOTH_CALLS: (u32, usize) = (0x8E, 1);

struct Model {
    product: u16,
    name: &'static str,
    settings: &'static [(u32, usize)],
    /// It is told twice when to go off.
    is_twice: bool,
}

static MODELS: &[Model] = &[
    Model {
        product: 0x0EC2,
        name: "INZONE Buds",
        settings: &[
            VOLUME,
            BALANCE,
            SIDETONE,
            MICROPHONE,
            AROUND,
            AT_START,
            AUTO_OFF,
            LANGUAGE,
            PROMPTS,
            BLUETOOTH_CALLS,
        ],
        is_twice: false,
    },
    Model {
        product: 0x0FA8,
        name: "INZONE H9 II",
        settings: &[
            VOLUME, BALANCE, SIDETONE, AROUND, BUTTON, AT_START, BLUETOOTH, AUTO_OFF, PROMPTS,
        ],
        is_twice: true,
    },
    Model {
        product: 0x0EBF,
        name: "INZONE H5",
        settings: &[VOLUME, BALANCE, SIDETONE, MICROPHONE, AUTO_OFF],
        is_twice: false,
    },
    Model {
        product: SERIAL,
        name: "INZONE H9",
        settings: &[VOLUME, BALANCE, SIDETONE, AROUND, BUTTON, AT_START, AUTO_OFF],
        is_twice: false,
    },
];

const H7: u8 = 1;

pub fn is_known(vendor: u16, product: u16, usage_page: u16) -> bool {
    // The H9's dongle has no collection to speak to: this one only says that it is there.
    let page = if product == SERIAL { 0xFF00 } else { 0xFF04 };
    vendor == SONY && usage_page == page && MODELS.iter().any(|model| model.product == product)
}

/// Never the firmware (`A0`).
fn is_allowed(id: u8, is_set: bool) -> bool {
    let is_setting = MODELS
        .iter()
        .flat_map(|model| model.settings)
        .any(|(place, _)| *place == u32::from(id));
    is_setting || (!is_set && [MODEL, BATTERY].contains(&id))
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

struct Inzone<T: Transport> {
    transport: T,
    is_serial: bool,
    is_twice: bool,
    transaction: u16,
    /// What came and is not a whole packet yet.
    pending: Vec<u8>,
}

impl<T: Transport> Inzone<T> {
    fn send(&mut self, packet: &[u8]) -> Result<(), Error> {
        if self.is_serial {
            return Ok(self.transport.write(packet)?);
        }
        for part in packet.chunks(REPORT_LEN - 2) {
            let mut report = vec![REPORT, part.len() as u8];
            report.extend(part);
            report.resize(REPORT_LEN, 0);
            self.transport.write(&report)?;
        }
        Ok(())
    }

    /// The next whole packet: who sent it, what about, its kind, its number, then its bytes.
    fn packet(&mut self, deadline: Instant) -> Result<Option<Vec<u8>>, Error> {
        loop {
            // A stream is taken up again at the next header.
            while !self.pending.is_empty() && !self.pending.starts_with(&[4, 0xFF][..self.pending.len().min(2)]) {
                self.pending.remove(0);
            }
            if let Some(&len) = self.pending.get(2)
                && self.pending.len() >= usize::from(len) + 3
            {
                let packet: Vec<u8> = self.pending.drain(..usize::from(len) + 3).collect();
                let (&check, told) = packet.split_last().ok_or(Error::Malformed("an empty packet"))?;
                if told.len() >= 11 && told[4..6] == KEY && sum(&told[3..]) == check {
                    return Ok(Some(told[6..].to_vec()));
                }
                continue;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Ok(None);
            };
            let Some(report) = self.transport.read(left)? else {
                return Ok(None);
            };
            if self.is_serial {
                self.pending.extend(report);
            } else if let [REPORT, len, bytes @ ..] = report.as_slice() {
                self.pending.extend(bytes.iter().take(usize::from(*len)));
            }
        }
    }

    fn ask(&mut self, id: u8, kind: u8, value: &[u8]) -> Result<Vec<u8>, Error> {
        if !is_allowed(id, kind == SET) {
            return Err(Error::Refused("this command is never sent to this headset".to_owned()));
        }
        for _ in 0..2 {
            // The dongle numbers what it says by itself 1.
            self.transaction = self.transaction.wrapping_add(1).max(2);
            let number = self.transaction.to_le_bytes();
            let mut packet = vec![1, 0, 0xFC, 8 + value.len() as u8];
            packet.extend(KEY);
            packet.extend([HEADSET, id, kind, number[0], number[1]]);
            packet.extend(value);
            packet.push(sum(&packet[4..]));
            self.send(&packet)?;
            let deadline = Instant::now() + Duration::from_millis(500);
            while let Some(told) = self.packet(deadline)? {
                if told[1] == id && [TOLD, CHANGED].contains(&told[2]) && told[3..5] == number {
                    return Ok(told[5..].to_vec());
                }
            }
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for Inzone<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let id = u8::try_from(place).map_err(|_| Error::Malformed("no such setting"))?;
        // The headset answered already: only this setting is missing.
        let absent = |error| match error {
            Error::Timeout { .. } => Error::Refused("this headset does not have it".to_owned()),
            error => error,
        };
        let mut told = self.ask(id, GET, &[]).map_err(absent)?;
        if told.is_empty() || told.iter().all(|byte| *byte == 0xFF) {
            return Err(Error::Refused("this headset does not have it".to_owned()));
        }
        told.resize(len, 0xFF);
        Ok(told)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let id = u8::try_from(place).map_err(|_| Error::Malformed("no such setting"))?;
        if place == AUTO_OFF.0 && self.is_twice {
            return self.ask(id, SET, &bytes.repeat(2)).map(drop);
        }
        self.ask(id, SET, bytes).map(drop)
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let told = self.ask(BATTERY, GET, &[])?;
        // A headset, or each earbud, then their case: the first to run out.
        let ears = told.chunks_exact(2).take(2).map(|part| part[1]);
        let percent = ears.filter(|percent| *percent <= 100).min();
        let mut raw = [0xFF; 4];
        for (to, from) in raw.iter_mut().zip(&told) {
            *to = *from;
        }
        // Whether it charges was never seen in these bytes.
        status(percent.unwrap_or(u8::MAX), false, raw).map(Some)
    }
}

/// By the serial port when `is_serial`.
pub fn connect<T: Transport + Send + 'static>(
    transport: T,
    product: u16,
    is_serial: bool,
) -> Result<SmallMouse, Error> {
    let model = MODELS
        .iter()
        .find(|model| model.product == product)
        .ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    let mut link = Inzone {
        transport,
        is_serial,
        is_twice: model.is_twice,
        transaction: 1,
        pending: Vec::new(),
    };
    // Off, only its dongle is there.
    link.battery()?;
    let is_h7 = is_serial && link.ask(MODEL, GET, &[])?.first() == Some(&H7);
    let settings = model.settings.iter();
    Ok(SmallMouse::new(
        link,
        Layout {
            maker: "Sony",
            name: if is_h7 { "INZONE H7" } else { model.name }.to_owned(),
            fields: settings.flat_map(|setting| fields(model, *setting)).collect(),
            has_battery: true,
            probes: true,
            ..Layout::default()
        },
    ))
}

fn fields(model: &Model, setting: (u32, usize)) -> Vec<Field> {
    match setting {
        VOLUME => vec![Field::range("headset-volume", VOLUME, 1, (0, 30, 1), 1)],
        BALANCE => vec![Field::new(
            "mix",
            OptionKind::Range {
                min: 0,
                max: 255,
                step: 1,
            },
            BALANCE,
            |bytes| Some(*bytes.first()?).filter(|mix| *mix <= 100).map(shown),
            |bytes, mix| {
                // It moves ten by ten.
                let tens = (mix * 10 + 127) / 255;
                *bytes.first_mut()? = u8::try_from(tens * 10).ok().filter(|mix| *mix <= 100)?;
                Some(())
            },
        )],
        SIDETONE => vec![Field::range("sidetone-volume", SIDETONE, 0, (0, 10, 1), 1)],
        MICROPHONE => vec![
            Field::switch("microphone-muted", MICROPHONE, 0),
            Field::range("microphone-volume", MICROPHONE, 1, (0, 50, 1), 1),
        ],
        AROUND => vec![
            Field::codes("noise-mode", AROUND, 0, &[(0, 0), (2, 1), (1, 2)]),
            Field::range("transparency", AROUND, 1, (1, 20, 1), 1).only_if(|bytes| bytes[0] == 2),
            Field::switch("voice-focus", AROUND, 3).only_if(|bytes| bytes[0] == 2),
        ],
        BUTTON => vec![Field::new(
            "noise-button",
            OptionKind::Choice(vec![7, 6, 3, 5]),
            BUTTON,
            |bytes| {
                let is_on = |at: usize| Some(i32::from(*bytes.get(at)? == 1) << at);
                Some(is_on(0)? | is_on(1)? | is_on(2)?)
            },
            |bytes, modes| {
                for (at, byte) in bytes.iter_mut().enumerate() {
                    *byte = u8::from(modes >> at & 1 == 1);
                }
                Some(())
            },
        )],
        AT_START => vec![Field::codes(
            "noise-start",
            AT_START,
            0,
            &[(3, 3), (0, 0), (2, 1), (1, 2)],
        )],
        BLUETOOTH => vec![Field::switch("bluetooth-on", BLUETOOTH, 0)],
        AUTO_OFF => {
            // The earbuds only have fifteen minutes, or never.
            let minutes: &[u8] = if model.settings.contains(&LANGUAGE) {
                &[15, 0]
            } else {
                &[5, 15, 30, 60, 180, 0]
            };
            let codes: Vec<_> = minutes.iter().map(|minutes| (*minutes, i32::from(*minutes))).collect();
            vec![Field::codes("auto-off", AUTO_OFF, 0, &codes)]
        }
        LANGUAGE => vec![Field::codes("prompt-language", LANGUAGE, 0, &[(0, 1), (1, 3), (2, 2)])],
        PROMPTS => vec![Field::switch("voice-prompts", PROMPTS, 0)],
        BLUETOOTH_CALLS => vec![Field::switch("bluetooth-switch", BLUETOOTH_CALLS, 0)],
        _ => Vec::new(),
    }
}

/// Out of 255, as on the page.
fn shown(percent: u8) -> i32 {
    (i32::from(percent) * 255 + 50) / 100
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
        is_serial: bool,
        is_off: bool,
        settings: BTreeMap<u8, Vec<u8>>,
    }

    /// The documented exchange about the balance, whose bytes are known.
    const QUESTION: [u8; 13] = [1, 0, 0xFC, 8, 0x96, 0xC3, 0x41, 0x22, 1, 1, 0, 0xBE, 0];
    const ANSWER: [u8; 13] = [4, 0xFF, 0x0A, 0, 0x96, 0xC3, 0x14, 0x22, 0x10, 1, 0, 0x32, 0xD2];

    fn answer(headset: &mut Fake, sent: &[u8]) -> Vec<Vec<u8>> {
        let sent = if headset.is_serial {
            sent
        } else {
            assert_eq!((sent[0], sent.len()), (REPORT, REPORT_LEN));
            &sent[2..2 + usize::from(sent[1])]
        };
        let (check, packet) = sent.split_last().unwrap();
        assert_eq!(sum(&packet[4..]), *check);
        let (id, kind) = (packet[7], packet[8]);
        if headset.is_off || !headset.settings.contains_key(&id) {
            return Vec::new();
        }
        if kind == SET {
            headset.settings.insert(id, packet[11..].to_vec());
        }
        let value = &headset.settings[&id];
        let mut told = vec![4, 0xFF, 9 + value.len() as u8, 0, 0x96, 0xC3, 0x14, id];
        told.extend([if kind == SET { CHANGED } else { TOLD }, packet[9], packet[10]]);
        told.extend(value);
        told.push(sum(&told[3..]));
        if headset.is_serial {
            // A stream is cut anywhere, and may start in the middle of something.
            return vec![vec![7, 4], told[..5].to_vec(), told[5..].to_vec()];
        }
        let mut report = vec![REPORT, told.len() as u8];
        report.extend(told);
        report.resize(REPORT_LEN, 0);
        // Something it says by itself comes first.
        vec![vec![REPORT, 0], report]
    }

    fn fake(product: u16, settings: &[(u8, &[u8])]) -> (Answering<Fake>, Result<SmallMouse, Error>) {
        let settings = settings.iter().map(|(id, value)| (*id, value.to_vec())).collect();
        let is_serial = product == SERIAL;
        let device = Answering::with_many(
            Fake {
                is_serial,
                settings,
                ..Fake::default()
            },
            answer,
        );
        let headset = connect(device.clone(), product, is_serial);
        (device, headset)
    }

    fn values(headset: &mut SmallMouse) -> Vec<(String, i32)> {
        let image = headset.read_image().unwrap();
        let options = headset.options(&image).into_iter();
        options
            .map(|option| (option.id, option.value.number().unwrap()))
            .collect()
    }

    #[test]
    fn packets_are_the_documented_ones() {
        assert_eq!(sum(&QUESTION[4..11]), QUESTION[11]);
        assert_eq!(sum(&ANSWER[3..12]), ANSWER[12]);
        assert!(is_allowed(0x22, true) && !is_allowed(BATTERY, true));
        assert!(!is_allowed(0xA0, false) && !is_allowed(0xA0, true));
    }

    #[test]
    fn earbuds_tell_what_they_have() {
        let (device, buds) = fake(
            0x0EC2,
            &[
                (0x04, &[0, 47, 0, 0xFF, 0xFF, 34]),
                (0x21, &[0, 21, 0xFF]),
                (0x22, &[50]),
                (0x23, &[2, 0xFF]),
                (0x24, &[0, 0xFF, 0xFF]),
                (0x41, &[2, 20, 0xFF, 0]),
                (0x43, &[3]),
                (0x81, &[15]),
                (0x83, &[1]),
                (0x84, &[1]),
                (0x8E, &[0]),
            ],
        );
        let mut buds = buds.unwrap();
        assert_eq!(
            values(&mut buds),
            [
                ("headset-volume", 21),
                ("mix", 128),
                ("sidetone-volume", 2),
                ("microphone-muted", 0),
                ("noise-mode", 1),
                ("transparency", 20),
                ("voice-focus", 0),
                ("noise-start", 3),
                ("auto-off", 15),
                ("prompt-language", 3),
                ("voice-prompts", 1),
                ("bluetooth-switch", 0),
            ]
            .map(|(id, value)| (id.to_owned(), value))
        );
        let battery = buds.battery().unwrap().unwrap();
        assert_eq!(battery.level, BatteryLevel::Percent(47));
        // Only one byte changes: the others go back as they came.
        buds.set_option("noise-mode", 2.into()).unwrap();
        assert_eq!(device.state().settings[&0x41], [1, 20, 0xFF, 0]);
        buds.set_option("mix", 80.into()).unwrap();
        assert_eq!(device.state().settings[&0x22], [30]);
        assert!(buds.set_option("auto-off", 30.into()).is_err());
    }

    #[test]
    fn the_newer_one_is_told_twice_when_to_go_off() {
        let (device, headset) = fake(0x0FA8, &[(0x04, &[0, 80]), (0x81, &[30]), (0x42, &[0, 1, 1])]);
        let mut headset = headset.unwrap();
        headset.set_option("auto-off", 60.into()).unwrap();
        headset.set_option("noise-button", 3.into()).unwrap();
        assert_eq!(device.state().settings[&0x81], [60, 60]);
        assert_eq!(device.state().settings[&0x42], [1, 1, 0]);
    }

    #[test]
    fn the_serial_ones_say_which_they_are() {
        let (_, h9) = fake(SERIAL, &[(0x04, &[0, 80]), (0x02, &[0, 1]), (0x23, &[4, 0xFF])]);
        let mut h9 = h9.unwrap();
        assert_eq!(h9.name(), "INZONE H9");
        assert_eq!(values(&mut h9), [("sidetone-volume".to_owned(), 4)]);
        let (_, h7) = fake(SERIAL, &[(0x04, &[0, 80]), (0x02, &[1, 1])]);
        assert_eq!(h7.unwrap().name(), "INZONE H7");
    }

    #[test]
    fn one_that_is_off_is_silent() {
        let (_, off) = fake(0x0EBF, &[]);
        assert!(off.is_err_and(|error| is_silence(&error)));
        let (_, away) = fake(0x0EBF, &[(0x04, &[0xFF, 0xFF])]);
        assert!(away.is_err_and(|error| is_silence(&error)));
    }
}
