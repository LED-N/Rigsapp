//! Simulated Razer devices, as the documentation describes them; nothing here was read from a
//! real one.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::razer::headset::{CHECKSUM, DONGLE, HEADSET, PARAMS, REPORT_ID, WRITE, checksum};
use crate::razer::keys::Layout;
use crate::razer::models::{Model, Rates};
use crate::razer::{ARGS_LEN, READ, REPORT_LEN, STATUS_BUSY, STATUS_OK, STATUS_SILENT, STATUS_UNSUPPORTED};
use crate::transport::{Transport, TransportError};

/// A mouse, a keyboard or a keypad.
#[derive(Debug, Clone)]
pub struct SimulatedRazer {
    transaction: u8,
    /// `(class, command without its bit 7, what the request starts with)` → the arguments.
    pub state: HashMap<(u8, u8, Vec<u8>), Vec<u8>>,
    /// Every request that changes something: (class, command, its size's arguments).
    pub writes: Vec<(u8, u8, Vec<u8>)>,
    /// Its receiver no longer hears it.
    pub asleep: bool,
    /// Says it is busy this many times before each answer.
    pub busy: u8,
    /// Takes everything, changes nothing.
    pub stubborn: bool,
    answer: Vec<u8>,
    busy_left: u8,
}

/// How many arguments name what is asked: the place, then the button, the zone…
fn key_len(class: u8, command: u8) -> usize {
    match (class, command) {
        (0x02, 0x0C | 0x0D) => 3,
        (0x0F, _) => 2,
        (0x0B, 0x13) => 4,
        (0x02..=0x04, _) | (0x0B, 0x10 | 0x11 | 0x14) => 1,
        _ => 0,
    }
}

impl SimulatedRazer {
    /// With everything Rigsapp knows this model may have.
    pub fn new(model: &Model) -> Self {
        let mut device = Self {
            transaction: model.transaction,
            state: HashMap::new(),
            writes: Vec::new(),
            asleep: false,
            busy: 0,
            stubborn: false,
            answer: vec![0; REPORT_LEN],
            busy_left: 0,
        };
        device.keep(0x00, 0x01, &[], &[1, 4]);
        device.keep(0x00, 0x02, &[], b"PM2345H01234567\0\0\0\0\0\0\0");
        match model.rates {
            Rates::Legacy => device.keep(0x00, 0x05, &[], &[1]),
            Rates::Extended(_) => device.keep(0x00, 0x40, &[], &[0, 8]),
        }
        for place in [0, 1] {
            device.keep_place(place, model);
        }
        if model.has_battery {
            device.keep(0x07, 0x00, &[], &[0, 204]);
            device.keep(0x07, 0x04, &[], &[0, 1]);
            device.keep(0x07, 0x03, &[], &[1, 44]);
            device.keep(0x07, 0x01, &[], &[38, 0]);
        }
        if model.lift_off {
            device.keep(0x0B, 0x05, &[], &[0, 4, 1, 1, 0]);
        }
        if let Some(layout) = model.layout {
            device.keep_keys(layout, model.travel > 0);
        }
        device
    }

    fn keep_place(&mut self, place: u8, model: &Model) {
        if model.max_dpi > 0 {
            if !model.dpi_by_steps {
                self.keep(0x04, 0x05, &[place], &[place, 0x06, 0x40, 0x06, 0x40, 0, 0]);
            }
            let steps = [
                place, 2, 3, 1, 0x03, 0x20, 0x03, 0x20, 0, 0, 2, 0x06, 0x40, 0x06, 0x40, 0, 0, 3, 0x0C, 0x80, 0x0C,
                0x80, 0, 0,
            ];
            self.keep(0x04, 0x06, &[place], &steps);
        }
        for &button in model.buttons {
            for layer in [0, 1] {
                self.keep(
                    0x02,
                    0x0C,
                    &[place, button, layer],
                    &[place, button, layer, 1, 1, button],
                );
            }
        }
        if model.buttons.contains(&0x34) {
            let wheel = if model.dpi_by_steps { 0x30 } else { 0x14 };
            let levels: &[u8] = if model.dpi_by_steps { &[0x22, 0x23] } else { &[] };
            for &command in [wheel, 0x16, 0x17].iter().chain(levels) {
                self.keep(0x02, command, &[place], &[place, 0]);
            }
        }
        if model.max_dpi >= 35000 {
            self.keep(0x0B, 0x14, &[place], &[place, 0, 0]);
            self.keep(0x0B, 0x10, &[place], &[place, 0]);
            self.keep(0x0B, 0x11, &[place], &[place, 1]);
            for (curve, first) in (0..4).flat_map(|curve| (0..250).step_by(8).map(move |first| (curve, first))) {
                let mut empty = vec![place, curve, 250, first, 8.min(250 - first)];
                empty.resize(0x25, 0);
                self.keep(0x0B, 0x13, &empty[..4], &empty);
            }
        }
        for &zone in model.leds.zones {
            self.keep(0x0F, 0x04, &[place, zone], &[place, zone, 255]);
            self.keep(0x0F, 0x02, &[place, zone], &[place, zone, 3]);
        }
    }

