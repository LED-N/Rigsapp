//! A Wooting and a Keychron keyboard, for tests: what they keep, and what they answer.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::transport::{Transport, TransportError};

/// What stays after the connection is closed: the keyboard itself.
#[derive(Debug, Clone, Default)]
pub struct WootingState {
    pub profile: u8,
    pub firmware: [u8; 3],
    pub layout: u8,
    /// By slot (0 for the global one) and by request.
    pub blocks: HashMap<(u8, u8), Vec<u8>>,
    pub requests: Vec<u8>,
    pub written: Vec<u8>,
    pub asleep: bool,
    /// It takes what is written, and forgets it.
    pub forgets: bool,
    /// A new light and its colours, by profile and request: told only once kept, as on a real
    /// one.
    pub waiting_lights: Vec<((u8, u8), Vec<u8>)>,
    /// The colours of a program: six rows of 21, two bytes each; none: its own lights.
    pub live: Option<Vec<u8>>,
    /// Each block written, with its flags.
    pub blocks_written: Vec<(u8, u8)>,
}

#[derive(Debug, Clone)]
pub struct SimulatedWooting {
    state: Arc<Mutex<WootingState>>,
    answers: VecDeque<Vec<u8>>,
}

const GLOBAL: u8 = 0x33;
const ADVANCED: u8 = 0x34;

