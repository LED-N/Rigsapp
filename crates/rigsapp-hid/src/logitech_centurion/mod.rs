//! Logitech's recent wireless headsets (PRO X 2 LIGHTSPEED, G522…), which speak "Centurion"
//! rather than HID++ 2.0: the same idea (numbered features, functions, a software ID), in frames
//! of their own, and with the headset behind a second dialogue carried by its dongle.
//!
//! ```text
//! 51 len flags          | feature function·swid parameters… | zeros up to 64 bytes
//! 50 address len flags  | the same                          | (the other variant: G522)
//! ```
//!
//! `len` counts the flags and what follows them. One of the dongle's features, the bridge, takes
//! a request for the headset; its answer comes back as an event of the bridge:
//!
//! ```text
//! to it:   bridge 1·swid | 0·len_high len_low | 00 feature function·swid parameters…
//! from it: bridge 1·0    | (2 bytes)          | 00 feature function·swid data…
//! ```
//!
//! By its cable the headset answers without a bridge. Which features there are, and at which
//! index, is asked each time: nothing depends on the model.
//!
//! Written from the documentation of another project (Solaar), without any of these headsets:
//! tried on [`SimulatedCenturion`](crate::fake::SimulatedCenturion) only. Every request goes
//! through [`ALLOWED`].

mod discovery;
mod options;

use std::time::{Duration, Instant};

use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::{Error, Hidpp20ErrorCode, default_software_id};
use crate::transport::Transport;

pub use discovery::{CenturionEndpoint, USAGE_PAGE, find_endpoints};

/// A frame, its report ID included.
pub(crate) const FRAME_LEN: usize = 64;
pub(crate) const REPORT_PLAIN: u8 = 0x51;
pub(crate) const REPORT_ADDRESSED: u8 = 0x50;

/// The bridge's function that carries a request, and the event that brings the answer.
const BRIDGE_MESSAGE: u8 = 1;
/// In the place of a feature's index: an error.
const ERROR_INDEX: u8 = 0xFF;

/// The dongle answers at once; the headset, by radio.
const DONGLE_TIMEOUT: Duration = Duration::from_millis(300);
const HEADSET_TIMEOUT: Duration = Duration::from_secs(2);
/// Per address tried.
const ADDRESS_TIMEOUT: Duration = Duration::from_millis(5);

pub(crate) mod feature {
    pub const ROOT: u16 = 0x0000;
    pub const FEATURE_SET: u16 = 0x0001;
    pub const BRIDGE: u16 = 0x0003;
    pub const DEVICE_INFORMATION: u16 = 0x0100;
    pub const DEVICE_NAME: u16 = 0x0101;
    pub const BATTERY: u16 = 0x0104;
    pub const AUTO_OFF: u16 = 0x0108;
    pub const EQUALIZER: u16 = 0x020D;
    pub const MICROPHONE_SNR: u16 = 0x0602;
    pub const SIDETONE: u16 = 0x0604;
    pub const MIX: u16 = 0x0609;
    pub const NOISE_REDUCTION: u16 = 0x060E;
    pub const MICROPHONE_GAIN: u16 = 0x0611;
    pub const BATTERY_SAVER: u16 = 0x0618;
    pub const LIGHTING: u16 = 0x0621;
    pub const DO_NOT_DISTURB: u16 = 0x0631;
}

/// Every call Rigsapp may make, by feature and functions. The bridge is not one: only
/// [`Centurion::call`] uses it, for a call that is here. Firmware, pairing and what is not
/// understood (the voice effects, the equalizer 0x0636 and its raw filter coefficients) are not
/// in it: such a call is refused before anything is sent.
pub(crate) const ALLOWED: &[(u16, &[u8])] = &[
    (feature::ROOT, &[0, 1]),
    (feature::FEATURE_SET, &[0, 1]),
    // Read only: its model, its serial number.
    (feature::DEVICE_INFORMATION, &[0, 2]),
    (feature::DEVICE_NAME, &[0, 1]),
    (feature::BATTERY, &[0]),
    (feature::AUTO_OFF, &[0, 1]),
    // What it can do, a preset's bands (read, write), the preset in use.
    (feature::EQUALIZER, &[0, 1, 2, 3]),
    (feature::MICROPHONE_SNR, &[0, 1]),
    (feature::SIDETONE, &[0, 1, 2]),
    (feature::MIX, &[0, 1]),
    (feature::NOISE_REDUCTION, &[0, 1, 2, 3]),
    (feature::MICROPHONE_GAIN, &[0, 1, 2]),
    (feature::BATTERY_SAVER, &[0, 1]),
    // What its light can do, what it shows (read, write).
    (feature::LIGHTING, &[1, 2, 3]),
    (feature::DO_NOT_DISTURB, &[0, 1]),
];