    fn keep_keys(&mut self, layout: Layout, analog: bool) {
        for (_, id) in layout.keys() {
            for place in [0, 1] {
                self.keep(0x02, 0x0D, &[place, id, 0], &[place, id, 0, 2, 2, 0, id]);
            }
            if analog {
                // 1.1 and 1.2 mm; rapid trigger off, 0.3 mm.
                self.keep(0x02, 0x19, &[id], &[id, 0x46, 0x62, 0x4C, 0xC8]);
                self.keep(0x02, 0x1A, &[id], &[id, 0, 0x13, 0x32, 0x13, 0x32]);
            }
        }
        if analog {
            self.keep(0x02, 0x21, &[0], &[0, 0, 0, 0]);
            self.keep(0x02, 0x20, &[0], &[0, 0]);
        }
    }

    fn keep(&mut self, class: u8, command: u8, key: &[u8], args: &[u8]) {
        self.state.insert((class, command, key.to_vec()), args.to_vec());
    }

    /// What it keeps for a command, in the working memory.
    pub fn now(&self, class: u8, command: u8, key: &[u8]) -> Option<&[u8]> {
        self.state.get(&(class, command, key.to_vec())).map(Vec::as_slice)
    }

    /// The keys of a list of analog keys, each `size` bytes long in the answer.
    fn read_list(&self, command: u8, args: &[u8]) -> Vec<u8> {
        let mut answer = args[..2].to_vec();
        for &id in args[2..].iter().take_while(|&&id| id != 0) {
            // What its permanent profile has.
            if args[1] != 0 {
                let kept = if command == 0x19 {
                    vec![id, 0x46, 0x62, 0x4C, 0xC8]
                } else {
                    vec![id, 0, 0, 0, 0, 0]
                };
                answer.extend(kept);
                continue;
            }
            answer.extend_from_slice(self.now(0x02, command, &[id]).unwrap_or(&[]));
        }
        answer
    }

    fn write_list(&mut self, command: u8, args: &[u8]) -> Option<()> {
        let size = if command == 0x19 { 5 } else { 6 };
        for entry in args[2..].chunks(size) {
            let kept = self.state.get_mut(&(0x02, command, vec![*entry.first()?]))?;
            let mut new = entry.to_vec();
            if command == 0x1A && new[2..] == [0; 4] {
                new[2..].copy_from_slice(&kept[2..]);
            }
            *kept = new;
        }
        Some(())
    }

    fn change(&mut self, class: u8, command: u8, args: &[u8]) -> Option<()> {
        match (class, command) {
            (0x02, 0x19 | 0x1A) => return self.write_list(command, args),
            // Rows only pass through.
            (0x0F, 0x03) => return Some(()),
            (0x0F, 0x02) if args[2] == 8 => return Some(()),
            // How high it is lifted: one of three, or each height.
            (0x0B, 0x0B) => {
                let kept = self.state.get_mut(&(0x0B, 0x05, Vec::new()))?;
                if args[2] == 1 {
                    kept[2] = args[3];
                }
                return Some(());
            }
            (0x0B, 0x05) => {
                let kept = self.state.get_mut(&(0x0B, 0x05, Vec::new()))?;
                kept[3..5].copy_from_slice(&args[2..4]);
                return Some(());
            }
            _ => {}
        }
        let key = (class, command, args[..key_len(class, command)].to_vec());
        *self.state.get_mut(&key)? = args.to_vec();
        Some(())
    }
}

