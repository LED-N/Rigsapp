//! The thread that plays a keyboard's lighting effects: it works out each picture
//! ([`rigsapp_core::light_show`]) and sends it, as often as the keyboard takes them. No Win32
//! here: what it needs of Windows (the sound the PC plays, its screen, how long nobody has
//! touched it) comes as functions ([`Senses`]).
//!
//! It opens the keyboard for itself, as `tuned_worker.rs` does and for the same reason. Once
//! started it shows everything on that keyboard, still pictures too: two threads showing
//! colours would flicker.
//!
//! Some keyboards only show what a program sends while that program says it is still there
//! ([`Family::keep_alive`]): for them it wakes up twice a second, for one small packet.
//!
//! It sleeps whenever nothing moves: a still picture is sent once, a reaction only while a key
//! still glows, and nothing at all while nobody can see the PC's screen (locked, or off). The
//! sound and the screen are only read while an effect that follows them is showing, and never
//! kept: sixteen levels, or a few colours, until the next picture.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::light_show::{
    Clip, Colour, MAX_BRIGHTNESS, MIRROR_COLUMNS, MIRROR_ROWS, Moment, Presses, Show, Sound, Stage,
};
use rigsapp_core::light_sync::beat;
use rigsapp_core::matches::{Look, Match, Painting};
use rigsapp_core::onboard_profile::OnboardLight;
use rigsapp_devices::keyboard::{Board, stage};
use rigsapp_devices::open::Family;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::key_colours::KeyColours;

use crate::log;

/// Reads the clip of this id (a photo, a GIF or a video of the user's), `None`: it is gone.
pub type Project = Box<dyn FnMut(&str) -> Option<Arc<Clip>> + Send>;

/// A keyboard that does not answer is tried again after these, then left until it comes back.
const RETRIES: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(20)];
/// Between two looks at whether someone is back, while the idle lighting shows.
const IDLE_CHECK: Duration = Duration::from_millis(500);
/// Between two pictures of a spectrum while the PC plays nothing.
const QUIET_PACE: Duration = Duration::from_millis(200);
/// Between two pictures that go to the screen's new colours.
const MIRROR_PACE: Duration = Duration::from_millis(66);
/// Between two looks at the PC's screen. Each reads one row of its colours: Windows takes time
/// for every line it gives, and the whole screen would cost ten times more.
const LOOK_PACE: Duration = MIRROR_PACE;
/// The same while the screen shows nothing new.
const STILL_LOOK_PACE: Duration = Duration::from_millis(125);
/// The rows in the order they are looked at: far apart, so that a change is soon seen.
pub const LOOK_ORDER: [usize; MIRROR_ROWS] = [0, 4, 2, 6, 1, 5, 3, 7];
/// A colour that changed by less is nothing new: a text cursor, a clock.
const STILL: u8 = 6;
/// A sound output or a screen that cannot be read is tried again after this.
const SENSE_RETRY: Duration = Duration::from_secs(5);
/// How much of the way to the screen's new colours each picture goes: no flicker.
pub const MIRROR_SHARE: f32 = 0.4;

/// A whole lighting for a keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scene {
    pub colours: KeyColours,
    /// 0 (off) to 3.
    pub brightness: u8,
    /// The keyboard's own lighting instead; the rest then counts for nothing.
    pub own: bool,
    pub show: Show,
    /// Its effects follow the clock of every other device.
    pub in_step: bool,
}

impl Scene {
    pub fn own() -> Self {
        Self {
            colours: KeyColours::default(),
            brightness: 0,
            own: true,
            show: Show::default(),
            in_step: false,
        }
    }

    /// Key presses change what it shows.
    pub fn reacts(&self) -> bool {
        !self.own && self.brightness > 0 && self.show.reaction.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// What the keyboard shows, except in a game with colours of its own.
    Everyday(Box<Scene>),
    /// What it shows instead while a game is in front; `None`: the everyday lighting again.
    Game(Option<Box<Scene>>),
    /// The match being played and how it is shown, over either of them; `None`: none.
    Match(Option<Box<(Look, Match)>>),
    /// Someone may be looking at this PC.
    Seen(bool),
    /// A key was pressed: its place in the device's file.
    Press(usize),
    /// It was plugged in again, or something else was shown on it: send the picture again.
    Again,
    Gone,
    Stop,
}

/// The sound the PC plays, while it is listened to.
pub trait Hear {
    /// The levels now; `since`: the time since the last call.
    fn levels(&mut self, since: Duration) -> Result<Sound, String>;
}

/// The PC's screen, while it is looked at.
pub trait See {
    /// The `MIRROR_COLUMNS` colours of one of its `MIRROR_ROWS` rows.
    fn row(&mut self, row: usize) -> Result<[Colour; MIRROR_COLUMNS], String>;
}

type Begin<T> = Box<dyn FnMut() -> Result<Box<T>, String> + Send>;

/// What the lighting needs to know of the PC.
pub struct Senses {
    pub hear: Begin<dyn Hear>,
    pub see: Begin<dyn See>,
    /// For how long nobody has touched the keyboard or the mouse.
    pub left_alone: Box<dyn Fn() -> Duration + Send>,
    /// The GIF or the video of an effect, by its id; `None`: gone, or unreadable.
    pub clip: Project,
}

pub type Open = Box<dyn FnMut() -> Result<Box<dyn Board>, String> + Send>;

pub struct PlayerThread {
    orders: Sender<Order>,
    player: Option<JoinHandle<()>>,
}

impl PlayerThread {
    /// `pictures`: how many a second the keyboard takes.
    pub fn start(spec: DeviceSpec, pictures: u32, open: Open, senses: Senses) -> std::io::Result<Self> {
        let (orders, inbox) = mpsc::channel();
        let player = thread::Builder::new()
            .name("keyboard lighting".to_owned())
            .spawn(move || Player::new(spec, pictures, open, senses, Instant::now()).run(&inbox))?;
        Ok(Self {
            orders,
            player: Some(player),
        })
    }

    /// Without a thread: the orders come out of the receiver.
    #[cfg(test)]
    pub fn listened() -> (Self, Receiver<Order>) {
        let (orders, inbox) = mpsc::channel();
        (Self { orders, player: None }, inbox)
    }

