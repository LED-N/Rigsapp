//! How loud a program is, without staying tapped into its sound. No Windows here.
//!
//! Windows' meter of a session counts what the program records too (a clip recorder, a voice chat),
//! and is read before the program's own volume. So the program's real sound is listened to, but
//! only for a moment: whatever headset or sound card plays it, Rigsapp does not stay in its way.
//! Afterwards Windows' meter alone says how loud it is, scaled to what was heard.

use std::time::{Duration, Instant};

/// Enough readings with sound to know how the meter and the sound compare.
const ENOUGH: u32 = 8;
/// Heard at least once: no need to stay longer than this.
const LONGEST: Duration = Duration::from_secs(1);
/// The meter moves and nothing comes from the program for this long: it records the others.
const DEAF: Duration = Duration::from_secs(2);
/// A program that recorded may play one day.
const AGAIN: Duration = Duration::from_secs(60);
/// Quieter is no sound.
const HEARD: f32 = 0.0001;
/// The loudness of ordinary music next to its peak, when too little was heard to tell.
const USUAL: f32 = 0.4;

enum Known {
    Nothing,
    /// How loud its sound is next to the meter.
    Plays(f32),
    Records(Instant),
}

/// What is known of one program.
pub struct ProgramLevel {
    known: Known,
    since: Option<Instant>,
    readings: u32,
    heard: f32,
    metered: f32,
}

impl Default for ProgramLevel {
    fn default() -> Self {
        Self {
            known: Known::Nothing,
            since: None,
            readings: 0,
            heard: 0.0,
            metered: 0.0,
        }
    }
}

impl ProgramLevel {
    /// Whether its sound must be listened to now.
    pub fn listens(&self, now: Instant) -> bool {
        match self.known {
            Known::Nothing => true,
            Known::Plays(_) => false,
            Known::Records(at) => now.duration_since(at) >= AGAIN,
        }
    }

    /// Its level from what was just heard of it (`own`) and from the meter; `listens` may end.
    pub fn hear(&mut self, own: f32, metered: f32, now: Instant) -> f32 {
        let listened = now.duration_since(*self.since.get_or_insert(now));
        if own > HEARD {
            self.readings += 1;
            self.heard += own;
            self.metered += metered;
        }
        if self.readings >= ENOUGH {
            self.end(Known::Plays((self.heard / self.metered).clamp(0.0, 1.0)));
        } else if self.readings > 0 && listened >= LONGEST {
            self.end(Known::Plays(USUAL));
        } else if self.readings == 0 && listened >= DEAF {
            self.end(Known::Records(now));
        }
        own
    }

    /// Windows does not let it be listened to: the meter is all there is.
    pub fn refused(&mut self) {
        self.end(Known::Plays(1.0));
    }

    /// The listening was cut short: the next one starts afresh.
    pub fn interrupted(&mut self) {
        self.since = None;
        (self.readings, self.heard, self.metered) = (0, 0.0, 0.0);
    }

    fn end(&mut self, known: Known) {
        self.known = known;
        self.interrupted();
    }

    /// Its level from the meter alone.
    pub fn level(&self, metered: f32) -> f32 {
        match self.known {
            Known::Plays(scale) => metered * scale,
            Known::Nothing | Known::Records(_) => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(30);

    #[test]
    fn a_program_that_plays_is_listened_to_for_a_moment_only() {
        let (mut program, start) = (ProgramLevel::default(), Instant::now());
        for tick in 0..ENOUGH {
            let now = start + TICK * tick;
            assert!(program.listens(now));
            assert_eq!(program.hear(0.1, 0.5, now), 0.1);
        }
        assert!(!program.listens(start + TICK * ENOUGH));
        assert!(!program.listens(start + Duration::from_secs(36_000)));
        // Its own volume is counted in, as it was heard.
        assert!((program.level(0.5) - 0.1).abs() < 1e-6);
        assert!((program.level(1.0) - 0.2).abs() < 1e-6);
        assert_eq!(program.level(0.0), 0.0);
    }

    #[test]
    fn one_that_records_the_others_shows_nothing_and_is_left_alone() {
        let (mut program, start) = (ProgramLevel::default(), Instant::now());
        program.hear(0.0, 0.5, start);
        assert!(program.listens(start + TICK));
        let end = start + DEAF;
        assert_eq!(program.hear(0.0, 0.5, end), 0.0);
        assert!(!program.listens(end + AGAIN / 2));
        assert_eq!(program.level(0.5), 0.0);
        // It is heard the day it plays.
        let later = end + AGAIN;
        assert!(program.listens(later));
        program.hear(0.2, 0.5, later);
        program.hear(0.2, 0.5, later + LONGEST);
        assert!(!program.listens(later + LONGEST));
        assert!(program.level(0.5) > 0.0);
    }

    #[test]
    fn the_home_page_looks_seldom_and_does_not_keep_listening() {
        let (mut program, start) = (ProgramLevel::default(), Instant::now());
        program.hear(0.0, 0.5, start);
        program.hear(0.3, 0.5, start + Duration::from_secs(1));
        assert!(!program.listens(start + Duration::from_secs(1)));
        assert_eq!(program.level(0.5), 0.5 * USUAL);
    }

    #[test]
    fn a_refusal_or_an_interruption_leaves_nothing_wrong_behind() {
        let (mut program, start) = (ProgramLevel::default(), Instant::now());
        program.hear(0.0, 0.5, start);
        program.interrupted();
        // The time in between is not time spent listening in vain.
        program.hear(0.0, 0.5, start + DEAF * 4);
        assert!(program.listens(start + DEAF * 4));
        program.refused();
        assert!(!program.listens(start + DEAF * 5));
        assert_eq!(program.level(0.5), 0.5);
    }
}
