use serde_json::json;

use super::*;
use crate::light_show::{Moment, Point, Show, Stage};

const BELOW: Colour = Colour([100, 100, 100]);
const DARK: Colour = Colour([10, 10, 10]);

fn key(game: &Match, look: &Look, id: &str) -> Colour {
    Painting::new(look, game, Duration::ZERO).over(BELOW, Role::of(game.game(), id))
}

fn bright(colour: Colour) -> bool {
    colour.0.iter().any(|part| *part > 120)
}

#[test]
fn no_key_has_two_roles_in_a_game() {
    let db = crate::device_db::DeviceDb::builtin().unwrap();
    let apex = db.find_id("apex").unwrap();
    for game in Game::ALL {
        let mut seen = BTreeSet::new();
        for key in game.parts().iter().flat_map(|part| part.keys()) {
            assert!(seen.insert(key), "{game:?}: {key}");
            assert!(apex.keys.iter().any(|known| known.id == *key), "{key}");
        }
    }
    for (place, game) in Game::ALL.into_iter().enumerate() {
        assert_eq!(game as usize, place);
        for program in game.programs() {
            assert_eq!(Game::of_program(&program.to_uppercase()), Some(game));
        }
    }
}

#[test]
fn a_match_goes_over_the_users_lighting_only_while_there_is_one() {
    let keys = ["1", "space"].map(|id| (id, Point { x: 0.0, y: 0.0 }, BELOW));
    let stage = Stage::new(keys, &Show::default());
    assert_eq!(stage.frame(&Moment::default()), [BELOW, BELOW]);
    let look = Look::default();
    for (game, first) in [
        (Game::League, Part::Health),
        (Game::CounterStrike, Part::Health),
        (Game::Dota, Part::Health),
        (Game::RocketLeague, Part::Boost),
        (Game::Minecraft, Part::Health),
    ] {
        let told = Match::sample(game, Duration::ZERO);
        let moment = Moment {
            game: Some(Painting::new(&look, &told, Duration::ZERO)),
            ..Moment::default()
        };
        assert_eq!(stage.frame(&moment), [first.colour(), DARK], "{game:?}");
    }
}

#[test]
fn every_moment_of_the_samples_can_be_painted() {
    let look = Look::default();
    for game in Game::ALL {
        let mut moved = false;
        for tenth in 0..400 {
            let told = Match::sample(game, Duration::from_millis(tenth * 100));
            let painting = Painting::new(&look, &told, Duration::from_millis(250));
            moved |= painting.moves();
            for part in game.parts() {
                for key in part.keys() {
                    painting.over(BELOW, Role::of(game, key));
                }
            }
        }
        assert!(moved, "{game:?}");
    }
}

#[test]
fn the_choices_go_into_a_file_and_back() {
    let mut looks = Looks::default();
    let mut look = Look {
        on: true,
        ..Look::default()
    };
    look.show(Part::Bomb, false);
    look.set_colour(Part::Armour, Some(Colour([1, 2, 3])));
    looks.set(Game::CounterStrike, look);
    looks.set(Game::Dota, Look::default());
    assert_eq!(looks.on().collect::<Vec<_>>(), [Game::CounterStrike]);
    let text = serde_json::to_string(&looks).unwrap();
    assert_eq!(serde_json::from_str::<Looks>(&text).unwrap(), looks, "{text}");
}

fn round(health: u32, kills: u32, round: Value) -> Value {
    json!({
        "provider": {"appid": 730, "steamid": "1"},
        "map": {"name": "de_mirage", "team_ct": {"score": 7}, "team_t": {"score": 9}},
        "round": round,
        "player": {
            "steamid": "1", "team": "T",
            "state": {"health": health, "armor": 50, "money": 4150, "flashed": 0, "burning": 0, "round_kills": kills},
            "weapons": {
                "weapon_0": {"name": "weapon_knife_t", "state": "holstered"},
                "weapon_1": {"name": "weapon_ak47", "ammo_clip": 15, "ammo_clip_max": 30, "ammo_reserve": 90, "state": "active"},
                "weapon_2": {"name": "weapon_smokegrenade", "ammo_reserve": 1, "state": "holstered"},
                "weapon_3": {"name": "weapon_c4", "state": "holstered"}
            },
            "match_stats": {"kills": 14, "assists": 3, "deaths": 6}
        }
    })
}

