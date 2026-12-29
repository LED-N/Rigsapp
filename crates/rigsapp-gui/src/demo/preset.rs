//! The demo's presets, effect by effect, edited as the service would: Rigsapp's own (a made-up
//! voice-clean, broadcast and raw) and the user's (an edited one of Rigsapp's, or one saved under
//! a new name). Nothing is saved: they last as long as the window.

use std::f32::consts::FRAC_1_SQRT_2;

use rigsapp_ipc::{Band, EffectDetails, PresetDetails, PresetEdit, PresetInfo, Setting};

/// The highest frequency at 48 kHz, as the service has it.
const MAX_HZ: f32 = 21_600.0;
const MAX_BANDS: usize = 16;
pub const BUILTIN: [&str; 3] = ["broadcast", "raw", "voice-clean"];

/// A setting as the service describes it: key, unit, minimum, maximum, step, moves in ratios,
/// default.
type Spec = (&'static str, &'static str, f32, f32, f32, bool, f32);

#[rustfmt::skip]
fn specs(kind: &str) -> &'static [Spec] {
    match kind {
        "high-pass" => &[("frequency_hz", "hz", 10.0, MAX_HZ, 1.0, true, 80.0),
            ("slope_db", "db-per-octave", 12.0, 48.0, 12.0, false, 24.0)],
        "low-pass" => &[("frequency_hz", "hz", 10.0, MAX_HZ, 1.0, true, 16_000.0),
            ("slope_db", "db-per-octave", 12.0, 48.0, 12.0, false, 24.0)],
        "isolate" => &[("max_reduction_db", "db", 0.0, 100.0, 1.0, false, 100.0)],
        "denoise" => &[("max_reduction_db", "db", 0.0, 100.0, 1.0, false, 100.0),
            ("gate_reduction_db", "db", 0.0, 100.0, 1.0, false, 0.0),
            ("gate_threshold", "probability", 0.0, 1.0, 0.01, false, 0.15),
            ("gate_hold_ms", "ms", 0.0, 2000.0, 10.0, false, 200.0),
            ("gate_release_ms", "ms", 1.0, 5000.0, 1.0, true, 100.0)],
        "leveler" => &[("target_db", "dbfs", -60.0, 0.0, 0.5, false, -30.0),
            ("max_boost_db", "db", 0.0, 40.0, 0.5, false, 30.0),
            ("max_cut_db", "db", 0.0, 40.0, 0.5, false, 15.0),
            ("memory_s", "seconds", 1.0, 120.0, 0.5, true, 20.0),
            ("voice_floor_db", "dbfs", -100.0, -20.0, 1.0, false, -70.0),
            ("voice_range_db", "db", 3.0, 60.0, 1.0, false, 15.0)],
        "auto-tone" => &[("max_change_db", "db", 0.0, 12.0, 0.5, false, 6.0)],
        "gate" => &[("threshold_db", "dbfs", -100.0, 0.0, 0.5, false, -50.0),
            ("ratio", "ratio", 1.0, 100.0, 0.1, true, 3.0),
            ("max_reduction_db", "db", 0.0, 100.0, 0.5, false, 20.0),
            ("attack_ms", "ms", 0.1, 500.0, 0.1, true, 2.0),
            ("hold_ms", "ms", 0.0, 2000.0, 10.0, false, 150.0),
            ("release_ms", "ms", 1.0, 5000.0, 1.0, true, 150.0)],
        "compressor" => &[("threshold_db", "dbfs", -80.0, 0.0, 0.5, false, -24.0),
            ("ratio", "ratio", 1.0, 50.0, 0.1, true, 3.0),
            ("knee_db", "db", 0.0, 24.0, 0.5, false, 6.0),
            ("attack_ms", "ms", 0.05, 500.0, 0.05, true, 5.0),
            ("release_ms", "ms", 1.0, 5000.0, 1.0, true, 120.0),
            ("makeup_db", "db", -20.0, 40.0, 0.5, false, 0.0)],
        "de-esser" => &[("frequency_hz", "hz", 2000.0, MAX_HZ, 10.0, true, 6500.0),
            ("threshold_db", "db", -40.0, 0.0, 0.5, false, -10.0),
            ("max_reduction_db", "db", 0.0, 40.0, 0.5, false, 6.0)],
        "limiter" => &[("ceiling_db", "dbfs", -30.0, 0.0, 0.1, false, -1.0),
            ("lookahead_ms", "ms", 0.1, 20.0, 0.1, true, 5.0),
            ("release_ms", "ms", 1.0, 2000.0, 1.0, true, 60.0)],
        "gain" => &[("gain_db", "db", -40.0, 40.0, 0.1, false, 0.0)],
        _ => &[],
    }
}

