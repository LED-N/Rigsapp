use std::thread;
use std::time::Duration;

use rigsapp_hid::logitech_hidpp20::{Message, ReceiverNotice, feature, receiver_notice};

use super::read::open_mouse;
use crate::Error;

/// A listener thread only holds a few reports: a small stack is plenty.
const LISTENER_STACK_SIZE: usize = 64 * 1024;

/// What the listener of a mouse hears.
#[derive(Debug, Clone)]
pub enum MouseNotice {
    /// An event of the onboard profiles or of the DPI.
    Event(Message),
    /// The listener stopped: the mouse left its receiver (asleep, switched off, on its cable).
    Away,
    /// The listener stopped (the mouse was unplugged, or cannot be read any more): why.
    Stopped(String),
}

/// What `message` says of the mouse at `device_index`, if anything; `wanted`: the indices of
/// the features listened to.
fn hear(message: Message, device_index: u8, wanted: &[u8]) -> Option<MouseNotice> {
    if message.device_index() != device_index {
        return None;
    }
    match receiver_notice(&message) {
        Some(ReceiverNotice::Link { linked: false, .. } | ReceiverNotice::Unpaired { .. }) => Some(MouseNotice::Away),
        Some(ReceiverNotice::Link { linked: true, .. }) => None,
        None => wanted
            .contains(&message.feature_index())
            .then_some(MouseNotice::Event(message)),
    }
}

/// Starts listening to the first plugged mouse whose id is `id`. `sink` is called on the
/// listener's thread, and must not block.
pub fn listen(id: &str, sink: impl Fn(MouseNotice) + Send + 'static) -> Result<(), Error> {
    let mut mouse = open_mouse(id)?;
    let mut wanted = Vec::new();
    for feature in [feature::ONBOARD_PROFILES, feature::ADJUSTABLE_DPI] {
        if let Some(index) = mouse.hidpp.feature_index(feature)? {
            wanted.push(index);
        }
    }
    if wanted.is_empty() {
        return Err(Error::Message(format!(
            "device \"{id}\" has neither onboard profiles nor adjustable DPI"
        )));
    }
    let device_index = mouse.hidpp.device_index();
    thread::Builder::new()
        .name("mouse-listener".to_owned())
        .stack_size(LISTENER_STACK_SIZE)
        .spawn(move || {
            loop {
                match mouse.hidpp.next_notification(Duration::MAX) {
                    Ok(Some(message)) => match hear(message, device_index, &wanted) {
                        Some(MouseNotice::Away) => {
                            sink(MouseNotice::Away);
                            break;
                        }
                        Some(notice) => sink(notice),
                        // Another device's or feature's event.
                        None => {}
                    },
                    // Never without a deadline.
                    Ok(None) => {}
                    Err(error) => {
                        sink(MouseNotice::Stopped(error.to_string()));
                        break;
                    }
                }
            }
        })
        .map_err(|error| Error::Message(format!("cannot start the mouse listener: {error}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONBOARD: u8 = 0x09;

    fn event(device_index: u8, feature_index: u8, params: &[u8]) -> Message {
        // A long report; function 0, software ID 0: a notification.
        let mut report = vec![0x11, device_index, feature_index, 0x00];
        report.extend_from_slice(params);
        report.resize(20, 0);
        Message::decode(&report).unwrap()
    }

    #[test]
    fn keeps_to_the_mouse_s_slot() {
        let heard = |message| hear(message, 1, &[ONBOARD]);
        assert!(matches!(heard(event(1, ONBOARD, &[0, 2])), Some(MouseNotice::Event(_))));
        assert!(heard(event(2, ONBOARD, &[0, 2])).is_none(), "another device");
        assert!(heard(event(1, 0x06, &[50])).is_none(), "another feature");
        // The receiver's connection notices: link lost (bit 6), then back.
        assert!(matches!(
            heard(event(1, 0x41, &[0x40, 0x9F, 0x40])),
            Some(MouseNotice::Away)
        ));
        assert!(heard(event(1, 0x41, &[0x00, 0x9F, 0x40])).is_none());
        assert!(heard(event(3, 0x41, &[0x40, 0x9F, 0x40])).is_none());
    }

    #[test]
    fn a_wired_mouse_is_heard_at_its_own_index() {
        assert!(matches!(
            hear(event(0xFF, ONBOARD, &[0, 3]), 0xFF, &[ONBOARD]),
            Some(MouseNotice::Event(_))
        ));
    }
}
