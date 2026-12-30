//! What the home page shows: the devices at its foot, the time and the music. Everything stops
//! while nobody sees the page: Windows says when the music changes, and the clock wakes up once a
//! minute.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use rigsapp_core::screen::Track;
use rigsapp_core::{local_time, log, process_list};
use rigsapp_devices::now_playing::{Control, NowPlaying, Playing};
use slint::{ComponentHandle, FilterModel, Global, Image, Model, ModelRc, SharedPixelBuffer, Timer, VecModel};

use crate::view::desk;
use crate::{
    AppWindow, Decks, Desk, DockEntry, Gear, KeyboardEditor, LogitechEditor, Music, sync_rows, with_controller,
};

/// Before the display's scale: `MusicPlayer` in `home.slint`.
const COVER: f32 = 60.0;
/// The page's state, in the controller.
pub struct DeskState {
    /// The devices at the foot of the window.
    dock: Rc<VecModel<DockEntry>>,
    clock: Timer,
}

impl DeskState {
    pub fn new(window: &AppWindow) -> Self {
        let dock = Rc::new(VecModel::default());
        let desk = Desk::get(window);
        desk.set_dock(ModelRc::from(dock.clone()));
        // The first start opens no page.
        let plugged = FilterModel::new(ModelRc::from(dock.clone()), |entry: &DockEntry| !entry.key.is_empty());
        desk.set_plugged(ModelRc::new(plugged));
        Self {
            dock,
            clock: Timer::default(),
        }
    }

    /// Shows these devices.
    pub fn show(&self, window: &AppWindow, devices: Vec<Gear>, navigation: &[Gear]) {
        let entries = desk::dock(devices, navigation);
        let desk = Desk::get(window);
        let selected = desk.get_selected();
        if selected.is_empty() || !entries.iter().any(|entry| entry.key == selected) {
            desk.set_selected(desk::first(&entries).map(|entry| entry.key.clone()).unwrap_or_default());
        }
        sync_rows(&self.dock, entries);
    }

    /// A choice of the first start is under the pointer: its device is shown.
    pub fn show_about(&self, window: &AppWindow, what: &str) {
        let desk = Desk::get(window);
        let entries: Vec<_> = self.dock.iter().collect();
        let (shown, keyboard) = (desk.get_selected(), KeyboardEditor::get(window).get_keyboard().device);
        if let Some(entry) = desk::about(&entries, what, &shown, &keyboard)
            && entry.key != shown
        {
            desk.set_selected(entry.key.clone());
        }
    }

    /// The clock, while it is seen.
    fn run_clock(&self, window: &AppWindow, seen: bool) {
        if !seen {
            self.clock.stop();
            return;
        }
        let (now, ms) = local_time::now();
        let desk = Desk::get(window);
        desk.set_hour(now.hour.into());
        desk.set_minute(now.minute.into());
        desk.set_weekday(now.weekday.into());
        desk.set_day(now.day.into());
        desk.set_month(now.month.into());
        let left = 60_000 - u64::from(now.second.min(59)) * 1000 - u64::from(ms.min(999));
        let weak = window.as_weak();
        // Shortly after the minute: never before it.
        self.clock.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(left + 50),
            move || {
                if let Some(window) = weak.upgrade() {
                    crate::updates::offer(&window);
                    with_controller(|controller| controller.desk.run_clock(&window, true));
                }
            },
        );
    }

    /// Someone sees the page, or no longer.
    pub fn seen(&self, window: &AppWindow, seen: bool) {
        self.run_clock(window, seen);
        if seen {
            crate::updates::offer(window);
        }
        Music::get(window).invoke_watch(seen);
    }
}

enum Ask {
    Watch(bool),
    /// Windows says that something else plays, or stopped.
    Changed,
    Control(Control),
    /// The cover of this title, read.
    Cover(Track, Option<Vec<u8>>),
}

/// What the page shows from now on.
#[derive(Debug, PartialEq)]
enum News {
    Playing(Option<Playing>),
    Cover(Option<Vec<u8>>),
}

