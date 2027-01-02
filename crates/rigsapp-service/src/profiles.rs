use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_core::device_db::DeviceDb;
use rigsapp_devices::apply::{self, Applied, Outcome, PartReport};
use rigsapp_devices::keyboard;
use rigsapp_devices::lighting;
use rigsapp_devices::open::Family;
use rigsapp_devices::profiles::{self, Profile};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{PartOutcome, PartResult, ReplyBody};

use crate::app::{Notice, Wake};
use crate::devices::DeviceQueue;
use crate::log;
use crate::room::Step;
use crate::words::{self, pick};

/// Who asked for a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    Menu,
    /// A client of the local channel, and its request's id: the reply goes to it.
    Client(ClientId, u32),
}

/// Why what a replug undoes is applied again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restore {
    /// The service starts: Windows started, or the keyboard was replugged meanwhile.
    AtStart,
    /// Devices came back.
    Replugged,
}

enum Job {
    Apply {
        name: String,
        store: bool,
        asker: Asker,
    },
    /// `only`: the ids of the devices to do (`None`: all).
    Restore {
        only: Option<Vec<String>>,
        why: Restore,
    },
}

enum Finished {
    Applied {
        name: String,
        asker: Asker,
        result: Result<Applied, String>,
    },
    Restored {
        why: Restore,
        result: Result<Option<Applied>, String>,
        /// The keyboards no profile sets, shown again at the brightness Rigsapp remembers.
        brightness: Result<Vec<PartReport>, String>,
    },
}

/// A reply for the local channel, once a job is done.
pub struct Reply {
    pub client: ClientId,
    pub id: u32,
    pub body: ReplyBody,
}

/// What the jobs that finished left on the devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shows {
    AsBefore,
    /// What they already should show was sent again.
    Again,
    /// A profile was applied.
    Profile,
}

/// The "Profiles" submenu.
#[derive(Debug, Clone, Default)]
pub struct ProfilesMenu {
    /// The profiles' names, sorted.
    pub names: Vec<String>,
    /// For each of them, the colours it puts on the devices, from left to right.
    pub lights: Vec<Vec<[u8; 3]>>,
    /// For each of them, the games it is applied for by itself.
    pub games: Vec<Vec<String>>,
    pub active: Option<String>,
    /// The profiles cannot be listed: why.
    pub error: Option<String>,
}

impl ProfilesMenu {
    pub fn is_active(&self, name: &str) -> bool {
        self.active
            .as_deref()
            .is_some_and(|active| active.eq_ignore_ascii_case(name))
    }
}

pub struct Profiles {
    queue: DeviceQueue,
    wake: Wake,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
    /// To know a device plugged in by its USB IDs.
    db: Option<DeviceDb>,
    /// Devices back since the replug timer started: done when it fires.
    arrived: Vec<String>,
}

impl Profiles {
    /// Applies again what the active profile sets on devices that forget it when unplugged.
    pub fn start(queue: DeviceQueue, wake: Wake) -> Self {
        let (done, finished) = mpsc::channel();
        let db = match DeviceDb::builtin() {
            Ok(db) => Some(db),
            Err(error) => {
                log::line(format_args!(
                    "Device database not readable ({error}): replugs are not noticed."
                ));
                None
            }
        };
        let profiles = Self {
            queue,
            wake,
            done,
            finished,
            db,
            arrived: Vec::new(),
        };
        profiles.send(Job::Restore {
            only: None,
            why: Restore::AtStart,
        });
        profiles
    }

    fn send(&self, job: Job) {
        let done = self.done.clone();
        let wake = self.wake.clone();
        self.queue.run(move || {
            if done.send(run(job)).is_ok() {
                wake();
            }
        });
    }

    /// Applies profile `name` (and stores it with `store`); the result comes back through
    /// [`Profiles::take_finished`].
    pub fn apply(&self, name: &str, store: bool, asker: Asker) {
        self.send(Job::Apply {
            name: name.to_owned(),
            store,
            asker,
        });
    }

