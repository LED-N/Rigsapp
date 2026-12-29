//! A match of Counter-Strike 2, as the game reports it ("Game State Integration", made and documented by
//! Valve). Once the player is dead, the game tells of whoever they watch: that is not shown.
//!
//! The game says that the bomb is planted a moment late, on purpose: no countdown is shown.

use std::time::Duration;

use serde_json::Value;

use super::{Drawn, FLASH, LOW, Painting, Part, Role, bar, dim, fading, health, pulse, share, text, whole};
use crate::light_show::Colour;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Bomb {
    #[default]
    None,
    Planted,
    Defused,
    Exploded,
}

/// The keys of [`Part::Grenades`], in order, by the game's names, and their colours.
const CARRIED: [(&[&str], Colour); 6] = [
    (&["weapon_hegrenade"], Colour([0x50, 0xE0, 0x40])),
    (&["weapon_flashbang"], Colour([0xFF, 0xF4, 0xC8])),
    (&["weapon_smokegrenade"], Colour([0x70, 0x90, 0xB0])),
    (&["weapon_molotov", "weapon_incgrenade"], Colour([0xFF, 0x5A, 0x14])),
    (&["weapon_decoy"], Colour([0xB1, 0x4C, 0xFF])),
    (&["weapon_c4"], Colour([0xFF, 0x28, 0x28])),
];

const ROUND_FLASH: u32 = 3_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Match {
    pub time: u32,
    /// Absent: dead, or not in the round.
    pub health: Option<u8>,
    pub armour: Option<u8>,
    /// In the magazine, what it holds, and what is left besides. Absent: a knife, a grenade.
    pub ammunition: Option<(u16, u16, u16)>,
    pub reloading: bool,
    /// By the order of the keys.
    pub carried: [bool; 6],
    pub bomb: Bomb,
    pub kills: Option<u16>,
    pub deaths: Option<u16>,
    pub assists: Option<u16>,
    pub money: Option<u32>,
    /// The player's side, then the other.
    pub score: Option<(u16, u16)>,
    /// How blinded by a flashbang, how burnt: 0 to 255.
    pub blinded: u8,
    pub burning: u8,
    round_kills: u32,
    killed_at: Option<u32>,
    /// The round just ended, won or not.
    round: Option<(u32, bool)>,
    round_over: bool,
}

impl Match {
    /// `None`: the player is in the menus. `now`: any clock, the same for every report; `before`: the last
    /// report.
    pub fn read(report: &Value, before: Option<&Self>, now: u32) -> Option<Self> {
        report.pointer("/map/name")?;
        let player = report.get("player")?;
        let own = player.get("steamid") == report.pointer("/provider/steamid");
        let state = &player["state"];
        let small = |value: &Value| value.as_u64().and_then(|value| u16::try_from(value).ok());
        let alive = own && small(&state["health"]).is_some_and(|health| health > 0);
        let level = |value: &Value| whole(value).min(255) as u8;
        let stats = own.then(|| &player["match_stats"]);
        let none = serde_json::Map::new();
        let weapons = player["weapons"].as_object().filter(|_| alive).unwrap_or(&none);
        let held = weapons
            .values()
            .find(|weapon| matches!(text(weapon, "state"), "active" | "reloading"));
        let terrorists = text(player, "team") == "T";
        let (ours, theirs) = if terrorists { ("t", "ct") } else { ("ct", "t") };
        let score = |team: &str| small(&report["map"][format!("team_{team}")]["score"]);
        let round = &report["round"];
        let round_over = text(round, "phase") == "over";
        let winner = text(round, "win_team");
        let mut found = Self {
            time: now,
            health: alive.then(|| level(&state["health"]).min(100)),
            armour: alive.then(|| level(&state["armor"]).min(100)),
            ammunition: held.and_then(|weapon| {
                let magazine = small(&weapon["ammo_clip"])?;
                let holds = small(&weapon["ammo_clip_max"]).unwrap_or(magazine);
                Some((magazine, holds, small(&weapon["ammo_reserve"]).unwrap_or(0)))
            }),
            reloading: held.is_some_and(|weapon| text(weapon, "state") == "reloading"),
            carried: CARRIED.map(|(names, _)| weapons.values().any(|weapon| names.contains(&text(weapon, "name")))),
            bomb: match text(round, "bomb") {
                "planted" => Bomb::Planted,
                "defused" => Bomb::Defused,
                "exploded" => Bomb::Exploded,
                _ => Bomb::None,
            },
            kills: stats.and_then(|stats| small(&stats["kills"])),
            deaths: stats.and_then(|stats| small(&stats["deaths"])),
            assists: stats.and_then(|stats| small(&stats["assists"])),
            money: own.then(|| state["money"].as_u64()).flatten().map(|money| money as u32),
            score: score(ours).zip(score(theirs)),
            blinded: if alive { level(&state["flashed"]) } else { 0 },
            burning: if alive { level(&state["burning"]) } else { 0 },
            // While somebody else is watched, the player's own is not told.
            round_kills: match before {
                Some(before) if !own => before.round_kills,
                _ => whole(&state["round_kills"]),
            },
            killed_at: before.and_then(|before| before.killed_at),
            round: before.and_then(|before| before.round),
            round_over,
        };
        if let Some(before) = before {
            if found.round_kills > before.round_kills {
                found.killed_at = Some(now);
            }
            if round_over && !before.round_over && !winner.is_empty() {
                found.round = Some((now, winner.eq_ignore_ascii_case(ours)));
            }
        }
        Some(found)
    }

