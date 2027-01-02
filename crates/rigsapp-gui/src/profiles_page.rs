//! The profiles page: each change goes to the profile's file at once, and to the devices when
//! the profile is the active one. What was there when the page was opened can be put back.
use crate::{
    AppWindow, Command, LightEditor, ProfilePart, ProfileRow, Scenes, VoiceText, share_art, view, with_controller,
};
use rigsapp_audio::{preset, settings::Settings};
use rigsapp_core::device_db::{DeviceDb, DeviceKind};
use rigsapp_core::light_show::{self, Layer, PRESETS, Show};
use rigsapp_core::pointer::{self, Pointer};
use rigsapp_devices::{
    lighting, open,
    profiles::{self, DeviceSettings, Hours, LightsSettings, MicrophoneSettings, Profile, WebcamSettings},
};
use rigsapp_ipc::PresetInfo;
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::collections::BTreeMap;
use std::sync::mpsc;

/// Colours shown of a keyboard, at most.
const STRIP: usize = 8;

/// The moment first proposed for a profile, in minutes: from ten in the evening to seven.
const NIGHT: (u16, u16) = (22 * 60, 7 * 60);
/// The ready-made sounds, by their place in `HeadsetSound.preset-name`: none; what is heard now.
const NO_SOUND: i32 = -1;
const SOUND_NOW: i32 = -2;
/// Backgrounds of a webcam, in the order of the page, after "left alone".
const BACKGROUNDS: [&str; 8] = ["none", "blur", "own", "charcoal", "grey", "blue", "sand", "green"];

/// What the page asks of its thread.
enum Request {
    /// The page was opened: what is there now is what undoing goes back to.
    Open,
    Read,
    /// A new profile, which changes nothing yet, or a copy of `source`.
    Create {
        name: String,
        source: String,
    },
    Change {
        name: String,
        change: Change,
    },
    Rename {
        name: String,
        new: String,
    },
    Delete(String),
    Undo,
}

/// A change to a profile that exists.
enum Change {
    /// Applied by itself while this program is in front; empty: asked with Windows' dialog.
    AddProgram(String),
    RemoveProgram(String),
    /// Applied by itself every day between these minutes; `None`: no longer.
    Hours(Option<(u16, u16)>),
    /// The headset's volume in Windows; `None`: left alone.
    Volume(Option<u8>),
    /// The equalizer: a ready-made sound, [`NO_SOUND`] or [`SOUND_NOW`].
    Sound(i32),
    /// Behind the user, in `WebcamSettings`' words; empty: left alone.
    Background(String),
    /// Whether the devices share one light; `None`: left alone.
    Together(Option<bool>),
    /// Windows' pointer, wheel and key repeat as they are now, or left alone.
    KeepWindows(bool),
    /// The voice (a preset); empty: left alone.
    Voice(String),
    /// A mouse's onboard profile, from 1; 0: left alone.
    Onboard(String, u8),
    /// One colour for a whole keyboard ("RRGGBB"); empty: left alone.
    Colour(String, String),
    /// A ready-made look for a whole keyboard, and its keys.
    Look(String, String, Vec<String>),
}

/// A program as Windows lists it, from what was typed or chosen: "cs2" is "cs2.exe".
fn program_name(typed: &str) -> Result<String, &'static str> {
    let name = typed.trim().rsplit(['\\', '/']).next().unwrap_or_default();
    if name.is_empty() {
        return Err("program");
    }
    let mut name = name.to_owned();
    if !name.to_lowercase().ends_with(".exe") {
        name.push_str(".exe");
    }
    profiles::check_program(&name).map_err(|_| "program")?;
    Ok(name)
}