pub fn connect(window: &AppWindow) {
    let desk = Desk::get(window);
    let weak = window.as_weak();
    let main = window.as_weak();
    desk.on_one_word_a_line(|name| name.split_whitespace().collect::<Vec<_>>().join("\n").into());
    desk.on_open_one(move |page, gear| {
        let Some(window) = main.upgrade() else { return };
        if page == crate::gamepad_page::PAGE {
            let editor = window.global::<LogitechEditor>();
            if let Some(at) = place(editor.get_pad_tiles().iter(), |tile| tile.gear.device == gear.device) {
                editor.invoke_choose_tile(at);
            }
        } else if page == crate::decks_page::PAGE {
            let decks = window.global::<Decks>();
            if let Some(at) = place(decks.get_names().iter(), |name| *name == gear.device) {
                decks.invoke_choose_deck(at);
            }
        }
    });
    desk.on_select(move |key, unit| {
        if let Some(window) = weak.upgrade() {
            Desk::get(&window).set_selected(key);
            if !unit.is_empty() {
                with_controller(|controller| controller.choose_on_desk(&unit));
            }
        }
    });

    let (sender, receiver) = mpsc::channel();
    let music = Music::get(window);
    let send = |ask: fn(bool) -> Ask| {
        let sender = sender.clone();
        // Fails only without its thread: no music is shown then.
        move |on| drop(sender.send(ask(on)))
    };
    music.on_watch(send(Ask::Watch));
    let send = |control| {
        let sender = sender.clone();
        move || drop(sender.send(Ask::Control(control)))
    };
    music.on_toggle(send(Control::Toggle));
    music.on_previous(send(Control::Previous));
    music.on_next(send(Control::Next));
    let weak = window.as_weak();
    let demo = window.get_demo();
    let side = (COVER * window.window().scale_factor()).round().clamp(32.0, 256.0) as u32;
    let _ = std::thread::Builder::new().name("music".into()).spawn(move || {
        let post = |news: News| {
            weak.upgrade_in_event_loop(move |window| match news {
                News::Playing(playing) => show_music(&window, playing),
                News::Cover(cover) => show_cover(&window, cover, side),
            })
            .is_ok()
        };
        if demo {
            made_up(&receiver, side, post);
        } else {
            follow(
                &receiver,
                &sender,
                side,
                |changed| NowPlaying::start(move || changed()),
                post,
            );
        }
    });
}

fn show_music(window: &AppWindow, playing: Option<Playing>) {
    let music = Music::get(window);
    music.set_shown(playing.is_some());
    // What stopped keeps its last title until the bar is gone.
    let Some(playing) = playing else { return };
    music.set_title(playing.track.title.into());
    music.set_artist(playing.track.artist.into());
    music.set_playing(playing.track.playing);
    let embedded = process_list::is_embedded_browser(&playing.program);
    music.set_embedded(embedded);
    music.set_named(if embedded {
        Default::default()
    } else {
        crate::mixer_page::shown_name(&playing.program).into()
    });
    music.set_can_pause(playing.can_pause);
    music.set_can_go_back(playing.can_go_back);
    music.set_can_skip(playing.can_skip);
}

fn show_cover(window: &AppWindow, cover: Option<Vec<u8>>, side: u32) {
    Music::get(window).set_cover(cover.map_or_else(Image::default, |pixels| {
        Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&pixels, side, side))
    }));
}

/// Reads a cover: seconds, sometimes.
type ReadCover = Box<dyn FnOnce(u32) -> Option<Vec<u8>> + Send>;

/// What plays on this PC: Windows', or a made-up one in the tests.
trait Player {
    /// An error: no answer for now.
    fn playing(&mut self) -> Result<Option<Playing>, String>;
    fn cover(&self) -> Option<ReadCover>;
    fn control(&self, control: Control);
}

impl Player for NowPlaying {
    fn playing(&mut self) -> Result<Option<Playing>, String> {
        NowPlaying::playing(self)
    }

    fn cover(&self) -> Option<ReadCover> {
        let cover = NowPlaying::cover(self)?;
        Some(Box::new(move |side| cover.read(side)))
    }

    fn control(&self, control: Control) {
        NowPlaying::control(self, control);
    }
}

/// After the last event or button, what plays is read again this much later: Windows may speak
/// before the new title can be read. Then nothing until the next event.
const LOOK_AGAIN: [Duration; 3] = [
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
];

