//! The own settings of the wireless headset plugged in, for the local channel's clients (the
//! interface's Headset page): sidetone, automatic switch-off, voice prompts, mute. No Win32
//! here. (`headset.rs` is something else: what the user hears of their own microphone.)
//!
//! Nothing is kept: each request reads the headset on the devices' thread (`devices.rs`), and
//! the reply comes back through a channel, as in `plugged.rs`. A change goes to the headset at
//! once and is read back. The revision tells the clients when to read again: a change made here,
//! the headset's own mute button, the headset switched on or off (heard by `battery.rs`).

use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_devices::battery::report_hex;
use rigsapp_devices::headset::{self, Changed, Headset, MAX_AUTO_OFF, Setting, Settings};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{HeadsetEdit, HeadsetSettings, ReplyBody};

use crate::app::Wake;
use crate::devices::DeviceQueue;
use crate::log;
use crate::profiles::Reply;

const NO_HEADSET: &str = "no headset that Rigsapp can set is plugged in";

enum Outcome {
    Read(Result<Option<Headset>, String>),
    Changed(Setting, Result<Changed, String>),
}

struct Finished {
    client: ClientId,
    id: u32,
    outcome: Outcome,
}

pub struct WirelessHeadset {
    queue: DeviceQueue,
    wake: Wake,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
    revision: u64,
    /// The last reading written to the log: only what differs is written again.
    logged: Option<Headset>,
}

impl WirelessHeadset {
    pub fn start(queue: DeviceQueue, wake: Wake) -> Self {
        let (done, finished) = mpsc::channel();
        Self {
            queue,
            wake,
            done,
            finished,
            revision: 0,
            logged: None,
        }
    }

    /// See [`State::headset_revision`](rigsapp_ipc::protocol::State::headset_revision).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The headset said that something changed: the clients read it again.
    pub fn changed(&mut self) {
        self.revision += 1;
    }

    /// Reads the settings; the reply goes to `client` through [`WirelessHeadset::take_finished`].
    pub fn read(&self, client: ClientId, id: u32) {
        self.send(client, id, || {
            Outcome::Read(headset::read().map_err(|error| headset::explain(&error)))
        });
    }

    /// Changes a setting, checked here first; the reply comes as for a reading.
    pub fn edit(&self, client: ClientId, id: u32, edit: HeadsetEdit) -> Result<(), String> {
        let setting = setting(edit)?;
        self.send(client, id, move || {
            Outcome::Changed(
                setting,
                headset::change(setting).map_err(|error| headset::explain(&error)),
            )
        });
        Ok(())
    }

    fn send(&self, client: ClientId, id: u32, job: impl FnOnce() -> Outcome + Send + 'static) {
        let done = self.done.clone();
        let wake = self.wake.clone();
        self.queue.run(move || {
            let finished = Finished {
                client,
                id,
                outcome: job(),
            };
            if done.send(finished).is_ok() {
                wake();
            }
        });
    }

    /// What the devices' thread finished since the last call: the replies to send.
    pub fn take_finished(&mut self) -> Vec<Reply> {
        let mut replies = Vec::new();
        while let Ok(Finished { client, id, outcome }) = self.finished.try_recv() {
            let body = self.reply(outcome);
            replies.push(Reply { client, id, body });
        }
        replies
    }

    fn reply(&mut self, outcome: Outcome) -> ReplyBody {
        let result = match outcome {
            Outcome::Read(result) => result.and_then(|headset| headset.ok_or_else(|| NO_HEADSET.to_owned())),
            Outcome::Changed(setting, Ok(changed)) => {
                if changed.sent {
                    self.revision += 1;
                    log::line(format_args!(
                        "Headset: {}: {setting} (before: {}).",
                        changed.headset.name,
                        describe(&changed.before)
                    ));
                }
                Ok(changed.headset)
            }
            Outcome::Changed(setting, Err(error)) => {
                // Whatever the headset holds now, the clients should show it.
                self.revision += 1;
                Err(format!("{setting}: {error}"))
            }
        };
        match result {
            Ok(headset) => {
                let details = details(&headset);
                self.log_reading(headset);
                ReplyBody::HeadsetSettings(details)
            }
            Err(message) => {
                log::line(format_args!("Headset: {message}."));
                ReplyBody::Error { message }
            }
        }
    }

    /// A reading that differs from the last one goes to the log, with the raw replies.
    fn log_reading(&mut self, headset: Headset) {
        if self
            .logged
            .as_ref()
            .is_some_and(|last| (&last.name, last.settings) == (&headset.name, headset.settings))
        {
            return;
        }
        let says = headset
            .settings
            .as_ref()
            .map_or_else(|| "switched off or out of range".to_owned(), describe);
        let raw: Vec<String> = headset.replies.iter().map(|reply| report_hex(reply)).collect();
        log::line(format_args!(
            "Headset: {}: {says} (raw {}).",
            headset.name,
            raw.join(" | ")
        ));
        self.logged = Some(headset);
    }
}

