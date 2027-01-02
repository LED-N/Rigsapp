//! No text of Rigsapp may be forgotten in one of its two languages: these tests read the
//! sources. English is what `ui/*.slint` says, French is in `lang/`; the texts made in Rust give
//! both at once.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const FRENCH: &str = include_str!("../lang/fr/LC_MESSAGES/rigsapp-gui.po");

/// A text and the context that tells it from the same words elsewhere ("" : none).
type Text = (String, String);

fn here() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn sources(folder: &Path, extension: &str) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(sources(&path, extension));
        } else if path.extension().is_some_and(|known| known == extension) {
            let text = fs::read_to_string(&path).unwrap();
            found.push((path, text));
        }
    }
    found
}

/// The string that starts at the quote `text` begins with, unescaped, and what follows it.
fn string(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('"')?.char_indices();
    let mut read = String::new();
    while let Some((at, next)) = chars.next() {
        match next {
            '"' => return Some((read, &text[at + 2..])),
            '\\' => match chars.next()?.1 {
                'n' => read.push('\n'),
                escaped => read.push(escaped),
            },
            other => read.push(other),
        }
    }
    None
}

/// Every text the window asks a translation of, and where.
fn asked() -> Vec<(Text, String)> {
    let mut all = Vec::new();
    for (path, source) in sources(&here().join("ui"), "slint") {
        let mut rest = source.as_str();
        while let Some(at) = rest.find("@tr(") {
            rest = rest[at + 4..].trim_start();
            let line = source[..source.len() - rest.len()].lines().count();
            let place = format!("{}:{line}", path.file_name().unwrap().display());
            let (first, after) = string(rest).unwrap_or_else(|| panic!("{place}: @tr without a text"));
            let text = match after.trim_start().strip_prefix("=>") {
                Some(text) => (first, string(text.trim_start()).unwrap().0),
                None => (String::new(), first),
            };
            all.push((text, place));
        }
    }
    all
}

/// What the French file holds, a plural by its first form.
fn translated() -> Vec<(Text, String)> {
    let mut all = Vec::new();
    // Git may have written the file with Windows' line ends.
    let french = FRENCH.replace("\r\n", "\n");
    for entry in french.split("\n\n") {
        let mut fields: BTreeMap<&str, String> = BTreeMap::new();
        let mut current = "";
        for line in entry.lines().filter(|line| !line.starts_with('#')) {
            let quote = line.find('"').unwrap_or_else(|| panic!("not understood: {line}"));
            if quote > 0 {
                current = line[..quote].trim();
            }
            fields
                .entry(current)
                .or_default()
                .push_str(&string(&line[quote..]).unwrap().0);
        }
        let mut take = |field| fields.remove(field).unwrap_or_default();
        let (context, english) = (take("msgctxt"), take("msgid"));
        let french = take("msgstr") + &take("msgstr[0]");
        // The first one is about the file itself.
        if !english.is_empty() {
            all.push(((context, english), french));
        }
    }
    all
}

/// The values put in a text: "{}", "{0}", "{name}", in any order.
fn values(text: &str) -> Vec<&str> {
    let mut found: Vec<&str> = text
        .split('{')
        .skip(1)
        .filter_map(|after| after.split_once('}'))
        .map(|(name, _)| name)
        .collect();
    found.sort_unstable();
    found
}

fn none(problems: &[String], what: &str) {
    assert!(problems.is_empty(), "{what}:\n{}", problems.join("\n"));
}

#[test]
fn every_text_of_the_window_has_its_french() {
    let french: BTreeMap<Text, String> = translated().into_iter().collect();
    let asked = asked();
    assert!(asked.len() > 3000, "only {} texts found", asked.len());
    let missing: Vec<String> = asked
        .iter()
        .filter(|(text, _)| french.get(text).is_none_or(String::is_empty))
        .map(|((context, english), place)| format!("{place}: {context} {english:?}"))
        .collect();
    none(&missing, "without French, add them to the .po file");
}

#[test]
fn the_french_file_holds_each_text_once_and_nothing_else() {
    let asked: Vec<Text> = asked().into_iter().map(|(text, _)| text).collect();
    let translated: Vec<Text> = translated().into_iter().map(|(text, _)| text).collect();
    let unused: Vec<String> = translated
        .iter()
        .filter(|text| !asked.contains(text))
        .map(|text| format!("{text:?}"))
        .collect();
    none(&unused, "in the .po file, no longer in the window");
    let mut once = translated.clone();
    once.sort();
    let twice: Vec<String> = once
        .windows(2)
        .filter(|pair| pair[0] == pair[1])
        .map(|pair| format!("{:?}", pair[0]))
        .collect();
    none(&twice, "twice in the .po file");
}

