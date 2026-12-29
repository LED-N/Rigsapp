//! Simulated Logitech devices without onboard profiles: an MX mouse, an MX keyboard, a G
//! headset, a G keyboard. Each keeps the bytes its features answer with and changes them as the documentation
//! says; nothing here was read from a real device.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::transport::{Transport, TransportError};

const REPORT_LONG: u8 = 0x11;
const REPORT_LONG_LEN: usize = 20;
const REPORT_VERY_LONG: u8 = 0x12;
const REPORT_VERY_LONG_LEN: usize = 64;
const ERROR_INDEX: u8 = 0xFF;
const INVALID_ARGUMENT: u8 = 0x02;
const INVALID_FEATURE_INDEX: u8 = 0x06;
const INVALID_FUNCTION: u8 = 0x07;

/// One reprogrammable control (0x1B04): the 9 bytes that describe it, then its reporting flags
/// and what it stands for.
#[derive(Debug, Clone)]
pub struct SimulatedControl {
    pub info: [u8; 9],
    pub flags: u8,
    pub mapped_to: u16,
}

impl SimulatedControl {
    fn new(id: u16, task: u16, flags: u8, group: u8, accepts: u8, extra: u8) -> Self {
        let ([id_high, id_low], [task_high, task_low]) = (id.to_be_bytes(), task.to_be_bytes());
        Self {
            info: [id_high, id_low, task_high, task_low, flags, 0, group, accepts, extra],
            flags: 0,
            mapped_to: 0,
        }
    }
}

/// See the module's documentation.
#[derive(Debug, Clone)]
pub struct SimulatedLogitech {
    /// Feature IDs by index (Root at 0), each with its version.
    features: Vec<(u16, u8)>,
    pub name: String,
    /// Its type (feature 0x0005): 0 keyboard, 3 mouse, 8 headset.
    kind: u8,
    pub unit_id: [u8; 4],
    /// (feature, function that reads) → the bytes it answers.
    pub state: HashMap<(u16, u8), Vec<u8>>,
    pub controls: Vec<SimulatedControl>,
    /// Every request that changes something: (feature, function, the 16 parameter bytes).
    pub writes: Vec<(u16, u8, Vec<u8>)>,
    /// The colours sent for the keys (0x8080 and 0x8081), and those it shows since it was told to.
    painted: HashMap<u8, [u8; 3]>,
    pub shown: HashMap<u8, [u8; 3]>,
    /// Turned off or gone to another computer: no answer.
    pub gone: bool,
    inbox: VecDeque<Vec<u8>>,
}

impl SimulatedLogitech {
    fn new(name: &str, kind: u8, features: &[(u16, u8)]) -> Self {
        let mut all = vec![(0x0000, 0), (0x0001, 0), (0x0003, 0), (0x0005, 0)];
        all.extend_from_slice(features);
        Self {
            features: all,
            name: name.to_owned(),
            kind,
            unit_id: [0xAB, 0xCD, 0x01, 0x02],
            state: HashMap::new(),
            controls: Vec::new(),
            writes: Vec::new(),
            painted: HashMap::new(),
            shown: HashMap::new(),
            gone: false,
            inbox: VecDeque::new(),
        }
    }

    fn with(mut self, feature: u16, function: u8, bytes: &[u8]) -> Self {
        self.state.insert((feature, function), bytes.to_vec());
        self
    }

    /// An MX Master 4: DPI, SmartShift with a force, wheel, thumb wheel, vibrations, the force of
    /// its side button, six controls, three computers.
    pub fn mx_master_4() -> Self {
        let mut mouse = Self::new(
            "MX Master 4",
            3,
            &[
                (0x2201, 0),
                (0x2111, 0),
                (0x2121, 0),
                (0x2150, 0),
                (0x19B0, 0),
                (0x19C0, 0),
                (0x1B04, 5),
                (0x1814, 0),
            ],
        )
        // 200 to 8000 by 50.
        .with(0x2201, 1, &[0, 0x00, 0xC8, 0xE0, 0x32, 0x1F, 0x40])
        .with(0x2201, 2, &[0, 0x03, 0xE8, 0x03, 0xE8])
        .with(0x2111, 0, &[0x01, 0x0A, 0x4B, 0x0E])
        .with(0x2111, 1, &[2, 16, 40])
        .with(0x2121, 0, &[15, 0x1C])
        .with(0x2121, 1, &[0x02])
        .with(0x2150, 0, &[0, 18, 0, 120, 0x00, 0x03])
        .with(0x2150, 1, &[0, 0])
        .with(0x19B0, 1, &[0x03, 60])
        .with(0x19C0, 0, &[1])
        .with(0x19C0, 1, &[0, 1, 0x10, 0x00, 0x20, 0x00, 0x08, 0x00])
        .with(0x19C0, 2, &[0x10, 0x00])
        .with(0x1814, 0, &[3, 0]);
        mouse.controls = vec![
            SimulatedControl::new(0x0050, 0x0038, 0x01, 1, 0, 0x04),
            SimulatedControl::new(0x0051, 0x0039, 0x01, 1, 0, 0x04),
            SimulatedControl::new(0x0052, 0x003A, 0x31, 2, 0x03, 0x05),
            SimulatedControl::new(0x0053, 0x003C, 0x31, 2, 0x03, 0x05),
            SimulatedControl::new(0x0056, 0x003E, 0x31, 2, 0x03, 0x05),
            SimulatedControl::new(0x00C3, 0x009C, 0x31, 3, 0x07, 0x05),
            SimulatedControl::new(0x00D7, 0x00B4, 0xA0, 0, 0, 0x03),
        ];
        mouse
    }

