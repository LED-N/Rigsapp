//! `friend-test`: the console side of the test for the owner of a device nobody tried (see
//! `rigsapp_devices::friend_test`). In the friend's language, unlike the other commands: it is
//! not for developers.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use rigsapp_core::console;
use rigsapp_core::language::pick;
use rigsapp_core::process_list::running_processes;
use rigsapp_devices::friend_test::{self, Talk};

use crate::CliResult;

const PROGRAMS: &[&str] = &["Rigsapp.exe", "rigsapp-service.exe"];

/// What a thread of its own hears: a line can then be waited for along with Ctrl+C, which a read
/// of the console would not let go.
enum Heard {
    Line(String),
    Stop,
}

struct Console {
    heard: Receiver<Heard>,
    stopped: bool,
    file: PathBuf,
}

impl Console {
    fn new(file: PathBuf) -> io::Result<Self> {
        let (tell, heard) = mpsc::channel();
        let stop = tell.clone();
        console::on_ctrl_c(move || {
            let _ = stop.send(Heard::Stop);
        })?;
        // It ends with the program, asleep in the console.
        thread::Builder::new().name("typed lines".to_owned()).spawn(move || {
            loop {
                let mut line = String::new();
                let next = match io::stdin().read_line(&mut line) {
                    Ok(0) | Err(_) => Heard::Stop,
                    Ok(_) => Heard::Line(line),
                };
                let ends = matches!(next, Heard::Stop);
                if tell.send(next).is_err() || ends {
                    return;
                }
            }
        })?;
        Ok(Self {
            heard,
            stopped: false,
            file,
        })
    }
}

impl Talk for Console {
    fn say(&mut self, line: &str) {
        println!("{line}");
    }

    fn hear(&mut self) -> Option<String> {
        if self.stopped {
            return None;
        }
        // Enter pressed several times before the question is no answer to it.
        while let Ok(heard) = self.heard.try_recv() {
            if matches!(heard, Heard::Stop) {
                self.stopped = true;
                return None;
            }
        }
        match self.heard.recv() {
            Ok(Heard::Line(line)) => Some(line),
            Ok(Heard::Stop) | Err(_) => {
                self.stopped = true;
                None
            }
        }
    }

    fn wants_to_stop(&mut self) -> bool {
        loop {
            match self.heard.try_recv() {
                Ok(Heard::Line(_)) => {}
                Ok(Heard::Stop) | Err(TryRecvError::Disconnected) => self.stopped = true,
                Err(TryRecvError::Empty) => return self.stopped,
            }
            if self.stopped {
                return true;
            }
        }
    }

    fn save(&mut self, report: &str) -> Result<(), rigsapp_devices::Error> {
        // A byte order mark: any Windows editor then reads the accents.
        fs::write(&self.file, format!("\u{FEFF}{}", report.replace('\n', "\r\n")))?;
        Ok(())
    }
}

pub fn run(file: Option<&str>) -> CliResult {
    let running = running_processes()?;
    if running
        .iter()
        .any(|process| PROGRAMS.iter().any(|name| process.name.eq_ignore_ascii_case(name)))
    {
        return Err(
            pick("Rigsapp is open. Quit it (right-click its icon next to the clock, then Quit), and run this test again.", "Rigsapp est ouvert. Quitte-le (clic droit sur son icône près de l'horloge, puis Quitter), et relance ce test.")
                .into(),
        );
    }
    let file = file.unwrap_or_else(|| pick("rigsapp-result.txt", "resultat-rigsapp.txt"));
    let mut console = Console::new(Path::new(file).to_owned())?;
    let finished = friend_test::run(&mut console);
    console::clear_ctrl_c();
    println!();
    if finished? {
        println!(
            "{}",
            pick(
                format!("The test is done. The result is in {file}."),
                format!("Le test est fini. Le résultat est dans {file}."),
            )
        );
    } else {
        println!(
            "{}",
            pick(
                format!("Test stopped. What was found so far is in {file}: it is already useful."),
                format!("Test arrêté. Ce qui a été trouvé jusque-là est dans {file} : il est déjà utile."),
            )
        );
    }
    Ok(())
}
