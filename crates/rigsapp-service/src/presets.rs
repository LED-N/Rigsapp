use std::fs;
use std::path::PathBuf;

use rigsapp_audio::SAMPLE_RATE;
use rigsapp_audio::dsp::{BandKind, EqBand, EqSettings};
use rigsapp_audio::preset::{
    EffectSettings, Origin, Preset, PresetSource, find_preset, is_builtin_name, save_preset, save_preset_file,
};
use rigsapp_audio::schema::Spec;
use rigsapp_ipc::protocol::{Band, EffectDetails, PresetDetails, PresetEdit, Setting};

const RATE: f32 = SAMPLE_RATE as f32;

/// The preset being edited, ahead of its file until saved.
struct Edited {
    /// Where it was found when the editing started.
    source: PresetSource,
    preset: Preset,
    unsaved: bool,
    /// Rigsapp's own preset of the same name, if there is one.
    original: Option<Preset>,
}

impl Edited {
    /// Its settings are those of Rigsapp's preset of the same name.
    fn is_original(&self) -> bool {
        self.original
            .as_ref()
            .is_some_and(|original| same_settings(original, &self.preset))
    }
}

/// A preset saved ([`Editor::save`]).
#[derive(Debug, PartialEq, Eq)]
pub struct Saved {
    /// What was done, for the log.
    pub line: String,
    /// Back to Rigsapp's own preset (the user's file, if any, deleted): the voice should look
    /// the preset up again.
    pub original: bool,
}

pub struct Editor {
    user_dir: Option<PathBuf>,
    edited: Option<Edited>,
    /// Changes at each change of the microphone's preset (`MicrophoneState::preset_revision`).
    revision: u64,
    /// Each preset changed since the mark, by name, as it was before its first change: what
    /// "undo my changes" goes back to.
    marks: Vec<(String, Preset)>,
}

impl Editor {
    pub fn new(user_dir: Option<PathBuf>) -> Self {
        Self {
            user_dir,
            edited: None,
            revision: 0,
            marks: Vec::new(),
        }
    }

    /// From now on, undoing goes back to each preset as it is before its next change.
    pub fn mark(&mut self) {
        self.marks.clear();
    }

    /// The preset `query` back to how it was before its first change since the mark, to be
    /// saved like an edit: the preset as it is now, for the voice, if that changed it.
    pub fn undo(&mut self, query: &str) -> Result<Option<Preset>, String> {
        let Some(marked) = self.mark_of(query)? else {
            return Ok(None);
        };
        let edited = self.edited(query)?;
        if same_settings(&marked, &edited.preset) {
            return Ok(None);
        }
        edited.preset = marked.clone();
        edited.unsaved = true;
        self.revision += 1;
        Ok(Some(marked))
    }

    /// Whether undoing would change the preset `query`.
    pub fn can_undo(&mut self, query: &str) -> bool {
        match self.mark_of(query) {
            Ok(Some(marked)) => self
                .edited(query)
                .is_ok_and(|edited| !same_settings(&marked, &edited.preset)),
            _ => false,
        }
    }

