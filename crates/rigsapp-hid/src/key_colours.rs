//! A colour for every LED of a keyboard, shared by the keyboard families: one buffer of 144
//! bytes per channel (red, green, blue), as the Corsair NXP protocol carries it, indexed by
//! LED index.
//!
//! What an index is depends on the family (a position in the LED matrix for Corsair, a key's
//! HID usage renumbered for SteelSeries); the device file (`devices/*.toml`) says which key
//! sits at which index.

use crate::color::Rgb;

/// LED indices (0..143): Corsair's, the most any family needs. The K95's extra light bar goes
/// beyond, not handled.
pub const LED_COUNT: usize = 144;

/// A colour channel, as numbered in packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Red,
    Green,
    Blue,
}

impl Channel {
    pub const ALL: [Self; 3] = [Self::Red, Self::Green, Self::Blue];

    /// Number of the channel in packets.
    pub(crate) const fn number(self) -> u8 {
        match self {
            Self::Red => 1,
            Self::Green => 2,
            Self::Blue => 3,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Red => 0,
            Self::Green => 1,
            Self::Blue => 2,
        }
    }
}

/// A colour per LED index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyColours {
    channels: [[u8; LED_COUNT]; 3],
}

impl Default for KeyColours {
    /// All LEDs off.
    fn default() -> Self {
        Self::uniform(Rgb::BLACK)
    }
}

impl KeyColours {
    /// Every LED in the same colour.
    pub fn uniform(colour: Rgb) -> Self {
        Self {
            channels: [
                [colour.red; LED_COUNT],
                [colour.green; LED_COUNT],
                [colour.blue; LED_COUNT],
            ],
        }
    }

    /// From the three channel buffers, red first.
    pub fn from_channels(channels: [[u8; LED_COUNT]; 3]) -> Self {
        Self { channels }
    }

    pub fn channel(&self, channel: Channel) -> &[u8; LED_COUNT] {
        &self.channels[channel.index()]
    }

    /// Colour of an LED; `None` beyond the protocol's indices.
    pub fn get(&self, led: u8) -> Option<Rgb> {
        let led = usize::from(led);
        (led < LED_COUNT).then(|| Rgb::new(self.channels[0][led], self.channels[1][led], self.channels[2][led]))
    }

    /// Sets the colour of an LED; `false` (nothing changed) beyond the protocol's indices.
    pub fn set(&mut self, led: u8, colour: Rgb) -> bool {
        let led = usize::from(led);
        if led >= LED_COUNT {
            return false;
        }
        for (channel, value) in self.channels.iter_mut().zip(colour.to_bytes()) {
            channel[led] = value;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_a_colour_per_led() {
        let mut colours = KeyColours::default();
        assert_eq!(colours.get(0x0E), Some(Rgb::BLACK));
        assert!(colours.set(0x0E, Rgb::new(0xFF, 0x80, 0x01)));
        assert_eq!(colours.get(0x0E), Some(Rgb::new(0xFF, 0x80, 0x01)));
        assert_eq!(colours.channel(Channel::Green)[0x0E], 0x80);
        assert_eq!(colours.channel(Channel::Blue)[0x0F], 0x00);
        assert!(!colours.set(144, Rgb::BLACK));
        assert_eq!(colours.get(144), None);
        let uniform = KeyColours::uniform(Rgb::new(1, 2, 3));
        assert!(uniform.channel(Channel::Blue).iter().all(|&value| value == 3));
        assert_eq!(Channel::ALL.map(Channel::number), [1, 2, 3]);
    }
}
