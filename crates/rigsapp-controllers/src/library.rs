//! Foreground game identity. Installed applications are enumerated only at the
//! user's request. The worker matches path rules locally and never serializes paths.
use rigsapp_core::gamepad::{GameChoice, Settings, game_token as token, scoped_game, selector, valid_title};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Entry {
    label: String,
    id: String,
    source: u8,
}

#[allow(unsafe_code)]
mod ffi {
    use super::*;
    use std::ffi::c_void;
    type Sink = extern "C" fn(*mut c_void, *const u16, usize, *const u16, usize, i32);
    unsafe extern "C" {
        fn rigs_games(mode: i32, sink: Sink, ctx: *mut c_void) -> bool;
    }
    extern "C" fn collect(ctx: *mut c_void, name: *const u16, n: usize, id: *const u16, m: usize, source: i32) {
        if n > 32768 || m > 32768 || name.is_null() || id.is_null() {
            return;
        }
        // SAFETY: rigs_games calls this function synchronously on the caller's
        // thread with the borrowed vector and two live std::wstring slices.
        let (items, label, id) = unsafe {
            (
                &mut *ctx.cast::<Vec<Entry>>(),
                std::slice::from_raw_parts(name, n),
                std::slice::from_raw_parts(id, m),
            )
        };
        if items.len() < 8192 {
            items.push(Entry {
                label: String::from_utf16_lossy(label),
                id: String::from_utf16_lossy(id),
                source: source as u8,
            });
        }
    }

    pub(super) fn read(mode: i32) -> io::Result<Vec<Entry>> {
        let mut entries: Vec<Entry> = Vec::new();
        // SAFETY: stack storage remains exclusive until the last synchronous call to collect.
        if unsafe { rigs_games(mode, collect, (&raw mut entries).cast()) } {
            Ok(entries)
        } else {
            Err(io::Error::other("could not read local game library"))
        }
    }
}

fn choice(row: Entry) -> Option<GameChoice> {
    let key = selector(&row.id)?;
    let mut title: String = row.label.trim().chars().take(64).collect();
    while title.len() > 144 {
        title.pop();
    }
    (scoped_game(&key) && valid_title(&title)).then_some(GameChoice {
        key,
        title,
        source: row.source,
    })
}

type SteamFolders = BTreeMap<String, (String, String)>;
fn library() -> SteamFolders {
    ffi::read(3)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
            let app = format!("steam#{}", row.label);
            let title = Path::new(&row.id).file_name()?.to_str()?.to_owned();
            scoped_game(&app).then(|| (token("dir", &row.id), (app, title)))
        })
        .collect()
}

pub fn choices(mode: i32) -> io::Result<Vec<GameChoice>> {
    let mut list: Vec<_> = ffi::read(mode)?.into_iter().filter_map(choice).collect();
    let mut seen = BTreeSet::new();
    if mode == 1 {
        let steam = library();
        let installed: BTreeSet<_> = steam.values().map(|(key, _)| key.clone()).collect();
        list.retain(|c| !c.key.starts_with("steam#") || installed.contains(&c.key));
        list.extend(
            steam
                .into_values()
                .filter_map(|(key, title)| valid_title(&title).then_some(GameChoice { key, title, source: 1 })),
        );
    }
    list.retain(|c| seen.insert(c.key.clone()));
    list.sort_by_cached_key(|c| c.title.to_lowercase());
    list.truncate(4096);
    Ok(list)
}

#[derive(Default)]
pub struct Focus {
    steam: SteamFolders,
    refresh: Option<Instant>,
    pending: Option<Receiver<SteamFolders>>,
}

impl Focus {
    // Disk reads must never delay Steam handoff or the input loop.
    fn update_steam(&mut self) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(next) => self.steam = next,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
            self.pending = None;
        }
        if self.refresh.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            self.refresh = Some(Instant::now());
            std::thread::spawn(move || {
                let _ = tx.send(library());
            });
        }
    }
    pub fn game(&mut self, settings: &Settings, exe: &str) -> String {
        if settings.games.keys().any(|key| scoped_game(key)) {
            if settings.games.keys().any(|k| k.starts_with("steam#")) {
                self.update_steam();
            }
            if let Some(row) = ffi::read(4).ok().and_then(|mut items| items.pop()) {
                return self.lookup(settings, &row).unwrap_or_else(|| exe.to_lowercase());
            }
        }
        exe.to_lowercase()
    }

    fn lookup(&self, settings: &Settings, row: &Entry) -> Option<String> {
        if !row.label.is_empty() {
            let key = token("package", &row.label);
            if settings.games.contains_key(&key) {
                return Some(key);
            }
        }
        let path = Path::new(&row.id);
        if !path.is_absolute() {
            return None;
        }
        let key = token("file", &row.id);
        if settings.games.contains_key(&key) {
            return Some(key);
        }
        // Ancestors, never a partial string prefix (Game vs Game 2).
        for parent in path.ancestors().skip(1).take(64) {
            if parent.parent().is_none() {
                break;
            }
            let key = token("dir", parent.to_str()?);
            if settings.games.contains_key(&key) {
                return Some(key);
            }
            if let Some((app, _)) = self.steam.get(&key)
                && settings.games.contains_key(app)
            {
                return Some(app.clone());
            }
        }
        let name = path.file_name()?.to_str()?.to_lowercase();
        settings.games.contains_key(&name).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_core::gamepad::Profile;
    fn entry(path: &str) -> Entry {
        Entry {
            label: "Road Runner".into(),
            id: path.into(),
            source: 0,
        }
    }
    #[test]
    fn private_selector_uses_the_most_specific_rule_and_whole_components() {
        let mut s = Settings::default();
        let dir = choice(entry(r"dir:C:\Private Name\Library\Game")).unwrap();
        let child = entry(r"c:\private name\library\GAME\bin\demo.exe");
        let file = choice(entry(&child.id)).unwrap();
        assert!(!serde_json::to_string(&dir).unwrap().to_lowercase().contains("private"));
        s.games.insert(dir.key.clone(), Profile::default());
        let mut f = Focus::default();
        assert_eq!(f.lookup(&s, &child), Some(dir.key.clone()));
        assert!(
            f.lookup(&s, &entry(r"C:\Private Name\Library\Game 2\demo.exe"))
                .is_none()
        );
        s.games.insert(file.key.clone(), Profile::default());
        assert_eq!(f.lookup(&s, &child), Some(file.key));
        s.games.clear();
        s.games.insert("steam#1234".into(), Profile::default());
        f.steam.insert(dir.key, ("steam#1234".into(), "Example".into()));
        assert_eq!(f.lookup(&s, &child), Some("steam#1234".into()));
        assert!(choice(entry("steam://rungameid/abc")).is_none());
    }
    #[test]
    fn packaged_game_matches_without_persisting_its_path() {
        let game = choice(entry("aumid:Family.Name!Game")).unwrap();
        let mut s = Settings::default();
        s.games.insert(game.key.clone(), Profile::default());
        let row = Entry {
            label: "family.name!Game".into(),
            ..Entry::default()
        };
        assert_eq!(Focus::default().lookup(&s, &row), Some(game.key));
        assert!(s.validate().is_ok());
    }
}
