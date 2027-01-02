//! The microphone page in plain words: the voices to choose from (the presets), the few sliders
//! that adjust one (each moves the settings of the effects behind it), and what the others hear.

use std::time::{Duration, Instant};

use rigsapp_audio::calibration;
use rigsapp_ipc::{Band, EffectDetails, PresetDetails, PresetEdit, PresetInfo};

use crate::{VoiceChoice, VoiceDial};

/// The voices, in the order the page shows them: Rigsapp's own around the one made for the user,
/// then the user's. Of several calibrations, the page shows the one in use or the latest
/// (`shown`); the others stay in the list of the advanced settings.
pub fn voices(presets: &[PresetInfo], chosen: Option<&str>) -> Vec<VoiceChoice> {
    let is_chosen = |name: &str| chosen.is_some_and(|chosen| chosen.eq_ignore_ascii_case(name));
    let mut made: Vec<(u64, &str)> = presets
        .iter()
        .filter_map(|preset| made_at(&preset.name).map(|at| (at, preset.name.as_str())))
        .collect();
    made.sort_unstable();
    let shown_made = made
        .iter()
        .find(|(_, name)| is_chosen(name))
        .or(made.last())
        .map(|(_, name)| *name);

    let mut voices = Vec::new();
    let mut places = 0;
    let mut push = |name: &str, kind: &str, number: usize, shown: bool| {
        voices.push(VoiceChoice {
            name: name.into(),
            kind: kind.into(),
            number: i32::try_from(number).unwrap_or(0),
            place: if shown { places } else { -1 },
            chosen: !name.is_empty() && is_chosen(name),
            outdated: presets
                .iter()
                .any(|preset| preset.name == name && calibration::is_outdated(&preset.description)),
        });
        places += i32::from(shown);
    };
    let known = |wanted: &str| presets.iter().find(|preset| preset.name.eq_ignore_ascii_case(wanted));
    for (wanted, kind) in [("voice-clean", "natural"), ("broadcast", "radio")] {
        if let Some(preset) = known(wanted) {
            push(&preset.name, kind, 0, true);
        }
    }
    if made.is_empty() {
        // Not made yet: choosing it starts the measure.
        push("", "made", 0, true);
    }
    for (index, (_, name)) in made.iter().enumerate() {
        let number = if made.len() > 1 { index + 1 } else { 0 };
        push(name, "made", number, shown_made == Some(*name));
    }
    if let Some(preset) = known("raw") {
        push(&preset.name, "raw", 0, true);
    }
    for preset in presets {
        let ours = ["voice-clean", "broadcast", "raw"]
            .iter()
            .any(|name| preset.name.eq_ignore_ascii_case(name));
        if !ours && made_at(&preset.name).is_none() {
            push(&preset.name, "own", 0, true);
        }
    }
    voices
}

/// The voice a preset is, by its name alone.
pub fn named(preset: &str) -> VoiceChoice {
    let info = PresetInfo {
        name: preset.to_owned(),
        description: String::new(),
        builtin: false,
    };
    voices(&[info], Some(preset))
        .into_iter()
        .find(|voice| voice.chosen)
        .unwrap_or_default()
}

fn made_at(name: &str) -> Option<u64> {
    name.strip_prefix(calibration::NAME_PREFIX)?.parse().ok()
}

/// A slider of the page: what it moves in the preset, and between which values (its ends).
struct Dial {
    kind: &'static str,
    low: f32,
    high: f32,
    find: fn(&PresetDetails) -> Option<Target>,
}

/// Where a slider's setting is: its effect, its band in an equalizer, its key.
#[derive(Clone, Copy)]
struct Target {
    effect: usize,
    band: Option<usize>,
    key: &'static str,
}

