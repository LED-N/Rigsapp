//! One row per application in the mixer, whatever number of sessions Windows gives it (Discord
//! has one per process, Windows' own sounds one per output), and only the applications worth a
//! row: the others are folded under the list.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rigsapp_core::{log, storage};
use serde::{Deserialize, Serialize};

/// An application stays in the list this long after its last sound, or after the user's hand.
const RECENT: Duration = Duration::from_mins(30);
const FILE: &str = "mixer.json";
const MAX_FILE: u64 = 64 * 1024;

/// Windows' own sounds, whichever output plays them.
pub const SYSTEM: &str = "[system]";

/// What makes two sessions one application: its program's file name.
pub fn identity(system: bool, program: &str, process: u32) -> String {
    match (system, program) {
        (true, _) => SYSTEM.to_owned(),
        // Nobody knows whose it is: nothing to remember from one time to the next.
        (false, "") => format!("?{process}"),
        (false, name) => name.to_lowercase(),
    }
}

/// Whether the user can say where it goes.
pub fn known(app: &str) -> bool {
    !app.starts_with('?')
}

/// The sessions of each application, by their place in `identities`: in the order of the names,
/// Windows' own sounds last.
pub fn gather(identities: &[String]) -> Vec<(String, Vec<usize>)> {
    let mut apps: Vec<(String, Vec<usize>)> = Vec::new();
    for (place, identity) in identities.iter().enumerate() {
        match apps.iter_mut().find(|(app, _)| app == identity) {
            Some((_, sessions)) => sessions.push(place),
            None => apps.push((identity.clone(), vec![place])),
        }
    }
    apps.sort_by(|(a, _), (b, _)| (a == SYSTEM, !known(a), a).cmp(&(b == SYSTEM, !known(b), b)));
    apps
}

/// The volume and the mute of an application, from those of its sessions: as loud as its loudest
/// session that is heard, and muted when none is.
pub fn volume(sessions: impl Iterator<Item = (u8, bool)> + Clone) -> (u8, bool) {
    let loudest = |sessions: &mut dyn Iterator<Item = (u8, bool)>| sessions.map(|(volume, _)| volume).max();
    match loudest(&mut sessions.clone().filter(|(_, muted)| !muted)) {
        Some(volume) => (volume, false),
        None => (loudest(&mut sessions.clone()).unwrap_or(100), sessions.count() > 0),
    }
}

/// What the user decided, kept from one launch to the next.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Choices {
    kept: BTreeSet<String>,
    hidden: BTreeSet<String>,
}

/// Which applications are worth a row.
#[derive(Default)]
pub struct Shelf {
    choices: Choices,
    /// `None`: nothing is written (the demo).
    file: Option<PathBuf>,
    recent: HashMap<String, Instant>,
}

impl Shelf {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn load() -> Self {
        let file = storage::folder().map(|folder| folder.join(FILE)).ok();
        let choices = file.as_ref().map(|file| storage::load_mended(file, MAX_FILE));
        Self {
            choices: choices.unwrap_or_default(),
            file,
            ..Self::default()
        }
    }

    /// It plays, or the user has just changed it. Whether that brings it into the list.
    pub fn noticed(&mut self, app: &str, now: Instant) -> bool {
        let before = self.recent.insert(app.to_owned(), now);
        !before.is_some_and(|at| now.duration_since(at) < RECENT)
    }

    /// Whether it has a row. `changed`: it is not as loud as Windows makes it at first, so the
    /// user must find it again.
    pub fn shows(&self, app: &str, changed: bool, now: Instant) -> bool {
        if self.choices.hidden.contains(app) {
            return false;
        }
        changed
            || self.choices.kept.contains(app)
            || self.recent.get(app).is_some_and(|at| now.duration_since(*at) < RECENT)
    }

    /// The user wants it in the list, or out of it.
    pub fn place(&mut self, app: &str, shown: bool) {
        if !known(app) {
            return;
        }
        let Choices { kept, hidden } = &mut self.choices;
        let (into, from) = if shown { (kept, hidden) } else { (hidden, kept) };
        from.remove(app);
        into.insert(app.to_owned());
        if let Some(file) = &self.file
            && let Err(error) = storage::save(file, &self.choices)
        {
            log::line(format_args!("Mixer: {FILE} not written ({error})."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_application_has_one_row_whatever_its_sessions() {
        let identities = [
            identity(false, "Spotify.exe", 5),
            identity(true, "", 0),
            identity(false, "Discord.exe", 7),
            identity(false, "", 12),
            identity(false, "discord.exe", 9),
            identity(true, "", 0),
        ];
        let rows = gather(&identities);
        let expected: [(&str, &[usize]); 4] = [
            ("discord.exe", &[2, 4]),
            ("spotify.exe", &[0]),
            ("?12", &[3]),
            (SYSTEM, &[1, 5]),
        ];
        assert_eq!(rows.len(), expected.len());
        for ((app, sessions), (name, places)) in rows.iter().zip(expected) {
            assert_eq!((app.as_str(), sessions.as_slice()), (name, places));
        }
    }

    #[test]
    fn an_application_is_as_loud_as_what_is_heard_of_it() {
        assert_eq!(volume([(80, false), (100, false)].into_iter()), (100, false));
        assert_eq!(volume([(80, false), (100, true)].into_iter()), (80, false));
        assert_eq!(volume([(80, true), (100, true)].into_iter()), (100, true));
        assert_eq!(volume(std::iter::empty()), (100, false));
    }

    #[test]
    fn only_what_plays_or_was_changed_has_a_row_and_the_user_decides_first() {
        let start = Instant::now();
        let mut shelf = Shelf::default();
        assert!(!shelf.shows("clips.exe", false, start));
        assert!(shelf.shows("clips.exe", true, start));
        assert!(shelf.noticed("spotify.exe", start));
        assert!(!shelf.noticed("spotify.exe", start + Duration::from_secs(1)));
        assert!(shelf.shows("spotify.exe", false, start + Duration::from_mins(29)));
        assert!(!shelf.shows("spotify.exe", false, start + Duration::from_mins(31)));
        shelf.place("spotify.exe", false);
        assert!(!shelf.shows("spotify.exe", true, start));
        shelf.place("spotify.exe", true);
        assert!(shelf.shows("spotify.exe", false, start + Duration::from_hours(2)));
        shelf.place("?12", true);
        assert_eq!(shelf.choices.kept.len(), 1);
    }

    #[test]
    fn the_choices_are_kept() {
        let file = std::env::temp_dir().join(format!("rigsapp-mixer-test-{}.json", std::process::id()));
        let mut shelf = Shelf {
            file: Some(file.clone()),
            ..Shelf::default()
        };
        shelf.place("clips.exe", false);
        let read: Choices = storage::load(&file, MAX_FILE).unwrap();
        std::fs::remove_file(file).unwrap();
        assert_eq!(read, shelf.choices);
        assert!(read.hidden.contains("clips.exe"));
    }
}
