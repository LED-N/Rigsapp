//! Wireless headsets whose dongle speaks report `55`: MCHOSE's X9 and V9 Pro, and the ATK Neptune
//! N9 V2 Ultra.
//!
//! Written from the documentation of HeadsetControl (GPL): facts only, no code. Tried on simulated
//! headsets only.
//!
//! Left out: the equalizers, and the settings of the two MCHOSE, which are not documented.

use std::time::{Duration, Instant};

use super::asus_headsets::status;
use super::field::Field;
use super::{Image, Layout, Link, SmallMouse, compx, mchose, silence};
use crate::battery::BatteryStatus;
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

pub const USAGE: (u16, u16) = (0xFF90, 1);
const REPORT: u8 = 0x55;
pub const REPORTS: &[u8] = &[REPORT];
const REPORT_LEN: usize = 64;
/// The sound chip's maker, which the V9 Pro says it is.
pub const C_MEDIA: u16 = 0x291D;

const STATE: [u8; 2] = [0x65, 1];
const CHARGING: u8 = 3;

/// Whether one's own voice is heard, and how loud: only the first is told as it is.
const SIDETONE: (u32, usize) = (0x07, 2);
const AUTO_OFF: (u32, usize) = (0x23, 1);

struct Model {
    id: (u16, u16),
    maker: &'static str,
    name: &'static str,
    has_settings: bool,
}

static MODELS: [Model; 3] = [
    Model {
        id: (mchose::MCHOSE, 0x6045),
        maker: "MCHOSE",
        name: "X9",
        has_settings: false,
    },
    Model {
        id: (C_MEDIA, 0x385D),
        maker: "MCHOSE",
        name: "V9 Pro",
        has_settings: false,
    },
    Model {
        id: (compx::ATK, 0x12D6),
        maker: "ATK",
        name: "Neptune N9 V2 Ultra",
        has_settings: true,
    },
];

fn model(vendor: u16, product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.id == (vendor, product))
}

pub fn is_known(vendor: u16, product: u16, usage: (u16, u16)) -> bool {
    usage == USAGE && model(vendor, product).is_some()
}

struct Headset<T: Transport> {
    transport: T,
    has_settings: bool,
    /// How loud one's own voice was asked to be.
    voice: Option<u8>,
}

impl<T: Transport> Headset<T> {
    fn tell(&mut self, request: &[u8]) -> Result<(), Error> {
        let mut report = vec![REPORT];
        report.extend(request);
        report.resize(REPORT_LEN, 0);
        Ok(self.transport.write(&report)?)
    }

