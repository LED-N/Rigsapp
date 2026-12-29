//! A mouse with a CompX chip, for tests: its memory, and what its commands do.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::transport::{Transport, TransportError};

/// What stays after the connection is closed: the mouse itself.
#[derive(Debug, Clone)]
pub struct CompxState {
    pub memory: Vec<u8>,
    pub who: [u8; 4],
    pub profile: u8,
    pub commands: Vec<u8>,
    pub asleep: bool,
}

#[derive(Debug, Clone)]
pub struct SimulatedCompx {
    state: Arc<Mutex<CompxState>>,
    answers: VecDeque<Vec<u8>>,
}

impl SimulatedCompx {
    /// `who`: the maker's number, the model's, how it is connected, its receiver.
    pub fn new(who: [u8; 4]) -> Self {
        let mut memory = vec![0xFF; 0x2000];
        let mut pair = |at: usize, value: u8| {
            memory[at] = value;
            memory[at + 1] = 0x55u8.wrapping_sub(value);
        };
        for (at, value) in [
            (0, 1),
            (2, 4),
            (4, 1),
            (10, 1),
            (169, 4),
            (171, 1),
            (173, 6),
            (175, 0),
            (177, 0),
            (179, 0),
            (181, 0),
            (183, 6),
            (185, 0),
            (189, 0),
            (191, 0),
        ] {
            pair(at, value);
        }
        // 400, 800, 1600 and 3200 DPI, by 50.
        for (step, count) in [7u8, 15, 31, 63].into_iter().enumerate() {
            memory[12 + 4 * step..][..4].copy_from_slice(&sealed([count, count, 0]));
            memory[44 + 4 * step..][..4].copy_from_slice(&sealed([255, 0, count]));
        }
        for (button, [kind, value]) in [[1, 1], [1, 2], [1, 4], [1, 8], [1, 16], [2, 1]]
            .into_iter()
            .enumerate()
        {
            memory[96 + 4 * button..][..4].copy_from_slice(&sealed([kind, value, 0]));
        }
        Self {
            state: Arc::new(Mutex::new(CompxState {
                memory,
                who,
                profile: 0,
                commands: Vec::new(),
                asleep: false,
            })),
            answers: VecDeque::new(),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, CompxState> {
        self.state.lock().unwrap()
    }
}

fn sealed([a, b, c]: [u8; 3]) -> [u8; 4] {
    [a, b, c, 0x55u8.wrapping_sub(a).wrapping_sub(b).wrapping_sub(c)]
}

impl Transport for SimulatedCompx {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 8
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!(report.len(), 17);
        assert_eq!(report.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)), 0x55);
        let mut state = self.state.lock().unwrap();
        state.commands.push(report[1]);
        if state.asleep {
            return Ok(());
        }
        let mut answer = report.to_vec();
        let at = usize::from(u16::from_be_bytes([report[3], report[4]]));
        let len = usize::from(report[5]);
        match report[1] {
            1 => {
                let who = state.who;
                answer[10..14].copy_from_slice(&who);
            }
            3 => {}
            4 => answer[6..10].copy_from_slice(&[76, 0, 0x0F, 0xA0]),
            7 => state.memory[at..at + len].copy_from_slice(&report[6..6 + len]),
            8 => answer[6..6 + len].copy_from_slice(&state.memory[at..at + len]),
            0x0E => answer[6] = state.profile,
            0x0F => state.profile = report[6],
            0x10 => {
                let [cid, mid, ..] = state.who;
                answer[6..8].copy_from_slice(&[cid, mid]);
            }
            _ => answer[2] = 1,
        }
        // It also says things by itself.
        self.answers
            .push_back(vec![8, 0x0A, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        self.answers.push_back(answer);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.answers.pop_front())
    }
}

/// Any other mouse: what it holds, and what it says to a report. It takes output reports and
/// feature ones alike, and answers the way it was asked.
pub struct Answering<S> {
    state: Arc<Mutex<S>>,
    answer: Answer<S>,
    answers: VecDeque<Vec<u8>>,
}

enum Answer<S> {
    One(fn(&mut S, &[u8]) -> Option<Vec<u8>>),
    Many(fn(&mut S, &[u8]) -> Vec<Vec<u8>>),
}

impl<S> Clone for Answer<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for Answer<S> {}

impl<S> Clone for Answering<S> {
    fn clone(&self) -> Self {
        Self {
            state: Arc::clone(&self.state),
            answer: self.answer,
            answers: VecDeque::new(),
        }
    }
}

impl<S> Answering<S> {
    pub fn new(state: S, answer: fn(&mut S, &[u8]) -> Option<Vec<u8>>) -> Self {
        Self::with(state, Answer::One(answer))
    }

    /// One that may send several reports for one received.
    pub fn with_many(state: S, answer: fn(&mut S, &[u8]) -> Vec<Vec<u8>>) -> Self {
        Self::with(state, Answer::Many(answer))
    }

    fn with(state: S, answer: Answer<S>) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
            answer,
            answers: VecDeque::new(),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, S> {
        self.state.lock().unwrap()
    }
}

impl<S> Transport for Answering<S> {
    fn can_write(&self, _report_id: u8) -> bool {
        true
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let mut state = self.state.lock().unwrap();
        match self.answer {
            Answer::One(answer) => self.answers.extend(answer(&mut state, report)),
            Answer::Many(answer) => self.answers.extend(answer(&mut state, report)),
        }
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.answers.pop_front())
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.answers.clear();
        self.write(report)
    }

    fn read_input(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        // Not ready, it answers nothing.
        Ok(self.answers.pop_front().unwrap_or_else(|| vec![report_id, 0, 0]))
    }

    fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        // Asked again, it says the same.
        Ok(self.answers.front().cloned().unwrap_or_else(|| vec![report_id; 64]))
    }
}