/// Makes `change` in `profile`; `taken`: another profile is already for this program.
fn modify(profile: &mut Profile, change: Change, taken: impl Fn(&str) -> bool) -> Result<(), &'static str> {
    match change {
        Change::AddProgram(typed) => {
            let program = program_name(&typed)?;
            if taken(&program) {
                return Err("taken");
            }
            if !profile.is_for(&program) {
                profile.programs.push(program);
            }
        }
        Change::RemoveProgram(program) => profile.programs.retain(|known| *known != program),
        Change::Hours(None) => profile.hours = None,
        Change::Hours(Some((from, until))) => profile.hours = Some(Hours::new(from, until).ok_or("moment")?),
        Change::Volume(volume) => {
            let mut headset = profile.headset.take().unwrap_or_default();
            headset.volume = volume;
            profile.headset = Some(headset).filter(|headset| *headset != Default::default());
        }
        Change::Sound(sound) => {
            let mut headset = profile.headset.take().unwrap_or_default();
            headset.bands = match sound {
                NO_SOUND => None,
                SOUND_NOW => Some(sound_now().ok_or("sound")?),
                sound => crate::headset_sound::ready_made(sound),
            };
            profile.headset = Some(headset).filter(|headset| *headset != Default::default());
        }
        Change::Background(background) => {
            profile.webcam = (!background.is_empty()).then_some(WebcamSettings { background });
        }
        Change::Together(together) => profile.lights = together.map(|together| LightsSettings { together }),
        Change::KeepWindows(false) => profile.windows = None,
        Change::KeepWindows(true) => profile.windows = Some(pointer::read().map_err(|_| "windows")?),
        Change::Voice(preset) => {
            profile.microphone = (!preset.is_empty()).then_some(MicrophoneSettings { preset });
        }
        Change::Onboard(id, 0) => {
            profile.devices.remove(&id);
        }
        Change::Onboard(id, number) => profile.devices.entry(id).or_default().onboard = Some(number),
        Change::Colour(id, colour) if colour.is_empty() => {
            profile.devices.remove(&id);
        }
        Change::Colour(id, colour) => {
            let [r, g, b] = lighting::rgb(&colour).ok_or("colour")?;
            let settings = profile.devices.entry(id).or_default();
            settings.colours = vec![("all".into(), format!("{r:02X}{g:02X}{b:02X}"))];
            settings.effects = Show::default();
        }
        Change::Look(id, look, keys) => {
            let effect = light_show::preset(&look)
                .filter(|_| !keys.is_empty())
                .ok_or("invalid")?;
            let settings = profile.devices.entry(id).or_default();
            settings.colours = Vec::new();
            settings.effects = Show {
                layers: vec![Layer { keys, effect }],
                ..Show::default()
            };
        }
    }
    Ok(())
}

/// What the equalizer plays now, every band at 0 when it is off; `None`: never set up.
fn sound_now() -> Option<[i8; rigsapp_audio::equalizer::BANDS]> {
    let kept = Settings::load(&Settings::path()?).ok()?.equalizer?;
    Some(if kept.on { kept.bands } else { Default::default() })
}

/// The keys a look lights: all of them.
fn keys_of(db: &DeviceDb, id: &str) -> Vec<String> {
    open::target_spec(db, id)
        .map(|spec| spec.keys.iter().map(|key| key.id.clone()).collect())
        .unwrap_or_default()
}

/// The ready-made look these settings are, if they are one.
fn look(settings: &DeviceSettings) -> &'static str {
    let [layer] = settings.effects.layers.as_slice() else {
        return "";
    };
    PRESETS
        .iter()
        .find(|preset| preset.effect() == layer.effect)
        .map_or("", |preset| preset.id)
}

/// The picture of a profile, by what it is called, then by its programs. `None`: nothing tells.
fn sign(name: &str, programs: &[String]) -> Option<&'static str> {
    // The words of both languages of the page, as the start of a word.
    const SIGNS: [(&str, &[&str]); 4] = [
        ("moon", &["night", "nuit", "sleep", "dodo", "soir"]),       // icon
        ("webcam", &["stream", "live", "obs", "twitch", "youtube"]), // icon
        (
            "squares-four",
            &["work", "travail", "bureau", "office", "cours", "school", "tele"],
        ), // icon
        ("game-controller", &["game", "gaming", "jeu", "fps", "moba"]), // icon
    ];
    let of = |text: &str| {
        let text = text.to_lowercase();
        let mut words = text.split(|letter: char| !letter.is_alphanumeric());
        words.find_map(|word| {
            SIGNS
                .iter()
                .find(|(_, starts)| starts.iter().any(|start| word.starts_with(start)))
                .map(|(sign, _)| *sign)
        })
    };
    of(name).or_else(|| {
        let first = programs.first()?;
        let stem = first.to_lowercase();
        let desk = [
            "chrome", "firefox", "msedge", "winword", "excel", "powerpnt", "code", "outlook",
        ];
        Some(if desk.iter().any(|known| stem.trim_end_matches(".exe") == *known) {
            "squares-four" // icon
        } else {
            of(first).unwrap_or("game-controller") // icon
        })
    })
}

