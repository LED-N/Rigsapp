//! A wireless HyperX headset behind its dongle, for tests: it keeps what it is told.

use std::collections::HashMap;

use super::Answering;

/// What stays after the connection is closed.
#[derive(Debug, Default)]
pub struct CloudState {
    /// Before a question's command, and before an answer's.
    ask: Vec<u8>,
    answer: Vec<u8>,
    /// What it answers, by question, from the byte after the command.
    pub answers: HashMap<u8, Vec<u8>>,
    /// The question that tells what a command set.
    set: Vec<(u8, u8)>,
    /// Everything it was sent but the questions, from the command.
    pub told: Vec<Vec<u8>>,
    pub is_off: bool,
}

pub type SimulatedCloud = Answering<CloudState>;

impl SimulatedCloud {
    fn cloud(ask: &[u8], answer: &[u8], answers: &[(u8, &[u8])], set: &[(u8, u8)]) -> Self {
        let answers = answers.iter().map(|(command, values)| (*command, values.to_vec()));
        let state = CloudState {
            ask: ask.to_vec(),
            answer: answer.to_vec(),
            answers: answers.collect(),
            set: set.to_vec(),
            ..CloudState::default()
        };
        Answering::new(state, says)
    }

    /// 64 %, charging, off after 20 minutes.
    pub fn cloud_3() -> Self {
        let answers: &[(u8, &[u8])] = &[
            (0x82, &[1]),
            (0x89, &[0x0F, 0x20, 64]),
            (0x8A, &[1]),
            (0x84, &[1]),
            (0x85, &[20]),
            (0x86, &[0]),
            (0x87, &[0]),
            (0x88, &[0xFE]),
            (0x8D, &[1]),
        ];
        let set = [
            (0x01, 0x84),
            (0x02, 0x85),
            (0x03, 0x86),
            (0x04, 0x87),
            (0x05, 0x88),
            (0x0F, 0x8D),
        ];
        Self::cloud(&[0x66], &[0x66], answers, &set)
    }

    /// 80 %, off after 30 minutes; nothing about its voice prompts.
    pub fn cloud_3_s() -> Self {
        let answers: &[(u8, &[u8])] = &[
            (0x02, &[2]),
            (0x06, &[80]),
            (0x48, &[0]),
            (0x04, &[0]),
            (0x14, &[0xFF]),
            (0x16, &[0]),
            (0x4B, &[0x07, 0x08]),
        ];
        let set = [(0x01, 0x04), (0x0D, 0x16), (0x4A, 0x4B), (0x0B, 0x14)];
        let ask = [0x0C, 0x02, 0x03, 0x01, 0x00];
        Self::cloud(&ask, &ask, answers, &set)
    }

    /// 55 %, off after 10 minutes.
    pub fn cloud_2() -> Self {
        let answers: &[(u8, &[u8])] = &[(0x02, &[0, 0, 0, 55]), (0x03, &[0]), (0x1A, &[10])];
        let ask = [0x06, 0, 2, 0, 0x9A, 0, 0, 0x68, 0x4A, 0x8E, 0x0A, 0, 0, 0, 0xBB];
        Self::cloud(&ask, &[0x0B, 0, 0xBB], answers, &[(0x18, 0x1A)])
    }

    pub fn cloud_flight() -> Self {
        Self::cloud(&[0x21, 0xFF], &[0x21, 0xFF], &[(0x05, &[0x0E, 0x42])], &[])
    }
}

fn says(state: &mut CloudState, report: &[u8]) -> Option<Vec<u8>> {
    let command = *report.get(state.ask.len())?;
    let values = &report[state.ask.len() + 1..];
    let asked = report.starts_with(&state.ask) && values.is_empty();
    if !asked {
        state.told.push(report[state.ask.len()..].to_vec());
        let (_, question) = state.set.iter().find(|(set, _)| *set == command)?;
        state.answers.insert(*question, values.to_vec());
        return None;
    }
    if state.is_off {
        return None;
    }
    let mut answer = state.answer.clone();
    answer.push(command);
    answer.extend(state.answers.get(&command)?);
    answer.resize(answer.len().max(20), 0);
    Some(answer)
}
