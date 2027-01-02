//! The background of the window (`ui/backdrop.slint`): which one the user chose, and when it is
//! drawn. A thread of its own draws it at the window's exact size (the software renderer does not
//! smooth what it scales), then sleeps: a frame of the window only copies it. It is drawn again
//! when the window changes size, when the user chooses another, and four times a day.
//!
//! A picture the user chose for the window alone is copied next to the other files of this
//! account: the original may go. Like the wallpaper, it is never logged, reported nor shared.

use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use rigsapp_backdrop::landscape::{self, Behind, Colours, Scene, Wall};
use rigsapp_core::{local_time, log, storage, user_folders};
use rigsapp_devices::wallpaper::{self, Seen, Wallpaper};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Global, Image, ModelRc, SharedPixelBuffer, Timer, TimerMode, VecModel};

use crate::{AppWindow, Backdrop};

const FILE: &str = "background.json";
/// The height of `Head` in `ui/head.slint`.
const HEAD: f32 = 66.0;
const MAX_FILE: u64 = 16 * 1024;
/// The user's own picture, as they gave it.
const OWN_FILE: &str = "background-picture";
const MAX_PICTURE: u64 = 64 * 1024 * 1024;
/// While the window's edge is dragged, the last picture is stretched.
const SETTLED: Duration = Duration::from_millis(180);
/// The first hour of each moment: dawn, day, evening, night.
const MOMENTS: [u8; 4] = [5, 9, 17, 21];
/// Before the display's scale (`BackdropSettings` in `ui/background.slint`).
const SAMPLE: (f32, f32) = (112.0, 70.0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    /// The colour of the device shown.
    #[default]
    Device,
    Mountains,
    Wallpaper,
    Picture,
    Plain,
    Black,
}

impl Kind {
    const ALL: [(Self, &str); 6] = [
        (Self::Device, "device"),
        (Self::Mountains, "mountains"),
        (Self::Wallpaper, "wallpaper"),
        (Self::Picture, "picture"),
        (Self::Plain, "plain"),
        (Self::Black, "black"),
    ];
}

/// What the user chose, as the file keeps it. Colours by their names: an unknown one, from
/// another version, is the usual one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Choice {
    kind: Kind,
    follow_hour: bool,
    colours: String,
    moments: [String; 4],
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            kind: Kind::Device,
            follow_hour: true,
            colours: Colours::Dusk.id().to_owned(),
            moments: [Colours::Dawn, Colours::Day, Colours::Dusk, Colours::Night]
                .map(|colours| colours.id().to_owned()),
        }
    }
}

impl Choice {
    fn fixed(&self) -> Colours {
        Colours::from_id(&self.colours).unwrap_or(Colours::Dusk)
    }

    fn at(&self, moment: usize) -> Colours {
        let usual = [Colours::Dawn, Colours::Day, Colours::Dusk, Colours::Night];
        Colours::from_id(&self.moments[moment]).unwrap_or(usual[moment])
    }

    fn wanted(&self, moment: usize, wall: Wall) -> Wanted {
        match self.kind {
            Kind::Device => Wanted::Wall(wall),
            Kind::Wallpaper => Wanted::Wallpaper,
            Kind::Picture => Wanted::Picture,
            Kind::Plain => Wanted::Plain,
            Kind::Black => Wanted::Black,
            Kind::Mountains if self.follow_hour => Wanted::Mountains(self.at(moment)),
            Kind::Mountains => Wanted::Mountains(self.fixed()),
        }
    }
}

/// The moment of the day at this hour.
fn moment(hour: u8) -> usize {
    MOMENTS
        .iter()
        .rposition(|first| hour >= *first)
        .unwrap_or(MOMENTS.len() - 1)
}

/// Until the next moment begins.
fn until_next(now: rigsapp_core::screen::Now) -> Duration {
    let next = MOMENTS
        .iter()
        .find(|first| **first > now.hour)
        .map_or(24 + MOMENTS[0], |first| *first);
    let passed = u64::from(now.minute) * 60 + u64::from(now.second.min(59));
    // A second later: never before it.
    Duration::from_secs(u64::from(next - now.hour) * 3600 - passed + 1)
}

