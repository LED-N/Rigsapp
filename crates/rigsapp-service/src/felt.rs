//! The sound of the PC and the colours of its screen for the looks every device shows together
//! ([`rigsapp_core::light_show::senses`]). Whoever draws one asks at each picture: a thread listens
//! or looks from the first time it is asked, and ends soon after the last. A keyboard with a thread of
//! its own ([`crate::light_player`]) does both by itself.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::light_show::senses::{self, Felt};
use rigsapp_core::light_show::{Colour, MIRROR_COLUMNS, MIRROR_ROWS, Motion};

use crate::light_player::{Hear, LOOK_ORDER, MIRROR_SHARE, See, Senses};
use crate::{log, pc_senses};

/// Between two looks: nothing that asks draws faster.
const PACE: Duration = Duration::from_millis(66);
/// Nobody asked for this long: it is over.
const LEFT: Duration = Duration::from_secs(6);
const RETRY: Duration = Duration::from_secs(5);

struct Shared {
    felt: Felt,
    /// When each was last asked for.
    sound_at: Option<Instant>,
    screen_at: Option<Instant>,
    runs: bool,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    felt: Felt {
        sound: [0.0; rigsapp_core::light_show::BANDS],
        mirrored: None,
    },
    sound_at: None,
    screen_at: None,
    runs: false,
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Once, when the service starts. It opens nothing.
pub fn offer() {
    senses::come_from(feel);
}

fn feel(motion: Motion, _ms: u64) -> Felt {
    let mut shared = shared();
    let asked = Some(Instant::now());
    if motion == Motion::Mirror {
        shared.screen_at = asked;
    } else {
        shared.sound_at = asked;
    }
    if !shared.runs {
        shared.runs = thread::Builder::new()
            .name("felt by the lights".to_owned())
            .stack_size(256 * 1024)
            .spawn(|| follow(pc_senses::of_this_pc()))
            .is_ok();
    }
    shared.felt.clone()
}

/// One of the two, opened while it is asked for.
struct Open<T: ?Sized> {
    what: Option<Box<T>>,
    retry_at: Option<Instant>,
}

impl<T: ?Sized> Open<T> {
    const fn new() -> Self {
        Self {
            what: None,
            retry_at: None,
        }
    }

    fn ask<R>(
        &mut self,
        begin: &mut dyn FnMut() -> Result<Box<T>, String>,
        ask: impl FnOnce(&mut T) -> Result<R, String>,
    ) -> Option<R> {
        let now = Instant::now();
        if self.retry_at.is_some_and(|at| now < at) {
            return None;
        }
        let answer = match &mut self.what {
            Some(open) => ask(open),
            None => begin().and_then(|open| ask(self.what.insert(open))),
        };
        match answer {
            Ok(answer) => {
                self.retry_at = None;
                Some(answer)
            }
            Err(error) => {
                if self.retry_at.is_none() {
                    log::line(format_args!("Shared lights: the PC cannot be followed ({error})."));
                }
                self.what = None;
                self.retry_at = Some(now + RETRY);
                None
            }
        }
    }
}

fn follow(mut senses: Senses) {
    let mut sound: Open<dyn Hear> = Open::new();
    let mut screen: Open<dyn See> = Open::new();
    let mut eyes = Eyes::default();
    let mut before = Instant::now();
    loop {
        let now = Instant::now();
        let wanted = |at: Option<Instant>| at.is_some_and(|at| now.duration_since(at) < LEFT);
        let (hears, sees) = {
            let mut shared = shared();
            let wants = (wanted(shared.sound_at), wanted(shared.screen_at));
            if wants == (false, false) {
                shared.felt = Felt::default();
                shared.runs = false;
                return;
            }
            wants
        };
        let heard = if hears {
            sound.ask(&mut senses.hear, |heard| heard.levels(now - before))
        } else {
            sound = Open::new();
            None
        };
        let mirrored = if sees {
            screen.ask(&mut senses.see, |seen| eyes.look(seen))
        } else {
            screen = Open::new();
            None
        };
        before = now;
        {
            let mut shared = shared();
            shared.felt = Felt {
                sound: heard.unwrap_or_default(),
                mirrored,
            };
        }
        thread::sleep(PACE.saturating_sub(now.elapsed()));
    }
}

/// The screen as it is shown: one row read at a time, and no jump from one picture to the next.
#[derive(Default)]
struct Eyes {
    read: Vec<Colour>,
    shown: Arc<Vec<Colour>>,
    turn: usize,
}

impl Eyes {
    fn look(&mut self, screen: &mut dyn See) -> Result<Arc<Vec<Colour>>, String> {
        if self.read.is_empty() {
            let mut read = Vec::with_capacity(MIRROR_ROWS * MIRROR_COLUMNS);
            for row in 0..MIRROR_ROWS {
                read.extend(screen.row(row)?);
            }
            self.shown = Arc::new(read.clone());
            self.read = read;
            return Ok(Arc::clone(&self.shown));
        }
        let row = LOOK_ORDER[self.turn % MIRROR_ROWS];
        self.turn = (self.turn + 1) % MIRROR_ROWS;
        self.read[row * MIRROR_COLUMNS..][..MIRROR_COLUMNS].copy_from_slice(&screen.row(row)?);
        if *self.shown != self.read {
            let nearer = (self.shown.iter().zip(&self.read)).map(|(shown, &colour)| {
                let nearer = shown.toward(colour, MIRROR_SHARE);
                // The last step, which rounding would never end.
                if nearer == *shown { colour } else { nearer }
            });
            self.shown = Arc::new(nearer.collect());
        }
        Ok(Arc::clone(&self.shown))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Wall(Colour);

    impl See for Wall {
        fn row(&mut self, _row: usize) -> Result<[Colour; MIRROR_COLUMNS], String> {
            Ok([self.0; MIRROR_COLUMNS])
        }
    }

    #[test]
    fn the_first_look_is_whole_and_the_next_ones_go_softly() {
        let mut eyes = Eyes::default();
        let first = eyes.look(&mut Wall(Colour([200, 0, 0]))).unwrap();
        assert_eq!(first.len(), MIRROR_ROWS * MIRROR_COLUMNS);
        assert!(first.iter().all(|colour| *colour == Colour([200, 0, 0])));
        let next = eyes.look(&mut Wall(Colour([0, 0, 200]))).unwrap();
        let changed = next.iter().filter(|colour| colour.0[2] > 0).count();
        assert_eq!(changed, MIRROR_COLUMNS, "one row at a time");
        for _ in 0..100 {
            eyes.look(&mut Wall(Colour([0, 0, 200]))).unwrap();
        }
        assert!(eyes.shown.iter().all(|colour| *colour == Colour([0, 0, 200])));
    }
}