    pub fn order(&self, order: Order) {
        // Fails only once the thread has stopped (a panic, logged): nothing to do then.
        let _ = self.orders.send(order);
    }
}

impl Drop for PlayerThread {
    /// The keyboard is left with a still picture, or its own lighting where an effect played.
    fn drop(&mut self) {
        self.order(Order::Stop);
        if let Some(player) = self.player.take() {
            let _ = player.join();
        }
    }
}

/// What the keyboard was last sent.
#[derive(Debug, PartialEq, Eq)]
enum Shown {
    Own,
    Picture(Box<KeyColours>, u8),
    /// An effect it plays by itself.
    Played(Box<OnboardLight>),
}

/// A sense: open while an effect needs it.
struct Sense<T: ?Sized> {
    what: &'static str,
    begin: Begin<T>,
    open: Option<Box<T>>,
    retry_at: Option<Instant>,
}

impl<T: ?Sized> Sense<T> {
    fn new(what: &'static str, begin: Begin<T>) -> Self {
        Self {
            what,
            begin,
            open: None,
            retry_at: None,
        }
    }

    /// Asks it something, opening it first. `None`: it cannot be read now.
    fn ask<R>(&mut self, now: Instant, ask: impl FnOnce(&mut T) -> Result<R, String>) -> Option<R> {
        if self.open.is_none() {
            if self.retry_at.is_some_and(|retry_at| now < retry_at) {
                return None;
            }
            match (self.begin)() {
                Ok(open) => self.open = Some(open),
                Err(error) => {
                    self.failed(now, &error);
                    return None;
                }
            }
        }
        match ask(self.open.as_mut()?) {
            Ok(answer) => {
                self.retry_at = None;
                Some(answer)
            }
            Err(error) => {
                self.open = None;
                self.failed(now, &error);
                None
            }
        }
    }

    /// Said once, not at every try.
    fn failed(&mut self, now: Instant, error: &str) {
        if self.retry_at.is_none() {
            log::line(format_args!(
                "Keyboard lighting: {} cannot be read ({error}): tried again every {} s.",
                self.what,
                SENSE_RETRY.as_secs()
            ));
        }
        self.retry_at = Some(now + SENSE_RETRY);
    }

    fn close(&mut self) {
        self.open = None;
        self.retry_at = None;
    }
}

struct Player {
    spec: DeviceSpec,
    pace: Duration,
    open: Open,
    clip: Project,
    left_alone: Box<dyn Fn() -> Duration + Send>,
    sound: Sense<dyn Hear>,
    screen: Sense<dyn See>,

    board: Option<Box<dyn Board>>,
    everyday: Option<Scene>,
    game: Option<Scene>,
    /// With when it was told.
    played: Option<(Box<(Look, Match)>, Instant)>,
    /// Of the scene that shows.
    stage: Option<Stage>,
    presses: Presses,
    seen: bool,
    present: bool,
    /// `None`: not known, the picture must be sent.
    shown: Option<Shown>,
    /// How often the keyboard must be told that a program is still there, if it must.
    keep_alive: Option<Duration>,
    /// When to tell it next, while it shows a picture.
    renew_at: Option<Instant>,
    /// The clock of the effects starts here.
    started: Instant,
    /// The keyboard takes no other picture before this.
    not_before: Instant,
    heard_at: Instant,
    /// What the keyboard mirrors, on its way to `screen_shows`.
    mirrored: Vec<Colour>,
    /// The screen's colours, each row as at its last look; empty: not looked at yet.
    screen_shows: Vec<Colour>,
    /// The next row to look at, in [`LOOK_ORDER`].
    look_turn: usize,
    /// How many rows in a row showed nothing new.
    rows_still: usize,
    /// The next look at the screen, and the next step to its colours.
    look_at: Option<Instant>,
    step_at: Option<Instant>,
    failures: usize,
    retry_at: Option<Instant>,
}

impl Player {
    fn new(spec: DeviceSpec, pictures: u32, open: Open, senses: Senses, now: Instant) -> Self {
        Self {
            keep_alive: Family::of(spec.protocol).keep_alive(),
            renew_at: None,
            spec,
            pace: Duration::from_secs(1) / pictures.max(1),
            open,
            clip: senses.clip,
            left_alone: senses.left_alone,
            sound: Sense::new("the sound of the PC", senses.hear),
            screen: Sense::new("the screen of the PC", senses.see),
            board: None,
            everyday: None,
            game: None,
            played: None,
            stage: None,
            presses: Presses::default(),
            seen: true,
            present: true,
            shown: None,
            started: now,
            not_before: now,
            heard_at: now,
            mirrored: Vec::new(),
            screen_shows: Vec::new(),
            look_turn: 0,
            rows_still: 0,
            look_at: None,
            step_at: None,
            failures: 0,
            retry_at: None,
        }
    }