    /// An MX Keys S: F keys, backlight, keys turned off, systems, three computers.
    pub fn mx_keys() -> Self {
        Self::new(
            "MX Keys S",
            0,
            &[
                (0x40A3, 0),
                (0x1815, 0),
                (0x1982, 3),
                (0x4521, 0),
                (0x4531, 0),
                (0x1814, 0),
            ],
        )
        .with(0x1815, 0, &[0, 0, 3, 1])
        .with(0x40A3, 0, &[1, 0, 1, 1])
        // On, automatic; auto, temporary and manual supported; 6, 1 and 60 steps of 5 seconds.
        .with(0x1982, 0, &[1, 0x0F, 0x3D, 0, 0, 4, 6, 0, 1, 0, 60, 0])
        .with(0x1982, 2, &[8])
        .with(0x4521, 0, &[0x1F])
        .with(0x4521, 1, &[0x00])
        .with(0x4531, 0, &[0x02, 0, 2, 0, 0, 0, 0])
        .with(0x4531, 1, &[0, 0, 0x01, 0x00, 1, 0, 0x20, 0x00])
        .with(0x1814, 0, &[3, 1])
    }

    /// A G733: sidetone, a five-band equalizer, automatic stop, two lighting zones.
    pub fn g733() -> Self {
        Self::new(
            "G733 Gaming Headset",
            8,
            &[(0x8070, 0), (0x1F20, 3), (0x8300, 0), (0x8310, 0)],
        )
        .with(0x8300, 0, &[30])
        .with(0x8310, 0, &[5, 12, 0, 0, 0])
        .with(0x8310, 1, &[0, 0, 80, 0, 240, 0x02, 0xEE, 0x08, 0xCA, 0x1F, 0x40])
        .with(0x8310, 2, &[0, 0, 0, 0, 0])
        .with(0x1F20, 0, &[0x0F, 0xA0, 1])
        .with(0x1F20, 1, &[15])
        .with(0x8070, 0, &[2, 0, 0, 0, 0])
    }

    /// A G915, ISO: five G keys, M1 to M3, MR, the keys and a logo lit one by one.
    pub fn g915() -> Self {
        let mut pages = [[0u8; 16]; 3];
        let keys = (1u8..=45).chain(47..=98).chain(104..=111).chain(153..=158);
        for key in keys.chain(180..=184).chain([210]) {
            let (page, bit) = (usize::from(key) / 112, usize::from(key) % 112);
            pages[page][2 + bit / 8] |= 1 << (bit % 8);
        }
        Self::new(
            "G915 WIRELESS RGB MECHANICAL GAMING KEYBOARD",
            0,
            &[
                (0x8010, 0),
                (0x8020, 0),
                (0x8030, 0),
                (0x4540, 0),
                (0x8071, 0),
                (0x8081, 0),
            ],
        )
        .with(0x8010, 0, &[5])
        .with(0x8020, 0, &[3])
        .with(0x4540, 0, &[4])
        .with(0x8081, 0, pages.as_flattened())
    }

    /// A K400 Plus: a touchpad.
    pub fn k400_plus() -> Self {
        Self::new("Wireless Touch Keyboard K400 Plus", 0, &[(0x6501, 0)])
            // A gesture that is always on, two that change, one kept in memory, the ways to scroll,
            // two parameters.
            .with(
                0x6501,
                0,
                &[
                    0xA0, 1, 0x81, 2, 0x04, 0, 0xB1, 34, 0x85, 43, 0xA5, 42, 0x22, 9, 0x85, 45, //
                    0x22, 4, 0x40, 1, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                ],
            )
            .with(0x6501, 1, &[0b0001_0101])
            .with(0x6501, 7, &[0x01, 0x00])
    }

