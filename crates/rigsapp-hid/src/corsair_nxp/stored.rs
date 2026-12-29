//! What the keyboard keeps in its own memory (the "hardware profile"): one profile holding one
//! mode, with an ID and a name each, and a static colour per key, shown when no program
//! drives the lighting. No animations, key bindings or macros on this generation.
//!
//! Reading (fields 0x15, 0x16, 0x14, then bulk reads 0xFF):
//!
//! ```text
//! 0E 15 01 ii               → reply 0E 15 01 ii + ID (16-byte GUID + 4-byte stamp)
//! 0E 16 01 ii               → reply 0E 16 01 ii + name (16 UTF-16LE units, NUL-terminated)
//!                             ii = 0 profile, 1 mode
//! 0E 14 03 01 01 01 cc      → reply 0E 14 03 01: channel cc (1 red, 2 green, 3 blue) ready
//! FF 01 3C 00               → reply + LEDs 0-59 of that channel, from byte 4
//! FF 02 3C 00               → LEDs 60-119
//! FF 03 18 00               → LEDs 120-143
//! ```
//!
//! Bulk-read replies start with `0E FF nn ll` on recent firmware (2.04 and later on the K70
//! LUX), and echo `FF nn ll 00` on older ones: both are accepted.

use super::backup::StoredBackup;
use super::{Access, CorsairNxpDevice, Error, Packet, STORED_PACKET_GAP, STORED_SETTLE, command, field, pad};
use crate::key_colours::{Channel, KeyColours, LED_COUNT};
use crate::transport::Transport;

/// Bytes of a stored ID: a 16-byte GUID and a 4-byte "modified" stamp.
pub const ID_LEN: usize = 20;
/// Bytes of a stored name: 16 UTF-16LE code units.
pub const NAME_LEN: usize = 32;

/// Stored profile (index 0) and mode (index 1).
const PROFILE: u8 = 0;
const MODE: u8 = 1;

/// Bulk-read and stream chunks of one channel: (packet counter, first LED, LED count).
pub(super) const CHUNKS: [(u8, usize, usize); 3] = [(1, 0, 60), (2, 60, 60), (3, 120, 24)];

/// Everything the keyboard stores about its lighting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredLighting {
    pub profile_id: [u8; ID_LEN],
    pub mode_id: [u8; ID_LEN],
    pub profile_name: [u8; NAME_LEN],
    pub mode_name: [u8; NAME_LEN],
    pub colours: KeyColours,
}

impl StoredLighting {
    pub fn profile_name_text(&self) -> String {
        decode_name(&self.profile_name)
    }

    pub fn mode_name_text(&self) -> String {
        decode_name(&self.mode_name)
    }
}

/// A stored name: UTF-16LE, up to the first NUL.
pub fn decode_name(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

impl<T: Transport> CorsairNxpDevice<T> {
    /// Reads the IDs, names and colours stored in the keyboard. Only reads.
    pub fn read_stored_lighting(&mut self) -> Result<StoredLighting, Error> {
        self.drivable_identity()?;
        self.pause(STORED_SETTLE);
        let profile_id = self.read_stored_field(field::STORED_ID, PROFILE)?;
        let mode_id = self.read_stored_field(field::STORED_ID, MODE)?;
        let profile_name = self.read_stored_field(field::STORED_NAME, PROFILE)?;
        let mode_name = self.read_stored_field(field::STORED_NAME, MODE)?;
        let mut channels = [[0u8; LED_COUNT]; 3];
        for (buffer, channel) in channels.iter_mut().zip(Channel::ALL) {
            *buffer = self.read_stored_channel(channel)?;
        }
        self.pause(STORED_SETTLE);
        Ok(StoredLighting {
            profile_id,
            mode_id,
            profile_name,
            mode_name,
            colours: KeyColours::from_channels(channels),
        })
    }

    /// The first `N` data bytes of a stored ID or name.
    ///
    /// `const N: usize` is a const generic, like C++'s `template <size_t N>`: the caller's
    /// expected array type decides how many bytes are copied.
    fn read_stored_field<const N: usize>(&mut self, field: u8, index: u8) -> Result<[u8; N], Error> {
        let request = [command::READ, field, 0x01, index];
        let reply = self.query(&request, |reply| reply[..4] == request)?;
        self.pause(STORED_PACKET_GAP);
        Ok(data(&reply))
    }

    fn read_stored_channel(&mut self, channel: Channel) -> Result<[u8; LED_COUNT], Error> {
        let start = [
            command::READ,
            field::STORED_COLOURS,
            0x03,
            0x01,
            0x01,
            0x01,
            channel.number(),
        ];
        self.query(&start, |reply| reply[..4] == start[..4])?;
        self.pause(STORED_PACKET_GAP);
        let mut buffer = [0u8; LED_COUNT];
        for (counter, first, count) in CHUNKS {
            // Every chunk is at most 60 LEDs: the conversion cannot fail.
            let length = u8::try_from(count).unwrap_or(60);
            let request = [command::BULK_READ, counter, length, 0x00];
            let reply = self.query(&request, |reply| {
                reply[..4] == [command::READ, command::BULK_READ, counter, length] || reply[..4] == request
            })?;
            buffer[first..first + count].copy_from_slice(&reply[4..4 + count]);
            self.pause(STORED_PACKET_GAP);
        }
        Ok(buffer)
    }
}

/// What a write of the stored colours did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    /// The keyboard already stored these colours: nothing was written (sparing the flash).
    Unchanged,
    /// Written, then read back identical.
    Written,
}