    fn run(mut self, inbox: &Receiver<Order>) {
        loop {
            let first = match self.step(Instant::now()) {
                Some(wait) => match inbox.recv_timeout(wait) {
                    Ok(order) => order,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match inbox.recv() {
                    Ok(order) => order,
                    Err(_) => break,
                },
            };
            // A slider dragged on the page sends many: only the last scene counts.
            let mut stop = !self.take(first, Instant::now());
            while let Ok(order) = inbox.try_recv() {
                stop |= !self.take(order, Instant::now());
            }
            if stop {
                break;
            }
        }
        self.leave();
    }

    fn scene(&self) -> Option<&Scene> {
        self.game.as_ref().or(self.everyday.as_ref())
    }

    /// `false`: stop.
    fn take(&mut self, order: Order, now: Instant) -> bool {
        match order {
            Order::Everyday(scene) => {
                self.everyday = Some(*scene);
                self.scene_changed();
            }
            Order::Game(scene) => {
                self.game = scene.map(|scene| *scene);
                self.scene_changed();
            }
            Order::Match(played) => {
                let began = self.played.is_none() != played.is_none();
                self.played = played.map(|played| (played, now));
                if began {
                    self.scene_changed();
                }
            }
            Order::Seen(seen) => {
                self.seen = seen;
                if !seen {
                    self.presses.clear();
                }
            }
            Order::Press(key) => {
                if self.seen && self.scene().is_some_and(Scene::reacts) {
                    self.presses.add(key, now - self.started);
                }
            }
            Order::Again => {
                self.present = true;
                self.board = None;
                self.shown = None;
                self.try_again();
            }
            Order::Gone => {
                self.present = false;
                self.board = None;
                self.shown = None;
                self.presses.clear();
                self.sound.close();
                self.screen.close();
            }
            Order::Stop => return false,
        }
        true
    }

    fn scene_changed(&mut self) {
        let stage = self
            .scene()
            .filter(|scene| !scene.own)
            .map(|scene| stage::stage(&self.spec, &scene.colours, &scene.show));
        self.stage = stage.map(|stage| stage.with_clips(&mut self.clip));
        // Its own lighting cannot be mixed with ours: during a match, the other keys are off.
        if self.stage.is_none() && self.played.is_some() {
            self.stage = Some(stage::stage(&self.spec, &KeyColours::default(), &Show::default()));
        }
        self.try_again();
    }

    fn try_again(&mut self) {
        self.failures = 0;
        self.retry_at = None;
    }

    /// Shows what is due; returns how long until something else is (`None`: an order).
    fn step(&mut self, now: Instant) -> Option<Duration> {
        if !self.present || (self.scene().is_none() && self.played.is_none()) {
            return None;
        }
        if let Some(retry_at) = self.retry_at
            && now < retry_at
        {
            return Some(retry_at - now);
        }
        if self.failures > RETRIES.len() {
            return None;
        }
        // An order came between two pictures: it goes with the next one.
        if now < self.not_before {
            return Some(self.not_before - now);
        }
        match self.play(now).and_then(|wait| self.renew(wait, now)) {
            Ok(wait) => {
                if self.failures > 0 {
                    log::line(format_args!("Keyboard {}: lit again.", self.spec.id));
                }
                self.try_again();
                wait
            }
            Err(error) => {
                self.board = None;
                self.shown = None;
                let wait = RETRIES.get(self.failures).copied();
                self.failures += 1;
                self.retry_at = wait.map(|wait| now + wait);
                log::line(format_args!("Keyboard {}: not lit: {error}.", self.spec.id));
                wait
            }
        }
    }

    /// Tells a keyboard that needs it that its picture still counts. `wait`: until something
    /// else is due; returns the shorter of the two.
    fn renew(&mut self, wait: Option<Duration>, now: Instant) -> Result<Option<Duration>, String> {
        let (Some(every), Some(Shown::Picture(..) | Shown::Played(_)), Some(board)) =
            (self.keep_alive, &self.shown, &mut self.board)
        else {
            self.renew_at = None;
            return Ok(wait);
        };
        let mut at = *self.renew_at.get_or_insert(now + every);
        if at <= now {
            board.keep_alive().map_err(|error| error.to_string())?;
            at = now + every;
            self.renew_at = Some(at);
        }
        let left = at - now;
        Ok(Some(wait.map_or(left, |wait| wait.min(left))))
    }

    fn play(&mut self, now: Instant) -> Result<Option<Duration>, String> {
        let Some(playing) = self.stage.take() else {
            self.sound.close();
            self.screen.close();
            self.send(Shown::Own, now)?;
            return Ok(None);
        };
        let wait = self.play_stage(&playing, now);
        self.stage = Some(playing);
        wait
    }

    fn play_stage(&mut self, playing: &Stage, now: Instant) -> Result<Option<Duration>, String> {
        let brightness = match self.scene() {
            Some(scene) if !scene.own => scene.brightness,
            _ if self.played.is_some() => MAX_BRIGHTNESS,
            _ => 0,
        };
        let (idle, look_again) = self.idle(playing.show());
        if self.board()?.plays_alone().map_err(|error| error.to_string())? {
            return self.leave_to_it(playing, idle, brightness, look_again, now);
        }
        // Nobody sees it, or every key is off: one picture is enough.
        let live = self.seen && brightness > 0;
        let clock = now - self.started;
        let presses = self.presses.at(clock, playing.show().reaction);

        let mut pace = self.pace;
        let mut sound = Sound::default();
        if live && playing.hears(idle) {
            let since = now - self.heard_at;
            self.heard_at = now;
            sound = self.sound.ask(now, |heard| heard.levels(since)).unwrap_or_default();
            if sound.iter().all(|&level| level <= 0.0) && !playing.flows(idle) {
                pace = QUIET_PACE;
            }
        } else {
            self.sound.close();
        }
        if live && playing.sees(idle) {
            let next = self.look(now);
            if !playing.flows(idle) && !playing.hears(idle) {
                pace = pace.max(next);
            }
        } else {
            self.screen.close();
            self.forget_screen();
        }

        let in_step = self.scene().is_some_and(|scene| scene.in_step);
        let game = self
            .played
            .as_ref()
            .map(|(played, told)| Painting::new(&played.0, &played.1, now.saturating_duration_since(*told)));
        let game_moves = game.is_some_and(|game| game.moves());
        let frame = playing.frame(&Moment {
            time: if in_step {
                now.saturating_duration_since(beat())
            } else {
                clock
            },
            presses: &presses,
            idle,
            sound,
            mirrored: (!self.mirrored.is_empty()).then_some(&self.mirrored),
            game,
        });
        self.send(
            Shown::Picture(Box::new(stage::painted(&self.spec, &frame)), brightness),
            now,
        )?;

        let glows = !idle && !presses.is_empty();
        let next = if live && (glows || game_moves) {
            Some(self.pace)
        } else if live && playing.moves(idle) {
            Some(pace)
        } else {
            None
        };
        // Time spent on this picture is not waited for again.
        let next = next.map(|pace| {
            let due = if pace == self.pace { self.not_before } else { now + pace };
            due.saturating_duration_since(now)
        });
        Ok(match (next, look_again) {
            (Some(next), Some(look_again)) => Some(next.min(look_again)),
            (next, look_again) => next.or(look_again),
        })
    }

    /// A keyboard that blinks at each picture: one of its own effects, or a picture that stays.
    /// A match is shown once a second at most.
    fn leave_to_it(
        &mut self,
        playing: &Stage,
        idle: bool,
        brightness: u8,
        look_again: Option<Duration>,
        now: Instant,
    ) -> Result<Option<Duration>, String> {
        self.sound.close();
        self.screen.close();
        self.forget_screen();
        let show = playing.show();
        let ground = (self.scene().is_some_and(|scene| scene.in_step)).then(|| stage::without_presses(show));
        if self.played.is_none()
            && let Some(light) = stage::own_effect(&self.spec, ground.as_ref().unwrap_or(show), idle, brightness)
        {
            self.say_alone(&Shown::Played(Box::new(light.clone())));
            self.send(Shown::Played(Box::new(light)), now)?;
            return Ok(look_again);
        }
        let game = self
            .played
            .as_ref()
            .map(|(played, told)| Painting::new(&played.0, &played.1, now.saturating_duration_since(*told)));
        let next = game
            .is_some_and(|game| self.seen && game.moves())
            .then_some(Duration::from_secs(1));
        let frame = playing.frame(&Moment {
            time: stage::still_moment(show),
            idle,
            game,
            ..Moment::default()
        });
        let picture = Shown::Picture(Box::new(stage::painted(&self.spec, &frame)), brightness);
        // Not each second of a match.
        if self.played.is_none() {
            self.say_alone(&picture);
        }
        self.send(picture, now)?;
        Ok(match (next, look_again) {
            (Some(next), Some(look_again)) => Some(next.min(look_again)),
            (next, look_again) => next.or(look_again),
        })
    }

    /// Says in the log what is asked of a keyboard that plays alone, when that changes.
    fn say_alone(&self, next: &Shown) {
        if self.shown.as_ref() == Some(next) {
            return;
        }
        let id = &self.spec.id;
        match next {
            Shown::Own => {}
            Shown::Played(light) => log::line(format_args!(
                "Keyboard {id}: plays {:?} by itself, {:?} colours ({} given), speed {}.",
                light.effect,
                light.style,
                light.stops.len(),
                light.speed
            )),
            Shown::Picture(colours, brightness) => {
                let shown = self.spec.keys.iter().filter_map(|key| colours.get(key.led));
                let different: BTreeSet<_> = shown.map(|colour| colour.to_bytes()).collect();
                log::line(format_args!(
                    "Keyboard {id}: a still picture of {} colours, brightness {brightness}.",
                    different.len()
                ));
            }
        }
    }

    /// Whether the PC is left alone, and when to look at that again.
    fn idle(&self, show: &Show) -> (bool, Option<Duration>) {
        let Some(rest) = &show.idle else {
            return (false, None);
        };
        let after = Duration::from_secs(rest.after_s.into());
        let alone = (self.left_alone)();
        match after.checked_sub(alone).filter(|left| !left.is_zero()) {
            // A moment more: Windows counts in steps of 16 ms.
            Some(left) => (false, Some(left + Duration::from_millis(20))),
            // Nobody sees the PC: being seen again is an order.
            None => (true, self.seen.then_some(IDLE_CHECK)),
        }
    }

    /// Goes some of the way to what the PC's screen shows. Returns how long until there is more
    /// to do: another step, or only another look.
    fn look(&mut self, now: Instant) -> Duration {
        // Woken up a moment early: the same as on time.
        let soon = now + Duration::from_millis(5);
        if self.look_at.is_none_or(|at| at <= soon) {
            let read = if self.screen_shows.is_empty() {
                self.look_everywhere(now)
            } else {
                self.look_at_next_row(now)
            };
            if read.is_none() {
                self.forget_screen();
                self.look_at = Some(now + LOOK_PACE);
                return LOOK_PACE;
            }
            let still = self.rows_still >= MIRROR_ROWS;
            self.look_at = Some(now + if still { STILL_LOOK_PACE } else { LOOK_PACE });
        }
        if self.mirrored != self.screen_shows && self.step_at.is_none_or(|at| at <= soon) {
            self.step_at = Some(now + MIRROR_PACE);
            for (shown, &colour) in self.mirrored.iter_mut().zip(&self.screen_shows) {
                let nearer = shown.toward(colour, MIRROR_SHARE);
                // The last step, which rounding would never end.
                *shown = if nearer == *shown { colour } else { nearer };
            }
        }
        let next = if self.mirrored == self.screen_shows {
            self.look_at
        } else {
            self.look_at.min(self.step_at)
        };
        next.map_or(MIRROR_PACE, |at| at.saturating_duration_since(now))
    }

    /// The first look: every row, shown at once.
    fn look_everywhere(&mut self, now: Instant) -> Option<()> {
        let mut colours = Vec::with_capacity(MIRROR_ROWS * MIRROR_COLUMNS);
        for row in 0..MIRROR_ROWS {
            colours.extend(self.screen.ask(now, |screen| screen.row(row))?);
        }
        self.mirrored.clone_from(&colours);
        self.screen_shows = colours;
        self.rows_still = 0;
        Some(())
    }

    fn look_at_next_row(&mut self, now: Instant) -> Option<()> {
        let row = LOOK_ORDER[self.look_turn % MIRROR_ROWS];
        self.look_turn = (self.look_turn + 1) % MIRROR_ROWS;
        let colours = self.screen.ask(now, |screen| screen.row(row))?;
        let known = &mut self.screen_shows[row * MIRROR_COLUMNS..][..MIRROR_COLUMNS];
        self.rows_still = if is_still(known, &colours) {
            self.rows_still + 1
        } else {
            0
        };
        known.copy_from_slice(&colours);
        Some(())
    }

    fn forget_screen(&mut self) {
        self.mirrored.clear();
        self.screen_shows.clear();
        self.look_at = None;
    }

    /// Sends a picture, unless the keyboard shows it already.
    fn board(&mut self) -> Result<&mut Box<dyn Board>, String> {
        Ok(match &mut self.board {
            Some(board) => board,
            board => board.insert((self.open)()?),
        })
    }

    fn send(&mut self, picture: Shown, now: Instant) -> Result<(), String> {
        if self.shown.as_ref() != Some(&picture) {
            let board = self.board()?;
            match &picture {
                Shown::Own => board.release(),
                Shown::Picture(colours, brightness) => board.show(colours, *brightness),
                Shown::Played(light) => board.play(light),
            }
            .map_err(|error| error.to_string())?;
            self.shown = Some(picture);
        }
        // On a regular beat, so that waking up late once does not slow the effect down.
        let next = self.not_before + self.pace;
        self.not_before = if next > now { next } else { now + self.pace };
        Ok(())
    }

    /// The service stops: an effect cannot go on, the keyboard takes its own lighting back; a
    /// still picture stays.
    fn leave(&mut self) {
        if !self.present || self.shown.is_none() {
            return;
        }
        let last = match &self.everyday {
            Some(scene) if !scene.own && scene.show.is_empty() => {
                Shown::Picture(Box::new(on_keys(&self.spec, &scene.colours)), scene.brightness)
            }
            _ => Shown::Own,
        };
        let mut left = self.send(last, Instant::now());
        // One that never lights itself again before it is unplugged: the colours under the effects.
        if left.is_err()
            && let Some(scene) = self.everyday.clone().filter(|scene| !scene.own)
        {
            let still = Box::new(on_keys(&self.spec, &scene.colours));
            left = self.send(Shown::Picture(still, scene.brightness), Instant::now());
        }
        if let Err(error) = left {
            log::line(format_args!("Keyboard {}: left as it was: {error}.", self.spec.id));
        }
    }
}

/// The screen shows nothing new, or too little to see on a keyboard.
fn is_still(before: &[Colour], now: &[Colour]) -> bool {
    let near = |(a, b): (&Colour, &Colour)| a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) < STILL);
    before.iter().zip(now).all(near)
}