impl SimulatedWooting {
    /// Four profiles, 1.5 mm, no Rapid Trigger, white keys.
    pub fn new() -> Self {
        let mut blocks = HashMap::new();
        let mut page = Vec::new();
        for _ in 0..3 {
            page.extend([0x0A, 65, 0x0A, 63]);
            page.extend([0xFF, 0xFF, 0x03].repeat(21));
        }
        for slot in 0..4 {
            // The example of the documentation, with another depth.
            blocks.insert(
                (slot, 0x27),
                vec![
                    0x0A, 0x14, 0x08, 0x80, 0xB0, 0x01, 0x10, 0x01, 0x18, 0x00, 0x20, 0x9A, 0x83, 0x01, 0x28, 0x00,
                    0x30, 0x02, 0x38, 0x00, 0x48, 0x00,
                ],
            );
            blocks.insert((slot, 0x31), Vec::new());
            blocks.insert((slot, 0x3D), Vec::new());
            blocks.insert((slot, ADVANCED), Vec::new());
            blocks.insert(
                (slot, 0x32),
                vec![
                    0x0A, 0x03, 0x08, 0xFF, 0x01, 0x22, 0x08, 0x0A, 0x06, 0x4A, 0x04, 0x08, 0x7F, 0x10, 0x00,
                ],
            );
            blocks.insert((slot, 0x23), page.clone());
            blocks.insert((slot, 0x24), page.clone());
            blocks.insert((slot, 0x37), vec![0x0A, 1, b'A' + slot]);
        }
        blocks.insert((0, GLOBAL), vec![0x0A, 6, 0x08, 5, 0x10, 10, 0x18, 1, 0x10, 0, 0x18, 1]);
        Self {
            state: Arc::new(Mutex::new(WootingState {
                firmware: [2, 13, 0],
                blocks,
                ..WootingState::default()
            })),
            answers: VecDeque::new(),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, WootingState> {
        self.state.lock().unwrap()
    }
}

impl SimulatedWooting {
    pub fn older() -> Self {
        let fake = Self::new();
        {
            let mut state = fake.state();
            state.firmware = [2, 12, 5];
            state.layout = 1;
            for (request, block) in [
                (0x27, "0A 10 08 60 10 01 18 00 20 0A 28 01 30 02 38 01 48 01"),
                (
                    0x31,
                    "12 3B 0A 39 A0 0E A1 1A A2 1A A3 1A A4 1A A5 1A A6 1A A7 1A AA 80 01 AD 0E C0 0E C1 0E C2 0E C3 0E \
                     C4 0E C5 1A E1 1A E2 1A E3 1A E4 9A 01 E5 9A 01 ED 0E 82 81 01 84 81 01 85 67 A6 0F",
                ),
                (
                    0x3D,
                    "0A 08 0A 02 22 23 12 02 08 4D 0A 09 0A 02 63 64 12 03 08 80 01 0A 0B 0A 01 21 12 06 08 4D 10 23 18 \
                     01 0A 0B 0A 01 24 12 06 08 19 10 23 18 01 0A 0F 0A 0B 20 25 2D 40 41 42 43 44 6D 80 01 18 01 0A 0C \
                     0A 08 82 01 84 01 85 01 A6 01 18 01",
                ),
                (0x32, "0A 13 08 B3 01 10 FF FF 03 18 FF FF 03 20 FF FF 03 28 FF FF 03"),
            ] {
                let block = block
                    .split_whitespace()
                    .map(|byte| u8::from_str_radix(byte, 16).unwrap());
                state.blocks.insert((0, request), block.collect());
            }
        }
        fake
    }

    /// The same one once updated to 2.14.2, before anything was changed: its depths are still
    /// counted the old way.
    pub fn updated() -> Self {
        let fake = Self::older();
        fake.state().firmware = [2, 14, 2];
        fake
    }
}

impl Default for SimulatedWooting {
    fn default() -> Self {
        Self::new()
    }
}

/// The advanced keys of a block, one by one: each starts with 0x0A and its length.
fn items(mut bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut items = Vec::new();
    while let [0x0A, len, ..] = bytes {
        let len = usize::from(*len) + 2;
        items.push(bytes[..len].to_vec());
        bytes = &bytes[len..];
    }
    items
}

impl Transport for SimulatedWooting {
    fn can_write(&self, report_id: u8) -> bool {
        (1..=6).contains(&report_id)
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!(report[1..3], [0xD1, 0xDA]);
        let sizes = [32, 62, 254, 510, 1022, 2046];
        assert_eq!(report.len(), sizes[usize::from(report[0]) - 1] + 1);
        let mut state = self.state.lock().unwrap();
        if report[3] == 0x0B {
            assert_eq!(report[0], 5);
            assert!(report[4 + 252..].iter().all(|byte| *byte == 0));
            state.live = Some(report[4..4 + 252].to_vec());
            return Ok(());
        }
        let (command, slot) = (report[3], report[4] >> 1);
        state.written.push(command);
        state.blocks_written.push((command, report[4]));
        if state.asleep || state.forgets {
            return Ok(());
        }
        let len = usize::from(u16::from_le_bytes([report[5], report[6]]));
        let body = report[7..7 + len].to_vec();
        let request = match command {
            0x0E => 0x23,
            0x0F => 0x24,
            0x11 => 0x27,
            0x15 => 0x31,
            0x16 => 0x32,
            0x17 => GLOBAL,
            0x18 => ADVANCED,
            0x1D => 0x3D,
            other => panic!("block {other:02X}"),
        };
        if matches!(request, 0x32 | 0x23 | 0x24) {
            state.waiting_lights.push(((slot, request), body));
        } else if request == ADVANCED {
            // It ends with where it starts, and how many there are.
            let start = body[body.len() - 3];
            let known = state.blocks.entry((slot, request)).or_default();
            if start == 0 {
                known.clear();
            }
            known.extend(&body[..body.len() - 4]);
        } else {
            state.blocks.insert((slot, request), body);
        }
        Ok(())
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let [1, 0xD1, 0xDA, request, slot, 0, start, 0] = *report else {
            panic!("{report:02X?}");
        };
        let mut state = self.state.lock().unwrap();
        state.requests.push(request);
        if state.asleep {
            return Ok(());
        }
        let mut answer = vec![2, 0xD1, 0xDA, request, 0x88, 0, 0, 0, 0, 0, 0];
        let blob = |answer: &mut Vec<u8>, bytes: &[u8]| {
            answer.truncate(5);
            answer.extend(u16::try_from(bytes.len()).unwrap().to_le_bytes());
            answer.extend(bytes);
        };
        match request {
            0x01 => {
                let firmware = state.firmware;
                answer.truncate(7);
                answer.extend(firmware);
            }
            0x0B => answer[7] = state.profile,
            0x13 => answer[10] = state.layout,
            0x17 => state.profile = slot,
            0x08 => {
                let waiting = std::mem::take(&mut state.waiting_lights);
                state.blocks.extend(waiting);
            }
            0x20 => state.live = None,
            0x21 | 0x26 | 0x35 => {}
            ADVANCED => match state.blocks.get(&(slot, ADVANCED)) {
                Some(all) => {
                    let all = items(all);
                    let mut part: Vec<u8> = all
                        .iter()
                        .skip(usize::from(start))
                        .take(10)
                        .flatten()
                        .copied()
                        .collect();
                    part.extend([0x18, u8::try_from(all.len()).unwrap()]);
                    blob(&mut answer, &part);
                }
                None => answer[4] = 0x66,
            },
            _ => match state.blocks.get(&(slot, request)) {
                Some(bytes) => blob(&mut answer, bytes),
                None => answer[4] = 0x66,
            },
        }
        answer.resize(answer.len().max(33), 0);
        // It also says things by itself.
        self.answers.push_back(vec![1; 9]);
        self.answers.push_back(answer);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.answers.pop_front())
    }
}

#[derive(Debug, Clone)]
pub struct KeychronState {
    pub product_id: u16,
    pub columns: usize,
    pub layers: Vec<Vec<u16>>,
    pub knob: Option<[[u16; 2]; 4]>,
    pub lights: [[u8; 2]; 4],
    pub profile: u8,
    /// The depths of each profile; none: ordinary switches.
    pub depths: Vec<Vec<u8>>,
    pub requests: Vec<Vec<u8>>,
    pub asleep: bool,
    /// The colour of each LED, as hue, saturation and brightness, and how they move; none: it does not
    /// know these requests. An LED for each place of the matrix.
    pub key_colours: Vec<[u8; 3]>,
    pub colours_way: u8,
    /// Its own number for the brightest, when it is not 255.
    pub brightest: Option<u16>,
}

#[derive(Debug, Clone)]
pub struct SimulatedKeychron {
    state: Arc<Mutex<KeychronState>>,
    answers: VecDeque<Vec<u8>>,
}

/// Six rows of sixteen, as on a 75 % keyboard; 0: nothing there.
#[rustfmt::skip]
const WINDOWS: [[u16; 16]; 6] = [
    [0x29, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x4C, 0x4A],
    [0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0, 0x4B],
    [0x2B, 0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0, 0x4E],
    [0x39, 0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0, 0x28, 0, 0x4D],
    [0xE1, 0, 0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0, 0xE5, 0x52, 0],
    [0xE0, 0xE3, 0xE2, 0, 0, 0, 0x2C, 0, 0, 0, 0xE6, 0x5223, 0xE4, 0x50, 0x51, 0x4F],
];

impl SimulatedKeychron {
    /// A K2 HE, with Rapid Trigger on no key and three profiles.
    pub fn hall_effect() -> Self {
        let keyboard = Self::new(0x0E20);
        // 2.0 mm for all: the general setting, then keys that follow it.
        let mut depths = vec![1 | 20 << 2, 0, 0, 0];
        depths.resize(4 * 97 + 40, 0);
        keyboard.state().depths = vec![depths; 3];
        keyboard
    }

