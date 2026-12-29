//! Automatic tone: brings the balance of a voice (lows, body, presence, air) towards that of a
//! voice well recorded, whatever the microphone, where it stands and the room.
//!
//! A fixed equalizer suits the microphone it was tuned on: what makes a dull one clear makes a
//! bright one harsh. Here, the power of four bands is measured on the voice itself, in blocks of
//! 100 ms, each compared with the whole block so that loud and soft moments count alike, and
//! averaged in dB (an average of power would be that of a few "s") over about `MEMORY_S` seconds
//! of speech. Each band is then moved part of the way
//! (`SHARE`) to its reference, never by more than `max_change_db`: what makes this voice this
//! voice stays. The first seconds count little, so that one vowel does not set the tone. What is
//! far under the voice (pauses, breaths) is left out.
//!
//! The references are what clean public recordings of six speakers hold, measured the same way,
//! nearer to the brightest of them: a voice chat is listened to over a game.
//!
//! Place it after `denoise` and `leveler`.

use serde::Deserialize;

use super::eq::{Filters, Shape};
use super::{Biquad, BiquadKind, Effect, VoiceMemory};
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// Length of a measuring block.
const BLOCK_MS: f32 = 100.0;
/// One block out of this many is measured: the tone of a voice does not change from one to the
/// next, and measuring costs as much as filtering.
const EVERY: u32 = 3;
/// Seconds of speech the balance is averaged over.
const MEMORY_S: f32 = 20.0;
/// Seconds of speech after which half of the correction is applied.
const HALF_TRUSTED_S: f32 = 1.5;
/// Seconds of speech a balance remembered from before is worth.
const REMEMBERED_S: f32 = 5.0;
/// How much of the way to the reference a band is moved.
const SHARE: f32 = 0.7;
/// Blocks of speech measured in a second of it.
const MEASURED_PER_S: f32 = 1000.0 / BLOCK_MS / EVERY as f32;
/// Blocks quieter than this (dBFS RMS), or this far under the loudest of late, are not measured.
const FLOOR_DB: f32 = -50.0;
const RANGE_DB: f32 = 15.0;
/// How fast the loudest block is forgotten, in dB per block.
const FORGET_DB: f32 = 0.05;
/// The filters are moved once a gain is this far from where it should be, in dB.
const STEP_DB: f32 = 0.2;

/// A band: where it is measured, the filter that moves it, and what it holds in a voice well
/// recorded (dB from the power of the whole voice).
struct Band {
    measured_hz: f32,
    measured_q: f32,
    filter: BiquadKind,
    filter_hz: f32,
    filter_q: f32,
    reference_db: f32,
    /// Most it is raised, whatever `max_change_db`: high voices have nothing down there.
    most_raised_db: f32,
}

const BANDS: [Band; 4] = [
    Band {
        measured_hz: 120.0,
        measured_q: 1.4,
        filter: BiquadKind::LowShelf,
        filter_hz: 160.0,
        filter_q: 0.7,
        reference_db: -7.5,
        most_raised_db: 1.5,
    },
    Band {
        measured_hz: 300.0,
        measured_q: 1.4,
        filter: BiquadKind::Peak,
        filter_hz: 300.0,
        filter_q: 0.9,
        reference_db: -5.5,
        most_raised_db: 3.0,
    },
    Band {
        measured_hz: 3000.0,
        measured_q: 1.0,
        filter: BiquadKind::Peak,
        filter_hz: 3000.0,
        filter_q: 0.7,
        reference_db: -12.0,
        most_raised_db: 12.0,
    },
    Band {
        measured_hz: 8000.0,
        measured_q: 1.0,
        filter: BiquadKind::HighShelf,
        filter_hz: 6500.0,
        filter_q: 0.7,
        reference_db: -17.0,
        most_raised_db: 12.0,
    },
];

/// `type = "auto-tone"`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutoToneSettings {
    pub enabled: bool,
    /// Most a part of the voice is raised or lowered, in dB.
    pub max_change_db: f32,
}

impl Default for AutoToneSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_change_db: 6.0,
        }
    }
}

impl AutoToneSettings {
    pub fn validate(&self) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), 48_000.0)
    }
}

