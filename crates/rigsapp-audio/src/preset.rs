//! Presets: the chain of effects the voice goes through, described in a TOML file.
//!
//! Built-in presets are embedded in the library (`presets/*.toml`, whose first file documents
//! the format). The user's own presets are files in `%APPDATA%\Rigsapp\audio\presets`, named
//! after the preset; one with the name of a built-in preset replaces it.

use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use rigsapp_core::storage;
use serde::Deserialize;

use crate::Error;
use crate::dsp::{
    AutoTone, AutoToneSettings, Compressor, CompressorSettings, DeEsser, DeEsserSettings, Denoise, DenoiseSettings,
    DisguiseSettings, Effect, EqSettings, Filters, Gain, GainSettings, Gate, GateSettings, HighPassSettings, Isolate,
    IsolateSettings, Leveler, LevelerSettings, Limiter, LimiterSettings, LowPassSettings, check,
};
use crate::schema::Spec;

/// Built-in presets: (name, TOML text).
pub const BUILTIN_PRESETS: &[(&str, &str)] = &[
    ("voice-clean", include_str!("../presets/voice-clean.toml")),
    ("broadcast", include_str!("../presets/broadcast.toml")),
    ("raw", include_str!("../presets/raw.toml")),
];

/// Preset used when none is named.
pub const DEFAULT_PRESET: &str = "voice-clean";

/// Most effects a preset may chain.
pub const MAX_EFFECTS: usize = 32;

/// A preset as written in its file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    #[serde(default)]
    pub description: String,
    /// The `[[effect]]` tables, in processing order.
    #[serde(default, rename = "effect")]
    pub effects: Vec<EffectSettings>,
    /// The voice put on over the preset ([`crate::dsp::Disguise`]): given by the program that
    /// plays the preset, never read from nor written in its file.
    #[serde(skip)]
    pub disguise: Option<DisguiseSettings>,
}

/// One `[[effect]]` table: its `type` picks the effect, the other keys are its settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum EffectSettings {
    Gain(GainSettings),
    HighPass(HighPassSettings),
    LowPass(LowPassSettings),
    Eq(EqSettings),
    Isolate(IsolateSettings),
    Denoise(DenoiseSettings),
    Leveler(LevelerSettings),
    AutoTone(AutoToneSettings),
    Gate(GateSettings),
    Compressor(CompressorSettings),
    DeEsser(DeEsserSettings),
    Limiter(LimiterSettings),
}

impl EffectSettings {
    /// Every type, in the order of a chain: what an interface offers.
    pub const KINDS: [&'static str; 12] = [
        "gain",
        "high-pass",
        "low-pass",
        "isolate",
        "denoise",
        "leveler",
        "auto-tone",
        "gate",
        "eq",
        "compressor",
        "de-esser",
        "limiter",
    ];

    /// The effect `kind` (as written in the file) with its default settings, on.
    pub fn new(kind: &str) -> Option<Self> {
        Some(match kind {
            "gain" => Self::Gain(GainSettings::default()),
            "high-pass" => Self::HighPass(HighPassSettings::default()),
            "low-pass" => Self::LowPass(LowPassSettings::default()),
            "eq" => Self::Eq(EqSettings::default()),
            "isolate" => Self::Isolate(IsolateSettings::default()),
            "denoise" => Self::Denoise(DenoiseSettings::default()),
            "leveler" => Self::Leveler(LevelerSettings::default()),
            "auto-tone" => Self::AutoTone(AutoToneSettings::default()),
            "gate" => Self::Gate(GateSettings::default()),
            "compressor" => Self::Compressor(CompressorSettings::default()),
            "de-esser" => Self::DeEsser(DeEsserSettings::default()),
            "limiter" => Self::Limiter(LimiterSettings::default()),
            _ => return None,
        })
    }

