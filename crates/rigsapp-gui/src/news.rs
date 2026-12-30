//! What a new version brings (`ui/news.slint`), shown once after an update. The texts are in the
//! program itself (`docs/releases/news.json`, the newest first): nothing is read on the internet.

use rigsapp_core::distribution::{self, VERSION};
use rigsapp_core::{language, log, storage};
use serde::{Deserialize, Serialize};
use slint::{Global, ModelRc, SharedString, VecModel};
use std::io;

use crate::{AppWindow, NewsOfVersion, WhatsNew};

const NOTES: &str = include_str!("../../../docs/releases/news.json");
const FILE: &str = "news.json";
const MAX_FILE: u64 = 1024;

/// The last version whose news were seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    en: String,
    fr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct News {
    version: String,
    #[serde(default)]
    new: Vec<Note>,
    #[serde(default)]
    fixed: Vec<Note>,
}

fn all() -> Vec<News> {
    serde_json::from_str(NOTES).unwrap_or_default()
}

/// Every version after `seen`, up to `current`; `None`: only `current`.
fn since(mut news: Vec<News>, seen: Option<&str>, current: &str) -> Vec<News> {
    let (seen, Ok(current)) = (
        seen.and_then(|seen| distribution::version(seen).ok()),
        distribution::version(current),
    ) else {
        return Vec::new();
    };
    news.retain(|news| {
        distribution::version(&news.version)
            .is_ok_and(|version| version <= current && seen.as_ref().map_or(version == current, |seen| version > *seen))
    });
    news
}

/// What to show at this start. `first`: a new user, for whom everything is new.
fn unseen(news: Vec<News>, kept: io::Result<Kept>, first: bool, current: &str) -> Vec<News> {
    if first {
        return Vec::new();
    }
    match kept {
        Ok(kept) => since(news, Some(&kept.version), current),
        // From a version that kept nothing.
        Err(error) if error.kind() == io::ErrorKind::NotFound => since(news, None, current),
        Err(_) => Vec::new(),
    }
}

/// Going back to an earlier version forgets nothing: its news are not shown again later.
fn seen_until(kept: io::Result<Kept>, current: &str) -> Kept {
    let newer = |kept: &Kept| distribution::version(&kept.version).ok() > distribution::version(current).ok();
    kept.ok().filter(newer).unwrap_or_else(|| Kept {
        version: current.to_owned(),
    })
}

fn kept() -> io::Result<Kept> {
    storage::load(&storage::folder()?.join(FILE), MAX_FILE)
}

fn keep() {
    let before = kept();
    let was = before.as_ref().ok().cloned();
    let now = seen_until(before, VERSION);
    if was.as_ref() != Some(&now)
        && let Err(error) = storage::folder().and_then(|folder| storage::save(&folder.join(FILE), &now))
    {
        log::line(format_args!("Cannot note that the news were seen: {error}"));
    }
}

fn open(window: &AppWindow, news: Vec<News>) {
    let texts = |notes: Vec<Note>| -> ModelRc<SharedString> {
        let texts: Vec<_> = notes
            .into_iter()
            .map(|note| language::pick(note.en, note.fr).into())
            .collect();
        ModelRc::new(VecModel::from(texts))
    };
    let rows: Vec<_> = news
        .into_iter()
        .map(|news| NewsOfVersion {
            version: distribution::label(&news.version).into(),
            new: texts(news.new),
            fixed: texts(news.fixed),
        })
        .collect();
    let shown = WhatsNew::get(window);
    shown.set_versions(ModelRc::new(VecModel::from(rows)));
    shown.set_open(true);
}

/// `first`: the first steps show instead.
pub fn connect(window: &AppWindow, first: bool) {
    let shown = WhatsNew::get(window);
    shown.set_known(!since(all(), None, VERSION).is_empty());
    let ui = slint::ComponentHandle::as_weak(window);
    shown.on_show(move || {
        if let Some(window) = ui.upgrade() {
            open(&window, since(all(), None, VERSION));
        }
    });
    let ui = slint::ComponentHandle::as_weak(window);
    shown.on_close(move || {
        let Some(window) = ui.upgrade() else { return };
        WhatsNew::get(&window).set_open(false);
        if !window.get_demo() {
            keep();
        }
    });
    if window.get_demo() {
        return;
    }
    let news = unseen(all(), kept(), first, VERSION);
    if news.is_empty() {
        keep();
    } else {
        // Seen once closed: not if the PC stops before.
        open(window, news);
        log::line(format_args!("News of {VERSION} shown."));
    }
}

