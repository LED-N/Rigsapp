//! The report the user sends when something does not work: one text file with the versions, the
//! devices, how Rigsapp is doing and its logs. It is saved on this PC, and theirs to read first.
//!
//! The devices go through an explicit allowlist. Never serialize Entry directly: labels, opaque
//! instance keys and model names can be identifying. The logs go through [`Hidden`], which also
//! takes out the names the user gave to what is theirs.
use rigsapp_core::actions::Library;
use rigsapp_core::inventory::{Access, Entry, Feature, Support};
use rigsapp_core::soundboard::Board;
use rigsapp_core::{log, storage};
use rigsapp_hid::listing::HidList;
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::friend_test::privacy::Hidden;
use crate::profiles;

/// The end of each log is enough: what went wrong is recent.
const LOG_END: usize = 256 * 1024;

#[derive(Debug, Serialize)]
struct Diagnostic {
    schema: u32,
    version: &'static str,
    architecture: &'static str,
    devices: Vec<Device>,
}
#[derive(Debug, Serialize)]
struct Device {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    usb: Option<String>,
    collections: usize,
    support: Support,
    verified: bool,
    capabilities: Vec<(Feature, Access)>,
}
fn sanitise(e: &Entry) -> Device {
    let kind = match e.kind.as_str() {
        "mouse" => "mouse",
        "keyboard" => "keyboard",
        "headset" => "headset",
        "hid++" => "hid++",
        "gamepad" => "gamepad",
        "input" => "input",
        "output" => "output",
        "cooler" => "cooler",
        "lighting" => "lighting",
        _ => "hid",
    };
    let usb = e.usb_id.as_deref().and_then(|s| {
        let (vid, pid) = s.split_once(':')?;
        if vid.len() != 4 || pid.len() != 4 {
            return None;
        }
        Some(format!(
            "{:04X}:{:04X}",
            u16::from_str_radix(vid, 16).ok()?,
            u16::from_str_radix(pid, 16).ok()?
        ))
    });
    Device {
        kind,
        usb,
        collections: e.collections,
        support: e.support,
        verified: e.verified,
        capabilities: e.capabilities.clone(),
    }
}

pub fn report(entries: &[Entry]) -> io::Result<String> {
    let mut devices: Vec<_> = entries.iter().map(sanitise).collect();
    devices.sort_by(|a, b| (&a.kind, &a.usb, a.collections).cmp(&(&b.kind, &b.usb, b.collections)));
    Ok(serde_json::to_string_pretty(&Diagnostic {
        schema: 1,
        version: env!("CARGO_PKG_VERSION"),
        architecture: std::env::consts::ARCH,
        devices,
    })?)
}

pub fn folder() -> io::Result<PathBuf> {
    Ok(rigsapp_core::user_folders::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LOCALAPPDATA unavailable"))?
        .join("Rigsapp")
        .join("Diagnostics"))
}

/// Saves the whole report in [`folder`]. `health`: a line per program of Rigsapp and per problem.
pub fn export(entries: &[Entry], health: &[String]) -> io::Result<PathBuf> {
    let dir = folder()?;
    fs::create_dir_all(&dir)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let path = dir.join(format!("Rigsapp-{now}.txt"));
    let list = HidList::all();
    let mut hidden = list.as_ref().map(Hidden::of).unwrap_or_else(|_| Hidden::names());
    for name in own_names() {
        hidden.add_name(&name);
    }
    let mut logs = Vec::new();
    if let Some(local) = rigsapp_core::user_folders::var("LOCALAPPDATA") {
        let folder = PathBuf::from(local).join("Rigsapp");
        for name in ["service.log", "gui.log"] {
            logs.push(log::set_aside_path(&folder.join(name)));
            logs.push(folder.join(name));
        }
    }
    logs.extend(rigsapp_backdrop::settings::folder().map(|folder| folder.join("module.log")));
    write_text(&compose(entries, health, &logs, &hidden)?, &path)?;
    Ok(path)
}

fn compose(entries: &[Entry], health: &[String], logs: &[PathBuf], hidden: &Hidden) -> io::Result<String> {
    let mut text = format!("RigsApp report\n\n== Health ==\n{}\n", hidden.clean(&health.join("\n")));
    text += &format!("\n== Devices ==\n{}\n", report(entries)?);
    for log in logs {
        // One that was never needed is not there.
        let Ok(content) = fs::read(log) else { continue };
        let name = log.file_name().unwrap_or_default().to_string_lossy();
        text += &format!("\n== {name} ==\n{}\n", hidden.clean(&last_lines(&content)));
    }
    Ok(text)
}

/// The whole lines that end `content`, [`LOG_END`] bytes at most.
fn last_lines(content: &[u8]) -> String {
    let mut end = &content[content.len().saturating_sub(LOG_END)..];
    if end.len() < content.len() {
        let next = end.iter().position(|byte| *byte == b'\n').map_or(0, |at| at + 1);
        end = &end[next..];
    }
    String::from_utf8_lossy(end).into_owned()
}

/// What the user named: profiles, voices, sounds, actions and macros. The logs may tell them.
fn own_names() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    names.extend(profiles::list().into_iter().flatten().map(|listed| listed.name));
    if let Ok(board) = Board::load() {
        names.extend(board.sounds.into_iter().map(|sound| sound.name));
    }
    if let Ok(library) = Library::load() {
        names.extend(library.actions.into_iter().map(|action| action.name));
        names.extend(library.macros.into_iter().map(|one| one.name));
    }
    let presets = storage::folder().map(|folder| folder.join("audio").join("presets"));
    for entry in presets.and_then(fs::read_dir).into_iter().flatten().flatten() {
        names.extend(entry.path().file_stem().map(|stem| stem.to_string_lossy().into_owned()));
    }
    names
}

pub fn write_new(entries: &[Entry], path: &Path) -> io::Result<()> {
    write_text(&report(entries)?, path)
}

fn write_text(data: &str, path: &Path) -> io::Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(path)?;
    file.write_all(data.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_never_contains_labels_or_unit_identifiers() {
        let mut e = Entry {
            kind: "secret".into(),
            instance: "secret".into(),
            model: Some("secret".into()),
            name: r"C:\Users\secret".into(),
            usb_id: Some("046d:c08b".into()),
            collections: 5,
            support: Support::Detected,
            verified: false,
            capabilities: vec![(Feature::Dpi, Access::Read)],
        };
        let json = report(&[e.clone()]).unwrap();
        assert!(!json.contains("secret"));
        assert!(json.contains("046D:C08B"));
        e.usb_id = Some("secret".into());
        assert!(!report(&[e]).unwrap().contains("secret"));
    }

    #[test]
    fn the_logs_leave_without_what_is_the_users() {
        let folder = std::env::temp_dir().join(format!("rigsapp-report-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let log = folder.join("service.log");
        let old = "an old line\n".repeat(LOG_END / 12 + 1);
        fs::write(&log, old + "Profile \"Chez Mamie\" applied to the mouse.\n").unwrap();
        let mut hidden = Hidden::default();
        hidden.add_name("Chez Mamie");
        // An ordinary word stays: the log would no longer say anything.
        hidden.add_name("mouse");
        let logs = [log, folder.join("missing.log")];
        let text = compose(&[], &["Service: 40 MB".to_owned()], &logs, &hidden).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert!(text.contains("Service: 40 MB") && text.contains("== service.log ==\nan old line"));
        assert!(
            text.ends_with("Profile \"[hidden]\" applied to the mouse.\n\n"),
            "{}",
            &text[text.len() - 80..]
        );
        assert!(!text.contains("missing.log") && text.len() < LOG_END + 1000);
    }
}