fn is_allowed(feature: u16, function: u8) -> bool {
    ALLOWED
        .iter()
        .any(|&(id, functions)| id == feature && functions.contains(&function))
}

/// One feature of the dongle or of the headset; its index is its place in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Feature {
    id: u16,
    version: u8,
}

/// A headset, by its dongle or by its cable.
pub struct Centurion<T: Transport> {
    transport: T,
    /// `None` for the variant without an address.
    address: Option<u8>,
    software_id: u8,
    /// The bridge's index; `None`: the headset itself answers.
    bridge: Option<u8>,
    features: Vec<Feature>,
}

impl<T: Transport> Centurion<T> {
    /// Finds which variant answers, then lists the headset's features. An error that
    /// [`is_silence`] tells: its dongle is there, not the headset.
    pub fn connect(transport: T) -> Result<Self, Error> {
        let mut headset = Self {
            transport,
            address: None,
            software_id: default_software_id(),
            bridge: None,
            features: Vec::new(),
        };
        headset.find_variant()?;
        let own = headset.list_features()?;
        headset.bridge = index_of(&own, feature::BRIDGE);
        headset.features = if headset.bridge.is_some() {
            headset.list_features()?
        } else {
            own
        };
        Ok(headset)
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Is there a dongle between it and the PC?
    pub fn is_wireless(&self) -> bool {
        self.bridge.is_some()
    }

    fn has(&self, feature: u16) -> bool {
        index_of(&self.features, feature).is_some()
    }

    fn version(&self, feature: u16) -> u8 {
        self.features
            .iter()
            .find(|known| known.id == feature)
            .map_or(0, |known| known.version)
    }

    /// The headset's own name.
    pub fn name(&mut self) -> Result<Option<String>, Error> {
        if !self.has(feature::DEVICE_NAME) {
            return Ok(None);
        }
        let reply = self.call(feature::DEVICE_NAME, 0, &[])?;
        let Some((&len, inline)) = reply.split_first() else {
            return Ok(None);
        };
        let len = usize::from(len);
        // Whole in the first answer, or asked piece by piece.
        let mut name = if inline.first().is_some_and(|&byte| byte != 0) {
            inline.to_vec()
        } else {
            Vec::new()
        };
        while name.len() < len {
            let offset = u8::try_from(name.len()).map_err(|_| Error::Malformed("a name without an end"))?;
            let piece = self.call(feature::DEVICE_NAME, 1, &[offset])?;
            if piece.first().is_none_or(|&byte| byte == 0) {
                break;
            }
            name.extend_from_slice(&piece);
        }
        name.truncate(len);
        let name = String::from_utf8_lossy(&name);
        let name = name.trim_matches(['\0', ' ']);
        Ok((!name.is_empty()).then(|| name.to_owned()))
    }

    /// Its serial number: only to tell two headsets apart, never shown.
    pub fn serial(&mut self) -> Result<Option<String>, Error> {
        if !self.has(feature::DEVICE_INFORMATION) {
            return Ok(None);
        }
        let reply = self.call(feature::DEVICE_INFORMATION, 2, &[])?;
        let Some((&len, text)) = reply.split_first() else {
            return Ok(None);
        };
        let serial = String::from_utf8_lossy(&text[..text.len().min(len.into())]).into_owned();
        let serial = serial.trim_matches(['\0', ' ']);
        Ok((!serial.is_empty()).then(|| serial.to_owned()))
    }

    pub fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if !self.has(feature::BATTERY) {
            return Ok(None);
        }
        let reply = self.call(feature::BATTERY, 0, &[])?;
        let &[percent, second, state, ..] = reply.as_slice() else {
            return Err(Error::Malformed("a battery without its level"));
        };
        Ok(Some(BatteryStatus {
            feature: feature::BATTERY,
            level: if percent <= 100 {
                BatteryLevel::Percent(percent)
            } else {
                BatteryLevel::Unknown
            },
            charging: match state {
                0 => Charging::Discharging,
                1 | 2 => Charging::Charging,
                3 => Charging::Full,
                other => Charging::Unknown(other),
            },
            raw: [percent, second, state, 0],
        }))
    }