settings_fields!(AutoToneSettings {
    max_change_db: Db, 0.0, 12.0, 0.5, main;
});

pub struct AutoTone {
    max_change_db: f32,
    meters: [Biquad; 4],
    filters: Filters,
    /// Gains the filters were last sent to.
    gains_db: [f32; 4],
    block: usize,
    position: usize,
    /// Blocks left before the one measured (0: this one is).
    skip: u32,
    power: f32,
    band_power: [f32; 4],
    /// What each band holds of the voice (dB from its whole power), averaged over the speech
    /// heard.
    balance_db: [f32; 4],
    /// Blocks of speech measured, up to what `MEMORY_S` holds.
    heard: f32,
    loudest_db: f32,
}

fn shapes(gains_db: &[f32; 4]) -> impl Iterator<Item = (BiquadKind, Shape)> + '_ {
    BANDS
        .iter()
        .zip(gains_db)
        .map(|(band, gain)| (band.filter, Shape::new(band.filter_hz, band.filter_q, *gain)))
}

impl AutoTone {
    /// Starts by changing nothing.
    pub fn new(settings: &AutoToneSettings, sample_rate: f32) -> Self {
        let gains_db = [0.0; 4];
        Self {
            max_change_db: settings.max_change_db,
            meters: std::array::from_fn(|index| {
                let band = &BANDS[index];
                Biquad::new(
                    BiquadKind::BandPass,
                    sample_rate,
                    band.measured_hz,
                    band.measured_q,
                    0.0,
                )
            }),
            filters: Filters::new(shapes(&gains_db), sample_rate),
            gains_db,
            block: (BLOCK_MS * 0.001 * sample_rate).round() as usize,
            position: 0,
            skip: 0,
            power: 0.0,
            band_power: [0.0; 4],
            balance_db: [0.0; 4],
            heard: 0.0,
            loudest_db: f32::NEG_INFINITY,
        }
    }

    fn measure(&mut self, part: &[f32]) {
        for sample in part {
            self.power += sample * sample;
        }
        for (meter, power) in self.meters.iter_mut().zip(&mut self.band_power) {
            for sample in part {
                let band = meter.process_sample(*sample);
                *power += band * band;
            }
            meter.flush();
        }
    }

    /// A block of 100 ms is complete: averages it in if it was speech.
    fn block_done(&mut self) {
        let level_db = 10.0 * (self.power / self.block as f32).max(1e-20).log10();
        if level_db >= FLOOR_DB {
            self.loudest_db = level_db.max(self.loudest_db - FORGET_DB);
        }
        if level_db >= FLOOR_DB && level_db >= self.loudest_db - RANGE_DB {
            self.heard = (self.heard + 1.0).min(MEMORY_S * MEASURED_PER_S);
            for (average, band) in self.balance_db.iter_mut().zip(self.band_power) {
                let db = 10.0 * (band / self.power).max(1e-9).log10();
                *average += (db - *average) / self.heard;
            }
            self.aim();
        }
        self.power = 0.0;
        self.band_power = [0.0; 4];
    }

    /// Sends the filters to the gains the balance measured asks for.
    fn aim(&mut self) {
        let trust = self.heard / (self.heard + HALF_TRUSTED_S * MEASURED_PER_S);
        let wanted: [f32; 4] = std::array::from_fn(|index| {
            let band = &BANDS[index];
            let raised = self.max_change_db.min(band.most_raised_db);
            trust * (SHARE * (band.reference_db - self.balance_db[index])).clamp(-self.max_change_db, raised)
        });
        if wanted
            .iter()
            .zip(&self.gains_db)
            .any(|(wanted, gain)| (wanted - gain).abs() >= STEP_DB)
        {
            self.gains_db = wanted;
            self.filters.aim(shapes(&wanted));
        }
    }
}

impl Effect for AutoTone {
    fn process(&mut self, block: &mut [f32]) {
        let mut rest = &mut *block;
        while !rest.is_empty() {
            let (part, later) = rest.split_at_mut(rest.len().min(self.block - self.position));
            if self.skip == 0 {
                self.measure(part);
            }
            self.filters.process(part);
            self.position += part.len();
            if self.position == self.block {
                self.position = 0;
                if self.skip == 0 {
                    self.block_done();
                    self.skip = EVERY;
                }
                self.skip -= 1;
            }
            rest = later;
        }
    }