    /// A G515 RAPID TKL: keys that say how far they are pressed.
    pub fn g515_rapid() -> Self {
        Self::new("G515 RAPID TKL", 0, &[(0x1B08, 0)])
            .with(0x1B08, 1, &[1])
            .with(0x1B08, 4, &[0])
    }

    /// A G810: the older effects, the keys, the media keys, a logo and indicators lit one by one,
    /// among more lights than it has.
    pub fn g810() -> Self {
        Self::new(
            "G810 RGB MECHANICAL GAMING KEYBOARD",
            0,
            &[(0x4540, 0), (0x8070, 0), (0x8080, 0)],
        )
        .with(0x4540, 0, &[4])
        .with(0x8070, 0, &[1, 0, 0, 0, 0])
        .with(0x8080, 0, &[0x00, 0x53, 0, 0, 4, 0, 128])
    }

    /// The lights of a G810 (0x8080), by family.
    fn older_keys(family: u8) -> Vec<u8> {
        match family {
            0x01 => (0x04..=0x65).chain(0xE0..=0xE7).collect(),
            0x02 => vec![0xB5, 0xB6, 0xB7, 0xCD, 0xE2, 0xE9],
            0x10 => vec![1],
            0x40 => vec![1, 2, 3, 4, 5],
            _ => Vec::new(),
        }
    }

    /// Fourteen colours for the keys of an older keyboard.
    fn take_older_colours(&mut self, params: &[u8]) -> Result<Vec<u8>, u8> {
        let known = Self::older_keys(params[1]);
        let count = usize::from(params[3]);
        for entry in params[4..].chunks_exact(4).take(count) {
            if !known.contains(&entry[0]) {
                return Err(INVALID_ARGUMENT);
            }
            // A logo is told from the key of the same number.
            let key = if params[1] == 0x01 { entry[0] } else { 0 };
            self.painted.insert(key, [entry[1], entry[2], entry[3]]);
        }
        Ok(params[..4].to_vec())
    }

