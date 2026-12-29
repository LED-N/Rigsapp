//! The Apex keyboards other than the Pro TKL Gen 3, as far as their documentation goes: they
//! keep what they are sent, answer what is asked, and, for the wireless ones, answer nothing
//! more than a part of their memory while a program shows colours.

use std::collections::VecDeque;
use std::time::Duration;

use crate::steelseries_apex::{Kind, ProfileImage, wireless};
use crate::transport::{Transport, TransportError};

/// See the module's documentation.
#[derive(Debug, Clone, Default)]
pub struct SimulatedApexOther {
    /// Every report, without its ID nor the zeros at its end.
    pub told: Vec<(Kind, Vec<u8>)>,
    /// The sizes of the reports, without the ID.
    pub sizes: Vec<usize>,
    /// A program shows colours.
    pub lit: bool,
    /// The setting refused: its command.
    pub refuses: Option<u8>,
    wireless: bool,
    answer: Vec<u8>,
    inbox: VecDeque<Vec<u8>>,
}

impl SimulatedApexOther {
    /// By cable.
    pub fn wired() -> Self {
        Self::default()
    }

    /// Without a cable, or with the one of a wireless keyboard.
    pub fn wireless() -> Self {
        Self {
            wireless: true,
            ..Self::default()
        }
    }

    /// The commands got so far.
    pub fn commands(&self) -> Vec<u8> {
        self.told.iter().map(|(_, report)| report[0]).collect()
    }

    fn takes(&mut self, kind: Kind, report: &[u8]) {
        let bytes = &report[1..];
        self.sizes.push(bytes.len());
        let used = bytes.iter().rposition(|&byte| byte != 0).map_or(1, |last| last + 1);
        self.told.push((kind, bytes[..used].to_vec()));
        let part = |image: &[u8], size: usize| {
            let at = usize::from(u16::from_le_bytes([bytes[5], bytes[6]]));
            let mut answer = vec![0x83, 0];
            answer.extend(&image[at..at + size]);
            answer
        };
        match (kind, bytes[0]) {
            (Kind::Feature, 0x83) if self.wireless => {
                self.answer = part(&wireless::factory(), wireless::CHUNK);
                self.inbox.push_back(vec![0x83, 0]);
            }
            (Kind::Feature, 0x83) => {
                let size = usize::from(u16::from_le_bytes([bytes[3], bytes[4]]));
                self.answer = part(ProfileImage::factory(1).as_bytes(), size);
            }
            (Kind::Feature, 0xB6) => {
                self.answer = vec![0xB6, 0, bytes[1], bytes[2]];
                for entry in bytes[3..].chunks_exact(6).take(usize::from(bytes[2])) {
                    let own = if bytes[1] == 0 { [0x51, entry[0]] } else { [0, 0] };
                    self.answer.extend([entry[0], own[0], own[1], 0, 0, 0]);
                }
            }
            (Kind::Feature, 0x61 | 0x21) if self.wireless => self.lit = true,
            (Kind::Output, 0x62 | 0x22) if self.wireless => self.lit = false,
            (Kind::Output, 0xD2 | 0x92) if self.wireless => self.inbox.push_back(vec![bytes[0], 0x80 | 16]),
            (Kind::Output, 0x90) => self.inbox.push_back(b"4.8.1".to_vec()),
            (_, command) if self.wireless && !self.lit => {
                let refused = u8::from(self.refuses == Some(command));
                self.inbox.push_back(vec![command, refused]);
            }
            _ => {}
        }
    }
}

impl Transport for SimulatedApexOther {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.takes(Kind::Output, report);
        Ok(())
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.takes(Kind::Feature, report);
        Ok(())
    }

    fn read_feature(&mut self, _report_id: u8) -> Result<Vec<u8>, TransportError> {
        let mut answer = self.answer.clone();
        answer.resize(answer.len().max(644), 0);
        Ok(answer)
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.inbox.pop_front())
    }
}
