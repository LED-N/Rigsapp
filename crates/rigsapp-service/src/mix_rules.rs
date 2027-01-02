//! Keeps the voices in front and the programs at the same level, with the window closed too. A
//! thread of its own, which sleeps for good while nothing asks for it: who is heard over whom is
//! decided by [`rigsapp_audio::balance`].

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rigsapp_audio::balance::{Balance, Heard, TICK};
use rigsapp_core::mix_rules::MixRules;
use rigsapp_core::program_names::is_voice_chat;
use rigsapp_core::storage;
use serde::{Deserialize, Serialize};

use crate::log;

const FILE: &str = "mix-rules.json";
const MAX_FILE: u64 = 64 * 1024;
/// Between two lists of what plays: while something does, while nothing does, and while the only
/// thing left is a program to give its volume back to.
const LIST: Duration = Duration::from_secs(1);
const QUIET: Duration = Duration::from_secs(2);
/// Before the file says that nothing is owed.
const SAVED: Duration = Duration::from_secs(60);
const OWED: Duration = Duration::from_secs(15);

/// What is written: also the volumes to give back, should Rigsapp be cut short.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    rules: MixRules,
    lowered: BTreeMap<String, u8>,
}

enum Job {
    Set(MixRules),
    Stop,
}

pub struct Mixing {
    rules: MixRules,
    jobs: Sender<Job>,
    thread: Option<JoinHandle<()>>,
}

impl Mixing {
    pub fn start() -> Self {
        let file = storage::folder().map(|folder| folder.join(FILE)).ok();
        let kept = file.as_deref().map(read).unwrap_or_default();
        let rules = kept.rules;
        let (jobs, inbox) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("mixer rules".to_owned())
            .spawn(move || run(&mut machine(), kept, file.as_deref(), &inbox));
        if let Err(error) = &thread {
            log::line(format_args!("Mixer: its thread did not start ({error})."));
        }
        Self {
            rules,
            jobs,
            thread: thread.ok(),
        }
    }

    pub fn rules(&self) -> MixRules {
        self.rules
    }

    /// `false`: as they were.
    pub fn set(&mut self, rules: MixRules) -> bool {
        if rules == self.rules {
            return false;
        }
        self.rules = rules;
        let _ = self.jobs.send(Job::Set(rules));
        true
    }
}

