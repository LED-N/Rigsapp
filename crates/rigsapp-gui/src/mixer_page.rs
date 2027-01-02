//! The mixer owns no service or microphone state. Audio session keys and endpoint
//! IDs stay on a dedicated worker. Slint receives short-lived numeric handles.
use crate::app_icon::{self, Picture};
use crate::{AppWindow, MixLevel, MixTrack, Mixer, view, volumes_page, with_controller};
use rigsapp_core::matches::Game;
use rigsapp_core::mix_rules::MixRules;
use rigsapp_core::program_names::is_voice_chat;
use rigsapp_ipc::RequestBody;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

mod apps;
use apps::Shelf;

#[derive(Default)]
struct Row {
    id: i32,
    /// Among the applications listed first; the others are folded.
    shown: bool,
    /// The user can say where it goes.
    placeable: bool,
    program: String,
    icon: Option<Picture>,
    output: String,
    system: bool,
    volume: i32,
    muted: bool,
    level: MixLevel,
    destination: String,
    /// How loud it is there.
    copy_volume: i32,
    eligible: Vec<i32>,
}

#[derive(Default)]
struct View {
    tracks: Vec<Row>,
    outputs: Vec<(i32, String)>,
    copies: i32,
    error: &'static str,
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

enum Update {
    /// The tracks, their settings and their levels.
    Tracks(View),
    /// Only the levels of the tracks shown, in the order last sent.
    Levels(Vec<MixLevel>),
}

/// How fast a bar falls back, in widths per second. It rises at once.
const FALL_PER_SECOND: f32 = 1.8;
/// The dot stays lit this long after a sound: it does not blink between two notes.
const SOUNDING_HOLD: Duration = Duration::from_secs(1);
/// Below this level (-60 dBFS), a track counts as silent.
const AUDIBLE: f32 = 0.001;

/// How the bar of a track moves.
#[derive(Default)]
struct Needle {
    level: f32,
    read: Option<Instant>,
    sounded: Option<Instant>,
}

impl Needle {
    /// A new reading (from 0 to 1): what the track shows.
    fn read(&mut self, played: f32, now: Instant) -> MixLevel {
        let elapsed = self.read.map_or(0.0, |last| now.duration_since(last).as_secs_f32());
        self.read = Some(now);
        if played > AUDIBLE {
            self.sounded = Some(now);
        }
        // A cube root, close to how loud a sound seems: quiet music still shows.
        let reading = if played > AUDIBLE { played.cbrt().min(1.0) } else { 0.0 };
        self.level = reading.max(self.level - FALL_PER_SECOND * elapsed);
        self.shown(now)
    }