impl Transport for SimulatedRazer {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0
    }

    fn write(&mut self, _report: &[u8]) -> Result<(), TransportError> {
        panic!("a Razer device takes feature reports");
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(None)
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!((report.len(), report[0]), (REPORT_LEN + 1, 0));
        let report = &report[1..];
        let sum = report[2..88].iter().fold(0, |sum, byte| sum ^ byte);
        assert_eq!(report[88], sum, "a wrong checksum");
        // Another id than its own: not a word.
        let theirs = report[1] == 0x10 && report[6..8] == [0x02, 0x0C];
        if report[1] != self.transaction && !theirs {
            self.answer = vec![0; REPORT_LEN];
            return Ok(());
        }
        let (size, class, command) = (usize::from(report[5]), report[6], report[7]);
        assert!(size <= ARGS_LEN);
        let args = &report[8..8 + size];
        let mut answer = report.to_vec();
        answer[0] = STATUS_OK;
        let plain = command & !READ;
        if self.asleep {
            answer[0] = STATUS_SILENT;
        } else if command & READ != 0 {
            let found = match (class, plain) {
                (0x02, 0x19 | 0x1A) => Some(self.read_list(plain, args)),
                _ => {
                    let key = args.get(..key_len(class, plain)).unwrap_or(&[]);
                    self.now(class, plain, key).map(<[u8]>::to_vec)
                }
            };
            match found {
                Some(found) => {
                    answer[8..88].fill(0);
                    let end = found.len().min(size);
                    answer[8..8 + end].copy_from_slice(&found[..end]);
                }
                None => answer[0] = STATUS_UNSUPPORTED,
            }
        } else {
            self.writes.push((class, command, args.to_vec()));
            if !self.stubborn && self.change(class, command, args).is_none() {
                answer[0] = STATUS_UNSUPPORTED;
            }
        }
        answer[88] = answer[2..88].iter().fold(0, |sum, byte| sum ^ byte);
        self.answer = answer;
        self.busy_left = self.busy;
        Ok(())
    }

    fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        assert_eq!(report_id, 0);
        let mut answer = self.answer.clone();
        if self.busy_left > 0 {
            self.busy_left -= 1;
            answer[0] = STATUS_BUSY;
        }
        Ok(answer)
    }
}

/// A BlackShark V2 HyperSpeed behind its dongle.
#[derive(Debug, Clone)]
pub struct SimulatedBlackShark {
    /// (who, register) → its value.
    pub registers: HashMap<(u8, u8), Vec<u8>>,
    pub writes: Vec<(u8, u8, Vec<u8>)>,
    /// Switched off: its dongle still answers.
    pub off: bool,
    inbox: VecDeque<Vec<u8>>,
}

impl SimulatedBlackShark {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let registers = [
            (HEADSET, 0x00, b"PM9876H54321\0".to_vec()),
            (HEADSET, 0x13, vec![0]),
            (HEADSET, 0x15, vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            (HEADSET, 0x18, vec![1]),
            (HEADSET, 0x19, vec![5]),
            (HEADSET, 0x1D, vec![0]),
            (DONGLE, 0x20, vec![1]),
            (HEADSET, 0x1E, vec![0]),
            (HEADSET, 0x21, vec![64]),
            (HEADSET, 0x27, vec![0]),
            (HEADSET, 0x2A, vec![0]),
            (HEADSET, 0x2C, vec![15]),
            (DONGLE, 0x66, vec![1]),
        ];
        Self {
            registers: registers
                .into_iter()
                .map(|(who, register, value)| ((who, register), value))
                .collect(),
            writes: Vec::new(),
            off: false,
            inbox: VecDeque::new(),
        }
    }
}

impl Transport for SimulatedBlackShark {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == REPORT_ID
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!((report.len(), report[0]), (64, REPORT_ID));
        assert_eq!(report[CHECKSUM], checksum(report), "a wrong checksum");
        let (who, register) = (report[9], report[10]);
        if self.off && who == HEADSET {
            return Ok(());
        }
        let params = &report[PARAMS..PARAMS + usize::from(report[12])];
        let mut value = Vec::new();
        let known = self.registers.get_mut(&(who, register & !WRITE));
        let status = u8::from(known.is_some());
        if register & WRITE != 0 {
            self.writes.push((who, register, params.to_vec()));
            if let Some(known) = known {
                params.clone_into(known);
                // The gains of its equalizer come five higher than it keeps them.
                if (who, register) == (HEADSET, 0x15 | WRITE) {
                    known.iter_mut().for_each(|gain| *gain = gain.wrapping_sub(5));
                }
            }
        } else if let Some(known) = known {
            value.clone_from(known);
        }
        if self.off && (who, register) == (DONGLE, 0x20) {
            value = vec![0];
        }
        let mut answer = vec![0; 64];
        answer[..13].copy_from_slice(&report[..13]);
        (answer[1], answer[8]) = (2, 0x80);
        (answer[11], answer[12]) = (status, value.len() as u8);
        answer[PARAMS..PARAMS + value.len()].copy_from_slice(&value);
        answer[CHECKSUM] = checksum(&answer) ^ REPORT_ID;
        // Something else first, as a real one may say.
        self.inbox.push_back(vec![0x05, 1, 2, 3]);
        self.inbox.push_back(answer);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.inbox.pop_front())
    }
}
