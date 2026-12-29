//! User-triggered 15-second room and voice measurement. Samples never leave
//! the calling worker and no hardware gain or current preset is modified.
use crate::{
    Capture, Direction, SAMPLE_RATE, analysis, chain,
    dsp::IsolateSettings,
    preset::{EffectSettings, Origin, Preset, list_presets, save_preset_file},
    voices,
    wav::{SampleFormat, WavSpec},
};
use std::{
    fs,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::Duration,
};

const SECOND: usize = SAMPLE_RATE as usize;
pub const SECONDS: usize = 15;
pub const QUIET: usize = 3;
/// Voice level `leveler` aims at by default.
const LEVEL: f32 = -30.0;
/// Least the noise is lowered: a room silent for 3 s still has a keyboard in it later.
const LEAST_REDUCTION: f32 = 40.0;

/// A calibration saves its preset under this and the time it was made.
pub const NAME_PREFIX: &str = "Auto-";
/// The description of a calibration's preset. Its end changes with what a calibration makes of
/// the same measure: older presets are then brought up to date (`renew`).
const DESCRIPTION: &str = "Rigsapp • Automatic voice calibration 4";
const OLDER_DESCRIPTION: &str = "Rigsapp • Automatic voice calibration";
/// That of the third version, which had no voice isolation.
const THIRD_DESCRIPTION: &str = "Rigsapp • Automatic voice calibration 3";
/// The presets that also gain the voice isolation where the user made them their own.
const OURS: [&str; 2] = ["voice-clean", "broadcast"];
/// Where the older ones are kept as they were, beside the folder of the presets.
const KEPT: &str = "presets-before-update";

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub noise: f32,
    pub voice: f32,
    /// What brings this voice to the level aimed at, in dB.
    pub gain: f32,
    pub preset: Preset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Cancelled,
    Unavailable,
    TooQuiet,
    Clipped,
    NoSeparation,
    Invalid,
}

