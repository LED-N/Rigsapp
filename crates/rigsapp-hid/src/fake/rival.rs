//! A SteelSeries mouse, for tests: it takes everything, and only tells its battery.

use std::collections::VecDeque;
use std::time::Duration;

use crate::steelseries_mice::models::{Battery, Link};
use crate::steelseries_mice::{ASK_BATTERY, ASK_OLD_BATTERY, ASK_STEPS, RADIO, REPORT_LEN, models};
use crate::transport::{Transport, TransportError};

#[derive(Debug, Clone)]
pub struct SimulatedRival {
    link: Link,
    battery: Battery,
    /// Switched off, or far from its receiver.
    pub off: bool,
    pub percent: u8,
    pub charging: bool,
    /// What it answers about its DPI steps, the command aside; empty: nothing.
    pub steps: Vec<u8>,
    /// The commands that set something, without the bit of the radio nor the zeros at the end.
    pub told: Vec<Vec<u8>>,
    answers: VecDeque<Vec<u8>>,
}

impl SimulatedRival {
    /// # Panics
    ///
    /// Without a mouse of this number.
    pub fn new(product_id: u16) -> Self {
        let (model, link) = models::model(product_id).expect("a mouse of the list");
        Self {
            link,
            battery: model.battery,
            off: false,
            percent: 80,
            charging: false,
            steps: Vec::new(),
            told: Vec::new(),
            answers: VecDeque::new(),
        }
    }

    fn battery(&self, asked: u8) -> Vec<u8> {
        let charging = self.charging.into();
        match self.battery {
            Battery::Percent if self.off => vec![0xFF; 3],
            Battery::Percent => vec![self.percent, 0, charging],
            Battery::StateAndPercent => vec![asked, charging, self.percent],
            _ if self.off => vec![asked, 0],
            _ => vec![asked, (self.percent / 5 + 1) | if self.charging { 0x80 } else { 0 }],
        }
    }
}

impl Transport for SimulatedRival {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!((report.len(), report[0]), (REPORT_LEN, 0));
        let radio = self.link == Link::Receiver;
        assert!(!radio || report[1] & RADIO != 0, "the receiver keeps this for itself");
        let end = report.iter().rposition(|byte| *byte != 0).unwrap_or(1);
        let mut command = report[1..=end].to_vec();
        if radio {
            command[0] &= !RADIO;
        }
        if command == [ASK_BATTERY] || command == ASK_OLD_BATTERY {
            self.answers.push_back(self.battery(report[1]));
        } else if command == [ASK_STEPS] {
            if !self.steps.is_empty() {
                self.answers.push_back([&[ASK_STEPS], self.steps.as_slice()].concat());
            }
        } else {
            if radio {
                self.answers.push_back(vec![report[1], 0]);
            }
            self.told.push(command);
        }
        Ok(())
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert_eq!(report[0], 0);
        self.told.push(report[1..].to_vec());
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.answers.pop_front())
    }
}
