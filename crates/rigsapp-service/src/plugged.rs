//! HID devices and audio endpoints, for the local channel's clients (the
//! interface's home page): listed when the service starts and once plugs and unplugs have
//! settled, and read in detail when a client asks. No Win32 here: `tray.rs` passes the USB
//! devices that come and go.
//!
//! Like the profiles, the work is done on the devices' thread (`devices.rs`), and the result
//! comes back through a channel; `wake` asks the tray's thread to read it
//! ([`Plugged::take_finished`]).

use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_core::inventory::{Access, Entry, Feature, Support};
use rigsapp_devices::inventory;
use rigsapp_devices::summary::{self, Details};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{Device, DeviceDetails, ReplyBody};

use crate::app::Wake;
use crate::devices::DeviceQueue;
use crate::log;
use crate::profiles::Reply;

enum Finished {
    Listed(Result<Vec<Entry>, String>),
    Audio(Result<Vec<Entry>, String>),
    Details {
        client: ClientId,
        id: u32,
        result: Result<Vec<Details>, String>,
    },
}

pub struct Plugged {
    queue: DeviceQueue,
    wake: Wake,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
    hid: Vec<Entry>,
    audio: Vec<Entry>,
    /// The last list.
    devices: Vec<Device>,
    /// The others, as last written in the log.
    others: String,
}

impl Plugged {
    /// Lists the devices plugged in now.
    pub fn start(queue: DeviceQueue, wake: Wake) -> Self {
        let plugged = Self::new(queue, wake);
        plugged.list();
        plugged
    }

    fn new(queue: DeviceQueue, wake: Wake) -> Self {
        let (done, finished) = mpsc::channel();
        Self {
            queue,
            wake,
            done,
            finished,
            hid: Vec::new(),
            audio: Vec::new(),
            devices: Vec::new(),
            others: String::new(),
        }
    }

    fn send(&self, job: impl FnOnce() -> Finished + Send + 'static) {
        let done = self.done.clone();
        let wake = self.wake.clone();
        self.queue.run(move || {
            if done.send(job()).is_ok() {
                wake();
            }
        });
    }

    fn list(&self) {
        self.list_hid();
        self.refresh_audio();
    }

    /// The HID devices only: a wireless device is back behind its receiver.
    pub fn list_hid(&self) {
        self.send(|| Finished::Listed(inventory::hid().map_err(|error| error.to_string())));
    }

    pub fn refresh_audio(&self) {
        self.send(|| Finished::Audio(inventory::audio().map_err(|error| error.to_string())));
    }

    pub fn inventory(&self) -> Vec<Entry> {
        self.hid.iter().chain(&self.audio).cloned().collect()
    }

    /// A game controller is plugged in, as last listed.
    pub fn has_controller(&self) -> bool {
        self.hid.iter().any(Entry::controller)
    }

    /// Live replies can remove adapter capabilities, never introduce new ones.
    /// Ignore replies belonging to a unit that has since been replaced.
    fn verify(&mut self, details: &Details) {
        let Some((key, features)) = &details.verified else {
            return;
        };
        let Some(entry) = self
            .hid
            .iter_mut()
            .find(|e| e.instance == *key && e.support == Support::Configurable)
        else {
            return;
        };
        entry.verified = true;
        entry
            .capabilities
            .retain(|(f, access)| *access == Access::Detected || features.contains(f));
        if entry.kind == "mouse" && !features.contains(&Feature::Profiles) {
            entry.capabilities.retain_mut(|(f, access)| match f {
                Feature::Dpi | Feature::Lighting => {
                    *access = Access::Temporary;
                    true
                }
                _ => *access == Access::Detected,
            });
        }
        if !entry.configurable() {
            entry.support = Support::Unavailable;
            self.devices.retain(|d| Some(&d.id) != entry.model.as_ref());
        }
    }

    /// The devices that came or went have settled: they are listed again.
    pub fn settled(&self) {
        self.list();
    }

    /// Reads what each device says now; the reply goes to `client` through
    /// [`Plugged::take_finished`].
    pub fn details_for_client(&self, client: ClientId, id: u32) {
        self.send(move || Finished::Details {
            client,
            id,
            result: summary::details().map_err(|error| error.to_string()),
        });
    }

    /// The devices plugged in, as last listed.
    pub fn devices(&self) -> Vec<Device> {
        self.devices.clone()
    }

    /// What the devices' thread finished since the last call: the list is updated (and the
    /// log says what changed), and the replies to send are returned.
    pub fn take_finished(&mut self) -> Vec<Reply> {
        let mut replies = Vec::new();
        while let Ok(finished) = self.finished.try_recv() {
            match finished {
                Finished::Listed(Ok(listed)) => {
                    let devices: Vec<Device> = listed
                        .iter()
                        .filter(|e| e.configurable())
                        .map(|e| Device {
                            id: e.model.clone().expect("configurable model"),
                            name: e.name.clone(),
                            kind: e.kind.clone(),
                        })
                        .collect();
                    let others = others(&listed);
                    if others != self.others {
                        log::line(format_args!(
                            "Other HID devices, without settings of their own here: {others}."
                        ));
                        self.others = others;
                    }
                    self.hid = listed;
                    if devices != self.devices {
                        log::line(format_args!("Devices plugged in: {}.", names(&devices)));
                        self.devices = devices;
                    }
                }
                Finished::Audio(Ok(entries)) => self.audio = entries,
                Finished::Audio(Err(error)) => log::line(format_args!("Audio inventory unavailable: {error}")),
                Finished::Listed(Err(error)) => {
                    log::line(format_args!("The devices plugged in could not be listed: {error}"));
                }
                Finished::Details { client, id, result } => replies.push(Reply {
                    client,
                    id,
                    body: match result {
                        Ok(details) => {
                            for item in &details {
                                self.verify(item);
                            }
                            for failed in details.iter().filter(|details| details.error.is_some()) {
                                log::line(format_args!(
                                    "{} not read: {}",
                                    failed.plugged.name,
                                    failed.error.as_deref().unwrap_or_default()
                                ));
                            }
                            ReplyBody::Devices {
                                devices: details.into_iter().map(device_details).collect(),
                            }
                        }
                        Err(message) => ReplyBody::Error { message },
                    },
                }),
            }
        }
        replies
    }
}

