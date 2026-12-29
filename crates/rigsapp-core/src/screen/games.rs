//! The page of a match of any game but League of Legends. That of League of Legends has a file
//! of its own.

use super::canvas::{shortened, width};
use super::{Canvas, HEIGHT, ROOM, WIDTH};
use crate::matches::counter_strike::{self, Bomb};
use crate::matches::seen::{self, Seen};
use crate::matches::{Game, Part, dota, rocket_league};

const RIGHT: i32 = WIDTH as i32 - 2;
/// The top of the last line.
const BOTTOM: i32 = HEIGHT as i32 - 9;

fn say(french: bool, english: &'static str, words: &'static str) -> &'static str {
    if french { words } else { english }
}

/// Life: large, with its gauge.
fn life(canvas: &mut Canvas, percent: u8) {
    canvas.fill(4, 5, 3, 9);
    canvas.fill(1, 8, 9, 3);
    canvas.text(14, 3, &percent.to_string(), 2);
    canvas.gauge(1, 20, 54, 6, f32::from(percent) / 100.0);
}

fn score(canvas: &mut Canvas, score: Option<(u16, u16)>) {
    if let Some((ours, theirs)) = score {
        let score = format!("{ours}-{theirs}");
        canvas.text(RIGHT - width(&score, 1), 21, &score, 1);
    }
}

/// Kills, deaths and assists.
fn tally(kills: Option<u16>, deaths: Option<u16>, assists: Option<u16>) -> Option<String> {
    let (kills, deaths) = kills.zip(deaths)?;
    Some(match assists {
        Some(assists) => format!("{kills}/{deaths}/{assists}"),
        None => format!("{kills}/{deaths}"),
    })
}

fn last_line(canvas: &mut Canvas, notes: impl IntoIterator<Item = Option<String>>) {
    let notes: Vec<_> = notes.into_iter().flatten().collect();
    canvas.text(1, BOTTOM, &shortened(&notes.join("  "), 1, ROOM), 1);
}

pub(super) fn counter_strike(canvas: &mut Canvas, game: &counter_strike::Match, french: bool) {
    if let Some(health) = game.health {
        life(canvas, health);
    }
    if let Some((magazine, _, left)) = game.ammunition {
        let left = format!("/{left}");
        let x = RIGHT - width(&left, 1);
        canvas.text(x, 10, &left, 1);
        let magazine = magazine.to_string();
        canvas.text(x - 3 - width(&magazine, 2), 3, &magazine, 2);
    }
    score(canvas, game.score);
    let bomb = match game.bomb {
        Bomb::None => None,
        Bomb::Planted => Some(say(french, "Bomb planted", "Bombe posée")),
        Bomb::Defused => Some(say(french, "Bomb defused", "Bombe désamorcée")),
        Bomb::Exploded => Some(say(french, "Bomb exploded", "Bombe explosée")),
    };
    if let Some(bomb) = bomb {
        return last_line(canvas, [Some(bomb.to_owned())]);
    }
    last_line(
        canvas,
        [
            game.armour.map(|armour| format!("Arm. {armour}")),
            tally(game.kills, game.deaths, game.assists),
            game.money.map(|money| format!("${money}")),
        ],
    );
}

pub(super) fn dota(canvas: &mut Canvas, game: &dota::Match, french: bool) {
    if game.dead {
        let left = game.back_in.div_ceil(1_000).to_string();
        canvas.text(2, 2, &left, 3);
        let x = 6 + width(&left, 3);
        canvas.text(x, 4, say(french, "s until", "s avant"), 1);
        canvas.text(x, 14, say(french, "you're back", "ton retour"), 1);
    } else {
        life(canvas, game.health_percent());
    }
    score(canvas, game.score);
    last_line(
        canvas,
        [
            tally(game.kills, game.deaths, game.assists),
            game.gold.map(|gold| format!("{} {gold}", say(french, "Gold", "Or"))),
        ],
    );
}