/// The program chosen in Windows' dialog, by its name; `None`: the dialog was closed.
fn choose_program() -> Option<String> {
    let path = crate::setup_page::choose_any_file()?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

type Listed = Vec<(String, Result<Profile, String>)>;

/// The profiles: the files, or the demo's, changed the same way without a file.
struct Library {
    db: DeviceDb,
    demo: Option<Vec<(String, Profile)>>,
    /// The profiles changed since the page was opened, as they were then; `None`: not there.
    before: BTreeMap<String, Option<Profile>>,
    /// The active profile, before it was renamed or deleted here.
    active: Option<String>,
}

/// What a request did.
#[derive(Debug, Default, PartialEq)]
struct Done {
    /// The profile to show from now on.
    shown: Option<String>,
    /// The profiles that no longer set what they did: the active one is applied again.
    changed: Vec<String>,
}

impl Library {
    fn new(db: DeviceDb, demo: bool) -> Self {
        Self {
            demo: demo.then(|| demo_profiles(&db)),
            db,
            before: BTreeMap::new(),
            active: None,
        }
    }

    fn list(&self) -> Result<Listed, &'static str> {
        match &self.demo {
            Some(profiles) => Ok(profiles.iter().map(|(name, p)| (name.clone(), Ok(p.clone()))).collect()),
            None => Ok(profiles::list()
                .map_err(|_| "io")?
                .into_iter()
                .map(|listed| (listed.name, listed.profile))
                .collect()),
        }
    }

    fn load(&self, name: &str) -> Result<Profile, &'static str> {
        let (_, profile) = self
            .list()?
            .into_iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .ok_or("io")?;
        profile.map_err(|_| "invalid")
    }

    fn put(&mut self, name: &str, profile: &Profile) -> Result<(), &'static str> {
        match &mut self.demo {
            Some(profiles) => {
                match profiles.iter_mut().find(|(known, _)| known.eq_ignore_ascii_case(name)) {
                    Some((_, known)) => known.clone_from(profile),
                    None => profiles.push((name.to_owned(), profile.clone())),
                }
                profiles.sort_by_key(|(name, _)| name.to_lowercase());
            }
            None => {
                profiles::save(name, profile).map_err(|_| "io")?;
            }
        }
        Ok(())
    }

    fn remove(&mut self, name: &str) -> Result<(), &'static str> {
        match &mut self.demo {
            Some(profiles) => profiles.retain(|(known, _)| !known.eq_ignore_ascii_case(name)),
            None => {
                profiles::delete(name).map_err(|_| "io")?;
            }
        }
        Ok(())
    }

    /// Remembers `name` as it is, unless it was changed already since the page was opened.
    fn remember(&mut self, name: &str) {
        if !self.before.contains_key(name) {
            let now = self.load(name).ok();
            self.before.insert(name.to_owned(), now);
        }
    }

    fn remember_active(&mut self, name: &str) {
        if self.demo.is_none()
            && self.active.is_none()
            && let Ok(Some(active)) = profiles::active()
            && active.eq_ignore_ascii_case(name)
        {
            self.active = Some(active);
        }
    }

    fn can_undo(&self) -> bool {
        self.before.iter().any(|(name, then)| self.load(name).ok() != *then)
    }

    fn free_name(&self, name: &str) -> Result<(), &'static str> {
        profiles::check_name(name).map_err(|_| "name")?;
        let taken = |(known, _): &(String, _)| known.eq_ignore_ascii_case(name);
        if self.list()?.iter().any(taken) {
            return Err("duplicate");
        }
        Ok(())
    }

    fn change(&mut self, name: String, change: Change) -> Result<Done, &'static str> {
        let mut profile = self.load(&name)?;
        // A preset deleted since must not keep the rest from being changed.
        let was_fine = profile.check(&self.db).is_ok();
        let others = self.list()?;
        let sets = !matches!(
            change,
            Change::AddProgram(_) | Change::RemoveProgram(_) | Change::Hours(_)
        );
        if let Change::Hours(Some((from, until))) = change
            && let Some(wanted) = Hours::new(from, until)
            && others.iter().any(|(other, profile)| {
                let known = profile.as_ref().ok().and_then(|profile| profile.hours);
                !other.eq_ignore_ascii_case(&name) && known.is_some_and(|known| known.meets(wanted))
            })
        {
            return Err("hours");
        }
        if let (true, Change::KeepWindows(true)) = (self.demo.is_some(), &change) {
            profile.windows = Some(Pointer {
                speed: Some(6),
                ..Pointer::default()
            });
        } else {
            modify(&mut profile, change, |program| {
                others.iter().any(|(other, profile)| {
                    !other.eq_ignore_ascii_case(&name) && profile.as_ref().is_ok_and(|p| p.is_for(program))
                })
            })?;
        }
        if was_fine && profile.check(&self.db).is_err() {
            return Err("invalid");
        }
        self.remember(&name);
        self.put(&name, &profile)?;
        Ok(Done {
            shown: None,
            changed: if sets { vec![name] } else { Vec::new() },
        })
    }

    fn rename(&mut self, name: &str, new: String) -> Result<Done, &'static str> {
        if name == new {
            return Ok(Done::default());
        }
        if name.eq_ignore_ascii_case(&new) {
            profiles::check_name(&new).map_err(|_| "name")?;
        } else {
            self.free_name(&new)?;
        }
        self.remember(name);
        self.before.entry(new.clone()).or_insert(None);
        self.remember_active(name);
        match &mut self.demo {
            Some(profiles) => {
                if let Some((known, _)) = profiles.iter_mut().find(|(known, _)| known == name) {
                    known.clone_from(&new);
                }
                profiles.sort_by_key(|(name, _)| name.to_lowercase());
            }
            None => {
                profiles::rename(name, &new).map_err(|_| "io")?;
            }
        }
        Ok(Done {
            shown: Some(new),
            changed: Vec::new(),
        })
    }

    /// The profiles changed here as they were when the page was opened.
    fn undo(&mut self) -> Result<Done, &'static str> {
        let before = std::mem::take(&mut self.before);
        let gone = before.iter().filter(|(_, then)| then.is_none());
        for (name, _) in gone {
            if self.load(name).is_ok() {
                self.remove(name)?;
            }
        }
        let mut changed = Vec::new();
        for (name, then) in before {
            if let Some(profile) = then
                && self.load(&name).as_ref() != Ok(&profile)
            {
                self.put(&name, &profile)?;
                changed.push(name);
            }
        }
        if let Some(active) = self.active.take() {
            profiles::set_active(Some(&active)).map_err(|_| "io")?;
        }
        Ok(Done { shown: None, changed })
    }

    fn act(&mut self, request: Request) -> Option<Result<Done, &'static str>> {
        Some(match request {
            Request::Open => {
                self.before.clear();
                self.active = None;
                return None;
            }
            Request::Read => return None,
            Request::Create { name, source } => self.create(name, &source),
            Request::Change { name, change } => self.change(name, change),
            Request::Rename { name, new } => self.rename(&name, new),
            Request::Delete(name) => {
                self.remember(&name);
                self.remember_active(&name);
                self.remove(&name).map(|()| Done::default())
            }
            Request::Undo => self.undo(),
        })
    }

    fn create(&mut self, name: String, source: &str) -> Result<Done, &'static str> {
        self.free_name(&name)?;
        let profile = if source.is_empty() {
            Profile::default()
        } else {
            Profile {
                // One profile only is for a game, or for an hour: its copy is not.
                programs: Vec::new(),
                hours: None,
                ..self.load(source)?
            }
        };
        self.before.entry(name.clone()).or_insert(None);
        if self.demo.is_some() {
            self.put(&name, &profile)?;
        } else {
            profiles::create(&name, &profile).map_err(|_| "io")?;
        }
        Ok(Done {
            shown: Some(name),
            changed: Vec::new(),
        })
    }
}

