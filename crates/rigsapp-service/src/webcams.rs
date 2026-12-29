//! Webcams forget their settings when they lose power. This gives them back those the user
//! chose (`rigsapp_devices::webcam`) when the service starts, when a webcam is plugged in and
//! when the PC wakes up.
//!
//! A thread of its own, asleep the rest of the time: a camera that hangs keeps neither the
//! tray nor the other devices waiting.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use rigsapp_core::folder_watch::FolderWatch;
use rigsapp_core::language::pick;
use rigsapp_devices::webcam::{self, CameraWatch, background};

use crate::app::Notice;
use crate::log;

/// A webcam just plugged in is not ready at once, and Windows tells of it more than once.
const SETTLE: Duration = Duration::from_millis(1500);
/// One that refused is asked again, twice.
const RETRY: Duration = Duration::from_secs(4);
const RETRIES: u32 = 2;

/// The camera module writes its journal with its news.
const QUIET: Duration = Duration::from_millis(300);

pub struct Webcams {
    /// Dropped first: nothing is sent any more, then the thread's channel closes and it ends.
    _watch: Option<CameraWatch>,
    changed: Sender<()>,
}

impl Webcams {
    /// `left_out` is called when other programs start to film without the background chosen, the PC
    /// being too busy: the room behind the user is seen.
    pub fn start(left_out: impl Fn() + Send + 'static) -> Self {
        if let Err(error) = thread::Builder::new()
            .name("webcam effect".to_owned())
            .stack_size(64 * 1024)
            .spawn(move || watch_effect(left_out))
        {
            log::line(format_args!("Webcam effect: its thread did not start ({error})."));
        }
        let (changed, changes) = mpsc::channel();
        // Not waited for when the service stops: nothing it does needs finishing.
        if let Err(error) = thread::Builder::new()
            .name("webcams".to_owned())
            .spawn(move || follow(&changes, restore))
        {
            log::line(format_args!("Webcams: their thread did not start ({error})."));
        }
        let news = changed.clone();
        let watch = CameraWatch::start(move || {
            let _ = news.send(());
        });
        let watch = watch.inspect_err(|error| log::line(format_args!("Webcams: {error}.")));
        let _ = changed.send(());
        Self {
            _watch: watch.ok(),
            changed,
        }
    }

    /// The PC woke up: a webcam may have lost its power meanwhile.
    pub fn woke_up(&self) {
        let _ = self.changed.send(());
    }
}

fn watch_effect(left_out: impl Fn()) {
    let Some(folder) = background::module_folder() else {
        return;
    };
    // Made now if the user never chose an effect: it could not be watched otherwise.
    let watch = std::fs::create_dir_all(&folder).and_then(|()| FolderWatch::new(&folder));
    let mut watch = match watch {
        Ok(watch) => watch,
        Err(error) => return log::line(format_args!("Webcam effect: not watched ({error}).")),
    };
    // What is from before this start is not news.
    let mut told = background::is_left_out();
    while watch.wait_settled(QUIET).is_ok() {
        let now = background::is_left_out();
        if now && !told {
            log::line("Webcam: the PC is too busy for the effect, programs film without it.");
            left_out();
        }
        told = now;
    }
}

pub fn left_out_notice() -> Notice {
    Notice::new(
        pick("Webcam background paused", "Arrière-plan de la webcam en pause"),
        pick(
            "Your PC is too busy right now: the others can see what’s behind you. The background comes back by itself.",
            "Ton PC est trop occupé pour l’instant : les autres voient ce qu’il y a derrière toi. L’arrière-plan \
             revient tout seul.",
        ),
    )
}

/// Calls `restore` once the news settle, again a little later if it says it failed, until the
/// channel closes.
fn follow(changes: &Receiver<()>, mut restore: impl FnMut() -> bool) {
    let mut wait = None;
    let mut retries = 0;
    loop {
        let news = match wait {
            None => changes.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => changes.recv_timeout(wait),
        };
        match news {
            Ok(()) => {
                wait = Some(SETTLE);
                retries = RETRIES;
            }
            Err(RecvTimeoutError::Timeout) => {
                wait = (!restore() && retries > 0).then_some(RETRY);
                retries = retries.saturating_sub(1);
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// `false`: something failed.
fn restore() -> bool {
    match webcam::restore() {
        Ok(cameras) => {
            let mut done = true;
            for camera in cameras {
                match camera.result {
                    Ok(0) => {}
                    Ok(count) => log::line(format_args!(
                        "Webcam \"{}\": {count} setting(s) given back.",
                        camera.name
                    )),
                    Err(error) => {
                        done = false;
                        log::line(format_args!(
                            "Webcam \"{}\": its settings were not all given back ({error}).",
                            camera.name
                        ));
                    }
                }
            }
            done
        }
        Err(error) => {
            log::line(format_args!("Webcams: their settings could not be read ({error})."));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_close_together_count_once() {
        let (changed, changes) = mpsc::channel();
        let (called, calls) = mpsc::channel();
        let follower = thread::spawn(move || {
            follow(&changes, || {
                called.send(()).unwrap();
                true
            });
        });
        changed.send(()).unwrap();
        changed.send(()).unwrap();
        calls.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(
            calls.recv_timeout(Duration::from_millis(200)),
            Err(RecvTimeoutError::Timeout)
        );
        drop(changed);
        follower.join().unwrap();
    }
}
