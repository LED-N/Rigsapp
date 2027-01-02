//! The profiles applied by themselves while a program is in front (a game, usually) or during
//! some hours of the day, and what they changed put back afterwards. A program's profile comes
//! before one that has hours. The active profile stays the active one. No
//! Win32 here: `tray.rs` tells which program is in front.
//!
//! The devices are reached from the devices' thread, in order: leaving a game undoes what
//! entering it did, even when the user goes back and forth faster than the devices answer.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use rigsapp_core::light_show::Light;
use rigsapp_devices::apply::{self, Applied, Before};
use rigsapp_devices::profiles as files;

use crate::app::{Notice, Wake};
use crate::devices::DeviceQueue;
use crate::log;
use crate::profiles::{failures, summary};
use crate::room::Step;
use crate::words::pick;

/// What the devices' thread does; other functions in the tests.
#[derive(Clone, Copy)]
struct Does {
    profile_of: fn(&str) -> Result<Option<String>, rigsapp_devices::Error>,
    profile_now: fn() -> Result<Option<String>, rigsapp_devices::Error>,
    enter: fn(&str) -> Result<(Applied, Before), rigsapp_devices::Error>,
    undo: fn(&Before) -> Result<Vec<apply::PartReport>, rigsapp_devices::Error>,
}

const DEVICES: Does = Does {
    profile_of: files::for_program,
    profile_now: || files::for_minute(minute_now()),
    enter: apply::apply_for_program,
    undo: apply::undo,
};

/// Since midnight, on the user's clock.
pub fn minute_now() -> u16 {
    let (now, _) = rigsapp_core::local_time::now();
    u16::from(now.hour) * 60 + u16::from(now.minute)
}

enum Finished {
    Entered(String, Result<(Applied, Lights), String>),
    Left(Result<Applied, String>),
}

/// What the profile in use changed: what leaving it undoes. Only the devices' thread uses it.
type Held = Arc<Mutex<Option<Before>>>;

/// What the keyboards that show effects show over their everyday lighting, by id.
type Lights = BTreeMap<String, Light>;

pub struct GameProfiles {
    queue: DeviceQueue,
    wake: Wake,
    does: Does,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
    /// The program in front, but for Rigsapp's own window.
    front: Option<String>,
    current: Option<String>,
    /// Off: only the profile the user chose.
    alone: bool,
    held: Held,
    lights: Lights,
    /// For [`crate::room`], not taken yet.
    steps: Vec<Step>,
}

impl GameProfiles {
    pub fn new(queue: DeviceQueue, wake: Wake) -> Self {
        Self::with(queue, wake, DEVICES)
    }

    fn with(queue: DeviceQueue, wake: Wake, does: Does) -> Self {
        let (done, finished) = mpsc::channel();
        Self {
            queue,
            wake,
            does,
            done,
            finished,
            front: None,
            current: None,
            alone: true,
            held: Held::default(),
            lights: Lights::new(),
            steps: Vec::new(),
        }
    }

    /// The profile in use because of the program in front, or of the hour.
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// The keyboards' lighting in the profile in use (`Keyboards::profile_lights`).
    pub fn lights(&self) -> &Lights {
        &self.lights
    }

    /// Program `program` is in front now. `first`: called before the devices are asked anything.
    /// `true`: they were.
    pub fn in_front(&mut self, program: &str, first: impl FnOnce()) -> bool {
        if self.front.as_deref() == Some(program) {
            return false;
        }
        self.front = Some(program.to_owned());
        self.look(first)
    }

    /// The profiles or the hour changed, or may have: the one in use may be another.
    pub fn look(&mut self, first: impl FnOnce()) -> bool {
        let wanted = if self.alone { self.wanted_now() } else { None };
        if wanted == self.current {
            return false;
        }
        first();
        match &wanted {
            Some(name) => self.enter(name.clone()),
            None => self.leave(),
        }
        self.current = wanted;
        true
    }

    /// Whether a profile may come by itself. To be followed by [`GameProfiles::look`].
    pub fn set_alone(&mut self, alone: bool) {
        self.alone = alone;
    }