fn demo_profiles(db: &DeviceDb) -> Vec<(String, Profile)> {
    let made = |programs: &[&str], voice: &str, mouse: u8, light: Change| {
        let mut profile = Profile {
            programs: programs.iter().map(|&program| program.to_owned()).collect(),
            ..Profile::default()
        };
        for change in [
            Change::Voice(voice.into()),
            Change::Onboard("g502x".into(), mouse),
            light,
        ] {
            let _ = modify(&mut profile, change, |_| false);
        }
        debug_assert_eq!(profile.check(db), Ok(()));
        profile
    };
    if crate::demo::whole() {
        let purple = Change::Colour("apex".into(), "7353F0".into());
        let game = made(
            &["cs2.exe", "FortniteClient-Win64-Shipping.exe"],
            "broadcast",
            2,
            purple,
        );
        return vec![("Gaming".to_owned(), game), ("Travail".to_owned(), Profile::default())];
    }
    let look = |look: &str| Change::Look("apex".into(), look.into(), keys_of(db, "apex"));
    let with = |mut profile: Profile, changes: Vec<Change>| {
        for change in changes {
            let _ = modify(&mut profile, change, |_| false);
        }
        debug_assert_eq!(profile.check(db), Ok(()));
        profile
    };
    let fortnite = ["FortniteClient-Win64-Shipping.exe"];
    vec![
        (
            "Gaming".to_owned(),
            with(
                made(&fortnite, "broadcast", 2, look("rainbow")),
                vec![Change::Volume(Some(68)), Change::Sound(4), Change::Together(Some(true))],
            ),
        ),
        (
            crate::demo::word("Travail", "Work").to_owned(),
            with(
                made(&["WINWORD.EXE", "chrome.exe"], "voice-clean", 1, look("aurora")),
                vec![Change::Volume(Some(40)), Change::Background("blur".into())],
            ),
        ),
        (
            "Stream".to_owned(),
            with(
                made(&["obs64.exe"], "broadcast", 3, look("tide")),
                vec![
                    Change::Volume(Some(60)),
                    Change::Sound(2),
                    Change::Background("charcoal".into()),
                ],
            ),
        ),
        (
            crate::demo::word("Nuit", "Night").to_owned(),
            with(
                made(&[], "", 1, look("embers")),
                vec![
                    Change::Hours(Some(NIGHT)),
                    Change::Volume(Some(24)),
                    Change::Sound(5),
                    Change::Together(Some(false)),
                ],
            ),
        ),
    ]
}

/// The colours a profile gives a keyboard: those of its effects first.
fn strip(settings: &DeviceSettings) -> Vec<Color> {
    let mut colours: Vec<[u8; 3]> = Vec::new();
    let moving = settings.effects.layers.iter().flat_map(|layer| &layer.effect.stops);
    let effects = moving.map(|stop| stop.colour.0);
    let still = settings.colours.iter().filter_map(|(_, colour)| lighting::rgb(colour));
    for colour in effects.chain(still) {
        if colours.len() < STRIP && !colours.contains(&colour) {
            colours.push(colour);
        }
    }
    colours
        .into_iter()
        .map(|[r, g, b]| Color::from_rgb_u8(r, g, b))
        .collect()
}

