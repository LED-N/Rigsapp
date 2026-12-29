//! What a device says by itself: its buttons, its dial, its battery, whether a receiver hears it.

use super::keys::{self, BUTTONS, DIAL_LEFT, DIAL_RIGHT, KEYS};
use super::models::{Model, Parts, Role};
use super::{Dialect, property as p};

/// The report ID a headset tells its news with.
pub(super) const HEADSET: u8 = 3;

const KEYS_NOW: u8 = 0x02;
const TURN: u8 = 0x05;
const STATE: u8 = 0x01;
const PRESENCE: u8 = 0x36;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// Every control held now.
    Held(Vec<u16>),
    /// The dial turned by a notch: [`DIAL_LEFT`] or [`DIAL_RIGHT`].
    Turned(u16),
    /// A device came or went; the receiver does not always say which.
    Presence { on: bool, product_id: Option<u16> },
    /// Its battery changed: it is read again.
    Battery,
}

impl Heard {
    /// `report`: as the event collection gives it; `target`: [`Bragi`](super::Bragi)'s.
    pub fn decode(model: &Model, dialect: Dialect, target: u8, report: &[u8]) -> Option<Self> {
        if dialect.is_early() {
            return super::before::heard(model, dialect, report);
        }
        if dialect == Dialect::Headset {
            return Self::of_headset(report);
        }
        // The newer ones put two more bytes before.
        let shift = if dialect == Dialect::Older { 0 } else { 2 };
        // What is plugged in by its own cable speaks for itself only.
        let ours = target == 0 || *report.first()? & 7 == target;
        let rest = report.get(1 + shift..)?;
        match *rest {
            [STATE, PRESENCE, _, state, ..] => Some(Self::Presence {
                on: state != 0,
                product_id: Some(u16::from_le_bytes([*report.get(10)?, *report.get(11)?])).filter(|id| *id != 0),
            }),
            [STATE, p::BATTERY | p::CHARGE, ..] if ours => Some(Self::Battery),
            // Another device of the same receiver.
            _ if !ours => None,
            [KEYS_NOW, ref bits @ ..] => Some(Self::Held(held(model, bits))),
            [TURN, _, _, way, ..] if way != 0 && matches!(model.parts, Parts::Keyboard { .. }) => {
                let left = way > 0x7F;
                Some(Self::Turned(if left { DIAL_LEFT } else { DIAL_RIGHT }))
            }
            _ => None,
        }
    }

    fn of_headset(report: &[u8]) -> Option<Self> {
        match *report {
            [HEADSET, _, _, p::BATTERY | p::CHARGE, ..] => Some(Self::Battery),
            [HEADSET, 0, _, PRESENCE, _, state, ..] => Some(Self::Presence {
                on: state != 0,
                product_id: None,
            }),
            _ => None,
        }
    }
}

fn held(model: &Model, bits: &[u8]) -> Vec<u16> {
    let down = (0u8..).zip(bits).take(20).flat_map(|(byte, bits)| {
        (0..8u8)
            .filter(move |bit| bits >> bit & 1 == 1)
            .map(move |bit| byte * 8 + bit)
    });
    match &model.parts {
        Parts::Mouse { buttons, .. } => down
            .filter_map(|bit| buttons.get(usize::from(bit)))
            .filter(|role| **role != Role::Nothing)
            .map(|role| BUTTONS + *role as u16)
            .collect(),
        Parts::Keyboard { .. } => down
            .filter_map(keys::number_of)
            .map(|number| KEYS + u16::from(number))
            .collect(),
        Parts::Headset | Parts::Lights => Vec::new(),
    }
}