#[rustfmt::skip]
const BAND_SPECS: [Spec; 3] = [
    ("frequency_hz", "hz", 10.0, MAX_HZ, 1.0, true, 1000.0),
    ("gain_db", "db", -30.0, 30.0, 0.1, false, 0.0),
    ("q", "q", 0.1, 20.0, 0.01, true, FRAC_1_SQRT_2),
];

/// The settings each effect shows first, as the service marks them (`main`).
fn is_main(kind: &str, key: &str) -> bool {
    matches!(
        (kind, key),
        ("high-pass" | "low-pass" | "de-esser", "frequency_hz")
            | ("isolate", "max_reduction_db")
            | ("denoise", "max_reduction_db" | "gate_threshold")
            | ("leveler", "target_db")
            | ("auto-tone", "max_change_db")
            | ("gate", "threshold_db")
            | ("compressor", "threshold_db" | "ratio" | "makeup_db")
            | ("de-esser", "max_reduction_db")
            | ("limiter", "ceiling_db")
            | ("gain", "gain_db")
    )
}

fn setting(spec: &Spec, value: f32, main: bool) -> Setting {
    let (key, unit, min, max, step, log, default) = *spec;
    Setting {
        key: key.into(),
        value,
        default,
        min,
        max,
        step,
        unit: unit.into(),
        log,
        main,
    }
}

fn effect(kind: &str, values: &[(&str, f32)]) -> EffectDetails {
    EffectDetails {
        kind: kind.into(),
        on: true,
        settings: specs(kind)
            .iter()
            .map(|spec| {
                let value = values
                    .iter()
                    .find(|(key, _)| *key == spec.0)
                    .map_or(spec.6, |(_, value)| *value);
                setting(spec, value, is_main(kind, spec.0))
            })
            .collect(),
        bands: Vec::new(),
    }
}

/// A band of the equalizer: the gain only for the shapes that have one; no default place (the
/// default frequency is where it is), as the service says. Its main setting: its gain, or its
/// frequency for a shape without a gain.
fn band(kind: &str, frequency: f32, gain: f32, q: f32) -> Band {
    let has_gain = matches!(kind, "peak" | "low-shelf" | "high-shelf");
    Band {
        kind: kind.into(),
        on: true,
        settings: BAND_SPECS
            .iter()
            .filter(|spec| has_gain || spec.0 != "gain_db")
            .map(|spec| {
                let value = match spec.0 {
                    "frequency_hz" => frequency,
                    "gain_db" => gain,
                    _ => q,
                };
                let main = if has_gain {
                    spec.0 == "gain_db"
                } else {
                    spec.0 == "frequency_hz"
                };
                let mut setting = setting(spec, value, main);
                if setting.key == "frequency_hz" {
                    setting.default = frequency;
                }
                setting
            })
            .collect(),
    }
}

