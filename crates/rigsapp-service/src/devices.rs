//! The devices' thread: the only one that talks to the devices, one job at a time (a profile to
//! apply, a battery to read…). Talking to a device takes up to a few seconds, which the tray
//! must not wait for; and two jobs at once could mix their requests. The thread sleeps on its
//! queue between jobs.
//!
//! A job is a closure (`Box<dyn FnOnce() + Send>`: like a `std::function<void()>` that may be
//! moved to another thread, called once); each module sends its result back its own way.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

type Job = Box<dyn FnOnce() + Send>;

/// Where jobs are queued; cloned by each module that needs the devices.
#[derive(Clone)]
pub struct DeviceQueue {
    jobs: Sender<Job>,
    stopping: Arc<AtomicBool>,
}

impl DeviceQueue {
    /// Queues `job`; it is dropped if the thread is stopping.
    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        if self.stopping.load(Ordering::Relaxed) {
            return;
        }
        // Fails only once the thread has stopped (a panic, logged): nothing to do then.
        let _ = self.jobs.send(Box::new(job));
    }
}

pub struct DeviceThread {
    queue: DeviceQueue,
    worker: Option<JoinHandle<()>>,
}

impl DeviceThread {
    pub fn start() -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let worker = thread::Builder::new().name("devices".to_owned()).spawn(move || {
            // Sleeps in `recv` between jobs.
            while let Ok(job) = queue.recv() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                job();
            }
        })?;
        Ok(Self {
            queue: DeviceQueue { jobs, stopping },
            worker: Some(worker),
        })
    }

    pub fn queue(&self) -> DeviceQueue {
        self.queue.clone()
    }

    /// Waits for the job under way (a write to a device is never cut short) and stops the
    /// thread; queued jobs are dropped.
    pub fn stop(&mut self) {
        self.queue.stopping.store(true, Ordering::Relaxed);
        // The other modules keep their copies of the queue: an empty job wakes the thread, which
        // then sees that it stops.
        let _ = self.queue.jobs.send(Box::new(|| {}));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for DeviceThread {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;

    #[test]
    fn runs_jobs_in_order_and_drops_those_left_when_stopping() {
        let mut devices = DeviceThread::start().unwrap();
        let queue = devices.queue();
        let done = Arc::new(Mutex::new(Vec::new()));
        let (started, wait_started) = mpsc::channel();
        let (release, wait_release) = mpsc::channel::<()>();
        let log = Arc::clone(&done);
        queue.run(move || {
            started.send(()).unwrap();
            // The job under way: stopping waits for it.
            wait_release.recv_timeout(Duration::from_secs(5)).unwrap();
            log.lock().unwrap().push(1);
        });
        let log = Arc::clone(&done);
        queue.run(move || log.lock().unwrap().push(2));
        wait_started.recv_timeout(Duration::from_secs(5)).unwrap();
        let stopper = thread::spawn(move || devices.stop());
        thread::sleep(Duration::from_millis(50));
        release.send(()).unwrap();
        stopper.join().unwrap();
        assert_eq!(*done.lock().unwrap(), [1], "the queued job is dropped");
        queue.run(|| panic!("runs after the stop"));
    }
}
