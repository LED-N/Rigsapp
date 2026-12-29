//! Battery states, shared by the families that read one: Logitech HID++ devices, HyperX
//! headsets on their dongle.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryLevel {
    /// Reported by the device.
    Percent(u8),
    /// Estimated from the cell's voltage (HID++ 0x1001 and 0x1F20): a few percent off,
    /// and too high while charging.
    Estimated { millivolts: u16, percent: u8 },
    /// Only a coarse level (HID++ 0x1004 without a percentage).
    Coarse(CoarseLevel),
    /// The reply holds no usable level.
    Unknown,
}

impl BatteryLevel {
    /// The percentage, reported or estimated.
    pub fn percent(&self) -> Option<u8> {
        match *self {
            Self::Percent(percent) | Self::Estimated { percent, .. } => Some(percent),
            Self::Coarse(_) | Self::Unknown => None,
        }
    }
}

impl fmt::Display for BatteryLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Percent(percent) => write!(f, "{percent}%"),
            Self::Estimated { millivolts, percent } => {
                write!(
                    f,
                    "about {percent}% ({}.{:02} V)",
                    millivolts / 1000,
                    millivolts % 1000 / 10
                )
            }
            Self::Coarse(level) => write!(f, "{level}"),
            Self::Unknown => f.write_str("level unknown"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoarseLevel {
    Critical,
    Low,
    Good,
    Full,
}

impl fmt::Display for CoarseLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Critical => "critical",
            Self::Low => "low",
            Self::Good => "good",
            Self::Full => "full",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charging {
    Discharging,
    Charging,
    /// Charging slowly (a weak port, or a cold battery).
    ChargingSlowly,
    /// Plugged in, and full.
    Full,
    /// The device reports a charging problem (invalid battery, temperature…).
    Error,
    /// A state this program does not know: the raw byte.
    Unknown(u8),
}

impl fmt::Display for Charging {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discharging => f.write_str("discharging"),
            Self::Charging => f.write_str("charging"),
            Self::ChargingSlowly => f.write_str("charging slowly"),
            Self::Full => f.write_str("full, plugged in"),
            Self::Error => f.write_str("charging error"),
            Self::Unknown(raw) => write!(f, "charging state 0x{raw:02X}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    /// The HID++ feature that gave it; 0 for another family (a HyperX dongle).
    pub feature: u16,
    pub level: BatteryLevel,
    pub charging: Charging,
    /// The reply's first bytes, for diagnostic reports.
    pub raw: [u8; 4],
}

impl fmt::Display for BatteryStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, {}", self.level, self.charging)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryReading {
    Status(BatteryStatus),
    /// A headset's dongle whose headset is switched off or out of range (HID++ 0x1F20, HyperX).
    HeadsetOff,
    /// None of the battery features: a device without a battery.
    NoBattery,
}