/// The noise removal of the presets: how far the noise is turned down, and the pauses.
fn noise(max_reduction_db: f32) -> [(&'static str, f32); 4] {
    [
        ("max_reduction_db", max_reduction_db),
        ("gate_reduction_db", 24.0),
        ("gate_hold_ms", 400.0),
        ("gate_release_ms", 250.0),
    ]
}

/// One of Rigsapp's own presets, as the demo has it.
pub fn builtin(name: &str) -> PresetDetails {
    let (description, effects) = match name {
        "raw" => ("The microphone as it is: no processing.", Vec::new()),
        "broadcast" => (
            "A fuller, radio-like voice, more compressed.",
            vec![
                effect("high-pass", &[("frequency_hz", 60.0), ("slope_db", 12.0)]),
                effect("isolate", &[]),
                effect("denoise", &noise(50.0)),
                effect("leveler", &[]),
                effect("auto-tone", &[]),
                EffectDetails {
                    bands: vec![
                        band("peak", 110.0, 4.0, 0.8),
                        band("peak", 450.0, -2.0, 0.9),
                        band("high-shelf", 3000.0, 4.0, FRAC_1_SQRT_2),
                    ],
                    ..effect("eq", &[])
                },
                effect(
                    "compressor",
                    &[
                        ("threshold_db", -26.0),
                        ("ratio", 4.0),
                        ("knee_db", 10.0),
                        ("attack_ms", 5.0),
                        ("release_ms", 150.0),
                        ("makeup_db", 11.0),
                    ],
                ),
                effect("de-esser", &[("threshold_db", -8.0), ("max_reduction_db", 6.0)]),
                effect("limiter", &[("ceiling_db", -3.0)]),
            ],
        ),
        _ => (
            "A clean voice for voice chat: noise removed, level evened out.",
            vec![
                effect("high-pass", &[("frequency_hz", 70.0), ("slope_db", 12.0)]),
                effect("isolate", &[]),
                effect("denoise", &noise(40.0)),
                effect("leveler", &[]),
                effect("auto-tone", &[]),
                EffectDetails {
                    bands: vec![
                        band("peak", 110.0, 0.0, 0.8),
                        band("high-shelf", 3000.0, 4.0, FRAC_1_SQRT_2),
                    ],
                    ..effect("eq", &[])
                },
                effect(
                    "compressor",
                    &[
                        ("threshold_db", -14.0),
                        ("ratio", 4.0),
                        ("knee_db", 12.0),
                        ("attack_ms", 8.0),
                        ("release_ms", 250.0),
                        ("makeup_db", 2.0),
                    ],
                ),
                effect("de-esser", &[("threshold_db", -3.0), ("max_reduction_db", 3.0)]),
                effect("limiter", &[("ceiling_db", -6.0)]),
            ],
        ),
    };
    PresetDetails {
        name: name.into(),
        description: description.into(),
        builtin: true,
        replaces_builtin: false,
        effects,
        revision: 0,
    }
}

pub fn is_builtin(name: &str) -> bool {
    BUILTIN.iter().any(|builtin| builtin.eq_ignore_ascii_case(name))
}

/// After a change, as the service says it: Rigsapp's own again when its settings are Rigsapp's,
/// otherwise the user's (their own version of one of Rigsapp's, or a preset of theirs).
pub fn mark(details: &mut PresetDetails) {
    let original = is_builtin(&details.name) && details.effects == builtin(&details.name).effects;
    details.builtin = original;
    details.replaces_builtin = !original && is_builtin(&details.name);
}

/// The preset `name`: the user's own if there is one, else Rigsapp's.
pub fn current(own: &[PresetDetails], name: &str) -> PresetDetails {
    own.iter()
        .find(|preset| preset.name.eq_ignore_ascii_case(name))
        .cloned()
        .unwrap_or_else(|| builtin(name))
}

/// Every preset, as the service lists them: the user's replace Rigsapp's of the same name.
pub fn list(own: &[PresetDetails]) -> Vec<PresetInfo> {
    let mut list: Vec<PresetInfo> = BUILTIN
        .iter()
        .map(|name| builtin(name))
        .filter(|preset| !own.iter().any(|mine| mine.name.eq_ignore_ascii_case(&preset.name)))
        .chain(own.iter().cloned())
        .map(|preset| PresetInfo {
            name: preset.name,
            description: preset.description,
            builtin: preset.builtin,
        })
        .collect();
    list.sort_by_key(|preset| preset.name.to_lowercase());
    list
}

fn effect_mut(preset: &mut PresetDetails, index: usize) -> Result<&mut EffectDetails, String> {
    let count = preset.effects.len();
    preset
        .effects
        .get_mut(index)
        .ok_or_else(|| format!("no effect {} (the preset has {count})", index + 1))
}

fn eq_mut(preset: &mut PresetDetails, index: usize) -> Result<&mut EffectDetails, String> {
    let effect = effect_mut(preset, index)?;
    if effect.kind == "eq" {
        Ok(effect)
    } else {
        Err(format!("effect {} is a {}, not an equalizer", index + 1, effect.kind))
    }
}

fn band_mut(preset: &mut PresetDetails, effect: usize, index: usize) -> Result<&mut Band, String> {
    eq_mut(preset, effect)?
        .bands
        .get_mut(index)
        .ok_or_else(|| format!("no band {}", index + 1))
}

fn set(settings: &mut [Setting], key: &str, value: f32) -> Result<(), String> {
    let setting = settings
        .iter_mut()
        .find(|setting| setting.key == key)
        .ok_or_else(|| format!("no setting {key}"))?;
    setting.value = ((value / setting.step).round() * setting.step).clamp(setting.min, setting.max);
    Ok(())
}

fn value_of(band: &Band, key: &str) -> Option<f32> {
    band.settings
        .iter()
        .find(|setting| setting.key == key)
        .map(|setting| setting.value)
}

/// Makes `edit` to `preset` as the service would: whether it changed anything.
pub fn edit(preset: &mut PresetDetails, edit: &PresetEdit) -> Result<bool, String> {
    let before = preset.clone();
    match edit {
        PresetEdit::EffectOn { effect, on } => effect_mut(preset, *effect)?.on = *on,
        PresetEdit::Setting { effect, key, value } => set(&mut effect_mut(preset, *effect)?.settings, key, *value)?,
        PresetEdit::ResetEffect { effect } => {
            let effect = effect_mut(preset, *effect)?;
            for band in &mut effect.bands {
                set(&mut band.settings, "gain_db", 0.0).ok();
            }
            for setting in &mut effect.settings {
                setting.value = setting.default;
            }
        }
        PresetEdit::BandOn { effect, band, on } => band_mut(preset, *effect, *band)?.on = *on,
        PresetEdit::BandKind {
            effect,
            band: index,
            kind,
        } => {
            let shown = band_mut(preset, *effect, *index)?;
            let on = shown.on;
            *shown = band(
                kind,
                value_of(shown, "frequency_hz").unwrap_or(1000.0),
                value_of(shown, "gain_db").unwrap_or(0.0),
                value_of(shown, "q").unwrap_or(FRAC_1_SQRT_2),
            );
            shown.on = on;
        }
        PresetEdit::BandSetting {
            effect,
            band,
            key,
            value,
        } => {
            let band = band_mut(preset, *effect, *band)?;
            set(&mut band.settings, key, *value)?;
            if let Some(frequency) = band.settings.iter_mut().find(|setting| setting.key == "frequency_hz") {
                frequency.default = frequency.value;
            }
        }
        PresetEdit::AddBand { effect } => {
            let effect = eq_mut(preset, *effect)?;
            if effect.bands.len() >= MAX_BANDS {
                return Err(format!("at most {MAX_BANDS} bands"));
            }
            effect.bands.push(band("peak", 1000.0, 0.0, FRAC_1_SQRT_2));
        }
        PresetEdit::RemoveBand { effect, band } => {
            let effect = eq_mut(preset, *effect)?;
            if *band >= effect.bands.len() {
                return Err(format!("no band {}", band + 1));
            }
            effect.bands.remove(*band);
        }
        PresetEdit::RestoreOriginal => {
            if !is_builtin(&preset.name) {
                return Err("this preset is not one of Rigsapp's: there is no original to go back to".into());
            }
            let effects = builtin(&preset.name).effects;
            preset.effects = effects;
        }
        PresetEdit::Unknown => return Err("unknown change".into()),
    }
    Ok(*preset != before)
}