    /// The settings an interface shows as sliders, in their order (an equalizer's are in its
    /// bands: `EqBand::SPECS`).
    pub fn specs(&self) -> &'static [Spec] {
        match self {
            Self::Gain(_) => GainSettings::SPECS,
            Self::HighPass(_) => HighPassSettings::SPECS,
            Self::LowPass(_) => LowPassSettings::SPECS,
            Self::Eq(_) => &[],
            Self::Isolate(_) => IsolateSettings::SPECS,
            Self::Denoise(_) => DenoiseSettings::SPECS,
            Self::Leveler(_) => LevelerSettings::SPECS,
            Self::AutoTone(_) => AutoToneSettings::SPECS,
            Self::Gate(_) => GateSettings::SPECS,
            Self::Compressor(_) => CompressorSettings::SPECS,
            Self::DeEsser(_) => DeEsserSettings::SPECS,
            Self::Limiter(_) => LimiterSettings::SPECS,
        }
    }

    /// The setting `key`.
    pub fn get(&self, key: &str) -> Option<f32> {
        match self {
            Self::Gain(s) => s.get(key),
            Self::HighPass(s) => s.get(key),
            Self::LowPass(s) => s.get(key),
            Self::Eq(_) => None,
            Self::Isolate(s) => s.get(key),
            Self::Denoise(s) => s.get(key),
            Self::Leveler(s) => s.get(key),
            Self::AutoTone(s) => s.get(key),
            Self::Gate(s) => s.get(key),
            Self::Compressor(s) => s.get(key),
            Self::DeEsser(s) => s.get(key),
            Self::Limiter(s) => s.get(key),
        }
    }

    /// The default value of the setting `key`.
    pub fn default_of(&self, key: &str) -> Option<f32> {
        Self::new(self.kind())?.get(key)
    }

    /// Sets the setting `key` to `value`, rounded to its step; refused (unchanged) out of its
    /// range or if the effect has no such setting.
    pub fn set(&mut self, key: &str, value: f32, sample_rate: f32) -> Result<(), String> {
        let spec = self
            .specs()
            .iter()
            .find(|spec| spec.key == key)
            .ok_or_else(|| format!("{} has no setting {key}", self.kind()))?;
        let value = spec.round(value);
        check(key, value, spec.min, spec.max_at(sample_rate))?;
        let mut changed = self.clone();
        match &mut changed {
            Self::Gain(s) => s.set(key, value),
            Self::HighPass(s) => s.set(key, value),
            Self::LowPass(s) => s.set(key, value),
            Self::Eq(_) => false,
            Self::Isolate(s) => s.set(key, value),
            Self::Denoise(s) => s.set(key, value),
            Self::Leveler(s) => s.set(key, value),
            Self::AutoTone(s) => s.set(key, value),
            Self::Gate(s) => s.set(key, value),
            Self::Compressor(s) => s.set(key, value),
            Self::DeEsser(s) => s.set(key, value),
            Self::Limiter(s) => s.set(key, value),
        };
        changed.validate(sample_rate)?;
        *self = changed;
        Ok(())
    }

    /// The `type` written in the file.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Gain(_) => "gain",
            Self::HighPass(_) => "high-pass",
            Self::LowPass(_) => "low-pass",
            Self::Eq(_) => "eq",
            Self::Isolate(_) => "isolate",
            Self::Denoise(_) => "denoise",
            Self::Leveler(_) => "leveler",
            Self::AutoTone(_) => "auto-tone",
            Self::Gate(_) => "gate",
            Self::Compressor(_) => "compressor",
            Self::DeEsser(_) => "de-esser",
            Self::Limiter(_) => "limiter",
        }
    }

    pub fn enabled(&self) -> bool {
        match self {
            Self::Gain(s) => s.enabled,
            Self::HighPass(s) => s.enabled,
            Self::LowPass(s) => s.enabled,
            Self::Eq(s) => s.enabled,
            Self::Isolate(s) => s.enabled,
            Self::Denoise(s) => s.enabled,
            Self::Leveler(s) => s.enabled,
            Self::AutoTone(s) => s.enabled,
            Self::Gate(s) => s.enabled,
            Self::Compressor(s) => s.enabled,
            Self::DeEsser(s) => s.enabled,
            Self::Limiter(s) => s.enabled,
        }
    }

    /// Switches the effect on or off, its settings kept.
    pub fn set_enabled(&mut self, on: bool) {
        match self {
            Self::Gain(s) => s.enabled = on,
            Self::HighPass(s) => s.enabled = on,
            Self::LowPass(s) => s.enabled = on,
            Self::Eq(s) => s.enabled = on,
            Self::Isolate(s) => s.enabled = on,
            Self::Denoise(s) => s.enabled = on,
            Self::Leveler(s) => s.enabled = on,
            Self::AutoTone(s) => s.enabled = on,
            Self::Gate(s) => s.enabled = on,
            Self::Compressor(s) => s.enabled = on,
            Self::DeEsser(s) => s.enabled = on,
            Self::Limiter(s) => s.enabled = on,
        }
    }

    /// The same settings, whether the effect is on or not.
    pub fn same_settings(&self, other: &Self) -> bool {
        let mut other = other.clone();
        other.set_enabled(self.enabled());
        *self == other
    }

    /// Whether an effect built from these settings can take `new` while running
    /// (`Effect::retune`): the same type, and the same structure (the same filter slope, the
    /// same equalizer bands on, the same look-ahead). Otherwise it must be built again.
    pub fn retunes(&self, new: &Self, sample_rate: f32) -> bool {
        match (self, new) {
            (Self::HighPass(old), Self::HighPass(new)) => old.slope_db == new.slope_db,
            (Self::LowPass(old), Self::LowPass(new)) => old.slope_db == new.slope_db,
            (Self::Eq(old), Self::Eq(new)) => {
                let kinds = |settings: &EqSettings| {
                    settings
                        .bands
                        .iter()
                        .filter(|band| band.enabled)
                        .map(|band| band.kind)
                        .collect::<Vec<_>>()
                };
                kinds(old) == kinds(new)
            }
            (Self::Limiter(old), Self::Limiter(new)) => {
                old.lookahead_samples(sample_rate) == new.lookahead_samples(sample_rate)
            }
            (Self::Gain(_), Self::Gain(_))
            | (Self::Isolate(_), Self::Isolate(_))
            | (Self::Denoise(_), Self::Denoise(_))
            | (Self::Leveler(_), Self::Leveler(_))
            | (Self::AutoTone(_), Self::AutoTone(_))
            | (Self::Gate(_), Self::Gate(_))
            | (Self::Compressor(_), Self::Compressor(_))
            | (Self::DeEsser(_), Self::DeEsser(_)) => true,
            _ => false,
        }
    }

    /// The delay the effect adds, in samples, as `Effect::latency` of the built effect.
    pub fn latency(&self, sample_rate: f32) -> usize {
        match self {
            Self::Isolate(_) => crate::dsp::ISOLATE_LATENCY,
            Self::Denoise(_) => crate::dsp::DENOISE_LATENCY,
            Self::Limiter(s) => s.lookahead_samples(sample_rate) - 1,
            _ => 0,
        }
    }

    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        match self {
            Self::Gain(s) => s.validate(),
            Self::HighPass(s) => s.validate(sample_rate),
            Self::LowPass(s) => s.validate(sample_rate),
            Self::Eq(s) => s.validate(sample_rate),
            Self::Isolate(s) => s.validate(sample_rate),
            Self::Denoise(s) => s.validate(sample_rate),
            Self::Leveler(s) => s.validate(),
            Self::AutoTone(s) => s.validate(),
            Self::Gate(s) => s.validate(),
            Self::Compressor(s) => s.validate(),
            Self::DeEsser(s) => s.validate(sample_rate),
            Self::Limiter(s) => s.validate(),
        }
    }

    /// Builds the effect (allocates: not for the audio thread).
    pub fn build(&self, sample_rate: f32) -> Box<dyn Effect> {
        match self {
            Self::Gain(s) => Box::new(Gain::new(s, sample_rate)),
            Self::HighPass(s) => Box::new(Filters::high_pass(s, sample_rate)),
            Self::LowPass(s) => Box::new(Filters::low_pass(s, sample_rate)),
            Self::Eq(s) => Box::new(Filters::eq(s, sample_rate)),
            Self::Isolate(s) => Box::new(Isolate::new(s, sample_rate)),
            Self::Denoise(s) => Box::new(Denoise::new(s, sample_rate)),
            Self::Leveler(s) => Box::new(Leveler::new(s, sample_rate)),
            Self::AutoTone(s) => Box::new(AutoTone::new(s, sample_rate)),
            Self::Gate(s) => Box::new(Gate::new(s, sample_rate)),
            Self::Compressor(s) => Box::new(Compressor::new(s, sample_rate)),
            Self::DeEsser(s) => Box::new(DeEsser::new(s, sample_rate)),
            Self::Limiter(s) => Box::new(Limiter::new(s, sample_rate)),
        }
    }

    /// One line saying what the effect does with its settings.
    pub fn summary(&self) -> String {
        match self {
            Self::Gain(s) => format!("gain {:+.1} dB", s.gain_db),
            Self::HighPass(s) => format!("high-pass {} Hz, {} dB/octave", s.frequency_hz, s.slope_db),
            Self::LowPass(s) => format!("low-pass {} Hz, {} dB/octave", s.frequency_hz, s.slope_db),
            Self::Eq(s) => {
                let bands: Vec<String> = s
                    .bands
                    .iter()
                    .filter(|band| band.enabled)
                    .map(|band| {
                        if band.kind.has_gain() {
                            format!("{} {} Hz {:+.1} dB", band.kind.name(), band.frequency_hz, band.gain_db)
                        } else {
                            format!("{} {} Hz", band.kind.name(), band.frequency_hz)
                        }
                    })
                    .collect();
                if bands.is_empty() {
                    "equalizer (no band)".to_owned()
                } else {
                    format!("equalizer: {}", bands.join(", "))
                }
            }
            Self::Isolate(s) => {
                let mut text = "voice isolation (DeepFilterNet 3)".to_owned();
                if s.max_reduction_db < 100.0 {
                    text += &format!(", noise at most -{} dB", s.max_reduction_db);
                }
                text
            }
            Self::Denoise(s) => {
                let mut text = "noise suppression (RNNoise)".to_owned();
                if s.max_reduction_db < 100.0 {
                    text += &format!(", at most -{} dB", s.max_reduction_db);
                }
                if s.gate_reduction_db > 0.0 {
                    text += &format!(", voice gate -{} dB", s.gate_reduction_db);
                }
                text
            }
            Self::Leveler(s) => format!(
                "automatic level: voice to {} dBFS, at most +{} / -{} dB",
                s.target_db, s.max_boost_db, s.max_cut_db
            ),
            Self::AutoTone(s) => format!("automatic tone: at most {} dB", s.max_change_db),
            Self::Gate(s) => format!(
                "gate under {} dBFS, ratio 1:{}, at most -{} dB, hold {} ms",
                s.threshold_db, s.ratio, s.max_reduction_db, s.hold_ms
            ),
            Self::Compressor(s) => format!(
                "compressor over {} dBFS, ratio {}:1, make-up {:+.1} dB",
                s.threshold_db, s.ratio, s.makeup_db
            ),
            Self::DeEsser(s) => format!(
                "de-esser above {} Hz, at most -{} dB",
                s.frequency_hz, s.max_reduction_db
            ),
            Self::Limiter(s) => format!("limiter at {} dBFS", s.ceiling_db),
        }
    }
}

