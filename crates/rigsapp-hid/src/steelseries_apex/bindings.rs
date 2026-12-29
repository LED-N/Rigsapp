//! What each key does, on three layers: pressed, pressed with Fn, pressed deeper (the second
//! action of an adjustable key). In the keyboard's RAM, like the depths.
//!
//! ```text
//! feature 36 layer nn [key action code code code code] × nn
//! feature B6 layer nn [key 0 0 0 0 0] × nn, then the feature report read back:
//!         B6 error layer nn [key action code code code code] × nn
//! output  35 key     the key that opens the Fn layer
//! ```

use std::collections::BTreeMap;

use super::boards::Board;
use super::keys;

/// The actions of the keys of one layer, by HID usage.
pub type Actions = BTreeMap<u8, Action>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Layer {
    Normal,
    Fn,
    /// Pressed past the second depth.
    Second,
}

impl Layer {
    pub const ALL: [Self; 3] = [Self::Normal, Self::Fn, Self::Second];

    pub(super) fn code(self) -> u8 {
        self as u8
    }

    /// The keys that have this layer on `board`.
    pub fn keys(self, board: &Board) -> Vec<u8> {
        match self {
            Self::Normal | Self::Fn => board.rebindable(),
            Self::Second if board.has_second() => keys::adjustable().collect(),
            Self::Second => Vec::new(),
        }
    }
}

/// What a key does. The usages are those of a keyboard: positions on a US one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Its own: the key itself on the normal layer, nothing special on the others.
    Own,
    Nothing,
    /// Up to four keys together, modifiers (0xE0-0xE7) included; 0: none.
    Keys([u8; 4]),
    /// A media key (HID consumer usage).
    Media(u16),
    /// A mouse button, 1 to 8.
    MouseButton(u8),
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    /// One of the keyboard's own functions (its Fn shortcuts: brightness, screen…). Their codes
    /// are not documented: kept as read, never made up.
    Keyboard([u8; 4]),
    /// Anything else (a macro…), kept as read.
    Other(u8, [u8; 4]),
}

/// Plays a macro of the profile in use ([`super::macros`]).
pub(super) const MACRO: u8 = 0x71;

mod code {
    pub const NONE: u8 = 0x00;
    pub const WHEEL_UP: u8 = 0x31;
    pub const WHEEL_DOWN: u8 = 0x32;
    pub const WHEEL_LEFT: u8 = 0x33;
    pub const WHEEL_RIGHT: u8 = 0x34;
    pub const KEYS: u8 = 0x51;
    pub const MEDIA: u8 = 0x61;
    pub const KEYBOARD: u8 = 0x62;
}

impl Action {
    /// The five bytes the keyboard keeps for `key` on `layer`.
    pub(super) fn to_bytes(self, key: u8, layer: Layer) -> [u8; 5] {
        let (action, codes) = match self {
            Self::Own if layer == Layer::Normal => (code::KEYS, [key, 0, 0, 0]),
            Self::Own => (code::NONE, [0; 4]),
            // Without action the key would do its own: a key that types nothing instead.
            Self::Nothing => (code::KEYS, [0; 4]),
            Self::Keys(usages) => (code::KEYS, usages),
            Self::Media(usage) => {
                let [low, high] = usage.to_le_bytes();
                (code::MEDIA, [low, high, 0, 0])
            }
            Self::MouseButton(button) => (button.clamp(1, 8), [0; 4]),
            Self::WheelUp => (code::WHEEL_UP, [0; 4]),
            Self::WheelDown => (code::WHEEL_DOWN, [0; 4]),
            Self::WheelLeft => (code::WHEEL_LEFT, [0; 4]),
            Self::WheelRight => (code::WHEEL_RIGHT, [0; 4]),
            Self::Keyboard(codes) => (code::KEYBOARD, codes),
            Self::Other(action, codes) => (action, codes),
        };
        [action, codes[0], codes[1], codes[2], codes[3]]
    }

    pub(super) fn from_bytes(bytes: [u8; 5], key: u8, layer: Layer) -> Self {
        let [action, a, b, c, d] = bytes;
        let codes = [a, b, c, d];
        match (action, codes) {
            (code::KEYS, [own, 0, 0, 0]) if own == key && layer == Layer::Normal => Self::Own,
            (code::KEYS, [0, 0, 0, 0]) => Self::Nothing,
            (code::KEYS, usages) => Self::Keys(usages),
            (code::NONE, _) => Self::Own,
            (code::MEDIA, [low, high, 0, 0]) => Self::Media(u16::from_le_bytes([low, high])),
            (1..=8, [0, 0, 0, 0]) => Self::MouseButton(action),
            (code::WHEEL_UP, [0, 0, 0, 0]) => Self::WheelUp,
            (code::WHEEL_DOWN, [0, 0, 0, 0]) => Self::WheelDown,
            (code::WHEEL_LEFT, [0, 0, 0, 0]) => Self::WheelLeft,
            (code::WHEEL_RIGHT, [0, 0, 0, 0]) => Self::WheelRight,
            (code::KEYBOARD, codes) => Self::Keyboard(codes),
            (action, codes) => Self::Other(action, codes),
        }
    }
}

