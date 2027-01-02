//! A match being played, on a keyboard: which game it is, what the user chose to show of it, and the
//! colour of each key. What each game says and how it is shown: one file a game, below.
//!
//! Most games here tell it by themselves, to whoever asks or listens on this PC, by a means their maker made
//! for that and documents. The others are read on the screen ([`seen`]), as the player does. Nothing is read
//! in a game's memory, nothing is added to it, and nothing is
//! shown that the player does not already see. No I/O here.
//!
//! Times are in milliseconds, so that everything compares exactly.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::light_show::Colour;

pub mod counter_strike;
pub mod dota;
pub mod league;
pub mod rocket_league;
pub mod seen;

#[cfg(test)]
mod tests;

/// How long keys flash for something that just happened.
const FLASH: u32 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Game {
    League,
    CounterStrike,
    Dota,
    RocketLeague,
    Fortnite,
    Warzone,
    Apex,
    Overwatch,
    Minecraft,
}

impl Game {
    pub const ALL: [Self; 9] = [
        Self::League,
        Self::CounterStrike,
        Self::Dota,
        Self::RocketLeague,
        Self::Fortnite,
        Self::Warzone,
        Self::Apex,
        Self::Overwatch,
        Self::Minecraft,
    ];

    /// What the user types in a command.
    pub fn id(self) -> &'static str {
        match self {
            Self::League => "league",
            Self::CounterStrike => "counter-strike",
            Self::Dota => "dota",
            Self::RocketLeague => "rocket-league",
            Self::Fortnite => "fortnite",
            Self::Warzone => "warzone",
            Self::Apex => "apex",
            Self::Overwatch => "overwatch",
            Self::Minecraft => "minecraft",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::League => "League of Legends",
            Self::CounterStrike => "Counter-Strike 2",
            Self::Dota => "Dota 2",
            Self::RocketLeague => "Rocket League",
            Self::Fortnite => "Fortnite",
            Self::Warzone => "Warzone",
            Self::Apex => "Apex Legends",
            Self::Overwatch => "Overwatch",
            Self::Minecraft => "Minecraft",
        }
    }

    /// The programs that play the match.
    pub fn programs(self) -> &'static [&'static str] {
        match self {
            Self::League => &["League of Legends.exe"],
            Self::CounterStrike => &["cs2.exe"],
            Self::Dota => &["dota2.exe"],
            Self::RocketLeague => &["RocketLeague.exe"],
            Self::Fortnite => &["FortniteClient-Win64-Shipping.exe"],
            // The other Call of Duty games are this program too: the screen tells.
            Self::Warzone => &["cod.exe"],
            Self::Apex => &["r5apex_dx12.exe", "r5apex.exe"],
            Self::Overwatch => &["Overwatch.exe"],
            // Java's own programs, which play other things too: the screen tells.
            Self::Minecraft => &["javaw.exe", "java.exe", "Minecraft.Windows.exe"],
        }
    }

    pub fn of_program(program: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|game| game.is_played_by(program))
    }

    pub fn is_played_by(self, program: &str) -> bool {
        self.programs().iter().any(|known| known.eq_ignore_ascii_case(program))
    }

    /// The game speaks only once a file of its own folder says so, which Rigsapp writes when asked.
    pub fn must_be_connected(self) -> bool {
        self != Self::League && !self.is_seen()
    }

    /// The game tells nobody: its matches are read on the screen.
    pub fn is_seen(self) -> bool {
        matches!(
            self,
            Self::Fortnite | Self::Warzone | Self::Apex | Self::Overwatch | Self::Minecraft
        )
    }

    pub fn has(self, part: Part) -> bool {
        self.parts().contains(&part)
    }

    /// What it can show, in the order of the page.
    pub fn parts(self) -> &'static [Part] {
        match self {
            Self::League => &[
                Part::Health,
                Part::Mana,
                Part::Spells,
                Part::Summoners,
                Part::Allies,
                Part::Enemies,
                Part::Dragon,
                Part::Baron,
                Part::Events,
            ],
            Self::CounterStrike => &[
                Part::Health,
                Part::Armour,
                Part::Ammunition,
                Part::Grenades,
                Part::Bomb,
                Part::Events,
            ],
            Self::Dota => &[
                Part::Health,
                Part::Mana,
                Part::Abilities,
                Part::Items,
                Part::Daylight,
                Part::Events,
            ],
            Self::RocketLeague => &[Part::Boost, Part::Blue, Part::Orange, Part::Clock, Part::Events],
            Self::Fortnite | Self::Warzone | Self::Apex => &[Part::Health, Part::Shield, Part::Events],
            Self::Overwatch => &[Part::Health, Part::Events],
            Self::Minecraft => &[Part::Health, Part::Food, Part::Experience, Part::Events],
        }
    }
}

