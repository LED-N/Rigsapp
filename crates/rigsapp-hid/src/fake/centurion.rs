//! Simulated recent Logitech headsets: a PRO X 2 LIGHTSPEED and a G522, each behind its dongle,
//! as the documentation describes them; nothing here was read from a real one.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::logitech_centurion::{FRAME_LEN, REPORT_ADDRESSED, REPORT_PLAIN, unwrap, wrap};
use crate::transport::{Transport, TransportError};

const ERROR_INDEX: u8 = 0xFF;
const INVALID_FEATURE_INDEX: u8 = 0x06;
const INVALID_FUNCTION: u8 = 0x07;
/// What the G522 answers to a value it already has.
const REFUSED: u8 = 0x0B;
/// Where the dongle has its bridge.
const BRIDGE: u8 = 2;

/// See the module's documentation.
#[derive(Debug, Clone)]
pub struct SimulatedCenturion {
    /// Feature IDs by index, each with its version.
    features: Vec<(u16, u8)>,
    address: Option<u8>,
    /// By its cable there is no dongle, so no bridge.
    pub wired: bool,
    /// (feature, function that reads) → the bytes it answers.
    pub state: HashMap<(u16, u8), Vec<u8>>,
    /// Every request that changes something: (feature, function, parameters).
    pub writes: Vec<(u16, u8, Vec<u8>)>,
    /// Switched off: its dongle still answers.
    pub off: bool,
    /// Something said unasked before each answer, as a real one may.
    pub chatty: bool,
    inbox: VecDeque<Vec<u8>>,
}

impl SimulatedCenturion {
    fn new(name: &str, address: Option<u8>, features: &[(u16, u8)]) -> Self {
        let mut all = vec![(0x0000, 0), (0x0001, 0), (0x0100, 0), (0x0101, 0), (0x0104, 0)];
        all.extend_from_slice(features);
        let mut named = vec![u8::try_from(name.len()).unwrap_or(0)];
        named.extend_from_slice(name.as_bytes());
        Self {
            features: all,
            address,
            wired: false,
            state: HashMap::from([
                ((0x0100, 2), b"\x062345AB".to_vec()),
                ((0x0101, 0), named),
                ((0x0104, 0), vec![73, 70, 0]),
            ]),
            writes: Vec::new(),
            off: false,
            chatty: false,
            inbox: VecDeque::new(),
        }
    }

    fn with(mut self, feature: u16, function: u8, bytes: &[u8]) -> Self {
        self.state.insert((feature, function), bytes.to_vec());
        self
    }

    /// Sidetone, one timer, and the equalizer Rigsapp does not write.
    pub fn pro_x2() -> Self {
        Self::new("PRO X 2 LIGHTSPEED", None, &[(0x0108, 0), (0x0604, 1), (0x0636, 0)])
            .with(0x0108, 0, &[30])
            .with(0x0604, 0, &[1, 1, 20])
    }

    /// With an address in its frames, a microphone with settings, an equalizer, a light.
    pub fn g522() -> Self {
        let mut bands = vec![0];
        for frequency in [31_u16, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000] {
            bands.extend_from_slice(&frequency.to_be_bytes());
            // 0 dB.
            bands.extend_from_slice(&[0x16, 0, 120]);
        }
        Self::new(
            "G522 LIGHTSPEED",
            Some(0x23),
            &[
                (0x0108, 4),
                (0x020D, 2),
                (0x0602, 0),
                (0x0604, 2),
                (0x0609, 0),
                (0x060E, 0),
                (0x0611, 0),
                (0x0618, 0),
                (0x0621, 0),
                (0x0631, 0),
            ],
        )
        .with(0x0108, 0, &[15, 5, 60])
        // -6 to 6 dB in 241 steps, two presets of its own.
        .with(0x020D, 0, &[0, 0, 0xFA, 6, 0, 241, 0, 0, 0, 0, 2, 0, 0])
        .with(0x020D, 1, &bands)
        .with(0x020D, 3, &[1])
        .with(0x0602, 0, &[0])
        .with(0x0604, 0, &[1, 1, 0xFF, 5])
        .with(0x0604, 2, &[1, 1, 11])
        .with(0x0609, 0, &[128])
        .with(0x060E, 0, &[1])
        .with(0x060E, 2, &[2])
        .with(0x0611, 0, &[0xF4, 12])
        .with(0x0611, 1, &[0xFE])
        .with(0x0618, 0, &[0])
        // Fixed, cycle, wave, breathing, two colours.
        .with(
            0x0621,
            1,
            &[5, 0, 0, 0, 1, 0, 1, 0, 1, 0, 2, 0, 1, 0, 3, 0, 1, 0, 4, 0, 1],
        )
        .with(0x0621, 2, &[0, 0, 1, 80, 0x13, 0x88, 200, 0, 0, 0])
        .with(0x0631, 0, &[0])
    }

