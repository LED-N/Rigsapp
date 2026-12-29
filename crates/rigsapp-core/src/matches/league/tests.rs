use serde_json::json;

use super::*;
use crate::matches::{self, Game, Look};

const BELOW: Colour = Colour([100, 100, 100]);

fn player(name: &str, team: &str, back: Option<f64>) -> Value {
    json!({
        "championName": "Ahri", "isDead": back.is_some(), "respawnTimer": back.unwrap_or(0.0), "team": team,
        "riotId": format!("{name}#EUW"), "riotIdGameName": name, "summonerName": format!("{name}#EUW"),
        "scores": {"kills": 3, "deaths": 1, "assists": 4, "creepScore": 120},
        "summonerSpells": {
            "summonerSpellOne": {"displayName": "Saut éclair", "rawDisplayName": "GeneratedTip_SummonerSpell_SummonerFlash_DisplayName"},
            "summonerSpellTwo": {"displayName": "Embrasement", "rawDisplayName": "GeneratedTip_SummonerSpell_SummonerDot_DisplayName"}
        }
    })
}

fn answer(seconds: f64, back: Option<f64>, events: Value) -> Value {
    json!({
        "activePlayer": {
            "abilities": {"Passive": {}, "Q": {"abilityLevel": 5}, "W": {"abilityLevel": 1}, "E": {"abilityLevel": 0}, "R": {"abilityLevel": 2}},
            "championStats": {"currentHealth": 450.2, "maxHealth": 1000.0, "resourceType": "MANA", "resourceValue": 200.0, "resourceMax": 400.0},
            "currentGold": 812.7, "level": 11, "riotId": "Moi#EUW", "riotIdGameName": "Moi", "summonerName": "Moi#EUW"
        },
        "allPlayers": [
            player("Autre", "ORDER", None), player("Moi", "ORDER", back),
            player("Eux", "CHAOS", Some(3.0)), player("Elles", "CHAOS", None)
        ],
        "events": {"Events": events},
        "gameData": {"gameMode": "CLASSIC", "gameTime": seconds, "mapNumber": 11}
    })
}

fn dragon(at: f64, kind: &str, killer: &str) -> Value {
    json!({"EventName": "DragonKill", "EventTime": at, "DragonType": kind, "KillerName": killer, "Assisters": []})
}

fn key(game: &Match, settings: &Look, id: &str) -> Colour {
    let game = matches::Match::League(Box::new(game.clone()));
    Painting::new(settings, &game, Duration::ZERO).over(BELOW, Role::of(Game::League, id))
}

#[test]
fn reads_what_the_game_says() {
    let game = Match::read(&answer(100.0, None, json!([])), None).unwrap();
    assert_eq!((game.time, game.health, game.most_health), (100_000, 451, 1000));
    assert_eq!((game.kills, game.deaths, game.assists, game.creeps), (3, 1, 4, 120));
    assert_eq!((game.gold, game.level, game.spells), (812, 11, [5, 1, 0, 2]));
    assert_eq!(game.summoners, [Summoner::Flash, Summoner::Ignite]);
    assert_eq!((game.allies.len(), game.enemies.len()), (2, 2));
    assert_eq!(
        game.enemies[0],
        Player {
            dead: true,
            back_in: 3_000
        }
    );
    assert_eq!((game.dragon, game.baron), (Some(300_000), Some(1_200_000)));
}

#[test]
fn a_match_that_is_not_the_users_or_has_other_rules() {
    let mut watched = answer(100.0, None, json!([]));
    watched["activePlayer"] = json!({"error": "Spectator mode doesn't currently support this feature"});
    assert_eq!(Match::read(&watched, None), None);
    assert_eq!(Match::read(&json!({}), None), None);
    let mut quick = answer(100.0, None, json!([]));
    quick["gameData"]["gameMode"] = json!("ARAM");
    let quick = Match::read(&quick, None).unwrap();
    assert_eq!((quick.dragon, quick.baron), (None, None));
    // The arrows then stay the user's.
    let keep = Look {
        keep_others: true,
        ..Look::default()
    };
    assert_eq!(key(&quick, &keep, "left"), BELOW);
}