impl<T: Transport> CorsairNxpDevice<T> {
    /// Stores `colours` in the keyboard's memory (flash), where they stay without software.
    /// The only function that sends [`Access::Flash`] packets:
    ///
    /// ```text
    /// per channel: 7F 01 3C 00 + LEDs 0-59, 7F 02 …, 7F 03 18 00 …, then 07 14 03 01 01 01 cc
    /// ```
    ///
    /// Safety checks, in order: a keyboard Rigsapp can drive; `backup` comes from the same
    /// model (proof that what the keyboard stored was saved first); nothing is written when
    /// the keyboard already stores these colours; afterwards everything is read back and
    /// compared. Names and IDs are never written. An interruption between two channels can
    /// leave mixed colours: restoring the backup repairs it.
    pub fn write_stored_colours(&mut self, colours: &KeyColours, backup: &StoredBackup) -> Result<SaveOutcome, Error> {
        let identity = self.drivable_identity()?;
        let source = &backup.identity;
        if !identity.is_device(source.vendor_id, source.product_id) {
            return Err(Error::Refused(format!(
                "the backup comes from another device ({:04X}:{:04X})",
                source.vendor_id, source.product_id
            )));
        }
        let before = self.read_stored_lighting()?;
        if before.colours == *colours {
            return Ok(SaveOutcome::Unchanged);
        }
        for channel in Channel::ALL {
            self.stream_channel(colours.channel(channel), STORED_PACKET_GAP)?;
            let commit = pad(&[
                command::WRITE,
                field::STORED_COLOURS,
                0x03,
                0x01,
                0x01,
                0x01,
                channel.number(),
            ]);
            self.send(&commit, Access::Flash)?;
            self.pause(STORED_PACKET_GAP);
        }
        let after = self.read_stored_lighting()?;
        let expected = StoredLighting {
            colours: colours.clone(),
            ..before
        };
        if after == expected {
            Ok(SaveOutcome::Written)
        } else {
            Err(Error::WriteMismatch)
        }
    }
}

