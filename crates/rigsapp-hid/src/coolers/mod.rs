//! Liquid coolers and fan hubs on USB: how warm and how fast they are, and how fast their fans
//! and pumps must turn.
//!
//! Written from the documentation of liquidctl and OpenLinkHub (GPL: facts only, nothing
//! copied). Nothing here was tried on a real device yet, except the status of the Hydro
//! Platinum family. One file per protocol:
//!
//! - `hydro`: Corsair Hydro Platinum, Pro XT and Elite RGB coolers;
//! - `commander_pro`: Corsair Commander Pro;
//! - `corsair_hub`: Corsair Commander Core, Core XT and iCUE LINK System Hub;
//! - `kraken`: NZXT Kraken coolers;
//! - `nzxt_hub`: NZXT Smart Device, Grid+ V3, RGB & Fan Controller, Control Hub, H1 V2;
//! - `lian_li`: Lian Li UNI FAN hubs.
//!
//! **What may be sent** is a list per protocol (`allowed`), checked before every write: reading,
//! the speed of fans and pumps, and lights ([`lights`]), in the device's working memory. Firmware,
//! factory resets and the hubs' stored profiles are never touched.
//!
//! **Cooling never stops**: a fan is never asked for less than [`FAN_FLOOR`], a pump for less
//! than [`PUMP_FLOOR`], and every curve ends at full speed ([`Curve::FULL_SPEED_AT`]).

mod commander_pro;
mod corsair_hub;
pub mod discovery;
mod hydro;
mod kraken;
mod lian_li;
pub mod lights;
mod nzxt_hub;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use crate::exclusive::Exclusive;
use crate::transport::{Transport, TransportError};
pub use discovery::{Family, MODELS, Model};
pub use lights::{Afterwards, Pace, moves, single};

/// The slowest a fan is ever asked to turn, in percent.
pub const FAN_FLOOR: u8 = 20;
/// The same for a pump: too slow, it no longer moves enough heat.
pub const PUMP_FLOOR: u8 = 50;
/// What a hub that cannot be given back its own behaviour is left at.
pub const LEFT_AT: u8 = 60;

/// How long a device may take to answer.
const REPLY: Duration = Duration::from_millis(800);
/// A device also sends reports of its own accord: this many are looked at for the right one.
const LOOKED_AT: usize = 12;

/// Programs of the session take turns: these devices have one conversation at a time.
static THREADS: Mutex<()> = Mutex::new(());
const PROGRAMS: &str = r"Local\Rigsapp.Coolers";