fn now() -> rigsapp_core::screen::Now {
    let now = local_time::now().0;
    // The previews show the hour asked.
    #[cfg(test)]
    let now = rigsapp_core::screen::Now {
        hour: std::env::var("RIGSAPP_HOUR")
            .ok()
            .and_then(|hour| hour.parse().ok())
            .unwrap_or(19),
        ..now
    };
    now
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Wall(Wall),
    Mountains(Colours),
    Wallpaper,
    Picture,
    Plain,
    Black,
}

/// A window of this many pixels, on a display of this scale.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Order {
    wanted: Wanted,
    width: u32,
    height: u32,
    scale: f32,
    /// Where the pages fade: how high, under the top of the window and at its foot.
    fade: u32,
    head: u32,
}

enum Ask {
    Draw(Order),
    /// The small pictures, this many pixels each.
    Samples(u32, u32),
    /// The user's own picture from now on: this file.
    Import(PathBuf),
}

struct State {
    choice: Choice,
    /// `None`: nothing is kept (`--demo`, or no folder to keep it in).
    file: Option<PathBuf>,
    ask: Sender<Ask>,
    /// What was asked last.
    last: Cell<Option<Order>>,
    sampled: Cell<Option<(u32, u32)>>,
    /// The colour of the page shown.
    wall: Cell<Wall>,
    settling: Timer,
    next: Timer,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state(run: impl FnOnce(&mut State)) {
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state {
            run(state);
        }
    });
}

impl State {
    /// Shows the choice, and has its picture drawn if it is not the one there. `again`: the
    /// wallpaper may have changed.
    fn show(&self, window: &AppWindow, again: bool) {
        let now = now();
        let moment = moment(now.hour);
        let backdrop = Backdrop::get(window);
        backdrop.set_moment(moment as i32);
        let weak = window.as_weak();
        if self.choice.kind == Kind::Mountains && self.choice.follow_hour {
            self.next
                .start(TimerMode::SingleShot, until_next(now), move || refresh(&weak));
        } else {
            self.next.stop();
        }
        let size = window.window().size();
        if size.width < 8 || size.height < 8 {
            return;
        }
        let scale = window.window().scale_factor();
        let pixels = |length: f32| (length * scale).round() as u32;
        let order = Order {
            wanted: self.choice.wanted(moment, self.wall.get()),
            width: size.width,
            height: size.height,
            scale,
            fade: pixels(backdrop.get_fade()),
            head: pixels(HEAD),
        };
        let same = self.last.replace(Some(order)) == Some(order);
        if same && !(again && order.wanted == Wanted::Wallpaper) {
            return;
        }
        // Looking whether the wallpaper changed draws nothing, most of the time.
        backdrop.set_drawing(!same);
        // Fails only without its thread: the window keeps its plain ground then.
        if self.ask.send(Ask::Draw(order)).is_err() {
            backdrop.set_drawing(false);
        }
    }

    fn show_choice(&self, window: &AppWindow) {
        let place = |colours: Colours| Colours::ALL.iter().position(|known| *known == colours).unwrap_or(0) as i32;
        let backdrop = Backdrop::get(window);
        let kind = Kind::ALL.iter().find(|(kind, _)| *kind == self.choice.kind);
        backdrop.set_kind(kind.map_or("", |(_, name)| *name).into());
        backdrop.set_follows(self.choice.follow_hour);
        backdrop.set_colours(place(self.choice.fixed()));
        let moments: Vec<i32> = (0..MOMENTS.len()).map(|moment| place(self.choice.at(moment))).collect();
        backdrop.set_moments(ModelRc::new(VecModel::from(moments)));
    }

    fn changed(&self, window: &AppWindow) {
        self.show_choice(window);
        self.show(window, false);
        self.save(window);
    }

    fn save(&self, window: &AppWindow) {
        let saved = self
            .file
            .as_ref()
            .map_or(Ok(()), |file| storage::save(file, &self.choice));
        if let Err(error) = &saved {
            log::line(format_args!("{FILE} not written: {error}"));
        }
        Backdrop::get(window).set_unsaved(saved.is_err());
    }
}

/// The user's own picture was read and kept: it is the background now.
fn own_picture_is_there(window: &AppWindow) {
    with_state(|state| {
        state.choice.kind = Kind::Picture;
        // Another picture than the one drawn before, even for the same order.
        state.last.set(None);
        state.changed(window);
    });
}

