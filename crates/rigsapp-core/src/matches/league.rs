//! A League of Legends match: what the game says of it, and the colour of each key.
//!
//! The game itself answers, on this PC only, to whoever asks at `127.0.0.1:2999` ("Live Client Data",
//! documented by Riot). Nothing is read in its memory, nothing is sent to it, and nothing is shown here
//! that the player does not already see. It gives no cooldown, neither the player's nor anybody else's:
//! none is guessed. No I/O here: `rigsapp_devices::league` asks, this reads the answer.
//!
//! Times are in milliseconds of the match, so that everything compares exactly.

use std::time::Duration;

use serde_json::Value;

use super::{Drawn, FLASH, LOW, OFF, Painting, Part, Role, bar, dim, health, pulse, share, text, waiting, whole};
use crate::light_show::Colour;

#[cfg(test)]
mod tests;

// Summoner's Rift, season 2026.
const FIRST_DRAGON: u32 = 5 * 60_000;
const DRAGON_BACK: u32 = 5 * 60_000;
const ELDER_BACK: u32 = 6 * 60_000;
const DRAGONS_FOR_A_SOUL: u8 = 4;
const FIRST_BARON: u32 = 20 * 60_000;
const BARON_BACK: u32 = 6 * 60_000;
const BARON_BUFF: u32 = 180_000;

/// How long the small screen says it.
pub const ANNOUNCED: u32 = 5_000;
/// A monster that has just come pulses this long.
const FRESH: u32 = 10_000;
/// A player pulses this long before coming back.
const NEARLY_BACK: u32 = 5_000;
/// The keys of a monster count this long down.
const COUNTDOWN: u32 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Element {
    Infernal,
    Mountain,
    Ocean,
    Cloud,
    Hextech,
    Chemtech,
    Elder,
}

impl Element {
    fn read(name: &str) -> Option<Self> {
        Some(match name {
            "Fire" => Self::Infernal,
            "Earth" => Self::Mountain,
            "Water" => Self::Ocean,
            "Air" => Self::Cloud,
            "Hextech" => Self::Hextech,
            "Chemtech" => Self::Chemtech,
            "Elder" => Self::Elder,
            _ => return None,
        })
    }

