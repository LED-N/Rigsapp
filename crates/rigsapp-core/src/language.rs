//! The language Rigsapp speaks: the user's choice in the settings, else the one of their Windows.
//! Every program of Rigsapp reads the same small file, so the window, the menu near the clock and
//! the setup always agree.
//!
//! Two languages today, English for whoever does not read French. A text made in Rust is given
//! in both at once (`pick`): neither can be forgotten.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

use crate::{local_time, storage};

const FILE: &str = "language.json";
const MAX_FILE: u64 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    /// The one of Windows.
    #[default]
    Windows,
    English,
    French,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    language: Language,
}

const UNREAD: u8 = u8::MAX;
/// What the file says, read once: texts are asked for all the time.
static CHOSEN: AtomicU8 = AtomicU8::new(UNREAD);

impl Language {
    /// In the order the settings list them.
    pub const ALL: [Self; 3] = [Self::Windows, Self::English, Self::French];

    fn is_french(self, windows: impl FnOnce() -> bool) -> bool {
        match self {
            Self::Windows => windows(),
            Self::English => false,
            Self::French => true,
        }
    }
}

/// The user's choice.
pub fn chosen() -> Language {
    let known = CHOSEN.load(Ordering::Relaxed);
    if known == UNREAD { read_again() } else { of(known) }
}

/// Another program of Rigsapp changed the choice: read from the file.
pub fn read_again() -> Language {
    // No file, or one that cannot be read: the language of Windows is never far off.
    let language = storage::folder()
        .and_then(|folder| load(&folder.join(FILE)))
        .unwrap_or_default();
    speak(language);
    language
}

/// For this program only: nothing is kept.
pub fn speak(language: Language) {
    CHOSEN.store(language as u8, Ordering::Relaxed);
}

/// Speaks this language from now on, and remembers it for every program of Rigsapp.
pub fn choose(language: Language) -> io::Result<()> {
    save(&storage::folder()?.join(FILE), language)?;
    speak(language);
    Ok(())
}

/// Texts are to be shown in French.
pub fn is_french() -> bool {
    chosen().is_french(local_time::windows_speaks_french)
}

/// A text in the user's language.
pub fn pick<T>(english: T, french: T) -> T {
    if is_french() { french } else { english }
}

fn of(number: u8) -> Language {
    Language::ALL
        .into_iter()
        .find(|language| *language as u8 == number)
        .unwrap_or_default()
}

fn load(path: &Path) -> io::Result<Language> {
    storage::load::<Kept>(path, MAX_FILE).map(|kept| kept.language)
}

fn save(path: &Path, language: Language) -> io::Result<()> {
    storage::save(path, &Kept { language })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_wins_over_the_language_of_windows() {
        assert!(Language::Windows.is_french(|| true));
        assert!(!Language::Windows.is_french(|| false));
        assert!(!Language::English.is_french(|| true));
        assert!(Language::French.is_french(|| false));
    }

    #[test]
    fn every_choice_is_kept_and_found_again() {
        let path = std::env::temp_dir().join(format!("rigsapp-language-test-{}.json", std::process::id()));
        for language in Language::ALL {
            save(&path, language).unwrap();
            assert_eq!(load(&path).unwrap(), language);
            assert_eq!(of(language as u8), language);
        }
        std::fs::write(&path, r#"{"language":"klingon"}"#).unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_file(path).unwrap();
        assert_eq!(of(UNREAD), Language::Windows);
    }
}
