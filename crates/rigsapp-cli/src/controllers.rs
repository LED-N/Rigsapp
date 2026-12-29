//! Configure the same gamepad settings as the window. Importing a file
//! deliberately never turns on input handling without an explicit action.
use crate::{CliResult, service, usage_error};
use rigsapp_core::{
    gamepad::{Priority, Settings},
    storage,
};
use rigsapp_ipc::{ReplyBody, RequestBody};
use std::path::Path;

pub fn run(args: &[&str]) -> CliResult {
    if args == ["steamless-preview"] {
        let settings = rigsapp_core::gamepad::steamless::preview()?;
        println!(
            "Compatible SteamlessController settings. {} game profiles. No changes written.",
            settings.games.len()
        );
        return Ok(());
    }
    if args == ["defaults"] {
        println!("{}", serde_json::to_string_pretty(&Settings::default())?);
        return Ok(());
    }
    let import = if let [action @ ("check" | "import"), file] = args {
        let settings: Settings = storage::load(Path::new(file), 192 * 1024)?;
        settings.validate()?;
        if *action == "check" {
            println!("Valid controller preferences ({} games)", settings.games.len());
            return Ok(());
        }
        Some(settings)
    } else {
        None
    };
    let mut client = service::connect()?;
    let (mut settings, status) = match client.request(RequestBody::Gamepads)? {
        ReplyBody::Gamepads { settings, status } => (settings, status),
        ReplyBody::Error { message } => return Err(message.into()),
        _ => return Err("unexpected controller preferences reply".into()),
    };
    match args {
        [] | ["status"] => {
            println!(
                "Enabled: {} | priority: {:?} | input: {:?} | virtual output: {:?} | games: {}",
                settings.enabled,
                settings.priority,
                settings.family,
                settings.profile.output,
                settings.games.len()
            );
            println!("{}", serde_json::to_string_pretty(&status)?);
            return Ok(());
        }
        ["on"] => settings.enabled = true,
        ["off"] => settings.enabled = false,
        ["priority", "steam"] => settings.priority = Priority::Steam,
        ["priority", "steam-game"] => settings.priority = Priority::SteamGame,
        ["priority", "rigsapp"] => settings.priority = Priority::Rigsapp,
        ["export", file] => {
            let mut out = std::fs::OpenOptions::new().create_new(true).write(true).open(file)?;
            serde_json::to_writer_pretty(&mut out, &settings)?;
            return Ok(());
        }
        ["import", _] => {
            *settings = import.ok_or("invalid preferences")?;
            settings.enabled = false;
        }
        _ => return Err(usage_error()),
    }
    match client.request(RequestBody::SetGamepads {
        expected_revision: status.revision,
        settings,
    })? {
        ReplyBody::Gamepads { settings, .. } => {
            println!(
                "Saved. Controller handling: {}.",
                if settings.enabled { "on" } else { "off" }
            );
            Ok(())
        }
        ReplyBody::Error { message } => Err(message.into()),
        _ => Err("unexpected reply".into()),
    }
}
