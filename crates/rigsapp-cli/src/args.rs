//! Minimal argument parsing: options are taken out by name, what remains is positional.
//!
//! `--name value` options and `--flag` switches may appear anywhere after the command.

use std::str::FromStr;

/// Where a setting change goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persistence {
    /// Written to the profile in the device's internal memory: kept without Rigsapp (default).
    Permanent,
    /// Only the device's live setting (`--ram`): undone by a profile switch or a replug.
    Ram,
}

pub struct Args<'a> {
    words: Vec<&'a str>,
}

impl<'a> Args<'a> {
    pub fn new(words: &[&'a str]) -> Self {
        Self { words: words.to_vec() }
    }

    /// Takes `--name` out; returns whether it was there.
    pub fn flag(&mut self, name: &str) -> bool {
        match self.words.iter().position(|&word| word == name) {
            Some(index) => {
                self.words.remove(index);
                true
            }
            None => false,
        }
    }

    /// `--ram` selects a live-only change; the default is permanent.
    pub fn persistence(&mut self) -> Persistence {
        if self.flag("--ram") {
            Persistence::Ram
        } else {
            Persistence::Permanent
        }
    }

    /// Takes `--name <value>` out and parses the value.
    pub fn option<T: FromStr>(&mut self, name: &str) -> Result<Option<T>, String> {
        let Some(index) = self.words.iter().position(|&word| word == name) else {
            return Ok(None);
        };
        if index + 1 >= self.words.len() {
            return Err(format!("{name} needs a value"));
        }
        let value = self.words.remove(index + 1);
        self.words.remove(index);
        value
            .parse()
            .map(Some)
            .map_err(|_| format!("invalid value for {name}: {value}"))
    }

    /// The positional words left; an option nobody took is an error.
    pub fn positionals(self) -> Result<Vec<&'a str>, String> {
        match self.words.iter().find(|word| word.starts_with("--")) {
            Some(unknown) => Err(format!("unknown option {unknown}")),
            None => Ok(self.words),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_options_anywhere() {
        let mut args = Args::new(&["800", "--onboard", "3", "--ram"]);
        assert!(args.flag("--ram"));
        assert!(!args.flag("--yes"));
        assert_eq!(args.option::<u8>("--onboard"), Ok(Some(3)));
        assert_eq!(args.option::<u8>("--slot"), Ok(None));
        assert_eq!(args.positionals(), Ok(vec!["800"]));
    }

    #[test]
    fn reports_bad_options() {
        assert!(Args::new(&["--onboard"]).option::<u8>("--onboard").is_err());
        assert!(Args::new(&["--onboard", "x"]).option::<u8>("--onboard").is_err());
        assert!(Args::new(&["800", "--fast"]).positionals().is_err());
    }
}