    /// A made-up round, 30 seconds long.
    pub fn sample(at: Duration) -> Self {
        let t = (at.as_millis() % 30_000) as u32;
        // Three bursts, a reload, a flashbang, the bomb, and the round is won.
        let magazine = match t {
            0..3_000 => 30,
            3_000..6_000 => 30 - (t - 3_000) / 125,
            6_000..8_500 => 6,
            8_500..15_000 => 30,
            15_000..18_000 => 30 - (t - 15_000) / 160,
            _ => 12,
        };
        let health = match t {
            0..4_000 => 100,
            4_000..5_500 => 73,
            5_500..16_000 => 46,
            _ => 21,
        };
        let since = |from: u32| (t >= from).then_some(from);
        Self {
            time: t,
            health: Some(health),
            armour: Some(if t < 4_000 { 100 } else { 82 - (t / 5_000) as u8 * 6 }),
            ammunition: Some((magazine as u16, 30, 90)),
            reloading: (6_000..8_500).contains(&t),
            carried: [true, t < 11_000, t < 2_000, true, false, false],
            bomb: match t {
                13_000..26_000 => Bomb::Planted,
                26_000.. => Bomb::Defused,
                _ => Bomb::None,
            },
            kills: Some(14 + u16::from(t >= 5_000) + u16::from(t >= 17_000)),
            deaths: Some(6),
            assists: Some(3),
            money: Some(4_150),
            score: Some((9 + u16::from(t >= 26_000), 7)),
            blinded: match t {
                11_000..13_000 => 255 - ((t - 11_000) * 255 / 2_000) as u8,
                _ => 0,
            },
            burning: 0,
            round_kills: 0,
            killed_at: since(17_000).or(since(5_000)),
            round: since(26_000).map(|at| (at, true)),
            round_over: t >= 26_000,
        }
    }
}

impl Drawn for Match {
    fn time(&self) -> u32 {
        self.time
    }

    fn pulses(&self, on: &Painting) -> bool {
        (on.shows(Part::Health) && self.health.is_some_and(|health| share(health.into(), 100) < LOW))
            || (on.shows(Part::Bomb) && self.bomb == Bomb::Planted)
            || (on.shows(Part::Ammunition) && self.is_nearly_empty())
    }

    fn flash(&self, on: &Painting) -> Option<(Colour, f32)> {
        if self.blinded > 0 {
            return Some((Colour([0xFF; 3]), f32::from(self.blinded) / 255.0));
        }
        if self.burning > 0 {
            let fire = Colour([0xFF, 0x4A, 0x0A]);
            return Some((fire, f32::from(self.burning) / 255.0));
        }
        let round = self.round.and_then(|(at, won)| {
            let colour = if won { Part::Health } else { Part::Bomb }.colour();
            Some((colour, fading(Some(at), on.now, ROUND_FLASH)?))
        });
        round.or_else(|| Some((Part::Events.colour(), fading(self.killed_at, on.now, FLASH)?)))
    }

    fn key(&self, on: &Painting, Role { part, place }: Role) -> Option<Colour> {
        let colour = on.look.colour(part);
        let count = part.keys().len();
        Some(match part {
            Part::Health => match self.health {
                Some(left) => health(on, share(left.into(), 100), place),
                None => bar(colour, 0.0, place, count),
            },
            Part::Armour => bar(colour, share(self.armour.unwrap_or(0).into(), 100), place, count),
            Part::Ammunition => {
                let (magazine, holds, _) = self.ammunition?;
                let usual = if self.is_nearly_empty() {
                    Part::Bomb.colour()
                } else {
                    colour
                };
                let key = bar(
                    on.look.colour_or(part, usual),
                    share(magazine.into(), holds.into()),
                    place,
                    count,
                );
                match () {
                    () if self.reloading => dim(key, 0.6),
                    () if self.is_nearly_empty() => pulse(key, on.now),
                    () => key,
                }
            }
            Part::Grenades => dim(CARRIED[place].1, if self.carried[place] { 0.0 } else { OFF_HERE }),
            Part::Bomb => match self.bomb {
                Bomb::None => return None,
                Bomb::Planted => pulse(colour, on.now),
                Bomb::Defused => Colour([0x38, 0xB8, 0xFF]),
                Bomb::Exploded => Colour([0xFF, 0x7A, 0x1A]),
            },
            _ => return None,
        })
    }
}

/// A grenade the player does not carry leaves its key dark.
const OFF_HERE: f32 = 0.97;

impl Match {
    fn is_nearly_empty(&self) -> bool {
        !self.reloading
            && self
                .ammunition
                .is_some_and(|(magazine, holds, _)| magazine * 5 <= holds)
    }
}