impl Preset {
    /// The preset as the text of its file: the format explained at the top (as in the
    /// built-in presets), then the description and each effect, its settings left at their
    /// default left out. Written by hand: the `toml` crate only reads.
    pub fn to_toml(&self, name: &str) -> String {
        let mut text =
            format!("# Rigsapp audio preset \"{name}\", saved by Rigsapp (comments added here are not kept).\n");
        for line in format_help() {
            text += line;
            text.push('\n');
        }
        text += &format!("\ndescription = {}\n", crate::settings::quoted(&self.description));
        for effect in &self.effects {
            text += &format!("\n[[effect]]\ntype = \"{}\"\n", effect.kind());
            if !effect.enabled() {
                text += "enabled = false\n";
            }
            for spec in effect.specs() {
                if let (Some(value), Some(default)) = (effect.get(spec.key), effect.default_of(spec.key))
                    && value != default
                {
                    text += &format!("{} = {value}\n", spec.key);
                }
            }
            if let EffectSettings::Eq(eq) = effect {
                text += "bands = [\n";
                for band in &eq.bands {
                    text += &format!(
                        "    {{ type = \"{}\", frequency_hz = {}",
                        band.kind.name(),
                        band.frequency_hz
                    );
                    if band.gain_db != 0.0 {
                        text += &format!(", gain_db = {}", band.gain_db);
                    }
                    if band.q != std::f32::consts::FRAC_1_SQRT_2 {
                        text += &format!(", q = {}", band.q);
                    }
                    if !band.enabled {
                        text += ", enabled = false";
                    }
                    text += " },\n";
                }
                text += "]\n";
            }
        }
        text
    }