    fn colour(self) -> Colour {
        Colour(match self {
            Self::Infernal => [0xFF, 0x5A, 0x1A],
            Self::Mountain => [0xC8, 0x8A, 0x4A],
            Self::Ocean => [0x2A, 0xC8, 0xC0],
            Self::Cloud => [0xB8, 0xD8, 0xF0],
            Self::Hextech => [0x40, 0xA8, 0xFF],
            Self::Chemtech => [0x90, 0xE0, 0x30],
            Self::Elder => [0xE8, 0xF4, 0xFF],
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Resource {
    #[default]
    Mana,
    Energy,
    /// Rage, fury, heat…
    Other,
    /// This champion has none.
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Summoner {
    Flash,
    Ignite,
    Heal,
    Barrier,
    Exhaust,
    Ghost,
    Cleanse,
    Smite,
    Teleport,
    Snowball,
    Clarity,
    /// One this version does not know.
    #[default]
    Other,
}

impl Summoner {
    /// From the game's own name of it, the same in every language.
    fn read(name: &str) -> Self {
        [
            ("Flash", Self::Flash),
            ("SummonerDot", Self::Ignite),
            ("SummonerHeal", Self::Heal),
            ("SummonerBarrier", Self::Barrier),
            ("SummonerExhaust", Self::Exhaust),
            ("SummonerHaste", Self::Ghost),
            ("SummonerBoost", Self::Cleanse),
            ("Smite", Self::Smite),
            ("Teleport", Self::Teleport),
            ("Snowball", Self::Snowball),
            ("SummonerMana", Self::Clarity),
        ]
        .into_iter()
        .find(|(part, _)| name.contains(part))
        .map_or(Self::Other, |(_, spell)| spell)
    }

    pub fn colour(self) -> Colour {
        Colour(match self {
            Self::Flash => [0xFF, 0xD2, 0x3A],
            Self::Ignite => [0xFF, 0x4A, 0x1E],
            Self::Heal => [0x5C, 0xE6, 0x5C],
            Self::Barrier => [0xFF, 0xA8, 0x3A],
            Self::Exhaust => [0xB8, 0x8A, 0x4A],
            Self::Ghost => [0x4A, 0xA8, 0xFF],
            Self::Cleanse => [0x3A, 0xE0, 0xD0],
            Self::Smite => [0xFF, 0x7A, 0x2A],
            Self::Teleport => [0x9C, 0x5C, 0xFF],
            Self::Snowball => [0xC0, 0xE8, 0xFF],
            Self::Clarity => [0x40, 0x70, 0xFF],
            Self::Other => [0xFF, 0xE8, 0xC0],
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Player {
    pub dead: bool,
    /// Time left before they are back.
    pub back_in: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// The player killed somebody.
    Kill,
    /// `ours`: absent when the game does not say whose it is.
    Dragon {
        element: Option<Element>,
        ours: Option<bool>,
    },
    Baron {
        ours: Option<bool>,
    },
    Ace {
        ours: bool,
    },
}

/// The match, as the game last told it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Match {
    pub time: u32,
    /// Champion of the player, in the language of the game.
    pub champion: String,
    pub level: u8,
    pub health: u32,
    pub most_health: u32,
    pub resource: Resource,
    pub mana: u32,
    pub most_mana: u32,
    /// The level of each spell; 0: not learned.
    pub spells: [u8; 4],
    pub summoners: [Summoner; 2],
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub creeps: u32,
    pub gold: u32,
    /// The player, then the rest of their team.
    pub allies: Vec<Player>,
    pub enemies: Vec<Player>,
    /// How long this death lasts in all.
    pub away_for: u32,
    pub our_dragons: u8,
    pub their_dragons: u8,
    /// When the next one comes; past: it is there. Absent: this kind of match has other rules.
    pub dragon: Option<u32>,
    /// It is the Elder Dragon.
    pub elder: bool,
    pub baron: Option<u32>,
    /// The player has Baron's effect until then.
    pub baron_until: Option<u32>,
    /// The Baron the player had no effect from, or lost it by dying.
    baron_lost: Option<u32>,
    pub news: Option<(u32, News)>,
}

fn millis(value: &Value) -> u32 {
    (value.as_f64().unwrap_or_default().clamp(0.0, 1e6) * 1000.0).round() as u32
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Everybody goes by three names, and the game does not use the same one everywhere.
fn goes_by(player: &Value, name: &str) -> bool {
    !name.is_empty()
        && ["riotId", "riotIdGameName", "summonerName"]
            .iter()
            .any(|key| text(player, key) == name)
}

impl Match {
    /// `None`: no match of ours in this answer (watching somebody else's, or a game with other rules).
    /// `before`: the same match a moment ago.
    pub fn read(answer: &Value, before: Option<&Self>) -> Option<Self> {
        let active = &answer["activePlayer"];
        let mode = text(&answer["gameData"], "gameMode");
        if !active.is_object() || mode == "TFT" {
            return None;
        }
        let players = list(&answer["allPlayers"]);
        let me = ["riotId", "riotIdGameName", "summonerName"]
            .iter()
            .find_map(|key| players.iter().find(|player| goes_by(player, text(active, key))))?;
        let team = text(me, "team");
        let time = millis(&answer["gameData"]["gameTime"]);
        // An earlier time is another match.
        let before = before.filter(|before| before.time <= time);

        let state = |player: &Value| {
            let dead = player["isDead"].as_bool().unwrap_or_default();
            Player {
                dead,
                back_in: if dead { millis(&player["respawnTimer"]) } else { 0 },
            }
        };
        let mut allies = vec![state(me)];
        let mut enemies = Vec::new();
        for player in players.iter().filter(|player| !std::ptr::eq(*player, me)) {
            if text(player, "team") == team {
                allies.push(state(player));
            } else {
                enemies.push(state(player));
            }
        }

        let stats = &active["championStats"];
        let scores = &me["scores"];
        let summoner = |which: &str| Summoner::read(text(&me["summonerSpells"][which], "rawDisplayName"));
        let mut found = Self {
            time,
            champion: text(me, "championName").to_owned(),
            level: whole(&active["level"]).min(99) as u8,
            health: whole(&stats["currentHealth"]),
            most_health: whole(&stats["maxHealth"]),
            resource: match text(stats, "resourceType") {
                "MANA" => Resource::Mana,
                "ENERGY" => Resource::Energy,
                "NONE" | "" => Resource::None,
                _ => Resource::Other,
            },
            mana: whole(&stats["resourceValue"]),
            most_mana: whole(&stats["resourceMax"]),
            spells: ["Q", "W", "E", "R"].map(|spell| whole(&active["abilities"][spell]["abilityLevel"]).min(9) as u8),
            summoners: [summoner("summonerSpellOne"), summoner("summonerSpellTwo")],
            kills: whole(&scores["kills"]),
            deaths: whole(&scores["deaths"]),
            assists: whole(&scores["assists"]),
            creeps: whole(&scores["creepScore"]),
            gold: active["currentGold"].as_f64().unwrap_or_default().clamp(0.0, 1e9) as u32,
            away_for: allies[0].back_in.max(
                before
                    .filter(|before| before.is_dead())
                    .map_or(0, |before| before.away_for),
            ),
            allies,
            enemies,
            baron_lost: before.and_then(|before| before.baron_lost),
            ..Self::default()
        };
        found.follow_events(answer, me, team, players);
        Some(found)
    }

    fn follow_events(&mut self, answer: &Value, me: &Value, team: &str, players: &[Value]) {
        let ours = |event: &Value| {
            let helpers = list(&event["Assisters"]).iter().filter_map(Value::as_str);
            std::iter::once(text(event, "KillerName"))
                .chain(helpers)
                .find_map(|name| players.iter().find(|player| goes_by(player, name)))
                .map(|player| text(player, "team") == team)
        };
        let mut dragon = FIRST_DRAGON;
        let mut baron = FIRST_BARON;
        let mut our_baron = None;
        for event in list(&answer["events"]["Events"]) {
            let at = millis(&event["EventTime"]);
            let news = match text(event, "EventName") {
                "ChampionKill" if goes_by(me, text(event, "KillerName")) => News::Kill,
                "DragonKill" => {
                    let element = Element::read(text(event, "DragonType"));
                    let ours = ours(event);
                    if element != Some(Element::Elder) {
                        match ours {
                            Some(true) => self.our_dragons += 1,
                            Some(false) => self.their_dragons += 1,
                            None => {}
                        }
                    }
                    self.elder = element == Some(Element::Elder)
                        || self.our_dragons.max(self.their_dragons) >= DRAGONS_FOR_A_SOUL;
                    dragon = at + if self.elder { ELDER_BACK } else { DRAGON_BACK };
                    News::Dragon { element, ours }
                }
                "BaronKill" => {
                    baron = at + BARON_BACK;
                    let ours = ours(event);
                    our_baron = (ours == Some(true)).then_some(at);
                    News::Baron { ours }
                }
                "Ace" => News::Ace {
                    ours: text(event, "AcingTeam") == team,
                },
                _ => continue,
            };
            // An ace comes with the kill that made it, and says more.
            self.news = Some((at, news));
        }
        // The other maps and quick matches have no dragon, or bring it at another time.
        if matches!(text(&answer["gameData"], "gameMode"), "CLASSIC" | "PRACTICETOOL") {
            self.dragon = Some(dragon);
            self.baron = Some(baron);
        }
        if let Some(at) = our_baron.filter(|at| at + BARON_BUFF > self.time) {
            if self.is_dead() {
                self.baron_lost = Some(at);
            }
            if self.baron_lost != Some(at) {
                self.baron_until = Some(at + BARON_BUFF);
            }
        }
    }

    pub fn is_dead(&self) -> bool {
        self.allies.first().is_some_and(|me| me.dead)
    }

    /// What just happened, for `lasts`, and how long ago.
    pub fn latest(&self, now: u32, lasts: u32) -> Option<(u32, News)> {
        let (at, news) = self.news?;
        let ago = now.checked_sub(at)?;
        (ago < lasts).then_some((ago, news))
    }

    /// A made-up match that shows everything in 40 seconds, again and again.
    pub fn sample(at: Duration) -> Self {
        const ROUND: u32 = 40_000;
        const START: u32 = 26 * 60_000 + 10_000;
        let t = (at.as_millis() % u128::from(ROUND)) as u32;
        let time = START + t;
        let back = |from: u32, lasts: u32| Player {
            dead: (from..from + lasts).contains(&t),
            back_in: (from + lasts).saturating_sub(t),
        };
        let alive = Player::default();
        // Fights from the 4th second, dies at the 26th, is back at the 36th.
        let me = back(26_000, 10_000);
        let health = match t {
            _ if me.dead => 0,
            0..4_000 | 36_000.. => 100,
            4_000..12_000 => 100 - (t - 4_000) * 45 / 8_000,
            12_000..18_000 => 55 + (t - 12_000) * 25 / 6_000,
            _ => 80 - (t - 18_000) * 78 / 8_000,
        };
        let mana = 100 - (t / 1_500 * 6) % 80;
        let news = match t {
            8_000..20_000 => Some((START + 8_000, News::Kill)),
            20_000.. => Some((
                START + 20_000,
                News::Dragon {
                    element: Some(Element::Ocean),
                    ours: Some(true),
                },
            )),
            _ => None,
        };
        Self {
            time,
            champion: "Ahri".to_owned(),
            level: 16,
            health: health * 24,
            most_health: 2_400,
            resource: Resource::Mana,
            mana: mana * 14,
            most_mana: 1_400,
            spells: [5, 3, 5, 2],
            summoners: [Summoner::Flash, Summoner::Ignite],
            kills: 7 + u32::from(t >= 8_000),
            deaths: 2 + u32::from(t >= 26_000),
            assists: 9 + u32::from(t >= 20_000),
            creeps: 187 + t / 2_000,
            gold: 1_240 + t / 50,
            allies: vec![me, alive, back(0, 14_000), alive, alive],
            enemies: vec![alive, back(8_000, 24_000), alive, back(0, 22_000), alive],
            away_for: if me.dead { 10_000 } else { 0 },
            our_dragons: 2 + u8::from(t >= 20_000),
            their_dragons: 1,
            dragon: Some(if t < 20_000 {
                START + 9_000
            } else {
                START + 20_000 + DRAGON_BACK
            }),
            elder: false,
            baron: Some(START + 62_000),
            baron_until: None,
            baron_lost: None,
            news,
        }
    }
}

impl Drawn for Match {
    fn time(&self) -> u32 {
        self.time
    }

    fn patience(&self) -> u32 {
        // Asked twice a second. The game no longer answers, or is paused: time does not run on alone for
        // long.
        2_000
    }

    fn pulses(&self, on: &Painting) -> bool {
        let nearly = |players: &[Player]| players.iter().any(|player| player.is_nearly_back(on.since));
        let fresh = |at: Option<u32>| at.is_some_and(|at| is_fresh(at, on.now));
        (on.shows(Part::Allies) && nearly(&self.allies))
            || (on.shows(Part::Enemies) && nearly(&self.enemies))
            || (on.shows(Part::Health) && !self.is_dead() && share(self.health, self.most_health) < LOW)
            || (on.shows(Part::Dragon) && fresh(self.dragon))
            || (on.shows(Part::Baron) && fresh(self.baron))
    }

    fn flash(&self, on: &Painting) -> Option<(Colour, f32)> {
        let (ago, news) = self.latest(on.now, FLASH)?;
        let colour = match news {
            News::Kill | News::Ace { ours: true } => Part::Events.colour(),
            News::Dragon { ours: Some(false), .. } | News::Baron { ours: Some(false) } | News::Ace { ours: false } => {
                on.look.colour(Part::Enemies)
            }
            News::Dragon { element, .. } => element.map_or(on.look.colour(Part::Dragon), Element::colour),
            News::Baron { .. } => on.look.colour(Part::Baron),
        };
        Some((colour, 1.0 - ago as f32 / FLASH as f32))
    }

    fn key(&self, on: &Painting, Role { part, place }: Role) -> Option<Colour> {
        let colour = on.look.colour(part);
        let count = part.keys().len();
        Some(match part {
            Part::Allies => self.allies.get(place)?.key(colour, on),
            Part::Enemies => self.enemies.get(place)?.key(colour, on),
            Part::Health if self.is_dead() => {
                waiting(self.allies[0].back_in.saturating_sub(on.since), self.away_for, place)
            }
            Part::Health => health(on, share(self.health, self.most_health), place),
            Part::Mana => {
                let usual = match self.resource {
                    Resource::None => return None,
                    Resource::Mana => colour,
                    Resource::Energy => Colour([0xFF, 0xE0, 0x40]),
                    Resource::Other => Colour([0xFF, 0x60, 0x40]),
                };
                bar(
                    on.look.colour_or(part, usual),
                    share(self.mana, self.most_mana),
                    place,
                    count,
                )
            }
            Part::Spells => {
                // The ultimate has three levels, the others five.
                let (most, usual) = match place {
                    3 => (3, Colour([0xFF, 0xB0, 0x20])),
                    _ => (5, colour),
                };
                let colour = on.look.colour_or(part, usual);
                match self.spells[place] {
                    0 => dim(colour, OFF),
                    _ if self.is_dead() => dim(colour, 0.8),
                    level => dim(colour, 0.6 * (1.0 - share(u32::from(level), most))),
                }
            }
            Part::Summoners => {
                let colour = self.summoners[place].colour();
                if self.is_dead() { dim(colour, 0.8) } else { colour }
            }
            Part::Dragon => {
                let usual = if self.elder { Element::Elder.colour() } else { colour };
                monster(on.look.colour_or(part, usual), self.dragon?, on.now, place, count)
            }
            Part::Baron => match self.baron_until.filter(|until| *until > on.now) {
                Some(until) => bar(colour, share(until - on.now, BARON_BUFF), place, count),
                None => monster(colour, self.baron?, on.now, place, count),
            },
            _ => return None,
        })
    }
}

impl Player {
    fn is_nearly_back(self, since: u32) -> bool {
        self.dead && self.back_in.saturating_sub(since) < NEARLY_BACK
    }

    fn key(self, colour: Colour, on: &Painting) -> Colour {
        match self.dead {
            false => colour,
            true if self.is_nearly_back(on.since) => pulse(colour, on.now),
            true => dim(colour, OFF),
        }
    }
}

fn is_fresh(at: u32, now: u32) -> bool {
    (at..at.saturating_add(FRESH)).contains(&now)
}

fn monster(colour: Colour, at: u32, now: u32, place: usize, count: usize) -> Colour {
    match at.checked_sub(now).filter(|left| *left > 0) {
        None if is_fresh(at, now) => pulse(colour, now),
        None => colour,
        Some(left) => {
            let step = COUNTDOWN / count as u32;
            let lit = COUNTDOWN.saturating_sub(left).div_ceil(step) as usize;
            // Half lit: not there yet.
            dim(colour, if place < lit { 0.45 } else { OFF })
        }
    }
}