    /// Waits for something the headset or its dongle says by itself (switched on, its mute
    /// button…). What it means is not documented well enough to be read here: it only tells that
    /// the headset is worth reading again. `Ok(false)`: nothing within `timeout`, or only the
    /// answer to somebody's request.
    pub fn wait_for_news(transport: &mut T, timeout: Duration) -> Result<bool, Error> {
        let Some(frame) = transport.read(timeout)? else {
            return Ok(false);
        };
        Ok(unwrap(&frame).is_ok_and(|(_, message)| is_news(message)))
    }

    /// Calls a function of the headset and returns what follows the function in its answer.
    fn call(&mut self, id: u16, function: u8, params: &[u8]) -> Result<Vec<u8>, Error> {
        if !is_allowed(id, function) {
            return Err(Error::Blocked {
                feature_id: id,
                function,
            });
        }
        let index = index_of(&self.features, id).ok_or(Error::FeatureNotSupported(id))?;
        self.ask(index, function, params)
    }

    /// Asks the headset, or whoever answers while the bridge is not known.
    fn ask(&mut self, index: u8, function: u8, params: &[u8]) -> Result<Vec<u8>, Error> {
        let function_and_id = function << 4 | self.software_id;
        let mut request = vec![index, function_and_id];
        request.extend_from_slice(params);
        let Some(bridge) = self.bridge else {
            return self.exchange(&request, DONGLE_TIMEOUT, |message| {
                answer(message, index, function_and_id)
            });
        };
        let [high, low] = u16::try_from(request.len() + 1)
            .map_err(|_| Error::NoUsableReport {
                params_len: params.len(),
            })?
            .to_be_bytes();
        let mut carried = vec![bridge, BRIDGE_MESSAGE << 4 | self.software_id, high & 0x0F, low, 0];
        carried.extend_from_slice(&request);
        self.exchange(&carried, HEADSET_TIMEOUT, |message| match message {
            // The bridge refuses to carry it.
            [ERROR_INDEX, feature, function, code, ..] if *feature == bridge && *function >> 4 == BRIDGE_MESSAGE => {
                Some(Err(refused(index, function_and_id, *code)))
            }
            // 0 in the byte before the feature: an answer. Anything else: said unasked.
            [feature, event, _, _, 0, rest @ ..] if *feature == bridge && *event == BRIDGE_MESSAGE << 4 => {
                answer(rest, index, function_and_id)
            }
            _ => None,
        })
    }

    /// Sends `message` and waits for what `is_answer` recognises; anything else (another
    /// program's, an event) is left aside.
    fn exchange(
        &mut self,
        message: &[u8],
        timeout: Duration,
        is_answer: impl Fn(&[u8]) -> Option<Result<Vec<u8>, Error>>,
    ) -> Result<Vec<u8>, Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.transport.write(&wrap(self.address, message)?)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(frame) = self.transport.read(left)? else {
                return Err(Error::Timeout {
                    feature_index: message[0],
                    function: message[1] >> 4,
                });
            };
            let found = match unwrap(&frame) {
                Ok((address, message)) if address == self.address => is_answer(message),
                Ok(_) => None,
                // Perhaps ours: cut short, it must not be taken for the whole.
                Err(error) => return Err(error),
            };
            if let Some(result) = found {
                return result;
            }
        }
    }

    /// The variant without an address, or the address the other one answers to.
    fn find_variant(&mut self) -> Result<(), Error> {
        let ping = [0, 1 << 4 | self.software_id, 0, 0, 0];
        let is_pong = |message: &[u8]| answer(message, 0, ping[1]);
        let mut silent = Error::Timeout {
            feature_index: 0,
            function: 1,
        };
        if self.transport.can_write(REPORT_PLAIN) {
            match self.exchange(&ping, DONGLE_TIMEOUT, is_pong) {
                Ok(_) => return Ok(()),
                // Windows refuses a report the collection does not have: the other variant's.
                Err(error) => silent = error,
            }
        }
        if !self.transport.can_write(REPORT_ADDRESSED) {
            return Err(silent);
        }
        // Not known beforehand, and a wrong one is not answered: a second and a half at worst.
        for address in 0..=u8::MAX {
            self.transport.write(&wrap(Some(address), &ping)?)?;
            while let Some(frame) = self.transport.read(ADDRESS_TIMEOUT)? {
                if let Ok((Some(found), message)) = unwrap(&frame)
                    && is_pong(message).is_some()
                {
                    self.address = Some(found);
                    return Ok(());
                }
            }
        }
        Err(silent)
    }

    /// The features of the headset, or of whoever answers while the bridge is not known.
    fn list_features(&mut self) -> Result<Vec<Feature>, Error> {
        let [high, low] = feature::FEATURE_SET.to_be_bytes();
        let list = self.ask(0, 0, &[high, low])?.first().copied().unwrap_or(0);
        if list == 0 {
            return Err(Error::FeatureNotSupported(feature::FEATURE_SET));
        }
        let count = self.ask(list, 0, &[])?.first().copied().unwrap_or(0);
        let mut features = Vec::new();
        for index in 0..count {
            // How many are left, the feature, its type, its version.
            match self.ask(list, 1, &[index])?.as_slice() {
                &[_, high, low, _, version, ..] => features.push(Feature {
                    id: u16::from_be_bytes([high, low]),
                    version,
                }),
                _ => return Err(Error::Malformed("a feature without its number")),
            }
        }
        Ok(features)
    }
}

