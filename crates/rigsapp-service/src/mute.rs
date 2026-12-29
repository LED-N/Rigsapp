//! The microphone's mute, kept by Windows: muted, no program hears it, whether it listens to
//! the microphone itself or to Rigsapp's voice. A thread sleeps until something changes it
//! (Windows' settings, another program, a button of the microphone), so that Rigsapp always
//! shows what is.
//!
//! Without Win32: `app.rs` says which microphone.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use rigsapp_audio::{DeviceInfo, Error, MuteWatch, Stopper, set_device_muted};

use crate::app::Wake;
use crate::log;

enum News {
    /// The watch runs: how to stop it.
    Watching(Stopper),
    Muted(bool),
    Ended(Error),
}

pub struct Mute {
    /// The microphone followed.
    device: Option<DeviceInfo>,
    muted: bool,
    stopper: Option<Stopper>,
    /// Counts the watches: nothing from one since replaced is taken.
    watches: u64,
    sender: Sender<(u64, News)>,
    news: Receiver<(u64, News)>,
    wake: Wake,
}

impl Mute {
    pub fn new(wake: Wake) -> Self {
        let (sender, news) = mpsc::channel();
        Self {
            device: None,
            muted: false,
            stopper: None,
            watches: 0,
            sender,
            news,
            wake,
        }
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Follows `device`, plugged in now. The same one again (it came back): its watch starts
    /// over, as the one before ended with the device; and one that was muted is muted again,
    /// for Windows takes a microphone in another USB port as a new one, not muted.
    pub fn follow(&mut self, device: &DeviceInfo) {
        let was_muted = self.muted;
        self.unwatch();
        self.device = Some(device.clone());
        if was_muted && let Err(error) = set_device_muted(&device.id, true) {
            log::line(format_args!("{} not muted again: {error}", device.name));
            self.muted = false;
        }
        let watch = self.watches;
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        let id = device.id.clone();
        let spawned = thread::Builder::new()
            .name("microphone mute".to_owned())
            .spawn(move || {
                let tell = |news| {
                    let told = sender.send((watch, news)).is_ok();
                    if told {
                        wake();
                    }
                    told
                };
                if let Err(error) = watch_mute(&id, &tell) {
                    tell(News::Ended(error));
                }
            });
        if let Err(error) = spawned {
            log::line(format_args!("The microphone's mute is not followed: {error}"));
        }
    }

    /// Moves to `device`: the microphone left is given back unmuted if it was muted, and the
    /// new one is muted in its place.
    pub fn move_to(&mut self, device: &DeviceInfo) {
        if self.device.as_ref().is_some_and(|current| current.id == device.id) {
            return;
        }
        self.give_back();
        self.follow(device);
    }

    /// The microphone is no longer Rigsapp's: heard again if it was muted, as nothing in
    /// Rigsapp would show it any more.
    pub fn forget(&mut self) {
        self.give_back();
        self.unwatch();
        self.device = None;
        self.muted = false;
    }

    fn give_back(&self) {
        if let (Some(device), true) = (&self.device, self.muted)
            && let Err(error) = set_device_muted(&device.id, false)
        {
            log::line(format_args!("{} stays muted: {error}", device.name));
        }
    }

    pub fn set(&mut self, muted: bool) -> Result<(), String> {
        let device = self.device.as_ref().ok_or("the microphone is not plugged in")?;
        set_device_muted(&device.id, muted).map_err(|error| format!("Windows did not change the mute ({error})"))?;
        self.changed(muted);
        Ok(())
    }

    /// No more news. The mute stays as it is in Windows.
    pub fn unwatch(&mut self) {
        self.watches += 1;
        if let Some(stopper) = self.stopper.take() {
            stopper.stop();
        }
    }

    /// Reads what the watch reported. Whether the mute changed.
    pub fn handle_events(&mut self) -> bool {
        let before = self.muted;
        while let Ok((watch, news)) = self.news.try_recv() {
            match news {
                // Of a watch replaced before it was running: it ends now.
                News::Watching(stopper) if watch != self.watches => stopper.stop(),
                _ if watch != self.watches => {}
                News::Watching(stopper) => self.stopper = Some(stopper),
                News::Muted(muted) => self.changed(muted),
                // Unplugged: followed again when it comes back.
                News::Ended(error) => {
                    log::line(format_args!("The microphone's mute is not followed: {error}"));
                    self.stopper = None;
                }
            }
        }
        self.muted != before
    }

    fn changed(&mut self, muted: bool) {
        if muted != self.muted {
            log::line(if muted {
                "Microphone muted."
            } else {
                "Microphone unmuted."
            });
            self.muted = muted;
        }
    }
}

impl Drop for Mute {
    fn drop(&mut self) {
        self.unwatch();
    }
}

/// Tells the mute of `id`, now and at each change, until stopped or no longer listened to.
fn watch_mute(id: &str, tell: &dyn Fn(News) -> bool) -> Result<(), Error> {
    let mut watch = MuteWatch::new(id)?;
    let mut last = watch.muted()?;
    if !tell(News::Watching(watch.stopper())) || !tell(News::Muted(last)) {
        return Ok(());
    }
    while watch.wait()? {
        // The volume changes too: only the mute is told.
        let muted = watch.muted()?;
        if muted != last {
            last = muted;
            if !tell(News::Muted(muted)) {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_what_windows_says_and_ignores_a_watch_since_replaced() {
        let mut mute = Mute::new(Arc::new(|| {}));
        assert!(mute.set(true).is_err(), "no microphone followed");
        mute.sender.send((0, News::Muted(true))).unwrap();
        assert!(mute.handle_events() && mute.muted());
        assert!(!mute.handle_events(), "nothing new");
        mute.unwatch();
        mute.sender.send((0, News::Muted(false))).unwrap();
        assert!(!mute.handle_events() && mute.muted(), "an older watch");
        mute.forget();
        assert!(!mute.muted());
    }
}