    /// Reads a preset from TOML text (the ranges are checked by `validate`).
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|error| error.to_string().trim_end().to_owned())
    }

    pub fn validate(&self, sample_rate: f32) -> Result<(), String> {
        if self.effects.len() > MAX_EFFECTS {
            return Err(format!("at most {MAX_EFFECTS} effects (got {})", self.effects.len()));
        }
        for (index, effect) in self.effects.iter().enumerate() {
            effect
                .validate(sample_rate)
                .map_err(|message| format!("effect {} ({}): {message}", index + 1, effect.kind()))?;
        }
        if let Some(disguise) = &self.disguise {
            disguise.validate()?;
        }
        Ok(())
    }
}

/// The lines explaining the format at the top of the first built-in preset, after its title.
fn format_help() -> impl Iterator<Item = &'static str> {
    BUILTIN_PRESETS[0]
        .1
        .lines()
        .take_while(|line| line.starts_with('#'))
        .skip(1)
}

/// Where a preset was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Embedded in Rigsapp, with its text.
    BuiltIn(&'static str),
    /// In the user's preset folder.
    User(PathBuf),
    /// A file named directly.
    File(PathBuf),
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BuiltIn(_) => f.write_str("built-in"),
            Self::User(path) | Self::File(path) => write!(f, "{}", path.display()),
        }
    }
}