/// Asks for a picture, one dialog at a time.
fn pick_picture(ask: &Sender<Ask>) {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let ask = ask.clone();
    let asked = std::thread::Builder::new().name("picture".into()).spawn(move || {
        let path = crate::setup_page::choose_photo();
        ASKING.store(false, Ordering::Relaxed);
        if let Some(path) = path {
            let _ = ask.send(Ask::Import(path));
        }
    });
    if let Err(error) = asked {
        ASKING.store(false, Ordering::Relaxed);
        log::line(format_args!("Background: no dialog for a picture ({error})."));
    }
}

fn refresh(window: &slint::Weak<AppWindow>) {
    if let Some(window) = window.upgrade() {
        with_state(|state| state.show(&window, true));
    }
}

/// The user is back: the PC may have slept through the hour, or its wallpaper changed.
pub fn seen_again(window: &AppWindow) {
    refresh(&window.as_weak());
}

fn wall_of(backdrop: &Backdrop) -> Wall {
    let colour = |colour: slint::Color| [colour.red(), colour.green(), colour.blue()];
    Wall {
        paint: colour(backdrop.get_wall()),
        light: colour(backdrop.get_light()),
    }
}

pub fn connect(window: &AppWindow) {
    let file = if window.get_demo() {
        None
    } else {
        storage::folder().map(|folder| folder.join(FILE)).ok()
    };
    let choice: Choice = file
        .as_ref()
        .map(|file| storage::load_mended(file, MAX_FILE))
        .unwrap_or_default();
    let state = State {
        choice,
        file,
        ask: painter(window),
        last: Cell::new(None),
        sampled: Cell::new(None),
        wall: Cell::new(wall_of(&Backdrop::get(window))),
        settling: Timer::default(),
        next: Timer::default(),
    };
    state.show_choice(window);
    STATE.set(Some(state));

    let backdrop = Backdrop::get(window);
    let weak = window.as_weak();
    backdrop.on_painted({
        let weak = weak.clone();
        move || {
            if let Some(window) = weak.upgrade() {
                with_state(|state| {
                    state.wall.set(wall_of(&Backdrop::get(&window)));
                    // Before its first size, there is nothing to paint.
                    if state.last.get().is_some() {
                        state.show(&window, false);
                    }
                });
            }
        }
    });
    backdrop.on_sized(move |_, _| {
        let weak = weak.clone();
        with_state(|state| {
            let wait = if state.last.get().is_none() {
                Duration::ZERO
            } else {
                SETTLED
            };
            state.settling.start(TimerMode::SingleShot, wait, move || {
                if let Some(window) = weak.upgrade() {
                    with_state(|state| state.show(&window, false));
                }
            });
        });
    });
    let weak = window.as_weak();
    backdrop.on_look(move || {
        let Some(window) = weak.upgrade() else { return };
        let scale = window.window().scale_factor();
        let size = ((SAMPLE.0 * scale).round() as u32, (SAMPLE.1 * scale).round() as u32);
        with_state(|state| {
            if state.sampled.replace(Some(size)) != Some(size) {
                let _ = state.ask.send(Ask::Samples(size.0, size.1));
            }
        });
    });
    let change = |change: &dyn Fn(&mut Choice)| {
        with_state(|state| change(&mut state.choice));
    };
    let weak = window.as_weak();
    let shown = move || {
        if let Some(window) = weak.upgrade() {
            with_state(|state| state.changed(&window));
        }
    };
    let after = shown.clone();
    backdrop.on_choose_kind(move |name| {
        if let Some((kind, _)) = Kind::ALL.iter().find(|(_, known)| *known == name.as_str()) {
            change(&|choice| choice.kind = *kind);
            after();
        }
    });
    backdrop.on_pick_picture(|| with_state(|state| pick_picture(&state.ask)));
    let after = shown.clone();
    backdrop.on_follow(move |on| {
        change(&|choice| choice.follow_hour = on);
        after();
    });
    backdrop.on_choose(move |moment, colours| {
        let Some(colours) = usize::try_from(colours).ok().and_then(|at| Colours::ALL.get(at)) else {
            return;
        };
        let id = colours.id().to_owned();
        change(&|choice| match usize::try_from(moment)
            .ok()
            .and_then(|moment| choice.moments.get_mut(moment))
        {
            Some(kept) => id.clone_into(kept),
            None => id.clone_into(&mut choice.colours),
        });
        shown();
    });
}