    fn shown(&self, now: Instant) -> MixLevel {
        MixLevel {
            level: self.level,
            sounding: self.sounded.is_some_and(|at| now.duration_since(at) < SOUNDING_HOLD),
        }
    }
}

fn show_levels(window: &AppWindow, levels: Vec<MixLevel>) {
    let m = window.global::<Mixer>();
    let list = m.get_levels();
    if list.row_count() != levels.len() {
        m.set_levels(model(levels));
        return;
    }
    for (i, level) in levels.into_iter().enumerate() {
        if list.row_data(i).as_ref() != Some(&level) {
            list.set_row_data(i, level)
        }
    }
}

fn show(window: &AppWindow, state: View) {
    let m = window.global::<Mixer>();
    show_levels(
        window,
        state
            .tracks
            .iter()
            .filter(|t| t.shown)
            .map(|t| t.level.clone())
            .collect(),
    );
    let none = m.get_none();
    m.set_ready(true);
    m.set_error(state.error.into());
    // The one that talks gives its name to what puts it in front.
    let talker = state.tracks.iter().find(|track| kind(&track.program) == "talk");
    m.set_talker(
        talker
            .map(|track| shown_name(&track.program))
            .unwrap_or_default()
            .into(),
    );
    m.set_copies(state.copies);
    let outputs = state.outputs.iter().map(|(_, name)| name.as_str().into()).collect();
    m.set_outputs(kept(Some(&m.get_outputs()), outputs));
    let (models, kinds): (Vec<_>, Vec<_>) = state
        .outputs
        .iter()
        .map(|(_, name)| {
            let model = volumes_page::model(name);
            let known = view::gear::heard(model, window.get_navigation().iter());
            (
                slint::SharedString::from(model),
                slint::SharedString::from(sounds_from(name, &known.kind)),
            )
        })
        .unzip();
    m.set_output_models(kept(Some(&m.get_output_models()), models));
    m.set_output_kinds(kept(Some(&m.get_output_kinds()), kinds));
    let (shown, others): (Vec<_>, Vec<_>) = state.tracks.into_iter().partition(|t| t.shown);
    if let Some(tracks) = updated(&m.get_tracks(), shown, &state.outputs, &none) {
        m.set_tracks(tracks);
    }
    if let Some(tracks) = updated(&m.get_others(), others, &state.outputs, &none) {
        m.set_others(tracks);
    }
}

/// Brings a list of tracks up to date, or gives the one that replaces it.
fn updated(
    list: &ModelRc<MixTrack>,
    rows: Vec<Row>,
    outputs: &[(i32, String)],
    none: &slint::SharedString,
) -> Option<ModelRc<MixTrack>> {
    let mut tracks = Vec::new();
    for (i, t) in rows.into_iter().enumerate() {
        // "Nowhere else", then where it may go.
        let mut choices = Vec::new();
        let mut keys = Vec::new();
        if !t.eligible.is_empty() {
            choices.push(none.clone());
            keys.push(-1);
        }
        for ((id, name), _) in outputs.iter().zip(&t.eligible).filter(|(_, can)| **can != 0) {
            choices.push(name.as_str().into());
            keys.push(*id);
        }
        // Where it goes already, whatever Windows says of it now.
        let going = choices.iter().position(|name| *name == t.destination);
        let old = list.row_data(i);
        tracks.push(MixTrack {
            id: t.id,
            letter: letter(&t.program).into(),
            program: shown_name(&t.program).into(),
            hue: t
                .icon
                .as_ref()
                .and_then(app_icon::hue)
                .map(|[r, g, b]| slint::Color::from_rgb_u8(r, g, b))
                .unwrap_or_default(),
            icon: t.icon.map(slint::Image::from_rgba8_premultiplied).unwrap_or_default(),
            output: t.output.into(),
            system: t.system,
            kind: kind(&t.program).into(),
            placeable: t.placeable,
            volume: t.volume,
            muted: t.muted,
            destination: t.destination.into(),
            copy_volume: t.copy_volume,
            choice: going.map_or(0, |index| index as i32),
            choices: kept(old.as_ref().map(|old| &old.choices), choices),
            keys: kept(old.as_ref().map(|old| &old.keys), keys),
        });
    }
    // Preserve keyboard focus and the slider under the pointer across meter updates.
    if list.iter().map(|t| t.id).eq(tracks.iter().map(|t| t.id)) {
        for (i, t) in tracks.into_iter().enumerate() {
            if list.row_data(i).as_ref() != Some(&t) {
                list.set_row_data(i, t)
            }
        }
        None
    } else {
        Some(model(tracks))
    }
}

/// The same list when nothing changed: the menu open on it stays.
fn kept<T: Clone + PartialEq + 'static>(old: Option<&ModelRc<T>>, items: Vec<T>) -> ModelRc<T> {
    match old {
        Some(old) if old.iter().eq(items.iter().cloned()) => old.clone(),
        _ => model(items),
    }
}

/// Windows gives the file's name: "chrome" reads better as "Chrome".
pub fn shown_name(program: &str) -> String {
    let mut letters = program.chars();
    match letters.next() {
        Some(first) if !program.contains(char::is_uppercase) => first.to_uppercase().chain(letters).collect(),
        _ => program.to_owned(),
    }
}

