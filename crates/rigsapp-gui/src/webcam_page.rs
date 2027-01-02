//! The webcam page. The window asks the camera itself, as for the mixer: one worker thread
//! holds it while the page is shown, and sleeps otherwise. What the user sets is kept
//! (`webcams.json`) for the service, which gives it back to the camera when it comes back.
//!
//! The preview is off until the user asks for it, and stops with the page, the window reduced
//! or closed: the camera's light then goes off.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::log;
use rigsapp_devices::webcam::background::{self, Choice, Kind, Module, REFUSED, Store, UNCHANGED, Wall};
use rigsapp_devices::webcam::presets::{Preset, Presets};
use rigsapp_devices::webcam::simulated::Simulated;
use rigsapp_devices::webcam::{
    self, Adjust, Adjustment, Camera, Control, Look, Port, Reading, Saved, Setting, Settings,
};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};

use crate::hardware_page::update_list;
use crate::setup_page::choose_picture;
use crate::{AppWindow, Overview, Sitting, Webcam, WebcamBackground, WebcamPreset, WebcamSetting};

pub const PAGE: i32 = 10;

/// After the last change, before the settings are kept: a slider being dragged writes once.
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// A webcam just plugged in: the service gives it its settings back first (1.5 s), then the
/// page reads them.
const SETTLE: Duration = Duration::from_millis(2500);
/// Closing the window waits this long for the last changes to be kept and the camera released.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// After the last zoom or colour of ours, before Windows is asked to give them to every program:
/// not under the hand that drags the slider.
const ASK_DELAY: Duration = Duration::from_millis(1500);

/// A preview without a new picture for this long is over: a camera just opened takes a few
/// seconds.
const SILENCE: Duration = Duration::from_secs(12);

type Picture = SharedPixelBuffer<Rgba8Pixel>;