/// One thing shown on some keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Part {
    /// The row of digits, a bar. Dead: it fills until the player is back, if the game says when.
    Health,
    /// The bottom row of letters, a bar.
    Mana,
    /// The same row.
    Armour,
    /// The same row: a shield, or armour plates.
    Shield,
    /// The same row.
    Food,
    /// The function keys: the way to the next level.
    Experience,
    /// The function keys: what is left in the magazine.
    Ammunition,
    /// The six keys above the arrows, one for each kind the player carries, and the bomb.
    Grenades,
    /// The arrows, once the bomb is planted.
    Bomb,
    /// The four spells of League of Legends, by their level.
    Spells,
    /// The spells of Dota 2: lit when ready, filling up meanwhile.
    Abilities,
    /// The six keys above the arrows, as the six items are laid out in the game.
    Items,
    /// The arrows: day or night.
    Daylight,
    /// The two summoner spells, each in its own colour.
    Summoners,
    /// F1 to F5: the player, then their team. Lit: alive.
    Allies,
    /// F8 to F12.
    Enemies,
    /// The arrows: count down the last minute, then stay lit while the dragon is there.
    Dragon,
    /// The six keys above the arrows: the same for Baron; the player's own Baron effect drains there.
    Baron,
    /// The row of digits.
    Boost,
    /// The goals of each side: the two halves of the bottom row.
    Blue,
    Orange,
    /// The function keys: the time left.
    Clock,
    /// Every other key, for a moment: a kill, a goal, a dragon…
    Events,
}

impl Part {
    /// The colour Rigsapp gives it. For some, only one of theirs.
    pub fn colour(self) -> Colour {
        Colour(match self {
            Self::Health => [0x30, 0xE0, 0x60],
            Self::Mana => [0x2F, 0x6B, 0xFF],
            Self::Armour => [0x38, 0xB8, 0xFF],
            Self::Shield => [0x2E, 0x9C, 0xFF],
            Self::Food => [0xFF, 0x9A, 0x2E],
            Self::Experience => [0x9C, 0xF0, 0x3C],
            Self::Ammunition => [0xFF, 0xB8, 0x30],
            Self::Grenades => [0xF0, 0xF4, 0xFF],
            Self::Bomb => [0xFF, 0x28, 0x28],
            Self::Spells => [0xFF, 0xE8, 0xC0],
            Self::Abilities => [0x3A, 0xE0, 0xD0],
            Self::Items => [0xFF, 0xC8, 0x5A],
            Self::Daylight => [0xFF, 0xD2, 0x3A],
            Self::Summoners => [0xFF, 0xD2, 0x3A],
            Self::Allies => [0x38, 0xD0, 0xFF],
            Self::Enemies => [0xFF, 0x40, 0x40],
            Self::Dragon => [0xFF, 0x7A, 0x1A],
            Self::Baron => [0xB1, 0x4C, 0xFF],
            Self::Boost => [0xFF, 0xD2, 0x3A],
            Self::Blue => [0x18, 0x73, 0xFF],
            Self::Orange => [0xFF, 0x78, 0x10],
            Self::Clock => [0xE8, 0xF0, 0xFF],
            Self::Events => [0xFF, 0xC8, 0x3A],
        })
    }

    /// Its colour can be chosen. The others take theirs from what they show.
    pub fn has_colour(self) -> bool {
        !matches!(self, Self::Summoners | Self::Grenades | Self::Daylight | Self::Events)
    }

    /// Its keys, by their ids in the device files, in the order they fill. The ids are those of a French
    /// keyboard: `a` is where Q is on an American one.
    pub fn keys(self) -> &'static [&'static str] {
        const DIGITS: &[&str] = &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
        const BOTTOM: &[&str] = &["w", "x", "c", "v", "b", "n", "comma", "semicolon", "colon", "exclam"];
        const FUNCTIONS: &[&str] = &[
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
        ];
        const ARROWS: &[&str] = &["left", "down", "up", "right"];
        const SIX: &[&str] = &["insert", "home", "pageup", "delete", "end", "pagedown"];
        match self {
            Self::Health | Self::Boost => DIGITS,
            Self::Mana | Self::Armour | Self::Shield | Self::Food => BOTTOM,
            Self::Ammunition | Self::Clock | Self::Experience => FUNCTIONS,
            Self::Grenades | Self::Items | Self::Baron => SIX,
            Self::Bomb | Self::Daylight | Self::Dragon => ARROWS,
            Self::Spells => &["a", "z", "e", "r"],
            // R is the last: it is always the ultimate.
            Self::Abilities => &["a", "z", "e", "d", "f", "r"],
            Self::Summoners => &["d", "f"],
            Self::Allies => &["f1", "f2", "f3", "f4", "f5"],
            Self::Enemies => &["f8", "f9", "f10", "f11", "f12"],
            Self::Blue => BOTTOM.first_chunk::<5>().unwrap(),
            Self::Orange => BOTTOM.last_chunk::<5>().unwrap(),
            Self::Events => &[],
        }
    }
}