    fn remember(&self, memory: &mut VoiceMemory) {
        if self.heard >= MEASURED_PER_S {
            memory.balance_db = Some(self.balance_db);
        }
    }

    fn recall(&mut self, memory: &VoiceMemory) {
        self.loudest_db = f32::NEG_INFINITY;
        self.balance_db = memory.balance_db.unwrap_or_default();
        self.heard = if memory.balance_db.is_some() {
            REMEMBERED_S * MEASURED_PER_S
        } else {
            0.0
        };
        self.aim();
    }

    /// The balance measured so far stays: only how far it may be corrected changes.
    fn retune(&mut self, settings: &EffectSettings, _sample_rate: f32) {
        let EffectSettings::AutoTone(settings) = settings else {
            return;
        };
        self.max_change_db = settings.max_change_db;
        if self.heard > 0.0 {
            self.aim();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{RATE, noise, rms_db};

    /// Noise with the balance of a voice, or without its top when `dull`, at -30 dBFS RMS.
    fn voice(dull: bool, seconds: f32) -> Vec<f32> {
        let mut audio = noise(0.1, seconds, 5);
        let top_db = if dull { -36.0 } else { -14.0 };
        for (kind, hz, gain_db) in [
            (BiquadKind::HighPass, 90.0, 0.0),
            (BiquadKind::HighShelf, 1000.0, top_db),
            (BiquadKind::LowPass, 9000.0, 0.0),
        ] {
            Biquad::new(kind, RATE, hz, 0.7, gain_db).process(&mut audio);
        }
        let gain = 10f32.powf((-30.0 - rms_db(&audio)) / 20.0);
        audio.iter_mut().for_each(|sample| *sample *= gain);
        audio
    }

    fn toned(settings: &AutoToneSettings, input: &[f32]) -> (Vec<f32>, AutoTone) {
        let mut tone = AutoTone::new(settings, RATE);
        let mut output = input.to_vec();
        for chunk in output.chunks_mut(480) {
            tone.process(chunk);
        }
        (output, tone)
    }

    #[test]
    fn opens_up_a_dull_microphone_more_than_a_bright_one() {
        let of = |dull| toned(&AutoToneSettings::default(), &voice(dull, 20.0)).1.gains_db;
        let (dull, bright) = (of(true), of(false));
        assert!(dull[2] > bright[2] + 3.0, "{dull:?} {bright:?}");
        assert!(dull[3] >= bright[3], "{dull:?} {bright:?}");
        assert!(bright[2] < 1.0, "{bright:?}");
    }

    #[test]
    fn never_goes_beyond_what_is_allowed() {
        let settings = AutoToneSettings {
            max_change_db: 2.0,
            ..AutoToneSettings::default()
        };
        let (_, mut tone) = toned(&settings, &voice(true, 20.0));
        assert!(
            tone.gains_db.iter().all(|gain| gain.abs() <= 2.0),
            "{:?}",
            tone.gains_db
        );
        // Down to nothing: the sound of the microphone.
        let none = AutoToneSettings {
            max_change_db: 0.0,
            ..AutoToneSettings::default()
        };
        tone.retune(&EffectSettings::AutoTone(none), RATE);
        assert_eq!(tone.gains_db, [0.0; 4]);
    }

    #[test]
    fn silence_and_what_is_far_under_the_voice_change_nothing() {
        let (output, tone) = toned(&AutoToneSettings::default(), &noise(1e-4, 5.0, 2));
        assert_eq!(tone.gains_db, [0.0; 4]);
        assert!((rms_db(&output) - rms_db(&noise(1e-4, 5.0, 2))).abs() < 0.01);

        let mut input = voice(true, 20.0);
        let before = toned(&AutoToneSettings::default(), &input).1.gains_db;
        input.extend(noise(0.0058, 20.0, 9));
        assert_eq!(toned(&AutoToneSettings::default(), &input).1.gains_db, before);
    }

    #[test]
    fn checks_its_settings() {
        let bad = AutoToneSettings {
            max_change_db: 20.0,
            ..AutoToneSettings::default()
        };
        assert!(bad.validate().unwrap_err().contains("max_change_db"));
    }
}
