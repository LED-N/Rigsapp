//! What the setup and its window tell each other. The setup has no window of its own: it starts
//! the one of the version it installs (`Rigsapp.exe --install`), which only asks and shows, and
//! they talk through that program's input and output, one line of JSON at a time.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;

/// The option that opens the setup's window.
pub const WINDOW: &str = "--install";
/// A line is a few choices and a folder at most.
const LONGEST: u64 = 64 * 1024;

/// From the setup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Said {
    /// The first line: what is about to be installed.
    Offer(Offer),
    /// The folder the user just chose with Windows' own dialog.
    Folder(PathBuf),
    Doing(Step),
    /// Nothing more to show: the window closes.
    Done,
    /// It did not work, and why. The window stays until the user closes it.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub version: String,
    /// The version already there, or words for it: an update, which asks nothing else.
    pub replaces: Option<String>,
    /// The virtual microphone is in this setup and not on this PC.
    pub cable: bool,
    /// Rigsapp runs: its voice stops for a moment.
    pub running: bool,
    /// A copy already starts with Windows, perhaps one put there by hand: the choice shown first.
    pub startup: bool,
    pub folder: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Files,
    /// Windows asks for the user's permission.
    Cable,
    Start,
}

/// From the window. Its end without a word: the user gave up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    /// Windows' dialog to choose a folder, over this window.
    Browse {
        window: isize,
    },
    Install(Choices),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub cable: bool,
    pub startup: bool,
    pub desktop: bool,
    /// The window what Windows asks goes over.
    pub window: isize,
}

pub fn say(to: &mut impl Write, what: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(what)?;
    line.push(b'\n');
    to.write_all(&line)?;
    to.flush()
}

/// The next line; `None`: the other one ended.
pub fn hear<T: DeserializeOwned>(from: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = Vec::new();
    from.by_ref().take(LONGEST).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&line)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_side_hears_what_the_other_says() {
        let offer = Said::Offer(Offer {
            version: "1.2.0".into(),
            replaces: None,
            cable: true,
            running: false,
            startup: true,
            folder: "C:\\Users\\Zoé\\Rigsapp".into(),
        });
        let mut line = Vec::new();
        for said in [&offer, &Said::Doing(Step::Cable), &Said::Failed("a\nb".into())] {
            say(&mut line, said).unwrap();
        }
        let mut from = line.as_slice();
        assert_eq!(hear::<Said>(&mut from).unwrap(), Some(offer));
        assert_eq!(hear::<Said>(&mut from).unwrap(), Some(Said::Doing(Step::Cable)));
        assert_eq!(hear::<Said>(&mut from).unwrap(), Some(Said::Failed("a\nb".into())));
        assert_eq!(hear::<Said>(&mut from).unwrap(), None);
        assert!(hear::<Answer>(&mut b"{}\n".as_slice()).is_err());
    }
}