/// What a key shows: its part, and which key of that part it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Role {
    pub part: Part,
    pub place: usize,
}

impl Role {
    pub fn of(game: Game, key: &str) -> Option<Self> {
        game.parts().iter().find_map(|&part| {
            let place = part.keys().iter().position(|known| *known == key)?;
            Some(Self { part, place })
        })
    }

    /// The same for every game, as in [`Game::ALL`].
    pub fn all(key: &str) -> Roles {
        Game::ALL.map(|game| Self::of(game, key))
    }
}

pub type Roles = [Option<Role>; Game::ALL.len()];

/// What the user chose for a game, on a keyboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Look {
    /// Its matches are shown on this keyboard.
    pub on: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<Part>,
    /// Only the colours that are not Rigsapp's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colours: BTreeMap<Part, Colour>,
    /// The other keys keep the user's lighting as it is, instead of a dim one.
    #[serde(default)]
    pub keep_others: bool,
}

impl Look {
    pub fn shows(&self, part: Part) -> bool {
        !self.hidden.contains(&part)
    }

    pub fn show(&mut self, part: Part, on: bool) {
        if on {
            self.hidden.remove(&part);
        } else {
            self.hidden.insert(part);
        }
    }

    pub fn colour(&self, part: Part) -> Colour {
        self.colours.get(&part).copied().unwrap_or(part.colour())
    }

    /// The user's colour, or the one what is shown calls for.
    fn colour_or(&self, part: Part, usual: Colour) -> Colour {
        self.colours.get(&part).copied().unwrap_or(usual)
    }

    /// `None`: Rigsapp's again.
    pub fn set_colour(&mut self, part: Part, colour: Option<Colour>) {
        match colour.filter(|colour| part.has_colour() && *colour != part.colour()) {
            Some(colour) => self.colours.insert(part, colour),
            None => self.colours.remove(&part),
        };
    }
}

/// The user's choices for every game, on a keyboard. A game never touched is off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Looks(pub BTreeMap<Game, Look>);

impl Looks {
    pub fn of(&self, game: Game) -> Look {
        self.0.get(&game).cloned().unwrap_or_default()
    }

    pub fn set(&mut self, game: Game, look: Look) {
        self.0.insert(game, look);
    }

    /// The games whose matches are shown.
    pub fn on(&self) -> impl Iterator<Item = Game> {
        self.0.iter().filter(|(_, look)| look.on).map(|(game, _)| *game)
    }

    /// A keyboard that has none of these keys has nothing to show.
    pub fn fit<'a>(keys: impl IntoIterator<Item = &'a str>) -> bool {
        keys.into_iter().any(|key| Role::all(key).iter().any(Option::is_some))
    }
}

/// The match, as its game last told it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    League(Box<league::Match>),
    CounterStrike(Box<counter_strike::Match>),
    Dota(Box<dota::Match>),
    RocketLeague(Box<rocket_league::Match>),
    Seen(Box<seen::Match>),
}

impl Match {
    pub fn game(&self) -> Game {
        match self {
            Self::League(_) => Game::League,
            Self::CounterStrike(_) => Game::CounterStrike,
            Self::Dota(_) => Game::Dota,
            Self::RocketLeague(_) => Game::RocketLeague,
            Self::Seen(game) => game.game,
        }
    }

    /// A made-up match that shows everything within a minute, again and again.
    pub fn sample(game: Game, at: Duration) -> Self {
        match game {
            Game::League => Self::League(Box::new(league::Match::sample(at))),
            Game::CounterStrike => Self::CounterStrike(Box::new(counter_strike::Match::sample(at))),
            Game::Dota => Self::Dota(Box::new(dota::Match::sample(at))),
            Game::RocketLeague => Self::RocketLeague(Box::new(rocket_league::Match::sample(at))),
            _ => Self::Seen(Box::new(seen::Match::sample(game, at))),
        }
    }

    fn drawn(&self) -> &dyn Drawn {
        match self {
            Self::League(game) => &**game,
            Self::CounterStrike(game) => &**game,
            Self::Dota(game) => &**game,
            Self::RocketLeague(game) => &**game,
            Self::Seen(game) => &**game,
        }
    }
}

