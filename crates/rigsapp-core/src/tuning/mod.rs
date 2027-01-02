//! What could be tuned in a PC, and how far: the graphics card, the processor and the memory.
//! No I/O, and nothing is ever set from here: a [`Pc`] goes in, a [`Plan`] comes out, with the
//! reasons and the dangers in plain words ([`words`]).
//!
//! The parts are judged together ([`brain`]): a hot processor holds the card back, a card that
//! waits for the processor is left alone, a power supply too small stops every increase…
//!
//! Careful on purpose:
//! - a voltage is never raised;
//! - what is proposed stays far below what reviews reached with the same family, and within what
//!   the card's own driver allows;
//! - a part that is not known, or known to fail, is left as it is;
//! - what was not measured counts as a reason to go less far.
//!
//! The models are those sold for desktops since 2016, as of January 2027.

pub mod board;
pub mod brain;
pub mod cards;
pub mod examples;
pub mod memory;
pub mod processors;
pub mod words;

pub use brain::advise;

/// What is known of a PC. Whatever could not be read stays empty: it is never guessed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pc {
    /// As Windows has it: "Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz".
    pub processor: String,
    pub board: String,
    pub laptop: Option<bool>,
    pub cards: Vec<Card>,
    pub memory: Vec<memory::Module>,
    /// What is written on the power supply, in watts: only the user can say it.
    pub supply: Option<u32>,
    pub in_game: InGame,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Card {
    pub name: String,
    /// In watts.
    pub power: Option<Power>,
    /// What its driver lets be added to the chip's speed, in MHz: least and most.
    pub core: Option<(i32, i32)>,
    /// The same for its memory, in MT/s.
    pub memory: Option<(i32, i32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Power {
    pub least: u32,
    pub usual: u32,
    pub most: u32,
}

/// Measured while a game was running, never at rest.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InGame {
    /// How busy the card was on average, in percent.
    pub card_busy: Option<u32>,
    /// The warmest it got, in °C.
    pub card_c: Option<f32>,
    pub processor_c: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Which part holds the games back.
    pub balance: Balance,
    /// The power supply this PC should have, in watts, with some margin.
    pub supply_needed: Option<u32>,
    /// In the order to do them, one at a time.
    pub advice: Vec<Advice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Balance {
    Card,
    Processor,
    Even,
    NotMeasured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Memory,
    Card,
    Processor,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Advice {
    pub part: Part,
    pub name: String,
    pub verdict: Verdict,
    /// Empty when there is nothing to do.
    pub settings: Vec<Setting>,
    pub reasons: Vec<words::Reason>,
    pub warnings: Vec<words::Warning>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A little faster, from Windows.
    Faster,
    /// Less heat and noise, for about the same speed.
    Calmer,
    /// To do by the user in the BIOS.
    InBios,
    /// From Windows with the optional driver (PawnIO), or in the BIOS.
    NeedsDriver,
    /// Better left as it is; the reasons say why.
    Leave,
    /// Not known well enough to advise anything.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// Added to the speed of the card's chip, in MHz.
    CardCore,
    /// Added to the speed of the card's memory, in MT/s.
    CardMemory,
    /// The card's power limit, in watts.
    CardPower,
    /// Added to the voltage of the card's chip, in mV: always negative.
    CardVoltage,
    /// The speed of the PC's memory, in MT/s.
    MemorySpeed,
    /// Added to the processor's speed when every core works, in MHz.
    AllCores,
    /// AMD's Curve Optimizer, the same for every core: always negative.
    Curve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    pub what: What,
    pub from: Option<i32>,
    pub to: i32,
}

impl Setting {
    /// What to try one after the other on the way, each tested before the next; the last one is
    /// [`Self::to`]. Memory goes there at once: its profile is all or nothing.
    pub fn steps(&self) -> Vec<i32> {
        let Some(from) = self.from.filter(|_| self.what != What::MemorySpeed) else {
            return vec![self.to];
        };
        // How far one step goes, and the figures it stops on.
        let (size, round) = match self.what {
            What::CardCore => (15, 5),
            What::CardMemory => (100, 50),
            What::CardPower | What::MemorySpeed => (10, 1),
            What::CardVoltage => (10, 5),
            What::AllCores => (100, 100),
            What::Curve => (5, 1),
        };
        let way = self.to - from;
        // Never more than four tries: nobody does ten of them.
        let count = (way.abs() + size - 1).div_euclid(size).clamp(1, 4);
        let mut steps: Vec<i32> = (1..count)
            .map(|step| from + way * step / count / round * round)
            .collect();
        steps.retain(|step| *step != from);
        steps.push(self.to);
        steps.dedup();
        steps
    }
}