    /// Its battery, whether it charges, then its settings. Off, it says nothing.
    fn state(&mut self) -> Result<Vec<u8>, Error> {
        self.tell(&STATE)?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(report) = self.transport.read(left)? else {
                break;
            };
            if let [REPORT, 0x65, state @ ..] = report.as_slice()
                && state.len() >= 8
            {
                return Ok(state.to_vec());
            }
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for Headset<T> {
    fn read(&mut self, place: u32, _: usize) -> Result<Vec<u8>, Error> {
        let state = self.state()?;
        match place {
            7 if state[6] == 0 => Ok(vec![0, 0]),
            7 => Ok(vec![1, self.voice.unwrap_or(2)]),
            0x23 => Ok(vec![state[5]]),
            _ => Err(Error::Refused("this command is never sent to this headset".to_owned())),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if !self.has_settings || ![SIDETONE.0, AUTO_OFF.0].contains(&place) {
            return Err(Error::Refused("this command is never sent to this headset".to_owned()));
        }
        self.tell(&[&[place as u8, 1], bytes].concat())?;
        if place == SIDETONE.0 {
            self.voice = Some(bytes[1]).filter(|voice| *voice > 0);
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let state = self.state()?;
        let raw = [state[0], state[1], state[2], state[3]];
        status(state[0], state[1] == CHARGING, raw).map(Some)
    }

    fn given(&self) -> Option<Image> {
        self.has_settings.then(|| Image {
            pieces: self.voice.iter().map(|voice| (SIDETONE.0, vec![1, *voice])).collect(),
        })
    }

    fn recall(&mut self, given: Image) {
        let voice = given.pieces.iter().find(|(place, _)| *place == SIDETONE.0);
        self.voice = voice.and_then(|(_, bytes)| bytes.get(1).copied());
        self.voice = self.voice.filter(|voice| (1..=4).contains(voice));
    }

    fn is_guess(&self, place: u32) -> bool {
        place == SIDETONE.0 && self.voice.is_none()
    }
}

pub fn connect<T: Transport + Send + 'static>(transport: T, vendor: u16, product: u16) -> Result<SmallMouse, Error> {
    let model = model(vendor, product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    let mut link = Headset {
        transport,
        has_settings: model.has_settings,
        voice: None,
    };
    link.battery()?;
    let fields = if model.has_settings {
        let minutes = [(1, 15), (2, 20), (4, 30), (9, 60), (0xFF, 0)];
        vec![
            Field::range("sidetone-volume", SIDETONE, 1, (0, 4, 1), 1)
                .sealed(|bytes| bytes[0] = u8::from(bytes[1] > 0)),
            Field::codes("auto-off", AUTO_OFF, 0, &minutes),
        ]
    } else {
        Vec::new()
    };
    Ok(SmallMouse::new(
        link,
        Layout {
            maker: model.maker,
            name: model.name.to_owned(),
            fields,
            has_battery: true,
            ..Layout::default()
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::super::is_silence;
    use super::*;
    use crate::battery::{BatteryLevel, Charging};
    use crate::fake::Answering;

    /// What the documentation saw of a headset at 90 %.
    const SEEN: [u8; 10] = [0x55, 0x65, 0x5A, 2, 1, 0, 0, 2, 0, 4];

    #[expect(clippy::ptr_arg, reason = "what `Answering` calls")]
    fn answer(state: &mut Vec<u8>, sent: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(sent.len(), REPORT_LEN);
        match sent[1..5] {
            [0x65, 1, 0, 0] => (!state.is_empty()).then(|| state.clone()),
            // How loud is told all wrong.
            [7, 1, is_on, _] => {
                state[8] = is_on;
                None
            }
            [0x23, 1, code, 0] => {
                state[7] = code;
                None
            }
            _ => panic!("unexpected {sent:02X?}"),
        }
    }

    #[test]
    fn the_neptune_is_set() {
        let device = Answering::new(SEEN.to_vec(), answer);
        let mut neptune = connect(device.clone(), compx::ATK, 0x12D6).unwrap();
        let battery = neptune.battery().unwrap().unwrap();
        assert_eq!(
            (battery.level, battery.charging),
            (BatteryLevel::Percent(90), Charging::Discharging)
        );
        assert_eq!(neptune.guesses(), ["sidetone-volume"]);
        neptune.set_option("auto-off", 0.into()).unwrap();
        neptune.set_option("sidetone-volume", 3.into()).unwrap();
        assert_eq!(device.state()[7..9], [0xFF, 1]);
        assert!(neptune.guesses().is_empty());
        let given = neptune.given().unwrap();
        let mut again = connect(device, compx::ATK, 0x12D6).unwrap();
        again.recall(given);
        let image = again.read_image().unwrap();
        assert_eq!(again.options(&image)[0].value, 3.into());
        again.set_option("sidetone-volume", 0.into()).unwrap();
    }

    #[test]
    fn the_others_only_tell_their_battery() {
        let device = Answering::new(SEEN.to_vec(), answer);
        let mut headset = connect(device, C_MEDIA, 0x385D).unwrap();
        assert!(headset.read_image().unwrap().pieces.is_empty() && headset.given().is_none());
        let off = connect(Answering::new(Vec::new(), answer), mchose::MCHOSE, 0x6045);
        assert!(off.is_err_and(|error| is_silence(&error)));
    }
}