    /// A HID device was plugged in: `true` if it is a device that forgets a profile when
    /// unplugged (the caller then waits for the others to settle: a keyboard shows several
    /// collections, one by one, and needs a moment before it answers).
    pub fn device_arrived(&mut self, vendor_id: u16, product_id: u16) -> bool {
        let Some(spec) = self.db.as_ref().and_then(|db| db.find(vendor_id, product_id)) else {
            return false;
        };
        if !Family::of(spec.protocol).forgets_on_replug() {
            return false;
        }
        if !self.arrived.contains(&spec.id) {
            self.arrived.push(spec.id.clone());
        }
        true
    }

    /// The PC woke up: a keyboard that only shows what Rigsapp sends may have lost it, without
    /// being seen to leave. `true` if there is such a device in the base (the caller then waits
    /// for the USB devices to settle).
    pub fn woke_up(&mut self) -> bool {
        let Some(db) = &self.db else { return false };
        for spec in db.devices() {
            let family = Family::of(spec.protocol);
            if family.forgets_on_replug() && !family.stores_colours() && !self.arrived.contains(&spec.id) {
                self.arrived.push(spec.id.clone());
            }
        }
        !self.arrived.is_empty()
    }

    /// The devices plugged in have settled: the active profile's part on them is applied again.
    pub fn replug_settled(&mut self) {
        if self.arrived.is_empty() {
            return;
        }
        let only = std::mem::take(&mut self.arrived);
        log::line(format_args!("Back, or awake again: {}.", only.join(", ")));
        self.send(Job::Restore {
            only: Some(only),
            why: Restore::Replugged,
        });
    }

    /// What the devices' thread finished since the last call: the replies to send, and what
    /// to tell the user (the menu's choices and the restores; a client shows its own result),
    /// and what the devices show since. `room`: what the profiles set of it.
    pub fn take_finished(&self, room: &mut Vec<Step>) -> (Vec<Reply>, Vec<Notice>, Shows) {
        let mut replies = Vec::new();
        let mut notices = Vec::new();
        let mut shows = Shows::AsBefore;
        while let Ok(finished) = self.finished.try_recv() {
            match finished {
                Finished::Applied { name, asker, result } => {
                    shows = Shows::Profile;
                    let by = match asker {
                        Asker::Menu => "the menu".to_owned(),
                        Asker::Client(client, _) => format!("client {}", client.0),
                    };
                    match &result {
                        Ok(applied) => {
                            room.push(Step::Keep(applied.room.clone()));
                            log::line(format_args!(
                                "Profile {} applied (from {by}): {}.",
                                applied.profile,
                                summary(applied)
                            ));
                        }
                        Err(error) => log::line(format_args!("Profile {name} not applied (from {by}): {error}")),
                    }
                    match asker {
                        Asker::Client(client, id) => replies.push(Reply {
                            client,
                            id,
                            body: reply_body(result),
                        }),
                        Asker::Menu => notices.extend(menu_notice(&name, &result)),
                    }
                }
                Finished::Restored {
                    why,
                    result,
                    brightness,
                } => {
                    shows = shows.max(Shows::Again);
                    let when = match why {
                        Restore::AtStart => "at start",
                        Restore::Replugged => "after a replug",
                    };
                    match result {
                        Ok(None) => {}
                        Ok(Some(applied)) => {
                            log::line(format_args!(
                                "Profile {} applied again {when}: {}.",
                                applied.profile,
                                summary(&applied)
                            ));
                            if applied.failed() > 0 {
                                notices.push(Notice::new(
                                    &pick(
                                        format!("Profile {} not applied again", applied.profile),
                                        format!("Profil {} non réappliqué", applied.profile),
                                    ),
                                    failures(&applied),
                                ));
                            }
                        }
                        Err(error) => log::line(format_args!(
                            "The active profile could not be applied again {when}: {error}"
                        )),
                    }
                    match brightness {
                        Ok(parts) => {
                            for part in parts {
                                match part.outcome {
                                    Outcome::Applied(lines) => {
                                        log::line(format_args!("{} {when}: {}.", part.part, lines.join(", ")))
                                    }
                                    Outcome::Skipped(_) => {}
                                    Outcome::Failed(error) => log::line(format_args!(
                                        "{}: what Rigsapp remembers for it could not be shown again {when}: {error}",
                                        part.part
                                    )),
                                }
                            }
                        }
                        Err(error) => log::line(format_args!(
                            "What Rigsapp remembers for the keyboards could not be shown again {when}: {error}"
                        )),
                    }
                }
            }
        }
        (replies, notices, shows)
    }
}

