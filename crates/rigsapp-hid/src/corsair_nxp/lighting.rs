use std::time::Duration;

use super::stored::CHUNKS;
use super::{Access, CorsairNxpDevice, Error, FRAME_PACKET_GAP, MODE_SETTLE, PACKET_LEN, command, field, pad};
use crate::key_colours::{Channel, KeyColours, LED_COUNT};
use crate::transport::Transport;

/// Brightness of software lighting goes from 0 (off) to this (full).
pub const MAX_BRIGHTNESS: u8 = 3;

impl<T: Transport> CorsairNxpDevice<T> {
    /// Gives the lighting to Rigsapp, at `brightness` (0 to [`MAX_BRIGHTNESS`]). The colours
    /// last shown stay; right after a replug, nothing is shown until [`Self::show_colours`].
    pub fn set_software_lighting(&mut self, brightness: u8) -> Result<(), Error> {
        if brightness > MAX_BRIGHTNESS {
            return Err(Error::Refused(format!(
                "brightness {brightness} is out of range (0 to {MAX_BRIGHTNESS})"
            )));
        }
        self.drivable_identity()?;
        let packet = pad(&[command::WRITE, field::LIGHTING, 0x02, 0x00, brightness]);
        self.send(&packet, Access::Volatile)?;
        self.pause(MODE_SETTLE);
        Ok(())
    }

    /// Shows `colours` (needs software lighting). Nothing is stored.
    pub fn show_colours(&mut self, colours: &KeyColours) -> Result<(), Error> {
        self.drivable_identity()?;
        for channel in Channel::ALL {
            self.stream_channel(colours.channel(channel), FRAME_PACKET_GAP)?;
            let more = if channel == Channel::Blue { 0x02 } else { 0x01 };
            let commit = pad(&[command::WRITE, field::FRAME_COMMIT, channel.number(), 0x03, more]);
            self.send(&commit, Access::Volatile)?;
            self.pause(FRAME_PACKET_GAP);
        }
        Ok(())
    }

    /// Streams one channel in three chunks, `gap` apart. The caller sends the commit right
    /// after: a stream on its own only fills the keyboard's upload buffer, and the next commit
    /// decides what it becomes (shown, or stored in flash).
    pub(super) fn stream_channel(&mut self, values: &[u8; LED_COUNT], gap: Duration) -> Result<(), Error> {
        for (counter, first, count) in CHUNKS {
            let mut packet = [0u8; PACKET_LEN];
            // Every chunk is at most 60 LEDs: the conversion cannot fail.
            packet[..4].copy_from_slice(&[command::STREAM, counter, u8::try_from(count).unwrap_or(60), 0x00]);
            packet[4..4 + count].copy_from_slice(&values[first..first + count]);
            self.send(&packet, Access::Stream)?;
            self.pause(gap);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::color::Rgb;
    use crate::fake::FakeTransport;

    /// Scripts the 3 stream chunks of one channel, without their commit.
    pub(crate) fn expect_stream(transport: &mut FakeTransport, values: &[u8; LED_COUNT]) {
        for (counter, first, count) in CHUNKS {
            let mut bytes = vec![0x7F, counter, u8::try_from(count).unwrap(), 0x00];
            bytes.extend_from_slice(&values[first..first + count]);
            transport.expect(request(&bytes), vec![]);
        }
    }

    #[test]
    fn shows_a_frame_channel_by_channel() {
        let mut colours = KeyColours::uniform(Rgb::new(0x10, 0x20, 0x30));
        colours.set(0x0E, Rgb::new(0xFF, 0x00, 0x80));
        colours.set(143, Rgb::new(1, 2, 3));
        let mut transport = keyboard();
        expect_identity(&mut transport);
        transport.expect(request(&[0x07, 0x05, 0x02, 0x00, 0x03]), vec![]);
        for (channel, more) in Channel::ALL.into_iter().zip([0x01, 0x01, 0x02]) {
            expect_stream(&mut transport, colours.channel(channel));
            transport.expect(request(&[0x07, 0x28, channel.number(), 0x03, more]), vec![]);
        }
        let mut device = device(transport);
        device.set_software_lighting(MAX_BRIGHTNESS).unwrap();
        device.show_colours(&colours).unwrap();
        device.transport.assert_script_done();
        // Spot checks on the raw packets: LED 0x0E of the red stream, LED 143 of the blue one.
        let written = &device.transport.written;
        assert_eq!(written[2][1 + 4 + 0x0E], 0xFF);
        assert_eq!(written[2 + 3 * 4 - 2][1 + 4 + 23], 3);
    }

    #[test]
    fn sets_the_brightness() {
        let mut transport = keyboard();
        expect_identity(&mut transport);
        transport
            .expect(request(&[0x07, 0x05, 0x02, 0x00, 0x00]), vec![])
            .expect(request(&[0x07, 0x05, 0x02, 0x00, 0x02]), vec![]);
        let mut device = device(transport);
        device.set_software_lighting(0).unwrap();
        device.set_software_lighting(2).unwrap();
        let error = device.set_software_lighting(4).unwrap_err();
        assert!(matches!(error, Error::Refused(_)), "{error}");
        device.transport.assert_script_done();
    }

    #[test]
    fn sends_nothing_to_a_keyboard_it_cannot_drive() {
        let mut identity = K70_IDENTITY.to_vec();
        identity[8..10].copy_from_slice(&[0x00, 0x01]);
        let mut transport = keyboard();
        transport.expect(request(&[0x0E, 0x01]), vec![reply(&identity)]);
        let mut device = device(transport);
        assert!(matches!(
            device.show_colours(&KeyColours::default()),
            Err(Error::Refused(_))
        ));
        assert!(matches!(
            device.set_software_lighting(MAX_BRIGHTNESS),
            Err(Error::Refused(_))
        ));
        assert_eq!(device.transport.written.len(), 1);
    }
}