/// How a game shows itself.
trait Drawn {
    /// When it was told, on its own clock.
    fn time(&self) -> u32;

    /// How long that clock runs on without news.
    fn patience(&self) -> u32 {
        60_000
    }

    /// Something pulses: pictures must follow one another.
    fn pulses(&self, on: &Painting) -> bool;

    /// What the keys that show nothing do for a moment, and how strongly.
    fn flash(&self, on: &Painting) -> Option<(Colour, f32)>;

    /// The colour of a key whose part is shown; `None`: it shows nothing in this match.
    fn key(&self, on: &Painting, role: Role) -> Option<Colour>;
}

/// How much of its colour a key loses when what it shows is not there: enough is left to find it.
const OFF: f32 = 0.93;
/// The same for keys that show nothing.
const QUIET: f32 = 0.9;

fn dim(colour: Colour, by: f32) -> Colour {
    colour.toward(Colour::BLACK, by)
}

fn pulse(colour: Colour, now: u32) -> Colour {
    let turn = (now % 900) as f32 / 900.0;
    dim(colour, 0.35 - 0.35 * (turn * std::f32::consts::TAU).cos())
}

/// Key `place` of a bar of `count` keys filled to `share`.
fn bar(colour: Colour, share: f32, place: usize, count: usize) -> Colour {
    let filled = (share * count as f32 - place as f32).clamp(0.0, 1.0);
    // The last key says that something is left, however little.
    let filled = if filled > 0.0 { filled.max(0.25) } else { 0.0 };
    dim(colour, OFF * (1.0 - filled))
}

fn share(value: u32, most: u32) -> f32 {
    if most == 0 {
        0.0
    } else {
        (value as f32 / most as f32).clamp(0.0, 1.0)
    }
}

/// How much is left of a flash that began at `at` and lasts `lasts`.
fn fading(at: Option<u32>, now: u32, lasts: u32) -> Option<f32> {
    let ago = now.checked_sub(at?)?;
    if ago >= lasts {
        return None;
    }
    Some(1.0 - ago as f32 / lasts as f32)
}

/// Nearly dead: the health keys pulse.
const LOW: f32 = 0.25;

/// A key of the health row: green, then orange, then red.
fn health(on: &Painting, left: f32, place: usize) -> Colour {
    let usual = match left {
        0.5.. => Part::Health.colour(),
        LOW.. => Colour([0xFF, 0xA0, 0x20]),
        _ => Colour([0xFF, 0x28, 0x28]),
    };
    let key = bar(
        on.look.colour_or(Part::Health, usual),
        left,
        place,
        Part::Health.keys().len(),
    );
    if left < LOW { pulse(key, on.now) } else { key }
}

/// The same, dead: it fills until the player is back.
fn waiting(left: u32, all: u32, place: usize) -> Colour {
    let back = Colour([0xB8, 0xC0, 0xD0]);
    bar(back, 1.0 - share(left, all), place, Part::Health.keys().len())
}

fn whole(value: &Value) -> u32 {
    // Rounded up: 0.4 of a health point is not dead.
    value.as_f64().unwrap_or_default().clamp(0.0, 1e9).ceil() as u32
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// A match being painted, `since` it was last told.
#[derive(Debug, Clone, Copy)]
pub struct Painting<'a> {
    look: &'a Look,
    game: &'a Match,
    since: u32,
    now: u32,
}

impl<'a> Painting<'a> {
    pub fn new(look: &'a Look, game: &'a Match, since: Duration) -> Self {
        let told = game.drawn();
        let since = since.as_millis().min(u128::from(told.patience())) as u32;
        Self {
            look,
            game,
            since,
            now: told.time().saturating_add(since),
        }
    }

    pub fn game(&self) -> Game {
        self.game.game()
    }

    fn shows(&self, part: Part) -> bool {
        self.look.shows(part)
    }

    /// Something pulses or flashes: pictures must follow one another. The rest changes with what the game
    /// tells.
    pub fn moves(&self) -> bool {
        self.game.drawn().pulses(self) || self.flash().is_some()
    }

    fn flash(&self) -> Option<(Colour, f32)> {
        self.shows(Part::Events)
            .then(|| self.game.drawn().flash(self))
            .flatten()
    }

    /// The colour of a key, over what the user's own lighting shows there.
    pub fn over(&self, below: Colour, role: Option<Role>) -> Colour {
        let shown = role.filter(|role| self.shows(role.part));
        if let Some(colour) = shown.and_then(|role| self.game.drawn().key(self, role)) {
            return colour;
        }
        let below = if self.look.keep_others {
            below
        } else {
            dim(below, QUIET)
        };
        match self.flash() {
            Some((colour, share)) => below.toward(colour, share),
            None => below,
        }
    }
}