/// What a program is for, when it is a known one: it gives its column its colour.
fn kind(program: &str) -> &'static str {
    const MUSIC: [&str; 9] = [
        "spotify",
        "deezer",
        "itunes",
        "applemusic",
        "tidal",
        "amazon music",
        "vlc",
        "foobar2000",
        "wmplayer",
    ];
    // Without the name of a known game, that is how the big engines call theirs.
    const GAME: [&str; 9] = [
        "valorant-win64-shipping",
        "genshinimpact",
        "gta5",
        "gta5_enhanced",
        "robloxplayerbeta",
        "rainbowsix",
        "eldenring",
        "fortnite",
        "bg3",
    ];
    let name = program.to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if is_voice_chat(name) {
        "talk"
    } else if MUSIC.contains(&name) {
        "music"
    } else if GAME.contains(&name)
        || name.ends_with("-win64-shipping")
        || name.ends_with("-wingdk-shipping")
        // Java plays other things too.
        || Game::of_program(&format!("{name}.exe")).is_some_and(|game| game != Game::Minecraft)
    {
        "game"
    } else {
        ""
    }
}

/// What an output is: "headset", "screen" (by its cable) or "speakers".
fn sounds_from(name: &str, kind: &str) -> &'static str {
    let name = name.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if kind == "headset" || says(&["headphone", "headset", "casque", "écouteur"]) {
        "headset"
    } else if says(&[
        "nvidia high",
        "nvidia output",
        "amd high definition",
        "intel(r) display",
        "hdmi",
        "displayport",
    ]) {
        "screen"
    } else {
        "speakers"
    }
}

/// Stands for a program without an icon.
fn letter(program: &str) -> String {
    program.chars().take(1).flat_map(char::to_uppercase).collect()
}

enum Action {
    Watch(bool),
    /// Only the tracks and their volumes, for the home page.
    Glance(bool),
    Volume(i32, i32),
    Mute(i32, bool),
    /// On its second output.
    CopyVolume(i32, i32),
    Start(i32, i32),
    Stop(i32),
    /// In the list, or among the others.
    Place(i32, bool),
    StopAll,
}

pub fn connect(window: &AppWindow) {
    let mixer = window.global::<Mixer>();
    let weak = window.as_weak();
    let demo = window.get_demo();
    let (tx, rx) = mpsc::channel();
    let send = move |event| {
        let _ = tx.send(event);
    };
    // How wide the icons are drawn, in pixels of the display the window is on.
    let side = Arc::new(AtomicU32::new(app_icon::side(1.0)));
    let measure = {
        let (weak, side) = (window.as_weak(), side.clone());
        move || {
            if let Some(window) = weak.upgrade() {
                side.store(app_icon::side(window.window().scale_factor()), Ordering::Relaxed);
            }
        }
    };
    let (cmd, measured) = (send.clone(), measure.clone());
    mixer.on_watch(move |visible| {
        measured();
        cmd(Action::Watch(visible));
    });
    let cmd = send.clone();
    mixer.on_glance(move |visible| {
        measure();
        cmd(Action::Glance(visible));
    });
    let cmd = send.clone();
    mixer.on_volume(move |id, v| cmd(Action::Volume(id, v)));
    let cmd = send.clone();
    mixer.on_mute(move |id, v| cmd(Action::Mute(id, v)));
    let cmd = send.clone();
    mixer.on_copy_volume(move |id, v| cmd(Action::CopyVolume(id, v)));
    let cmd = send.clone();
    mixer.on_copy(move |id, out| {
        cmd(Action::Stop(id));
        if out >= 0 {
            cmd(Action::Start(id, out));
        }
    });
    let cmd = send.clone();
    mixer.on_copy_to(move |track, output| {
        let place = track.choices.iter().position(|name| name == output);
        if let Some(key) = place.and_then(|place| track.keys.row_data(place)) {
            cmd(Action::Stop(track.id));
            cmd(Action::Start(track.id, key));
        }
    });
    let cmd = send.clone();
    mixer.on_place(move |id, shown| cmd(Action::Place(id, shown)));
    mixer.on_stop_all(move || send(Action::StopAll));
    let rules = {
        let weak = window.as_weak();
        move || {
            if let Some(window) = weak.upgrade() {
                let mixer = window.global::<Mixer>();
                let rules = MixRules {
                    talk_first: mixer.get_talk_first(),
                    even: mixer.get_even(),
                };
                with_controller(|c| c.studio(RequestBody::SetMixRules { rules }));
            }
        }
    };
    mixer.on_rules_changed(rules);
    mixer.on_windows(move || {
        if !demo {
            let _ = std::process::Command::new("explorer.exe")
                .arg("ms-settings:apps-volume")
                .spawn();
        }
    });
    let _ = std::thread::Builder::new()
        .name("mixer controls".into())
        .spawn(move || {
            let post = move |update| {
                weak.upgrade_in_event_loop(move |window| match update {
                    Update::Tracks(view) => show(&window, view),
                    Update::Levels(levels) => show_levels(&window, levels),
                })
                .is_ok()
            };
            if demo {
                demo_worker(rx, &side, post)
            } else {
                #[cfg(windows)]
                live::worker(rx, &side, post);
            }
        });
}

