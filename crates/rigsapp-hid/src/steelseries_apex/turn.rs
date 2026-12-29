//! Whose turn it is to talk to the keyboard.
//!
//! The keyboard answers in one feature report, for the last command it got, whoever sent it: a
//! picture of the lighting sent between a question and the reading of its answer takes that
//! answer's place. Rigsapp talks to it from several threads (the devices', the lighting's, the
//! screen's) and from several programs (the service, `rigsapp-cli`), each with its own handle:
//! they take turns, a turn lasting from a question to its answer, or for the whole of a write to
//! the keyboard's memory.

use std::cell::Cell;
use std::sync::Mutex;
use std::time::Duration;

use super::Error;
use crate::exclusive::Exclusive;

/// The mutex the programs of the session share.
const NAME: &str = r"Local\Rigsapp.ApexTurn";
/// Longer than the longest turn: a profile erased, written and checked, then the old one put
/// back the same way (up to 6 s for each of the four steps the keyboard answers).
const WAIT: Duration = Duration::from_secs(40);

/// Between the threads of this program.
static THREADS: Mutex<()> = Mutex::new(());

thread_local! {
    /// How many turns this thread holds, one inside the other.
    static HELD: Cell<usize> = const { Cell::new(0) };
}

/// Held by one thread of one program at a time; over when dropped.
pub(super) struct Turn {
    /// `None`: inside another turn of this thread, which holds them.
    _locks: Option<Exclusive>,
}

/// Waits for this thread's turn. A thread whose turn it is may take another inside it.
pub(super) fn take() -> Result<Turn, Error> {
    let locks = if HELD.get() > 0 {
        None
    } else {
        Some(Exclusive::take(&THREADS, NAME, WAIT).map_err(Error::Busy)?)
    };
    HELD.set(HELD.get() + 1);
    Ok(Turn { _locks: locks })
}

impl Drop for Turn {
    fn drop(&mut self) {
        HELD.set(HELD.get() - 1);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn another_thread_waits_for_the_whole_turn() {
        let outer = take().unwrap();
        drop(take().unwrap());
        let (taken, news) = mpsc::channel();
        let other = thread::spawn(move || {
            let _turn = take().unwrap();
            taken.send(()).unwrap();
        });
        assert!(
            news.recv_timeout(Duration::from_millis(50)).is_err(),
            "a turn inside another does not end it"
        );
        #[cfg(windows)]
        assert!(
            thread::spawn(|| rigsapp_core::single_instance::wait(NAME, Duration::ZERO)
                .unwrap()
                .is_none())
            .join()
            .unwrap(),
            "the other programs wait too"
        );
        drop(outer);
        news.recv_timeout(Duration::from_secs(10)).unwrap();
        other.join().unwrap();
    }
}
