//! A match of Dota 2, as the game reports it ("Game State Integration", by Valve). It tells how long the
//! player's own spells and items take to come back, unlike League of Legends.

use std::time::Duration;

use serde_json::Value;

use super::{Drawn, FLASH, LOW, OFF, Painting, Part, Role, bar, dim, fading, health, share, text, waiting, whole};
use crate::light_show::Colour;

/// A spell or an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Power {
    pub name: String,
    /// Not learned: nothing can be done with it yet.
    pub learned: bool,
    /// It works by itself.
    pub passive: bool,
    /// Not enough mana, silenced…
    pub usable: bool,
    /// How long before it is back, and how long that was at first.
    pub back_in: u32,
    pub away_for: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Match {
    pub time: u32,
    pub health: u32,
    pub most_health: u32,
    pub mana: u32,
    pub most_mana: u32,
    pub dead: bool,
    pub back_in: u32,
    pub away_for: u32,
    /// By the order of the keys.
    pub abilities: [Option<Power>; 6],
    pub items: [Option<Power>; 6],
    /// Absent: not told.
    pub day: Option<bool>,
    pub kills: Option<u16>,
    pub deaths: Option<u16>,
    pub assists: Option<u16>,
    pub gold: Option<u32>,
    pub score: Option<(u16, u16)>,
    killed_at: Option<u32>,
}

/// The last of [`Part::Abilities`].
const ULTIMATE: usize = 5;

fn power(told: &Value, before: &[Option<Power>; 6]) -> Power {
    let name = text(told, "name").to_owned();
    let back_in = whole(&told["cooldown"]) * 1_000;
    // The game says what is left, never the whole: it is the most seen since it was last ready.
    let seen = before
        .iter()
        .flatten()
        .find(|power| power.name == name)
        .map_or(0, |power| power.away_for);
    Power {
        learned: told["level"].as_u64() != Some(0),
        passive: told["passive"].as_bool().unwrap_or_default(),
        usable: told["can_cast"].as_bool().unwrap_or_default(),
        back_in,
        away_for: if back_in == 0 { 0 } else { back_in.max(seen) },
        name,
    }
}

impl Match {
    /// `None`: no match of the player's. `now`: any clock, the same for every report.
    pub fn read(report: &Value, before: Option<&Self>, now: u32) -> Option<Self> {
        report.pointer("/map/name")?;
        let (player, hero) = (&report["player"], &report["hero"]);
        // Watching a match, both are told by team instead.
        let team = player["team_name"].as_str()?;
        let (ours, theirs) = if team == "dire" {
            ("dire", "radiant")
        } else {
            ("radiant", "dire")
        };
        let small = |value: &Value| value.as_u64().and_then(|value| u16::try_from(value).ok());
        let score = |team: &str| small(&report["map"][format!("{team}_score")]);
        let never = [const { None }; 6];
        let (had, held) = before.map_or((&never, &never), |before| (&before.abilities, &before.items));

        let mut abilities = never.clone();
        let mut ordinary = 0;
        for place in 0..24 {
            let told = &report["abilities"][format!("ability{place}")];
            let name = text(told, "name");
            // What every hero has besides: a high five, a seasonal toy…
            if name.is_empty()
                || ["plus_", "seasonal_", "special_bonus"]
                    .iter()
                    .any(|not| name.starts_with(not))
            {
                continue;
            }
            if told["ultimate"].as_bool() == Some(true) {
                abilities[ULTIMATE].get_or_insert_with(|| power(told, had));
            } else if ordinary < ULTIMATE {
                abilities[ordinary] = Some(power(told, had));
                ordinary += 1;
            }
        }
        let items = std::array::from_fn(|place| {
            let told = &report["items"][format!("slot{place}")];
            let is_there = !matches!(text(told, "name"), "" | "empty");
            is_there.then(|| power(told, held))
        });

        let dead = hero["alive"].as_bool() == Some(false);
        let back_in = if dead {
            whole(&hero["respawn_seconds"]) * 1_000
        } else {
            0
        };
        let kills = small(&player["kills"]);
        let killed = before
            .and_then(|before| before.kills)
            .zip(kills)
            .is_some_and(|(before, now)| now > before);
        Some(Self {
            time: now,
            health: whole(&hero["health"]),
            most_health: whole(&hero["max_health"]),
            mana: whole(&hero["mana"]),
            most_mana: whole(&hero["max_mana"]),
            dead,
            back_in,
            away_for: back_in.max(
                before
                    .filter(|before| before.dead && dead)
                    .map_or(0, |before| before.away_for),
            ),
            abilities,
            items,
            day: report["map"]["daytime"]
                .as_bool()
                .map(|day| day && report["map"]["nightstalker_night"].as_bool() != Some(true)),
            kills,
            deaths: small(&player["deaths"]),
            assists: small(&player["assists"]),
            gold: player["gold"].as_u64().map(|gold| gold as u32),
            score: score(ours).zip(score(theirs)),
            killed_at: if killed {
                Some(now)
            } else {
                before.and_then(|before| before.killed_at)
            },
        })
    }

