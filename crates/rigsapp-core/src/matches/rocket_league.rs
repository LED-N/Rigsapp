//! A match of Rocket League, as the game tells it ("Stats API", made and documented by Psyonix): JSON
//! objects one after the other, on this PC only, once a file of the game's own folder asks for them.
//!
//! The game says which cars have how much boost only for the player's own, or for everybody to somebody who
//! watches: one car alone with it is the player's.

use std::time::Duration;

use serde_json::Value;

use super::{Drawn, Painting, Part, Role, bar, fading, pulse, share, text, whole};
use crate::light_show::Colour;

/// An ordinary match.
const LASTS: u32 = 300;
const GOAL: u32 = 3_000;
/// The clock pulses.
const LAST_SECONDS: u32 = 10;
/// Where the game listens, unless its file says otherwise.
pub const PORT: u16 = 49_123;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Match {
    pub time: u32,
    pub blue: u32,
    pub orange: u32,
    /// Seconds left, or played since the overtime began.
    pub clock: u32,
    pub overtime: bool,
    pub over: bool,
    /// The player's own, 0 to 100. Absent: watching, or no car now.
    pub boost: Option<u8>,
    /// The last goal, and whether the blue side scored it.
    goal: Option<(u32, bool)>,
}

impl Match {
    /// What one message changes: the match after it, or `None` once it is gone. `now`: any clock, the same
    /// for every message.
    pub fn follow(before: Option<Self>, message: &Value, now: u32) -> Option<Self> {
        // The game puts the details in a text of their own; its documentation shows an object.
        let told = &message["Data"];
        let read = told.as_str().and_then(|told| serde_json::from_str(told).ok());
        let told: &Value = read.as_ref().unwrap_or(told);
        match text(message, "Event") {
            "UpdateState" => Self::read(before.as_ref(), told, now),
            "MatchDestroyed" => None,
            _ => before,
        }
    }

    fn read(before: Option<&Self>, told: &Value, now: u32) -> Option<Self> {
        let game = &told["Game"];
        let teams = game["Teams"].as_array()?;
        let score = |team: u64| {
            teams
                .iter()
                .find(|found| found["TeamNum"].as_u64() == Some(team))
                .map_or(0, |found| whole(&found["Score"]))
        };
        let mut boosts = told["Players"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|player| player["Boost"].as_f64());
        let boost = boosts.next().filter(|_| boosts.next().is_none());
        let mut found = Self {
            time: now,
            blue: score(0),
            orange: score(1),
            clock: whole(&game["TimeSeconds"]),
            overtime: game["bOvertime"].as_bool().unwrap_or_default(),
            over: game["bHasWinner"].as_bool().unwrap_or_default(),
            boost: boost.map(|boost| boost.clamp(0.0, 100.0).round() as u8),
            goal: before.and_then(|before| before.goal),
        };
        if let Some(before) = before {
            if found.blue > before.blue {
                found.goal = Some((now, true));
            } else if found.orange > before.orange {
                found.goal = Some((now, false));
            }
        }
        Some(found)
    }

    /// A made-up end of match, 30 seconds long.
    pub fn sample(at: Duration) -> Self {
        let t = (at.as_millis() % 30_000) as u32;
        let boost = match t {
            0..6_000 => 100 - t / 75,
            6_000..9_000 => 20 + (t - 6_000) / 60,
            9_000..14_000 => 70 - (t - 9_000) / 72,
            14_000..15_000 => 100,
            _ => 100 - (t - 15_000) / 170,
        };
        Self {
            time: t,
            blue: 2 + u32::from(t >= 12_000),
            orange: 2 - u32::from(t < 4_000),
            clock: 34 - t / 1_000,
            boost: Some(boost as u8),
            goal: match t {
                0..4_000 => None,
                4_000..12_000 => Some((4_000, false)),
                _ => Some((12_000, true)),
            },
            ..Self::default()
        }
    }
}

