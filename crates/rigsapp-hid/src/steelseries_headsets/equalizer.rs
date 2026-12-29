//! The equalizer an Arctis computes itself: ten bands, in dB.
//!
//! Three ways to send it, by age: ten gains; ten filters (frequency, shape, gain, width) after the
//! name of the curve; or both in one long report. The two outer bands are shelves, as in
//! SteelSeries' own program: they take everything below, and everything above.

/// The middle of each band (Hz), as sent.
pub(super) const FREQUENCIES: [u16; BANDS] = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub(super) const BANDS: usize = 10;
pub(super) type Gains = [i32; BANDS];

const FILTERS: u8 = 0x33;
const FILTER_LEN: usize = 6;
const PEAK: u8 = 1;
const LOW_SHELF: u8 = 4;
const HIGH_SHELF: u8 = 5;
/// The width of a band, in thousandths.
const WIDTH: u16 = 1414;
/// How the headset names the curve, on the screen of a station too.
const NAME: &[u8] = b"RigsApp";
/// One long report: the curve, among five slots.
const WHOLE: u8 = 0x1B;
pub(super) const OWN_SLOT: u8 = 4;
const SHORT_NAME: usize = 6;
const LONG_NAME: usize = 61;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Equalizer {
    /// From minus this to this (dB).
    pub limit: i32,
    pub wire: Wire,
    /// The question whose answer has the bands, and where. `None`: it does not tell them.
    pub told: Option<(u8, usize)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Wire {
    /// One byte each, in half dB, `zero` being 0 dB.
    Gains { zero: u8 },
    /// The same, among the curves of a station: this question tells which one plays, there.
    Slot { zero: u8, told: (u8, usize) },
    /// Ten filters, after the name of the curve.
    Filters {
        name: u8,
        /// The link they are for, the dongle, comes before them.
        link: bool,
        /// Sent at the end, for the headset to take them.
        last: Option<u8>,
        gain: Gain,
    },
    /// Everything in one report.
    Whole,
}

/// How a filter writes its gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gain {
    /// Tenths of dB, signed.
    Tenths,
    /// Half dB above -10 dB.
    Halves,
}

impl Gain {
    fn write(self, gain: i32) -> u8 {
        match self {
            Self::Tenths => i8::try_from(gain * 10).unwrap_or(0).to_le_bytes()[0],
            Self::Halves => u8::try_from(2 * (10 + gain)).unwrap_or(20),
        }
    }

    fn read(self, byte: u8) -> i32 {
        match self {
            Self::Tenths => round(i32::from(i8::from_le_bytes([byte])), 10),
            Self::Halves => round(i32::from(byte) - 20, 2),
        }
    }
}

fn round(value: i32, by: i32) -> i32 {
    (value + value.signum() * by / 2) / by
}

impl Equalizer {
    pub fn accepts(&self, gains: &Gains) -> bool {
        gains.iter().all(|gain| gain.abs() <= self.limit)
    }

    /// What is sent for these gains, already checked, in this order.
    pub fn packets(&self, gains: &Gains) -> Vec<Vec<u8>> {
        let halves = |zero: u8| {
            let codes = gains
                .iter()
                .map(|gain| u8::try_from(i32::from(zero) + 2 * gain).unwrap_or(zero));
            std::iter::once(FILTERS).chain(codes).collect::<Vec<u8>>()
        };
        match &self.wire {
            Wire::Gains { zero } => vec![halves(*zero)],
            Wire::Slot { zero, .. } => vec![halves(*zero), vec![super::models::SLOT, OWN_SLOT]],
            Wire::Filters { name, link, last, gain } => {
                let mut bands = vec![FILTERS];
                bands.extend(link.then_some(0));
                bands.extend(filters(gains, *gain));
                let mut packets = vec![[&[*name, 0, 1], NAME].concat(), bands];
                packets.extend(last.map(|command| vec![command]));
                packets
            }
            Wire::Whole => {
                let mut packet = vec![WHOLE, OWN_SLOT];
                packet.extend(padded(NAME, SHORT_NAME));
                packet.extend(padded(NAME, LONG_NAME));
                packet.extend(filters(gains, Gain::Tenths));
                vec![packet]
            }
        }
    }

