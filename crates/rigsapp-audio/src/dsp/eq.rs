//! Equalizer and pass filters: series of biquads.
//!
//! Retuned while running, each biquad glides to its new frequency, gain and width (in a few
//! tens of milliseconds, recomputed every `GLIDE_STEP` samples) rather than jumping: a jump
//! in the middle of the voice would click.

use serde::Deserialize;

use super::{Biquad, BiquadKind, Effect, GLIDE_MS, butterworth_q, smoothing};
use crate::preset::EffectSettings;
use crate::schema::{check_specs, settings_fields};

/// Most bands an equalizer takes.
pub const MAX_BANDS: usize = 16;

/// `type = "high-pass"`: removes what is below a frequency (rumble, desk thumps, the boom of
/// a voice too close to the microphone), with a Butterworth filter (flat above it).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HighPassSettings {
    pub enabled: bool,
    /// Cutoff frequency (-3 dB).
    pub frequency_hz: f32,
    /// Steepness: 12, 24, 36 or 48 dB per octave.
    pub slope_db: f32,
}

impl Default for HighPassSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            frequency_hz: 80.0,
            slope_db: 24.0,
        }
    }
}

settings_fields!(HighPassSettings {
    frequency_hz: Hz, 10.0, 21_600.0, 1.0, log, main;
    slope_db: DbPerOctave, 12.0, 48.0, 12.0;
});

impl HighPassSettings {
    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), sample_rate)?;
        validate_slope(self.slope_db)
    }
}

/// `type = "low-pass"`: removes what is above a frequency (hiss), like `high-pass` the other way.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LowPassSettings {
    pub enabled: bool,
    pub frequency_hz: f32,
    pub slope_db: f32,
}

impl Default for LowPassSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            frequency_hz: 16_000.0,
            slope_db: 24.0,
        }
    }
}

settings_fields!(LowPassSettings {
    frequency_hz: Hz, 10.0, 21_600.0, 1.0, log, main;
    slope_db: DbPerOctave, 12.0, 48.0, 12.0;
});

impl LowPassSettings {
    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        check_specs(Self::SPECS, |key| self.get(key), sample_rate)?;
        validate_slope(self.slope_db)
    }
}

fn validate_slope(slope_db: f32) -> Result<(), String> {
    if ![12.0, 24.0, 36.0, 48.0].contains(&slope_db) {
        return Err(format!("slope_db must be 12, 24, 36 or 48 (got {slope_db})"));
    }
    Ok(())
}

/// Shape of an equalizer band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BandKind {
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
    BandPass,
}

impl BandKind {
    pub const ALL: [Self; 7] = [
        Self::Peak,
        Self::LowShelf,
        Self::HighShelf,
        Self::LowPass,
        Self::HighPass,
        Self::Notch,
        Self::BandPass,
    ];

    /// The shape written `name` in a preset (`peak`, `low-shelf`…).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Peak => "peak",
            Self::LowShelf => "low-shelf",
            Self::HighShelf => "high-shelf",
            Self::LowPass => "low-pass",
            Self::HighPass => "high-pass",
            Self::Notch => "notch",
            Self::BandPass => "band-pass",
        }
    }

    fn biquad(self) -> BiquadKind {
        match self {
            Self::Peak => BiquadKind::Peak,
            Self::LowShelf => BiquadKind::LowShelf,
            Self::HighShelf => BiquadKind::HighShelf,
            Self::LowPass => BiquadKind::LowPass,
            Self::HighPass => BiquadKind::HighPass,
            Self::Notch => BiquadKind::Notch,
            Self::BandPass => BiquadKind::BandPass,
        }
    }

    /// Whether `gain_db` means something for this shape.
    pub fn has_gain(self) -> bool {
        matches!(self, Self::Peak | Self::LowShelf | Self::HighShelf)
    }
}

/// One band: `{ type = "peak", frequency_hz = 3000, gain_db = 2, q = 1 }`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EqBand {
    #[serde(rename = "type")]
    pub kind: BandKind,
    pub frequency_hz: f32,
    #[serde(default)]
    pub gain_db: f32,
    /// Width: higher is narrower. 0.707 (default) is the usual value for shelves and passes.
    #[serde(default = "default_q")]
    pub q: f32,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn default_q() -> f32 {
    EqBand::DEFAULT_Q
}

settings_fields!(EqBand {
    frequency_hz: Hz, 10.0, 21_600.0, 1.0, log;
    gain_db: Db, -30.0, 30.0, 0.1, main;
    q: Q, 0.1, 20.0, 0.01, log;
});