    fn wanted_now(&self) -> Option<String> {
        let of_program = match &self.front {
            Some(front) => (self.does.profile_of)(front),
            None => Ok(None),
        };
        of_program
            .and_then(|wanted| wanted.map_or_else(self.does.profile_now, |name| Ok(Some(name))))
            .unwrap_or_else(|error| {
                log::line(format_args!("Profiles not readable, none in use by itself: {error}"));
                None
            })
    }

    /// A device came back without what the profile in use had set: it is applied again.
    pub fn again(&self) {
        if let Some(name) = &self.current {
            self.enter(name.clone());
        }
    }

    /// The user chose a profile: it replaces what the program's one did, and nothing is undone
    /// when the program leaves. To call before the profile is applied.
    pub fn replaced(&mut self) {
        self.lights.clear();
        let held = Arc::clone(&self.held);
        self.queue.run(move || drop(take(&held)));
    }

    /// The service stops: the devices go back to the active profile. Something to wait for, if
    /// a profile was in use.
    pub fn stop(&mut self) -> Option<Receiver<()>> {
        self.current.take()?;
        self.front = None;
        self.leave();
        let (done, stopped) = mpsc::channel();
        self.queue.run(move || {
            let _ = done.send(());
        });
        Some(stopped)
    }

    fn enter(&self, name: String) {
        let does = self.does;
        self.send(move |held| {
            // Another program's profile, or this one's before a replug.
            let undone = take(held).map(|before| (does.undo)(&before));
            let result = (does.enter)(&name).map(|(applied, before)| {
                let lights = before.lights.clone();
                *held.lock().unwrap_or_else(PoisonError::into_inner) = Some(before);
                (applied, lights)
            });
            let left = undone.map(|undone| Finished::Left(left(undone)));
            let entered = Finished::Entered(name, result.map_err(|error| error.to_string()));
            left.into_iter().chain([entered]).collect()
        });
    }

    fn leave(&self) {
        let does = self.does;
        self.send(move |held| {
            let undone = take(held).map(|before| Finished::Left(left((does.undo)(&before))));
            undone.into_iter().collect()
        });
    }

    fn send(&self, job: impl FnOnce(&Held) -> Vec<Finished> + Send + 'static) {
        let (held, done, wake) = (Arc::clone(&self.held), self.done.clone(), self.wake.clone());
        self.queue.run(move || {
            for finished in job(&held) {
                let _ = done.send(finished);
            }
            wake();
        });
    }

    /// What the room has to follow, as [`GameProfiles::take_finished`] learnt it.
    pub fn take_steps(&mut self) -> Vec<Step> {
        std::mem::take(&mut self.steps)
    }

    /// What the devices' thread did since the last call: whether it did anything, and what the
    /// user should know.
    pub fn take_finished(&mut self) -> (bool, Vec<Notice>) {
        let mut notices = Vec::new();
        let mut any = false;
        while let Ok(finished) = self.finished.try_recv() {
            any = true;
            let (title, result) = match finished {
                Finished::Entered(name, result) => {
                    match &result {
                        Ok((applied, _)) => {
                            log::line(format_args!("Profile {name} in use for now: {}.", summary(applied)))
                        }
                        Err(error) => log::line(format_args!("Profile {name} not put in use: {error}")),
                    }
                    let result = result.map(|(applied, lights)| {
                        // Another program may already be in front.
                        self.lights = if self.current.is_some() { lights } else { Lights::new() };
                        self.steps.push(Step::Enter(applied.room.clone()));
                        applied
                    });
                    (
                        pick(
                            format!("Profile {name} not fully applied"),
                            format!("Profil {name} appliqué en partie"),
                        ),
                        result,
                    )
                }
                Finished::Left(result) => {
                    self.lights.clear();
                    self.steps.push(Step::Leave);
                    match &result {
                        Ok(applied) => log::line(format_args!("The usual settings are back: {}.", summary(applied))),
                        Err(error) => log::line(format_args!("What the profile in use changed stays: {error}")),
                    }
                    (
                        pick(
                            "Your usual settings are not all back",
                            "Tes réglages habituels ne sont pas tous revenus",
                        )
                        .to_owned(),
                        result,
                    )
                }
            };
            match result {
                Ok(applied) if applied.failed() == 0 => {}
                Ok(applied) => notices.push(Notice::new(&title, failures(&applied))),
                Err(error) => notices.push(Notice::failed(&title, &error)),
            }
        }
        (any, notices)
    }
}

