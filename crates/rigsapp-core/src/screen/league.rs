//! The page of a League of Legends match: the score, who is alive, life, gold, the next dragon and Baron.
//! Dead: how long before being back. A dragon or Baron just fell: whose it is.

use super::canvas::width;
use super::{Canvas, HEIGHT, WIDTH};
use crate::matches::league::{ANNOUNCED, Element, Match, News, Player, Resource};

const RIGHT: i32 = WIDTH as i32 - 2;
/// The top of the last line.
const BOTTOM: i32 = HEIGHT as i32 - 8;

/// Seven points each way, one row a byte.
const DRAGON: [u8; 7] = [
    0b1000001, 0b1100011, 0b1111111, 0b1011101, 0b0111110, 0b0011100, 0b0001000,
];
const BARON: [u8; 7] = [
    0b0101010, 0b0111110, 0b1101011, 0b1111111, 0b0111110, 0b0101010, 0b1000001,
];

const COIN: [u8; 7] = [
    0b0011100, 0b0100010, 0b1001001, 0b1001001, 0b1001001, 0b0100010, 0b0011100,
];

pub(super) fn draw(canvas: &mut Canvas, game: &Match, french: bool) {
    let news = game
        .latest(game.time, ANNOUNCED)
        .and_then(|(_, news)| said(news, game, french));
    if let Some((title, whose)) = news {
        canvas.fill(0, 0, WIDTH as i32, 1);
        canvas.fill(0, HEIGHT as i32 - 1, WIDTH as i32, 1);
        if matches!(game.news, Some((_, News::Dragon { element: Some(_), .. }))) {
            canvas.centred(3, "Dragon", 1);
        }
        canvas.centred(12, &title, 2);
        canvas.centred(29, &whose, 1);
        return;
    }
    if game.is_dead() {
        let left = game.allies[0].back_in.div_ceil(1_000).to_string();
        canvas.text(2, 2, &left, 3);
        let x = 6 + width(&left, 3);
        canvas.text(x, 4, say(french, "s until", "s avant"), 1);
        canvas.text(x, 14, say(french, "you're back", "ton retour"), 1);
    } else {
        score(canvas, game);
        bar(canvas, 18, 4, share(game.health, game.most_health));
        if game.resource != Resource::None {
            bar(canvas, 24, 2, share(game.mana, game.most_mana));
        }
        let creeps = format!("{} cs", game.creeps);
        canvas.text(RIGHT - width(&creeps, 1), 19, &creeps, 1);
    }
    alive(canvas, 1, &game.allies);
    alive(canvas, 10, &game.enemies);
    match (game.dragon, game.baron) {
        (Some(dragon), Some(baron)) => {
            monster(canvas, 1, &DRAGON, dragon, game, french);
            monster(canvas, 48, &BARON, baron, game, french);
        }
        // Nothing to wait for on this map: its name says more than an empty line.
        _ => canvas.text(1, BOTTOM, &game.champion, 1),
    }
    let gold = game.gold.to_string();
    canvas.text(RIGHT - width(&gold, 1), BOTTOM, &gold, 1);
    if width(&gold, 1) <= 24 {
        picture(canvas, RIGHT - 34, &COIN);
    }
}

fn say(french: bool, english: &'static str, words: &'static str) -> &'static str {
    if french { words } else { english }
}

fn share(value: u32, most: u32) -> f32 {
    if most == 0 { 0.0 } else { value as f32 / most as f32 }
}

fn score(canvas: &mut Canvas, game: &Match) {
    let score = format!("{}/{}/{}", game.kills, game.deaths, game.assists);
    if width(&score, 2) <= 90 {
        canvas.text(1, 1, &score, 2);
    } else {
        canvas.text(1, 5, &score, 1);
    }
}

/// A square for each player: full, alive; a dot, dead.
fn alive(canvas: &mut Canvas, y: i32, players: &[Player]) {
    for (place, player) in players.iter().take(5).enumerate() {
        let x = RIGHT - 32 + 7 * place as i32;
        if player.dead {
            canvas.fill(x + 2, y + 2, 1, 1);
        } else {
            canvas.fill(x, y, 5, 5);
        }
    }
}

/// A bar over a thin line as long as it can get.
fn bar(canvas: &mut Canvas, y: i32, height: i32, share: f32) {
    const LONGEST: i32 = 84;
    let filled = (LONGEST as f32 * share.clamp(0.0, 1.0)).ceil() as i32;
    canvas.fill(1, y, filled, height);
    canvas.fill(1, y + height - 1, LONGEST, 1);
}

fn picture(canvas: &mut Canvas, x: i32, points: &[u8; 7]) {
    for (y, row) in points.iter().enumerate() {
        for column in 0..7 {
            if row >> (6 - column) & 1 == 1 {
                canvas.set(x + column, BOTTOM + y as i32, true);
            }
        }
    }
}

fn monster(canvas: &mut Canvas, x: i32, points: &[u8; 7], at: u32, game: &Match, french: bool) {
    picture(canvas, x, points);
    let when = match at.saturating_sub(game.time).div_ceil(1_000) {
        0 => say(french, "Up", "Là").to_owned(),
        left => format!("{}:{:02}", left / 60, left % 60),
    };
    canvas.text(x + 10, BOTTOM, &when, 1);
}

/// What is worth covering the page for.
fn said(news: News, game: &Match, french: bool) -> Option<(String, String)> {
    let whose = |ours: Option<bool>| match ours {
        Some(true) => say(french, "For your team", "Pour ton équipe"),
        Some(false) => say(french, "For the enemies", "Pour les ennemis"),
        None => "",
    };
    Some(match news {
        News::Dragon { element, ours } => {
            let name = match element {
                Some(Element::Elder) => say(french, "Elder", "Ancestral"),
                Some(Element::Infernal) => "Infernal",
                Some(Element::Mountain) => say(french, "Mountain", "Montagne"),
                Some(Element::Ocean) => say(french, "Ocean", "Océans"),
                Some(Element::Cloud) => say(french, "Cloud", "Nuages"),
                Some(Element::Hextech) => "Hextech",
                Some(Element::Chemtech) => "Chemtech",
                None => "Dragon",
            };
            let count = format!("{} - {}", game.our_dragons, game.their_dragons);
            (name.to_owned(), format!("{} ({count})", whose(ours)))
        }
        News::Baron { ours } => (say(french, "Baron", "Nashor").to_owned(), whose(ours).to_owned()),
        News::Kill | News::Ace { .. } => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::snapshot;
    use super::*;

    /// The four faces of the page; with `RIGSAPP_SNAPSHOTS=1`, in `target/preview/screen-league-<n>.pbm`.
    #[test]
    fn every_moment_of_a_match_fits() {
        for (n, second) in [2, 14, 21, 30].into_iter().enumerate() {
            let game = Match::sample(Duration::from_secs(second));
            let mut canvas = Canvas::default();
            draw(&mut canvas, &game, true);
            let lit = snapshot(&format!("league-{n}"), &canvas);
            assert!(lit > 150, "{second}: {lit}");
        }
    }

    #[test]
    fn long_scores_and_other_maps_still_fit() {
        let mut game = Match::sample(Duration::ZERO);
        (game.kills, game.deaths, game.assists) = (22, 18, 31);
        (game.dragon, game.baron) = (None, None);
        let mut canvas = Canvas::default();
        draw(&mut canvas, &game, false);
        // Nothing of the score runs into the squares.
        let gap = RIGHT as usize - 35;
        assert!((0..15).all(|y| !canvas.get(gap, y)));
    }
}
