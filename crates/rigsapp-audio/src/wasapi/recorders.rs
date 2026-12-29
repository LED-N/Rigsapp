//! Whether any program records a microphone now, without polling: Windows calls back when a
//! program opens a stream on it (`IAudioSessionNotification`), and when one starts, stops or ends
//! (`IAudioSessionEvents`). Used on the end of the virtual cable that programs record: while none
//! does, nobody hears the voice, and the effects rest.

use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, IAudioSessionEvents, IAudioSessionEvents_Impl,
};
use windows::core::{BOOL, GUID};

use super::*;

/// What ended a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Woken {
    Changed,
    Stopped,
    TimedOut,
}

/// Not `Send`, like `Capture`: create it on the thread that waits.
pub struct RecorderWatch {
    /// The programs' streams followed so far.
    followed: Vec<Followed>,
    sessions: SessionWatch,
    events: IAudioSessionEvents,
    stop: Arc<OwnedEvent>,
}

/// A session whose changes are told, until dropped.
struct Followed {
    session: IAudioSessionControl,
    events: IAudioSessionEvents,
}

impl RecorderWatch {
    /// `stopper` ends its waits.
    pub fn new(device_id: &str, stopper: &Stopper) -> Result<Self, Error> {
        let sessions = SessionWatch::new(device_id)?;
        let events = StateNotifier {
            changed: Arc::clone(&sessions.created),
        }
        .into();
        Ok(Self {
            followed: Vec::new(),
            sessions,
            events,
            stop: Arc::clone(&stopper.0),
        })
    }

    /// Whether a program records the device now. From then on, a change ends the next `wait`.
    pub fn recording(&mut self) -> Result<bool, Error> {
        let controls = self.sessions.controls()?;
        let mut followed = Vec::with_capacity(controls.len());
        for session in controls {
            // SAFETY: valid session control.
            if unsafe { session.GetState() }.is_ok_and(|state| state == AudioSessionStateExpired) {
                // Over for good.
                continue;
            }
            // SAFETY: valid session and callback object; `Followed` unregisters it once, and holds
            // both until then.
            unsafe { session.RegisterAudioSessionNotification(&self.events) }
                .context("IAudioSessionControl::RegisterAudioSessionNotification")?;
            followed.push(Followed {
                session,
                events: self.events.clone(),
            });
        }
        // The former ones only go now: no change is missed in between.
        self.followed = followed;
        for Followed { session, .. } in &self.followed {
            // SAFETY: valid session control.
            let state = unsafe { session.GetState() }.context("IAudioSessionControl::GetState")?;
            if state == AudioSessionStateActive {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Blocks until something may have changed, the stopper stops it, or `limit` has passed.
    pub fn wait(&mut self, limit: Option<Duration>) -> Result<Woken, Error> {
        let events = [self.stop.0, self.sessions.created.0];
        let limit = limit.map_or(INFINITE, |limit| limit.as_millis() as u32);
        // SAFETY: two valid event handles, owned by `self` for the whole call.
        let wait = unsafe { WaitForMultipleObjects(&events, false, limit) };
        if wait == WAIT_TIMEOUT {
            return Ok(Woken::TimedOut);
        }
        match wait.0.wrapping_sub(WAIT_OBJECT_0.0) {
            0 => Ok(Woken::Stopped),
            1 => Ok(Woken::Changed),
            _ => Err(Error::Os {
                call: "WaitForMultipleObjects",
                code: wait.0 as i32,
                message: "unexpected wait result".to_owned(),
            }),
        }
    }
}

impl Drop for Followed {
    fn drop(&mut self) {
        // SAFETY: unregisters, once, the callback `recording` registered.
        let _ = unsafe { self.session.UnregisterAudioSessionNotification(&self.events) };
    }
}

/// What Windows calls when a session changes, on a thread of its own: it only sets the event.
#[implement(IAudioSessionEvents)]
struct StateNotifier {
    changed: Arc<OwnedEvent>,
}

// Called from Windows' threads: checked as for `Notifier`.
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<StateNotifier>();
};

impl StateNotifier {
    fn tell(&self) {
        // SAFETY: the event stays open as long as this `Arc` holds it.
        let _ = unsafe { SetEvent(self.changed.0) };
    }
}

#[allow(non_snake_case)]
impl IAudioSessionEvents_Impl for StateNotifier_Impl {
    fn OnDisplayNameChanged(&self, _name: &PCWSTR, _context: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(&self, _path: &PCWSTR, _context: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _volume: f32, _muted: BOOL, _context: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnChannelVolumeChanged(
        &self,
        _count: u32,
        _volumes: *const f32,
        _changed: u32,
        _context: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _group: *const GUID, _context: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, _state: AudioSessionState) -> windows::core::Result<()> {
        self.tell();
        Ok(())
    }

    fn OnSessionDisconnected(&self, _reason: AudioSessionDisconnectReason) -> windows::core::Result<()> {
        self.tell();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_when_a_program_starts_and_stops_recording() {
        let Ok(devices) = list_devices() else { return };
        // Preferably the cable, which nothing may be recording; else any microphone.
        let Some(device) = crate::virtual_cable_output(&devices)
            .or_else(|| devices.iter().find(|device| device.direction == Direction::Capture))
        else {
            return;
        };
        let stopper = Stopper::new().unwrap();
        let mut watch = RecorderWatch::new(&device.id, &stopper).unwrap();
        if watch.recording().unwrap() {
            // Another program is at it: nothing to see here.
            return;
        }
        let limit = Some(Duration::from_secs(2));
        let stream = Stream::open(&enumerator().unwrap(), &device.id, 48_000, 2, Duration::from_millis(20)).unwrap();
        // SAFETY: valid client, its event handle set by `Stream::open`.
        unsafe { stream.client.Start() }.unwrap();
        while !watch.recording().unwrap() {
            assert_eq!(watch.wait(limit).unwrap(), Woken::Changed, "the start was not told");
        }
        // SAFETY: valid, started client.
        unsafe { stream.client.Stop() }.unwrap();
        while watch.recording().unwrap() {
            assert_eq!(watch.wait(limit).unwrap(), Woken::Changed, "the stop was not told");
        }
        stopper.stop();
        while watch.wait(limit).unwrap() == Woken::Changed {}
        assert_eq!(watch.wait(limit).unwrap(), Woken::Stopped);
    }
}
