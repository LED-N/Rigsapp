//! What Windows itself can do for a pair of headphones, whatever their brand: spread films and
//! games around the listener, and play back their own microphone through their sound card.

/// How Windows makes headphones sound like speakers all around.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surround {
    Off,
    /// Windows Sonic for Headphones: part of Windows, free.
    Sonic,
    /// Dolby Atmos for Headphones, when its app and its licence are there.
    Dolby,
    /// DTS Headphone:X, likewise.
    Dts,
    /// Another one, chosen outside Rigsapp.
    Other,
}

/// The surround of one output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurroundState {
    pub now: Surround,
    /// What it can be, besides off: empty if this output has none.
    pub offered: Vec<Surround>,
}

/// The level in the middle of `lowest` and `highest` (dB) that a slider at `percent` means.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn level_at(percent: u8, lowest: f32, highest: f32) -> f32 {
    lowest + (highest - lowest) * f32::from(percent.min(100)) / 100.0
}

/// Where a slider stands for `level`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn percent_of(level: f32, lowest: f32, highest: f32) -> u8 {
    if highest <= lowest {
        return 100;
    }
    ((level - lowest) / (highest - lowest) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_comes_back_where_it_was_put() {
        for percent in [0, 1, 50, 99, 100] {
            assert_eq!(percent_of(level_at(percent, -37.5, 12.0), -37.5, 12.0), percent);
        }
        assert_eq!(level_at(200, -10.0, 0.0), 0.0);
        assert_eq!(percent_of(-90.0, -10.0, 0.0), 0);
        assert_eq!(percent_of(3.0, 3.0, 3.0), 100);
    }
}
