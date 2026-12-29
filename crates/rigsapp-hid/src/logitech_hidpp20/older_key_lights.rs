//! The colour of each key of the older G keyboards (0x8080): G410, G512, G513, G810, G910, G Pro.
//!
//! A key is named by a family (ordinary keys, media keys, G keys, logo, indicators) and a number in
//! it; the ordinary keys have the number of their HID usage. The colours travel fourteen at a time in
//! HID++'s third kind of report, of 64 bytes, which Windows puts on a collection of its own, and show
//! once they are told to. The effects of these keyboards are those of 0x8070.
//!
//! Nothing here reaches the keyboard's memory. Written from OpenRGB's documentation only, and never
//! tried on a real keyboard.

use std::time::Instant;

use super::error::Error;
use super::report::{Message, REPORT_ID_LONG, REPORT_ID_VERY_LONG, Reply, ReportKind};
use super::{Hidpp20Device, feature};
use crate::color::Rgb;
use crate::transport::Transport;

pub(crate) const GET_FAMILIES: u8 = 0x0;
pub(crate) const COUNT_KEYS: u8 = 0x1;
pub(crate) const GET_COLOURS: u8 = 0x2;
pub(crate) const SET_COLOURS: u8 = 0x3;
pub(crate) const SHOW_COLOURS: u8 = 0x5;

const VERY_LONG_LEN: usize = 64;
const HEADER_LEN: usize = 4;
/// What comes before the colours, in a request as in an answer.
const FAMILY_AND_COUNT_LEN: usize = 4;
const KEYS_A_REPORT: u16 = 14;

const ORDINARY: u16 = 0x01;
const MEDIA: u16 = 0x02;
const GAME: u16 = 0x04;
const LOGO: u16 = 0x10;
const INDICATORS: u16 = 0x40;
const FAMILIES: [u16; 5] = [ORDINARY, MEDIA, GAME, LOGO, INDICATORS];

/// `(family, number in it, the number the newer keyboards give the same light)`. The firmware names
/// more lights than a keyboard has: those nobody has seen are left out.
const NAMED: [(u16, u8, u8); 21] = [
    (MEDIA, 0xE2, 156),
    (MEDIA, 0xCD, 155),
    (MEDIA, 0xB7, 159),
    (MEDIA, 0xB6, 158),
    (MEDIA, 0xB5, 157),
    (GAME, 1, 180),
    (GAME, 2, 181),
    (GAME, 3, 182),
    (GAME, 4, 183),
    (GAME, 5, 184),
    (GAME, 6, 185),
    (GAME, 7, 188),
    (GAME, 8, 189),
    (GAME, 9, 212),
    (LOGO, 1, 210),
    (LOGO, 2, 209),
    (INDICATORS, 1, 153),
    (INDICATORS, 2, 162),
    (INDICATORS, 3, 213),
    (INDICATORS, 4, 214),
    (INDICATORS, 5, 215),
];

/// The number the newer keyboards give a light.
fn newer_number(family: u16, number: u8) -> Option<u8> {
    match (family, number) {
        (ORDINARY, 0x04..=0x65) => Some(number - 3),
        (ORDINARY, 0xE0..=0xE7) => Some(number - 0x78),
        _ => NAMED
            .iter()
            .find(|named| (named.0, named.1) == (family, number))
            .map(|named| named.2),
    }
}

fn older_number(key: u8) -> Option<(u16, u8)> {
    match key {
        1..=98 => Some((ORDINARY, key + 3)),
        104..=111 => Some((ORDINARY, key + 0x78)),
        _ => NAMED
            .iter()
            .find(|named| named.2 == key)
            .map(|named| (named.0, named.1)),
    }
}

impl<T: Transport> Hidpp20Device<T> {
    /// Whether each key has a colour that Rigsapp can set, the older way.
    pub(super) fn has_older_key_lights(&mut self) -> Result<bool, Error> {
        Ok(self.transport.can_write(REPORT_ID_VERY_LONG)
            && self.feature_index(feature::OLDER_PER_KEY_LIGHTING)?.is_some())
    }

    /// The lights that have a colour each, by the numbers of the newer keyboards.
    pub(super) fn older_keys(&mut self) -> Result<Vec<u8>, Error> {
        let families = self.call(feature::OLDER_PER_KEY_LIGHTING, GET_FAMILIES, &[])?.u16_at(0);
        let mut keys = Vec::new();
        for family in FAMILIES.into_iter().filter(|family| families & family != 0) {
            let count = self
                .call(feature::OLDER_PER_KEY_LIGHTING, COUNT_KEYS, &family.to_be_bytes())?
                .u16_at(0);
            for page in 0..count.min(256).div_ceil(KEYS_A_REPORT) {
                let [high, low] = family.to_be_bytes();
                let [first_high, first_low] = (page * KEYS_A_REPORT).to_be_bytes();
                let answer = self.ask_much(GET_COLOURS, &[high, low, first_high, first_low, 0])?;
                let entries = answer.get(FAMILY_AND_COUNT_LEN..).unwrap_or_default().chunks_exact(4);
                keys.extend(entries.filter_map(|entry| newer_number(family, entry[0])));
            }
        }
        keys.sort_unstable();
        keys.dedup();
        Ok(keys)
    }

