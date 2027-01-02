//! Who is heard over whom: what somebody says passes before the other programs, and the loud
//! ones come down to the level of the others. Only the volumes of Windows' own mixer move, never
//! above what the user chose. No Windows here.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::time::{Duration, Instant};

use rigsapp_core::mix_rules::MixRules;

/// Between two looks while something plays.
pub const TICK: Duration = Duration::from_millis(100);

/// What is left of the others while somebody talks.
const BEHIND: f32 = 0.35;
/// A voice stays in front this long after its last word.
const BREATH: Duration = Duration::from_millis(1200);
/// In one tick: down fast enough to hear the first word, up slowly enough not to be noticed.
const DOWN: f32 = 0.25;
const UP: f32 = 0.06;
/// Quieter is no word (-40 dBFS).
const WORD: f32 = 0.01;
/// How loud every program is brought to, and the most one comes down.
const LEVEL: f32 = 0.22;
const LEAST: f32 = 0.2;
/// How slowly a program's loudness is learnt: a song's quiet part stays quiet.
const MEMORY: f32 = 0.02;
/// Steps smaller than this are not worth a call, in percent.
const STEP: u8 = 2;

/// One program that plays, or may.
#[derive(Debug, Clone)]
pub struct Heard<K> {
    pub key: K,
    /// Its program, to find it again once it was closed and opened.
    pub name: String,
    /// A voice chat.
    pub talks: bool,
    /// Its volume in Windows now, 0 to 100.
    pub volume: u8,
    /// What it plays, before that volume: 0 to 1.
    pub peak: f32,
}

struct Kept {
    /// The user's choice.
    own: u8,
    given: u8,
    loudness: Option<f32>,
    /// The share of `own` it is given.
    share: f32,
}

pub struct Balance<K> {
    programs: HashMap<K, Kept>,
    /// What the user chose for the programs that are lower now, by name: to give back, even to
    /// one that was closed meanwhile.
    lowered: BTreeMap<String, u8>,
    talked: Option<Instant>,
    /// What the others keep for now.
    behind: f32,
}

impl<K: Clone + Eq + Hash> Balance<K> {
    /// `lowered`: what [`Balance::lowered`] said last, if nothing was given back since.
    pub fn new(lowered: BTreeMap<String, u8>) -> Self {
        Self {
            programs: HashMap::new(),
            lowered,
            talked: None,
            behind: 1.0,
        }
    }

    pub fn lowered(&self) -> &BTreeMap<String, u8> {
        &self.lowered
    }