/// `colours` on the keys of `spec` only, as a stage paints them.
fn on_keys(spec: &DeviceSpec, colours: &KeyColours) -> KeyColours {
    let mut painted = KeyColours::default();
    for key in &spec.keys {
        painted.set(key.led, colours.get(key.led).unwrap_or(Rgb::BLACK));
    }
    painted
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_core::light_show::clip::{About, Picture};
    use rigsapp_core::light_show::presets::clip;
    use rigsapp_core::light_show::{BANDS, Echo, Effect, Film, Idle, Motion, Painted, Reaction, SCENES, usual};
    use rigsapp_core::matches::Game;
    use rigsapp_devices::keyboard::{ColoursStored, KeyboardState};
    use rigsapp_devices::keys::Change;
    use rigsapp_devices::safeguards::Safeguards;

    use super::*;

    const GREY: Rgb = Rgb::new(0x20, 0x20, 0x20);
    const WHITE: Colour = Colour([0xFF; 3]);

    /// What a keyboard was sent: a picture, or (`None`) its own lighting.
    type Sent = Arc<Mutex<Vec<Option<KeyColours>>>>;

    struct Recorder {
        sent: Sent,
        broken: Arc<Mutex<bool>>,
        renewed: Arc<AtomicU64>,
        effects: Arc<AtomicU64>,
        alone: bool,
    }

    impl Board for Recorder {
        fn state(&mut self) -> Result<KeyboardState, rigsapp_devices::Error> {
            unreachable!("the player only shows")
        }
        fn show(&mut self, colours: &KeyColours, _: u8) -> Result<(), rigsapp_devices::Error> {
            if *self.broken.lock().unwrap() {
                return Err("unplugged".to_owned().into());
            }
            self.sent.lock().unwrap().push(Some(colours.clone()));
            Ok(())
        }
        fn release(&mut self) -> Result<(), rigsapp_devices::Error> {
            self.sent.lock().unwrap().push(None);
            Ok(())
        }
        fn plays_alone(&mut self) -> Result<bool, rigsapp_devices::Error> {
            Ok(self.alone)
        }
        fn play(&mut self, _: &OnboardLight) -> Result<(), rigsapp_devices::Error> {
            self.effects.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn keep_alive(&mut self) -> Result<(), rigsapp_devices::Error> {
            self.renewed.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn store(
            &mut self,
            _: &DeviceSpec,
            _: Option<&str>,
            _: &mut Safeguards,
            _: &[Change],
        ) -> Result<Option<ColoursStored>, rigsapp_devices::Error> {
            unreachable!("the player stores nothing")
        }
    }

    struct Tone(f32);
    impl Hear for Tone {
        fn levels(&mut self, _: Duration) -> Result<Sound, String> {
            Ok([self.0; BANDS])
        }
    }

    /// A screen of one colour, and how often it was looked at.
    #[derive(Clone)]
    struct Screen {
        colour: Arc<Mutex<Colour>>,
        looks: Arc<AtomicU64>,
    }
    impl See for Screen {
        fn row(&mut self, _: usize) -> Result<[Colour; MIRROR_COLUMNS], String> {
            self.looks.fetch_add(1, Ordering::Relaxed);
            Ok([*self.colour.lock().unwrap(); MIRROR_COLUMNS])
        }
    }

    /// A player on a clock of its own.
    struct Bench {
        player: Player,
        now: Instant,
        sent: Sent,
        broken: Arc<Mutex<bool>>,
        /// Seconds since the last key.
        alone: Arc<AtomicU64>,
        /// The senses opened so far.
        opened: Arc<AtomicU64>,
        /// How often the keyboard was told to keep its picture.
        renewed: Arc<AtomicU64>,
        /// The effects it was given to play by itself.
        effects: Arc<AtomicU64>,
        screen: Screen,
    }

    impl Bench {
        fn new(loud: f32) -> Self {
            Self::on("apex", loud)
        }

        fn on(device: &str, loud: f32) -> Self {
            let (sent, broken) = (Sent::default(), Arc::new(Mutex::new(false)));
            let (alone, opened) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
            let spec = DeviceDb::builtin().unwrap().find_id(device).unwrap().clone();
            let renewed = Arc::new(AtomicU64::new(0));
            let effects = Arc::new(AtomicU64::new(0));
            let by_itself = device == "ministreak";
            let board = (
                Arc::clone(&sent),
                Arc::clone(&broken),
                Arc::clone(&renewed),
                Arc::clone(&effects),
            );
            let open: Open = Box::new(move || {
                let (sent, broken) = (Arc::clone(&board.0), Arc::clone(&board.1));
                let (renewed, effects) = (Arc::clone(&board.2), Arc::clone(&board.3));
                Ok(Box::new(Recorder {
                    sent,
                    broken,
                    renewed,
                    effects,
                    alone: by_itself,
                }))
            });
            let (heard, seen, left) = (Arc::clone(&opened), Arc::clone(&opened), Arc::clone(&alone));
            let screen = Screen {
                colour: Arc::new(Mutex::new(Colour([0xFF, 0, 0]))),
                looks: Arc::default(),
            };
            let looked_at = screen.clone();
            let senses = Senses {
                hear: Box::new(move || {
                    heard.fetch_add(1, Ordering::Relaxed);
                    Ok(Box::new(Tone(loud)))
                }),
                see: Box::new(move || {
                    seen.fetch_add(1, Ordering::Relaxed);
                    Ok(Box::new(looked_at.clone()))
                }),
                left_alone: Box::new(move || Duration::from_secs(left.load(Ordering::Relaxed))),
                clip: Box::new(|id| match id {
                    ALTERNATING => Some(alternating()),
                    PHOTO => Clip::photo(8, 4, |x, _| [x as u8 * 30, 0, 90]).map(Arc::new),
                    _ => None,
                }),
            };
            let now = Instant::now();
            Self {
                screen,
                renewed,
                effects,
                player: Player::new(spec, 30, open, senses, now),
                now,
                sent,
                broken,
                alone,
                opened,
            }
        }

        fn order(&mut self, order: Order) {
            assert!(self.player.take(order, self.now));
        }

        /// Runs for `time`, as the thread would without an order. Returns how often it woke up.
        fn run(&mut self, time: Duration) -> usize {
            let end = self.now + time;
            for wakes in 0.. {
                match self.player.step(self.now) {
                    Some(wait) if self.now + wait <= end => self.now += wait.max(Duration::from_micros(1)),
                    _ => {
                        self.now = end;
                        return wakes;
                    }
                }
            }
            unreachable!()
        }

        /// What was sent since the last call.
        fn sent(&self) -> Vec<Option<KeyColours>> {
            std::mem::take(&mut self.sent.lock().unwrap())
        }

        fn led(&self, key: &str) -> u8 {
            self.player.spec.key(key).unwrap().led
        }
    }

    const ALTERNATING: &str = "0123456789abcdef";
    const PHOTO: &str = "00000000000000aa";

    /// Half a second of red, half a second of blue.
    fn alternating() -> Arc<Clip> {
        let about = About {
            length_ms: 1_000,
            width: 32,
            height: 32,
            ..About::default()
        };
        let plain = |at_ms, colour| Picture {
            at_ms,
            points: vec![colour; 32 * 32],
        };
        let pictures = [plain(0, [0xFF, 0, 0]), plain(500, [0, 0, 0xFF])];
        Arc::new(Clip::new(about, &pictures).unwrap())
    }

    fn scene(show: Show) -> Scene {
        Scene {
            colours: KeyColours::uniform(GREY),
            brightness: 3,
            own: false,
            show,
            in_step: false,
        }
    }

    #[test]
    fn a_match_covers_the_lighting_then_gives_it_back() {
        let mut bench = Bench::new(0.0);
        bench.order(Order::Everyday(Box::new(Scene::own())));
        bench.run(Duration::from_millis(200));
        assert!(bench.sent().iter().all(Option::is_none), "its own lighting");

        let shown = |at: u64| {
            let look = Look {
                on: true,
                ..Look::default()
            };
            let game = Match::sample(Game::League, Duration::from_secs(at));
            Order::Match(Some(Box::new((look, game))))
        };
        bench.order(shown(1));
        bench.run(Duration::from_millis(200));
        let sent = bench.sent();
        let first = sent.first().unwrap().as_ref().expect("a picture");
        let key = first.get(bench.led("1")).unwrap();
        assert!(key != Rgb::new(0, 0, 0), "health on the number row");

        // The game says nothing new for a second: the countdowns go on alone.
        bench.order(shown(2));
        bench.sent();
        assert!(bench.run(Duration::from_secs(1)) <= 31);

        // Unplugged and back in the middle of it.
        bench.order(Order::Gone);
        bench.run(Duration::from_millis(200));
        bench.sent();
        bench.order(Order::Again);
        bench.run(Duration::from_millis(200));
        assert!(matches!(bench.sent().first(), Some(Some(_))));

        bench.order(Order::Match(None));
        bench.run(Duration::from_millis(200));
        assert_eq!(bench.sent().last(), Some(&None), "its own lighting again");
    }

    fn everyday(show: Show) -> Order {
        Order::Everyday(Box::new(scene(show)))
    }

    fn on(bench: &Bench, effect: Effect) -> Show {
        let keys: Vec<String> = bench.player.spec.keys.iter().map(|key| key.id.clone()).collect();
        let mut show = Show::default();
        show.set_effect(&keys, Some(effect));
        show
    }

    #[test]
    fn a_still_picture_is_sent_once() {
        let mut bench = Bench::new(0.0);
        assert_eq!(bench.run(Duration::from_secs(5)), 0, "nothing to show yet");
        bench.order(everyday(Show::default()));
        assert_eq!(bench.run(Duration::from_secs(60)), 0);
        assert_eq!(bench.sent().len(), 1);
        // The same again: nothing. Plugged in again: once more.
        bench.order(everyday(Show::default()));
        bench.run(Duration::from_secs(1));
        assert!(bench.sent().is_empty());
        bench.order(Order::Again);
        bench.run(Duration::from_secs(1));
        assert_eq!(bench.sent().len(), 1);
        // Its colours stay when the service stops.
        bench.player.leave();
        assert!(bench.sent().is_empty());
    }

    #[test]
    fn a_keyboard_that_forgets_is_told_to_keep_its_picture() {
        let mut bench = Bench::on("ministreak", 0.0);
        let renewed = |bench: &Bench| bench.renewed.swap(0, Ordering::Relaxed);
        bench.order(everyday(Show::default()));
        bench.run(Duration::from_secs(10));
        assert_eq!(bench.sent().len(), 1, "the picture itself is sent once");
        assert!((19..=20).contains(&renewed(&bench)));
        // Under an effect too, and while nobody sees it. It blinks at each picture: it is given an effect once, and plays it.
        for motion in [
            Motion::Wave,
            Motion::Spiral,
            Motion::Stars,
            Motion::Spectrum,
            Motion::Mirror,
        ] {
            let show = on(&bench, usual(motion, None));
            bench.order(everyday(show));
            assert!(bench.run(Duration::from_secs(10)) <= 25);
            assert!((18..=20).contains(&renewed(&bench)));
            assert!(bench.sent().is_empty());
            assert!(bench.effects.swap(0, Ordering::Relaxed) <= 1);
        }
        assert_eq!(bench.opened.load(Ordering::Relaxed), 0, "nothing listened to");
        // On some keys only: one picture. With presses to answer: left to it too.
        let mut show = on(&bench, usual(Motion::Wave, None));
        show.layers[0].keys.truncate(5);
        bench.order(everyday(show.clone()));
        bench.run(Duration::from_secs(5));
        assert_eq!(bench.sent().len(), 1);
        show.reaction = Some(Reaction {
            echo: Echo::Ripple,
            colour: Colour([0xFF; 3]),
            lasts_ms: 600,
        });
        bench.order(everyday(show));
        bench.run(Duration::from_secs(5));
        bench.order(Order::Press(3));
        bench.run(Duration::from_secs(5));
        assert!((28..=30).contains(&renewed(&bench)));
        assert!(bench.sent().is_empty());
        assert_eq!(bench.effects.swap(0, Ordering::Relaxed), 1);
        bench.order(Order::Seen(false));
        bench.run(Duration::from_secs(10));
        assert!((18..=20).contains(&renewed(&bench)));
        // Every look of the light all devices show: one picture, or one effect of its own, and
        // never only its answer to a press, which leaves the other keys dark.
        for look in SCENES {
            let keys = bench.player.spec.keys.clone();
            let keys = keys.iter().map(|key| (key.id.as_str(), key.group.as_deref()));
            let mut scene = scene(Painted::new(look).show(keys, look.ground().period_ms, |colour| colour));
            scene.in_step = true;
            let ground = stage::without_presses(&scene.show);
            let own = stage::own_effect(&bench.player.spec, &ground, false, 3).is_some();
            bench.order(Order::Everyday(Box::new(scene)));
            bench.run(Duration::from_secs(5));
            bench.order(Order::Press(3));
            bench.run(Duration::from_secs(5));
            let effects = bench.effects.swap(0, Ordering::Relaxed);
            let sent = bench.sent();
            if own {
                assert!(effects <= 1 && sent.is_empty(), "{}", look.id);
            } else {
                assert!(effects == 0 && sent.len() <= 1, "{}", look.id);
                let lit = sent.first().and_then(Option::as_ref);
                if let Some(lit) = lit {
                    let keys = bench.player.spec.keys.iter();
                    let colours: BTreeSet<_> = keys.map(|key| lit.get(key.led).unwrap().to_bytes()).collect();
                    assert!(colours.len() > 2, "{}: {} colours", look.id, colours.len());
                }
            }
        }
        renewed(&bench);
        // Its own lighting, or unplugged: left alone.
        bench.order(Order::Everyday(Box::new(Scene::own())));
        assert!(bench.run(Duration::from_secs(10)) <= 1);
        assert_eq!(renewed(&bench), 0);
        bench.order(everyday(Show::default()));
        bench.order(Order::Gone);
        assert_eq!(bench.run(Duration::from_secs(10)), 0);
        // The others are never told anything.
        let mut other = Bench::new(0.0);
        other.order(everyday(Show::default()));
        assert_eq!(other.run(Duration::from_secs(10)), 0);
        assert_eq!(renewed(&other), 0);
    }

    #[test]
    fn a_clip_plays_and_only_what_changes_is_sent() {
        let film = |id: &str| Film {
            id: id.to_owned(),
            whole: false,
            vivid: false,
        };
        let mut bench = Bench::new(0.0);
        let show = on(&bench, clip(film(ALTERNATING), 1_000));
        bench.order(everyday(show));
        bench.run(Duration::from_secs(3));
        let sent = bench.sent();
        assert!((6..=7).contains(&sent.len()), "{} pictures", sent.len());
        // A photo costs nothing once it is shown.
        let show = on(&bench, clip(film(PHOTO), 500));
        bench.order(everyday(show));
        bench.run(Duration::from_secs(3));
        assert_eq!(bench.sent().len(), 1);
        // Its file is gone: the still colours, once.
        let show = on(&bench, clip(film("fedcba9876543210"), 1_000));
        bench.order(everyday(show));
        bench.run(Duration::from_secs(3));
        assert_eq!(bench.sent().len(), 1);
    }

    #[test]
    fn an_effect_moves_at_the_keyboard_s_pace_and_only_when_seen() {
        let mut bench = Bench::new(0.0);
        let show = on(&bench, usual(Motion::Wave, None));
        bench.order(everyday(show));
        bench.run(Duration::from_secs(10));
        let sent = bench.sent().len();
        assert!((295..=301).contains(&sent), "{sent} pictures in 10 s");
        // Orders in between do not hurry it.
        for _ in 0..100 {
            bench.order(Order::Seen(true));
            bench.run(Duration::from_millis(10));
        }
        assert!(bench.sent().len() <= 31);

        bench.order(Order::Seen(false));
        bench.run(Duration::from_secs(1));
        assert!(bench.sent().len() <= 1);
        assert_eq!(bench.run(Duration::from_secs(600)), 0, "asleep");
        bench.order(Order::Seen(true));
        bench.run(Duration::from_secs(1));
        assert!(bench.sent().len() >= 29);

        // Off: one black picture, then nothing.
        let mut dark = scene(on(&bench, usual(Motion::Wave, None)));
        dark.brightness = 0;
        bench.order(Order::Everyday(Box::new(dark)));
        bench.run(Duration::from_secs(1));
        assert_eq!(bench.sent().len(), 1);

        // The service stops: the keyboard's own lighting.
        bench.player.leave();
        assert_eq!(bench.sent(), [None]);
    }

    #[test]
    fn a_press_lights_its_key_then_it_rests() {
        let mut bench = Bench::new(0.0);
        let show = Show {
            reaction: Some(Reaction {
                echo: Echo::Fade,
                colour: WHITE,
                lasts_ms: 500,
            }),
            ..Show::default()
        };
        bench.order(everyday(show));
        bench.run(Duration::from_secs(1));
        bench.sent();
        let key = bench.player.spec.keys.iter().position(|key| key.id == "a").unwrap();
        bench.order(Order::Press(key));
        bench.run(Duration::from_secs(2));
        let sent = bench.sent();
        assert!((14..=17).contains(&sent.len()), "{}", sent.len());
        let (first, last) = (sent[0].as_ref().unwrap(), sent.last().unwrap().as_ref().unwrap());
        let (a, z) = (bench.led("a"), bench.led("z"));
        assert!(first.get(a).unwrap().red > 0xE0);
        assert_eq!((first.get(z), last.get(a)), (Some(GREY), Some(GREY)));
        assert!(bench.player.presses.is_empty(), "forgotten");
        assert_eq!(bench.run(Duration::from_secs(60)), 0);
        // Not remembered while nobody sees it.
        bench.order(Order::Seen(false));
        bench.order(Order::Press(key));
        assert!(bench.player.presses.is_empty());
    }

    #[test]
    fn left_alone_it_shows_the_idle_lighting_until_someone_is_back() {
        let mut bench = Bench::new(0.0);
        let show = Show {
            idle: Some(Idle {
                after_s: 60,
                effect: None,
            }),
            ..Show::default()
        };
        bench.order(everyday(show));
        assert_eq!(bench.run(Duration::from_secs(50)), 0);
        assert_eq!(bench.sent().len(), 1);
        bench.alone.store(60, Ordering::Relaxed);
        bench.run(Duration::from_secs(11));
        let sent = bench.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].as_ref().unwrap().get(bench.led("a")), Some(Rgb::BLACK));
        bench.alone.store(0, Ordering::Relaxed);
        bench.run(Duration::from_millis(600));
        assert_eq!(
            bench.sent()[0].as_ref().unwrap().get(bench.led("a")),
            Some(GREY),
            "back within half a second"
        );
        // Alone behind a locked screen: off as well, then asleep.
        bench.order(Order::Seen(false));
        bench.alone.store(60, Ordering::Relaxed);
        bench.run(Duration::from_secs(61));
        assert_eq!(bench.sent().len(), 1);
        assert_eq!(bench.run(Duration::from_secs(600)), 0);
    }

    #[test]
    fn the_sound_and_the_screen_are_read_only_while_an_effect_follows_them() {
        let mut bench = Bench::new(1.0);
        bench.order(everyday(on(&bench, usual(Motion::Fade, None))));
        bench.run(Duration::from_secs(1));
        assert_eq!(bench.opened.load(Ordering::Relaxed), 0);
        bench.order(everyday(on(&bench, usual(Motion::Spectrum, None))));
        bench.sent();
        bench.run(Duration::from_secs(1));
        assert_eq!(bench.opened.load(Ordering::Relaxed), 1);
        assert!(bench.player.sound.open.is_some());
        // Loud: every key is lit.
        let sent = bench.sent();
        assert_ne!(
            sent.last().unwrap().as_ref().unwrap().get(bench.led("esc")),
            Some(Rgb::BLACK)
        );
        bench.order(Order::Seen(false));
        bench.run(Duration::from_secs(1));
        assert!(bench.player.sound.open.is_none());

        bench.order(Order::Seen(true));
        bench.order(everyday(on(&bench, usual(Motion::Mirror, None))));
        bench.run(Duration::from_secs(1));
        let sent = bench.sent();
        let red = Some(Rgb::new(0xFF, 0, 0));
        assert_eq!(sent.last().unwrap().as_ref().unwrap().get(bench.led("a")), red);
        bench.order(everyday(Show::default()));
        bench.run(Duration::from_secs(1));
        assert!(bench.player.screen.open.is_none());

        // A quiet PC: five looks a second are enough.
        let mut quiet = Bench::new(0.0);
        quiet.order(everyday(on(&quiet, usual(Motion::Spectrum, None))));
        assert!(quiet.run(Duration::from_secs(1)) <= 6);
    }

    #[test]
    fn the_screen_is_looked_at_row_by_row_and_less_often_while_still() {
        let mut bench = Bench::new(0.0);
        bench.order(everyday(on(&bench, usual(Motion::Mirror, None))));
        let looks = |bench: &Bench| bench.screen.looks.swap(0, Ordering::Relaxed);
        bench.run(Duration::from_secs(1));
        looks(&bench);
        bench.sent();

        // Nothing new: eight looks a second, nothing sent, and no other wake.
        let wakes = bench.run(Duration::from_secs(10));
        assert!(wakes <= 81, "{wakes} wakes");
        assert!((78..=81).contains(&looks(&bench)));
        assert!(bench.sent().is_empty());

        // Another picture: every row there within a second or so, step by step.
        *bench.screen.colour.lock().unwrap() = Colour([0, 0, 0xFF]);
        bench.run(Duration::from_millis(1500));
        let sent = bench.sent();
        assert!(sent.len() >= 5, "{} steps", sent.len());
        let a = |picture: &Option<KeyColours>| picture.as_ref().unwrap().get(bench.led("a")).unwrap();
        assert!(sent.windows(2).all(|pair| a(&pair[0]).blue <= a(&pair[1]).blue));
        let last = sent.last().unwrap().as_ref().unwrap();
        for key in &bench.player.spec.keys {
            assert!(last.get(key.led).unwrap().blue > 0xF0, "{}", key.id);
        }

        // Something moves all the time: fifteen looks a second.
        looks(&bench);
        for turn in 0..100u8 {
            *bench.screen.colour.lock().unwrap() = Colour([turn.wrapping_mul(50), 0, 0]);
            bench.run(Duration::from_millis(100));
        }
        let looked = looks(&bench);
        assert!((120..=155).contains(&looked), "{looked} looks in 10 s");
    }

    #[test]
    fn a_game_has_its_colours_while_it_is_in_front() {
        let mut bench = Bench::new(0.0);
        bench.order(Order::Everyday(Box::new(Scene::own())));
        bench.run(Duration::from_secs(1));
        assert_eq!(bench.sent(), [None]);
        bench.order(Order::Game(Some(Box::new(scene(Show::default())))));
        bench.run(Duration::from_secs(1));
        assert_eq!(bench.sent()[0].as_ref().unwrap().get(bench.led("a")), Some(GREY));
        bench.order(Order::Game(None));
        bench.run(Duration::from_secs(1));
        assert_eq!(bench.sent(), [None]);
    }

    #[test]
    fn a_keyboard_that_does_not_answer_is_not_tried_for_ever() {
        let mut bench = Bench::new(0.0);
        *bench.broken.lock().unwrap() = true;
        bench.order(everyday(on(&bench, usual(Motion::Wave, None))));
        assert!(bench.run(Duration::from_secs(3600)) <= 5);
        *bench.broken.lock().unwrap() = false;
        bench.order(Order::Again);
        bench.run(Duration::from_secs(1));
        assert!(bench.sent().len() > 25);
    }

    /// What an effect costs, to compare: `cargo test --release -p rigsapp-service cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measure, not a check"]
    fn cost() {
        for motion in Motion::ALL {
            let mut bench = Bench::new(0.5);
            let mut show = on(&bench, usual(motion, None));
            show.reaction = Some(Reaction {
                echo: Echo::Ripple,
                colour: WHITE,
                lasts_ms: 700,
            });
            bench.order(everyday(show));
            let start = Instant::now();
            for key in 0..600 {
                bench.order(Order::Press(key % 80));
                bench.run(Duration::from_millis(100));
            }
            let spent = start.elapsed().as_secs_f64();
            println!("{motion:?}: {:.3} % of a core", spent / 60.0 * 100.0);
        }
    }
}