/// What the profile changes, device by device: those plugged in, then those it names.
fn parts(window: &AppWindow, profile: &Profile, db: &DeviceDb) -> Vec<ProfilePart> {
    let plugged: Vec<(String, String)> = window
        .get_devices()
        .iter()
        .map(|device| (device.id.to_string(), device.name.to_string()))
        // The pictures of the new design show a usual PC.
        .filter(|(id, _)| !window.get_demo() || crate::demo::whole() || ["g502x", "apex"].contains(&id.as_str()))
        .collect();
    let away = profile
        .devices
        .keys()
        .filter(|id| !plugged.iter().any(|(known, _)| known == *id))
        .map(|id| (id.clone(), String::new()));
    let count = plugged.len();
    let known: Vec<_> = window.get_navigation().iter().collect();
    let mut parts: Vec<ProfilePart> = plugged
        .iter()
        .cloned()
        .chain(away)
        .enumerate()
        .filter_map(|(at, (id, name))| {
            let spec = open::target_spec(db, &id)?;
            let settings = profile.devices.get(&id);
            let colours = settings.map(strip).unwrap_or_default();
            let mouse = spec.kind == DeviceKind::Mouse;
            let kind = if mouse { "mouse" } else { "keyboard" };
            let art = if mouse {
                share_art::Art::default()
            } else {
                share_art::keyboard(&spec, settings)
            };
            Some(ProfilePart {
                gear: known
                    .iter()
                    .find(|gear| gear.unit == id.as_str())
                    .cloned()
                    .unwrap_or_else(|| view::gear::gear(kind, &spec.name, None)),
                keys: art.keys,
                columns: art.columns,
                rows: art.rows,
                name: if name.is_empty() { spec.name.into() } else { name.into() },
                id: id.into(),
                mouse,
                alone: false,
                plugged: at < count,
                set: settings.is_some(),
                number: settings.and_then(|s| s.onboard).map_or(0, i32::from),
                colour: colours.first().copied().unwrap_or(Color::from_rgb_u8(255, 255, 255)),
                strip: ModelRc::new(VecModel::from(colours)),
                look: settings.map(look).unwrap_or_default().into(),
            })
        })
        .collect();
    parts.sort_by_key(|part| !part.mouse);
    for mouse in [true, false] {
        let alone = parts.iter().filter(|part| part.mouse == mouse).count() == 1;
        for part in parts.iter_mut().filter(|part| part.mouse == mouse) {
            part.alone = alone;
        }
    }
    parts
}

/// The voices a profile can choose, by the names the Micro page gives them: (preset, name).
fn voices(window: &AppWindow, presets: &[String]) -> Vec<(String, SharedString)> {
    let infos: Vec<PresetInfo> = presets
        .iter()
        .map(|name| PresetInfo {
            name: name.clone(),
            description: String::new(),
            builtin: false,
        })
        .collect();
    let text = window.global::<VoiceText>();
    view::voice::voices(&infos, None)
        .into_iter()
        .filter(|voice| !voice.name.is_empty())
        .map(|voice| (voice.name.to_string(), text.invoke_title(voice)))
        .collect()
}

fn strings(values: impl IntoIterator<Item = SharedString>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(values.into_iter().collect::<Vec<_>>()))
}

