//! A Fnatic miniSTREAK that answers as described: what is shown, given up when nobody renews
//! it, and its four profiles.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use crate::color::Rgb;
use crate::fnatic_streak::{Effect, Format};
use crate::transport::{Transport, TransportError};

/// How long it keeps showing what a program sent. The documentation says "a couple of
/// seconds"; the shortest that fits.
const PATIENCE: Duration = Duration::from_millis(1_500);
const PART: usize = 57;

#[derive(Debug, Clone)]
pub struct SimulatedStreak {
    /// What a program shows, by LED index; `None`: its active profile.
    pub shown: Option<Vec<Rgb>>,
    /// The effect a program has it play instead.
    pub plays: Option<Effect>,
    /// Pictures that came while it was still taking in the one before.
    pub overrun: usize,
    /// It is taking a picture in, until its next answer is read.
    busy: bool,
    /// The properties of its four profiles.
    pub profiles: Vec<BTreeMap<u8, Vec<u8>>>,
    /// The profile in use, from 1.
    pub active: u8,
    /// As it says it: build, minor, major.
    pub version: [u8; 4],
    /// The shape of its board, as it says it.
    pub shape: u8,
    /// How many properties were written.
    pub stored: usize,
    /// Packets received.
    pub packets: usize,
    /// How many times it was told a program is still there.
    pub renewed: usize,
    /// Requests it does not know: none is expected.
    pub unknown: Vec<Vec<u8>>,
    /// Unplugged: nothing goes through.
    pub gone: bool,
    /// It answers nothing.
    pub silent: bool,
    /// The next property written is garbled.
    pub garbles: bool,
    since: Duration,
    request: Vec<u8>,
    /// The packets of its answers.
    answers: VecDeque<Vec<u8>>,
    /// Those that wait for the PC to ask for them.
    held: VecDeque<Vec<u8>>,
}

impl SimulatedStreak {
    /// A new one: its first profile in use, four rainbow waves; every key its own.
    pub fn mini() -> Self {
        Self::with([7, 0, 4, 1], &[0x07, 1, 0, 0, 0, 50, 1], 4)
    }

    /// The same with a firmware of the second kind.
    pub fn second() -> Self {
        let mut wave = vec![0x07];
        wave.extend([0xFF; 16]);
        wave.extend([1, 0, 0, 0, 50, 1]);
        Self::with([9, 0, 0, 2], &wave, 5)
    }

    fn with(version: [u8; 4], lighting: &[u8], competition: usize) -> Self {
        let mut profile = BTreeMap::from([(0x02, lighting.to_vec()), (0x03, vec![0; 15 + competition])]);
        for property in 0x0A..=0xF9 {
            profile.insert(property, vec![1]);
        }
        Self {
            shown: None,
            plays: None,
            overrun: 0,
            busy: false,
            profiles: vec![profile; 4],
            active: 1,
            version,
            shape: 2,
            stored: 0,
            packets: 0,
            renewed: 0,
            unknown: Vec::new(),
            gone: false,
            silent: false,
            garbles: false,
            since: Duration::ZERO,
            request: Vec::new(),
            answers: VecDeque::new(),
            held: VecDeque::new(),
        }
    }

    /// Time goes by.
    pub fn wait(&mut self, time: Duration) {
        self.since += time;
        if self.since > PATIENCE {
            self.shown = None;
            self.plays = None;
        }
    }

    /// It sends this message, asked for or not.
    pub fn say(&mut self, message: &[u8]) {
        if self.silent {
            return;
        }
        let mut packets: VecDeque<Vec<u8>> = message
            .chunks(PART)
            .enumerate()
            .map(|(index, part)| {
                let mut packet = vec![message[0]];
                packet.extend(&message.len().to_le_bytes()[..3]);
                packet.extend(&(index * PART).to_le_bytes()[..3]);
                packet.extend(part);
                packet.resize(64, 0);
                packet
            })
            .collect();
        self.answers.extend(packets.pop_front());
        self.held = packets;
    }

    fn carry_out(&mut self, request: &[u8]) {
        let first = Format::of(self.version[3]).unwrap_or(Format::V1);
        match request {
            [0x07] => {
                self.renewed += 1;
                self.since = Duration::ZERO;
                self.say(&[0x07, 1]);
            }
            [0x0B] => {
                let version = self.version;
                self.say(&[&[0x0B], version.as_slice()].concat());
            }
            [0x13] => self.say(&[0x13, self.active]),
            [0x14] => self.say(&[0x14, self.shape]),
            [0xFE] => self.answers.extend(self.held.pop_front()),
            [0x06, profile @ 1..=4, property] => {
                match self.profiles[usize::from(*profile) - 1].get(property).cloned() {
                    Some(data) => self.say(&[&[0x06], data.as_slice()].concat()),
                    None => self.unknown.push(request.to_vec()),
                }
            }
            [0x0F, effect @ ..] => match Effect::parse(effect, first) {
                Some(Effect::Still(colours)) => {
                    self.shown = Some((0..106).map(|led| colours.get(led).unwrap_or(Rgb::BLACK)).collect());
                    self.plays = None;
                    self.since = Duration::ZERO;
                    self.overrun += usize::from(std::mem::replace(&mut self.busy, true));
                }
                Some(effect) => {
                    self.shown = None;
                    self.plays = Some(effect);
                    self.since = Duration::ZERO;
                }
                _ => self.unknown.push(request.to_vec()),
            },
            [0x04, profile @ 1..=4] => {
                self.active = *profile;
                self.shown = None;
                self.plays = None;
            }
            [0x05, profile @ 1..=4, property, data @ ..] => {
                let mut data = data.to_vec();
                if std::mem::take(&mut self.garbles) {
                    data[0] ^= 0x55;
                }
                self.stored += 1;
                self.profiles[usize::from(*profile) - 1].insert(*property, data);
            }
            _ => self.unknown.push(request.to_vec()),
        }
    }
}

impl Transport for SimulatedStreak {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        if self.gone {
            return Err(TransportError::Disconnected("unplugged".to_owned()));
        }
        assert_eq!((report.len(), report[0]), (65, 0), "a packet of 64 bytes");
        self.packets += 1;
        let number = |at: usize| usize::from(report[at]) | usize::from(report[at + 1]) << 8;
        let (length, offset) = (number(2), number(5));
        assert_eq!(offset, self.request.len(), "the parts come in order");
        let part = (length - offset).min(PART);
        self.request.extend(&report[8..8 + part]);
        assert_eq!(report[1], self.request[0], "each packet repeats the command");
        assert!(report[8 + part..].iter().all(|&byte| byte == 0));
        if self.request.len() == length {
            let request = std::mem::take(&mut self.request);
            self.carry_out(&request);
        }
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        if self.gone {
            return Err(TransportError::Disconnected("unplugged".to_owned()));
        }
        let answer = self.answers.pop_front();
        self.busy &= answer.is_none();
        Ok(answer)
    }
}