impl EqBand {
    /// The usual width of shelves and passes, when a band has none.
    pub const DEFAULT_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

    /// A band that changes nothing yet: a bell of 0 dB at 1 kHz.
    pub fn flat() -> Self {
        Self {
            kind: BandKind::Peak,
            frequency_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            enabled: true,
        }
    }

    /// Its settings that mean something for its shape (no gain for a pass filter).
    pub fn specs(&self) -> impl Iterator<Item = &'static crate::schema::Spec> {
        let has_gain = self.kind.has_gain();
        Self::SPECS.iter().filter(move |spec| has_gain || spec.key != "gain_db")
    }
}

const fn enabled() -> bool {
    true
}

/// `type = "eq"`: a parametric equalizer of up to 16 bands.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EqSettings {
    pub enabled: bool,
    pub bands: Vec<EqBand>,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            bands: Vec::new(),
        }
    }
}

impl EqSettings {
    /// Sets the setting `key` of band `index`, rounded to its step; refused (unchanged) out of
    /// its range.
    pub fn set_band(&mut self, index: usize, key: &str, value: f32, sample_rate: f32) -> Result<(), String> {
        let band = self
            .bands
            .get_mut(index)
            .ok_or_else(|| format!("no band {}", index + 1))?;
        let spec = EqBand::SPECS
            .iter()
            .find(|spec| spec.key == key)
            .ok_or_else(|| format!("a band has no setting {key}"))?;
        let value = spec.round(value);
        super::check(key, value, spec.min, spec.max_at(sample_rate))?;
        band.set(key, value);
        Ok(())
    }

    /// Adds a band that changes nothing yet (`EqBand::flat`), at most `MAX_BANDS`.
    pub fn add_band(&mut self) -> Result<(), String> {
        if self.bands.len() >= MAX_BANDS {
            return Err(format!("at most {MAX_BANDS} bands"));
        }
        self.bands.push(EqBand::flat());
        Ok(())
    }

    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        if self.bands.len() > MAX_BANDS {
            return Err(format!("at most {MAX_BANDS} bands (got {})", self.bands.len()));
        }
        for (index, band) in self.bands.iter().enumerate() {
            check_specs(EqBand::SPECS, |key| band.get(key), sample_rate)
                .map_err(|message| format!("band {} ({}): {message}", index + 1, band.kind.name()))?;
        }
        Ok(())
    }
}

/// Samples between two recomputations of the coefficients while gliding.
const GLIDE_STEP: usize = 32;

/// What sets a biquad's shape, in the units it glides in: octaves, natural log of the width,
/// decibels (moving evenly in them sounds even).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    octaves: f32,
    log_q: f32,
    gain_db: f32,
}

impl Shape {
    pub(super) fn new(frequency_hz: f32, q: f32, gain_db: f32) -> Self {
        Self {
            octaves: frequency_hz.log2(),
            log_q: q.ln(),
            gain_db,
        }
    }

    fn biquad(&self, kind: BiquadKind, sample_rate: f32) -> Biquad {
        Biquad::new(kind, sample_rate, self.octaves.exp2(), self.log_q.exp(), self.gain_db)
    }

    /// One step towards `target`; `true` once there (it then lands exactly on it).
    fn approach(&mut self, target: &Self, coefficient: f32) -> bool {
        let step = |now: f32, target: f32| target + (now - target) * coefficient;
        let next = Self {
            octaves: step(self.octaves, target.octaves),
            log_q: step(self.log_q, target.log_q),
            gain_db: step(self.gain_db, target.gain_db),
        };
        // Within a thousandth of an octave, of the width and of a decibel: inaudible.
        let arrived = (next.octaves - target.octaves).abs() < 1e-3
            && (next.log_q - target.log_q).abs() < 1e-3
            && (next.gain_db - target.gain_db).abs() < 1e-3;
        *self = if arrived { *target } else { next };
        arrived
    }
}

/// One biquad, with the shape it has and the one it glides to.
struct Stage {
    biquad: Biquad,
    kind: BiquadKind,
    now: Shape,
    target: Shape,
}

/// Biquads applied one after the other: a pass filter or an equalizer.
pub struct Filters {
    stages: Vec<Stage>,
    sample_rate: f32,
    /// Some stage is not at its target yet.
    gliding: bool,
    /// Samples before the next step of the glide, whatever the size of the blocks.
    step_left: usize,
    /// `GLIDE_MS` as a smoothing coefficient per `GLIDE_STEP` samples.
    glide: f32,
}