/// A preset found by name, not read yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetSource {
    pub name: String,
    pub origin: Origin,
}

impl PresetSource {
    pub fn is_builtin(&self) -> bool {
        matches!(self.origin, Origin::BuiltIn(_))
    }

    /// The preset's TOML text (read from its file, for the user's presets).
    pub fn text(&self) -> Result<String, Error> {
        match &self.origin {
            Origin::BuiltIn(text) => Ok((*text).to_owned()),
            Origin::User(path) | Origin::File(path) => read_text(path),
        }
    }

    /// Reads, parses and checks the preset for `sample_rate`.
    pub fn load(&self, sample_rate: f32) -> Result<Preset, Error> {
        let fail = |message: String| Error::Preset(format!("preset \"{}\" ({}): {message}", self.name, self.origin));
        let preset = Preset::parse(&self.text()?).map_err(fail)?;
        preset.validate(sample_rate).map_err(fail)?;
        Ok(preset)
    }
}

/// `%APPDATA%\Rigsapp\audio\presets`, where the user's presets live.
pub fn user_preset_dir() -> Option<PathBuf> {
    rigsapp_core::user_folders::var("APPDATA")
        .map(|dir| PathBuf::from(dir).join("Rigsapp").join("audio").join("presets"))
}

/// Finds a preset by name (the user's first, then the built-in ones) or by file path (anything
/// ending in `.toml` or containing a path separator).
pub fn find_preset(query: &str, user_dir: Option<&Path>) -> Result<PresetSource, Error> {
    if query.ends_with(".toml") || query.contains(['/', '\\']) {
        let path = PathBuf::from(query);
        if !path.is_file() {
            return Err(Error::Preset(format!("no preset file {}", path.display())));
        }
        let name = path
            .file_stem()
            .map_or_else(|| query.to_owned(), |stem| stem.to_string_lossy().into_owned());
        return Ok(PresetSource {
            name,
            origin: Origin::File(path),
        });
    }
    let presets = list_presets(user_dir)?;
    if let Some(preset) = presets.iter().find(|preset| preset.name.eq_ignore_ascii_case(query)) {
        return Ok(preset.clone());
    }
    let names: Vec<&str> = presets.iter().map(|preset| preset.name.as_str()).collect();
    Err(Error::Preset(format!(
        "no preset named \"{query}\" (presets: {})",
        names.join(", ")
    )))
}

/// Every preset: the built-in ones (unless the user has one of the same name), then the user's.
pub fn list_presets(user_dir: Option<&Path>) -> Result<Vec<PresetSource>, Error> {
    let mut user = Vec::new();
    if let Some(dir) = user_dir.filter(|dir| dir.is_dir()) {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("toml"))
                && path.is_file()
            {
                let name = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                user.push(PresetSource {
                    name,
                    origin: Origin::User(path),
                });
            }
        }
    }
    user.sort_by_key(|preset| preset.name.to_lowercase());
    let mut presets: Vec<PresetSource> = BUILTIN_PRESETS
        .iter()
        .filter(|(name, _)| !user.iter().any(|preset| preset.name.eq_ignore_ascii_case(name)))
        .map(|(name, text)| PresetSource {
            name: (*name).to_owned(),
            origin: Origin::BuiltIn(text),
        })
        .collect();
    presets.extend(user);
    Ok(presets)
}

/// Most characters in a preset's name.
pub const MAX_NAME_CHARS: usize = 40;