const DIALS: [Dial; 5] = [
    Dial {
        kind: "volume",
        low: -4.0,
        high: 20.0,
        find: |details| setting(details, "compressor", "makeup_db").or_else(|| setting(details, "gain", "gain_db")),
    },
    Dial {
        kind: "noise",
        low: 0.0,
        high: 60.0,
        find: |details| setting(details, "denoise", "max_reduction_db"),
    },
    Dial {
        kind: "bass",
        low: -6.0,
        high: 12.0,
        find: |details| tone(details, 60.0..300.0, false),
    },
    Dial {
        kind: "clarity",
        low: -4.0,
        high: 12.0,
        find: |details| tone(details, 2000.0..7000.0, true),
    },
    Dial {
        kind: "sibilance",
        low: 0.0,
        high: 12.0,
        find: |details| setting(details, "de-esser", "max_reduction_db"),
    },
];

/// How far the sound drops between two sentences, next to how far the noise does: the two
/// settings of the noise removal its slider moves together (24 dB and 40 dB in voice-clean).
const BETWEEN_SENTENCES: f32 = 0.6;

/// The voice isolation goes with them: as far as it can from this reduction on (that of
/// voice-clean), no further than the noise is lowered under it.
const ISOLATED_FROM_DB: f32 = 40.0;
const ISOLATED_DB: f32 = 100.0;

fn setting(details: &PresetDetails, kind: &str, key: &'static str) -> Option<Target> {
    let effect = details
        .effects
        .iter()
        .position(|effect| effect.kind == kind && effect.settings.iter().any(|setting| setting.key == key))?;
    Some(Target {
        effect,
        band: None,
        key,
    })
}

/// The equalizer's band that sets the tone within `range` (Hz): a shelf first when `shelf`
/// (everything above it), otherwise the lowest.
fn tone(details: &PresetDetails, range: std::ops::Range<f32>, shelf: bool) -> Option<Target> {
    let effect = details.effects.iter().position(|effect| effect.kind == "eq")?;
    let bands = details.effects[effect].bands.iter().enumerate();
    let band = bands
        .filter(|(_, band)| range.contains(&super::band_frequency(band)))
        .filter(|(_, band)| band_setting(band, "gain_db").is_some())
        .min_by(|(_, a), (_, b)| {
            let rank = |band: &Band| (shelf && band.kind != "high-shelf", super::band_frequency(band));
            rank(a).partial_cmp(&rank(b)).unwrap_or(std::cmp::Ordering::Equal)
        })?
        .0;
    Some(Target {
        effect,
        band: Some(band),
        key: "gain_db",
    })
}

fn band_setting(band: &Band, key: &str) -> Option<f32> {
    band.settings
        .iter()
        .find(|setting| setting.key == key)
        .map(|setting| setting.value)
}

/// The value at `target` now, and whether it does anything (its effect and its band are on).
fn read(details: &PresetDetails, target: Target) -> Option<(f32, bool)> {
    let effect: &EffectDetails = details.effects.get(target.effect)?;
    match target.band {
        Some(band) => {
            let band = effect.bands.get(band)?;
            Some((band_setting(band, target.key)?, effect.on && band.on))
        }
        None => effect
            .settings
            .iter()
            .find(|setting| setting.key == target.key)
            .map(|setting| (setting.value, effect.on)),
    }
}

/// The sliders this preset has, from 0 to 100: a preset without the effect behind one has not
/// that slider.
pub fn dials(details: Option<&PresetDetails>) -> Vec<VoiceDial> {
    let Some(details) = details else {
        return Vec::new();
    };
    DIALS
        .iter()
        .filter_map(|dial| {
            let (value, on) = read(details, (dial.find)(details)?)?;
            // Off, the effect does nothing: the slider says so.
            let value = if on { value } else { 0.0 };
            let share = (value - dial.low) / (dial.high - dial.low);
            Some(VoiceDial {
                kind: dial.kind.into(),
                value: (share * 100.0).clamp(0.0, 100.0),
            })
        })
        .collect()
}

