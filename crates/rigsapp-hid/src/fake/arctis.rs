//! A SteelSeries headset, for tests: it keeps what it is told, and tells it back at the places of
//! its answers.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::transport::{Transport, TransportError};

#[derive(Debug, Clone)]
pub struct SimulatedArctis {
    report_id: u8,
    /// Its commands are feature reports.
    by_feature: bool,
    /// By question, what it answers, the question first.
    pub answers: HashMap<u8, Vec<u8>>,
    /// The questions of two bytes, whose answers do not repeat them.
    bare: Vec<[u8; 2]>,
    /// The answers that wait in a feature report.
    long: Vec<u8>,
    /// Everything it was sent but the questions, without the report ID.
    pub told: Vec<Vec<u8>>,
    waiting: VecDeque<Vec<u8>>,
    feature: Option<Vec<u8>>,
}

impl SimulatedArctis {
    fn new(report_id: u8) -> Self {
        Self {
            report_id,
            by_feature: false,
            answers: HashMap::new(),
            bare: Vec::new(),
            long: Vec::new(),
            told: Vec::new(),
            waiting: VecDeque::new(),
            feature: None,
        }
    }

    /// Puts `values` at some place of its answer to `question`.
    pub fn say(&mut self, question: u8, at: usize, values: &[u8]) {
        let answer = self.answers.entry(question).or_insert_with(|| {
            let mut answer = vec![0; 200];
            answer[0] = question;
            answer
        });
        answer[at..at + values.len()].copy_from_slice(values);
    }

    #[must_use]
    fn saying(mut self, question: u8, at: usize, values: &[u8]) -> Self {
        self.say(question, at, values);
        self
    }

    /// 76 %, sidetone 2, microphone 5, limiter on, off after 15 minutes.
    pub fn nova_7_gen_2() -> Self {
        Self::new(0)
            .saying(0xB0, 1, &[3, 76, 3, 50, 100, 0, 1, 2])
            .saying(0x20, 1, &[5, 2, 1])
            .saying(0xA0, 1, &[15, 1])
    }

    /// 3 of 4, and nothing about its settings.
    pub fn nova_7() -> Self {
        Self::new(0).saying(0xB0, 1, &[3, 3, 3, 100, 100])
    }

    pub fn nova_5() -> Self {
        Self::new(0)
            .saying(0xB0, 1, &[3, 0, 42, 1])
            .saying(0x20, 61, &[11, 4, 0])
            .saying(0xA0, 1, &[0, 4])
            .saying(0x36, 1, &[1])
    }

    pub fn nova_3() -> Self {
        let mut headset = Self::new(6);
        headset.by_feature = true;
        headset
    }

    pub fn nova_pro() -> Self {
        Self::new(6)
            .saying(0xB0, 1, &[1, 2, 1, 1, 6, 8, 4, 0, 2, 7, 6, 1, 8, 8])
            .saying(0x20, 3, &[2])
            .saying(0x20, 16, &[9, 1, 1])
            .saying(0x20, 21, &[100, 100, 40, 0])
            .saying(0x80, 2, &[8, 0, 0])
    }

    pub fn omni() -> Self {
        let mut headset = Self::new(1)
            .saying(0xB0, 1, &[0, 1, 1, 1, 55, 100, 3, 0, 1, 10, 0, 0, 8, 8, 2])
            .saying(0x20, 0x8F, &[1, 0, 8, 6, 2])
            .saying(0x20, 0xA4, &[1, 2])
            .saying(0x20, 0xA9, &[1])
            .saying(0x20, 0x95, &[6, 3])
            .saying(0x20, 0x9B, &[90, 90, 80, 70])
            .saying(0x80, 1, &[4, 9, 0, 1, 0, 0, 0, 0, 1, 2]);
        headset.long.push(0x20);
        headset
    }

    pub fn gamebuds() -> Self {
        let mut headset = Self::new(0)
            .saying(0xB0, 3, &[3, 3, 60, 44, 10, 3, 1, 0, 45, 1, 1])
            .saying(
                0xB0,
                14,
                &[
                    0xCD, 0xCD, 0x50, 0xB5, 0xB5, 0x52, 7, 8, 9, 0x49, 0x49, 0x50, 0xB6, 0xB6, 0x52,
                ],
            )
            .saying(0x20, 121, &[8, 6, 0])
            .saying(0x24, 1, &[12])
            .saying(0x22, 1, &[3]);
        headset.long.push(0x20);
        headset
    }

    /// The Arctis 1 Wireless: 64 %, sidetone 9, microphone at 80 %.
    pub fn first() -> Self {
        Self::new(6)
            .saying(0x12, 1, &[3, 64])
            .saying(0x34, 1, &[1, 0, 9])
            .saying(0x32, 1, &[0, 80])
    }

    /// The Arctis 9: half full, its sidetone at the second level.
    pub fn arctis_9() -> Self {
        let mut headset = Self::new(0).saying(0x20, 1, &[1, 0, 0x7F, 0, 0, 0, 0, 0xD5]);
        headset.bare.push([0x20, 0x00]);
        headset
    }

    /// The Arctis Pro Wireless: connected, 3 of 4.
    pub fn arctis_pro() -> Self {
        let mut headset = Self::new(0).saying(0x41, 0, &[4]).saying(0x40, 0, &[3]);
        headset.bare.extend([[0x41, 0xAA], [0x40, 0xAA]]);
        headset
    }

    /// The dongle or the station of any of them, without its headset.
    pub fn turn_off(&mut self) {
        match self.report_id {
            0 if self.answers.contains_key(&0x41) => self.say(0x41, 0, &[2]),
            0 if !self.bare.is_empty() => self.say(0x20, 1, &[0]),
            6 if self.answers.contains_key(&0x12) => self.say(0x12, 1, &[1]),
            0 if self.long.is_empty() => self.say(0xB0, 1, &[2]),
            0 => self.say(0xB0, 3, &[2, 2]),
            6 => self.say(0xB0, 14, &[1]),
            _ => self.say(0xB0, 13, &[4]),
        }
    }

    fn take(&mut self, report: &[u8]) {
        assert_eq!(report[0], self.report_id);
        let packet = &report[1..];
        if self.bare.iter().any(|question| packet == question) {
            self.waiting.push_back(self.answers[&packet[0]][..64].to_vec());
            return;
        }
        // What ends a curve is one byte too.
        let question = match packet {
            [question] if *question != 0x27 => Some(question),
            _ => None,
        };
        let Some(question) = question else {
            self.told.push(packet.to_vec());
            return;
        };
        let Some(answer) = self.answers.get(question) else {
            return;
        };
        let head: &[u8] = if self.report_id == 0 { &[] } else { &[self.report_id] };
        let answer = [head, answer].concat();
        if self.long.contains(question) {
            self.feature = Some(answer);
        } else {
            // Some news first, that nobody asked for.
            self.waiting.push_back(vec![7, 0x25, 30]);
            self.waiting.push_back(answer[..answer.len().min(64)].to_vec());
        }
    }
}

impl Transport for SimulatedArctis {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == self.report_id
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert!(!self.by_feature);
        self.take(report);
        Ok(())
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert!(self.by_feature || report.len() > 65);
        self.take(report);
        Ok(())
    }

    fn read_feature(&mut self, _report_id: u8) -> Result<Vec<u8>, TransportError> {
        self.feature
            .take()
            .ok_or_else(|| TransportError::Io(std::io::Error::other("nothing to read")))
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.waiting.pop_front())
    }
}