    /// The volumes to set now. Asked again after [`TICK`].
    pub fn tick(&mut self, rules: MixRules, heard: &[Heard<K>], now: Instant) -> Vec<(K, u8)> {
        self.programs.retain(|key, _| heard.iter().any(|one| one.key == *key));
        if heard.iter().any(|one| one.talks && one.peak > WORD && one.volume > 0) {
            self.talked = Some(now);
        }
        let talked = self.talked.is_some_and(|at| now.duration_since(at) < BREATH);
        self.behind = match (rules.talk_first, talked) {
            (false, _) => 1.0,
            (true, true) => (self.behind - DOWN).max(BEHIND),
            (true, false) => (self.behind + UP).min(1.0),
        };
        let mut changes = Vec::new();
        for one in heard {
            let lowered = &self.lowered;
            let kept = self.programs.entry(one.key.clone()).or_insert_with(|| Kept {
                // It was closed while it was lower, and Windows opened it again as it was.
                own: lowered.get(&one.name).map_or(one.volume, |own| one.volume.max(*own)),
                given: one.volume,
                loudness: None,
                share: 1.0,
            });
            if one.volume != kept.given {
                // The user moved it: what is asked for is what they hear.
                kept.own = (f32::from(one.volume) / kept.share).round().min(100.0) as u8;
                kept.given = one.volume;
            }
            if one.peak > WORD {
                let known = kept.loudness.get_or_insert(one.peak);
                *known += (one.peak - *known) * MEMORY;
            }
            let even = match kept.loudness {
                Some(loudness) if rules.even => (LEVEL / loudness).clamp(LEAST, 1.0),
                _ => 1.0,
            };
            kept.share = even * if one.talks { 1.0 } else { self.behind };
            let wanted = (f32::from(kept.own) * kept.share).round() as u8;
            // All the way at the ends, so that nothing stays a step away from the user's choice.
            let end = kept.share >= 1.0 || (self.behind <= BEHIND && !rules.even);
            if wanted != kept.given && (end || wanted.abs_diff(kept.given) >= STEP) {
                kept.given = wanted;
                changes.push((one.key.clone(), wanted));
            }
            if kept.given == kept.own {
                self.lowered.remove(&one.name);
            } else if self.lowered.get(&one.name) != Some(&kept.own) {
                self.lowered.insert(one.name.clone(), kept.own);
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TALK: MixRules = MixRules {
        talk_first: true,
        even: false,
    };
    const EVEN: MixRules = MixRules {
        talk_first: false,
        even: true,
    };

    struct Pc {
        balance: Balance<&'static str>,
        programs: Vec<Heard<&'static str>>,
        now: Instant,
    }

    impl Pc {
        fn new(programs: &[(&'static str, u8, f32)]) -> Self {
            let programs = programs.iter().map(|&(name, volume, peak)| Heard {
                key: name,
                name: name.to_owned(),
                talks: name == "chat",
                volume,
                peak,
            });
            Self {
                balance: Balance::new(BTreeMap::new()),
                programs: programs.collect(),
                now: Instant::now(),
            }
        }

        fn run(&mut self, rules: MixRules, ticks: u32) -> Vec<u8> {
            for _ in 0..ticks {
                self.now += TICK;
                for (key, volume) in self.balance.tick(rules, &self.programs, self.now) {
                    let program = self.programs.iter_mut().find(|one| one.key == key).unwrap();
                    program.volume = volume;
                }
            }
            self.programs.iter().map(|one| one.volume).collect()
        }
    }

    #[test]
    fn the_others_step_back_while_somebody_talks() {
        let mut pc = Pc::new(&[("chat", 90, 0.0), ("game", 80, 0.9), ("music", 40, 0.5)]);
        assert_eq!(pc.run(TALK, 50), [90, 80, 40], "nobody talks");
        pc.programs[0].peak = 0.3;
        assert_eq!(pc.run(TALK, 3), [90, 28, 14]);
        assert_eq!(pc.balance.lowered()["game"], 80);
        // Between two words.
        pc.programs[0].peak = 0.0;
        assert_eq!(pc.run(TALK, 10), [90, 28, 14]);
        assert_eq!(pc.run(TALK, 20), [90, 80, 40]);
        assert!(pc.balance.lowered().is_empty());
    }

    #[test]
    fn what_the_user_moves_meanwhile_is_theirs() {
        let mut pc = Pc::new(&[("chat", 90, 0.3), ("game", 80, 0.9)]);
        pc.run(TALK, 10);
        pc.programs[1].volume = 14;
        assert_eq!(pc.run(TALK, 5), [90, 14]);
        pc.programs[0].peak = 0.0;
        assert_eq!(pc.run(TALK, 40), [90, 40]);
        pc.programs[0].peak = 0.3;
        pc.run(TALK, 10);
        // Turned off: everything comes back at once.
        assert_eq!(pc.run(MixRules::default(), 1), [90, 40]);
    }

    #[test]
    fn a_program_closed_while_it_was_lower_comes_back_as_it_was() {
        let mut pc = Pc::new(&[("chat", 90, 0.3), ("game", 80, 0.9)]);
        pc.run(TALK, 10);
        let game = pc.programs.pop().unwrap();
        pc.run(TALK, 1);
        // Another start of Rigsapp.
        pc.balance = Balance::new(pc.balance.lowered().clone());
        pc.programs[0].peak = 0.0;
        pc.programs.push(game);
        assert_eq!(pc.run(TALK, 1), [90, 80]);
    }

    #[test]
    fn a_loud_program_comes_down_to_the_others_and_none_goes_up() {
        let mut pc = Pc::new(&[("film", 100, 0.1), ("game", 100, 0.88), ("silent", 50, 0.0)]);
        assert_eq!(pc.run(EVEN, 20), [100, 25, 50]);
        // A shout does not move it much.
        pc.programs[0].peak = 1.0;
        assert!(pc.run(EVEN, 5)[0] > 90);
        assert_eq!(pc.run(MixRules::default(), 1), [100, 100, 50]);
    }
}