/// What moving the slider `kind` to `share` (0 to 100) changes in the preset, in order.
pub fn turn(details: &PresetDetails, kind: &str, share: f32) -> Vec<PresetEdit> {
    let Some(dial) = DIALS.iter().find(|dial| dial.kind == kind) else {
        return Vec::new();
    };
    let Some(target) = (dial.find)(details) else {
        return Vec::new();
    };
    let effect = target.effect;
    let value = dial.low + (dial.high - dial.low) * share.clamp(0.0, 100.0) / 100.0;
    let mut edits = Vec::new();
    if !details.effects[effect].on {
        edits.push(PresetEdit::EffectOn { effect, on: true });
    }
    match target.band {
        Some(band) => {
            if !details.effects[effect].bands[band].on {
                edits.push(PresetEdit::BandOn { effect, band, on: true });
            }
            edits.push(PresetEdit::BandSetting {
                effect,
                band,
                key: target.key.into(),
                value,
            });
        }
        None => {
            edits.push(PresetEdit::Setting {
                effect,
                key: target.key.into(),
                value,
            });
            if kind == "noise" {
                edits.push(PresetEdit::Setting {
                    effect,
                    key: "gate_reduction_db".into(),
                    value: value * BETWEEN_SENTENCES,
                });
                // Switched off in the list of effects, it stays off.
                if let Some(isolate) = setting(details, "isolate", "max_reduction_db")
                    && details.effects[isolate.effect].on
                {
                    edits.push(PresetEdit::Setting {
                        effect: isolate.effect,
                        key: isolate.key.into(),
                        value: if value < ISOLATED_FROM_DB { value } else { ISOLATED_DB },
                    });
                }
            }
        }
    }
    edits
}

/// How long a word counts in [`Heard`]: longer than the pauses of someone speaking.
const REMEMBERED: Duration = Duration::from_secs(4);
/// The microphone itself saturates: no effect can repair it.
const CLIPPING_DBFS: f32 = -0.5;
/// Peaks of what goes out: below, nobody speaks; below the second, a voice hard to hear.
const SPEAKING_DBFS: f32 = -42.0;
const FAINT_DBFS: f32 = -26.0;

/// What the others hear, in a word, from the levels of the last seconds.
#[derive(Debug, Default)]
pub struct Heard {
    clipped: Option<Instant>,
    /// The loudest of what went out, and when.
    loudest: Option<(f32, Instant)>,
}

