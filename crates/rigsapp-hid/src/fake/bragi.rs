//! A simulated recent Corsair device, or its receiver, as the documentation describes them;
//! nothing here was read from a real one.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::corsair_bragi::Dialect;
use crate::corsair_bragi::models::Model;
use crate::transport::{Transport, TransportError};

/// What one place answers for: the device plugged in, or one behind it.
#[derive(Debug, Clone, Default)]
pub struct SimulatedPlace {
    pub properties: HashMap<u8, Vec<u8>>,
    /// What was last written to each resource.
    pub resources: HashMap<u8, Vec<u8>>,
    /// By handle: the resource open, and what is still to come.
    open: HashMap<u8, (u8, usize)>,
    /// Its receiver does not hear it.
    pub asleep: bool,
}

/// A device and, for a receiver, those behind it.
#[derive(Debug, Clone)]
pub struct SimulatedBragi {
    dialect: Dialect,
    receiver: Option<Dialect>,
    pub places: Vec<SimulatedPlace>,
    paired: Vec<u8>,
    /// Every command that changes something, but for the colours: the place, then the command.
    pub writes: Vec<(u8, Vec<u8>)>,
    /// How many pictures it was sent.
    pub pictures: usize,
    pub len: usize,
    answers: VecDeque<Vec<u8>>,
}

impl SimulatedPlace {
    fn new(model: &Model) -> Self {
        let mut place = Self::default();
        let mut keep = |property: u8, value: &[u8]| place.properties.insert(property, value.to_vec());
        keep(0x01, &[4]);
        keep(0x02, &1000u16.to_le_bytes());
        keep(0x03, &[1]);
        keep(0x06, &[3]);
        keep(0x07, &[0]);
        keep(0x0D, &[1]);
        keep(0x0E, &600_000u32.to_le_bytes());
        keep(0x0F, &805u16.to_le_bytes());
        keep(0x10, &[2]);
        keep(0x13, &[1, 2, 3, 0]);
        keep(0x4A, &[0]);
        for property in [0x20, 0x21, 0x22] {
            keep(property, &1200u16.to_le_bytes());
        }
        if model.dialect == Dialect::Headset {
            keep(0x46, &[0]);
            keep(0x47, &300u16.to_le_bytes());
        }
        place
    }
}

impl SimulatedBragi {
    pub fn new(model: &Model) -> Self {
        Self {
            dialect: model.dialect,
            receiver: None,
            places: vec![SimulatedPlace::new(model)],
            paired: Vec::new(),
            writes: Vec::new(),
            pictures: 0,
            len: 65,
            answers: VecDeque::new(),
        }
    }

    /// A receiver and its devices: `(their number, their model, their place)`.
    pub fn behind(dialects: (Dialect, Dialect), devices: &[(u16, &Model, u8)]) -> Self {
        let mut paired = vec![0, 0, devices.len() as u8];
        let mut places = vec![SimulatedPlace::default(); 8];
        places[0].properties.insert(0x03, vec![1]);
        for &(product_id, model, target) in devices {
            paired.extend(0x1B1Cu16.to_le_bytes());
            paired.extend([0, 0]);
            paired.extend(product_id.to_le_bytes());
            paired.extend([target, 4]);
            paired.extend(format!("SN{product_id:02}").as_bytes()[..4].to_vec());
            places[usize::from(if devices.len() == 1 { 1 } else { target })] = SimulatedPlace::new(model);
        }
        Self {
            dialect: dialects.1,
            receiver: Some(dialects.0),
            places,
            paired,
            writes: Vec::new(),
            pictures: 0,
            len: 65,
            answers: VecDeque::new(),
        }
    }

