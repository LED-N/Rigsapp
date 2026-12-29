//! The profiles in a keyboard's own memory, as the interface shows and writes them
//! ([`rigsapp_devices::onboard_keyboard`]). No Win32 here: `tray.rs` passes the wake-ups.
//!
//! Nothing is kept between two requests: each one is a job of the devices' thread, answered
//! once done with the profile as the keyboard then has it.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_core::onboard_profile::OnboardContent;
use rigsapp_devices::keyboard::{AnyKeyboard, open_keyboard};
use rigsapp_devices::onboard_keyboard::{Unit, original};
use rigsapp_devices::safeguards::Safeguards;
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{MAX_MESSAGE_BYTES, OnboardDetails, ReplyBody};

use crate::app::Wake;
use crate::devices::DeviceQueue;
use crate::log;
use crate::profiles::Reply;

/// What the rest of a reply takes, at most.
const MARGIN: usize = 2 * 1024;

/// What a client asks of a keyboard's memory.
#[derive(Debug)]
pub enum Wish {
    /// `None`: the profile in use.
    Read(Option<u8>),
    Store(u8, Box<OnboardContent>),
    Restore(u8),
    Choose(u8),
}

struct Finished {
    device: String,
    reply: Reply,
    /// The keyboard shows its own lighting now, whatever Rigsapp showed on it.
    touched: bool,
}

pub struct OnboardProfiles {
    queue: DeviceQueue,
    wake: Wake,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
}

impl OnboardProfiles {
    pub fn start(queue: DeviceQueue, wake: Wake) -> Self {
        let (done, finished) = mpsc::channel();
        Self {
            queue,
            wake,
            done,
            finished,
        }
    }

    /// Answered once done ([`OnboardProfiles::take_finished`]).
    pub fn ask(&self, client: ClientId, id: u32, device: String, wish: Wish) {
        let done = self.done.clone();
        let wake = Arc::clone(&self.wake);
        self.queue.run(move || {
            let touched = !matches!(wish, Wish::Read(_));
            let result = open_keyboard(&device)
                .and_then(|mut opened| carry_out(&mut opened, wish, Safeguards::for_user))
                .map_err(|error| error.to_string());
            let body = match result.and_then(fits) {
                Ok(details) => ReplyBody::Onboard(Box::new(details)),
                Err(message) => {
                    log::line(format_args!("Keyboard {device}, its own profiles: {message}"));
                    ReplyBody::Error { message }
                }
            };
            let reply = Reply { client, id, body };
            let finished = Finished { device, reply, touched };
            if done.send(finished).is_ok() {
                wake();
            }
        });
    }

    /// The replies to send, and the keyboards whose lighting must be shown again.
    pub fn take_finished(&self) -> (Vec<Reply>, Vec<String>) {
        let mut touched = Vec::new();
        let replies = self.finished.try_iter().map(|finished| {
            if finished.touched {
                touched.push(finished.device);
            }
            finished.reply
        });
        (replies.collect(), touched)
    }
}

/// A profile full of long macros does not go through the channel.
fn fits(details: OnboardDetails) -> Result<OnboardDetails, String> {
    let size = serde_json::to_vec(&details).map_err(|error| error.to_string())?.len();
    if size + MARGIN > MAX_MESSAGE_BYTES {
        return Err("the macros of this profile are too long to be shown".to_owned());
    }
    Ok(details)
}

fn carry_out(
    keyboard: &mut AnyKeyboard,
    wish: Wish,
    guards: impl Fn() -> Result<Safeguards, rigsapp_devices::Error>,
) -> Result<OnboardDetails, rigsapp_devices::Error> {
    let AnyKeyboard { spec, unit_id, board } = keyboard;
    let unit = Unit {
        spec,
        id: unit_id.as_deref(),
    };
    let onboard = board
        .onboard()
        .ok_or_else(|| format!("the {} has no profiles Rigsapp can read", spec.name))?;
    let said = |what: &str, profile: u8, backup: Option<std::path::PathBuf>| match backup {
        Some(backup) => log::line(format_args!(
            "Keyboard {}: profile {profile} {what}, read back identical; backup: {}.",
            spec.id,
            backup.display()
        )),
        None => log::line(format_args!("Keyboard {}: profile {profile} already was so.", spec.id)),
    };
    let profile = match wish {
        Wish::Read(profile) => profile,
        Wish::Store(profile, content) => {
            said("written", profile, onboard.store(unit, profile, &content, &guards()?)?);
            Some(profile)
        }
        Wish::Restore(profile) => {
            said("put back", profile, onboard.restore(unit, profile, &guards()?)?);
            Some(profile)
        }
        Wish::Choose(profile) => {
            onboard.choose(profile)?;
            log::line(format_args!("Keyboard {}: profile {profile} is in use.", spec.id));
            Some(profile)
        }
    };
    let read = onboard.read(spec, profile)?;
    Ok(OnboardDetails {
        device: spec.id.clone(),
        profile: read.profile,
        profiles: read.profiles,
        active: read.active,
        content: read.content,
        can_change: read.can_change,
        // Without a backup folder there is nothing to put back.
        restorable: guards().is_ok_and(|guards| original(unit, &guards).is_some()),
        vendor_app: rigsapp_devices::vendor::running_vendor_app(spec.vendor_id)
            .ok()
            .flatten()
            .map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_core::onboard_profile::OnboardAction;
    use rigsapp_hid::fake::{SimulatedApex, SimulatedStreak};
    use rigsapp_hid::fnatic_streak::StreakDevice;
    use rigsapp_hid::steelseries_apex::ApexDevice;

    use super::*;

    fn keyboard(id: &str, board: Box<dyn rigsapp_devices::keyboard::Board>) -> AnyKeyboard {
        AnyKeyboard {
            spec: DeviceDb::builtin().unwrap().find_id(id).unwrap().clone(),
            unit_id: Some("0001".to_owned()),
            board,
        }
    }

    #[test]
    fn a_profile_is_written_and_put_back() {
        let folder: PathBuf = std::env::temp_dir().join(format!("rigsapp-test-{}-onboard", std::process::id()));
        let guards = || {
            let lock = format!(r"Local\Rigsapp.Test-{}-onboard", std::process::id());
            Ok(Safeguards::new(folder.clone(), |_| Ok(None), lock))
        };
        let mut streak = keyboard("ministreak", Box::new(StreakDevice::new(SimulatedStreak::mini())));
        let first = carry_out(&mut streak, Wish::Read(None), guards).unwrap();
        assert_eq!((first.profile, first.active, first.restorable), (1, 1, false));
        let mut content = first.content.clone();
        content
            .normal
            .insert("capslock".to_owned(), OnboardAction::Key { key: "esc".to_owned() });
        let stored = carry_out(&mut streak, Wish::Store(3, Box::new(content.clone())), guards).unwrap();
        assert_eq!((stored.profile, stored.active, stored.restorable), (3, 1, true));
        assert_eq!(stored.content, content);
        assert_eq!(carry_out(&mut streak, Wish::Choose(3), guards).unwrap().active, 3);
        assert_eq!(
            carry_out(&mut streak, Wish::Restore(3), guards).unwrap().content,
            first.content
        );
        let _ = std::fs::remove_dir_all(&folder);

        let mut apex = keyboard("apex", Box::new(ApexDevice::new(SimulatedApex::tkl_gen3())));
        assert!(carry_out(&mut apex, Wish::Read(None), guards).is_err());
    }
}