#[test]
fn both_languages_show_the_same_values() {
    let different: Vec<String> = translated()
        .iter()
        .filter(|((_, english), french)| values(english) != values(french))
        .map(|((_, english), french)| format!("{english:?} / {french:?}"))
        .collect();
    none(&different, "not the same {}");
}

#[test]
fn the_english_is_english_and_the_name_is_right() {
    let accents = "àâçèéêëîïôùûœÀÂÇÈÉÊÎÔ«»";
    let mut wrong: Vec<String> = asked()
        .iter()
        .filter(|((_, english), _)| {
            english.contains("RigsApp")
                || english.contains(|letter| accents.contains(letter))
                // French spaces its colons and question marks.
                || [" :", " ?", " !", " %", "\u{A0}"].iter().any(|sign| english.contains(sign))
        })
        .map(|((_, english), place)| format!("{place}: {english:?}"))
        .collect();
    wrong.extend(
        translated()
            .iter()
            .filter(|(_, french)| french.contains("RigsApp"))
            .map(|(_, french)| format!("{french:?}")),
    );
    none(&wrong, "to correct");
}

/// A sentence written straight in the window would stay in English for everybody.
#[test]
fn no_sentence_of_the_window_skips_the_translation() {
    let mut found = Vec::new();
    for (path, source) in sources(&here().join("ui"), "slint") {
        // "// names" starts a list of names, up to the end of its function.
        let mut names = false;
        for (line, code) in source.lines().enumerate() {
            let code = code.trim();
            names = (names || code.starts_with("// names")) && code != "}";
            if names || code.starts_with("//") {
                continue;
            }
            let mut rest = code;
            while let Some(at) = rest.find('"') {
                let before = rest[..at].trim_end();
                let Some((text, after)) = string(&rest[at..]) else {
                    break;
                };
                rest = after;
                // A path is drawn, not read.
                let drawn = text.starts_with('M') && text.contains(|sign: char| sign.is_ascii_digit());
                let words = text
                    .split(' ')
                    .filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() > 1);
                if words.count() >= 2
                    && !drawn
                    && !before.ends_with("@tr(")
                    && !before.ends_with("=>")
                    // The second form of a plural.
                    && !before.ends_with(" |")
                    && !before.ends_with("==")
                    && !before.ends_with("from")
                    && !NAMES.contains(&text.as_str())
                {
                    found.push(format!(
                        "{}:{}: {text:?}",
                        path.file_name().unwrap().display(),
                        line + 1
                    ));
                }
            }
        }
    }
    none(&found, "put them in @tr(...)");
}

/// Names, the same in every language.
const NAMES: &[&str] = &[
    "CABLE Output",
    "Corsair H100i Platinum",
    "DTS Headphone:X",
    "Dolby Atmos",
    "DualSense / DualShock 4",
    "Microsoft Store",
    "Segoe UI Variable Text",
    "Steam Controller 2015 · USB",
    "Steam Controller 2026",
    "Windows Sonic",
    "Xbox / Windows",
    "Rigsapp speaks English",
];

/// The notifications, and the questions of the setup, are made in Rust: each is given by
/// `pick(english, french)`, never as one text.
#[test]
fn every_notification_and_question_is_in_both_languages() {
    let calls = [
        "Notice::new(",
        "Notice::failed(",
        "os::info(",
        "os::ask(",
        "os::confirm(",
        "os::error(",
    ];
    let crates = here().parent().unwrap();
    let mut found = Vec::new();
    let mut seen = 0;
    for (path, source) in [
        sources(&crates.join("rigsapp-service/src"), "rs"),
        sources(&crates.join("rigsapp-release/src"), "rs"),
    ]
    .concat()
    {
        for call in calls {
            for (at, _) in source.match_indices(call) {
                seen += 1;
                let said = source[at + call.len()..].trim_start().trim_start_matches('&');
                if said.starts_with('"') || said.starts_with("format!") {
                    let line = source[..at].lines().count();
                    found.push(format!("{}:{line}", path.display()));
                }
            }
        }
    }
    assert!(seen > 40, "only {seen} found");
    none(&found, "in one language only");
}