fn show(window: &AppWindow, listed: Listed, presets: &[String], db: &DeviceDb, shown: Option<String>) {
    let scene = window.global::<Scenes>();
    let voices = voices(window, presets);
    let known = scene.get_rows().row_data(scene.get_current().max(0) as usize);
    let wanted = shown
        .or_else(|| known.map(|row| row.name.to_string()))
        .into_iter()
        .chain([window.get_active_profile().to_string()]);
    let current = wanted
        .filter_map(|name| listed.iter().position(|(known, _)| known.eq_ignore_ascii_case(&name)))
        .next()
        .unwrap_or(0);
    let rows: Vec<ProfileRow> = listed
        .into_iter()
        .map(|(name, profile)| {
            let readable = profile.is_ok();
            let profile = profile.unwrap_or_default();
            let voice = profile.microphone.as_ref().map(|m| m.preset.as_str());
            let at = voice.and_then(|voice| voices.iter().position(|(preset, _)| preset.eq_ignore_ascii_case(voice)));
            let parts = parts(window, &profile, db);
            let headset = profile.headset.clone().unwrap_or_default();
            ProfileRow {
                from: profile.hours.map_or(-1, |hours| hours.from().into()),
                until: profile.hours.map_or(-1, |hours| hours.until().into()),
                volume: headset.volume.map_or(-1, i32::from),
                sound: match headset.bands {
                    None => 0,
                    Some(bands) => crate::headset_sound::place_of(&bands) + 1,
                },
                sounds: headset.bands.is_some(),
                background: match &profile.webcam {
                    None => 0,
                    Some(webcam) => {
                        let at = BACKGROUNDS.iter().position(|known| *known == webcam.background);
                        at.map_or(-1, |at| at as i32 + 1)
                    }
                },
                lights: profile.lights.map_or(0, |lights| if lights.together { 1 } else { 2 }),
                mouse: parts.iter().any(|part| part.mouse && part.set),
                keyboard: parts.iter().any(|part| !part.mouse && part.set),
                strip: parts
                    .iter()
                    .find(|part| part.strip.row_count() > 0)
                    .map(|part| part.strip.clone())
                    .unwrap_or_default(),
                look: parts
                    .iter()
                    .find(|part| part.strip.row_count() > 0 || !part.look.is_empty())
                    .map(|part| part.look.clone())
                    .unwrap_or_default(),
                sign: sign(&name, &profile.programs).unwrap_or("hand-tap").into(), // icon
                name: name.into(),
                readable,
                valid: readable && !profile.is_empty() && profile.check(db).is_ok(),
                empty: profile.is_empty(),
                games: strings(profile.programs.iter().map(|p| view::setup::game_name(p).into())),
                programs: strings(profile.programs.iter().map(SharedString::from)),
                windows: profile.windows.is_some_and(|windows| !windows.is_empty()),
                // 0: left alone. One that is gone is written as it is.
                voice: match (voice, at) {
                    (None, _) => 0,
                    (Some(_), Some(at)) => i32::try_from(at + 1).unwrap_or(-1),
                    (Some(_), None) => -1,
                },
                missing_voice: voice.filter(|_| at.is_none()).unwrap_or_default().into(),
                parts: ModelRc::new(VecModel::from(parts)),
            }
        })
        .collect();
    if let Some(microphone) = window.get_navigation().iter().find(|gear| gear.kind == "microphone") {
        scene.set_microphone(microphone);
    }
    let gear = |kind: &str| {
        window
            .get_navigation()
            .iter()
            .find(|gear| gear.kind == kind)
            .unwrap_or_default()
    };
    // Each time: in the language of the window.
    scene.set_hours(strings((0..48).map(|half| scene.invoke_clock(half * 30))));
    scene.set_headset(gear("headset"));
    scene.set_webcam(gear("webcam"));
    let (presets, names): (Vec<_>, Vec<_>) = voices.into_iter().unzip();
    scene.set_voices(strings([scene.get_keep()].into_iter().chain(names)));
    scene.set_presets(strings(
        [SharedString::new()]
            .into_iter()
            .chain(presets.into_iter().map(Into::into)),
    ));
    scene.set_rows(ModelRc::new(VecModel::from(rows)));
    scene.set_current(i32::try_from(current).unwrap_or(0));
}

fn worker(rx: mpsc::Receiver<Request>, window: slint::Weak<AppWindow>, demo: bool) {
    let Ok(db) = DeviceDb::builtin() else { return };
    let mut library = Library::new(db, demo);
    for mut request in rx {
        if let Request::Change {
            change: Change::AddProgram(program),
            ..
        } = &mut request
            && program.is_empty()
        {
            match choose_program() {
                Some(chosen) => *program = chosen,
                None => request = Request::Read,
            }
        }
        if let Request::Change {
            change: Change::Look(id, _, keys),
            ..
        } = &mut request
        {
            *keys = keys_of(&library.db, id);
        }
        let mut result = library.act(request);
        let listed = library.list().unwrap_or_else(|issue| {
            result = Some(Err(issue));
            Vec::new()
        });
        let folder = preset::user_preset_dir().filter(|_| !demo);
        let presets: Vec<String> = preset::list_presets(folder.as_deref())
            .map(|list| list.into_iter().map(|p| p.name).collect())
            .unwrap_or_default();
        let can_undo = library.can_undo();
        let can_sound = demo || sound_now().is_some();
        let db = library.db.clone();
        let update = window.upgrade_in_event_loop(move |window| {
            let scene = window.global::<Scenes>();
            let (done, issue) = match result {
                Some(Ok(done)) => (Some(done), ""),
                Some(Err(issue)) => (None, issue),
                None => (None, ""),
            };
            let (shown, changed) = done.map(|done| (done.shown, done.changed)).unzip();
            show(&window, listed, &presets, &db, shown.flatten());
            scene.set_can_undo(can_undo);
            scene.set_can_sound(can_sound);
            scene.set_busy(false);
            scene.set_result(issue.into());
            let Some(changed) = changed.filter(|_| !demo) else {
                return;
            };
            let active = window.get_active_profile();
            with_controller(|c| {
                // A profile may be for a game: the service follows it at once.
                c.studio(rigsapp_ipc::RequestBody::ProfilesChanged);
                if changed.iter().any(|name| name.eq_ignore_ascii_case(&active)) {
                    // What it sets now shows on the devices.
                    c.send(Command::ApplyProfile(active.to_string()));
                }
                c.send(Command::ReadProfiles);
            });
        });
        if update.is_err() {
            break;
        }
    }
}