impl Filters {
    pub fn high_pass(settings: &HighPassSettings, sample_rate: f32) -> Self {
        Self::new(
            pass_shapes(BiquadKind::HighPass, settings.frequency_hz, settings.slope_db),
            sample_rate,
        )
    }

    pub fn low_pass(settings: &LowPassSettings, sample_rate: f32) -> Self {
        Self::new(
            pass_shapes(BiquadKind::LowPass, settings.frequency_hz, settings.slope_db),
            sample_rate,
        )
    }

    /// The enabled bands of an equalizer.
    pub fn eq(settings: &EqSettings, sample_rate: f32) -> Self {
        Self::new(eq_shapes(settings), sample_rate)
    }

    pub(super) fn new(shapes: impl Iterator<Item = (BiquadKind, Shape)>, sample_rate: f32) -> Self {
        Self {
            stages: shapes
                .map(|(kind, shape)| Stage {
                    biquad: shape.biquad(kind, sample_rate),
                    kind,
                    now: shape,
                    target: shape,
                })
                .collect(),
            sample_rate,
            gliding: false,
            step_left: 0,
            glide: smoothing(GLIDE_MS, sample_rate / GLIDE_STEP as f32),
        }
    }

    /// Gain of all the stages at `frequency`, in dB.
    pub fn magnitude_db(&self, frequency: f32, sample_rate: f32) -> f64 {
        self.stages
            .iter()
            .map(|stage| stage.biquad.magnitude_db(frequency, sample_rate))
            .sum()
    }

    /// New targets, one per stage (as many as there are stages: `retunes` checked it).
    pub(super) fn aim(&mut self, shapes: impl Iterator<Item = (BiquadKind, Shape)>) {
        for (stage, (kind, shape)) in self.stages.iter_mut().zip(shapes) {
            debug_assert_eq!(stage.kind, kind);
            stage.target = shape;
        }
        if !self.gliding {
            self.step_left = 0;
        }
        self.gliding = self.stages.iter().any(|stage| stage.now != stage.target);
    }

    /// Moves every stage one step towards its target and recomputes its coefficients.
    fn glide_step(&mut self) {
        let mut gliding = false;
        for stage in &mut self.stages {
            if stage.now == stage.target {
                continue;
            }
            gliding |= !stage.now.approach(&stage.target, self.glide);
            let shape = stage.now.biquad(stage.kind, self.sample_rate);
            stage.biquad.take_shape(&shape);
        }
        self.gliding = gliding;
    }
}

/// The biquads of a Butterworth pass filter: a filter of order n falls by 6n dB per octave.
fn pass_shapes(kind: BiquadKind, frequency_hz: f32, slope_db: f32) -> impl Iterator<Item = (BiquadKind, Shape)> {
    let order = (slope_db / 6.0) as usize;
    (0..order / 2).map(move |k| (kind, Shape::new(frequency_hz, butterworth_q(order, k), 0.0)))
}

fn eq_shapes(settings: &EqSettings) -> impl Iterator<Item = (BiquadKind, Shape)> + '_ {
    settings
        .bands
        .iter()
        .filter(|band| band.enabled)
        .map(|band| (band.kind.biquad(), Shape::new(band.frequency_hz, band.q, band.gain_db)))
}

impl Effect for Filters {
    fn process(&mut self, block: &mut [f32]) {
        if !self.gliding {
            for stage in &mut self.stages {
                stage.biquad.process(block);
            }
            return;
        }
        let mut rest = block;
        while !rest.is_empty() {
            if self.step_left == 0 {
                self.step_left = GLIDE_STEP;
                if self.gliding {
                    self.glide_step();
                }
            }
            let (part, later) = rest.split_at_mut(rest.len().min(self.step_left));
            self.step_left -= part.len();
            rest = later;
            for stage in &mut self.stages {
                for sample in part.iter_mut() {
                    *sample = stage.biquad.process_sample(*sample);
                }
            }
        }
        for stage in &mut self.stages {
            stage.biquad.flush();
        }
    }