fn demo_worker(rx: Receiver<Action>, side: &AtomicU32, post: impl Fn(Update) -> bool) {
    // Two that play, one that never did, and Windows' own sounds; or the usual PC of the
    // pictures of the new design, whose sounds move.
    let usual = !crate::demo::whole();
    let names = if usual {
        ["Discord", "Spotify", "fortnite", ""]
    } else {
        ["Spotify", "fortnite", "ScreenApp", ""]
    };
    let mut levels = if usual { [73, 42, 80, 24] } else { [74, 52, 100, 30] };
    let mut copies = [100, 60, 80, 100];
    let mut mute = [false; 4];
    let mut copied = [false, usual, false, false];
    let mut shown = [true, true, usual, true];
    let playing = if usual {
        [0.86, 0.66, 0.57, 0.74]
    } else {
        [0.52, 0.27, 0.0, 0.0]
    };
    let can = if usual { 0..4 } else { 0..2 };
    let mut outputs = vec![
        (1, "Speakers (HyperX Cloud Alpha Wireless)".to_owned()),
        (2, "Speakers (Realtek Audio)".to_owned()),
    ];
    if usual {
        outputs.push((3, "LG UltraGear (NVIDIA High Definition Audio)".to_owned()));
    }
    let mut places = [String::new(), outputs[1].1.clone(), String::new(), String::new()];
    let mut icon = None;
    let started = Instant::now();
    let mut watched = false;
    loop {
        // Asleep but for the commands, unless its sounds move.
        let action = if usual && watched {
            match rx.recv_timeout(Duration::from_millis(60)) {
                Err(RecvTimeoutError::Timeout) => {
                    let time = started.elapsed().as_secs_f32();
                    let moved = (0..4)
                        .filter(|&i| shown[i])
                        .map(|i| {
                            let beat =
                                (time * (2.1 + i as f32 * 0.7) + i as f32).sin() * (time * 5.3 + i as f32 * 2.0).sin();
                            MixLevel {
                                level: if mute[i] {
                                    0.0
                                } else {
                                    (playing[i] + beat * 0.14).clamp(0.0, 1.0)
                                },
                                sounding: !mute[i],
                            }
                        })
                        .collect();
                    if !post(Update::Levels(moved)) {
                        break;
                    }
                    continue;
                }
                answer => answer.ok(),
            }
        } else {
            rx.recv().ok()
        };
        let Some(action) = action else { break };
        match action {
            Action::Watch(on) | Action::Glance(on) => {
                watched = on;
                if !on {
                    continue;
                }
            }
            Action::Volume(i, v) if (0..4).contains(&i) => levels[i as usize] = v,
            Action::CopyVolume(i, v) if (0..4).contains(&i) => copies[i as usize] = v,
            Action::Mute(i, v) if (0..4).contains(&i) => mute[i as usize] = v,
            Action::Start(i, to) if can.contains(&i) && to > 1 => {
                copied[i as usize] = true;
                if let Some((_, name)) = outputs.iter().find(|(id, _)| *id == to) {
                    places[i as usize].clone_from(name);
                }
            }
            Action::Place(i, v) if (0..4).contains(&i) => shown[i as usize] = v,
            Action::Stop(i) if (0..4).contains(&i) => copied[i as usize] = false,
            Action::StopAll => copied.fill(false),
            _ => {}
        }
        // Only the first one has one.
        let icon = icon.get_or_insert_with(|| app_icon::made_up([0x4F, 0xB8, 0x7A], side.load(Ordering::Relaxed)));
        let tracks = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| Row {
                id: i as i32,
                shown: shown[i],
                placeable: true,
                program: name.into(),
                icon: (i == 0).then(|| icon.clone()),
                output: outputs[usize::from(usual && i == 3)].1.clone(),
                system: i == 3,
                volume: levels[i],
                muted: mute[i],
                level: MixLevel {
                    level: if mute[i] { 0.0 } else { playing[i] },
                    sounding: playing[i] > 0.0 && !mute[i],
                },
                destination: if copied[i] { places[i].clone() } else { String::new() },
                copy_volume: copies[i],
                eligible: if can.contains(&(i as i32)) {
                    outputs.iter().map(|(id, _)| i32::from(*id > 1)).collect()
                } else {
                    Vec::new()
                },
            })
            .collect();
        if !post(Update::Tracks(View {
            tracks,
            outputs: outputs.clone(),
            copies: copied.iter().filter(|v| **v).count() as i32,
            error: "",
        })) {
            break;
        }
    }
}