/// The colours of the first keyboard a profile lights: those of what moves on most of its keys,
/// or those it stands still with.
fn lights(profile: &Profile) -> Vec<[u8; 3]> {
    const MOST: usize = 8;
    let moving = profile
        .devices
        .values()
        .filter_map(|device| device.effects.layers.iter().max_by_key(|layer| layer.keys.len()));
    let still = || {
        let device = profile.devices.values().find(|device| !device.colours.is_empty())?;
        let mut colours: Vec<[u8; 3]> = Vec::new();
        for (_, colour) in &device.colours {
            if let Some(colour) = lighting::rgb(colour).filter(|colour| !colours.contains(colour)) {
                colours.push(colour);
            }
        }
        Some(colours)
    };
    let mut colours: Vec<[u8; 3]> = moving
        .map(|layer| layer.effect.stops.iter().map(|stop| stop.colour.0).collect())
        .find(|colours: &Vec<_>| !colours.is_empty())
        .or_else(still)
        .unwrap_or_default();
    colours.truncate(MOST);
    colours
}

/// The "Profiles" submenu, as the files are now.
pub fn menu() -> ProfilesMenu {
    match profiles::list() {
        Ok(listed) => {
            let mut menu = ProfilesMenu {
                active: active(),
                ..ProfilesMenu::default()
            };
            for one in listed {
                let profile = one.profile.unwrap_or_default();
                menu.lights.push(lights(&profile));
                menu.games.push(profile.programs);
                menu.names.push(one.name);
            }
            menu
        }
        Err(error) => ProfilesMenu {
            error: Some(error.to_string()),
            ..ProfilesMenu::default()
        },
    }
}

/// The active profile (read from its file each time: the CLI may change it).
pub fn active() -> Option<String> {
    profiles::active().ok().flatten()
}

/// The profiles' folder, created if needed (to open it in Explorer).
pub fn folder() -> Result<std::path::PathBuf, String> {
    let folder = profiles::folder().map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&folder).map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
    Ok(folder)
}

/// On the devices' thread.
fn run(job: Job) -> Finished {
    match job {
        Job::Apply { name, store, asker } => Finished::Applied {
            result: apply::apply_named(&name, store).map_err(|error| error.to_string()),
            name,
            asker,
        },
        Job::Restore { only, why } => Finished::Restored {
            why,
            result: apply::restore_active(only.as_deref()).map_err(|error| error.to_string()),
            brightness: keyboard::restore_look(only.as_deref()).map_err(|error| error.to_string()),
        },
    }
}

fn reply_body(result: Result<Applied, String>) -> ReplyBody {
    match result {
        Ok(applied) => ReplyBody::ProfileApplied {
            profile: applied.profile,
            parts: applied
                .parts
                .into_iter()
                .map(|part| PartResult {
                    part: part.part,
                    outcome: match part.outcome {
                        Outcome::Applied(lines) => PartOutcome::Applied { lines },
                        Outcome::Skipped(reason) => PartOutcome::Skipped { reason },
                        Outcome::Failed(error) => PartOutcome::Failed { error },
                    },
                })
                .collect(),
        },
        Err(message) => ReplyBody::Error { message },
    }
}

/// From the menu, the user sees no output: a notification when something was not done.
fn menu_notice(name: &str, result: &Result<Applied, String>) -> Option<Notice> {
    match result {
        Err(error) => Some(Notice::failed(
            &pick(
                format!("Profile {name} not applied"),
                format!("Profil {name} non appliqué"),
            ),
            error,
        )),
        Ok(applied) if applied.failed() > 0 => Some(Notice::new(
            &pick(
                format!("Profile {} not fully applied", applied.profile),
                format!("Profil {} appliqué en partie", applied.profile),
            ),
            failures(applied),
        )),
        Ok(_) => None,
    }
}