    fn retune(&mut self, settings: &EffectSettings, _sample_rate: f32) {
        match settings {
            EffectSettings::HighPass(settings) => self.aim(pass_shapes(
                BiquadKind::HighPass,
                settings.frequency_hz,
                settings.slope_db,
            )),
            EffectSettings::LowPass(settings) => self.aim(pass_shapes(
                BiquadKind::LowPass,
                settings.frequency_hz,
                settings.slope_db,
            )),
            EffectSettings::Eq(settings) => self.aim(eq_shapes(settings)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::test_signals::{self, RATE};

    fn band(kind: BandKind, frequency_hz: f32, gain_db: f32) -> EqBand {
        EqBand {
            kind,
            frequency_hz,
            gain_db,
            q: 1.0,
            enabled: true,
        }
    }

    #[test]
    fn equalizer_adds_up_its_bands_and_skips_disabled_ones() {
        let mut settings = EqSettings {
            enabled: true,
            bands: vec![
                band(BandKind::Peak, 300.0, -3.0),
                band(BandKind::Peak, 3000.0, 4.0),
                band(BandKind::Peak, 6000.0, 12.0),
            ],
        };
        settings.bands[2].enabled = false;
        let eq = Filters::eq(&settings, RATE);
        assert!((eq.magnitude_db(300.0, RATE) - -3.0).abs() < 0.1);
        assert!((eq.magnitude_db(3000.0, RATE) - 4.0).abs() < 0.1);
        assert!(eq.magnitude_db(6000.0, RATE) < 2.0);
    }

    #[test]
    fn validates_bands_and_slopes() {
        let mut settings = EqSettings {
            enabled: true,
            bands: vec![band(BandKind::Peak, 30_000.0, 0.0)],
        };
        let error = settings.validate(RATE).unwrap_err();
        assert!(error.starts_with("band 1 (peak): frequency_hz"), "{error}");
        settings.bands = vec![band(BandKind::Peak, 1000.0, 0.0); MAX_BANDS + 1];
        assert!(settings.validate(RATE).is_err());
        let pass = HighPassSettings {
            slope_db: 18.0,
            ..HighPassSettings::default()
        };
        assert!(pass.validate(RATE).unwrap_err().contains("slope_db"));
        assert!(HighPassSettings::default().validate(RATE).is_ok());
        assert!(LowPassSettings::default().validate(RATE).is_ok());
    }

    /// The largest jump between two samples.
    fn largest_step(samples: &[f32]) -> f32 {
        samples
            .windows(2)
            .map(|pair| (pair[0] - pair[1]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn retuned_filters_glide_to_their_new_shape_without_a_click() {
        let mut settings = EqSettings {
            enabled: true,
            bands: vec![band(BandKind::Peak, 300.0, 0.0), band(BandKind::HighShelf, 2500.0, 0.0)],
        };
        let mut eq = Filters::eq(&settings, RATE);
        let mut audio = test_signals::sine(1000.0, 0.5, 1.0);
        // A sine of 1 kHz at 0.5 moves by at most 0.065 from one sample to the next.
        let natural = largest_step(&audio);
        let (before, after) = audio.split_at_mut(24_000);
        eq.process(before);
        settings.bands[0] = band(BandKind::Peak, 1000.0, 12.0);
        settings.bands[1].frequency_hz = 8000.0;
        eq.retune(&EffectSettings::Eq(settings.clone()), RATE);
        for block in after.chunks_mut(480) {
            eq.process(block);
        }
        assert!(!eq.gliding, "arrived");
        // +12 dB is 4 times the amplitude: the steps grow 4 times, never more.
        let step = largest_step(&audio);
        assert!(step < 4.1 * natural, "{step} for {natural}");
        let settled = Filters::eq(&settings, RATE);
        for frequency in [100.0, 1000.0, 8000.0] {
            let (glided, built) = (eq.magnitude_db(frequency, RATE), settled.magnitude_db(frequency, RATE));
            assert!((glided - built).abs() < 0.01, "{frequency} Hz: {glided} vs {built}");
        }
        assert!((test_signals::rms_db(&audio[40_000..]) - (test_signals::rms_db(&audio[..20_000]) + 12.0)).abs() < 0.2);
    }

    #[test]
    fn a_pass_filter_glides_to_its_new_frequency() {
        let mut settings = HighPassSettings::default();
        let mut filter = Filters::high_pass(&settings, RATE);
        settings.frequency_hz = 1000.0;
        filter.retune(&EffectSettings::HighPass(settings.clone()), RATE);
        let mut silence = vec![0.0f32; 4800];
        filter.process(&mut silence);
        let built = Filters::high_pass(&settings, RATE);
        assert!((filter.magnitude_db(500.0, RATE) - built.magnitude_db(500.0, RATE)).abs() < 0.01);
    }
}