    /// Which function reads what `(feature, function)` writes, and where the bytes go.
    fn written(feature: u16, function: u8, params: &[u8]) -> Option<(u8, usize, &[u8])> {
        Some(match (feature, function) {
            (0x0108, 1) => (0, 0, params),
            (0x020D, 2) => (1, 1, &params[3..]),
            // The level comes last; from version 2, after a byte more.
            (0x0604, 1) => (0, params.len(), &params[params.len() - 1..]),
            (0x0602 | 0x0609 | 0x060E | 0x0618 | 0x0631, 1) => (0, 0, &params[..1]),
            (0x060E, 3) => (2, 0, &params[..1]),
            (0x0611, 2) => (1, 0, &params[..1]),
            (0x0621, 3) => (2, 0, params),
            _ => return None,
        })
    }

    fn answer(&mut self, feature: u16, function: u8, params: &[u8]) -> Result<Vec<u8>, u8> {
        if let Some((read, at, bytes)) = Self::written(feature, function, params) {
            self.writes.push((feature, function, params.to_vec()));
            let state = self.state.get_mut(&(feature, read)).ok_or(INVALID_FUNCTION)?;
            let place = state.get_mut(at..at + bytes.len()).ok_or(REFUSED)?;
            if place == bytes {
                return Err(REFUSED);
            }
            place.copy_from_slice(bytes);
            return Ok(Vec::new());
        }
        self.state.get(&(feature, function)).cloned().ok_or(INVALID_FUNCTION)
    }

    /// The answer of whoever has these features to a message.
    fn reply(&mut self, features: &[(u16, u8)], message: &[u8]) -> Vec<u8> {
        let (index, function, params) = (message[0], message[1], &message[2..]);
        let result = match features.get(usize::from(index)) {
            None => Err(INVALID_FEATURE_INDEX),
            Some((0x0000, _)) if function >> 4 == 0 => {
                let wanted = u16::from_be_bytes([params[0], params[1]]);
                let found = features.iter().position(|&(id, _)| id == wanted);
                Ok(vec![u8::try_from(found.unwrap_or(0)).unwrap_or(0)])
            }
            Some((0x0000, _)) => Ok(vec![1, 1]),
            Some((0x0001, _)) => {
                let count = u8::try_from(features.len()).unwrap_or(0);
                if function >> 4 == 0 {
                    Ok(vec![count])
                } else {
                    let (id, version) = features[usize::from(params[0])];
                    let [high, low] = id.to_be_bytes();
                    Ok(vec![count - params[0] - 1, high, low, 0, version])
                }
            }
            Some(&(feature, _)) => self.answer(feature, function >> 4, params),
        };
        match result {
            Ok(bytes) => [&[index, function], bytes.as_slice()].concat(),
            Err(code) => vec![ERROR_INDEX, index, function, code],
        }
    }

    fn say(&mut self, message: &[u8]) {
        let frame = wrap(self.address, message).expect("the simulated headset only says what fits");
        self.inbox.push_back(frame);
    }
}

impl Transport for SimulatedCenturion {
    /// As on Windows: which of the two reports it takes is only known by trying.
    fn can_write(&self, report_id: u8) -> bool {
        matches!(report_id, REPORT_PLAIN | REPORT_ADDRESSED)
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!(report.len(), FRAME_LEN);
        let (address, message) = unwrap(report).expect("Rigsapp sends whole frames");
        if address.is_some() != self.address.is_some() {
            return Err(TransportError::NoOutputFor(report[0]));
        }
        if address != self.address {
            return Ok(());
        }
        let message = message.to_vec();
        let features = self.features.clone();
        if self.wired {
            let reply = self.reply(&features, &message);
            self.say(&reply);
            return Ok(());
        }
        if message[0] != BRIDGE {
            let reply = self.reply(&[(0x0000, 0), (0x0001, 0), (0x0003, 0), (0x0100, 0)], &message);
            self.say(&reply);
            return Ok(());
        }
        // The dongle says it took the message; the headset answers by an event.
        assert_eq!(usize::from(message[3]), message.len() - 4);
        assert_eq!(message[4], 0);
        self.say(&message[..2]);
        if self.off {
            return Ok(());
        }
        if self.chatty {
            self.say(&[BRIDGE, 0x10, 0, 4, 0xFF, message[5], message[6], 1]);
        }
        let reply = self.reply(&features, &message[5..]);
        let len = u8::try_from(reply.len() + 1).unwrap_or(0);
        self.say(&[&[BRIDGE, 0x10, 0, len, 0], reply.as_slice()].concat());
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.inbox.pop_front())
    }
}
