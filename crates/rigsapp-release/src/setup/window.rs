//! The setup's window: the one of the version to install, started from a temporary folder of our
//! own, which only asks and shows (`rigsapp_core::setup_talk`). So the setup, kept beside every
//! installed version, carries no window of its own.
use super::os;
use crate::{Result, ensure, package::Package};
use rigsapp_core::{
    language::pick,
    setup_talk::{Answer, Choices, Offer, Said, WINDOW, hear, say},
};
use std::{
    fs,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

/// Added to the folder the user chooses, unless it already has this name.
const NAME: &str = "Rigsapp";

pub struct Window {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    place: PathBuf,
}

impl Window {
    pub fn open(package: &Package<'_>, offer: Offer) -> Result<Self> {
        let place = std::env::temp_dir().join(format!("Rigsapp-Install-{}", std::process::id()));
        // Fails if it exists: only a folder made here is used, then removed.
        fs::create_dir(&place)?;
        Self::start(package, offer, &place).inspect_err(|_| {
            let _ = fs::remove_dir_all(&place);
        })
    }

    fn start(package: &Package<'_>, offer: Offer, place: &Path) -> Result<Self> {
        let mut child = Command::new(package.window(place)?)
            .arg(WINDOW)
            .current_dir(place)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let to = child.stdin.take().ok_or("no way to the window")?;
        let from = BufReader::new(child.stdout.take().ok_or("no way from the window")?);
        let mut window = Self {
            child,
            to,
            from,
            place: place.to_owned(),
        };
        window.say(&Said::Offer(offer));
        Ok(window)
    }

    /// A window closed meanwhile changes nothing to what is being done.
    pub fn say(&mut self, what: &Said) {
        let _ = say(&mut self.to, what);
    }

    /// What the user chose, and where; `None`: they gave up. `folder`: the one proposed.
    pub fn choices(&mut self, mut folder: PathBuf) -> Result<Option<(Choices, PathBuf)>> {
        while let Some(answer) = hear::<Answer>(&mut self.from)? {
            match answer {
                Answer::Install(choices) => {
                    os::over(choices.window);
                    return Ok(Some((choices, folder)));
                }
                Answer::Browse { window } => {
                    os::over(window);
                    let Some(chosen) = os::choose_folder()? else { continue };
                    if can_write(&chosen) {
                        folder = named(chosen);
                        self.say(&Said::Folder(folder.clone()));
                    } else {
                        os::info(pick(
                            "Rigsapp can’t write in this folder. Choose another one.",
                            "Rigsapp ne peut pas écrire dans ce dossier. Choisis-en un autre.",
                        ));
                    }
                }
            }
        }
        // Closed by the user, or by a trouble of its own that must not pass for a choice.
        ensure(self.child.wait()?.success(), "the setup's window stopped")?;
        Ok(None)
    }

    /// Tells what went wrong, until the user has read it.
    pub fn failed(mut self, problem: &str) {
        self.say(&Said::Failed(problem.to_owned()));
        let _ = self.child.wait();
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        os::over(0);
        self.say(&Said::Done);
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.place);
    }
}

fn named(folder: PathBuf) -> PathBuf {
    if folder.file_name().is_some_and(|name| name.eq_ignore_ascii_case(NAME)) {
        folder
    } else {
        folder.join(NAME)
    }
}

fn can_write(folder: &Path) -> bool {
    let trial = folder.join(format!("Rigsapp-{}", std::process::id()));
    fs::create_dir(&trial).is_ok() && fs::remove_dir(&trial).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_folder_gets_its_own_name_once() {
        assert_eq!(named(PathBuf::from("D:\\Apps")), PathBuf::from("D:\\Apps\\Rigsapp"));
        assert_eq!(named(PathBuf::from("D:\\rigsapp")), PathBuf::from("D:\\rigsapp"));
        assert!(can_write(&std::env::temp_dir()));
        assert!(!can_write(Path::new("Z:\\nowhere\\at all")));
    }
}
