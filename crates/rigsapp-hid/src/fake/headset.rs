//! A simulated HyperX Cloud Alpha Wireless behind its dongle: it answers from its own state, as
//! the documentation says the headset does (never compared with a real one yet).
//!
//! Report shapes are written here from the protocol notes, not taken from the protocol code:
//! the simulator checks that code against an independent reading of the protocol.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::transport::{Transport, TransportError};

/// What the headset holds.
#[derive(Debug)]
struct State {
    on: bool,
    /// The value of each read command (0 to 0x0F): `21 BB cc vv`.
    values: [u8; 16],
    /// It takes the settings and keeps its own values.
    ignores_settings: bool,
    /// Every report other than a read, in order.
    settings: Vec<Vec<u8>>,
    inbox: VecDeque<Vec<u8>>,
}

/// See the module's documentation. Its copies are the same headset (`Arc`, like a
/// `std::shared_ptr`): a test keeps one while the code under test holds the other.
#[derive(Debug, Clone)]
pub struct SimulatedHeadset(Arc<Mutex<State>>);

impl SimulatedHeadset {
    /// On, 74 % and discharging, sidetone and voice prompts on, off by itself after 20 minutes,
    /// microphone plugged in and not muted.
    pub fn cloud_alpha() -> Self {
        let mut values = [0; 16];
        for (command, value) in [(0x05, 1), (0x06, 5), (0x07, 20), (0x08, 1), (0x09, 1), (0x0B, 74)] {
            values[command] = value;
        }
        Self(Arc::new(Mutex::new(State {
            on: true,
            values,
            ignores_settings: false,
            settings: Vec::new(),
            inbox: VecDeque::new(),
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Switched on or off by the user: the dongle says so.
    pub fn switch(&self, on: bool) {
        let mut state = self.state();
        state.on = on;
        state.inbox.push_back(report(0x24, &[if on { 2 } else { 1 }]));
    }

    /// The headset takes the settings and keeps its own values.
    pub fn ignore_settings(&self) {
        self.state().ignores_settings = true;
    }

    /// Everything it was sent apart from reads.
    pub fn sent_settings(&self) -> Vec<Vec<u8>> {
        self.state().settings.clone()
    }
}

fn report(command: u8, values: &[u8]) -> Vec<u8> {
    let mut report = vec![0x21, 0xBB, command];
    report.extend_from_slice(values);
    report.resize(20, 0);
    report
}

impl Transport for SimulatedHeadset {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0x21
    }

    fn write(&mut self, sent: &[u8]) -> Result<(), TransportError> {
        let [0x21, 0xBB, command, value] = *sent else {
            panic!("not a Cloud Alpha report: {sent:02X?}");
        };
        let mut state = self.state();
        match command {
            0x03 => {
                let link = if state.on { 2 } else { 1 };
                state.inbox.push_back(report(command, &[link]));
            }
            // A dongle whose headset is off has nothing to say about it.
            0x05..=0x0C if state.on => {
                let value = state.values[usize::from(command)];
                let voltage: &[u8] = if command == 0x0B { &[0x0F, 0x3C] } else { &[] };
                let values: Vec<u8> = [value].iter().chain(voltage).copied().collect();
                state.inbox.push_back(report(command, &values));
            }
            0x05..=0x0C => {}
            _ => {
                state.settings.push(sent.to_vec());
                let read_by = match command {
                    0x10 => 0x05,
                    0x12 => 0x07,
                    0x13 => 0x09,
                    0x15 => 0x0A,
                    other => panic!("Rigsapp must never send command {other:02X}"),
                };
                if state.on && !state.ignores_settings {
                    state.values[read_by] = value;
                }
            }
        }
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        // Nothing waiting: nothing will come by itself, whatever the timeout.
        Ok(self.state().inbox.pop_front())
    }
}