#[derive(Debug)]
pub enum Error {
    Transport(TransportError),
    /// No answer in time.
    Silent,
    /// An answer that makes no sense.
    Unexpected(&'static str),
    /// Refused before it reached the device: not on the list of what may be sent.
    Blocked(Vec<u8>),
    /// Another program is talking to it.
    Busy(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => write!(f, "{error}"),
            Self::Silent => f.write_str("the device did not answer"),
            Self::Unexpected(what) => write!(f, "unexpected answer: {what}"),
            Self::Blocked(report) => write!(f, "refused to send {report:02X?}"),
            Self::Busy(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

/// Speeds by temperature, in between in a straight line: `(°C, percent)`, warmest last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Curve(Vec<(u8, u8)>);

impl Curve {
    /// A liquid this warm always gets full speed: the hoses and the pump suffer above 60 °C.
    pub const FULL_SPEED_AT: u8 = 59;

    /// `None`: no point, or temperatures or speeds that go down.
    pub fn new(points: &[(u8, u8)]) -> Option<Self> {
        let sorted = points.windows(2).all(|two| two[0].0 < two[1].0 && two[0].1 <= two[1].1);
        (!points.is_empty() && sorted && points.iter().all(|&(_, speed)| speed <= 100)).then(|| Self(points.to_vec()))
    }

    pub fn flat(speed: u8) -> Self {
        Self(vec![(0, speed.min(100))])
    }

    pub fn points(&self) -> &[(u8, u8)] {
        &self.0
    }

    pub fn at(&self, temperature: f32) -> f32 {
        let point = |&(t, s): &(u8, u8)| (f32::from(t), f32::from(s));
        let next = self.0.iter().position(|&(t, _)| f32::from(t) > temperature);
        match next {
            Some(0) => point(&self.0[0]).1,
            None => self.0.last().map_or(100.0, |last| point(last).1),
            Some(next) => {
                let ((t0, s0), (t1, s1)) = (point(&self.0[next - 1]), point(&self.0[next]));
                s0 + (s1 - s0) * (temperature - t0) / (t1 - t0)
            }
        }
    }

    /// For a liquid's own temperature: never below `floor`, and full speed when it is too warm.
    fn liquid(&self, temperature: u8, floor: u8) -> u8 {
        if temperature >= Self::FULL_SPEED_AT {
            return 100;
        }
        (self.at(f32::from(temperature)).round() as u8).clamp(floor, 100)
    }
}

/// How fast a fan or a pump must turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// In percent, until told otherwise.
    Speed(u8),
    /// By the temperature of the device's own liquid: only for the devices that follow it by
    /// themselves ([`Model::follows_liquid`]).
    Liquid(Curve),
}

impl Program {
    fn speed(&self, pump: bool) -> u8 {
        let speed = match self {
            Self::Speed(speed) => *speed,
            // Never asked of a device that cannot: the safe answer all the same.
            Self::Liquid(_) => 100,
        };
        speed.clamp(floor(pump), 100)
    }

    /// The curve a device that follows its liquid is given: a speed is a flat one, which still
    /// ends at full speed.
    fn curve(&self) -> Curve {
        match self {
            Self::Speed(speed) => Curve::flat(*speed),
            Self::Liquid(curve) => curve.clone(),
        }
    }
}

pub fn floor(pump: bool) -> u8 {
    if pump { PUMP_FLOOR } else { FAN_FLOOR }
}

/// A fan or a pump, as the device tells of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// Its number for [`Cooler::set`].
    pub id: u8,
    pub pump: bool,
    /// What the device calls what is plugged in, when it does.
    pub name: Option<&'static str>,
    pub rpm: Option<u16>,
    /// In percent; what it was last asked for when the device does not say.
    pub speed: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    pub liquid_c: Option<f32>,
    /// Temperature probes: number and °C.
    pub probes: Vec<(u8, f32)>,
    pub channels: Vec<Channel>,
}

/// An open cooler or hub.
pub struct Cooler<T> {
    io: T,
    model: &'static Model,
    started: bool,
    sequence: u8,
    /// What each channel was last asked for.
    asked: Vec<(u8, Program)>,
    /// `corsair_hub`: Rigsapp drives it, until [`Cooler::release`].
    driven: bool,
    /// `commander_pro`: what is plugged in, asked once.
    plugged: Vec<u8>,
    /// It takes Rigsapp's pictures (Corsair), until it loses its power.
    lit: bool,
    /// `corsair_hub`: how many lights each thing plugged in has, asked once.
    counts: Vec<usize>,
}

impl<T: Transport> Cooler<T> {
    pub fn new(io: T, model: &'static Model) -> Self {
        Self {
            io,
            model,
            started: false,
            sequence: 0,
            asked: Vec::new(),
            driven: false,
            plugged: Vec::new(),
            lit: false,
            counts: Vec::new(),
        }
    }

    pub fn model(&self) -> &'static Model {
        self.model
    }

    /// Whether [`Cooler::set`] can set it: nobody documented how for the pump of the H1 V2.
    pub fn settable(&self, channel: &Channel) -> bool {
        !(channel.pump && self.model.family == Family::NzxtH1)
    }

    /// What it measures, and how fast everything turns. Changes nothing.
    pub fn read(&mut self) -> Result<Reading, Error> {
        let _turn = turn()?;
        self.start()?;
        let mut reading = match self.model.family {
            Family::Hydro => hydro::read(self),
            Family::CommanderPro => commander_pro::read(self),
            Family::CommanderCore | Family::CommanderXt | Family::Link => corsair_hub::read(self),
            Family::KrakenX2 | Family::KrakenX3 | Family::KrakenZ | Family::Kraken2023 => kraken::read(self),
            Family::NzxtOld | Family::Nzxt | Family::NzxtHub | Family::NzxtH1 => nzxt_hub::read(self),
            Family::LianLi(_) => lian_li::read(self),
        }?;
        if reading.liquid_c.is_some_and(|c| !(1.0..=110.0).contains(&c))
            || reading.channels.iter().any(|c| c.rpm.is_some_and(|rpm| rpm > 16_000))
        {
            return Err(Error::Unexpected("impossible measures"));
        }
        reading.probes.retain(|(_, c)| (1.0..=110.0).contains(c));
        for channel in &mut reading.channels {
            if channel.speed.is_none() {
                channel.speed = self
                    .asked
                    .iter()
                    .find(|(id, _)| *id == channel.id)
                    .and_then(|(_, program)| match program {
                        Program::Speed(_) => Some(program.speed(channel.pump)),
                        Program::Liquid(_) => None,
                    });
            }
        }
        Ok(reading)
    }

    /// Asks for these speeds, and only for them. In working memory: nothing is stored.
    pub fn set(&mut self, programs: &[(u8, Program)]) -> Result<(), Error> {
        let _turn = turn()?;
        self.start()?;
        for (id, program) in programs {
            match self.asked.iter_mut().find(|(asked, _)| asked == id) {
                Some((_, asked)) => asked.clone_from(program),
                None => self.asked.push((*id, program.clone())),
            }
        }
        match self.model.family {
            Family::Hydro => hydro::set(self),
            Family::CommanderPro => commander_pro::set(self, programs),
            Family::CommanderCore | Family::CommanderXt | Family::Link => corsair_hub::set(self),
            Family::KrakenX2 | Family::KrakenX3 | Family::KrakenZ | Family::Kraken2023 => kraken::set(self, programs),
            Family::NzxtOld | Family::Nzxt | Family::NzxtHub | Family::NzxtH1 => nzxt_hub::set(self, programs),
            Family::LianLi(_) => lian_li::set(self, programs),
        }
    }

    /// Rigsapp no longer drives it: its own behaviour comes back when it has one, otherwise it
    /// is left at a speed that cools ([`Model::left`] says which).
    pub fn release(&mut self) -> Result<(), Error> {
        if self.asked.is_empty() && !self.driven {
            return Ok(());
        }
        let _turn = turn()?;
        let ids: Vec<u8> = self.asked.iter().map(|(id, _)| *id).collect();
        self.asked.clear();
        match self.model.family {
            Family::Hydro => hydro::set(self),
            Family::CommanderPro => commander_pro::set(self, &left(&ids)),
            Family::CommanderCore | Family::CommanderXt | Family::Link => corsair_hub::release(self),
            Family::KrakenX2 | Family::KrakenX3 | Family::KrakenZ | Family::Kraken2023 => {
                let programs: Vec<_> = ids.iter().map(|&id| (id, balanced(id == kraken::PUMP))).collect();
                kraken::set(self, &programs)
            }
            Family::NzxtOld | Family::Nzxt | Family::NzxtHub | Family::NzxtH1 => nzxt_hub::set(self, &left(&ids)),
            Family::LianLi(_) => lian_li::release(self, &ids),
        }
    }

    /// After the device lost its power or the PC woke up: it must be told everything again.
    pub fn forget_start(&mut self) {
        self.started = false;
        self.driven = false;
        self.lit = false;
    }

    fn start(&mut self) -> Result<(), Error> {
        if !self.started {
            match self.model.family {
                Family::KrakenX3 | Family::KrakenZ | Family::Kraken2023 => kraken::start(self)?,
                Family::NzxtOld | Family::Nzxt | Family::NzxtHub | Family::NzxtH1 => nzxt_hub::start(self)?,
                Family::CommanderPro => commander_pro::start(self)?,
                _ => {}
            }
            self.started = true;
        }
        Ok(())
    }

    /// Sends one report, if the protocol's list has it.
    fn send(&mut self, report: &[u8], allowed: fn(&[u8]) -> bool) -> Result<(), Error> {
        if !allowed(report) {
            return Err(Error::Blocked(report.to_vec()));
        }
        // What came before is not the answer.
        while self.io.read(Duration::ZERO)?.is_some() {}
        self.io.write(report)?;
        Ok(())
    }

    /// The next report that `accepts`.
    fn receive(&mut self, accepts: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Error> {
        for _ in 0..LOOKED_AT {
            let report = self.io.read(REPLY)?.ok_or(Error::Silent)?;
            if accepts(&report) {
                return Ok(report);
            }
        }
        Err(Error::Unexpected("other reports only"))
    }
}

/// Held during a conversation with one of these devices.
pub fn turn() -> Result<Exclusive, Error> {
    Exclusive::take(&THREADS, PROGRAMS, Duration::from_secs(3)).map_err(Error::Busy)
}

/// What a cooler that follows its liquid is left with.
pub fn balanced(pump: bool) -> Program {
    let points: &[(u8, u8)] = if pump {
        &[(20, 60), (35, 70), (45, 90), (55, 100)]
    } else {
        &[(20, 25), (30, 40), (40, 65), (50, 90), (55, 100)]
    };
    Program::Liquid(Curve(points.to_vec()))
}

fn left(ids: &[u8]) -> Vec<(u8, Program)> {
    ids.iter().map(|&id| (id, Program::Speed(LEFT_AT))).collect()
}

fn le(report: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*report.get(at)?, *report.get(at + 1)?]))
}

fn be(report: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*report.get(at)?, *report.get(at + 1)?]))
}

fn zeros(rest: &[u8]) -> bool {
    rest.iter().all(|&byte| byte == 0)
}