pub fn measure(id: &str, stop: &AtomicBool, progress: &AtomicU32) -> Result<Suggestion, Problem> {
    let devices = crate::list_devices().map_err(|_| Problem::Unavailable)?;
    let mic = devices
        .iter()
        .find(|d| d.direction == Direction::Capture && d.id == id)
        .ok_or(Problem::Unavailable)?;
    let channels = mic.mix_format.map_or(2, |f| f.channels).clamp(1, 8);
    let mut capture =
        Capture::open(&mic.id, SAMPLE_RATE, channels, Duration::from_millis(100)).map_err(|_| Problem::Unavailable)?;
    let channels = usize::from(channels);
    let wanted = SECONDS * SECOND;
    let mut samples = Vec::with_capacity(wanted);
    if stop.load(Ordering::Relaxed) {
        return Err(Problem::Cancelled);
    }
    let stats = capture
        .run(|packet| {
            if stop.load(Ordering::Relaxed) {
                return ControlFlow::Break(());
            }
            let left = wanted - samples.len();
            samples.extend(
                packet
                    .chunks_exact(channels)
                    .take(left)
                    .map(|frame| frame.iter().sum::<f32>() / (channels as f32)),
            );
            progress.store((samples.len() * 1000 / SECOND) as u32, Ordering::Relaxed);
            if samples.len() == wanted {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .map_err(|_| Problem::Unavailable)?;
    drop(capture);
    if stop.load(Ordering::Relaxed) {
        return Err(Problem::Cancelled);
    }
    if stats.discontinuities > 3 {
        return Err(Problem::Unavailable);
    }
    let suggestion = suggest(&samples)?;
    // The voice made for this one then starts with the right level: it was just heard.
    if let (Some(path), Ok(memory)) = (voices::path(), chain::learn(&samples)) {
        let _ = voices::remember(&path, mic, &memory);
    }
    Ok(suggestion)
}

pub fn suggest(samples: &[f32]) -> Result<Suggestion, Problem> {
    if samples.len() != SECONDS * SECOND || !samples.iter().all(|s| s.is_finite()) {
        return Err(Problem::Invalid);
    }
    let format = WavSpec {
        sample_rate: SAMPLE_RATE,
        channels: 1,
        format: SampleFormat::Float32,
    };
    // Ignore half a second at both edges of the quiet period to avoid button clicks.
    let room = analysis::analyze(format, &samples[SECOND / 2..QUIET * SECOND - SECOND / 2]);
    let speech = analysis::analyze(format, &samples[QUIET * SECOND..]);
    let noise = room.rms_dbfs.max(-90.0);
    let voice = speech.voice_level_dbfs;
    let snr = voice - noise;
    if speech.clipped_samples > 0 || speech.peak_dbfs > -0.05 {
        return Err(Problem::Clipped);
    }
    if voice < -64.0 {
        return Err(Problem::TooQuiet);
    }
    if snr < 9.0 {
        return Err(Problem::NoSeparation);
    }
    // The chain of voice-clean, set for this microphone and this room. The level and the tone are
    // not fixed here: a voice measured for 12 s is never quite the one that will speak later, and
    // a gain that suited it sends a raised voice into the limiter. `leveler` and `auto-tone`
    // follow the voice; what is measured says how far they, and the noise removal, have to go.
    let gain = LEVEL - voice;
    let boost = (gain + 9.).clamp(12., 36.);
    // The softest words of this voice still count as voice.
    let floor = (voice - 25.).clamp(-80., -45.);
    let made = Recipe {
        low_cut: if room.noise_spectrum[1] > noise - 5.0 {
            85.0
        } else {
            70.0
        },
        reduction: (70. - snr).clamp(LEAST_REDUCTION, 60.),
        boost,
        floor,
    };
    let preset = made.preset().ok_or(Problem::Invalid)?;
    Ok(Suggestion {
        noise,
        voice,
        gain,
        preset,
    })
}

/// What a calibration sets, the rest being the chain of voice-clean.
struct Recipe {
    low_cut: f32,
    reduction: f32,
    boost: f32,
    floor: f32,
}

impl Recipe {
    fn preset(&self) -> Option<Preset> {
        let Self {
            low_cut,
            reduction,
            boost,
            floor,
        } = self;
        let text = format!(
            r#"description = "{DESCRIPTION}"

[[effect]]
type = "high-pass"
frequency_hz = {low_cut}
slope_db = 12

[[effect]]
type = "isolate"

[[effect]]
type = "denoise"
max_reduction_db = {reduction:.0}
gate_reduction_db = {reduction:.0}
gate_hold_ms = 400
gate_release_ms = 250

[[effect]]
type = "leveler"
max_boost_db = {boost:.0}
voice_floor_db = {floor:.0}

[[effect]]
type = "auto-tone"

[[effect]]
type = "eq"
bands = [
  {{ type = "peak", frequency_hz = 110, gain_db = 0, q = 0.8 }},
  {{ type = "high-shelf", frequency_hz = 3000, gain_db = 4 }},
]

[[effect]]
type = "compressor"
threshold_db = -14
ratio = 4
knee_db = 12
attack_ms = 8
release_ms = 250
makeup_db = 2

[[effect]]
type = "de-esser"
threshold_db = -3
max_reduction_db = 3

[[effect]]
type = "limiter"
ceiling_db = -6
"#
        );
        let preset = Preset::parse(&text).ok()?;
        preset.validate(SAMPLE_RATE as f32).ok()?;
        Some(preset)
    }
}

/// Whether `description` is that of a calibration's preset older than what one makes now.
pub fn is_outdated(description: &str) -> bool {
    [OLDER_DESCRIPTION, THIRD_DESCRIPTION].contains(&description)
}

/// Brings the presets older calibrations saved in `folder` up to date with what one makes now,
/// from what they measured then: without it, they silently keep the faults corrected since. The
/// file as it was is kept beside the folder. Presets named by the user are left alone, and so is a
/// calibration of the first generation whose settings were changed since (it stays `is_outdated`).
/// The user's own versions of voice-clean and broadcast only gain the voice isolation, once.
/// Returns the names of those renewed.
pub fn renew(folder: &Path) -> Vec<String> {
    let mut renewed = Vec::new();
    for source in list_presets(Some(folder)).unwrap_or_default() {
        let Origin::User(path) = &source.origin else { continue };
        let made = source
            .name
            .strip_prefix(NAME_PREFIX)
            .is_some_and(|stamp| stamp.parse::<u64>().is_ok());
        let ours = OURS.contains(&source.name.as_str());
        if !made && !ours {
            continue;
        }
        let Ok(old) = source.load(SAMPLE_RATE as f32) else {
            continue;
        };
        let new = if ours {
            (kinds(&old) == CHAIN_WITHOUT_ISOLATION).then(|| isolated(old))
        } else if is_outdated(&old.description) {
            updated(&old)
        } else {
            None
        };
        let Some(new) = new else { continue };
        let kept = folder.with_file_name(KEPT);
        let saved = fs::create_dir_all(&kept)
            .and_then(|()| fs::copy(path, free_place(&kept, &source.name)))
            .is_ok();
        if saved && save_preset_file(path, &source.name, &new).is_ok() {
            renewed.push(source.name);
        }
    }
    renewed
}

/// Where to keep the file of the preset `name` in `folder`: beside those of the updates before, which
/// stay (the oldest is what the user first had).
fn free_place(folder: &Path, name: &str) -> PathBuf {
    let mut place = folder.join(format!("{name}.toml"));
    let mut number = 2;
    while place.exists() {
        place = folder.join(format!("{name} ({number}).toml"));
        number += 1;
    }
    place
}

/// The chain of voice-clean, broadcast and the calibrations before the voice isolation.
const CHAIN_WITHOUT_ISOLATION: [&str; 8] = [
    "high-pass",
    "denoise",
    "leveler",
    "auto-tone",
    "eq",
    "compressor",
    "de-esser",
    "limiter",
];

fn kinds(preset: &Preset) -> Vec<&'static str> {
    preset.effects.iter().map(EffectSettings::kind).collect()
}

/// `preset`, of `CHAIN_WITHOUT_ISOLATION`, with the voice isolation. A user who had the noise
/// lowered by very little wants to be heard with it: it goes no further then.
fn isolated(mut preset: Preset) -> Preset {
    let mut isolate = IsolateSettings::default();
    if let Some(wanted) = preset.effects[1].get("max_reduction_db").filter(|&most| most < 24.0) {
        isolate.max_reduction_db = wanted;
    }
    preset.effects.insert(1, EffectSettings::Isolate(isolate));
    preset
}

/// What a calibration would make now of what `old` holds, `None` when it cannot be told.
fn updated(old: &Preset) -> Option<Preset> {
    match kinds(old)[..] {
        ref kinds if kinds == CHAIN_WITHOUT_ISOLATION => {
            let mut new = if old.description == OLDER_DESCRIPTION {
                second_updated(old)?
            } else {
                old.clone()
            };
            DESCRIPTION.clone_into(&mut new.description);
            Some(isolated(new))
        }
        [
            "high-pass",
            "gain",
            "denoise",
            "gate",
            "eq",
            "compressor",
            "de-esser",
            "limiter",
        ] => first_updated(old),
        _ => None,
    }
}

/// The second generation has the effects of the third: only what was wrong with it changes, and
/// only where the user did not move it.
fn second_updated(old: &Preset) -> Option<Preset> {
    let rate = SAMPLE_RATE as f32;
    let mut new = old.clone();
    for effect in &mut new.effects {
        match effect.kind() {
            "denoise" => {
                let reduction = effect.get("max_reduction_db")?;
                let gate = effect.get("gate_reduction_db")?;
                if reduction >= 24.0 && (gate - (reduction * 0.6).max(18.0)).abs() <= 1.0 {
                    let reduction = reduction.max(LEAST_REDUCTION);
                    effect.set("max_reduction_db", reduction, rate).ok()?;
                    effect.set("gate_reduction_db", reduction, rate).ok()?;
                }
            }
            "compressor" if effect.get("makeup_db") == Some(6.0) => {
                effect.set("makeup_db", 2.0, rate).ok()?;
            }
            _ => {}
        }
    }
    Some(new)
}

/// The first generation was another chain, with a fixed gain: what it measured is put in the one
/// of now. Not if the user moved something since, which has no place in it.
fn first_updated(old: &Preset) -> Option<Preset> {
    let of = |index: usize, key: &str| old.effects[index].get(key);
    let within = |index: usize, key: &str, least: f32, most: f32| {
        of(index, key).is_some_and(|value| (least - 0.05..=most + 0.05).contains(&value))
    };
    let is = |index: usize, key: &str, value: f32| within(index, key, value, value);
    let EffectSettings::Eq(eq) = &old.effects[4] else {
        return None;
    };
    let bands = match &eq.bands[..] {
        [low, high] => {
            low.frequency_hz == 250.0
                && high.frequency_hz == 3600.0
                && low.enabled
                && high.enabled
                && (-3.05..=0.0).contains(&low.gain_db)
                && (-1.55..=2.05).contains(&high.gain_db)
        }
        _ => false,
    };
    let untouched = bands
        && old
            .effects
            .iter()
            .all(|effect| effect.enabled() || effect.kind() == "denoise")
        && within(0, "frequency_hz", 65.0, 85.0)
        && within(1, "gain_db", -12.0, 15.0)
        && within(2, "max_reduction_db", 8.0, 36.0)
        && is(2, "gate_reduction_db", 18.0)
        && within(3, "threshold_db", -72.0, -30.0)
        && is(3, "ratio", 2.0)
        && is(3, "max_reduction_db", 12.0)
        && within(5, "threshold_db", -32.0, -12.0)
        && within(5, "ratio", 2.0, 3.0)
        && is(5, "makeup_db", 1.0)
        && is(6, "max_reduction_db", 4.0)
        && is(7, "ceiling_db", -2.0);
    if !untouched {
        return None;
    }
    let usual = EffectSettings::new("leveler")?;
    Recipe {
        low_cut: of(0, "frequency_hz")?.max(70.0),
        // The noise was lowered by 48 dB less its distance to the voice; it is by 70 dB less it.
        reduction: (of(2, "max_reduction_db")? + 22.0).clamp(LEAST_REDUCTION, 60.0),
        // The voice's own level was not kept apart from its peaks: as in voice-clean.
        boost: usual.get("max_boost_db")?,
        floor: usual.get("voice_floor_db")?,
    }
    .preset()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn recording(noise: f32, speech: f32) -> Vec<f32> {
        (0..SECONDS * SECOND)
            .map(|i| {
                let t = i as f32 / SECOND as f32;
                let amplitude = if i < QUIET * SECOND { noise } else { speech };
                amplitude * (t * std::f32::consts::TAU * 240.).sin()
            })
            .collect()
    }
    #[test]
    fn rejects_silence_clipping_and_bad_room_reference() {
        assert_eq!(suggest(&[]).unwrap_err(), Problem::Invalid);
        assert_eq!(suggest(&recording(0., 0.)).unwrap_err(), Problem::TooQuiet);
        assert_eq!(suggest(&recording(0.001, 1.1)).unwrap_err(), Problem::Clipped);
        assert_eq!(suggest(&recording(0.05, 0.07)).unwrap_err(), Problem::NoSeparation);
    }
    #[test]
    fn the_preset_goes_as_far_as_the_microphone_and_the_room_ask() {
        let of = |noise, voice| {
            let result = suggest(&recording(noise, voice)).unwrap();
            assert_eq!(result.preset.effects.last().unwrap().kind(), "limiter");
            let saved = result.preset.to_toml("automatic");
            Preset::parse(&saved).unwrap().validate(48000.).unwrap();
            result
        };
        let denoise = |result: &Suggestion| {
            result
                .preset
                .effects
                .iter()
                .find_map(|effect| match effect {
                    EffectSettings::Denoise(settings) => Some(settings.max_reduction_db),
                    _ => None,
                })
                .unwrap()
        };
        let boost = |result: &Suggestion| {
            result
                .preset
                .effects
                .iter()
                .find_map(|effect| match effect {
                    EffectSettings::Leveler(settings) => Some(settings.max_boost_db),
                    _ => None,
                })
                .unwrap()
        };
        let quiet = of(0., 0.004);
        let loud = of(0.002, 0.55);
        let noisy = of(0.02, 0.2);
        assert!(boost(&quiet) >= quiet.gain, "{quiet:?}");
        assert!(boost(&loud) < boost(&quiet));
        assert!(denoise(&noisy) > denoise(&loud));
    }

    /// As the calibrations of 0.2.0 made them.
    const FIRST: &str = r#"description = "Rigsapp • Automatic voice calibration"
[[effect]]
type = "high-pass"
frequency_hz = 85
slope_db = 12
[[effect]]
type = "gain"
gain_db = 15
[[effect]]
type = "denoise"
max_reduction_db = 26
gate_reduction_db = 18
[[effect]]
type = "gate"
threshold_db = -67
ratio = 2
max_reduction_db = 12
hold_ms = 200
release_ms = 200
[[effect]]
type = "eq"
bands = [
    { type = "peak", frequency_hz = 250, gain_db = -0.1, q = 0.8 },
    { type = "peak", frequency_hz = 3600, q = 0.8 },
]
[[effect]]
type = "compressor"
threshold_db = -23.2
ratio = 2
attack_ms = 6
release_ms = 140
makeup_db = 1
[[effect]]
type = "de-esser"
max_reduction_db = 4
[[effect]]
type = "limiter"
ceiling_db = -2
"#;

    const ISOLATION: &str = "[[effect]]\ntype = \"isolate\"\n\n";

    fn second() -> String {
        let recipe = Recipe {
            low_cut: 85.0,
            reduction: 24.0,
            boost: 19.0,
            floor: -65.0,
        };
        recipe
            .preset()
            .unwrap()
            .to_toml("Auto-2")
            .replace(DESCRIPTION, OLDER_DESCRIPTION)
            .replace(ISOLATION, "")
            .replace("gate_reduction_db = 24", "gate_reduction_db = 18")
            .replace("makeup_db = 2", "makeup_db = 6")
    }

    #[test]
    fn older_calibrations_are_brought_up_to_date_and_nothing_else_is() {
        let root = std::env::temp_dir().join(format!("rigsapp-renew-{}", std::process::id()));
        let folder = root.join("presets");
        fs::create_dir_all(&folder).unwrap();
        let moved = second()
            .replace("makeup_db = 6", "makeup_db = 9")
            .replace("max_reduction_db = 24", "max_reduction_db = 12");
        let third = Recipe {
            low_cut: 70.0,
            reduction: 45.0,
            boost: 20.0,
            floor: -65.0,
        };
        let third = third.preset().unwrap().to_toml("Auto-5");
        let third = third.replace(DESCRIPTION, THIRD_DESCRIPTION).replace(ISOLATION, "");
        let theirs = third.replace(THIRD_DESCRIPTION, "Clean");
        let files = [
            ("Auto-1", FIRST.to_owned()),
            ("Auto-2", second()),
            ("Auto-3", moved),
            (
                "Auto-4",
                FIRST.replace("max_reduction_db = 26", "max_reduction_db = 47"),
            ),
            ("Auto-5", third.clone()),
            ("voice-clean", theirs.clone()),
            ("Mine", second()),
            ("Auto-mine", FIRST.to_owned()),
        ];
        for (name, text) in &files {
            fs::write(folder.join(format!("{name}.toml")), text).unwrap();
        }
        let renewed = renew(&folder);
        let read = |name: &str| fs::read_to_string(folder.join(format!("{name}.toml"))).unwrap();
        let preset = |name: &str| Preset::parse(&read(name)).unwrap();
        let of = |name: &str, kind: &str, key: &str| {
            let preset = preset(name);
            let effect = preset.effects.iter().find(|effect| effect.kind() == kind).unwrap();
            effect.get(key).unwrap()
        };
        let kept = fs::read_to_string(root.join(KEPT).join("Auto-1.toml")).unwrap();
        let again = renew(&folder);
        // Another update, later: the file kept by the first one stays.
        fs::write(folder.join("Auto-1.toml"), second()).unwrap();
        renew(&folder);
        let still_kept =
            ["Auto-1.toml", "Auto-1 (2).toml"].map(|name| fs::read_to_string(root.join(KEPT).join(name)).unwrap());
        fs::write(folder.join("Auto-1.toml"), FIRST).unwrap();
        renew(&folder);
        let results = std::panic::catch_unwind(|| {
            assert_eq!(renewed, ["Auto-1", "Auto-2", "Auto-3", "Auto-5", "voice-clean"]);
            assert_eq!(kept, FIRST);
            assert_eq!(still_kept, [FIRST.to_owned(), second()]);
            assert!(again.is_empty(), "{again:?}");
            // From nothing but what was measured, the chain of now.
            assert_eq!(of("Auto-1", "high-pass", "frequency_hz"), 85.0);
            assert_eq!(of("Auto-1", "denoise", "max_reduction_db"), 48.0);
            assert_eq!(of("Auto-1", "compressor", "makeup_db"), 2.0);
            assert_eq!(of("Auto-2", "denoise", "max_reduction_db"), 40.0);
            assert_eq!(of("Auto-2", "denoise", "gate_reduction_db"), 40.0);
            assert_eq!(of("Auto-2", "compressor", "makeup_db"), 2.0);
            assert_eq!(of("Auto-2", "leveler", "max_boost_db"), 19.0);
            // What the user moved stays.
            assert_eq!(of("Auto-3", "denoise", "max_reduction_db"), 12.0);
            assert_eq!(of("Auto-3", "compressor", "makeup_db"), 9.0);
            assert!(!is_outdated(&preset("Auto-3").description));
            assert_eq!(of("Auto-3", "isolate", "max_reduction_db"), 12.0);
            // The voice isolation, and nothing else.
            for (name, text) in [("Auto-5", &third), ("voice-clean", &theirs)] {
                assert_eq!(of(name, "isolate", "max_reduction_db"), 100.0);
                assert_eq!(preset(name).effects.len(), 9);
                assert_eq!(kinds(&preset(name))[1], "isolate");
                let without = read(name)
                    .replace(ISOLATION, "")
                    .replace(DESCRIPTION, THIRD_DESCRIPTION);
                assert_eq!(Preset::parse(&without).unwrap(), Preset::parse(text).unwrap());
            }
            for name in ["Auto-4", "Mine", "Auto-mine"] {
                let (_, text) = files.iter().find(|(file, _)| *file == name).unwrap();
                assert_eq!(&read(name), text, "{name}");
            }
            assert!(is_outdated(&preset("Auto-4").description));
        });
        fs::remove_dir_all(&root).unwrap();
        results.unwrap();
    }
}