    /// What undoing goes back to for the preset `query`, if it changed since the mark. A copy:
    /// `edited` borrows the whole editor (`&mut self`), so the marks cannot be looked at while
    /// what it returns is held.
    fn mark_of(&mut self, query: &str) -> Result<Option<Preset>, String> {
        let name = self.edited(query)?.source.name.clone();
        Ok(self
            .marks
            .iter()
            .find(|(marked, _)| marked.eq_ignore_ascii_case(&name))
            .map(|(_, preset)| preset.clone()))
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The preset changed some other way (another one chosen, its file saved by hand…): read
    /// it again next time, unless changes wait to be saved.
    pub fn changed(&mut self) {
        self.revision += 1;
        if self.edited.as_ref().is_some_and(|edited| !edited.unsaved) {
            self.edited = None;
        }
    }

    /// Whether changes wait to be saved.
    #[cfg(test)]
    fn unsaved(&self) -> bool {
        self.edited.as_ref().is_some_and(|edited| edited.unsaved)
    }

    /// The preset `query` (a name, or a file chosen with `rigsapp-cli audio use`) as it is now,
    /// unsaved changes included. Another preset than the one edited saves that one first.
    pub fn current(&mut self, query: &str) -> Result<&Preset, String> {
        Ok(&self.edited(query)?.preset)
    }

    /// The preset `query`, effect by effect, for the local channel.
    pub fn details(&mut self, query: &str) -> Result<PresetDetails, String> {
        let revision = self.revision;
        let edited = self.edited(query)?;
        Ok(details(
            &edited.source,
            &edited.preset,
            edited.unsaved,
            edited.original.as_ref(),
            revision,
        ))
    }

    /// Makes `edit` to the preset `query`: the preset as it is now, for the voice, if it
    /// changed. Refused (nothing changed) out of range, or for an effect or a band it does not
    /// have.
    pub fn edit(&mut self, query: &str, edit: &PresetEdit) -> Result<Option<Preset>, String> {
        let edited = self.edited(query)?;
        let preset = edited_copy(&edited.preset, edited.original.as_ref(), edit)?;
        if preset == edited.preset {
            return Ok(None);
        }
        let before = std::mem::replace(&mut edited.preset, preset.clone());
        edited.unsaved = true;
        let name = edited.source.name.clone();
        if !self.marks.iter().any(|(marked, _)| marked.eq_ignore_ascii_case(&name)) {
            self.marks.push((name, before));
        }
        self.revision += 1;
        Ok(Some(preset))
    }

    /// Saves the changes waiting, if any: where the preset was found (the user's folder for one
    /// of Rigsapp's own). Changes that put back Rigsapp's settings delete the user's version
    /// instead: Rigsapp's is back.
    pub fn save(&mut self) -> Result<Option<Saved>, String> {
        let Some(edited) = self.edited.as_mut().filter(|edited| edited.unsaved) else {
            return Ok(None);
        };
        if edited.is_original() {
            let name = edited.source.name.clone();
            let line = match &edited.source.origin {
                Origin::User(path) => {
                    fs::remove_file(path).map_err(|error| format!("{}: {error}", path.display()))?;
                    format!("Preset {name} is Rigsapp's again: {} deleted.", path.display())
                }
                Origin::BuiltIn(_) | Origin::File(_) => format!("Preset {name} is Rigsapp's again: nothing to save."),
            };
            edited.source = find_preset(&name, None).map_err(|error| error.to_string())?;
            if let Some(original) = &edited.original {
                // Exactly Rigsapp's (a value set with a slider may differ in its last bit).
                edited.preset = original.clone();
            }
            edited.unsaved = false;
            return Ok(Some(Saved { line, original: true }));
        }
        let name = &edited.source.name;
        let path = match &edited.source.origin {
            Origin::File(path) => {
                save_preset_file(path, name, &edited.preset).map_err(|error| error.to_string())?;
                path.clone()
            }
            Origin::BuiltIn(_) | Origin::User(_) => {
                let dir = self
                    .user_dir
                    .as_deref()
                    .ok_or("%APPDATA% is not set: the preset cannot be saved")?;
                save_preset(name, &edited.preset, dir).map_err(|error| error.to_string())?
            }
        };
        edited.unsaved = false;
        Ok(Some(Saved {
            line: format!("Preset {name} saved: {}.", path.display()),
            original: false,
        }))
    }

    /// Forgets the preset `name` (deleted), unsaved changes and what undoing would go back to
    /// too: whether there were changes not saved.
    pub fn forget(&mut self, name: &str) -> bool {
        self.marks.retain(|(marked, _)| !marked.eq_ignore_ascii_case(name));
        let edited = self
            .edited
            .take_if(|edited| edited.source.name.eq_ignore_ascii_case(name));
        self.revision += 1;
        edited.is_some_and(|edited| edited.unsaved)
    }

    /// The preset `query`, read if it is not the one edited (which is saved first).
    fn edited(&mut self, query: &str) -> Result<&mut Edited, String> {
        let source = find_preset(query, self.user_dir.as_deref()).map_err(|error| error.to_string())?;
        let same = self.edited.as_ref().is_some_and(|edited| {
            edited.source.name.eq_ignore_ascii_case(&source.name)
                && (edited.unsaved || edited.source.origin == source.origin)
        });
        if !same {
            self.save()?;
            let preset = source.load(RATE).map_err(|error| error.to_string())?;
            let original = original_of(&source);
            self.edited = Some(Edited {
                source,
                preset,
                unsaved: false,
                original,
            });
        }
        Ok(self.edited.as_mut().expect("set just above"))
    }
}

/// Rigsapp's own preset of the name `source` has, if there is one (not for a file named
/// directly, which is never one of Rigsapp's).
fn original_of(source: &PresetSource) -> Option<Preset> {
    if is_builtin_name(&source.name) && !matches!(source.origin, Origin::File(_)) {
        find_preset(&source.name, None)
            .and_then(|builtin| builtin.load(RATE))
            .ok()
    } else {
        None
    }
}

/// `preset` (found at `source`), effect by effect. `changed`: it differs from its file.
fn details(
    source: &PresetSource,
    preset: &Preset,
    changed: bool,
    original: Option<&Preset>,
    revision: u64,
) -> PresetDetails {
    // Settings put back as Rigsapp has them: Rigsapp's again.
    let is_original = original.is_some_and(|original| same_settings(original, preset));
    let own = (changed || !source.is_builtin()) && !is_original;
    let builtin_name = is_builtin_name(&source.name) && !matches!(source.origin, Origin::File(_));
    PresetDetails {
        name: source.name.clone(),
        description: preset.description.clone(),
        builtin: !own,
        replaces_builtin: own && builtin_name,
        effects: preset.effects.iter().map(effect_details).collect(),
        revision,
    }
}

/// `preset` with `edit` made, checked.
fn edited_copy(preset: &Preset, original: Option<&Preset>, edit: &PresetEdit) -> Result<Preset, String> {
    let mut copy = preset.clone();
    match edit {
        PresetEdit::RestoreOriginal => {
            copy = original
                .ok_or("this preset is not one of Rigsapp's: there is no original to go back to")?
                .clone();
        }
        edit => apply(&mut copy, edit)?,
    }
    copy.validate(RATE)?;
    Ok(copy)
}

// Functions rather than closures: a closure cannot say that the reference it returns borrows
// from its argument (a function's signature says so on its own, by lifetime elision).
fn effect_at(preset: &mut Preset, index: usize) -> Result<&mut EffectSettings, String> {
    let count = preset.effects.len();
    preset
        .effects
        .get_mut(index)
        .ok_or_else(|| format!("no effect {} (the preset has {count})", index + 1))
}

fn eq_at(preset: &mut Preset, index: usize) -> Result<&mut EqSettings, String> {
    match effect_at(preset, index)? {
        EffectSettings::Eq(eq) => Ok(eq),
        other => Err(format!("effect {} is a {}, not an equalizer", index + 1, other.kind())),
    }
}

fn band_at(eq: &mut EqSettings, index: usize) -> Result<&mut EqBand, String> {
    eq.bands.get_mut(index).ok_or_else(|| format!("no band {}", index + 1))
}

/// Makes one change to `preset`.
fn apply(preset: &mut Preset, edit: &PresetEdit) -> Result<(), String> {
    match edit {
        PresetEdit::EffectOn { effect, on } => effect_at(preset, *effect)?.set_enabled(*on),
        PresetEdit::Setting { effect, key, value } => effect_at(preset, *effect)?.set(key, *value, RATE)?,
        PresetEdit::ResetEffect { effect } => {
            let effect = effect_at(preset, *effect)?;
            if let EffectSettings::Eq(eq) = effect {
                // Flat: every band at 0 dB, where it is.
                for band in &mut eq.bands {
                    band.gain_db = 0.0;
                }
            } else {
                let on = effect.enabled();
                *effect = EffectSettings::new(effect.kind()).expect("a type of the list");
                effect.set_enabled(on);
            }
        }
        PresetEdit::BandOn { effect, band, on } => band_at(eq_at(preset, *effect)?, *band)?.enabled = *on,
        PresetEdit::BandKind { effect, band, kind } => {
            band_at(eq_at(preset, *effect)?, *band)?.kind =
                BandKind::from_name(kind).ok_or_else(|| format!("no band shape {kind}"))?;
        }
        PresetEdit::BandSetting {
            effect,
            band,
            key,
            value,
        } => eq_at(preset, *effect)?.set_band(*band, key, *value, RATE)?,
        PresetEdit::AddBand { effect } => eq_at(preset, *effect)?.add_band()?,
        PresetEdit::RemoveBand { effect, band } => {
            let eq = eq_at(preset, *effect)?;
            band_at(eq, *band)?;
            eq.bands.remove(*band);
        }
        // Made by `edited_copy`, which knows the original.
        PresetEdit::RestoreOriginal => return Err("no original to go back to".to_owned()),
        PresetEdit::Unknown => return Err("unknown change: this service does not know it".to_owned()),
    }
    Ok(())
}

/// Whether `a` and `b` sound the same: the same effects in the same order, switched on or off
/// alike, with the same settings once rounded to their steps (a value read from a file and the
/// same value set with a slider may differ in their last bit). Descriptions do not count.
fn same_settings(a: &Preset, b: &Preset) -> bool {
    a.effects.len() == b.effects.len()
        && a.effects.iter().zip(&b.effects).all(|(a, b)| {
            a.kind() == b.kind()
                && a.enabled() == b.enabled()
                && a.specs()
                    .iter()
                    .all(|spec| same_value(spec, a.get(spec.key), b.get(spec.key)))
                && match (a, b) {
                    (EffectSettings::Eq(a), EffectSettings::Eq(b)) => {
                        a.bands.len() == b.bands.len()
                            && a.bands.iter().zip(&b.bands).all(|(a, b)| {
                                a.kind == b.kind
                                    && a.enabled == b.enabled
                                    && EqBand::SPECS
                                        .iter()
                                        .all(|spec| same_value(spec, a.get(spec.key), b.get(spec.key)))
                            })
                    }
                    _ => true,
                }
        })
}

fn same_value(spec: &Spec, a: Option<f32>, b: Option<f32>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => spec.round(a) == spec.round(b),
        (a, b) => a == b,
    }
}