fn picture(pixels: &[u8], width: u32, height: u32) -> Image {
    Image::from_rgb8(SharedPixelBuffer::clone_from_slice(pixels, width, height))
}

/// A line of pixels with their opacity after the other; as many as there are.
fn strip(pixels: &[u8], width: u32) -> Image {
    let lines = pixels.len() as u32 / (width * 4).max(1);
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(pixels, width, lines))
}

/// Draws what it is asked, on a thread of its own, asleep otherwise.
fn painter(window: &AppWindow) -> Sender<Ask> {
    let (sender, asked) = mpsc::channel();
    let weak = window.as_weak();
    let demo = window.get_demo();
    let _ = std::thread::Builder::new()
        .name("backdrop".into())
        .spawn(move || paint_what_is_asked(&asked, &weak, demo));
    sender
}

/// What the user brings: their wallpaper and their own picture, as large as asked last.
#[derive(Default)]
struct Own {
    demo: bool,
    windows: Option<Wallpaper>,
    refused: bool,
    size: (u32, u32),
    copy: Option<wallpaper::Copy>,
    /// `--demo` keeps no picture: the file it was given.
    given: Option<PathBuf>,
}

/// Where the user's own picture is kept.
fn own_file() -> Option<PathBuf> {
    user_folders::var("LOCALAPPDATA").map(|local| PathBuf::from(local).join("Rigsapp").join(OWN_FILE))
}

impl Own {
    fn windows(&mut self) -> Option<&mut Wallpaper> {
        if self.windows.is_none() && !self.refused {
            match Wallpaper::open() {
                Ok(windows) => self.windows = Some(windows),
                Err(reason) => {
                    self.refused = true;
                    log::line(format_args!("The wallpaper is not shown: {reason}"));
                }
            }
        }
        self.windows.as_mut()
    }

    /// The user's own picture.
    fn picture(&self) -> Option<PathBuf> {
        if self.demo {
            self.given.clone()
        } else {
            own_file().filter(|file| file.is_file())
        }
    }

    fn read(&mut self, file: &Path, size: (u32, u32)) -> Result<wallpaper::Copy, String> {
        // The previews outside Windows: a very bright picture.
        #[cfg(all(test, not(windows)))]
        if self.demo {
            let mut bright = wallpaper::made_up(size);
            bright
                .pixels
                .iter_mut()
                .for_each(|value| *value = 255 - (255 - *value) / 4);
            return Ok(bright);
        }
        let windows = self.windows().ok_or("Windows' decoders do not answer")?;
        windows.picture(file, size)
    }

    fn picture_scene(&mut self, size: (u32, u32)) -> Option<Scene> {
        let file = self.picture()?;
        match self.read(&file, size) {
            Ok(copy) => Some(scene_of(&copy)),
            Err(reason) => {
                log::line(format_args!("The user's own background is not shown: {reason}"));
                None
            }
        }
    }

    /// Keeps this file as the user's own picture, if it is one.
    fn import(&mut self, file: PathBuf) -> Result<(), String> {
        self.read(&file, (64, 40))?;
        if self.demo {
            self.given = Some(file);
            return Ok(());
        }
        let keep = || -> io::Result<()> {
            if fs::metadata(&file)?.len() > MAX_PICTURE {
                return Err(io::Error::other("the file is too large"));
            }
            let kept = own_file().ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))?;
            storage::atomic(&kept, &fs::read(&file)?)
        };
        keep().map_err(|error| error.to_string())
    }

    /// Whether it is another one than the last time.
    fn look(&mut self, size: (u32, u32)) -> bool {
        if self.demo {
            let new = self.size != size;
            if new {
                self.copy = Some(wallpaper::made_up(size));
            }
            self.size = size;
            return new;
        }
        let Some(windows) = self.windows() else { return false };
        match windows.look(size) {
            Seen::Same => false,
            Seen::New(copy) => {
                self.copy = Some(copy);
                true
            }
            Seen::Unknown(reason) => {
                log::line(format_args!("The wallpaper is not shown: {reason}"));
                self.copy = None;
                true
            }
        }
    }

    fn scene(&self) -> Scene {
        self.copy.as_ref().map_or(Scene::Plain, scene_of)
    }
}