/// Made-up news of two versions, for the previews.
#[cfg(test)]
pub fn show_sample(window: &AppWindow) {
    let note = |en: &str, fr: &str| Note {
        en: en.into(),
        fr: fr.into(),
    };
    let looks = note(
        "Thirty ready-made looks on the Lights page: one click, and every lit device follows.",
        "Trente ambiances toutes faites sur la page Lumières : un clic, et tous tes appareils éclairés suivent.",
    );
    let sound = note(
        "The sound of a wireless headset no longer crackles while its page is open.",
        "Le son d’un casque sans fil ne grésille plus quand sa page est ouverte.",
    );
    let mouse = note(
        "Attack Shark X3 Pro: its settings show up and can be changed.",
        "Attack Shark X3 Pro : ses réglages s’affichent et peuvent être changés.",
    );
    let of = |version: &str, new: &[&Note], fixed: &[&Note]| News {
        version: version.into(),
        new: new.iter().copied().cloned().collect(),
        fixed: fixed.iter().copied().cloned().collect(),
    };
    open(
        window,
        vec![
            of("0.1.3", &[&looks], &[&sound, &mouse]),
            of("0.1.2", &[&looks, &looks], &[&sound, &mouse, &sound]),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Vec<News> {
        ["0.1.4", "0.1.3", "0.1.2"]
            .map(|version| News {
                version: version.into(),
                new: Vec::new(),
                fixed: Vec::new(),
            })
            .into()
    }

    fn versions(news: &[News]) -> Vec<&str> {
        news.iter().map(|news| news.version.as_str()).collect()
    }

    fn at(version: &str) -> io::Result<Kept> {
        Ok(Kept {
            version: version.into(),
        })
    }

    fn missing() -> io::Result<Kept> {
        Err(io::ErrorKind::NotFound.into())
    }

    #[test]
    fn the_news_show_once_after_an_update_and_never_to_a_new_user() {
        let shown = |kept, first, current: &str| versions(&unseen(some(), kept, first, current)).join(" ");
        assert_eq!(shown(missing(), true, "0.1.3"), "", "a new user");
        assert_eq!(shown(missing(), false, "0.1.3"), "0.1.3", "from a version without news");
        assert_eq!(shown(at("0.1.2"), false, "0.1.3"), "0.1.3");
        assert_eq!(shown(at("0.1.2"), false, "0.1.4"), "0.1.4 0.1.3", "one was skipped");
        assert_eq!(shown(at("0.1.3"), false, "0.1.3"), "", "already seen");
        assert_eq!(shown(at("0.1.4"), false, "0.1.3"), "", "back to the one before");
        assert_eq!(shown(Err(io::ErrorKind::InvalidData.into()), false, "0.1.3"), "");
        assert_eq!(shown(at("0.1.4"), false, "0.1.5"), "", "nothing to say");
    }

    #[test]
    fn going_back_does_not_bring_news_again() {
        assert_eq!(seen_until(missing(), "0.1.3").version, "0.1.3");
        assert_eq!(seen_until(at("0.1.2"), "0.1.3").version, "0.1.3");
        assert_eq!(seen_until(at("0.1.4"), "0.1.3").version, "0.1.4");
        assert_eq!(seen_until(at("damaged"), "0.1.3").version, "0.1.3");
    }

    #[test]
    fn this_version_has_its_news_in_both_languages() {
        let news: Vec<News> = serde_json::from_str(NOTES).unwrap();
        let numbers: Vec<_> = news
            .iter()
            .map(|news| distribution::version(&news.version).unwrap())
            .collect();
        assert!(
            numbers.is_sorted_by(|newer, older| newer > older),
            "the newest first: {numbers:?}"
        );
        // The news came after 0.1.1.
        assert!(
            VERSION == "0.1.1" || news.iter().any(|news| news.version == VERSION),
            "docs/releases/news.json says nothing of {VERSION}"
        );
        for news in &news {
            assert!(!news.new.is_empty() || !news.fixed.is_empty(), "{}", news.version);
            for note in news.new.iter().chain(&news.fixed) {
                for text in [&note.en, &note.fr] {
                    let length = text.trim().chars().count();
                    assert!((1..=160).contains(&length), "{length} characters: {text}");
                }
            }
        }
    }
}