    /// The gains in the answer that has them. `None`: something else than ten bands.
    pub fn read(&self, bands: &[u8]) -> Option<Gains> {
        let mut gains = Gains::default();
        let filter = match &self.wire {
            Wire::Gains { zero } | Wire::Slot { zero, .. } => {
                for (gain, code) in gains.iter_mut().zip(bands.get(..BANDS)?) {
                    *gain = round(i32::from(*code) - i32::from(*zero), 2);
                }
                return self.accepts(&gains).then_some(gains);
            }
            Wire::Filters { gain, .. } => *gain,
            Wire::Whole => Gain::Tenths,
        };
        for (gain, band) in gains
            .iter_mut()
            .zip(bands.get(..BANDS * FILTER_LEN)?.chunks(FILTER_LEN))
        {
            // Below what is heard: these are not bands.
            if u16::from_le_bytes([band[0], band[1]]) < 20 {
                return None;
            }
            *gain = filter.read(band[3]).clamp(-self.limit, self.limit);
        }
        Some(gains)
    }
}

pub(super) fn padded(text: &[u8], length: usize) -> Vec<u8> {
    let mut text = text[..text.len().min(length)].to_vec();
    text.resize(length, 0);
    text
}

fn filters(gains: &Gains, as_byte: Gain) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(BANDS * FILTER_LEN);
    for (index, (frequency, gain)) in FREQUENCIES.iter().zip(gains).enumerate() {
        let shape = match index {
            0 => LOW_SHELF,
            index if index == BANDS - 1 => HIGH_SHELF,
            _ => PEAK,
        };
        bytes.extend(frequency.to_le_bytes());
        bytes.extend([shape, as_byte.write(*gain)]);
        bytes.extend(WIDTH.to_le_bytes());
    }
    bytes
}

/// A ready-made curve for the microphone or for Bluetooth of the newest stations: only these are
/// documented there. The slot, its short name, its name, and its gains in tenths of dB.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Tone {
    slot: u8,
    short: &'static str,
    name: &'static str,
    gains: [i8; BANDS],
}

const fn tone(slot: u8, short: &'static str, name: &'static str, gains: [i8; BANDS]) -> Tone {
    Tone {
        slot,
        short,
        name,
        gains,
    }
}

pub(super) const MICROPHONE_TONES: &[Tone] = &[
    tone(0, "FLAT", "Flat", [0; BANDS]),
    tone(1, "BAL", "Balanced", [-120, 0, 0, -30, -20, 0, 20, 30, 10, 0]),
    tone(
        2,
        "BC HI",
        "Broadcast High Pitch",
        [-120, -120, -30, 60, 30, -25, 0, 30, 40, 40],
    ),
    tone(
        3,
        "BC LO",
        "Broadcast Low Pitch",
        [-120, 20, 50, 20, -30, -20, 0, 30, 40, 40],
    ),
    tone(
        4,
        "CT LO",
        "Clarity Low Pitch",
        [-120, -30, -25, 0, 0, 0, 30, 40, 40, 40],
    ),
    tone(
        5,
        "CT HI",
        "Clarity High Pitch",
        [-120, -120, -40, -40, 0, 0, 30, 40, 40, 40],
    ),
    tone(6, "DEEP", "Deep Voice", [-120, 40, 40, 30, 0, -30, -10, 0, 0, 0]),
    tone(7, "NASAL-", "Less Nasal", [-120, 0, 0, 0, -20, -40, -20, 20, 40, 0]),
];
pub(super) const BLUETOOTH_TONES: &[Tone] = &[
    tone(0, "FLAT", "Flat", [0; BANDS]),
    tone(1, "BASS", "Bass Boost", [35, 55, 40, 10, -15, -15, -10, -10, -10, -10]),
    tone(2, "FOCUS", "Focus", [-50, -35, -10, -35, -25, 40, 60, 35, -35, 0]),
    tone(3, "SMILEY", "Smiley", [30, 35, 15, -15, -40, -40, -25, 15, 30, 40]),
];

impl Tone {
    /// What follows the command.
    pub fn bytes(&self) -> Vec<u8> {
        let mut bytes = vec![self.slot];
        bytes.extend(padded(self.short.as_bytes(), SHORT_NAME));
        bytes.extend(padded(self.name.as_bytes(), LONG_NAME));
        bytes.extend(self.gains.iter().map(|gain| gain.to_le_bytes()[0]));
        bytes
    }
}