fn scene_of(copy: &wallpaper::Copy) -> Scene {
    Scene::Picture {
        width: copy.width,
        height: copy.height,
        pixels: copy.pixels.clone(),
    }
}

fn paint_what_is_asked(asked: &Receiver<Ask>, window: &slint::Weak<AppWindow>, demo: bool) {
    let mut own = Own {
        demo,
        given: (cfg!(test) && demo).then(PathBuf::new),
        ..Own::default()
    };
    let mut painted: Option<Order> = None;
    // The size of the small pictures, once they were asked for.
    let mut sampled = None;
    while let Ok(first) = asked.recv() {
        let (mut order, mut samples, mut import) = (None, None, None);
        for ask in std::iter::once(first).chain(asked.try_iter()) {
            match ask {
                // Only the last one counts.
                Ask::Draw(wanted) => order = Some(wanted),
                Ask::Samples(width, height) => samples = Some((width, height)),
                Ask::Import(file) => import = Some(file),
            }
        }
        if let Some(size) = samples {
            sampled = Some(size);
        }
        if let Some(file) = import {
            let kept = own.import(file);
            if let Err(reason) = &kept {
                log::line(format_args!("The picture chosen as a background was refused: {reason}"));
            } else {
                painted = None;
            }
            let sample = sampled
                .filter(|_| kept.is_ok())
                .and_then(|size| own_sample(&mut own, size));
            let told = window.upgrade_in_event_loop(move |window| {
                let backdrop = Backdrop::get(&window);
                backdrop.set_own_issue(if kept.is_ok() { "" } else { "refused" }.into());
                if kept.is_ok() {
                    show_own_sample(&backdrop, sample);
                    own_picture_is_there(&window);
                }
            });
            if told.is_err() {
                return;
            }
        }
        if let Some(order) = order
            && !draw(order, &mut painted, &mut own, window)
        {
            return;
        }
        if let Some((width, height)) = samples {
            let of = |scene: &Scene| landscape::sample(scene, width, height);
            let colours: Vec<_> = Colours::ALL
                .iter()
                .map(|colours| of(&Scene::Mountains(*colours)))
                .collect();
            let (plain, black) = (of(&Scene::Plain), of(&Scene::Black));
            let picture_kept = own_sample(&mut own, (width, height));
            // As large as the last picture: looking at another size would make that one again.
            let size = painted.map_or((width, height), |order| (order.width, order.height));
            own.look(size);
            let wallpaper = own.copy.as_ref().map(|_| of(&own.scene()));
            let shown = window.upgrade_in_event_loop(move |window| {
                let backdrop = Backdrop::get(&window);
                let colours: Vec<Image> = colours.iter().map(|pixels| picture(pixels, width, height)).collect();
                backdrop.set_samples(ModelRc::new(VecModel::from(colours)));
                backdrop.set_plain_sample(picture(&plain, width, height));
                backdrop.set_black_sample(picture(&black, width, height));
                show_own_sample(&backdrop, picture_kept);
                backdrop.set_no_wallpaper(wallpaper.is_none());
                backdrop.set_wallpaper_sample(
                    wallpaper
                        .map(|pixels| picture(&pixels, width, height))
                        .unwrap_or_default(),
                );
            });
            if shown.is_err() {
                return;
            }
        }
    }
}

/// A small copy of the user's own picture, and its size.
type Sample = (Vec<u8>, u32, u32);

fn own_sample(own: &mut Own, (width, height): (u32, u32)) -> Option<Sample> {
    let scene = own.picture_scene((width, height))?;
    Some((landscape::sample(&scene, width, height), width, height))
}

fn show_own_sample(backdrop: &Backdrop, sample: Option<Sample>) {
    backdrop.set_has_own(sample.is_some());
    backdrop.set_own_sample(
        sample
            .map(|(pixels, width, height)| picture(&pixels, width, height))
            .unwrap_or_default(),
    );
}