/// Checks a name for a new preset: it is its file's name, so letters, digits, spaces, - and _
/// only, `MAX_NAME_CHARS` at most, and not a name Windows reserves for devices (`CON`, `COM1`…).
pub fn check_name(name: &str) -> Result<(), Error> {
    let invalid = |why: &str| Err(Error::Preset(format!("invalid preset name \"{name}\": {why}")));
    if name.trim().is_empty() {
        return invalid("it is empty");
    }
    if name.trim() != name {
        return invalid("it starts or ends with a space");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return invalid(&format!("{MAX_NAME_CHARS} characters at most"));
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
    {
        return invalid("use letters, digits, spaces, - and _");
    }
    let upper = name.to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&upper.as_str())
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        return invalid("Windows keeps this name for a device");
    }
    Ok(())
}

/// Saves `preset` as the user's preset `name` (in `user_dir`, replacing the file if there is
/// one): written to a temporary file, then renamed over it, so the file is never half written.
/// A built-in preset's name makes the user's own version of it, which replaces it.
pub fn save_preset(name: &str, preset: &Preset, user_dir: &Path) -> Result<PathBuf, Error> {
    check_name(name)?;
    fs::create_dir_all(user_dir)?;
    let path = user_dir.join(format!("{name}.toml"));
    write_file(&path, &preset.to_toml(name))?;
    Ok(path)
}

/// Saves `preset` in its own file, where it was found.
pub fn save_preset_file(path: &Path, name: &str, preset: &Preset) -> Result<(), Error> {
    write_file(path, &preset.to_toml(name))
}

fn write_file(path: &Path, text: &str) -> Result<(), Error> {
    Ok(storage::atomic(path, text.as_bytes())?)
}

/// Saves `preset` as a new preset `name` in the user's folder: refused if a preset of that name
/// exists (a built-in one too: use [`save_preset`] to make one's own version).
pub fn create_preset(name: &str, preset: &Preset, user_dir: &Path) -> Result<PathBuf, Error> {
    check_name(name)?;
    if let Some(existing) = list_presets(Some(user_dir))?
        .iter()
        .find(|existing| existing.name.to_lowercase() == name.to_lowercase())
    {
        return Err(Error::Preset(format!(
            "a preset named \"{}\" exists: choose another name",
            existing.name
        )));
    }
    save_preset(name, preset, user_dir)
}

/// Deletes the user's preset `name` (their own version of a built-in one: the built-in one is
/// back). Built-in presets cannot be deleted.
pub fn delete_preset(name: &str, user_dir: &Path) -> Result<(), Error> {
    let source = find_preset(name, Some(user_dir))?;
    match &source.origin {
        Origin::User(path) => Ok(fs::remove_file(path)?),
        Origin::BuiltIn(_) => Err(Error::Preset(format!(
            "\"{}\" is one of Rigsapp's presets: it cannot be deleted",
            source.name
        ))),
        Origin::File(path) => Err(Error::Preset(format!(
            "{} is not in the preset folder: delete it yourself",
            path.display()
        ))),
    }
}

/// Whether Rigsapp has a built-in preset `name`.
pub fn is_builtin_name(name: &str) -> bool {
    BUILTIN_PRESETS
        .iter()
        .any(|(builtin, _)| builtin.eq_ignore_ascii_case(name))
}

/// Writes `source` into the user's folder as the preset `name`, to edit it there. Refuses an
/// existing file.
pub fn copy_preset(source: &PresetSource, name: &str, user_dir: &Path) -> Result<PathBuf, Error> {
    check_name(name)?;
    let text = source.text()?;
    fs::create_dir_all(user_dir)?;
    let path = user_dir.join(format!("{name}.toml"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                Error::Preset(format!("{} already exists: choose another name", path.display()))
            } else {
                Error::Io(error)
            }
        })?;
    file.write_all(text.as_bytes())?;
    Ok(path)
}