#[cfg(windows)]
mod live {
    use super::*;
    use rigsapp_audio::mixer::{self, Change, CopyStream, Key, Meters, Snapshot};
    use std::path::PathBuf;

    /// Between two readings of the levels. Windows wakes a thread every 15.6 ms: two of them.
    const LEVELS: Duration = Duration::from_millis(30);
    /// Between two lists of the sessions: on the mixer page, then for a copy, then for the menu.
    const TRACKS: Duration = Duration::from_millis(500);
    const COPIES: Duration = Duration::from_millis(2000);
    const HOME: Duration = Duration::from_millis(5000);

    /// Between two readings of the levels for the menu's small columns.
    const GLANCES: Duration = Duration::from_millis(60);

    struct Route {
        stream: CopyStream,
        name: String,
        destination: String,
        key: Key,
        /// 0 to 100, whatever the volume of the program itself.
        volume: u8,
    }

    /// A row: an application, and its sessions' places in the snapshot.
    struct App {
        id: i32,
        name: String,
        sessions: Vec<usize>,
        shown: bool,
    }

    /// The programs' icons, each read once: a session asks for its program's file when it
    /// appears, and a file is opened the first time only. What has none is remembered too.
    #[derive(Default)]
    struct Icons {
        side: u32,
        sessions: HashMap<Key, Option<Picture>>,
        files: HashMap<PathBuf, Option<Picture>>,
    }

    impl Icons {
        /// The window moved to a display of another scale: they are read again.
        fn sized(&mut self, side: u32) {
            if self.side != side {
                *self = Self {
                    side,
                    ..Self::default()
                };
            }
        }

        fn of(&mut self, channel: &mixer::Channel) -> Option<Picture> {
            if channel.system {
                return None;
            }
            if let Some(known) = self.sessions.get(&channel.key) {
                return known.clone();
            }
            let icon = rigsapp_core::process_list::program_file(channel.program_id()).and_then(|file| {
                let side = self.side;
                self.files
                    .entry(file)
                    .or_insert_with_key(|file| app_icon::read(file, side))
                    .clone()
            });
            self.sessions.insert(channel.key.clone(), icon.clone());
            icon
        }
    }

    struct Desk {
        snapshot: Snapshot,
        apps: Vec<App>,
        shelf: Shelf,
        meters: Option<Meters>,
        needles: HashMap<String, Needle>,
        ids: HashMap<String, i32>,
        icons: Icons,
        outputs: HashMap<String, i32>,
        /// By process: an application may take several.
        routes: HashMap<u32, Route>,
        next: i32,
        error: &'static str,
        visible: bool,
        glanced: bool,
    }
    impl Desk {
        fn new() -> Self {
            Self {
                snapshot: Snapshot::default(),
                apps: Vec::new(),
                shelf: Shelf::load(),
                meters: None,
                needles: HashMap::new(),
                ids: HashMap::new(),
                icons: Icons::default(),
                outputs: HashMap::new(),
                routes: HashMap::new(),
                next: 0,
                error: "",
                visible: false,
                glanced: false,
            }
        }

        /// Someone sees the tracks, or a copy plays.
        fn needed(&self) -> bool {
            self.seen() || !self.routes.is_empty()
        }