/// `false`: the window is gone.
fn draw(order: Order, painted: &mut Option<Order>, own: &mut Own, window: &slint::Weak<AppWindow>) -> bool {
    let (width, height) = (order.width, order.height);
    let another = order.wanted == Wanted::Wallpaper && own.look((width, height));
    if *painted == Some(order) && !another {
        return true;
    }
    *painted = Some(order);
    let mut lost = false;
    let scene = match order.wanted {
        Wanted::Wall(wall) => Scene::Wall(wall),
        Wanted::Mountains(colours) => Scene::Mountains(colours),
        Wanted::Wallpaper => own.scene(),
        Wanted::Picture => own.picture_scene((width, height)).unwrap_or_else(|| {
            lost = true;
            Scene::Plain
        }),
        Wanted::Plain => Scene::Plain,
        Wanted::Black => Scene::Black,
    };
    let paint = |behind| landscape::paint(&scene, behind, width, height, order.scale);
    let page = paint(Behind::Page);
    // A wall is the same behind every page.
    let home = (!matches!(scene, Scene::Wall(_))).then(|| paint(Behind::Home));
    let fade = |top: u32, whole_at_top| landscape::fading(&page, width, top, order.fade, whole_at_top);
    let top = fade(order.head, true);
    let foot = fade(height.saturating_sub(order.fade), false);
    window
        .upgrade_in_event_loop(move |window| {
            let backdrop = Backdrop::get(&window);
            let page = picture(&page, width, height);
            // The one there fades away under it.
            if matches!(order.wanted, Wanted::Wall(_)) {
                backdrop.set_before(backdrop.get_page());
            } else {
                backdrop.set_before(Image::default());
            }
            backdrop.set_home(home.map_or_else(|| page.clone(), |home| picture(&home, width, height)));
            let spreads = crate::leaving::spread(&window, &backdrop.get_before(), &page);
            backdrop.set_page(page);
            if !spreads {
                backdrop.set_turn(backdrop.get_turn() + 1);
            }
            backdrop.set_fading_top(strip(&top, width));
            backdrop.set_fading_foot(strip(&foot, width));
            if lost || backdrop.get_own_issue() == "lost" {
                backdrop.set_own_issue(if lost { "lost" } else { "" }.into());
            }
            backdrop.set_drawing(false);
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_core::screen::Now;

    #[test]
    fn each_hour_has_its_moment() {
        assert_eq!(
            [4, 5, 8, 9, 16, 17, 20, 21, 23, 0].map(moment),
            [3, 0, 0, 1, 1, 2, 2, 3, 3, 3]
        );
        let at = |hour, minute| {
            until_next(Now {
                hour,
                minute,
                second: 0,
                ..now()
            })
            .as_secs()
                / 60
        };
        assert_eq!(at(16, 0), 60);
        assert_eq!(at(16, 59), 1);
        // Through midnight.
        assert_eq!(at(23, 0), 6 * 60);
        assert_eq!(at(0, 0), 5 * 60);
    }

    #[test]
    fn the_choice_is_kept_and_an_unknown_one_forgiven() {
        const WALL: Wall = Wall {
            paint: [28, 40, 78],
            light: [139, 174, 255],
        };
        let mut choice = Choice::default();
        assert_eq!(choice.wanted(1, WALL), Wanted::Wall(WALL));
        choice.kind = Kind::Mountains;
        assert_eq!(choice.wanted(1, WALL), Wanted::Mountains(Colours::Day));
        choice.follow_hour = false;
        choice.colours = "violet".into();
        assert_eq!(choice.wanted(1, WALL), Wanted::Mountains(Colours::Violet));
        let text = serde_json::to_string(&choice).unwrap();
        assert_eq!(serde_json::from_str::<Choice>(&text).unwrap(), choice);
        let old: Choice = serde_json::from_str(r#"{"kind":"plain","colours":"neon"}"#).unwrap();
        assert_eq!(old.wanted(0, WALL), Wanted::Plain);
        assert_eq!(old.fixed(), Colours::Dusk);
        assert!(old.follow_hour);
        let kinds = [("picture", Wanted::Picture), ("black", Wanted::Black)];
        for (name, wanted) in kinds {
            let chosen: Choice = serde_json::from_str(&format!(r#"{{"kind":"{name}"}}"#)).unwrap();
            assert_eq!(chosen.wanted(0, WALL), wanted);
        }
    }
}