    /// The bytes a feature answers with.
    pub fn answer_of(&self, feature: u16, function: u8) -> &[u8] {
        self.state
            .get(&(feature, function))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn put(&mut self, feature: u16, function: u8, at: usize, bytes: &[u8]) {
        if let Some(state) = self.state.get_mut(&(feature, function)) {
            state[at..at + bytes.len()].copy_from_slice(bytes);
        }
    }

    /// Tells the program that `held` controls are down, as a diverted control does.
    pub fn press(&mut self, held: &[u16]) {
        let params: Vec<u8> = held.iter().flat_map(|control| control.to_be_bytes()).collect();
        self.notify(0x1B04, 0, &params);
    }

    /// Tells the program that the mouse moved while a control is held.
    pub fn slide(&mut self, x: i16, y: i16) {
        let mut params = x.to_be_bytes().to_vec();
        params.extend_from_slice(&y.to_be_bytes());
        self.notify(0x1B04, 1, &params);
    }

    /// Sends a notification of one of its features.
    pub fn notify(&mut self, feature: u16, function: u8, params: &[u8]) {
        let index = self
            .features
            .iter()
            .position(|&(id, _)| id == feature)
            .expect("a feature of the simulated device");
        let mut report = vec![REPORT_LONG, 0xFF, u8::try_from(index).unwrap_or(0), function << 4];
        report.extend_from_slice(params);
        report.resize(REPORT_LONG_LEN, 0);
        self.inbox.push_back(report);
    }

    fn answer(&mut self, feature: u16, function: u8, params: &[u8; 16]) -> Result<Vec<u8>, u8> {
        let changes = matches!(
            (feature, function),
            (0x2201 | 0x40A3 | 0x4531, 3)
                | (0x2111 | 0x2121 | 0x2150 | 0x19B0 | 0x4521 | 0x1F20, 2)
                | (0x40A3 | 0x1982 | 0x1814 | 0x8300, 1)
                | (0x19C0 | 0x1B04 | 0x8310 | 0x8070, 3)
                | (0x8010, 2)
                | (0x8020, 1)
                | (0x8071, 1 | 5 | 8)
                | (0x8081, 6 | 7)
                | (0x8080, 5)
                | (0x6501, 2 | 8)
                | (0x1B08, 2 | 5)
        );
        if changes {
            self.writes.push((feature, function, params.to_vec()));
        }
        match (feature, function) {
            (0x0000, 0) => {
                let wanted = u16::from_be_bytes([params[0], params[1]]);
                let found = self.features.iter().position(|&(id, _)| id == wanted);
                let version = found.map_or(0, |index| self.features[index].1);
                Ok(vec![u8::try_from(found.unwrap_or(0)).unwrap_or(0), 0, version])
            }
            (0x0000, 1) => Ok(vec![4, 5, params[2]]),
            (0x0003, 0) => {
                let mut reply = vec![0];
                reply.extend_from_slice(&self.unit_id);
                Ok(reply)
            }
            (0x0005, 0) => Ok(vec![u8::try_from(self.name.len()).unwrap_or(0)]),
            (0x0005, 1) => Ok(self.name.as_bytes()[usize::from(params[0])..]
                .iter()
                .copied()
                .take(16)
                .collect()),
            (0x0005, 2) => Ok(vec![self.kind]),
            (0x2201, 0) => Ok(vec![1]),
            (0x2201, 3) => {
                self.put(0x2201, 2, 1, &params[1..3]);
                Ok(params[..3].to_vec())
            }
            (0x2111, 2) => {
                // 0 leaves a value as it is.
                for (at, &value) in params[..3].iter().enumerate() {
                    if value != 0 {
                        self.put(0x2111, 1, at, &[value]);
                    }
                }
                Ok(params[..3].to_vec())
            }
            (0x2121, 2) => {
                self.put(0x2121, 1, 0, &params[..1]);
                Ok(Vec::new())
            }
            (0x2150, 2) => {
                self.put(0x2150, 1, 0, &params[..2]);
                Ok(Vec::new())
            }
            (0x19B0, 2) => {
                self.put(0x19B0, 1, 0, &params[..2]);
                Ok(Vec::new())
            }
            (0x19C0, 3) => {
                self.put(0x19C0, 2, 0, &params[1..3]);
                Ok(Vec::new())
            }
            (0x1B04, 0) => Ok(vec![u8::try_from(self.controls.len()).unwrap_or(0)]),
            (0x1B04, 1) => self
                .controls
                .get(usize::from(params[0]))
                .map(|control| control.info.to_vec())
                .ok_or(INVALID_ARGUMENT),
            (0x1B04, 2 | 3) => {
                let control = self
                    .controls
                    .iter_mut()
                    .find(|control| control.info[..2] == params[..2])
                    .ok_or(INVALID_ARGUMENT)?;
                if function == 3 {
                    for bit in [0x01, 0x10] {
                        if params[2] & (bit << 1) != 0 {
                            control.flags = (control.flags & !bit) | (params[2] & bit);
                        }
                    }
                    let target = u16::from_be_bytes([params[3], params[4]]);
                    if target != 0 {
                        control.mapped_to = target;
                    }
                }
                let [high, low] = control.mapped_to.to_be_bytes();
                Ok(vec![params[0], params[1], control.flags, high, low])
            }
            (0x1814, 1) => {
                // It leaves this computer without a word.
                self.gone = true;
                Err(0)
            }
            (0x40A3, 0) => Ok(self.answer_of(0x40A3, 0).to_vec()),
            (0x40A3, 1) => {
                self.put(0x40A3, 0, 1, &params[1..2]);
                Ok(Vec::new())
            }
            (0x1982, 1) => {
                self.put(0x1982, 0, 0, &params[..2]);
                if params[1] >> 3 == 3 {
                    self.put(0x1982, 0, 5, &params[3..4]);
                }
                self.put(0x1982, 0, 6, &params[4..10]);
                Ok(Vec::new())
            }
            (0x4521, 2) => {
                self.put(0x4521, 1, 0, &params[..1]);
                Ok(Vec::new())
            }
            // The second system it knows: a Mac.
            (0x4531, 1) if params[0] == 1 => Ok(vec![1, 0, 0x20, 0x00]),
            (0x4531, 3) => {
                self.put(0x4531, 0, 6, &params[1..2]);
                Ok(Vec::new())
            }
            (0x8300, 1) => {
                self.put(0x8300, 0, 0, &params[..1]);
                Ok(Vec::new())
            }
            (0x8310, 3) => {
                self.put(0x8310, 2, 0, &params[1..6]);
                Ok(Vec::new())
            }
            (0x1F20, 2) => {
                self.put(0x1F20, 1, 0, &params[..1]);
                Ok(Vec::new())
            }
            // Two zones: the logo and the front, off, fixed, breathing and cycle each.
            (0x8070, 1) => Ok(vec![params[0], 0, 2 - params[0], 4, 3]),
            (0x8070, 2) => {
                let id = [0x00, 0x01, 0x0A, 0x03][usize::from(params[1] & 3)];
                Ok(vec![params[0], params[1], 0, id])
            }
            (0x8070, 3) => Ok(Vec::new()),
            (0x8010, 2) | (0x8020, 1) | (0x8071, 1 | 5 | 8) => Ok(Vec::new()),
            // The keys and the logo; the logo has no wave.
            (0x8071, 0) => Ok(match params[..2] {
                [0xFF, 0xFF] => vec![0xFF, 0xFF, 2],
                [zone, 0xFF] => vec![zone, 0xFF, 0, 1 + zone, 6 - 2 * zone],
                [zone, effect] => {
                    let id = [0x00, 0x01, 0x03, 0x0A, 0x04, 0x0B][usize::from(effect % 6)];
                    vec![zone, effect, 0, id]
                }
                _ => Vec::new(),
            }),
            (0x8081, 0) => {
                let page = usize::from(params[2].min(2));
                Ok(self.answer_of(0x8081, 0)[16 * page..][..16].to_vec())
            }
            (0x8081, 6) => {
                for &key in params[3..].iter().filter(|&&key| key != 0) {
                    self.painted.insert(key, [params[0], params[1], params[2]]);
                }
                Ok(Vec::new())
            }
            (0x6501, 0) => {
                let first = 2 * usize::from(params[1]);
                Ok(self.answer_of(0x6501, 0)[first..][..16].to_vec())
            }
            (0x6501, 2) => {
                let bits = self.answer_of(0x6501, 1)[0];
                self.put(0x6501, 1, 0, &[(bits & !params[2]) | params[3]]);
                Ok(Vec::new())
            }
            (0x6501, 8) if params[0] == 1 => {
                self.put(0x6501, 7, 0, &params[1..3]);
                Ok(Vec::new())
            }
            (0x1B08, 2 | 5) => {
                self.put(0x1B08, function - 1, 0, &params[..1]);
                Ok(Vec::new())
            }
            (0x8080, 1) => {
                let count = u8::try_from(Self::older_keys(params[1]).len()).unwrap_or(0);
                Ok(vec![0, count, 0, 0, 0])
            }
            (0x8080, 2) => {
                let mut reply = params[..4].to_vec();
                for &key in Self::older_keys(params[1]).iter().skip(params[3].into()).take(14) {
                    reply.extend([key, 0, 0, 0]);
                }
                Ok(reply)
            }
            (0x8081, 7) | (0x8080, 5) => {
                self.shown = self.painted.clone();
                Ok(Vec::new())
            }
            _ => self.state.get(&(feature, function)).cloned().ok_or(INVALID_FUNCTION),
        }
    }
}

impl Transport for SimulatedLogitech {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == REPORT_LONG || (report_id == REPORT_VERY_LONG && self.features.iter().any(|&(id, _)| id == 0x8080))
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let much = report[0] == REPORT_VERY_LONG;
        let len = if much { REPORT_VERY_LONG_LEN } else { REPORT_LONG_LEN };
        assert_eq!(report.len(), len, "the length of the report");
        if self.gone {
            return Ok(());
        }
        let (device, index, function_and_sw_id) = (report[1], report[2], report[3]);
        let mut params = [0; 16];
        params.copy_from_slice(&report[4..REPORT_LONG_LEN]);
        let answer = match self.features.get(usize::from(index)).copied() {
            Some((0x8080, _)) if much && function_and_sw_id >> 4 == 3 => self.take_older_colours(&report[4..]),
            Some((feature, _)) => self.answer(feature, function_and_sw_id >> 4, &params),
            None => Err(INVALID_FEATURE_INDEX),
        };
        let mut reply = match answer {
            Ok(bytes) => {
                let id = if bytes.len() > 16 {
                    REPORT_VERY_LONG
                } else {
                    REPORT_LONG
                };
                let mut reply = vec![id, device, index, function_and_sw_id];
                reply.extend_from_slice(&bytes);
                reply
            }
            Err(0) => return Ok(()),
            Err(code) => vec![REPORT_LONG, device, ERROR_INDEX, index, function_and_sw_id, code],
        };
        let len = if reply[0] == REPORT_VERY_LONG {
            REPORT_VERY_LONG_LEN
        } else {
            REPORT_LONG_LEN
        };
        reply.resize(len, 0);
        self.inbox.push_back(reply);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.inbox.pop_front())
    }
}