/// Reads a preset file as UTF-8 (a byte order mark is accepted; UTF-16, which some Windows
/// editors and PowerShell's `>` write, is refused with a hint).
fn read_text(path: &Path) -> Result<String, Error> {
    let bytes = fs::read(path).map_err(|error| Error::Preset(format!("cannot read {}: {error}", path.display())))?;
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err(Error::Preset(format!(
            "{} is saved as UTF-16: save it as UTF-8",
            path.display()
        )));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    String::from_utf8(bytes.to_vec()).map_err(|_| Error::Preset(format!("{} is not UTF-8 text", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    #[test]
    fn builtin_presets_load() {
        for (name, _) in BUILTIN_PRESETS {
            let source = find_preset(name, None).unwrap();
            assert!(source.is_builtin());
            let preset = source.load(RATE).unwrap();
            assert!(!preset.description.is_empty(), "{name}");
        }
        assert!(find_preset(DEFAULT_PRESET, None).is_ok());
    }

    #[test]
    fn the_delay_is_known_without_building_the_effect() {
        let mut effects = find_preset("voice-clean", None).unwrap().load(RATE).unwrap().effects;
        effects.push(EffectSettings::Limiter(LimiterSettings {
            lookahead_ms: 0.01,
            ..LimiterSettings::default()
        }));
        for settings in &effects {
            assert_eq!(
                settings.latency(RATE),
                settings.build(RATE).latency(),
                "{}",
                settings.kind()
            );
        }
    }

    #[test]
    fn written_presets_read_back_the_same() {
        let mut presets: Vec<Preset> = BUILTIN_PRESETS
            .iter()
            .map(|(name, _)| find_preset(name, None).unwrap().load(RATE).unwrap())
            .collect();
        let mut odd = presets[0].clone();
        odd.description = "Quotes \" and \\ back\nslash, été\u{1}".to_owned();
        odd.effects[1].set_enabled(false);
        odd.effects[3].set("target_db", -27.3, RATE).unwrap();
        if let EffectSettings::Eq(eq) = &mut odd.effects[5] {
            eq.bands[0].enabled = false;
            eq.bands[1].q = 0.33;
        }
        presets.push(odd);
        for preset in &presets {
            let text = preset.to_toml("test");
            assert_eq!(&Preset::parse(&text).unwrap(), preset, "{text}");
        }
        // Defaults are left out; the format is explained at the top.
        let text = presets[0].to_toml("voice-clean");
        assert!(text.starts_with("# Rigsapp audio preset \"voice-clean\", saved by Rigsapp"));
        assert!(text.contains("#   limiter     ceiling_db [-1]"), "{text}");
        assert!(!text.contains("ceiling_db = -1"), "{text}");
        assert!(text.contains("[[effect]]\ntype = \"leveler\"\n\n[[effect]]"), "{text}");
    }

    #[test]
    fn settings_are_set_by_key_rounded_and_checked() {
        let mut gate = EffectSettings::new("gate").unwrap();
        gate.set("threshold_db", -42.26, RATE).unwrap();
        assert_eq!(gate.get("threshold_db"), Some(-42.5));
        assert!(
            gate.set("threshold_db", 3.0, RATE)
                .unwrap_err()
                .contains("between -100 and 0")
        );
        assert!(gate.set("thresold", 3.0, RATE).is_err());
        assert_eq!(gate.get("threshold_db"), Some(-42.5), "unchanged when refused");
        assert_eq!(gate.default_of("threshold_db"), Some(-50.0));
        let mut pass = EffectSettings::new("high-pass").unwrap();
        pass.set("slope_db", 30.0, RATE).unwrap();
        assert_eq!(pass.get("slope_db"), Some(36.0), "to the nearest step of 12");
        assert!(pass.set("frequency_hz", 30_000.0, RATE).is_err());
        for kind in EffectSettings::KINDS {
            let effect = EffectSettings::new(kind).unwrap();
            assert_eq!(effect.kind(), kind);
            for spec in effect.specs() {
                let value = effect.get(spec.key).unwrap();
                assert!((spec.min..=spec.max).contains(&value), "{kind} {}", spec.key);
                assert!(!spec.log || spec.min > 0.0, "{kind} {}", spec.key);
            }
            // An interface always shows the main ones: one to three (the equalizer's are its
            // bands' gains).
            let main = effect.specs().iter().filter(|spec| spec.main).count();
            assert!(
                effect.specs().is_empty() || (1..=3).contains(&main),
                "{kind}: {main} main"
            );
        }
        assert!(
            crate::dsp::EqBand::SPECS
                .iter()
                .any(|spec| spec.main && spec.key == "gain_db")
        );
    }

    #[test]
    fn names_of_new_presets_are_checked() {
        for good in ["Ma voix", "jeu-2", "été_soir"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        for bad in ["", " voix", "voix ", "a/b", "a.b", "con", "COM1", &"x".repeat(41)] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn presets_are_saved_created_and_deleted() {
        let dir = std::env::temp_dir().join(format!("rigsapp-presets-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut preset = find_preset("voice-clean", None).unwrap().load(RATE).unwrap();
        preset.description = "mine".to_owned();
        // Its own version of a built-in one replaces it…
        assert!(create_preset("voice-clean", &preset, &dir).is_err());
        save_preset("voice-clean", &preset, &dir).unwrap();
        assert_eq!(
            find_preset("voice-clean", Some(&dir)).unwrap().load(RATE).unwrap(),
            preset
        );
        // …until deleted: the built-in one is back.
        delete_preset("voice-clean", &dir).unwrap();
        assert!(find_preset("voice-clean", Some(&dir)).unwrap().is_builtin());
        assert!(delete_preset("voice-clean", &dir).is_err());
        create_preset("Ma voix", &preset, &dir).unwrap();
        assert!(create_preset("ma VOIX", &preset, &dir).is_err());
        assert!(!dir.join("Ma voix.toml.tmp").exists());
        delete_preset("ma voix", &dir).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn settings_left_out_take_their_defaults() {
        let preset =
            Preset::parse("[[effect]]\ntype = \"gate\"\nthreshold_db = -60\n\n[[effect]]\ntype = \"limiter\"\n")
                .unwrap();
        assert_eq!(
            preset.effects,
            vec![
                EffectSettings::Gate(GateSettings {
                    threshold_db: -60.0,
                    ..GateSettings::default()
                }),
                EffectSettings::Limiter(LimiterSettings::default()),
            ]
        );
        assert!(Preset::parse("").unwrap().effects.is_empty());
    }

    #[test]
    fn rejects_typos_and_out_of_range_settings() {
        let error = Preset::parse("[[effect]]\ntype = \"gate\"\nthreshhold_db = -60\n").unwrap_err();
        assert!(error.contains("threshhold_db"), "{error}");
        let error = Preset::parse("[[effect]]\ntype = \"reverb\"\n").unwrap_err();
        assert!(error.contains("reverb"), "{error}");
        let error = Preset::parse("descripton = \"x\"\n").unwrap_err();
        assert!(error.contains("descripton"), "{error}");
        let preset =
            Preset::parse("[[effect]]\ntype = \"limiter\"\n\n[[effect]]\ntype = \"gate\"\nratio = 0.5\n").unwrap();
        assert_eq!(
            preset.validate(RATE).unwrap_err(),
            "effect 2 (gate): ratio must be between 1 and 100 (got 0.5)"
        );
        let bands = "[[effect]]\ntype = \"eq\"\nbands = [{ type = \"peak\", frequency_hz = 1000, gain = 3 }]\n";
        assert!(Preset::parse(bands).unwrap_err().contains("gain"));
    }

    #[test]
    fn user_presets_replace_builtin_ones_and_files_load_directly() {
        let dir = std::env::temp_dir().join(format!("rigsapp-presets-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let source = find_preset("raw", None).unwrap();
        let path = copy_preset(&source, "mine", &dir).unwrap();
        assert!(copy_preset(&source, "mine", &dir).is_err());
        assert!(copy_preset(&source, "bad/name", &dir).is_err());
        fs::write(dir.join("voice-clean.toml"), "\u{feff}description = \"my own\"\n").unwrap();
        fs::write(dir.join("utf16.toml"), [0xFF, 0xFE, b'd', 0]).unwrap();

        let names: Vec<(String, bool)> = list_presets(Some(&dir))
            .unwrap()
            .into_iter()
            .map(|preset| (preset.name.clone(), preset.is_builtin()))
            .collect();
        assert_eq!(
            names,
            [
                ("broadcast".to_owned(), true),
                ("raw".to_owned(), true),
                ("mine".to_owned(), false),
                ("utf16".to_owned(), false),
                ("voice-clean".to_owned(), false),
            ]
        );
        let mine = find_preset("voice-clean", Some(&dir)).unwrap();
        assert_eq!(mine.load(RATE).unwrap().description, "my own");
        let error = find_preset("utf16", Some(&dir)).unwrap().load(RATE).unwrap_err();
        assert!(error.to_string().contains("UTF-16"), "{error}");
        let by_path = find_preset(path.to_str().unwrap(), None).unwrap();
        assert_eq!((by_path.name.as_str(), by_path.origin), ("mine", Origin::File(path)));
        assert!(
            find_preset("nothing", Some(&dir))
                .unwrap_err()
                .to_string()
                .contains("mine")
        );
        assert!(find_preset("missing.toml", None).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
