//! Asking a device for its battery, with a second and a third try: one lost answer is not a
//! device asleep. Every maker's `batteries()` goes through here.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rigsapp_core::log;

/// The waits before asking again a device that answered the last time.
const PAUSES: [Duration; 2] = [Duration::from_millis(200), Duration::from_millis(600)];

#[derive(Debug, Default)]
struct Known {
    /// It gave its level the last time, or before.
    answered: bool,
    answers: bool,
    /// What the log already said of it.
    said: BTreeSet<String>,
}

/// By where each device is reached: its receiver and its cable are two places.
static KNOWN: Mutex<BTreeMap<String, Known>> = Mutex::new(BTreeMap::new());

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer<T> {
    Told(T),
    /// Asleep, switched off or out of range, as far as anybody knows.
    Silent,
}

/// What `read` says of the device at `place`, asked again if it answered the last time and does
/// not now. `None`: nothing to follow there (no battery, or it never could be read); the log says
/// why, once. `who`: for the log.
pub(crate) fn ask<T, E: Display>(
    place: &str,
    who: &str,
    is_silence: impl Fn(&E) -> bool,
    read: impl FnMut() -> Result<Option<T>, E>,
) -> Option<Answer<T>> {
    ask_with(place, who, is_silence, read, std::thread::sleep)
}

fn ask_with<T, E: Display>(
    place: &str,
    who: &str,
    is_silence: impl Fn(&E) -> bool,
    mut read: impl FnMut() -> Result<Option<T>, E>,
    wait: impl Fn(Duration),
) -> Option<Answer<T>> {
    let (answered, answers) = with(place, |known| (known.answered, known.answers));
    let mut got = read();
    // One that was already silent is not worth the wait.
    for pause in PAUSES.into_iter().filter(|_| answers) {
        if matches!(got, Ok(Some(_))) {
            break;
        }
        wait(pause);
        got = read();
    }
    let (silent, why) = match got {
        Ok(Some(told)) => {
            with(place, |known| (known.answered, known.answers) = (true, true));
            return Some(Answer::Told(told));
        }
        Ok(None) => (false, "it tells no level".to_owned()),
        Err(error) => (is_silence(&error), error.to_string()),
    };
    with(place, |known| known.answers = false);
    say_once(place, who, &format!("battery not read, {why}"));
    // Whatever went wrong, a device that has a battery does not lose it.
    (silent || answered).then_some(Answer::Silent)
}

/// To the log, the first time only.
pub(crate) fn say_once(place: &str, who: &str, what: &str) {
    if with(place, |known| known.said.insert(what.to_owned())) {
        log::line(format_args!("{who}: {what}."));
    }
}

fn with<R>(place: &str, change: impl FnOnce(&mut Known) -> R) -> R {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    change(known.entry(place.to_owned()).or_default())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const LOST: &str = "no answer";
    const BROKEN: &str = "broken";

    /// Answers `answers` in turn; how many were asked for.
    fn asked(place: &str, answers: &[Result<Option<u8>, &'static str>]) -> (Option<Answer<u8>>, usize) {
        let count = Cell::new(0);
        let read = || {
            count.set(count.get() + 1);
            answers[count.get() - 1]
        };
        let answer = ask_with(place, "a mouse", |error| *error == LOST, read, |_| {});
        (answer, count.get())
    }

    #[test]
    fn a_lost_answer_is_asked_for_again() {
        assert_eq!(asked("lost", &[Ok(Some(80))]), (Some(Answer::Told(80)), 1));
        assert_eq!(asked("lost", &[Err(LOST), Ok(Some(79))]), (Some(Answer::Told(79)), 2));
        assert_eq!(
            asked("lost", &[Err(BROKEN), Ok(None), Ok(Some(78))]),
            (Some(Answer::Told(78)), 3)
        );
    }

    #[test]
    fn one_asleep_is_asked_once_each_time_until_it_wakes_up() {
        asked("asleep", &[Ok(Some(80))]);
        assert_eq!(asked("asleep", &[Err(LOST); 3]), (Some(Answer::Silent), 3));
        assert_eq!(asked("asleep", &[Err(LOST)]), (Some(Answer::Silent), 1));
        assert_eq!(asked("asleep", &[Ok(Some(75))]), (Some(Answer::Told(75)), 1));
    }

    #[test]
    fn an_error_hides_only_what_never_gave_a_level() {
        assert_eq!(asked("new", &[Err(BROKEN)]), (None, 1));
        assert_eq!(asked("new", &[Ok(None)]), (None, 1));
        // A receiver whose mouse is asleep since the start is followed.
        assert_eq!(asked("new", &[Err(LOST)]), (Some(Answer::Silent), 1));
        asked("new", &[Ok(Some(50))]);
        assert_eq!(asked("new", &[Err(BROKEN); 3]), (Some(Answer::Silent), 3));
        assert_eq!(asked("new", &[Ok(None)]), (Some(Answer::Silent), 1));
    }
}