impl Heard {
    /// "silent", "faint", "good", "clipping".
    pub fn read(&mut self, input_dbfs: f32, output_dbfs: f32, now: Instant) -> &'static str {
        let fresh = |since: Instant| now.saturating_duration_since(since) <= REMEMBERED;
        if input_dbfs >= CLIPPING_DBFS {
            self.clipped = Some(now);
        }
        if self
            .loudest
            .is_none_or(|(loudest, since)| output_dbfs >= loudest || !fresh(since))
        {
            self.loudest = Some((output_dbfs, now));
        }
        let loudest = self.loudest.map_or(f32::NEG_INFINITY, |(loudest, _)| loudest);
        if self.clipped.is_some_and(fresh) {
            "clipping"
        } else if loudest < SPEAKING_DBFS {
            "silent"
        } else if loudest < FAINT_DBFS {
            "faint"
        } else {
            "good"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::preset::builtin;

    fn info(name: &str) -> PresetInfo {
        PresetInfo {
            name: name.into(),
            description: String::new(),
            builtin: true,
        }
    }

    fn turned(mut details: PresetDetails, kind: &str, share: f32) -> PresetDetails {
        let edits = turn(&details, kind, share);
        assert!(!edits.is_empty(), "{kind} moves nothing");
        let mut view = crate::view::PresetView::default();
        view.set(details);
        for edit in &edits {
            assert!(view.show_ahead(edit), "{edit:?} is not shown at once");
        }
        details = view.details().cloned().unwrap();
        details
    }

    #[test]
    fn each_slider_moves_the_effect_behind_it_and_says_where_it_is() {
        for name in ["voice-clean", "broadcast"] {
            let details = builtin(name);
            let kinds: Vec<String> = dials(Some(&details)).iter().map(|dial| dial.kind.to_string()).collect();
            assert_eq!(kinds, ["volume", "noise", "bass", "clarity", "sibilance"], "{name}");
            for kind in kinds {
                for share in [0.0, 50.0, 100.0] {
                    let after = turned(details.clone(), &kind, share);
                    let shown = dials(Some(&after))
                        .into_iter()
                        .find(|dial| dial.kind == kind.as_str())
                        .unwrap();
                    assert!(
                        (shown.value - share).abs() < 2.5,
                        "{name} {kind}: {share} became {}",
                        shown.value
                    );
                }
            }
        }
        assert!(dials(Some(&builtin("raw"))).is_empty());
        assert!(dials(None).is_empty());
    }

    #[test]
    fn a_slider_turns_its_effect_back_on() {
        let mut details = builtin("voice-clean");
        let noise = details
            .effects
            .iter()
            .position(|effect| effect.kind == "denoise")
            .unwrap();
        details.effects[noise].on = false;
        let dial = dials(Some(&details)).into_iter().find(|dial| dial.kind == "noise");
        assert_eq!(dial.unwrap().value, 0.0);
        let after = turned(details, "noise", 50.0);
        assert!(after.effects[noise].on);
        let value = |key: &str| {
            let settings = &after.effects[noise].settings;
            settings.iter().find(|setting| setting.key == key).unwrap().value
        };
        assert_eq!(value("max_reduction_db"), 30.0);
        assert_eq!(value("gate_reduction_db"), 18.0);
    }

    #[test]
    fn the_noise_slider_moves_the_voice_isolation_unless_it_is_off() {
        let isolation = |details: &PresetDetails| {
            let target = setting(details, "isolate", "max_reduction_db").unwrap();
            (target.effect, read(details, target).unwrap())
        };
        let mut details = builtin("voice-clean");
        for (share, wanted) in [(0.0, 0.0), (50.0, 30.0), (100.0, 100.0)] {
            details = turned(details, "noise", share);
            assert_eq!(isolation(&details).1, (wanted, true), "{share}");
        }
        let effect = isolation(&details).0;
        details.effects[effect].on = false;
        assert_eq!(isolation(&turned(details, "noise", 0.0)).1, (100.0, false));
    }

    #[test]
    fn the_voices_are_rigsapps_then_the_users() {
        let presets = ["Auto-20", "Auto-9", "broadcast", "jeu", "raw", "voice-clean"].map(info);
        let voices = voices(&presets, Some("Auto-9"));
        let kinds: Vec<_> = voices
            .iter()
            .map(|voice| (voice.kind.as_str(), voice.name.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("natural", "voice-clean"),
                ("radio", "broadcast"),
                ("made", "Auto-9"),
                ("made", "Auto-20"),
                ("raw", "raw"),
                ("own", "jeu"),
            ]
        );
        // One tile for the calibrations: the one in use.
        assert_eq!(
            voices
                .iter()
                .filter(|voice| voice.kind == "made")
                .map(|voice| (voice.place, voice.number))
                .collect::<Vec<_>>(),
            [(2, 1), (-1, 2)]
        );
        // None made yet: still offered.
        let voices = super::voices(&["raw", "voice-clean"].map(info), None);
        assert!(
            voices
                .iter()
                .any(|voice| voice.kind == "made" && voice.name.is_empty() && !voice.chosen)
        );
    }

    #[test]
    fn a_calibration_too_old_to_be_renewed_says_so() {
        let mut old = info("Auto-9");
        "Rigsapp • Automatic voice calibration".clone_into(&mut old.description);
        let voices = voices(&[old, info("Auto-20"), info("jeu")], Some("Auto-9"));
        let outdated: Vec<_> = voices
            .iter()
            .filter(|voice| voice.outdated)
            .map(|voice| voice.name.as_str())
            .collect();
        assert_eq!(outdated, ["Auto-9"]);
    }

    #[test]
    fn what_the_others_hear_lasts_through_the_pauses() {
        let mut heard = Heard::default();
        let start = Instant::now();
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        assert_eq!(heard.read(-60.0, -70.0, at(0.0)), "silent");
        assert_eq!(heard.read(-20.0, -14.0, at(1.0)), "good");
        assert_eq!(heard.read(-60.0, -70.0, at(3.0)), "good");
        assert_eq!(heard.read(-60.0, -70.0, at(6.0)), "silent");
        assert_eq!(heard.read(-45.0, -33.0, at(7.0)), "faint");
        assert_eq!(heard.read(0.0, -3.0, at(8.0)), "clipping");
        assert_eq!(heard.read(-20.0, -14.0, at(13.0)), "good");
    }
}
