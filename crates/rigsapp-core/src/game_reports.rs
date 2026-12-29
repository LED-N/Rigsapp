//! Having a game tell its matches on this PC, by the means its maker made for that: a small file of the
//! game's own folder, which it reads when it starts. Written only when the user turns the game on, taken
//! away when Rigsapp leaves the PC.
//!
//! Counter-Strike 2 and Dota 2 ("Game State Integration", Valve) send what the player sees to an address of
//! this PC. Rocket League ("Stats API", Psyonix) lets any program of this PC listen. League of Legends needs
//! nothing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::matches::{Game, rocket_league};
use crate::steam;

/// The port the files of Valve's games name: it must not change.
pub const PORT: u16 = 27341;

const VALVE_FILE: &str = "gamestate_integration_rigsapp.cfg";
const STATS_FILE: &str = "TAGame/Config/TAStatsAPI.ini";
/// What the game reads when that one is missing.
const STATS_DEFAULTS: &str = "TAGame/Config/DefaultStatsAPI.ini";

/// The file by which a game tells its matches; `None`: it needs none, or is not found on this PC.
fn file(game: Game) -> Option<PathBuf> {
    let valve = |folder: &str, cfg: &str| {
        let folder = steam::game_folder(folder)?.join(cfg);
        // Dota 2's own folder for these files may not exist yet.
        folder.parent()?.is_dir().then(|| folder.join(VALVE_FILE))
    };
    match game {
        Game::League | Game::Fortnite | Game::Warzone | Game::Apex | Game::Overwatch | Game::Minecraft => None,
        Game::CounterStrike => valve("Counter-Strike Global Offensive", "game/csgo/cfg"),
        Game::Dota => valve("dota 2 beta", "game/dota/cfg/gamestate_integration"),
        Game::RocketLeague => steam::game_folder("rocketleague")
            .or_else(|| epic_folder("Sugar"))
            .map(|folder| folder.join(STATS_FILE)),
    }
}

/// A game installed by Epic's own program, by Epic's name for it. Only read.
fn epic_folder(name: &str) -> Option<PathBuf> {
    let data = crate::user_folders::var("ProgramData")?;
    epic_folder_in(&Path::new(&data).join("Epic/EpicGamesLauncher/Data/Manifests"), name)
}

fn epic_folder_in(manifests: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(manifests).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if path.extension()? != "item" {
            return None;
        }
        let told: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
        if told["AppName"] != name {
            return None;
        }
        let folder = PathBuf::from(told["InstallLocation"].as_str()?);
        folder.is_dir().then_some(folder)
    })
}

/// Whether the game tells its matches, as far as its file says. `None`: it is not found on this PC, or
/// needs no file.
pub fn connected(game: Game) -> Option<bool> {
    let text = fs::read_to_string(file(game)?).unwrap_or_default();
    Some(match game {
        Game::RocketLeague => rocket_league::speaks(&text),
        _ => text == valve_file(game),
    })
}

/// Has the game tell its matches, from its next start on. `Ok(true)`: its file was written, `false`: it
/// already did.
pub fn connect(game: Game) -> Result<bool, String> {
    if !game.must_be_connected() || connected(game) == Some(true) {
        return Ok(false);
    }
    let file = file(game).ok_or_else(|| format!("{} was not found on this PC", game.name()))?;
    let text = match game {
        Game::RocketLeague => {
            let read = |file: &Path| fs::read_to_string(file).ok();
            let defaults = || read(&file.parent()?.parent()?.parent()?.join(STATS_DEFAULTS));
            rocket_league::turned_on(&read(&file).or_else(defaults).unwrap_or_default())
        }
        _ => valve_file(game),
    };
    write(&file, &text).map_err(|error| format!("{} cannot be written: {error}", file.display()))?;
    Ok(true)
}

fn write(file: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, text)
}

/// The files an older version wrote say what this one needs.
pub fn renew() {
    for game in [Game::CounterStrike, Game::Dota] {
        if let Some(file) = file(game).filter(|file| file.is_file())
            && connected(game) == Some(false)
        {
            let _ = fs::write(file, valve_file(game));
        }
    }
}

/// The games as they were, when Rigsapp leaves the PC.
pub fn remove() {
    for game in Game::ALL {
        let Some(file) = file(game) else { continue };
        if game == Game::RocketLeague {
            if let Some(text) = fs::read_to_string(&file)
                .ok()
                .and_then(|text| rocket_league::turned_off(&text))
            {
                let _ = fs::write(file, text);
            }
        } else {
            let _ = fs::remove_file(file);
        }
    }
}

/// Where Rocket League lets its matches be heard.
pub fn rocket_league_port() -> u16 {
    file(Game::RocketLeague)
        .and_then(|file| fs::read_to_string(file).ok())
        .map_or(rocket_league::PORT, |text| rocket_league::port(&text))
}

fn valve_file(game: Game) -> String {
    let data: &[&str] = match game {
        Game::CounterStrike => &[
            "provider",
            "map",
            "round",
            "player_id",
            "player_state",
            "player_weapons",
            "player_match_stats",
        ],
        _ => &["provider", "map", "player", "hero", "abilities", "items"],
    };
    let data: String = data.iter().map(|name| format!("        \"{name}\" \"1\"\n")).collect();
    format!(
        "\"Rigsapp\"\n{{\n    \"uri\" \"http://127.0.0.1:{PORT}/\"\n    \"timeout\" \"2.0\"\n    \"buffer\" \"0.1\"\n    \
         \"throttle\" \"0.1\"\n    \"heartbeat\" \"20.0\"\n    \"data\"\n    {{\n{data}    }}\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_of_valves_games_are_well_formed() {
        let file = valve_file(Game::CounterStrike);
        assert!(file.contains("\"uri\" \"http://127.0.0.1:27341/\"") && file.contains("\"round\" \"1\""));
        assert_eq!(file.matches('{').count(), file.matches('}').count());
        assert!(valve_file(Game::Dota).contains("\"abilities\" \"1\""));
        assert_eq!(connect(Game::League), Ok(false));
    }

    #[test]
    fn finds_a_game_of_epics() {
        let folder = std::env::temp_dir().join(format!("rigsapp-epic-{}", std::process::id()));
        let game = folder.join("rocketleague");
        fs::create_dir_all(&game).unwrap();
        fs::write(folder.join("other.item"), "not a manifest").unwrap();
        let manifest = serde_json::json!({"AppName": "Sugar", "InstallLocation": game});
        fs::write(folder.join("A1.item"), manifest.to_string()).unwrap();
        assert_eq!(epic_folder_in(&folder, "Sugar"), Some(game));
        assert_eq!(epic_folder_in(&folder, "Fortnite"), None);
        fs::remove_dir_all(folder).unwrap();
    }
}
