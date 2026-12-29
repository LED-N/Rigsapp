//! The profiles page: each change goes to the profile's file at once, and to the devices when
//! the profile is the active one. What was there when the page was opened can be put back.
use crate::{AppWindow, Command, ProfilePart, ProfileRow, Scenes, VoiceText, share_art, view, with_controller};
use rigsapp_audio::preset;
use rigsapp_core::device_db::{DeviceDb, DeviceKind};
use rigsapp_core::light_show::Show;
use rigsapp_core::pointer::{self, Pointer};
use rigsapp_devices::{
    lighting, open,
    profiles::{self, DeviceSettings, MicrophoneSettings, Profile},
};
use rigsapp_ipc::PresetInfo;
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::collections::BTreeMap;
use std::sync::mpsc;

/// Colours shown of a keyboard, at most.
const STRIP: usize = 8;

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
    /// Windows' pointer, wheel and key repeat as they are now, or left alone.
    KeepWindows(bool),
    /// The voice (a preset); empty: left alone.
    Voice(String),
    /// A mouse's onboard profile, from 1; 0: left alone.
    Onboard(String, u8),
    /// One colour for a whole keyboard ("RRGGBB"); empty: left alone.
    Colour(String, String),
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
    }
    Ok(())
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
        let sets = !matches!(change, Change::AddProgram(_) | Change::RemoveProgram(_));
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
                // One profile only is for a game: its copy is not.
                programs: Vec::new(),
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
    let mut game = Profile {
        programs: vec!["cs2.exe".to_owned(), "FortniteClient-Win64-Shipping.exe".to_owned()],
        ..Profile::default()
    };
    let changes = [
        Change::Voice("broadcast".into()),
        Change::Onboard("g502x".into(), 2),
        Change::Colour("apex".into(), "7353F0".into()),
    ];
    for change in changes {
        let _ = modify(&mut game, change, |_| false);
    }
    debug_assert_eq!(game.check(db), Ok(()));
    vec![("jeu".to_owned(), game), ("normal".to_owned(), Profile::default())]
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
                plugged: at < count,
                set: settings.is_some(),
                number: settings.and_then(|s| s.onboard).map_or(0, i32::from),
                colour: colours.first().copied().unwrap_or(Color::from_rgb_u8(255, 255, 255)),
                strip: ModelRc::new(VecModel::from(colours)),
            })
        })
        .collect();
    parts.sort_by_key(|part| !part.mouse);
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
            ProfileRow {
                mouse: parts.iter().any(|part| part.mouse && part.set),
                keyboard: parts.iter().any(|part| !part.mouse && part.set),
                strip: parts
                    .iter()
                    .find(|part| part.strip.row_count() > 0)
                    .map(|part| part.strip.clone())
                    .unwrap_or_default(),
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
            change(&mut library, "normal", Change::Onboard(id.into(), number)).unwrap();
        }
        let done = change(&mut library, "normal", Change::Colour("k70".into(), "fe5604".into())).unwrap();
        assert_eq!(done.changed, ["normal"]);
        change(&mut library, "normal", Change::Onboard("g502x".into(), 0)).unwrap();
        change(&mut library, "normal", Change::Voice("raw".into())).unwrap();
        let profile = library.load("normal").unwrap();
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
            assert_eq!(change(&mut library, "normal", wrong), Err(issue));
        }
        // A game is no reason to apply it again.
        let done = change(&mut library, "normal", Change::AddProgram("dota2".into())).unwrap();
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
                source: "jeu".into(),
            },
            Request::Rename {
                name: "jeu".into(),
                new: "Jeu".into(),
            },
            Request::Rename {
                name: "Jeu".into(),
                new: "fps".into(),
            },
            Request::Delete("normal".into()),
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
        assert!(done.changed.contains(&"normal".to_owned()));
        assert_eq!(library.list().unwrap(), start);
        assert!(!library.can_undo());
        for (name, issue) in [("JEU", "duplicate"), ("a/b", "name"), ("", "name")] {
            let create = Request::Create {
                name: name.into(),
                source: String::new(),
            };
            assert_eq!(library.act(create), Some(Err(issue)));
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