        fn seen(&self) -> bool {
            self.visible || self.glanced
        }

        fn watched(&mut self) {
            if !self.seen() {
                self.needles.clear();
                if let Some(meters) = &mut self.meters {
                    meters.rest();
                }
            }
        }

        fn apply(&mut self, action: Action) {
            let id = match action {
                Action::Watch(show) => {
                    self.visible = show;
                    self.watched();
                    return;
                }
                Action::Glance(show) => {
                    self.glanced = show;
                    self.watched();
                    return;
                }
                Action::StopAll => {
                    self.routes.clear();
                    self.error = "";
                    return;
                }
                Action::Volume(id, _)
                | Action::Mute(id, _)
                | Action::CopyVolume(id, _)
                | Action::Stop(id)
                | Action::Place(id, _)
                | Action::Start(id, _) => id,
            };
            self.error = "";
            let Some(app) = self.apps.iter().find(|app| app.id == id) else {
                self.error = "session";
                return;
            };
            let sessions: Vec<_> = app.sessions.iter().map(|at| &self.snapshot.channels[*at]).collect();
            match action {
                Action::Start(_, destination) => {
                    let Some(out) = self
                        .snapshot
                        .outputs
                        .iter()
                        .find(|d| self.outputs.get(&d.id) == Some(&destination))
                    else {
                        self.error = "copy";
                        return;
                    };
                    // Each process once, and none that another one's copy has already.
                    let mut sources: Vec<&mixer::Channel> = Vec::new();
                    for c in &sessions {
                        if self.snapshot.can_copy(&c.key, &out.id)
                            && !sources.iter().any(|s| s.process_id() == c.process_id())
                            && !sessions
                                .iter()
                                .any(|other| c.is_within(other) && self.snapshot.can_copy(&other.key, &out.id))
                        {
                            sources.push(c);
                        }
                    }
                    let mut started = false;
                    for c in sources {
                        if self.routes.len() >= 8 || self.routes.contains_key(&c.process_id()) {
                            continue;
                        }
                        if let Ok(stream) = CopyStream::start(c.key.clone(), out.id.clone()) {
                            started = true;
                            self.routes.insert(
                                c.process_id(),
                                Route {
                                    stream,
                                    name: out.name.clone(),
                                    destination: out.id.clone(),
                                    key: c.key.clone(),
                                    // As loud as it was: nobody is startled.
                                    volume: c.volume,
                                },
                            );
                        }
                    }
                    if !started {
                        self.error = "copy";
                    }
                }
                Action::Stop(_) => {
                    for c in sessions {
                        self.routes.remove(&c.process_id());
                    }
                }
                Action::CopyVolume(_, v) => {
                    for c in sessions {
                        if let Some(route) = self.routes.get_mut(&c.process_id()) {
                            route.volume = v.clamp(0, 100) as u8;
                            route.stream.set_volume(route.volume, c.volume);
                        }
                    }
                }
                Action::Place(_, shown) => self.shelf.place(&app.name, shown),
                Action::Volume(_, _) | Action::Mute(_, _) => {
                    let change = match action {
                        Action::Volume(_, v) => Change::Volume(v.clamp(0, 100) as u8),
                        Action::Mute(_, v) => Change::Mute(v),
                        _ => unreachable!(),
                    };
                    // One may have ended since: the others still follow.
                    let mut done = false;
                    for c in sessions {
                        done |= mixer::change(&c.key, change).is_ok();
                        // What is copied follows the program: brought back to its own.
                        if let Change::Volume(own) = change
                            && let Some(route) = self.routes.get(&c.process_id())
                        {
                            route.stream.set_volume(route.volume, own);
                        }
                    }
                    if !done {
                        self.error = "session";
                    }
                    // Back at 100 %, it does not leave from under the pointer.
                    self.shelf.noticed(&app.name, Instant::now());
                }
                _ => unreachable!(),
            }
        }
        fn refresh(&mut self) -> View {
            if self.meters.is_none() && self.seen() {
                self.meters = Meters::new().ok();
            }
            match self.meters.as_mut().map_or_else(mixer::snapshot, Meters::snapshot) {
                Ok(s) => {
                    self.snapshot = s;
                    if self.error == "scan" {
                        self.error = ""
                    }
                }
                Err(_) => {
                    self.error = "scan";
                    self.snapshot = Snapshot::default();
                }
            }
            let now = Instant::now();
            let s = &self.snapshot;
            let ended: Vec<_> = self
                .routes
                .iter()
                .filter_map(|(&pid, r)| (r.stream.finished() || !s.can_copy(&r.key, &r.destination)).then_some(pid))
                .collect();
            for pid in ended {
                if let Some(r) = self.routes.remove(&pid)
                    && r.stream.finished()
                    && r.stream.stop().is_err()
                {
                    self.error = "copy"
                }
            }
            let identities: Vec<_> = s
                .channels
                .iter()
                .map(|c| apps::identity(c.system, &c.name, c.process_id()))
                .collect();
            self.ids.retain(|app, _| identities.contains(app));
            self.needles.retain(|app, _| identities.contains(app));
            self.icons
                .sessions
                .retain(|key, _| s.channels.iter().any(|c| &c.key == key));
            self.outputs.retain(|key, _| s.outputs.iter().any(|d| &d.id == key));
            let outputs = s
                .outputs
                .iter()
                .map(|d| {
                    let id = *self.outputs.entry(d.id.clone()).or_insert_with(|| {
                        self.next += 1;
                        self.next
                    });
                    (id, d.name.clone())
                })
                .collect();
            let mut copies = 0;
            let mut tracks = Vec::new();
            self.apps.clear();
            for (app, places) in apps::gather(&identities) {
                let id = *self.ids.entry(app.clone()).or_insert_with(|| {
                    self.next += 1;
                    self.next
                });
                let sessions: Vec<_> = places.iter().map(|at| &s.channels[*at]).collect();
                let first = sessions[0];
                let (volume, muted) = apps::volume(sessions.iter().map(|c| (c.volume, c.mute)));
                let changed = sessions.iter().any(|c| c.mute || c.volume < 100);
                let shown = self.shelf.shows(&app, changed, now);
                let mut names: Vec<&str> = Vec::new();
                for c in &sessions {
                    if !names.contains(&c.output.as_str()) {
                        names.push(&c.output);
                    }
                }
                let eligible = if sessions.iter().any(|c| c.can_copy) {
                    s.outputs
                        .iter()
                        .map(|d| i32::from(sessions.iter().any(|c| s.can_copy(&c.key, &d.id))))
                        .collect()
                } else {
                    Vec::new()
                };
                let route = sessions.iter().find_map(|c| self.routes.get(&c.process_id()));
                copies += i32::from(route.is_some());
                tracks.push(Row {
                    id,
                    shown,
                    placeable: apps::known(&app),
                    icon: sessions.iter().find_map(|c| self.icons.of(c)),
                    // Windows' own sounds go by no program's name, nor by its first letter.
                    program: if first.system {
                        String::new()
                    } else {
                        first.name.strip_suffix(".exe").unwrap_or(&first.name).into()
                    },
                    output: names.join(", "),
                    system: first.system,
                    volume: volume.into(),
                    muted,
                    level: self.needles.get(&app).map(|n| n.shown(now)).unwrap_or_default(),
                    destination: route.map(|r| r.name.clone()).unwrap_or_default(),
                    copy_volume: route.map_or(100, |r| r.volume.into()),
                    eligible,
                });
                self.apps.push(App {
                    id,
                    name: app,
                    sessions: places,
                    shown,
                });
            }
            View {
                tracks,
                outputs,
                copies,
                error: self.error,
            }
        }
        /// What each track shown plays now, in the order of the last `refresh`, and whether one
        /// of the others has just been heard: the list changes.
        fn levels(&mut self) -> (Vec<MixLevel>, bool) {
            let Some(meters) = &mut self.meters else {
                return (Vec::new(), false);
            };
            let mut levels = Vec::new();
            let mut joins = false;
            for app in &self.apps {
                let played = app
                    .sessions
                    .iter()
                    .map(|at| &self.snapshot.channels[*at])
                    .map(|c| if c.mute { 0.0 } else { meters.level(c) })
                    .fold(0.0, f32::max);
                let now = Instant::now();
                if played > AUDIBLE {
                    joins |= self.shelf.noticed(&app.name, now) && !app.shown;
                }
                if app.shown {
                    levels.push(self.needles.entry(app.name.clone()).or_default().read(played, now));
                }
            }
            (levels, joins)
        }
    }
    pub(super) fn worker(rx: Receiver<Action>, side: &AtomicU32, post: impl Fn(Update) -> bool) {
        let mut desk = Desk::new();
        let mut listed = Instant::now();
        let mut shown = Vec::new();
        loop {
            let mut acted = true;
            let every = if desk.visible {
                TRACKS
            } else if desk.routes.is_empty() {
                HOME
            } else {
                COPIES
            };
            if !desk.needed() {
                let Ok(action) = rx.recv() else { break };
                desk.apply(action)
            } else {
                let wait = if desk.visible {
                    LEVELS
                } else if desk.glanced {
                    GLANCES
                } else {
                    every.saturating_sub(listed.elapsed())
                };
                match rx.recv_timeout(wait) {
                    Ok(action) => desk.apply(action),
                    Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => acted = false,
                }
            }
            let mut last_volume = HashMap::new();
            let mut last_copy = HashMap::new();
            for action in rx.try_iter() {
                if let Action::Volume(id, v) = action {
                    last_volume.insert(id, v);
                } else if let Action::CopyVolume(id, v) = action {
                    last_copy.insert(id, v);
                } else {
                    desk.apply(action)
                }
            }
            for (id, v) in last_volume {
                desk.apply(Action::Volume(id, v))
            }
            for (id, v) in last_copy {
                desk.apply(Action::CopyVolume(id, v))
            }
            // Nobody looks at the needles any longer: they fall, instead of staying where they were.
            if !desk.seen() && !shown.is_empty() {
                let still = vec![MixLevel::default(); shown.len()];
                shown.clear();
                if !post(Update::Levels(still)) {
                    break;
                }
            }
            if !desk.needed() {
                continue;
            }
            if acted || listed.elapsed() >= every {
                listed = Instant::now();
                // The order may change: the levels are sent again.
                shown.clear();
                desk.icons.sized(side.load(Ordering::Relaxed));
                if !post(Update::Tracks(desk.refresh())) {
                    break;
                }
            }
            if desk.seen() {
                let (levels, joins) = desk.levels();
                if joins {
                    // Its row now, not at the next list.
                    shown.clear();
                    if !post(Update::Tracks(desk.refresh())) {
                        break;
                    }
                }
                // Silence redraws nothing.
                else if levels != shown {
                    shown.clone_from(&levels);
                    if !post(Update::Levels(levels)) {
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_known_by_its_name() {
        for (name, kind, wanted) in [
            ("Speakers (HyperX Cloud Alpha Wireless)", "headset", "headset"),
            ("Headphones (Realtek Audio)", "", "headset"),
            ("LG UltraGear (NVIDIA High Definition Audio)", "", "screen"),
            ("Speakers (Realtek Audio)", "", "speakers"),
        ] {
            assert_eq!(sounds_from(name, kind), wanted, "{name}");
        }
    }

    #[test]
    fn a_program_is_shown_with_a_capital() {
        assert_eq!(
            ["chrome", "Discord", "javaw64", "VRChat", ""].map(shown_name),
            ["Chrome", "Discord", "Javaw64", "VRChat", ""]
        );
        assert_eq!(["chrome", "écho", ""].map(letter), ["C", "É", ""]);
    }

    #[test]
    fn a_bar_rises_at_once_falls_smoothly_and_its_dot_goes_out() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut needle = Needle::default();
        assert_eq!(needle.read(0.0, at(0)), MixLevel::default());
        let loud = needle.read(0.125, at(30));
        assert!((loud.level - 0.5).abs() < 1e-6 && loud.sounding);
        let falling = needle.read(0.0, at(130));
        assert!((falling.level - 0.32).abs() < 1e-3 && falling.sounding);
        let silent = needle.read(0.0005, at(1_100));
        assert_eq!(silent, MixLevel::default());
    }
}