impl Drawn for Match {
    fn time(&self) -> u32 {
        self.time
    }

    fn pulses(&self, on: &Painting) -> bool {
        on.shows(Part::Clock) && self.is_ending()
    }

    fn flash(&self, on: &Painting) -> Option<(Colour, f32)> {
        let (at, blue) = self.goal?;
        let side = if blue { Part::Blue } else { Part::Orange };
        Some((on.look.colour(side), fading(Some(at), on.now, GOAL)?))
    }

    fn key(&self, on: &Painting, Role { part, place }: Role) -> Option<Colour> {
        let colour = on.look.colour(part);
        let count = part.keys().len();
        let goals = |goals: u32| bar(colour, share(goals, count as u32), place, count);
        Some(match part {
            Part::Boost => bar(colour, share(self.boost?.into(), 100), place, count),
            Part::Blue => goals(self.blue),
            Part::Orange => goals(self.orange),
            // In overtime, no end is known: it stays lit, in gold.
            Part::Clock if self.overtime => on.look.colour_or(part, Colour([0xFF, 0xC0, 0x30])),
            Part::Clock => {
                let usual = if self.is_ending() {
                    Colour([0xFF, 0x30, 0x30])
                } else {
                    colour
                };
                let key = bar(on.look.colour_or(part, usual), share(self.clock, LASTS), place, count);
                if self.is_ending() { pulse(key, on.now) } else { key }
            }
            _ => return None,
        })
    }
}

impl Match {
    fn is_ending(&self) -> bool {
        !self.overtime && !self.over && (1..=LAST_SECONDS).contains(&self.clock)
    }
}

const RATE: &str = "PacketSendRate";
/// Messages a second: enough for the boost to move smoothly.
const WANTED_RATE: u32 = 10;
const SECTION: &str = "[TAGame.MatchStatsExporter_TA]";
/// Tells RigsApp's own change from what the user or another program had set.
const NOTE: &str = "; Turned on by RigsApp, which puts 0 back when it leaves.";

fn setting<'a>(file: &'a str, name: &str) -> Option<&'a str> {
    file.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// The game's file has it tell its matches.
pub fn speaks(file: &str) -> bool {
    setting(file, RATE)
        .and_then(|rate| rate.parse::<f32>().ok())
        .is_some_and(|rate| rate > 0.0)
}

/// The port the file names.
pub fn port(file: &str) -> u16 {
    setting(file, "Port").and_then(|port| port.parse().ok()).unwrap_or(PORT)
}

fn with_rate(file: &str, rate: Option<u32>) -> String {
    let wanted = |rate| format!("{RATE}={rate}");
    let mut lines: Vec<String> = file
        .lines()
        .filter(|line| line.trim() != NOTE)
        .map(str::to_owned)
        .collect();
    let new = match rate {
        Some(rate) => vec![NOTE.to_owned(), wanted(rate)],
        None => vec![wanted(0)],
    };
    let is_rate = |line: &String| {
        line.split_once('=')
            .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case(RATE))
    };
    if let Some(at) = lines.iter().position(is_rate) {
        lines.splice(at..=at, new);
    } else if let Some(at) = lines.iter().position(|line| line.trim().eq_ignore_ascii_case(SECTION)) {
        lines.splice(at + 1..at + 1, new);
    } else {
        lines.push(SECTION.to_owned());
        lines.extend(new);
    }
    lines.join("\r\n") + "\r\n"
}

/// The file with the matches told, everything else as it was.
pub fn turned_on(file: &str) -> String {
    if speaks(file) {
        file.to_owned()
    } else {
        with_rate(file, Some(WANTED_RATE))
    }
}

/// The file as before RigsApp; `None`: RigsApp did not change it.
pub fn turned_off(file: &str) -> Option<String> {
    file.lines()
        .any(|line| line.trim() == NOTE)
        .then(|| with_rate(file, None))
}