    /// The place, then the command, of a request; nothing: it is not wrapped as expected.
    fn unwrap(&self, report: &[u8]) -> Option<(u8, Vec<u8>)> {
        let dialect = if report[1] & 7 == 0 {
            self.receiver.unwrap_or(self.dialect)
        } else {
            self.dialect
        };
        match (dialect, report) {
            (Dialect::Older, [0, target, command @ ..]) | (Dialect::Headset, [2, target, command @ ..])
                if target & 8 != 0 =>
            {
                Some((target & 7, command.to_vec()))
            }
            (Dialect::Newer, [0, target, 1, 1, command @ ..])
            | (Dialect::NewerKeyboard, [0, target, 1, 0, command @ ..])
            | (Dialect::NewerReceiver, [0, target, 1, 2, command @ ..]) => Some((*target, command.to_vec())),
            _ => None,
        }
    }

    /// The status, then the data.
    fn act(&mut self, target: u8, command: &[u8]) -> (u8, Vec<u8>) {
        const UNSUPPORTED: u8 = 5;
        let paired = self.paired.clone();
        let place = &mut self.places[usize::from(target)];
        match *command {
            [0x01, property, second, ..] => {
                let property_len = place.properties.get(&property).map_or(4, Vec::len);
                // What it says of itself is not what is told with the same number.
                if second == 0 {
                    place.properties.insert(property, command[3..3 + property_len].to_vec());
                }
                let end = command.iter().rposition(|&byte| byte != 0).map_or(3, |last| last + 1);
                self.writes.push((target, command[..end.max(3)].to_vec()));
                (0, Vec::new())
            }
            [0x02, property, ..] => match place.properties.get(&property) {
                Some(value) => (0, value.clone()),
                None => (UNSUPPORTED, Vec::new()),
            },
            [0x05, 1, handle, ..] => {
                place.open.remove(&handle);
                (0, Vec::new())
            }
            [0x0D, handle, resource, stored, ..] => {
                assert_eq!(stored, 0, "a stored resource");
                place.open.insert(handle, (resource, 0));
                (0, Vec::new())
            }
            [0x06, handle, a, b, c, d, ..] => {
                let Some((resource, left)) = place.open.get_mut(&handle) else {
                    return (3, Vec::new());
                };
                let size = u32::from_le_bytes([a, b, c, d]) as usize;
                let data = &command[6..];
                let taken = size.min(data.len());
                *left = size - taken;
                place.resources.insert(*resource, data[..taken].to_vec());
                if matches!(*resource, 0x01 | 0x22) {
                    self.pictures += 1;
                }
                (0, Vec::new())
            }
            [0x07, handle, ..] => {
                let Some((resource, left)) = place.open.get_mut(&handle) else {
                    return (3, Vec::new());
                };
                let taken = (*left).min(command.len() - 2);
                *left -= taken;
                let kept = place.resources.entry(*resource).or_default();
                kept.extend(&command[2..2 + taken]);
                (0, Vec::new())
            }
            [0x08, _, ..] => (0, paired),
            [0x09 | 0x12 | 0x1B, ..] => (0, Vec::new()),
            _ => (UNSUPPORTED, Vec::new()),
        }
    }
}

impl Transport for SimulatedBragi {
    fn can_write(&self, _report_id: u8) -> bool {
        true
    }

    fn output_len(&self, _report_id: u8) -> Option<usize> {
        Some(self.len)
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        assert!(report.len() <= self.len, "too long");
        let mut report = report.to_vec();
        report.resize(self.len, 0);
        let (target, command) = self.unwrap(&report).expect("a request of another dialect");
        if self
            .places
            .get(usize::from(target))
            .is_none_or(|place| place.asleep || place.properties.is_empty())
        {
            return Ok(());
        }
        let (status, data) = self.act(target, &command);
        let head: &[u8] = match (report[1] & 7 == 0, self.receiver.unwrap_or(self.dialect), self.dialect) {
            (true, Dialect::Older, _) | (false, _, Dialect::Older) => &[target],
            (true, Dialect::Headset, _) | (false, _, Dialect::Headset) => &[2, target],
            _ => &[target, 1, 1],
        };
        let mut answer = [head, &[command[0], status], &data].concat();
        answer.resize(self.len.max(answer.len()) - 1, 0);
        self.answers.push_back(answer);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.answers.pop_front())
    }
}