    /// A keyboard with ordinary switches and a knob.
    pub fn with_knob(product_id: u16) -> Self {
        let keyboard = Self::new(product_id);
        keyboard.state().knob = Some([[0xAA, 0xA9]; 4]);
        keyboard
    }

    fn new(product_id: u16) -> Self {
        let windows: Vec<u16> = WINDOWS.concat();
        let mut mac = windows.clone();
        // Bright, dim… on the first row; Option and Command, which are Keychron's own.
        for key in &mut mac[1..13] {
            *key += 0xC0 - 0x3A;
        }
        [mac[81], mac[82], mac[90], mac[91]] = [0x7E00, 0x7E02, 0x7E03, 0x5221];
        let mut mac_fn = vec![1; 96];
        mac_fn[1..13].copy_from_slice(&windows[1..13]);
        let mut with_fn = vec![1; 96];
        with_fn[17] = 0x7E0B;
        Self {
            state: Arc::new(Mutex::new(KeychronState {
                product_id,
                columns: 16,
                layers: vec![mac, mac_fn, windows, with_fn],
                knob: None,
                lights: [[255, 0], [10, 0], [127, 0], [0, 255]],
                profile: 0,
                depths: Vec::new(),
                requests: Vec::new(),
                asleep: false,
                key_colours: Vec::new(),
                colours_way: 2,
                brightest: None,
            })),
            answers: VecDeque::new(),
        }
    }

    /// The same with a colour for each key; its last effect is the 25th.
    pub fn with_key_colours(product_id: u16) -> Self {
        let keyboard = Self::new(product_id);
        keyboard.state().key_colours = vec![[7, 8, 9]; 96];
        keyboard
    }

    /// Another maker's: the layers of Windows first, and a brightness on a scale of its own.
    pub fn via() -> Self {
        let keyboard = Self::new(0x0005);
        {
            let mut state = keyboard.state();
            state.layers.rotate_left(2);
            state.brightest = Some(200);
        }
        keyboard
    }

    pub fn state(&self) -> MutexGuard<'_, KeychronState> {
        self.state.lock().unwrap()
    }
}