pub(super) fn rocket_league(canvas: &mut Canvas, game: &rocket_league::Match, french: bool) {
    // The two sides' goals, large, the time between them.
    let (blue, orange) = (game.blue.to_string(), game.orange.to_string());
    canvas.text(2, 2, &blue, 3);
    canvas.text(RIGHT - width(&orange, 3), 2, &orange, 3);
    let time = format!("{}:{:02}", game.clock / 60, game.clock % 60);
    let time = if game.overtime { format!("+{time}") } else { time };
    canvas.centred(if game.overtime { 2 } else { 6 }, &time, 2);
    if game.overtime {
        canvas.centred(18, say(french, "Overtime", "Prolongation"), 1);
    }
    if let Some(boost) = game.boost {
        canvas.text(1, BOTTOM, "Boost", 1);
        let left = boost.to_string();
        canvas.text(RIGHT - width(&left, 1), BOTTOM, &left, 1);
        canvas.gauge(34, BOTTOM - 1, 70, 9, f32::from(boost) / 100.0);
    }
}

/// What was read on the game's screen.
pub(super) fn seen(canvas: &mut Canvas, game: &seen::Match, french: bool) {
    let Seen {
        health,
        shield,
        food,
        experience,
    } = game.seen;
    if !game.game.has(Part::Food) {
        let whole = WIDTH as i32 - 2;
        let Some(shield) = shield else {
            // Alone: as large as it can be.
            canvas.centred(3, &format!("+{health}"), 3);
            canvas.gauge(1, 29, whole, 9, f32::from(health) / 100.0);
            return;
        };
        let words = match game.game {
            Game::Warzone => say(french, "Plates", "Plaques"),
            _ => say(french, "Shield", "Bouclier"),
        };
        for (y, words, percent) in [(0, say(french, "Health", "Vie"), health), (21, words, shield)] {
            canvas.text(1, y + 2, words, 1);
            let percent_words = percent.to_string();
            canvas.text(WIDTH as i32 - 1 - width(&percent_words, 1), y + 2, &percent_words, 1);
            canvas.gauge(1, y + 11, whole, 7, f32::from(percent) / 100.0);
        }
        return;
    }
    life(canvas, health);
    let mut line = |y: i32, words: &str, percent: Option<u8>| {
        if let Some(percent) = percent {
            canvas.text(62, y, words, 1);
            canvas.gauge(62, y + 9, WIDTH as i32 - 64, 6, f32::from(percent) / 100.0);
        }
    };
    line(2, say(french, "Hunger", "Faim"), food);
    line(21, say(french, "Level", "Niveau"), experience);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::{Facts, Page, snapshot};
    use crate::matches::{Game, Match};

    /// The faces of the pages; with `RIGSAPP_SNAPSHOTS=1`, in `target/preview/screen-<game>-<n>.pbm`.
    #[test]
    fn every_moment_of_a_match_fits() {
        for (game, seconds) in [
            (Game::CounterStrike, [4, 14]),
            (Game::Dota, [8, 31]),
            (Game::RocketLeague, [3, 13]),
            (Game::Fortnite, [5, 20]),
            (Game::Warzone, [5, 20]),
            (Game::Overwatch, [5, 13]),
            (Game::Minecraft, [5, 13]),
        ] {
            for (n, second) in seconds.into_iter().enumerate() {
                let mut told = Match::sample(game, Duration::from_secs(second));
                if let (Match::RocketLeague(told), 1) = (&mut told, n) {
                    (told.overtime, told.clock) = (true, 83);
                }
                let facts = Facts {
                    game: Some(told),
                    french: true,
                    ..Facts::default()
                };
                let lit = snapshot(&format!("{game:?}-{n}"), &Page::Game.draw(&facts));
                assert!(lit > 150, "{game:?} {second}: {lit}");
            }
        }
    }
}