/// Tells what plays while the page is seen; asleep otherwise. The title never waits for the
/// cover, read on a thread of its own, nor for the program's answer to a button.
fn follow<P: Player>(
    asks: &Receiver<Ask>,
    sender: &Sender<Ask>,
    side: u32,
    start: impl Fn(Arc<dyn Fn() + Send + Sync>) -> Result<P, String>,
    post: impl Fn(News) -> bool,
) {
    let covers = read_covers(sender.clone(), side);
    let mut watched: Option<P> = None;
    let mut refused = false;
    // What the window shows.
    let mut told: Option<Playing> = None;
    let mut told_cover = None;
    // The cover shown is still the one of the title before.
    let mut old_cover = false;
    // When something last happened, and how many looks since.
    let mut looks = (Instant::now(), LOOK_AGAIN.len());
    loop {
        let first = match LOOK_AGAIN.get(looks.1) {
            Some(after) => asks.recv_timeout((looks.0 + *after).saturating_duration_since(Instant::now())),
            None => asks.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let first = match first {
            Ok(ask) => Some(ask),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let again = first.is_none();
        let mut look = again;
        // One title that changes makes several events.
        for ask in first.into_iter().chain(asks.try_iter()) {
            match ask {
                Ask::Watch(false) => watched = None,
                Ask::Watch(true) if watched.is_none() => {
                    let changed = sender.clone();
                    match start(Arc::new(move || drop(changed.send(Ask::Changed)))) {
                        Ok(playing) => watched = Some(playing),
                        Err(error) if !refused => {
                            refused = true;
                            log::line(format_args!("The music is not followed: {error}"));
                        }
                        Err(_) => {}
                    }
                }
                Ask::Control(control) => {
                    if let Some(watched) = &watched {
                        watched.control(control);
                    }
                }
                Ask::Cover(track, cover) => {
                    // That of a title already gone is not shown.
                    if told.as_ref().is_some_and(|told| same_title(&told.track, &track)) {
                        old_cover = false;
                        if cover != told_cover {
                            told_cover.clone_from(&cover);
                            if !post(News::Cover(cover)) {
                                return;
                            }
                        }
                    }
                    continue;
                }
                Ask::Watch(true) | Ask::Changed => {}
            }
            looks = (Instant::now(), 0);
            look = true;
        }
        let Some(watched) = &mut watched else {
            looks.1 = LOOK_AGAIN.len();
            continue;
        };
        if !look {
            continue;
        }
        if again {
            looks.1 += 1;
        }
        let last = looks.1 == LOOK_AGAIN.len();
        let playing = match watched.playing() {
            Ok(playing) => playing,
            Err(_) if last => None,
            // It is asked again soon.
            Err(_) => continue,
        };
        let another = match (&playing, &told) {
            (Some(playing), Some(told)) => !same_title(&playing.track, &told.track),
            (playing, _) => playing.is_some(),
        };
        // Programs often tell the same again: nothing to draw then.
        if playing != told {
            told.clone_from(&playing);
            if !post(News::Playing(playing)) {
                return;
            }
        }
        if another {
            old_cover = true;
        } else if again && old_cover {
            // Not under the new title any longer.
            old_cover = false;
            if told_cover.take().is_some() && !post(News::Cover(None)) {
                return;
            }
        }
        // A program may give the cover after the title.
        if (another || !again || last)
            && let (Some(told), Some(cover)) = (&told, watched.cover())
        {
            let _ = covers.send((told.track.clone(), cover));
        }
    }
}

fn same_title(one: &Track, other: &Track) -> bool {
    one.title == other.title && one.artist == other.artist
}

/// The thread that reads the covers, only the last one asked for. Over with its sender.
fn read_covers(answer: Sender<Ask>, side: u32) -> Sender<(Track, ReadCover)> {
    let (sender, wanted) = mpsc::channel::<(Track, ReadCover)>();
    // Fails only without its thread: no cover is shown then.
    let _ = std::thread::Builder::new().name("covers".into()).spawn(move || {
        while let Ok(first) = wanted.recv() {
            let (track, read) = wanted.try_iter().last().unwrap_or(first);
            let cover = read(side);
            if answer.send(Ask::Cover(track, cover)).is_err() {
                return;
            }
        }
    });
    sender
}

/// `--demo`: three titles that nobody wrote.
fn made_up(asks: &Receiver<Ask>, side: u32, post: impl Fn(News) -> bool) {
    const TITLES: [(&str, &str, [u8; 3]); 3] = [
        ("Nuit blanche", "Éclipse", [201, 107, 75]),
        ("Grand large", "Les Marées", [75, 140, 201]),
        ("Dernier métro", "Rue Haute", [120, 170, 90]),
    ];
    let (mut at, mut playing) = (0, true);
    for ask in asks {
        match ask {
            Ask::Watch(false) => continue,
            Ask::Control(Control::Toggle) => playing = !playing,
            Ask::Control(Control::Next) => at = (at + 1) % TITLES.len(),
            Ask::Control(Control::Previous) => at = (at + TITLES.len() - 1) % TITLES.len(),
            Ask::Watch(true) | Ask::Changed | Ask::Cover(..) => {}
        }
        let (title, artist, colour) = TITLES[at];
        let shade = |x: u32, y: u32, channel: u8| {
            let dark = (x + y) as f32 / (2 * side) as f32;
            (f32::from(channel) * (1.0 - 0.7 * dark)) as u8
        };
        let cover = (0..side * side)
            .flat_map(|pixel| {
                let [red, green, blue] = colour.map(|channel| shade(pixel % side, pixel / side, channel));
                [red, green, blue, 255]
            })
            .collect();
        let playing = Playing {
            track: Track {
                title: title.to_owned(),
                artist: artist.to_owned(),
                playing,
            },
            program: "Spotify".to_owned(),
            can_pause: true,
            can_go_back: true,
            can_skip: true,
        };
        if !(post(News::Playing(Some(playing))) && post(News::Cover(Some(cover)))) {
            return;
        }
    }
}

/// Where the one asked for is in a list of the window.
fn place<T>(mut list: impl Iterator<Item = T>, wanted: impl Fn(&T) -> bool) -> Option<i32> {
    list.position(|item| wanted(&item))
        .and_then(|at| i32::try_from(at).ok())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A title and, for its cover, how long it takes and its only byte.
    #[derive(Clone, Copy)]
    struct Song(&'static str, u64, u8);

    #[derive(Clone)]
    struct MadeUp(Arc<Mutex<Song>>);

    impl Player for MadeUp {
        fn playing(&mut self) -> Result<Option<Playing>, String> {
            let title = self.0.lock().unwrap().0;
            Ok((!title.is_empty()).then(|| Playing {
                track: Track {
                    title: title.to_owned(),
                    ..Track::default()
                },
                ..Playing::default()
            }))
        }

        fn cover(&self) -> Option<ReadCover> {
            let Song(_, ms, cover) = *self.0.lock().unwrap();
            Some(Box::new(move |_| {
                std::thread::sleep(Duration::from_millis(ms));
                Some(vec![cover])
            }))
        }

        fn control(&self, _: Control) {
            *self.0.lock().unwrap() = Song("after the button", 0, 9);
        }
    }

    /// Followed on a thread: the song, what is asked, what is shown.
    fn followed(song: Song) -> (Arc<Mutex<Song>>, Sender<Ask>, Receiver<News>) {
        let song = Arc::new(Mutex::new(song));
        let (sender, asks) = mpsc::channel();
        let (shown, news) = mpsc::channel();
        let (player, answers) = (MadeUp(song.clone()), sender.clone());
        std::thread::spawn(move || {
            follow(
                &asks,
                &answers,
                1,
                |_| Ok(player.clone()),
                |news| shown.send(news).is_ok(),
            );
        });
        sender.send(Ask::Watch(true)).unwrap();
        (song, sender, news)
    }

    fn next(news: &Receiver<News>) -> News {
        news.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    fn title(news: &Receiver<News>) -> String {
        match next(news) {
            News::Playing(Some(playing)) => playing.track.title,
            other => panic!("no title: {other:?}"),
        }
    }

    #[test]
    fn a_new_title_never_waits_for_a_cover() {
        let (song, asks, news) = followed(Song("one", 0, 1));
        assert_eq!(title(&news), "one");
        assert_eq!(next(&news), News::Cover(Some(vec![1])));

        *song.lock().unwrap() = Song("two", 1500, 2);
        let changed = Instant::now();
        asks.send(Ask::Changed).unwrap();
        assert_eq!(title(&news), "two");
        assert!(changed.elapsed() < Duration::from_millis(1000));
        // The cover of "one" does not stay under "two".
        assert_eq!(next(&news), News::Cover(None));
        assert_eq!(next(&news), News::Cover(Some(vec![2])));
    }

    #[test]
    fn the_cover_of_a_title_already_gone_is_not_shown() {
        let (song, asks, news) = followed(Song("one", 600, 1));
        assert_eq!(title(&news), "one");
        *song.lock().unwrap() = Song("two", 0, 2);
        asks.send(Ask::Changed).unwrap();
        assert_eq!(title(&news), "two");
        assert_eq!(next(&news), News::Cover(Some(vec![2])));
    }

    #[test]
    fn a_title_that_comes_after_its_event_is_found() {
        let (song, asks, news) = followed(Song("one", 0, 1));
        assert_eq!(title(&news), "one");
        assert_eq!(next(&news), News::Cover(Some(vec![1])));
        asks.send(Ask::Changed).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        *song.lock().unwrap() = Song("two", 0, 2);
        assert_eq!(title(&news), "two");
        assert_eq!(next(&news), News::Cover(Some(vec![2])));

        asks.send(Ask::Control(Control::Previous)).unwrap();
        assert_eq!(title(&news), "after the button");
    }

    #[test]
    fn nothing_is_told_once_the_page_is_hidden() {
        let (song, asks, news) = followed(Song("one", 0, 1));
        assert_eq!(title(&news), "one");
        assert_eq!(next(&news), News::Cover(Some(vec![1])));
        asks.send(Ask::Watch(false)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        *song.lock().unwrap() = Song("two", 0, 2);
        assert!(news.recv_timeout(Duration::from_millis(600)).is_err());
        asks.send(Ask::Watch(true)).unwrap();
        assert_eq!(title(&news), "two");
    }
}