fn setting(edit: HeadsetEdit) -> Result<Setting, String> {
    Ok(match edit {
        HeadsetEdit::Sidetone { on } => Setting::Sidetone(on),
        HeadsetEdit::AutoOff { minutes } if minutes > MAX_AUTO_OFF => {
            return Err(format!("automatic switch-off: {MAX_AUTO_OFF} minutes at most"));
        }
        HeadsetEdit::AutoOff { minutes } => Setting::AutoOff(minutes),
        HeadsetEdit::VoicePrompts { on } => Setting::VoicePrompts(on),
        HeadsetEdit::MicrophoneMuted { muted } => Setting::MicrophoneMuted(muted),
        HeadsetEdit::Unknown => return Err("this service does not know this headset setting".to_owned()),
    })
}

fn details(headset: &Headset) -> HeadsetSettings {
    let settings = headset.settings.unwrap_or_default();
    HeadsetSettings {
        name: headset.name.clone(),
        on: headset.settings.is_some(),
        sidetone: settings.sidetone,
        sidetone_volume: settings.sidetone_volume,
        auto_off: settings.auto_off,
        voice_prompts: settings.voice_prompts,
        microphone_muted: settings.microphone_muted,
        microphone_plugged: settings.microphone_plugged,
    }
}

/// The settings in words, for the log.
fn describe(settings: &Settings) -> String {
    let known: Vec<String> = [
        settings.sidetone.map(|on| Setting::Sidetone(on).to_string()),
        settings
            .sidetone_volume
            .map(|volume| format!("sidetone volume {volume}")),
        settings.auto_off.map(|minutes| Setting::AutoOff(minutes).to_string()),
        settings.voice_prompts.map(|on| Setting::VoicePrompts(on).to_string()),
        settings
            .microphone_muted
            .map(|muted| Setting::MicrophoneMuted(muted).to_string()),
        settings
            .microphone_plugged
            .map(|plugged| format!("microphone {}", if plugged { "plugged in" } else { "unplugged" })),
    ]
    .into_iter()
    .flatten()
    .collect();
    if known.is_empty() {
        "no setting read".to_owned()
    } else {
        known.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::devices::DeviceThread;

    fn service() -> (WirelessHeadset, DeviceThread) {
        let thread = DeviceThread::start().unwrap();
        (WirelessHeadset::start(thread.queue(), Arc::new(|| {})), thread)
    }

    fn headset(settings: Option<Settings>) -> Headset {
        Headset {
            name: "HyperX Cloud Alpha Wireless".to_owned(),
            settings,
            replies: vec![vec![0x21, 0xBB, 0x03, 0x02]],
        }
    }

    #[test]
    fn a_change_made_moves_the_revision_and_a_reading_does_not() {
        let (mut service, _thread) = service();
        let settings = Settings {
            sidetone: Some(true),
            auto_off: Some(20),
            ..Settings::default()
        };
        let ReplyBody::HeadsetSettings(read) = service.reply(Outcome::Read(Ok(Some(headset(Some(settings)))))) else {
            panic!("the settings")
        };
        assert!(read.on);
        assert_eq!(
            (read.sidetone, read.auto_off, read.voice_prompts),
            (Some(true), Some(20), None)
        );
        assert_eq!(service.revision(), 0);

        let changed = |sent| Changed {
            headset: headset(Some(settings)),
            before: Settings::default(),
            sent,
        };
        service.reply(Outcome::Changed(Setting::AutoOff(20), Ok(changed(false))));
        assert_eq!(service.revision(), 0, "it had this value already");
        service.reply(Outcome::Changed(Setting::AutoOff(20), Ok(changed(true))));
        assert_eq!(service.revision(), 1);
        let failed = service.reply(Outcome::Changed(Setting::Sidetone(true), Err("no reply".to_owned())));
        assert!(matches!(failed, ReplyBody::Error { message } if message == "sidetone on: no reply"));
        assert_eq!(service.revision(), 2);
    }

    #[test]
    fn a_headset_off_or_absent_is_told_apart() {
        let (mut service, _thread) = service();
        let ReplyBody::HeadsetSettings(off) = service.reply(Outcome::Read(Ok(Some(headset(None))))) else {
            panic!("the settings")
        };
        assert!(!off.on);
        assert_eq!(off.sidetone, None);
        assert!(matches!(
            service.reply(Outcome::Read(Ok(None))),
            ReplyBody::Error { message } if message == NO_HEADSET
        ));
    }

    #[test]
    fn unknown_and_too_long_are_refused_before_the_headset() {
        assert!(setting(HeadsetEdit::Unknown).is_err());
        assert!(setting(HeadsetEdit::AutoOff { minutes: 61 }).is_err());
        assert_eq!(setting(HeadsetEdit::AutoOff { minutes: 0 }), Ok(Setting::AutoOff(0)));
    }
}