/// "Logitech G502 HERO: onboard profile 3 active (was 2); Corsair K70 LUX RGB: skipped, not
/// plugged in", for the log.
pub(crate) fn summary(applied: &Applied) -> String {
    if applied.parts.is_empty() {
        return "it sets nothing".to_owned();
    }
    applied
        .parts
        .iter()
        .map(|part| match &part.outcome {
            Outcome::Applied(lines) => format!("{}: {}", part.part, lines.join(", ")),
            Outcome::Skipped(reason) => format!("{}: skipped, {reason}", part.part),
            Outcome::Failed(error) => format!("{}: FAILED, {error}", part.part),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub(crate) fn failures(applied: &Applied) -> String {
    applied
        .parts
        .iter()
        .filter_map(|part| match &part.outcome {
            Outcome::Failed(error) => {
                let name = match part.part.as_str() {
                    "Microphone" => pick("Microphone", "Micro"),
                    name => name,
                };
                let reason = words::reason(error);
                Some(pick(format!("{name}: {reason}"), format!("{name}\u{A0}: {reason}")))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applied() -> Applied {
        Applied {
            room: rigsapp_devices::apply::Room::default(),
            profile: "jeu".to_owned(),
            parts: vec![
                apply::PartReport {
                    part: "Logitech G502 HERO".to_owned(),
                    outcome: Outcome::Applied(vec!["onboard profile 3 active (was 2)".to_owned()]),
                },
                apply::PartReport {
                    part: "Corsair K70 LUX RGB".to_owned(),
                    outcome: Outcome::Skipped("not plugged in: left as it is".to_owned()),
                },
                apply::PartReport {
                    part: "Microphone".to_owned(),
                    outcome: Outcome::Failed("no preset named \"x\"".to_owned()),
                },
            ],
        }
    }

    #[test]
    fn a_profile_shows_the_colours_it_puts_on_the_keys() {
        let of = |text: &str| lights(&Profile::parse(text).expect("a profile"));
        assert!(of("").is_empty());
        let still = of("[device.k70]\ncolours = [[\"all\", \"202020\"], [\"z\", \"FF0000\"], [\"q\", \"FF0000\"]]");
        assert_eq!(still, [[0x20; 3], [0xFF, 0, 0]]);
    }

    #[test]
    fn results_read_in_the_log_the_reply_and_the_notification() {
        let applied = applied();
        assert_eq!(
            summary(&applied),
            "Logitech G502 HERO: onboard profile 3 active (was 2); Corsair K70 LUX RGB: skipped, not plugged \
             in: left as it is; Microphone: FAILED, no preset named \"x\""
        );
        let ReplyBody::ProfileApplied { profile, parts } = reply_body(Ok(applied.clone())) else {
            panic!("a profile-applied reply");
        };
        assert_eq!(profile, "jeu");
        assert_eq!(
            parts.iter().map(|part| part.outcome.clone()).collect::<Vec<_>>(),
            [
                PartOutcome::Applied {
                    lines: vec!["onboard profile 3 active (was 2)".to_owned()]
                },
                PartOutcome::Skipped {
                    reason: "not plugged in: left as it is".to_owned()
                },
                PartOutcome::Failed {
                    error: "no preset named \"x\"".to_owned()
                },
            ]
        );
        assert_eq!(
            reply_body(Err("no profile \"x\"".to_owned())),
            ReplyBody::Error {
                message: "no profile \"x\"".to_owned()
            }
        );

        // From the menu: told only when something failed (a device not plugged in is not).
        let notice = menu_notice("jeu", &Ok(applied.clone())).unwrap();
        assert_eq!(notice.title, "Profile jeu not fully applied");
        assert_eq!(notice.text, "Microphone: no preset named \"x\"");
        let mut fine = applied;
        fine.parts.pop();
        assert_eq!(menu_notice("jeu", &Ok(fine)), None);
        assert!(menu_notice("x", &Err("no profile \"x\"".to_owned())).is_some());
    }

    #[test]
    fn the_active_profile_is_checked_whatever_its_case() {
        let menu = ProfilesMenu {
            names: vec!["FPS".to_owned(), "work".to_owned()],
            active: Some("fps".to_owned()),
            ..ProfilesMenu::default()
        };
        assert!(menu.is_active("FPS"));
        assert!(!menu.is_active("work"));
        assert!(!ProfilesMenu::default().is_active("FPS"));
    }
}