fn device(plugged: &summary::Plugged) -> Device {
    Device {
        id: plugged.id.clone(),
        name: plugged.name.clone(),
        kind: plugged.kind.to_owned(),
    }
}

fn device_details(details: Details) -> DeviceDetails {
    DeviceDetails {
        device: device(&details.plugged),
        onboard_profile: details.onboard_profile,
        dpi: details.dpi.map(u32::from),
        firmware: details.firmware,
        error: details.error,
    }
}

/// "1D57:FA60 receiver, 0B05:19AF hid", or "none": what tells an unknown device from afar. Never
/// its name: a Bluetooth one may hold its owner's. Some have a page from another module.
fn others(listed: &[Entry]) -> String {
    let mut others: Vec<String> = listed
        .iter()
        .filter(|entry| entry.support == Support::Detected)
        // The receiver of a mouse that has settings here.
        .filter(|entry| {
            let same = |other: &Entry| other.configurable() && other.usb_id == entry.usb_id;
            entry.kind != "receiver" || !listed.iter().any(same)
        })
        .filter_map(|entry| Some(format!("{} {}", entry.usb_id.as_ref()?, entry.kind)))
        .collect();
    others.sort();
    others.dedup();
    if others.is_empty() {
        return "none".to_owned();
    }
    others.join(", ")
}

/// "Logitech G502 HERO, Corsair K70 LUX RGB", or "none".
fn names(devices: &[Device]) -> String {
    if devices.is_empty() {
        return "none".to_owned();
    }
    devices
        .iter()
        .map(|device| device.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::devices::DeviceThread;

    fn g502() -> summary::Plugged {
        summary::Plugged {
            id: "g502".to_owned(),
            name: "Logitech G502 HERO".to_owned(),
            kind: "mouse",
        }
    }

    #[test]
    fn the_list_and_the_details_come_back_to_the_tray() {
        // No job is queued: the results are handed in as the devices' thread would.
        let thread = DeviceThread::start().unwrap();
        let mut plugged = Plugged::new(thread.queue(), Arc::new(|| {}));

        let entry = Entry {
            instance: "test".into(),
            name: g502().name,
            kind: "mouse".into(),
            model: Some("g502".into()),
            usb_id: Some("046D:C08B".into()),
            collections: 7,
            support: Support::Configurable,
            verified: false,
            capabilities: vec![(Feature::Dpi, Access::TemporaryAndStored)],
        };
        let mut unknown = entry.clone();
        unknown.instance = "unknown".into();
        unknown.model = None;
        unknown.name = "Somebody's mouse".into();
        unknown.usb_id = Some("1D57:FA60".into());
        unknown.support = Support::Detected;
        unknown.capabilities.clear();
        // A receiver is told only while nothing behind it has settings here.
        let mut receiver = unknown.clone();
        receiver.kind = "receiver".into();
        assert_eq!(others(&[receiver.clone()]), "1D57:FA60 receiver");
        let mut behind = entry.clone();
        behind.usb_id = receiver.usb_id.clone();
        assert_eq!(others(&[receiver, behind]), "none");
        plugged.done.send(Finished::Listed(Ok(vec![entry, unknown]))).unwrap();
        assert!(plugged.take_finished().is_empty());
        assert_eq!(
            plugged.devices(),
            [Device {
                id: "g502".to_owned(),
                name: "Logitech G502 HERO".to_owned(),
                kind: "mouse".to_owned(),
            }]
        );
        // A listing that fails keeps the last list.
        plugged.done.send(Finished::Listed(Err("no HID".to_owned()))).unwrap();
        plugged.take_finished();
        assert_eq!(plugged.devices().len(), 1);
        assert_eq!(plugged.inventory().len(), 2);
        assert_eq!(plugged.others, "1D57:FA60 mouse");
        assert_eq!(others(&[]), "none");

        let client = ClientId(3);
        plugged
            .done
            .send(Finished::Details {
                client,
                id: 9,
                result: Ok(vec![Details {
                    plugged: g502(),
                    verified: Some(("test".into(), vec![Feature::Dpi])),
                    onboard_profile: Some(2),
                    dpi: Some(1600),
                    firmware: None,
                    error: None,
                }]),
            })
            .unwrap();
        let replies = plugged.take_finished();
        assert_eq!(replies.len(), 1);
        assert_eq!((replies[0].client, replies[0].id), (client, 9));
        let ReplyBody::Devices { devices } = &replies[0].body else {
            panic!("devices: {:?}", replies[0].body);
        };
        assert_eq!((devices[0].onboard_profile, devices[0].dpi), (Some(2), Some(1600)));
        assert_eq!(plugged.inventory()[0].access(Feature::Dpi), Some(Access::Temporary));
        assert_eq!(names(&plugged.devices()), "Logitech G502 HERO");
        assert_eq!(names(&[]), "none");
    }
}