pub fn connect(window: &AppWindow) {
    let s = window.global::<Scenes>();
    let demo = window.get_demo();
    s.on_folder(move || {
        if !demo {
            crate::open_folder("APPDATA", &["Rigsapp", "profiles"], "profiles")
        }
    });
    let (tx, rx) = mpsc::channel();
    let ui = window.as_weak();
    let submit = move |request: Request| {
        let Some(window) = ui.upgrade() else { return };
        let scene = window.global::<Scenes>();
        if scene.get_busy() {
            return;
        }
        scene.set_busy(true);
        if tx.send(request).is_err() {
            scene.set_busy(false);
            scene.set_result("io".into())
        }
    };
    let send = submit.clone();
    s.on_open(move || send(Request::Open));
    let send = submit.clone();
    s.on_reload(move || send(Request::Read));
    let send = submit.clone();
    s.on_undo(move || send(Request::Undo));
    let send = submit.clone();
    s.on_create(move |name, source| {
        send(Request::Create {
            name: name.trim().to_owned(),
            source: source.to_string(),
        });
    });
    let send = submit.clone();
    s.on_rename(move |name, new| {
        send(Request::Rename {
            name: name.to_string(),
            new: new.trim().to_owned(),
        });
    });
    let send = submit.clone();
    s.on_delete(move |name| send(Request::Delete(name.to_string())));
    let change = move |name: SharedString, change: Change| {
        submit(Request::Change {
            name: name.to_string(),
            change,
        });
    };
    let send = change.clone();
    s.on_add_program(move |name, program| {
        // The demo has no program to choose.
        if !(demo && program.is_empty()) {
            send(name, Change::AddProgram(program.to_string()));
        }
    });
    let send = change.clone();
    s.on_remove_program(move |name, program| send(name, Change::RemoveProgram(program.to_string())));
    let send = change.clone();
    s.on_set_hours(move |name, from, until| {
        let minutes = u16::try_from(from).ok().zip(u16::try_from(until).ok());
        send(name, Change::Hours(minutes));
    });
    let send = change.clone();
    s.on_set_volume(move |name, volume| send(name, Change::Volume(u8::try_from(volume).ok())));
    let send = change.clone();
    s.on_set_sound(move |name, sound| send(name, Change::Sound(sound)));
    let send = change.clone();
    s.on_set_background(move |name, at| {
        let background = usize::try_from(at - 1).ok().and_then(|at| BACKGROUNDS.get(at));
        send(
            name,
            Change::Background(background.copied().unwrap_or_default().to_owned()),
        );
    });
    let send = change.clone();
    s.on_set_lights(move |name, at| {
        send(
            name,
            Change::Together([Some(true), Some(false)].get((at - 1) as usize).copied().flatten()),
        );
    });
    s.set_night(vec![i32::from(NIGHT.0), i32::from(NIGHT.1)].as_slice().into());
    let send = change.clone();
    s.on_keep_windows(move |name, on| send(name, Change::KeepWindows(on)));
    let send = change.clone();
    s.on_set_voice(move |name, preset| send(name, Change::Voice(preset.to_string())));
    let send = change.clone();
    s.on_set_onboard(move |name, id, number| {
        send(name, Change::Onboard(id.to_string(), u8::try_from(number).unwrap_or(0)));
    });
    let send = change.clone();
    s.on_set_colour(move |name, id, colour| {
        let colour = format!("{:02X}{:02X}{:02X}", colour.red(), colour.green(), colour.blue());
        send(name, Change::Colour(id.to_string(), colour));
    });
    let send = change.clone();
    s.on_type_colour(move |name, id, colour| {
        send(
            name,
            Change::Colour(id.to_string(), colour.trim().trim_start_matches('#').to_owned()),
        );
    });
    let send = change.clone();
    s.on_set_look(move |name, id, look| send(name, Change::Look(id.to_string(), look.to_string(), Vec::new())));
    let text = window.global::<LightEditor>();
    s.set_looks(strings(PRESETS.iter().map(|preset| preset.id.into())));
    s.set_look_names(strings(
        PRESETS.iter().map(|preset| text.invoke_preset_name(preset.id.into())),
    ));
    window
        .global::<crate::Preferences>()
        .on_profile_sign(|name| sign(&name, &[]).unwrap_or("user-square").into()); // icon
    s.on_leave_alone(move |name, id| change(name, Change::Onboard(id.to_string(), 0)));
    let ui = window.as_weak();
    let _ = std::thread::Builder::new()
        .name("profile library".into())
        .spawn(move || worker(rx, ui, demo));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> Library {
        Library::new(DeviceDb::builtin().unwrap(), true)
    }

    fn names(library: &Library) -> Vec<String> {
        library.list().unwrap().into_iter().map(|(name, _)| name).collect()
    }

    fn change(library: &mut Library, name: &str, change: Change) -> Result<Done, &'static str> {
        library
            .act(Request::Change {
                name: name.into(),
                change,
            })
            .unwrap()
    }

    #[test]
    fn a_profile_changes_what_it_is_told() {
        let mut library = library();
        for (id, number) in [("g502", 2), ("g502x", 4)] {
            change(&mut library, "Travail", Change::Onboard(id.into(), number)).unwrap();
        }
        let done = change(&mut library, "Travail", Change::Colour("k70".into(), "fe5604".into())).unwrap();
        assert_eq!(done.changed, ["Travail"]);
        change(&mut library, "Travail", Change::Onboard("g502x".into(), 0)).unwrap();
        change(&mut library, "Travail", Change::Voice("raw".into())).unwrap();
        let profile = library.load("Travail").unwrap();
        assert_eq!(profile.devices["g502"].onboard, Some(2));
        assert_eq!(
            profile.devices["k70"].colours,
            [("all".to_owned(), "FE5604".to_owned())]
        );
        assert_eq!(
            (profile.devices.len(), profile.microphone.unwrap().preset),
            (2, "raw".to_owned())
        );
        for (wrong, issue) in [
            (Change::Colour("k70".into(), "bad".into()), "colour"),
            (Change::Onboard("k70".into(), 1), "invalid"),
            (Change::Colour("k70--unit-0".into(), "AA0000".into()), "invalid"),
            (Change::Voice("nobody has it".into()), "invalid"),
        ] {
            assert_eq!(change(&mut library, "Travail", wrong), Err(issue));
        }
        // A game is no reason to apply it again.
        let done = change(&mut library, "Travail", Change::AddProgram("dota2".into())).unwrap();
        assert_eq!(done, Done::default());
    }

    #[test]
    fn everything_done_on_the_page_can_be_undone() {
        let mut library = library();
        let start = library.list().unwrap();
        assert!(!library.can_undo());
        let steps = [
            Request::Create {
                name: "film".into(),
                source: "Gaming".into(),
            },
            Request::Rename {
                name: "Gaming".into(),
                new: "Jeu".into(),
            },
            Request::Rename {
                name: "Jeu".into(),
                new: "fps".into(),
            },
            Request::Delete("Travail".into()),
        ];
        for step in steps {
            library.act(step).unwrap().unwrap();
        }
        assert_eq!(names(&library), ["film", "fps"]);
        let copy = library.load("film").unwrap();
        assert!(copy.programs.is_empty() && !copy.is_empty());
        change(&mut library, "fps", Change::Voice(String::new())).unwrap();
        assert!(library.can_undo());
        let done = library.act(Request::Undo).unwrap().unwrap();
        assert!(done.changed.contains(&"Travail".to_owned()));
        assert_eq!(library.list().unwrap(), start);
        assert!(!library.can_undo());
        for (name, issue) in [("GAMING", "duplicate"), ("a/b", "name"), ("", "name")] {
            let create = Request::Create {
                name: name.into(),
                source: String::new(),
            };
            assert_eq!(library.act(create), Some(Err(issue)));
        }
    }

    #[test]
    fn a_profile_can_take_a_ready_made_look() {
        let mut library = library();
        let keys = keys_of(&library.db, "apex");
        let change_to = |look: &str| Change::Look("apex".into(), look.into(), keys.clone());
        change(&mut library, "Travail", change_to("aurora")).unwrap();
        let profile = library.load("Travail").unwrap();
        assert_eq!(look(&profile.devices["apex"]), "aurora");
        assert_eq!(change(&mut library, "Travail", change_to("nothing")), Err("invalid"));
        change(&mut library, "Travail", Change::Colour("apex".into(), "AA0000".into())).unwrap();
        assert_eq!(look(&library.load("Travail").unwrap().devices["apex"]), "");
    }

    #[test]
    fn a_profile_has_the_picture_of_what_it_is_for() {
        let programs = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
        for (name, for_programs, wanted) in [
            ("Gaming", vec![], Some("game-controller")),     // icon
            ("Mon stream", vec![], Some("webcam")),          // icon
            ("Nuit", vec!["cs2.exe"], Some("moon")),         // icon
            ("A", vec!["cs2.exe"], Some("game-controller")), // icon
            ("A", vec!["chrome.exe"], Some("squares-four")), // icon
            ("A", vec![], None),
        ] {
            assert_eq!(sign(name, &programs(&for_programs)), wanted, "{name}");
        }
    }

    #[test]
    fn a_profile_is_for_the_programs_it_is_given() {
        let mut profile = Profile::default();
        let free = |_: &str| false;
        for typed in [" cs2 ", "C:\\Games\\Portal 2\\portal2.exe", "CS2.exe"] {
            modify(&mut profile, Change::AddProgram(typed.into()), free).unwrap();
        }
        assert_eq!(profile.programs, ["cs2.exe", "portal2.exe"]);
        for (typed, taken, issue) in [
            ("a?b", false, "program"),
            ("  ", false, "program"),
            ("dota2", true, "taken"),
        ] {
            let done = modify(&mut profile, Change::AddProgram(typed.into()), |_| taken);
            assert_eq!(done, Err(issue));
        }
        modify(&mut profile, Change::RemoveProgram("cs2.exe".into()), free).unwrap();
        assert_eq!(profile.programs, ["portal2.exe"]);
    }
}