    pub fn health_percent(&self) -> u8 {
        (share(self.health, self.most_health) * 100.0).ceil() as u8
    }

    /// A made-up fight, 40 seconds long.
    pub fn sample(at: Duration) -> Self {
        let t = (at.as_millis() % 40_000) as u32;
        let ready = |name: &str| Power {
            name: name.to_owned(),
            learned: true,
            usable: true,
            ..Power::default()
        };
        // Used at `from`, back `lasts` later.
        let used = |name: &str, from: u32, lasts: u32| {
            let back_in = if t >= from { (from + lasts).saturating_sub(t) } else { 0 };
            Some(Power {
                back_in,
                away_for: if back_in == 0 { 0 } else { lasts },
                ..ready(name)
            })
        };
        let dead = (28_000..37_000).contains(&t);
        let health = match t {
            _ if dead => 0,
            0..5_000 | 37_000.. => 2_100,
            5_000..12_000 => 2_100 - (t - 5_000) / 8,
            12_000..20_000 => 1_225 + (t - 12_000) / 20,
            _ => 1_625 - (t - 20_000) / 5,
        };
        Self {
            time: t,
            health,
            most_health: 2_100,
            mana: 1_000 - t / 60,
            most_mana: 1_100,
            dead,
            back_in: if dead { 37_000 - t } else { 0 },
            away_for: if dead { 9_000 } else { 0 },
            abilities: [
                used("first", 4_000, 9_000),
                used("second", 7_000, 14_000),
                Some(Power {
                    passive: true,
                    usable: false,
                    ..ready("third")
                }),
                None,
                None,
                used("last", 10_000, 28_000),
            ],
            items: [
                used("item_blink", 6_000, 15_000),
                Some(Power {
                    passive: true,
                    usable: false,
                    ..ready("item_power_treads")
                }),
                used("item_black_king_bar", 9_000, 30_000),
                Some(ready("item_magic_wand")),
                None,
                None,
            ],
            day: Some(t < 24_000),
            kills: Some(6 + u16::from(t >= 14_000)),
            deaths: Some(3 + u16::from(t >= 28_000)),
            assists: Some(12),
            gold: Some(2_340 + t / 200),
            score: Some((31 + u16::from(t >= 14_000), 27)),
            killed_at: (t >= 14_000).then_some(14_000),
        }
    }

    fn power(&self, on: &Painting, colour: Colour, power: &Power) -> Colour {
        match power.back_in.saturating_sub(on.since) {
            _ if !power.learned => dim(colour, OFF),
            _ if self.dead => dim(colour, 0.85),
            0 if power.passive => dim(colour, 0.5),
            // Ready, but not now: no mana, silenced…
            0 if !power.usable && power.back_in == 0 => dim(colour, 0.75),
            0 => colour,
            // Red at first, turning to its own colour, half lit until it is there.
            left => {
                let done = 1.0 - share(left, power.away_for);
                dim(COMING_BACK.toward(colour, done), 0.88 - 0.4 * done)
            }
        }
    }
}

const COMING_BACK: Colour = Colour([0xFF, 0x30, 0x20]);

impl Drawn for Match {
    fn time(&self) -> u32 {
        self.time
    }

    fn pulses(&self, on: &Painting) -> bool {
        on.shows(Part::Health) && !self.dead && share(self.health, self.most_health) < LOW
    }

    fn flash(&self, on: &Painting) -> Option<(Colour, f32)> {
        Some((Part::Events.colour(), fading(self.killed_at, on.now, FLASH)?))
    }

    fn key(&self, on: &Painting, Role { part, place }: Role) -> Option<Colour> {
        let colour = on.look.colour(part);
        Some(match part {
            Part::Health if self.dead => waiting(self.back_in.saturating_sub(on.since), self.away_for, place),
            Part::Health => health(on, share(self.health, self.most_health), place),
            Part::Mana => bar(colour, share(self.mana, self.most_mana), place, part.keys().len()),
            Part::Abilities => {
                let usual = if place == ULTIMATE { ULTIMATE_COLOUR } else { colour };
                self.power(on, on.look.colour_or(part, usual), self.abilities[place].as_ref()?)
            }
            Part::Items => match &self.items[place] {
                Some(item) => self.power(on, colour, item),
                None => dim(colour, 0.97),
            },
            Part::Daylight => match self.day? {
                true => colour,
                false => Colour([0x40, 0x38, 0xC0]),
            },
            _ => return None,
        })
    }
}

const ULTIMATE_COLOUR: Colour = Colour([0xFF, 0xB0, 0x20]);
