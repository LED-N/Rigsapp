//! A simulated Attack Shark X3 Pro, by its cable or its receiver: it answers from its own state,
//! as the documentation says the mouse does (see `rongyuan_mouse`; the reports are read here on
//! their own, not with that module's code). Clones share the same mouse.

use std::cell::{RefCell, RefMut};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use crate::transport::{Transport, TransportError};

const LEN: usize = 64;

/// The mouse's state.
#[derive(Debug, Clone)]
pub struct State {
    /// What it says it is.
    pub id: u32,
    pub profile: u8,
    /// Its settings block, as it answers it.
    pub options: [u8; LEN],
    /// By profile.
    pub dpi: Vec<[u8; LEN]>,
    pub keys: Vec<[u8; LEN]>,
    pub macros: BTreeMap<u8, Vec<u8>>,
    pub behind_receiver: bool,
    pub asleep: bool,
    pub battery: u8,
    /// Settings are taken, then forgotten.
    pub forgets: bool,
    /// Settings taken so far, by command.
    pub stored: Vec<u8>,
    /// Reports it does not know, or that Rigsapp must never send.
    pub unknown: Vec<Vec<u8>>,
    answer: [u8; LEN],
    /// The receiver has the mouse's answer, and hands it over.
    relayed: Option<[u8; LEN]>,
    targeted: bool,
    /// The receiver loses that many of the next questions.
    pub loses: usize,
}

#[derive(Debug, Clone)]
pub struct SimulatedX3Pro(Rc<RefCell<State>>);

impl SimulatedX3Pro {
    /// The older circuit (model 1660).
    pub fn older() -> Self {
        let mut options = [0; LEN];
        options[0] = 0xD3;
        options[9] = 0x01;
        options[10] = 4;
        options[12] = 0b1_0001;
        // Unknown to Rigsapp: must stay.
        options[17] = 0xFF;
        options[18] = 0x08;
        options[30] = 0x5A;
        for (at, seconds) in [(40, 120_u16), (42, 600), (44, 60), (46, 900)] {
            options[at..at + 2].copy_from_slice(&seconds.to_le_bytes());
        }
        options[50] = 50;
        options[51] = 50;
        Self::with(1660, options)
    }

    /// The newer one (model 3015).
    pub fn newer() -> Self {
        let mut options = [0; LEN];
        options[0] = 0x9F;
        options[9] = 4;
        options[11] = 60;
        options[13] = 120;
        options[15] = 0x01;
        options[19] = 1;
        options[28] = 1;
        Self::with(3015, options)
    }

    fn with(id: u32, options: [u8; LEN]) -> Self {
        let mut dpi = [0; LEN];
        dpi[2] = 2;
        dpi[3] = 6;
        let colours = [
            [255, 0, 0],
            [0, 0, 255],
            [0, 255, 0],
            [255, 255, 0],
            [0, 255, 255],
            [255, 0, 255],
        ];
        for (stage, (value, colour)) in [800_u16, 1600, 2400, 3200, 5000, 26_000]
            .iter()
            .zip(colours)
            .enumerate()
        {
            dpi[8 + stage * 2..][..2].copy_from_slice(&value.to_le_bytes());
            dpi[24 + stage * 2..][..2].copy_from_slice(&value.to_le_bytes());
            dpi[40 + stage * 3..][..3].copy_from_slice(&colour);
        }
        let mut keys = [0; LEN];
        for slot in 0..5_u8 {
            keys[usize::from(slot) * 4..][..4].copy_from_slice(&[1, 0, 0xF0 + slot, 0]);
        }
        keys[20] = 0x14;
        Self(Rc::new(RefCell::new(State {
            id,
            profile: 0,
            options,
            dpi: vec![dpi; 5],
            keys: vec![keys; 5],
            macros: BTreeMap::new(),
            behind_receiver: false,
            asleep: false,
            battery: 73,
            forgets: false,
            stored: Vec::new(),
            unknown: Vec::new(),
            answer: [0; LEN],
            relayed: None,
            targeted: false,
            loses: 0,
        })))
    }

    pub fn behind_receiver(self) -> Self {
        self.state().behind_receiver = true;
        self
    }

    pub fn state(&self) -> RefMut<'_, State> {
        self.0.borrow_mut()
    }
}

impl State {
    fn older(&self) -> bool {
        self.id != 3015
    }

    /// A command to the receiver itself; `false`: it is for the mouse.
    fn relay(&mut self, report: &[u8]) -> bool {
        match report[0] {
            0xF7 => {
                let mut state = [0; LEN];
                state[0] = u8::from(self.relayed.is_some());
                state[2] = self.battery;
                state[3] = 1;
                state[4] = u8::from(self.asleep);
                state[5] = 1;
                self.answer = state;
            }
            0xF6 => self.targeted = report[1] == 5,
            0xFC => self.answer = self.relayed.take().unwrap_or([0; LEN]),
            _ => return false,
        }
        true
    }