    /// Shows these colours, until something else is shown or the keyboard is unplugged.
    pub(super) fn paint_older_keys(&mut self, colours: &[(u8, Rgb)]) -> Result<(), Error> {
        for family in FAMILIES {
            let entries: Vec<[u8; 4]> = colours
                .iter()
                .filter_map(|&(key, colour)| {
                    let (_, number) = older_number(key).filter(|(own, _)| *own == family)?;
                    let [red, green, blue] = colour.to_bytes();
                    Some([number, red, green, blue])
                })
                .collect();
            for entries in entries.chunks(usize::from(KEYS_A_REPORT)) {
                let mut request = family.to_be_bytes().to_vec();
                request.extend([0, u8::try_from(entries.len()).unwrap_or(0)]);
                request.extend(entries.as_flattened());
                match self.ask_much(SET_COLOURS, &request) {
                    // A G410 names indicators that it then refuses: its keys still get theirs.
                    Err(Error::Hidpp20 { .. }) if family != ORDINARY => {}
                    other => {
                        other?;
                    }
                }
            }
        }
        self.call(feature::OLDER_PER_KEY_LIGHTING, SHOW_COLOURS, &[])?;
        Ok(())
    }

    /// Calls a function whose request or answer may be one of the 64-byte reports; returns the
    /// parameters of the answer, whatever its kind.
    fn ask_much(&mut self, function: u8, params: &[u8]) -> Result<Vec<u8>, Error> {
        let feature_id = feature::OLDER_PER_KEY_LIGHTING;
        if super::access_of(feature_id, function).is_none() {
            return Err(Error::Blocked { feature_id, function });
        }
        let feature_index = self
            .feature_index(feature_id)?
            .ok_or(Error::FeatureNotSupported(feature_id))?;
        // What every answer echoes, the errors included.
        let header = Message::request(
            ReportKind::Long,
            self.device_index,
            feature_index,
            function,
            self.software_id,
            &[],
        )
        .to_bytes();
        let (id, len) = if function == SET_COLOURS {
            (REPORT_ID_VERY_LONG, VERY_LONG_LEN)
        } else {
            (REPORT_ID_LONG, ReportKind::Long.report_len())
        };
        let mut report = vec![id];
        report.extend(&header[1..HEADER_LEN]);
        report.extend(params);
        debug_assert!(report.len() <= len, "too many parameters");
        report.resize(len, 0);
        self.drain_stale_reports()?;
        self.transport.write(&report)?;

        let request = Message::decode(&header).ok_or(Error::Malformed("the request is no HID++ report"))?;
        let deadline = Instant::now() + self.timeout;
        let late = Error::Timeout {
            feature_index,
            function,
        };
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(late);
            }
            let Some(raw) = self.transport.read(remaining)? else {
                return Err(late);
            };
            if raw.first() == Some(&REPORT_ID_VERY_LONG) && raw.get(1..HEADER_LEN) == header.get(1..HEADER_LEN) {
                return Ok(raw[HEADER_LEN..].to_vec());
            }
            let Some(message) = Message::decode(&raw) else { continue };
            match request.classify(&message) {
                Reply::Response => return Ok(message.payload().to_vec()),
                Reply::Hidpp20Error(code) => {
                    return Err(Error::Hidpp20 {
                        feature_index,
                        function,
                        code,
                    });
                }
                Reply::Hidpp10Error(code) => {
                    return Err(Error::Hidpp10 {
                        feature_index,
                        function,
                        code,
                    });
                }
                Reply::Unrelated => self.keep_if_notification(message),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_light_has_one_number_on_each_side() {
        for key in 0..=u8::MAX {
            if let Some((family, number)) = older_number(key) {
                assert_eq!(newer_number(family, number), Some(key));
            }
        }
        for named in NAMED {
            assert_eq!(older_number(named.2), Some((named.0, named.1)));
        }
        // A number of one family means nothing in another.
        assert_eq!(newer_number(GAME, 0x04), Some(183));
        assert_eq!(newer_number(ORDINARY, 0x04), Some(1));
        assert_eq!(newer_number(0x08, 1), None);
    }
}
