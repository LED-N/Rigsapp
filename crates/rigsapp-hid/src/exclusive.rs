//! One thread of one program at a time.
//!
//! A keyboard hears every handle open on it, whoever holds it: the threads of the service, and
//! `rigsapp-cli` beside it. What must not be mixed with the rest is done while holding this.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Dropped in this order: the programs' first, as they were taken last.
pub struct Exclusive {
    #[cfg(windows)]
    _programs: rigsapp_core::single_instance::SharedLock,
    _threads: MutexGuard<'static, ()>,
}

impl Exclusive {
    /// Waits for `threads`, then `wait` at most for `name`, the mutex the programs of the
    /// session share: Windows' would do for the threads too, but the tests also run elsewhere.
    /// The error says who has it.
    #[cfg_attr(not(windows), allow(unused_variables, clippy::unnecessary_wraps))]
    pub(crate) fn take(threads: &'static Mutex<()>, name: &str, wait: Duration) -> Result<Self, String> {
        // A panic elsewhere while it was held leaves nothing half done here.
        let threads = threads.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Self {
            #[cfg(windows)]
            _programs: rigsapp_core::single_instance::wait(name, wait)
                .map_err(|error| error.to_string())?
                .ok_or("another Rigsapp program is using it")?,
            _threads: threads,
        })
    }
}
