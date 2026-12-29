//! Lighting effect of one LED zone: 11 bytes, the same in onboard profiles and in feature
//! 0x8070 (Color LED effects).
//!
//! ```text
//! 00 …                          off
//! 01 RR GG BB 00 …              fixed colour
//! 03 00 00 00 00 00 PP PP II …  colour cycle, period PPPP ms (BE), intensity II
//! 0A RR GG BB PP PP 00 II …     breathing, period PPPP ms (BE), intensity II
//! ```
//!
//! An intensity of 0 means 100 %.

use crate::color::Rgb;
use std::fmt;

pub const LED_EFFECT_LEN: usize = 11;

const EFFECT_OFF: u8 = 0x00;
const EFFECT_FIXED: u8 = 0x01;
const EFFECT_CYCLE: u8 = 0x03;
const EFFECT_BREATHING: u8 = 0x0A;

/// Brightness of an animated effect, 1 to 100 %.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Brightness(u8);

impl Brightness {
    pub const FULL: Self = Self(100);

    pub fn percent(value: u8) -> Option<Self> {
        (1..=100).contains(&value).then_some(Self(value))
    }

    pub const fn value(self) -> u8 {
        self.0
    }

    /// On the wire 100 % is written 0, as Logitech's software does.
    fn from_wire(value: u8) -> Self {
        if value == 0 { Self::FULL } else { Self(value) }
    }

    const fn to_wire(self) -> u8 {
        if self.0 == 100 { 0 } else { self.0 }
    }
}

/// Lighting effect of one zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedEffect {
    Off,
    Fixed {
        color: Rgb,
    },
    Breathing {
        color: Rgb,
        period_ms: u16,
        brightness: Brightness,
    },
    Cycle {
        period_ms: u16,
        brightness: Brightness,
    },
    /// An effect Rigsapp does not understand, kept as it is.
    Unknown([u8; LED_EFFECT_LEN]),
}

impl LedEffect {
    /// Decodes 11 bytes; anything that would not encode back to the same bytes is kept as
    /// [`LedEffect::Unknown`].
    pub fn decode(bytes: [u8; LED_EFFECT_LEN]) -> Self {
        let rgb = || Rgb::from_bytes([bytes[1], bytes[2], bytes[3]]);
        let decoded = match bytes[0] {
            EFFECT_OFF => Self::Off,
            EFFECT_FIXED => Self::Fixed { color: rgb() },
            EFFECT_BREATHING => Self::Breathing {
                color: rgb(),
                period_ms: u16::from_be_bytes([bytes[4], bytes[5]]),
                brightness: Brightness::from_wire(bytes[7]),
            },
            EFFECT_CYCLE => Self::Cycle {
                period_ms: u16::from_be_bytes([bytes[6], bytes[7]]),
                brightness: Brightness::from_wire(bytes[8]),
            },
            _ => Self::Unknown(bytes),
        };
        if decoded.encode() == bytes {
            decoded
        } else {
            Self::Unknown(bytes)
        }
    }

    pub fn encode(&self) -> [u8; LED_EFFECT_LEN] {
        let mut bytes = [0; LED_EFFECT_LEN];
        match *self {
            Self::Off => bytes[0] = EFFECT_OFF,
            Self::Fixed { color } => {
                bytes[0] = EFFECT_FIXED;
                bytes[1..4].copy_from_slice(&color.to_bytes());
            }
            Self::Breathing {
                color,
                period_ms,
                brightness,
            } => {
                bytes[0] = EFFECT_BREATHING;
                bytes[1..4].copy_from_slice(&color.to_bytes());
                bytes[4..6].copy_from_slice(&period_ms.to_be_bytes());
                bytes[7] = brightness.to_wire();
            }
            Self::Cycle { period_ms, brightness } => {
                bytes[0] = EFFECT_CYCLE;
                bytes[6..8].copy_from_slice(&period_ms.to_be_bytes());
                bytes[8] = brightness.to_wire();
            }
            Self::Unknown(raw) => bytes = raw,
        }
        bytes
    }
}

impl fmt::Display for LedEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => f.write_str("off"),
            Self::Fixed { color } => write!(f, "fixed {color}"),
            Self::Breathing {
                color,
                period_ms,
                brightness,
            } => write!(f, "breathing {color}, {period_ms} ms, {} %", brightness.value()),
            Self::Cycle { period_ms, brightness } => {
                write!(f, "colour cycle, {period_ms} ms, {} %", brightness.value())
            }
            Self::Unknown(bytes) => write!(f, "unknown effect ({bytes:02X?})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(prefix: &[u8]) -> [u8; LED_EFFECT_LEN] {
        let mut bytes = [0; LED_EFFECT_LEN];
        bytes[..prefix.len()].copy_from_slice(prefix);
        bytes
    }

    #[test]
    fn decodes_the_effects_found_on_a_g502() {
        let cases = [
            (
                bytes(&[0x03, 0, 0, 0, 0, 0, 0x1F, 0x40]),
                LedEffect::Cycle {
                    period_ms: 8000,
                    brightness: Brightness::FULL,
                },
                "colour cycle, 8000 ms, 100 %",
            ),
            (
                bytes(&[0x0A, 0x00, 0xDC, 0xFF, 0x1F, 0x40]),
                LedEffect::Breathing {
                    color: Rgb::new(0x00, 0xDC, 0xFF),
                    period_ms: 8000,
                    brightness: Brightness::FULL,
                },
                "breathing 00DCFF, 8000 ms, 100 %",
            ),
            (
                bytes(&[0x01, 0x80, 0x00, 0xFF]),
                LedEffect::Fixed {
                    color: Rgb::new(0x80, 0x00, 0xFF),
                },
                "fixed 8000FF",
            ),
            (bytes(&[]), LedEffect::Off, "off"),
        ];
        for (raw, effect, text) in cases {
            assert_eq!(LedEffect::decode(raw), effect, "{raw:02X?}");
            assert_eq!(effect.encode(), raw);
            assert_eq!(effect.to_string(), text);
        }
    }

    #[test]
    fn keeps_unknown_effects_byte_for_byte() {
        for raw in [
            bytes(&[0x0B, 1, 2, 3, 0, 0x03, 0xE8]),          // ripple: not decoded
            bytes(&[0x01, 1, 2, 3, 0x01]),                   // fixed with a ramp flag
            bytes(&[0x0A, 1, 2, 3, 0x0F, 0xA0, 0x02, 50]),   // breathing, square waveform
            bytes(&[0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01]), // off with a stray byte
        ] {
            assert_eq!(LedEffect::decode(raw), LedEffect::Unknown(raw));
            assert_eq!(LedEffect::decode(raw).encode(), raw);
        }
    }

    #[test]
    fn brightness_100_is_written_as_zero() {
        let effect = LedEffect::Cycle {
            period_ms: 1000,
            brightness: Brightness::percent(100).unwrap(),
        };
        assert_eq!(effect.encode()[8], 0);
        let half = LedEffect::Cycle {
            period_ms: 1000,
            brightness: Brightness::percent(50).unwrap(),
        };
        assert_eq!(LedEffect::decode(half.encode()), half);
        assert_eq!(Brightness::percent(0), None);
        assert_eq!(Brightness::percent(101), None);
    }
}