/// The headset did not answer (switched off, out of range), as opposed to a refusal.
pub fn is_silence(error: &Error) -> bool {
    matches!(error, Error::Timeout { .. } | Error::Hidpp20 { .. })
}

fn index_of(features: &[Feature], id: u16) -> Option<u8> {
    let index = features.iter().position(|feature| feature.id == id)?;
    u8::try_from(index).ok()
}

/// `message` as the answer to this call; `None`: something else.
fn answer(message: &[u8], index: u8, function_and_id: u8) -> Option<Result<Vec<u8>, Error>> {
    match message {
        [ERROR_INDEX, feature, function, code, ..] if (*feature, *function) == (index, function_and_id) => {
            Some(Err(refused(index, function_and_id, *code)))
        }
        [feature, function, data @ ..] if (*feature, *function) == (index, function_and_id) => Some(Ok(data.to_vec())),
        _ => None,
    }
}

fn refused(index: u8, function_and_id: u8, code: u8) -> Error {
    Error::Hidpp20 {
        feature_index: index,
        function: function_and_id >> 4,
        code: Hidpp20ErrorCode::from(code),
    }
}

/// An event carries no software ID; the answer to a request for the headset is an event of the
/// bridge, but holds the ID of whoever asked.
fn is_news(message: &[u8]) -> bool {
    match message {
        [ERROR_INDEX, ..] => false,
        [_, 0x10, _, _, 0, _, function, ..] => function & 0x0F == 0,
        [_, function, ..] => function & 0x0F == 0,
        _ => false,
    }
}

/// A message as a frame of the variant with an address, or without.
pub(crate) fn wrap(address: Option<u8>, message: &[u8]) -> Result<Vec<u8>, Error> {
    let too_long = Error::NoUsableReport {
        params_len: message.len(),
    };
    let Ok(len) = u8::try_from(message.len() + 1) else {
        return Err(too_long);
    };
    let mut frame = match address {
        Some(address) => vec![REPORT_ADDRESSED, address, len, 0],
        None => vec![REPORT_PLAIN, len, 0],
    };
    frame.extend_from_slice(message);
    // A message may be cut over several frames: nothing Rigsapp sends needs it.
    if frame.len() > FRAME_LEN {
        return Err(too_long);
    }
    frame.resize(FRAME_LEN, 0);
    Ok(frame)
}

/// The address and the message of a frame.
pub(crate) fn unwrap(frame: &[u8]) -> Result<(Option<u8>, &[u8]), Error> {
    let (address, len, flags, start) = match frame {
        [REPORT_PLAIN, len, flags, ..] => (None, *len, *flags, 3),
        [REPORT_ADDRESSED, address, len, flags, ..] => (Some(*address), *len, *flags, 4),
        _ => return Err(Error::Malformed("not a frame of a headset")),
    };
    if flags != 0 {
        return Err(Error::Malformed("an answer cut over several frames"));
    }
    let end = start + usize::from(len).saturating_sub(1);
    let message = frame.get(start..end).ok_or(Error::Malformed("a frame cut short"))?;
    Ok((address, message))
}

#[cfg(test)]
mod tests;