/// How many keys one report names: all of them, except on the keyboards with short reports.
pub(super) fn keys_per_report(feature_len: usize) -> usize {
    feature_len.saturating_sub(4) / 6
}

/// The reports (one, or a few when they are short) that set a whole layer: every key in `keys`,
/// those `actions` leaves out doing their own.
pub(super) fn write_reports(layer: Layer, keys: &[u8], actions: &Actions, feature_len: usize) -> Vec<Vec<u8>> {
    let report = |keys: &[u8]| {
        let mut report = vec![0x36, layer.code(), keys.len() as u8];
        for &key in keys {
            report.push(key);
            let action = actions.get(&key).copied().unwrap_or(Action::Own);
            report.extend(action.to_bytes(key, layer));
        }
        report
    };
    keys.chunks(keys_per_report(feature_len).max(1)).map(report).collect()
}

/// Asks what `keys` do, few enough for one report.
pub(super) fn read_report(layer: Layer, keys: &[u8]) -> Vec<u8> {
    let mut report = vec![0xB6, layer.code(), keys.len() as u8];
    for &key in keys {
        report.extend([key, 0, 0, 0, 0, 0]);
    }
    report
}

/// The actions in the reply to [`read_report`]; `None`: not that reply, or an error, or a key
/// missing (the feature report holds the last command's answer, whoever sent it).
pub(super) fn parse_reply(layer: Layer, keys: &[u8], reply: &[u8]) -> Option<Actions> {
    let [0xB6, 0, reply_layer, count, entries @ ..] = reply else {
        return None;
    };
    if *reply_layer != layer.code() || usize::from(*count) != keys.len() {
        return None;
    }
    let actions: Actions = entries
        .chunks_exact(6)
        .take(keys.len())
        .map(|entry| {
            let bytes = [entry[1], entry[2], entry[3], entry[4], entry[5]];
            (entry[0], Action::from_bytes(bytes, entry[0], layer))
        })
        .collect();
    keys.iter().all(|key| actions.contains_key(key)).then_some(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steelseries_apex::boards::TKL_GEN3;

    #[test]
    fn actions_keep_through_their_bytes() {
        let key = 0x39;
        for layer in Layer::ALL {
            for action in [
                Action::Own,
                Action::Nothing,
                Action::Keys([0xE0, 0x04, 0, 0]),
                Action::Media(0x00E9),
                Action::MouseButton(4),
                Action::WheelUp,
                Action::WheelDown,
                Action::WheelLeft,
                Action::WheelRight,
                Action::Keyboard([2, 1, 0, 0]),
                Action::Other(MACRO, [0, 0, 3, 0]),
            ] {
                assert_eq!(Action::from_bytes(action.to_bytes(key, layer), key, layer), action);
            }
        }
        // As documented: Caps Lock types Ctrl+A.
        assert_eq!(
            Action::Keys([0xE0, 0x04, 0, 0]).to_bytes(key, Layer::Normal),
            [0x51, 0xE0, 0x04, 0, 0]
        );
        assert_eq!(Action::Own.to_bytes(key, Layer::Normal), [0x51, key, 0, 0, 0]);
        assert_eq!(Action::Own.to_bytes(key, Layer::Fn), [0; 5]);
    }

    #[test]
    fn a_layer_fits_one_report_or_two() {
        let nothing = Actions::new();
        for layer in Layer::ALL {
            let reports = write_reports(layer, &layer.keys(&TKL_GEN3), &nothing, TKL_GEN3.feature_len);
            assert_eq!(reports.len(), 1);
            assert!(reports[0].len() <= super::super::FEATURE_LEN);
        }
        // Apex 9 TKL: the same keys, shorter reports.
        let apex_9 = Board::of(0x1634).unwrap();
        let keys = Layer::Fn.keys(apex_9);
        let reports = write_reports(Layer::Fn, &keys, &nothing, apex_9.feature_len);
        assert_eq!(reports.iter().map(|report| report[2]).collect::<Vec<_>>(), [84, 7]);
        assert!(reports.iter().all(|report| report.len() <= apex_9.feature_len));
        assert!(Layer::Second.keys(apex_9).is_empty());

        assert_eq!(parse_reply(Layer::Fn, &keys, &[0x40, 0x00]), None);
        assert_eq!(parse_reply(Layer::Fn, &keys, &[0xB6, 1]), None);
    }
}