impl KeychronState {
    fn answer(&mut self, request: &[u8]) -> Vec<u8> {
        let mut answer = request.to_vec();
        let key = |state: &Self| {
            let (row, column) = (usize::from(request[2]), usize::from(request[3]));
            (column < state.columns).then_some(row * state.columns + column)
        };
        match request {
            [0x01, ..] => {
                let [high, low] = self.product_id.to_be_bytes();
                answer[1..7].copy_from_slice(&[0, 12, 0x34, 0x34, high, low]);
            }
            [0x04, layer, ..] => {
                let place = key(self);
                let code = place.and_then(|place| self.layers[usize::from(*layer)].get(place).copied());
                answer[4..6].copy_from_slice(&code.unwrap_or(0).to_be_bytes());
            }
            [0x05, layer, _, _, high, low, ..] => {
                let place = key(self).unwrap();
                self.layers[usize::from(*layer)][place] = u16::from_be_bytes([*high, *low]);
            }
            [0x07, 3, value, first, second, ..] => {
                let first = match self.brightest {
                    Some(most) if *value == 1 => u8::try_from(u16::from(*first) * most / 255 * 255 / most).unwrap(),
                    _ if *value == 2 && !self.key_colours.is_empty() => (*first).min(25),
                    _ => *first,
                };
                self.lights[usize::from(*value) - 1] = [first, if *value == 4 { *second } else { 0 }];
            }
            [0x08, 3, value, ..] => answer[3..5].copy_from_slice(&self.lights[usize::from(*value) - 1]),
            [0x09, 3, ..] => {}
            [0x11, ..] => answer[1] = 4,
            [0x12, high, low, len, ..] => {
                let memory: Vec<u8> = self.layers.concat().into_iter().flat_map(u16::to_be_bytes).collect();
                let at = usize::from(u16::from_be_bytes([*high, *low]));
                for (place, byte) in answer[4..4 + usize::from(*len)].iter_mut().enumerate() {
                    *byte = memory.get(at + place).copied().unwrap_or(0);
                }
            }
            [0x14, layer, 0, way, ..] if self.knob.is_some() => {
                let code = self.knob.unwrap()[usize::from(*layer)][usize::from(*way)];
                answer[4..6].copy_from_slice(&code.to_be_bytes());
            }
            [0x15, layer, 0, way, high, low, ..] if self.knob.is_some() => {
                self.knob.as_mut().unwrap()[usize::from(*layer)][usize::from(*way)] = u16::from_be_bytes([*high, *low]);
            }
            [0xA1, ..] => answer[1..7].copy_from_slice(b"v1.0.1"),
            [0xA8, request, ..] if !self.key_colours.is_empty() => self.colours(*request, &mut answer),
            [0xA9, request, ..] if !self.depths.is_empty() => self.hall(*request, &mut answer),
            _ => answer[0] = 0xFF,
        }
        answer
    }

    fn colours(&mut self, request: u8, answer: &mut [u8]) {
        let (first, count) = (usize::from(answer[2]), usize::from(answer[3]));
        match request {
            0x01 => answer[3] = 1,
            0x06 => {
                let row = answer[2];
                (0..16).for_each(|column| answer[3 + usize::from(column)] = 16 * row + column);
            }
            0x07 => answer[3] = self.colours_way,
            0x08 => self.colours_way = answer[2],
            0x09 => {
                let some = self.key_colours[first..first + count].as_flattened();
                answer[3..3 + some.len()].copy_from_slice(some);
            }
            0x0A => {
                assert!(count <= 9);
                let given = answer[4..4 + 3 * count].chunks(3);
                for (led, colour) in self.key_colours[first..first + count].iter_mut().zip(given) {
                    led.copy_from_slice(colour);
                }
            }
            other => panic!("colours {other:02X}"),
        }
        answer[2] = 0;
    }

    fn hall(&mut self, request: u8, answer: &mut [u8]) {
        match request {
            0x01 => answer[2] = 3,
            0x10 => {
                let [low, high] = u16::try_from(self.depths[0].len()).unwrap().to_le_bytes();
                answer[2..6].copy_from_slice(&[self.profile, 3, low, high]);
            }
            0x11 => {
                self.profile = answer[2];
                answer[2] = 0;
            }
            0x12 => {
                let at = usize::from(u16::from_le_bytes([answer[3], answer[4]]));
                let len = usize::from(answer[5]);
                let bytes = &self.depths[usize::from(answer[2])][at..at + len];
                answer[6..6 + len].copy_from_slice(bytes);
            }
            0x14 => {
                let slot = [3, 4, 5, 6].map(|at| u32::from(answer[at]));
                let whole = slot[0] | slot[1] << 2 | slot[2] << 8 | slot[3] << 14;
                assert_eq!(answer[7], 0, "every key at once");
                for place in 0..96 {
                    let (row, column) = (place / 16, place % 16);
                    if answer[8 + 3 * row + column / 8] & (1 << (column % 8)) != 0 {
                        let at = 4 * (place + 1);
                        self.depths[usize::from(answer[2])][at..at + 4].copy_from_slice(&whole.to_le_bytes());
                    }
                }
                answer[2] = 0;
            }
            0x1F => answer[2] = 0,
            _ => answer[0] = 0xFF,
        }
    }
}

impl Transport for SimulatedKeychron {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!((report.len(), report[0]), (33, 0));
        let mut state = self.state.lock().unwrap();
        state.requests.push(report[1..].to_vec());
        if !state.asleep {
            let answer = state.answer(&report[1..]);
            self.answers.push_back(answer);
        }
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.answers.pop_front())
    }
}