#[test]
fn a_round_of_counter_strike() {
    let look = Look::default();
    let read = |report: &Value, before: Option<&Match>, now| {
        let before = before.map(|before| match before {
            Match::CounterStrike(before) => &**before,
            _ => unreachable!(),
        });
        counter_strike::Match::read(report, before, now).map(|game| Match::CounterStrike(Box::new(game)))
    };
    let live = json!({"phase": "live"});
    let first = read(&round(76, 0, live.clone()), None, 1_000).unwrap();
    let lit = |game: &Match, ids: &[&str]| ids.iter().filter(|id| bright(key(game, &look, id))).count();
    assert_eq!(lit(&first, Part::Health.keys()), 8);
    assert_eq!(lit(&first, Part::Armour.keys()), 5);
    assert_eq!(lit(&first, Part::Ammunition.keys()), 6);
    // A smoke grenade and the bomb.
    let carried = Part::Grenades.keys().iter().map(|id| bright(key(&first, &look, id)));
    assert_eq!(carried.collect::<Vec<_>>(), [false, false, true, false, false, true]);
    assert_eq!(key(&first, &look, "up"), DARK, "no bomb planted");
    assert_eq!(key(&first, &look, "space"), DARK);

    let killed = read(
        &round(76, 1, json!({"phase": "live", "bomb": "planted"})),
        Some(&first),
        2_000,
    )
    .unwrap();
    assert_eq!(key(&killed, &look, "space"), Part::Events.colour());
    assert!(
        Painting::new(&look, &killed, Duration::from_secs(10)).moves(),
        "the bomb"
    );

    let over = json!({"phase": "over", "win_team": "T", "bomb": "exploded"});
    let won = read(&round(76, 1, over.clone()), Some(&killed), 9_000).unwrap();
    assert_eq!(key(&won, &look, "space"), Part::Health.colour());
    let later = read(&round(76, 1, over), Some(&won), 13_000).unwrap();
    assert_eq!(key(&later, &look, "space"), DARK);

    // Dead, somebody else is watched.
    let mut watched = round(100, 3, live);
    watched["player"]["steamid"] = json!("2");
    let dead = read(&watched, Some(&later), 14_000).unwrap();
    assert_eq!(lit(&dead, Part::Health.keys()), 0);
    assert_eq!(key(&dead, &look, "space"), DARK, "not their kill");
    assert!(read(&json!({"provider": {"appid": 730}, "player": {}}), None, 0).is_none());
}

#[test]
fn spells_and_items_of_dota_come_back() {
    let report = |cooldown: u32, alive: bool| {
        json!({
            "map": {"name": "start", "daytime": false, "radiant_score": 21, "dire_score": 30},
            "player": {"team_name": "dire", "kills": 5, "deaths": 2, "assists": 11, "gold": 1234},
            "hero": {"health": 500, "max_health": 1000, "mana": 100, "max_mana": 400, "alive": alive, "respawn_seconds": if alive { 0 } else { 30 }},
            "abilities": {
                "ability0": {"name": "marci_grapple", "level": 4, "can_cast": cooldown == 0, "passive": false, "cooldown": cooldown, "ultimate": false},
                "ability1": {"name": "marci_companion_run", "level": 0, "can_cast": false, "passive": false, "cooldown": 0, "ultimate": false},
                "ability2": {"name": "marci_unleash", "level": 1, "can_cast": true, "passive": false, "cooldown": 0, "ultimate": true},
                "ability3": {"name": "plus_high_five", "level": 1, "can_cast": true, "passive": false, "cooldown": 0, "ultimate": false}
            },
            "items": {"slot0": {"name": "empty"}, "slot4": {"name": "item_blink", "can_cast": true, "cooldown": 0, "passive": false, "purchaser": 0}}
        })
    };
    let look = Look::default();
    let mut last = dota::Match::read(&report(0, true), None, 0).unwrap();
    assert_eq!((last.health_percent(), last.score), (50, Some((30, 21))));
    let on = |game: &dota::Match, id| key(&Match::Dota(Box::new(game.clone())), &look, id);
    assert_eq!(on(&last, "a"), Part::Abilities.colour());
    assert!(!bright(on(&last, "z")), "not learned");
    assert_eq!(on(&last, "e"), DARK, "this hero has no such spell");
    assert!(bright(on(&last, "r")) && bright(on(&last, "end")) && !bright(on(&last, "insert")));
    let mut before = 0;
    for cooldown in [12, 9, 6, 3] {
        last = dota::Match::read(&report(cooldown, true), Some(&last), 0).unwrap();
        assert_eq!(last.abilities[0].as_ref().unwrap().away_for, 12_000);
        // The blue of its colour grows as it comes back.
        let blue = on(&last, "a").0[2];
        assert!(blue > before, "{cooldown}");
        before = blue;
    }
    last = dota::Match::read(&report(0, false), Some(&last), 0).unwrap();
    assert_eq!((last.back_in, last.away_for), (30_000, 30_000));
    // Watching a match: no player of ours.
    let watched = json!({"map": {"name": "start"}, "player": {"team2": {}}});
    assert_eq!(dota::Match::read(&watched, None, 0), None);
}