/// The `N` bytes that follow a reply's 4-byte header.
fn data<const N: usize>(reply: &Packet) -> [u8; N] {
    let mut bytes = [0u8; N];
    bytes.copy_from_slice(&reply[4..4 + N]);
    bytes
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::backup::tests::backup;
    use super::super::test_support::*;
    use super::*;
    use crate::color::Rgb;
    use crate::fake::FakeTransport;

    /// "Default" in UTF-16LE.
    pub(crate) fn name(text: &str) -> [u8; NAME_LEN] {
        let mut bytes = [0u8; NAME_LEN];
        for (pair, unit) in bytes.chunks_exact_mut(2).zip(text.encode_utf16()) {
            pair.copy_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    /// Stored lighting used by the tests: every LED a different shade.
    pub(crate) fn sample() -> StoredLighting {
        let mut channels = [[0u8; LED_COUNT]; 3];
        for (number, channel) in channels.iter_mut().enumerate() {
            for (led, value) in channel.iter_mut().enumerate() {
                *value = u8::try_from((led + number * 50) % 256).unwrap();
            }
        }
        StoredLighting {
            profile_id: [0x11; ID_LEN],
            mode_id: [0x22; ID_LEN],
            profile_name: name("Profile"),
            mode_name: name("Static"),
            colours: KeyColours::from_channels(channels),
        }
    }

    fn with_header(header: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = header.to_vec();
        bytes.extend_from_slice(data);
        reply(&bytes)
    }

    /// Scripts the reads of `stored`, bulk replies in the recent (`0E FF`) or old format.
    pub(crate) fn expect_stored_reads(transport: &mut FakeTransport, stored: &StoredLighting, recent: bool) {
        for (field, index, data) in [
            (0x15, 0, &stored.profile_id[..]),
            (0x15, 1, &stored.mode_id[..]),
            (0x16, 0, &stored.profile_name[..]),
            (0x16, 1, &stored.mode_name[..]),
        ] {
            let header = [0x0E, field, 0x01, index];
            transport.expect(request(&header), vec![with_header(&header, data)]);
        }
        for channel in Channel::ALL {
            let start = [0x0E, 0x14, 0x03, 0x01, 0x01, 0x01, channel.number()];
            transport.expect(request(&start), vec![reply(&start[..4])]);
            for (counter, first, count) in CHUNKS {
                let length = u8::try_from(count).unwrap();
                let chunk = &stored.colours.channel(channel)[first..first + count];
                let header = if recent {
                    [0x0E, 0xFF, counter, length]
                } else {
                    [0xFF, counter, length, 0x00]
                };
                transport.expect(
                    request(&[0xFF, counter, length, 0x00]),
                    vec![with_header(&header, chunk)],
                );
            }
        }
    }

    #[test]
    fn reads_the_stored_lighting() {
        let stored = sample();
        for recent in [true, false] {
            let mut transport = keyboard();
            expect_identity(&mut transport);
            expect_stored_reads(&mut transport, &stored, recent);
            let mut device = device(transport);
            assert_eq!(device.read_stored_lighting().unwrap(), stored);
            device.transport.assert_script_done();
        }
        assert_eq!(stored.profile_name_text(), "Profile");
        assert_eq!(stored.mode_name_text(), "Static");
        assert_eq!(stored.colours.get(143), Some(Rgb::new(143, 193, 243)));
    }

    #[test]
    fn decodes_names() {
        assert_eq!(decode_name(&name("Défaut")), "Défaut");
        assert_eq!(decode_name(&[0; NAME_LEN]), "");
        let full = name("ABCDEFGHIJKLMNOP");
        assert_eq!(decode_name(&full), "ABCDEFGHIJKLMNOP");
    }

    #[test]
    fn reads_nothing_from_a_keyboard_it_cannot_drive() {
        let mut identity = K70_IDENTITY.to_vec();
        identity[1] = 0x00;
        let mut transport = keyboard();
        transport.expect(request(&[0x0E, 0x01]), vec![reply(&identity)]);
        let mut device = device(transport);
        assert!(matches!(device.read_stored_lighting(), Err(Error::Refused(_))));
        assert_eq!(device.transport.written.len(), 1);
    }

    /// `stored` with one key changed: what the tests write.
    fn changed(stored: &StoredLighting) -> StoredLighting {
        let mut after = stored.clone();
        after.colours.set(0x0E, Rgb::new(0xFF, 0x00, 0x00));
        after
    }

    fn expect_save(transport: &mut FakeTransport, colours: &KeyColours) {
        for channel in Channel::ALL {
            super::super::lighting::tests::expect_stream(transport, colours.channel(channel));
            transport.expect(request(&[0x07, 0x14, 0x03, 0x01, 0x01, 0x01, channel.number()]), vec![]);
        }
    }

    #[test]
    fn writes_the_stored_colours_and_reads_them_back() {
        let before = sample();
        let after = changed(&before);
        let mut transport = keyboard();
        expect_identity(&mut transport);
        expect_stored_reads(&mut transport, &before, true);
        expect_save(&mut transport, &after.colours);
        expect_stored_reads(&mut transport, &after, true);
        let mut device = device(transport);
        let outcome = device.write_stored_colours(&after.colours, &backup()).unwrap();
        assert_eq!(outcome, SaveOutcome::Written);
        device.transport.assert_script_done();
    }

    #[test]
    fn does_not_rewrite_identical_colours() {
        let stored = sample();
        let mut transport = keyboard();
        expect_identity(&mut transport);
        expect_stored_reads(&mut transport, &stored, true);
        let mut device = device(transport);
        let outcome = device.write_stored_colours(&stored.colours, &backup()).unwrap();
        assert_eq!(outcome, SaveOutcome::Unchanged);
        device.transport.assert_script_done();
        assert!(
            device
                .transport
                .written
                .iter()
                .all(|report| report[1] != 0x07 && report[1] != 0x7F)
        );
    }

    #[test]
    fn reports_colours_that_read_back_different() {
        let before = sample();
        let after = changed(&before);
        let mut transport = keyboard();
        expect_identity(&mut transport);
        expect_stored_reads(&mut transport, &before, true);
        expect_save(&mut transport, &after.colours);
        // The keyboard kept the old colours.
        expect_stored_reads(&mut transport, &before, true);
        let mut device = device(transport);
        let error = device.write_stored_colours(&after.colours, &backup()).unwrap_err();
        assert!(matches!(error, Error::WriteMismatch), "{error}");
    }

    #[test]
    fn refuses_a_backup_of_another_device() {
        let mut other = backup();
        other.identity.product_id = 0x1B36;
        let mut transport = keyboard();
        expect_identity(&mut transport);
        let mut device = device(transport);
        let error = device
            .write_stored_colours(&changed(&sample()).colours, &other)
            .unwrap_err();
        assert!(matches!(error, Error::Refused(_)), "{error}");
        assert_eq!(device.transport.written.len(), 1, "only the identity query");
    }
}