    /// What the mouse makes of a command: its answer, if it has one.
    fn obey(&mut self, report: &[u8]) -> Option<[u8; LEN]> {
        let (command, first, second) = (report[0], report[1], report[2]);
        let profile = usize::from(first).min(4);
        let active = usize::from(self.profile);
        let mut answer = [0; LEN];
        answer[0] = command;
        match (self.older(), command) {
            (_, 0x8F) => {
                answer[1..5].copy_from_slice(&self.id.to_le_bytes());
                answer[6] = 3;
            }
            (true, 0x80) => answer[2] = 3,
            // The question, checksum included, with its value put in.
            (true, 0x85) | (false, 0x82) => {
                answer.copy_from_slice(report);
                answer[1] = self.profile;
            }
            (true, 0xD3) | (false, 0x9F) => {
                answer = self.options;
                answer[8] = self.profile;
            }
            (true, 0xD4) | (false, 0x90) => {
                answer = self.dpi[profile];
                answer[0] = command;
            }
            (true, 0xD0) => answer = self.keys[profile],
            (false, 0x81) if second == 1 => answer = self.keys[profile],
            (true, 0x96) | (false, 0x83) => {
                answer = [0; LEN];
                let stored = self.macros.get(&first).cloned().unwrap_or_default();
                let page = stored.chunks(56).nth(usize::from(second)).unwrap_or_default();
                answer[..page.len()].copy_from_slice(page);
            }
            _ => {
                self.stored.push(command);
                if !self.forgets && !self.store(report, active) {
                    self.stored.pop();
                    self.unknown.push(report.to_vec());
                    // What it does not know comes back as it was sent.
                    answer.copy_from_slice(report);
                    return Some(answer);
                }
                return None;
            }
        }
        Some(answer)
    }

    fn store(&mut self, report: &[u8], active: usize) -> bool {
        let (first, second) = (report[1], report[2]);
        match (self.older(), report[0]) {
            (true, 0x05) | (false, 0x02) => self.profile = first,
            (true, 0x53) => self.options[8..].copy_from_slice(&report[8..]),
            (true, 0x54) | (false, 0x10) => {
                let dpi = &mut self.dpi[usize::from(first)];
                dpi[2..4].copy_from_slice(&report[2..4]);
                dpi[8..].copy_from_slice(&report[8..]);
            }
            (true, 0x50) => {
                self.keys[usize::from(first)][usize::from(second) * 4..][..4].copy_from_slice(&report[8..12]);
            }
            (false, 0x00) => {
                self.keys[active][usize::from(first) * 4..][..4].copy_from_slice(&report[8..12]);
            }
            (true, 0x16) | (false, 0x03) => {
                let bytes = self.macros.entry(first).or_default();
                bytes.truncate(usize::from(second) * 56);
                bytes.extend_from_slice(&report[8..]);
            }
            (false, 0x04) => self.options[9] = first,
            (false, 0x06) => self.options[11..13].copy_from_slice(&report[1..3]),
            (false, 0x07) => self.options[13..15].copy_from_slice(&report[1..3]),
            (false, 0x08) => self.options[15] = first,
            (false, 0x11) => self.options[16] = first,
            (false, 0x12) => self.options[17] = first,
            (false, 0x13) => self.options[18] = first,
            (false, 0x14) => self.options[19] = first,
            _ => return false,
        }
        true
    }
}

impl Transport for SimulatedX3Pro {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0
    }

    fn write(&mut self, _report: &[u8]) -> Result<(), TransportError> {
        Err(TransportError::NoOutputFor(0))
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(None)
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let mut state = self.state();
        assert_eq!((report.len(), report[0]), (LEN + 1, 0), "one report of 64 bytes, no ID");
        let report = &report[1..];
        if state.behind_receiver && state.relay(report) {
            return Ok(());
        }
        let sum = report[..8].iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
        if sum != 0xFF || (state.behind_receiver && (!state.targeted || state.asleep)) {
            state.unknown.push(report.to_vec());
            return Ok(());
        }
        state.targeted = false;
        if state.behind_receiver && state.loses > 0 {
            state.loses -= 1;
            return Ok(());
        }
        let answer = state.obey(report);
        if state.behind_receiver {
            state.relayed = answer;
        } else if let Some(answer) = answer {
            state.answer = answer;
        }
        Ok(())
    }

    fn read_feature(&mut self, _report_id: u8) -> Result<Vec<u8>, TransportError> {
        Ok(self.state().answer.to_vec())
    }
}