#[test]
fn a_goal_in_rocket_league() {
    let told = |blue: u32, seconds: u32, others: Value| {
        let data = json!({
            "MatchGuid": "1", "Players": [{"Name": "me", "TeamNum": 0, "Boost": 33}, others],
            "Game": {
                "Teams": [{"TeamNum": 0, "Score": blue}, {"TeamNum": 1, "Score": 1}],
                "TimeSeconds": seconds, "bOvertime": false, "bHasWinner": false
            }
        });
        // As the game writes it.
        json!({"Event": "UpdateState", "Data": data.to_string()})
    };
    let look = Look::default();
    let other = json!({"Name": "them", "TeamNum": 1});
    let first = rocket_league::Match::follow(None, &told(0, 81, other.clone()), 0).unwrap();
    assert_eq!(
        (first.boost, first.blue, first.orange, first.clock),
        (Some(33), 0, 1, 81)
    );
    let after = rocket_league::Match::follow(Some(first), &told(1, 9, other), 500);
    let same = rocket_league::Match::follow(after.clone(), &json!({"Event": "BallHit", "Data": "{}"}), 600);
    assert_eq!(same, after);
    let game = Match::RocketLeague(Box::new(after.clone().unwrap()));
    assert_eq!(key(&game, &look, "space"), Part::Blue.colour());
    assert_eq!(key(&game, &look, "w"), Part::Blue.colour());
    assert_eq!(key(&game, &look, "n"), Part::Orange.colour());
    assert!(
        Painting::new(&look, &game, Duration::from_secs(5)).moves(),
        "the last seconds"
    );
    // Watching, everybody's boost is told: none is the player's.
    let watched = told(1, 9, json!({"TeamNum": 1, "Boost": 50}));
    let watched = rocket_league::Match::follow(after, &watched, 700);
    assert_eq!(watched.as_ref().unwrap().boost, None);
    assert_eq!(
        rocket_league::Match::follow(watched, &json!({"Event": "MatchDestroyed", "Data": "{}"}), 800),
        None
    );
}

#[test]
fn the_file_of_rocket_league_keeps_everything_else() {
    let file = "[TAGame.MatchStatsExporter_TA]\r\nPort=49200\r\nPacketSendRate=0\r\nWebPort=49124\r\n";
    assert!(!rocket_league::speaks(file));
    let on = rocket_league::turned_on(file);
    assert!(rocket_league::speaks(&on) && on.contains("WebPort=49124"));
    assert_eq!(rocket_league::port(&on), 49_200);
    assert_eq!(rocket_league::turned_on(&on), on);
    assert_eq!(rocket_league::turned_off(&on).as_deref(), Some(file));
    // Already on, by somebody else: left alone.
    let theirs = file.replace("Rate=0", "Rate=60");
    assert_eq!(rocket_league::turned_on(&theirs), theirs);
    assert_eq!(rocket_league::turned_off(&theirs), None);
    let empty = rocket_league::turned_on("");
    assert!(rocket_league::speaks(&empty) && empty.starts_with("[TAGame."));
    assert_eq!(rocket_league::port(&empty), rocket_league::PORT);
}