fn effect_details(effect: &EffectSettings) -> EffectDetails {
    let settings = effect
        .specs()
        .iter()
        .map(|spec| {
            setting(
                spec,
                effect.get(spec.key).unwrap_or_default(),
                effect.default_of(spec.key).unwrap_or_default(),
            )
        })
        .collect();
    let bands = match effect {
        EffectSettings::Eq(eq) => eq
            .bands
            .iter()
            .map(|band| {
                // A shape without a gain (a pass filter, a notch) shows its frequency first.
                let has_main = band.specs().any(|spec| spec.main);
                Band {
                    kind: band.kind.name().to_owned(),
                    on: band.enabled,
                    settings: band
                        .specs()
                        .map(|spec| {
                            let value = band.get(spec.key).unwrap_or_default();
                            // A band has no default place: its frequency stays where it is.
                            let default = match spec.key {
                                "gain_db" => 0.0,
                                "q" => EqBand::DEFAULT_Q,
                                _ => value,
                            };
                            Setting {
                                main: spec.main || (!has_main && spec.key == "frequency_hz"),
                                ..setting(spec, value, default)
                            }
                        })
                        .collect(),
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    EffectDetails {
        kind: effect.kind().to_owned(),
        on: effect.enabled(),
        settings,
        bands,
    }
}

fn setting(spec: &Spec, value: f32, default: f32) -> Setting {
    Setting {
        key: spec.key.to_owned(),
        value,
        default: spec.round(default),
        min: spec.min,
        max: spec.max_at(RATE),
        step: spec.step,
        unit: spec.unit.name().to_owned(),
        log: spec.log,
        main: spec.main,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A preset folder of its own, deleted at the end even if the test fails.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rigsapp-editor-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn setting_of<'a>(details: &'a PresetDetails, effect: usize, key: &str) -> &'a Setting {
        details.effects[effect]
            .settings
            .iter()
            .find(|setting| setting.key == key)
            .unwrap()
    }

    #[test]
    fn editing_a_builtin_preset_makes_the_users_own_version_once_saved() {
        let folder = Folder::new("builtin");
        let mut editor = Editor::new(Some(folder.0.clone()));
        let details = editor.details("voice-clean").unwrap();
        assert!(details.builtin && !details.replaces_builtin);
        assert_eq!(details.effects[3].kind, "leveler");
        let target = setting_of(&details, 3, "target_db");
        assert_eq!(
            (target.value, target.default, target.unit.as_str()),
            (-30.0, -30.0, "dbfs")
        );
        assert_eq!(details.effects[5].bands.len(), 2);
        assert_eq!(details.effects[5].bands[1].settings.len(), 3, "a shelf has a gain");

        let preset = editor
            .edit(
                "voice-clean",
                &PresetEdit::Setting {
                    effect: 3,
                    key: "target_db".to_owned(),
                    value: -24.2,
                },
            )
            .unwrap()
            .unwrap();
        let EffectSettings::Leveler(leveler) = &preset.effects[3] else {
            panic!()
        };
        assert_eq!(leveler.target_db, -24.0, "rounded to its step");
        let details = editor.details("voice-clean").unwrap();
        assert!(
            !details.builtin && details.replaces_builtin,
            "already the user's own version"
        );
        assert_eq!(details.revision, 1);
        assert!(editor.unsaved());
        // Nothing on disk until saved.
        assert!(find_preset("voice-clean", Some(&folder.0)).unwrap().is_builtin());
        assert!(!editor.save().unwrap().unwrap().original);
        assert_eq!(editor.save().unwrap(), None, "nothing more to save");
        let saved = find_preset("voice-clean", Some(&folder.0)).unwrap();
        assert!(!saved.is_builtin());
        assert_eq!(saved.load(RATE).unwrap(), preset);
    }

    #[test]
    fn edits_out_of_range_or_of_missing_things_change_nothing() {
        let folder = Folder::new("refused");
        let mut editor = Editor::new(Some(folder.0.clone()));
        let refused = [
            PresetEdit::Setting {
                effect: 6,
                key: "threshold_db".to_owned(),
                value: 12.0,
            },
            PresetEdit::Setting {
                effect: 30,
                key: "threshold_db".to_owned(),
                value: -20.0,
            },
            PresetEdit::BandOn {
                effect: 3,
                band: 0,
                on: false,
            },
            PresetEdit::RemoveBand { effect: 5, band: 9 },
            PresetEdit::BandKind {
                effect: 5,
                band: 0,
                kind: "wobble".to_owned(),
            },
            PresetEdit::Unknown,
        ];
        for edit in &refused {
            assert!(editor.edit("voice-clean", edit).is_err(), "{edit:?}");
        }
        assert!(!editor.unsaved());
        assert_eq!(editor.revision(), 0);
    }

    #[test]
    fn bands_effects_and_resets() {
        let folder = Folder::new("bands");
        let mut editor = Editor::new(Some(folder.0.clone()));
        let edits = [
            PresetEdit::AddBand { effect: 5 },
            PresetEdit::BandKind {
                effect: 5,
                band: 3,
                kind: "low-pass".to_owned(),
            },
            PresetEdit::BandSetting {
                effect: 5,
                band: 3,
                key: "frequency_hz".to_owned(),
                value: 12_000.4,
            },
            PresetEdit::RemoveBand { effect: 5, band: 0 },
            PresetEdit::BandOn {
                effect: 5,
                band: 0,
                on: false,
            },
            PresetEdit::EffectOn { effect: 1, on: false },
            PresetEdit::ResetEffect { effect: 6 },
        ];
        for edit in &edits {
            editor.edit("broadcast", edit).unwrap();
        }
        let details = editor.details("broadcast").unwrap();
        let bands = &details.effects[5].bands;
        assert_eq!(bands.len(), 3);
        assert!(!bands[0].on);
        assert_eq!(bands[2].kind, "low-pass");
        assert_eq!(bands[2].settings.len(), 2, "no gain for a pass filter");
        assert_eq!(bands[2].settings[0].value, 12_000.0);
        assert!(!details.effects[1].on);
        assert_eq!(
            setting_of(&details, 6, "makeup_db").value,
            0.0,
            "the compressor's defaults"
        );
        editor
            .edit("broadcast", &PresetEdit::ResetEffect { effect: 5 })
            .unwrap();
        let details = editor.details("broadcast").unwrap();
        assert!(
            details.effects[5]
                .bands
                .iter()
                .all(|band| band.settings.iter().all(|s| s.key != "gain_db" || s.value == 0.0))
        );
    }

    #[test]
    fn another_preset_saves_the_one_edited_first() {
        let folder = Folder::new("switch");
        let mut editor = Editor::new(Some(folder.0.clone()));
        editor
            .edit("broadcast", &PresetEdit::EffectOn { effect: 0, on: false })
            .unwrap();
        editor.details("voice-clean").unwrap();
        assert!(!find_preset("broadcast", Some(&folder.0)).unwrap().is_builtin());
        // Read again after a change made elsewhere, unless changes wait.
        editor.changed();
        assert_eq!(editor.revision(), 2);
        assert!(!editor.forget("voice-clean"), "no change to drop");
        assert!(editor.details("voice-clean").unwrap().builtin);
    }

    #[test]
    fn settings_put_back_make_rigsapps_preset_again() {
        let folder = Folder::new("original");
        let mut editor = Editor::new(Some(folder.0.clone()));
        let makeup = |value| PresetEdit::Setting {
            effect: 6,
            key: "makeup_db".to_owned(),
            value,
        };
        // Saved in between: the user's file is deleted.
        editor.edit("voice-clean", &makeup(8.0)).unwrap();
        editor.save().unwrap();
        assert!(!find_preset("voice-clean", Some(&folder.0)).unwrap().is_builtin());
        editor.edit("voice-clean", &makeup(2.0)).unwrap();
        let details = editor.details("voice-clean").unwrap();
        assert!(details.builtin && !details.replaces_builtin, "nothing to restore");
        assert!(editor.save().unwrap().unwrap().original);
        assert!(find_preset("voice-clean", Some(&folder.0)).unwrap().is_builtin());
        assert!(editor.details("voice-clean").unwrap().builtin);

        // Not saved in between, through a band added then removed and an effect switched off
        // then on: nothing is written.
        let edits = [
            PresetEdit::AddBand { effect: 5 },
            PresetEdit::BandSetting {
                effect: 5,
                band: 2,
                key: "gain_db".to_owned(),
                value: 4.0,
            },
            PresetEdit::RemoveBand { effect: 5, band: 2 },
            PresetEdit::EffectOn { effect: 1, on: false },
            PresetEdit::EffectOn { effect: 1, on: true },
            PresetEdit::BandSetting {
                effect: 5,
                band: 0,
                key: "q".to_owned(),
                value: 0.8,
            },
        ];
        for edit in &edits {
            editor.edit("voice-clean", edit).unwrap();
        }
        assert!(editor.details("voice-clean").unwrap().builtin);
        assert!(editor.save().unwrap().unwrap().original);
        assert!(!folder.0.join("voice-clean.toml").exists());

        // A preset of the user's own is never "Rigsapp's".
        editor.edit("voice-clean", &makeup(9.0)).unwrap();
        editor.save().unwrap();
        assert!(editor.details("voice-clean").unwrap().replaces_builtin);
    }

    #[test]
    fn undo_goes_back_to_each_preset_before_its_first_change_since_the_mark() {
        let folder = Folder::new("undo");
        let mut editor = Editor::new(Some(folder.0.clone()));
        let stored = editor.current("voice-clean").unwrap().clone();
        let makeup = |value| PresetEdit::Setting {
            effect: 6,
            key: "makeup_db".to_owned(),
            value,
        };
        assert!(!editor.can_undo("voice-clean"));
        assert_eq!(editor.undo("voice-clean"), Ok(None), "nothing changed");

        // Changed twice, saved in between: back to before the first change.
        editor.edit("voice-clean", &makeup(9.0)).unwrap();
        editor.save().unwrap();
        editor.edit("voice-clean", &makeup(10.0)).unwrap();
        assert!(editor.can_undo("Voice-Clean"));
        let revision = editor.revision();
        let undone = editor.undo("voice-clean").unwrap().unwrap();
        assert!(same_settings(&undone, &stored));
        assert!(editor.revision() > revision, "clients read it again");
        assert!(!editor.can_undo("voice-clean"));
        assert_eq!(editor.undo("voice-clean"), Ok(None));
        // Saved: Rigsapp's again, the user's file gone.
        assert!(editor.save().unwrap().unwrap().original);
        assert!(find_preset("voice-clean", Some(&folder.0)).unwrap().is_builtin());

        // A new mark: the preset as it is then, unsaved changes included.
        editor.edit("voice-clean", &makeup(9.0)).unwrap();
        editor.mark();
        assert!(!editor.can_undo("voice-clean"), "nothing changed since the mark");
        editor.edit("voice-clean", &makeup(12.0)).unwrap();
        let undone = editor.undo("voice-clean").unwrap().unwrap();
        assert_eq!(undone.effects[6].get("makeup_db"), Some(9.0));

        // Each preset has its own; a preset deleted forgets its own.
        editor
            .edit("broadcast", &PresetEdit::EffectOn { effect: 0, on: false })
            .unwrap();
        assert!(editor.can_undo("broadcast"));
        editor.edit("voice-clean", &makeup(13.0)).unwrap();
        assert!(editor.can_undo("voice-clean"));
        editor.forget("voice-clean");
        assert!(!editor.can_undo("voice-clean"));
        assert!(editor.can_undo("broadcast"));
    }

    #[test]
    fn the_editor_restores_the_original_as_an_edit() {
        let folder = Folder::new("restore");
        let mut editor = Editor::new(Some(folder.0.clone()));
        editor
            .edit("voice-clean", &PresetEdit::EffectOn { effect: 0, on: false })
            .unwrap();
        editor.save().unwrap();
        assert!(!find_preset("voice-clean", Some(&folder.0)).unwrap().is_builtin());
        editor
            .edit("voice-clean", &PresetEdit::RestoreOriginal)
            .unwrap()
            .unwrap();
        assert!(editor.save().unwrap().unwrap().original, "the user's file goes");
        assert!(find_preset("voice-clean", Some(&folder.0)).unwrap().is_builtin());
    }

    #[test]
    fn forgetting_says_whether_changes_were_dropped() {
        let folder = Folder::new("forget");
        let mut editor = Editor::new(Some(folder.0.clone()));
        editor
            .edit("voice-clean", &PresetEdit::EffectOn { effect: 0, on: false })
            .unwrap();
        assert!(!editor.forget("broadcast"), "another preset");
        assert!(editor.unsaved());
        assert!(editor.forget("Voice-Clean"));
        assert!(!editor.unsaved());
        assert!(editor.details("voice-clean").unwrap().builtin, "Rigsapp's is back");
        assert!(
            find_preset("voice-clean", Some(&folder.0)).unwrap().is_builtin(),
            "nothing saved"
        );
    }
}