#[test]
fn dragons_come_back_and_the_fourth_calls_the_elder() {
    let mut events = vec![
        dragon(310.0, "Fire", "Moi"),
        dragon(620.0, "Air", "Eux"),
        dragon(930.0, "Water", "Autre"),
        dragon(1240.0, "Water", "Moi"),
    ];
    let game = Match::read(&answer(1250.0, None, json!(events)), None).unwrap();
    assert_eq!((game.our_dragons, game.their_dragons, game.elder), (3, 1, false));
    assert_eq!(game.dragon, Some(1_540_000));
    events.push(dragon(1550.0, "Water", "Autre"));
    let game = Match::read(&answer(1551.0, None, json!(events)), None).unwrap();
    assert_eq!((game.our_dragons, game.elder, game.dragon), (4, true, Some(1_910_000)));
    assert!(matches!(
        game.news,
        Some((1_550_000, News::Dragon { ours: Some(true), .. }))
    ));
    events.push(dragon(1920.0, "Elder", "Eux"));
    let game = Match::read(&answer(1921.0, None, json!(events)), None).unwrap();
    assert_eq!((game.our_dragons, game.their_dragons), (4, 1));
    assert_eq!((game.elder, game.dragon), (true, Some(2_280_000)));
}

#[test]
fn barons_effect_ends_with_the_time_or_a_death() {
    let events = json!([{"EventName": "BaronKill", "EventTime": 1300.0, "KillerName": "Autre", "Assisters": []}]);
    let first = Match::read(&answer(1301.0, None, events.clone()), None).unwrap();
    assert_eq!((first.baron, first.baron_until), (Some(1_660_000), Some(1_480_000)));
    let dead = Match::read(&answer(1320.0, Some(20.0), events.clone()), Some(&first)).unwrap();
    assert_eq!(dead.baron_until, None);
    let back = Match::read(&answer(1345.0, None, events.clone()), Some(&dead)).unwrap();
    assert_eq!(back.baron_until, None);
    assert_eq!(
        Match::read(&answer(1481.0, None, events), Some(&first))
            .unwrap()
            .baron_until,
        None
    );
}

#[test]
fn a_death_fills_the_health_row_until_the_return() {
    let settings = Look::default();
    let first = Match::read(&answer(600.0, Some(20.0), json!([])), None).unwrap();
    let half = Match::read(&answer(610.0, Some(10.0), json!([])), Some(&first)).unwrap();
    assert_eq!(half.away_for, 20_000);
    let lit = |id| key(&half, &settings, id).0[1] > 150;
    assert_eq!(["1", "5", "6", "0"].map(lit), [true, true, false, false]);
}

#[test]
fn bars_monsters_and_players_on_their_keys() {
    let settings = Look::default();
    let game = Match::read(&answer(275.0, None, json!([])), None).unwrap();
    // 45 % of life: orange, four keys and a half.
    assert_eq!(key(&game, &settings, "4"), Colour([0xFF, 0xA0, 0x20]));
    assert!(key(&game, &settings, "6").0[0] < 30);
    // The dragon in 25 seconds: three arrows of four.
    let lit = |id| key(&game, &settings, id).0[0] > 100;
    assert_eq!(["left", "down", "up", "right"].map(lit), [true, true, true, false]);
    assert_eq!(key(&game, &settings, "f1"), Part::Allies.colour());
    assert_eq!(key(&game, &settings, "f9"), Part::Enemies.colour());
    // Three seconds before coming back: it pulses, so pictures follow one another.
    let told = matches::Match::League(Box::new(game.clone()));
    assert!(Painting::new(&settings, &told, Duration::ZERO).moves());
    // No third player: the key is the user's, dim.
    assert_eq!(key(&game, &settings, "f3"), Colour([10, 10, 10]));
}

#[test]
fn what_is_hidden_or_coloured_by_the_user() {
    let game = Match::read(&answer(100.0, None, json!([])), None).unwrap();
    let mut settings = Look {
        keep_others: true,
        ..Look::default()
    };
    settings.show(Part::Mana, false);
    settings.set_colour(Part::Health, Some(Colour([1, 2, 3])));
    settings.set_colour(Part::Summoners, Some(Colour([1, 2, 3])));
    settings.set_colour(Part::Allies, Some(Part::Allies.colour()));
    assert_eq!(settings.colours.len(), 1);
    assert_eq!(key(&game, &settings, "w"), BELOW);
    assert_eq!(key(&game, &settings, "1"), Colour([1, 2, 3]));
    assert_eq!(key(&game, &settings, "d"), Summoner::Flash.colour());
    let text = serde_json::to_string(&settings).unwrap();
    assert_eq!(serde_json::from_str::<Look>(&text).unwrap(), settings, "{text}");
}