fn take(held: &Held) -> Option<Before> {
    held.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// What was undone, told like a profile.
fn left(undone: Result<Vec<apply::PartReport>, rigsapp_devices::Error>) -> Result<Applied, String> {
    undone
        .map(|parts| Applied {
            profile: String::new(),
            parts,
            room: apply::Room::default(),
        })
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::devices::DeviceThread;

    /// What the devices were asked, in order.
    static DONE: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn note(what: &str) {
        DONE.lock().unwrap().push(what.to_owned());
    }

    /// The hour has a profile of its own.
    static NIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    const FAKE: Does = Does {
        profile_now: || {
            Ok(NIGHT
                .load(std::sync::atomic::Ordering::Relaxed)
                .then(|| "Night".to_owned()))
        },
        profile_of: |program| {
            Ok(match program {
                "cs2.exe" => Some("FPS".to_owned()),
                "lol.exe" => Some("Moba".to_owned()),
                "broken.exe" => Some("Broken".to_owned()),
                _ => None,
            })
        },
        enter: |name| {
            note(name);
            if name == "Broken" {
                return Err("no profile \"Broken\"".into());
            }
            let applied = Applied {
                profile: name.to_owned(),
                parts: Vec::new(),
                room: apply::Room::default(),
            };
            let mut before = Before::default();
            before.lights.insert("apex".to_owned(), Light::default());
            Ok((applied, before))
        },
        undo: |_| {
            note("undo");
            Ok(Vec::new())
        },
    };

    #[test]
    fn a_program_has_its_profile_only_while_it_is_in_front() {
        let mut thread = DeviceThread::start().unwrap();
        let mut games = GameProfiles::with(thread.queue(), Arc::new(|| {}), FAKE);
        let done = |games: &mut GameProfiles| {
            let (sent, received) = mpsc::channel();
            games.queue.run(move || sent.send(()).unwrap());
            received.recv_timeout(Duration::from_secs(5)).unwrap();
            let (_, notices) = games.take_finished();
            (std::mem::take(&mut *DONE.lock().unwrap()), notices)
        };
        assert!(!games.in_front("explorer.exe", || {}));
        assert!(games.in_front("cs2.exe", || {}) && !games.in_front("cs2.exe", || {}));
        assert_eq!(games.current(), Some("FPS"));
        assert_eq!(done(&mut games).0, ["FPS"]);
        assert!(games.lights().contains_key("apex"));
        games.again();
        assert_eq!(done(&mut games).0, ["undo", "FPS"]);
        // From one game to another, then to none.
        assert!(games.in_front("lol.exe", || {}) && games.in_front("explorer.exe", || {}));
        assert_eq!(done(&mut games).0, ["undo", "Moba", "undo"]);
        assert_eq!(games.current(), None);
        assert!(games.lights().is_empty());

        assert_eq!(games.take_steps().len(), 6);

        // The night has one too, and gives way to a game.
        NIGHT.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(games.look(|| {}) && !games.look(|| {}));
        assert_eq!(games.current(), Some("Night"));
        assert!(games.in_front("cs2.exe", || {}) && games.in_front("explorer.exe", || {}));
        assert_eq!(done(&mut games).0, ["Night", "undo", "FPS", "undo", "Night"]);
        // The user wants none by itself, then wants them again.
        games.set_alone(false);
        assert!(games.look(|| {}) && !games.in_front("cs2.exe", || {}));
        assert_eq!(games.current(), None);
        assert_eq!(done(&mut games).0, ["undo"]);
        games.set_alone(true);
        assert!(games.in_front("explorer.exe", || {}));
        assert_eq!(done(&mut games).0, ["Night"]);
        NIGHT.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(games.look(|| {}));
        assert_eq!(done(&mut games).0, ["undo"]);

        // The user's own choice meanwhile is not undone.
        games.in_front("cs2.exe", || {});
        games.replaced();
        assert!(games.lights().is_empty());
        games.in_front("explorer.exe", || {});
        assert_eq!(done(&mut games).0, ["FPS"]);

        games.in_front("broken.exe", || {});
        let (_, notices) = done(&mut games);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].text.contains("Broken"));

        games.in_front("cs2.exe", || {});
        games.stop().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(done(&mut games).0, ["FPS", "undo"]);
        assert!(games.stop().is_none());
        thread.stop();
    }
}
