//! A thread that can be waited for with a limit: the standard `JoinHandle::join` has none, and
//! an audio thread can stay a long time inside Windows (a microphone that hangs: 30 s seen).
//! Whoever stops it must not freeze with it.

use std::io;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

/// A running thread, and the value it ends with. Dropped without waiting, the thread goes on
/// by itself (detached, like a C++ `std::thread` after `detach()`).
pub(crate) struct Worker<T> {
    /// Gets the value when the thread ends; closed without one if it panicked.
    result: Receiver<T>,
}

impl<T: Send + 'static> Worker<T> {
    pub(crate) fn spawn(name: &str, work: impl FnOnce() -> T + Send + 'static) -> io::Result<Self> {
        let (sender, result) = mpsc::sync_channel(1);
        thread::Builder::new().name(name.to_owned()).spawn(move || {
            let _ = sender.send(work());
        })?;
        Ok(Self { result })
    }

    /// What the thread ended with, waited for at most `limit`. `None`: it is still at work
    /// (and ends by itself later), or it panicked.
    pub(crate) fn wait(self, limit: Duration) -> Option<T> {
        self.result.recv_timeout(limit).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_the_value_or_stops_waiting() {
        let quick = Worker::spawn("quick", || 42).unwrap();
        assert_eq!(quick.wait(Duration::from_secs(10)), Some(42));

        // Stuck until this channel closes, at the end of the test.
        let (release, stuck) = mpsc::channel::<()>();
        let slow = Worker::spawn("slow", move || stuck.recv().is_ok()).unwrap();
        assert_eq!(slow.wait(Duration::from_millis(20)), None);
        drop(release);
    }
}