impl Drop for Mixing {
    /// Every program gets its volume back.
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read(file: &Path) -> Kept {
    storage::load_mended(file, MAX_FILE)
}

fn write(file: Option<&Path>, rules: MixRules, lowered: &BTreeMap<String, u8>) {
    let kept = Kept {
        rules,
        lowered: lowered.clone(),
    };
    if let Some(file) = file
        && let Err(error) = storage::save(file, &kept)
    {
        log::line(format_args!("Mixer: what was chosen is not kept ({error})."));
    }
}

/// Windows' mixer.
trait Mixer {
    /// Names a program's sound in it.
    type Key: Clone + Eq + std::hash::Hash;
    /// Looks at what there is again. `false`: nothing plays.
    fn list(&mut self) -> bool;
    /// What each one plays now, as far as `rules` ask for it.
    fn hear(&mut self, rules: MixRules) -> Vec<Heard<Self::Key>>;
    fn set(&mut self, key: &Self::Key, volume: u8);
    /// Nothing is asked of it for long: it listens to nobody meanwhile.
    fn rest(&mut self) {}
}

fn run<M: Mixer>(mixer: &mut M, kept: Kept, file: Option<&Path>, jobs: &Receiver<Job>) {
    let Kept { mut rules, lowered } = kept;
    let mut balance = Balance::new(lowered);
    let mut written = balance.lowered().clone();
    let mut listed: Option<Instant> = None;
    let mut saved = Instant::now();
    let mut plays = false;
    loop {
        let wait = if rules.any() {
            Some(if plays { TICK } else { QUIET })
        } else if balance.lowered().is_empty() {
            None
        } else {
            Some(OWED)
        };
        if !rules.any() {
            mixer.rest();
            plays = false;
        }
        // Started, or changed: looked at once.
        let job = match wait {
            Some(_) if listed.is_none() => jobs.try_recv().map_err(|error| match error {
                mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            }),
            Some(wait) => jobs.recv_timeout(wait),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let mut stops = false;
        match job {
            Ok(Job::Set(wanted)) => {
                rules = wanted;
                listed = None;
                write(file, rules, balance.lowered());
            }
            Ok(Job::Stop) | Err(RecvTimeoutError::Disconnected) => stops = true,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if stops && balance.lowered().is_empty() {
            return;
        }
        if stops || !plays || listed.is_none_or(|at| at.elapsed() >= LIST) {
            plays = mixer.list();
            listed = Some(Instant::now());
        }
        let now = if stops { MixRules::default() } else { rules };
        for (key, volume) in balance.tick(now, &mixer.hear(now), Instant::now()) {
            mixer.set(&key, volume);
        }
        // What is owed is written at once; that nothing is any more can wait, somebody who talks
        // starts again: a disk write a minute, not one per sentence.
        let lowered = balance.lowered();
        let owes = lowered.iter().any(|(name, own)| written.get(name) != Some(own));
        if owes || (*lowered != written && (!now.any() || saved.elapsed() >= SAVED)) {
            saved = Instant::now();
            written.clone_from(lowered);
            write(file, rules, &written);
        }
        if stops {
            return;
        }
    }
}

#[cfg(windows)]
use live::machine;

#[cfg(windows)]
mod live {
    use super::*;
    use rigsapp_audio::mixer::{Key, Meters, Snapshot};

    #[derive(Default)]
    pub struct Live {
        meters: Option<Meters>,
        snapshot: Snapshot,
    }

    pub fn machine() -> Live {
        Live::default()
    }

    impl Mixer for Live {
        type Key = Key;

        fn list(&mut self) -> bool {
            if self.meters.is_none() {
                self.meters = Meters::new().ok();
            }
            self.snapshot = self
                .meters
                .as_mut()
                .and_then(|meters| meters.snapshot().ok())
                .unwrap_or_default();
            self.snapshot.channels.iter().any(|channel| channel.active)
        }

        fn hear(&mut self, rules: MixRules) -> Vec<Heard<Key>> {
            let Some(meters) = &mut self.meters else {
                return Vec::new();
            };
            let mut heard = Vec::new();
            for channel in &mut self.snapshot.channels {
                // Gone since the list: in the next one.
                let Some(volume) = meters.volume(channel) else { continue };
                channel.volume = volume;
                let talks = is_voice_chat(&channel.name);
                let peak = if talks && rules.any() {
                    meters.heard(channel) / (f32::from(volume) / 100.0).max(0.01)
                } else if rules.even && !channel.system {
                    meters.source(channel)
                } else {
                    0.0
                };
                heard.push(Heard {
                    key: channel.key.clone(),
                    name: channel.name.clone(),
                    talks,
                    volume,
                    peak: peak.min(1.0),
                });
            }
            heard
        }

        fn set(&mut self, key: &Key, volume: u8) {
            if let Some(meters) = &self.meters
                && let Some(channel) = self.snapshot.channels.iter_mut().find(|channel| channel.key == *key)
                && meters.set_volume(channel, volume)
            {
                channel.volume = volume;
            }
        }

        fn rest(&mut self) {
            self.meters = None;
        }
    }
}

#[cfg(not(windows))]
fn machine() -> Nothing {
    Nothing
}

#[cfg(not(windows))]
struct Nothing;

#[cfg(not(windows))]
impl Mixer for Nothing {
    type Key = u32;
    fn list(&mut self) -> bool {
        false
    }
    fn hear(&mut self, _rules: MixRules) -> Vec<Heard<u32>> {
        Vec::new()
    }
    fn set(&mut self, _key: &u32, _volume: u8) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A chat where somebody talks, and a game.
    #[derive(Clone)]
    struct Pc(Arc<Mutex<[u8; 2]>>);

    impl Mixer for Pc {
        type Key = usize;
        fn list(&mut self) -> bool {
            true
        }
        fn hear(&mut self, _rules: MixRules) -> Vec<Heard<usize>> {
            let volumes = *self.0.lock().unwrap();
            let one = |key: usize, name: &str| Heard {
                key,
                name: name.to_owned(),
                talks: is_voice_chat(name),
                volume: volumes[key],
                peak: 0.5,
            };
            vec![one(0, "Discord.exe"), one(1, "game.exe")]
        }
        fn set(&mut self, key: &usize, volume: u8) {
            self.0.lock().unwrap()[*key] = volume;
        }
    }

    #[test]
    fn the_volumes_are_given_back_at_the_end_and_after_a_cut() {
        let folder = std::env::temp_dir().join(format!("rigsapp-mix-rules-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(FILE);
        let pc = Pc(Arc::new(Mutex::new([90, 80])));
        let rules = MixRules {
            talk_first: true,
            even: false,
        };
        let (jobs, inbox) = mpsc::channel();
        let run_it = |kept: Kept, inbox: Receiver<Job>| {
            let (mut pc, file) = (pc.clone(), file.clone());
            std::thread::spawn(move || run(&mut pc, kept, Some(&file), &inbox))
        };
        let thread = run_it(Kept::default(), inbox);
        jobs.send(Job::Set(rules)).unwrap();
        let until = |wanted: [u8; 2]| {
            let start = Instant::now();
            while *pc.0.lock().unwrap() != wanted {
                assert!(start.elapsed() < Duration::from_secs(20), "{:?}", pc.0.lock().unwrap());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        until([90, 28]);
        let kept = read(&file);
        assert_eq!((kept.rules, kept.lowered["game.exe"]), (rules, 80));
        jobs.send(Job::Stop).unwrap();
        thread.join().unwrap();
        assert_eq!(*pc.0.lock().unwrap(), [90, 80]);
        assert!(read(&file).lowered.is_empty() && read(&file).rules == rules);

        // Cut short the last time, and turned off since.
        *pc.0.lock().unwrap() = [90, 28];
        let (jobs, inbox) = mpsc::channel();
        let thread = run_it(
            Kept {
                rules: MixRules::default(),
                lowered: BTreeMap::from([("game.exe".to_owned(), 80)]),
            },
            inbox,
        );
        until([90, 80]);
        drop(jobs);
        thread.join().unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }
}