enum Action {
    Watch(bool),
    /// A webcam came or went.
    Changed,
    Retry,
    Choose(usize),
    Set(Control, Setting),
    /// What Rigsapp does to the picture itself.
    Adjust(Adjustment, i32),
    Look(Look),
    /// The user's own presets, by name.
    Preset(String),
    SavePreset(String),
    DeletePreset(String),
    Reset,
    /// Everything as it was when the page opened.
    Undo,
    Preview(bool),
    /// What to put behind the person, by its name on the page.
    Background(String),
    Blur(u8),
    OpenPicture,
    /// The user's own picture.
    Picture(PathBuf),
    /// The module that gives the effect to every program: added, or taken off.
    Effects(bool),
    /// The setup asked for that has ended; `false`: it failed.
    EffectsDone(bool),
    /// The preview numbered so shows its first picture (`None`), or ended.
    PreviewNews(u32, Option<(&'static str, String)>),
    Close(Sender<()>),
}

/// Held as long as the window is open.
pub struct Page(Sender<Action>);

impl Drop for Page {
    fn drop(&mut self) {
        let (done, wait) = mpsc::channel();
        if self.0.send(Action::Close(done)).is_ok() {
            let _ = wait.recv_timeout(CLOSE_WAIT);
        }
    }
}

pub fn connect(window: &AppWindow) -> Page {
    let page = window.global::<Webcam>();
    let demo = window.get_demo();
    let (sender, actions) = mpsc::channel();
    let send = {
        let sender = sender.clone();
        move |action| {
            let _ = sender.send(action);
        }
    };
    let act = send.clone();
    page.on_watch(move |shown| act(Action::Watch(shown)));
    let act = send.clone();
    page.on_choose(move |index| act(Action::Choose(usize::try_from(index).unwrap_or(usize::MAX))));
    let act = send.clone();
    page.on_set(move |id, value, auto| {
        if let Some(control) = Control::from_id(&id) {
            act(Action::Set(control, Setting { value, auto }));
        } else if let Some(adjustment) = Adjustment::from_id(&id) {
            act(Action::Adjust(adjustment, value));
        }
    });
    let act = send.clone();
    page.on_set_look(move |id| {
        if let Some(look) = Look::from_id(&id) {
            act(Action::Look(look));
        }
    });
    let act = send.clone();
    page.on_reset(move || act(Action::Reset));
    let act = send.clone();
    page.on_undo(move || act(Action::Undo));
    let act = send.clone();
    page.on_set_soft(move |soft| act(Action::Adjust(Adjustment::Sharp, i32::from(!soft))));
    let act = send.clone();
    page.on_use_preset(move |name| act(Action::Preset(name.into())));
    let act = send.clone();
    page.on_save_preset(move |name| act(Action::SavePreset(name.into())));
    let act = send.clone();
    page.on_delete_preset(move |name| act(Action::DeletePreset(name.into())));
    let act = send.clone();
    page.on_retry(move || act(Action::Retry));
    let act = send.clone();
    page.on_set_background(move |id| act(Action::Background(id.into())));
    let act = send.clone();
    page.on_set_blur(move |strength| act(Action::Blur(strength.clamp(1, 100) as u8)));
    let act = send.clone();
    page.on_open_picture(move || act(Action::OpenPicture));
    let act = send.clone();
    page.on_set_effects(move |on| act(Action::Effects(on)));
    page.set_installer(demo || setup().is_some());
    page.on_show_preview(move |on| send(Action::Preview(on)));
    page.on_privacy_settings(move || {
        if !demo {
            let _ = std::process::Command::new("explorer.exe")
                .arg("ms-settings:privacy-webcam")
                .spawn();
        }
    });
    let weak = window.as_weak();
    let own = sender.clone();
    let started = thread::Builder::new().name("webcam page".to_owned()).spawn(move || {
        // Its calls only wake this thread.
        #[cfg(windows)]
        let _watch = (!demo).then(|| {
            let news = own.clone();
            webcam::CameraWatch::start(move || {
                let _ = news.send(Action::Changed);
            })
        });
        Desk::new(weak, own, demo).run(&actions);
    });
    if let Err(error) = started {
        log::line(format_args!("The webcam page's thread did not start ({error})."));
    }
    Page(sender)
}

/// The worker's side: the cameras plugged in, and the one shown.
struct Desk {
    window: slint::Weak<AppWindow>,
    /// For what the preview says.
    news: Sender<Action>,
    demo: bool,
    /// The page is on screen.
    shown: bool,
    cameras: Vec<Camera>,
    /// The camera shown, by path: it stays the one shown while others come and go.
    chosen: Option<String>,
    port: Option<Box<dyn Port>>,
    readings: Vec<Reading>,
    /// The camera and what is put behind the user, as the page found them.
    opened: Option<(Preset, Choice)>,
    problem: (&'static str, String),
    /// What is to be kept for the camera of this key, and when.
    unsaved: Option<(String, Settings, Instant)>,
    /// When to look for the webcams again.
    rescan: Option<Instant>,
    /// `None`: a demo, or Windows says of no folder for it.
    store: Option<Store>,
    background: Choice,
    adjust: Adjust,
    presets: Presets,
    /// When to ask Windows for what was adjusted.
    ask: Option<Instant>,
    /// The user's own picture, small.
    own: Option<Picture>,
    module: Module,
    /// The setup is adding the module, or taking it off: the camera is left to it. Whether the
    /// preview was shown before.
    working: Option<bool>,
    /// Windows was asked, since the window opened, to give the background to every program: a
    /// refusal is not asked about again, except by the user.
    asked: bool,
    preview: &'static str,
    /// The programs filming when the preview was refused, if Windows says so.
    holder: String,
    /// When the preview is looked at next: a camera may stop giving pictures without a word.
    check: Option<Instant>,
    /// The preview's pictures so far, for that.
    pictures: Arc<AtomicU32>,
    seen: u32,
    /// Counts the previews: what an earlier one says late is ignored.
    preview_number: u32,
    #[cfg(windows)]
    running: Option<webcam::preview::Preview>,
}

impl Desk {
    fn new(window: slint::Weak<AppWindow>, news: Sender<Action>, demo: bool) -> Self {
        let store = (!demo).then(Store::new).and_then(|store| {
            store
                .inspect_err(|error| log::line(format_args!("No webcam backgrounds: {error}")))
                .ok()
        });
        Self {
            background: if demo {
                Choice {
                    kind: Kind::Blur,
                    strength: 55,
                    ..Choice::default()
                }
            } else {
                store.as_ref().map(Store::choice).unwrap_or_default()
            },
            adjust: if demo {
                demo_adjust()
            } else {
                store.as_ref().map(Store::adjust).unwrap_or_default()
            },
            presets: if demo { demo_presets() } else { load_presets() },
            ask: None,
            own: store.as_ref().and_then(own_thumbnail),
            store,
            module: if demo { Module::Present } else { Module::Absent },
            working: None,
            window,
            news,
            demo,
            shown: false,
            cameras: Vec::new(),
            chosen: None,
            port: None,
            readings: Vec::new(),
            opened: None,
            problem: ("", String::new()),
            unsaved: None,
            rescan: None,
            asked: false,
            preview: "off",
            holder: String::new(),
            check: None,
            pictures: Arc::default(),
            seen: 0,
            preview_number: 0,
            #[cfg(windows)]
            running: None,
        }
    }

    fn run(mut self, actions: &Receiver<Action>) {
        // Only which webcams there are, for the navigation: none is opened yet.
        self.scan();
        self.show();
        loop {
            let due = [
                self.rescan,
                self.check,
                self.ask,
                self.unsaved.as_ref().map(|(_, _, at)| *at),
            ];
            let news = match due.into_iter().flatten().min() {
                Some(at) => actions.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => actions.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match news {
                Ok(first) => {
                    // Of a slider being dragged, only the last value goes to the camera.
                    let mut waiting: Vec<Action> = std::iter::once(first).chain(actions.try_iter()).collect();
                    for index in 0..waiting.len() {
                        if superseded(&waiting, index) {
                            continue;
                        }
                        // Replaced by an action that does nothing once taken.
                        let action = std::mem::replace(&mut waiting[index], Action::PreviewNews(u32::MAX, None));
                        if let Action::Close(done) = action {
                            self.stop_preview();
                            self.save();
                            let _ = done.send(());
                            return;
                        }
                        self.act(action);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    if self.rescan.is_some_and(|at| at <= now) {
                        self.rescan = None;
                        self.scan();
                        self.read();
                    }
                    if self.check.is_some_and(|at| at <= now) {
                        self.check_preview();
                    }
                    if self.ask.is_some_and(|at| at <= now) {
                        self.ask = None;
                        self.give_to_programs();
                    }
                    if self.unsaved.as_ref().is_some_and(|(_, _, at)| *at <= now) {
                        self.save();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.show();
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Watch(true) => {
                self.shown = true;
                self.opened = None;
                self.scan();
                self.read();
            }
            Action::Watch(false) => {
                self.shown = false;
                self.ask = None;
                self.stop_preview();
                self.save();
                self.port = None;
            }
            Action::Changed => self.rescan = Some(Instant::now() + SETTLE),
            Action::Retry => {
                self.scan();
                self.read();
            }
            Action::Choose(index) => {
                if let Some(camera) = self.cameras.get(index)
                    && self.chosen.as_ref() != Some(&camera.path)
                {
                    let path = camera.path.clone();
                    self.stop_preview();
                    self.save();
                    self.chosen = Some(path);
                    self.port = None;
                    self.opened = None;
                    self.read();
                }
            }
            Action::Set(control, setting) => self.change(&Settings::from([(control, setting)])),
            Action::Look(look) => self.change(&look.settings(&self.readings)),
            Action::Adjust(adjustment, value) => {
                let mut adjust = self.adjust;
                adjust.set(adjustment, value);
                self.set_adjust(adjust);
            }
            Action::Preset(name) => {
                let preset = self.presets().find(|(of, _)| *of == name).map(|(_, one)| one.clone());
                if let Some(preset) = preset {
                    self.change(&preset.settings);
                    self.set_adjust(preset.adjust());
                    if let Some(background) = preset.background(&self.background)
                        && background != self.background
                        && (background.kind != Kind::Own || self.own.is_some())
                    {
                        let kind = background.kind;
                        self.background = background;
                        self.set_background(kind);
                    }
                }
            }
            Action::SavePreset(name) => self.save_preset(&name),
            Action::DeletePreset(name) => {
                if let Some(key) = self.camera().map(|camera| camera.key.clone()) {
                    self.edit_presets(|presets| {
                        presets.remove(&key, &name);
                        Ok(())
                    });
                }
            }
            Action::Reset => self.reset(),
            Action::Undo => {
                if let Some((camera, background)) = self.opened.clone() {
                    self.change(&camera.settings);
                    self.set_adjust(camera.adjust());
                    // The user's picture may be another one by now: the last is kept.
                    self.background.strength = background.strength;
                    self.background.wall = background.wall;
                    self.set_background(background.kind);
                }
            }
            Action::Background(id) => match id.as_str() {
                "off" => self.set_background(Kind::Off),
                "blur" => self.set_background(Kind::Blur),
                "own" if self.own.is_none() => open_picture(&self.news),
                "own" => self.set_background(Kind::Own),
                wall => {
                    if let Some(wall) = Wall::from_id(wall) {
                        self.background.wall = wall.id().to_owned();
                        self.set_background(Kind::Wall);
                    }
                }
            },
            Action::Blur(strength) => {
                self.background.strength = strength;
                self.set_background(Kind::Blur);
            }
            Action::OpenPicture => open_picture(&self.news),
            Action::Picture(path) => self.own_picture(&path),
            Action::Effects(on) => self.set_effects(on),
            Action::EffectsDone(done) => {
                let again = self.working.take();
                self.scan();
                self.read();
                self.look_at_module();
                if !done {
                    // The setup's own window has said why.
                    self.problem = ("effects", String::new());
                }
                if again == Some(true) {
                    self.start_preview();
                }
            }
            Action::Preview(true) => self.start_preview(),
            Action::Preview(false) => self.stop_preview(),
            Action::PreviewNews(number, news) if number == self.preview_number => match news {
                None => self.preview = "on",
                Some((problem, details)) => {
                    log::line(format_args!("Webcam preview ended: {problem} {details}"));
                    self.stop_preview();
                    self.preview = problem;
                    if problem == "busy" {
                        self.holder = rigsapp_core::camera_use::programs().join(", ");
                        log::line(format_args!(
                            "Webcam: programs filming, Windows says: \"{}\"",
                            self.holder
                        ));
                    }
                }
            },
            Action::PreviewNews(..) | Action::Close(_) => {}
        }
    }

    fn camera(&self) -> Option<&Camera> {
        self.cameras
            .iter()
            .find(|camera| Some(&camera.path) == self.chosen.as_ref())
    }

    fn scan(&mut self) {
        self.cameras = if self.demo {
            vec![Camera {
                path: "demo".to_owned(),
                name: "Logitech Brio 300".to_owned(),
                key: "demo".to_owned(),
            }]
        } else {
            webcam::list().unwrap_or_else(|error| {
                log::line(format_args!("Webcams not listed: {error}"));
                Vec::new()
            })
        };
        if self.camera().is_none() {
            self.stop_preview();
            self.port = None;
            self.readings.clear();
            self.problem = Default::default();
            self.chosen = self.cameras.first().map(|camera| camera.path.clone());
        }
        self.look_at_module();
    }

    /// Whether Windows gives the camera shown its background in every program.
    fn look_at_module(&mut self) {
        if self.demo {
            return;
        }
        let state = self.camera().map(background::module).transpose();
        self.module = state
            .unwrap_or_else(|error| {
                log::line(format_args!("Webcam effects not looked for: {error}"));
                None
            })
            .unwrap_or(Module::Absent);
        let busy = self.module == Module::Present && background::is_left_out();
        if busy && self.problem.0.is_empty() {
            self.problem.0 = "busy";
        } else if !busy && self.problem.0 == "busy" {
            self.problem = Default::default();
        }
    }

    fn set_background(&mut self, kind: Kind) {
        self.background.kind = kind;
        let Some(store) = &self.store else { return };
        match store.choose(&self.background) {
            Ok(()) => {
                if self.problem.0 == "background" {
                    self.problem = Default::default();
                }
            }
            Err(error) => {
                log::line(format_args!("Webcam background not set: {error}"));
                self.background = store.choice();
                self.problem = ("background", error.to_string());
                return;
            }
        }
        // Every program gets it: no other button to find. Windows asks for its permission the
        // first time; later choices reach the module by themselves.
        if kind != Kind::Off && self.module == Module::Absent {
            self.give_to_programs();
        }
    }

    /// Once by opening of the window: the user can still ask for it.
    fn give_to_programs(&mut self) {
        if !self.asked && self.module != Module::Present {
            self.set_effects(true);
        }
    }

    fn set_adjust(&mut self, adjust: Adjust) {
        if adjust == self.adjust {
            return;
        }
        self.adjust = adjust;
        if self.demo {
            return;
        }
        let kept = match &self.store {
            Some(store) => store.set_adjust(&adjust),
            None => Ok(()),
        };
        if let Err(error) = kept {
            log::line(format_args!("Webcam adjustments not kept: {error}"));
            self.adjust = self.store.as_ref().map(Store::adjust).unwrap_or_default();
            self.problem = ("adjust", error.to_string());
            return;
        }
        self.ask = (!adjust.is_neutral()).then(|| Instant::now() + ASK_DELAY);
    }

    /// Those of the camera shown.
    fn presets(&self) -> impl Iterator<Item = (&str, &Preset)> {
        let key = self.camera().map_or("", |camera| camera.key.as_str());
        self.presets.of(key)
    }

    fn save_preset(&mut self, name: &str) {
        let Some(key) = self.camera().map(|camera| camera.key.clone()) else {
            return;
        };
        let preset = Preset::of(&self.readings, &self.adjust, &self.background);
        self.edit_presets(|presets| presets.add(&key, name, preset).map(drop));
    }

    /// Read again first, and only replaced here once kept.
    fn edit_presets(&mut self, edit: impl FnOnce(&mut Presets) -> io::Result<()>) {
        let edited = if self.demo {
            let mut presets = self.presets.clone();
            edit(&mut presets).map(|()| presets)
        } else {
            Presets::path().and_then(|path| {
                let mut presets = Presets::load(&path)?;
                edit(&mut presets)?;
                presets.save(&path)?;
                Ok(presets)
            })
        };
        match edited {
            Ok(presets) => {
                self.presets = presets;
                if self.problem.0 == "preset" {
                    self.problem = Default::default();
                }
            }
            Err(error) => {
                log::line(format_args!("Webcam preset: {error}"));
                self.problem = ("preset", error.to_string());
            }
        }
    }

    fn own_picture(&mut self, path: &std::path::Path) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let pixels = slint::Image::load_from_path(path)
            .ok()
            .and_then(|picture| picture.to_rgba8());
        let kept = match (&pixels, &self.store) {
            (None, _) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{name} could not be read as a PNG or JPEG picture"),
            )),
            (_, None) => Ok(()),
            (Some(pixels), Some(store)) => {
                store.keep_own(pixels.width() as usize, pixels.height() as usize, pixels.as_bytes())
            }
        };
        match kept {
            Ok(()) => {
                self.own = self.store.as_ref().and_then(own_thumbnail);
                self.background.own = name;
                self.set_background(Kind::Own);
            }
            Err(error) => {
                log::line(format_args!("Webcam background: {error}"));
                self.problem = ("background", error.to_string());
            }
        }
    }

    /// The setup beside the window does it, after Windows' prompt, and says itself what goes
    /// wrong. It films with the camera to try it: nothing here holds it meanwhile.
    fn set_effects(&mut self, on: bool) {
        if self.working.is_some() {
            return;
        }
        if self.demo {
            self.module = if on { Module::Present } else { Module::Absent };
            return;
        }
        let (Some(program), Some(camera)) = (setup(), self.camera().cloned()) else {
            return;
        };
        let shown = self.preview == "on" || self.preview == "starting";
        self.stop_preview();
        self.save();
        self.port = None;
        let news = self.news.clone();
        let started = thread::Builder::new().name("webcam effects".to_owned()).spawn(move || {
            let mut command = std::process::Command::new(program);
            command.arg("--camera-effects");
            if on {
                command.args(["on", &camera.path]);
            } else {
                command.arg("off");
            }
            let done = match command.status() {
                Ok(status) => {
                    let refused = status.code() == Some(REFUSED);
                    let outcome = if status.success() {
                        "done"
                    } else if refused {
                        "refused at Windows' prompt"
                    } else if status.code() == Some(UNCHANGED) {
                        "the webcam did not film: nothing was changed"
                    } else {
                        "failed, the webcam was put back"
                    };
                    log::line(format_args!(
                        "Webcam effects asked for (on: {on}): {outcome} ({status})"
                    ));
                    status.success() || refused
                }
                Err(error) => {
                    log::line(format_args!("Webcam effects: the setup did not start ({error})"));
                    false
                }
            };
            let _ = news.send(Action::EffectsDone(done));
        });
        match started {
            Ok(_) => {
                self.working = Some(shown);
                self.asked = true;
            }
            Err(error) => log::line(format_args!("Webcam effects: no thread ({error})")),
        }
    }

    /// Reads the camera shown, opened again if the page or a problem closed it.
    fn read(&mut self) {
        if !self.shown || self.working.is_some() {
            return;
        }
        let Some(camera) = self.camera().cloned() else { return };
        self.problem = Default::default();
        match self.try_read(&camera) {
            Ok(readings) => {
                self.readings = readings;
                if self.opened.is_none() {
                    self.opened = Some((
                        Preset::of(&self.readings, &self.adjust, &self.background),
                        self.background.clone(),
                    ));
                }
            }
            Err(error) => {
                log::line(format_args!("Webcam \"{}\" not read: {error}", camera.name));
                self.port = None;
                self.readings.clear();
                self.problem = ("unread", error.to_string());
            }
        }
    }

    fn try_read(&mut self, camera: &Camera) -> io::Result<Vec<Reading>> {
        if self.port.is_none() {
            self.port = Some(if self.demo {
                Box::new(Simulated::default())
            } else {
                Box::new(webcam::open(camera)?)
            });
        }
        let port = self.port.as_mut().expect("opened above");
        webcam::read(port.as_mut())
    }

    /// Sets the camera, keeps what it took, and reads it again.
    fn change(&mut self, settings: &Settings) {
        let Some(key) = self.camera().map(|camera| camera.key.clone()) else {
            return;
        };
        let Some(port) = &mut self.port else { return };
        let (_, refused) = webcam::apply(port.as_mut(), &self.readings, settings);
        let mut kept = settings.clone();
        for (control, _) in &refused {
            kept.remove(control);
        }
        self.read();
        if let Some((control, error)) = refused.first() {
            log::line(format_args!("Webcam: {} refused ({error})", control.id()));
            self.problem = ("unset", error.to_string());
        }
        if kept.is_empty() {
            return;
        }
        let at = Instant::now() + SAVE_DELAY;
        match &mut self.unsaved {
            Some((of, waiting, when)) if *of == key => {
                waiting.extend(kept);
                *when = at;
            }
            _ => {
                self.save();
                self.unsaved = Some((key, kept, at));
            }
        }
    }

    fn save(&mut self) {
        let Some((key, settings, _)) = self.unsaved.take() else {
            return;
        };
        self.store(|path| Saved::keep(&path, &key, &settings));
    }

    fn store(&mut self, write: impl FnOnce(PathBuf) -> io::Result<()>) {
        if self.demo {
            return;
        }
        if let Err(error) = Saved::path().and_then(write) {
            log::line(format_args!("Webcam settings not kept: {error}"));
            self.problem = ("unsaved", error.to_string());
        }
    }

    /// The factory's settings; nothing is kept for this camera any more.
    fn reset(&mut self) {
        let Some(key) = self.camera().map(|camera| camera.key.clone()) else {
            return;
        };
        self.change(&webcam::defaults(&self.readings));
        self.set_adjust(Adjust::default());
        self.unsaved = None;
        self.store(|path| Saved::forget(&path, &key));
    }

    fn start_preview(&mut self) {
        self.stop_preview();
        if !self.shown || self.camera().is_none() || self.working.is_some() {
            return;
        }
        self.preview = "starting";
        let number = self.preview_number;
        if self.demo {
            show_picture(&self.window, demo_picture());
            let _ = self.news.send(Action::PreviewNews(number, None));
            return;
        }
        #[cfg(windows)]
        {
            let path = self.camera().map(|camera| camera.path.clone()).unwrap_or_default();
            // With the module, the camera's pictures come with their background already.
            let treatment = match self.module {
                Module::Absent => self.store.as_ref().map(Store::treatment),
                Module::Present | Module::Outdated => None,
            };
            self.pictures = Arc::default();
            self.seen = 0;
            let pictures = Arc::clone(&self.pictures);
            match live::start(
                &path,
                number,
                self.window.clone(),
                self.news.clone(),
                treatment,
                pictures,
            ) {
                Ok(preview) => {
                    self.running = Some(preview);
                    self.check = Some(Instant::now() + SILENCE);
                }
                Err(error) => {
                    log::line(format_args!("Webcam preview not started: {error}"));
                    self.preview = "failed";
                }
            }
        }
    }

    /// No picture since the last look: says so, instead of a preview that never moves.
    fn check_preview(&mut self) {
        let pictures = self.pictures.load(Ordering::Relaxed);
        if pictures == self.seen {
            log::line(format_args!(
                "Webcam preview: no picture for {} s, after {pictures} (effects: {:?}, {:?})",
                SILENCE.as_secs(),
                self.module,
                self.background.kind,
            ));
            self.stop_preview();
            self.preview = "failed";
        } else {
            self.seen = pictures;
            self.check = Some(Instant::now() + SILENCE);
        }
    }

    fn stop_preview(&mut self) {
        #[cfg(windows)]
        drop(self.running.take());
        self.preview = "off";
        self.check = None;
        self.preview_number = self.preview_number.wrapping_add(1) % u32::MAX;
    }

    /// Something is no longer as the page found it.
    fn can_undo(&self) -> bool {
        self.opened.as_ref().is_some_and(|(camera, background)| {
            !camera.is_now(&self.readings, &self.adjust, &self.background)
                || self.background.strength != background.strength
        })
    }

    /// How someone filmed with these settings would look, for the drawing of the page.
    fn sitting(&self, settings: &Settings, adjust: &Adjust) -> Sitting {
        let find = |control| self.readings.iter().find(|reading| reading.control == control);
        // From 0 to 100, the camera's own default in the middle.
        let share = |control| {
            let Some((reading, value)) = find(control).zip(settings.get(&control)) else {
                return 50.0;
            };
            let (range, value) = (&reading.range, value.value as f32);
            let middle = range.default.unwrap_or((range.min + range.max) / 2) as f32;
            let end = if value < middle { range.min } else { range.max } as f32;
            let far = if end == middle {
                0.0
            } else {
                (value - middle) / (end - middle).abs()
            };
            50.0 + 50.0 * far
        };
        let kelvins = settings.get(&Control::WhiteBalance).filter(|setting| !setting.auto);
        let warmth = kelvins.map_or(0.0, |setting| (setting.value as f32 - 4600.0) / 4000.0);
        Sitting {
            behind: "off".into(),
            blur: 0.0,
            light: share(Control::Brightness),
            contrast: share(Control::Contrast),
            colours: share(Control::Saturation),
            warmth: warmth + adjust.get(Adjustment::Tint) as f32 / 200.0,
            zoom: adjust.get(Adjustment::Zoom) as f32 / 100.0,
            across: 0.0,
            up: 0.0,
            mirror: adjust.get(Adjustment::Mirror) != 0,
            upside_down: adjust.get(Adjustment::UpsideDown) != 0,
            sway: 0.0,
        }
    }

    /// Gives the window everything it shows.
    fn show(&self) {
        let rows = |controls: &[Control]| -> Vec<WebcamSetting> {
            controls
                .iter()
                .filter_map(|control| self.readings.iter().find(|reading| reading.control == *control))
                .map(|reading| row(reading, &self.readings))
                .collect()
        };
        let light = rows(&[
            Control::Exposure,
            Control::Sharpness,
            Control::Focus,
            Control::WhiteBalance,
            Control::Gain,
            Control::AntiFlicker,
            Control::LowLight,
            Control::Backlight,
            Control::Iris,
        ]);
        let mut picture = rows(&[
            Control::Brightness,
            Control::Contrast,
            Control::Colour,
            Control::Saturation,
            Control::Hue,
            Control::Gamma,
        ]);
        let mut framing = rows(&[
            Control::Zoom,
            Control::DigitalZoom,
            Control::Pan,
            Control::Tilt,
            Control::Roll,
        ]);
        picture.extend(adjust_rows(
            &self.adjust,
            &self.readings,
            &[Adjustment::Vibrance, Adjustment::Tint, Adjustment::Shadows],
        ));
        framing.extend(adjust_rows(
            &self.adjust,
            &self.readings,
            &[
                Adjustment::Follow,
                Adjustment::Zoom,
                Adjustment::Across,
                Adjustment::Up,
                Adjustment::Mirror,
                Adjustment::UpsideDown,
            ],
        ));
        let adjusted = !self.adjust.is_neutral();
        let soft = self.adjust.get(Adjustment::Sharp) == 0;
        let presets: Vec<(slint::SharedString, bool, Sitting)> = self
            .presets()
            .map(|(name, preset)| {
                let behind = preset.background(&self.background);
                let behind = behind.as_ref().unwrap_or(&self.background);
                let look = Sitting {
                    behind: behind_id(behind).into(),
                    blur: f32::from(behind.strength),
                    ..self.sitting(&preset.settings, &preset.adjust())
                };
                let current = preset.is_now(&self.readings, &self.adjust, &self.background);
                (name.into(), current, look)
            })
            .collect();
        // The looks are mostly about colour: a camera without saturation has none.
        let has_looks = self
            .readings
            .iter()
            .any(|reading| reading.control == Control::Saturation && reading.range.default.is_some());
        let looks: Vec<slint::SharedString> = Look::ALL
            .iter()
            .filter(|_| has_looks)
            .map(|look| look.id().into())
            .collect();
        let now = Preset::of(&self.readings, &self.adjust, &self.background);
        let sitting = self.sitting(&now.settings, &self.adjust);
        let look = Look::of(&self.readings).map_or("", Look::id);
        let cameras: Vec<slint::SharedString> = self.cameras.iter().map(|camera| camera.name.as_str().into()).collect();
        let selected = self
            .cameras
            .iter()
            .position(|camera| Some(&camera.path) == self.chosen.as_ref())
            .map_or(-1, |index| index as i32);
        let name = cameras.first().cloned().unwrap_or_default();
        let (problem, details) = self.problem.clone();
        let preview = self.preview;
        let holder = self.holder.clone();
        let shown = self.shown;
        let background = behind_id(&self.background).to_owned();
        let blur = i32::from(self.background.strength);
        let own = self.own.clone();
        let wall = self.background.wall.clone();
        let can_undo = self.can_undo();
        let effects = match (self.working, self.module) {
            (Some(_), _) => "working",
            (None, Module::Absent) => "absent",
            (None, Module::Present) => "present",
            (None, Module::Outdated) => "outdated",
        };
        let _ = self.window.upgrade_in_event_loop(move |window| {
            if window.global::<Overview>().get_webcam() != name {
                window.global::<Overview>().set_webcam(name);
                crate::with_controller(|controller| controller.show_gear());
            }
            let page = window.global::<Webcam>();
            // Made here: images do not cross threads.
            let tiles = backgrounds(own.clone());
            let presets = presets
                .into_iter()
                .map(|(name, current, look)| WebcamPreset {
                    name,
                    current,
                    wall: tiles
                        .iter()
                        .find(|tile| tile.id == look.behind)
                        .map(|tile| tile.picture.clone())
                        .unwrap_or_default(),
                    look,
                })
                .collect();
            // A ComboBox shows another name only when given another list.
            if !slint::Model::iter(&page.get_cameras()).eq(cameras.iter().cloned()) {
                page.set_cameras(slint::ModelRc::new(slint::VecModel::from(cameras)));
            }
            page.set_selected(selected);
            // Rows are updated in place: the slider under the hand stays the same.
            update_list(page.get_light(), light, |list| page.set_light(list));
            update_list(page.get_picture(), picture, |list| page.set_picture(list));
            update_list(page.get_framing(), framing, |list| page.set_framing(list));
            update_list(page.get_looks(), looks, |list| page.set_looks(list));
            page.set_look(look.into());
            page.set_adjusted(adjusted);
            page.set_sitting(sitting);
            update_list(page.get_presets(), presets, |list| page.set_presets(list));
            update_list(page.get_backgrounds(), tiles, |list| page.set_backgrounds(list));
            let tiles = page.get_backgrounds();
            let picture = |id: &str| {
                slint::Model::iter(&tiles)
                    .find(|tile| tile.id == id)
                    .map(|tile| tile.picture)
                    .unwrap_or_default()
            };
            page.set_wall(picture(&wall));
            page.set_own(picture("own"));
            page.set_can_undo(can_undo);
            page.set_background(background.into());
            page.set_blur(blur);
            page.set_soft(soft);
            page.set_effects(effects.into());
            page.set_problem(problem.into());
            page.set_details(details.into());
            page.set_holder(holder.into());
            page.set_preview(preview.into());
            if preview == "off" {
                // The last picture is not kept.
                page.set_frame(slint::Image::default());
            }
            page.set_ready(shown);
        });
    }
}

/// The demo's user is followed, and seen as in a mirror.
fn demo_adjust() -> Adjust {
    let mut adjust = Adjust::default();
    adjust.set(Adjustment::Follow, 1);
    adjust.set(Adjustment::Mirror, 1);
    adjust.set(Adjustment::Zoom, 115);
    adjust
}

/// What is behind, as the page names it.
fn behind_id(choice: &Choice) -> &str {
    match choice.kind {
        Kind::Off => "off",
        Kind::Blur => "blur",
        Kind::Wall => &choice.wall,
        Kind::Own => "own",
    }
}

/// Those of the demo's camera.
fn demo_presets() -> Presets {
    let camera = Simulated::default();
    let mut presets = Presets::default();
    for (name, look, kind, wall) in [
        (
            crate::demo::word("Appel", "Calls"),
            Look::Natural,
            Kind::Blur,
            Wall::Grey,
        ),
        ("Stream", Look::Vivid, Kind::Wall, Wall::Blue),
        (crate::demo::word("Cours", "Class"), Look::Soft, Kind::Wall, Wall::Grey),
    ] {
        let mut preset = Preset::of(
            &camera.readings,
            &demo_adjust(),
            &Choice {
                kind,
                wall: wall.id().to_owned(),
                ..Choice::default()
            },
        );
        preset.settings.extend(look.settings(&camera.readings));
        let added = presets.add("demo", name, preset);
        debug_assert!(added.is_ok(), "{added:?}");
    }
    presets
}

fn load_presets() -> Presets {
    Presets::path()
        .and_then(|path| Presets::load(&path))
        .inspect_err(|error| log::line(format_args!("Webcam presets not read: {error}")))
        .unwrap_or_default()
}

/// The setup beside the window; `None` in a build that was not installed.
fn setup() -> Option<PathBuf> {
    let program = std::env::current_exe()
        .ok()?
        .with_file_name(rigsapp_core::distribution::MAINTENANCE);
    program.is_file().then_some(program)
}

/// Asks for a picture on a thread of its own, one dialog at a time.
fn open_picture(news: &Sender<Action>) {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let news = news.clone();
    let asked = thread::Builder::new()
        .name("background picture".to_owned())
        .spawn(move || {
            let path = choose_picture();
            ASKING.store(false, Ordering::Relaxed);
            if let Some(path) = path {
                let _ = news.send(Action::Picture(path));
            }
        });
    if let Err(error) = asked {
        ASKING.store(false, Ordering::Relaxed);
        log::line(format_args!("Webcam page: no dialog for a picture ({error})."));
    }
}

const TILE: (u32, u32) = (192, 108);

/// The pictures are made once: only the user's own changes.
fn backgrounds(own: Option<Picture>) -> Vec<WebcamBackground> {
    thread_local! {
        static WALLS: Vec<slint::Image> = Wall::ALL
            .iter()
            .map(|wall| {
                let pixels = wall.draw(TILE.0 as usize, TILE.1 as usize);
                slint::Image::from_rgba8(Picture::clone_from_slice(&pixels, TILE.0, TILE.1))
            })
            .collect();
    }
    let tile = |id: &str, picture: slint::Image| WebcamBackground { id: id.into(), picture };
    let mut tiles = vec![
        tile("off", slint::Image::default()),
        tile("blur", slint::Image::default()),
    ];
    WALLS.with(|walls| {
        tiles.extend(
            Wall::ALL
                .iter()
                .zip(walls)
                .map(|(wall, picture)| tile(wall.id(), picture.clone())),
        );
    });
    tiles.push(tile("own", own.map(slint::Image::from_rgba8).unwrap_or_default()));
    // The most used first: the page shows the others on request.
    let place = |tile: &WebcamBackground| {
        ["blur", "off", "grey", "blue", "green", "own"]
            .iter()
            .position(|id| tile.id == *id)
            .unwrap_or(usize::MAX)
    };
    tiles.sort_by_key(place);
    tiles
}

fn own_thumbnail(store: &Store) -> Option<Picture> {
    let (width, height, pixels) = background::thumbnail(&store.own_picture()?, TILE.0 as usize);
    Some(Picture::clone_from_slice(&pixels, width as u32, height as u32))
}

/// Whether a later action of the same run makes this one useless.
fn superseded(actions: &[Action], index: usize) -> bool {
    if let Action::Blur(_) = &actions[index] {
        return matches!(actions.get(index + 1), Some(Action::Blur(_)));
    }
    if let Action::Adjust(adjustment, _) = &actions[index] {
        return matches!(actions.get(index + 1), Some(Action::Adjust(next, _)) if next == adjustment);
    }
    let Action::Set(control, _) = &actions[index] else {
        return false;
    };
    // Only straight after: what comes in between (another camera chosen) keeps its place.
    actions[index + 1..]
        .iter()
        .take_while(|action| matches!(action, Action::Set(..)))
        .any(|action| matches!(action, Action::Set(other, _) if other == control))
}

fn row(reading: &Reading, all: &[Reading]) -> WebcamSetting {
    // The camera moves the gain along with an automatic exposure.
    let exposure_auto = all
        .iter()
        .any(|reading| reading.control == Control::Exposure && reading.auto);
    WebcamSetting {
        id: reading.control.id().into(),
        value: reading.value,
        minimum: reading.range.min,
        maximum: reading.range.max,
        step: reading.range.step,
        default_value: reading.range.default.unwrap_or(reading.value),
        auto: reading.auto,
        can_auto: reading.can_auto,
        enabled: reading.control != Control::Gain || !exposure_auto,
    }
}

/// Ours, in a camera's terms. A camera that zooms by itself does it better: ours is then not
/// offered, unless it is in use.
fn adjust_rows(adjust: &Adjust, readings: &[Reading], adjustments: &[Adjustment]) -> Vec<WebcamSetting> {
    let zooms = [Control::Zoom, Control::DigitalZoom];
    let own_zoom = readings.iter().any(|reading| zooms.contains(&reading.control));
    let zoom = adjust.get(Adjustment::Zoom);
    let follows = adjust.get(Adjustment::Follow) != 0;
    let placing = |adjustment| matches!(adjustment, Adjustment::Across | Adjustment::Up);
    adjustments
        .iter()
        .filter(|adjustment| match adjustment {
            Adjustment::Zoom => !own_zoom || zoom != 100,
            // Nothing to move in a whole picture.
            _ => !placing(**adjustment) || zoom != 100,
        })
        .map(|&adjustment| {
            let (minimum, maximum, default_value) = adjustment.range();
            WebcamSetting {
                id: adjustment.id().into(),
                value: adjust.get(adjustment),
                minimum,
                maximum,
                step: 1,
                default_value,
                auto: false,
                can_auto: false,
                enabled: !(follows && (adjustment == Adjustment::Zoom || placing(adjustment))),
            }
        })
        .collect()
}

fn show_picture(window: &slint::Weak<AppWindow>, picture: Picture) {
    let _ = window.upgrade_in_event_loop(move |window| {
        window.global::<Webcam>().set_frame(slint::Image::from_rgba8(picture));
    });
}

/// A made-up scene for the demo: a face-like shape before a wall.
fn demo_picture() -> Picture {
    let (width, height) = (320u32, 180u32);
    let mut picture = Picture::new(width, height);
    for (index, pixel) in picture.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((index as u32 % width) as f32, (index as u32 / width) as f32);
        let inside = |cx: f32, cy: f32, rx: f32, ry: f32| ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) < 1.0;
        let (r, g, b) = if inside(160.0, 78.0, 30.0, 38.0) {
            (222, 178, 150)
        } else if inside(160.0, 190.0, 82.0, 72.0) {
            (92, 74, 170)
        } else {
            let shade = (x / 5.0) as u8;
            (44 + shade, 48 + shade / 2, 70 + shade / 2)
        };
        *pixel = Rgba8Pixel { r, g, b, a: 255 };
    }
    picture
}

#[cfg(windows)]
mod live {
    use rigsapp_devices::webcam::background::Treatment;
    use rigsapp_devices::webcam::preview::{Preview, Problem};

    use super::*;

    /// Films into the window. A picture the window has not drawn yet makes the next one
    /// skipped: they never pile up.
    pub fn start(
        path: &str,
        number: u32,
        window: slint::Weak<AppWindow>,
        news: Sender<Action>,
        mut treatment: Option<Treatment>,
        pictures: Arc<AtomicU32>,
    ) -> io::Result<Preview> {
        let drawing = Arc::new(AtomicBool::new(false));
        let mut first = true;
        Preview::start(path, move |picture| match picture {
            Ok(mut frame) => {
                pictures.fetch_add(1, Ordering::Relaxed);
                if drawing.swap(true, Ordering::AcqRel) {
                    return;
                }
                if let Some(treatment) = &mut treatment {
                    treatment.apply(&mut frame);
                }
                let picture = Picture::clone_from_slice(&frame.rgba, frame.width, frame.height);
                let drawn = Arc::clone(&drawing);
                let _ = window.upgrade_in_event_loop(move |window| {
                    let page = window.global::<Webcam>();
                    if page.get_preview() == "on" || page.get_preview() == "starting" {
                        page.set_frame(slint::Image::from_rgba8(picture));
                    }
                    drawn.store(false, Ordering::Release);
                });
                if std::mem::take(&mut first) {
                    let _ = news.send(Action::PreviewNews(number, None));
                }
            }
            Err(problem) => {
                let (problem, details) = match problem {
                    Problem::Busy(code) => ("busy", code),
                    Problem::Denied => ("denied", String::new()),
                    Problem::Gone => ("gone", String::new()),
                    Problem::Other(details) => ("failed", details),
                };
                let _ = news.send(Action::PreviewNews(number, Some((problem, details))));
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_value_of_a_dragged_slider_is_sent() {
        let set = |control, value| Action::Set(control, Setting { value, auto: false });
        let actions = [
            set(Control::Zoom, 1),
            set(Control::Gain, 5),
            set(Control::Zoom, 2),
            Action::Choose(1),
            set(Control::Zoom, 3),
        ];
        let left: Vec<usize> = (0..actions.len()).filter(|&i| !superseded(&actions, i)).collect();
        assert_eq!(left, [1, 2, 3, 4]);
    }

    #[test]
    fn our_zoom_gives_way_to_the_cameras() {
        let ids = |adjust: &Adjust, readings: &[Reading]| -> Vec<String> {
            let rows = adjust_rows(adjust, readings, &Adjustment::ALL);
            rows.into_iter().map(|row| row.id.into()).collect()
        };
        let mut readings = Simulated::default().readings;
        let mut adjust = Adjust::default();
        assert_eq!(ids(&adjust, &readings)[..2], ["software-zoom", "auto-framing"]);
        readings[0].control = Control::Zoom;
        assert_eq!(ids(&adjust, &readings)[0], "auto-framing");
        adjust.set(Adjustment::Zoom, 200);
        assert_eq!(ids(&adjust, &readings).len(), Adjustment::ALL.len());
        adjust.set(Adjustment::Follow, 1);
        assert!(!adjust_rows(&adjust, &readings, &[Adjustment::Zoom])[0].enabled);
    }

    #[test]
    fn the_gain_waits_for_a_manual_exposure() {
        let mut readings = Simulated::default().readings;
        let gain = |readings: &[Reading]| {
            let gain = readings
                .iter()
                .find(|reading| reading.control == Control::Gain)
                .unwrap();
            row(gain, readings).enabled
        };
        assert!(!gain(&readings));
        readings[0].auto = false;
        assert!(gain(&readings));
    }
}
